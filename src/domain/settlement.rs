//! What happens besides trading: the end of a day, repos and margin calls.

use super::{
    AccountId, Date, Direction, Engine, Error, Event, MarketClose, Money, OptionKind, OrderRequest,
    Price, Pricing, Product, Qty, Quote, Rates, Rejection, Repo, RepoId, RepoRate, Side, Statement,
    TimeInForce,
    engine::{conflict, invalid, is_bond, is_swap},
};

/// How much less than the market rate cash earns, and how much more debt costs.
const DEPOSIT_DISCOUNT_BPS: i64 = 50;
const LOAN_MARKUP_BPS: i64 = 150;
/// An account is closed out when it has lost this share of its margin, in basis points.
const MARGIN_CALL_BPS: u32 = 2_500;
/// Borrowers pay this much over the middle repo rate, and lenders get this much less.
const REPO_SPREAD_BPS: u32 = 5;
/// The most an account can borrow through repos, as a multiple of what it is worth.
const MAX_LEVERAGE: i64 = 3;
/// Bonds are repaid at 100% of their face value.
const PAR: Price = Price::from_cents(100_00);
const NOTHING: Price = Price::from_micros(0);

impl Engine {
    /// Opens for business. It has to be called once, before the first trade.
    pub fn start(&mut self, date: Date) -> Result<(), Error> {
        if self.date != Date::default() {
            return conflict("trading has already started");
        }
        self.record(Event::DayStarted { date: date.business_day() });
        Ok(())
    }

    /// What an account is worth now.
    pub fn statement(&self, account: AccountId) -> Result<Statement, Error> {
        let summary = self.summary(account)?;
        Ok(Statement {
            date: self.date,
            equity: summary.equity,
            realized: summary.realized,
            unrealized: summary.unrealized,
            interest: summary.interest,
            dividends: summary.account.dividends,
            fees: summary.account.fees,
        })
    }

    /// Ends the trading day: holds the closing auctions, expires orders and contracts, pays out profits, losses and interest,
    /// and moves on to the next business day.
    pub fn end_day(&mut self) -> Date {
        let today = self.date;
        let listed: Vec<String> = self.quotes.keys().cloned().collect();
        for symbol in listed {
            self.close_stock(&symbol);
        }
        for account in self.account_ids() {
            for id in self.open_orders(account) {
                let order = self.order(id).expect("open orders exist");
                let reason = match order.request.time_in_force {
                    TimeInForce::Day => "the day ended",
                    TimeInForce::Close => "the closing auction could not fill it",
                    _ => continue,
                };
                self.record(Event::OrderExpired { order: id, reason: reason.into() });
            }
        }

        let is_source = |instrument: &super::Instrument| {
            matches!(
                instrument.product,
                Product::Stock | Product::Fx { .. } | Product::Future { .. }
            )
        };
        let prices = self
            .quotes
            .values()
            .filter(|quote| is_source(&self.instruments[&quote.symbol]))
            .map(|quote| (quote.symbol.clone(), quote.mid()))
            .collect();
        let Rates { curve, volatility, .. } = self.rates.clone();
        let close = MarketClose { date: today, prices, curve, volatility };
        self.record(Event::MarketClosed { close });

        // Stocks that options depend on never expire, so the order does not matter here.
        for symbol in self.ending(|instrument| instrument.expiry(), today) {
            let price = self.final_price(&symbol);
            self.retire(&symbol, price);
        }
        for (account, symbol) in self.holdings(|instrument| instrument.is_margined()) {
            if let Some(price) = self.settlement_price(&symbol) {
                self.record(Event::PositionSettled { account, symbol, price });
            }
        }

        for account in self.account_ids() {
            let statement = self.statement(account).expect("the account exists");
            self.record(Event::DayClosed { account, statement });
        }

        let next = today.next_business_day();
        self.record(Event::DayStarted { date: next });

        for account in self.account_ids() {
            let amount = self.cash_interest(account, today.days_until(next) as Qty);
            if amount != Money::ZERO {
                self.record(Event::InterestPaid { account, amount });
            }
        }
        if let Some(floating_bps) = self.floating_bps() {
            for (account, symbol) in self.holdings(is_swap) {
                let one = self.instruments[&symbol].swap_interest(floating_bps, today, next);
                let amount = one.times(self.accounts[&account].position_qty(&symbol));
                self.record(Event::SwapInterestPaid { account, symbol, floating_bps, amount });
            }
        }
        for (account, symbol) in self.holdings(is_bond) {
            let bond = &self.instruments[&symbol];
            let amount = bond.coupon().times(self.accounts[&account].position_qty(&symbol));
            for _ in bond.coupon_dates(today, next) {
                let symbol = symbol.clone();
                self.record(Event::CouponPaid { account, symbol, amount });
            }
        }
        // Repos come before repayments, because they give back the bonds that are repaid.
        let due: Vec<RepoId> =
            self.repos.values().filter(|repo| repo.end <= next).map(|repo| repo.id).collect();
        for id in due {
            self.finish_repo(id);
        }
        for symbol in self.ending(|instrument| instrument.maturity(), next) {
            self.retire(&symbol, PAR);
        }
        next
    }

    /// Pays a dividend on every share held, and collects it from everyone who sold short.
    pub fn pay_dividend(&mut self, symbol: &str, per_share: Money) -> Result<(), Error> {
        if !self.is_listed(symbol) {
            return Err(Error::NotFound("symbol"));
        }
        if self.instruments[symbol].product != Product::Stock || per_share <= Money::ZERO {
            return invalid("only stocks pay dividends, and they are above zero");
        }
        for (account, symbol) in self.holdings(|instrument| instrument.symbol == symbol) {
            let amount = per_share.times(self.accounts[&account].position_qty(&symbol));
            self.record(Event::DividendPaid { account, symbol, amount });
        }
        Ok(())
    }

    /// The shortest rate of the yield curve, which floating payments follow.
    fn floating_bps(&self) -> Option<i64> {
        self.rates.curve.first().map(|point| (point.rate * 100.0).round() as i64)
    }

    /// Cash earns a little less than the shortest rate of the yield curve, and debt costs more.
    /// Money from shares sold short does not count, because it secures the borrowed shares.
    fn cash_interest(&self, account: AccountId, days: Qty) -> Money {
        let Some(rate_bps) = self.floating_bps() else {
            return Money::ZERO;
        };
        let account = &self.accounts[&account];
        let secured: Money = account
            .positions
            .iter()
            .filter(|(_, position)| position.qty < 0)
            .filter_map(|(symbol, position)| {
                let instrument = &self.instruments[symbol];
                let price = self.quotes.get(symbol)?.ask;
                (instrument.product == Product::Stock)
                    .then(|| instrument.value(price, -position.qty))
            })
            .sum();
        let base = account.cash - secured;
        let (bps, sign) = match base >= Money::ZERO {
            true => (rate_bps - DEPOSIT_DISCOUNT_BPS, 1),
            false => (rate_bps + LOAN_MARKUP_BPS, -1),
        };
        base.abs().prorate(bps.max(0) as Qty * days, 10_000 * 360).times(sign)
    }

    fn account_ids(&self) -> Vec<AccountId> {
        self.accounts.keys().copied().collect()
    }

    fn ending(&self, end: impl Fn(&super::Instrument) -> Option<Date>, by: Date) -> Vec<String> {
        let ended = |instrument: &&super::Instrument| end(instrument).is_some_and(|end| end <= by);
        self.market()
            .map(|(instrument, _)| instrument)
            .filter(ended)
            .map(|i| i.symbol.clone())
            .collect()
    }

    pub(super) fn holdings(
        &self,
        include: impl Fn(&super::Instrument) -> bool,
    ) -> Vec<(AccountId, String)> {
        let mut list = Vec::new();
        for account in self.accounts.values() {
            for (symbol, position) in &account.positions {
                if position.qty != 0 && include(&self.instruments[symbol]) {
                    list.push((account.id, symbol.clone()));
                }
            }
        }
        list
    }

    /// The middle price, rounded down to a tick so that values stay exact.
    fn settlement_price(&self, symbol: &str) -> Option<Price> {
        let (mid, tick) = (self.quotes.get(symbol)?.mid(), self.instruments[symbol].tick);
        Some(Price::from_micros(mid.micros() - mid.micros() % tick.micros()))
    }

    pub(super) fn final_price(&self, symbol: &str) -> Price {
        let instrument = &self.instruments[symbol];
        let Product::Option { underlying, kind, strike, .. } = &instrument.product else {
            return self.settlement_price(symbol).unwrap_or(NOTHING);
        };
        // The price of today's auction decides, if there was one.
        let close = self.closes.get(underlying).filter(|(date, _)| *date == self.date);
        let market = || self.quotes.get(underlying).map_or(*strike, Quote::mid);
        let spot = close.map_or_else(market, |(_, price)| *price).micros();
        let worth = match kind {
            OptionKind::Call => spot - strike.micros(),
            OptionKind::Put => strike.micros() - spot,
        }
        .max(0);
        Price::from_micros(worth - worth % instrument.tick.micros())
    }

    /// Pays out every position at a final price and stops the trading.
    fn retire(&mut self, symbol: &str, price: Price) {
        for account in self.account_ids() {
            for id in self.open_orders(account) {
                if self.order(id).expect("open orders exist").request.symbol == symbol {
                    let reason = "trading in this instrument has ended".into();
                    self.record(Event::OrderExpired { order: id, reason });
                }
            }
            if self.accounts[&account].position_qty(symbol) != 0 {
                let symbol = symbol.to_owned();
                self.record(Event::PositionExpired { account, symbol, price });
            }
        }
        self.drop_alerts(symbol);
        self.record(Event::InstrumentDelisted { symbol: symbol.to_owned() });
    }

    // ---- Repos ----

    /// Borrows cash against bonds, or lends cash and receives bonds as security.
    pub fn open_repo(
        &mut self,
        account: AccountId,
        direction: Direction,
        symbol: &str,
        qty: Qty,
        days: u32,
    ) -> Result<RepoId, Error> {
        let owner = self.account(account)?;
        let terms = self.terms(symbol).ok_or(Error::NotFound("symbol"))?;
        let Product::Bond { maturity, haircut_bps, .. } = terms.instrument.product else {
            return invalid("a repo needs bonds as security");
        };
        let Some(rate) = self.rates.repo.iter().find(|rate| rate.days == days) else {
            return invalid("there is no repo rate for this term");
        };
        let end = self.date.add_days(days as i32).business_day();
        if end >= maturity {
            return invalid("the bond is repaid before the repo would end");
        }
        if qty == 0 || qty > owner.limits.max_order_qty {
            return invalid(format!("choose between 1 and {} bonds", owner.limits.max_order_qty));
        }
        if let Some(reason) = &owner.halted {
            return Err(Rejection::Halted(reason.clone()).into());
        }
        if let Some(stop) = &owner.stopped {
            return Err(Rejection::Stopped(stop.clone()).into());
        }
        let value = terms.market_value(qty as i64);
        let cash = value - value.bps(haircut_bps);
        let rate_bps = match direction {
            Direction::Borrow => {
                let used = self.open_qty(account, symbol, Side::Sell, None);
                let free =
                    owner.position_qty(symbol) - (used + self.pledged(account, symbol)) as i64;
                if qty as i64 > free {
                    return Err(Rejection::Holding { qty, available: free.max(0) }.into());
                }
                let summary = self.summary(account)?;
                let limit = summary.equity.times(MAX_LEVERAGE);
                if summary.borrowed + cash > limit {
                    return Err(Rejection::Leverage { limit: limit.max(Money::ZERO) }.into());
                }
                borrowing_rate(rate)
            }
            Direction::Lend => {
                let available = self.funds(owner, None, None);
                if cash > available {
                    return Err(Rejection::Funds { needed: cash, available }.into());
                }
                middle_rate(rate).saturating_sub(REPO_SPREAD_BPS)
            }
        };
        let id = self.repo_count + 1;
        let (symbol, start) = (symbol.to_owned(), self.date);
        let repo = Repo { id, account, direction, symbol, qty, cash, rate_bps, start, end };
        self.record(Event::RepoOpened { repo });
        Ok(id)
    }

    pub fn repos(&self, account: AccountId) -> impl Iterator<Item = &Repo> {
        self.repos.values().filter(move |repo| repo.account == account)
    }

    /// Bonds that were handed over in repos, so they cannot be sold.
    pub(super) fn pledged(&self, account: AccountId, symbol: &str) -> Qty {
        self.repos(account)
            .filter(|repo| repo.direction == Direction::Borrow && repo.symbol == symbol)
            .map(|repo| repo.qty)
            .sum()
    }

    /// Pays a repo back. If the borrower cannot, the loan is renewed until the next day.
    fn finish_repo(&mut self, id: RepoId) {
        let repo = self.repos[&id].clone();
        let sign = if repo.direction == Direction::Lend { 1 } else { -1 };
        let cash = repo.value(self.date);
        let interest = repo.interest(self.date).times(sign);
        let account = repo.account;
        let short = self.funds(&self.accounts[&account], None, None) + cash < Money::ZERO;
        self.record(Event::RepoClosed { account, repo: id, cash, interest });

        let end = self.date.next_business_day();
        let outlives = self.instruments[&repo.symbol].maturity().is_some_and(|date| date > end);
        if repo.direction == Direction::Borrow && short && outlives {
            let rate_bps = self.rates.repo.first().map_or(repo.rate_bps, borrowing_rate);
            let (id, start) = (self.repo_count + 1, self.date);
            let renewed = Repo { id, cash: -cash, rate_bps, start, end, ..repo };
            self.record(Event::RepoOpened { repo: renewed });
        }
    }

    // ---- Margin calls ----

    /// Closes the margined and short positions of accounts whose losses have used up too much of
    /// their margin. Positions that are paid for are left alone.
    pub fn enforce_margin(&mut self) {
        for id in self.account_ids() {
            let account = &self.accounts[&id];
            let on_margin: Vec<(String, i64, Money)> = account
                .positions
                .iter()
                .filter_map(|(symbol, position)| {
                    let margin = self.terms(symbol)?.margin(position.qty);
                    (margin > Money::ZERO).then(|| (symbol.clone(), position.qty, margin))
                })
                .collect();
            if on_margin.is_empty() {
                self.collect_debt(id);
                continue;
            }
            let relief = self.hedge_relief(account, None, None).margin;
            let margin = on_margin.iter().map(|(_, _, margin)| *margin).sum::<Money>() - relief;
            // Open orders do not count here: they are canceled first.
            let free = self.funds_without_orders(account);
            if free + margin.bps(MARGIN_CALL_BPS) >= Money::ZERO {
                continue;
            }
            self.record(Event::MarginCalled { account: id, shortfall: -free });
            self.cancel_all(id, "margin call");
            for (symbol, qty, _) in on_margin {
                self.force_close(id, symbol, qty);
            }
        }
    }

    /// Sells just enough of what an account owns to pay what it owes. That can happen when a call
    /// that was covered by shares is paid out in cash.
    fn collect_debt(&mut self, id: AccountId) {
        let debt = -self.accounts[&id].cash;
        if debt <= Money::ZERO {
            return;
        }
        let owned: Vec<String> = self.accounts[&id]
            .positions
            .keys()
            .filter(|symbol| self.is_listed(symbol) && self.closable(id, symbol, Side::Sell) > 0)
            .cloned()
            .collect();
        if owned.is_empty() {
            return;
        }
        self.record(Event::MarginCalled { account: id, shortfall: debt });
        self.cancel_all(id, "margin call");
        for symbol in owned {
            let debt = -self.accounts[&id].cash;
            if debt <= Money::ZERO {
                return;
            }
            let instrument = &self.instruments[&symbol];
            let price = self.quotes[&symbol].price_for(Side::Sell);
            let one = instrument.value(price, 1).cents().max(1);
            // One more than needed pays the fee.
            let enough = (debt.cents() / one + 2) as Qty;
            let qty = enough.min(self.closable(id, &symbol, Side::Sell));
            self.force_close(id, symbol, qty as i64);
        }
    }

    fn force_close(&mut self, account: AccountId, symbol: String, qty: i64) {
        let side = if qty > 0 { Side::Sell } else { Side::Buy };
        if self.quotes[&symbol].size_for(side) == 0 {
            return;
        }
        let order = self.next_order_id();
        let request = OrderRequest {
            account,
            // Clients cannot use spaces, so this never clashes with one of their orders.
            client_order_id: format!("margin call {order}"),
            symbol,
            side,
            pricing: Pricing::Market,
            qty: qty.unsigned_abs(),
            time_in_force: TimeInForce::Ioc,
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: None,
        };
        self.accept(order, request);
        self.trade(order);
    }
}

/// In basis points.
fn middle_rate(rate: &RepoRate) -> u32 {
    (rate.rate * 100.0).round().max(0.0) as u32
}

fn borrowing_rate(rate: &RepoRate) -> u32 {
    middle_rate(rate) + REPO_SPREAD_BPS
}
