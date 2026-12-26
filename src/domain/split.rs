//! Stock splits: every share becomes several, and each is worth that much less.
//!
//! Nobody gains or loses by it. So everything that counts shares goes up, and every price goes down:
//! positions, open orders, and the options on the stock, which get a new strike price and symbol.

use super::{
    Date, Engine, Error, Event, Exit, Instrument, Order, OrderId, Price, Pricing, Product, Quote,
    Side, engine::invalid, instrument::option_names,
};

/// How many shares each one can become. With these, every price can be divided without a rest.
pub const SPLITS: [u32; 5] = [2, 4, 5, 10, 20];
/// A company does not split its shares if they would cost less than this.
const LOWEST_PRICE: Price = Price::from_cents(5_00);

#[derive(Clone, Copy)]
enum Round {
    Down,
    Up,
}

/// A price after a split, on the tick grid.
fn share_of(price: Price, into: u32, tick: Price, round: Round) -> Price {
    let step = tick.micros() * i64::from(into);
    let ticks = match round {
        Round::Down => price.micros() / step,
        Round::Up => (price.micros() + step - 1) / step,
    };
    Price::from_micros(ticks * tick.micros())
}

/// A limit never gets worse than what was asked for.
fn split_limit(side: Side, limit: Price, into: u32, tick: Price) -> Price {
    share_of(limit, into, tick, if side == Side::Buy { Round::Down } else { Round::Up })
}

/// A stop never gets closer to the market, or the split itself could set it off.
fn split_stop(side: Side, stop: Price, into: u32, tick: Price) -> Price {
    share_of(stop, into, tick, if side == Side::Buy { Round::Up } else { Round::Down }).max(tick)
}

fn split_exit(side: Side, exit: Exit, into: u32, tick: Price) -> Exit {
    Exit {
        target: exit.target.map(|target| split_limit(side, target, into, tick)),
        stop: exit.stop.map(|stop| split_stop(side, stop, into, tick)),
        trail: exit.trail.map(|trail| share_of(trail, into, tick, Round::Up)),
    }
}

fn split_pricing(side: Side, pricing: Pricing, into: u32, tick: Price) -> Pricing {
    let limit_of = |limit| split_limit(side, limit, into, tick);
    match pricing {
        Pricing::Market => Pricing::Market,
        Pricing::Limit(limit) => Pricing::Limit(limit_of(limit)),
        Pricing::Stop { stop, limit } => {
            Pricing::Stop { stop: split_stop(side, stop, into, tick), limit: limit.map(limit_of) }
        }
        Pricing::Exit(exit) => Pricing::Exit(split_exit(side, exit, into, tick)),
    }
}

/// The exact price, which can lie between two ticks. The next quote is on the grid again.
pub(super) fn exact(price: Price, into: u32) -> Price {
    Price::from_micros(price.micros() / i64::from(into))
}

impl Order {
    /// Changes an open order after its stock was split.
    pub(super) fn split(
        &mut self,
        instrument: &Instrument,
        into: u32,
        symbol: &str,
        pricing: Pricing,
        exit: Option<Exit>,
    ) {
        let (times, paid) = (u64::from(into), self.fee_so_far(instrument));
        for qty in [
            &mut self.qty,
            &mut self.filled,
            &mut self.free,
            &mut self.shown,
            &mut self.request.qty,
        ] {
            *qty *= times;
        }
        self.request.show_qty = self.request.show_qty.map(|show| show * times);
        // Where a fee is charged for each contract, the past ones do not cost more now.
        self.waived += self.fee_so_far(instrument) - paid;

        symbol.clone_into(&mut self.request.symbol);
        self.request.exit = exit;
        if self.is_exit() {
            self.request.pricing = pricing;
        }
        self.pricing = pricing;
        self.stop = pricing.stop().or(self.stop.map(|stop| exact(stop, into)));
        self.arrival = self.arrival.map(|price| exact(price, into));
    }
}

impl Engine {
    /// Turns every share of a stock into `into` shares.
    pub fn split(&mut self, symbol: &str, into: u32) -> Result<(), Error> {
        let is_stock = |engine: &Engine| engine.instruments[symbol].product == Product::Stock;
        if !self.is_listed(symbol) || !is_stock(self) {
            return Err(Error::NotFound("stock"));
        }
        if !SPLITS.contains(&into) {
            return invalid("one share can become 2, 4, 5, 10 or 20");
        }
        if self.quotes.get(symbol).is_some_and(|quote| exact(quote.bid, into) < LOWEST_PRICE) {
            return invalid(format!("a share would cost less than {LOWEST_PRICE} after the split"));
        }
        let mut options: Vec<Instrument> = self
            .instruments
            .values()
            .filter(|option| option.underlying() == Some(symbol) && self.is_listed(&option.symbol))
            .cloned()
            .collect();
        // A new strike price can be one that is still in use. From low to high, that one has
        // always made room already.
        options.sort_by_key(|option| option.strike());
        let is_exact = |strike: Price| strike.micros() % i64::from(into) == 0;
        if !options.iter().filter_map(Instrument::strike).all(is_exact) {
            return invalid("the strike prices of its options cannot be divided exactly");
        }

        self.split_holdings(symbol, symbol, into);
        self.split_pairs(symbol, into);
        for old in options {
            let mut new = old.clone();
            if let Product::Option { underlying, kind, strike, expiry } = &mut new.product {
                *strike = exact(*strike, into);
                (new.symbol, new.name) = option_names(underlying, *kind, *strike, *expiry);
            }
            let to = new.symbol.clone();
            self.record(Event::InstrumentListed { instrument: new });
            self.split_holdings(&old.symbol, &to, into);
            if let Some(quote) = self.quotes.get(&old.symbol) {
                let quote = split_quote(quote, &to, into);
                self.quotes.insert(to, quote);
            }
            self.record(Event::InstrumentDelisted { symbol: old.symbol });
        }
        if let Some(quote) = self.quotes.get(symbol) {
            let quote = split_quote(quote, symbol, into);
            self.quotes.insert(symbol.to_owned(), quote);
        }
        self.crowds.remove(symbol);
        self.record(Event::StockSplit { symbol: symbol.to_owned(), into });
        Ok(())
    }

    /// Changes all open orders, alerts and positions in a product, which can get a new symbol.
    fn split_holdings(&mut self, symbol: &str, to: &str, into: u32) {
        let tick = self.instruments[symbol].tick;
        for id in self.open_in(symbol) {
            let order = &self.orders[&id];
            let side = order.request.side;
            let pricing = split_pricing(side, order.pricing, into, tick);
            let exit = order.request.exit.map(|exit| split_exit(side.opposite(), exit, into, tick));
            if pricing.limit() == Some(Price::from_micros(0)) {
                let reason = "its price would be less than one step after the split".into();
                self.record(Event::OrderCanceled { order: id, reason, client_order_id: None });
                continue;
            }
            let symbol = to.to_owned();
            self.record(Event::OrderSplit { order: id, into, symbol, pricing, exit });
        }
        self.split_alerts(symbol, to, into);
        for (account, symbol) in self.holdings(|instrument| instrument.symbol == symbol) {
            self.record(Event::PositionSplit { account, symbol, into, to: to.to_owned() });
        }
    }

    fn open_in(&self, symbol: &str) -> Vec<OrderId> {
        self.open_by_symbol.get(symbol).into_iter().flatten().copied().collect()
    }

    /// How many shares one share from the time of an event has become since. Older numbers have to
    /// be multiplied by this, and older prices divided by it, to compare them with today's.
    pub fn split_since(&self, symbol: &str, event: u64) -> u32 {
        let splits = self.splits.get(symbol).into_iter().flatten();
        splits.filter(|(seq, _, _)| *seq > event).map(|(_, _, into)| into).product()
    }

    /// The latest split of a stock.
    pub fn last_split(&self, symbol: &str) -> Option<(Date, u32)> {
        self.splits.get(symbol)?.last().map(|(_, date, into)| (*date, *into))
    }
}

fn split_quote(quote: &Quote, symbol: &str, into: u32) -> Quote {
    let times = u64::from(into);
    Quote {
        symbol: symbol.to_owned(),
        bid: exact(quote.bid, into),
        ask: exact(quote.ask, into),
        bid_size: quote.bid_size * times,
        ask_size: quote.ask_size * times,
    }
}
