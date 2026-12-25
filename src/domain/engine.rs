//! The order engine. Commands check the rules and record events; only [`Engine::apply`] changes
//! accounts and orders. Replaying the same events therefore always rebuilds the same state.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{
    Account, AccountId, Limits, Money, Order, OrderId, OrderRequest, Position, Price, Pricing, Qty,
    Quote, Rejection, Side, Status, TimeInForce,
    risk::{self, Reserved},
};

const MAX_DEPOSIT: Money = Money::from_cents(100_000_000_000);
const MAX_ORDER_QTY: Qty = 1_000_000;
const MAX_POSITION: Qty = 10_000_000;
const MAX_FEE_BPS: u32 = 1_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    AccountOpened {
        account: AccountId,
        name: String,
        deposit: Money,
        limits: Limits,
    },
    TradingHalted {
        account: AccountId,
        reason: String,
    },
    TradingResumed {
        account: AccountId,
    },
    OrderAccepted {
        order: OrderId,
        request: OrderRequest,
    },
    OrderRejected {
        order: OrderId,
        request: OrderRequest,
        reason: String,
    },
    OrderAmended {
        order: OrderId,
        qty: Qty,
        pricing: Pricing,
    },
    /// The market price reached the order's stop price.
    OrderTriggered {
        order: OrderId,
        price: Price,
    },
    OrderFilled {
        order: OrderId,
        qty: Qty,
        price: Price,
        fee: Money,
    },
    OrderCanceled {
        order: OrderId,
        reason: String,
    },
    OrderExpired {
        order: OrderId,
        reason: String,
    },
}

impl Event {
    pub fn order(&self) -> Option<OrderId> {
        match self {
            Event::OrderAccepted { order, .. }
            | Event::OrderRejected { order, .. }
            | Event::OrderAmended { order, .. }
            | Event::OrderTriggered { order, .. }
            | Event::OrderFilled { order, .. }
            | Event::OrderCanceled { order, .. }
            | Event::OrderExpired { order, .. } => Some(*order),
            Event::AccountOpened { .. }
            | Event::TradingHalted { .. }
            | Event::TradingResumed { .. } => None,
        }
    }
}

/// An event with its place in the journal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    pub seq: u64,
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    pub event: Event,
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("{0}")]
    Conflict(String),
    #[error(transparent)]
    Rejected(#[from] Rejection),
}

/// Changes to a working order. Anything left out stays as it is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Amendment {
    /// The new total quantity, including what is already filled.
    pub qty: Option<Qty>,
    pub limit: Option<Price>,
    pub stop: Option<Price>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PositionSummary {
    pub symbol: String,
    pub qty: Qty,
    pub cost: Money,
    pub market_value: Money,
    pub unrealized: Money,
    pub realized: Money,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountSummary {
    pub account: Account,
    /// Cash set aside for open buy orders.
    pub reserved: Money,
    pub buying_power: Money,
    pub equity: Money,
    pub realized: Money,
    pub unrealized: Money,
    pub positions: Vec<PositionSummary>,
}

#[derive(Debug, Default)]
pub struct Engine {
    now: u64,
    seq: u64,
    accounts: BTreeMap<AccountId, Account>,
    orders: BTreeMap<OrderId, Order>,
    quotes: BTreeMap<String, Quote>,
    history: HashMap<OrderId, Vec<Recorded>>,
    by_client_id: HashMap<(AccountId, String), OrderId>,
    by_account: HashMap<AccountId, Vec<OrderId>>,
    open_by_account: HashMap<AccountId, BTreeSet<OrderId>>,
    open_by_symbol: HashMap<String, BTreeSet<OrderId>>,
    unsaved: Vec<Recorded>,
}

impl Engine {
    /// Rebuilds the engine from its journal.
    pub fn replay(events: impl IntoIterator<Item = Recorded>) -> Self {
        let mut engine = Engine::default();
        for recorded in events {
            engine.apply(&recorded);
        }
        engine
    }

    /// Sets the time that new events are recorded with.
    pub fn set_time(&mut self, now: u64) {
        self.now = now;
    }

    pub fn time(&self) -> u64 {
        self.now
    }

    /// Hands over the events recorded since the last call, so they can be saved.
    pub fn take_unsaved(&mut self) -> Vec<Recorded> {
        std::mem::take(&mut self.unsaved)
    }

    // ---- Accounts ----

    pub fn open_account(
        &mut self,
        name: &str,
        deposit: Money,
        limits: Limits,
    ) -> Result<AccountId, Error> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return invalid("the account name must have 1 to 80 characters");
        }
        if deposit < Money::ZERO || deposit > MAX_DEPOSIT {
            return invalid(format!("the deposit must be between 0.00 and {MAX_DEPOSIT}"));
        }
        if limits.max_order_qty > MAX_ORDER_QTY
            || limits.max_position > MAX_POSITION
            || limits.fee_bps > MAX_FEE_BPS
        {
            return invalid(format!(
                "limits are too high: at most {MAX_ORDER_QTY} shares an order, \
                 {MAX_POSITION} shares a position and {MAX_FEE_BPS} basis points in fees"
            ));
        }
        let account = self.accounts.len() as AccountId + 1;
        self.record(Event::AccountOpened { account, name: name.to_owned(), deposit, limits });
        Ok(account)
    }

    /// The kill switch: blocks new orders and cancels every open one.
    pub fn halt(&mut self, account: AccountId, reason: &str) -> Result<(), Error> {
        if self.account(account)?.halted.is_some() {
            return Ok(());
        }
        let reason = match reason.trim() {
            "" => "stopped by the trader".to_owned(),
            text => text.chars().take(200).collect(),
        };
        self.record(Event::TradingHalted { account, reason });
        for order in self.open_orders(account) {
            self.record(Event::OrderCanceled { order, reason: "trading was halted".into() });
        }
        Ok(())
    }

    pub fn resume(&mut self, account: AccountId) -> Result<(), Error> {
        if self.account(account)?.halted.is_some() {
            self.record(Event::TradingResumed { account });
        }
        Ok(())
    }

    // ---- Orders ----

    /// Places an order. The flag is false when this request had already been placed before.
    pub fn place(&mut self, request: OrderRequest) -> Result<(OrderId, bool), Error> {
        let id = &request.client_order_id;
        if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return invalid("client_order_id must be 1 to 64 letters, digits or symbols");
        }
        if request.qty == 0 {
            return invalid("the quantity must be at least 1");
        }
        validate_pricing(request.side, request.pricing)?;
        if request.pricing == Pricing::Market && request.time_in_force.can_rest() {
            return invalid("a market order trades immediately, so use ioc or fok");
        }
        if request.pricing.stop().is_some() && !request.time_in_force.can_rest() {
            return invalid("a stop order has to wait, so use day or gtc");
        }
        let account = self.account(request.account)?;
        let quote = self.quotes.get(&request.symbol).ok_or(Error::NotFound("symbol"))?;

        let key = (request.account, request.client_order_id.clone());
        if let Some(&existing) = self.by_client_id.get(&key) {
            return if self.orders[&existing].request == request {
                Ok((existing, false))
            } else {
                conflict("this client_order_id was already used for a different order")
            };
        }

        let id = self.orders.len() as OrderId + 1;
        let order = Order::new(id, request.clone());
        let reserved = self.reserved(request.account, &request.symbol, None);
        let checked = risk::check(account, reserved, quote, &order, request.qty, request.pricing);
        match checked {
            // Rejected orders are kept too: a record of what was refused, and why.
            Err(rejection) => {
                let reason = rejection.to_string();
                self.record(Event::OrderRejected { order: id, request, reason });
            }
            Ok(()) => {
                self.record(Event::OrderAccepted { order: id, request });
                self.trade(id);
            }
        }
        Ok((id, true))
    }

    pub fn cancel(&mut self, id: OrderId) -> Result<(), Error> {
        self.open_order(id)?;
        self.record(Event::OrderCanceled { order: id, reason: "canceled by the trader".into() });
        Ok(())
    }

    /// Changes a working order. It has to pass risk again; if it fails, the order stays exactly
    /// as it was.
    pub fn amend(&mut self, id: OrderId, change: Amendment) -> Result<(), Error> {
        let order = self.open_order(id)?;
        let qty = change.qty.unwrap_or(order.qty);
        let pricing = match order.pricing {
            Pricing::Stop { stop, limit } => {
                Pricing::Stop { stop: change.stop.unwrap_or(stop), limit: change.limit.or(limit) }
            }
            _ if change.stop.is_some() && order.is_triggered() => {
                return conflict("the stop price was already reached");
            }
            _ if change.stop.is_some() => return invalid("this order has no stop price"),
            Pricing::Limit(limit) => Pricing::Limit(change.limit.unwrap_or(limit)),
            Pricing::Market if change.limit.is_some() => {
                return invalid("this order trades at the market price");
            }
            Pricing::Market => Pricing::Market,
        };
        if (qty, pricing) == (order.qty, order.pricing) {
            return Ok(());
        }
        if qty <= order.filled {
            return invalid(format!(
                "{} shares are already filled, so the quantity must be higher; \
                 cancel the order to stop the rest",
                order.filled
            ));
        }
        validate_pricing(order.request.side, pricing)?;
        let request = &order.request;
        let account = self.account(request.account)?;
        let quote = self.quotes.get(&request.symbol).ok_or(Error::NotFound("symbol"))?;
        let reserved = self.reserved(request.account, &request.symbol, Some(id));
        risk::check(account, reserved, quote, order, qty, pricing)?;

        self.record(Event::OrderAmended { order: id, qty, pricing });
        self.trade(id);
        Ok(())
    }

    /// Ends the trading day, which expires every open day order.
    pub fn close_session(&mut self) -> usize {
        let expiring: Vec<OrderId> = self
            .open_by_account
            .values()
            .flatten()
            .copied()
            .filter(|id| self.orders[id].request.time_in_force == TimeInForce::Day)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for &order in &expiring {
            self.record(Event::OrderExpired { order, reason: "the session closed".into() });
        }
        expiring.len()
    }

    // ---- Market ----

    /// Takes a new quote and triggers the stop orders it reaches. Then it fills the orders that can
    /// trade, best price first and then oldest first.
    pub fn update_quote(&mut self, quote: Quote) -> Result<(), Error> {
        if quote.bid.cents() <= 0 || quote.ask <= quote.bid || quote.ask > Price::MAX {
            return invalid("a quote needs 0 < bid < ask");
        }
        let open = |engine: &Engine| -> Vec<OrderId> {
            engine.open_by_symbol.get(&quote.symbol).into_iter().flatten().copied().collect()
        };
        for order in open(self) {
            let price = quote.price_for(self.orders[&order].request.side);
            if self.orders[&order].is_triggered_by(price) {
                self.record(Event::OrderTriggered { order, price });
            }
        }

        let mut reached: Vec<&Order> = open(self)
            .iter()
            .map(|id| &self.orders[id])
            .filter(|order| order.is_marketable_at(quote.price_for(order.request.side)))
            .collect();
        reached.sort_by_key(|order| {
            // Only triggered sell stops can wait without a limit. They take any price, so they
            // go first.
            let limit = order.pricing.limit().map_or(0, Price::cents);
            let best_first = match order.request.side {
                Side::Buy => -limit,
                Side::Sell => limit,
            };
            (best_first, order.priority)
        });
        let reached: Vec<OrderId> = reached.into_iter().map(|order| order.id).collect();

        self.quotes.insert(quote.symbol.clone(), quote);
        for id in reached {
            self.trade(id);
        }
        Ok(())
    }

    /// Trades an open order against the current quote, then deals with what is left.
    fn trade(&mut self, id: OrderId) {
        let order = &self.orders[&id];
        let (side, time_in_force) = (order.request.side, order.request.time_in_force);
        let symbol = order.request.symbol.clone();
        let Some(quote) = self.quotes.get_mut(&symbol) else {
            return;
        };

        let price = quote.price_for(side);
        let marketable = order.is_marketable_at(price);
        let mut qty = if marketable { order.remaining().min(quote.size_for(side)) } else { 0 };
        if time_in_force == TimeInForce::Fok && qty < order.remaining() {
            qty = 0;
        }
        if qty > 0 {
            let fee_bps = self.accounts[&order.request.account].limits.fee_bps;
            let fee = order.next_fee(price.notional(qty), fee_bps);
            quote.take(side, qty);
            self.record(Event::OrderFilled { order: id, qty, price, fee });
        }
        if self.orders[&id].status.is_open() && !time_in_force.can_rest() {
            let reason = match (marketable, time_in_force) {
                (false, _) => "the market price is not within the limit",
                (true, TimeInForce::Fok) => "not enough shares to fill it completely",
                (true, _) => "no more shares available at this price",
            };
            self.record(Event::OrderCanceled { order: id, reason: reason.into() });
        }
    }

    // ---- Queries ----

    pub fn account(&self, id: AccountId) -> Result<&Account, Error> {
        self.accounts.get(&id).ok_or(Error::NotFound("account"))
    }

    pub fn accounts(&self) -> impl Iterator<Item = &Account> {
        self.accounts.values()
    }

    pub fn order(&self, id: OrderId) -> Result<&Order, Error> {
        self.orders.get(&id).ok_or(Error::NotFound("order"))
    }

    pub fn order_history(&self, id: OrderId) -> &[Recorded] {
        self.history.get(&id).map_or(&[], Vec::as_slice)
    }

    /// An account's orders, newest first.
    pub fn orders(&self, account: AccountId) -> impl ExactSizeIterator<Item = &Order> {
        let ids = self.by_account.get(&account).map_or(&[][..], Vec::as_slice);
        ids.iter().rev().map(|id| &self.orders[id])
    }

    pub fn quotes(&self) -> impl Iterator<Item = &Quote> {
        self.quotes.values()
    }

    pub fn summary(&self, id: AccountId) -> Result<AccountSummary, Error> {
        let account = self.account(id)?;
        let positions: Vec<PositionSummary> = account
            .positions
            .iter()
            .map(|(symbol, position)| {
                // Shares are worth what they could be sold for now, which is the bid.
                let Position { qty, cost, realized } = *position;
                let market_value = self.quotes.get(symbol).map_or(cost, |q| q.bid.notional(qty));
                let unrealized = market_value - cost;
                PositionSummary {
                    symbol: symbol.clone(),
                    qty,
                    cost,
                    market_value,
                    unrealized,
                    realized,
                }
            })
            .collect();
        let reserved = self.reserved(id, "", None).cash;
        Ok(AccountSummary {
            reserved,
            buying_power: account.cash - reserved,
            equity: account.cash + positions.iter().map(|p| p.market_value).sum(),
            realized: positions.iter().map(|p| p.realized).sum(),
            unrealized: positions.iter().map(|p| p.unrealized).sum(),
            account: account.clone(),
            positions,
        })
    }

    fn open_order(&self, id: OrderId) -> Result<&Order, Error> {
        let order = self.order(id)?;
        if order.status.is_open() {
            return Ok(order);
        }
        let status = match order.status {
            Status::Filled => "filled",
            Status::Expired => "expired",
            Status::Rejected => "rejected",
            _ => "canceled",
        };
        conflict(format!("the order is already {status}"))
    }

    fn open_orders(&self, account: AccountId) -> Vec<OrderId> {
        self.open_by_account.get(&account).into_iter().flatten().copied().collect()
    }

    fn reserved(&self, account: AccountId, symbol: &str, except: Option<OrderId>) -> Reserved {
        let fee_bps = self.accounts[&account].limits.fee_bps;
        let mut reserved = Reserved::default();
        for id in self.open_by_account.get(&account).into_iter().flatten() {
            if Some(*id) == except {
                continue;
            }
            let order = &self.orders[id];
            let same_symbol = order.request.symbol == symbol;
            // A waiting buy always has a limit, so the most it can cost is known.
            match (order.request.side, order.pricing.limit()) {
                (Side::Buy, Some(limit)) => {
                    reserved.cash += order.cash_needed(order.qty, limit, fee_bps);
                    if same_symbol {
                        reserved.buying += order.remaining();
                    }
                }
                (Side::Sell, _) if same_symbol => reserved.selling += order.remaining(),
                _ => {}
            }
        }
        reserved
    }

    // ---- Events ----

    fn record(&mut self, event: Event) {
        let recorded = Recorded { seq: self.seq + 1, at: self.now, event };
        self.apply(&recorded);
        self.unsaved.push(recorded);
    }

    fn apply(&mut self, recorded: &Recorded) {
        self.seq = recorded.seq;
        match &recorded.event {
            Event::AccountOpened { account, name, deposit, limits } => {
                self.accounts.insert(
                    *account,
                    Account {
                        id: *account,
                        name: name.clone(),
                        deposited: *deposit,
                        cash: *deposit,
                        fees: Money::ZERO,
                        limits: limits.clone(),
                        halted: None,
                        positions: BTreeMap::new(),
                    },
                );
            }
            Event::TradingHalted { account, reason } => {
                self.account_mut(*account).halted = Some(reason.clone());
            }
            Event::TradingResumed { account } => self.account_mut(*account).halted = None,
            Event::OrderAccepted { order, request } => {
                self.add_order(Order::new(*order, request.clone()), recorded.seq);
                let open = self.open_by_account.entry(request.account).or_default();
                open.insert(*order);
                let open = self.open_by_symbol.entry(request.symbol.clone()).or_default();
                open.insert(*order);
            }
            Event::OrderRejected { order, request, reason } => {
                self.add_order(Order::new(*order, request.clone()), recorded.seq);
                self.close(*order, Status::Rejected, reason);
            }
            Event::OrderAmended { order, qty, pricing } => {
                let order = self.order_mut(*order);
                // Asking for less keeps the place in the queue; a new price or more shares does not.
                if *pricing != order.pricing || *qty > order.qty {
                    order.priority = recorded.seq;
                }
                order.qty = *qty;
                order.pricing = *pricing;
                order.stop = pricing.stop().or(order.stop);
            }
            Event::OrderTriggered { order, .. } => {
                let order = self.order_mut(*order);
                order.pricing = order.pricing.triggered();
                order.priority = recorded.seq;
            }
            Event::OrderFilled { order: id, qty, price, fee } => {
                let order = self.order_mut(*id);
                order.filled += qty;
                order.filled_value += price.notional(*qty);
                order.fees += *fee;
                order.status = Status::PartiallyFilled;
                let done = order.remaining() == 0;
                let OrderRequest { account, symbol, side, .. } = order.request.clone();
                self.account_mut(account).settle(&symbol, side, *qty, *price, *fee);
                if done {
                    self.close(*id, Status::Filled, "");
                }
            }
            Event::OrderCanceled { order, reason } => self.close(*order, Status::Canceled, reason),
            Event::OrderExpired { order, reason } => self.close(*order, Status::Expired, reason),
        }
        if let Some(order) = recorded.event.order() {
            self.history.entry(order).or_default().push(recorded.clone());
        }
    }

    fn add_order(&mut self, mut order: Order, priority: u64) {
        order.priority = priority;
        let key = (order.request.account, order.request.client_order_id.clone());
        self.by_client_id.insert(key, order.id);
        self.by_account.entry(order.request.account).or_default().push(order.id);
        self.orders.insert(order.id, order);
    }

    fn close(&mut self, id: OrderId, status: Status, reason: &str) {
        let order = self.order_mut(id);
        order.status = status;
        order.reason = (!reason.is_empty()).then(|| reason.to_owned());
        let (account, symbol) = (order.request.account, order.request.symbol.clone());
        if let Some(open) = self.open_by_account.get_mut(&account) {
            open.remove(&id);
        }
        if let Some(open) = self.open_by_symbol.get_mut(&symbol) {
            open.remove(&id);
        }
    }

    // Events are only recorded after these lookups succeeded, so a miss means a damaged journal.
    fn account_mut(&mut self, id: AccountId) -> &mut Account {
        self.accounts.get_mut(&id).expect("journal refers to an unknown account")
    }

    fn order_mut(&mut self, id: OrderId) -> &mut Order {
        self.orders.get_mut(&id).expect("journal refers to an unknown order")
    }
}

fn validate_pricing(side: Side, pricing: Pricing) -> Result<(), Error> {
    for price in [pricing.limit(), pricing.stop()].into_iter().flatten() {
        if price.cents() <= 0 || price > Price::MAX {
            return invalid(format!("prices must be between 0.01 and {}", Price::MAX));
        }
    }
    match (side, pricing) {
        (Side::Buy, Pricing::Stop { limit: None, .. }) => {
            invalid("a stop order to buy needs a limit price, so its cost is known")
        }
        (Side::Buy, Pricing::Stop { stop, limit: Some(limit) }) if limit < stop => {
            invalid("to buy, the limit price cannot be below the stop price")
        }
        (Side::Sell, Pricing::Stop { stop, limit: Some(limit) }) if limit > stop => {
            invalid("to sell, the limit price cannot be above the stop price")
        }
        _ => Ok(()),
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error::Invalid(message.into()))
}

fn conflict<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error::Conflict(message.into()))
}
