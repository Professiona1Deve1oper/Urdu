use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Price, Qty, Side};

/// The best prices in the market, and how many units can be traded at each.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: String,
    pub bid: Price,
    pub ask: Price,
    pub bid_size: Qty,
    pub ask_size: Qty,
}

impl Quote {
    /// The price an order on this side trades at: buyers pay the ask, sellers get the bid.
    pub fn price_for(&self, side: Side) -> Price {
        match side {
            Side::Buy => self.ask,
            Side::Sell => self.bid,
        }
    }

    pub fn size_for(&self, side: Side) -> Qty {
        match side {
            Side::Buy => self.ask_size,
            Side::Sell => self.bid_size,
        }
    }

    /// Midway between the bid and the ask. It can fall between two ticks.
    pub fn mid(&self) -> Price {
        Price::from_micros((self.bid.micros() + self.ask.micros()) / 2)
    }

    /// The price a position could be closed at.
    pub fn closing_price(&self, qty: i64) -> Price {
        if qty < 0 { self.ask } else { self.bid }
    }

    pub(super) fn take(&mut self, side: Side, qty: Qty) {
        match side {
            Side::Buy => self.ask_size -= qty,
            Side::Sell => self.bid_size -= qty,
        }
    }
}

/// Interest rates and volatility, in percent a year. They are market data, like quotes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rates {
    /// The yield curve: the rate for lending until each point in time.
    pub curve: Vec<CurvePoint>,
    /// The middle repo rate for each term.
    pub repo: Vec<RepoRate>,
    /// How much each stock is expected to move, which options are priced for. Stocks that are
    /// missing are as volatile as usual.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub volatility: BTreeMap<String, f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub years: f64,
    pub rate: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RepoRate {
    pub days: u32,
    pub rate: f64,
}
