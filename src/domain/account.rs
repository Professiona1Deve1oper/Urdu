use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use serde::{Deserialize, Serialize};

use super::{AccountId, Date, Instrument, Money, Price, Qty, Side};

/// Pre-trade limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_order_qty: Qty,
    pub max_order_value: Money,
    /// The most units of one instrument the account can hold, long or short.
    pub max_position: Qty,
    /// How far past the market a limit price can be, in basis points. Catches typing mistakes.
    pub price_band_bps: u32,
    /// Whether the account can sell what it does not own.
    pub short_selling: bool,
    /// Once the account has lost this much in a day, it can only close positions until the next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_daily_loss: Option<Money>,
    /// The same for a week, which starts on Monday.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_weekly_loss: Option<Money>,
    /// How much of its value the account can put into one share or bond, in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_share_pct: Option<u32>,
    /// What the account can only sell or close. This includes options and futures on it.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub banned: BTreeSet<String>,
}

impl Limits {
    pub fn max_loss(&self, period: Period) -> Option<Money> {
        match period {
            Period::Day => self.max_daily_loss,
            Period::Week => self.max_weekly_loss,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_order_qty: 10_000,
            max_order_value: Money::from_cents(1_000_000_00),
            max_position: 20_000,
            price_band_bps: 1_000,
            short_selling: true,
            max_daily_loss: None,
            max_weekly_loss: None,
            max_share_pct: None,
            banned: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Position {
    /// Negative for a short position.
    pub qty: i64,
    /// What the position was opened for, before fees. Negative for a short position.
    pub cost: Money,
    /// Profit or loss locked in so far, before fees.
    pub realized: Money,
}

impl Position {
    /// Adds a trade, using average cost, and returns the change in cash.
    pub(super) fn trade(
        &mut self,
        instrument: &Instrument,
        side: Side,
        qty: Qty,
        price: Price,
    ) -> Money {
        let direction = side.sign();
        let held = self.qty.unsigned_abs();
        let closing = if self.qty.signum() == -direction { qty.min(held) } else { 0 };
        let opening = qty - closing;
        let realized = self.realized;
        if closing > 0 {
            // Closing everything removes exactly the cost that is left, so no cents go missing.
            let cost = self.cost.prorate(closing, held);
            self.realized -= instrument.value(price, closing as i64 * direction) + cost;
            self.cost -= cost;
        }
        self.cost += instrument.value(price, opening as i64 * direction);
        self.qty += qty as i64 * direction;
        if instrument.is_margined() {
            self.realized - realized
        } else {
            -instrument.value(price, qty as i64 * direction)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    pub deposited: Money,
    pub cash: Money,
    pub fees: Money,
    /// Interest received less interest paid, on bonds and repos.
    pub interest: Money,
    /// Dividends received on shares, less those owed on shares sold short.
    pub dividends: Money,
    pub limits: Limits,
    /// Set while trading is halted, with the reason.
    pub halted: Option<String>,
    /// Set from the moment a loss limit is reached until the next day or week.
    pub stopped: Option<Stop>,
    pub positions: BTreeMap<String, Position>,
}

impl Account {
    pub fn position_qty(&self, symbol: &str) -> i64 {
        self.positions.get(symbol).map_or(0, |position| position.qty)
    }
}

/// How long losses are added up for a limit. The longer one is the larger.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    #[default]
    Day,
    Week,
}

impl Period {
    pub(super) fn is_day(&self) -> bool {
        *self == Period::Day
    }

    /// The day on which the period around a date started.
    pub fn start(self, date: Date) -> Date {
        match self {
            Period::Day => date,
            Period::Week => date.monday(),
        }
    }
}

/// Why an account can only close positions, and for how long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub period: Period,
    pub reason: String,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let period = match self.period {
            Period::Day => "today",
            Period::Week => "this week",
        };
        write!(f, "{period}: {}", self.reason)
    }
}
