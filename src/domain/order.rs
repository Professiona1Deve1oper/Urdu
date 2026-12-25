use serde::{Deserialize, Serialize};

use super::{AccountId, Money, Price, Qty};

pub type OrderId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pricing {
    /// Trade now at whatever the market offers.
    Market,
    /// Trade at this price or better.
    Limit(Price),
}

/// What happens to the part of an order that cannot trade straight away.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeInForce {
    /// Works until the trading session closes, then expires.
    Day,
    /// Works until it is filled or canceled.
    Gtc,
    /// Immediate or cancel: fills what it can and cancels the rest.
    Ioc,
    /// Fill or kill: fills completely and immediately, or not at all.
    Fok,
}

impl TimeInForce {
    pub fn can_rest(self) -> bool {
        matches!(self, TimeInForce::Day | TimeInForce::Gtc)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Accepted and working, with nothing filled yet.
    New,
    PartiallyFilled,
    Filled,
    Canceled,
    Expired,
    Rejected,
}

impl Status {
    /// Every other status is final.
    pub fn is_open(self) -> bool {
        matches!(self, Status::New | Status::PartiallyFilled)
    }
}

/// What the trader asked for. It is kept as sent, even if the order is amended later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderRequest {
    pub account: AccountId,
    /// The client's own reference. Sending it twice never creates a second order.
    pub client_order_id: String,
    pub symbol: String,
    pub side: Side,
    pub pricing: Pricing,
    pub qty: Qty,
    pub time_in_force: TimeInForce,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub id: OrderId,
    pub request: OrderRequest,
    pub qty: Qty,
    pub pricing: Pricing,
    pub status: Status,
    pub filled: Qty,
    /// Total traded value of all fills.
    pub filled_value: Money,
    pub fees: Money,
    /// Why the order was rejected, canceled or expired.
    pub reason: Option<String>,
    /// Among orders at the same price, the lowest number trades first.
    pub priority: u64,
}

impl Order {
    pub(super) fn new(id: OrderId, request: OrderRequest) -> Self {
        Order {
            id,
            qty: request.qty,
            pricing: request.pricing,
            request,
            status: Status::New,
            filled: 0,
            filled_value: Money::ZERO,
            fees: Money::ZERO,
            reason: None,
            priority: id,
        }
    }

    pub fn remaining(&self) -> Qty {
        self.qty - self.filled
    }

    pub fn is_marketable_at(&self, price: Price) -> bool {
        match (self.pricing, self.request.side) {
            (Pricing::Market, _) => true,
            (Pricing::Limit(limit), Side::Buy) => limit >= price,
            (Pricing::Limit(limit), Side::Sell) => limit <= price,
        }
    }

    /// The fee for one more fill. Fees are worked out on the running total, so filling an order
    /// in many small pieces never costs more than filling it at once.
    pub(super) fn next_fee(&self, value: Money, fee_bps: u32) -> Money {
        (self.filled_value + value).fee(fee_bps) - self.fees
    }

    /// The most cash the rest of this order can still cost at `price`.
    pub(super) fn cash_needed(&self, qty: Qty, price: Price, fee_bps: u32) -> Money {
        let value = price.notional(qty - self.filled);
        value + self.next_fee(value, fee_bps)
    }
}
