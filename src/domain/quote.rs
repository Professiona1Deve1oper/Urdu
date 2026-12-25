use serde::{Deserialize, Serialize};

use super::{Price, Qty, Side};

/// The best prices in the market, and how many shares can be traded at each.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub symbol: String,
    pub name: String,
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

    pub(super) fn take(&mut self, side: Side, qty: Qty) {
        match side {
            Side::Buy => self.ask_size -= qty,
            Side::Sell => self.bid_size -= qty,
        }
    }
}
