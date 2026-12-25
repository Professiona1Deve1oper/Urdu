//! Options that are sold short need less margin when something else pays for their losses.
//!
//! * A short call is covered by shares: whatever they rise by pays for the call.
//! * A short option is covered by a bought one of the same kind and expiry. The most the pair can
//!   lose is the distance between their strike prices.
//!
//! Anything with an open order that could take the pair apart does not count as a hedge.

use std::collections::BTreeMap;

use super::{
    Account, Date, Engine, Money, OptionKind, OrderId, Position, Price, Product, Qty, Side,
    margin::{Pending, Terms},
};

/// What hedges save an account.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Relief {
    /// How much more money is free.
    pub funds: Money,
    /// How much less of it is margin. The rest is what buying the options back would cost.
    pub margin: Money,
}

/// An option position, or the part of it that no open order can close.
struct Leg<'a> {
    terms: Terms<'a>,
    underlying: &'a str,
    kind: OptionKind,
    strike: Price,
    expiry: Date,
    qty: Qty,
}

impl Engine {
    /// What an account saves thanks to its hedges.
    pub(super) fn hedge_relief(
        &self,
        account: &Account,
        except: Option<OrderId>,
        extra: Option<(&str, Pending)>,
    ) -> Relief {
        let steady = |symbol: &str, qty: i64| -> Qty {
            let closing = if qty > 0 { Side::Sell } else { Side::Buy };
            let open = self.open_qty(account.id, symbol, closing, except)
                + extra
                    .filter(|(other, order)| *other == symbol && order.side == closing)
                    .map_or(0, |(_, order)| order.qty);
            qty.unsigned_abs().saturating_sub(open)
        };
        let (mut long, mut short) = (Vec::new(), Vec::new());
        for (symbol, position) in &account.positions {
            let Some(terms) = self.terms(symbol).filter(|_| position.qty != 0) else {
                continue;
            };
            if let Product::Option { underlying, kind, strike, expiry } = &terms.instrument.product
            {
                let qty = steady(symbol, position.qty);
                let (kind, strike, expiry) = (*kind, *strike, *expiry);
                let leg = Leg { terms, underlying, kind, strike, expiry, qty };
                if position.qty > 0 { long.push(leg) } else { short.push(leg) }
            }
        }

        let mut shares: BTreeMap<&str, Qty> = BTreeMap::new();
        let mut relief = Relief::default();
        for leg in &short {
            let needed = |qty: Qty| -> Money {
                -leg.terms.effect(&Position { qty: -(qty as i64), ..Position::default() })
            };
            let multiplier = leg.terms.instrument.multiplier;
            let (mut covered, mut worst_loss) = (0, Money::ZERO);
            if leg.kind == OptionKind::Call {
                let free = shares.entry(leg.underlying).or_insert_with(|| {
                    steady(leg.underlying, account.position_qty(leg.underlying).max(0))
                });
                covered = leg.qty.min(*free / multiplier);
                *free -= covered * multiplier;
            }
            // The closest strike price protects best.
            let gap = |other: &Leg| {
                let gap = other.strike.micros() - leg.strike.micros();
                Price::from_micros(if leg.kind == OptionKind::Call { gap } else { -gap }.max(0))
            };
            let mut partners: Vec<&mut Leg> = long
                .iter_mut()
                .filter(|other| {
                    (other.underlying, other.kind, other.expiry)
                        == (leg.underlying, leg.kind, leg.expiry)
                })
                .collect();
            partners.sort_by_key(|other| gap(other));
            for partner in partners {
                let qty = partner.qty.min(leg.qty - covered);
                let loss = leg.terms.instrument.value(gap(partner), qty as i64);
                if qty > 0 && loss < needed(qty) {
                    partner.qty -= qty;
                    covered += qty;
                    worst_loss += loss;
                }
            }
            let held = account.position_qty(&leg.terms.instrument.symbol).unsigned_abs();
            let saved = needed(held) - needed(held - covered) - worst_loss;
            let bought_back = leg.terms.market_value(-(covered as i64)).abs();
            relief.funds += saved.max(Money::ZERO);
            relief.margin += (saved - bought_back.min(saved)).max(Money::ZERO);
        }
        relief
    }
}
