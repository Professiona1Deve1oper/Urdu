//! A simulated market. The companies are made up, and prices wander at random.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Serialize;

use crate::{
    bot::SharedBot,
    desk::{Desk, Stopped},
    domain::{Engine, Price, Quote},
};

const LISTINGS: [(&str, &str, i64); 6] = [
    ("ATLS", "Atlas Freight", 84_20),
    ("HELX", "Helix Bio", 41_75),
    ("NOVA", "Nova Energy", 187_40),
    ("ORBT", "Orbit Networks", 312_10),
    ("QNTM", "Quantum Foundry", 128_55),
    ("VRDE", "Verde Foods", 23_60),
];

/// How many prices to remember for charts: 15 minutes, at one a second.
const REMEMBERED: usize = 900;

/// Recent prices, for charts. They are not saved, so charts start empty after a restart.
#[derive(Debug, Default)]
pub struct History {
    points: HashMap<String, VecDeque<Point>>,
}

/// Only ever locked on the engine thread, so nothing waits for it.
pub type SharedHistory = Arc<Mutex<History>>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Point {
    pub at: u64,
    /// Midway between the bid and the ask.
    pub price: Price,
}

impl History {
    pub fn record(&mut self, engine: &Engine) {
        for quote in engine.quotes() {
            let points = self.points.entry(quote.symbol.clone()).or_default();
            let price = Price::from_cents((quote.bid.cents() + quote.ask.cents()) / 2);
            points.push_back(Point { at: engine.time(), price });
            if points.len() > REMEMBERED {
                points.pop_front();
            }
        }
    }

    /// The prices of one symbol, oldest first.
    pub fn points(&self, symbol: &str) -> Vec<Point> {
        self.points.get(symbol).into_iter().flatten().copied().collect()
    }
}

fn quote_around(symbol: &str, name: &str, mid: i64) -> Quote {
    let half_spread = (mid / 5_000).max(1);
    let size = || fastrand::u64(1..=10) * 100;
    Quote {
        symbol: symbol.to_owned(),
        name: name.to_owned(),
        bid: Price::from_cents(mid - half_spread),
        ask: Price::from_cents(mid + half_spread),
        bid_size: size(),
        ask_size: size(),
    }
}

/// Lists any company that is not trading yet.
pub fn list_companies(engine: &mut Engine) {
    for (symbol, name, price) in LISTINGS {
        if !engine.quotes().any(|quote| quote.symbol == symbol) {
            engine
                .update_quote(quote_around(symbol, name, price))
                .expect("listing prices are valid");
        }
    }
}

/// Moves every price by up to 0.15% and puts new shares on offer.
pub fn tick(engine: &mut Engine) {
    let quotes: Vec<Quote> = engine.quotes().cloned().collect();
    for quote in quotes {
        let mid = (quote.bid.cents() + quote.ask.cents()) / 2;
        let step = (mid * 15 / 10_000).max(1);
        let mid = (mid + fastrand::i64(-step..=step)).clamp(1_00, 10_000_00);
        engine
            .update_quote(quote_around(&quote.symbol, &quote.name, mid))
            .expect("simulated prices are valid");
    }
}

pub async fn run(desk: Desk, bot: SharedBot, history: SharedHistory, every: Duration) {
    let mut timer = tokio::time::interval(every);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let (bot, history) = (bot.clone(), history.clone());
        let next = desk.call(move |engine| {
            tick(engine);
            history.lock().expect("the history never panics").record(engine);
            let mut bot = bot.lock().expect("the bot never panics");
            if let Err(error) = bot.on_quotes(engine) {
                eprintln!("the trading bot was stopped: {error}");
                bot.stop();
            }
        });
        if let Err(Stopped) = next.await {
            return;
        }
    }
}
