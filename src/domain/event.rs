use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{
    AccountId, AlertId, Date, Exit, Instrument, Limits, MarketClose, Money, OrderId, OrderRequest,
    PairId, PairRequest, Period, Price, Pricing, Qty, Ratio, Repo, RepoId, Side, Statement,
};

/// Everything that can happen. The journal of these events is the system of record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[rustfmt::skip]
pub enum Event {
    DayStarted { date: Date },
    /// Written for every account at the end of a day.
    DayClosed { account: AccountId, statement: Statement },
    /// Written once at the end of a day. It is only used to look back at where profits came from.
    MarketClosed { close: MarketClose },
    InstrumentListed { instrument: Instrument },
    InstrumentDelisted { symbol: String },
    /// The closing price of the day, and how much changed hands in the auction.
    AuctionHeld { symbol: String, price: Price, qty: Qty },
    /// Each share became `into` shares. Orders and positions have events of their own.
    StockSplit { symbol: String, into: u32 },

    AccountOpened { account: AccountId, name: String, deposit: Money, limits: Limits },
    TradingHalted { account: AccountId, reason: String },
    TradingResumed { account: AccountId },
    /// No amount means that there is no limit.
    LossLimitSet {
        account: AccountId,
        limit: Option<Money>,
        #[serde(default, skip_serializing_if = "Period::is_day")]
        period: Period,
    },
    /// What the account may not trade, and how much it can put into one share or bond.
    RulesSet { account: AccountId, banned: BTreeSet<String>, max_share_pct: Option<u32> },
    /// The account can only close positions until the next day or week starts.
    LossLimitReached {
        account: AccountId,
        loss: Money,
        limit: Money,
        #[serde(default, skip_serializing_if = "Period::is_day")]
        period: Period,
    },

    /// `price` is what the market offered at that moment.
    OrderAccepted {
        order: OrderId,
        request: OrderRequest,
        #[serde(default)]
        price: Option<Price>,
    },
    OrderRejected { order: OrderId, request: OrderRequest, reason: String },
    /// A program can give a change a reference of its own, like it does for an order.
    OrderAmended {
        order: OrderId,
        qty: Qty,
        pricing: Pricing,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_order_id: Option<String>,
    },
    /// The market price reached the order's stop price.
    OrderTriggered { order: OrderId, price: Price },
    /// A trailing stop followed the market.
    StopMoved { order: OrderId, stop: Price },
    /// `accrued` is the bond interest that the buyer pays to the seller. `with` is the order of
    /// another account on the other side, and nothing if that was the simulated market.
    OrderFilled {
        order: OrderId,
        qty: Qty,
        price: Price,
        fee: Money,
        accrued: Money,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        with: Option<OrderId>,
        /// Whether this order was waiting in the book until the other side came. That is free.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        waited: bool,
        /// Whether it traded in the closing auction, where nobody has a particular partner.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auction: bool,
    },
    OrderCanceled {
        order: OrderId,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_order_id: Option<String>,
    },
    OrderExpired { order: OrderId, reason: String },
    /// Its stock was split, so quantities were multiplied by `into`. This is how it goes on. An
    /// order for an option gets a new symbol.
    OrderSplit { order: OrderId, into: u32, symbol: String, pricing: Pricing, exit: Option<Exit> },

    /// Losses came too close to the money set aside, so positions on margin are being closed.
    MarginCalled { account: AccountId, shortfall: Money },
    /// The day's profit or loss on a margined position was paid out in cash.
    PositionSettled { account: AccountId, symbol: String, price: Price },
    /// Options were used before their last day and paid out at what they were worth, either by the
    /// account or, if it had sold them, by those who hold them.
    OptionUsed { account: AccountId, symbol: String, qty: Qty, price: Price, sold: bool },
    /// The instrument ended, and the position was paid out at its final price.
    PositionExpired { account: AccountId, symbol: String, price: Price },
    /// On cash that was left overnight. Negative if the account owed money instead.
    InterestPaid { account: AccountId, amount: Money },
    CouponPaid { account: AccountId, symbol: String, amount: Money },
    /// The night's difference between a swap's fixed rate and the floating rate.
    SwapInterestPaid { account: AccountId, symbol: String, floating_bps: i64, amount: Money },
    /// Negative for a short position, which owes the dividend.
    DividendPaid { account: AccountId, symbol: String, amount: Money },
    /// The position was multiplied by `into`, and what it cost stayed the same. `to` is the new
    /// symbol, which is only different for options.
    PositionSplit { account: AccountId, symbol: String, into: u32, to: String },

    /// Someone wants to know when a price is reached. `rises` says from which side.
    AlertSet { alert: AlertId, account: AccountId, symbol: String, price: Price, rises: bool },
    AlertReached { alert: AlertId, account: AccountId, symbol: String, price: Price, rises: bool },
    /// By the account, or because the product has ended.
    AlertRemoved { alert: AlertId, account: AccountId, symbol: String, price: Price },
    /// The stock was split, so this is the price and the symbol from now on.
    AlertSplit { alert: AlertId, account: AccountId, symbol: String, price: Price },

    PairPlaced { pair: PairId, request: PairRequest },
    /// Both stocks traded, each with an order of its own. `side` is that of the first.
    PairTraded {
        pair: PairId,
        account: AccountId,
        side: Side,
        first: String,
        second: String,
        ratio: Ratio,
        orders: Vec<OrderId>,
    },
    /// It ended without a trade.
    PairEnded { pair: PairId, account: AccountId, first: String, second: String, reason: String },
    /// One of the stocks was split, so the pair goes on with these numbers.
    PairSplit {
        pair: PairId,
        account: AccountId,
        first: String,
        second: String,
        first_qty: Qty,
        second_qty: Qty,
        limit: Option<Ratio>,
    },

    /// Shares are traded automatically to keep the account independent of a stock, as soon as it
    /// depends on it like `band` shares do. No band means that this ends.
    HedgeSet { account: AccountId, symbol: String, band: Option<Qty> },
    /// An order for it was not allowed.
    HedgeStopped { account: AccountId, symbol: String, reason: String },

    RepoOpened { repo: Repo },
    /// `cash` is the change in the account's cash, and `interest` the part of it that is interest.
    RepoClosed { account: AccountId, repo: RepoId, cash: Money, interest: Money },
}

impl Event {
    pub fn order(&self) -> Option<OrderId> {
        match self {
            Event::OrderAccepted { order, .. }
            | Event::OrderRejected { order, .. }
            | Event::OrderAmended { order, .. }
            | Event::OrderTriggered { order, .. }
            | Event::StopMoved { order, .. }
            | Event::OrderFilled { order, .. }
            | Event::OrderCanceled { order, .. }
            | Event::OrderExpired { order, .. }
            | Event::OrderSplit { order, .. } => Some(*order),
            _ => None,
        }
    }

    /// The account, for events about an account but not about one of its orders.
    pub fn account(&self) -> Option<AccountId> {
        match self {
            Event::AccountOpened { account, .. }
            | Event::TradingHalted { account, .. }
            | Event::TradingResumed { account }
            | Event::LossLimitSet { account, .. }
            | Event::RulesSet { account, .. }
            | Event::LossLimitReached { account, .. }
            | Event::MarginCalled { account, .. }
            | Event::PositionSettled { account, .. }
            | Event::PositionExpired { account, .. }
            | Event::OptionUsed { account, .. }
            | Event::InterestPaid { account, .. }
            | Event::CouponPaid { account, .. }
            | Event::SwapInterestPaid { account, .. }
            | Event::DividendPaid { account, .. }
            | Event::PositionSplit { account, .. }
            | Event::AlertSet { account, .. }
            | Event::AlertReached { account, .. }
            | Event::AlertRemoved { account, .. }
            | Event::AlertSplit { account, .. }
            | Event::PairTraded { account, .. }
            | Event::PairEnded { account, .. }
            | Event::PairSplit { account, .. }
            | Event::HedgeSet { account, .. }
            | Event::HedgeStopped { account, .. }
            | Event::RepoClosed { account, .. } => Some(*account),
            Event::PairPlaced { request, .. } => Some(request.account),
            Event::RepoOpened { repo } => Some(repo.account),
            _ => None,
        }
    }
}

/// An event with its place in the journal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    pub seq: u64,
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    pub event: Event,
}
