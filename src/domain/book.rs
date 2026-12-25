//! The order book: orders that wait at a price, for anyone on the other side to trade with.
//!
//! The best price trades first, and at the same price whoever came first. The simulated market
//! stands in line like everyone else, behind the accounts that offer the same price.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use super::{AccountId, Engine, Order, OrderId, Price, Pricing, Qty, Side};

/// Where an order stands: a rank that is lower for better prices, then its place in line.
type Place = (i64, u64, OrderId);

/// Waiting orders in the order in which they trade, kept up to date with every event.
#[derive(Debug, Default)]
pub(super) struct Books {
    sides: HashMap<(String, Side), BTreeSet<Place>>,
    places: HashMap<OrderId, Place>,
}

impl Books {
    /// Puts an order where it belongs now, or takes it out if it does not wait at a price.
    pub fn update(&mut self, order: &Order) {
        let side = (order.request.symbol.clone(), order.request.side);
        let place = waiting_at(order)
            .map(|price| (-price.micros() * order.request.side.sign(), order.priority, order.id));
        let old = match place {
            Some(place) => self.places.insert(order.id, place),
            None => self.places.remove(&order.id),
        };
        if old == place {
            return;
        }
        let line = self.sides.entry(side).or_default();
        if let Some(old) = old {
            line.remove(&old);
        }
        line.extend(place);
    }

    /// The orders on one side, the first to trade first.
    pub fn line(&self, symbol: &str, side: Side) -> impl Iterator<Item = OrderId> {
        let line = self.sides.get(&(symbol.to_owned(), side));
        line.into_iter().flatten().map(|(_, _, order)| *order)
    }
}

/// Only limit orders that can wait are in the book. Exits are not, because they shrink and vanish
/// with the position they protect.
fn waiting_at(order: &Order) -> Option<Price> {
    match order.pricing {
        Pricing::Limit(price)
            if order.status.is_open() && order.request.time_in_force.can_rest() =>
        {
            Some(price)
        }
        _ => None,
    }
}

/// One trade that an order can make now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Match {
    pub qty: Qty,
    pub price: Price,
    /// The waiting order of another account, or nothing for the simulated market.
    pub with: Option<OrderId>,
}

/// Everything on offer at one price.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Level {
    pub price: Price,
    pub qty: Qty,
    /// The part that is the account's own.
    pub own: Qty,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Book {
    pub symbol: String,
    /// The best price comes first on both sides.
    pub bids: Vec<Level>,
    pub asks: Vec<Level>,
}

impl Engine {
    /// The trades an order would make now for up to `wanted`, at the best prices first.
    pub(super) fn matches(&self, order: &Order, wanted: Qty) -> Vec<Match> {
        let side = order.request.side;
        let Some(quote) = self.quotes.get(&order.request.symbol) else {
            return Vec::new();
        };
        let market = quote.price_for(side);
        // Without a limit, the risk check counted on the market price and nothing worse.
        let accepts = |price: Price| match order.pricing.limit() {
            Some(_) => order.is_marketable_at(price),
            None => order.is_marketable_at(price) && !is_worse(side, price, market),
        };
        let mut left = wanted;
        let mut matches = Vec::new();
        let mut take = |qty: Qty, price, with| {
            let qty = qty.min(left);
            left -= qty;
            if qty > 0 {
                matches.push(Match { qty, price, with });
            }
            left > 0
        };
        let mut is_market_next = true;
        for id in self.books.line(&order.request.symbol, side.opposite()) {
            let other = &self.orders[&id];
            let price = waiting_at(other).expect("only waiting orders are in the book");
            if is_market_next && is_worse(side, price, market) {
                is_market_next = false;
                if accepts(market) && !take(quote.size_for(side), market, None) {
                    break;
                }
            }
            if !accepts(price) {
                break;
            }
            // Nobody trades with themselves.
            if other.request.account != order.request.account
                && !take(other.ready(self.now), price, Some(id))
            {
                break;
            }
        }
        if is_market_next && accepts(market) {
            take(quote.size_for(side), market, None);
        }
        matches
    }

    /// A customer comes in and trades with the waiting orders that beat the simulated market.
    /// Returns how much was traded.
    pub fn visit(&mut self, symbol: &str, side: Side, qty: Qty) -> Qty {
        let Some(quote) = self.quotes.get(symbol) else {
            return 0;
        };
        // An order that is even better than the other side of the market trades with that anyway.
        let (market, other) = (quote.price_for(side), quote.price_for(side.opposite()));
        let mut left = qty;
        let mut trades = Vec::new();
        for id in self.books.line(symbol, side.opposite()) {
            let order = &self.orders[&id];
            let price = waiting_at(order).expect("only waiting orders are in the book");
            if is_worse(side, price, market) || left == 0 {
                break;
            }
            if is_worse(side, price, other) {
                let qty = order.ready(self.now).min(left);
                left -= qty;
                trades.push((id, qty, price));
            }
        }
        for (id, qty, price) in trades.into_iter().filter(|(_, qty, _)| *qty > 0) {
            self.fill(id, qty, price, None, true);
        }
        qty - left
    }

    /// The products that someone waits to trade.
    pub fn waited_for(&self) -> BTreeSet<String> {
        let waiting = self.books.sides.iter().filter(|(_, line)| !line.is_empty());
        waiting.map(|((symbol, _), _)| symbol.clone()).collect()
    }

    /// The best price among the waiting orders that this side could trade with.
    pub(super) fn best_waiting(&self, symbol: &str, side: Side) -> Option<Price> {
        let first = self.books.line(symbol, side.opposite()).next()?;
        waiting_at(&self.orders[&first])
    }

    /// What is on offer: the simulated market together with the waiting orders of all accounts.
    pub fn book(&self, symbol: &str, account: Option<AccountId>, depth: usize) -> Option<Book> {
        let quote = self.quotes.get(symbol)?;
        let levels = |side: Side| {
            // Buyers trade with the asks, so the bids are what sellers see.
            let market = quote.price_for(side.opposite());
            let mut levels: BTreeMap<i64, Level> = BTreeMap::new();
            let mut add = |price: Price, qty: Qty, own: Qty| {
                if qty > 0 {
                    let level = levels.entry(-price.micros() * side.sign()).or_default();
                    level.price = price;
                    level.qty += qty;
                    level.own += own;
                }
                levels.len()
            };
            add(market, quote.size_for(side.opposite()), 0);
            for id in self.books.line(symbol, side) {
                let order = &self.orders[&id];
                let qty = order.ready(self.now);
                let is_own = Some(order.request.account) == account;
                let price = waiting_at(order).expect("only waiting orders are in the book");
                if add(price, qty, if is_own { qty } else { 0 }) > depth {
                    break;
                }
            }
            levels.into_values().take(depth).collect()
        };
        Some(Book { symbol: symbol.to_owned(), bids: levels(Side::Buy), asks: levels(Side::Sell) })
    }
}

/// Whether someone on this side would rather trade at `than`.
fn is_worse(side: Side, price: Price, than: Price) -> bool {
    match side {
        Side::Buy => price > than,
        Side::Sell => price < than,
    }
}
