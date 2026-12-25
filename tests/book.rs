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

/// Random orders from three accounts. Whatever they do, no money appears or disappears, the best
/// price always goes first, and no two orders that could trade are left waiting.
#[test]
fn a_busy_book_stays_fair() {
    let mut matched = 0;
    for seed in 0..20 {
        fastrand::seed(seed);
        let mut market = market();
        let mut journal = market.engine.take_unsaved();
        let mut mid = 100_00;
        for step in 0..1_000 {
            market.engine.set_time(step * 1_000);
            let account = fastrand::u64(1..=3);
            let side = if fastrand::bool() { Buy } else { Sell };
            let at = Pricing::Limit(Price::from_cents(mid + fastrand::i64(-60..=60)));
            match fastrand::u32(0..10) {
                0..=5 => {
                    let pricing = if fastrand::u32(0..5) == 0 { Pricing::Market } else { at };
                    let mut request = market.request(account, side, fastrand::u64(1..=40), pricing);
                    match fastrand::u32(0..6) {
                        0 => request.time_in_force = Fok,
                        1 if pricing != Pricing::Market => request.spread_seconds = Some(30),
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
                8 => drop(market.engine.visit(NOVA, side, fastrand::u64(1..=50))),
                _ => {
                    mid = (mid + fastrand::i64(-40..=40)).clamp(50_00, 200_00);
                    let cents = |cents| Price::from_cents(cents).to_string();
                    market.quote(&cents(mid - 30), &cents(mid + 30), fastrand::u64(1..=80));
                }
            }

            let events = market.engine.take_unsaved();
            let mut sides = events.iter().filter_map(|recorded| match recorded.event {
                Event::OrderFilled { order, qty, price, with: Some(with), .. } => {
                    Some((order, with, qty, price))
                }
                _ => None,
            });
            while let Some((order, with, qty, price)) = sides.next() {
                matched += 1;
                assert_eq!(sides.next(), Some((with, order, qty, price)), "both sides, always");
                let (one, two) = (&market.order(order).request, &market.order(with).request);
                assert!(one.account != two.account && one.side == two.side.opposite());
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
    assert!(matched > 1_000, "only {matched} trades between accounts");
}
