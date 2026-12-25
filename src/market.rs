//! A simulated market. The companies are made up, and prices wander at random.

use std::time::Duration;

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

pub async fn run(desk: Desk, bot: SharedBot, every: Duration) {
    let mut timer = tokio::time::interval(every);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let bot = bot.clone();
        let next = desk.call(move |engine| {
            tick(engine);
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
