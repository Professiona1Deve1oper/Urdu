use serde::{Deserialize, Serialize};

use super::{Date, Money, Price, Qty};

/// Bonds are counted in units of 1,000 face value and quoted per 100.
pub const BOND_FACE: Money = Money::from_cents(1_000_00);
pub const BOND_MULTIPLIER: Qty = 10;

/// Swaps are contracts on 100,000 and quoted per 100, like bonds.
pub const SWAP_NOTIONAL: Money = Money::from_cents(100_000_00);
pub const SWAP_MULTIPLIER: Qty = 1_000;

/// Something that can be traded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub symbol: String,
    pub name: String,
    /// The smallest price step. A tick times the multiplier is always a whole number of cents.
    pub tick: Price,
    /// What one unit is worth for each 1.00 of price.
    pub multiplier: Qty,
    pub fee: Fee,
    pub product: Product,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Product {
    Stock,
    /// Settled in cash. No money changes hands up front, only margin is set aside.
    Future {
        underlying: String,
        expiry: Date,
        margin_bps: u32,
    },
    /// Can be used on any day until it expires, and pays in cash.
    Option {
        underlying: String,
        kind: OptionKind,
        strike: Price,
        expiry: Date,
    },
    /// Pays half its yearly coupon every 6 months. The haircut applies when it backs a repo.
    Bond {
        coupon_bps: u32,
        maturity: Date,
        haircut_bps: u32,
    },
    /// An interest rate swap. The buyer receives the fixed rate and pays the floating one, and the
    /// seller does the opposite. Only the difference is paid, every night. The price is 100 plus
    /// what that is worth until the end, so it ends at 100.
    Swap {
        fixed_bps: u32,
        maturity: Date,
        margin_bps: u32,
    },
    /// A currency pair priced in dollars, traded on margin.
    Fx {
        base: String,
        margin_bps: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    Call,
    Put,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fee {
    /// A share of the traded value, in basis points.
    Bps(u32),
    PerUnit(Money),
}

impl Fee {
    pub fn total(self, value: Money, qty: Qty) -> Money {
        match self {
            Fee::Bps(bps) => value.bps(bps),
            Fee::PerUnit(fee) => fee.times(qty as i64),
        }
    }
}

/// The symbol and the name of an option.
pub fn option_names(
    underlying: &str,
    kind: OptionKind,
    strike: Price,
    expiry: Date,
) -> (String, String) {
    let (letter, kind) = match kind {
        OptionKind::Call => ('C', "call"),
        OptionKind::Put => ('P', "put"),
    };
    let (strike, day) = (strike.as_f64(), expiry.day_code());
    (format!("{underlying}-{day}-{strike}{letter}"), format!("{underlying} {strike} {kind}, {day}"))
}

impl Instrument {
    /// What its price depends on: the stock behind an option or future, or else the product itself.
    pub fn root(&self) -> &str {
        self.underlying().unwrap_or(&self.symbol)
    }

    /// The value of a signed quantity, negative for a sale or a short position.
    pub fn value(&self, price: Price, qty: i64) -> Money {
        let micros = i128::from(price.micros()) * i128::from(qty) * i128::from(self.multiplier);
        Money::from_cents((micros / 10_000) as i64)
    }

    /// Whether positions are held on margin instead of being paid for in full.
    pub fn is_margined(&self) -> bool {
        matches!(self.product, Product::Future { .. } | Product::Fx { .. } | Product::Swap { .. })
    }

    pub fn underlying(&self) -> Option<&str> {
        match &self.product {
            Product::Option { underlying, .. } => Some(underlying),
            _ => None,
        }
    }

    pub fn strike(&self) -> Option<Price> {
        match self.product {
            Product::Option { strike, .. } => Some(strike),
            _ => None,
        }
    }

    /// The last day a contract trades. Bonds and swaps end at maturity instead.
    pub fn expiry(&self) -> Option<Date> {
        match self.product {
            Product::Future { expiry, .. } | Product::Option { expiry, .. } => Some(expiry),
            _ => None,
        }
    }

    pub fn maturity(&self) -> Option<Date> {
        match self.product {
            Product::Bond { maturity, .. } | Product::Swap { maturity, .. } => Some(maturity),
            _ => None,
        }
    }

    /// What one bond pays on each coupon date.
    pub fn coupon(&self) -> Money {
        match self.product {
            Product::Bond { coupon_bps, .. } => BOND_FACE.prorate(coupon_bps.into(), 20_000),
            _ => Money::ZERO,
        }
    }

    /// What the buyer of one swap receives between two dates, or pays if it is negative.
    pub fn swap_interest(&self, floating_bps: i64, from: Date, to: Date) -> Money {
        let Product::Swap { fixed_bps, maturity, .. } = self.product else {
            return Money::ZERO;
        };
        let days = from.days_until(to.min(maturity)).max(0) as Qty;
        let difference = i64::from(fixed_bps) - floating_bps;
        SWAP_NOTIONAL
            .prorate(difference.unsigned_abs() * days, 10_000 * 365)
            .times(difference.signum())
    }

    /// Coupon dates after `from`, up to and including `to`.
    pub fn coupon_dates(&self, from: Date, to: Date) -> Vec<Date> {
        let Some(maturity) = self.maturity() else {
            return Vec::new();
        };
        let mut dates: Vec<Date> = (0..)
            .map(|n| maturity.add_months(-6 * n))
            .take_while(|&date| date > from)
            .filter(|&date| date <= to)
            .collect();
        dates.reverse();
        dates
    }

    /// Interest that has built up on one bond since its last coupon. The buyer pays it to the
    /// seller on top of the price.
    pub fn accrued(&self, date: Date) -> Money {
        let Some(maturity) = self.maturity().filter(|&maturity| date < maturity) else {
            return Money::ZERO;
        };
        let periods = (1..).find(|n| maturity.add_months(-6 * n) <= date).expect("dates go back");
        let last = maturity.add_months(-6 * periods);
        let next = maturity.add_months(-6 * (periods - 1));
        self.coupon().prorate(last.days_until(date) as Qty, last.days_until(next) as Qty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bond_builds_up_its_coupon_and_starts_again() {
        let bond = Instrument {
            symbol: "GOV".into(),
            name: "Government".into(),
            tick: Price::from_cents(1),
            multiplier: BOND_MULTIPLIER,
            fee: Fee::Bps(0),
            product: Product::Bond {
                coupon_bps: 400,
                maturity: Date::new(2029, 1, 15),
                haircut_bps: 200,
            },
        };
        assert_eq!(bond.value(Price::from_cents(98_50), 2), Money::from_cents(1_970_00));
        assert_eq!(bond.coupon(), Money::from_cents(20_00));
        assert_eq!(bond.accrued(Date::new(2027, 1, 15)), Money::ZERO);
        // 90 of the 181 days until the next coupon.
        assert_eq!(bond.accrued(Date::new(2027, 4, 15)), Money::from_cents(9_94));
        let dates = bond.coupon_dates(Date::new(2027, 1, 15), Date::new(2028, 1, 15));
        assert_eq!(dates, [Date::new(2027, 7, 15), Date::new(2028, 1, 15)]);
    }
}
