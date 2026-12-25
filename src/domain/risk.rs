//! Pre-trade risk: the checks every order must pass before it reaches the market.

use thiserror::Error;

use super::{Account, Money, Order, Price, Pricing, Qty, Quote, Side, order::is_past_stop};

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum Rejection {
    #[error("trading is halted on this account: {0}")]
    Halted(String),
    #[error("quantity {qty} is over the order limit of {limit} shares")]
    OrderQty { qty: Qty, limit: Qty },
    #[error("order value {value} is over the limit of {limit}")]
    OrderValue { value: Money, limit: Money },
    #[error("limit price {price} is too far from the {basis} price of {reference}")]
    PriceBand { price: Price, basis: &'static str, reference: Price },
    #[error("the market price of {market} is already past the stop price of {stop}")]
    StopPassed { stop: Price, market: Price },
    #[error("this could take the position to {position} shares, over the limit of {limit}")]
    PositionLimit { position: Qty, limit: Qty },
    #[error("not enough cash: this needs {needed} and {available} is available")]
    Cash { needed: Money, available: Money },
    #[error("not enough shares: this sells {qty} and {available} are available")]
    Shares { qty: Qty, available: Qty },
}

/// What the account's other open orders have already claimed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Reserved {
    pub cash: Money,
    /// Shares of this order's symbol in open buys and in open sells.
    pub buying: Qty,
    pub selling: Qty,
}

/// Checks `order` as if it had the given quantity and pricing, so amendments use the same rules.
pub(super) fn check(
    account: &Account,
    reserved: Reserved,
    quote: &Quote,
    order: &Order,
    qty: Qty,
    pricing: Pricing,
) -> Result<(), Rejection> {
    let limits = &account.limits;
    let side = order.request.side;
    let market = quote.price_for(side);
    // The worst price it can trade at, and the price it will be compared with.
    let (price, basis, reference) = match pricing {
        Pricing::Market => (market, "market", market),
        Pricing::Limit(limit) => (limit, "market", market),
        Pricing::Stop { stop, limit } => (limit.unwrap_or(stop), "stop", stop),
    };

    if let Some(reason) = &account.halted {
        return Err(Rejection::Halted(reason.clone()));
    }
    if qty > limits.max_order_qty {
        return Err(Rejection::OrderQty { qty, limit: limits.max_order_qty });
    }
    // A sell limit below the bid still trades at the bid, so value it at the better price.
    let value = match side {
        Side::Buy => price,
        Side::Sell => price.max(market),
    }
    .notional(qty);
    if value > limits.max_order_value {
        return Err(Rejection::OrderValue { value, limit: limits.max_order_value });
    }
    if is_outside_band(side, price, reference, limits.price_band_bps) {
        return Err(Rejection::PriceBand { price, basis, reference });
    }
    // It would trade at once, which is not what anyone placing a stop order expects.
    if let Some(stop) = pricing.stop().filter(|&stop| is_past_stop(side, stop, market)) {
        return Err(Rejection::StopPassed { stop, market });
    }

    let open_qty = qty - order.filled;
    let held = account.position_qty(&order.request.symbol);
    match side {
        Side::Buy => {
            let position = held + reserved.buying + open_qty;
            if position > limits.max_position {
                return Err(Rejection::PositionLimit { position, limit: limits.max_position });
            }
            let needed = order.cash_needed(qty, price, limits.fee_bps);
            let available = account.cash - reserved.cash;
            if needed > available {
                return Err(Rejection::Cash { needed, available });
            }
        }
        Side::Sell => {
            let available = held - reserved.selling;
            if open_qty > available {
                return Err(Rejection::Shares { qty: open_qty, available });
            }
        }
    }
    Ok(())
}

/// Only the dangerous direction counts: paying far too much, or selling far too cheaply.
/// A buy far below the market is harmless, it just waits.
fn is_outside_band(side: Side, price: Price, market: Price, band_bps: u32) -> bool {
    let (price, market) = (i128::from(price.cents()), i128::from(market.cents()));
    let band = i128::from(band_bps);
    match side {
        Side::Buy => price * 10_000 > market * (10_000 + band),
        Side::Sell => price * 10_000 < market * (10_000 - band),
    }
}
