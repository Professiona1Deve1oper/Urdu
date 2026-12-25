//! How much of an account's money its positions and open orders tie up.
//!
//! What is paid for in full ties up its price and nothing more. Short positions, futures,
//! swaps and currencies tie up margin, and their losses count at once while their gains do not. An order is
//! checked as if it had filled at its worst price.

use super::{Date, Instrument, Money, OptionKind, Position, Price, Product, Qty, Quote, Side};

const SHORT_STOCK_BPS: u32 = 5_000;
const SHORT_BOND_BPS: u32 = 1_000;

/// An instrument with the market data needed to value it.
#[derive(Clone, Copy)]
pub(super) struct Terms<'a> {
    pub instrument: &'a Instrument,
    pub quote: &'a Quote,
    pub underlying: Option<Price>,
    pub date: Date,
}

/// The part of an open order that can still trade, at the worst price it accepts.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pending {
    pub side: Side,
    pub qty: Qty,
    pub price: Price,
    pub fee: Money,
}

impl Terms<'_> {
    /// What the position could be closed for now, with a bond's built-up interest.
    pub fn market_value(&self, qty: i64) -> Money {
        let accrued = self.instrument.accrued(self.date).times(qty);
        self.instrument.value(self.quote.closing_price(qty), qty) + accrued
    }

    pub fn unrealized(&self, position: &Position) -> Money {
        let price = self.quote.closing_price(position.qty);
        self.instrument.value(price, position.qty) - position.cost
    }

    /// The margin that has to be set aside.
    pub fn margin(&self, qty: i64) -> Money {
        let value = self.instrument.value(self.quote.closing_price(qty), qty.abs());
        match &self.instrument.product {
            Product::Future { margin_bps, .. }
            | Product::Fx { margin_bps, .. }
            | Product::Swap { margin_bps, .. } => value.bps(*margin_bps),
            _ if qty >= 0 => Money::ZERO,
            Product::Stock => value.bps(SHORT_STOCK_BPS),
            Product::Bond { .. } => value.bps(SHORT_BOND_BPS),
            // 20% of the underlying less how far it is out of the money, and at least 10%.
            Product::Option { kind, strike, .. } => {
                let spot = self.underlying.unwrap_or(*strike).micros();
                let out_of_money = match kind {
                    OptionKind::Call => (strike.micros() - spot).max(0),
                    OptionKind::Put => (spot - strike.micros()).max(0),
                };
                let per_unit = (spot / 5 - out_of_money).max(spot / 10);
                self.instrument.value(Price::from_micros(per_unit), qty.abs())
                    + Money::from_cents(1)
            }
        }
    }

    /// What a position adds to the money that is free to use. It is zero or negative.
    pub fn effect(&self, position: &Position) -> Money {
        let margin = self.margin(position.qty);
        if self.instrument.is_margined() {
            self.unrealized(position).min(Money::ZERO) - margin
        } else if position.qty < 0 {
            self.market_value(position.qty) - margin
        } else {
            Money::ZERO
        }
    }

    /// The least that this position and its open orders can add to the free money, whichever of
    /// the orders end up filling. Margin only grows with size, so checking the extremes is enough.
    pub fn worst_effect(&self, position: &Position, orders: &[Pending]) -> Money {
        let accrued = self.instrument.accrued(self.date);
        let effect_if = |filled: &[Side]| {
            let mut position = position.clone();
            let mut cash = Money::ZERO;
            for order in orders.iter().filter(|order| filled.contains(&order.side)) {
                cash += position.trade(self.instrument, order.side, order.qty, order.price);
                cash -= accrued.times(order.qty as i64 * order.side.sign()) + order.fee;
            }
            cash + self.effect(&position)
        };
        [&[][..], &[Side::Buy], &[Side::Sell], &[Side::Buy, Side::Sell]]
            .into_iter()
            .map(effect_if)
            .min()
            .expect("there are four cases")
    }
}
