//! How an account has done, day by day.

use serde::Serialize;

use crate::domain::{AccountId, Date, Engine, Error, Money, Statement};

/// Trading days in a year, to compare daily moves with yearly ones.
const DAYS_IN_YEAR: f64 = 252.0;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Performance {
    /// Oldest first.
    pub days: Vec<Day>,
    /// In percent, over all of these days.
    pub total_return: f64,
    /// The largest fall from a high point to a later low point, in percent.
    pub largest_fall: f64,
    /// How much the value typically moves in a year, in percent. It needs a few days of history.
    pub volatility: Option<f64>,
    pub best: Option<Day>,
    pub worst: Option<Day>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Day {
    pub date: Date,
    pub equity: Money,
    pub change: Money,
    /// The change in percent of the value the day before.
    pub percent: f64,
}

pub fn of(engine: &Engine, account: AccountId) -> Result<Performance, Error> {
    let deposited = engine.account(account)?.deposited;
    Ok(measure(deposited, engine.statements(account)))
}

/// Starts with what the account was worth before the first of these days.
pub fn measure(start: Money, statements: &[Statement]) -> Performance {
    let mut previous = start;
    let days: Vec<Day> = statements
        .iter()
        .map(|&Statement { date, equity, .. }| {
            let change = equity - previous;
            let day = Day { date, equity, change, percent: percent(change, previous) };
            previous = equity;
            day
        })
        .collect();

    let (mut peak, mut largest_fall) = (start, 0.0_f64);
    for day in &days {
        peak = peak.max(day.equity);
        largest_fall = largest_fall.max(percent(peak - day.equity, peak));
    }
    let count = days.len() as f64;
    let mean = days.iter().map(|day| day.percent).sum::<f64>() / count.max(1.0);
    let squares: f64 = days.iter().map(|day| (day.percent - mean).powi(2)).sum();
    let volatility =
        (days.len() >= 5).then(|| (squares / (count - 1.0)).sqrt() * DAYS_IN_YEAR.sqrt());
    Performance {
        total_return: percent(previous - start, start),
        largest_fall,
        volatility,
        best: days.iter().copied().max_by_key(|day| day.change),
        worst: days.iter().copied().min_by_key(|day| day.change),
        days,
    }
}

fn percent(part: Money, whole: Money) -> f64 {
    if whole <= Money::ZERO { 0.0 } else { part.cents() as f64 / whole.cents() as f64 * 100.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_changes_and_the_largest_fall() {
        let values = [1_100_00, 990_00, 1_045_00, 1_210_00];
        let statements: Vec<Statement> = (4..)
            .zip(values)
            .map(|(day, cents)| Statement {
                date: Date::new(2027, 1, day),
                equity: Money::from_cents(cents),
                realized: Money::ZERO,
                unrealized: Money::ZERO,
                interest: Money::ZERO,
                dividends: Money::ZERO,
                fees: Money::ZERO,
            })
            .collect();
        let result = measure(Money::from_cents(1_000_00), &statements);
        assert!((result.total_return - 21.0).abs() < 1e-9);
        // From 1,100 down to 990.
        assert!((result.largest_fall - 10.0).abs() < 1e-9);
        assert_eq!(result.best.unwrap().change, Money::from_cents(165_00));
        assert_eq!(result.worst.unwrap().date, Date::new(2027, 1, 5));
        assert_eq!(result.volatility, None);
        assert_eq!(measure(Money::ZERO, &[]).total_return, 0.0);
    }
}
