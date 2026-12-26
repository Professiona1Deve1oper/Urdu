//! A simulated market. The companies are made up, and prices and interest rates wander at random.
//!
//! Stocks, currencies, oil and the yield curve move by themselves. Everything else is priced from
//! them, so that bonds fall when rates rise and options follow their stocks.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    bot::SharedBot,
    desk::{Desk, Stopped},
    domain::{
        AccountId, BOND_MULTIPLIER, CrowdOrder, CurvePoint, Date, Engine, Error, Fee, Instrument,
        Money, OptionKind, Price, Product, Qty, Quote, Rates, RepoRate, SWAP_MULTIPLIER, Side,
        option_names,
    },
    hedge,
    pricing::{self, Contract, Greeks},
};

/// The first trading day.
pub const START: (i32, u32, u32) = (2027, 1, 4);

/// Symbol, name, starting price and yearly volatility.
const STOCKS: [(&str, &str, f64, f64); 6] = [
    ("ATLS", "Atlas Freight", 84.20, 0.28),
    ("HELX", "Helix Bio", 41.75, 0.48),
    ("NOVA", "Nova Energy", 187.40, 0.32),
    ("ORBT", "Orbit Networks", 312.10, 0.36),
    ("QNTM", "Quantum Foundry", 128.55, 0.44),
    ("VRDE", "Verde Foods", 23.60, 0.24),
];
/// What some of the stocks pay for each share, in cents, four times a year.
const DIVIDENDS_PAID: [(&str, i64); 4] = [("ATLS", 42), ("NOVA", 1_40), ("ORBT", 62), ("VRDE", 15)];
/// Dividends are paid to whoever held the share before the 10th of these months.
const DIVIDEND_MONTHS: [u32; 4] = [2, 5, 8, 11];
const DIVIDEND_DAY: u32 = 10;
/// The day on which each company reports its results, in every month of `REPORT_MONTHS`, and how
/// far that typically moves its stock, in percent.
const REPORTS: [(&str, u32, f64); 6] = [
    ("ATLS", 20, 4.0),
    ("HELX", 28, 10.0),
    ("NOVA", 26, 6.0),
    ("ORBT", 27, 7.0),
    ("QNTM", 12, 9.0),
    ("VRDE", 21, 4.0),
];
const REPORT_MONTHS: [u32; 4] = [1, 4, 7, 10];
/// Stocks that split on their own: into how many shares, and on which day.
const SPLIT_DAYS: [(&str, u32, (i32, u32, u32)); 2] =
    [("NOVA", 2, (2027, 1, 18)), ("ORBT", 4, (2027, 3, 1))];
/// The stocks that have options, with the distance between strike prices.
const OPTIONS: [(&str, i64); 2] = [("NOVA", 5), ("QNTM", 5)];
const CURRENCIES: [(&str, &str, &str, f64); 3] = [
    ("EURUSD", "Euro / US dollar", "EUR", 1.0850),
    ("GBPUSD", "British pound / US dollar", "GBP", 1.2700),
    ("AUDUSD", "Australian dollar / US dollar", "AUD", 0.6550),
];
/// Symbol prefix, issuer, years to maturity, coupon and haircut in basis points, and the extra
/// yearly interest in percent for the risk that the issuer does not pay.
const BONDS: [(&str, &str, i32, u32, u32, f64); 6] = [
    ("GOV", "Government", 2, 375, 200, 0.0),
    ("GOV", "Government", 5, 400, 200, 0.0),
    ("GOV", "Government", 10, 425, 300, 0.0),
    ("GOV", "Government", 30, 450, 500, 0.0),
    ("ATLS", "Atlas Freight", 5, 575, 800, 1.7),
    ("VRDE", "Verde Foods", 7, 725, 1_200, 3.1),
];
/// Years, fixed rate and margin in basis points.
const SWAPS: [(i32, u32, u32); 4] = [(2, 400, 100), (5, 400, 200), (10, 425, 350), (30, 450, 700)];
const FIRST_CURVE: [(f64, f64); 6] =
    [(0.25, 4.30), (1.0, 4.10), (2.0, 3.90), (5.0, 3.95), (10.0, 4.20), (30.0, 4.50)];
const LOWEST_RATE: f64 = 0.05;
const HIGHEST_RATE: f64 = 15.0;
const REPO_TERMS: [u32; 3] = [1, 7, 30];
/// How far a price moves when an order takes everything on offer, as a share of it.
const IMPACT: f64 = 0.001;

/// How likely it is that a customer comes to each side of a product, for every change of prices.
const CUSTOMERS: f64 = 0.25;
/// How much worse the next offer in the closing auction is, as a share of the price.
const CROWD_STEP: f64 = 0.0005;

const INDEX: &str = "INDEX";
const OIL: &str = "OIL";
const NOTE: &str = "NOTE";
const FIRST_OIL: f64 = 72.0;
/// The index is the sum of the stock prices times this.
const INDEX_SCALE: f64 = 5.0;
/// Yearly dividends on the index and storage costs of oil, in percent.
const DIVIDENDS: f64 = 1.5;
const STORAGE: f64 = 2.0;
/// How many of those who should use an option early do so.
const MOST: f64 = 0.8;
/// In percent a year.
const LOWEST_VOLATILITY: f64 = 5.0;
const HIGHEST_VOLATILITY: f64 = 300.0;
/// By how many percent of itself volatility rises when a stock falls by 1%.
const NERVES: f64 = 2.0;
/// The bond that note futures are based on pays 6% a year for 10 years.
const NOTE_COUPON: f64 = 6.0;

// ---- Theoretical prices ----

/// The market at one moment: everything that prices are worked out from.
#[derive(Clone, Debug)]
pub struct View {
    pub date: Date,
    pub curve: Vec<CurvePoint>,
    /// Prices of stocks, currencies and oil.
    spots: BTreeMap<String, f64>,
    /// How many shares one of the first shares is now, for each stock.
    shares: BTreeMap<String, u32>,
    /// How much each stock is expected to move, in percent a year.
    volatility: BTreeMap<String, f64>,
    /// Stocks whose results of today are priced as if they were still to come.
    awaited: BTreeSet<String>,
}

/// A sudden change in the market. Moves are in percent and rates in basis points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shock {
    pub stocks: f64,
    pub currencies: f64,
    pub oil: f64,
    pub rates: f64,
    /// In percentage points.
    pub volatility: f64,
    pub days: i32,
}

impl Shock {
    pub fn is_reasonable(&self) -> bool {
        let moves = [self.stocks, self.currencies, self.oil];
        moves.iter().all(|percent| (-90.0..=200.0).contains(percent))
            && self.rates.abs() <= 1_000.0
            && self.volatility.abs() <= 100.0
            && (0..=365).contains(&self.days)
    }
}

/// What the models say about an instrument, per unit of price.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Theory {
    pub price: f64,
    pub greeks: Option<Greeks>,
    /// In percent a year.
    pub volatility: Option<f64>,
    pub bond: Option<BondFigures>,
    pub swap: Option<SwapFigures>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct SwapFigures {
    /// The fixed rate that a new swap with the same end would have, in percent a year.
    pub market_rate: f64,
    /// Dollars that the buyer of one swap loses if rates rise by one basis point.
    pub dv01: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct BondFigures {
    /// In percent a year.
    pub yield_to_maturity: f64,
    /// Roughly how many percent the price falls if rates rise by one percentage point.
    pub duration: f64,
    /// Dollars lost on one bond if rates rise by one basis point.
    pub dv01: f64,
}

impl View {
    pub fn of(engine: &Engine) -> View {
        let prices = engine.market().map(|(instrument, quote)| (instrument, quote.mid()));
        let shares = |symbol: &str| engine.split_since(symbol, 0);
        let Rates { curve, volatility, .. } = engine.rates();
        View::from_prices(engine.date(), curve.clone(), volatility, prices, shares)
    }

    /// The market as it closed on a day, if that was saved.
    pub fn on_evening(engine: &Engine, date: Date) -> Option<View> {
        let (event, close) = engine.market_close(date)?;
        let prices = close
            .prices
            .iter()
            .filter_map(|(symbol, price)| Some((engine.instrument(symbol)?, *price)));
        let shares =
            |symbol: &str| engine.split_since(symbol, 0) / engine.split_since(symbol, event);
        Some(View::from_prices(date, close.curve.clone(), &close.volatility, prices, shares))
    }

    fn from_prices<'a>(
        date: Date,
        curve: Vec<CurvePoint>,
        volatility: &BTreeMap<String, f64>,
        prices: impl Iterator<Item = (&'a Instrument, Price)>,
        shares_of: impl Fn(&str) -> u32,
    ) -> View {
        let mut spots = BTreeMap::new();
        for (instrument, price) in prices {
            let mid = price.as_f64();
            match &instrument.product {
                Product::Stock | Product::Fx { .. } => {
                    spots.insert(instrument.symbol.clone(), mid);
                }
                Product::Future { underlying, expiry, .. } if underlying == OIL => {
                    let spot = mid / carry(&curve, date, *expiry, -STORAGE);
                    spots.entry(OIL.to_owned()).or_insert(spot);
                }
                _ => {}
            }
        }
        let shares = STOCKS.iter().map(|(symbol, ..)| ((*symbol).to_owned(), shares_of(symbol)));
        let mut levels = usual_volatility();
        levels.extend(volatility.clone());
        View {
            date,
            curve,
            spots,
            shares: shares.collect(),
            volatility: levels,
            awaited: BTreeSet::new(),
        }
    }

    pub fn shocked(&self, shock: &Shock) -> View {
        let mut view = self.clone();
        for (symbol, spot) in &mut view.spots {
            let percent = match symbol.as_str() {
                OIL => shock.oil,
                symbol if is_currency(symbol) => shock.currencies,
                _ => shock.stocks,
            };
            *spot *= 1.0 + percent / 100.0;
        }
        for point in &mut view.curve {
            point.rate += shock.rates / 100.0;
        }
        for level in view.volatility.values_mut() {
            *level = (*level + shock.volatility).clamp(LOWEST_VOLATILITY, HIGHEST_VOLATILITY);
        }
        view.date = view.date.add_days(shock.days);
        for (symbol, spot) in &mut view.spots {
            *spot -= self.dividends_until(symbol, view.date);
        }
        view
    }

    /// One way the market could look tomorrow. Everything moves by about as much as real markets
    /// do in a day.
    pub fn after_a_night(&self, random: &mut fastrand::Rng) -> View {
        let mut view = self.clone();
        view.awaited.clear();
        let day = 252.0_f64.sqrt();
        let mood = normal_draw(random);
        for (symbol, spot) in &mut view.spots {
            let own = normal_draw(random);
            let step = match STOCKS.iter().find(|stock| stock.0 == symbol) {
                // Half of a stock's risk is shared with all others. It moves by as much as its
                // options are priced for, so on average they are worth what they cost.
                Some(_) => {
                    let size = self.volatility(symbol) / 100.0 / day;
                    size * (own + mood) * std::f64::consts::FRAC_1_SQRT_2
                }
                None if symbol == OIL => 0.35 / day * own,
                None => 0.08 / day * own,
            };
            let (low, high) = limits(symbol);
            // Results come out before trading starts, and nobody knows them in advance.
            let news = match reports(symbol, self.date.add_days(-1)).next() {
                Some(report) if report.date == self.date => {
                    report.typical_move / 100.0 * normal_draw(random)
                }
                _ => 0.0,
            };
            *spot = (*spot * (step + news).exp()).clamp(low, high);
            if let Some(level) = view.volatility.get_mut(symbol) {
                move_volatility(symbol, level, step, normal_draw(random) * 0.04, 0.05);
            }
        }
        let (shift, tilt) = (normal_draw(random) * 0.05, normal_draw(random) * 0.02);
        move_curve(&mut view.curve, shift, tilt, 0.01);
        view
    }

    /// The same market, with prices for shares of the size that they had in another one.
    pub fn with_shares_of(&self, other: &View) -> View {
        let mut view = View { shares: other.shares.clone(), ..self.clone() };
        for (symbol, spot) in &mut view.spots {
            *spot *= f64::from(self.shares(symbol)) / f64::from(other.shares(symbol));
        }
        view
    }

    /// The prices of stocks, currencies and oil.
    pub fn spots(&self) -> impl Iterator<Item = (&str, f64)> {
        self.spots.iter().map(|(symbol, spot)| (symbol.as_str(), *spot))
    }

    /// How much a stock is expected to move, in percent a year.
    pub fn volatility(&self, symbol: &str) -> f64 {
        self.volatility.get(symbol).copied().unwrap_or(30.0)
    }

    /// How much a stock is expected to move until a date, in percent a year. Companies report their
    /// results on some of the days in between, which adds to it.
    fn volatility_until(&self, symbol: &str, date: Date) -> f64 {
        let level = self.volatility(symbol);
        let years = self.date.years_until(date);
        if years <= 0.0 {
            return level;
        }
        let since = if self.awaited.contains(symbol) { self.date.add_days(-1) } else { self.date };
        let jumps = reports(symbol, since).take_while(|report| report.date <= date);
        let extra: f64 = jumps.map(|report| report.typical_move * report.typical_move).sum();
        (level * level + extra / years).sqrt()
    }

    /// The same market, but with the results of today still to come for some stocks.
    pub fn awaiting(&self, symbols: BTreeSet<String>) -> View {
        View { awaited: symbols, ..self.clone() }
    }

    pub fn with_volatility(&self, symbol: &str, level: f64) -> View {
        let mut view = self.clone();
        view.volatility.insert(symbol.to_owned(), level);
        view
    }

    pub fn is_oil(symbol: &str) -> bool {
        symbol == OIL
    }

    pub fn is_currency(symbol: &str) -> bool {
        is_currency(symbol)
    }

    /// The same market with one price and the date changed.
    pub fn at(&self, symbol: &str, spot: f64, date: Date) -> View {
        let mut view = self.clone();
        view.spots.insert(symbol.to_owned(), spot);
        view.date = date;
        view
    }

    /// How likely a stock is to end up at a price that passes the test, if it moves as much as its
    /// options are priced for. It is a fraction, so 0.5 is a coin toss.
    pub fn chance(&self, symbol: &str, date: Date, test: impl Fn(f64) -> bool) -> f64 {
        let years = self.date.years_until(date).max(0.0);
        let spot = self.spot(symbol) - self.dividends_until(symbol, date);
        let volatility = self.volatility_until(symbol, date) / 100.0;
        let growth = pricing::rate_at(&self.curve, years) / 100.0 - volatility * volatility / 2.0;
        let (mut passed, mut all) = (0.0, 0.0);
        for step in -500..=500 {
            let draw = f64::from(step) / 100.0;
            let weight = (-draw * draw / 2.0).exp();
            all += weight;
            if test(spot * (growth * years + volatility * years.sqrt() * draw).exp()) {
                passed += weight;
            }
        }
        passed / all
    }

    pub fn spot(&self, symbol: &str) -> f64 {
        self.spots.get(symbol).copied().unwrap_or(0.0)
    }

    /// What one share pays until a date.
    pub fn dividends_until(&self, symbol: &str, date: Date) -> f64 {
        dividends(symbol, self.date, self.shares(symbol))
            .take_while(|dividend| dividend.date <= date)
            .map(|dividend| dividend.amount.cents() as f64 / 100.0)
            .sum()
    }

    fn shares(&self, symbol: &str) -> u32 {
        self.shares.get(symbol).copied().unwrap_or(1)
    }

    /// The sum of all stock prices. It counts all the shares that one has become, or it would crash
    /// whenever a stock is split.
    pub fn index(&self) -> f64 {
        let whole = |symbol: &str| self.spot(symbol) * f64::from(self.shares(symbol));
        STOCKS.iter().map(|(symbol, ..)| whole(symbol)).sum::<f64>() * INDEX_SCALE
    }

    /// The same price as `theory` gives, but quicker for options.
    pub fn price(&self, instrument: &Instrument) -> f64 {
        let Product::Option { underlying, kind, strike, expiry } = &instrument.product else {
            return self.theory(instrument).price;
        };
        let dividends = self.dividends_by(underlying, *expiry);
        self.contract(underlying, *kind, *strike, *expiry, &dividends).price(0.0)
    }

    /// The price without built-up interest, which is how bonds are quoted.
    pub fn theory(&self, instrument: &Instrument) -> Theory {
        match &instrument.product {
            Product::Stock | Product::Fx { .. } => {
                Theory { price: self.spot(&instrument.symbol), ..Theory::default() }
            }
            Product::Future { underlying, expiry, .. } => {
                let price = match underlying.as_str() {
                    INDEX => self.index() * carry(&self.curve, self.date, *expiry, DIVIDENDS),
                    OIL => self.spot(OIL) * carry(&self.curve, self.date, *expiry, -STORAGE),
                    _ => self.note(),
                };
                Theory { price, ..Theory::default() }
            }
            Product::Option { underlying, kind, strike, expiry } => {
                // A share is worth less once its dividend is paid, and option holders do not get
                // that money.
                let dividends = self.dividends_by(underlying, *expiry);
                let contract = self.contract(underlying, *kind, *strike, *expiry, &dividends);
                let Contract { years, volatility, .. } = contract;
                let mut greeks = contract.greeks();
                if years > 0.0 {
                    let whole = self.volatility_until(underlying, *expiry);
                    // The part of the price that is for a jump on a report stays until that day.
                    let ordinary = self.volatility(underlying) / whole;
                    let decay = greeks.vega * 100.0 * volatility / (2.0 * years);
                    greeks.theta += decay * (1.0 - ordinary * ordinary) / 365.0;
                    greeks.vega *= ordinary;
                }
                Theory {
                    price: greeks.price,
                    greeks: Some(greeks),
                    volatility: Some(volatility * 100.0),
                    ..Theory::default()
                }
            }
            Product::Bond { .. } => {
                let payments = pricing::payments(instrument, self.date);
                let spread = credit_spread(&instrument.symbol);
                let full = pricing::present_value(&payments, &self.curve, spread);
                let higher = pricing::present_value(&payments, &self.curve, spread + 0.01);
                let accrued = instrument.accrued(self.date).cents() as f64 / 1_000.0;
                let bond = BondFigures {
                    yield_to_maturity: pricing::yield_to_maturity(&payments, full),
                    duration: (full - higher) / full * 10_000.0,
                    dv01: (full - higher) * instrument.multiplier as f64,
                };
                Theory { price: full - accrued, bond: Some(bond), ..Theory::default() }
            }
            Product::Swap { fixed_bps, maturity, .. } => {
                let (fixed, years) =
                    (f64::from(*fixed_bps) / 100.0, self.date.years_until(*maturity));
                let (price, market_rate) = pricing::swap(&self.curve, fixed, years);
                let mut higher = self.curve.clone();
                higher.iter_mut().for_each(|point| point.rate += 0.01);
                let loss = price - pricing::swap(&higher, fixed, years).0;
                let dv01 = loss * instrument.multiplier as f64;
                Theory { price, swap: Some(SwapFigures { market_rate, dv01 }), ..Theory::default() }
            }
        }
    }

    /// The dividends until a date: in how many years they are paid, and how much for a share.
    fn dividends_by(&self, symbol: &str, date: Date) -> Vec<(f64, f64)> {
        dividends(symbol, self.date, self.shares(symbol))
            .take_while(|dividend| dividend.date <= date)
            .map(|dividend| {
                (self.date.years_until(dividend.date), dividend.amount.cents() as f64 / 100.0)
            })
            .collect()
    }

    fn contract<'a>(
        &self,
        underlying: &str,
        kind: OptionKind,
        strike: Price,
        expiry: Date,
        dividends: &'a [(f64, f64)],
    ) -> Contract<'a> {
        let paid: f64 = dividends.iter().map(|(_, amount)| amount).sum();
        let (spot, strike) = (self.spot(underlying) - paid, strike.as_f64());
        let years = self.date.years_until(expiry).max(0.0);
        let rate = pricing::rate_at(&self.curve, years) / 100.0;
        let volatility = self.volatility_until(underlying, expiry) / 100.0 * skew(spot, strike);
        Contract { kind, spot, strike, years, rate, volatility, dividends }
    }

    /// Whether an option is worth more if it is used this evening than if it is kept until the
    /// next morning.
    pub fn is_better_used(&self, option: &Instrument) -> bool {
        let Product::Option { underlying, kind, strike, expiry } = &option.product else {
            return false;
        };
        if *expiry <= self.date {
            return false;
        }
        let dividends = self.dividends_by(underlying, *expiry);
        let contract = self.contract(underlying, *kind, *strike, *expiry, &dividends);
        let morning = self.date.years_until(self.date.next_business_day());
        let gain = self.spot(underlying) - strike.as_f64();
        let used = if *kind == OptionKind::Call { gain } else { -gain };
        used > contract.price(morning) + 0.01
    }

    fn note(&self) -> f64 {
        let payments: Vec<(f64, f64)> = (1..=20)
            .map(|half| (f64::from(half) / 2.0, NOTE_COUPON / 2.0))
            .chain([(10.0, 100.0)])
            .collect();
        pricing::present_value(&payments, &self.curve, 0.0)
    }
}

/// How a price grows until a later date: with interest, less what holding it pays.
fn carry(curve: &[CurvePoint], date: Date, until: Date, pays: f64) -> f64 {
    let years = date.years_until(until).max(0.0);
    ((pricing::rate_at(curve, years) - pays) / 100.0 * years).exp()
}

fn is_currency(symbol: &str) -> bool {
    CURRENCIES.iter().any(|currency| currency.0 == symbol)
}

fn credit_spread(symbol: &str) -> f64 {
    let issuer = symbol.split('-').next();
    BONDS.iter().find(|bond| Some(bond.0) == issuer).map_or(0.0, |bond| bond.5)
}

/// Options that pay out when the stock falls cost more, because buyers fear crashes.
fn skew(spot: f64, strike: f64) -> f64 {
    if spot <= 0.0 { 1.0 } else { (1.0 - 0.6 * (strike / spot).ln()).clamp(0.5, 2.0) }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Report {
    /// It comes out before trading starts on this day.
    pub date: Date,
    /// Up or down, in percent. On two of three reports the stock moves less than this.
    pub typical_move: f64,
}

/// The days after a date on which a company reports its results, soonest first.
fn reports(symbol: &str, after: Date) -> impl Iterator<Item = Report> + use<> {
    let (year, ..) = after.parts();
    REPORTS.iter().find(|report| report.0 == symbol).into_iter().flat_map(
        move |&(_, day, typical_move)| {
            (year..)
                .flat_map(move |year| REPORT_MONTHS.map(|month| Date::new(year, month, day)))
                .map(Date::business_day)
                .skip_while(move |&date| date <= after)
                .map(move |date| Report { date, typical_move })
        },
    )
}

pub fn next_report(symbol: &str, after: Date) -> Option<Report> {
    reports(symbol, after).next()
}

/// What volatility tends to go back to, in percent a year.
pub fn usual_volatility() -> BTreeMap<String, f64> {
    STOCKS.iter().map(|(symbol, .., usual)| ((*symbol).to_owned(), usual * 100.0)).collect()
}

/// Changes a volatility by a part of itself. It rises when the stock falls, because people get
/// nervous, and `pull` is how much of the way back to usual it goes.
fn move_volatility(symbol: &str, level: &mut f64, stock: f64, own: f64, pull: f64) {
    let usual = STOCKS.iter().find(|stock| stock.0 == symbol).map_or(0.3, |stock| stock.3) * 100.0;
    let step = own - NERVES * stock + pull * (usual / *level).ln();
    *level = (*level * step.exp()).clamp(LOWEST_VOLATILITY, HIGHEST_VOLATILITY);
}

// ---- Dividends ----

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Dividend {
    /// The first day that the share trades without it.
    pub date: Date,
    /// For one share.
    pub amount: Money,
}

/// All dividends of a stock after a date, soonest first. After a split, each share pays less.
fn dividends(symbol: &str, after: Date, shares: u32) -> impl Iterator<Item = Dividend> + use<> {
    let paid = DIVIDENDS_PAID.iter().find(|paid| paid.0 == symbol);
    let amount = paid.map(|paid| paid.1 / i64::from(shares)).filter(|cents| *cents > 0);
    let (year, ..) = after.parts();
    amount.into_iter().flat_map(move |cents| {
        (year..)
            .flat_map(|year| DIVIDEND_MONTHS.map(|month| Date::new(year, month, DIVIDEND_DAY)))
            .map(Date::business_day)
            .skip_while(move |&date| date <= after)
            .map(move |date| Dividend { date, amount: Money::from_cents(cents) })
    })
}

pub fn next_dividend(engine: &Engine, symbol: &str) -> Option<Dividend> {
    dividends(symbol, engine.date(), engine.split_since(symbol, 0)).next()
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Split {
    pub date: Date,
    /// How many shares each one becomes.
    pub into: u32,
}

/// The splits that are planned after a date.
fn splits(after: Date) -> impl Iterator<Item = (&'static str, Split)> {
    let split = |(symbol, into, (year, month, day))| {
        (symbol, Split { date: Date::new(year, month, day), into })
    };
    SPLIT_DAYS.into_iter().map(split).filter(move |(_, split)| split.date > after)
}

pub fn next_split(symbol: &str, after: Date) -> Option<Split> {
    splits(after).filter(|(other, _)| *other == symbol).map(|(_, split)| split).next()
}

/// Splits a stock now. The value of everything stays the same.
pub fn split(engine: &mut Engine, symbol: &str, into: u32) -> Result<(), Error> {
    engine.split(symbol, into)?;
    let view = View::of(engine);
    publish(engine, &view);
    // The new strike prices are closer together.
    list_products(engine)
}

/// Does the splits that were planned since `before`.
fn planned_splits(engine: &mut Engine, before: Date) -> Result<(), Error> {
    let today = engine.date();
    for (symbol, planned) in splits(before).filter(|(_, split)| split.date <= today) {
        // Someone can have split it already, and then it can be too cheap for another one.
        match split(engine, symbol, planned.into) {
            Ok(()) | Err(Error::Invalid(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Pays the dividends that fell due since `before`. Each share loses what it paid out.
fn pay_dividends(engine: &mut Engine, before: Date) -> Result<(), Error> {
    let mut view = View::of(engine);
    for (symbol, _) in DIVIDENDS_PAID {
        let due = dividends(symbol, before, view.shares(symbol)).next();
        if let Some(due) = due.filter(|due| due.date <= view.date) {
            engine.pay_dividend(symbol, due.amount)?;
            let spot = view.spots.entry(symbol.to_owned()).or_insert(0.0);
            *spot = (*spot - due.amount.cents() as f64 / 100.0).max(limits(symbol).0);
        }
    }
    publish(engine, &view);
    Ok(())
}

// ---- Listings ----

/// Opens the market on the first day, and lists whatever should trade today but does not yet.
pub fn list_products(engine: &mut Engine) -> Result<(), Error> {
    let start = Date::new(START.0, START.1, START.2);
    if engine.date() == Date::default() {
        engine.start(start)?;
    }
    if engine.rates().curve.is_empty() {
        let curve = FIRST_CURVE.iter().map(|&(years, rate)| CurvePoint { years, rate }).collect();
        engine.update_rates(with_repo_rates(curve, usual_volatility()));
    }
    let cent = Price::from_cents(1);

    for (symbol, name, price, _) in STOCKS {
        let stock = Instrument {
            symbol: symbol.into(),
            name: name.into(),
            tick: cent,
            multiplier: 1,
            fee: Fee::Bps(5),
            product: Product::Stock,
        };
        list(engine, stock, Some(price))?;
    }
    for (symbol, name, base, price) in CURRENCIES {
        let pair = Instrument {
            symbol: symbol.into(),
            name: name.into(),
            tick: Price::from_micros(10),
            multiplier: 1_000,
            fee: Fee::PerUnit(Money::from_cents(3)),
            product: Product::Fx { base: base.into(), margin_bps: 500 },
        };
        list(engine, pair, Some(price))?;
    }
    for (issuer, name, years, coupon_bps, haircut_bps, _) in BONDS {
        let maturity = start.add_months(12 * years).business_day();
        let percent = f64::from(coupon_bps) / 100.0;
        let bond = Instrument {
            symbol: format!("{issuer}-{}", maturity.month_code()),
            name: format!("{name} {percent}% {}", maturity.parts().0),
            tick: cent,
            multiplier: BOND_MULTIPLIER,
            fee: Fee::Bps(if issuer == "GOV" { 0 } else { 5 }),
            product: Product::Bond { coupon_bps, maturity, haircut_bps },
        };
        if engine.date() < maturity {
            list(engine, bond, None)?;
        }
    }

    for (years, fixed_bps, margin_bps) in SWAPS {
        let maturity = start.add_months(12 * years).business_day();
        let percent = f64::from(fixed_bps) / 100.0;
        let swap = Instrument {
            symbol: format!("SWAP-{}", maturity.month_code()),
            name: format!("{years}-year swap at {percent}%"),
            tick: cent,
            multiplier: SWAP_MULTIPLIER,
            fee: Fee::PerUnit(Money::from_cents(1_00)),
            product: Product::Swap { fixed_bps, maturity, margin_bps },
        };
        if engine.date() < maturity {
            list(engine, swap, None)?;
        }
    }

    let quarterly = expiries(engine.date(), 3);
    let monthly = expiries(engine.date(), 1);
    for expiry in &quarterly {
        let quarter_point = Price::from_cents(25);
        future(engine, INDEX, "Stock index", *expiry, quarter_point, 10, 800)?;
        future(engine, NOTE, "10-year government note", *expiry, cent, 1_000, 250)?;
    }
    for expiry in &monthly {
        future(engine, OIL, "Crude oil, 1,000 barrels", *expiry, cent, 1_000, 1_000)?;
    }
    for (underlying, step) in OPTIONS {
        for expiry in &monthly {
            list_options(engine, underlying, step, *expiry)?;
        }
    }
    Ok(())
}

fn list(engine: &mut Engine, instrument: Instrument, spot: Option<f64>) -> Result<(), Error> {
    if engine.instrument(&instrument.symbol).is_none() {
        engine.list(instrument.clone())?;
    }
    if engine.is_listed(&instrument.symbol) && engine.quote(&instrument.symbol).is_none() {
        let price = spot.unwrap_or_else(|| View::of(engine).price(&instrument));
        engine.update_quote(quote_around(&instrument, price))?;
    }
    Ok(())
}

fn future(
    engine: &mut Engine,
    underlying: &str,
    name: &str,
    expiry: Date,
    tick: Price,
    multiplier: u64,
    margin_bps: u32,
) -> Result<(), Error> {
    let future = Instrument {
        symbol: format!("{underlying}-{}", expiry.month_code()),
        name: format!("{name}, {}", expiry.month_code()),
        tick,
        multiplier,
        fee: Fee::PerUnit(Money::from_cents(1_50)),
        product: Product::Future { underlying: underlying.into(), expiry, margin_bps },
    };
    let view = View::of(engine);
    let is_first_oil = underlying == OIL && !view.spots.contains_key(OIL);
    let price = is_first_oil.then(|| FIRST_OIL * carry(&view.curve, view.date, expiry, -STORAGE));
    list(engine, future, price)
}

/// Lists 7 strikes around the stock price. As the price moves, new ones join the old ones.
fn list_options(
    engine: &mut Engine,
    underlying: &str,
    step: i64,
    expiry: Date,
) -> Result<(), Error> {
    let view = View::of(engine);
    let step = step * 1_000_000 / i64::from(view.shares(underlying));
    let middle = (view.spot(underlying) * 1e6 / step as f64).round() as i64;
    for strike in (middle - 3..=middle + 3).map(|n| n * step).filter(|&strike| strike > 0) {
        for kind in [OptionKind::Call, OptionKind::Put] {
            let strike = Price::from_micros(strike);
            let (symbol, name) = option_names(underlying, kind, strike, expiry);
            let option = Instrument {
                symbol,
                name,
                tick: Price::from_cents(1),
                multiplier: 100,
                fee: Fee::PerUnit(Money::from_cents(65)),
                product: Product::Option { underlying: underlying.into(), kind, strike, expiry },
            };
            list(engine, option, None)?;
        }
    }
    Ok(())
}

/// The next two expiries: the third Friday of every month, or of every third month.
fn expiries(date: Date, every: u32) -> Vec<Date> {
    let (year, month, _) = date.parts();
    (0..)
        .map(|n| Date::new(year, month, 1).add_months(n))
        .filter(|first| first.parts().1 % every == 0)
        .map(|first| first.add_days((4 - first.weekday()).rem_euclid(7) + 14))
        .filter(|&expiry| expiry >= date)
        .take(2)
        .collect()
}

fn quote_around(instrument: &Instrument, price: f64) -> Quote {
    let (half_spread, lots) = match instrument.product {
        Product::Stock => ((price * 0.0002).max(0.01), 100),
        Product::Fx { .. } => (0.00004, 50),
        Product::Future { .. } | Product::Swap { .. } => (instrument.tick.as_f64(), 10),
        Product::Option { .. } => ((price * 0.01).max(0.01), 10),
        Product::Bond { .. } => {
            (if credit_spread(&instrument.symbol) > 0.0 { 0.10 } else { 0.02 }, 100)
        }
    };
    let tick = instrument.tick;
    let bid = Price::nearest(price - half_spread, tick);
    let ask = Price::nearest(price + half_spread, tick)
        .max(Price::from_micros(bid.micros() + tick.micros()));
    let size = || fastrand::u64(1..=10) * lots;
    Quote { symbol: instrument.symbol.clone(), bid, ask, bid_size: size(), ask_size: size() }
}

// ---- Movement ----

/// Moves the market by one small random step.
pub fn tick(engine: &mut Engine) {
    let mut view = View::of(engine);
    let draw = |most: f64| (fastrand::f64() * 2.0 - 1.0) * most;

    // Half of a stock's movement is shared with all others.
    let mood = draw(0.0008);
    for (symbol, spot) in &mut view.spots {
        let step = match symbol.as_str() {
            OIL => draw(0.0014),
            symbol if is_currency(symbol) => draw(0.0002),
            _ => mood + draw(0.0012),
        };
        let step = step + pressure(engine, symbol);
        let (low, high) = limits(symbol);
        *spot = (*spot * (1.0 + step)).clamp(low, high);
        if let Some(level) = view.volatility.get_mut(symbol) {
            move_volatility(symbol, level, step, draw(0.0015), 0.0002);
        }
    }
    move_curve(&mut view.curve, draw(0.006), draw(0.003), 0.0002);
    publish(engine, &view);
    customers(engine);
}

/// What customers want in the closing auction. Funds and others who need the closing price do not
/// care what it is, and there are rarely as many buyers as sellers. Traders wait on both sides to
/// profit from that, a little further away with every step. It stays the same all day, so everyone
/// can see it coming.
fn crowd(stock: &Instrument, date: Date, quote: &Quote) -> Vec<CrowdOrder> {
    let name = format!("{} {date}", stock.symbol);
    let seed = name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let mut random = fastrand::Rng::with_seed(seed);
    let mut orders = Vec::new();
    for (side, price) in [(Side::Buy, quote.bid), (Side::Sell, quote.ask)] {
        orders.push(CrowdOrder { side, limit: None, qty: random.u64(0..=40) * 100 });
        for step in 1..=10 {
            let away = f64::from(step) * CROWD_STEP * -side.sign() as f64;
            let limit = Some(Price::nearest(price.as_f64() * (1.0 + away), stock.tick));
            orders.push(CrowdOrder { side, limit, qty: random.u64(1..=10) * 100 });
        }
    }
    orders
}

/// Now and then a customer trades with an account that waits at a better price than the market.
fn customers(engine: &mut Engine) {
    for symbol in engine.waited_for() {
        for side in [Side::Buy, Side::Sell] {
            let offered = engine.quote(&symbol).map_or(0, |quote| quote.size_for(side));
            if fastrand::f64() < CUSTOMERS {
                engine.visit(&symbol, side, fastrand::u64(1..=(offered / 4).max(1)));
            }
        }
    }
}

/// Buying everything on offer pushes the price up, and selling to every bidder pushes it down.
/// That is why it pays to trade a large quantity slowly.
fn pressure(engine: &Engine, symbol: &str) -> f64 {
    match engine.quote(symbol) {
        Some(quote) if quote.ask_size == 0 => IMPACT,
        Some(quote) if quote.bid_size == 0 => -IMPACT,
        _ => 0.0,
    }
}

/// Makes a sudden change really happen, all but the days.
pub fn shock(engine: &mut Engine, shock: &Shock) {
    let mut view = View::of(engine).shocked(&Shock { days: 0, ..*shock });
    for (symbol, spot) in &mut view.spots {
        let (low, high) = limits(symbol);
        *spot = spot.clamp(low, high);
    }
    for point in &mut view.curve {
        point.rate = point.rate.clamp(LOWEST_RATE, HIGHEST_RATE);
    }
    publish(engine, &view);
}

/// The range that a simulated price stays in.
fn limits(symbol: &str) -> (f64, f64) {
    match symbol {
        OIL => (5.0, 500.0),
        symbol if is_currency(symbol) => (0.2, 5.0),
        _ => (1.0, 10_000.0),
    }
}

/// Quotes everything at the new prices, then closes out accounts that lost too much.
fn publish(engine: &mut Engine, view: &View) {
    engine.update_rates(with_repo_rates(view.curve.clone(), view.volatility.clone()));
    let instruments: Vec<Instrument> =
        engine.market().map(|(instrument, _)| instrument.clone()).collect();
    // Stocks come first, because margin on options depends on them.
    let (stocks, others): (Vec<_>, Vec<_>) =
        instruments.iter().partition(|instrument| instrument.product == Product::Stock);
    for instrument in stocks.into_iter().chain(others) {
        let quote = quote_around(instrument, view.price(instrument));
        if instrument.product == Product::Stock {
            let crowd = crowd(instrument, engine.date(), &quote);
            engine.update_crowd(&quote.symbol, crowd).expect("simulated prices are valid");
        }
        engine.update_quote(quote).expect("simulated prices are valid");
    }
    engine.enforce_margin();
    engine.enforce_loss_limits();
    engine.trade_pairs();
    hedge::run(engine);
}

fn with_repo_rates(curve: Vec<CurvePoint>, volatility: BTreeMap<String, f64>) -> Rates {
    // Loans backed by bonds are safer than other short loans, so they are a little cheaper.
    let repo = REPO_TERMS
        .iter()
        .map(|&days| {
            let rate = pricing::rate_at(&curve, 0.25) - 0.08 + f64::from(days) * 0.001;
            RepoRate { days, rate: rate.max(0.0) }
        })
        .collect();
    Rates { curve, repo, volatility }
}

/// Everybody who holds an option can use it in the evening, just before the closing auctions. When
/// that is better than keeping it, most of them do, and those who sold it have to pay.
fn use_sold_options(engine: &mut Engine) {
    let view = View::of(engine);
    let mut sold: Vec<(AccountId, String, i64)> = Vec::new();
    for account in engine.accounts() {
        let short = account.positions.iter().filter(|(_, position)| position.qty < 0);
        sold.extend(short.map(|(symbol, position)| (account.id, symbol.clone(), -position.qty)));
    }
    for (account, symbol, qty) in sold {
        if engine.instrument(&symbol).is_some_and(|option| view.is_better_used(option)) {
            let used = (0..qty).filter(|_| fastrand::f64() < MOST).count();
            engine.assign_option(account, &symbol, used as Qty);
        }
    }
}

/// Ends the day, and lists new contracts in place of those that expired. Prices keep moving while
/// the market is closed, so the next day starts with a jump.
pub fn next_day(engine: &mut Engine) -> Result<Date, Error> {
    let today = engine.date();
    use_sold_options(engine);
    let date = engine.end_day();
    planned_splits(engine, today)?;
    pay_dividends(engine, today)?;
    list_products(engine)?;
    overnight(engine);
    Ok(date)
}

fn overnight(engine: &mut Engine) {
    let view = View::of(engine).after_a_night(&mut fastrand::Rng::new());
    publish(engine, &view);
}

/// Shifts and tilts the whole curve, and pulls it back a little to where it started.
fn move_curve(curve: &mut [CurvePoint], shift: f64, tilt: f64, pull: f64) {
    for (point, (_, usual)) in curve.iter_mut().zip(FIRST_CURVE) {
        let step = shift + tilt * (point.years / 5.0).ln() / 3.0 + pull * (usual - point.rate);
        point.rate = (point.rate + step).clamp(LOWEST_RATE, HIGHEST_RATE);
    }
}

/// A random number from the standard normal distribution (the Box-Muller method).
fn normal_draw(random: &mut fastrand::Rng) -> f64 {
    let radius = (-2.0 * (1.0 - random.f64()).ln()).sqrt();
    radius * (std::f64::consts::TAU * random.f64()).cos()
}

pub async fn run(desk: Desk, bot: SharedBot, history: SharedHistory, every: Duration) {
    let mut timer = tokio::time::interval(every);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let (bot, history) = (bot.clone(), history.clone());
        let next = desk.call(move |engine| {
            tick(engine);
            history.lock().expect("the history never panics").record(engine);
            let mut bot = bot.lock().expect("the bot never panics");
            if let Err(error) = bot.on_quotes(engine) {
                eprintln!("the trading bot was stopped: {error}");
                bot.stop();
            }
        });
        if let Err(Stopped) = next.await {
            return;
        }
    }
}

// ---- History ----

/// How many prices to remember for charts: 15 minutes, at one a second.
const REMEMBERED: usize = 900;

/// Recent prices, for charts. They are not saved, so charts start empty after a restart.
#[derive(Debug, Default)]
pub struct History {
    points: HashMap<String, VecDeque<Point>>,
    /// How many shares one of the first shares was at the latest point.
    shares: HashMap<String, u32>,
}

/// Only ever locked on the engine thread, so nothing waits for it.
pub type SharedHistory = Arc<Mutex<History>>;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Point {
    pub at: u64,
    /// Midway between the bid and the ask.
    pub price: Price,
}

impl History {
    pub fn record(&mut self, engine: &Engine) {
        self.points.retain(|symbol, _| engine.is_listed(symbol));
        for quote in engine.quotes() {
            let points = self.points.entry(quote.symbol.clone()).or_default();
            // Old prices are shown as if the stock had always been split.
            let now = engine.split_since(&quote.symbol, 0);
            let split = now / self.shares.insert(quote.symbol.clone(), now).unwrap_or(now);
            if split > 1 {
                for point in points.iter_mut() {
                    point.price = Price::from_micros(point.price.micros() / i64::from(split));
                }
            }
            points.push_back(Point { at: engine.time(), price: quote.mid() });
            if points.len() > REMEMBERED {
                points.pop_front();
            }
        }
    }

    /// How many shares of the second stock one share of the first was worth, oldest first.
    pub fn ratios(&self, first: &str, second: &str) -> Vec<Point> {
        let points = |symbol| self.points.get(symbol).into_iter().flatten().rev();
        let mut ratios: Vec<Point> = points(first)
            .zip(points(second))
            .take_while(|(first, second)| first.at == second.at)
            .map(|(first, second)| {
                let ratio = first.price.as_f64() / second.price.as_f64();
                Point { at: first.at, price: Price::nearest(ratio, Price::from_micros(1)) }
            })
            .collect();
        ratios.reverse();
        ratios
    }

    /// The prices of one symbol, oldest first.
    pub fn points(&self, symbol: &str) -> Vec<Point> {
        self.points.get(symbol).into_iter().flatten().copied().collect()
    }
}
