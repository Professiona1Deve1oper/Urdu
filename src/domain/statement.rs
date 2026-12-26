use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{CurvePoint, Date, Money, Price};

/// What an account was worth at the end of a day. The totals count from when it was opened.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Statement {
    pub date: Date,
    pub equity: Money,
    pub realized: Money,
    pub unrealized: Money,
    pub interest: Money,
    pub dividends: Money,
    pub fees: Money,
}

/// The market at the end of a day, as far as other prices follow from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarketClose {
    pub date: Date,
    /// Midway between bid and ask, for stocks, currencies and futures.
    pub prices: BTreeMap<String, Price>,
    pub curve: Vec<CurvePoint>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub volatility: BTreeMap<String, f64>,
}
