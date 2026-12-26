//! Pricing models. They produce estimates in floating point, which only ever become quotes and
//! risk figures. The accounts are kept in exact amounts, in `domain`.

use serde::Serialize;

use crate::domain::{CurvePoint, Date, Instrument, OptionKind, Product};

/// The rate for `years`, in percent, along straight lines between the points of the curve.
pub fn rate_at(curve: &[CurvePoint], years: f64) -> f64 {
    let after = curve.iter().position(|point| point.years >= years);
    match (after, curve.last()) {
        (_, None) => 0.0,
        (Some(0), _) => curve[0].rate,
        (None, Some(last)) => last.rate,
        (Some(i), _) => {
            let (a, b) = (curve[i - 1], curve[i]);
            a.rate + (b.rate - a.rate) * (years - a.years) / (b.years - a.years)
        }
    }
}

/// What 1.00 paid after `years` is worth today, with `spread` percent on top of the curve.
pub fn discount(curve: &[CurvePoint], years: f64, spread: f64) -> f64 {
    (-(rate_at(curve, years) + spread) / 100.0 * years).exp()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Greeks {
    pub price: f64,
    /// Change in price for 1.00 more on the underlying.
    pub delta: f64,
    /// Change in delta for 1.00 more on the underlying.
    pub gamma: f64,
    /// Change in price for one percentage point more volatility.
    pub vega: f64,
    /// Change in price as one day passes.
    pub theta: f64,
}

/// Steps in the tree of prices. More are more exact, and slower.
const STEPS: usize = 60;

/// An option on a stock. Rate and volatility are fractions, and times are in years.
#[derive(Clone, Copy, Debug)]
pub struct Contract<'a> {
    pub kind: OptionKind,
    /// The price of the stock, less all dividends that it pays until the option expires.
    pub spot: f64,
    pub strike: f64,
    pub years: f64,
    pub rate: f64,
    pub volatility: f64,
    /// When those dividends are paid, and how much for a share.
    pub dividends: &'a [(f64, f64)],
}

impl Contract<'_> {
    /// The price of an option that can be used at any time from `first` on.
    ///
    /// Black-Scholes gives the price without that right. A tree of possible prices (Cox, Ross and
    /// Rubinstein) then tells what the right is worth: once with it and once without, so that
    /// most of the error of the tree cancels out.
    pub fn price(&self, first: f64) -> f64 {
        let right = if self.may_be_early() { self.right_to_use_early(first).price } else { 0.0 };
        self.without_right().price + right
    }

    /// The price and how it reacts, for an option that can be used from now on.
    pub fn greeks(&self) -> Greeks {
        let plain = self.without_right();
        if !self.may_be_early() {
            return plain;
        }
        let right = self.right_to_use_early(0.0);
        let shaky = Contract { volatility: self.volatility + 0.01, ..*self };
        Greeks {
            price: plain.price + right.price,
            delta: plain.delta + right.delta,
            gamma: plain.gamma + right.gamma,
            theta: plain.theta + right.theta,
            vega: plain.vega + shaky.right_to_use_early(0.0).price - right.price,
        }
    }

    fn without_right(&self) -> Greeks {
        let Contract { kind, spot, strike, years, rate, volatility, .. } = *self;
        black_scholes(kind, spot, strike, years, rate, volatility)
    }

    fn may_be_early(&self) -> bool {
        let has_reason = match self.kind {
            // Only for a dividend. Otherwise it is better to pay the strike later.
            OptionKind::Call => !self.dividends.is_empty(),
            // The strike earns interest.
            OptionKind::Put => self.rate > 0.0,
        };
        has_reason && self.years > 0.0 && self.volatility > 0.0 && self.spot > 0.0
    }

    fn right_to_use_early(&self, first: f64) -> Greeks {
        let step = self.years / STEPS as f64;
        let up = (self.volatility * step.sqrt()).exp();
        let discount = (-self.rate * step).exp();
        let rise = ((1.0 / discount - 1.0 / up) / (up - 1.0 / up)).clamp(0.0, 1.0);
        let (rise, fall) = (rise * discount, (1.0 - rise) * discount);
        let sign = match self.kind {
            OptionKind::Call => 1.0,
            OptionKind::Put => -1.0,
        };
        let price = |step: usize, ups: usize| self.spot * up.powi(2 * ups as i32 - step as i32);
        let powers: [f64; STEPS + 1] = std::array::from_fn(|ups| up.powi(2 * ups as i32));

        // For each price after the last step: with the right, and without it.
        let mut with: [f64; STEPS + 1] =
            std::array::from_fn(|ups| (sign * (price(STEPS, ups) - self.strike)).max(0.0));
        let mut without = with;
        let mut nodes = [[0.0; 3]; 3];
        for at in (0..STEPS).rev() {
            for value in [&mut with, &mut without] {
                for ups in 0..=at {
                    value[ups] = rise * value[ups + 1] + fall * value[ups];
                }
            }
            let time = at as f64 * step;
            if time >= first {
                let later: f64 = self
                    .dividends
                    .iter()
                    .filter(|(paid, _)| *paid > time)
                    .map(|(_, amount)| amount)
                    .sum();
                let (low, less) = (price(at, 0), later - self.strike);
                for (value, times) in with[..=at].iter_mut().zip(&powers) {
                    let used = sign * (low * times + less);
                    // Quicker than `max`, which also looks after values that are not numbers.
                    *value = if used > *value { used } else { *value };
                }
            }
            if at < 3 {
                for ups in 0..=at {
                    nodes[at][ups] = with[ups] - without[ups];
                }
            }
        }
        let slope = |at: usize, ups: usize| {
            (nodes[at][ups + 1] - nodes[at][ups]) / (price(at, ups + 1) - price(at, ups))
        };
        Greeks {
            price: nodes[0][0],
            delta: slope(1, 0),
            gamma: (slope(2, 1) - slope(2, 0)) / ((price(2, 2) - price(2, 0)) / 2.0),
            theta: (nodes[2][1] - nodes[0][0]) / (2.0 * step) / 365.0,
            vega: 0.0,
        }
    }
}

/// Black-Scholes for an option that can only be exercised at expiry. Rate and volatility are
/// fractions, so 0.25 is 25%.
pub fn black_scholes(
    kind: OptionKind,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
) -> Greeks {
    let sign = match kind {
        OptionKind::Call => 1.0,
        OptionKind::Put => -1.0,
    };
    if years <= 0.0 || volatility <= 0.0 {
        let price = (sign * (spot - strike)).max(0.0);
        return Greeks { price, delta: if price > 0.0 { sign } else { 0.0 }, ..Greeks::default() };
    }
    let spread = volatility * years.sqrt();
    let d1 = ((spot / strike).ln() + (rate + volatility * volatility / 2.0) * years) / spread;
    let d2 = d1 - spread;
    let owed = strike * (-rate * years).exp();
    let density = (-d1 * d1 / 2.0).exp() / std::f64::consts::TAU.sqrt();
    let decay = -spot * density * volatility / (2.0 * years.sqrt())
        - sign * rate * owed * normal(sign * d2);
    Greeks {
        price: sign * (spot * normal(sign * d1) - owed * normal(sign * d2)),
        delta: sign * normal(sign * d1),
        gamma: density / (spot * spread),
        vega: spot * density * years.sqrt() / 100.0,
        theta: decay / 365.0,
    }
}

/// The chance that a standard normal variable is below `x`, to about 7 decimals (Abramowitz and
/// Stegun, formula 26.2.17).
fn normal(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.231_641_9 * x.abs());
    let series = t
        * (0.319_381_530
            + t * (-0.356_563_782
                + t * (1.781_477_937 + t * (-1.821_255_978 + t * 1.330_274_429))));
    let tail = (-x * x / 2.0).exp() / std::f64::consts::TAU.sqrt() * series;
    if x > 0.0 { 1.0 - tail } else { tail }
}

/// The payments left on a bond per 100 face value: years from now, and amount.
pub fn payments(bond: &Instrument, date: Date) -> Vec<(f64, f64)> {
    let Product::Bond { coupon_bps, maturity, .. } = bond.product else {
        return Vec::new();
    };
    let coupon = f64::from(coupon_bps) / 200.0;
    let mut payments: Vec<(f64, f64)> = bond
        .coupon_dates(date, maturity)
        .into_iter()
        .map(|day| (date.years_until(day), coupon))
        .collect();
    payments.push((date.years_until(maturity), 100.0));
    payments
}

/// What the payments are worth today, including interest that has built up.
pub fn present_value(payments: &[(f64, f64)], curve: &[CurvePoint], spread: f64) -> f64 {
    payments.iter().map(|(years, amount)| amount * discount(curve, *years, spread)).sum()
}

/// A swap's price per 100 for whoever receives the fixed rate, and the fixed rate that would make it
/// worth nothing to both sides. Rates are in percent.
///
/// The floating side needs no guesses about future rates: lending 100 again every night and getting
/// it back at the end is worth 100 today. So its interest is worth 100 less the final 100.
pub fn swap(curve: &[CurvePoint], fixed: f64, years: f64) -> (f64, f64) {
    if years <= 0.0 {
        return (100.0, rate_at(curve, 0.0));
    }
    // Adds up what 1% a year is worth if it is paid all the time, in steps of about 3 months.
    let steps = (years * 4.0).ceil();
    let step = years / steps;
    let ends = (1.0 + discount(curve, years, 0.0)) / 2.0;
    let between: f64 = (1..steps as i32).map(|n| discount(curve, f64::from(n) * step, 0.0)).sum();
    let one_percent = (ends + between) * step;
    let floating = 100.0 * (1.0 - discount(curve, years, 0.0));
    (100.0 + fixed * one_percent - floating, floating / one_percent)
}

/// The single yearly rate, in percent and compounded twice a year, that explains a price.
pub fn yield_to_maturity(payments: &[(f64, f64)], price: f64) -> f64 {
    let value = |rate: f64| -> f64 {
        payments.iter().map(|(years, amount)| amount / (1.0 + rate / 200.0).powf(2.0 * years)).sum()
    };
    let (mut low, mut high) = (-50.0, 200.0);
    for _ in 0..60 {
        let middle = (low + high) / 2.0;
        if value(middle) > price { low = middle } else { high = middle }
    }
    (low + high) / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() < by, "{a} is not close to {b}");
    }

    fn flat(rate: f64) -> Vec<CurvePoint> {
        vec![CurvePoint { years: 1.0, rate }, CurvePoint { years: 30.0, rate }]
    }

    #[test]
    fn options_match_the_textbook() {
        // Hull, Options, Futures and Other Derivatives: S=42, K=40, r=10%, vol=20%, 6 months.
        let call = black_scholes(OptionKind::Call, 42.0, 40.0, 0.5, 0.1, 0.2);
        let put = black_scholes(OptionKind::Put, 42.0, 40.0, 0.5, 0.1, 0.2);
        close(call.price, 4.76, 0.005);
        close(put.price, 0.81, 0.005);
        // Put-call parity.
        close(call.price - put.price, 42.0 - 40.0 * (-0.05_f64).exp(), 1e-9);
    }

    #[test]
    fn greeks_match_small_moves() {
        for kind in [OptionKind::Call, OptionKind::Put] {
            let at = |spot, years, vol| black_scholes(kind, spot, 100.0, years, 0.04, vol);
            let now = at(103.0, 0.3, 0.25);
            let (up, down) = (at(103.1, 0.3, 0.25), at(102.9, 0.3, 0.25));
            close(now.delta, (up.price - down.price) / 0.2, 1e-4);
            close(now.gamma, (up.delta - down.delta) / 0.2, 1e-4);
            close(now.vega, at(103.0, 0.3, 0.26).price - now.price, 1e-3);
            close(now.theta, at(103.0, 0.3 - 1.0 / 365.0, 0.25).price - now.price, 1e-3);
        }
        let expired = black_scholes(OptionKind::Put, 90.0, 100.0, 0.0, 0.04, 0.25);
        assert_eq!((expired.price, expired.delta), (10.0, -1.0));
    }

    #[test]
    fn the_right_to_use_a_put_early_matches_the_textbook() {
        // Hull: S=50, K=50, r=10%, vol=40%, 5 months. Without the right it is worth 4.08.
        let put = Contract {
            kind: OptionKind::Put,
            spot: 50.0,
            strike: 50.0,
            years: 5.0 / 12.0,
            rate: 0.1,
            volatility: 0.4,
            dividends: &[],
        };
        close(put.price(0.0), 4.284, 0.015);
        close(put.price(1.0), 4.076, 0.001);
        let at = |spot, years, volatility| Contract { spot, years, volatility, ..put }.greeks();
        let now = put.greeks();
        close(now.delta, at(50.5, put.years, 0.4).price - at(49.5, put.years, 0.4).price, 0.01);
        close(now.gamma, at(50.5, put.years, 0.4).delta - at(49.5, put.years, 0.4).delta, 0.005);
        close(now.vega, at(50.0, put.years, 0.41).price - now.price, 0.01);
        close(now.theta, at(50.0, put.years - 1.0 / 365.0, 0.4).price - now.price, 0.002);
        // Far below the strike there is nothing to wait for.
        let deep = at(25.0, put.years, 0.4);
        close(deep.price, 25.0, 0.01);
        close(deep.delta, -1.0, 0.01);
        close(deep.gamma, 0.0, 0.005);
    }

    #[test]
    fn a_call_is_used_early_only_for_a_dividend() {
        let call = |dividends| Contract {
            kind: OptionKind::Call,
            spot: 99.0,
            strike: 80.0,
            years: 0.1,
            rate: 0.04,
            volatility: 0.3,
            dividends,
        };
        assert_eq!(call(&[]).price(0.0), call(&[]).price(1.0));
        // Shares cost 100 now and 99 after the dividend tomorrow, and the time left is worth less.
        let due = [(1.0 / 365.0, 1.0)];
        close(call(&due).price(0.0), 20.0, 0.05);
        close(call(&due).price(1.5 / 365.0), call(&due).price(1.0), 0.001);
    }

    #[test]
    fn the_curve_is_followed_between_its_points() {
        let curve = [CurvePoint { years: 1.0, rate: 4.0 }, CurvePoint { years: 3.0, rate: 5.0 }];
        for (years, rate) in [(0.1, 4.0), (1.0, 4.0), (2.0, 4.5), (3.0, 5.0), (40.0, 5.0)] {
            close(rate_at(&curve, years), rate, 1e-12);
        }
        assert_eq!(rate_at(&[], 1.0), 0.0);
    }

    #[test]
    fn a_swap_at_the_market_rate_is_worth_nothing() {
        let (price, market) = swap(&flat(4.0), 4.0, 10.0);
        close(price, 100.0, 0.001);
        close(market, 4.0, 0.001);
        // 1% more a year for 10 years, worth less than 10 because later payments count for less.
        close(swap(&flat(4.0), 5.0, 10.0).0, 100.0 + (1.0 - (-0.4_f64).exp()) / 0.04, 0.001);
        // Receiving a fixed rate is bad when rates rise, and worse for longer.
        let rise = |years| swap(&flat(5.0), 4.0, years).0;
        assert!(rise(30.0) < rise(10.0) && rise(10.0) < rise(2.0) && rise(2.0) < 100.0);
        assert_eq!(swap(&flat(4.0), 9.0, 0.0).0, 100.0);
    }

    #[test]
    fn a_bond_that_pays_the_market_rate_is_worth_its_face_value() {
        // 5% twice a year is 2 * ln(1.025) when compounded all the time.
        let rate = 200.0 * 1.025_f64.ln();
        let payments: Vec<(f64, f64)> =
            (1..=20).map(|n| (f64::from(n) / 2.0, 2.5)).chain([(10.0, 100.0)]).collect();
        close(present_value(&payments, &flat(rate), 0.0), 100.0, 1e-9);
        close(yield_to_maturity(&payments, 100.0), 5.0, 1e-9);
        assert!(present_value(&payments, &flat(rate + 1.0), 0.0) < 93.0);
    }
}
