//! Lets the trading bot loose on many simulated markets and sums up how it did.
//!
//! Each market always has the same prices, so after changing the bot you can compare the results.
//!
//!     cargo run --release --example try_bot
//!     cargo run --release --example try_bot -- 100 2      (100 markets of 2 hours)

use std::{
    env,
    sync::atomic::{AtomicU64, Ordering},
    thread,
};

use urdu::{bot::Bot, domain::*, market};

struct Run {
    profit: f64,
    fees: f64,
    orders: usize,
}

fn run(seed: u64, hours: u64) -> Result<Run, Error> {
    fastrand::seed(seed);
    let mut engine = Engine::default();
    market::list_products(&mut engine)?;
    let mut bot = Bot::default();
    let account = bot.start(&mut engine)?;
    for second in 0..hours * 3_600 {
        engine.set_time(second * 1_000);
        market::tick(&mut engine);
        bot.on_quotes(&mut engine)?;
        engine.take_unsaved();
    }
    let summary = engine.summary(account)?;
    let percent =
        |amount: Money| amount.cents() as f64 / summary.account.deposited.cents() as f64 * 100.0;
    Ok(Run {
        profit: percent(summary.equity - summary.account.deposited),
        fees: percent(summary.account.fees),
        orders: engine.orders(account).len(),
    })
}

fn main() {
    let setting = |place, usual| env::args().nth(place).map_or(Ok(usual), |text| text.parse());
    let (Ok(markets), Ok(hours)) = (setting(1, 40), setting(2, 4)) else {
        eprintln!("usage: try_bot [markets] [hours]");
        std::process::exit(2);
    };
    let (markets, hours): (u64, u64) = (markets.max(1), hours.max(1));

    let next = AtomicU64::new(0);
    let work = || {
        let mut runs = Vec::new();
        loop {
            let seed = next.fetch_add(1, Ordering::Relaxed);
            if seed >= markets {
                return runs;
            }
            runs.push(run(seed, hours).expect("the bot only places valid orders"));
        }
    };
    let threads = thread::available_parallelism().map_or(1, |count| count.get());
    let mut runs: Vec<Run> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        workers.into_iter().flat_map(|worker| worker.join().expect("no run panics")).collect()
    });
    runs.sort_by(|a, b| a.profit.total_cmp(&b.profit));

    let count = runs.len() as f64;
    let average = |of: fn(&Run) -> f64| runs.iter().map(of).sum::<f64>() / count;
    let mean = average(|run| run.profit);
    let spread = (runs.iter().map(|run| (run.profit - mean).powi(2)).sum::<f64>() / count).sqrt();
    println!("{markets} markets of {hours} hours");
    println!("Made money in    {}", runs.iter().filter(|run| run.profit > 0.0).count());
    println!("Average result   {mean:+.2}%");
    println!("Worst and best   {:+.2}% and {:+.2}%", runs[0].profit, runs[runs.len() - 1].profit);
    println!("Paid in fees     {:.2}%", average(|run| run.fees));
    println!("Orders           {:.0}", average(|run| run.orders as f64));
    println!("Luck             give or take {:.2}% on the average", 2.0 * spread / count.sqrt());
}
