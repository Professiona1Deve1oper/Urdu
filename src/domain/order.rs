use serde::{Deserialize, Serialize};

use super::{
    AccountId, Instrument, Money, Price, Qty, Quote, auction::COLLAR_BPS, margin::Pending,
};

pub type OrderId = u64;

const SPREAD_PIECES: u128 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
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
    /// Close a position at a profit or at a loss, whichever comes first.
    Exit(Exit),
}

/// When to get out of a position. An exit can only make a position smaller, never open a new one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    /// Take the profit at this price or better.
    pub target: Option<Price>,
    /// Once the market reaches this price, get out at the market price.
    pub stop: Option<Price>,
    /// Keeps the stop this far from the best price so far. It moves with profits, never back.
    pub trail: Option<Price>,
}

impl Pricing {
    pub fn limit(self) -> Option<Price> {
        match self {
            Pricing::Market => None,
            Pricing::Limit(limit) => Some(limit),
            Pricing::Stop { limit, .. } => limit,
            Pricing::Exit(exit) => exit.target,
        }
    }

    /// Whether it trades at this price. A stop that has not been reached accepts nothing.
    pub fn accepts(self, side: Side, price: Price) -> bool {
        let limit = match self {
            Pricing::Market => return true,
            Pricing::Stop { .. } | Pricing::Exit(Exit { target: None, .. }) => return false,
            Pricing::Limit(limit) | Pricing::Exit(Exit { target: Some(limit), .. }) => limit,
        };
        match side {
            Side::Buy => limit >= price,
            Side::Sell => limit <= price,
        }
    }

    pub fn stop(self) -> Option<Price> {
        match self {
            Pricing::Stop { stop, .. } => Some(stop),
            Pricing::Exit(exit) => exit.stop,
            _ => None,
        }
    }

    /// What is left of a stop order's pricing once its stop price is reached.
    pub(super) fn triggered(self) -> Pricing {
        match self {
            Pricing::Stop { limit: Some(limit), .. } => Pricing::Limit(limit),
            Pricing::Stop { limit: None, .. } | Pricing::Exit(_) => Pricing::Market,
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
    /// Waits for the closing auction. What it cannot fill there expires.
    Close,
    /// Immediate or cancel: fills what it can and cancels the rest.
    Ioc,
    /// Fill or kill: fills completely and immediately, or not at all.
    Fok,
}

impl TimeInForce {
    /// Whether it can wait in the order book.
    pub fn can_rest(self) -> bool {
        matches!(self, TimeInForce::Day | TimeInForce::Gtc)
    }

    /// Whether it is over straight away.
    pub fn is_immediate(self) -> bool {
        matches!(self, TimeInForce::Ioc | TimeInForce::Fok)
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
    /// Protects whatever this order buys or sells short, from the moment it fills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Exit>,
    /// Trades in equal pieces over this many seconds, instead of all at once. A large order moves
    /// through what is on offer more gently that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread_seconds: Option<u32>,
    /// Shows others only this much at a time, so they cannot see how large the order is. Each new
    /// piece goes to the back of the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_qty: Option<Qty>,
    /// Never trades with what is on offer, but waits until others come to it. That is free.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_only: bool,
    /// For an order that shares its trades with others: the number of the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<OrderId>,
    /// For an exit that was placed automatically: the order it protects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<OrderId>,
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
    /// The part that traded because others came to this waiting order, which costs no fee.
    pub free: Qty,
    pub free_value: Money,
    pub fees: Money,
    /// What the fees would be higher by if the order had traded after a split of its stock.
    pub(super) waived: Money,
    /// Why the order was rejected, canceled or expired.
    pub reason: Option<String>,
    /// When it was accepted, in milliseconds since the Unix epoch.
    pub placed_at: u64,
    /// What the market offered when it was accepted.
    pub arrival: Option<Price>,
    /// How much is left of the piece that others can see, for an order that hides its size.
    pub shown: Qty,
    /// Among orders at the same price, the lowest number trades first.
    pub priority: u64,
}

impl Order {
    pub(super) fn new(id: OrderId, request: OrderRequest) -> Self {
        Order {
            id,
            qty: request.qty,
            shown: request.show_qty.unwrap_or(0),
            pricing: request.pricing,
            stop: request.pricing.stop(),
            request,
            status: Status::New,
            filled: 0,
            filled_value: Money::ZERO,
            free: 0,
            free_value: Money::ZERO,
            fees: Money::ZERO,
            waived: Money::ZERO,
            reason: None,
            placed_at: 0,
            arrival: None,
            priority: id,
        }
    }

    pub fn remaining(&self) -> Qty {
        self.qty - self.filled
    }

    /// How much may be filled by now. That is everything, unless the order is spread over time.
    pub(super) fn due(&self, now: u64) -> Qty {
        let Some(seconds) = self.request.spread_seconds else {
            return self.qty;
        };
        let elapsed = now.saturating_sub(self.placed_at) as u128;
        let pieces = elapsed * SPREAD_PIECES / (u128::from(seconds) * 1_000) + 1;
        (u128::from(self.qty) * pieces.min(SPREAD_PIECES)).div_ceil(SPREAD_PIECES) as Qty
    }

    /// How much can trade right now.
    pub(super) fn ready(&self, now: u64) -> Qty {
        self.due(now).saturating_sub(self.filled)
    }

    /// The part of it that others can see.
    pub(super) fn visible(&self, now: u64) -> Qty {
        match self.request.show_qty {
            Some(_) => self.shown.min(self.remaining()),
            None => self.ready(now),
        }
    }

    /// What the order cost more than it would have at the price when it was placed, fees left out.
    /// Negative if waiting paid off.
    pub fn slippage(&self, instrument: &Instrument) -> Option<Money> {
        let at_arrival = instrument.value(self.arrival?, self.filled as i64);
        let extra = self.filled_value - at_arrival;
        (self.filled > 0).then(|| extra.times(self.request.side.sign()))
    }

    pub fn is_exit(&self) -> bool {
        matches!(self.request.pricing, Pricing::Exit(_))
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
        self.pricing.accepts(self.request.side, price)
    }

    /// The fee for one more fill. Fees are worked out on the running total, so filling an order
    /// in many small pieces never costs more than filling it at once.
    pub(super) fn next_fee(&self, instrument: &Instrument, value: Money, qty: Qty) -> Money {
        let value = self.filled_value - self.free_value + value;
        instrument.fee.total(value, self.filled - self.free + qty) - self.waived - self.fees
    }

    pub(super) fn fee_so_far(&self, instrument: &Instrument) -> Money {
        instrument.fee.total(self.filled_value - self.free_value, self.filled - self.free)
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
            // The closing price can be a little worse than the market is now.
            Pricing::Market if self.request.time_in_force == TimeInForce::Close => {
                let (market, tick) = (quote.price_for(side).micros(), instrument.tick.micros());
                let worst = market + market / 10_000 * COLLAR_BPS * side.sign();
                Price::from_micros((worst / tick + side.sign().max(0)).max(1) * tick)
            }
            Pricing::Market => quote.price_for(side),
            Pricing::Limit(limit) => limit,
            Pricing::Stop { stop, limit } => limit.unwrap_or(stop),
            Pricing::Exit(exit) => exit.stop.or(exit.target).unwrap_or(quote.price_for(side)),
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
