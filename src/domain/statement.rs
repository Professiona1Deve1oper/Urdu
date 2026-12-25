use serde::{Deserialize, Serialize};

use super::{Date, Money};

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
