//! Price alerts: a message once a price is reached, without an order.

use serde::Serialize;

use super::{AccountId, Engine, Error, Event, Price, Quote, engine::invalid, split::exact};

pub type AlertId = u64;

/// The most alerts an account can have, with those that went off and were not dismissed.
const MOST_ALERTS: usize = 50;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Alert {
    pub id: AlertId,
    pub account: AccountId,
    pub symbol: String,
    /// Compared with the middle between bid and ask, which is also what the chart shows.
    pub price: Price,
    /// Whether the price has to rise to get there, or to fall.
    pub rises: bool,
    /// When it went off, in milliseconds since the Unix epoch.
    pub reached_at: Option<u64>,
}

impl Alert {
    fn is_reached(&self, now: Price) -> bool {
        if self.rises { now >= self.price } else { now <= self.price }
    }
}

impl Engine {
    /// Watches a price for an account. It goes off once.
    pub fn set_alert(
        &mut self,
        account: AccountId,
        symbol: &str,
        price: Price,
    ) -> Result<AlertId, Error> {
        self.account(account)?;
        let now = self.quotes.get(symbol).ok_or(Error::NotFound("symbol"))?.mid();
        let tick = self.instruments[symbol].tick;
        if price.micros() <= 0 || price > Price::MAX || !price.is_on_tick(tick) {
            return invalid(format!("the price has to be above zero, in steps of {tick}"));
        }
        if price == now {
            return invalid("the price is there already");
        }
        if self.alerts(account).any(|alert| {
            (alert.symbol.as_str(), alert.price, alert.reached_at) == (symbol, price, None)
        }) {
            return invalid("there is an alert for this price already");
        }
        if self.alerts(account).count() >= MOST_ALERTS {
            return invalid(format!("an account can have {MOST_ALERTS} alerts. Remove one first"));
        }
        let (alert, rises, symbol) = (self.alert_count + 1, price > now, symbol.to_owned());
        self.record(Event::AlertSet { alert, account, symbol, price, rises });
        Ok(alert)
    }

    /// Takes an alert away, or dismisses it after it went off.
    pub fn remove_alert(&mut self, id: AlertId) -> Result<(), Error> {
        let alert = self.alerts.get(&id).ok_or(Error::NotFound("alert"))?;
        let (account, symbol, price) = (alert.account, alert.symbol.clone(), alert.price);
        self.record(Event::AlertRemoved { alert: id, account, symbol, price });
        Ok(())
    }

    /// An account's alerts, oldest first.
    pub fn alerts(&self, account: AccountId) -> impl Iterator<Item = &Alert> {
        self.alerts.values().filter(move |alert| alert.account == account)
    }

    pub fn alert(&self, id: AlertId) -> Option<&Alert> {
        self.alerts.get(&id)
    }

    pub(super) fn check_alerts(&mut self, quote: &Quote) {
        for alert in self.waiting_alerts(&quote.symbol) {
            if alert.is_reached(quote.mid()) {
                let Alert { id, account, symbol, price, rises, .. } = alert;
                self.record(Event::AlertReached { alert: id, account, symbol, price, rises });
            }
        }
    }

    /// The product has ended, so its price will never get there.
    pub(super) fn drop_alerts(&mut self, symbol: &str) {
        for Alert { id, account, symbol, price, .. } in self.waiting_alerts(symbol) {
            self.record(Event::AlertRemoved { alert: id, account, symbol, price });
        }
    }

    /// Alerts watch the new price after a split, and an option under its new symbol.
    pub(super) fn split_alerts(&mut self, symbol: &str, to: &str, into: u32) {
        for Alert { id, account, price, .. } in self.waiting_alerts(symbol) {
            let (symbol, price) = (to.to_owned(), exact(price, into));
            self.record(Event::AlertSplit { alert: id, account, symbol, price });
        }
    }

    fn waiting_alerts(&self, symbol: &str) -> Vec<Alert> {
        let waiting = self.watched.get(symbol).into_iter().flatten();
        waiting.map(|id| self.alerts[id].clone()).collect()
    }

    /// Starts or stops watching the price of an alert.
    pub(super) fn watch(&mut self, id: AlertId, is_watched: bool) {
        let symbol = &self.alerts[&id].symbol;
        if is_watched {
            self.watched.entry(symbol.clone()).or_default().insert(id);
        } else if let Some(watched) = self.watched.get_mut(symbol) {
            watched.remove(&id);
            if watched.is_empty() {
                self.watched.remove(symbol);
            }
        }
    }
}
