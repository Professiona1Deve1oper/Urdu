//! Translates between FIX messages and orders.

use std::{collections::BTreeSet, str::FromStr};

use super::message::Message;
use crate::domain::{
    AccountId, Amendment, Book, Engine, Error, Event, Money, Order, OrderId, OrderRequest, Price,
    Pricing, Qty, Side, Status, TimeInForce,
};

/// A field that makes a message impossible to understand.
#[derive(Debug, PartialEq)]
pub struct BadField {
    pub tag: u32,
    /// 1: missing, 5: not a value we know, 6: not even the right format.
    pub reason: u32,
    pub text: String,
}

fn bad<T>(tag: u32, reason: u32, text: impl Into<String>) -> Result<T, BadField> {
    Err(BadField { tag, reason, text: text.into() })
}

pub fn required(message: &Message, tag: u32) -> Result<&str, BadField> {
    message.get(tag).map_or_else(|| bad(tag, 1, format!("field {tag} is missing")), Ok)
}

fn optional<T: FromStr>(message: &Message, tag: u32) -> Result<Option<T>, BadField> {
    let Some(text) = message.get(tag) else {
        return Ok(None);
    };
    match text.parse() {
        Ok(value) => Ok(Some(value)),
        Err(_) => bad(tag, 6, format!("field {tag} cannot be \"{text}\"")),
    }
}

fn unknown<T>(tag: u32, value: &str) -> Result<T, BadField> {
    bad(tag, 5, format!("{value} is not supported in field {tag}"))
}

/// FIX quantities may have decimals, as in `10.0`.
fn quantity(message: &Message) -> Result<Qty, BadField> {
    let text = required(message, 38)?;
    let whole = match text.split_once('.') {
        Some((whole, zeros)) if zeros.bytes().all(|digit| digit == b'0') => whole,
        _ => text,
    };
    whole.parse().or_else(|_| bad(38, 6, format!("{text} is not a whole quantity")))
}

fn side(message: &Message) -> Result<Side, BadField> {
    match required(message, 54)? {
        "1" => Ok(Side::Buy),
        // 5 is selling short. Whether that is allowed is up to the account.
        "2" | "5" => Ok(Side::Sell),
        other => unknown(54, other),
    }
}

fn new_order(message: &Message, account: AccountId) -> Result<OrderRequest, BadField> {
    let price = |tag| match optional::<Price>(message, tag)? {
        Some(price) => Ok(price),
        None => bad(tag, 1, format!("this order type needs a price in field {tag}")),
    };
    let pricing = match required(message, 40)? {
        "1" => Pricing::Market,
        "2" => Pricing::Limit(price(44)?),
        "3" => Pricing::Stop { stop: price(99)?, limit: None },
        "4" => Pricing::Stop { stop: price(99)?, limit: Some(price(44)?) },
        other => return unknown(40, other),
    };
    let time_in_force = match message.get(59).unwrap_or("0") {
        // Day is what FIX assumes if nothing is said, and a market order never waits here.
        "0" if pricing == Pricing::Market => TimeInForce::Ioc,
        "0" => TimeInForce::Day,
        "1" => TimeInForce::Gtc,
        "3" => TimeInForce::Ioc,
        "4" => TimeInForce::Fok,
        "7" => TimeInForce::Close,
        other => return unknown(59, other),
    };
    Ok(OrderRequest {
        account,
        client_order_id: required(message, 11)?.to_owned(),
        symbol: required(message, 55)?.to_owned(),
        side: side(message)?,
        pricing,
        qty: quantity(message)?,
        time_in_force,
        exit: None,
        spread_seconds: None,
        show_qty: optional(message, 111)?,
        // 6 stands for "participate, don't initiate".
        wait_only: message.get(18).is_some_and(|wishes| wishes.split(' ').any(|wish| wish == "6")),
        block: None,
        parent: None,
    })
}

/// Carries out a request. The answers are only what the reports of new events do not say already.
pub fn handle(
    engine: &mut Engine,
    account: AccountId,
    message: &Message,
) -> Result<Vec<Message>, BadField> {
    match message.kind.as_str() {
        "D" => {
            let request = new_order(message, account)?;
            Ok(match engine.place(request) {
                Ok((_, true)) => vec![],
                // Asked before, perhaps because the answer got lost.
                Ok((id, false)) => vec![status(engine, id, message)],
                Err(error) => vec![refused(engine, message, &error)],
            })
        }
        "F" | "G" => change(engine, account, message),
        "H" => Ok(vec![match engine.order_by_client_id(account, required(message, 11)?) {
            Some(id) => status(engine, id, message),
            None => refused(engine, message, &Error::NotFound("order")),
        }]),
        _ => Ok(vec![]),
    }
}

/// Cancels an order, or changes its quantity or prices.
fn change(
    engine: &mut Engine,
    account: AccountId,
    message: &Message,
) -> Result<Vec<Message>, BadField> {
    let (name, original) = (required(message, 11)?, required(message, 41)?);
    let is_cancel = message.kind == "F";
    let amendment = match is_cancel {
        true => Amendment::default(),
        false => Amendment {
            qty: Some(quantity(message)?),
            limit: optional(message, 44)?,
            stop: optional(message, 99)?,
            client_order_id: Some(name.to_owned()),
        },
    };
    let (symbol, side) = (required(message, 55)?, side(message)?);

    let found = engine.order_by_client_id(account, original);
    if let Some(id) = found
        && engine.order_by_client_id(account, name) == Some(id)
        && engine.order(id).is_ok_and(|order| order.request.client_order_id != name)
    {
        return Ok(vec![status(engine, id, message)]);
    }
    let result = found.ok_or(Error::NotFound("order")).and_then(|id| {
        let request = &engine.order(id)?.request;
        if request.symbol != symbol || request.side != side {
            return Err(Error::Invalid("the symbol and side of an order cannot change".into()));
        }
        match is_cancel {
            true => engine.cancel_as(id, Some(name.to_owned())),
            false => engine.amend(id, amendment),
        }
    });
    let Err(error) = result else {
        return Ok(vec![]);
    };
    let order = found.and_then(|id| engine.order(id).ok());
    let reason = match (&error, order) {
        (Error::NotFound(_), _) | (_, None) => 1,
        (_, Some(order)) if !order.status.is_open() => 0,
        _ if engine.order_by_client_id(account, name).is_some() => 6,
        _ => 99,
    };
    Ok(vec![
        Message::new("9")
            .with(37, order.map_or("NONE".to_owned(), |order| order.id.to_string()))
            .with(11, name)
            .with(41, original)
            .with(39, order.map_or('8', |order| status_code(order.status)))
            .with(434, if is_cancel { 1 } else { 2 })
            .with(102, reason)
            .with(58, error),
    ])
}

/// An order that never came to exist, for example because the symbol is unknown.
fn refused(engine: &Engine, message: &Message, error: &Error) -> Message {
    let reason = match error {
        Error::NotFound("symbol") => 1,
        Error::NotFound(_) => 5,
        Error::Conflict(_) => 6,
        _ => 99,
    };
    Message::new("8")
        .with(37, "NONE")
        .with_some(11, message.get(11))
        .with(17, reply_id(engine, message))
        .with(150, if message.kind == "H" { 'I' } else { '8' })
        .with(39, '8')
        .with(103, reason)
        .with(55, message.get(55).unwrap_or("NONE"))
        .with(54, message.get(54).unwrap_or("1"))
        .with_some(38, message.get(38))
        .with(151, 0)
        .with(14, 0)
        .with(6, 0)
        .with(58, error)
        .with_some(790, message.get(790))
}

/// How an order stands now.
fn status(engine: &Engine, id: OrderId, message: &Message) -> Message {
    let mut story = Story::new(engine, id);
    for recorded in engine.order_history(id) {
        story.follow(&recorded.event);
    }
    story.report('I', &reply_id(engine, message), engine.time()).with_some(790, message.get(790))
}

/// Reports about events use the number of the event. These have none.
fn reply_id(engine: &Engine, message: &Message) -> String {
    format!("{}-{}", engine.time(), message.get(34).unwrap_or("0"))
}

// ---- Reports ----

/// A report for each event about the account's orders after event `after`, and the event that they
/// go up to. At most `limit` at a time.
pub fn reports(
    engine: &Engine,
    account: AccountId,
    after: u64,
    limit: usize,
) -> (Vec<Message>, u64) {
    let events = engine.order_events(account, after);
    let is_all = events.len() <= limit;
    let events = &events[..events.len().min(limit)];
    let up_to = match events.last() {
        Some((last, _)) if !is_all => *last,
        _ => engine.last_event(),
    };
    let orders: BTreeSet<OrderId> = events.iter().map(|(_, order)| *order).collect();
    let mut reports = Vec::with_capacity(events.len());
    for id in orders {
        let mut story = Story::new(engine, id);
        for recorded in engine.order_history(id).iter().take_while(|event| event.seq <= up_to) {
            let kind = story.follow(&recorded.event);
            if recorded.seq > after {
                let report = story.report(kind, &recorded.seq.to_string(), recorded.at);
                reports.push((recorded.seq, story.details(&recorded.event, report)));
            }
        }
    }
    reports.sort_by_key(|(number, _)| *number);
    (reports.into_iter().map(|(_, report)| report).collect(), up_to)
}

/// An order as it was after each of its events, because a report describes that moment.
struct Story<'a> {
    order: &'a Order,
    engine: &'a Engine,
    /// The client's reference for the order, or for its latest change.
    name: &'a str,
    /// The reference before that, if the latest event gave a new one.
    replaced: Option<&'a str>,
    /// An option gets another one when its stock is split.
    symbol: &'a str,
    qty: Qty,
    show_qty: Option<Qty>,
    pricing: Pricing,
    /// Kept after the stop was reached.
    stop: Option<Price>,
    status: Status,
    filled: Qty,
    /// The sum of price times quantity, in millionths.
    paid: i128,
}

impl<'a> Story<'a> {
    fn new(engine: &'a Engine, id: OrderId) -> Story<'a> {
        let order = engine.order(id).expect("events are only about orders that exist");
        Story {
            order,
            engine,
            name: &order.request.client_order_id,
            replaced: None,
            symbol: &order.request.symbol,
            qty: order.request.qty,
            show_qty: order.request.show_qty,
            pricing: order.request.pricing,
            stop: order.request.pricing.stop(),
            status: Status::New,
            filled: 0,
            paid: 0,
        }
    }

    /// Takes in the next event, and returns the FIX code for what happened.
    fn follow(&mut self, event: &'a Event) -> char {
        self.replaced = None;
        match event {
            Event::OrderAccepted { request, .. } => {
                self.start(request);
                '0'
            }
            Event::OrderRejected { request, .. } => {
                self.start(request);
                self.status = Status::Rejected;
                '8'
            }
            Event::OrderSplit { into, symbol, pricing, .. } => {
                let times = Qty::from(*into);
                self.symbol = symbol;
                (self.qty, self.filled) = (self.qty * times, self.filled * times);
                self.show_qty = self.show_qty.map(|show| show * times);
                let old = self.stop.map(|stop| Price::from_micros(stop.micros() / times as i64));
                (self.pricing, self.stop) = (*pricing, pricing.stop().or(old));
                'D'
            }
            Event::OrderAmended { qty, pricing, client_order_id, .. } => {
                (self.qty, self.pricing) = (*qty, *pricing);
                self.stop = pricing.stop().or(self.stop);
                self.rename(client_order_id);
                '5'
            }
            Event::OrderTriggered { .. } => 'L',
            Event::StopMoved { stop, .. } => {
                self.stop = Some(*stop);
                'D'
            }
            Event::OrderFilled { qty, price, .. } => {
                self.filled += qty;
                self.paid += i128::from(price.micros()) * i128::from(*qty);
                let is_done = self.filled >= self.qty;
                self.status = if is_done { Status::Filled } else { Status::PartiallyFilled };
                'F'
            }
            Event::OrderCanceled { client_order_id, .. } => {
                self.status = Status::Canceled;
                self.rename(client_order_id);
                '4'
            }
            Event::OrderExpired { .. } => {
                self.status = Status::Expired;
                'C'
            }
            _ => '0',
        }
    }

    /// Starts with what the client asked for, which can be different from the order as it is now.
    fn start(&mut self, request: &'a OrderRequest) {
        self.symbol = &request.symbol;
        (self.qty, self.show_qty) = (request.qty, request.show_qty);
        (self.pricing, self.stop) = (request.pricing, request.pricing.stop());
    }

    fn rename(&mut self, name: &'a Option<String>) {
        if let Some(name) = name {
            self.replaced = Some(self.name);
            self.name = name;
        }
    }

    fn report(&self, kind: char, report_id: &str, at: u64) -> Message {
        let request = &self.order.request;
        let average = match self.filled {
            0 => 0,
            filled => (self.paid + i128::from(filled) / 2) / i128::from(filled),
        };
        let left = if self.status.is_open() { self.qty - self.filled } else { 0 };
        let (limit, stop) = (self.pricing.limit(), self.stop);
        let order_type = match (request.pricing, limit) {
            (Pricing::Market, _) => 1,
            (Pricing::Limit(_), _) => 2,
            (Pricing::Stop { .. }, None) => 3,
            (Pricing::Stop { .. }, Some(_)) => 4,
            // FIX 4.4 has no single type for a target with a stop.
            (Pricing::Exit(_), _) => {
                if stop.is_some() {
                    3
                } else {
                    2
                }
            }
        };
        Message::new("8")
            .with(37, self.order.id)
            .with(11, self.name)
            .with_some(41, self.replaced)
            .with(17, report_id)
            .with(150, kind)
            .with(39, status_code(self.status))
            .with(1, request.account)
            .with(55, self.symbol)
            .with_some(107, self.engine.instrument(self.symbol).map(|instrument| &instrument.name))
            .with(54, if request.side == Side::Buy { 1 } else { 2 })
            .with(38, self.qty)
            .with(40, order_type)
            .with_some(44, limit)
            .with_some(99, stop)
            .with_some(111, self.show_qty)
            .with_some(18, request.wait_only.then_some(6))
            .with(
                59,
                match request.time_in_force {
                    TimeInForce::Day => 0,
                    TimeInForce::Gtc => 1,
                    TimeInForce::Ioc => 3,
                    TimeInForce::Fok => 4,
                    TimeInForce::Close => 7,
                },
            )
            .with(151, left)
            .with(14, self.filled)
            .with(6, Price::from_micros(average as i64))
            .with(60, super::session::timestamp(at))
    }

    /// Adds what is particular to one event.
    fn details(&self, event: &Event, report: Message) -> Message {
        match event {
            Event::OrderFilled { qty, price, fee, accrued, waited, auction, .. } => report
                .with(32, qty)
                .with(31, price)
                .with(12, fee)
                .with(13, 3)
                .with_some(159, (*accrued != Money::ZERO).then_some(accrued))
                // Whether it added to what was on offer, or took from it.
                .with_some(851, (!auction).then_some(if *waited { 1 } else { 2 })),
            Event::OrderCanceled { reason, .. } => report.with(58, reason),
            Event::OrderRejected { reason, .. } => report.with(103, 99).with(58, reason),
            Event::OrderExpired { reason, .. } => report.with(58, reason),
            Event::OrderSplit { into, .. } => {
                report.with(378, 0).with(58, format!("each share became {into}"))
            }
            Event::StopMoved { .. } => report.with(378, 3).with(58, "the stop followed the price"),
            _ => report,
        }
    }
}

fn status_code(status: Status) -> char {
    match status {
        Status::New => '0',
        Status::PartiallyFilled => '1',
        Status::Filled => '2',
        Status::Canceled => '4',
        Status::Expired => 'C',
        Status::Rejected => '8',
    }
}

// ---- Prices ----

/// The most prices that are sent for one side of a symbol.
const MOST_LEVELS: usize = 50;

/// A request to follow the prices of some symbols.
#[derive(Clone, Debug)]
pub struct PriceRequest {
    pub name: String,
    pub symbols: Vec<String>,
    pub what: Follow,
    /// How many prices on each side.
    pub depth: usize,
    bid: bool,
    ask: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Follow {
    Once,
    Start,
    Stop,
}

impl PriceRequest {
    pub fn read(message: &Message) -> Result<PriceRequest, BadField> {
        let what = match required(message, 263)? {
            "0" => Follow::Once,
            "1" => Follow::Start,
            "2" => Follow::Stop,
            other => return unknown(263, other),
        };
        let mut symbols: Vec<String> = message.all(55).map(str::to_owned).collect();
        symbols.sort();
        symbols.dedup();
        if symbols.is_empty() && what != Follow::Stop {
            return bad(55, 1, "name at least one symbol in field 55");
        }
        let wants = |side| message.all(269).any(|wanted| wanted == side);
        let (bid, ask) = (wants("0"), wants("1"));
        if !bid && !ask && what != Follow::Stop {
            return bad(269, 5, "only bids (0) and offers (1) are supported in field 269");
        }
        let depth = match optional(message, 264)? {
            // Zero asks for everything there is.
            Some(0) => MOST_LEVELS,
            depth => depth.unwrap_or(1).min(MOST_LEVELS),
        };
        let name = required(message, 262)?.to_owned();
        Ok(PriceRequest { name, symbols, what, depth, bid, ask })
    }

    /// The best prices come first on each side.
    pub fn answer(&self, book: &Book) -> Message {
        let sides = [(self.bid, 0, &book.bids), (self.ask, 1, &book.asks)];
        let wanted = sides.into_iter().filter(|side| side.0);
        let levels: Vec<_> = wanted
            .flat_map(|(_, side, levels)| levels.iter().map(move |level| (side, level)))
            .collect();
        let answer =
            Message::new("W").with(262, &self.name).with(55, &book.symbol).with(268, levels.len());
        levels.into_iter().fold(answer, |answer, (side, level)| {
            answer.with(269, side).with(270, level.price).with(271, level.qty)
        })
    }

    pub fn refuse(&self, reason: u32, text: &str) -> Message {
        Message::new("Y").with(262, &self.name).with(281, reason).with(58, text)
    }
}
