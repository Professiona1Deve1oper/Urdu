//! The order book: orders that wait at a price, for anyone on the other side to trade with.
//!
//! The best price trades first, and at the same price whoever came first. The simulated market
//! stands in line like everyone else, behind the accounts that offer the same price.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use super::{AccountId, Engine, Order, OrderId, OrderRequest, Price, Pricing, Qty, Side};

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

    /// Takes an order out before its symbol changes.
    pub fn remove(&mut self, order: &Order) {
        let side = (order.request.symbol.clone(), order.request.side);
        if let (Some(place), Some(line)) =
            (self.places.remove(&order.id), self.sides.get_mut(&side))
        {
            line.remove(&place);
        }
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

/// How an order came to trade.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum How {
    /// It took what was on offer.
    Took,
    /// It waited, and the other side came to it.
    Waited,
    Auction,
}

/// Someone to trade with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Offer {
    pub price: Price,
    /// How much of it everyone can see. The rest only shows up once this has traded.
    pub shown: Qty,
    pub total: Qty,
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
    /// Everyone that `side` can trade with, in the order in which they trade. Accounts never trade
    /// with themselves, so the orders of `accounts` are left out.
    fn offers(
        &self,
        symbol: &str,
        side: Side,
        accounts: Vec<AccountId>,
    ) -> impl Iterator<Item = Offer> {
        let quote = self.quotes.get(symbol);
        let mut market = quote.map(|quote| {
            let size = quote.size_for(side);
            Offer { price: quote.price_for(side), shown: size, total: size, with: None }
        });
        let waiting = self.books.line(symbol, side.opposite()).filter_map(move |id| {
            let order = &self.orders[&id];
            let price = waiting_at(order).expect("only waiting orders are in the book");
            if order.request.block.is_none() {
                let (shown, total) = (order.visible(self.now), order.ready(self.now));
                let is_own = accounts.contains(&order.request.account);
                return (!is_own).then_some(Offer { price, shown, total, with: Some(id) });
            }
            // A block is one offer, made in the name of its first order.
            let partners = self.partners(order);
            let is_own = |id: &OrderId| accounts.contains(&self.orders[id].request.account);
            let left = self.left_of_block(order);
            (partners[0] == id && !partners.iter().any(is_own)).then_some(Offer {
                price,
                shown: left,
                total: left,
                with: Some(id),
            })
        });
        let mut waiting = waiting.peekable();
        let offers = std::iter::from_fn(move || match (waiting.peek(), market) {
            // At the same price, the accounts go before the simulated market.
            (Some(next), Some(offer)) if is_worse(side, next.price, offer.price) => market.take(),
            (None, _) => market.take(),
            _ => waiting.next(),
        });
        offers.filter(|offer| offer.total > 0)
    }

    /// The offers that an order accepts.
    pub(super) fn accepted(&self, order: &Order) -> impl Iterator<Item = Offer> {
        let OrderRequest { symbol, side, .. } = &order.request;
        let own = match order.request.block {
            Some(_) => {
                self.partners(order).iter().map(|id| self.orders[id].request.account).collect()
            }
            None => vec![order.request.account],
        };
        let market = self.quotes.get(symbol).map(|quote| quote.price_for(*side));
        let (pricing, side) = (order.pricing, *side);
        self.offers(symbol, side, own).take_while(move |offer| {
            // Without a limit, the risk check counted on the market price and nothing worse.
            let is_covered = pricing.limit().is_some()
                || market.is_some_and(|market| !is_worse(side, offer.price, market));
            is_covered && pricing.accepts(side, offer.price)
        })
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
        while left > 0 {
            let next = self
                .offers(symbol, side, Vec::new())
                .take_while(|offer| !is_worse(side, offer.price, market))
                .find(|offer| offer.with.is_some() && is_worse(side, offer.price, other));
            let Some(Offer { price, shown, with: Some(order), .. }) = next else {
                break;
            };
            let qty = shown.min(left);
            left -= qty;
            self.fill(order, qty, price, None, How::Waited);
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
                let qty = order.visible(self.now);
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
