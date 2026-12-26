//! Pre-trade risk: the checks every order must pass before it reaches the market.

use thiserror::Error;

use super::{
    Account, Instrument, Money, Order, Price, Pricing, Product, Qty, Quote, Side,
    order::is_past_stop,
};

/// Options are cheap and move a lot, so their limit prices get more room.
const OPTION_BAND_BPS: u32 = 5_000;
/// However low the price is, a limit can always be this many ticks past the market.
const FREE_TICKS: i64 = 10;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum Rejection {
    #[error("trading is halted on this account: {0}")]
    Halted(String),
    #[error(
        "trading is stopped for today: {0}. Only orders that close a position at once are allowed"
    )]
    Stopped(String),
    #[error("quantity {qty} is over the order limit of {limit}")]
    OrderQty { qty: Qty, limit: Qty },
    #[error("order value {value} is over the limit of {limit}")]
    OrderValue { value: Money, limit: Money },
    #[error("limit price {price} is too far from the {basis} price of {reference}")]
    PriceBand { price: Price, basis: &'static str, reference: Price },
    #[error("the market price of {market} is already past the stop price of {stop}")]
    StopPassed { stop: Price, market: Price },
    #[error("this could take the position to {position}, over the limit of {limit}")]
    PositionLimit { position: i64, limit: Qty },
    #[error("this account may not trade {0}, only close what it has")]
    Banned(String),
    #[error(
        "this could put {value} into {symbol}, over the limit of {limit}, {pct}% of the account"
    )]
    Share { symbol: String, value: Money, limit: Money, pct: u32 },
    #[error("not enough funds: this needs {needed} and {available} is available")]
    Funds { needed: Money, available: Money },
    #[error("not enough to sell: this sells {qty} and {available} are available")]
    Holding { qty: Qty, available: i64 },
    #[error("an exit closes a position: this closes {qty} and {available} can be closed")]
    Exit { qty: Qty, available: i64 },
    #[error("this order may only wait, but it would trade at {price} straight away")]
    WouldTrade { price: Price },
    #[error("borrowing is limited to 3 times what the account is worth, {limit}")]
    Leverage { limit: Money },
}

/// What the account has, not counting the order being checked.
pub(super) struct Standing<'a> {
    pub account: &'a Account,
    pub instrument: &'a Instrument,
    pub quote: &'a Quote,
    /// Units of this instrument in open buys and in open sells.
    pub buying: Qty,
    pub selling: Qty,
    /// Bonds that back a repo.
    pub pledged: Qty,
    /// Free money before this order, and what would be left if it filled at its worst price.
    pub funds: Money,
    /// What the account is worth, if there is a rule that needs it.
    pub equity: Option<Money>,
    pub funds_after: Money,
}

/// Checks `order` as if it had the given quantity and pricing, so amendments use the same rules.
pub(super) fn check(
    standing: &Standing,
    order: &Order,
    qty: Qty,
    pricing: Pricing,
) -> Result<(), Rejection> {
    let Standing { account, instrument, quote, .. } = standing;
    let limits = &account.limits;
    let side = order.request.side;
    let market = quote.price_for(side);
    // The worst price it can trade at, and the price it will be compared with.
    let (price, basis, reference) = match pricing {
        Pricing::Market => (market, "market", market),
        Pricing::Limit(limit) => (limit, "market", market),
        Pricing::Stop { stop, limit } => (limit.unwrap_or(stop), "stop", stop),
        Pricing::Exit(exit) => {
            let price = exit.stop.or(exit.target).unwrap_or(market);
            (price, "exit", price)
        }
    };

    if let Some(reason) = &account.halted {
        return Err(Rejection::Halted(reason.clone()));
    }
    if let Some(reason) = &account.stopped
        && !closes_at_once(account, order, qty)
    {
        return Err(Rejection::Stopped(reason.clone()));
    }
    if limits.banned.contains(instrument.root()) && !closes_at_once(account, order, qty) {
        return Err(Rejection::Banned(instrument.root().to_owned()));
    }
    if qty > limits.max_order_qty {
        return Err(Rejection::OrderQty { qty, limit: limits.max_order_qty });
    }
    // A sell limit below the bid still trades at the bid, so value it at the better price.
    let value_price = match side {
        Side::Buy => price,
        Side::Sell => price.max(market),
    };
    let value = instrument.value(value_price, qty as i64);
    if value > limits.max_order_value {
        return Err(Rejection::OrderValue { value, limit: limits.max_order_value });
    }
    let band = match instrument.product {
        Product::Option { .. } => limits.price_band_bps.max(OPTION_BAND_BPS),
        _ => limits.price_band_bps,
    };
    if is_outside_band(side, price, reference, instrument.tick, band) {
        return Err(Rejection::PriceBand { price, basis, reference });
    }
    // It would trade at once, which is not what anyone placing a stop order expects.
    if let Some(stop) = pricing.stop().filter(|&stop| is_past_stop(side, stop, market)) {
        return Err(Rejection::StopPassed { stop, market });
    }

    let open_qty = qty - order.filled;
    let held = account.position_qty(&instrument.symbol);
    // An exit gets smaller on its own if the position does, so all it needs is a position.
    if order.is_exit() {
        let reserved = match side {
            Side::Buy => standing.buying,
            Side::Sell => standing.selling + standing.pledged,
        };
        let available = -held * side.sign() - reserved as i64;
        if open_qty as i64 > available {
            return Err(Rejection::Exit { qty: open_qty, available: available.max(0) });
        }
        return Ok(());
    }
    // Bonds would have to be borrowed before selling them short, which is not supported.
    let is_bond = matches!(instrument.product, Product::Bond { .. });
    if side == Side::Sell && (is_bond || !limits.short_selling) {
        let available = held - (standing.selling + standing.pledged) as i64;
        if open_qty as i64 > available {
            return Err(Rejection::Holding { qty: open_qty, available: available.max(0) });
        }
    }
    let position = match side {
        Side::Buy => held + (standing.buying + open_qty) as i64,
        Side::Sell => held - (standing.selling + open_qty) as i64,
    };
    // An order that only reduces a position is always fine.
    let grows = position.abs() > held.abs() || position.signum() == -held.signum();
    if grows && position.unsigned_abs() > limits.max_position {
        return Err(Rejection::PositionLimit { position, limit: limits.max_position });
    }
    // What it earns and loses with options and futures is not a share of the account.
    let is_owned = matches!(instrument.product, Product::Stock | Product::Bond { .. });
    if let (true, true, Some(pct), Some(equity)) =
        (grows, is_owned, limits.max_share_pct, standing.equity)
    {
        let limit = equity.max(Money::ZERO).prorate(pct.into(), 100);
        let value = instrument.value(value_price, position.abs());
        if value > limit {
            return Err(Rejection::Share { symbol: instrument.symbol.clone(), value, limit, pct });
        }
    }
    // The same goes for money: an order that frees some is fine even if there is too little.
    let (available, after) = (standing.funds, standing.funds_after);
    if after < Money::ZERO && after < available {
        return Err(Rejection::Funds { needed: available - after, available });
    }
    Ok(())
}

/// An order that waits could fill after something else closed the position, and open a new one.
/// Exits cannot do that, because they shrink with the position.
fn closes_at_once(account: &Account, order: &Order, qty: Qty) -> bool {
    let held = account.position_qty(&order.request.symbol) * -order.request.side.sign();
    order.is_exit() || order.request.time_in_force.is_immediate() && qty as i64 <= held
}

/// Only the dangerous direction counts: paying far too much, or selling far too cheaply.
/// A buy far below the market is harmless, it just waits.
fn is_outside_band(side: Side, price: Price, reference: Price, tick: Price, band_bps: u32) -> bool {
    let past = (price.micros() - reference.micros()) * side.sign();
    let band = (i128::from(reference.micros()) * i128::from(band_bps) / 10_000) as i64;
    past > band.max(FREE_TICKS * tick.micros())
}
