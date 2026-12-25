//! What a combination of a stock and its options earns at every price.

use serde::Serialize;

use crate::{
    domain::{AccountId, Engine, Error, Fee, Instrument, Money, OptionKind, Product, Side},
    market::View,
};

/// How far the chart reaches on both sides of the price, as a share of it.
const REACH: f64 = 0.25;
const STEPS: i32 = 100;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Payoff {
    pub underlying: String,
    pub spot: f64,
    /// When the first option expires.
    pub expiry: Option<crate::domain::Date>,
    /// What was paid to get in, fees included. Negative if money was received.
    pub cost: Money,
    pub points: Vec<Outcome>,
    /// Prices where it neither earns nor loses at expiry.
    pub break_evens: Vec<f64>,
    /// At expiry, and empty if there is no limit.
    pub best: Option<f64>,
    pub worst: Option<f64>,
    /// In percent, if the stock moves as the options are priced for.
    pub chance_of_profit: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Outcome {
    /// Price of the stock.
    pub price: f64,
    pub today: f64,
    pub at_expiry: f64,
}

struct Leg<'a> {
    instrument: &'a Instrument,
    qty: i64,
}

/// For something that is not traded yet: buys at the ask and sells at the bid.
pub fn preview(engine: &Engine, legs: &[(String, i64)]) -> Result<Payoff, Error> {
    let mut cost = Money::ZERO;
    for (symbol, qty) in legs {
        let (instrument, quote) =
            engine.instrument(symbol).zip(engine.quote(symbol)).ok_or(Error::NotFound("symbol"))?;
        if !(1..=1_000_000).contains(&qty.unsigned_abs()) {
            return Err(Error::Invalid("quantities can be 1 to 1,000,000".into()));
        }
        let side = if *qty > 0 { Side::Buy } else { Side::Sell };
        let value = instrument.value(quote.price_for(side), *qty);
        let fee: Fee = instrument.fee;
        cost += value + fee.total(value.abs(), qty.unsigned_abs());
    }
    payoff(engine, legs, cost)
}

/// For everything that an account holds in a stock and its options.
pub fn held(engine: &Engine, account: AccountId, underlying: &str) -> Result<Payoff, Error> {
    let account = engine.account(account)?;
    let (mut legs, mut cost) = (Vec::new(), Money::ZERO);
    for (symbol, position) in &account.positions {
        let is_part = engine.instrument(symbol).is_some_and(|instrument| {
            instrument.symbol == underlying || instrument.underlying() == Some(underlying)
        });
        if is_part && position.qty != 0 {
            legs.push((symbol.clone(), position.qty));
            cost += position.cost;
        }
    }
    payoff(engine, &legs, cost)
}

fn payoff(engine: &Engine, legs: &[(String, i64)], cost: Money) -> Result<Payoff, Error> {
    let legs: Vec<Leg> = legs
        .iter()
        .filter_map(|(symbol, qty)| Some(Leg { instrument: engine.instrument(symbol)?, qty: *qty }))
        .collect();
    let underlying = match legs.first().map(|leg| leg.instrument) {
        Some(Instrument { symbol, product: Product::Stock, .. }) => symbol,
        Some(Instrument { product: Product::Option { underlying, .. }, .. }) => underlying,
        Some(_) => return Err(Error::Invalid("only stocks and their options can be used".into())),
        None => return Err(Error::NotFound("position in this stock or its options")),
    };
    let fits = |instrument: &Instrument| {
        instrument.symbol == *underlying || instrument.underlying() == Some(underlying)
    };
    if !legs.iter().all(|leg| fits(leg.instrument)) {
        return Err(Error::Invalid("all parts have to be about the same stock".into()));
    }

    let view = View::of(engine);
    let spot = view.spot(underlying);
    let expiry = legs.iter().filter_map(|leg| leg.instrument.expiry()).min();
    let end = expiry.unwrap_or(view.date);
    let paid = cost.cents() as f64 / 100.0;
    let profit = |price: f64, date| {
        let view = view.at(underlying, price, date);
        let value = |leg: &Leg| {
            view.theory(leg.instrument).price * leg.qty as f64 * leg.instrument.multiplier as f64
        };
        legs.iter().map(value).sum::<f64>() - paid
    };

    // The strike prices are the corners of the chart, so it needs a point at each of them.
    let strikes = legs.iter().filter_map(|leg| match leg.instrument.product {
        Product::Option { strike, .. } => Some(strike.as_f64()),
        _ => None,
    });
    let mut prices: Vec<f64> = (-STEPS..=STEPS)
        .map(|step| spot * (1.0 + REACH * f64::from(step) / f64::from(STEPS)))
        .chain(strikes.clone())
        .collect();
    prices.sort_by(f64::total_cmp);
    prices.dedup();
    let points: Vec<Outcome> = prices
        .into_iter()
        .map(|price| Outcome {
            price,
            today: profit(price, view.date),
            at_expiry: profit(price, end),
        })
        .collect();

    // Break-evens can be outside of the chart, so look from almost nothing to three times the price.
    let wide: Vec<(f64, f64)> = [0.01]
        .into_iter()
        .chain(points.iter().map(|point| point.price))
        .chain([spot * 3.0])
        .map(|price| (price, profit(price, end)))
        .collect();
    let break_evens = wide
        .windows(2)
        .filter(|pair| (pair[0].1 < 0.0) != (pair[1].1 < 0.0))
        .map(|pair| {
            let ((a, low), (b, high)) = (pair[0], pair[1]);
            a + (b - a) * -low / (high - low)
        })
        .collect();
    // Above all strike prices only shares and calls still move.
    let rising: i64 = legs
        .iter()
        .filter(|leg| {
            !matches!(leg.instrument.product, Product::Option { kind: OptionKind::Put, .. })
        })
        .map(|leg| leg.qty * leg.instrument.multiplier as i64)
        .sum();
    let profits = || wide.iter().map(|(_, profit)| *profit);
    Ok(Payoff {
        underlying: underlying.clone(),
        spot,
        expiry,
        cost,
        break_evens,
        best: (rising <= 0).then(|| profits().fold(f64::MIN, f64::max)),
        worst: (rising >= 0).then(|| profits().fold(f64::MAX, f64::min)),
        chance_of_profit: (end > view.date)
            .then(|| view.chance(underlying, end, |price| profit(price, end) > 0.0) * 100.0),
        points,
    })
}
