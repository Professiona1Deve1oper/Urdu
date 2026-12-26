//! The closing auction: at the end of the day, everyone who waits trades together at one price.
//!
//! It takes the price at which the most shares change hands. All that would have paid more, or
//! accepted less, get that same price. It becomes the closing price of the day.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
};

use serde::Serialize;

use super::{
    AccountId, Engine, Error, Event, OrderId, Price, Pricing, Product, Qty, Side, TimeInForce,
    book::How, engine::invalid,
};

/// How far the closing price can be from the market, in basis points. Whoever waits for the close
/// without a limit has to have enough money for the worst of it.
pub(super) const COLLAR_BPS: i64 = 300;

/// What someone outside of our accounts wants at the close. Without a limit, any price will do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrowdOrder {
    pub side: Side,
    pub limit: Option<Price>,
    pub qty: Qty,
}

/// The outcome of an auction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Auction {
    pub price: Price,
    /// How much changes hands.
    pub qty: Qty,
    /// How much could be bought and sold at this price. The larger side does not get everything.
    pub buying: Qty,
    pub selling: Qty,
}

/// Someone who takes part.
#[derive(Clone, Debug)]
struct Bidder {
    side: Side,
    limit: Option<Price>,
    qty: Qty,
    /// Among equal prices, the lowest goes first.
    priority: u64,
    /// The order, or nothing for the simulated market.
    order: Option<OrderId>,
    accounts: Vec<AccountId>,
}

impl Bidder {
    fn accepts(&self, price: Price) -> bool {
        self.limit.is_none_or(|limit| Pricing::Limit(limit).accepts(self.side, price))
    }

    /// Lower goes first: no limit, then the best limit, then whoever came first.
    fn rank(&self) -> (i64, u64) {
        let limit = self.limit.map_or(i64::MIN, |limit| -limit.micros() * self.side.sign());
        (limit, self.priority)
    }
}

/// Finds the price at which the most is traded. If there are several, it takes the one that leaves
/// the least unfilled, and then the one closest to the market.
fn find_price(bidders: &[Bidder], market: Price, tick: Price) -> Option<Auction> {
    // What is wanted at each limit, by buyers and by sellers.
    let mut levels: BTreeMap<i64, (Qty, Qty)> = BTreeMap::new();
    levels.insert(market.micros() - market.micros() % tick.micros(), (0, 0));
    let (mut buying, mut selling) = (0, 0);
    for bidder in bidders {
        match (bidder.side, bidder.limit) {
            // Every buyer accepts the lowest price. They drop out one by one on the way up.
            (Side::Buy, limit) => {
                buying += bidder.qty;
                if let Some(limit) = limit {
                    levels.entry(limit.micros()).or_default().0 += bidder.qty;
                }
            }
            (Side::Sell, None) => selling += bidder.qty,
            (Side::Sell, Some(limit)) => {
                levels.entry(limit.micros()).or_default().1 += bidder.qty;
            }
        }
    }
    let room = market.micros() / 10_000 * COLLAR_BPS;
    let mut best: Option<Auction> = None;
    let rank = |auction: &Auction| {
        let distance = (auction.price.micros() - market.micros()).abs();
        (auction.qty, Reverse(auction.buying.abs_diff(auction.selling)), Reverse(distance))
    };
    for (price, (drop_out, join)) in levels {
        selling += join;
        if (price - market.micros()).abs() <= room {
            let (price, qty) = (Price::from_micros(price), buying.min(selling));
            let auction = Auction { price, qty, buying, selling };
            if qty > 0 && best.is_none_or(|best| rank(&auction) > rank(&best)) {
                best = Some(auction);
            }
        }
        buying -= drop_out;
    }
    best
}

/// Holds an auction in which no account trades with itself: if an account would be on both sides,
/// only the side with its oldest order takes part.
fn hold(
    mut bidders: Vec<Bidder>,
    market: Price,
    tick: Price,
) -> Option<(Auction, Vec<(OrderId, Qty)>)> {
    bidders.sort_by_key(|bidder| bidder.priority);
    let auction = loop {
        let auction = find_price(&bidders, market, tick)?;
        let mut sides: HashMap<AccountId, Side> = HashMap::new();
        let mut sit_out: HashSet<OrderId> = HashSet::new();
        for bidder in bidders.iter().filter(|bidder| bidder.accepts(auction.price)) {
            let is_other = |account| sides.get(account).is_some_and(|side| *side != bidder.side);
            if bidder.accounts.iter().any(is_other) {
                sit_out.extend(bidder.order);
                continue;
            }
            for account in &bidder.accounts {
                sides.insert(*account, bidder.side);
            }
        }
        if sit_out.is_empty() {
            break auction;
        }
        bidders.retain(|bidder| bidder.order.is_none_or(|order| !sit_out.contains(&order)));
    };
    bidders.sort_by_key(Bidder::rank);
    let mut left = HashMap::from([(Side::Buy, auction.qty), (Side::Sell, auction.qty)]);
    let mut fills = Vec::new();
    for bidder in bidders.iter().filter(|bidder| bidder.accepts(auction.price)) {
        let left = left.entry(bidder.side).or_default();
        let qty = bidder.qty.min(*left);
        *left -= qty;
        if let (Some(order), true) = (bidder.order, qty > 0) {
            fills.push((order, qty));
        }
    }
    Some((auction, fills))
}

impl Engine {
    /// Sets what others want at the close of a stock. Like a quote, it replaces what was there.
    pub fn update_crowd(&mut self, symbol: &str, orders: Vec<CrowdOrder>) -> Result<(), Error> {
        if !self.has_auction(symbol) {
            return Err(Error::NotFound("stock"));
        }
        let tick = self.instruments[symbol].tick;
        let is_valid = |limit: Price| limit.micros() > 0 && limit.is_on_tick(tick);
        if !orders.iter().filter_map(|order| order.limit).all(is_valid) {
            return invalid("a limit has to be above zero and on the tick");
        }
        self.crowds.insert(symbol.to_owned(), orders);
        Ok(())
    }

    /// Only stocks have a closing auction.
    pub(super) fn has_auction(&self, symbol: &str) -> bool {
        self.is_listed(symbol) && self.instruments[symbol].product == Product::Stock
    }

    /// What would happen if the day ended now.
    pub fn auction_so_far(&self, symbol: &str) -> Option<Auction> {
        self.auction(symbol).map(|(auction, _)| auction)
    }

    /// The price of the latest closing auction.
    pub fn last_close(&self, symbol: &str) -> Option<Price> {
        self.closes.get(symbol).map(|(_, price)| *price)
    }

    fn auction(&self, symbol: &str) -> Option<(Auction, Vec<(OrderId, Qty)>)> {
        if !self.has_auction(symbol) {
            return None;
        }
        let quote = self.quotes.get(symbol)?;
        let mut bidders = Vec::new();
        for id in self.open_by_symbol.get(symbol).into_iter().flatten() {
            let order = &self.orders[id];
            // Exits stay out, because several of them can be there to close the same shares.
            let limit = match order.pricing {
                Pricing::Limit(limit) => Some(limit),
                Pricing::Market if !order.is_exit() => None,
                _ => continue,
            };
            let partners = self.partners(order);
            let qty = match order.request.block {
                Some(_) if partners[0] != *id => continue,
                Some(_) => self.left_of_block(order),
                None => order.ready(self.now),
            };
            let accounts = partners.iter().map(|id| self.orders[id].request.account).collect();
            let (side, priority) = (order.request.side, order.priority);
            bidders.push(Bidder { side, limit, qty, priority, order: Some(*id), accounts });
        }
        let quoted =
            [(Side::Buy, quote.bid, quote.bid_size), (Side::Sell, quote.ask, quote.ask_size)]
                .map(|(side, price, qty)| CrowdOrder { side, limit: Some(price), qty });
        let crowd = self.crowds.get(symbol).into_iter().flatten();
        for CrowdOrder { side, limit, qty } in quoted.iter().chain(crowd).copied() {
            // At the same price, the accounts go before the simulated market.
            let (priority, order, accounts) = (u64::MAX, None, Vec::new());
            bidders.push(Bidder { side, limit, qty, priority, order, accounts });
        }
        bidders.retain(|bidder| bidder.qty > 0);
        hold(bidders, quote.mid(), self.instruments[symbol].tick)
    }

    /// Holds the closing auction of a stock.
    pub(super) fn close_stock(&mut self, symbol: &str) {
        // An order without a limit was accepted at another price, so it is checked again.
        let open = self.open_by_symbol.get(symbol).cloned().unwrap_or_default();
        for id in open {
            let order = &self.orders[&id];
            let waits_for_any_price = order.request.time_in_force == TimeInForce::Close
                && order.pricing == Pricing::Market;
            if waits_for_any_price
                && let Err(rejection) = self.check(order, order.qty, order.pricing)
            {
                let reason = format!("it could not take part in the auction: {rejection}");
                self.record(Event::OrderCanceled { order: id, reason, client_order_id: None });
            }
        }
        let Some((auction, fills)) = self.auction(symbol) else {
            return;
        };
        let Auction { price, qty, .. } = auction;
        self.record(Event::AuctionHeld { symbol: symbol.to_owned(), price, qty });
        for (order, qty) in fills {
            self.fill(order, qty, price, None, How::Auction);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use Side::{Buy, Sell};

    fn bidder(account: AccountId, side: Side, limit: Option<i64>, qty: Qty, n: u64) -> Bidder {
        let limit = limit.map(Price::from_cents);
        Bidder { side, limit, qty, priority: n, order: Some(n), accounts: vec![account] }
    }

    fn run(bidders: &[(AccountId, Side, Option<i64>, Qty)]) -> Option<(Auction, Vec<(u64, Qty)>)> {
        let number = |(&(account, side, limit, qty), n)| bidder(account, side, limit, qty, n);
        let bidders = bidders.iter().zip(1..).map(number).collect();
        hold(bidders, Price::from_cents(100_00), Price::from_cents(1))
    }

    #[test]
    fn the_price_is_where_the_most_is_traded() {
        let (auction, fills) = run(&[
            (1, Buy, Some(101_00), 100),
            (2, Buy, Some(100_50), 200),
            (3, Buy, Some(99_00), 300),
            (4, Sell, Some(99_50), 150),
            (5, Sell, Some(100_50), 100),
            (6, Sell, Some(102_00), 500),
        ])
        .unwrap();
        // At 100.50, 300 want to buy and 250 want to sell. Any other price trades less.
        let price = Price::from_cents(100_50);
        assert_eq!(auction, Auction { price, qty: 250, buying: 300, selling: 250 });
        assert_eq!(fills, [(1, 100), (2, 150), (4, 150), (5, 100)]);
    }

    #[test]
    fn whoever_takes_any_price_goes_first() {
        let (auction, fills) =
            run(&[(1, Buy, Some(100_00), 50), (2, Buy, None, 50), (3, Sell, Some(100_00), 60)])
                .unwrap();
        assert_eq!((auction.price, auction.qty), (Price::from_cents(100_00), 60));
        assert_eq!(fills, [(2, 50), (1, 10), (3, 60)]);
    }

    #[test]
    fn nothing_happens_without_a_match_or_too_far_away() {
        assert_eq!(run(&[(1, Buy, Some(99_00), 10), (2, Sell, Some(101_00), 10)]), None);
        assert_eq!(run(&[(1, Buy, None, 10)]), None);
        // The only seller wants 10% more than the market.
        assert_eq!(run(&[(1, Buy, None, 10), (2, Sell, Some(110_00), 10)]), None);
    }

    #[test]
    fn nobody_trades_with_themselves() {
        assert_eq!(run(&[(1, Buy, Some(101_00), 10), (1, Sell, Some(99_00), 10)]), None);
        // The older order stays in, and finds someone else.
        let (_, fills) = run(&[
            (1, Buy, Some(101_00), 10),
            (1, Sell, Some(99_00), 10),
            (2, Sell, Some(100_00), 10),
        ])
        .unwrap();
        assert_eq!(fills, [(1, 10), (3, 10)]);
        // Orders that do not meet can both be there.
        let (_, fills) =
            run(&[(1, Buy, Some(98_00), 10), (1, Sell, None, 10), (2, Buy, Some(100_00), 10)])
                .unwrap();
        assert_eq!(fills, [(2, 10), (3, 10)]);
    }

    /// Compares with the slow way: trying every price.
    #[test]
    fn no_other_price_would_trade_more() {
        for seed in 0..2_000 {
            fastrand::seed(seed);
            let mut some = |account| {
                let side = if fastrand::bool() { Buy } else { Sell };
                let limit = (fastrand::u32(0..5) > 0).then(|| fastrand::i64(99_70..=100_30));
                (account, side, limit, fastrand::u64(1..=50))
            };
            let orders: Vec<_> = (1..=fastrand::u64(2..=12)).map(&mut some).collect();
            let traded = |price: i64| {
                let total = |side: Side| -> Qty {
                    let accepts = |limit: Option<i64>| {
                        limit.is_none_or(|limit| (limit - price) * side.sign() >= 0)
                    };
                    let list = orders.iter().filter(|order| order.1 == side && accepts(order.2));
                    list.map(|order| order.3).sum()
                };
                total(Buy).min(total(Sell))
            };
            let most = (97_00..=103_00).map(traded).max().unwrap();
            let Some((auction, fills)) = run(&orders) else {
                assert_eq!(most, 0);
                continue;
            };
            assert_eq!(auction.qty, most, "seed {seed}");
            for side in [Buy, Sell] {
                let of_side = |(n, _): &&(u64, Qty)| orders[*n as usize - 1].1 == side;
                assert_eq!(fills.iter().filter(of_side).map(|fill| fill.1).sum::<Qty>(), most);
            }
        }
    }
}
