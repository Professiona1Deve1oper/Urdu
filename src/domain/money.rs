//! Exact decimal amounts, held as whole cents. Floating point is never used for money.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::Qty;

/// An amount of cash. It can be negative, for example a loss.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Money(i64);

/// The price of one share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Price(i64);

impl Money {
    pub const ZERO: Money = Money(0);

    pub const fn from_cents(cents: i64) -> Self {
        Money(cents)
    }

    pub const fn cents(self) -> i64 {
        self.0
    }

    /// `self * numerator / denominator`, rounded down.
    pub fn prorate(self, numerator: Qty, denominator: Qty) -> Money {
        Money((i128::from(self.0) * i128::from(numerator) / i128::from(denominator)) as i64)
    }

    /// A fee in basis points (hundredths of a percent), rounded up to a whole cent.
    pub fn fee(self, bps: u32) -> Money {
        Money(((i128::from(self.0) * i128::from(bps) + 9_999) / 10_000) as i64)
    }
}

impl Price {
    /// Together with the largest order size, this keeps every notional well inside an `i64`.
    pub const MAX: Price = Price(100_000_000);

    pub const fn from_cents(cents: i64) -> Self {
        Price(cents)
    }

    pub const fn cents(self) -> i64 {
        self.0
    }

    pub fn notional(self, qty: Qty) -> Money {
        Money(self.0 * qty as i64)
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

fn format_cents(cents: i64, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    write!(f, "{sign}{}.{:02}", abs / 100, abs % 100)
}

fn parse_cents(text: &str) -> Result<i64, String> {
    let bad = || format!("\"{text}\" is not an amount with at most 2 decimals, like \"12.50\"");
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(whole) || !all_digits(fraction) || fraction.len() > 2 {
        return Err(bad());
    }
    let whole: i64 = whole.parse().map_err(|_| bad())?;
    let cents: i64 = format!("{fraction:0<2}").parse().map_err(|_| bad())?;
    let total = whole
        .checked_mul(100)
        .and_then(|w| w.checked_add(cents))
        .ok_or_else(bad)?;
    Ok(if negative { -total } else { total })
}

/// Amounts travel as JSON strings, so no client or parser turns them into floats.
macro_rules! decimal_text {
    ($type:ident) => {
        impl fmt::Display for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                format_cents(self.0, f)
            }
        }
        impl FromStr for $type {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                parse_cents(text).map($type)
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

decimal_text!(Money);
decimal_text!(Price);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_exact_decimals() {
        for (text, cents) in [
            ("12.5", 1250),
            ("0.07", 7),
            ("-3.40", -340),
            ("100", 10_000),
        ] {
            assert_eq!(text.parse::<Money>().unwrap().cents(), cents);
        }
        assert_eq!(Money::from_cents(-5).to_string(), "-0.05");
        for bad in [
            "",
            "-",
            "1.234",
            "1,000",
            "1e5",
            "+1",
            ".5",
            "5.",
            "NaN",
            "99999999999999999999",
        ] {
            assert!(bad.parse::<Money>().is_err(), "{bad} should not parse");
        }
    }

    #[test]
    fn fees_round_up_to_a_cent() {
        assert_eq!(Money::from_cents(10_000).fee(5), Money::from_cents(5));
        assert_eq!(Money::from_cents(10_001).fee(5), Money::from_cents(6));
        assert_eq!(Money::from_cents(10_000).fee(0), Money::ZERO);
    }
}
