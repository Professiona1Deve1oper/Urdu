//! The HTTP interface: turns JSON into domain requests, and domain answers into JSON.
//!
//! There are no logins. The server is meant to be reached from the same computer only.

use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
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
    desk::{Desk, Stopped},
    domain::{
        AccountId, AccountSummary, Error, Limits, Money, Order, OrderId, OrderRequest, Price,
        Pricing, Qty, Quote, Recorded, Side, Status, TimeInForce,
    },
};

const DEFAULT_PAGE: usize = 50;
const MAX_PAGE: usize = 500;

pub fn router(desk: Desk) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
        .route("/health", get(health))
        .route("/api/quotes", get(quotes))
        .route("/api/session/close", post(close_session))
        .route("/api/accounts", get(accounts).post(open_account))
        .route("/api/accounts/{id}", get(account))
        .route("/api/accounts/{id}/halt", post(halt))
        .route("/api/accounts/{id}/resume", post(resume))
        .route("/api/orders", get(orders).post(place))
        .route("/api/orders/{id}", get(order).patch(amend))
        .route("/api/orders/{id}/cancel", post(cancel))
        .layer(middleware::from_fn(same_origin))
        .with_state(desk)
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
    /// Day for limit orders and immediate-or-cancel for market orders, unless given.
    time_in_force: Option<TimeInForce>,
}

impl TryFrom<PlaceOrder> for OrderRequest {
    type Error = ApiError;

    fn try_from(body: PlaceOrder) -> ApiResult<Self> {
        let bad = |message| Err(ApiError::new(StatusCode::BAD_REQUEST, message));
        let (pricing, usual) = match (body.r#type, body.limit_price) {
            (OrderType::Market, None) => (Pricing::Market, TimeInForce::Ioc),
            (OrderType::Limit, Some(price)) => (Pricing::Limit(price), TimeInForce::Day),
            (OrderType::Market, Some(_)) => return bad("a market order has no limit_price"),
            (OrderType::Limit, None) => return bad("a limit order needs a limit_price"),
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
        let (r#type, limit_price) = match order.pricing {
            Pricing::Market => (OrderType::Market, None),
            Pricing::Limit(price) => (OrderType::Limit, Some(price)),
        };
        OrderView {
            id: order.id,
            client_order_id: request.client_order_id.clone(),
            account: request.account,
            symbol: request.symbol.clone(),
            side: request.side,
            r#type,
            time_in_force: request.time_in_force,
            qty: order.qty,
            limit_price,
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

    fn find(engine: &crate::domain::Engine, id: OrderId) -> Result<Self, Error> {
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
    let order = desk
        .call(move |engine| {
            engine.amend(id, body.qty, body.limit_price)?;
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
