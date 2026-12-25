use serde::{Deserialize, Serialize};

use super::{AccountId, Date, Money, Qty};

pub type RepoId = u64;

/// A repo is a loan backed by bonds, agreed as a sale and a purchase back at a later date.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    pub id: RepoId,
    pub account: AccountId,
    pub direction: Direction,
    pub symbol: String,
    pub qty: Qty,
    pub cash: Money,
    /// Interest in basis points a year, over 360 days.
    pub rate_bps: u32,
    pub start: Date,
    pub end: Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Hand over bonds and receive cash.
    Borrow,
    /// Hand over cash and receive bonds. Also called a reverse repo.
    Lend,
}

impl Repo {
    pub fn interest(&self, until: Date) -> Money {
        let days = self.start.days_until(until).max(0) as Qty;
        self.cash.prorate(Qty::from(self.rate_bps) * days, 10_000 * 360)
    }

    /// What this repo is worth to the account: negative while it owes money.
    pub fn value(&self, date: Date) -> Money {
        match self.direction {
            Direction::Borrow => -(self.cash + self.interest(date)),
            Direction::Lend => self.cash + self.interest(date),
        }
    }
}
