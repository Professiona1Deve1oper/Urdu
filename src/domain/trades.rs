//! Finished trades: from opening a position until nothing of it is left.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{AccountId, Date, Engine, Event, Instrument, Money, Order, Position, Price, Recorded};
use super::{Qty, Side};

/// A part of an order that traded.
pub struct Fill<'a> {
    pub order: &'a Order,
    /// The symbol that it had at that moment. An option gets another one when its stock is split.
    pub symbol: &'a str,
    pub seq: u64,
    pub at: u64,
    pub qty: Qty,
    pub price: Price,
    pub fee: Money,
    /// Built-up interest that the buyer of a bond paid to the seller.
    pub accrued: Money,
}

/// Everything that happened to one position, from the first order until it was closed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Trade {
    pub symbol: String,
    pub opened: Date,
    /// Nothing while some of it is left.
    pub closed: Option<Date>,
    pub is_short: bool,
    /// The most that was held at one time.
    pub qty: Qty,
    /// From the difference between buying and selling prices.
    pub gained: Money,
    /// Dividends and interest that the position itself paid or cost.
    pub income: Money,
    pub fees: Money,
    pub profit: Money,
}

struct Open {
    trade: Trade,
    position: Position,
}

/// Walks through the events of one account.
struct Walk<'a> {
    engine: &'a Engine,
    open: BTreeMap<String, Open>,
    finished: Vec<Trade>,
}

impl Engine {
    /// Every fill of an account, oldest first.
    pub fn fills(&self, account: AccountId) -> Vec<Fill<'_>> {
        let mut fills = Vec::new();
        for order in self.orders(account) {
            let mut symbol = "";
            for Recorded { seq, at, event } in self.order_history(order.id) {
                match event {
                    Event::OrderAccepted { request, .. } => symbol = &request.symbol,
                    Event::OrderSplit { symbol: new, .. } => symbol = new,
                    Event::OrderFilled { qty, price, fee, accrued, .. } => fills.push(Fill {
                        order,
                        symbol,
                        seq: *seq,
                        at: *at,
                        qty: *qty,
                        price: *price,
                        fee: *fee,
                        accrued: *accrued,
                    }),
                    _ => {}
                }
            }
        }
        fills.sort_by_key(|fill| fill.seq);
        fills
    }

    /// The trades of an account in the order in which they finished, and then those still open.
    pub fn trades(&self, account: AccountId) -> Vec<Trade> {
        let mut walk = Walk { engine: self, open: BTreeMap::new(), finished: Vec::new() };
        let mut others = self.activity(account).iter().peekable();
        for fill in self.fills(account) {
            while let Some(other) = others.next_if(|other| other.seq < fill.seq) {
                walk.happened(other);
            }
            let side = fill.order.request.side;
            let costs = [-fill.accrued.times(side.sign()), fill.fee];
            walk.traded(fill.seq, fill.symbol, side, fill.qty, fill.price, costs);
        }
        others.for_each(|other| walk.happened(other));
        let open = walk.open.into_values().map(|open| open.trade);
        let trades = walk.finished.into_iter().chain(open);
        let with_profit =
            |trade: Trade| Trade { profit: trade.gained + trade.income - trade.fees, ..trade };
        trades.map(with_profit).collect()
    }
}

impl<'a> Walk<'a> {
    fn happened(&mut self, recorded: &Recorded) {
        let none = [Money::ZERO; 2];
        match &recorded.event {
            Event::OptionUsed { symbol, qty, price, sold, .. } => {
                let side = if *sold { Side::Buy } else { Side::Sell };
                self.traded(recorded.seq, symbol, side, *qty, *price, none);
            }
            Event::PositionExpired { symbol, price, .. } => {
                let held = self.open.get(symbol).map_or(0, |open| open.position.qty);
                let side = if held > 0 { Side::Sell } else { Side::Buy };
                self.traded(recorded.seq, symbol, side, held.unsigned_abs(), *price, none);
            }
            Event::PositionSettled { symbol, price, .. } => {
                let instrument = self.instrument(symbol);
                if let Some(Open { position, trade }) = self.open.get_mut(symbol) {
                    let value = instrument.value(*price, position.qty);
                    trade.gained += value - position.cost;
                    position.cost = value;
                }
            }
            Event::DividendPaid { symbol, amount, .. }
            | Event::CouponPaid { symbol, amount, .. }
            | Event::SwapInterestPaid { symbol, amount, .. } => {
                if let Some(open) = self.open.get_mut(symbol) {
                    open.trade.income += *amount;
                }
            }
            Event::PositionSplit { symbol, into, to, .. } => {
                if let Some(mut open) = self.open.remove(symbol) {
                    open.position.qty *= i64::from(*into);
                    open.trade.qty *= Qty::from(*into);
                    open.trade.symbol = to.clone();
                    self.open.insert(to.clone(), open);
                }
            }
            _ => {}
        }
    }

    /// `costs` are interest received and the fee. An order that goes from a long to a short
    /// position finishes one trade and starts another, and both carry their part of the costs.
    fn traded(
        &mut self,
        seq: u64,
        symbol: &str,
        side: Side,
        qty: Qty,
        price: Price,
        costs: [Money; 2],
    ) {
        let (instrument, today) = (self.instrument(symbol), self.engine.date_of(seq));
        let held = self.open.get(symbol).map_or(0, |open| open.position.qty);
        let closing = if held.signum() == -side.sign() { qty.min(held.unsigned_abs()) } else { 0 };
        let first = costs.map(|cost| cost.prorate(closing, qty.max(1)));
        let rest = [costs[0] - first[0], costs[1] - first[1]];
        for (part, [income, fee]) in [(closing, first), (qty - closing, rest)] {
            if part == 0 {
                continue;
            }
            let open = self.open.entry(symbol.to_owned()).or_insert_with(|| Open {
                trade: Trade {
                    symbol: symbol.to_owned(),
                    opened: today,
                    closed: None,
                    is_short: side == Side::Sell,
                    qty: 0,
                    gained: Money::ZERO,
                    income: Money::ZERO,
                    fees: Money::ZERO,
                    profit: Money::ZERO,
                },
                position: Position::default(),
            });
            let before = open.position.realized;
            open.position.trade(instrument, side, part, price);
            let trade = &mut open.trade;
            trade.gained += open.position.realized - before;
            trade.qty = trade.qty.max(open.position.qty.unsigned_abs());
            trade.income += income;
            trade.fees += fee;
            if open.position.qty == 0 {
                trade.closed = Some(today);
                self.finished.extend(self.open.remove(symbol).map(|open| open.trade));
            }
        }
    }

    fn instrument(&self, symbol: &str) -> &'a Instrument {
        self.engine.instrument(symbol).expect("only listed products trade")
    }
}
