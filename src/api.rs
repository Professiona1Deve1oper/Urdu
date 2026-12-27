//! The HTTP interface: turns JSON into domain requests, and domain answers into JSON.
//!
//! There are no logins. The server is meant to be reached from the same computer only.

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};

use axum::{
    Json, Router,
    extract::{
        FromRef, Path, Query, Request, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    bot::{Bot, SharedBot},
    desk::{Desk, Stopped},
    domain::{
        AccountId, Alert, Amendment, Auction, Book, Change, Date, Direction, Engine, Error, Event,
        Exit, Hedge, Instrument, Limits, MarketClose, Money, Order, OrderId, OrderRequest, Pair,
        PairRequest, Period, Price, Pricing, Qty, Quote, Rates, Recorded, Repo, RepoId, Side,
        Status, TimeInForce,
    },
    explain::{self, Breakdown},
    export,
    market::{
        self, BondFigures, Dividend, Point, Report, SharedHistory, Shock, Split, SwapFigures,
        Theory, View,
    },
    past::{self, Replays},
    performance::{self, Performance},
    pricing::Greeks,
    report::{self, MonthReport},
    scenario::{Portfolio, RiskReport},
    strategy::{self, Payoff},
};

const DEFAULT_PAGE: usize = 50;
const MAX_PAGE: usize = 500;
const BOOK_DEPTH: usize = 20;
const MAX_DAYS: u32 = 31;

#[derive(Clone, FromRef)]
struct App {
    desk: Desk,
    bot: SharedBot,
    history: SharedHistory,
    replays: Replays,
}

pub fn router(desk: Desk, bot: SharedBot, history: SharedHistory) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
        .route("/chart.js", get(|| async { script(include_str!("../static/chart.js")) }))
        .route("/app.js", get(|| async { script(include_str!("../static/app.js")) }))
        .route("/common.js", get(|| async { script(include_str!("../static/common.js")) }))
        .route("/common.css", get(|| async { style(include_str!("../static/common.css")) }))
        .route("/report", get(|| async { Html(include_str!("../static/report.html")) }))
        .route("/report.js", get(|| async { script(include_str!("../static/report.js")) }))
        .route("/health", get(health))
        .route("/api/market", get(whole_market))
        .route("/api/market/volatility/{symbol}", get(volatility))
        .route("/api/market/shock", post(shock_market))
        .route("/api/market/split", post(split_stock))
        .route("/api/day/end", post(end_day))
        .route("/api/chart", get(chart))
        .route("/api/book", get(book))
        .route("/api/bot", get(bot_status))
        .route("/api/bot/start", post(start_bot))
        .route("/api/bot/stop", post(stop_bot))
        .route("/api/accounts", get(accounts).post(open_account))
        .route("/api/accounts/{id}", get(account))
        .route("/api/accounts/{id}/halt", post(halt))
        .route("/api/accounts/{id}/loss-limit", post(set_loss_limit))
        .route("/api/accounts/{id}/rules", post(set_rules))
        .route("/api/accounts/{id}/resume", post(resume))
        .route("/api/accounts/{id}/activity", get(activity))
        .route("/api/accounts/{id}/risk", get(risk))
        .route("/api/accounts/{id}/performance", get(performance))
        .route("/api/accounts/{id}/past", get(look_back))
        .route("/api/accounts/{id}/profit", get(explain_profit))
        .route("/api/accounts/{id}/report", get(monthly_report))
        .route("/api/accounts/{id}/trades.csv", get(trades_file))
        .route("/api/accounts/{id}/days.csv", get(days_file))
        .route("/api/accounts/{id}/scenario", post(run_scenario))
        .route("/api/accounts/{id}/payoff", get(held_payoff))
        .route("/api/accounts/{id}/hedge", post(set_hedge))
        .route("/api/accounts/{id}/use", post(use_option))
        .route("/api/accounts/{id}/rebalance", post(rebalance))
        .route("/api/accounts/{id}/rebalance/preview", post(plan_rebalance))
        .route("/api/alerts", post(set_alert))
        .route("/api/alerts/{id}/remove", post(remove_alert))
        .route("/api/pairs", get(pairs).post(place_pair))
        .route("/api/pairs/{id}/cancel", post(cancel_pair))
        .route("/api/pairs/chart", get(pair_chart))
        .route("/api/strategies", post(place_strategy))
        .route("/api/blocks", post(place_block))
        .route("/api/strategies/preview", post(preview_strategy))
        .route("/api/repos", get(repos).post(open_repo))
        .route("/api/orders", get(orders).post(place))
        .route("/api/orders/{id}", get(order).patch(amend))
        .route("/api/orders/{id}/cancel", post(cancel))
        .layer(middleware::from_fn(same_origin))
        .with_state(App { desk, bot, history, replays: Replays::default() })
}

fn script(source: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], source)
}

fn style(source: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], source)
}

/// Stops other websites open in the trader's browser from sending orders to this server.
async fn same_origin(request: Request, next: Next) -> Response {
    let changes_something = !matches!(*request.method(), Method::GET | Method::HEAD);
    if changes_something && !origin_matches(request.headers()) {
        return ApiError::new(StatusCode::FORBIDDEN, "requests from other websites are blocked")
            .into_response();
    }
    next.run(request).await
}

fn origin_matches(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).map(|value: &header::HeaderValue| value.to_str());
    match (text(header::ORIGIN), text(header::HOST)) {
        // Only browsers send an origin. Tools such as curl and k6 do not.
        (None, _) => true,
        (Some(Ok(origin)), Some(Ok(host))) => {
            origin.split_once("://").is_some_and(|(_, authority)| authority == host)
        }
        _ => false,
    }
}

// ---- Errors ----

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        ApiError { status, message: message.into() }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        let status = match error {
            Error::Invalid(_) => StatusCode::BAD_REQUEST,
            Error::NotFound(_) => StatusCode::NOT_FOUND,
            Error::Conflict(_) => StatusCode::CONFLICT,
            Error::Rejected(_) => StatusCode::UNPROCESSABLE_ENTITY,
        };
        ApiError::new(status, error.to_string())
    }
}

impl From<Stopped> for ApiError {
    fn from(error: Stopped) -> Self {
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, error.to_string())
    }
}

impl From<past::Error> for ApiError {
    fn from(error: past::Error) -> Self {
        match error {
            past::Error::Stopped(error) => error.into(),
            past::Error::Domain(error) => error.into(),
            past::Error::Unreadable(_) => {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
            }
        }
    }
}

macro_rules! from_rejection {
    ($($rejection:ty),*) => {$(
        impl From<$rejection> for ApiError {
            fn from(rejection: $rejection) -> Self {
                ApiError::new(rejection.status(), rejection.body_text())
            }
        }
    )*};
}

from_rejection!(JsonRejection, PathRejection, QueryRejection);

type ApiResult<T> = Result<T, ApiError>;
type Body<T> = Result<Json<T>, JsonRejection>;
type Id = Result<Path<u64>, PathRejection>;

// ---- Accounts ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenAccount {
    name: String,
    deposit: Money,
    #[serde(default)]
    limits: Limits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Halt {
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    #[serde(default)]
    banned: BTreeSet<String>,
    max_share_pct: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LossLimit {
    /// Nothing removes the limit.
    amount: Option<Money>,
    #[serde(default)]
    period: Period,
}

#[derive(Serialize)]
struct AccountView {
    id: AccountId,
    name: String,
    halted: Option<String>,
    /// Why the account can only close positions, and for how long.
    stopped: Option<String>,
    stopped_for: Option<Period>,
    profit_today: Money,
    profit_this_week: Money,
    deposited: Money,
    cash: Money,
    reserved: Money,
    margin: Money,
    buying_power: Money,
    equity: Money,
    realized: Money,
    unrealized: Money,
    interest: Money,
    dividends: Money,
    borrowed: Money,
    lent: Money,
    fees: Money,
    limits: Limits,
    positions: Vec<PositionView>,
    alerts: Vec<Alert>,
    hedges: Vec<Hedge>,
}

#[derive(Serialize)]
struct PositionView {
    symbol: String,
    /// What using it now would pay for each share, for options.
    worth_now: Option<Price>,
    /// Using it this evening is better than keeping it. If it was sold, expect that to happen.
    use_tonight: bool,
    /// Negative for a short position.
    qty: i64,
    avg_cost: Option<Price>,
    market_value: Money,
    margin: Money,
    unrealized: Money,
    realized: Money,
}

impl AccountView {
    fn find(engine: &Engine, id: AccountId) -> Result<Self, Error> {
        let summary = engine.summary(id)?;
        let account = summary.account;
        let view = LazyCell::new(|| View::of(engine));
        let positions = summary
            .positions
            .into_iter()
            .map(|position| PositionView {
                worth_now: engine.worth_now(&position.symbol),
                use_tonight: position.qty != 0
                    && engine
                        .instrument(&position.symbol)
                        .is_some_and(|instrument| view.is_better_used(instrument)),
                avg_cost: average(engine, &position.symbol, position.cost, position.qty),
                symbol: position.symbol,
                qty: position.qty,
                market_value: position.market_value,
                margin: position.margin,
                unrealized: position.unrealized,
                realized: position.realized,
            })
            .collect();
        Ok(AccountView {
            id: account.id,
            name: account.name,
            halted: account.halted,
            alerts: engine.alerts(id).cloned().collect(),
            hedges: engine.hedges(Some(id)).cloned().collect(),
            stopped_for: account.stopped.as_ref().map(|stop| stop.period),
            stopped: account.stopped.map(|stop| stop.reason),
            profit_today: engine.profit_this(Period::Day, id)?,
            profit_this_week: engine.profit_this(Period::Week, id)?,
            deposited: account.deposited,
            cash: account.cash,
            reserved: summary.reserved,
            margin: summary.margin,
            buying_power: summary.buying_power,
            equity: summary.equity,
            realized: summary.realized,
            unrealized: summary.unrealized,
            interest: summary.interest,
            dividends: account.dividends,
            borrowed: summary.borrowed,
            lent: summary.lent,
            fees: account.fees,
            limits: account.limits,
            positions,
        })
    }
}

/// An average price. It is only for display; the exact totals are kept instead.
fn average(engine: &Engine, symbol: &str, total: Money, qty: i64) -> Option<Price> {
    let units = i128::from(qty) * i128::from(engine.instrument(symbol)?.multiplier);
    let micros = (i128::from(total.cents()) * 10_000).checked_div(units)?;
    Some(Price::from_micros(micros as i64))
}

async fn accounts(State(desk): State<Desk>) -> ApiResult<Response> {
    let list = desk
        .call(|engine| {
            engine
                .accounts()
                .map(|account| json!({ "id": account.id, "name": account.name }))
                .collect::<Vec<_>>()
        })
        .await?;
    Ok(Json(list).into_response())
}

async fn open_account(State(desk): State<Desk>, body: Body<OpenAccount>) -> ApiResult<Response> {
    let Json(body) = body?;
    let summary = desk
        .call(move |engine| {
            let id = engine.open_account(&body.name, body.deposit, body.limits)?;
            AccountView::find(engine, id)
        })
        .await??;
    Ok((StatusCode::CREATED, Json(summary)).into_response())
}

async fn account(State(desk): State<Desk>, id: Id) -> ApiResult<Json<AccountView>> {
    let Path(id) = id?;
    let summary = desk.call(move |engine| AccountView::find(engine, id)).await??;
    Ok(Json(summary))
}

async fn halt(State(desk): State<Desk>, id: Id, body: Body<Halt>) -> ApiResult<Json<AccountView>> {
    let (Path(id), Json(body)) = (id?, body?);
    let summary = desk
        .call(move |engine| {
            engine.halt(id, &body.reason)?;
            AccountView::find(engine, id)
        })
        .await??;
    Ok(Json(summary))
}

async fn resume(State(desk): State<Desk>, id: Id) -> ApiResult<Json<AccountView>> {
    let Path(id) = id?;
    let summary = desk
        .call(move |engine| {
            engine.resume(id)?;
            AccountView::find(engine, id)
        })
        .await??;
    Ok(Json(summary))
}

async fn set_rules(
    State(desk): State<Desk>,
    id: Id,
    body: Body<Rules>,
) -> ApiResult<Json<AccountView>> {
    let (Path(id), Json(Rules { banned, max_share_pct })) = (id?, body?);
    let summary = desk
        .call(move |engine| {
            engine.set_rules(id, banned, max_share_pct)?;
            AccountView::find(engine, id)
        })
        .await??;
    Ok(Json(summary))
}

async fn set_loss_limit(
    State(desk): State<Desk>,
    id: Id,
    body: Body<LossLimit>,
) -> ApiResult<Json<AccountView>> {
    let (Path(id), Json(body)) = (id?, body?);
    let summary = desk
        .call(move |engine| {
            engine.set_loss_limit(id, body.period, body.amount)?;
            AccountView::find(engine, id)
        })
        .await??;
    Ok(Json(summary))
}

// ---- Options ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UseOption {
    symbol: String,
    qty: Qty,
}

/// Uses options before their last day. The answer says what each share was paid.
async fn use_option(
    State(desk): State<Desk>,
    id: Id,
    body: Body<UseOption>,
) -> ApiResult<Json<serde_json::Value>> {
    let (Path(id), Json(UseOption { symbol, qty })) = (id?, body?);
    let price = desk.call(move |engine| engine.use_option(id, &symbol, qty)).await??;
    Ok(Json(json!({ "price": price })))
}

// ---- Hedging ----

/// No band turns it off.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetHedge {
    symbol: String,
    band: Option<Qty>,
}

async fn set_hedge(
    State(desk): State<Desk>,
    id: Id,
    body: Body<SetHedge>,
) -> ApiResult<Json<Vec<Hedge>>> {
    let (Path(id), Json(SetHedge { symbol, band })) = (id?, body?);
    let hedges = desk
        .call(move |engine| {
            engine.set_hedge(id, &symbol, band)?;
            Ok::<_, Error>(engine.hedges(Some(id)).cloned().collect())
        })
        .await??;
    Ok(Json(hedges))
}

// ---- Alerts ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetAlert {
    account: AccountId,
    symbol: String,
    price: Price,
}

async fn set_alert(State(desk): State<Desk>, body: Body<SetAlert>) -> ApiResult<Response> {
    let Json(SetAlert { account, symbol, price }) = body?;
    let alert = desk
        .call(move |engine| {
            let id = engine.set_alert(account, &symbol, price)?;
            Ok::<_, Error>(engine.alert(id).cloned())
        })
        .await??;
    Ok((StatusCode::CREATED, Json(alert)).into_response())
}

async fn remove_alert(State(desk): State<Desk>, id: Id) -> ApiResult<Response> {
    let Path(id) = id?;
    desk.call(move |engine| engine.remove_alert(id)).await??;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

// ---- Orders ----

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum OrderType {
    Market,
    Limit,
    Stop,
    StopLimit,
    /// Closes a position at a profit or a loss.
    Exit,
}

impl From<Pricing> for OrderType {
    fn from(pricing: Pricing) -> Self {
        match pricing {
            Pricing::Market => OrderType::Market,
            Pricing::Limit(_) => OrderType::Limit,
            Pricing::Stop { limit: None, .. } => OrderType::Stop,
            Pricing::Stop { limit: Some(_), .. } => OrderType::StopLimit,
            Pricing::Exit(_) => OrderType::Exit,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceOrder {
    account: AccountId,
    client_order_id: String,
    symbol: String,
    side: Side,
    r#type: OrderType,
    qty: Qty,
    limit_price: Option<Price>,
    stop_price: Option<Price>,
    /// For exits: how far the stop stays behind the best price.
    trail: Option<Price>,
    /// Immediate-or-cancel for market orders, until canceled for exits and day for all others,
    /// unless given.
    time_in_force: Option<TimeInForce>,
    /// Places an exit for whatever this order fills.
    exit: Option<Exit>,
    /// Trades in equal pieces over this time.
    spread_seconds: Option<u32>,
    /// Shows others only this much at a time.
    show_qty: Option<Qty>,
    /// Never takes what is on offer.
    #[serde(default)]
    wait_only: bool,
}

impl TryFrom<PlaceOrder> for OrderRequest {
    type Error = ApiError;

    fn try_from(body: PlaceOrder) -> ApiResult<Self> {
        let bad = |message| Err(ApiError::new(StatusCode::BAD_REQUEST, message));
        let is_exit = matches!(body.r#type, OrderType::Exit);
        if body.trail.is_some() && !is_exit {
            return bad("only an exit can have a trail");
        }
        let pricing = match (body.r#type, body.limit_price, body.stop_price) {
            (OrderType::Market, None, None) => Pricing::Market,
            (OrderType::Limit, Some(limit), None) => Pricing::Limit(limit),
            (OrderType::Stop, None, Some(stop)) => Pricing::Stop { stop, limit: None },
            (OrderType::StopLimit, limit @ Some(_), Some(stop)) => Pricing::Stop { stop, limit },
            (OrderType::Exit, target, stop) => {
                Pricing::Exit(Exit { target, stop, trail: body.trail })
            }
            (OrderType::Market, ..) => return bad("a market order has no prices"),
            (OrderType::Limit, ..) => return bad("a limit order needs only a limit_price"),
            (OrderType::Stop, ..) => return bad("a stop order needs only a stop_price"),
            (OrderType::StopLimit, ..) => {
                return bad("a stop_limit order needs a stop_price and a limit_price");
            }
        };
        let usual = match pricing {
            Pricing::Market => TimeInForce::Ioc,
            Pricing::Exit(_) => TimeInForce::Gtc,
            _ => TimeInForce::Day,
        };
        Ok(OrderRequest {
            account: body.account,
            client_order_id: body.client_order_id,
            symbol: body.symbol,
            side: body.side,
            pricing,
            qty: body.qty,
            time_in_force: body.time_in_force.unwrap_or(usual),
            exit: body.exit,
            spread_seconds: body.spread_seconds,
            show_qty: body.show_qty,
            wait_only: body.wait_only,
            block: None,
            parent: None,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AmendOrder {
    qty: Option<Qty>,
    limit_price: Option<Price>,
    stop_price: Option<Price>,
}

#[derive(Deserialize)]
struct OrderFilter {
    account: AccountId,
    #[serde(default)]
    open: bool,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct OrderView {
    id: OrderId,
    client_order_id: String,
    account: AccountId,
    symbol: String,
    side: Side,
    r#type: OrderType,
    time_in_force: TimeInForce,
    qty: Qty,
    limit_price: Option<Price>,
    stop_price: Option<Price>,
    trail: Option<Price>,
    /// The exit that this order will get, and for an automatic exit the order it protects.
    exit: Option<Exit>,
    parent: Option<OrderId>,
    spread_seconds: Option<u32>,
    show_qty: Option<Qty>,
    wait_only: bool,
    /// The first order of the block that it is a part of.
    block: Option<OrderId>,
    /// For stop orders: whether the stop price has been reached.
    triggered: bool,
    status: Status,
    filled: Qty,
    avg_price: Option<Price>,
    /// What the market offered when the order was placed.
    arrival_price: Option<Price>,
    /// What it cost more than at that price. Negative if it cost less.
    slippage: Option<Money>,
    fees: Money,
    reason: Option<String>,
    placed_at: u64,
    updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    history: Option<Vec<Recorded>>,
}

impl OrderView {
    fn new(engine: &Engine, order: &Order) -> Self {
        let (request, history) = (&order.request, engine.order_history(order.id));
        OrderView {
            id: order.id,
            client_order_id: request.client_order_id.clone(),
            account: request.account,
            symbol: request.symbol.clone(),
            side: request.side,
            r#type: request.pricing.into(),
            time_in_force: request.time_in_force,
            qty: order.qty,
            limit_price: order.pricing.limit(),
            stop_price: order.stop,
            trail: match request.pricing {
                Pricing::Exit(exit) => exit.trail,
                _ => None,
            },
            exit: request.exit,
            parent: request.parent,
            spread_seconds: request.spread_seconds,
            show_qty: request.show_qty,
            wait_only: request.wait_only,
            block: request.block,
            triggered: order.is_triggered(),
            status: order.status,
            filled: order.filled,
            avg_price: average(engine, &request.symbol, order.filled_value, order.filled as i64),
            arrival_price: order.arrival,
            slippage: engine
                .instrument(&request.symbol)
                .and_then(|instrument| order.slippage(instrument)),
            fees: order.fees,
            reason: order.reason.clone(),
            placed_at: history.first().map_or(0, |event| event.at),
            updated_at: history.last().map_or(0, |event| event.at),
            history: None,
        }
    }

    fn find(engine: &Engine, id: OrderId) -> Result<Self, Error> {
        Ok(OrderView::new(engine, engine.order(id)?))
    }
}

async fn place(State(desk): State<Desk>, body: Body<PlaceOrder>) -> ApiResult<Response> {
    let request = OrderRequest::try_from(body?.0)?;
    let (order, is_new) = desk
        .call(move |engine| {
            let (id, is_new) = engine.place(request)?;
            Ok::<_, Error>((OrderView::find(engine, id)?, is_new))
        })
        .await??;
    let status = if is_new { StatusCode::CREATED } else { StatusCode::OK };
    Ok((status, Json(order)).into_response())
}

async fn orders(
    State(desk): State<Desk>,
    filter: Result<Query<OrderFilter>, QueryRejection>,
) -> ApiResult<Json<Vec<OrderView>>> {
    let Query(filter) = filter?;
    let limit = filter.limit.unwrap_or(DEFAULT_PAGE).min(MAX_PAGE);
    let list = desk
        .call(move |engine| {
            engine.account(filter.account)?;
            Ok::<_, Error>(
                engine
                    .orders(filter.account)
                    .filter(|order| !filter.open || order.status.is_open())
                    .take(limit)
                    .map(|order| OrderView::new(engine, order))
                    .collect(),
            )
        })
        .await??;
    Ok(Json(list))
}

async fn order(State(desk): State<Desk>, id: Id) -> ApiResult<Json<OrderView>> {
    let Path(id) = id?;
    let order = desk
        .call(move |engine| {
            let mut view = OrderView::find(engine, id)?;
            view.history = Some(engine.order_history(id).to_vec());
            Ok::<_, Error>(view)
        })
        .await??;
    Ok(Json(order))
}

async fn amend(
    State(desk): State<Desk>,
    id: Id,
    body: Body<AmendOrder>,
) -> ApiResult<Json<OrderView>> {
    let (Path(id), Json(body)) = (id?, body?);
    let change = Amendment {
        qty: body.qty,
        limit: body.limit_price,
        stop: body.stop_price,
        client_order_id: None,
    };
    let order = desk
        .call(move |engine| {
            engine.amend(id, change)?;
            OrderView::find(engine, id)
        })
        .await??;
    Ok(Json(order))
}

async fn cancel(State(desk): State<Desk>, id: Id) -> ApiResult<Json<OrderView>> {
    let Path(id) = id?;
    let order = desk
        .call(move |engine| {
            engine.cancel(id)?;
            OrderView::find(engine, id)
        })
        .await??;
    Ok(Json(order))
}

// ---- Chart ----

#[derive(Deserialize)]
struct ChartFilter {
    account: AccountId,
    symbol: String,
}

/// Recent prices of one symbol, with the account's trades and open orders to draw on top.
#[derive(Serialize)]
struct ChartView {
    symbol: String,
    points: Vec<Point>,
    trades: Vec<TradeView>,
    orders: Vec<OrderView>,
}

#[derive(Serialize)]
struct TradeView {
    order: OrderId,
    at: u64,
    side: Side,
    qty: Qty,
    price: Price,
}

async fn chart(
    State(App { desk, history, .. }): State<App>,
    filter: Result<Query<ChartFilter>, QueryRejection>,
) -> ApiResult<Json<ChartView>> {
    let Query(ChartFilter { account, symbol }) = filter?;
    let view = desk
        .call(move |engine| {
            engine.account(account)?;
            if !engine.is_listed(&symbol) {
                return Err(Error::NotFound("symbol"));
            }
            let points = history.lock().expect("the history never panics").points(&symbol);
            let since = points.first().map_or(u64::MAX, |point| point.at);
            let (mut trades, mut orders) = (Vec::new(), Vec::new());
            for order in engine.orders(account).filter(|order| order.request.symbol == symbol) {
                let events = engine.order_history(order.id);
                if order.status.is_open() {
                    orders.push(OrderView::new(engine, order));
                }
                for recorded in events.iter().filter(|recorded| recorded.at >= since) {
                    if let Event::OrderFilled { qty, price, .. } = recorded.event {
                        let (at, side) = (recorded.at, order.request.side);
                        // In today's shares, like the prices around it.
                        let split = engine.split_since(&symbol, recorded.seq);
                        let qty = qty * Qty::from(split);
                        let price = Price::from_micros(price.micros() / i64::from(split));
                        trades.push(TradeView { order: order.id, at, side, qty, price });
                    }
                }
            }
            trades.sort_by_key(|trade| (trade.at, trade.order));
            Ok(ChartView { symbol, points, trades, orders })
        })
        .await??;
    Ok(Json(view))
}

#[derive(Deserialize)]
struct BookFilter {
    symbol: String,
    account: Option<AccountId>,
}

#[derive(Serialize)]
struct BookView {
    #[serde(flatten)]
    book: Book,
    /// What the closing auction would do if the day ended now. Only for stocks.
    auction: Option<Auction>,
}

/// Everything on offer. With an account, it also says what part of it is the account's own.
async fn book(
    State(desk): State<Desk>,
    filter: Result<Query<BookFilter>, QueryRejection>,
) -> ApiResult<Json<BookView>> {
    let Query(BookFilter { symbol, account }) = filter?;
    let book = desk
        .call(move |engine| {
            let auction = engine.auction_so_far(&symbol);
            engine.book(&symbol, account, BOOK_DEPTH).map(|book| BookView { book, auction })
        })
        .await?;
    Ok(Json(book.ok_or(Error::NotFound("symbol"))?))
}

// ---- Trading bot ----

#[derive(Serialize)]
struct BotView {
    running: bool,
    account: Option<AccountId>,
    /// How many more prices it needs, one a second, before it can trade.
    prices_needed: usize,
}

/// Works with the bot on the engine thread, between two price changes.
async fn with_bot(
    app: App,
    work: impl FnOnce(&mut Bot, &mut Engine) -> Result<(), Error> + Send + 'static,
) -> ApiResult<Json<BotView>> {
    let App { desk, bot, .. } = app;
    let view = desk
        .call(move |engine| {
            let mut bot = bot.lock().expect("the bot never panics");
            work(&mut bot, engine)?;
            let account = bot.account();
            let prices_needed = bot.prices_needed();
            Ok::<_, Error>(BotView { running: account.is_some(), account, prices_needed })
        })
        .await??;
    Ok(Json(view))
}

async fn bot_status(State(app): State<App>) -> ApiResult<Json<BotView>> {
    with_bot(app, |_, _| Ok(())).await
}

async fn start_bot(State(app): State<App>) -> ApiResult<Json<BotView>> {
    with_bot(app, |bot, engine| bot.start(engine).map(drop)).await
}

async fn stop_bot(State(app): State<App>) -> ApiResult<Json<BotView>> {
    with_bot(app, |bot, _| {
        bot.stop();
        Ok(())
    })
    .await
}

// ---- Blocks ----

/// One order for several accounts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceBlock {
    client_order_id: String,
    symbol: String,
    side: Side,
    r#type: OrderType,
    limit_price: Option<Price>,
    time_in_force: Option<TimeInForce>,
    shares: Vec<Share>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Share {
    account: AccountId,
    qty: Qty,
}

async fn place_block(State(desk): State<Desk>, body: Body<PlaceBlock>) -> ApiResult<Response> {
    let body = body?.0;
    let shares: Vec<_> = body.shares.iter().map(|share| (share.account, share.qty)).collect();
    // The account and quantity of the order itself are replaced by those of each share.
    let request = OrderRequest::try_from(PlaceOrder {
        account: 0,
        client_order_id: body.client_order_id,
        symbol: body.symbol,
        side: body.side,
        r#type: body.r#type,
        qty: 0,
        limit_price: body.limit_price,
        stop_price: None,
        trail: None,
        time_in_force: body.time_in_force,
        exit: None,
        spread_seconds: None,
        show_qty: None,
        wait_only: false,
    })?;
    let orders = desk
        .call(move |engine| {
            let ids = engine.place_block(&request, &shares)?;
            ids.into_iter().map(|id| OrderView::find(engine, id)).collect::<Result<Vec<_>, _>>()
        })
        .await??;
    Ok((StatusCode::CREATED, Json(orders)).into_response())
}

// ---- Strategies ----

/// One part of a strategy. The quantity is negative to sell.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Leg {
    symbol: String,
    qty: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    legs: Vec<Leg>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlaceStrategy {
    account: AccountId,
    client_order_id: String,
    legs: Vec<Leg>,
}

#[derive(Deserialize)]
struct Underlying {
    underlying: String,
}

fn parts(legs: Vec<Leg>) -> Vec<(String, i64)> {
    legs.into_iter().map(|leg| (leg.symbol, leg.qty)).collect()
}

async fn preview_strategy(
    State(desk): State<Desk>,
    body: Body<Preview>,
) -> ApiResult<Json<Payoff>> {
    let legs = parts(body?.0.legs);
    if legs.len() > 10 {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "choose at most 10 parts"));
    }
    Ok(Json(desk.call(move |engine| strategy::preview(engine, &legs)).await??))
}

async fn held_payoff(
    State(desk): State<Desk>,
    id: Id,
    filter: Result<Query<Underlying>, QueryRejection>,
) -> ApiResult<Json<Payoff>> {
    let (Path(id), Query(Underlying { underlying })) = (id?, filter?);
    Ok(Json(desk.call(move |engine| strategy::held(engine, id, &underlying)).await??))
}

async fn place_strategy(
    State(desk): State<Desk>,
    body: Body<PlaceStrategy>,
) -> ApiResult<Response> {
    let Json(PlaceStrategy { account, client_order_id, legs }) = body?;
    let legs = parts(legs);
    let orders = desk
        .call(move |engine| {
            let ids = engine.place_together(account, &client_order_id, &legs)?;
            ids.into_iter().map(|id| OrderView::find(engine, id)).collect::<Result<Vec<_>, _>>()
        })
        .await??;
    Ok((StatusCode::CREATED, Json(orders)).into_response())
}

// ---- Looking back ----

#[derive(Deserialize)]
struct Step {
    step: Option<usize>,
}

/// An account right after one of its events.
#[derive(Serialize)]
struct PastView {
    step: usize,
    steps: usize,
    date: Date,
    /// What happened, and what the cash was before that.
    last: Recorded,
    cash_before: Money,
    cash: Money,
    deposited: Money,
    realized: Money,
    fees: Money,
    positions: Vec<PastPosition>,
    /// The orders that were open.
    orders: Vec<OrderView>,
}

#[derive(Serialize)]
struct PastPosition {
    symbol: String,
    qty: i64,
    avg_cost: Option<Price>,
    cost: Money,
}

async fn look_back(
    State(App { desk, replays, .. }): State<App>,
    id: Id,
    filter: Result<Query<Step>, QueryRejection>,
) -> ApiResult<Json<PastView>> {
    let (Path(id), Query(Step { step })) = (id?, filter?);
    let past::Moment { step, steps, last, cash_before, engine } =
        replays.moment(&desk, id, step).await?;
    let account = engine.account(id)?;
    let held = account.positions.iter().filter(|(_, position)| position.qty != 0);
    Ok(Json(PastView {
        step,
        steps,
        date: engine.date(),
        last,
        cash_before,
        cash: account.cash,
        deposited: account.deposited,
        realized: account.positions.values().map(|position| position.realized).sum(),
        fees: account.fees,
        positions: held
            .map(|(symbol, position)| PastPosition {
                symbol: symbol.clone(),
                qty: position.qty,
                avg_cost: average(&engine, symbol, position.cost, position.qty),
                cost: position.cost,
            })
            .collect(),
        orders: engine
            .orders(id)
            .filter(|order| order.status.is_open())
            .map(|order| OrderView::new(&engine, order))
            .collect(),
    }))
}

// ---- Rebalancing ----

/// How many percent of the account's value to have in each stock.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Targets {
    targets: BTreeMap<String, u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rebalance {
    client_order_id: String,
    targets: BTreeMap<String, u32>,
}

async fn plan_rebalance(
    State(desk): State<Desk>,
    id: Id,
    body: Body<Targets>,
) -> ApiResult<Json<Vec<Change>>> {
    let (Path(id), Json(Targets { targets })) = (id?, body?);
    Ok(Json(desk.call(move |engine| engine.plan_rebalance(id, &targets)).await??))
}

async fn rebalance(State(desk): State<Desk>, id: Id, body: Body<Rebalance>) -> ApiResult<Response> {
    let (Path(id), Json(Rebalance { client_order_id, targets })) = (id?, body?);
    let orders = desk
        .call(move |engine| {
            let ids = engine.rebalance(id, &client_order_id, &targets)?;
            ids.into_iter().map(|id| OrderView::find(engine, id)).collect::<Result<Vec<_>, _>>()
        })
        .await??;
    Ok((StatusCode::CREATED, Json(orders)).into_response())
}

// ---- Pairs ----

async fn place_pair(State(desk): State<Desk>, body: Body<PairRequest>) -> ApiResult<Response> {
    let Json(request) = body?;
    let pair = desk
        .call(move |engine| {
            let id = engine.place_pair(request)?;
            PairView::find(engine, id)
        })
        .await??;
    Ok((StatusCode::CREATED, Json(pair)).into_response())
}

async fn cancel_pair(State(desk): State<Desk>, id: Id) -> ApiResult<Response> {
    let Path(id) = id?;
    let pair = desk
        .call(move |engine| {
            engine.cancel_pair(id)?;
            PairView::find(engine, id)
        })
        .await??;
    Ok(Json(pair).into_response())
}

#[derive(Serialize)]
struct PairView {
    #[serde(flatten)]
    pair: Pair,
    /// What it takes to undo a pair that traded, which is more after a split.
    undo: Option<[Qty; 2]>,
}

impl PairView {
    fn new(engine: &Engine, pair: &Pair) -> Self {
        let request = &pair.request;
        let now = |symbol, qty, event| qty * Qty::from(engine.split_since(symbol, event));
        let undo = pair.traded_in.map(|event| {
            [
                now(&request.first, request.first_qty, event),
                now(&request.second, request.second_qty, event),
            ]
        });
        PairView { pair: pair.clone(), undo }
    }

    fn find(engine: &Engine, id: u64) -> Result<Self, Error> {
        engine.pair(id).map(|pair| PairView::new(engine, pair)).ok_or(Error::NotFound("pair"))
    }
}

/// The latest pairs, newest first.
async fn pairs(
    State(desk): State<Desk>,
    filter: Result<Query<AccountFilter>, QueryRejection>,
) -> ApiResult<Json<Vec<PairView>>> {
    let Query(AccountFilter { account }) = filter?;
    let list = desk
        .call(move |engine| {
            engine.account(account)?;
            let latest = engine.pairs(account).rev().take(200);
            Ok::<_, Error>(latest.map(|pair| PairView::new(engine, pair)).collect::<Vec<_>>())
        })
        .await??;
    Ok(Json(list))
}

#[derive(Deserialize)]
struct PairFilter {
    account: AccountId,
    first: String,
    second: String,
}

#[derive(Serialize)]
struct PairChart {
    first: String,
    second: String,
    /// The price of a point is the ratio of the two prices.
    points: Vec<Point>,
    trades: Vec<PairTrade>,
}

#[derive(Serialize)]
struct PairTrade {
    pair: u64,
    at: u64,
    side: Side,
    ratio: Price,
}

async fn pair_chart(
    State(App { desk, history, .. }): State<App>,
    filter: Result<Query<PairFilter>, QueryRejection>,
) -> ApiResult<Json<PairChart>> {
    let Query(PairFilter { account, first, second }) = filter?;
    let view = desk
        .call(move |engine| {
            engine.account(account)?;
            if !engine.is_listed(&first) || !engine.is_listed(&second) {
                return Err(Error::NotFound("symbol"));
            }
            let points = history.lock().expect("the history never panics").ratios(&first, &second);
            let since = points.first().map_or(u64::MAX, |point| point.at);
            let trade = |pair: &Pair| {
                let (traded_in, ratio) = (pair.traded_in?, pair.ratio?);
                let request = &pair.request;
                if (&request.first, &request.second) != (&first, &second) || pair.updated_at < since
                {
                    return None;
                }
                // In today's shares, like the line around it.
                let split = |symbol| i64::from(engine.split_since(symbol, traded_in));
                let ratio = Price::from_micros(ratio.micros() * split(&second) / split(&first));
                Some(PairTrade { pair: pair.id, at: pair.updated_at, side: request.side, ratio })
            };
            let trades = engine.pairs(account).filter_map(trade).collect();
            Ok(PairChart { first, second, points, trades })
        })
        .await??;
    Ok(Json(view))
}

// ---- Repos ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRepo {
    account: AccountId,
    direction: Direction,
    symbol: String,
    qty: Qty,
    days: u32,
}

#[derive(Deserialize)]
struct AccountFilter {
    account: AccountId,
}

#[derive(Serialize)]
struct RepoView {
    #[serde(flatten)]
    repo: Repo,
    /// What has built up so far.
    interest: Money,
}

impl RepoView {
    fn list(engine: &Engine, account: AccountId) -> Result<Vec<RepoView>, Error> {
        engine.account(account)?;
        let view =
            |repo: &Repo| RepoView { repo: repo.clone(), interest: repo.interest(engine.date()) };
        Ok(engine.repos(account).map(view).collect())
    }
}

async fn open_repo(State(desk): State<Desk>, body: Body<OpenRepo>) -> ApiResult<Response> {
    let Json(body) = body?;
    let id: RepoId = desk
        .call(move |engine| {
            engine.open_repo(body.account, body.direction, &body.symbol, body.qty, body.days)
        })
        .await??;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))).into_response())
}

async fn repos(
    State(desk): State<Desk>,
    filter: Result<Query<AccountFilter>, QueryRejection>,
) -> ApiResult<Json<Vec<RepoView>>> {
    let Query(AccountFilter { account }) = filter?;
    Ok(Json(desk.call(move |engine| RepoView::list(engine, account)).await??))
}

// ---- Risk ----

async fn activity(State(desk): State<Desk>, id: Id) -> ApiResult<Json<Vec<Recorded>>> {
    let Path(id) = id?;
    let list = desk
        .call(move |engine| {
            engine.account(id)?;
            Ok::<_, Error>(engine.activity(id).iter().rev().take(DEFAULT_PAGE).cloned().collect())
        })
        .await??;
    Ok(Json(list))
}

#[derive(Deserialize)]
struct Of {
    date: Option<Date>,
}

/// Where the profit of a day came from. Without a date, of today so far.
async fn explain_profit(
    State(desk): State<Desk>,
    id: Id,
    filter: Result<Query<Of>, QueryRejection>,
) -> ApiResult<Json<Breakdown>> {
    let (Path(id), Query(Of { date })) = (id?, filter?);
    Ok(Json(desk.call(move |engine| explain::of(engine, id, date)).await??))
}

#[derive(Deserialize)]
struct OfMonth {
    month: Option<String>,
}

/// A month on one page. Without a month, it is the latest one with a day that has ended.
async fn monthly_report(
    State(desk): State<Desk>,
    id: Id,
    filter: Result<Query<OfMonth>, QueryRejection>,
) -> ApiResult<Json<MonthReport>> {
    let (Path(id), Query(OfMonth { month })) = (id?, filter?);
    let first = |text: String| {
        let bad = |_| Error::Invalid(format!("\"{text}\" is not a month like 2027-01"));
        format!("{text}-01").parse::<Date>().map_err(bad)
    };
    let month = month.map(first).transpose()?;
    let mut report = desk.call(move |engine| report::of(engine, id, month)).await??;
    // One day at a time, so that orders never wait for the whole month.
    let mut days = Vec::new();
    for date in report.performance.days.iter().map(|day| day.date) {
        days.push(desk.call(move |engine| explain::of(engine, id, Some(date))).await??);
    }
    report.causes = explain::together(days);
    Ok(Json(report))
}

async fn performance(State(desk): State<Desk>, id: Id) -> ApiResult<Json<Performance>> {
    let Path(id) = id?;
    Ok(Json(desk.call(move |engine| performance::of(engine, id)).await??))
}

async fn trades_file(State(desk): State<Desk>, id: Id) -> ApiResult<Response> {
    let Path(id) = id?;
    Ok(file("trades.csv", desk.call(move |engine| export::trades(engine, id)).await??))
}

async fn days_file(State(desk): State<Desk>, id: Id) -> ApiResult<Response> {
    let Path(id) = id?;
    Ok(file("days.csv", desk.call(move |engine| export::days(engine, id)).await??))
}

/// Makes the browser save the answer instead of showing it.
fn file(name: &str, text: String) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
    ];
    (headers, text).into_response()
}

async fn risk(State(desk): State<Desk>, id: Id) -> ApiResult<Json<RiskReport>> {
    let Path(id) = id?;
    let portfolio = desk.call(move |engine| Portfolio::of(engine, id)).await??;
    let report = tokio::task::spawn_blocking(move || portfolio.report()).await;
    Ok(Json(report.expect("the calculations never panic")))
}

async fn run_scenario(
    State(desk): State<Desk>,
    id: Id,
    body: Body<Shock>,
) -> ApiResult<Json<serde_json::Value>> {
    let (Path(id), Json(shock)) = (id?, body?);
    check_shock(&shock)?;
    let portfolio = desk.call(move |engine| Portfolio::of(engine, id)).await??;
    Ok(Json(json!({ "profit": portfolio.profit(&shock) })))
}

// ---- Market and server ----

#[derive(Serialize)]
struct MarketView {
    date: Date,
    rates: Rates,
    instruments: Vec<InstrumentView>,
}

#[derive(Serialize)]
struct InstrumentView {
    #[serde(flatten)]
    instrument: Instrument,
    #[serde(flatten)]
    quote: Prices,
    /// Bond interest that a buyer pays on top of the price, for one bond.
    accrued: Money,
    next_dividend: Option<Dividend>,
    next_split: Option<Split>,
    /// When the company reports its results next, for stocks.
    next_report: Option<Report>,
    /// How many shares one of the first shares is now, after all splits.
    shares: u32,
    /// The price of the latest closing auction, for stocks.
    last_close: Option<Price>,
    /// Model estimates, for options, bonds and swaps.
    volatility: Option<f64>,
    greeks: Option<Greeks>,
    bond: Option<BondFigures>,
    swap: Option<SwapFigures>,
}

#[derive(Serialize)]
struct Prices {
    bid: Price,
    ask: Price,
    bid_size: Qty,
    ask_size: Qty,
}

async fn whole_market(State(desk): State<Desk>) -> ApiResult<Json<MarketView>> {
    let view = desk
        .call(|engine| {
            let view = View::of(engine);
            let instruments = engine
                .market()
                .map(|(instrument, quote)| {
                    let Quote { bid, ask, bid_size, ask_size, .. } = *quote;
                    let Theory { greeks, volatility, bond, swap, .. } = view.theory(instrument);
                    InstrumentView {
                        instrument: instrument.clone(),
                        quote: Prices { bid, ask, bid_size, ask_size },
                        accrued: instrument.accrued(engine.date()),
                        last_close: engine.last_close(&instrument.symbol),
                        next_dividend: market::next_dividend(engine, &instrument.symbol),
                        next_split: market::next_split(&instrument.symbol, engine.date()),
                        next_report: market::next_report(&instrument.symbol, engine.date()),
                        shares: engine.split_since(&instrument.symbol, 0),
                        volatility,
                        greeks,
                        bond,
                        swap,
                    }
                })
                .collect();
            MarketView { date: engine.date(), rates: engine.rates().clone(), instruments }
        })
        .await?;
    Ok(Json(view))
}

#[derive(Serialize)]
struct Volatility {
    /// In percent a year.
    now: f64,
    usual: f64,
    evenings: Vec<Evening>,
}

#[derive(Serialize)]
struct Evening {
    date: Date,
    volatility: f64,
}

/// How much a stock is expected to move, now and at the end of each day.
async fn volatility(
    State(desk): State<Desk>,
    symbol: Result<Path<String>, PathRejection>,
) -> ApiResult<Json<Volatility>> {
    let Path(symbol) = symbol?;
    let usual = *market::usual_volatility().get(&symbol).ok_or(Error::NotFound("stock"))?;
    let view = desk
        .call(move |engine| {
            let evening = |close: &MarketClose| Evening {
                date: close.date,
                volatility: close.volatility.get(&symbol).copied().unwrap_or(usual),
            };
            Volatility {
                now: View::of(engine).volatility(&symbol),
                usual,
                evenings: engine.market_closes().map(evening).collect(),
            }
        })
        .await?;
    Ok(Json(view))
}

fn check_shock(shock: &Shock) -> ApiResult<()> {
    if shock.is_reasonable() {
        return Ok(());
    }
    let message = "moves can be from -90 to 200 percent, rates 1,000 basis points either way, \
                   volatility 100 points and up to 365 days";
    Err(ApiError::new(StatusCode::BAD_REQUEST, message))
}

/// Unlike a scenario, this really moves the market for everyone.
async fn shock_market(State(desk): State<Desk>, body: Body<Shock>) -> ApiResult<Response> {
    let Json(shock) = body?;
    check_shock(&shock)?;
    desk.call(move |engine| market::shock(engine, &shock)).await?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SplitBody {
    symbol: String,
    /// How many shares each one becomes.
    into: u32,
}

/// Splits a stock now, instead of waiting for a planned split.
async fn split_stock(State(desk): State<Desk>, body: Body<SplitBody>) -> ApiResult<Response> {
    let Json(SplitBody { symbol, into }) = body?;
    desk.call(move |engine| market::split(engine, &symbol, into)).await??;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
struct EndDay {
    /// How many business days to skip ahead.
    days: Option<u32>,
}

async fn end_day(
    State(desk): State<Desk>,
    query: Result<Query<EndDay>, QueryRejection>,
) -> ApiResult<Response> {
    let days = query?.0.days.unwrap_or(1);
    if !(1..=MAX_DAYS).contains(&days) {
        let message = format!("choose between 1 and {MAX_DAYS} days");
        return Err(ApiError::new(StatusCode::BAD_REQUEST, message));
    }
    let date = desk
        .call(move |engine| {
            for _ in 1..days {
                market::next_day(engine)?;
            }
            market::next_day(engine)
        })
        .await??;
    Ok(Json(json!({ "date": date })).into_response())
}

async fn health(State(desk): State<Desk>) -> ApiResult<Response> {
    desk.call(|_| ()).await?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}
