//! The order engine. Commands check the rules and record events; only [`Engine::apply`] changes
//! accounts and orders. Replaying the same events therefore always rebuilds the same state.
//!
//! Orders are handled here, the end of a day and repos in `settlement.rs`, and totals in
//! `summary.rs`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use thiserror::Error;

use super::{
    Account, AccountId, Alert, AlertId, Date, Event, Exit, Hedge, Instrument, Limits, MarketClose,
    Money, Order, OrderId, OrderRequest, Pair, PairId, PairStatus, Period, Position, Price,
    Pricing, Product, Qty, Quote, Rates, Recorded, Rejection, Repo, RepoId, Side, Statement,
    Status, Stop, TimeInForce,
    auction::CrowdOrder,
    book::{Books, How, Offer},
    margin::{Pending, Terms},
    risk::{self, Standing},
    split,
};

const MAX_DEPOSIT: Money = Money::from_cents(100_000_000_000);
const MAX_ORDER_QTY: Qty = 1_000_000;
const MAX_POSITION: Qty = 1_000_000;
const MAX_MULTIPLIER: Qty = 1_000;
/// The most parts that can be traded together.
const MAX_LEGS: usize = 6;
const MIN_SPREAD: u32 = 10;
const MAX_SPREAD: u32 = 24 * 60 * 60;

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
#[derive(Clone, Debug, Default)]
pub struct Amendment {
    /// The new total quantity, including what is already filled.
    pub qty: Option<Qty>,
    pub limit: Option<Price>,
    pub stop: Option<Price>,
    /// The client's own reference for this change. Later changes can refer to the order by it.
    pub client_order_id: Option<String>,
}

#[derive(Debug, Default)]
pub struct Engine {
    pub(super) now: u64,
    seq: u64,
    pub(super) date: Date,
    /// Every trading day, with the number of the event that started it.
    days: Vec<(u64, Date)>,
    pub(super) instruments: BTreeMap<String, Instrument>,
    pub(super) delisted: BTreeSet<String>,
    pub(super) accounts: BTreeMap<AccountId, Account>,
    pub(super) repos: BTreeMap<RepoId, Repo>,
    pub(super) repo_count: u64,
    pub(super) quotes: BTreeMap<String, Quote>,
    /// What the simulated market wants to trade in each closing auction.
    pub(super) crowds: HashMap<String, Vec<CrowdOrder>>,
    /// The latest closing price of each stock, and its day.
    pub(super) closes: HashMap<String, (Date, Price)>,
    /// Of each stock: the number of the event, the day, and what one share became.
    pub(super) splits: HashMap<String, Vec<(u64, Date, u32)>>,
    pub(super) alerts: BTreeMap<AlertId, Alert>,
    pub(super) alert_count: u64,
    /// The alerts that have not gone off yet, by symbol.
    pub(super) watched: HashMap<String, BTreeSet<AlertId>>,
    pub(super) pairs: BTreeMap<PairId, Pair>,
    pub(super) waiting_pairs: BTreeSet<PairId>,
    pub(super) hedges: BTreeMap<(AccountId, String), Hedge>,
    pub(super) rates: Rates,
    pub(super) orders: BTreeMap<OrderId, Order>,
    history: HashMap<OrderId, Vec<Recorded>>,
    activity: HashMap<AccountId, Vec<Recorded>>,
    statements: HashMap<AccountId, Vec<Statement>>,
    /// How much an account held of everything, for each of its statements.
    evenings: HashMap<AccountId, Vec<Vec<(String, i64)>>>,
    /// The market at the end of each day, with the number of the event.
    market_closes: BTreeMap<Date, (u64, MarketClose)>,
    /// Includes the references of changes to an order.
    by_client_id: HashMap<(AccountId, String), OrderId>,
    /// For each account: the events about its orders, by number.
    order_events: HashMap<AccountId, Vec<(u64, OrderId)>>,
    by_account: HashMap<AccountId, Vec<OrderId>>,
    open_by_account: HashMap<AccountId, BTreeSet<OrderId>>,
    pub(super) open_by_symbol: HashMap<String, BTreeSet<OrderId>>,
    pub(super) books: Books,
    /// The orders of each block, by the number of the first.
    pub(super) blocks: HashMap<OrderId, Vec<OrderId>>,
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

    /// Goes on with the next event of a journal.
    pub fn replay_next(&mut self, recorded: &Recorded) {
        self.apply(recorded);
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
        if limits.max_order_qty > MAX_ORDER_QTY || limits.max_position > MAX_POSITION {
            return invalid(format!("quantity limits can be at most {MAX_ORDER_QTY}"));
        }
        validate_loss_limit(limits.max_daily_loss)?;
        validate_loss_limit(limits.max_weekly_loss)?;
        validate_share(limits.max_share_pct)?;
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
        self.cancel_all(account, "trading was halted");
        Ok(())
    }

    pub fn resume(&mut self, account: AccountId) -> Result<(), Error> {
        if self.account(account)?.halted.is_some() {
            self.record(Event::TradingResumed { account });
        }
        Ok(())
    }

    /// Sets what an account may not trade, and how much it can put into one share or bond. It keeps
    /// what it has, but orders that wait to buy or sell something banned are canceled.
    pub fn set_rules(
        &mut self,
        account: AccountId,
        banned: BTreeSet<String>,
        max_share_pct: Option<u32>,
    ) -> Result<(), Error> {
        let limits = &self.account(account)?.limits;
        validate_share(max_share_pct)?;
        let is_known = |root: &&String| self.instruments.values().any(|i| i.root() == **root);
        if let Some(unknown) = banned.iter().find(|root| !is_known(root)) {
            return invalid(format!("{unknown} does not trade here"));
        }
        if (&limits.banned, limits.max_share_pct) == (&banned, max_share_pct) {
            return Ok(());
        }
        self.record(Event::RulesSet { account, banned: banned.clone(), max_share_pct });
        for order in self.open_orders(account) {
            let Order { request, .. } = &self.orders[&order];
            let root = self.instruments[&request.symbol].root();
            // Exits only close positions, which is still allowed.
            if banned.contains(root) && !self.orders[&order].is_exit() {
                let reason = format!("this account may no longer trade {root}");
                self.record(Event::OrderCanceled { order, reason, client_order_id: None });
            }
        }
        Ok(())
    }

    /// Sets how much the account can lose in a day or week, or takes the limit away. If trading was
    /// already stopped, it stays stopped: a limit that can be raised in the heat of the moment is
    /// not a limit.
    pub fn set_loss_limit(
        &mut self,
        account: AccountId,
        period: Period,
        limit: Option<Money>,
    ) -> Result<(), Error> {
        validate_loss_limit(limit)?;
        if self.account(account)?.limits.max_loss(period) != limit {
            self.record(Event::LossLimitSet { account, limit, period });
            self.enforce_loss_limit(account);
        }
        Ok(())
    }

    /// How much more the account is worth than on the evening before the day or week started.
    pub fn profit_this(&self, period: Period, account: AccountId) -> Result<Money, Error> {
        let start = period.start(self.date);
        let before = self.statements(account).iter().rfind(|statement| statement.date < start);
        let before = match before {
            Some(statement) => statement.equity,
            None => self.account(account)?.deposited,
        };
        Ok(self.summary(account)?.equity - before)
    }

    /// Stops the accounts that lost too much today or this week.
    pub fn enforce_loss_limits(&mut self) {
        for account in self.accounts.keys().copied().collect::<Vec<_>>() {
            self.enforce_loss_limit(account);
        }
    }

    pub(super) fn enforce_loss_limit(&mut self, id: AccountId) {
        // The week comes first, because a stop for the week includes the day.
        for period in [Period::Week, Period::Day] {
            let Some(account) = self.accounts.get(&id) else {
                return;
            };
            if account.stopped.as_ref().is_some_and(|stop| stop.period >= period) {
                return;
            }
            let Some(limit) = account.limits.max_loss(period) else {
                continue;
            };
            let loss = -self.profit_this(period, id).expect("the account exists");
            if loss >= limit {
                self.stop(id, period, loss, limit);
            }
        }
    }

    fn stop(&mut self, id: AccountId, period: Period, loss: Money, limit: Money) {
        self.record(Event::LossLimitReached { account: id, loss, limit, period });
        let reason = match period {
            Period::Day => "the daily loss limit was reached",
            Period::Week => "the weekly loss limit was reached",
        };
        self.end_pairs(id, reason);
        for order in self.open_orders(id) {
            // Exits only make positions smaller, so they are needed now more than ever.
            if !self.orders[&order].is_exit() {
                let reason = reason.into();
                self.record(Event::OrderCanceled { order, reason, client_order_id: None });
            }
        }
    }

    // ---- Instruments and market data ----

    pub fn list(&mut self, instrument: Instrument) -> Result<(), Error> {
        if self.instruments.contains_key(&instrument.symbol) {
            return conflict("this symbol was already used");
        }
        // This is what keeps every trade an exact number of cents.
        let cents = instrument.tick.micros() * instrument.multiplier as i64;
        if instrument.tick.micros() <= 0
            || !(1..=MAX_MULTIPLIER).contains(&instrument.multiplier)
            || cents % 10_000 != 0
        {
            return invalid("one tick has to be worth a whole number of cents");
        }
        self.record(Event::InstrumentListed { instrument });
        Ok(())
    }

    pub fn is_listed(&self, symbol: &str) -> bool {
        self.instruments.contains_key(symbol) && !self.delisted.contains(symbol)
    }

    pub fn update_rates(&mut self, rates: Rates) {
        self.rates = rates;
    }

    /// Takes a new quote and triggers the stop orders it reaches. Then it fills the orders that can
    /// trade, best price first and then oldest first.
    pub fn update_quote(&mut self, quote: Quote) -> Result<(), Error> {
        if !self.is_listed(&quote.symbol) {
            return Err(Error::NotFound("symbol"));
        }
        let tick = self.instruments[&quote.symbol].tick;
        if quote.bid.micros() <= 0
            || quote.ask <= quote.bid
            || quote.ask > Price::MAX
            || !quote.bid.is_on_tick(tick)
            || !quote.ask.is_on_tick(tick)
        {
            return invalid("a quote needs 0 < bid < ask, both on the tick");
        }
        self.check_alerts(&quote);
        let open = |engine: &Engine| -> Vec<OrderId> {
            engine.open_by_symbol.get(&quote.symbol).into_iter().flatten().copied().collect()
        };
        for order in open(self) {
            let price = quote.price_for(self.orders[&order].request.side);
            self.trail(order, price);
            if self.orders[&order].is_triggered_by(price) {
                self.record(Event::OrderTriggered { order, price });
            }
        }

        let mut reached: Vec<&Order> = open(self)
            .iter()
            .map(|id| &self.orders[id])
            .filter(|order| {
                let side = order.request.side;
                // Most waiting orders cannot trade with each other, or they would have. But one
                // that was just triggered can, and so can the next piece of a spread order.
                order.is_marketable_at(quote.price_for(side))
                    || self
                        .best_waiting(&quote.symbol, side)
                        .is_some_and(|price| order.is_marketable_at(price))
            })
            .collect();
        reached.sort_by_key(|order| {
            // Orders without a limit take any price, so they go first.
            let limit = order.pricing.limit();
            let rank = limit.map_or(i64::MIN, |limit| -limit.micros() * order.request.side.sign());
            (rank, order.priority)
        });
        let reached: Vec<OrderId> = reached.into_iter().map(|order| order.id).collect();

        self.quotes.insert(quote.symbol.clone(), quote);
        for id in reached {
            self.trade(id);
        }
        Ok(())
    }

    // ---- Orders ----

    /// Places an order. The flag is false when this request had already been placed before.
    pub fn place(&mut self, request: OrderRequest) -> Result<(OrderId, bool), Error> {
        if let Some(existing) = self.placed_before(&request)? {
            return Ok((existing, false));
        }
        if request.block.is_some() {
            return invalid("only the system links the orders of a block");
        }
        self.validate(&request)?;
        // Prices have not moved since the last check, but fees and spreads cost money too.
        self.enforce_loss_limit(request.account);

        let id = self.next_order_id();
        let order = Order::new(id, request.clone());
        let checked = self.check(&order, request.qty, request.pricing);
        match checked.and_then(|()| self.check_waits(&order, request.pricing)) {
            // Rejected orders are kept too: a record of what was refused, and why.
            Err(rejection) => {
                let reason = rejection.to_string();
                self.record(Event::OrderRejected { order: id, request, reason });
            }
            Ok(()) => {
                self.accept(id, request);
                self.trade(id);
            }
        }
        Ok((id, true))
    }

    /// Finds the order that a repeated request already created.
    /// What the client sent. A split changes the order later, but not this.
    fn asked_for(&self, id: OrderId) -> Option<&OrderRequest> {
        match &self.order_history(id).first()?.event {
            Event::OrderAccepted { request, .. } | Event::OrderRejected { request, .. } => {
                Some(request)
            }
            _ => None,
        }
    }

    fn placed_before(&self, request: &OrderRequest) -> Result<Option<OrderId>, Error> {
        let key = (request.account, request.client_order_id.clone());
        match self.by_client_id.get(&key) {
            Some(id) if self.asked_for(*id) == Some(request) => Ok(Some(*id)),
            Some(_) => conflict("this client_order_id was already used for a different order"),
            None => Ok(None),
        }
    }

    pub(super) fn validate(&self, request: &OrderRequest) -> Result<(), Error> {
        validate_client_id(&request.client_order_id)?;
        if request.qty == 0 {
            return invalid("the quantity must be at least 1");
        }
        if let Some(seconds) = request.spread_seconds {
            // Without a limit, a rising price could make it cost more than the account has.
            let waits = request.time_in_force.can_rest();
            if !matches!(request.pricing, Pricing::Limit(_)) || !waits {
                return invalid("only day and gtc orders with a limit can be spread over time");
            }
            if !(MIN_SPREAD..=MAX_SPREAD).contains(&seconds) {
                return invalid(format!("spread it over {MIN_SPREAD} to {MAX_SPREAD} seconds"));
            }
        }
        let waits =
            matches!(request.pricing, Pricing::Limit(_)) && request.time_in_force.can_rest();
        if (request.show_qty.is_some() || request.wait_only) && !waits {
            return invalid("only day and gtc orders with a limit can wait in the book");
        }
        if request.show_qty.is_some_and(|show| show == 0 || show >= request.qty) {
            return invalid("show at least 1, and less than the whole quantity");
        }
        if request.spread_seconds.is_some() && (request.show_qty.is_some() || request.wait_only) {
            return invalid("an order that is spread over time cannot hide its size or only wait");
        }
        if request.pricing == Pricing::Market && request.time_in_force.can_rest() {
            return invalid(
                "a market order trades immediately or at the close: use ioc, fok or close",
            );
        }
        let waits = matches!(request.pricing, Pricing::Stop { .. } | Pricing::Exit(_));
        if waits && !request.time_in_force.can_rest() {
            return invalid("this order has to wait for its price, so use day or gtc");
        }
        if request.parent.is_some() {
            return invalid("only the system links an exit to its order");
        }
        self.account(request.account)?;
        if !self.quotes.contains_key(&request.symbol) {
            return Err(Error::NotFound("symbol"));
        }
        if request.time_in_force == TimeInForce::Close && !self.has_auction(&request.symbol) {
            return invalid("only stocks have a closing auction");
        }
        let instrument = &self.instruments[&request.symbol];
        validate_pricing(instrument, request.side, request.pricing)?;
        if let Some(exit) = request.exit {
            if matches!(request.pricing, Pricing::Exit(_)) {
                return invalid("an exit cannot have an exit of its own");
            }
            let market = self.quotes[&request.symbol].price_for(request.side);
            let entry = request.pricing.limit().or(request.pricing.stop()).unwrap_or(market);
            validate_pricing(instrument, request.side.opposite(), Pricing::Exit(exit))?;
            validate_entry(request.side, entry, exit)?;
        }
        Ok(())
    }

    /// Buys and sells several instruments at the market price, either all of them or none.
    /// Together they can need far less money than one by one.
    pub fn place_together(
        &mut self,
        account: AccountId,
        client_order_id: &str,
        legs: &[(String, i64)],
    ) -> Result<Vec<OrderId>, Error> {
        let requests = self.orders_together(account, client_order_id, legs)?;
        let mut placed = Vec::new();
        for request in &requests {
            placed.extend(self.placed_before(request)?);
        }
        if placed.len() == requests.len() {
            return Ok(placed);
        }
        self.check_offered(&requests)?;
        self.check_together(&requests)?;
        Ok(self.trade_together(requests))
    }

    /// The orders that buy and sell several instruments at the market price.
    pub(super) fn orders_together(
        &self,
        account: AccountId,
        client_order_id: &str,
        legs: &[(String, i64)],
    ) -> Result<Vec<OrderRequest>, Error> {
        if !(1..=MAX_LEGS).contains(&legs.len()) {
            return invalid(format!("choose 1 to {MAX_LEGS} parts"));
        }
        let symbols: BTreeSet<&String> = legs.iter().map(|(symbol, _)| symbol).collect();
        if symbols.len() != legs.len() {
            return invalid("each part has to be a different instrument");
        }
        let requests: Vec<OrderRequest> = (1..)
            .zip(legs)
            .map(|(number, (symbol, qty))| OrderRequest {
                account,
                client_order_id: format!("{client_order_id}-{number}"),
                symbol: symbol.clone(),
                side: if *qty > 0 { Side::Buy } else { Side::Sell },
                pricing: Pricing::Market,
                qty: qty.unsigned_abs(),
                time_in_force: TimeInForce::Fok,
                exit: None,
                spread_seconds: None,
                show_qty: None,
                wait_only: false,
                block: None,
                parent: None,
            })
            .collect();
        self.account(account)?;
        for request in &requests {
            self.validate(request)?;
        }
        Ok(requests)
    }

    /// Whether the market offers enough for all of these orders right now.
    pub(super) fn check_offered(&self, requests: &[OrderRequest]) -> Result<(), Error> {
        for OrderRequest { symbol, side, qty, .. } in requests {
            let offered = self.quotes[symbol].size_for(*side);
            if *qty > offered {
                return conflict(format!("only {offered} of {symbol} are on offer right now"));
            }
        }
        Ok(())
    }

    /// The checks before several new orders trade together, with the money they need in total.
    pub(super) fn check_together(&mut self, requests: &[OrderRequest]) -> Result<(), Error> {
        for request in requests {
            if self.placed_before(request)?.is_some() {
                return conflict("this client_order_id was already used for a different order");
            }
        }
        let account = requests[0].account;
        self.enforce_loss_limit(account);
        let mut after = self.account(account)?.clone();
        for OrderRequest { symbol, side, qty, .. } in requests {
            let (side, qty) = (*side, *qty);
            let (instrument, price) =
                (&self.instruments[symbol], self.quotes[symbol].price_for(side));
            let position = after.positions.entry(symbol.clone()).or_default();
            after.cash += position.trade(instrument, side, qty, price);
            after.cash -= instrument.fee.total(instrument.value(price, qty as i64), qty);
            after.cash -= instrument.accrued(self.date).times(qty as i64 * side.sign());
        }
        let funds = self.funds(&self.accounts[&account], None, None);
        let funds_after = self.funds(&after, None, None);
        for request in requests {
            let order = Order::new(self.next_order_id(), request.clone());
            let standing = Standing { funds, funds_after, ..self.standing(&order) };
            risk::check(&standing, &order, request.qty, request.pricing)?;
        }
        Ok(())
    }

    /// Only for orders that passed all the checks just now.
    pub(super) fn trade_together(&mut self, requests: Vec<OrderRequest>) -> Vec<OrderId> {
        let trade = |request| {
            let order = self.next_order_id();
            self.accept(order, request);
            self.trade(order);
            order
        };
        requests.into_iter().map(trade).collect()
    }

    pub fn cancel(&mut self, id: OrderId) -> Result<(), Error> {
        self.cancel_as(id, None)
    }

    /// Cancels an order, with the client's own reference for the request.
    pub fn cancel_as(&mut self, id: OrderId, client_id: Option<String>) -> Result<(), Error> {
        let account = self.open_order(id)?.request.account;
        self.check_unused(account, client_id.as_deref())?;
        self.record(Event::OrderCanceled {
            order: id,
            reason: "canceled by the trader".into(),
            client_order_id: client_id,
        });
        Ok(())
    }

    fn check_unused(&self, account: AccountId, client_id: Option<&str>) -> Result<(), Error> {
        let Some(id) = client_id else {
            return Ok(());
        };
        validate_client_id(id)?;
        match self.order_by_client_id(account, id) {
            Some(_) => conflict("this client_order_id was already used"),
            None => Ok(()),
        }
    }

    /// Finds an order by the client's reference for it, or for one of its changes.
    pub fn order_by_client_id(&self, account: AccountId, client_id: &str) -> Option<OrderId> {
        self.by_client_id.get(&(account, client_id.to_owned())).copied()
    }

    /// The events about an account's orders that came after event `after`: their numbers and orders.
    pub fn order_events(&self, account: AccountId, after: u64) -> &[(u64, OrderId)] {
        let events = self.order_events.get(&account).map_or(&[][..], Vec::as_slice);
        &events[events.partition_point(|(seq, _)| *seq <= after)..]
    }

    /// The numbers of all events about an account and its orders, oldest first.
    pub fn events_of(&self, account: AccountId) -> Vec<u64> {
        let orders = self.order_events(account, 0).iter().map(|(seq, _)| *seq);
        let mut events: Vec<u64> =
            orders.chain(self.activity(account).iter().map(|event| event.seq)).collect();
        events.sort_unstable();
        events
    }

    /// The number of the latest event.
    pub fn last_event(&self) -> u64 {
        self.seq
    }

    /// Changes a working order. It has to pass risk again; if it fails, the order stays exactly
    /// as it was.
    pub fn amend(&mut self, id: OrderId, change: Amendment) -> Result<(), Error> {
        let order = self.open_order(id)?;
        if order.request.block.is_some() {
            return conflict("an order in a block cannot be changed, only canceled");
        }
        let qty = change.qty.unwrap_or(order.qty);
        let pricing = match order.pricing {
            Pricing::Stop { stop, limit } => {
                Pricing::Stop { stop: change.stop.unwrap_or(stop), limit: change.limit.or(limit) }
            }
            Pricing::Exit(exit) => Pricing::Exit(Exit {
                target: change.limit.or(exit.target),
                stop: change.stop.or(exit.stop),
                trail: exit.trail,
            }),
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
        self.check_unused(order.request.account, change.client_order_id.as_deref())?;
        // Whoever gave the change a reference waits to hear about it, even if nothing changes.
        if (qty, pricing) == (order.qty, order.pricing) && change.client_order_id.is_none() {
            return Ok(());
        }
        if qty <= order.filled {
            return invalid(format!(
                "{} are already filled, so the quantity must be higher; \
                 cancel the order to stop the rest",
                order.filled
            ));
        }
        validate_pricing(&self.instruments[&order.request.symbol], order.request.side, pricing)?;
        self.check(order, qty, pricing)?;
        self.check_waits(order, pricing)?;

        let client_order_id = change.client_order_id;
        self.record(Event::OrderAmended { order: id, qty, pricing, client_order_id });
        self.trade(id);
        Ok(())
    }

    pub(super) fn check(&self, order: &Order, qty: Qty, pricing: Pricing) -> Result<(), Rejection> {
        let standing = self.standing(order);
        let Standing { account, instrument, quote, .. } = standing;
        // The size limits come first, so that these amounts cannot overflow.
        let checked_qty = qty.min(account.limits.max_order_qty.saturating_add(order.filled));
        let pending = order.pending(instrument, quote, checked_qty, pricing);
        let funds_after = self.funds(account, Some(order.id), Some((&instrument.symbol, pending)));
        risk::check(&Standing { funds_after, ..standing }, order, qty, pricing)
    }

    /// Where the account stands without this order.
    fn standing(&self, order: &Order) -> Standing<'_> {
        let OrderRequest { account, symbol, .. } = &order.request;
        let account = &self.accounts[account];
        let funds = self.funds(account, Some(order.id), None);
        Standing {
            account,
            instrument: &self.instruments[symbol],
            quote: &self.quotes[symbol],
            buying: self.open_qty(account.id, symbol, Side::Buy, Some(order.id)),
            selling: self.open_qty(account.id, symbol, Side::Sell, Some(order.id)),
            pledged: self.pledged(account.id, symbol),
            funds,
            equity: match account.limits.max_share_pct {
                Some(_) => self.summary(account.id).ok().map(|summary| summary.equity),
                None => None,
            },
            funds_after: funds,
        }
    }

    /// Trades an open order with whatever is on offer, then deals with what is left.
    pub(super) fn trade(&mut self, id: OrderId) {
        let order = &self.orders[&id];
        if !order.status.is_open() || order.request.time_in_force == TimeInForce::Close {
            return;
        }
        let (side, time_in_force) = (order.request.side, order.request.time_in_force);
        let symbol = order.request.symbol.clone();
        if order.request.wait_only {
            return self.trade_at_own_price(id);
        }
        let on_offer: Qty = self.accepted(order).map(|offer| offer.total).sum();
        let too_few = time_in_force == TimeInForce::Fok && on_offer < self.left_of_block(order);
        if !too_few {
            self.take_offers(id);
        }
        if time_in_force.is_immediate() {
            let order = &self.orders[&id];
            let market = self.quotes[&symbol].price_for(side);
            let reason = if on_offer == 0 && !order.is_marketable_at(market) {
                "the market price is not within the limit"
            } else if too_few {
                "not enough on offer to fill it completely"
            } else {
                "nothing more on offer at this price"
            };
            // In a block, some can still be open when this one is done.
            for order in self.partners(order) {
                let reason = reason.into();
                self.record(Event::OrderCanceled { order, reason, client_order_id: None });
            }
        }
    }

    /// Trades with the best offers until the order is filled or nobody is left.
    fn take_offers(&mut self, id: OrderId) {
        // One offer at a time, because a new piece of a hidden order can come after each.
        loop {
            // In a block, some are done a little earlier than others.
            let Some(&id) = self.partners(&self.orders[&id]).first() else {
                return;
            };
            let order = &self.orders[&id];
            let wanted = match order.request.block {
                Some(_) => self.left_of_block(order),
                None => self.can_fill(order).min(order.ready(self.now)),
            };
            let Some(Offer { price, shown, with, .. }) = self.accepted(order).next() else {
                return;
            };
            let qty = shown.min(wanted);
            if qty == 0 {
                return;
            }
            let OrderRequest { side, symbol, .. } = &order.request;
            if let (None, Some(quote)) = (with, self.quotes.get_mut(symbol)) {
                quote.take(*side, qty);
            }
            self.fill(id, qty, price, with, How::Took);
            if let Some(other) = with {
                self.fill(other, qty, price, Some(id), How::Waited);
            }
        }
    }

    /// The market has come to an order that only waits. It gets the price it waited at.
    fn trade_at_own_price(&mut self, id: OrderId) {
        let order = &self.orders[&id];
        let (side, symbol) = (order.request.side, order.request.symbol.clone());
        let (Some(price), Some(quote)) = (order.pricing.limit(), self.quotes.get_mut(&symbol))
        else {
            return;
        };
        let qty = order.remaining().min(quote.size_for(side));
        if qty > 0 && order.is_marketable_at(quote.price_for(side)) {
            quote.take(side, qty);
            self.fill(id, qty, price, None, How::Waited);
        }
    }

    /// An order that only waits must not find anyone to trade with straight away.
    fn check_waits(&self, order: &Order, pricing: Pricing) -> Result<(), Rejection> {
        let order = Order { pricing, ..order.clone() };
        match self.accepted(&order).next() {
            Some(offer) if order.request.wait_only => {
                Err(Rejection::WouldTrade { price: offer.price })
            }
            _ => Ok(()),
        }
    }

    /// Records what one order gets. `with` is the order on the other side, if there is one.
    pub(super) fn fill_one(
        &mut self,
        id: OrderId,
        qty: Qty,
        price: Price,
        with: Option<OrderId>,
        how: How,
    ) {
        let order = &self.orders[&id];
        // An order that only waits was promised that it never pays.
        let waited = how == How::Waited || order.request.wait_only;
        let account = order.request.account;
        let symbol = order.request.symbol.clone();
        let instrument = &self.instruments[&symbol];
        let fee = match waited {
            true => Money::ZERO,
            false => order.next_fee(instrument, instrument.value(price, qty as i64), qty),
        };
        let accrued = instrument.accrued(self.date).times(qty as i64);
        let auction = how == How::Auction;
        self.record(Event::OrderFilled {
            order: id,
            qty,
            price,
            fee,
            accrued,
            with,
            waited,
            auction,
        });
        self.protect(id, qty);
        self.cancel_idle_exits(account, &symbol);
    }

    /// What is left of an order. An exit never does more than close the position.
    fn can_fill(&self, order: &Order) -> Qty {
        let OrderRequest { account, symbol, side, .. } = &order.request;
        match order.is_exit() {
            true => order.remaining().min(self.closable(*account, symbol, *side)),
            false => order.remaining(),
        }
    }

    /// How much an order on this side could close. Bonds that back a repo cannot be sold.
    pub(super) fn closable(&self, account: AccountId, symbol: &str, side: Side) -> Qty {
        let open = -self.accounts[&account].position_qty(symbol) * side.sign();
        let pledged = if side == Side::Sell { self.pledged(account, symbol) } else { 0 };
        (open - pledged as i64).max(0) as Qty
    }

    /// Moves a trailing stop along when the market has improved.
    fn trail(&mut self, id: OrderId, price: Price) {
        let order = &self.orders[&id];
        let Pricing::Exit(Exit { stop, trail: Some(trail), .. }) = order.pricing else {
            return;
        };
        let away = -trail.micros() * order.request.side.opposite().sign();
        let moved = Price::from_micros(price.micros() + away);
        let is_better = stop.is_none_or(|stop| match order.request.side {
            Side::Sell => moved > stop,
            Side::Buy => moved < stop,
        });
        if is_better && moved.micros() > 0 {
            self.record(Event::StopMoved { order: id, stop: moved });
        }
    }

    /// Places the exit that was asked for along with an order, or makes it larger if the order
    /// has filled some more.
    fn protect(&mut self, id: OrderId, filled: Qty) {
        let order = &self.orders[&id];
        let OrderRequest { account, side, exit: Some(exit), .. } = order.request else {
            return;
        };
        let side = side.opposite();
        if self.closable(account, &order.request.symbol, side) == 0 {
            return;
        }
        let open = self.open_by_account.get(&account).into_iter().flatten();
        let placed = open.map(|id| &self.orders[id]).find(|o| o.request.parent == Some(id));
        if let Some(Order { id, qty, pricing, .. }) = placed {
            let (order, qty, pricing) = (*id, qty + filled, *pricing);
            self.record(Event::OrderAmended { order, qty, pricing, client_order_id: None });
            return;
        }
        let request = OrderRequest {
            // Clients cannot use spaces, so this never clashes with one of their orders.
            client_order_id: format!("exit for order {id} at {}", order.filled),
            symbol: order.request.symbol.clone(),
            account,
            side,
            pricing: Pricing::Exit(exit),
            qty: filled,
            time_in_force: TimeInForce::Gtc,
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: Some(id),
        };
        // It needs no risk check, because it can only close what was just opened. It trades from
        // the next quote on.
        self.accept(self.next_order_id(), request);
    }

    pub(super) fn accept(&mut self, order: OrderId, request: OrderRequest) {
        let price = self.quotes[&request.symbol].price_for(request.side);
        self.record(Event::OrderAccepted { order, request, price: Some(price) });
        self.trail(order, price);
    }

    /// Cancels exits whose position is gone.
    fn cancel_idle_exits(&mut self, account: AccountId, symbol: &str) {
        let held = self.accounts[&account].position_qty(symbol);
        for id in self.open_orders(account) {
            let order = &self.orders[&id];
            let closes = held.signum() == -order.request.side.sign();
            if order.is_exit() && order.request.symbol == symbol && !closes {
                let reason = "there is no position left to close".into();
                self.record(Event::OrderCanceled { order: id, reason, client_order_id: None });
            }
        }
    }

    pub(super) fn next_order_id(&self) -> OrderId {
        self.orders.len() as OrderId + 1
    }

    pub(super) fn cancel_all(&mut self, account: AccountId, reason: &str) {
        self.end_pairs(account, reason);
        for order in self.open_orders(account) {
            self.record(Event::OrderCanceled {
                order,
                reason: reason.into(),
                client_order_id: None,
            });
        }
    }

    // ---- Money tied up ----

    pub(super) fn terms(&self, symbol: &str) -> Option<Terms<'_>> {
        let instrument = self.instruments.get(symbol)?;
        Some(Terms {
            instrument,
            quote: self.quotes.get(symbol)?,
            underlying: instrument.underlying().and_then(|u| self.quotes.get(u)).map(Quote::mid),
            date: self.date,
        })
    }

    /// The money that is still free if every open order fills in the worst way. `except` leaves an
    /// order out, and `extra` adds one.
    pub(super) fn funds(
        &self,
        account: &Account,
        except: Option<OrderId>,
        extra: Option<(&str, Pending)>,
    ) -> Money {
        let mut pending: BTreeMap<&str, Vec<Pending>> = BTreeMap::new();
        for id in self.open_by_account.get(&account.id).into_iter().flatten() {
            let order = &self.orders[id];
            let symbol = order.request.symbol.as_str();
            if let Some(terms) = self.terms(symbol).filter(|_| Some(*id) != except) {
                let mut part =
                    order.pending(terms.instrument, terms.quote, order.qty, order.pricing);
                part.qty = self.can_fill(order);
                pending.entry(symbol).or_default().push(part);
            }
        }
        if let Some((symbol, part)) = extra {
            pending.entry(symbol).or_default().push(part);
        }
        for (symbol, position) in &account.positions {
            if position.qty != 0 {
                pending.entry(symbol).or_default();
            }
        }
        let none = Position::default();
        let effects = pending.iter().filter_map(|(&symbol, orders)| {
            let position = account.positions.get(symbol).unwrap_or(&none);
            Some(self.terms(symbol)?.worst_effect(position, orders))
        });
        account.cash + effects.sum() + self.hedge_relief(account, except, extra).funds
    }

    pub(super) fn open_qty(
        &self,
        account: AccountId,
        symbol: &str,
        side: Side,
        except: Option<OrderId>,
    ) -> Qty {
        let open = self.open_by_account.get(&account).into_iter().flatten();
        open.filter(|&&id| Some(id) != except)
            .map(|id| &self.orders[id])
            .filter(|order| order.request.symbol == symbol && order.request.side == side)
            .map(|order| self.can_fill(order))
            .sum()
    }

    // ---- Queries ----

    pub fn date(&self) -> Date {
        self.date
    }

    /// The trading day on which an event happened.
    pub fn date_of(&self, seq: u64) -> Date {
        let started = self.days.partition_point(|(first, _)| *first <= seq);
        started.checked_sub(1).map_or(self.date, |last| self.days[last].1)
    }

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

    /// What happened to an account besides its orders, oldest first.
    pub fn activity(&self, account: AccountId) -> &[Recorded] {
        self.activity.get(&account).map_or(&[], Vec::as_slice)
    }

    /// What an account held on the evening of one of its statements, by position in the list.
    pub fn held_on_evening(&self, account: AccountId, statement: usize) -> &[(String, i64)] {
        let evenings = self.evenings.get(&account).and_then(|list| list.get(statement));
        evenings.map_or(&[], Vec::as_slice)
    }

    /// The market at the end of a day, and the number of the event that says so.
    pub fn market_close(&self, date: Date) -> Option<(u64, &MarketClose)> {
        self.market_closes.get(&date).map(|(event, close)| (*event, close))
    }

    /// The market at the end of every day, oldest first.
    pub fn market_closes(&self) -> impl Iterator<Item = &MarketClose> {
        self.market_closes.values().map(|(_, close)| close)
    }

    /// One statement for each day that has ended, oldest first.
    pub fn statements(&self, account: AccountId) -> &[Statement] {
        self.statements.get(&account).map_or(&[], Vec::as_slice)
    }

    /// An account's orders, newest first.
    pub fn orders(&self, account: AccountId) -> impl ExactSizeIterator<Item = &Order> {
        let ids = self.by_account.get(&account).map_or(&[][..], Vec::as_slice);
        ids.iter().rev().map(|id| &self.orders[id])
    }

    /// Any instrument there has ever been, so that old positions can still be explained.
    pub fn instrument(&self, symbol: &str) -> Option<&Instrument> {
        self.instruments.get(symbol)
    }

    /// The instruments that trade now, with their quotes.
    pub fn market(&self) -> impl Iterator<Item = (&Instrument, &Quote)> {
        self.quotes.iter().map(|(symbol, quote)| (&self.instruments[symbol], quote))
    }

    pub fn quote(&self, symbol: &str) -> Option<&Quote> {
        self.quotes.get(symbol)
    }

    pub fn quotes(&self) -> impl Iterator<Item = &Quote> {
        self.quotes.values()
    }

    pub fn rates(&self) -> &Rates {
        &self.rates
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

    pub(super) fn open_orders(&self, account: AccountId) -> Vec<OrderId> {
        self.open_by_account.get(&account).into_iter().flatten().copied().collect()
    }

    // ---- Events ----

    pub(super) fn record(&mut self, event: Event) {
        let recorded = Recorded { seq: self.seq + 1, at: self.now, event };
        self.apply(&recorded);
        self.unsaved.push(recorded);
    }

    fn apply(&mut self, recorded: &Recorded) {
        self.seq = recorded.seq;
        match &recorded.event {
            Event::AuctionHeld { symbol, price, .. } => {
                self.closes.insert(symbol.clone(), (self.date, *price));
            }
            Event::StockSplit { symbol, into } => {
                let split = (recorded.seq, self.date, *into);
                self.splits.entry(symbol.clone()).or_default().push(split);
                if let Some((_, close)) = self.closes.get_mut(symbol) {
                    *close = split::exact(*close, *into);
                }
                for hedge in self.hedges.values_mut().filter(|hedge| hedge.symbol == *symbol) {
                    hedge.band *= Qty::from(*into);
                }
            }
            Event::OrderSplit { order: id, into, symbol, pricing, exit } => {
                let order = self.orders.get_mut(id).expect(UNKNOWN);
                self.books.remove(order);
                let old = order.request.symbol.clone();
                order.split(&self.instruments[&old], *into, symbol, *pricing, *exit);
                if let Some(open) = self.open_by_symbol.get_mut(&old) {
                    open.remove(id);
                }
                self.open_by_symbol.entry(symbol.clone()).or_default().insert(*id);
            }
            Event::PositionSplit { account, symbol, into, to } => {
                let positions = &mut self.account_mut(*account).positions;
                let old = positions.remove(symbol).unwrap_or_default();
                // An option can get the symbol of one that this account traded before.
                let new = positions.entry(to.clone()).or_default();
                new.qty += old.qty * i64::from(*into);
                new.cost += old.cost;
                new.realized += old.realized;
            }
            Event::DayStarted { date } => {
                let is_over = |stop: &Stop| stop.period.start(*date) > self.date;
                for account in self.accounts.values_mut() {
                    account.stopped.take_if(|stop| is_over(stop));
                }
                self.date = *date;
                self.days.push((recorded.seq, *date));
            }
            Event::DayClosed { account, statement } => {
                self.statements.entry(*account).or_default().push(*statement);
                let positions = self.accounts.get(account).expect(UNKNOWN).positions.iter();
                let held = positions
                    .filter(|(_, position)| position.qty != 0)
                    .map(|(symbol, position)| (symbol.clone(), position.qty));
                self.evenings.entry(*account).or_default().push(held.collect());
            }
            Event::MarketClosed { close } => {
                self.market_closes.insert(close.date, (recorded.seq, close.clone()));
            }
            Event::InstrumentListed { instrument } => {
                // After a split, an option can get a symbol that another one had before.
                self.delisted.remove(&instrument.symbol);
                self.instruments.insert(instrument.symbol.clone(), instrument.clone());
            }
            Event::InstrumentDelisted { symbol } => {
                self.delisted.insert(symbol.clone());
                self.quotes.remove(symbol);
            }
            Event::AccountOpened { account, name, deposit, limits } => {
                self.accounts.insert(
                    *account,
                    Account {
                        id: *account,
                        name: name.clone(),
                        deposited: *deposit,
                        cash: *deposit,
                        fees: Money::ZERO,
                        interest: Money::ZERO,
                        dividends: Money::ZERO,
                        limits: limits.clone(),
                        halted: None,
                        stopped: None,
                        positions: BTreeMap::new(),
                    },
                );
            }
            Event::TradingHalted { account, reason } => {
                self.account_mut(*account).halted = Some(reason.clone());
            }
            Event::TradingResumed { account } => self.account_mut(*account).halted = None,
            Event::RulesSet { account, banned, max_share_pct } => {
                let limits = &mut self.account_mut(*account).limits;
                limits.banned = banned.clone();
                limits.max_share_pct = *max_share_pct;
            }
            Event::LossLimitSet { account, limit, period } => {
                let limits = &mut self.account_mut(*account).limits;
                match period {
                    Period::Day => limits.max_daily_loss = *limit,
                    Period::Week => limits.max_weekly_loss = *limit,
                }
            }
            Event::LossLimitReached { account, loss, limit, period } => {
                let length = if period.is_day() { "day" } else { "week" };
                let reason = format!("it lost {loss}, and the limit for a {length} is {limit}");
                self.account_mut(*account).stopped = Some(Stop { period: *period, reason });
            }
            Event::OrderAccepted { order, request, price } => {
                let mut new = Order::new(*order, request.clone());
                (new.placed_at, new.arrival) = (recorded.at, *price);
                self.add_order(new, recorded.seq);
                if let Some(block) = request.block {
                    self.blocks.entry(block).or_default().push(*order);
                }
                let open = self.open_by_account.entry(request.account).or_default();
                open.insert(*order);
                let open = self.open_by_symbol.entry(request.symbol.clone()).or_default();
                open.insert(*order);
            }
            Event::OrderRejected { order, request, reason } => {
                self.add_order(Order::new(*order, request.clone()), recorded.seq);
                self.close(*order, Status::Rejected, reason);
            }
            Event::OrderAmended { order, qty, pricing, client_order_id } => {
                self.add_client_id(*order, client_order_id.as_ref());
                let order = self.order_mut(*order);
                // Asking for less keeps the place in the queue; a new price or a larger quantity
                // does not.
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
            Event::StopMoved { order, stop } => {
                let order = self.order_mut(*order);
                if let Pricing::Exit(exit) = &mut order.pricing {
                    exit.stop = Some(*stop);
                }
                order.stop = Some(*stop);
            }
            Event::OrderFilled { order: id, qty, price, fee, accrued, waited, .. } => {
                let symbol = self.order_mut(*id).request.symbol.clone();
                let value = self.instruments[&symbol].value(*price, *qty as i64);
                let order = self.order_mut(*id);
                order.filled += qty;
                order.filled_value += value;
                if *waited {
                    order.free += qty;
                    order.free_value += value;
                    order.shown = order.shown.saturating_sub(*qty);
                    if let (0, Some(show)) = (order.shown, order.request.show_qty) {
                        order.shown = show;
                        order.priority = recorded.seq;
                    }
                }
                order.fees += *fee;
                order.status = Status::PartiallyFilled;
                let done = order.remaining() == 0;
                let (account, side) = (order.request.account, order.request.side);
                self.settle(account, &symbol, side, *qty, *price);
                let account = self.account_mut(account);
                let interest = -accrued.times(side.sign());
                account.interest += interest;
                account.fees += *fee;
                account.cash += interest - *fee;
                if done {
                    self.close(*id, Status::Filled, "");
                }
            }
            Event::OrderCanceled { order, reason, client_order_id } => {
                self.add_client_id(*order, client_order_id.as_ref());
                self.close(*order, Status::Canceled, reason);
            }
            Event::OrderExpired { order, reason } => self.close(*order, Status::Expired, reason),
            Event::MarginCalled { .. } => {}
            Event::PositionSettled { account, symbol, price } => {
                let instrument = self.instruments[symbol].clone();
                let account = self.account_mut(*account);
                let position = account.positions.entry(symbol.clone()).or_default();
                let value = instrument.value(*price, position.qty);
                let profit = value - position.cost;
                position.cost = value;
                position.realized += profit;
                account.cash += profit;
            }
            Event::OptionUsed { account, symbol, qty, price, sold } => {
                let side = if *sold { Side::Buy } else { Side::Sell };
                self.settle(*account, symbol, side, *qty, *price);
            }
            Event::PositionExpired { account, symbol, price } => {
                let qty = self.account_mut(*account).position_qty(symbol);
                let side = if qty > 0 { Side::Sell } else { Side::Buy };
                self.settle(*account, symbol, side, qty.unsigned_abs(), *price);
            }
            Event::InterestPaid { account, amount }
            | Event::SwapInterestPaid { account, amount, .. }
            | Event::CouponPaid { account, amount, .. } => {
                let account = self.account_mut(*account);
                account.cash += *amount;
                account.interest += *amount;
            }
            Event::DividendPaid { account, amount, .. } => {
                let account = self.account_mut(*account);
                account.cash += *amount;
                account.dividends += *amount;
            }
            Event::AlertSet { alert, account, symbol, price, rises } => {
                let (id, symbol) = (*alert, symbol.clone());
                let (account, price, rises) = (*account, *price, *rises);
                let alert = Alert { id, account, symbol, price, rises, reached_at: None };
                self.alerts.insert(id, alert);
                self.alert_count = id;
                self.watch(id, true);
            }
            Event::AlertReached { alert: id, .. } => {
                self.watch(*id, false);
                self.alerts.get_mut(id).expect(UNKNOWN).reached_at = Some(recorded.at);
            }
            Event::AlertRemoved { alert: id, .. } => {
                self.watch(*id, false);
                self.alerts.remove(id);
            }
            Event::AlertSplit { alert: id, symbol, price, .. } => {
                self.watch(*id, false);
                let alert = self.alerts.get_mut(id).expect(UNKNOWN);
                (alert.symbol, alert.price) = (symbol.clone(), *price);
                self.watch(*id, true);
            }
            Event::PairPlaced { pair: id, request } => {
                self.pairs.insert(*id, Pair::new(*id, request.clone(), recorded.at));
                self.waiting_pairs.insert(*id);
            }
            Event::PairTraded { pair: id, ratio, orders, .. } => {
                let pair = self.finish_pair(*id, PairStatus::Traded, recorded.at);
                (pair.ratio, pair.orders) = (Some(*ratio), orders.clone());
                pair.traded_in = Some(recorded.seq);
            }
            Event::PairEnded { pair: id, reason, .. } => {
                let pair = self.finish_pair(*id, PairStatus::Ended, recorded.at);
                pair.reason = Some(reason.clone());
            }
            Event::PairSplit { pair: id, first_qty, second_qty, limit, .. } => {
                let request = &mut self.pairs.get_mut(id).expect(UNKNOWN).request;
                (request.first_qty, request.second_qty) = (*first_qty, *second_qty);
                request.limit = *limit;
            }
            Event::HedgeSet { account, symbol, band } => {
                let key = (*account, symbol.clone());
                match *band {
                    Some(band) => {
                        let (account, symbol) = key.clone();
                        self.hedges.insert(key, Hedge { account, symbol, band, stopped: None });
                    }
                    None => {
                        self.hedges.remove(&key);
                    }
                }
            }
            Event::HedgeStopped { account, symbol, reason } => {
                let hedge = self.hedges.get_mut(&(*account, symbol.clone())).expect(UNKNOWN);
                hedge.stopped = Some(reason.clone());
            }
            Event::RepoOpened { repo } => {
                self.repo_count += 1;
                self.account_mut(repo.account).cash -= repo.value(repo.start);
                self.repos.insert(repo.id, repo.clone());
            }
            Event::RepoClosed { account, repo, cash, interest } => {
                self.repos.remove(repo);
                let account = self.account_mut(*account);
                account.cash += *cash;
                account.interest += *interest;
            }
        }
        if let Some(order) = recorded.event.order() {
            self.books.update(&self.orders[&order]);
            self.history.entry(order).or_default().push(recorded.clone());
            let account = self.orders[&order].request.account;
            self.order_events.entry(account).or_default().push((recorded.seq, order));
        }
        if let Some(account) = recorded.event.account() {
            self.activity.entry(account).or_default().push(recorded.clone());
        }
    }

    fn settle(&mut self, account: AccountId, symbol: &str, side: Side, qty: Qty, price: Price) {
        let instrument = &self.instruments[symbol];
        let account = self.accounts.get_mut(&account).expect(UNKNOWN);
        let position = account.positions.entry(symbol.to_owned()).or_default();
        account.cash += position.trade(instrument, side, qty, price);
    }

    fn add_client_id(&mut self, order: OrderId, client_id: Option<&String>) {
        if let Some(client_id) = client_id {
            let account = self.orders[&order].request.account;
            self.by_client_id.insert((account, client_id.clone()), order);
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
        self.accounts.get_mut(&id).expect(UNKNOWN)
    }

    fn order_mut(&mut self, id: OrderId) -> &mut Order {
        self.orders.get_mut(&id).expect(UNKNOWN)
    }
}

const UNKNOWN: &str = "the journal refers to something it never created";

fn validate_pricing(instrument: &Instrument, side: Side, pricing: Pricing) -> Result<(), Error> {
    let trail = match pricing {
        Pricing::Exit(exit) => exit.trail,
        _ => None,
    };
    for price in [pricing.limit(), pricing.stop(), trail].into_iter().flatten() {
        if price.micros() <= 0 || price > Price::MAX {
            return invalid(format!("prices must be above zero and at most {}", Price::MAX));
        }
        if !price.is_on_tick(instrument.tick) {
            return invalid(format!("prices move in steps of {}", instrument.tick));
        }
    }
    match (side, pricing) {
        (_, Pricing::Exit(Exit { target: None, stop: None, trail: None })) => {
            invalid("an exit needs a target, a stop or a trailing distance")
        }
        (_, Pricing::Exit(Exit { target: Some(target), stop: Some(stop), .. }))
            if (target.micros() - stop.micros()) * side.sign() >= 0 =>
        {
            invalid("the target has to be on the profitable side of the stop")
        }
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

/// Checks an exit against the price that the position will be opened at.
fn validate_entry(side: Side, entry: Price, exit: Exit) -> Result<(), Error> {
    let gain = |price: Price| (price.micros() - entry.micros()) * side.sign();
    if exit.target.is_some_and(|target| gain(target) <= 0) {
        return invalid(format!("the target has to be better than the entry price of {entry}"));
    }
    if exit.stop.is_some_and(|stop| gain(stop) >= 0) {
        return invalid(format!("the stop has to be worse than the entry price of {entry}"));
    }
    Ok(())
}

fn validate_loss_limit(limit: Option<Money>) -> Result<(), Error> {
    match limit {
        Some(limit) if limit <= Money::ZERO || limit > MAX_DEPOSIT => {
            invalid(format!("a loss limit must be above 0.00 and at most {MAX_DEPOSIT}"))
        }
        _ => Ok(()),
    }
}

fn validate_share(pct: Option<u32>) -> Result<(), Error> {
    match pct {
        Some(pct) if !(1..=100).contains(&pct) => {
            invalid("the most in one product must be 1 to 100 percent")
        }
        _ => Ok(()),
    }
}

pub(super) fn validate_client_id(id: &str) -> Result<(), Error> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_graphic()) {
        return invalid("client_order_id must be 1 to 64 letters, digits or symbols");
    }
    Ok(())
}

/// The product of an instrument decides whether it can back a repo.
pub(super) fn is_bond(instrument: &Instrument) -> bool {
    matches!(instrument.product, Product::Bond { .. })
}

pub(super) fn is_swap(instrument: &Instrument) -> bool {
    matches!(instrument.product, Product::Swap { .. })
}

pub(super) fn invalid<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error::Invalid(message.into()))
}

pub(super) fn conflict<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error::Conflict(message.into()))
}
