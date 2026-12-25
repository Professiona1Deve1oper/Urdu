//! Exact decimal amounts. Floating point is never used for money.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::Qty;

/// An amount of cash in whole cents. It can be negative, for example a loss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Money(i64);

/// A price in millionths, which is fine enough for currencies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Price(i64);

const MONEY_DECIMALS: usize = 2;
const PRICE_DECIMALS: usize = 6;

impl Money {
    pub const ZERO: Money = Money(0);

    pub const fn from_cents(cents: i64) -> Self {
        Money(cents)
    }

    pub const fn cents(self) -> i64 {
        self.0
    }

    /// `self * numerator / denominator`, rounded towards zero.
    pub fn prorate(self, numerator: Qty, denominator: Qty) -> Money {
        Money((i128::from(self.0) * i128::from(numerator) / i128::from(denominator)) as i64)
    }

    /// A share of this amount in basis points (hundredths of a percent), rounded up to a cent.
    pub fn bps(self, bps: u32) -> Money {
        Money(((i128::from(self.0) * i128::from(bps) + 9_999) / 10_000) as i64)
    }

    pub fn times(self, count: i64) -> Money {
        Money(self.0 * count)
    }

    pub fn abs(self) -> Money {
        Money(self.0.abs())
    }
}

impl Price {
    /// Together with the largest order size and multiplier, this keeps values inside an `i64`.
    pub const MAX: Price = Price(1_000_000_000_000);

    pub const fn from_micros(micros: i64) -> Self {
        Price(micros)
    }

    pub const fn from_cents(cents: i64) -> Self {
        Price(cents * 10_000)
    }

    pub const fn micros(self) -> i64 {
        self.0
    }

    pub fn as_f64(self) -> f64 {
        self.0 as f64 / 1e6
    }

    /// The closest price on the tick grid, and at least one tick.
    pub fn nearest(value: f64, tick: Price) -> Price {
        Price(((value * 1e6 / tick.0 as f64).round() as i64).max(1) * tick.0)
    }

    pub fn is_on_tick(self, tick: Price) -> bool {
        self.0 % tick.0 == 0
    }
}

impl std::ops::Add for Money {
    type Output = Money;
    fn add(self, other: Money) -> Money {
        Money(self.0 + other.0)
    }
}

impl std::ops::Sub for Money {
    type Output = Money;
    fn sub(self, other: Money) -> Money {
        Money(self.0 - other.0)
    }
}

impl std::ops::Neg for Money {
    type Output = Money;
    fn neg(self) -> Money {
        Money(-self.0)
    }
}

impl std::ops::AddAssign for Money {
    fn add_assign(&mut self, other: Money) {
        self.0 += other.0;
    }
}

impl std::ops::SubAssign for Money {
    fn sub_assign(&mut self, other: Money) {
        self.0 -= other.0;
    }
}

impl std::iter::Sum for Money {
    fn sum<I: Iterator<Item = Money>>(iter: I) -> Money {
        iter.fold(Money::ZERO, |total, amount| total + amount)
    }
}

/// Writes at least 2 decimals, and more only if they are needed.
fn format_decimal(units: i64, decimals: usize, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let sign = if units < 0 { "-" } else { "" };
    let scale = 10_u64.pow(decimals as u32);
    let abs = units.unsigned_abs();
    let mut fraction = format!("{:0decimals$}", abs % scale);
    while fraction.len() > 2 && fraction.ends_with('0') {
        fraction.pop();
    }
    write!(f, "{sign}{}.{fraction}", abs / scale)
}

fn parse_decimal(text: &str, decimals: usize) -> Result<i64, String> {
    let bad =
        || format!("\"{text}\" is not an amount with at most {decimals} decimals, like \"12.50\"");
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(whole) || !all_digits(fraction) || fraction.len() > decimals {
        return Err(bad());
    }
    let whole: i64 = whole.parse().map_err(|_| bad())?;
    let fraction: i64 = format!("{fraction:0<decimals$}").parse().map_err(|_| bad())?;
    let total = whole
        .checked_mul(10_i64.pow(decimals as u32))
        .and_then(|whole| whole.checked_add(fraction))
        .ok_or_else(bad)?;
    Ok(if negative { -total } else { total })
}

/// Amounts travel as JSON strings, so no client or parser turns them into floats.
macro_rules! decimal_text {
    ($type:ident, $decimals:expr) => {
        impl fmt::Display for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                format_decimal(self.0, $decimals, f)
            }
        }
        impl FromStr for $type {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                parse_decimal(text, $decimals).map($type)
            }
        }
        impl Serialize for $type {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $type {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                text.parse().map_err(de::Error::custom)
            }
        }
    };
}

decimal_text!(Money, MONEY_DECIMALS);
decimal_text!(Price, PRICE_DECIMALS);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_exact_decimals() {
        for (text, cents) in [("12.5", 1250), ("0.07", 7), ("-3.40", -340), ("100", 10_000)] {
            assert_eq!(text.parse::<Money>().unwrap().cents(), cents);
        }
        assert_eq!(Money::from_cents(-5).to_string(), "-0.05");
        for (text, written) in [("1.08512", "1.08512"), ("187.4", "187.40"), ("3", "3.00")] {
            assert_eq!(text.parse::<Price>().unwrap().to_string(), written);
        }
        for bad in ["", "-", "1.234", "1,000", "1e5", "+1", ".5", "5.", "99999999999999999999"] {
            assert!(bad.parse::<Money>().is_err(), "{bad} should not parse");
        }
    }

    #[test]
    fn shares_of_an_amount_round_up_to_a_cent() {
        assert_eq!(Money::from_cents(10_000).bps(5), Money::from_cents(5));
        assert_eq!(Money::from_cents(10_001).bps(5), Money::from_cents(6));
        assert_eq!(Money::from_cents(10_000).bps(0), Money::ZERO);
    }
}
