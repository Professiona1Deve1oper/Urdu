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
