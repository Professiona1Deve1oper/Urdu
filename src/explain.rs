//! Where a day's profit came from.
//!
//! The total is exact: it comes from the books. The part of it that prices caused is then divided
//! by moving the market of the evening before to that of the day in steps, one cause at a time, and
//! valuing what the account held that evening after each step. Whatever is left was not caused by
//! the market: trades of the day itself, and the gap between bid and ask.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::{
    domain::{AccountId, Date, Engine, Error, Instrument, Money, Statement},
    market::{View, next_report, usual_volatility},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// One stock moved, with everything that depends on it.
    Stock,
    /// A company reported its results. Options lose what they cost extra because of that.
    Report,
    /// People expect a stock to move more or less than before, which changes option prices.
    Volatility,
    Currency,
    Oil,
    Rates,
    Time,
    Trades,
    /// All of the above, for a day that started without saved closing prices.
    Prices,
    Interest,
    Dividends,
    Fees,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub cause: Cause,
    /// Which stock or currency.
    pub symbol: Option<String>,
    pub amount: Money,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Breakdown {
    pub date: Date,
    /// The evening that it counts from, unless the account is new.
    pub since: Option<Date>,
    pub total: Money,
    /// They add up to the total, to the cent.
    pub parts: Vec<Part>,
}

/// Without a date, it is about today so far.
pub fn of(engine: &Engine, account: AccountId, date: Option<Date>) -> Result<Breakdown, Error> {
    let deposited = engine.account(account)?.deposited;
    let date = date.unwrap_or(engine.date());
    let statements = engine.statements(account);
    let index = statements.partition_point(|statement| statement.date < date);
    let end = match statements.get(index).filter(|statement| statement.date == date) {
        Some(statement) => *statement,
        None if date == engine.date() => engine.statement(account)?,
        None => return Err(Error::NotFound("day")),
    };
    let before = index.checked_sub(1).map(|index| statements[index]);
    let zero = Money::ZERO;
    let start = before.unwrap_or(Statement {
        date,
        equity: deposited,
        realized: zero,
        unrealized: zero,
        interest: zero,
        dividends: zero,
        fees: zero,
    });

    let mut parts = Vec::new();
    let from_prices = end.realized + end.unrealized - start.realized - start.unrealized;
    let mut rest = (Cause::Trades, from_prices);
    if let Some(before) = before {
        match View::on_evening(engine, before.date) {
            Some(evening) => {
                let now = if date == engine.date() {
                    Some(View::of(engine))
                } else {
                    View::on_evening(engine, date)
                };
                let held = held(engine, account, index - 1);
                match now {
                    Some(now) => parts = by_market(&held, evening, &now),
                    None => rest.0 = Cause::Prices,
                }
            }
            None => rest.0 = Cause::Prices,
        }
    }
    rest.1 -= parts.iter().map(|part| part.amount).sum();
    let mut add = |cause, amount| parts.push(Part { cause, symbol: None, amount });
    add(rest.0, rest.1);
    add(Cause::Interest, end.interest - start.interest);
    add(Cause::Dividends, end.dividends - start.dividends);
    add(Cause::Fees, start.fees - end.fees);
    parts.retain(|part| part.amount != Money::ZERO);
    Ok(Breakdown {
        date,
        since: before.map(|before| before.date),
        total: end.equity - start.equity,
        parts,
    })
}

/// The causes of several days, each added up.
pub fn together(days: impl IntoIterator<Item = Breakdown>) -> Vec<Part> {
    let mut sums: BTreeMap<(u8, Option<String>), (Cause, Money)> = BTreeMap::new();
    for Part { cause, symbol, amount } in days.into_iter().flat_map(|day| day.parts) {
        sums.entry((cause as u8, symbol)).or_insert((cause, Money::ZERO)).1 += amount;
    }
    let parts =
        sums.into_iter().map(|((_, symbol), (cause, amount))| Part { cause, symbol, amount });
    parts.filter(|part| part.amount != Money::ZERO).collect()
}

/// What the account held on the evening of one of its statements.
fn held(engine: &Engine, account: AccountId, statement: usize) -> Vec<(&Instrument, i64)> {
    let evening = engine.held_on_evening(account, statement);
    evening.iter().filter_map(|(symbol, qty)| Some((engine.instrument(symbol)?, *qty))).collect()
}

/// Moves the market from one evening to a later moment, one cause after the other.
fn by_market(held: &[(&Instrument, i64)], evening: View, now: &View) -> Vec<Part> {
    // After a split, the old shares are valued at the old size.
    let now = now.with_shares_of(&evening);
    let mut view = evening;
    let mut value = value_of(held, &view);
    let mut step = |view: &View| {
        let before = std::mem::replace(&mut value, value_of(held, view));
        Money::from_cents(((value - before) * 100.0).round() as i64)
    };

    // Time passes first, with today's reports still to come.
    let reports = |symbol: &String| {
        next_report(symbol, view.date).is_some_and(|report| report.date <= now.date)
    };
    let mut awaited: BTreeSet<String> = usual_volatility().into_keys().filter(reports).collect();
    view = view.awaiting(awaited.clone());
    view.date = now.date;
    let time = step(&view);
    let mut parts = Vec::new();
    while let Some(symbol) = awaited.pop_first() {
        view = view.awaiting(awaited.clone());
        parts.push(Part { cause: Cause::Report, symbol: Some(symbol), amount: step(&view) });
    }
    for (symbol, spot) in now.spots() {
        view = view.at(symbol, spot, now.date);
        let cause = match symbol {
            symbol if View::is_oil(symbol) => Cause::Oil,
            symbol if View::is_currency(symbol) => Cause::Currency,
            _ => Cause::Stock,
        };
        let symbol = (cause != Cause::Oil).then(|| symbol.to_owned());
        parts.push(Part { cause, symbol, amount: step(&view) });
    }
    let symbols: Vec<String> = usual_volatility().into_keys().collect();
    for symbol in symbols {
        view = view.with_volatility(&symbol, now.volatility(&symbol));
        let amount = step(&view);
        parts.push(Part { cause: Cause::Volatility, symbol: Some(symbol), amount });
    }
    view.curve = now.curve.clone();
    parts.push(Part { cause: Cause::Rates, symbol: None, amount: step(&view) });
    parts.push(Part { cause: Cause::Time, symbol: None, amount: time });
    parts.sort_by_key(|part| part.cause as u8);
    parts
}

/// In dollars, without built-up interest, because interest is counted separately.
fn value_of(held: &[(&Instrument, i64)], view: &View) -> f64 {
    let value = |(instrument, qty): &(&Instrument, i64)| {
        let is_repaid = instrument.maturity().is_some_and(|maturity| maturity <= view.date);
        let price = if is_repaid { 100.0 } else { view.price(instrument) };
        price * instrument.multiplier as f64 * *qty as f64
    };
    held.iter().map(value).sum()
}
