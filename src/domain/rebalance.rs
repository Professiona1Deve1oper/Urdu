//! Rebalancing: the orders that bring an account to the share of each stock it wants to have.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{
    AccountId, Engine, Error, Money, OrderId, OrderRequest, Price, Pricing, Product, Qty, Side,
    TimeInForce,
    engine::{conflict, invalid, validate_client_id},
};

/// How far past the market price its orders go, so that they still trade when the price moves a
/// little before enough shares were on offer.
const ROOM_BPS: i64 = 50;
/// A change worth less than this part of the account is not worth its fees.
const SMALLEST_BPS: i64 = 10;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    pub symbol: String,
    /// The part of the account's value that is in this stock now, in percent.
    pub now_pct: f64,
    pub target_pct: u32,
    pub held: i64,
    /// How many to buy, or to sell if negative.
    pub change: i64,
    /// About what that costs, or brings in if negative.
    pub value: Money,
}

impl Engine {
    /// What has to change to have `targets` percent of the account's value in each stock. Stocks
    /// that are not mentioned stay as they are.
    pub fn plan_rebalance(
        &self,
        account: AccountId,
        targets: &BTreeMap<String, u32>,
    ) -> Result<Vec<Change>, Error> {
        let summary = self.summary(account)?;
        let equity = summary.equity;
        if equity <= Money::ZERO {
            return invalid("the account has no money to divide");
        }
        if targets.values().map(|pct| u64::from(*pct)).sum::<u64>() > 100 {
            return invalid("the parts add up to more than 100 percent");
        }
        let plan = |(symbol, &target_pct): (&String, &u32)| {
            let instrument = self.instruments.get(symbol).filter(|_| self.is_listed(symbol));
            let (Some(instrument), Some(quote)) = (instrument, self.quotes.get(symbol)) else {
                return Err(Error::NotFound("stock"));
            };
            if instrument.product != Product::Stock {
                return Err(Error::NotFound("stock"));
            }
            let (price, held) = (quote.mid(), summary.account.position_qty(symbol));
            // In cents times percent on one side, and micros on the other.
            let wanted = i128::from(equity.cents()) * i128::from(target_pct) * 100
                / i128::from(price.micros());
            let change = i64::try_from(wanted).unwrap_or(i64::MAX).saturating_sub(held);
            let value = instrument.value(price, change);
            let is_small = value.abs().cents() < equity.cents() / 10_000 * SMALLEST_BPS;
            let change = if is_small && target_pct > 0 { 0 } else { change };
            let now = instrument.value(price, held).cents() as f64 / equity.cents() as f64;
            Ok(Change {
                symbol: symbol.clone(),
                now_pct: now * 100.0,
                target_pct,
                held,
                change,
                value: instrument.value(price, change),
            })
        };
        targets.iter().map(plan).collect()
    }

    /// Places the orders of such a plan, for the rest of the day. Sales come first, because they
    /// bring in the money for the rest. An order can still be rejected like any other. Asking
    /// again with the same reference returns the same orders.
    pub fn rebalance(
        &mut self,
        account: AccountId,
        client_order_id: &str,
        targets: &BTreeMap<String, u32>,
    ) -> Result<Vec<OrderId>, Error> {
        validate_client_id(client_order_id)?;
        let mut changes = self.plan_rebalance(account, targets)?;
        let reference = |symbol: &str| format!("{client_order_id}-{symbol}");
        let mut placed: Vec<OrderId> = targets
            .keys()
            .filter_map(|symbol| self.order_by_client_id(account, &reference(symbol)))
            .collect();
        placed.sort();
        if !placed.is_empty() {
            return Ok(placed);
        }
        // Those shares are on their way already, and would be bought or sold a second time.
        for id in self.open_orders(account) {
            let order = &self.orders[&id];
            if targets.contains_key(&order.request.symbol) && !order.is_exit() {
                let symbol = &order.request.symbol;
                return conflict(format!("there is an open order for {symbol}. Cancel it first"));
            }
        }
        changes.retain(|change| change.change != 0);
        if changes.is_empty() {
            return conflict("everything is where it should be already");
        }
        changes.sort_by_key(|change| change.change > 0);
        let request = |Change { symbol, change, .. }: &Change| {
            let side = if *change > 0 { Side::Buy } else { Side::Sell };
            OrderRequest {
                account,
                client_order_id: reference(symbol),
                symbol: symbol.clone(),
                side,
                pricing: Pricing::Limit(self.near(symbol, side)),
                qty: change.unsigned_abs(),
                time_in_force: TimeInForce::Day,
                exit: None,
                spread_seconds: None,
                show_qty: None,
                wait_only: false,
                block: None,
                parent: None,
            }
        };
        let requests: Vec<OrderRequest> = changes.iter().map(request).collect();
        for request in &requests {
            self.validate(request)?;
        }
        let mut orders = Vec::new();
        for mut request in requests {
            // Sales that have not found enough buyers yet, and fees, can leave too little money.
            // If there is not enough for a single share, the order says so when it is rejected.
            let held = self.accounts[&account].position_qty(&request.symbol);
            if request.side == Side::Buy && held >= 0 {
                request.qty = request.qty.min(self.affordable(&request)).max(1);
            }
            orders.push(self.place(request)?.0);
        }
        Ok(orders)
    }

    /// How many the account has the money for, at the limit price and with fees.
    fn affordable(&self, request: &OrderRequest) -> Qty {
        let instrument = &self.instruments[&request.symbol];
        let funds = self.funds(&self.accounts[&request.account], None, None).max(Money::ZERO);
        let limit = request.pricing.limit().expect("rebalancing uses limits");
        let shares = |money: Money| {
            let shares = i128::from(money.cents()) * 10_000 / i128::from(limit.micros());
            Qty::try_from(shares).unwrap_or(0)
        };
        let most = shares(funds);
        let fee = instrument.fee.total(instrument.value(limit, most as i64), most);
        shares(funds - fee)
    }

    /// A limit just past the market price.
    fn near(&self, symbol: &str, side: Side) -> Price {
        let (price, tick) =
            (self.quotes[symbol].price_for(side).micros(), self.instruments[symbol].tick.micros());
        let steps = (price * ROOM_BPS / 10_000 / tick).max(1) * side.sign();
        Price::from_micros((price + steps * tick).max(tick))
    }
}
