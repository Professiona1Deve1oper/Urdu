//! Keeps accounts independent of a stock (delta hedging).
//!
//! An option gains and loses like some number of shares, and that number changes whenever the
//! stock moves. Selling that many shares cancels it out, until the next move.

use crate::{
    domain::{AccountId, Engine},
    scenario::Portfolio,
};

/// Trades for every hedge that is too far off. Call it once all prices are up to date.
pub fn run(engine: &mut Engine) {
    let mut accounts: Vec<AccountId> = engine
        .hedges(None)
        .filter(|hedge| hedge.stopped.is_none())
        .map(|hedge| hedge.account)
        .collect();
    accounts.dedup();
    for account in accounts {
        let Ok(portfolio) = Portfolio::of(engine, account) else { continue };
        let exposures = portfolio.exposures();
        let off = |symbol: &str| {
            let exposure = exposures.iter().find(|exposure| exposure.symbol == symbol);
            exposure.map_or(0, |exposure| exposure.shares.round() as i64)
        };
        let trades: Vec<(String, i64)> = engine
            .hedges(Some(account))
            .map(|hedge| (hedge, off(&hedge.symbol)))
            .filter(|(hedge, off)| off.unsigned_abs() >= hedge.band)
            .map(|(hedge, off)| (hedge.symbol.clone(), -off))
            .collect();
        for (symbol, change) in trades {
            engine.trade_hedge(account, &symbol, change);
        }
    }
}
