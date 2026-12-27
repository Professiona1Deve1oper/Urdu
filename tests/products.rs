//! Short selling, futures, options, bonds, currencies, repos and the end of a day.

use std::collections::{BTreeMap, BTreeSet};

use urdu::{
    domain::*,
    explain::{self, Breakdown, Cause},
    fix::orders,
    market::{self, History, View},
    report,
    scenario::Portfolio,
    strategy,
};

use OptionKind::{Call, Put};
use Side::{Buy, Sell};

fn money(text: &str) -> Money {
    text.parse().unwrap()
}

fn price(text: &str) -> Price {
    text.parse().unwrap()
}

fn date(text: &str) -> Date {
    text.parse().unwrap()
}

struct Desk {
    engine: Engine,
    account: AccountId,
    placed: u32,
}

/// 100,000.00 in cash on Monday 4 January 2027, without any fees.
fn desk() -> Desk {
    let mut engine = Engine::default();
    engine.start(date("2027-01-04")).unwrap();
    let limits = Limits { max_order_value: money("5000000"), ..Limits::default() };
    let account = engine.open_account("Test", money("100000"), limits).unwrap();
    let repo = [1, 7].map(|days| RepoRate { days, rate: 3.55 }).to_vec();
    engine.update_rates(Rates { repo, ..Rates::default() });
    Desk { engine, account, placed: 0 }
}

impl Desk {
    fn list(&mut self, symbol: &str, tick: &str, multiplier: Qty, product: Product) {
        let (symbol, name) = (symbol.to_owned(), symbol.to_owned());
        let (tick, fee) = (price(tick), Fee::Bps(0));
        self.engine.list(Instrument { symbol, name, tick, multiplier, fee, product }).unwrap();
    }

    fn stock(&mut self) {
        self.list("NOVA", "0.01", 1, Product::Stock);
        self.quote("NOVA", "99.00", "101.00");
    }

    fn future(&mut self) {
        let expiry = date("2027-01-06");
        let product = Product::Future { underlying: "OIL".into(), expiry, margin_bps: 1_000 };
        self.list("OIL-JAN27", "0.01", 1_000, product);
        self.quote("OIL-JAN27", "71.99", "72.01");
    }

    fn option(&mut self, kind: OptionKind, strike: &str, bid: &str, ask: &str) -> String {
        let symbol = format!("NOVA-{strike}-{kind:?}");
        let (strike, expiry) = (price(strike), date("2027-01-05"));
        let product = Product::Option { underlying: "NOVA".into(), kind, strike, expiry };
        self.list(&symbol, "0.01", 100, product);
        self.quote(&symbol, bid, ask);
        symbol
    }

    /// Pays 3% twice a year, next on 12 January.
    fn bond(&mut self, maturity: &str) {
        let product = Product::Bond { coupon_bps: 600, maturity: date(maturity), haircut_bps: 200 };
        self.list("GOV", "0.01", BOND_MULTIPLIER, product);
        self.quote("GOV", "99.00", "100.00");
    }

    fn quote(&mut self, symbol: &str, bid: &str, ask: &str) {
        let (bid, ask) = (price(bid), price(ask));
        let quote = Quote { symbol: symbol.into(), bid, ask, bid_size: 1_000, ask_size: 1_000 };
        self.engine.update_quote(quote).unwrap();
    }

    fn place(&mut self, symbol: &str, side: Side, qty: Qty, pricing: Pricing) -> &Order {
        self.placed += 1;
        let time_in_force = match pricing {
            Pricing::Market => TimeInForce::Ioc,
            _ => TimeInForce::Gtc,
        };
        let request = OrderRequest {
            account: self.account,
            client_order_id: self.placed.to_string(),
            symbol: symbol.into(),
            side,
            pricing,
            qty,
            time_in_force,
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: None,
        };
        let id = self.engine.place(request).unwrap().0;
        self.engine.order(id).unwrap()
    }

    #[track_caller]
    fn trade(&mut self, symbol: &str, side: Side, qty: Qty) {
        let order = self.place(symbol, side, qty, Pricing::Market);
        assert_eq!(order.status, Status::Filled, "{:?}", order.reason);
    }

    #[track_caller]
    fn refused(&mut self, symbol: &str, side: Side, qty: Qty, reason: &str) {
        let order = self.place(symbol, side, qty, Pricing::Market);
        assert_eq!(order.status, Status::Rejected);
        let actual = order.reason.as_deref().unwrap();
        assert!(actual.contains(reason), "{actual:?} does not mention {reason:?}");
    }

    fn summary(&self) -> AccountSummary {
        self.engine.summary(self.account).unwrap()
    }

    fn cash(&self) -> Money {
        self.summary().account.cash
    }

    fn repo(&mut self, direction: Direction, qty: Qty, days: u32) -> Result<RepoId, Error> {
        self.engine.open_repo(self.account, direction, "GOV", qty, days)
    }
}

// ---- Short selling ----

#[test]
fn a_short_sale_earns_when_the_price_falls() {
    let mut desk = desk();
    desk.stock();
    desk.trade("NOVA", Sell, 100);
    let summary = desk.summary();
    assert_eq!(summary.account.cash, money("109900"));
    // Half of the value is set aside, on top of the money needed to buy the shares back.
    assert_eq!(summary.margin, money("5050"));
    assert_eq!(summary.buying_power, money("94750"));
    assert_eq!(summary.unrealized, money("-200"));

    desk.quote("NOVA", "79.00", "80.00");
    desk.trade("NOVA", Buy, 100);
    let summary = desk.summary();
    assert_eq!((summary.realized, summary.equity), (money("1900"), money("101900")));
    assert_eq!(summary.margin, Money::ZERO);
}

#[test]
fn one_order_can_turn_a_long_position_into_a_short_one() {
    let mut desk = desk();
    desk.stock();
    desk.trade("NOVA", Buy, 10);
    desk.quote("NOVA", "110.00", "111.00");
    desk.trade("NOVA", Sell, 30);
    let position = &desk.summary().positions[0];
    assert_eq!((position.qty, position.cost), (-20, money("-2200")));
    assert_eq!(position.realized, money("90"));
}

#[test]
fn dividends_go_to_holders_and_are_owed_by_short_sellers() {
    for (side, change) in [(Buy, "140"), (Sell, "-140")] {
        let mut desk = desk();
        desk.stock();
        desk.trade("NOVA", side, 100);
        let before = desk.cash();
        desk.engine.pay_dividend("NOVA", money("1.40")).unwrap();
        assert_eq!(desk.cash(), before + money(change));
        assert_eq!(desk.summary().account.dividends, money(change));
    }
}

#[test]
fn idle_cash_earns_interest_but_money_from_short_sales_does_not() {
    let mut desk = desk();
    desk.stock();
    desk.engine.update_rates(Rates {
        curve: vec![CurvePoint { years: 0.25, rate: 4.1 }],
        ..Rates::default()
    });
    let cash = desk.cash();
    let interest = cash.prorate(360, 10_000 * 360);
    desk.engine.end_day();
    assert_eq!(desk.cash(), cash + interest, "3.6% a year is 0.01% a day");
    assert_eq!(desk.summary().interest, interest);

    desk.trade("NOVA", Sell, 100);
    let ask = desk.engine.quote("NOVA").unwrap().ask;
    let secured = desk.engine.instrument("NOVA").unwrap().value(ask, 100);
    let cash = desk.cash();
    desk.engine.end_day();
    assert_eq!(desk.cash(), cash + (cash - secured).prorate(360, 10_000 * 360));
}

#[test]
fn a_dividend_moves_value_from_the_share_to_cash() {
    fastrand::seed(1);
    let mut desk = full_market("1000000");
    let due = market::next_dividend(&desk.engine, "NOVA").unwrap();
    assert_eq!((due.date, due.amount), (date("2027-02-10"), money("1.40")));
    assert_eq!(market::next_dividend(&desk.engine, "HELX"), None);
    desk.trade("NOVA", Buy, 100);
    while desk.engine.date() < date("2027-02-10") {
        assert_eq!(desk.summary().account.dividends, Money::ZERO);
        market::next_day(&mut desk.engine).unwrap();
    }
    assert_eq!(desk.summary().account.dividends, money("140"));
    assert_eq!(market::next_dividend(&desk.engine, "NOVA").unwrap().date, date("2027-05-10"));
}

// ---- Stock splits ----

/// A stock at 100.00 with a call at 100 and a put at 95, and some of each.
fn split_desk() -> Desk {
    let mut desk = desk();
    desk.stock();
    desk.quote("NOVA", "100.01", "100.03");
    for (kind, strike) in [(Call, "100"), (Put, "95")] {
        let expiry = date("2027-01-15");
        let (symbol, name) = option_names("NOVA", kind, price(strike), expiry);
        let product =
            Product::Option { underlying: "NOVA".into(), kind, strike: price(strike), expiry };
        let (tick, fee) = (price("0.01"), Fee::PerUnit(money("0.65")));
        let option =
            Instrument { symbol: symbol.clone(), name, tick, multiplier: 100, fee, product };
        desk.engine.list(option).unwrap();
        desk.quote(&symbol, "2.01", "2.03");
    }
    desk
}

const OLD_CALL: &str = "NOVA-15JAN27-100C";
const OLD_PUT: &str = "NOVA-15JAN27-95P";

#[test]
fn a_split_changes_the_shares_but_not_the_money() {
    let mut desk = split_desk();
    desk.trade("NOVA", Buy, 300);
    desk.trade(OLD_CALL, Sell, 3);
    desk.trade(OLD_PUT, Buy, 2);
    let before = desk.summary();
    desk.engine.split("NOVA", 4).unwrap();
    let after = desk.summary();

    assert_eq!(after.account.cash, before.account.cash);
    assert_eq!((after.equity, after.unrealized), (before.equity, before.unrealized));
    assert_eq!((after.margin, after.buying_power), (before.margin, before.buying_power));
    let held: Vec<_> = after.positions.iter().map(|p| (p.symbol.as_str(), p.qty)).collect();
    assert_eq!(held, [("NOVA", 1_200), ("NOVA-15JAN27-23.75P", 8), ("NOVA-15JAN27-25C", -12)]);
    let call = desk.engine.instrument("NOVA-15JAN27-25C").unwrap();
    assert_eq!((call.strike(), call.name.as_str()), (Some(price("25")), "NOVA 25 call, 15JAN27"));
    assert!(!desk.engine.is_listed(OLD_CALL) && desk.engine.quote(OLD_CALL).is_none());
    assert_eq!(desk.engine.quote("NOVA").unwrap().bid, price("25.0025"));
}

#[test]
fn open_orders_go_on_after_a_split_and_never_at_a_worse_price() {
    let mut desk = split_desk();
    desk.trade("NOVA", Buy, 100);
    let mut place = |side, pricing| {
        let order = desk.place("NOVA", side, 10, pricing);
        assert_eq!(order.status, Status::New, "{:?}", order.reason);
        (order.id, order.request.clone())
    };
    let buy = place(Buy, Pricing::Limit(price("99.99")));
    let sell = place(Sell, Pricing::Limit(price("100.05")));
    let stop = place(Sell, Pricing::Stop { stop: price("99.99"), limit: None });
    let tiny = place(Buy, Pricing::Limit(price("0.01")));
    desk.engine.split("NOVA", 2).unwrap();
    let order = |id| desk.engine.order(id).unwrap();
    assert_eq!((order(buy.0).qty, order(buy.0).pricing), (20, Pricing::Limit(price("49.99"))));
    assert_eq!(order(sell.0).pricing, Pricing::Limit(price("50.03")));
    assert_eq!(order(stop.0).stop, Some(price("49.99")), "one step further from the market");
    assert_eq!(order(tiny.0).status, Status::Canceled);

    // The split itself sets nothing off, and a request that is sent again is still recognized.
    desk.quote("NOVA", "50.00", "50.02");
    for (id, request) in [buy, sell, stop] {
        assert_eq!(desk.engine.order(id).unwrap().status, Status::New);
        assert_eq!(desk.engine.place(request), Ok((id, false)));
    }
    desk.quote("NOVA", "49.97", "49.99");
    assert_eq!(desk.engine.order(1).unwrap().filled, 100, "finished orders stay as they were");
    assert_eq!(desk.engine.order(2).unwrap().filled, 20);
}

#[test]
fn half_an_option_order_is_not_charged_again_after_a_split() {
    let mut desk = split_desk();
    let size = |desk: &mut Desk, symbol: &str, ask: &str, ask_size| {
        let (bid, ask) = (price("0.50"), price(ask));
        let quote = Quote { symbol: symbol.into(), bid, ask, bid_size: 1, ask_size };
        desk.engine.update_quote(quote).unwrap();
    };
    size(&mut desk, OLD_CALL, "2.00", 4);
    let id = desk.place(OLD_CALL, Buy, 10, Pricing::Limit(price("2.00"))).id;
    assert_eq!(desk.engine.order(id).unwrap().fees, money("2.60"));
    desk.engine.split("NOVA", 2).unwrap();
    let order = desk.engine.order(id).unwrap();
    assert_eq!((order.filled, order.qty), (8, 20));
    size(&mut desk, "NOVA-15JAN27-50C", "1.00", 100);
    let order = desk.engine.order(id).unwrap();
    // 4 old contracts and 12 new ones.
    assert_eq!((order.status, order.fees), (Status::Filled, money("10.40")));
    assert_eq!(order.filled_value, money("2000"));
}

#[test]
fn a_new_strike_can_take_the_symbol_of_an_old_one() {
    let mut desk = split_desk();
    let expiry = date("2027-01-15");
    let (symbol, name) = option_names("NOVA", Call, price("50"), expiry);
    let mut low = desk.engine.instrument(OLD_CALL).unwrap().clone();
    (low.symbol, low.name) = (symbol.clone(), name);
    low.product =
        Product::Option { underlying: "NOVA".into(), kind: Call, strike: price("50"), expiry };
    desk.engine.list(low).unwrap();
    desk.quote(&symbol, "50.01", "50.03");
    desk.trade(OLD_CALL, Buy, 1);
    desk.trade(&symbol, Buy, 5);
    let equity = desk.summary().equity;
    desk.engine.split("NOVA", 2).unwrap();
    let account = desk.engine.account(1).unwrap();
    assert_eq!(account.position_qty("NOVA-15JAN27-50C"), 2);
    assert_eq!(account.position_qty("NOVA-15JAN27-25C"), 10);
    assert_eq!(desk.summary().equity, equity);
}

#[test]
fn only_splits_that_can_be_exact_are_allowed() {
    let mut desk = split_desk();
    for into in [0, 1, 3, 7, 40] {
        assert!(matches!(desk.engine.split("NOVA", into), Err(Error::Invalid(_))));
    }
    assert!(matches!(desk.engine.split(OLD_CALL, 2), Err(Error::NotFound(_))));
    desk.engine.split("NOVA", 20).unwrap();
    let again = desk.engine.split("NOVA", 2);
    assert!(matches!(again, Err(Error::Invalid(_))), "a share would cost 2.50");
}

#[test]
fn the_market_goes_on_as_if_nothing_happened() {
    fastrand::seed(3);
    let mut desk = full_market("1000000");
    let (split, start) =
        (market::next_split("NOVA", desk.engine.date()).unwrap(), desk.summary().equity);
    assert_eq!((split.date, split.into), (date("2027-01-18"), 2));
    desk.trade("NOVA", Buy, 100);
    let mut history = History::default();
    history.record(&desk.engine);
    let index = |desk: &Desk| View::of(&desk.engine).index();
    let (old, old_index) = (history.points("NOVA")[0].price.as_f64(), index(&desk));

    market::split(&mut desk.engine, "NOVA", 4).unwrap();
    history.record(&desk.engine);
    let points = history.points("NOVA");
    assert!((points[0].price.as_f64() - old / 4.0).abs() < 0.001);
    assert!((points[1].price.as_f64() - old / 4.0).abs() < 0.02);
    assert!((index(&desk) / old_index - 1.0).abs() < 0.001, "the index does not crash");
    assert!((desk.summary().equity - start).cents().abs() < 50_00, "only the fee and the gap");
    let dividend = market::next_dividend(&desk.engine, "NOVA").unwrap();
    assert_eq!(dividend.amount, money("0.35"));
    let strikes: BTreeSet<Price> =
        desk.engine.market().filter_map(|(option, _)| option.strike()).collect();
    assert!(strikes.contains(&price("46.25")), "{strikes:?}");

    // The planned one comes on top.
    while desk.engine.date() < split.date {
        market::next_day(&mut desk.engine).unwrap();
    }
    assert_eq!(desk.engine.account(1).unwrap().position_qty("NOVA"), 800);
    assert_eq!(market::next_split("NOVA", desk.engine.date()).map(|split| split.into), None);
}

// ---- Volatility ----

fn volatility(desk: &Desk, symbol: &str) -> f64 {
    View::of(&desk.engine).volatility(symbol)
}

#[test]
fn volatility_moves_on_its_own_and_goes_back_to_usual() {
    fastrand::seed(3);
    let mut desk = full_market("1000000");
    assert_eq!(volatility(&desk, "NOVA"), 32.0);
    let mut falls = (0.0, 0);
    let mut logs = Vec::new();
    for _ in 0..500 {
        let before = View::of(&desk.engine);
        market::tick(&mut desk.engine);
        let night = View::of(&desk.engine).after_a_night(&mut fastrand::Rng::new());
        let now = View::of(&desk.engine);
        if night.spot("NOVA") < now.spot("NOVA") * 0.99 {
            falls.0 += (night.volatility("NOVA") / now.volatility("NOVA")).ln();
            falls.1 += 1;
        }
        assert_ne!(now.volatility("NOVA"), before.volatility("NOVA"));
    }
    let after_a_fall = falls.0 / f64::from(falls.1);
    assert!((0.02..0.12).contains(&after_a_fall), "people get nervous: {after_a_fall}");

    for _ in 0..400 {
        market::next_day(&mut desk.engine).unwrap();
        logs.push((volatility(&desk, "ATLS") / 28.0).ln());
    }
    let mean = logs.iter().sum::<f64>() / logs.len() as f64;
    let spread = (logs.iter().map(|log| (log - mean).powi(2)).sum::<f64>() / 400.0).sqrt();
    assert!(mean.abs() < 0.15 && (0.08..0.35).contains(&spread), "{mean} {spread}");
}

#[test]
fn options_gain_when_volatility_rises() {
    let mut desk = with_nova_calls("1000000");
    let before = desk.summary().equity;
    let more = market::Shock { volatility: 10.0, ..market::Shock::default() };
    let estimate = portfolio(&desk).profit(&more);
    let nova = desk.engine.quote("NOVA").unwrap().clone();
    market::shock(&mut desk.engine, &more);
    assert_eq!(volatility(&desk, "NOVA"), 42.0);
    assert_eq!(desk.engine.quote("NOVA").unwrap().mid(), nova.mid(), "the stock stays");
    let gain = (desk.summary().equity - before).cents() as f64 / 100.0;
    assert!(gain > 500.0 && (gain / estimate - 1.0).abs() < 0.05, "{gain}, not {estimate}");

    // More is expected to happen overnight too.
    let calm = full_market("1000000");
    let swing = |desk: &Desk| {
        let view = View::of(&desk.engine);
        let mut random = fastrand::Rng::with_seed(1);
        let step = |_| (view.after_a_night(&mut random).spot("NOVA") / view.spot("NOVA")).ln();
        ((0..2_000).map(step).map(|step| step * step).sum::<f64>() / 2_000.0 * 252.0).sqrt()
    };
    assert!((swing(&calm) - 0.32).abs() < 0.02 && (swing(&desk) - 0.42).abs() < 0.03);
}

#[test]
fn the_breakdown_tells_volatility_from_the_stock() {
    let mut desk = with_nova_calls("1000000");
    market::next_day(&mut desk.engine).unwrap();
    let before = explain::of(&desk.engine, 1, None).unwrap();
    let more = market::Shock { volatility: 5.0, ..market::Shock::default() };
    market::shock(&mut desk.engine, &more);
    let after = explain::of(&desk.engine, 1, None).unwrap();
    let nova = Some("NOVA");
    let moved = |cause, symbol| part(&after, cause, symbol) - part(&before, cause, symbol);
    assert!(moved(Cause::Volatility, nova) > 500.0, "{after:?}");
    assert_eq!(moved(Cause::Stock, nova), 0.0);
    assert!(moved(Cause::Trades, None).abs() < 30.0, "{after:?}");
    assert_eq!(part(&after, Cause::Volatility, Some("ATLS")), 0.0);
    check_breakdowns(&desk.engine, 1);
}

// ---- Finished trades and the monthly report ----

#[test]
fn a_trade_lasts_until_the_position_is_closed() {
    let mut desk = desk();
    desk.stock();
    desk.quote("NOVA", "100.00", "100.10");
    desk.trade("NOVA", Buy, 10);
    desk.trade("NOVA", Buy, 20);
    desk.quote("NOVA", "110.00", "110.10");
    desk.trade("NOVA", Sell, 5);
    let open = desk.engine.trades(1);
    assert_eq!((open.len(), open[0].closed, open[0].qty), (1, None, 30));

    // One order closes the rest and goes short. The fee is divided between both trades.
    desk.trade("NOVA", Sell, 75);
    let trades = desk.engine.trades(1);
    let [long, short] = &trades[..] else { panic!("{trades:?}") };
    assert_eq!((long.closed, long.is_short), (Some(date("2027-01-04")), false));
    assert_eq!(long.gained, money("297.00"));
    assert_eq!(long.profit, long.gained - long.fees);
    assert_eq!((short.closed, short.is_short, short.qty), (None, true, 50));
    assert_eq!(long.fees + short.fees, desk.summary().account.fees);

    desk.engine.split("NOVA", 2).unwrap();
    assert_eq!(desk.engine.trades(1)[1].qty, 100);
}

/// What the trades of an account add up to is what its books say.
fn check_trades(engine: &Engine, account: AccountId) {
    let trades = engine.trades(account);
    let sum = |part: fn(&Trade) -> Money| trades.iter().map(part).sum::<Money>();
    let summary = engine.summary(account).unwrap();
    assert_eq!(sum(|trade| trade.gained), summary.realized);
    assert_eq!(sum(|trade| trade.fees), summary.account.fees);
    let open = trades.iter().filter(|trade| trade.closed.is_none()).count();
    let held = summary.account.positions.values().filter(|position| position.qty != 0);
    assert_eq!(open, held.count());
}

/// Each month begins where the last one ended, and its causes add up.
fn check_months(engine: &Engine, account: AccountId) {
    let days = engine.statements(account);
    let Some(last) = days.last() else { return };
    let months = report::of(engine, account, None).unwrap().months;
    let mut value = engine.account(account).unwrap().deposited;
    let (mut fees, mut count) = (Money::ZERO, 0);
    for month in months {
        let report = report::of(engine, account, Some(month)).unwrap();
        assert_eq!(report.start, value);
        assert_eq!(report.is_complete, engine.date() >= month.add_months(1));
        let dates = report.performance.days.iter().map(|day| day.date);
        let causes =
            explain::together(dates.map(|date| explain::of(engine, account, Some(date)).unwrap()));
        assert_eq!(causes.iter().map(|part| part.amount).sum::<Money>(), report.change);
        let in_month = |fill: &&Fill| {
            let date = engine.date_of(fill.seq);
            date.first_of_month() == month && date <= report.to
        };
        let all = engine.fills(account);
        let paid: Money = all.iter().filter(in_month).map(|fill| fill.fee).sum();
        assert_eq!(report.fees, paid);
        assert_eq!(report.trades.fills, all.iter().filter(in_month).count());
        value = report.end;
        fees += report.fees;
        count += report.performance.days.len();
    }
    assert_eq!((value, fees, count), (last.equity, last.fees, days.len()));
}

#[test]
fn a_month_fits_on_one_page() {
    fastrand::seed(4);
    let mut desk = full_market("100000");
    assert!(report::of(&desk.engine, 1, None).is_err());
    desk.trade("NOVA", Buy, 20);
    desk.trade("QNTM", Buy, 10);
    desk.trade("ORBT", Sell, 10);
    while desk.engine.date() < date("2027-02-03") {
        market::next_day(&mut desk.engine).unwrap();
        if desk.engine.date() == date("2027-01-20") {
            desk.trade("QNTM", Sell, 10);
            desk.trade("ORBT", Buy, 10);
        }
    }
    let january = report::of(&desk.engine, 1, Some(date("2027-01-01"))).unwrap();
    assert_eq!((january.from, january.to), (date("2027-01-04"), date("2027-01-29")));
    assert!(january.is_complete);
    assert_eq!((january.start, january.trades.finished), (money("100000"), 2));
    let shown = january.trades.best.iter().chain(&january.trades.worst);
    assert_eq!(shown.map(|trade| trade.profit).sum::<Money>(), january.trades.profit);
    // NOVA was split, and is worth what it cost that evening.
    let [nova] = &january.holdings[..] else { panic!("{:?}", january.holdings) };
    assert_eq!((nova.symbol.as_str(), nova.qty), ("NOVA", 40));
    let (_, close) = desk.engine.market_close(january.to).unwrap();
    assert_eq!(nova.price, Some(close.prices["NOVA"]));

    let february = report::of(&desk.engine, 1, None).unwrap();
    assert_eq!((february.month, february.is_complete), (date("2027-02-01"), false));
    assert_eq!((february.trades.finished, february.to), (0, date("2027-02-02")));
    assert!(report::of(&desk.engine, 1, Some(date("2027-03-01"))).is_err());
    check_months(&desk.engine, 1);
    // What happens later does not change it.
    desk.trade("NOVA", Sell, 40);
    market::next_day(&mut desk.engine).unwrap();
    assert_eq!(report::of(&desk.engine, 1, Some(date("2027-01-01"))).unwrap(), january);
}

// ---- Using options early ----

#[test]
fn an_option_never_costs_less_than_using_it_pays() {
    fastrand::seed(6);
    let mut desk = full_market("1000000");
    for step in 0..120 {
        if step % 3 == 0 {
            market::next_day(&mut desk.engine).unwrap();
        }
        market::tick(&mut desk.engine);
        if step % 20 == 10 {
            let stocks = [-12.0, 12.0][fastrand::usize(..2)];
            let shock = market::Shock { stocks, ..market::Shock::default() };
            market::shock(&mut desk.engine, &shock);
        }
        for (option, quote) in desk.engine.market() {
            let Some(worth) = desk.engine.worth_now(&option.symbol) else { continue };
            assert!(quote.ask >= worth, "{} costs {} and pays {worth}", option.symbol, quote.ask);
        }
    }
}

#[test]
fn an_option_can_be_used_at_any_time() {
    let mut desk = desk();
    desk.stock();
    let call = desk.option(Call, "95.00", "5.90", "6.00");
    desk.trade(&call, Buy, 3);
    let worth = desk.engine.worth_now(&call).unwrap();
    let spot = desk.engine.quote("NOVA").unwrap().mid();
    assert_eq!(worth.micros(), spot.micros() - price("95").micros());

    let refused = |desk: &mut Desk, symbol: &str, qty: Qty| {
        desk.engine.use_option(1, symbol, qty).unwrap_err().to_string()
    };
    assert!(refused(&mut desk, &call, 4).contains("1 to 3"));
    assert!(refused(&mut desk, &call, 0).contains("1 to 3"));
    assert_eq!(desk.engine.use_option(1, "NOVA", 1), Err(Error::NotFound("option")));
    let sale = desk.place(&call, Sell, 1, Pricing::Limit(price("9.00"))).id;
    assert!(refused(&mut desk, &call, 3).contains("open orders sell 1"));
    desk.engine.cancel(sale).unwrap();

    let cash = desk.cash();
    assert_eq!(desk.engine.use_option(1, &call, 2), Ok(worth));
    assert_eq!(desk.cash(), cash + desk.engine.instrument(&call).unwrap().value(worth, 2));
    assert_eq!(desk.summary().account.position_qty(&call), 1);

    desk.engine.halt(1, "lunch").unwrap();
    assert!(refused(&mut desk, &call, 1).contains("lunch"));
    desk.engine.resume(1).unwrap();
    desk.quote("NOVA", "90.00", "90.10");
    assert!(refused(&mut desk, &call, 1).contains("nothing"));
}

#[test]
fn an_option_that_covers_another_stays_if_there_is_no_money() {
    let mut desk = desk();
    desk.engine = Engine::default();
    desk.engine.start(date("2027-01-04")).unwrap();
    desk.account = desk.engine.open_account("Small", money("900"), Limits::default()).unwrap();
    desk.stock();
    let low = desk.option(Call, "95.00", "5.90", "6.00");
    let high = desk.option(Call, "100.00", "3.00", "3.10");
    desk.engine.place_together(1, "spread", &[(low.clone(), 1), (high, -1)]).unwrap();
    let error = desk.engine.use_option(1, &low, 1).unwrap_err().to_string();
    assert!(error.contains("covers"), "{error}");
    assert_eq!(desk.summary().account.position_qty(&low), 1);
}

/// Goes to the evening before NOVA pays its dividend, and finds a call far below the price.
fn before_a_dividend() -> (Desk, String) {
    fastrand::seed(8);
    let mut desk = full_market("1000000");
    let dividend = market::next_dividend(&desk.engine, "NOVA").unwrap().date;
    while desk.engine.date().next_business_day() < dividend {
        market::next_day(&mut desk.engine).unwrap();
    }
    let is_call = |option: &&Instrument| {
        matches!(&option.product, Product::Option { underlying, kind: Call, expiry, .. }
            if underlying == "NOVA" && *expiry == date("2027-02-19"))
    };
    let options = desk.engine.market().map(|(option, _)| option).filter(is_call);
    let call = options.max_by_key(|option| desk.engine.worth_now(&option.symbol));
    let call = call.unwrap().symbol.clone();
    (desk, call)
}

#[test]
fn calls_are_used_the_evening_before_a_dividend() {
    let (mut desk, call) = before_a_dividend();
    let option = desk.engine.instrument(&call).unwrap().clone();
    assert!(View::of(&desk.engine).is_better_used(&option), "{:?}", option.symbol);
    let stock = desk.engine.instrument("NOVA").unwrap();
    assert!(!View::of(&desk.engine).is_better_used(stock));

    // One account sold calls, and another one holds them and does nothing.
    let holder = desk.engine.open_account("Holder", money("1000000"), Limits::default()).unwrap();
    desk.trade(&call, Sell, 20);
    let back = desk.place(&call, Buy, 20, Pricing::Limit(price("0.05"))).id;
    let seller = std::mem::replace(&mut desk.account, holder);
    desk.trade(&call, Buy, 20);
    let worth = desk.engine.worth_now(&call).unwrap();
    let start = desk.engine.summary(holder).unwrap();
    market::next_day(&mut desk.engine).unwrap();

    let left = -desk.engine.account(seller).unwrap().position_qty(&call);
    assert!((0..12).contains(&left), "most of them are used: {left}");
    let used = desk.engine.activity(seller).iter().find_map(|recorded| match &recorded.event {
        Event::OptionUsed { qty, price, sold: true, .. } => Some((*qty as i64, *price)),
        _ => None,
    });
    assert_eq!(used, Some((20 - left, worth)));
    assert_eq!(desk.engine.order(back).unwrap().status, Status::Canceled);
    assert_eq!(start.account.position_qty(&call), 20);
    assert_eq!(desk.engine.account(holder).unwrap().position_qty(&call), 20, "nobody else decides");
    check_breakdowns(&desk.engine, seller);

    let replayed = Engine::replay(desk.engine.take_unsaved());
    assert_eq!(replayed.account(seller), desk.engine.account(seller));
}

#[test]
fn calls_are_kept_when_there_is_no_dividend() {
    let desk = full_market("1000000");
    let view = View::of(&desk.engine);
    let used: Vec<&str> = desk
        .engine
        .market()
        .filter(|(option, _)| view.is_better_used(option))
        .map(|(option, _)| option.symbol.as_str())
        .collect();
    assert!(used.iter().all(|symbol| symbol.ends_with('P')), "only puts earn interest: {used:?}");
}

// ---- Company results ----

/// Skips to the evening before QNTM reports, with one call and one put that end after it.
fn before_a_report() -> (Desk, String, String) {
    let mut desk = full_market("1000000");
    let report = market::next_report("QNTM", desk.engine.date()).unwrap();
    assert_eq!((report.date, report.typical_move), (date("2027-01-12"), 9.0));
    while desk.engine.date().next_business_day() < report.date {
        market::next_day(&mut desk.engine).unwrap();
    }
    let spot = desk.engine.quote("QNTM").unwrap().mid().as_f64();
    let near = |kind: OptionKind| {
        let distance = |option: &Instrument| match &option.product {
            Product::Option { underlying, kind: other, strike, expiry }
                if underlying == "QNTM" && *other == kind && *expiry == date("2027-01-15") =>
            {
                Some((strike.as_f64() - spot).abs())
            }
            _ => None,
        };
        let options = desk.engine.market().filter_map(|(option, _)| {
            distance(option).map(|distance| (distance, option.symbol.clone()))
        });
        options.min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
    };
    let (call, put) = (near(Call), near(Put));
    (desk, call, put)
}

#[test]
fn options_are_expensive_until_the_results_are_out() {
    fastrand::seed(4);
    let (mut desk, call, put) = before_a_report();
    let theory = |desk: &Desk, symbol: &str| {
        View::of(&desk.engine).theory(desk.engine.instrument(symbol).unwrap())
    };
    let before = theory(&desk, &call);
    assert!(before.volatility.unwrap() > 90.0, "{before:?}");
    // Only the ordinary part of the price goes away with time.
    let greeks = before.greeks.unwrap();
    let ordinary = View::of(&desk.engine).volatility("QNTM") / 100.0;
    let spot = desk.engine.quote("QNTM").unwrap().mid().as_f64();
    let decay = greeks.gamma * (spot * ordinary).powi(2) / 2.0 / 365.0;
    assert!((-greeks.theta / decay - 1.0).abs() < 0.25, "{greeks:?}, not {decay}");

    desk.trade(&call, Buy, 5);
    desk.trade(&put, Buy, 5);
    let morning = market::Shock { days: 1, ..market::Shock::default() };
    let crushed = portfolio(&desk).profit(&morning);
    market::next_day(&mut desk.engine).unwrap();
    assert!(theory(&desk, &call).volatility.unwrap() < 80.0);
    let today = explain::of(&desk.engine, 1, None).unwrap();
    let lost = part(&today, Cause::Report, Some("QNTM"));
    assert!(lost < -1_000.0 && lost > crushed - 50.0, "{today:?}, {crushed}");
    assert!(part(&today, Cause::Time, None).abs() < 700.0, "{today:?}");
    assert!(part(&today, Cause::Trades, None).abs() < 60.0, "{today:?}");
    check_breakdowns(&desk.engine, 1);
}

#[test]
fn results_move_only_the_company_that_reports() {
    let (desk, ..) = before_a_report();
    // The night to the report, and the one before it.
    let report = date("2027-01-12");
    let swing = |symbol: &str, day: Date| {
        let view = View::of(&desk.engine);
        let view = view.at(symbol, view.spot(symbol), day);
        let mut random = fastrand::Rng::with_seed(7);
        let step = |_| (view.after_a_night(&mut random).spot(symbol) / view.spot(symbol)).ln();
        ((0..3_000).map(step).map(|step| step * step).sum::<f64>() / 3_000.0).sqrt() * 100.0
    };
    let quiet = |symbol: &str| View::of(&desk.engine).volatility(symbol) / 252.0_f64.sqrt();
    let expected = (81.0 + quiet("QNTM").powi(2)).sqrt();
    assert!((swing("QNTM", report) / expected - 1.0).abs() < 0.05);
    assert!((swing("QNTM", report.add_days(1)) / quiet("QNTM") - 1.0).abs() < 0.05);
    assert!((swing("NOVA", report) / quiet("NOVA") - 1.0).abs() < 0.05);
}

// ---- Automatic hedging ----

/// What the account depends on a stock, in shares.
fn exposure(desk: &Desk, symbol: &str) -> f64 {
    let exposures = Portfolio::of(&desk.engine, desk.account).unwrap().exposures();
    exposures.iter().find(|exposure| exposure.symbol == symbol).map_or(0.0, |e| e.shares)
}

fn with_nova_calls(deposit: &str) -> Desk {
    let mut desk = full_market(deposit);
    let last = |instrument: &&Instrument| {
        matches!(&instrument.product, Product::Option { underlying, kind: Call, .. }
            if underlying == "NOVA")
    };
    let calls = desk.engine.market().map(|(instrument, _)| instrument).filter(last);
    let call = calls.last().unwrap().symbol.clone();
    assert_eq!(desk.place(&call, Buy, 10, Pricing::Market).status, Status::Filled);
    desk
}

#[test]
fn a_hedged_account_hardly_depends_on_the_stock() {
    fastrand::seed(5);
    let mut desk = with_nova_calls("1000000");
    assert!(exposure(&desk, "NOVA") > 100.0);
    desk.engine.set_hedge(1, "NOVA", Some(10)).unwrap();
    for step in 0..400 {
        if step % 50 == 49 {
            market::next_day(&mut desk.engine).unwrap();
        }
        market::tick(&mut desk.engine);
        // The market does not always offer enough for all of it at once.
        if step % 50 > 10 {
            assert!(exposure(&desk, "NOVA").abs() < 10.5, "step {step}");
        }
    }
    assert!(desk.summary().account.position_qty("NOVA") < 0);
    let orders = desk.engine.orders(1).len();
    assert!((3..200).contains(&orders), "{orders}");

    // Without options, there is nothing left to hedge, and the shares are bought back.
    desk.engine.set_hedge(1, "ATLS", Some(1)).unwrap();
    desk.place("ATLS", Buy, 20, Pricing::Market);
    market::tick(&mut desk.engine);
    assert_eq!(desk.summary().account.position_qty("ATLS"), 0);
    desk.engine.set_hedge(1, "NOVA", None).unwrap();
    assert_eq!(desk.engine.set_hedge(1, "NOVA", None), Err(Error::NotFound("hedge")));
    let now = desk.engine.orders(1).len();
    market::shock(&mut desk.engine, &market::Shock { stocks: 9.0, ..market::Shock::default() });
    assert_eq!(desk.engine.orders(1).len(), now);
}

#[test]
fn a_hedge_that_is_not_allowed_stops_and_says_so() {
    let mut desk = with_nova_calls("1000000");
    for (symbol, band) in [("NOVA", 0), ("NONE", 5), ("EURUSD", 5)] {
        assert!(desk.engine.set_hedge(1, symbol, Some(band)).is_err());
    }
    desk.engine.set_hedge(1, "NOVA", Some(10)).unwrap();
    desk.engine.halt(1, "").unwrap();
    let orders = desk.engine.orders(1).len();
    (0..5).for_each(|_| market::tick(&mut desk.engine));
    let hedge = desk.engine.hedge(1, "NOVA").unwrap();
    assert!(hedge.stopped.as_ref().unwrap().contains("halted"), "{hedge:?}");
    assert_eq!(desk.engine.orders(1).len(), orders);
    // It does not start again by itself.
    desk.engine.resume(1).unwrap();
    market::tick(&mut desk.engine);
    assert_eq!(desk.engine.orders(1).len(), orders);
    desk.engine.set_hedge(1, "NOVA", Some(10)).unwrap();
    market::tick(&mut desk.engine);
    assert_eq!(desk.engine.orders(1).len(), orders + 1);

    market::split(&mut desk.engine, "NOVA", 2).unwrap();
    assert_eq!(desk.engine.hedge(1, "NOVA").unwrap().band, 20);
    let replayed = Engine::replay(desk.engine.take_unsaved());
    assert!(replayed.hedges(None).eq(desk.engine.hedges(None)));
}

// ---- Where profits come from ----

fn part(breakdown: &Breakdown, cause: Cause, symbol: Option<&str>) -> f64 {
    let is_it = |part: &&explain::Part| part.cause == cause && part.symbol.as_deref() == symbol;
    breakdown.parts.iter().find(is_it).map_or(0.0, |part| part.amount.cents() as f64 / 100.0)
}

/// Every breakdown adds up, and agrees with the statements.
fn check_breakdowns(engine: &Engine, account: AccountId) {
    let mut before = engine.account(account).unwrap().deposited;
    let days = engine.statements(account).iter().map(|day| (Some(day.date), day.equity));
    let now = engine.summary(account).unwrap().equity;
    for (date, equity) in days.chain([(None, now)]) {
        let day = explain::of(engine, account, date).unwrap();
        assert_eq!(day.total, equity - before);
        assert_eq!(day.parts.iter().map(|part| part.amount).sum::<Money>(), day.total, "{day:?}");
        before = equity;
    }
}

/// Buys a bit of everything, and then only watches.
fn holding_everything() -> Desk {
    fastrand::seed(11);
    let mut desk = full_market("10000000");
    let first = |desk: &Desk, is_it: fn(&Product) -> bool| {
        // Not the first one, which can end on the same day.
        let list = desk.engine.market().filter(|(instrument, _)| is_it(&instrument.product));
        list.map(|(instrument, _)| instrument.symbol.clone()).last().unwrap()
    };
    let kinds: [fn(&Product) -> bool; 6] = [
        |product| matches!(product, Product::Stock),
        |product| matches!(product, Product::Option { .. }),
        |product| matches!(product, Product::Bond { .. }),
        |product| matches!(product, Product::Future { .. }),
        |product| matches!(product, Product::Swap { .. }),
        |product| matches!(product, Product::Fx { .. }),
    ];
    for kind in kinds {
        let symbol = first(&desk, kind);
        assert_eq!(desk.place(&symbol, Buy, 5, Pricing::Market).status, Status::Filled, "{symbol}");
    }
    desk.place("NOVA", Buy, 100, Pricing::Market);
    desk
}

#[test]
fn a_profit_is_explained_by_what_the_market_did() {
    let mut desk = holding_everything();
    let first = explain::of(&desk.engine, 1, None).unwrap();
    assert_eq!(first.since, None);
    let causes: Vec<Cause> = first.parts.iter().map(|part| part.cause).collect();
    assert_eq!(causes, [Cause::Trades, Cause::Fees], "nothing was held the evening before");

    for _ in 0..8 {
        market::next_day(&mut desk.engine).unwrap();
        (0..20).for_each(|_| market::tick(&mut desk.engine));
        let today = explain::of(&desk.engine, 1, None).unwrap();
        // Nobody traded, so the market explains it all but for rounding and the bid and ask gap.
        // A cent is worth 50 for five oil futures or swaps, and half of one is rounded twice.
        let rest = part(&today, Cause::Trades, None);
        assert!(rest.abs() < 50.0 + 50.0 + 25.0, "{today:?}");
        assert!(today.parts.len() >= 6, "{today:?}");
    }
    check_breakdowns(&desk.engine, 1);

    let before = explain::of(&desk.engine, 1, None).unwrap();
    let shock = market::Shock { stocks: -10.0, ..market::Shock::default() };
    let nova = desk.engine.quote("NOVA").unwrap().mid().as_f64();
    market::shock(&mut desk.engine, &shock);
    let after = explain::of(&desk.engine, 1, None).unwrap();
    let moved = |cause, symbol| part(&after, cause, symbol) - part(&before, cause, symbol);
    let expected = -10.0 * nova;
    let lost = moved(Cause::Stock, Some("NOVA"));
    assert!((lost / expected - 1.0).abs() < 0.02, "{lost} is not about {expected}");
    assert!(moved(Cause::Rates, None).abs() < 25.0);
    assert!(moved(Cause::Currency, Some("EURUSD")).abs() < 1.0);
}

#[test]
fn a_split_is_not_a_loss_in_the_breakdown() {
    let mut desk = holding_everything();
    let call = desk.engine.market().map(|(option, _)| option.clone()).find(|option| {
        matches!(&option.product, Product::Option { underlying, expiry, .. }
            if underlying == "NOVA" && *expiry > date("2027-01-20"))
    });
    let call = call.unwrap().symbol;
    desk.place(&call, Buy, 5, Pricing::Market);
    market::next_day(&mut desk.engine).unwrap();
    market::split(&mut desk.engine, "NOVA", 2).unwrap();
    market::tick(&mut desk.engine);
    let today = explain::of(&desk.engine, 1, None).unwrap();
    assert!(part(&today, Cause::Trades, None).abs() < 100.0, "{today:?}");
    // It is still right a day later, when both evenings are in the past.
    market::next_day(&mut desk.engine).unwrap();
    let yesterday = explain::of(&desk.engine, 1, Some(date("2027-01-05"))).unwrap();
    assert!(part(&yesterday, Cause::Trades, None).abs() < 100.0, "{yesterday:?}");
    check_breakdowns(&desk.engine, 1);
}

#[test]
fn breakdowns_survive_a_restart_and_old_journals() {
    let mut desk = holding_everything();
    for _ in 0..3 {
        market::next_day(&mut desk.engine).unwrap();
    }
    let journal = desk.engine.take_unsaved();
    let day = Some(date("2027-01-06"));
    let breakdown = explain::of(&desk.engine, 1, day).unwrap();
    let replayed = Engine::replay(journal.clone());
    assert_eq!(explain::of(&replayed, 1, day).unwrap(), breakdown);

    // Before there were breakdowns, closing prices were not saved.
    let is_old = |recorded: &Recorded| !matches!(recorded.event, Event::MarketClosed { .. });
    let old = Engine::replay(journal.into_iter().filter(is_old));
    let vague = explain::of(&old, 1, day).unwrap();
    assert_eq!(vague.total, breakdown.total);
    assert_eq!(vague.parts[0].cause, Cause::Prices);
    assert!(explain::of(&old, 1, Some(date("2027-01-09"))).is_err(), "a Saturday");
}

// ---- Rebalancing ----

fn targets(list: &[(&str, u32)]) -> BTreeMap<String, u32> {
    list.iter().map(|(symbol, pct)| (symbol.to_string(), *pct)).collect()
}

#[test]
fn rebalancing_sells_first_and_buys_with_the_money() {
    let mut desk = pair_desk();
    desk.place("NOVA", Buy, 990, Pricing::Market);
    let wanted = targets(&[("ATLS", 60), ("NOVA", 30)]);
    let plan = desk.engine.plan_rebalance(1, &wanted).unwrap();
    // The account is worth 99,901.00: 990 shares are worth 99,000.00 when sold.
    assert_eq!(desk.summary().equity, money("99901.00"));
    assert_eq!((plan[0].held, plan[0].change), (0, 1_198));
    assert_eq!((plan[1].held, plan[1].change), (990, 299 - 990));
    let ids = desk.engine.rebalance(1, "r", &wanted).unwrap();
    assert_eq!(desk.engine.rebalance(1, "r", &wanted).unwrap(), ids, "asked again");
    let sale = desk.engine.order(ids[0]).unwrap();
    assert_eq!((sale.request.side, sale.status), (Sell, Status::Filled));
    // Only 1,000 were on offer. The rest is bought when more are.
    let purchase = desk.engine.order(ids[1]).unwrap();
    assert_eq!((purchase.qty, purchase.filled), (1_198, 1_000));
    let again = desk.engine.rebalance(1, "r2", &wanted);
    assert!(matches!(again, Err(Error::Conflict(_))), "{again:?}");
    desk.quote("ATLS", "50.03", "50.08");
    assert_eq!(desk.summary().account.position_qty("ATLS"), 1_198);
    let again = desk.engine.rebalance(1, "r3", &wanted);
    assert_eq!(again, Err(Error::Conflict("everything is where it should be already".into())));
}

#[test]
fn rebalancing_never_asks_for_more_than_there_is_money_for() {
    let mut desk = pair_desk();
    let ids = desk.engine.rebalance(1, "all", &targets(&[("NOVA", 50), ("ATLS", 50)])).unwrap();
    assert!(ids.iter().all(|id| desk.engine.order(*id).unwrap().status != Status::Rejected));
    let summary = desk.summary();
    // The limits are 0.5% past the market, which leaves about that much of the last purchase.
    assert!(summary.buying_power >= Money::ZERO && summary.buying_power < money("300"));
    for wrong in [&[("NOVA", 60), ("ATLS", 41)][..], &[("NOVA", 101)], &[("NONE", 1)]] {
        assert!(desk.engine.plan_rebalance(1, &targets(wrong)).is_err());
    }
    // A short position is bought back.
    let mut desk = pair_desk();
    desk.place("NOVA", Sell, 100, Pricing::Market);
    desk.engine.rebalance(1, "none", &targets(&[("NOVA", 0)])).unwrap();
    assert_eq!(desk.summary().account.position_qty("NOVA"), 0);
}

// ---- Pairs ----

/// NOVA costs about twice as much as ATLS.
fn pair_desk() -> Desk {
    let mut desk = desk();
    for symbol in ["NOVA", "ATLS"] {
        desk.list(symbol, "0.01", 1, Product::Stock);
    }
    desk.quote("NOVA", "100.00", "100.10");
    desk.quote("ATLS", "50.00", "50.05");
    desk
}

fn pair(id: &str, side: Side, limit: Option<&str>) -> PairRequest {
    PairRequest {
        account: 1,
        client_order_id: id.into(),
        side,
        first: "NOVA".into(),
        first_qty: 100,
        second: "ATLS".into(),
        second_qty: 200,
        limit: limit.map(price),
    }
}

fn status(desk: &Desk, id: u64) -> PairStatus {
    desk.engine.pair(id).unwrap().status
}

#[test]
fn a_pair_earns_from_the_difference_and_not_from_the_market() {
    let mut desk = pair_desk();
    let id = desk.engine.place_pair(pair("a", Buy, None)).unwrap();
    let traded = desk.engine.pair(id).unwrap().clone();
    // Bought at 100.10 and sold at 50.00.
    assert_eq!((traded.status, traded.ratio), (PairStatus::Traded, Some(price("2.002"))));
    assert_eq!(traded.orders.len(), 2);
    let summary = desk.summary();
    assert_eq!(summary.account.position_qty("NOVA"), 100);
    assert_eq!(summary.account.position_qty("ATLS"), -200);
    assert_eq!(desk.engine.place_pair(pair("a", Buy, None)), Ok(id), "asked again");
    assert!(matches!(desk.engine.place_pair(pair("a", Sell, None)), Err(Error::Conflict(_))));
    assert_eq!(desk.engine.orders(1).len(), 2);

    let before = desk.summary().equity;
    desk.quote("NOVA", "80.00", "80.10");
    desk.quote("ATLS", "39.95", "40.00");
    let change = desk.summary().equity - before;
    assert_eq!(change, money("10.00"), "everything fell by a fifth");
    desk.quote("NOVA", "84.00", "84.10");
    assert_eq!(desk.summary().equity - before - change, money("400.00"));
}

#[test]
fn a_pair_trades_completely_or_not_at_all() {
    let mut desk = pair_desk();
    let mut refuse = |change: fn(&mut PairRequest)| {
        let mut request = pair("x", Buy, None);
        change(&mut request);
        let error = desk.engine.place_pair(request).unwrap_err();
        assert_eq!((desk.engine.orders(1).len(), desk.engine.pairs(1).count()), (0, 0));
        error
    };
    assert!(matches!(refuse(|pair| pair.second_qty = 1_001), Error::Conflict(_)));
    assert!(matches!(refuse(|pair| pair.second_qty = 0), Error::Invalid(_)));
    assert!(matches!(refuse(|pair| pair.second = "NOVA".into()), Error::Invalid(_)));
    assert!(matches!(refuse(|pair| pair.limit = Some(price("0"))), Error::Invalid(_)));
    assert!(matches!(refuse(|pair| pair.client_order_id = String::new()), Error::Invalid(_)));
    assert_eq!(refuse(|pair| pair.second = "NONE".into()), Error::NotFound("stock"));
    assert_eq!(refuse(|pair| pair.account = 9), Error::NotFound("account"));
    // With a limit, too little money is noticed right away and not only when it trades.
    let rich = |pair: &mut PairRequest| {
        (pair.first_qty, pair.second_qty, pair.limit) = (900, 900, Some(price("1")));
    };
    assert!(matches!(refuse(rich), Error::Rejected(Rejection::Funds { .. })));
}

#[test]
fn a_waiting_pair_trades_at_its_ratio_or_better() {
    let mut desk = pair_desk();
    let buy = desk.engine.place_pair(pair("buy", Buy, Some("1.9"))).unwrap();
    let sell = desk.engine.place_pair(pair("sell", Sell, Some("2.1"))).unwrap();
    // The middle prices are at the ratio, but nobody can trade at those.
    desk.quote("NOVA", "94.95", "95.05");
    desk.quote("ATLS", "50.00", "50.05");
    desk.engine.trade_pairs();
    assert_eq!(
        (status(&desk, buy), status(&desk, sell)),
        (PairStatus::Waiting, PairStatus::Waiting)
    );

    // Now the ratio is good enough, but there are too few shares.
    let few = Quote {
        symbol: "NOVA".into(),
        bid: price("94.90"),
        ask: price("95.00"),
        bid_size: 1_000,
        ask_size: 99,
    };
    desk.engine.update_quote(few).unwrap();
    desk.engine.trade_pairs();
    assert_eq!((status(&desk, buy), desk.engine.orders(1).len()), (PairStatus::Waiting, 0));
    desk.quote("NOVA", "94.90", "95.00");
    desk.engine.trade_pairs();
    assert_eq!(desk.engine.pair(buy).unwrap().ratio, Some(price("1.9")));

    desk.quote("NOVA", "106.00", "106.10");
    desk.engine.trade_pairs();
    assert_eq!(status(&desk, sell), PairStatus::Traded);
    assert!(desk.engine.pair(sell).unwrap().ratio.unwrap() >= price("2.1"));
    assert!(desk.summary().account.positions.values().all(|position| position.qty == 0));
    assert!(matches!(desk.engine.cancel_pair(sell), Err(Error::Conflict(_))));
}

#[test]
fn waiting_pairs_end_when_trading_stops_or_the_money_is_gone() {
    let mut desk = pair_desk();
    let halted = desk.engine.place_pair(pair("a", Buy, Some("1.5"))).unwrap();
    desk.engine.halt(1, "").unwrap();
    assert_eq!(status(&desk, halted), PairStatus::Ended);
    let refused = desk.engine.place_pair(pair("b", Buy, Some("1.5")));
    assert!(matches!(refused, Err(Error::Rejected(_))), "{refused:?}");
    desk.engine.resume(1).unwrap();

    let poor = desk.engine.place_pair(pair("c", Buy, Some("1.9"))).unwrap();
    desk.place("NOVA", Buy, 990, Pricing::Market);
    desk.quote("NOVA", "94.00", "94.10");
    desk.engine.trade_pairs();
    let ended = desk.engine.pair(poor).unwrap();
    assert!(ended.reason.as_ref().unwrap().contains("not enough funds"), "{ended:?}");
    assert!(ended.orders.is_empty());
    assert_eq!(desk.summary().account.position_qty("ATLS"), 0);

    desk.place("NOVA", Sell, 900, Pricing::Market);
    let stopped = desk.engine.place_pair(pair("d", Buy, Some("1.5"))).unwrap();
    desk.engine.set_loss_limit(1, Period::Day, Some(money("100"))).unwrap();
    desk.engine.enforce_loss_limits();
    assert_eq!(status(&desk, stopped), PairStatus::Ended);
}

#[test]
fn a_waiting_pair_follows_a_split_of_either_stock() {
    let mut desk = pair_desk();
    let buy = desk.engine.place_pair(pair("buy", Buy, Some("1.9"))).unwrap();
    let sell = desk.engine.place_pair(pair("sell", Sell, Some("2.1"))).unwrap();
    let odd = desk.engine.place_pair(pair("odd", Buy, Some("1.900001"))).unwrap();
    desk.engine.split("NOVA", 4).unwrap();
    let now = |desk: &Desk, id| {
        let request = &desk.engine.pair(id).unwrap().request;
        (request.first_qty, request.second_qty, request.limit.unwrap())
    };
    assert_eq!(now(&desk, buy), (400, 200, price("0.475")));
    assert_eq!(now(&desk, sell), (400, 200, price("0.525")));
    assert_eq!(now(&desk, odd).2, price("0.475"), "never worse than what was asked for");
    desk.engine.split("ATLS", 2).unwrap();
    assert_eq!(now(&desk, buy), (400, 400, price("0.95")));
    desk.engine.trade_pairs();
    assert_eq!(status(&desk, buy), PairStatus::Waiting, "a split is not a change in price");
    assert_eq!(desk.engine.place_pair(pair("buy", Buy, Some("1.9"))), Ok(buy), "asked again");
    let replayed = Engine::replay(desk.engine.take_unsaved());
    assert!(replayed.pairs(1).eq(desk.engine.pairs(1)));
}

/// Prices arrive one after the other. A new one next to an old one is not a ratio.
#[test]
fn a_crash_of_all_stocks_does_not_set_off_a_pair() {
    fastrand::seed(3);
    let mut desk = full_market("1000000");
    let mut ids = Vec::new();
    for (first, second) in [("NOVA", "ATLS"), ("ATLS", "NOVA")] {
        let middle = |symbol: &str| desk.engine.quote(symbol).unwrap().mid().as_f64();
        let now = middle(first) / middle(second);
        for (side, away) in [(Buy, 0.95), (Sell, 1.05)] {
            let mut request = pair(&ids.len().to_string(), side, None);
            (request.first, request.second) = (first.into(), second.into());
            (request.first_qty, request.second_qty) = (10, 10);
            request.limit = Some(Price::nearest(now * away, price("0.0001")));
            ids.push(desk.engine.place_pair(request).unwrap());
        }
    }
    for stocks in [-20.0, 30.0] {
        market::shock(&mut desk.engine, &market::Shock { stocks, ..market::Shock::default() });
    }
    assert!(ids.iter().all(|id| status(&desk, *id) == PairStatus::Waiting));
}

// ---- Price alerts ----

#[test]
fn an_alert_goes_off_once_and_from_its_own_side() {
    let mut desk = desk();
    desk.stock();
    desk.engine.set_time(5);
    let mut set = |at| desk.engine.set_alert(1, "NOVA", price(at)).unwrap();
    // The middle between bid and ask is 100.00.
    let (high, low) = (set("102.00"), set("98.00"));
    for at in ["100.00", "102.00", "0.00", "101.005"] {
        assert!(matches!(desk.engine.set_alert(1, "NOVA", price(at)), Err(Error::Invalid(_))));
    }
    assert_eq!(desk.engine.set_alert(1, "NONE", price("1")), Err(Error::NotFound("symbol")));
    let reached = |desk: &Desk, id| desk.engine.alert(id).unwrap().reached_at;
    desk.quote("NOVA", "100.98", "103.00");
    assert_eq!((reached(&desk, high), reached(&desk, low)), (None, None));
    desk.quote("NOVA", "101.00", "103.00");
    assert_eq!((reached(&desk, high), reached(&desk, low)), (Some(5), None));
    // A jump past the price counts too, and the other one does not go off again.
    desk.engine.set_time(6);
    desk.quote("NOVA", "90.00", "91.00");
    desk.quote("NOVA", "110.00", "111.00");
    assert_eq!((reached(&desk, high), reached(&desk, low)), (Some(5), Some(6)));

    desk.engine.remove_alert(high).unwrap();
    assert_eq!(desk.engine.remove_alert(high), Err(Error::NotFound("alert")));
    assert_eq!(desk.engine.alerts(1).count(), 1);
    let replayed = Engine::replay(desk.engine.take_unsaved());
    assert!(replayed.alerts(1).eq(desk.engine.alerts(1)));
    for n in 1..50 {
        desk.engine.set_alert(1, "NOVA", Price::from_cents(n)).unwrap();
    }
    assert!(desk.engine.set_alert(1, "NOVA", price("300.00")).is_err(), "50 is the most");
}

#[test]
fn alerts_follow_a_split_and_end_with_their_product() {
    let mut desk = split_desk();
    let stock = desk.engine.set_alert(1, "NOVA", price("101.00")).unwrap();
    let option = desk.engine.set_alert(1, OLD_CALL, price("4.00")).unwrap();
    desk.engine.split("NOVA", 4).unwrap();
    let alert = |desk: &Desk, id| desk.engine.alert(id).cloned();
    assert_eq!(alert(&desk, stock).unwrap().price, price("25.25"));
    let moved = alert(&desk, option).unwrap();
    assert_eq!((moved.symbol.as_str(), moved.price), ("NOVA-15JAN27-25C", price("1.00")));
    desk.quote("NOVA", "25.23", "25.25");
    assert_eq!(alert(&desk, stock).unwrap().reached_at, None);
    desk.quote("NOVA", "25.24", "25.26");
    assert!(alert(&desk, stock).unwrap().reached_at.is_some());
    while desk.engine.date() <= date("2027-01-15") {
        desk.engine.end_day();
    }
    assert_eq!(alert(&desk, option), None);
    assert!(alert(&desk, stock).is_some(), "it went off, and nobody has dismissed it yet");
}

// ---- Swaps ----

fn swap(desk: &mut Desk, maturity: &str) {
    let maturity = date(maturity);
    let product = Product::Swap { fixed_bps: 400, maturity, margin_bps: 200 };
    desk.list("SWAP", "0.01", SWAP_MULTIPLIER, product);
    desk.quote("SWAP", "99.99", "100.01");
    floating(desk, 4.5);
}

fn floating(desk: &mut Desk, rate: f64) {
    let curve = vec![CurvePoint { years: 0.25, rate }];
    desk.engine.update_rates(Rates { curve, ..Rates::default() });
}

/// What the swap paid, without the interest on cash.
fn swap_payments(desk: &Desk) -> Vec<Money> {
    let paid = |recorded: &Recorded| match &recorded.event {
        Event::SwapInterestPaid { amount, .. } => Some(*amount),
        _ => None,
    };
    desk.engine.activity(desk.account).iter().filter_map(paid).collect()
}

#[test]
fn a_swap_pays_the_difference_between_the_rates_every_night() {
    for (side, sign) in [(Buy, 1), (Sell, -1)] {
        let mut desk = desk();
        swap(&mut desk, "2027-01-12");
        let cash = desk.cash();
        desk.trade("SWAP", side, 3);
        assert_eq!(desk.cash(), cash, "nothing is paid up front");

        // From Monday to Tuesday: 4% less 4.5% on 300,000 for a day.
        desk.engine.end_day();
        assert_eq!(swap_payments(&desk), [money("-4.08").times(sign)]);
        // The floating rate falls, so now the buyer earns. A weekend counts as three days.
        floating(&mut desk, 3.0);
        for _ in 0..4 {
            desk.engine.end_day();
        }
        assert_eq!(desk.engine.date(), date("2027-01-11"));
        assert_eq!(swap_payments(&desk)[4], money("24.63").times(sign));

        desk.engine.end_day();
        let summary = desk.summary();
        assert!(!desk.engine.is_listed("SWAP") && summary.positions.is_empty());
        assert_eq!(swap_payments(&desk).len(), 6);
        // It ends at 100: the buyer paid 100.01, and the seller got 99.99.
        assert_eq!(summary.realized, money("-30"));
    }
}

#[test]
fn a_swap_hedges_a_bond_against_rising_rates() {
    let mut desk = full_market("1000000");
    desk.trade("GOV-JAN37", Buy, 100);
    let rise = market::Shock { rates: 100.0, ..market::Shock::default() };
    let alone = portfolio(&desk).profit(&rise);
    assert!(alone < -7_000.0, "{alone}");
    desk.trade("SWAP-JAN37", Sell, 1);
    let hedged = portfolio(&desk).profit(&rise);
    assert!(hedged.abs() < -alone / 20.0, "{hedged} is not much less than {alone}");
}

#[test]
fn the_risk_report_expects_the_interest_that_a_swap_pays() {
    let mut desk = full_market("1000000");
    desk.trade("SWAP-JAN57", Sell, 5);
    let tomorrow = market::Shock { days: 1, ..market::Shock::default() };
    let quiet = portfolio(&desk).profit(&tomorrow);
    let floating = desk.engine.rates().curve[0].rate;
    let interest = (floating - 4.5) / 100.0 / 365.0 * 500_000.0;
    // The price moves a little too, as the end comes closer.
    assert!((quiet - interest).abs() < 6.0, "{quiet}, and the interest is {interest}");
    desk.engine.end_day();
    let paid = swap_payments(&desk)[0].cents() as f64 / 100.0;
    assert!((paid - interest).abs() < 0.1, "{paid} is not {interest}");
}

// ---- Futures and currencies ----

#[test]
fn a_future_ties_up_margin_and_settles_every_day() {
    let mut desk = desk();
    desk.future();
    desk.trade("OIL-JAN27", Buy, 2);
    let summary = desk.summary();
    assert_eq!(summary.account.cash, money("100000"));
    assert_eq!(summary.margin, money("14398"));

    desk.quote("OIL-JAN27", "72.99", "73.01");
    assert_eq!(desk.cash(), money("100000"));
    desk.engine.end_day();
    // From 72.01 to 73.00 on 2,000 barrels.
    assert_eq!(desk.cash(), money("101980"));

    desk.quote("OIL-JAN27", "70.99", "71.01");
    desk.engine.end_day();
    assert_eq!(desk.cash(), money("97980"));
    desk.engine.end_day();
    let summary = desk.summary();
    assert!(!desk.engine.is_listed("OIL-JAN27"));
    assert_eq!((summary.account.cash, summary.equity), (money("97980"), money("97980")));
    assert_eq!((summary.realized, summary.margin), (money("-2020"), Money::ZERO));
}

#[test]
fn margin_limits_the_size_and_unrealized_gains_cannot_be_spent() {
    let mut desk = desk();
    desk.future();
    desk.refused("OIL-JAN27", Buy, 14, "not enough funds");
    desk.trade("OIL-JAN27", Buy, 13);
    desk.quote("OIL-JAN27", "73.99", "74.01");
    desk.refused("OIL-JAN27", Buy, 1, "not enough funds");
    // Getting out is always possible, even with less than nothing to spend.
    desk.quote("OIL-JAN27", "69.99", "70.01");
    assert!(desk.summary().buying_power < Money::ZERO);
    desk.trade("OIL-JAN27", Sell, 5);
}

#[test]
fn losing_too_much_margin_closes_the_position() {
    let mut desk = desk();
    desk.future();
    desk.stock();
    desk.trade("NOVA", Buy, 10);
    desk.trade("OIL-JAN27", Buy, 13);
    desk.quote("OIL-JAN27", "71.00", "71.02");
    desk.engine.enforce_margin();
    assert_eq!(desk.summary().account.position_qty("OIL-JAN27"), 13);
    desk.quote("OIL-JAN27", "69.00", "69.02");
    desk.engine.enforce_margin();
    let summary = desk.summary();
    assert_eq!(summary.account.position_qty("OIL-JAN27"), 0);
    assert_eq!(summary.account.position_qty("NOVA"), 10, "paid positions stay");
    let called = |event: &Recorded| matches!(event.event, Event::MarginCalled { .. });
    assert!(desk.engine.activity(desk.account).iter().any(called));
}

#[test]
fn currencies_are_exact_to_the_fifth_decimal() {
    let mut desk = desk();
    let product = Product::Fx { base: "EUR".into(), margin_bps: 500 };
    desk.list("EURUSD", "0.00001", 1_000, product);
    desk.quote("EURUSD", "1.08501", "1.08503");
    desk.trade("EURUSD", Sell, 100);
    assert_eq!(desk.summary().margin, money("5425.15"));
    desk.quote("EURUSD", "1.08399", "1.08401");
    desk.trade("EURUSD", Buy, 100);
    assert_eq!(desk.cash(), money("100100"));
}

// ---- Options ----

#[test]
fn options_pay_what_they_are_worth_at_expiry() {
    for (kind, strike, paid) in
        [(Call, "95.00", "500"), (Call, "105.00", "0"), (Put, "105.00", "500")]
    {
        let mut desk = desk();
        desk.stock();
        let symbol = desk.option(kind, strike, "2.00", "3.00");
        desk.trade(&symbol, Buy, 1);
        assert_eq!(desk.cash(), money("99700"));
        desk.engine.end_day();
        assert!(desk.engine.is_listed(&symbol));
        desk.engine.end_day();
        assert!(!desk.engine.is_listed(&symbol));
        assert_eq!(desk.cash(), money("99700") + money(paid), "{kind:?} {strike}");
    }
}

#[test]
fn writing_an_option_needs_margin_and_pays_out_at_expiry() {
    let mut desk = desk();
    desk.stock();
    let symbol = desk.option(Call, "95.00", "7.00", "8.00");
    desk.trade(&symbol, Sell, 2);
    let summary = desk.summary();
    assert_eq!(summary.account.cash, money("101400"));
    // 20% of the stock price for 200 shares, and a cent for rounding.
    assert_eq!(summary.margin, money("4000.01"));
    assert_eq!(summary.buying_power, money("101400") - money("1600") - money("4000.01"));
    desk.quote("NOVA", "119.00", "121.00");
    desk.engine.end_day();
    desk.engine.end_day();
    assert_eq!(desk.cash(), money("101400") - money("5000"));
}

#[test]
fn a_hedged_option_ties_up_only_what_it_can_lose() {
    let mut desk = desk();
    desk.stock();
    let sold = desk.option(Call, "100.00", "3.00", "3.10");
    let bought = desk.option(Call, "105.00", "1.00", "1.10");
    desk.trade(&bought, Buy, 5);
    let before = desk.summary().buying_power;
    desk.trade(&sold, Sell, 5);
    // Collected 1,500.00, and at worst it pays out 5.00 on 500 shares.
    assert_eq!(desk.summary().buying_power, before + money("1500") - money("2500"));

    // An order that could take the hedge away makes it count for nothing.
    let limit = Pricing::Limit(price("2.00"));
    let id = desk.place(&bought, Sell, 5, limit).id;
    assert!(desk.summary().buying_power < before - money("9000"));
    desk.engine.cancel(id).unwrap();

    // Whatever the stock does, the pair never loses more than that.
    desk.quote("NOVA", "299.00", "301.00");
    desk.engine.end_day();
    let cash = desk.cash();
    desk.engine.end_day();
    assert_eq!(desk.cash(), cash - money("2500"));
}

#[test]
fn shares_cover_a_call_that_was_sold() {
    let mut desk = desk();
    desk.stock();
    desk.trade("NOVA", Buy, 250);
    let symbol = desk.option(Call, "100.00", "3.00", "3.10");
    let before = desk.summary();
    desk.trade(&symbol, Sell, 2);
    let summary = desk.summary();
    assert_eq!(summary.buying_power, before.buying_power + money("600"));
    assert_eq!(summary.margin, Money::ZERO);
    // The 50 shares that are left cannot cover a third call.
    desk.trade(&symbol, Sell, 1);
    assert!(desk.summary().margin > money("1900"));
}

#[test]
fn a_strategy_trades_completely_or_not_at_all() {
    let mut desk = desk();
    desk.engine = Engine::default();
    desk.engine.start(date("2027-01-04")).unwrap();
    desk.account = desk.engine.open_account("Small", money("600"), Limits::default()).unwrap();
    desk.stock();
    let sold = desk.option(Call, "100.00", "3.00", "3.10");
    let bought = desk.option(Call, "105.00", "1.00", "1.10");
    // Far too little money to sell the call on its own.
    desk.refused(&sold, Sell, 1, "not enough funds");
    let spread = |qty: i64| [(sold.clone(), -qty), (bought.clone(), qty)];
    let orders = desk.engine.orders(desk.account).len();
    let result = desk.engine.place_together(desk.account, "big", &spread(3));
    assert!(matches!(result, Err(Error::Rejected(Rejection::Funds { .. }))), "{result:?}");
    let result = desk.engine.place_together(desk.account, "huge", &spread(1_001));
    assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    assert_eq!(desk.engine.orders(desk.account).len(), orders);

    let ids = desk.engine.place_together(desk.account, "ok", &spread(1)).unwrap();
    assert_eq!(desk.engine.place_together(desk.account, "ok", &spread(1)).unwrap(), ids);
    assert!(desk.engine.place_together(desk.account, "ok", &spread(2)).is_err());
    let summary = desk.summary();
    assert_eq!(summary.account.position_qty(&sold), -1);
    assert_eq!(summary.buying_power, money("600") + money("190") - money("500"));
}

#[test]
fn a_payoff_shows_the_limits_and_break_evens() {
    let desk = full_market("1000000");
    let option = |name: &str| format!("NOVA-15JAN27-{name}");
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.01, "{a} is not {b}");
    let spread = [(option("185C"), 1), (option("195C"), -1)];
    let payoff = strategy::preview(&desk.engine, &spread).unwrap();
    let cost = payoff.cost.cents() as f64 / 100.0;
    near(payoff.worst.unwrap(), -cost);
    near(payoff.best.unwrap(), 1_000.0 - cost);
    assert_eq!(payoff.break_evens.len(), 1);
    near(payoff.break_evens[0], 185.0 + cost / 100.0);
    assert!((20.0..60.0).contains(&payoff.chance_of_profit.unwrap()));

    let straddle = [(option("185C"), 1), (option("185P"), 1)];
    let payoff = strategy::preview(&desk.engine, &straddle).unwrap();
    assert_eq!((payoff.best, payoff.break_evens.len()), (None, 2));
    let naked = strategy::preview(&desk.engine, &[(option("185C"), -1)]).unwrap();
    assert_eq!(naked.worst, None);
    let mixed = [("NOVA".to_owned(), 1), ("HELX".to_owned(), 1)];
    assert!(strategy::preview(&desk.engine, &mixed).is_err());
    assert!(strategy::held(&desk.engine, desk.account, "NOVA").is_err());
}

#[test]
fn shares_are_sold_to_pay_for_a_covered_call() {
    let mut desk = desk();
    desk.engine = Engine::default();
    desk.engine.start(date("2027-01-04")).unwrap();
    desk.account = desk.engine.open_account("Small", money("10300"), Limits::default()).unwrap();
    desk.stock();
    let call = desk.option(Call, "100.00", "3.00", "3.10");
    let parts = [("NOVA".to_owned(), 100), (call.clone(), -1)];
    desk.engine.place_together(desk.account, "covered", &parts).unwrap();
    desk.quote("NOVA", "120.00", "120.10");
    while desk.engine.is_listed(&call) {
        desk.engine.end_day();
    }
    let owed = desk.cash();
    assert!(owed < Money::ZERO, "the call was paid in cash that was not there: {owed}");

    desk.engine.enforce_margin();
    let summary = desk.summary();
    let left = summary.account.position_qty("NOVA");
    assert!(summary.account.cash >= Money::ZERO, "{}", summary.account.cash);
    assert!(summary.account.cash < money("300") && left > 50, "sold too much: {left} left");
    // With the debt paid, nothing more is sold.
    desk.engine.enforce_margin();
    assert_eq!(desk.summary().account.position_qty("NOVA"), left);
}

// ---- Bonds ----

#[test]
fn a_bond_trades_with_its_interest_and_pays_coupons_until_it_is_repaid() {
    let mut desk = desk();
    desk.bond("2027-07-12");
    let bond = desk.engine.instrument("GOV").unwrap().clone();
    let accrued = bond.accrued(desk.engine.date());
    // 176 of the 184 days since 12 July, on a coupon of 30.00.
    assert_eq!(accrued, money("28.69"));
    desk.trade("GOV", Buy, 10);
    assert_eq!(desk.cash(), money("90000") - money("286.90"));
    assert_eq!(desk.summary().interest, Money::ZERO);

    while desk.engine.date() < date("2027-01-12") {
        desk.engine.end_day();
    }
    assert_eq!(desk.cash(), money("90000") - money("286.90") + money("300"));
    assert_eq!(desk.summary().interest, money("13.10"));
    while desk.engine.is_listed("GOV") {
        desk.engine.end_day();
    }
    assert_eq!(desk.engine.date(), date("2027-07-12"));
    let summary = desk.summary();
    assert_eq!(summary.account.cash, money("100000") - money("286.90") + money("600"));
    assert_eq!((summary.realized, summary.interest), (Money::ZERO, money("313.10")));
}

// ---- Repos ----

#[test]
fn borrowing_against_bonds_costs_interest_and_blocks_them() {
    let mut desk = desk();
    desk.bond("2030-07-12");
    desk.trade("GOV", Buy, 90);
    let before = desk.summary();
    let id = desk.repo(Direction::Borrow, 60, 7).unwrap();
    let repo = desk.engine.repos(desk.account).next().unwrap().clone();
    // 990.00 and 28.69 interest a bond, less 2%.
    assert_eq!(repo.cash, money("61121.40") - money("1222.43"));
    assert_eq!((repo.id, repo.rate_bps, repo.end), (id, 360, date("2027-01-11")));
    let summary = desk.summary();
    assert_eq!(summary.account.cash, before.account.cash + repo.cash);
    assert_eq!((summary.equity, summary.borrowed), (before.equity, repo.cash));

    desk.refused("GOV", Sell, 31, "30 are available");
    assert!(matches!(desk.repo(Direction::Borrow, 31, 1), Err(Error::Rejected(_))));
    desk.trade("GOV", Sell, 30);
    let cash = desk.cash();
    for _ in 0..5 {
        desk.engine.end_day();
    }
    assert_eq!(desk.engine.repos(desk.account).count(), 0);
    // 3.60% for 7 of 360 days.
    let interest = money("41.92");
    assert_eq!(desk.cash(), cash - repo.cash - interest);
    desk.trade("GOV", Sell, 60);
}

#[test]
fn a_loan_that_cannot_be_repaid_is_renewed() {
    let mut desk = desk();
    desk.bond("2030-07-12");
    desk.stock();
    desk.trade("GOV", Buy, 90);
    desk.repo(Direction::Borrow, 90, 1).unwrap();
    desk.trade("NOVA", Buy, 900);
    let owed = desk.summary().borrowed;
    desk.engine.end_day();
    let repos: Vec<_> = desk.engine.repos(desk.account).collect();
    assert_eq!(repos.len(), 1);
    assert!(repos[0].cash > owed, "the interest is added to the loan");
    assert!(desk.cash() >= Money::ZERO);
    desk.trade("NOVA", Sell, 900);
    desk.engine.end_day();
    assert_eq!(desk.engine.repos(desk.account).count(), 0);
}

#[test]
fn lending_cash_earns_interest() {
    let mut desk = desk();
    desk.bond("2030-07-12");
    desk.stock();
    assert!(matches!(desk.repo(Direction::Lend, 200, 1), Err(Error::Rejected(_))));
    assert!(matches!(desk.repo(Direction::Lend, 1, 2), Err(Error::Invalid(_))));
    let on_a_stock = desk.engine.open_repo(desk.account, Direction::Lend, "NOVA", 1, 1);
    assert!(matches!(on_a_stock, Err(Error::Invalid(_))));
    desk.repo(Direction::Lend, 50, 1).unwrap();
    let lent = desk.summary().lent;
    assert_eq!(desk.cash(), money("100000") - lent);
    assert_eq!(desk.summary().equity, money("100000"));
    desk.engine.end_day();
    // 3.50% for one day on 49,916.05.
    assert_eq!(desk.cash(), money("100004.85"));
    assert_eq!(desk.summary().interest, money("4.85"));
}

// ---- The simulated market ----

fn full_market(deposit: &str) -> Desk {
    let mut engine = Engine::default();
    market::list_products(&mut engine).unwrap();
    let limits = Limits { max_order_value: money("5000000"), ..Limits::default() };
    let account = engine.open_account("Test", money(deposit), limits).unwrap();
    Desk { engine, account, placed: 0 }
}

#[test]
fn prices_follow_from_each_other() {
    let desk = full_market("1000000");
    let mid = |symbol: &str| desk.engine.quote(symbol).unwrap().mid().as_f64();
    let bonds: Vec<f64> = desk
        .engine
        .market()
        .filter(|(instrument, _)| matches!(instrument.product, Product::Bond { .. }))
        .map(|(_, quote)| quote.mid().as_f64())
        .collect();
    assert_eq!(bonds.len(), 6);
    assert!(bonds.iter().all(|price| (90.0..110.0).contains(price)), "{bonds:?}");
    // Put-call parity: a call less a put is worth the stock less the discounted strike.
    let parity = mid("NOVA-15JAN27-185C") - mid("NOVA-15JAN27-185P");
    let expected = mid("NOVA") - 185.0 * (-0.043 * 11.0 / 365.25_f64).exp();
    assert!((parity - expected).abs() < 0.03, "{parity} and {expected}");
}

#[test]
fn scenarios_hurt_the_right_positions() {
    let mut desk = full_market("1000000");
    let crash = market::Shock { stocks: -20.0, ..market::Shock::default() };
    let rates = market::Shock { rates: 1.0, ..market::Shock::default() };
    desk.trade("NOVA", Buy, 100);
    let profit = |desk: &Desk, shock| portfolio(desk).profit(shock);
    let value = view_price(&desk, "NOVA") * 100.0;
    assert!((profit(&desk, &crash) + value * 0.2).abs() < 0.02);
    assert_eq!(profit(&desk, &rates), 0.0);
    desk.trade("NOVA-15JAN27-185P", Buy, 1);
    assert!(profit(&desk, &crash) > -value * 0.2 + 2_500.0, "the put protects the shares");
    desk.trade("GOV-JAN37", Buy, 50);
    let loss = profit(&desk, &rates);
    assert!((-45.0..-35.0).contains(&loss), "10-year bonds lose about 8 basis points: {loss}");
}

#[test]
fn a_coupon_is_not_a_loss() {
    let mut desk = full_market("1000000");
    // This bond pays 21.25 tomorrow.
    desk.trade("GOV-JAN37", Buy, 100);
    let tomorrow = market::Shock { days: 1, ..market::Shock::default() };
    let profit = portfolio(&desk).profit(&tomorrow);
    assert!((0.0..30.0).contains(&profit), "one day of interest is about 12.00: {profit}");
}

#[test]
fn a_dividend_is_not_a_loss_either() {
    let mut desk = full_market("1000000");
    desk.trade("NOVA", Buy, 100);
    let later = market::Shock { days: 60, ..market::Shock::default() };
    let profit = portfolio(&desk).profit(&later);
    assert!(profit.abs() < 0.02, "{profit}");
}

fn portfolio(desk: &Desk) -> Portfolio {
    Portfolio::of(&desk.engine, desk.account).unwrap()
}

#[test]
fn a_bad_day_is_about_as_bad_as_theory_says() {
    let mut desk = full_market("1000000");
    assert_eq!(portfolio(&desk).report().tomorrow.one_in_100, 0.0);
    desk.trade("NOVA", Buy, 100);
    let one = portfolio(&desk).report().tomorrow;
    // 18,740 of shares that move 32% a year, and 1.645 times that is a one in 20 day.
    let expected = 18_740.0 * 0.32 / 252.0_f64.sqrt() * 1.645;
    assert!((one.one_in_20 / expected - 1.0).abs() < 0.1, "{one:?}, not {expected}");
    assert!(one.one_in_20 < one.one_in_100 && one.one_in_20 < one.bad_day_average);
    assert_eq!(portfolio(&desk).report().tomorrow, one, "asking twice gives the same answer");

    // A put works like insurance, so the bad days get better.
    let put = "NOVA-15JAN27-185P";
    desk.trade(put, Buy, 1);
    assert!(portfolio(&desk).report().tomorrow.one_in_100 < one.one_in_100 * 0.75);
}

#[test]
fn selling_the_exposure_hedges_an_option() {
    let mut desk = full_market("1000000");
    desk.trade("NOVA-15JAN27-185C", Buy, 1);
    let rise = market::Shock { stocks: 1.0, ..market::Shock::default() };
    let before = portfolio(&desk).profit(&rise);
    let exposure = portfolio(&desk).report().exposures.remove(0);
    assert!((50.0..80.0).contains(&exposure.shares), "{exposure:?}");
    assert!(exposure.day < 0.0 && exposure.volatility > 0.0);

    desk.trade("NOVA", Sell, exposure.shares.round() as Qty);
    let after = portfolio(&desk);
    assert!(after.report().exposures[0].shares.abs() <= 0.51);
    // Options gain a little from any big move, but almost nothing from a small one.
    assert!(before > 80.0 && (0.0..before / 8.0).contains(&after.profit(&rise)));
}

#[test]
fn a_large_order_moves_the_price_and_a_small_one_does_not() {
    let price_after = |qty: Qty| {
        fastrand::seed(3);
        let mut desk = full_market("1000000");
        for _ in 0..30 {
            if qty > 0 {
                desk.place("NOVA", Buy, qty, Pricing::Market);
            }
            market::tick(&mut desk.engine);
        }
        desk.engine.quote("NOVA").unwrap().mid().as_f64()
    };
    let calm = price_after(0);
    assert_eq!(price_after(10), calm);
    // 30 pushes of 0.1% each, unless money runs out first.
    assert!(price_after(1_000) > calm * 1.004);
}

fn view_price(desk: &Desk, symbol: &str) -> f64 {
    desk.engine.quote(symbol).unwrap().mid().as_f64()
}

/// Random trading in every product, through many days. The books must balance to the cent.
#[test]
fn the_books_balance_across_all_products() {
    let threads: Vec<_> =
        (0..12).map(|seed| std::thread::spawn(move || trade_at_random(seed))).collect();
    let mut seen = BTreeSet::new();
    for thread in threads {
        seen.extend(thread.join().unwrap());
    }
    for kind in [
        "coupon_paid",
        "dividend_paid",
        "interest_paid",
        "loss_limit_reached",
        "alert_reached",
        "alert_split",
        "margin_called",
        "order_filled",
        "pair_ended",
        "pair_split",
        "pair_traded",
        "order_triggered",
        "position_expired",
        "position_settled",
        "option_used",
        "repo_closed",
        "repo_opened",
        "swap_interest_paid",
    ] {
        assert!(seen.contains(kind), "{kind} never happened: {seen:?}");
    }
}

fn try_to_rebalance(desk: &mut Desk, listed: &[(Instrument, Quote)], step: u64) {
    let stocks = listed.iter().filter(|(stock, _)| stock.product == Product::Stock);
    let wanted = stocks.map(|(stock, _)| (stock.symbol.clone(), fastrand::u32(0..=16))).collect();
    let open = desk.engine.orders(desk.account).filter(|order| order.status.is_open());
    for id in open.map(|order| order.id).collect::<Vec<_>>() {
        let _ = desk.engine.cancel(id);
    }
    let _ = desk.engine.rebalance(desk.account, &format!("part{step}"), &wanted);
}

fn try_a_pair(desk: &mut Desk, listed: &[(Instrument, Quote)], step: u64) {
    let stocks: Vec<&Quote> = listed
        .iter()
        .filter(|(stock, _)| stock.product == Product::Stock)
        .map(|(_, quote)| quote)
        .collect();
    let [first, second] = [0, 1].map(|_| stocks[fastrand::usize(..stocks.len())]);
    let ratio = first.mid().as_f64() / second.mid().as_f64();
    let near = Price::nearest(ratio * (0.9 + fastrand::f64() * 0.2), price("0.000001"));
    let _ = desk.engine.place_pair(PairRequest {
        account: desk.account,
        client_order_id: format!("pair{step}"),
        side: if fastrand::bool() { Buy } else { Sell },
        first: first.symbol.clone(),
        first_qty: fastrand::u64(1..=60),
        second: second.symbol.clone(),
        second_qty: fastrand::u64(1..=60),
        limit: (fastrand::u32(0..4) > 0).then_some(near),
    });
    let _ = desk.engine.cancel_pair(fastrand::u64(1..=30));
}

/// Returns the kinds of events that happened.
fn trade_at_random(seed: u64) -> BTreeSet<String> {
    let mut kinds = BTreeSet::new();
    fastrand::seed(seed);
    // Small accounts run into margin calls, and large ones hold more kinds of positions.
    let mut desk = full_market(["100000", "300000", "1000000"][seed as usize % 3]);
    if seed % 4 == 3 {
        desk.engine.set_loss_limit(desk.account, Period::Day, Some(money("4000"))).unwrap();
    }
    if seed % 4 >= 2 {
        desk.engine.set_loss_limit(desk.account, Period::Week, Some(money("7000"))).unwrap();
    }
    if seed % 3 == 2 {
        desk.engine.set_hedge(desk.account, "NOVA", Some(40)).unwrap();
    }
    let mut journal = desk.engine.take_unsaved();
    for step in 0..800 {
        let before = desk.engine.account(desk.account).unwrap().clone();
        let mut is_split = false;
        let date_before = desk.engine.date();
        desk.engine.set_time(step);
        let listed: Vec<(Instrument, Quote)> = desk
            .engine
            .market()
            .map(|(instrument, quote)| (instrument.clone(), quote.clone()))
            .collect();
        match fastrand::u32(0..20) {
            0..=9 => {
                let (instrument, quote) = &listed[fastrand::usize(..listed.len())];
                let side = if fastrand::bool() { Buy } else { Sell };
                let tick = instrument.tick.micros();
                let near = quote.price_for(side).micros() + fastrand::i64(-20..=9) * tick;
                let near = Price::from_micros(near.max(tick));
                let pricing = match fastrand::u32(0..3) {
                    0 => Pricing::Limit(near),
                    1 if side == Sell => Pricing::Stop { stop: near, limit: None },
                    _ => Pricing::Market,
                };
                desk.place(&instrument.symbol, side, fastrand::u64(1..=60), pricing);
            }
            10..=11 => {
                let (instrument, _) = &listed[fastrand::usize(..listed.len())];
                let direction = if fastrand::bool() { Direction::Borrow } else { Direction::Lend };
                let days = [1, 7, 30][fastrand::usize(..3)];
                let qty = fastrand::u64(1..=30);
                let symbol = &instrument.symbol;
                let _ = desk.engine.open_repo(desk.account, direction, symbol, qty, days);
            }
            12 => {
                let _ = desk.engine.cancel(fastrand::u64(1..=u64::from(desk.placed) + 1));
                let (instrument, quote) = &listed[fastrand::usize(..listed.len())];
                let near = quote.bid.micros() + fastrand::i64(-30..=30) * instrument.tick.micros();
                let near = Price::from_micros(near);
                let _ = desk.engine.set_alert(desk.account, &instrument.symbol, near);
                let _ = desk.engine.remove_alert(fastrand::u64(1..=20));
                try_a_pair(&mut desk, &listed, step);
            }
            13 if fastrand::u32(0..4) == 0 => {
                let move_by = |most: f64| (fastrand::f64() * 2.0 - 1.0) * most;
                let (stocks, oil, rates) = (move_by(15.0), move_by(20.0), move_by(60.0));
                let shock = market::Shock { stocks, oil, rates, ..market::Shock::default() };
                market::shock(&mut desk.engine, &shock);
            }
            13 if fastrand::u32(0..3) == 0 => {
                let stocks: Vec<_> =
                    listed.iter().filter(|(stock, _)| stock.product == Product::Stock).collect();
                let symbol = &stocks[fastrand::usize(..stocks.len())].0.symbol;
                let into = SPLITS[fastrand::usize(..SPLITS.len())];
                let equity = desk.summary().equity;
                is_split = desk.engine.split(symbol, into).is_ok();
                assert_eq!(desk.summary().equity, equity, "seed {seed}, step {step}");
                if is_split {
                    market::tick(&mut desk.engine);
                }
            }
            14 if fastrand::u32(0..4) == 0 => {
                for (option, _) in &listed {
                    let _ = desk.engine.use_option(desk.account, &option.symbol, 1);
                }
            }
            14 if fastrand::u32(0..4) == 0 => try_to_rebalance(&mut desk, &listed, step),
            13..=14 => {
                for _ in 0..fastrand::u32(1..=5) {
                    market::next_day(&mut desk.engine).unwrap();
                }
            }
            _ => (0..fastrand::u32(1..=30)).for_each(|_| market::tick(&mut desk.engine)),
        }
        for recorded in desk.engine.take_unsaved() {
            let text = serde_json::to_string(&recorded).unwrap();
            let kind = serde_json::to_value(&recorded.event).unwrap()["type"].clone();
            kinds.insert(kind.as_str().unwrap().to_owned());
            journal.push(serde_json::from_str(&text).unwrap());
        }

        let summary = desk.summary();
        assert_eq!(
            summary.equity - summary.account.deposited,
            summary.realized + summary.unrealized + summary.interest + summary.account.dividends
                - summary.account.fees,
            "seed {seed}, step {step}"
        );
        for (symbol, position) in &summary.account.positions {
            assert!(position.qty == 0 || desk.engine.is_listed(symbol), "{symbol}");
            assert!(position.qty != 0 || position.cost == Money::ZERO, "{symbol}");
        }
        // A stopped account only gets smaller, unless its shares were split.
        let now = desk.engine.date();
        let goes_on = |stop: &Stop| stop.period.start(now) <= date_before;
        if !is_split && before.stopped.as_ref().is_some_and(goes_on) {
            assert!(summary.account.stopped.is_some());
            for (symbol, position) in &summary.account.positions {
                let (now, was) = (position.qty, before.position_qty(symbol));
                assert!(now == 0 || now.signum() == was.signum() && now.abs() <= was.abs());
            }
        }
        for repo in desk.engine.repos(desk.account) {
            let held = summary.account.position_qty(&repo.symbol);
            assert!(repo.direction == Direction::Lend || held >= repo.qty as i64);
        }
    }

    let replayed = Engine::replay(journal);
    assert_eq!(replayed.account(desk.account), desk.engine.account(desk.account));
    assert!(replayed.orders(desk.account).eq(desk.engine.orders(desk.account)));
    assert!(replayed.repos(desk.account).eq(desk.engine.repos(desk.account)));
    assert!(replayed.alerts(desk.account).eq(desk.engine.alerts(desk.account)));
    check_breakdowns(&desk.engine, desk.account);
    check_trades(&desk.engine, desk.account);
    check_months(&desk.engine, desk.account);
    assert!(replayed.hedges(None).eq(desk.engine.hedges(None)));
    assert!(replayed.pairs(desk.account).eq(desk.engine.pairs(desk.account)));
    for pair in desk.engine.pairs(desk.account) {
        assert_eq!(pair.orders.len(), if pair.status == PairStatus::Traded { 2 } else { 0 });
        for order in pair.orders.iter().map(|id| desk.engine.order(*id).unwrap()) {
            assert_eq!(order.status, Status::Filled, "both or neither");
        }
        // The limit stays as it was when the pair traded, and so does the ratio.
        if let (Some(ratio), Some(limit)) = (pair.ratio, pair.request.limit) {
            let is_kept = if pair.request.side == Buy { ratio <= limit } else { ratio >= limit };
            assert!(is_kept, "{pair:?}");
        }
    }
    for alert in desk.engine.alerts(desk.account).filter(|alert| alert.reached_at.is_none()) {
        let now = desk.engine.quote(&alert.symbol).expect("only listed products").mid();
        assert!(if alert.rises { now < alert.price } else { now > alert.price }, "{alert:?}");
    }
    assert_eq!(replayed.date(), desk.engine.date());
    assert_eq!(replayed.statements(desk.account), desk.engine.statements(desk.account));
    reports_agree_with_the_orders(&desk);
    kinds
}

/// Whoever adds up the FIX reports has to end up with the same orders.
fn reports_agree_with_the_orders(desk: &Desk) {
    let (reports, _) = orders::reports(&desk.engine, desk.account, 0, usize::MAX);
    let (mut pieces, mut after) = (Vec::new(), 0);
    while after < desk.engine.last_event() {
        let (piece, up_to) = orders::reports(&desk.engine, desk.account, after, 7);
        pieces.extend(piece);
        after = up_to;
    }
    assert!(pieces == reports, "asking in pieces gives the same reports");

    let mut last = BTreeMap::new();
    let mut filled: BTreeMap<u64, u64> = BTreeMap::new();
    for report in &reports {
        let order = report.number(37).unwrap();
        let filled_now = filled.entry(order).or_default();
        if report.get(378) == Some("0") {
            let into = report.get(58).unwrap().strip_prefix("each share became ").unwrap();
            *filled_now *= into.parse::<u64>().unwrap();
        }
        *filled_now += report.number(32).unwrap_or(0);
        assert_eq!(report.number(14), filled.get(&order).copied());
        last.insert(order, report);
    }
    assert_eq!(last.len(), desk.engine.orders(desk.account).len());
    for order in desk.engine.orders(desk.account) {
        let report = last[&order.id];
        let is_open = order.status.is_open();
        assert_eq!(report.number(14), Some(order.filled));
        assert_eq!(report.number(38), Some(order.qty));
        assert_eq!(report.number(151), Some(if is_open { order.remaining() } else { 0 }));
        assert_eq!(report.get(99), order.stop.map(|stop| stop.to_string()).as_deref());
        let status = match order.status {
            Status::New => "0",
            Status::PartiallyFilled => "1",
            Status::Filled => "2",
            Status::Canceled => "4",
            Status::Expired => "C",
            Status::Rejected => "8",
        };
        assert_eq!(report.get(39), Some(status));
    }
}
