//! The HTTP interface: turns JSON into domain requests, and domain answers into JSON.
//!
//! There are no logins. The server is meant to be reached from the same computer only.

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
        AccountId, AccountSummary, Amendment, Engine, Error, Event, Limits, Money, Order, OrderId,
        OrderRequest, Price, Pricing, Qty, Quote, Recorded, Side, Status, TimeInForce,
    },
    market::{Point, SharedHistory},
};

const DEFAULT_PAGE: usize = 50;
const MAX_PAGE: usize = 500;

#[derive(Clone, FromRef)]
struct App {
    desk: Desk,
    bot: SharedBot,
    history: SharedHistory,
}

pub fn router(desk: Desk, bot: SharedBot, history: SharedHistory) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
        .route("/chart.js", get(|| async { script(include_str!("../static/chart.js")) }))
        .route("/health", get(health))
        .route("/api/quotes", get(quotes))
        .route("/api/session/close", post(close_session))
        .route("/api/chart", get(chart))
        .route("/api/bot", get(bot_status))
        .route("/api/bot/start", post(start_bot))
        .route("/api/bot/stop", post(stop_bot))
        .route("/api/accounts", get(accounts).post(open_account))
        .route("/api/accounts/{id}", get(account))
        .route("/api/accounts/{id}/halt", post(halt))
        .route("/api/accounts/{id}/resume", post(resume))
        .route("/api/orders", get(orders).post(place))
        .route("/api/orders/{id}", get(order).patch(amend))
        .route("/api/orders/{id}/cancel", post(cancel))
        .layer(middleware::from_fn(same_origin))
        .with_state(App { desk, bot, history })
}

fn script(source: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], source)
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

#[derive(Serialize)]
struct AccountView {
    id: AccountId,
    name: String,
    halted: Option<String>,
    deposited: Money,
    cash: Money,
    reserved: Money,
    buying_power: Money,
    equity: Money,
    realized: Money,
    unrealized: Money,
    fees: Money,
    limits: Limits,
    positions: Vec<PositionView>,
}

#[derive(Serialize)]
struct PositionView {
    symbol: String,
    qty: Qty,
    avg_cost: Option<String>,
    market_value: Money,
    unrealized: Money,
    realized: Money,
}

impl From<AccountSummary> for AccountView {
    fn from(summary: AccountSummary) -> Self {
        let account = summary.account;
        AccountView {
            id: account.id,
            name: account.name,
            halted: account.halted,
            deposited: account.deposited,
            cash: account.cash,
            reserved: summary.reserved,
            buying_power: summary.buying_power,
            equity: summary.equity,
            realized: summary.realized,
            unrealized: summary.unrealized,
            fees: account.fees,
            limits: account.limits,
            positions: summary
                .positions
                .into_iter()
                .map(|position| PositionView {
                    avg_cost: average(position.cost, position.qty),
                    symbol: position.symbol,
                    qty: position.qty,
                    market_value: position.market_value,
                    unrealized: position.unrealized,
                    realized: position.realized,
                })
                .collect(),
        }
    }
}

/// An average price with 4 decimals. It is only for display; the exact totals are kept instead.
fn average(total: Money, qty: Qty) -> Option<String> {
    if qty == 0 {
        return None;
    }
    let ten_thousandths = i128::from(total.cents()) * 100 / i128::from(qty);
    Some(format!("{}.{:04}", ten_thousandths / 10_000, ten_thousandths % 10_000))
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
            engine.summary(id)
        })
        .await??;
    Ok((StatusCode::CREATED, Json(AccountView::from(summary))).into_response())
}

async fn account(State(desk): State<Desk>, id: Id) -> ApiResult<Json<AccountView>> {
    let Path(id) = id?;
    let summary = desk.call(move |engine| engine.summary(id)).await??;
    Ok(Json(summary.into()))
}

async fn halt(State(desk): State<Desk>, id: Id, body: Body<Halt>) -> ApiResult<Json<AccountView>> {
    let (Path(id), Json(body)) = (id?, body?);
    let summary = desk
        .call(move |engine| {
            engine.halt(id, &body.reason)?;
            engine.summary(id)
        })
        .await??;
    Ok(Json(summary.into()))
}

async fn resume(State(desk): State<Desk>, id: Id) -> ApiResult<Json<AccountView>> {
    let Path(id) = id?;
    let summary = desk
        .call(move |engine| {
            engine.resume(id)?;
            engine.summary(id)
        })
        .await??;
    Ok(Json(summary.into()))
}

// ---- Orders ----

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum OrderType {
    Market,
    Limit,
    Stop,
    StopLimit,
}

impl From<Pricing> for OrderType {
    fn from(pricing: Pricing) -> Self {
        match pricing {
            Pricing::Market => OrderType::Market,
            Pricing::Limit(_) => OrderType::Limit,
            Pricing::Stop { limit: None, .. } => OrderType::Stop,
            Pricing::Stop { limit: Some(_), .. } => OrderType::StopLimit,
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
    /// Immediate-or-cancel for market orders and day for all others, unless given.
    time_in_force: Option<TimeInForce>,
}

impl TryFrom<PlaceOrder> for OrderRequest {
    type Error = ApiError;

    fn try_from(body: PlaceOrder) -> ApiResult<Self> {
        let bad = |message| Err(ApiError::new(StatusCode::BAD_REQUEST, message));
        let pricing = match (body.r#type, body.limit_price, body.stop_price) {
            (OrderType::Market, None, None) => Pricing::Market,
            (OrderType::Limit, Some(limit), None) => Pricing::Limit(limit),
            (OrderType::Stop, None, Some(stop)) => Pricing::Stop { stop, limit: None },
            (OrderType::StopLimit, limit @ Some(_), Some(stop)) => Pricing::Stop { stop, limit },
            (OrderType::Market, ..) => return bad("a market order has no prices"),
            (OrderType::Limit, ..) => return bad("a limit order needs only a limit_price"),
            (OrderType::Stop, ..) => return bad("a stop order needs only a stop_price"),
            (OrderType::StopLimit, ..) => {
                return bad("a stop_limit order needs a stop_price and a limit_price");
            }
        };
        let usual = match pricing {
            Pricing::Market => TimeInForce::Ioc,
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
    /// For stop orders: whether the stop price has been reached.
    triggered: bool,
    status: Status,
    filled: Qty,
    avg_price: Option<String>,
    fees: Money,
    reason: Option<String>,
    placed_at: u64,
    updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    history: Option<Vec<Recorded>>,
}

impl OrderView {
    fn new(order: &Order, history: &[Recorded]) -> Self {
        let request = &order.request;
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
            triggered: order.is_triggered(),
            status: order.status,
            filled: order.filled,
            avg_price: average(order.filled_value, order.filled),
            fees: order.fees,
            reason: order.reason.clone(),
            placed_at: history.first().map_or(0, |event| event.at),
            updated_at: history.last().map_or(0, |event| event.at),
            history: None,
        }
    }

    fn find(engine: &Engine, id: OrderId) -> Result<Self, Error> {
        Ok(OrderView::new(engine.order(id)?, engine.order_history(id)))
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
                    .map(|order| OrderView::new(order, engine.order_history(order.id)))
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
    let change = Amendment { qty: body.qty, limit: body.limit_price, stop: body.stop_price };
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
            if !engine.quotes().any(|quote| quote.symbol == symbol) {
                return Err(Error::NotFound("symbol"));
            }
            let points = history.lock().expect("the history never panics").points(&symbol);
            let since = points.first().map_or(u64::MAX, |point| point.at);
            let (mut trades, mut orders) = (Vec::new(), Vec::new());
            for order in engine.orders(account).filter(|order| order.request.symbol == symbol) {
                let events = engine.order_history(order.id);
                if order.status.is_open() {
                    orders.push(OrderView::new(order, events));
                }
                for recorded in events.iter().filter(|recorded| recorded.at >= since) {
                    if let Event::OrderFilled { qty, price, .. } = recorded.event {
                        let (at, side) = (recorded.at, order.request.side);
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

// ---- Market and server ----

async fn quotes(State(desk): State<Desk>) -> ApiResult<Json<Vec<Quote>>> {
    Ok(Json(desk.call(|engine| engine.quotes().cloned().collect()).await?))
}

async fn close_session(State(desk): State<Desk>) -> ApiResult<Response> {
    let expired = desk.call(|engine| engine.close_session()).await?;
    Ok(Json(json!({ "expired": expired })).into_response())
}

async fn health(State(desk): State<Desk>) -> ApiResult<Response> {
    desk.call(|_| ()).await?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}
