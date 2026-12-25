//! Risk figures: how much an account would gain or lose if the market moved.

use serde::Serialize;

use crate::{
    domain::{AccountId, Engine, Error, Product},
    market::{Shock, View, dividends_between},
};

const CALM: Shock =
    Shock { stocks: 0.0, currencies: 0.0, oil: 0.0, rates: 0.0, volatility: 0.0, days: 0 };

/// One small move at a time.
const SENSITIVITIES: [(&str, Shock); 6] = [
    ("Stocks up 1%", Shock { stocks: 1.0, ..CALM }),
    ("Interest rates up 0.01%", Shock { rates: 1.0, ..CALM }),
    ("Volatility up 1 point", Shock { volatility: 1.0, ..CALM }),
    ("Currencies up 1% against the dollar", Shock { currencies: 1.0, ..CALM }),
    ("Oil up 1%", Shock { oil: 1.0, ..CALM }),
    ("One day passes", Shock { days: 1, ..CALM }),
];

/// Bad days, where many things move together.
const STRESSES: [(&str, Shock); 4] = [
    (
        "Stock market crash: stocks -20%, volatility +25 points, rates -0.75%",
        Shock {
            stocks: -20.0,
            volatility: 25.0,
            rates: -75.0,
            currencies: -3.0,
            oil: -15.0,
            days: 0,
        },
    ),
    ("Rate shock: rates +1%, stocks -5%", Shock { rates: 100.0, stocks: -5.0, ..CALM }),
    (
        "Oil spike: oil +30%, stocks -4%, rates +0.25%",
        Shock { oil: 30.0, stocks: -4.0, rates: 25.0, ..CALM },
    ),
    (
        "Strong rally: stocks +10%, volatility -8 points",
        Shock { stocks: 10.0, volatility: -8.0, ..CALM },
    ),
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Outcome {
    pub name: String,
    /// In dollars. This is an estimate, not an amount in the books.
    pub profit: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RiskReport {
    pub sensitivities: Vec<Outcome>,
    pub stresses: Vec<Outcome>,
}

pub fn report(engine: &Engine, account: AccountId) -> Result<RiskReport, Error> {
    engine.account(account)?;
    let view = View::of(engine);
    let run = |list: &[(&str, Shock)]| {
        list.iter()
            .map(|(name, shock)| Outcome {
                name: (*name).to_owned(),
                profit: profit(engine, account, &view, shock),
            })
            .collect()
    };
    Ok(RiskReport { sensitivities: run(&SENSITIVITIES), stresses: run(&STRESSES) })
}

/// Prices every position before and after the move.
pub fn profit(engine: &Engine, account: AccountId, view: &View, shock: &Shock) -> f64 {
    let after = view.shocked(shock);
    let Ok(account) = engine.account(account) else {
        return 0.0;
    };
    let total: f64 = account
        .positions
        .iter()
        .filter(|(symbol, position)| position.qty != 0 && engine.is_listed(symbol))
        .filter_map(|(symbol, position)| Some((engine.instrument(symbol)?, position.qty)))
        .map(|(instrument, qty)| {
            // Built-up bond interest counts too, or a passing day would look like a loss.
            let value = |view: &View| {
                view.theory(instrument).price * instrument.multiplier as f64
                    + instrument.accrued(view.date).cents() as f64 / 100.0
            };
            // Coupons and dividends leave the value, but the account receives them.
            let paid = instrument.coupon_dates(view.date, after.date).len() as f64
                * instrument.coupon().cents() as f64
                / 100.0
                + match instrument.product {
                    Product::Stock => dividends_between(&instrument.symbol, view.date, after.date),
                    _ => 0.0,
                };
            qty as f64 * (value(&after) + paid - value(view))
        })
        .sum();
    (total * 100.0).round() / 100.0
}
