//! Using options before their last day.
//!
//! Whoever bought an option may use it at any time, and is paid what it is worth on the spot.
//! Whoever sold it has no say: when the holders use it, they have to pay.

use super::{AccountId, Engine, Error, Event, Money, Price, Product, Qty, Side, engine::conflict};

impl Engine {
    /// What using an option pays right now, for each share.
    pub fn worth_now(&self, symbol: &str) -> Option<Price> {
        let is_option = |product: &Product| matches!(product, Product::Option { .. });
        let instrument = self.instruments.get(symbol).filter(|_| self.is_listed(symbol))?;
        is_option(&instrument.product).then(|| self.final_price(symbol))
    }

    /// Uses options that an account holds.
    pub fn use_option(&mut self, id: AccountId, symbol: &str, qty: Qty) -> Result<Price, Error> {
        let account = self.account(id)?;
        let price = self.worth_now(symbol).ok_or(Error::NotFound("option"))?;
        if let Some(reason) = &account.halted {
            return conflict(format!("trading is halted on this account: {reason}"));
        }
        let held = account.position_qty(symbol).max(0) as Qty;
        let free = held.saturating_sub(self.open_qty(id, symbol, Side::Sell, None));
        if qty == 0 || qty > free {
            let text = "you can use from 1 to";
            return conflict(match held - free {
                _ if free == 0 && held == 0 => "you do not hold this option".into(),
                0 => format!("{text} {free}"),
                waiting => format!("{text} {free}, because open orders sell {waiting}"),
            });
        }
        if price.micros() == 0 {
            return conflict("using it now would pay nothing");
        }
        // It may be what covers an option that the account sold.
        let mut after = account.clone();
        let position = after.positions.get_mut(symbol).expect("it is held");
        after.cash += position.trade(&self.instruments[symbol], Side::Sell, qty, price);
        let funds = self.funds(&after, None, None);
        if funds < Money::ZERO && funds < self.funds(account, None, None) {
            return conflict(
                "it covers an option that you sold, and there is not enough money without it",
            );
        }
        self.record(Event::OptionUsed {
            account: id,
            symbol: symbol.to_owned(),
            qty,
            price,
            sold: false,
        });
        Ok(price)
    }

    /// The holders use options that an account sold.
    pub fn assign_option(&mut self, id: AccountId, symbol: &str, qty: Qty) {
        let Some(price) = self.worth_now(symbol) else { return };
        let sold = self.accounts.get(&id).map_or(0, |account| -account.position_qty(symbol)).max(0);
        let qty = qty.min(sold as Qty);
        if qty == 0 {
            return;
        }
        // An order to buy them back could now buy too many.
        for order in self.open_orders(id) {
            let request = &self.orders[&order].request;
            if request.symbol == symbol && request.side == Side::Buy {
                let reason = "the option was used against you".into();
                self.record(Event::OrderCanceled { order, reason, client_order_id: None });
            }
        }
        self.record(Event::OptionUsed {
            account: id,
            symbol: symbol.to_owned(),
            qty,
            price,
            sold: true,
        });
    }
}
