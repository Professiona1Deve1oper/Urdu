//! Block orders: one order for several accounts, which share every trade fairly.
//!
//! Someone who manages money for others may not let one account buy cheaply and the next one pay
//! more. So a block trades as one, and each trade is split in proportion to what everyone asked for.

use super::{
    AccountId, Engine, Error, Order, OrderId, OrderRequest, Price, Pricing, Qty,
    book::How,
    engine::{conflict, invalid},
};

const MAX_SHARES: usize = 20;

impl Engine {
    /// Places one order for several accounts, each with its own quantity. Either all of them get
    /// in or none. `request` describes the order; its account and quantity are not used.
    pub fn place_block(
        &mut self,
        request: &OrderRequest,
        shares: &[(AccountId, Qty)],
    ) -> Result<Vec<OrderId>, Error> {
        if !(2..=MAX_SHARES).contains(&shares.len()) {
            return invalid(format!("a block is for 2 to {MAX_SHARES} accounts"));
        }
        let mut accounts: Vec<AccountId> = shares.iter().map(|(account, _)| *account).collect();
        accounts.sort();
        accounts.dedup();
        if accounts.len() != shares.len() {
            return invalid("each account can only be in a block once");
        }
        let is_plain = matches!(request.pricing, Pricing::Market | Pricing::Limit(_))
            && request.exit.is_none()
            && request.spread_seconds.is_none()
            && request.show_qty.is_none()
            && !request.wait_only;
        if !is_plain {
            return invalid("a block can only be a plain market or limit order");
        }

        let first = self.next_order_id();
        let share = |&(account, qty): &(AccountId, Qty)| OrderRequest {
            account,
            qty,
            block: Some(first),
            ..request.clone()
        };
        let requests: Vec<OrderRequest> = shares.iter().map(share).collect();
        let placed: Vec<&Order> = requests
            .iter()
            .filter_map(|new| self.order_by_client_id(new.account, &new.client_order_id))
            .map(|id| &self.orders[&id])
            .collect();
        if !placed.is_empty() {
            // The same block again, if every order is there and nothing but its number differs.
            let block = placed[0].request.block;
            let is_same = block.is_some_and(|block| self.blocks[&block].len() == shares.len())
                && placed.len() == requests.len()
                && placed
                    .iter()
                    .zip(&requests)
                    .all(|(old, new)| old.request == OrderRequest { block, ..new.clone() });
            return match is_same {
                true => Ok(placed.iter().map(|order| order.id).collect()),
                false => conflict("this client_order_id was already used for a different order"),
            };
        }

        for (id, request) in (first..).zip(&requests) {
            self.validate(request)?;
            self.enforce_loss_limit(request.account);
            let order = Order::new(id, request.clone());
            if let Err(rejection) = self.check(&order, request.qty, request.pricing) {
                let name = &self.accounts[&request.account].name;
                return conflict(format!("nothing was placed, because of {name}: {rejection}"));
            }
        }
        let ids: Vec<OrderId> = (first..).take(requests.len()).collect();
        for (id, request) in ids.iter().zip(requests) {
            self.accept(*id, request);
        }
        self.trade(first);
        Ok(ids)
    }

    /// The open orders that trade as one with this order, itself included.
    pub(super) fn partners(&self, order: &Order) -> Vec<OrderId> {
        let block = order.request.block.and_then(|block| self.blocks.get(&block));
        let ids = block.map_or(std::slice::from_ref(&order.id), Vec::as_slice);
        ids.iter().copied().filter(|id| self.orders[id].status.is_open()).collect()
    }

    /// What is left of an order and all that trade as one with it.
    pub(super) fn left_of_block(&self, order: &Order) -> Qty {
        self.partners(order).iter().map(|id| self.orders[id].remaining()).sum()
    }

    /// Records one side of a trade, split between the orders of a block.
    pub(super) fn fill(
        &mut self,
        id: OrderId,
        qty: Qty,
        price: Price,
        with: Option<OrderId>,
        how: How,
    ) {
        let partners = self.partners(&self.orders[&id]);
        let asked: Vec<_> = partners.iter().map(|id| &self.orders[id]).map(asked).collect();
        for (id, qty) in partners.into_iter().zip(split(qty, &asked)) {
            if qty > 0 {
                self.fill_one(id, qty, price, with, how);
            }
        }
    }
}

fn asked(order: &Order) -> (Qty, Qty) {
    (order.qty, order.filled)
}

/// Splits a trade between orders that asked for some quantity and already have a part of it. In the
/// end everyone has the same share of what they asked for, give or take a unit or two.
fn split(traded: Qty, orders: &[(Qty, Qty)]) -> Vec<Qty> {
    let asked: i128 = orders.iter().map(|(asked, _)| i128::from(*asked)).sum();
    let traded_in_all: i128 =
        i128::from(traded) + orders.iter().map(|(_, has)| i128::from(*has)).sum::<i128>();
    let mut left = traded;
    let mut parts = Vec::new();
    for (wants, has) in orders {
        // Whole units first, rounded down.
        let fair = (i128::from(*wants) * traded_in_all / asked) as Qty;
        let part = fair.saturating_sub(*has).min(left);
        left -= part;
        parts.push(part);
    }
    // What rounding left over goes, one by one, to whoever is furthest behind.
    while left > 0 {
        let behind = |n: usize| {
            let (wants, has) = (i128::from(orders[n].0), i128::from(orders[n].1 + parts[n]));
            (has < wants).then_some((wants * traded_in_all - has * asked, std::cmp::Reverse(n)))
        };
        let Some((_, std::cmp::Reverse(next))) = (0..orders.len()).filter_map(behind).max() else {
            break;
        };
        parts[next] += 1;
        left -= 1;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_gets_the_same_share_of_what_they_asked_for() {
        assert_eq!(split(100, &[(100, 0), (300, 0)]), [25, 75]);
        assert_eq!(split(1, &[(100, 0), (300, 0)]), [0, 1]);
        assert_eq!(split(2, &[(10, 0), (10, 0), (10, 0)]), [1, 1, 0]);
        // Whoever got less last time goes first.
        assert_eq!(split(1, &[(10, 1), (10, 1), (10, 0)]), [0, 0, 1]);
        assert_eq!(split(400, &[(100, 0), (300, 0)]), [100, 300]);
    }

    #[test]
    fn many_small_trades_stay_fair() {
        for seed in 0..200 {
            fastrand::seed(seed);
            let mut orders: Vec<(Qty, Qty)> =
                (0..fastrand::usize(2..=20)).map(|_| (fastrand::u64(1..=500), 0)).collect();
            let asked: Qty = orders.iter().map(|order| order.0).sum();
            let mut traded = 0;
            while traded < asked {
                let now = fastrand::u64(1..=(asked - traded).min(60));
                let parts = split(now, &orders);
                assert_eq!(parts.iter().sum::<Qty>(), now);
                traded += now;
                for ((wants, has), part) in orders.iter_mut().zip(parts) {
                    *has += part;
                    let fair = *wants as f64 * traded as f64 / asked as f64;
                    assert!(*has <= *wants && (*has as f64 - fair).abs() < 2.0, "seed {seed}");
                }
            }
        }
    }
}
