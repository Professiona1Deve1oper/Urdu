//! A trading bot that follows trends with two moving averages.
//!
//! It buys when the recent average price rises above the longer one, and sells when it falls back
//! below. Every position is protected by a stop order. The bot has its own account and places
//! orders like any trader, so the same risk checks and trading halt apply to it.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use crate::domain::{
    AccountId, Engine, Error, Limits, Money, OrderRequest, Price, Pricing, Product, Qty, Quote,
    Side, TimeInForce,
};

const NAME: &str = "Trading bot";
const DEPOSIT: Money = Money::from_cents(100_000_00);
/// How many prices each average covers. The market gives one price a second.
const FAST: usize = 20;
const SLOW: usize = 60;
/// How much to spend on each position.
const POSITION_VALUE: Money = Money::from_cents(5_000_00);
/// How far below its cost a position is sold to limit the loss, in basis points.
const STOP_LOSS_BPS: i64 = 100;

/// Only ever locked on the engine thread, so nothing waits for it.
pub type SharedBot = Arc<Mutex<Bot>>;

#[derive(Debug, Default)]
pub struct Bot {
    /// The account it trades on, while it is running.
    account: Option<AccountId>,
    prices: HashMap<String, Prices>,
}

/// Recent prices of one symbol, in millionths.
#[derive(Debug, Default)]
struct Prices {
    recent: VecDeque<i64>,
    was_rising: Option<bool>,
    /// How many shares one of the first shares is now.
    shares: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Trend {
    /// The averages have just crossed upwards.
    Turned,
    Rising,
    Falling,
}

impl Prices {
    fn add(&mut self, price: i64) -> Option<Trend> {
        self.recent.push_back(price);
        if self.recent.len() > SLOW {
            self.recent.pop_front();
        }
        if self.recent.len() < SLOW {
            return None;
        }
        let slow: i64 = self.recent.iter().sum();
        let fast: i64 = self.recent.iter().rev().take(FAST).sum();
        // Compares fast / FAST with slow / SLOW, without rounding.
        let rising = fast * SLOW as i64 > slow * FAST as i64;
        let turned = rising && self.was_rising == Some(false);
        self.was_rising = Some(rising);
        Some(match (rising, turned) {
            (true, true) => Trend::Turned,
            (true, false) => Trend::Rising,
            (false, _) => Trend::Falling,
        })
    }
}

impl Bot {
    /// Starts trading, on the account it used before if there is one.
    pub fn start(&mut self, engine: &mut Engine) -> Result<AccountId, Error> {
        if let Some(account) = self.account {
            return Ok(account);
        }
        let existing = engine.accounts().find(|account| account.name == NAME).map(|a| a.id);
        let account = match existing {
            Some(account) => account,
            None => engine.open_account(NAME, DEPOSIT, Limits::default())?,
        };
        self.account = Some(account);
        Ok(account)
    }

    /// Stops trading. Its positions stay, and so do the stop orders that protect them.
    pub fn stop(&mut self) {
        self.account = None;
    }

    pub fn account(&self) -> Option<AccountId> {
        self.account
    }

    /// How many more prices it has to see before it can trade.
    pub fn prices_needed(&self) -> usize {
        SLOW - self.prices.values().map(|prices| prices.recent.len()).min().unwrap_or(0)
    }

    /// Looks at the latest quotes and trades if it is running. It keeps watching while stopped, so
    /// it can start without waiting.
    pub fn on_quotes(&mut self, engine: &mut Engine) -> Result<(), Error> {
        let stocks = engine.market().filter(|(stock, _)| stock.product == Product::Stock);
        let quotes: Vec<Quote> = stocks.map(|(_, quote)| quote.clone()).collect();
        for quote in quotes {
            let prices = self.prices.entry(quote.symbol.clone()).or_default();
            // Without this, a split would look like a crash.
            let shares = engine.split_since(&quote.symbol, 0);
            if shares > prices.shares && prices.shares > 0 {
                let split = i64::from(shares / prices.shares);
                prices.recent.iter_mut().for_each(|price| *price /= split);
            }
            prices.shares = shares;
            let trend = prices.add(quote.mid().micros());
            if let (Some(account), Some(trend)) = (self.account, trend) {
                trade(engine, account, &quote, trend)?;
            }
        }
        Ok(())
    }
}

fn trade(engine: &mut Engine, id: AccountId, quote: &Quote, trend: Trend) -> Result<(), Error> {
    let account = engine.account(id)?;
    if account.halted.is_some() || account.stopped.is_some() {
        return Ok(());
    }
    if holding(engine, id, &quote.symbol)?.is_none() && trend == Trend::Turned {
        let qty = (POSITION_VALUE.cents() * 10_000 / quote.ask.micros()) as Qty;
        if qty > 0 {
            place(engine, id, quote, Side::Buy, qty, Pricing::Market)?;
        }
    }
    let Some((qty, stop)) = holding(engine, id, &quote.symbol)? else {
        return Ok(());
    };
    let protected: Vec<_> = engine
        .orders(id)
        .filter(|order| order.status.is_open() && order.request.symbol == quote.symbol)
        .map(|order| order.id)
        .collect();
    if trend == Trend::Falling || quote.bid <= stop {
        // The stop order holds the shares, so it has to go before they can be sold.
        for order in protected {
            engine.cancel(order)?;
        }
        place(engine, id, quote, Side::Sell, qty, Pricing::Market)?;
    } else if protected.is_empty() {
        place(engine, id, quote, Side::Sell, qty, Pricing::Stop { stop, limit: None })?;
    }
    Ok(())
}

/// The shares held, and the price at which to give up on them.
fn holding(engine: &Engine, id: AccountId, symbol: &str) -> Result<Option<(Qty, Price)>, Error> {
    let position = engine.account(id)?.positions.get(symbol).filter(|position| position.qty > 0);
    Ok(position.map(|position| {
        let average = position.cost.cents() / position.qty;
        let stop = average * (10_000 - STOP_LOSS_BPS) / 10_000;
        (position.qty as Qty, Price::from_cents(stop.max(1)))
    }))
}

fn place(
    engine: &mut Engine,
    account: AccountId,
    quote: &Quote,
    side: Side,
    qty: Qty,
    pricing: Pricing,
) -> Result<(), Error> {
    let time_in_force = match pricing {
        Pricing::Market => TimeInForce::Ioc,
        _ => TimeInForce::Gtc,
    };
    engine.place(OrderRequest {
        account,
        // Every request adds an order, so counting them never repeats a number.
        client_order_id: format!("bot-{}", engine.orders(account).len() + 1),
        symbol: quote.symbol.clone(),
        side,
        pricing,
        qty,
        time_in_force,
        exit: None,
        spread_seconds: None,
        show_qty: None,
        wait_only: false,
        block: None,
        parent: None,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Fee, Instrument, Order, Status};

    /// Feeds the bot a price a second and returns its orders, oldest first.
    fn run(bot: &mut Bot, engine: &mut Engine, mids: impl IntoIterator<Item = i64>) -> Vec<Order> {
        for mid in mids {
            show(engine, mid, 1_000);
            bot.on_quotes(engine).unwrap();
        }
        let mut orders: Vec<Order> = engine.orders(1).cloned().collect();
        orders.reverse();
        orders
    }

    fn show(engine: &mut Engine, mid: i64, size: Qty) {
        engine
            .update_quote(Quote {
                symbol: "NOVA".into(),
                bid: Price::from_cents(mid - 1),
                ask: Price::from_cents(mid + 1),
                bid_size: size,
                ask_size: size,
            })
            .unwrap();
    }

    fn started() -> (Bot, Engine) {
        let (mut bot, mut engine) = (Bot::default(), Engine::default());
        let nova = Instrument {
            symbol: "NOVA".into(),
            name: "Nova Energy".into(),
            tick: Price::from_cents(1),
            multiplier: 1,
            fee: Fee::Bps(5),
            product: Product::Stock,
        };
        engine.list(nova).unwrap();
        assert_eq!(bot.start(&mut engine), Ok(1));
        (bot, engine)
    }

    #[test]
    fn a_split_does_not_look_like_a_crash() {
        let (mut bot, mut engine) = started();
        run(&mut bot, &mut engine, falling_then_rising());
        let held = |engine: &Engine| engine.account(1).unwrap().position_qty("NOVA");
        let (before, mid) = (held(&engine), engine.quote("NOVA").unwrap().mid().micros() / 10_000);
        assert!(before > 0);
        engine.split("NOVA", 2).unwrap();
        run(&mut bot, &mut engine, (1..=5).map(|n| mid / 2 + n));
        assert_eq!(held(&engine), before * 2);
    }

    fn falling_then_rising() -> impl Iterator<Item = i64> {
        (0..70).map(|n| 100_00 - n * 5).chain((0..60).map(|n| 96_50 + n * 5))
    }

    #[test]
    fn buys_on_an_upturn_protects_it_and_sells_on_the_downturn() {
        let (mut bot, mut engine) = started();
        let orders = run(&mut bot, &mut engine, falling_then_rising());
        assert_eq!(orders.len(), 2);
        assert_eq!((orders[0].request.side, orders[0].status), (Side::Buy, Status::Filled));
        let (qty, stop) = holding(&engine, 1, "NOVA").unwrap().unwrap();
        assert_eq!((orders[1].remaining(), orders[1].stop), (qty, Some(stop)));

        // Small enough steps that the averages cross before the stop order is reached.
        let orders = run(&mut bot, &mut engine, (0..60).map(|n| 99_50 - n * 3));
        assert_eq!(orders.len(), 3);
        assert_eq!(orders[1].status, Status::Canceled);
        assert_eq!((orders[2].request.side, orders[2].status), (Side::Sell, Status::Filled));
        assert_eq!(engine.account(1).unwrap().position_qty("NOVA"), 0);
    }

    #[test]
    fn the_stop_order_sells_when_the_price_crashes() {
        let (mut bot, mut engine) = started();
        run(&mut bot, &mut engine, falling_then_rising());
        let orders = run(&mut bot, &mut engine, [90_00]);
        assert_eq!(orders.len(), 2);
        assert_eq!(orders[1].status, Status::Filled);
        assert!(orders[1].is_triggered());
    }

    #[test]
    fn does_nothing_while_stopped_or_halted() {
        let (mut bot, mut engine) = started();
        bot.stop();
        assert!(run(&mut bot, &mut engine, falling_then_rising()).is_empty());

        let (mut bot, mut engine) = started();
        engine.halt(1, "").unwrap();
        assert!(run(&mut bot, &mut engine, falling_then_rising()).is_empty());
    }

    #[test]
    fn continues_with_the_same_account_and_protects_what_it_holds() {
        let (mut bot, mut engine) = started();
        let orders = run(&mut bot, &mut engine, falling_then_rising());
        engine.cancel(orders[1].id).unwrap();

        let mut restarted = Bot::default();
        assert_eq!(restarted.start(&mut engine), Ok(1));
        let orders = run(&mut restarted, &mut engine, (0..60).map(|n| 99_50 + n));
        assert_eq!(orders.len(), 3);
        assert!(orders[2].stop.is_some() && orders[2].status.is_open());
    }
}
