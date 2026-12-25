use serde::{Deserialize, Serialize};

use super::{AccountId, Instrument, Money, Price, Qty, Quote, margin::Pending};

pub type OrderId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    /// 1 for buying and -1 for selling.
    pub fn sign(self) -> i64 {
        match self {
            Side::Buy => 1,
            Side::Sell => -1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pricing {
    /// Trade now at whatever the market offers.
    Market,
    /// Trade at this price or better.
    Limit(Price),
    /// Wait until the market reaches `stop`. Then trade at the limit, or at the market price if
    /// there is none.
    Stop { stop: Price, limit: Option<Price> },
}

impl Pricing {
    pub fn limit(self) -> Option<Price> {
        match self {
            Pricing::Market => None,
            Pricing::Limit(limit) => Some(limit),
            Pricing::Stop { limit, .. } => limit,
        }
    }

    pub fn stop(self) -> Option<Price> {
        match self {
            Pricing::Stop { stop, .. } => Some(stop),
            _ => None,
        }
    }

    /// What is left of a stop order's pricing once its stop price is reached.
    pub(super) fn triggered(self) -> Pricing {
        match self {
            Pricing::Stop { limit: Some(limit), .. } => Pricing::Limit(limit),
            Pricing::Stop { limit: None, .. } => Pricing::Market,
            other => other,
        }
    }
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
    /// How it trades now. When a stop order triggers, this becomes a market or limit price.
    pub pricing: Pricing,
    /// The stop price, which is kept after the order has triggered.
    pub stop: Option<Price>,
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
            stop: request.pricing.stop(),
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

    /// True for a stop order whose stop price has been reached.
    pub fn is_triggered(&self) -> bool {
        self.stop.is_some() && self.pricing.stop().is_none()
    }

    /// True if this is a waiting stop order and `price` reaches its stop.
    pub(super) fn is_triggered_by(&self, price: Price) -> bool {
        self.pricing.stop().is_some_and(|stop| is_past_stop(self.request.side, stop, price))
    }

    pub fn is_marketable_at(&self, price: Price) -> bool {
        match (self.pricing, self.request.side) {
            (Pricing::Market, _) => true,
            (Pricing::Stop { .. }, _) => false,
            (Pricing::Limit(limit), Side::Buy) => limit >= price,
            (Pricing::Limit(limit), Side::Sell) => limit <= price,
        }
    }

    /// The fee for one more fill. Fees are worked out on the running total, so filling an order
    /// in many small pieces never costs more than filling it at once.
    pub(super) fn next_fee(&self, instrument: &Instrument, value: Money, qty: Qty) -> Money {
        instrument.fee.total(self.filled_value + value, self.filled + qty) - self.fees
    }

    /// What could still trade if the order had this quantity and pricing.
    pub(super) fn pending(
        &self,
        instrument: &Instrument,
        quote: &Quote,
        qty: Qty,
        pricing: Pricing,
    ) -> Pending {
        let side = self.request.side;
        let price = match pricing {
            Pricing::Market => quote.price_for(side),
            Pricing::Limit(limit) => limit,
            Pricing::Stop { stop, limit } => limit.unwrap_or(stop),
        };
        let qty = qty - self.filled;
        let fee = self.next_fee(instrument, instrument.value(price, qty as i64), qty);
        Pending { side, qty, price, fee }
    }
}

/// Sell stops trigger when the price falls to them, and buy stops when it rises to them.
pub(super) fn is_past_stop(side: Side, stop: Price, price: Price) -> bool {
    match side {
        Side::Buy => price >= stop,
        Side::Sell => price <= stop,
    }
}
