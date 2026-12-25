//! Risk figures: how much an account would gain or lose if the market moved.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::{
    domain::{AccountId, Date, Engine, Error, Instrument, Money, Product},
    market::{Shock, View, dividends_between},
    pricing::{self, Greeks},
};

/// How many possible nights to look at.
const NIGHTS: usize = 1_000;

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

/// How bad tomorrow could be, in dollars. Losses are above zero.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tomorrow {
    /// 19 of 20 days should be better than this.
    pub one_in_20: f64,
    /// 99 of 100 days should be better than this.
    pub one_in_100: f64,
    /// The average loss on the worst 5 of 100 days.
    pub bad_day_average: f64,
}

/// What an account's shares and options in one stock add up to.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Exposure {
    pub symbol: String,
    /// It gains and loses like this many shares do (delta).
    pub shares: f64,
    /// What those shares are worth.
    pub value: f64,
    /// How many shares that changes by if the stock rises 1% (gamma).
    pub shares_after_rise: f64,
    /// Profit or loss as one day passes (theta).
    pub day: f64,
    /// Profit or loss for one point more volatility (vega).
    pub volatility: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RiskReport {
    pub tomorrow: Tomorrow,
    pub exposures: Vec<Exposure>,
    pub sensitivities: Vec<Outcome>,
    pub stresses: Vec<Outcome>,
}

/// What an account holds, and the market it is in. It is a copy, so that the calculations do not
/// hold up the engine.
#[derive(Clone, Debug)]
pub struct Portfolio {
    view: View,
    positions: Vec<(Instrument, i64)>,
}

impl Portfolio {
    pub fn of(engine: &Engine, account: AccountId) -> Result<Self, Error> {
        let positions = engine.account(account)?.positions.iter();
        Ok(Portfolio {
            view: View::of(engine),
            positions: positions
                .filter(|(symbol, position)| position.qty != 0 && engine.is_listed(symbol))
                .filter_map(|(symbol, position)| {
                    Some((engine.instrument(symbol)?.clone(), position.qty))
                })
                .collect(),
        })
    }

    pub fn report(&self) -> RiskReport {
        let run = |list: &[(&str, Shock)]| {
            list.iter()
                .map(|(name, shock)| Outcome {
                    name: (*name).to_owned(),
                    profit: self.profit(shock),
                })
                .collect()
        };
        RiskReport {
            tomorrow: self.tomorrow(),
            exposures: self.exposures(),
            sensitivities: run(&SENSITIVITIES),
            stresses: run(&STRESSES),
        }
    }

    pub fn profit(&self, shock: &Shock) -> f64 {
        cents(self.value(&self.view.shocked(shock)) - self.value(&self.view))
    }

    fn exposures(&self) -> Vec<Exposure> {
        let mut list: BTreeMap<&str, Exposure> = BTreeMap::new();
        for (instrument, qty) in &self.positions {
            let symbol = match &instrument.product {
                Product::Stock => &instrument.symbol,
                Product::Option { underlying, .. } => underlying,
                _ => continue,
            };
            // A share is like an option that always moves with the stock.
            let share = Greeks { delta: 1.0, ..Greeks::default() };
            let greeks = self.view.theory(instrument).greeks.unwrap_or(share);
            let units = *qty as f64 * instrument.multiplier as f64;
            let spot = self.view.spot(symbol);
            let total = list.entry(symbol).or_default();
            total.shares += greeks.delta * units;
            total.value += greeks.delta * units * spot;
            total.shares_after_rise += greeks.gamma * units * spot / 100.0;
            total.day += greeks.theta * units;
            total.volatility += greeks.vega * units;
        }
        list.into_iter()
            .map(|(symbol, total)| Exposure {
                symbol: symbol.to_owned(),
                shares: cents(total.shares),
                value: cents(total.value),
                shares_after_rise: cents(total.shares_after_rise),
                day: cents(total.day),
                volatility: cents(total.volatility),
            })
            .collect()
    }

    /// Plays through many possible nights and looks at the bad ones (value at risk).
    fn tomorrow(&self) -> Tomorrow {
        let days = self.view.date.days_until(self.view.date.next_business_day());
        let morning = self.view.shocked(&Shock { days, ..CALM });
        let now = self.value(&self.view);
        // Always the same nights, so the figures change only if the positions or prices do.
        let mut random = fastrand::Rng::with_seed(1);
        let mut losses: Vec<f64> =
            (0..NIGHTS).map(|_| now - self.value(&morning.after_a_night(&mut random))).collect();
        losses.sort_by(|a, b| b.total_cmp(a));
        let bad = &losses[..NIGHTS / 20];
        Tomorrow {
            one_in_20: cents(losses[NIGHTS / 20]),
            one_in_100: cents(losses[NIGHTS / 100]),
            bad_day_average: cents(bad.iter().sum::<f64>() / bad.len() as f64),
        }
    }

    /// What one swap pays until a date if the floating rate stays where it is.
    fn swap_interest(&self, instrument: &Instrument, until: Date) -> f64 {
        let Product::Swap { fixed_bps, maturity, .. } = instrument.product else {
            return 0.0;
        };
        let years = self.view.date.years_until(until.min(maturity)).max(0.0);
        let floating = pricing::rate_at(&self.view.curve, 0.0);
        (f64::from(fixed_bps) / 100.0 - floating) * years * instrument.multiplier as f64
    }

    /// What everything is worth in a market, with what was paid out on the way there.
    fn value(&self, market: &View) -> f64 {
        let value = |(instrument, qty): &(Instrument, i64)| {
            // Coupons and dividends leave the value, but the account receives them. Built-up bond
            // interest counts too, or a passing day would look like a loss.
            let coupons = instrument.coupon_dates(self.view.date, market.date).len() as f64;
            let dividends = match instrument.product {
                Product::Stock => {
                    dividends_between(&instrument.symbol, self.view.date, market.date)
                }
                _ => 0.0,
            };
            let dollars = |money: Money| money.cents() as f64 / 100.0;
            *qty as f64
                * (market.theory(instrument).price * instrument.multiplier as f64
                    + dollars(instrument.accrued(market.date))
                    + coupons * dollars(instrument.coupon())
                    + dividends
                    + self.swap_interest(instrument, market.date))
        };
        self.positions.iter().map(value).sum()
    }
}

fn cents(amount: f64) -> f64 {
    (amount * 100.0).round() / 100.0
}
