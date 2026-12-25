use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{AccountId, Money, Price, Qty, Side};

/// Pre-trade limits, plus the commission rate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_order_qty: Qty,
    pub max_order_value: Money,
    /// The most shares of one symbol the account can hold.
    pub max_position: Qty,
    /// How far past the market a limit price can be, in basis points. Catches typing mistakes.
    pub price_band_bps: u32,
    pub fee_bps: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_order_qty: 10_000,
            max_order_value: Money::from_cents(50_000_00),
            max_position: 20_000,
            price_band_bps: 1_000,
            fee_bps: 5,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Position {
    pub qty: Qty,
    /// What the shares held now cost, before fees.
    pub cost: Money,
    /// Profit or loss locked in by sales, before fees.
    pub realized: Money,
}

/// A cash account: no borrowing and no short selling.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    pub deposited: Money,
    pub cash: Money,
    pub fees: Money,
    pub limits: Limits,
    /// Set while trading is halted, with the reason.
    pub halted: Option<String>,
    pub positions: BTreeMap<String, Position>,
}

impl Account {
    pub fn position_qty(&self, symbol: &str) -> Qty {
        self.positions.get(symbol).map_or(0, |p| p.qty)
    }

    /// Settles one fill against cash and the position, using average cost.
    pub(super) fn settle(&mut self, symbol: &str, side: Side, qty: Qty, price: Price, fee: Money) {
        let value = price.notional(qty);
        let position = self.positions.entry(symbol.to_owned()).or_default();
        match side {
            Side::Buy => {
                self.cash -= value;
                position.cost += value;
                position.qty += qty;
            }
            Side::Sell => {
                // Selling everything removes exactly the cost that is left, so no cents go missing.
                let cost = position.cost.prorate(qty, position.qty);
                self.cash += value;
                position.realized += value - cost;
                position.cost -= cost;
                position.qty -= qty;
            }
        }
        self.cash -= fee;
        self.fees += fee;
    }
}
