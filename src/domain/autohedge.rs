//! Automatic hedging: which stocks an account wants to be independent of, and the orders for it.
//! How many shares that takes depends on option prices, so `crate::hedge` works that out.

use serde::Serialize;

use super::{
    AccountId, Engine, Error, Event, Order, OrderRequest, Pricing, Product, Qty, Side, TimeInForce,
    engine::invalid,
};

const LARGEST_BAND: Qty = 100_000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Hedge {
    pub account: AccountId,
    pub symbol: String,
    /// It trades once the account gains and loses like at least this many shares. Each trade
    /// costs money, so a small band is safer but more expensive.
    pub band: Qty,
    /// Why it does not go on, if an order of it was not allowed.
    pub stopped: Option<String>,
}

impl Engine {
    /// Starts to keep an account independent of a stock, or stops doing so without a band.
    pub fn set_hedge(
        &mut self,
        account: AccountId,
        symbol: &str,
        band: Option<Qty>,
    ) -> Result<(), Error> {
        self.account(account)?;
        let is_stock = |engine: &Engine| engine.instruments[symbol].product == Product::Stock;
        if !self.is_listed(symbol) || !is_stock(self) {
            return Err(Error::NotFound("stock"));
        }
        if band.is_some_and(|band| !(1..=LARGEST_BAND).contains(&band)) {
            return invalid(format!("choose a number of shares from 1 to {LARGEST_BAND}"));
        }
        if band.is_none() && self.hedge(account, symbol).is_none() {
            return Err(Error::NotFound("hedge"));
        }
        self.record(Event::HedgeSet { account, symbol: symbol.to_owned(), band });
        Ok(())
    }

    pub fn hedge(&self, account: AccountId, symbol: &str) -> Option<&Hedge> {
        self.hedges.get(&(account, symbol.to_owned()))
    }

    /// The hedges of all accounts, or of one.
    pub fn hedges(&self, account: Option<AccountId>) -> impl Iterator<Item = &Hedge> {
        self.hedges.values().filter(move |hedge| account.is_none_or(|id| hedge.account == id))
    }

    /// Buys shares for a hedge, or sells them if negative, as far as they are on offer. The order
    /// has to pass the same checks as any other. If it does not, the hedge stops and says why,
    /// instead of trying again every second.
    pub fn trade_hedge(&mut self, account: AccountId, symbol: &str, change: i64) {
        if self.hedge(account, symbol).is_none_or(|hedge| hedge.stopped.is_some()) {
            return;
        }
        let side = if change > 0 { Side::Buy } else { Side::Sell };
        let offered = self.quotes.get(symbol).map_or(0, |quote| quote.size_for(side));
        let qty = change.unsigned_abs().min(offered);
        if qty == 0 {
            return;
        }
        let id = self.next_order_id();
        let request = OrderRequest {
            account,
            // Clients cannot use spaces, so this never clashes with one of their orders.
            client_order_id: format!("hedge {id}"),
            symbol: symbol.to_owned(),
            side,
            pricing: Pricing::Market,
            qty,
            time_in_force: TimeInForce::Ioc,
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: None,
        };
        match self.check(&Order::new(id, request.clone()), qty, Pricing::Market) {
            Ok(()) => {
                self.accept(id, request);
                self.trade(id);
            }
            Err(rejection) => {
                let (symbol, reason) = (symbol.to_owned(), rejection.to_string());
                self.record(Event::HedgeStopped { account, symbol, reason });
            }
        }
    }
}
