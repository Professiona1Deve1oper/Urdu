//! Accounts trading with each other.

use urdu::domain::*;

use Side::{Buy, Sell};
use TimeInForce::{Fok, Gtc, Ioc};

const NOVA: &str = "NOVA";

struct Market {
    engine: Engine,
    placed: u32,
}

fn price(text: &str) -> Price {
    text.parse().unwrap()
}

fn money(text: &str) -> Money {
    text.parse().unwrap()
}

/// Accounts 1 to 3 with 100,000.00 each. The simulated market is at 99.00 to 101.00.
fn market() -> Market {
    let mut engine = Engine::default();
    engine.start(Date::new(2027, 1, 4)).unwrap();
    let product = Product::Stock;
    let (tick, fee) = (Price::from_cents(1), Fee::Bps(5));
    let name = "Nova Energy".into();
    engine
        .list(Instrument { symbol: NOVA.into(), name, tick, multiplier: 1, fee, product })
        .unwrap();
    for name in ["Ann", "Ben", "Cam"] {
        engine.open_account(name, money("100000"), Limits::default()).unwrap();
    }
    let mut market = Market { engine, placed: 0 };
    market.quote("99.00", "101.00", 100);
    market
}

impl Market {
    fn quote(&mut self, bid: &str, ask: &str, size: Qty) {
        let (bid, ask) = (price(bid), price(ask));
        let quote = Quote { symbol: NOVA.into(), bid, ask, bid_size: size, ask_size: size };
        self.engine.update_quote(quote).unwrap();
    }

    fn request(
        &mut self,
        account: AccountId,
        side: Side,
        qty: Qty,
        pricing: Pricing,
    ) -> OrderRequest {
        self.placed += 1;
        OrderRequest {
            account,
            client_order_id: self.placed.to_string(),
            symbol: NOVA.into(),
            side,
            pricing,
            qty,
            time_in_force: if pricing == Pricing::Market { Ioc } else { Gtc },
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: None,
        }
    }

    fn limit(&mut self, account: AccountId, side: Side, qty: Qty, at: &str) -> OrderId {
        let request = self.request(account, side, qty, Pricing::Limit(price(at)));
        self.engine.place(request).unwrap().0
    }

    fn market(&mut self, account: AccountId, side: Side, qty: Qty) -> OrderId {
        let request = self.request(account, side, qty, Pricing::Market);
        self.engine.place(request).unwrap().0
    }

    fn block(
        &mut self,
        side: Side,
        pricing: Pricing,
        shares: &[(AccountId, Qty)],
    ) -> Result<Vec<OrderId>, Error> {
        let request = self.request(0, side, 0, pricing);
        self.engine.place_block(&request, shares)
    }

    fn order(&self, id: OrderId) -> &Order {
        self.engine.order(id).unwrap()
    }

    /// Quantity, price and the order on the other side, for each time the order traded.
    fn fills(&self, id: OrderId) -> Vec<(Qty, String, Option<OrderId>)> {
        let fill = |recorded: &Recorded| match recorded.event {
            Event::OrderFilled { qty, price, with, .. } => Some((qty, price.to_string(), with)),
            _ => None,
        };
        self.engine.order_history(id).iter().filter_map(fill).collect()
    }

    fn levels(&self, account: AccountId) -> [Vec<(String, Qty, Qty)>; 2] {
        let book = self.engine.book(NOVA, Some(account), 10).unwrap();
        [book.bids, book.asks].map(|side| {
            side.iter().map(|level| (level.price.to_string(), level.qty, level.own)).collect()
        })
    }
}

#[test]
fn two_accounts_trade_with_each_other() {
    let mut market = market();
    let buy = market.limit(1, Buy, 50, "100.00");
    assert!(market.fills(buy).is_empty());
    let sell = market.market(2, Sell, 30);
    // Better than the 99.00 of the simulated market.
    assert_eq!(market.fills(sell), [(30, "100.00".into(), Some(buy))]);
    assert_eq!(market.fills(buy), [(30, "100.00".into(), Some(sell))]);
    assert_eq!(market.order(buy).status, Status::PartiallyFilled);
    assert_eq!(market.engine.quote(NOVA).unwrap().bid_size, 100, "nothing was taken from it");

    let (ann, ben) = (market.engine.account(1).unwrap(), market.engine.account(2).unwrap());
    assert_eq!((ann.position_qty(NOVA), ben.position_qty(NOVA)), (30, -30));
    // What one pays the other gets. Only the one who did not wait pays the fee.
    assert_eq!((ann.cash, ben.cash), (money("97000.00"), money("102998.50")));
}

#[test]
fn the_best_price_trades_first_and_then_the_oldest_order() {
    let mut market = market();
    let late = market.limit(1, Sell, 10, "100.50");
    let good = market.limit(2, Sell, 10, "100.20");
    let later = market.limit(2, Sell, 10, "100.50");
    let same = market.limit(1, Sell, 10, "101.00");
    let far = market.limit(1, Sell, 10, "101.10");
    let buy = market.limit(3, Buy, 200, "101.10");
    let expected = [
        (10, "100.20".into(), Some(good)),
        (10, "100.50".into(), Some(late)),
        (10, "100.50".into(), Some(later)),
        (10, "101.00".into(), Some(same)),
        (100, "101.00".into(), None),
        (10, "101.10".into(), Some(far)),
    ];
    assert_eq!(market.fills(buy), expected);
    // The rest waits, and everyone sees it.
    let bids = [("101.10".into(), 50, 50), ("99.00".into(), 100, 0)];
    assert_eq!(market.levels(3), [bids.to_vec(), vec![]]);
}

#[test]
fn a_new_price_goes_to_the_back_of_the_line() {
    let mut market = market();
    let first = market.limit(1, Buy, 10, "100.00");
    let second = market.limit(2, Buy, 10, "100.00");
    let qty = |qty| Amendment { qty: Some(qty), ..Amendment::default() };
    market.engine.amend(first, qty(8)).unwrap();
    let sell = market.market(3, Sell, 1);
    assert_eq!(market.fills(sell)[0].2, Some(first), "asking for less keeps the place");
    market.engine.amend(first, qty(20)).unwrap();
    let sell = market.market(3, Sell, 1);
    assert_eq!(market.fills(sell)[0].2, Some(second));
}

#[test]
fn nobody_trades_with_themselves() {
    let mut market = market();
    let own = market.limit(1, Buy, 10, "100.00");
    let other = market.limit(2, Buy, 10, "99.50");
    let sell = market.limit(1, Sell, 15, "99.00");
    // Its own better order is passed over, and stays where it is.
    assert_eq!(market.fills(sell), [(10, "99.50".into(), Some(other)), (5, "99.00".into(), None)]);
    assert_eq!(market.order(own).status, Status::New);
}

#[test]
fn market_orders_never_pay_more_than_the_market_price() {
    let mut market = market();
    market.limit(2, Sell, 10, "100.90");
    market.limit(2, Sell, 10, "101.50");
    let buy = market.market(1, Buy, 500);
    assert_eq!(market.order(buy).filled, 110);
    assert_eq!(market.order(buy).status, Status::Canceled);
}

#[test]
fn all_or_nothing_counts_both_kinds_of_offers() {
    let mut market = market();
    let sell = market.limit(2, Sell, 10, "100.00");
    for (qty, status) in [(111, Status::Canceled), (110, Status::Filled)] {
        let mut request = market.request(1, Buy, qty, Pricing::Limit(price("101.00")));
        request.time_in_force = Fok;
        let buy = market.engine.place(request).unwrap().0;
        assert_eq!(market.order(buy).status, status);
        assert_eq!(market.order(sell).filled, if status == Status::Filled { 10 } else { 0 });
    }
}

#[test]
fn protection_works_for_both_sides_of_a_trade() {
    let mut market = market();
    let exit = Exit { stop: Some(price("95.00")), ..Exit::default() };
    let mut request = market.request(1, Buy, 10, Pricing::Limit(price("100.00")));
    request.exit = Some(exit);
    let buy = market.engine.place(request).unwrap().0;
    market.market(2, Sell, 10);
    let placed = market.engine.orders(1).next().unwrap();
    assert_eq!((placed.request.parent, placed.qty), (Some(buy), 10));

    // A take profit also accepts a better offer from another account.
    let target = Pricing::Exit(Exit { target: Some(price("90.00")), ..Exit::default() });
    let request = market.request(2, Buy, 10, target);
    let take = market.engine.place(request).unwrap().0;
    assert_eq!(market.levels(2)[0].len(), 1, "exits are not in the book");
    market.limit(3, Sell, 5, "90.00");
    // The simulated buyers at 99.00 were better for the seller.
    assert_eq!(market.order(take).filled, 0);
}

#[test]
fn a_piece_of_a_spread_order_shows_when_it_is_due() {
    let mut market = market();
    let mut request = market.request(1, Buy, 100, Pricing::Limit(price("100.00")));
    request.spread_seconds = Some(100);
    let slow = market.engine.place(request).unwrap().0;
    assert_eq!(market.levels(2)[0][0], ("100.00".into(), 5, 0));
    let sell = market.limit(2, Sell, 20, "100.00");
    assert_eq!((market.order(slow).filled, market.order(sell).filled), (5, 5));
    market.engine.set_time(10_000);
    market.quote("99.00", "101.00", 100);
    assert_eq!((market.order(slow).filled, market.order(sell).filled), (15, 15));
}

#[test]
fn orders_leave_the_book_when_they_end() {
    let mut market = market();
    let buy = market.limit(1, Buy, 10, "100.00");
    market.limit(2, Buy, 10, "100.00");
    market.engine.cancel(buy).unwrap();
    market.engine.halt(2, "").unwrap();
    assert_eq!(market.levels(1)[0], [("99.00".into(), 100, 0)]);
    let sell = market.market(3, Sell, 10);
    assert_eq!(market.fills(sell), [(10, "99.00".into(), None)]);
}

#[test]
fn customers_trade_with_orders_that_beat_the_market() {
    let mut market = market();
    let far = market.limit(1, Buy, 10, "98.00");
    let near = market.limit(1, Buy, 10, "100.00");
    let best = market.limit(2, Buy, 10, "100.50");
    // This one is worse for a customer than the simulated market.
    let sell = market.limit(3, Sell, 10, "102.00");
    assert_eq!(market.engine.visit(NOVA, Sell, 15), 15);
    assert_eq!(market.engine.visit(NOVA, Buy, 15), 0);
    assert_eq!(market.fills(best), [(10, "100.50".into(), None)]);
    assert_eq!(market.fills(near), [(5, "100.00".into(), None)]);
    assert_eq!((market.order(far).filled, market.order(sell).filled), (0, 0));
    assert_eq!(market.engine.quote(NOVA).unwrap().bid_size, 100);
    assert_eq!(market.engine.account(2).unwrap().fees, Money::ZERO);

    // An order that is as good as the other side of the market trades with that, not with customers.
    let high = market.limit(3, Buy, 150, "101.00");
    assert_eq!(market.order(high).filled, 100);
    assert_eq!(market.engine.visit(NOVA, Sell, 5), 5);
    assert_eq!(market.order(high).filled, 100);
    assert_eq!(market.order(near).filled, 10);
}

#[test]
fn only_the_part_that_did_not_wait_costs_a_fee() {
    let mut market = market();
    let buy = market.limit(1, Buy, 150, "101.00");
    assert_eq!(market.order(buy).fees, money("101.00").times(100).bps(5));
    market.market(2, Sell, 20);
    assert_eq!(market.order(buy).fees, money("101.00").times(100).bps(5));
    market.quote("99.00", "100.00", 100);
    let paid = money("101.00").times(100) + money("100.00").times(30);
    assert_eq!(market.order(buy).status, Status::Filled);
    assert_eq!(market.order(buy).fees, paid.bps(5));
}

#[test]
fn a_hidden_order_shows_one_piece_at_a_time() {
    let mut market = market();
    let mut request = market.request(1, Sell, 100, Pricing::Limit(price("100.00")));
    request.show_qty = Some(10);
    let hidden = market.engine.place(request).unwrap().0;
    let open = market.limit(2, Sell, 10, "100.00");
    let worse = market.limit(2, Sell, 10, "100.10");
    assert_eq!(market.levels(1)[1][0], ("100.00".into(), 20, 10));

    // The first piece was here first, but the next one has to line up again.
    let buy = market.limit(3, Buy, 25, "100.10");
    let expected = [(10, hidden), (10, open), (5, hidden)];
    let expected = expected.map(|(qty, order)| (qty, "100.00".into(), Some(order)));
    assert_eq!(market.fills(buy), expected);
    assert_eq!(market.levels(1)[1][0], ("100.00".into(), 5, 5));

    // Everything hidden trades before the next price does.
    let buy = market.limit(3, Buy, 90, "100.10");
    assert_eq!(market.fills(buy).last().unwrap(), &(5, "100.10".into(), Some(worse)));
    assert_eq!(market.order(hidden).status, Status::Filled);

    // All or nothing counts what is hidden, too.
    let mut request = market.request(1, Sell, 50, Pricing::Limit(price("100.00")));
    request.show_qty = Some(1);
    market.engine.place(request).unwrap();
    let mut request = market.request(3, Buy, 50, Pricing::Limit(price("100.00")));
    request.time_in_force = Fok;
    let all = market.engine.place(request).unwrap().0;
    assert_eq!(market.order(all).status, Status::Filled);
}

#[test]
fn an_order_that_only_waits_never_takes_and_never_pays() {
    let mut market = market();
    let wait = |market: &mut Market, side, at: &str| {
        let mut request = market.request(1, side, 10, Pricing::Limit(price(at)));
        request.wait_only = true;
        market.engine.place(request).unwrap().0
    };
    let at_once = wait(&mut market, Buy, "101.00");
    assert_eq!(market.order(at_once).status, Status::Rejected);
    market.limit(2, Sell, 10, "100.00");
    let at_once = wait(&mut market, Buy, "100.00");
    assert_eq!(market.order(at_once).status, Status::Rejected);

    let buy = wait(&mut market, Buy, "99.50");
    let change = |limit| Amendment { limit: Some(price(limit)), ..Amendment::default() };
    assert!(matches!(market.engine.amend(buy, change("100.00")), Err(Error::Rejected(_))));
    market.engine.amend(buy, change("99.60")).unwrap();
    // The market comes to it, so it gets its own price and not the better one.
    market.quote("98.00", "99.00", 100);
    assert_eq!(market.fills(buy), [(10, "99.60".into(), None)]);
    assert_eq!(market.engine.quote(NOVA).unwrap().ask_size, 90);
    assert_eq!(market.engine.account(1).unwrap().fees, Money::ZERO);
}

#[test]
fn a_block_shares_every_trade_fairly() {
    let mut market = market();
    market.limit(3, Sell, 20, "100.00");
    let limit = Pricing::Limit(price("101.00"));
    let ids = market.block(Buy, limit, &[(1, 100), (2, 300)]).unwrap();
    let filled = |market: &Market| [ids[0], ids[1]].map(|id| market.order(id).filled);
    assert_eq!(filled(&market), [30, 90]);
    let fills = |id| market.fills(id).into_iter().map(|(qty, price, _)| (qty, price));
    let prices = ["100.00", "101.00"].map(String::from);
    assert!(fills(ids[0]).eq([5, 25].into_iter().zip(prices.clone())));
    assert!(fills(ids[1]).eq([15, 75].into_iter().zip(prices)));

    // It waits as one offer, so whoever comes trades with both.
    market.market(3, Sell, 40);
    assert_eq!(filled(&market), [40, 120]);
    // Nobody in the block can trade with it, not even with the part of someone else.
    let own = market.market(1, Sell, 10);
    assert_eq!(market.fills(own), [(10, "99.00".into(), None)]);
    // The other way round is the same: a block passes over what its own accounts offer.
    let own = market.limit(2, Sell, 10, "101.50");
    let taker = market.block(Buy, Pricing::Limit(price("101.50")), &[(1, 5), (2, 5)]).unwrap();
    assert_eq!((market.order(own).filled, market.order(taker[0]).filled), (0, 0));
    market.engine.cancel(own).unwrap();
    for id in taker {
        market.engine.cancel(id).unwrap();
    }
    // If one drops out, the other goes on alone.
    market.engine.cancel(ids[0]).unwrap();
    market.quote("100.00", "101.00", 1_000);
    assert_eq!(filled(&market), [40, 300]);
}

#[test]
fn a_block_gets_in_completely_or_not_at_all() {
    let mut market = market();
    let count = |market: &Market| (1..=3).map(|id| market.engine.orders(id).len()).sum::<usize>();
    // The second account cannot pay for this.
    let result = market.block(Buy, Pricing::Market, &[(1, 10), (2, 5_000)]);
    assert!(matches!(result, Err(Error::Conflict(reason)) if reason.contains("Ben")));
    let result = market.block(Buy, Pricing::Market, &[(1, 10), (1, 5)]);
    assert!(matches!(result, Err(Error::Invalid(_))));
    let result = market.block(Buy, Pricing::Market, &[(1, 10)]);
    assert!(matches!(result, Err(Error::Invalid(_))));
    assert_eq!(count(&market), 0);

    let mut request = market.request(0, Buy, 0, Pricing::Limit(price("101.00")));
    let shares = [(1, 60), (2, 50)];
    request.time_in_force = Fok;
    let ids = market.engine.place_block(&request, &shares).unwrap();
    assert!(ids.iter().all(|id| market.order(*id).status == Status::Canceled));
    // The same request again finds the same orders, and a different one is refused.
    assert_eq!(market.engine.place_block(&request, &shares), Ok(ids));
    let result = market.engine.place_block(&request, &[(1, 60), (2, 51)]);
    assert!(matches!(result, Err(Error::Conflict(_))));
    assert_eq!(count(&market), 2);

    let ids = market.block(Buy, Pricing::Market, &[(1, 90), (2, 60)]).unwrap();
    let filled: Vec<Qty> = ids.iter().map(|id| market.order(*id).filled).collect();
    assert_eq!(filled, [60, 40]);
    // The first one is done while the second still lacks one, which has to be canceled.
    market.quote("99.00", "101.00", 10);
    let ids = market.block(Buy, Pricing::Market, &[(1, 1), (2, 10)]).unwrap();
    let status: Vec<Status> = ids.iter().map(|id| market.order(*id).status).collect();
    assert_eq!(status, [Status::Filled, Status::Canceled]);
    assert!(matches!(market.engine.amend(3, Amendment::default()), Err(Error::Conflict(_))));
}

#[test]
fn hiding_and_waiting_need_an_order_that_can_wait() {
    let mut market = market();
    let good = market.request(1, Buy, 10, Pricing::Limit(price("95.00")));
    let bad = [
        OrderRequest { show_qty: Some(0), ..good.clone() },
        OrderRequest { show_qty: Some(10), ..good.clone() },
        OrderRequest { show_qty: Some(5), time_in_force: Ioc, ..good.clone() },
        OrderRequest { show_qty: Some(5), spread_seconds: Some(60), ..good.clone() },
        OrderRequest { wait_only: true, time_in_force: Fok, ..good.clone() },
        OrderRequest { wait_only: true, spread_seconds: Some(60), ..good.clone() },
        OrderRequest { wait_only: true, pricing: Pricing::Market, time_in_force: Ioc, ..good },
    ];
    for request in bad {
        let result = market.engine.place(request.clone());
        assert!(matches!(result, Err(Error::Invalid(_))), "{request:?}");
    }
}

// ---- The closing auction ----

fn crowd(side: Side, limit: Option<&str>, qty: Qty) -> CrowdOrder {
    CrowdOrder { side, limit: limit.map(price), qty }
}

impl Market {
    fn at_close(&mut self, account: AccountId, side: Side, qty: Qty, pricing: Pricing) -> OrderId {
        let mut request = self.request(account, side, qty, pricing);
        request.time_in_force = TimeInForce::Close;
        self.engine.place(request).unwrap().0
    }
}

#[test]
fn everyone_gets_the_same_price_at_the_close() {
    let mut market = market();
    let waits = market.limit(1, Buy, 50, "100.50");
    let any = market.at_close(2, Sell, 80, Pricing::Market);
    let picky = market.at_close(3, Buy, 40, Pricing::Limit(price("100.00")));
    let low = market.at_close(3, Buy, 40, Pricing::Limit(price("90.00")));
    assert!([any, picky, low].iter().all(|id| market.order(*id).status == Status::New));
    assert_eq!(market.levels(1)[0].len(), 2, "orders for the close are not in the book");
    let so_far = market.engine.auction_so_far(NOVA).unwrap();
    assert_eq!((so_far.price, so_far.qty), (price("100.00"), 80));

    market.engine.end_day();
    assert_eq!(market.engine.last_close(NOVA), Some(price("100.00")));
    assert_eq!(market.fills(waits), [(50, "100.00".into(), None)], "better than its own limit");
    assert_eq!(market.fills(any), [(80, "100.00".into(), None)]);
    assert_eq!(market.fills(picky), [(30, "100.00".into(), None)]);
    assert_eq!(market.order(picky).status, Status::Expired);
    assert_eq!(market.order(low).status, Status::Expired);
    // Nobody waited for the other, so both pay.
    assert_eq!(market.engine.account(1).unwrap().fees, money("5000.00").bps(5));
}

#[test]
fn others_take_part_in_the_auction_too() {
    let mut market = market();
    let many = vec![crowd(Buy, None, 500), crowd(Sell, Some("101.50"), 300)];
    market.engine.update_crowd(NOVA, many).unwrap();
    // 500 want to buy at any price. The market offers 100 at 101.00, and 300 more at 101.50.
    let sell = market.at_close(1, Sell, 50, Pricing::Limit(price("101.20")));
    let auction = market.engine.auction_so_far(NOVA).unwrap();
    assert_eq!((auction.buying, auction.selling, auction.qty), (500, 450, 450));
    market.engine.end_day();
    assert_eq!(market.fills(sell), [(50, "101.50".into(), None)]);
    let odd = vec![crowd(Buy, Some("100.005"), 1)];
    assert!(matches!(market.engine.update_crowd(NOVA, odd), Err(Error::Invalid(_))));
}

#[test]
fn a_block_shares_what_it_gets_at_the_close() {
    let mut market = market();
    let mut request = market.request(0, Buy, 0, Pricing::Market);
    request.time_in_force = TimeInForce::Close;
    let ids = market.engine.place_block(&request, &[(1, 100), (2, 300)]).unwrap();
    // Its own account sits out, because its order is younger.
    let own = market.at_close(2, Sell, 50, Pricing::Market);
    market.engine.update_crowd(NOVA, vec![crowd(Sell, None, 100)]).unwrap();
    market.engine.end_day();
    let filled: Vec<Qty> = ids.iter().map(|id| market.order(*id).filled).collect();
    assert_eq!(filled, [50, 150]);
    assert_eq!(market.order(own).filled, 0);
}

#[test]
fn an_order_for_any_closing_price_needs_enough_money_for_the_worst() {
    let mut market = market();
    // 980 at 101.00 is just affordable, but the closing price can be 3% higher.
    let qty = 980;
    let now = market.request(1, Buy, qty, Pricing::Limit(price("101.00")));
    let now = market.engine.place(now).unwrap().0;
    assert!(market.order(now).status.is_open());
    market.engine.cancel(now).unwrap();
    let close = market.at_close(2, Buy, qty, Pricing::Market);
    assert_eq!(market.order(close).status, Status::Rejected);

    // If prices rise before the close, it is checked again.
    let close = market.at_close(2, Buy, 950, Pricing::Market);
    assert_eq!(market.order(close).status, Status::New);
    market.quote("109.00", "111.00", 5_000);
    market.engine.end_day();
    assert_eq!(market.order(close).status, Status::Canceled);
    assert_eq!(market.engine.account(2).unwrap().cash, money("100000.00"));
}

#[test]
fn only_some_orders_can_wait_for_the_close() {
    let mut market = market();
    let limit = Pricing::Limit(price("100.00"));
    let stop = Pricing::Stop { stop: price("95.00"), limit: None };
    let good = market.request(1, Sell, 10, limit);
    let good = OrderRequest { time_in_force: TimeInForce::Close, ..good };
    let bad = [
        OrderRequest { pricing: stop, ..good.clone() },
        OrderRequest { show_qty: Some(5), ..good.clone() },
        OrderRequest { wait_only: true, ..good.clone() },
        OrderRequest { spread_seconds: Some(60), ..good.clone() },
    ];
    for request in bad {
        assert!(matches!(market.engine.place(request), Err(Error::Invalid(_))));
    }
    market.engine.place(good).unwrap();
}

/// Random orders from three accounts. Whatever they do, no money appears or disappears, the best
/// price always goes first, and no two orders that could trade are left waiting.
#[test]
fn a_busy_book_stays_fair() {
    let (mut matched, mut auctions) = (0, 0);
    for seed in 0..20 {
        fastrand::seed(seed);
        let mut market = market();
        let mut journal = market.engine.take_unsaved();
        let mut mid = 100_00;
        let mut blocks: Vec<Vec<OrderId>> = Vec::new();
        for step in 0..1_000 {
            market.engine.set_time(step * 1_000);
            let account = fastrand::u64(1..=3);
            let side = if fastrand::bool() { Buy } else { Sell };
            let at = Pricing::Limit(Price::from_cents(mid + fastrand::i64(-60..=60)));
            match fastrand::u32(0..11) {
                10 => {
                    let shares = [account, account % 3 + 1];
                    let shares = shares.map(|account| (account, fastrand::u64(1..=60)));
                    blocks.extend(market.block(side, at, &shares));
                }
                0..=5 => {
                    let pricing = if fastrand::u32(0..5) == 0 { Pricing::Market } else { at };
                    let mut request = market.request(account, side, fastrand::u64(1..=40), pricing);
                    match fastrand::u32(0..8) {
                        0 => request.time_in_force = Fok,
                        1 if pricing != Pricing::Market => request.spread_seconds = Some(30),
                        5 => request.time_in_force = TimeInForce::Close,
                        3 if pricing != Pricing::Market && request.qty > 7 => {
                            request.show_qty = Some(fastrand::u64(1..=7));
                        }
                        4 if pricing != Pricing::Market => request.wait_only = true,
                        2 if side == Sell && pricing != Pricing::Market => {
                            let stop = Price::from_cents(mid - 200 - fastrand::i64(0..100));
                            request.pricing =
                                Pricing::Stop { stop, limit: Some(Price::from_cents(mid - 300)) };
                        }
                        _ => {}
                    }
                    market.engine.place(request).unwrap();
                }
                6..=7 => {
                    let id = fastrand::u64(1..=u64::from(market.placed) + 1);
                    if fastrand::bool() {
                        let _ = market.engine.cancel(id);
                    } else {
                        let (qty, limit) = (Some(fastrand::u64(1..=60)), at.limit());
                        let change = Amendment { qty, limit, ..Amendment::default() };
                        let _ = market.engine.amend(id, change);
                    }
                }
                8 if fastrand::u32(0..4) == 0 => {
                    let some = |side| CrowdOrder { side, limit: None, qty: fastrand::u64(0..=90) };
                    let crowd = vec![some(Buy), some(Sell)];
                    market.engine.update_crowd(NOVA, crowd).unwrap();
                    market.engine.end_day();
                }
                8 => drop(market.engine.visit(NOVA, side, fastrand::u64(1..=50))),
                _ => {
                    mid = (mid + fastrand::i64(-40..=40)).clamp(50_00, 200_00);
                    let cents = |cents| Price::from_cents(cents).to_string();
                    market.quote(&cents(mid - 30), &cents(mid + 30), fastrand::u64(1..=80));
                }
            }

            let events = market.engine.take_unsaved();
            // In an auction all get the same price, within their limits, and nobody is on both sides.
            if let Some((close, most)) = events.iter().find_map(|recorded| match recorded.event {
                Event::AuctionHeld { price, qty, .. } => Some((price, qty)),
                _ => None,
            }) {
                auctions += 1;
                let (mut sides, mut bought, mut sold) = ([None; 4], 0, 0);
                for recorded in &events {
                    let Event::OrderFilled { order, qty, price, auction: true, .. } =
                        recorded.event
                    else {
                        continue;
                    };
                    let order = market.order(order);
                    let side = order.request.side;
                    assert!(price == close && order.pricing.accepts(side, price));
                    let seen = &mut sides[order.request.account as usize];
                    assert!(seen.replace(side).is_none_or(|before| before == side));
                    *(if side == Buy { &mut bought } else { &mut sold }) += qty;
                }
                assert!(bought <= most && sold <= most);
            }
            // Between accounts, exactly what one side sells the other side buys.
            let (mut units, mut value) = (0, 0);
            for recorded in &events {
                let Event::OrderFilled { order, qty, price, with: Some(with), .. } = recorded.event
                else {
                    continue;
                };
                matched += 1;
                let (one, two) = (&market.order(order).request, &market.order(with).request);
                assert!(one.account != two.account && one.side == two.side.opposite());
                units += qty as i64 * one.side.sign();
                value += qty as i64 * one.side.sign() * price.micros();
            }
            assert_eq!((units, value), (0, 0));
            for ids in &blocks {
                let orders = ids.iter().map(|id| market.order(*id));
                if orders.clone().all(|order| order.status.is_open()) {
                    let sum = |of: fn(&Order) -> Qty| orders.clone().map(of).sum::<Qty>() as f64;
                    let share = sum(|order| order.filled) / sum(|order| order.qty);
                    for order in orders {
                        assert!((order.filled as f64 - order.qty as f64 * share).abs() < 2.0);
                    }
                }
            }
            let text = serde_json::to_string(&events).unwrap();
            journal.extend(serde_json::from_str::<Vec<Recorded>>(&text).unwrap());

            for account in 1..=3 {
                let summary = market.engine.summary(account).unwrap();
                let profit = summary.realized + summary.unrealized - summary.account.fees;
                assert_eq!(summary.equity - summary.account.deposited, profit);
            }
            // The best buyer and the best seller can only cross if they are the same account.
            let ready = |side| {
                let open = (1..=3).flat_map(|account| market.engine.orders(account));
                let waits = open.filter(move |order| {
                    order.status.is_open()
                        && order.request.side == side
                        && matches!(order.pricing, Pricing::Limit(_))
                        && order.request.spread_seconds.is_none()
                        && order.request.block.is_none()
                        && order.request.time_in_force != TimeInForce::Close
                });
                waits.collect::<Vec<_>>()
            };
            for buy in ready(Buy) {
                for sell in ready(Sell) {
                    let cross = buy.pricing.limit() >= sell.pricing.limit();
                    assert!(
                        !cross || buy.request.account == sell.request.account,
                        "seed {seed}, step {step}"
                    );
                }
            }
        }
        let replayed = Engine::replay(journal);
        for account in 1..=3 {
            assert_eq!(replayed.account(account), market.engine.account(account));
            assert!(replayed.orders(account).eq(market.engine.orders(account)));
        }
    }
    assert!(matched > 1_000 && auctions > 100, "{matched} trades and {auctions} auctions");
}
