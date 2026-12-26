//! Pairs: buying one stock and selling another as one trade, which earns when the first does better
//! than the second, wherever the market as a whole goes.

use serde::{Deserialize, Serialize};

use super::{
    AccountId, Engine, Error, Event, Order, OrderId, Price, Product, Qty, Side,
    engine::{conflict, invalid, validate_client_id},
};

pub type PairId = u64;

/// How many shares of the second stock one share of the first is worth, with six decimals.
pub type Ratio = Price;

/// The most pairs an account can have waiting.
const MOST_WAITING: usize = 50;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairRequest {
    pub account: AccountId,
    pub client_order_id: String,
    /// What to do with the first stock. The second one goes the other way.
    pub side: Side,
    pub first: String,
    pub first_qty: Qty,
    pub second: String,
    pub second_qty: Qty,
    /// Buys the first stock at this ratio or lower, or sells it at this ratio or higher. Without
    /// one, the pair trades at once or not at all.
    #[serde(default)]
    pub limit: Option<Ratio>,
}

impl PairRequest {
    fn legs(&self) -> [(String, i64); 2] {
        let sign = self.side.sign();
        [
            (self.first.clone(), self.first_qty as i64 * sign),
            (self.second.clone(), self.second_qty as i64 * -sign),
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairStatus {
    Waiting,
    Traded,
    /// It was canceled, or could not trade when its ratio was reached.
    Ended,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pair {
    pub id: PairId,
    /// How it goes on after a split of one of its stocks.
    #[serde(flatten)]
    pub request: PairRequest,
    /// What was asked for in the first place.
    #[serde(skip)]
    pub(super) original: PairRequest,
    pub status: PairStatus,
    /// Why it ended.
    pub reason: Option<String>,
    /// The ratio it traded at.
    pub ratio: Option<Ratio>,
    pub orders: Vec<OrderId>,
    /// When it was placed, traded or ended, in milliseconds since the Unix epoch.
    pub updated_at: u64,
    /// The number of the event that says it traded.
    #[serde(skip)]
    pub traded_in: Option<u64>,
}

impl Pair {
    pub(super) fn new(id: PairId, request: PairRequest, now: u64) -> Self {
        Pair {
            id,
            original: request.clone(),
            request,
            status: PairStatus::Waiting,
            reason: None,
            ratio: None,
            orders: Vec::new(),
            updated_at: now,
            traded_in: None,
        }
    }
}

/// Rounds against the pair, so that a limit is never missed by a fraction.
fn divide(above: i128, below: i128, side: Side) -> i64 {
    let up = i128::from(side == Side::Buy && above % below != 0);
    i64::try_from(above / below + up).unwrap_or(i64::MAX)
}

/// The other way around: a limit that cannot be kept exactly becomes a little stricter.
fn split_ratio(limit: Ratio, side: Side, first: u32, second: u32) -> Ratio {
    let above = i128::from(limit.micros()) * i128::from(second);
    Ratio::from_micros(divide(above, i128::from(first), side.opposite()))
}

impl Engine {
    /// Buys one stock and sells another, either both or neither. With a limit, it waits for the
    /// ratio of the two prices. Asking again with the same reference returns the same pair.
    pub fn place_pair(&mut self, request: PairRequest) -> Result<PairId, Error> {
        validate_client_id(&request.client_order_id)?;
        self.account(request.account)?;
        let same = |pair: &&Pair| pair.original.client_order_id == request.client_order_id;
        if let Some(pair) = self.pairs(request.account).find(same) {
            if pair.original == request {
                return Ok(pair.id);
            }
            return conflict("this client_order_id was already used for a different pair");
        }
        for symbol in [&request.first, &request.second] {
            let is_stock = |engine: &Engine| engine.instruments[symbol].product == Product::Stock;
            if !self.is_listed(symbol) || !is_stock(self) {
                return Err(Error::NotFound("stock"));
            }
        }
        if request.limit.is_some_and(|limit| limit.micros() <= 0 || limit > Ratio::MAX) {
            return invalid("the ratio has to be above zero");
        }
        let waiting = self.waiting_pairs.iter().filter(|id| {
            let pair = &self.pairs[id];
            pair.request.account == request.account
        });
        if request.limit.is_some() && waiting.count() >= MOST_WAITING {
            return invalid(format!("an account can have {MOST_WAITING} pairs waiting"));
        }
        // It would be a pity to find out only when the ratio is reached.
        let orders =
            self.orders_together(request.account, &request.client_order_id, &request.legs())?;
        self.check_together(&orders)?;
        if request.limit.is_none() {
            self.check_offered(&orders)?;
        }

        let id = self.pairs.len() as PairId + 1;
        self.record(Event::PairPlaced { pair: id, request });
        self.trade_pair(id);
        Ok(id)
    }

    pub fn cancel_pair(&mut self, id: PairId) -> Result<(), Error> {
        let pair = self.pairs.get(&id).ok_or(Error::NotFound("pair"))?;
        if pair.status != PairStatus::Waiting {
            return conflict("this pair is not waiting any more");
        }
        self.end_pair(id, "canceled by the trader");
        Ok(())
    }

    /// An account's pairs, oldest first.
    pub fn pairs(&self, account: AccountId) -> impl DoubleEndedIterator<Item = &Pair> {
        self.pairs.values().filter(move |pair| pair.request.account == account)
    }

    pub fn pair(&self, id: PairId) -> Option<&Pair> {
        self.pairs.get(&id)
    }

    /// Trades the waiting pairs whose ratio is reached. Only call it when the prices of all stocks
    /// are up to date: a new price next to an old one gives a ratio that never existed.
    pub fn trade_pairs(&mut self) {
        for id in self.waiting_pairs.clone() {
            self.trade_pair(id);
        }
    }

    /// The ratio a pair would really get now, with one stock bought at the ask and one sold at the
    /// bid.
    fn ratio_now(&self, pair: &PairRequest) -> Option<Ratio> {
        let first = self.quotes.get(&pair.first)?.price_for(pair.side);
        let second = self.quotes.get(&pair.second)?.price_for(pair.side.opposite());
        let above = i128::from(first.micros()) * 1_000_000;
        Some(Ratio::from_micros(divide(above, i128::from(second.micros()), pair.side)))
    }

    fn trade_pair(&mut self, id: PairId) {
        let request = self.pairs[&id].request.clone();
        let is_reached = self.ratio_now(&request).is_some_and(|now| match request.limit {
            Some(limit) if request.side == Side::Buy => now <= limit,
            Some(limit) => now >= limit,
            None => true,
        });
        if !is_reached {
            return;
        }
        let (account, legs) = (request.account, request.legs());
        let result = self
            .orders_together(account, &request.client_order_id, &legs)
            .and_then(|orders| self.check_together(&orders).map(|()| orders));
        let orders = match result {
            // With too few shares on offer it goes on waiting, because the next price may bring more.
            Ok(orders) if self.check_offered(&orders).is_err() => return,
            Ok(orders) => orders,
            // Checking can reach the loss limit, and that ends the pair as well.
            Err(_) if self.pairs[&id].status != PairStatus::Waiting => return,
            Err(error) => return self.end_pair(id, &error.to_string()),
        };
        let orders = self.trade_together(orders);
        let [first, second] = [&self.orders[&orders[0]], &self.orders[&orders[1]]];
        let ratio = ratio_of(first, second);
        let PairRequest { side, first, second, .. } = request;
        self.record(Event::PairTraded { pair: id, account, side, first, second, ratio, orders });
    }

    pub(super) fn finish_pair(&mut self, id: PairId, status: PairStatus, now: u64) -> &mut Pair {
        self.waiting_pairs.remove(&id);
        let pair = self.pairs.get_mut(&id).expect("the pair was placed before");
        (pair.status, pair.updated_at) = (status, now);
        pair
    }

    /// Ends all pairs of an account that are still waiting.
    pub(super) fn end_pairs(&mut self, account: AccountId, reason: &str) {
        for id in self.waiting_pairs.clone() {
            if self.pairs[&id].request.account == account {
                self.end_pair(id, reason);
            }
        }
    }

    fn end_pair(&mut self, id: PairId, reason: &str) {
        let PairRequest { account, first, second, .. } = self.pairs[&id].request.clone();
        let reason = reason.to_owned();
        self.record(Event::PairEnded { pair: id, account, first, second, reason });
    }

    /// After a split there are more of the cheaper shares, so quantity and ratio both change.
    pub(super) fn split_pairs(&mut self, symbol: &str, into: u32) {
        for id in self.waiting_pairs.clone() {
            let PairRequest { account, side, first, second, first_qty, second_qty, limit, .. } =
                self.pairs[&id].request.clone();
            let times = |stock: &str| if stock == symbol { into } else { 1 };
            let (a, b) = (times(&first), times(&second));
            if a == b {
                continue;
            }
            let limit = limit.map(|limit| split_ratio(limit, side, a, b));
            if limit.is_some_and(|limit| limit.micros() <= 0) {
                self.end_pair(id, "its ratio is too small after the split");
                continue;
            }
            let (first_qty, second_qty) = (first_qty * Qty::from(a), second_qty * Qty::from(b));
            self.record(Event::PairSplit {
                pair: id,
                account,
                first,
                second,
                first_qty,
                second_qty,
                limit,
            });
        }
    }
}

fn ratio_of(first: &Order, second: &Order) -> Ratio {
    let above = i128::from(first.filled_value.cents()) * i128::from(second.filled) * 1_000_000;
    let below = i128::from(second.filled_value.cents()) * i128::from(first.filled);
    Ratio::from_micros(divide(above, below.max(1), first.request.side))
}
