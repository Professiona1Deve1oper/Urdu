//! A month of an account on one page, like the statement that a broker sends.
//!
//! It covers the days that have ended, so a report about the past never changes.

use serde::Serialize;

use crate::{
    domain::{AccountId, Date, Engine, Error, Money, Price, Qty, Statement, Trade},
    explain::Part,
    market::View,
    performance::{self, Performance},
};

/// How many of the best and of the worst trades to show.
const SHOWN: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MonthReport {
    pub name: String,
    /// The first day of the month.
    pub month: Date,
    /// Every month that has a report, oldest first.
    pub months: Vec<Date>,
    /// The first and the last day that it covers.
    pub from: Date,
    pub to: Date,
    /// Whether the month is over.
    pub is_complete: bool,
    pub start: Money,
    pub end: Money,
    pub change: Money,
    pub performance: Performance,
    pub interest: Money,
    pub dividends: Money,
    pub fees: Money,
    pub trades: Trades,
    pub holdings: Vec<Holding>,
    /// Where the change came from. They add up to it, to the cent.
    pub causes: Vec<Part>,
}

/// The trades that finished in the month, whenever they began.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Trades {
    pub finished: usize,
    pub won: usize,
    pub lost: usize,
    pub profit: Money,
    pub average_win: Option<Money>,
    pub average_loss: Option<Money>,
    /// The largest profit first.
    pub best: Vec<Trade>,
    /// The largest loss first.
    pub worst: Vec<Trade>,
    /// Fills in the month, also of trades that go on.
    pub fills: usize,
    pub traded: Money,
}

/// What the account held on the last evening.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Holding {
    pub symbol: String,
    pub name: String,
    pub qty: i64,
    /// Missing if the closing prices of that day were not saved yet.
    pub price: Option<Price>,
    /// Missing for products that pay their profit in cash every evening.
    pub value: Option<Money>,
}

/// Without a month, it is the latest one. The causes are left empty, because they take the most
/// work: `explain::of` finds them for one day at a time.
pub fn of(engine: &Engine, account: AccountId, month: Option<Date>) -> Result<MonthReport, Error> {
    let owner = engine.account(account)?;
    let statements = engine.statements(account);
    let mut months: Vec<Date> = statements.iter().map(|day| day.date.first_of_month()).collect();
    months.dedup();
    let month = month.or(months.last().copied()).ok_or(Error::NotFound("day that has ended"))?;
    let first = statements.partition_point(|day| day.date < month);
    let after = statements.partition_point(|day| day.date < month.add_months(1));
    let days = &statements[first..after];
    let (Some(from), Some(end)) = (days.first(), days.last()) else {
        return Err(Error::NotFound("month"));
    };
    let before = first.checked_sub(1).map(|index| &statements[index]);
    let start = before.map_or(owner.deposited, |day| day.equity);
    let grown = |total: fn(&Statement) -> Money| total(end) - before.map_or(Money::ZERO, total);

    Ok(MonthReport {
        name: owner.name.clone(),
        month,
        months,
        from: from.date,
        to: end.date,
        is_complete: engine.date() >= month.add_months(1),
        start,
        end: end.equity,
        change: end.equity - start,
        performance: performance::measure(start, days),
        interest: grown(|day| day.interest),
        dividends: grown(|day| day.dividends),
        fees: grown(|day| day.fees),
        trades: trades(engine, account, month, end.date),
        holdings: holdings(engine, account, after - 1, end.date),
        causes: Vec::new(),
    })
}

fn trades(engine: &Engine, account: AccountId, from: Date, to: Date) -> Trades {
    let is_inside = |date: Date| from <= date && date <= to;
    let mut finished = engine.trades(account);
    finished.retain(|trade| trade.closed.is_some_and(is_inside));
    finished.sort_by_key(|trade| trade.profit);
    let zero = Money::ZERO;
    let lost: Vec<&Trade> = finished.iter().filter(|trade| trade.profit < zero).collect();
    let won: Vec<&Trade> = finished.iter().rev().filter(|trade| trade.profit > zero).collect();
    let shown =
        |trades: &[&Trade]| trades.iter().take(SHOWN).map(|trade| (*trade).clone()).collect();

    let mut traded = Money::ZERO;
    let mut fills = 0;
    for fill in engine.fills(account) {
        if let (true, Some(instrument)) =
            (is_inside(engine.date_of(fill.seq)), engine.instrument(fill.symbol))
        {
            fills += 1;
            traded += instrument.value(fill.price, fill.qty as i64).abs();
        }
    }
    Trades {
        finished: finished.len(),
        won: won.len(),
        lost: lost.len(),
        profit: finished.iter().map(|trade| trade.profit).sum(),
        average_win: average(&won),
        average_loss: average(&lost),
        best: shown(&won),
        worst: shown(&lost),
        fills,
        traded,
    }
}

fn average(trades: &[&Trade]) -> Option<Money> {
    let sum: Money = trades.iter().map(|trade| trade.profit).sum();
    (!trades.is_empty()).then(|| sum.prorate(1, trades.len() as Qty))
}

/// The most valuable first.
fn holdings(engine: &Engine, account: AccountId, statement: usize, date: Date) -> Vec<Holding> {
    let close = engine.market_close(date);
    let evening = View::on_evening(engine, date);
    let mut holdings: Vec<Holding> = engine
        .held_on_evening(account, statement)
        .iter()
        .filter_map(|(symbol, qty)| {
            let instrument = engine.instrument(symbol)?;
            // Options, bonds and swaps have no closing price of their own. It follows from others.
            let price = close.and_then(|(_, close)| close.prices.get(symbol).copied());
            let model = |view: &View| Price::nearest(view.price(instrument), instrument.tick);
            let price = price.or_else(|| evening.as_ref().map(model));
            Some(Holding {
                symbol: symbol.clone(),
                name: instrument.name.clone(),
                qty: *qty,
                price,
                value: price
                    .filter(|_| !instrument.is_margined())
                    .map(|price| instrument.value(price, *qty)),
            })
        })
        .collect();
    holdings.sort_by_key(|holding| std::cmp::Reverse(holding.value.map(Money::abs)));
    holdings
}
