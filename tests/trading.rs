//! The business rules, tested through the engine alone.

use urdu::domain::*;

const SYMBOL: &str = "NOVA";

fn money(text: &str) -> Money {
    text.parse().unwrap()
}

fn price(text: &str) -> Price {
    text.parse().unwrap()
}

fn qty(qty: Qty) -> Amendment {
    Amendment { qty: Some(qty), ..Amendment::default() }
}

fn limit(text: &str) -> Amendment {
    Amendment { limit: Some(price(text)), ..Amendment::default() }
}

fn stop(text: &str) -> Amendment {
    Amendment { stop: Some(price(text)), ..Amendment::default() }
}

struct Desk {
    engine: Engine,
    account: AccountId,
    placed: u32,
}

/// An account with 10,000.00, no short selling, no fees, and NOVA at 99.00 / 100.00 with 100 shares each side.
fn desk() -> Desk {
    desk_with(cash_only(), 0)
}

fn cash_only() -> Limits {
    Limits { short_selling: false, ..Limits::default() }
}

fn desk_with(limits: Limits, fee_bps: u32) -> Desk {
    let mut engine = Engine::default();
    engine.start(Date::new(2027, 1, 4)).unwrap();
    let nova = Instrument {
        symbol: SYMBOL.into(),
        name: "Nova Energy".into(),
        tick: Price::from_cents(1),
        multiplier: 1,
        fee: Fee::Bps(fee_bps),
        product: Product::Stock,
    };
    engine.list(nova).unwrap();
    let account = engine.open_account("Test", money("10000"), limits).unwrap();
    let mut desk = Desk { engine, account, placed: 0 };
    desk.quote("99.00", "100.00", 100);
    desk
}

impl Desk {
    fn quote(&mut self, bid: &str, ask: &str, size: Qty) {
        self.engine
            .update_quote(Quote {
                symbol: SYMBOL.into(),
                bid: price(bid),
                ask: price(ask),
                bid_size: size,
                ask_size: size,
            })
            .unwrap();
    }

    fn request(
        &mut self,
        side: Side,
        qty: Qty,
        pricing: Pricing,
        tif: TimeInForce,
    ) -> OrderRequest {
        self.placed += 1;
        OrderRequest {
            account: self.account,
            client_order_id: format!("order-{}", self.placed),
            symbol: SYMBOL.into(),
            side,
            pricing,
            qty,
            time_in_force: tif,
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: None,
        }
    }

    fn limit(&mut self, side: Side, qty: Qty, at: &str, tif: TimeInForce) -> OrderId {
        let request = self.request(side, qty, Pricing::Limit(price(at)), tif);
        self.engine.place(request).unwrap().0
    }

    fn stop(&mut self, side: Side, qty: Qty, at: &str, limit: Option<&str>) -> OrderId {
        let pricing = Pricing::Stop { stop: price(at), limit: limit.map(price) };
        let request = self.request(side, qty, pricing, Gtc);
        self.engine.place(request).unwrap().0
    }

    fn market(&mut self, side: Side, qty: Qty) -> OrderId {
        let request = self.request(side, qty, Pricing::Market, TimeInForce::Ioc);
        self.engine.place(request).unwrap().0
    }

    fn order(&self, id: OrderId) -> &Order {
        self.engine.order(id).unwrap()
    }

    fn summary(&self) -> AccountSummary {
        self.engine.summary(self.account).unwrap()
    }

    #[track_caller]
    fn assert_rejected(&self, id: OrderId, reason: &str) {
        let order = self.order(id);
        assert_eq!(order.status, Status::Rejected);
        let actual = order.reason.as_deref().unwrap();
        assert!(actual.contains(reason), "{actual:?} does not mention {reason:?}");
        assert_eq!(order.filled, 0);
    }
}

use Side::{Buy, Sell};
use TimeInForce::{Day, Fok, Gtc, Ioc};

// ---- Trading ----

#[test]
fn a_market_order_trades_at_the_quote() {
    let mut desk = desk();
    let buy = desk.market(Buy, 10);
    assert_eq!(desk.order(buy).status, Status::Filled);
    assert_eq!(desk.order(buy).filled_value, money("1000"));

    let sell = desk.market(Sell, 10);
    assert_eq!(desk.order(sell).filled_value, money("990"));
    assert_eq!(desk.summary().account.cash, money("9990"));
}

#[test]
fn a_limit_order_waits_for_its_price_and_gets_the_better_one() {
    let mut desk = desk();
    let id = desk.limit(Buy, 10, "95.00", Gtc);
    assert_eq!(desk.order(id).status, Status::New);
    desk.quote("94.50", "95.01", 100);
    assert_eq!(desk.order(id).status, Status::New);
    desk.quote("93.00", "94.00", 100);
    assert_eq!(desk.order(id).status, Status::Filled);
    assert_eq!(desk.order(id).filled_value, money("940"));
    assert_eq!(desk.summary().reserved, Money::ZERO);
}

#[test]
fn a_large_order_fills_in_parts_as_shares_become_available() {
    let mut desk = desk();
    desk.quote("9.00", "10.00", 100);
    let id = desk.limit(Buy, 250, "10.00", Gtc);
    assert_eq!((desk.order(id).status, desk.order(id).filled), (Status::PartiallyFilled, 100));
    desk.quote("8.00", "9.00", 100);
    assert_eq!(desk.order(id).filled, 200);
    desk.quote("8.00", "9.00", 100);
    assert_eq!(desk.order(id).status, Status::Filled);
    assert_eq!(desk.order(id).filled_value, money("2350"));
}

#[test]
fn immediate_or_cancel_and_fill_or_kill_never_wait() {
    let mut desk = desk();
    desk.quote("9.00", "10.00", 100);
    let kill = desk.limit(Buy, 101, "10.00", Fok);
    assert_eq!((desk.order(kill).status, desk.order(kill).filled), (Status::Canceled, 0));
    let partial = desk.limit(Buy, 150, "10.00", Ioc);
    assert_eq!((desk.order(partial).status, desk.order(partial).filled), (Status::Canceled, 100));
    let missed = desk.limit(Buy, 1, "9.50", Ioc);
    assert_eq!((desk.order(missed).status, desk.order(missed).filled), (Status::Canceled, 0));
    desk.quote("9.00", "10.00", 100);
    let whole = desk.limit(Buy, 100, "10.00", Fok);
    assert_eq!(desk.order(whole).status, Status::Filled);
}

#[test]
fn the_best_price_trades_first_then_the_oldest_order() {
    let mut desk = desk();
    let low = desk.limit(Buy, 10, "95.00", Gtc);
    let first = desk.limit(Buy, 10, "96.00", Gtc);
    let second = desk.limit(Buy, 10, "96.00", Gtc);
    desk.quote("93.00", "94.00", 15);
    let filled = |desk: &Desk, id| desk.order(id).filled;
    assert_eq!((filled(&desk, first), filled(&desk, second), filled(&desk, low)), (10, 5, 0));
}

#[test]
fn ending_the_day_expires_day_orders_only() {
    let mut desk = desk();
    let day = desk.limit(Buy, 1, "95.00", Day);
    let gtc = desk.limit(Buy, 1, "95.00", Gtc);
    assert_eq!(desk.engine.end_day(), Date::new(2027, 1, 5));
    assert_eq!(desk.order(day).status, Status::Expired);
    assert_eq!(desk.order(gtc).status, Status::New);
}

// ---- Stop orders ----

#[test]
fn a_sell_stop_waits_for_the_fall_then_sells_at_the_market() {
    let mut desk = desk();
    desk.market(Buy, 50);
    let id = desk.stop(Sell, 50, "95.00", None);
    desk.quote("95.01", "96.00", 100);
    assert_eq!((desk.order(id).status, desk.order(id).is_triggered()), (Status::New, false));
    // The price jumps past the stop, so it sells at the market price and not at the stop price.
    desk.quote("90.00", "91.00", 30);
    assert_eq!((desk.order(id).filled, desk.order(id).is_triggered()), (30, true));
    // Once triggered it keeps selling, even if the price recovers.
    desk.quote("97.00", "98.00", 30);
    assert_eq!(desk.order(id).status, Status::Filled);
    assert_eq!(desk.order(id).filled_value, money("4640"));
}

#[test]
fn a_stop_limit_never_sells_below_its_limit() {
    let mut desk = desk();
    desk.market(Buy, 10);
    let id = desk.stop(Sell, 10, "95.00", Some("94.00"));
    desk.quote("90.00", "91.00", 100);
    assert_eq!((desk.order(id).filled, desk.order(id).is_triggered()), (0, true));
    desk.quote("94.00", "95.00", 100);
    assert_eq!(desk.order(id).filled_value, money("940"));
}

#[test]
fn a_buy_stop_reserves_its_limit_and_buys_on_the_rise() {
    let mut desk = desk();
    let id = desk.stop(Buy, 10, "105.00", Some("106.00"));
    assert_eq!(desk.summary().reserved, money("1060"));
    desk.quote("103.00", "104.99", 100);
    assert_eq!(desk.order(id).filled, 0);
    desk.quote("104.00", "105.00", 100);
    assert_eq!(desk.order(id).filled_value, money("1050"));
    assert_eq!(desk.summary().reserved, Money::ZERO);
}

#[test]
fn stop_orders_that_make_no_sense_are_refused() {
    let mut desk = desk();
    desk.market(Buy, 10);
    let passed = desk.stop(Sell, 10, "99.00", None);
    desk.assert_rejected(passed, "already past the stop price of 99.00");
    let far = desk.stop(Sell, 10, "90.00", Some("80.00"));
    desk.assert_rejected(far, "too far from the stop price of 90.00");

    let pricing =
        |stop, limit: Option<&str>| Pricing::Stop { stop: price(stop), limit: limit.map(price) };
    for (side, pricing, tif) in [
        (Buy, pricing("105.00", None), Gtc),
        (Buy, pricing("105.00", Some("104.00")), Gtc),
        (Sell, pricing("95.00", Some("96.00")), Gtc),
        (Sell, pricing("95.00", None), Ioc),
    ] {
        let request = desk.request(side, 1, pricing, tif);
        assert!(matches!(desk.engine.place(request), Err(Error::Invalid(_))));
    }
}

#[test]
fn a_stop_price_can_be_moved_until_it_is_reached() {
    let mut desk = desk();
    desk.market(Buy, 10);
    let id = desk.stop(Sell, 10, "90.00", None);
    desk.engine.amend(id, stop("95.00")).unwrap();
    assert!(matches!(desk.engine.amend(id, stop("99.00")), Err(Error::Rejected(_))));
    assert_eq!(desk.order(id).stop, Some(price("95.00")));
    desk.quote("94.00", "96.00", 4);
    assert_eq!(desk.order(id).filled, 4);
    assert!(matches!(desk.engine.amend(id, stop("80.00")), Err(Error::Conflict(_))));
    assert!(matches!(desk.engine.amend(id, limit("95.00")), Err(Error::Invalid(_))));
    desk.engine.amend(id, qty(8)).unwrap();
    assert_eq!(desk.order(id).remaining(), 4);
}

#[test]
fn shares_in_a_stop_order_cannot_be_sold_twice() {
    let mut desk = desk();
    desk.market(Buy, 10);
    desk.stop(Sell, 10, "90.00", None);
    let second = desk.market(Sell, 1);
    desk.assert_rejected(second, "not enough to sell");
}

// ---- Exits ----

fn exit(target: Option<&str>, stop: Option<&str>, trail: Option<&str>) -> Exit {
    Exit { target: target.map(price), stop: stop.map(price), trail: trail.map(price) }
}

impl Desk {
    fn exit(&mut self, side: Side, qty: Qty, exit: Exit) -> OrderId {
        let request = self.request(side, qty, Pricing::Exit(exit), Gtc);
        self.engine.place(request).unwrap().0
    }

    fn position(&self) -> i64 {
        self.engine.account(self.account).unwrap().position_qty(SYMBOL)
    }
}

#[test]
fn an_exit_takes_the_profit_or_stops_the_loss_but_never_both() {
    for (bid, ask, value) in [("111.00", "112.00", "1110"), ("89.00", "90.00", "890")] {
        let mut desk = desk();
        desk.market(Buy, 10);
        let id = desk.exit(Sell, 10, exit(Some("110.00"), Some("90.00"), None));
        desk.quote("100.00", "101.00", 100);
        assert_eq!(desk.order(id).status, Status::New);
        desk.quote(bid, ask, 100);
        assert_eq!(desk.order(id).filled_value, money(value));
        assert_eq!(desk.position(), 0);
        desk.quote("50.00", "51.00", 100);
        desk.quote("150.00", "151.00", 100);
        assert_eq!(desk.position(), 0);
    }
}

#[test]
fn a_trailing_stop_follows_profits_and_never_moves_back() {
    let mut desk = desk();
    desk.market(Buy, 10);
    let id = desk.exit(Sell, 10, exit(None, None, Some("5.00")));
    assert_eq!(desk.order(id).stop, Some(price("94.00")));
    desk.quote("120.00", "121.00", 100);
    desk.quote("116.00", "117.00", 100);
    assert_eq!(desk.order(id).stop, Some(price("115.00")));
    desk.quote("114.50", "115.50", 100);
    assert_eq!(desk.order(id).filled_value, money("1145"));
}

#[test]
fn an_exit_can_come_with_the_order_and_grows_as_it_fills() {
    let mut desk = desk();
    desk.quote("99.00", "100.00", 4);
    let request = OrderRequest {
        exit: Some(exit(Some("110.00"), Some("95.00"), None)),
        ..desk.request(Buy, 10, Pricing::Limit(price("100.00")), Gtc)
    };
    let parent = desk.engine.place(request).unwrap().0;
    let child = desk.engine.orders(desk.account).next().unwrap().clone();
    assert_eq!((child.request.parent, child.qty, child.status), (Some(parent), 4, Status::New));
    desk.quote("99.00", "100.00", 6);
    assert_eq!((desk.order(child.id).qty, desk.position()), (10, 10));
    // Only four can be sold at first, but the rest follows.
    desk.quote("94.00", "95.50", 4);
    assert_eq!(desk.position(), 6);
    desk.quote("96.00", "97.00", 100);
    assert_eq!((desk.position(), desk.order(child.id).status), (0, Status::Filled));
}

#[test]
fn an_exit_never_opens_a_position_of_its_own() {
    let mut desk = desk_with(Limits::default(), 0);
    let early = desk.exit(Sell, 1, exit(None, Some("90.00"), None));
    desk.assert_rejected(early, "0 can be closed");
    desk.market(Buy, 10);
    let first = desk.exit(Sell, 10, exit(None, Some("90.00"), None));
    let second = desk.exit(Sell, 1, exit(None, Some("90.00"), None));
    desk.assert_rejected(second, "0 can be closed");
    // Selling some by hand leaves only the rest for the exit.
    desk.market(Sell, 6);
    desk.quote("80.00", "81.00", 100);
    assert_eq!((desk.order(first).filled, desk.position()), (4, 0));
    assert_eq!(desk.order(first).status, Status::Canceled);
}

#[test]
fn a_short_position_can_have_an_exit_too() {
    let mut desk = desk_with(Limits::default(), 0);
    let request = OrderRequest {
        exit: Some(exit(Some("80.00"), None, Some("5.00"))),
        ..desk.request(Sell, 10, Pricing::Market, Ioc)
    };
    desk.engine.place(request).unwrap();
    let id = desk.engine.orders(desk.account).next().unwrap().id;
    assert_eq!(desk.order(id).stop, Some(price("105.00")));
    desk.quote("89.00", "90.00", 100);
    assert_eq!(desk.order(id).stop, Some(price("95.00")));
    desk.quote("95.00", "96.00", 100);
    assert_eq!((desk.position(), desk.summary().realized), (0, money("30")));
}

#[test]
fn exits_on_the_wrong_side_are_refused() {
    let mut desk = desk();
    let bad = [
        exit(None, None, None),
        exit(Some("90.00"), Some("95.00"), None),
        exit(Some("99.00"), None, None),
        exit(None, Some("101.00"), None),
        exit(None, None, Some("0")),
    ];
    for exit in bad {
        let request = OrderRequest {
            exit: Some(exit),
            ..desk.request(Buy, 1, Pricing::Limit(price("100.00")), Gtc)
        };
        assert!(matches!(desk.engine.place(request), Err(Error::Invalid(_))), "{exit:?}");
    }
}

// ---- Cancel and amend ----

#[test]
fn canceling_releases_the_cash_and_only_works_once() {
    let mut desk = desk();
    let id = desk.limit(Buy, 100, "90.00", Gtc);
    assert_eq!(desk.summary().buying_power, money("1000"));
    desk.engine.cancel(id).unwrap();
    assert_eq!(desk.summary().buying_power, money("10000"));
    assert!(matches!(desk.engine.cancel(id), Err(Error::Conflict(_))));
    desk.quote("50.00", "51.00", 100);
    assert_eq!(desk.order(id).filled, 0);
}

#[test]
fn amending_to_a_marketable_price_trades() {
    let mut desk = desk();
    let id = desk.limit(Buy, 10, "95.00", Gtc);
    desk.engine.amend(id, limit("100.00")).unwrap();
    assert_eq!(desk.order(id).status, Status::Filled);
}

#[test]
fn a_refused_amendment_leaves_the_order_unchanged() {
    let mut desk = desk();
    let id = desk.limit(Buy, 100, "90.00", Gtc);
    let before = desk.order(id).clone();
    let result = desk.engine.amend(id, qty(112));
    assert!(matches!(result, Err(Error::Rejected(Rejection::Funds { .. }))), "{result:?}");
    assert_eq!(*desk.order(id), before);
    // The order's own reservation does not count against it.
    desk.engine.amend(id, qty(111)).unwrap();
}

#[test]
fn an_amendment_cannot_go_below_what_is_filled() {
    let mut desk = desk();
    desk.quote("9.00", "10.00", 40);
    let id = desk.limit(Buy, 100, "10.00", Gtc);
    assert_eq!(desk.order(id).filled, 40);
    assert!(matches!(desk.engine.amend(id, qty(40)), Err(Error::Invalid(_))));
    desk.engine.amend(id, qty(41)).unwrap();
    assert_eq!(desk.order(id).remaining(), 1);
}

#[test]
fn only_asking_for_less_keeps_the_place_in_the_queue() {
    for (new_qty, expected) in [(9, (9, 1)), (11, (0, 10))] {
        let mut desk = desk();
        let first = desk.limit(Buy, 10, "95.00", Gtc);
        let second = desk.limit(Buy, 10, "95.00", Gtc);
        desk.engine.amend(first, qty(new_qty)).unwrap();
        desk.quote("93.00", "94.00", 10);
        assert_eq!((desk.order(first).filled, desk.order(second).filled), expected);
    }
}

// ---- Risk ----

#[test]
fn open_orders_cannot_spend_the_same_cash_twice() {
    let mut desk = desk();
    desk.limit(Buy, 60, "90.00", Gtc);
    let second = desk.limit(Buy, 60, "90.00", Gtc);
    desk.assert_rejected(second, "not enough funds");
}

#[test]
fn only_shares_that_are_held_and_free_can_be_sold() {
    let mut desk = desk();
    let short = desk.market(Sell, 1);
    desk.assert_rejected(short, "not enough to sell");
    desk.market(Buy, 10);
    desk.limit(Sell, 6, "110.00", Gtc);
    let second = desk.limit(Sell, 5, "110.00", Gtc);
    desk.assert_rejected(second, "not enough to sell");
}

#[test]
fn prices_far_past_the_market_are_refused_but_patient_ones_are_not() {
    let mut desk = desk();
    let typo = desk.limit(Buy, 1, "110.01", Gtc);
    desk.assert_rejected(typo, "too far from the market");
    let edge = desk.limit(Buy, 1, "110.00", Gtc);
    assert_eq!(desk.order(edge).filled_value, money("100"));
    let patient = desk.limit(Buy, 1, "1.00", Gtc);
    assert_eq!(desk.order(patient).status, Status::New);
    let cheap = desk.limit(Sell, 1, "89.09", Gtc);
    desk.assert_rejected(cheap, "too far from the market");
}

#[test]
fn size_limits_apply() {
    let limits = Limits {
        max_order_qty: 50,
        max_order_value: money("3000"),
        max_position: 40,
        ..cash_only()
    };
    let mut desk = desk_with(limits, 0);
    let too_many = desk.market(Buy, 51);
    desk.assert_rejected(too_many, "order limit of 50");
    let too_big = desk.market(Buy, 31);
    desk.assert_rejected(too_big, "order value 3100.00");
    desk.limit(Buy, 30, "90.00", Gtc);
    let position = desk.market(Buy, 11);
    desk.assert_rejected(position, "position to 41, over");
}

#[test]
fn halting_cancels_open_orders_and_blocks_new_ones() {
    let mut desk = desk();
    let open = desk.limit(Buy, 1, "95.00", Gtc);
    desk.engine.halt(desk.account, "lunch").unwrap();
    assert_eq!(desk.order(open).status, Status::Canceled);
    let blocked = desk.market(Buy, 1);
    desk.assert_rejected(blocked, "halted on this account: lunch");
    desk.engine.resume(desk.account).unwrap();
    let after = desk.market(Buy, 1);
    assert_eq!(desk.order(after).status, Status::Filled);
}

fn with_loss_limit(limit: &str) -> Desk {
    let limits = Limits { max_daily_loss: Some(money(limit)), ..Limits::default() };
    desk_with(limits, 0)
}

#[test]
fn losing_too_much_in_a_day_stops_everything_but_closing() {
    let mut desk = with_loss_limit("250.00");
    desk.market(Buy, 50);
    let (buy, sell) = (desk.limit(Buy, 10, "90.00", Gtc), desk.limit(Sell, 10, "120.00", Gtc));
    let exit = Pricing::Exit(Exit { stop: Some(price("80.00")), ..Exit::default() });
    let request = desk.request(Sell, 40, exit, Gtc);
    let exit = desk.engine.place(request).unwrap().0;

    desk.quote("95.01", "96.01", 1_000);
    desk.engine.enforce_loss_limits();
    assert_eq!(desk.engine.account(1).unwrap().stopped, None);
    desk.quote("95.00", "96.00", 1_000);
    desk.engine.enforce_loss_limits();
    assert_eq!([buy, sell].map(|id| desk.order(id).status), [Status::Canceled; 2]);
    assert_eq!(desk.order(exit).status, Status::New, "protection stays");

    // Nothing that opens a position, or that could do so later.
    let more = desk.market(Buy, 1);
    desk.assert_rejected(
        more,
        "stopped for today: it lost 250.00, and the limit for a day is 250.00",
    );
    let too_many = desk.market(Sell, 51);
    desk.assert_rejected(too_many, "stopped for today");
    let waits = desk.limit(Sell, 10, "97.00", Gtc);
    desk.assert_rejected(waits, "stopped for today");
    // Neither resuming nor a higher limit helps today.
    desk.engine.resume(desk.account).unwrap();
    desk.engine.set_loss_limit(desk.account, Period::Day, Some(money("9000.00"))).unwrap();
    let still = desk.market(Buy, 1);
    desk.assert_rejected(still, "stopped for today");

    let close = desk.market(Sell, 50);
    assert_eq!(desk.order(close).status, Status::Filled);
    assert_eq!(desk.summary().positions[0].qty, 0);
    assert_eq!(desk.order(exit).status, Status::Canceled, "there is nothing left to protect");
    // The day counts from the last evening, so tomorrow starts at zero.
    assert_eq!(desk.engine.profit_this(Period::Day, desk.account), Ok(money("-250.00")));
    desk.engine.end_day();
    assert_eq!(desk.engine.profit_this(Period::Day, desk.account), Ok(Money::ZERO));
    let next = desk.market(Buy, 1);
    assert_eq!(desk.order(next).status, Status::Filled);
}

#[test]
fn a_loss_from_trading_costs_stops_the_very_next_order() {
    let mut desk = with_loss_limit("50.00");
    desk.market(Buy, 50);
    let next = desk.market(Buy, 50);
    desk.assert_rejected(next, "stopped for today");
}

#[test]
fn halting_a_stopped_account_cancels_its_exits_too() {
    let mut desk = with_loss_limit("50.00");
    let exit = Exit { stop: Some(price("80.00")), ..Exit::default() };
    let mut request = desk.request(Buy, 50, Pricing::Market, Ioc);
    request.exit = Some(exit);
    desk.engine.place(request).unwrap();
    desk.engine.enforce_loss_limits();
    desk.engine.halt(desk.account, "").unwrap();
    assert!(desk.engine.orders(desk.account).all(|order| !order.status.is_open()));
    let close = desk.market(Sell, 50);
    desk.assert_rejected(close, "halted");
    desk.engine.resume(desk.account).unwrap();
    let close = desk.market(Sell, 50);
    assert_eq!(desk.order(close).status, Status::Filled);
}

#[test]
fn a_loss_limit_can_be_changed_and_has_to_make_sense() {
    let mut desk = desk();
    for bad in ["0.00", "-5.00", "99999999999.00"] {
        let result = desk.engine.set_loss_limit(desk.account, Period::Day, Some(money(bad)));
        assert!(matches!(result, Err(Error::Invalid(_))), "{bad}");
    }
    desk.market(Buy, 100);
    // It has lost 100.00 already, so a limit below that counts at once.
    desk.engine.set_loss_limit(desk.account, Period::Day, Some(money("100.01"))).unwrap();
    assert_eq!(desk.engine.account(1).unwrap().stopped, None);
    desk.engine.set_loss_limit(desk.account, Period::Day, Some(money("80.00"))).unwrap();
    assert!(desk.engine.account(1).unwrap().stopped.is_some());
    desk.engine.end_day();
    desk.engine.set_loss_limit(desk.account, Period::Day, None).unwrap();
    assert_eq!(desk.engine.account(1).unwrap().limits.max_daily_loss, None);
}

#[test]
fn a_loss_that_grows_every_day_stops_the_account_for_the_week() {
    let limits = Limits {
        max_daily_loss: Some(money("250.00")),
        max_weekly_loss: Some(money("400.00")),
        ..Limits::default()
    };
    let mut desk = desk_with(limits, 0);
    // From Monday to Tuesday.
    desk.engine.end_day();
    let stopped =
        |desk: &Desk| desk.engine.account(1).unwrap().stopped.as_ref().map(|stop| stop.period);
    let quote = |desk: &mut Desk, bid: &str, ask: &str| {
        desk.quote(bid, ask, 1_000);
        desk.engine.enforce_loss_limits();
    };
    // 200.00 is fine for a day.
    desk.market(Buy, 50);
    quote(&mut desk, "96.00", "97.00");
    assert_eq!(stopped(&desk), None);
    desk.engine.end_day();
    // Wednesday: 199.50 more is still fine, and then the week is full before the day is.
    quote(&mut desk, "92.01", "93.01");
    assert_eq!(stopped(&desk), None);
    quote(&mut desk, "92.00", "93.00");
    assert_eq!(stopped(&desk), Some(Period::Week));
    let next = desk.market(Buy, 1);
    desk.assert_rejected(
        next,
        "stopped for this week: it lost 400.00, and the limit for a week is 400.00",
    );
    // Neither the next days nor a higher limit help.
    desk.engine.set_loss_limit(desk.account, Period::Week, None).unwrap();
    for _ in 0..2 {
        desk.engine.end_day();
        let still = desk.market(Buy, 1);
        desk.assert_rejected(still, "stopped for this week");
    }
    let close = desk.market(Sell, 20);
    assert_eq!(desk.order(close).status, Status::Filled);
    assert_eq!(desk.engine.profit_this(Period::Week, 1), Ok(money("-400.00")));
    // Monday.
    desk.engine.end_day();
    assert_eq!((desk.engine.date().weekday(), stopped(&desk)), (0, None));
    assert_eq!(desk.engine.profit_this(Period::Week, 1), Ok(Money::ZERO));
    let next = desk.market(Buy, 1);
    assert_eq!(desk.order(next).status, Status::Filled);
}

#[test]
fn a_stop_for_the_day_can_become_one_for_the_week() {
    let limits = Limits {
        max_daily_loss: Some(money("100.00")),
        max_weekly_loss: Some(money("200.00")),
        ..Limits::default()
    };
    let mut desk = desk_with(limits, 0);
    // From Monday to Tuesday.
    desk.engine.end_day();
    desk.market(Buy, 50);
    for (bid, ask, period) in [("98.00", "99.00", Period::Day), ("96.00", "97.00", Period::Week)] {
        desk.quote(bid, ask, 1_000);
        desk.engine.enforce_loss_limits();
        assert_eq!(desk.engine.account(1).unwrap().stopped.as_ref().unwrap().period, period);
    }
    desk.engine.end_day();
    let next = desk.market(Buy, 1);
    desk.assert_rejected(next, "stopped for this week");
}

// ---- Account rules ----

#[test]
fn a_banned_product_can_only_be_closed() {
    let mut desk = desk();
    desk.market(Buy, 20);
    let waiting = desk.limit(Buy, 5, "95.00", Gtc);
    let target = Pricing::Exit(Exit { target: Some(price("120.00")), ..Exit::default() });
    let request = desk.request(Sell, 5, target, Gtc);
    let exit = desk.engine.place(request).unwrap().0;
    let ban = |desk: &mut Desk, symbol: &str| {
        desk.engine.set_rules(desk.account, [symbol.to_owned()].into(), None)
    };
    assert!(matches!(ban(&mut desk, "NOPE"), Err(Error::Invalid(_))));
    ban(&mut desk, SYMBOL).unwrap();
    assert_eq!(desk.order(waiting).status, Status::Canceled);
    assert!(desk.order(exit).status.is_open());

    let buy = desk.market(Buy, 1);
    desk.assert_rejected(buy, "may not trade");
    // It could turn into a short position if something else closes the shares first.
    let later = desk.limit(Sell, 5, "110.00", Gtc);
    desk.assert_rejected(later, "may not trade");
    let close = desk.market(Sell, 15);
    assert_eq!(desk.order(close).status, Status::Filled);
    desk.engine.set_rules(desk.account, Default::default(), None).unwrap();
    let buy = desk.market(Buy, 1);
    assert_eq!(desk.order(buy).status, Status::Filled);
}

#[test]
fn only_so_much_goes_into_one_share() {
    // The account has 10,000.00, and a share costs 100.00.
    let mut desk = desk();
    for bad in [0, 101] {
        let result = desk.engine.set_rules(desk.account, Default::default(), Some(bad));
        assert!(matches!(result, Err(Error::Invalid(_))));
    }
    desk.engine.set_rules(desk.account, Default::default(), Some(20)).unwrap();
    let too_much = desk.market(Buy, 21);
    desk.assert_rejected(too_much, "20% of the account");
    desk.market(Buy, 10);
    // What waits counts, too.
    let waiting = desk.limit(Buy, 9, "99.00", Gtc);
    assert!(desk.order(waiting).status.is_open());
    let too_much = desk.market(Buy, 2);
    desk.assert_rejected(too_much, "over the limit");
    desk.engine.cancel(waiting).unwrap();
    // If the price rises past the limit, nothing is sold, and closing is fine.
    desk.quote("300.00", "301.00", 100);
    let more = desk.market(Buy, 1);
    desk.assert_rejected(more, "over the limit");
    let less = desk.market(Sell, 1);
    assert_eq!(desk.order(less).status, Status::Filled);
}

// ---- Requests ----

#[test]
fn sending_the_same_request_twice_places_one_order() {
    let mut desk = desk();
    let request = desk.request(Buy, 10, Pricing::Market, Ioc);
    let (id, is_new) = desk.engine.place(request.clone()).unwrap();
    assert!(is_new);
    assert_eq!(desk.engine.place(request.clone()).unwrap(), (id, false));
    assert_eq!(desk.summary().positions[0].qty, 10);
    let different = OrderRequest { qty: 11, ..request };
    assert!(matches!(desk.engine.place(different), Err(Error::Conflict(_))));
}

#[test]
fn malformed_requests_are_not_recorded() {
    let mut desk = desk();
    desk.engine.take_unsaved();
    let good = desk.request(Buy, 1, Pricing::Limit(price("95")), Gtc);
    let bad = [
        OrderRequest { qty: 0, ..good.clone() },
        OrderRequest { client_order_id: "".into(), ..good.clone() },
        OrderRequest { pricing: Pricing::Limit(price("0")), ..good.clone() },
        OrderRequest { pricing: Pricing::Limit(price("-1")), ..good.clone() },
        OrderRequest { pricing: Pricing::Market, ..good.clone() },
        OrderRequest { symbol: "NOPE".into(), ..good.clone() },
        OrderRequest { account: 99, ..good },
    ];
    for request in bad {
        assert!(desk.engine.place(request.clone()).is_err(), "{request:?}");
    }
    assert!(desk.engine.take_unsaved().is_empty());
}

// ---- Profit, loss and fees ----

#[test]
fn profit_uses_the_average_cost() {
    let mut desk = desk();
    desk.market(Buy, 10);
    desk.quote("109.00", "110.00", 100);
    desk.market(Buy, 10);
    desk.quote("120.00", "121.00", 100);
    desk.market(Sell, 5);
    let summary = desk.summary();
    assert_eq!(summary.realized, money("75"));
    assert_eq!(summary.unrealized, money("225"));
    assert_eq!(summary.equity, money("10300"));
}

#[test]
fn filling_in_parts_costs_the_same_fee_as_filling_at_once() {
    let mut desk = desk_with(cash_only(), 5);
    desk.quote("9.00", "10.00", 1);
    let id = desk.limit(Buy, 7, "10.00", Gtc);
    for _ in 0..6 {
        desk.quote("9.00", "10.00", 1);
    }
    assert_eq!(desk.order(id).status, Status::Filled);
    assert_eq!(desk.order(id).fees, money("70").bps(5));
    assert_eq!(desk.summary().account.cash, money("9929.96"));
}

#[test]
fn a_spread_order_trades_piece_by_piece() {
    let mut desk = desk_with(cash_only(), 0);
    desk.quote("9.99", "10.00", 1_000);
    let limit = Pricing::Limit(price("10.10"));
    let mut request = desk.request(Buy, 100, limit, Gtc);
    request.spread_seconds = Some(100);
    let id = desk.engine.place(request.clone()).unwrap().0;
    assert_eq!(desk.order(id).filled, 5, "the first of 20 pieces trades at once");
    desk.quote("9.99", "10.00", 1_000);
    assert_eq!(desk.order(id).filled, 5, "the next piece is not due yet");

    desk.engine.set_time(10_000);
    desk.quote("10.01", "10.02", 1_000);
    assert_eq!(desk.order(id).filled, 15);
    // Too expensive, so this piece has to wait.
    desk.engine.set_time(50_000);
    desk.quote("10.49", "10.50", 1_000);
    assert_eq!(desk.order(id).filled, 15);
    desk.quote("10.01", "10.02", 1_000);
    assert_eq!(desk.order(id).filled, 55);
    desk.engine.set_time(500_000);
    desk.quote("9.95", "9.96", 1_000);
    assert_eq!(desk.order(id).status, Status::Filled);
    // 50 shares cost 0.02 more than at the start, and 45 cost 0.04 less.
    let instrument = desk.engine.instrument(SYMBOL).unwrap();
    assert_eq!(desk.order(id).slippage(instrument), Some(money("-0.80")));

    // The whole order counts from the start, so the same shares cannot be sold twice.
    let mut request = desk.request(Sell, 80, Pricing::Limit(price("9.90")), Gtc);
    request.spread_seconds = Some(100);
    desk.engine.place(request).unwrap();
    let second = desk.limit(Sell, 30, "9.90", Gtc);
    assert_eq!(desk.order(second).status, Status::Rejected);

    for (pricing, tif, seconds) in
        [(limit, Ioc, 60), (Pricing::Market, Ioc, 60), (Pricing::Market, Day, 60), (limit, Day, 1)]
    {
        let mut request = desk.request(Buy, 100, pricing, tif);
        request.spread_seconds = Some(seconds);
        assert!(matches!(desk.engine.place(request), Err(Error::Invalid(_))));
    }
}

/// Thousands of random actions. After each one the books must balance.
#[test]
fn the_books_always_balance() {
    let mut splits = 0;
    for seed in 0..20 {
        let mut random = fastrand::Rng::with_seed(seed);
        let mut desk = desk_with(cash_only(), 37);
        let mut journal = desk.engine.take_unsaved();
        let mut mid = 100_00;
        let (mut fills, mut triggered) = (0, 0);
        for step in 0..1_500 {
            desk.engine.set_time(step * 100);
            let orders = desk.engine.orders(desk.account).len().max(1) as u64;
            match random.u32(0..10) {
                0..=3 => {
                    let side = if random.bool() { Buy } else { Sell };
                    let at = Price::from_cents(mid + random.i64(-300..=300));
                    let further = match side {
                        Buy => Price::from_micros(at.micros() + 400_000),
                        Sell => Price::from_micros(at.micros() - 400_000),
                    };
                    let (pricing, tif) = match random.u32(0..8) {
                        0 => (Pricing::Market, Ioc),
                        1 => (Pricing::Limit(at), Fok),
                        2 => (Pricing::Limit(at), Day),
                        3 if side == Sell => (Pricing::Stop { stop: at, limit: None }, Gtc),
                        3 | 4 => (Pricing::Stop { stop: at, limit: Some(further) }, Day),
                        _ => (Pricing::Limit(at), Gtc),
                    };
                    let mut request = desk.request(side, random.u64(1..=60), pricing, tif);
                    if side == Buy && random.u32(0..3) == 0 {
                        let entry = pricing.limit().map_or(mid, |limit| limit.micros() / 10_000);
                        request.exit = Some(Exit {
                            target: random.bool().then(|| Price::from_cents(entry + 200)),
                            stop: Some(Price::from_cents(entry - 150)),
                            trail: random.bool().then(|| Price::from_cents(100)),
                        });
                    }
                    let can_wait = matches!(pricing, Pricing::Limit(_)) && tif.can_rest();
                    // Time moves by 100 milliseconds a step, so a new piece is due every 5 steps.
                    request.spread_seconds = (can_wait && random.u32(0..4) == 0).then_some(10);
                    desk.engine.place(request).unwrap();
                }
                4 if desk.placed > 0 => {
                    let _ = desk.engine.cancel(random.u64(1..=orders));
                }
                5 if desk.placed > 0 => {
                    let id = random.u64(1..=orders);
                    let at = Price::from_cents(mid + random.i64(-300..=300));
                    let _ = desk.engine.amend(
                        id,
                        Amendment {
                            qty: Some(random.u64(1..=80)),
                            limit: random.bool().then_some(at),
                            stop: random.bool().then_some(at),
                            client_order_id: None,
                        },
                    );
                }
                6 if step % 50 == 0 => {
                    desk.engine.end_day();
                }
                6 if step % 50 == 1 && mid >= 100_00 => {
                    let before = desk.summary();
                    desk.engine.split("NOVA", 2).unwrap();
                    let after = desk.summary();
                    assert_eq!(after.equity, before.equity);
                    assert!(after.buying_power >= before.buying_power, "seed {seed}, step {step}");
                    mid /= 2;
                    splits += 1;
                }
                _ => {
                    mid = (mid + random.i64(-150..=150)).clamp(20_00, 300_00);
                    let (bid, ask) = (Price::from_cents(mid - 3), Price::from_cents(mid + 3));
                    desk.quote(&bid.to_string(), &ask.to_string(), random.u64(0..=40));
                }
            }
            journal.extend(desk.engine.take_unsaved());

            let summary = desk.summary();
            assert!(summary.account.cash >= Money::ZERO);
            assert!(summary.buying_power >= Money::ZERO, "seed {seed}, step {step}");
            assert_eq!(
                summary.equity - summary.account.deposited,
                summary.realized + summary.unrealized - summary.account.fees,
            );
            let open_sells: Qty = desk
                .engine
                .orders(desk.account)
                .filter(|o| o.status.is_open() && o.request.side == Sell)
                .map(Order::remaining)
                .sum();
            let held: i64 = summary.positions.iter().map(|p| p.qty).sum();
            assert!(open_sells as i64 <= held);
        }
        for order in desk.engine.orders(desk.account) {
            assert!(order.filled <= order.qty);
            fills += u32::from(order.filled > 0);
            triggered += u32::from(order.is_triggered());
        }
        assert!(fills > 20 && triggered > 5, "seed {seed} barely traded");

        // Replaying the journal gives the same accounts and orders.
        let replayed = Engine::replay(journal);
        assert_eq!(replayed.account(desk.account), desk.engine.account(desk.account));
        assert!(replayed.orders(desk.account).eq(desk.engine.orders(desk.account)));
    }
    assert!(splits > 10, "only {splits} splits");
}
