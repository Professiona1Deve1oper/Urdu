//! Worked examples: an account, a market that moves by hand, and a table of what happened.

use urdu::{
    domain::*,
    market::{self, View},
};

pub use urdu::domain::Side::{Buy, Sell};

pub fn money(text: &str) -> Money {
    text.parse().unwrap()
}

pub fn price(text: &str) -> Price {
    text.parse().unwrap()
}

pub fn date(text: &str) -> Date {
    text.parse().unwrap()
}

/// With separators between the thousands.
pub fn amount(value: impl std::fmt::Display) -> String {
    let text = value.to_string();
    let (sign, text) = text.strip_prefix('-').map_or(("", &text[..]), |text| ("-", text));
    let (whole, cents) = text.split_once('.').unwrap_or((text, ""));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    if cents.is_empty() { format!("{sign}{grouped}") } else { format!("{sign}{grouped}.{cents}") }
}

pub fn signed(value: Money) -> String {
    format!("{}{}", if value > Money::ZERO { "+" } else { "" }, amount(value))
}

/// A table for a chapter. Columns with a `#` in front of the title have numbers.
pub fn table(titles: &[&str], rows: &[Vec<String>]) -> String {
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    let mut text = line(titles.iter().map(|title| title.replace('#', "")).collect());
    let ruler = titles.iter().map(|t| if t.starts_with('#') { "---:" } else { "---" }.to_owned());
    text += &line(ruler.collect());
    rows.iter().for_each(|row| text += &line(row.clone()));
    text
}

pub fn round(value: f64, places: i32) -> f64 {
    let scale = 10_f64.powi(places);
    (value * scale).round() / scale
}

/// One account, with every product of the app on Monday 4 January 2027.
pub struct Story {
    pub engine: Engine,
    start: Money,
    placed: u32,
    rows: Vec<Vec<String>>,
}

impl Story {
    pub fn new(deposit: &str) -> Story {
        fastrand::seed(1);
        let mut engine = Engine::default();
        market::list_products(&mut engine).unwrap();
        let limits = Limits { max_order_value: money("9000000"), ..Limits::default() };
        engine.open_account("Reader", money(deposit), limits).unwrap();
        let mut story = Story { engine, start: money(deposit), placed: 0, rows: Vec::new() };
        story.follow();
        story
    }

    pub fn quote(&mut self, symbol: &str, bid: &str, ask: &str) {
        self.set(symbol, price(bid), price(ask));
        self.follow();
    }

    fn set(&mut self, symbol: &str, bid: Price, ask: Price) {
        let quote = Quote { symbol: symbol.into(), bid, ask, bid_size: 5_000, ask_size: 5_000 };
        self.engine.update_quote(quote).unwrap();
    }

    /// Prices everything that follows from other prices, one tick below and above its value.
    pub fn follow(&mut self) {
        let view = View::of(&self.engine);
        let follows = |instrument: &Instrument| match &instrument.product {
            Product::Stock | Product::Fx { .. } => false,
            Product::Future { underlying, .. } => underlying != "OIL",
            _ => true,
        };
        let prices: Vec<(String, Price, Price)> = self
            .engine
            .market()
            .filter(|(instrument, _)| follows(instrument))
            .map(|(instrument, _)| {
                let middle = Price::nearest(view.price(instrument), instrument.tick).micros();
                let tick = instrument.tick.micros();
                let around = [(middle - tick).max(tick), (middle + tick).max(2 * tick)];
                let [bid, ask] = around.map(Price::from_micros);
                (instrument.symbol.clone(), bid, ask)
            })
            .collect();
        for (symbol, bid, ask) in prices {
            self.set(&symbol, bid, ask);
        }
    }

    pub fn request(
        &mut self,
        symbol: &str,
        side: Side,
        qty: Qty,
        pricing: Pricing,
    ) -> OrderRequest {
        self.placed += 1;
        let waits = !matches!(pricing, Pricing::Market);
        OrderRequest {
            account: 1,
            client_order_id: self.placed.to_string(),
            symbol: symbol.into(),
            side,
            pricing,
            qty,
            time_in_force: if waits { TimeInForce::Gtc } else { TimeInForce::Ioc },
            exit: None,
            spread_seconds: None,
            show_qty: None,
            wait_only: false,
            block: None,
            parent: None,
        }
    }

    pub fn place(&mut self, symbol: &str, side: Side, qty: Qty, pricing: Pricing) -> Order {
        let request = self.request(symbol, side, qty, pricing);
        let id = self.engine.place(request).unwrap().0;
        self.engine.order(id).unwrap().clone()
    }

    #[track_caller]
    pub fn trade(&mut self, symbol: &str, side: Side, qty: Qty) {
        let order = self.place(symbol, side, qty, Pricing::Market);
        assert_eq!(order.status, Status::Filled, "{:?}", order.reason);
    }

    pub fn end_day(&mut self) {
        self.engine.end_day();
        self.follow();
    }

    pub fn go_to(&mut self, day: &str) {
        while self.engine.date() < date(day) {
            self.end_day();
        }
        assert_eq!(self.engine.date(), date(day), "it has to be a trading day");
    }

    /// Changes all interest rates by some basis points.
    pub fn rates(&mut self, basis_points: f64) {
        let mut rates = self.engine.rates().clone();
        rates.curve.iter_mut().for_each(|point| point.rate += basis_points / 100.0);
        self.engine.update_rates(rates);
        self.follow();
    }

    pub fn ask(&self, symbol: &str) -> Price {
        self.engine.quote(symbol).unwrap().ask
    }

    pub fn bid(&self, symbol: &str) -> Price {
        self.engine.quote(symbol).unwrap().bid
    }

    pub fn instrument(&self, symbol: &str) -> &Instrument {
        self.engine.instrument(symbol).unwrap()
    }

    pub fn summary(&self) -> AccountSummary {
        self.engine.summary(1).unwrap()
    }

    /// Adds a line to the table: what happened, and where the account stands now. Interest on
    /// cash that is not used is left out, because it would hide what the example is about.
    pub fn note(&mut self, what: &str) {
        let summary = self.summary();
        let is_ours = |recorded: &Recorded| matches!(recorded.event, Event::InterestPaid { .. });
        let paid = self.engine.activity(1).iter().filter(|recorded| is_ours(recorded));
        let idle: Money = paid
            .map(|recorded| match recorded.event {
                Event::InterestPaid { amount, .. } => amount,
                _ => Money::ZERO,
            })
            .sum();
        let (cash, all) = (summary.account.cash - idle, summary.equity - idle);
        let row = [amount(cash), amount(all - cash), amount(all), signed(all - self.start)];
        self.rows.push([what.to_owned()].into_iter().chain(row).collect());
    }

    pub fn told(&self) -> String {
        table(&["What happens", "#Cash", "#Positions", "#Together", "#Profit"], &self.rows)
    }

    /// Trades several things at once: all of them or none.
    pub fn together(&mut self, legs: &[(&str, i64)]) {
        self.placed += 1;
        let legs: Vec<_> = legs.iter().map(|(symbol, qty)| (symbol.to_string(), *qty)).collect();
        self.engine.place_together(1, &format!("s{}", self.placed), &legs).unwrap();
    }

    /// What the trades have earned after fees, without interest on the rest of the cash.
    pub fn earned(&self) -> Money {
        let summary = self.summary();
        summary.realized + summary.unrealized - summary.account.fees
    }
}
