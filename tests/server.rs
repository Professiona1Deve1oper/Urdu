//! The HTTP interface and the journal, tested together.

use std::path::Path;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use urdu::{
    api,
    bot::SharedBot,
    desk::Desk,
    domain::{Limits, Money},
    journal::Journal,
    market::{self, SharedHistory},
};

fn start(path: &Path) -> Router {
    api::router(
        Desk::start(Journal::open(path).unwrap()).unwrap(),
        SharedBot::default(),
        SharedHistory::default(),
    )
}

async fn start_new(path: &Path) -> Router {
    let desk = Desk::start(Journal::open(path).unwrap()).unwrap();
    desk.call(|engine| {
        market::list_products(engine).unwrap();
        engine.open_account("Test", Money::from_cents(100_000_00), Limits::default()).unwrap();
    })
    .await
    .unwrap();
    api::router(desk, SharedBot::default(), SharedHistory::default())
}

async fn send(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn get(app: &Router, path: &str) -> Value {
    let (status, body) = send(app, "GET", path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn download(app: &Router, path: &str) -> String {
    let request = Request::builder().uri(path).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/csv; charset=utf-8");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn limit_order(id: &str, qty: u64, price: &str) -> Value {
    json!({
        "account": 1, "client_order_id": id, "symbol": "NOVA", "side": "buy",
        "type": "limit", "qty": qty, "limit_price": price
    })
}

#[tokio::test]
async fn an_order_can_be_placed_amended_and_canceled() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;

    let (status, order) = send(&app, "POST", "/api/orders", limit_order("a", 10, "150.00")).await;
    assert_eq!(status, StatusCode::CREATED, "{order}");
    assert_eq!(order["status"], "new");
    assert_eq!(order["time_in_force"], "day");
    let (status, again) = send(&app, "POST", "/api/orders", limit_order("a", 10, "150.00")).await;
    assert_eq!((status, &again["id"]), (StatusCode::OK, &order["id"]));

    let (status, order) = send(&app, "PATCH", "/api/orders/1", json!({ "qty": 5 })).await;
    assert_eq!((status, &order["qty"]), (StatusCode::OK, &json!(5)));
    assert_eq!(get(&app, "/api/accounts/1").await["reserved"], "750.38");

    let (status, order) = send(&app, "POST", "/api/orders/1/cancel", Value::Null).await;
    assert_eq!((status, &order["status"]), (StatusCode::OK, &json!("canceled")));
    assert_eq!(get(&app, "/api/orders?account=1&open=true").await, json!([]));
    let history = get(&app, "/api/orders/1").await["history"].as_array().unwrap().len();
    assert_eq!(history, 3);
}

#[tokio::test]
async fn errors_have_a_fitting_status_and_a_message() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    send(&app, "POST", "/api/orders", limit_order("a", 1, "150.00")).await;

    let mut number = limit_order("b", 1, "1");
    number["limit_price"] = json!(150.1);
    let cases = [
        ("POST", "/api/orders", limit_order("a", 2, "150.00"), 409),
        ("POST", "/api/orders", limit_order("b", 1, "150.001"), 400),
        ("POST", "/api/orders", number, 422),
        ("POST", "/api/orders", limit_order("b", 0, "150.00"), 400),
        ("PATCH", "/api/orders/1", json!({ "qty": 9_000 }), 422),
        ("GET", "/api/orders/99", Value::Null, 404),
        ("GET", "/api/orders/x", Value::Null, 400),
        ("GET", "/api/orders", Value::Null, 400),
        ("GET", "/api/accounts/99", Value::Null, 404),
    ];
    for (method, path, body, expected) in cases {
        let (status, answer) = send(&app, method, path, body).await;
        assert_eq!(status.as_u16(), expected, "{method} {path}: {answer}");
        assert!(answer["error"].is_string(), "{method} {path}: {answer}");
    }
}

#[tokio::test]
async fn the_bot_starts_and_stops_with_an_account_of_its_own() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    assert_eq!(get(&app, "/api/bot").await["running"], false);
    for _ in 0..2 {
        let (_, bot) = send(&app, "POST", "/api/bot/start", Value::Null).await;
        assert_eq!((&bot["running"], &bot["account"]), (&json!(true), &json!(2)));
        let (_, bot) = send(&app, "POST", "/api/bot/stop", Value::Null).await;
        assert_eq!(bot["running"], false);
    }
    assert_eq!(get(&app, "/api/accounts").await.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_chart_shows_prices_trades_and_open_orders() {
    let folder = tempfile::tempdir().unwrap();
    let desk = Desk::start(Journal::open(&folder.path().join("urdu.db")).unwrap()).unwrap();
    let history = SharedHistory::default();
    let recorder = history.clone();
    desk.call(move |engine| {
        market::list_products(engine).unwrap();
        engine.open_account("Test", Money::from_cents(100_000_00), Limits::default()).unwrap();
        for _ in 0..1_000 {
            market::tick(engine);
            recorder.lock().unwrap().record(engine);
        }
    })
    .await
    .unwrap();
    let app = api::router(desk, SharedBot::default(), history);

    let market = json!({
        "account": 1, "client_order_id": "m", "symbol": "NOVA", "side": "buy",
        "type": "market", "qty": 5
    });
    send(&app, "POST", "/api/orders", market).await;
    send(&app, "POST", "/api/orders", limit_order("open", 1, "1.00")).await;

    let chart = get(&app, "/api/chart?account=1&symbol=NOVA").await;
    assert_eq!(chart["points"].as_array().unwrap().len(), 900);
    let trade = &chart["trades"][0];
    assert_eq!((&trade["side"], &trade["qty"]), (&json!("buy"), &json!(5)));
    assert_eq!(chart["orders"][0]["limit_price"], "1.00");
    let other = get(&app, "/api/chart?account=1&symbol=HELX").await;
    assert_eq!((&other["trades"], &other["orders"]), (&json!([]), &json!([])));
    let (status, _) = send(&app, "GET", "/api/chart?account=1&symbol=NOPE", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn accounts_trade_with_each_other_over_http() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let second = json!({ "name": "Second", "deposit": "1000000.00" });
    let (status, second) = send(&app, "POST", "/api/accounts", second).await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let ask: f64 = get(&app, "/api/book?symbol=NOVA").await["asks"][0]["price"]
        .as_str()
        .and_then(|price| price.parse().ok())
        .unwrap();
    // The best seller by far.
    let price = format!("{:.2}", ask + 5.0);
    let mut sell = limit_order("sell", 10, &price);
    sell["side"] = "sell".into();
    send(&app, "POST", "/api/orders", sell).await;
    let book = get(&app, "/api/book?symbol=NOVA&account=1").await;
    assert_eq!(book["asks"][1], json!({ "price": price, "qty": 10, "own": 10 }));
    let mut buy = limit_order("buy", 2_000, &price);
    buy["account"] = second["id"].clone();
    let (_, buy) = send(&app, "POST", "/api/orders", buy).await;
    let sold = get(&app, "/api/orders/1").await;
    assert_eq!((&sold["status"], &sold["avg_price"]), (&json!("filled"), &json!(price)));
    assert_eq!(sold["history"][1]["event"]["with"], buy["id"], "{sold}");
    let (status, _) = send(&app, "GET", "/api/book?symbol=NOPE", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn account_rules_survive_a_restart_and_cover_options() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let rules = json!({ "banned": ["NOVA"], "max_share_pct": 5 });
    let (status, account) = send(&app, "POST", "/api/accounts/1/rules", rules).await;
    assert_eq!((status, &account["limits"]["max_share_pct"]), (StatusCode::OK, &json!(5)));
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let app = start(&path);
    let market = get(&app, "/api/market").await;
    let instruments = market["instruments"].as_array().unwrap();
    let is_option = |i: &&Value| i["product"]["type"] == "option";
    let option = instruments
        .iter()
        .filter(is_option)
        .find(|i| i["product"]["underlying"] == "NOVA")
        .unwrap();
    let order = json!({
        "account": 1, "client_order_id": "o", "symbol": option["symbol"], "side": "buy",
        "type": "market", "qty": 1
    });
    let (_, order) = send(&app, "POST", "/api/orders", order).await;
    assert!(order["reason"].as_str().unwrap().contains("may not trade NOVA"), "{order}");
}

/// Notes what the account has after each action, and later looks back at every one of them.
#[tokio::test]
async fn the_past_is_exactly_as_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let mut seen = Vec::new();
    for n in 0..12 {
        let symbol = ["NOVA", "ATLS"][n % 2];
        let order = json!({
            "account": 1, "client_order_id": format!("o{n}"), "symbol": symbol,
            "side": if n % 5 == 4 { "sell" } else { "buy" }, "type": "market", "qty": 3 + n
        });
        send(&app, "POST", "/api/orders", order).await;
        if n % 4 == 3 {
            send(&app, "POST", "/api/day/end", json!({})).await;
        }
        let past = get(&app, "/api/accounts/1/past").await;
        assert_eq!(past["step"], past["steps"]);
        seen.push((past["step"].clone(), past, get(&app, "/api/accounts/1").await));
    }
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let app = start(&path);
    for (step, then, account) in seen {
        let mut past = get(&app, &format!("/api/accounts/1/past?step={step}")).await;
        assert_eq!((&past["cash"], &past["fees"]), (&account["cash"], &account["fees"]));
        for position in past["positions"].as_array().unwrap() {
            let mut held = account["positions"].as_array().unwrap().iter();
            let held = held.find(|held| held["symbol"] == position["symbol"]).unwrap();
            assert_eq!(position["qty"], held["qty"]);
            assert_eq!(position["avg_cost"], held["avg_cost"]);
        }
        past["steps"] = then["steps"].clone();
        assert_eq!(past, then, "it looks the same as when it was the present");
    }
    let first = get(&app, "/api/accounts/1/past?step=1").await;
    assert_eq!((&first["cash_before"], &first["cash"]), (&json!("0.00"), &json!("100000.00")));
    for wrong in ["/api/accounts/1/past?step=0", "/api/accounts/1/past?step=9999"] {
        let (status, _) = send(&app, "GET", wrong, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn a_profit_is_broken_down_over_http() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let order = json!({
        "account": 1, "client_order_id": "a", "symbol": "NOVA", "side": "buy", "type": "market", "qty": 9
    });
    send(&app, "POST", "/api/orders", order).await;
    send(&app, "POST", "/api/day/end", json!({})).await;
    let first = get(&app, "/api/accounts/1/profit?date=2027-01-04").await;
    assert_eq!((&first["since"], &first["parts"][0]["cause"]), (&Value::Null, &json!("trades")));
    let today = get(&app, "/api/accounts/1/profit").await;
    assert_eq!((&today["date"], &today["since"]), (&json!("2027-01-05"), &json!("2027-01-04")));
    let day = get(&app, "/api/accounts/1").await["profit_today"].clone();
    assert_eq!(today["total"], day);
    let (status, _) =
        send(&app, "GET", "/api/accounts/1/profit?date=2026-01-01", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn volatility_is_kept_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    send(&app, "POST", "/api/day/end", json!({})).await;
    send(&app, "POST", "/api/market/shock", json!({ "volatility": 12 })).await;
    let before = get(&app, "/api/market/volatility/NOVA").await;
    assert!(before["now"].as_f64().unwrap() > 35.0, "{before}");
    assert_eq!(before["evenings"].as_array().unwrap().len(), 1);
    let prices = get(&app, "/api/market").await;
    let is_nova = |instrument: &&Value| instrument["symbol"] == "NOVA";
    let nova = prices["instruments"].as_array().unwrap().iter().find(is_nova).unwrap();
    assert_eq!(nova["next_report"], json!({ "date": "2027-01-26", "typical_move": 6.0 }));
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let app = start(&path);
    assert_eq!(get(&app, "/api/market/volatility/NOVA").await, before);
    assert_eq!(get(&app, "/api/market").await["rates"], prices["rates"]);
    let (status, _) = send(&app, "GET", "/api/market/volatility/EURUSD", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_monthly_report_is_a_page() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let (status, _) = send(&app, "GET", "/api/accounts/1/report", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    send(&app, "POST", "/api/day/end", json!({})).await;
    let report = get(&app, "/api/accounts/1/report").await;
    assert_eq!((&report["month"], &report["to"]), (&json!("2027-01-01"), &json!("2027-01-04")));
    assert_eq!(get(&app, "/api/accounts/1/report?month=2027-01").await, report);
    let (status, _) = send(&app, "GET", "/api/accounts/1/report?month=2027", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for path in ["/report", "/report.js", "/common.js", "/common.css"] {
        let request = Request::get(path).body(Body::empty()).unwrap();
        assert_eq!(app.clone().oneshot(request).await.unwrap().status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn an_option_is_used_over_http() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let symbol = "NOVA-15JAN27-175C";
    let order = json!({
        "account": 1, "client_order_id": "a", "symbol": symbol, "side": "buy", "type": "market", "qty": 2
    });
    let (_, order) = send(&app, "POST", "/api/orders", order).await;
    assert_eq!(order["status"], "filled", "{order}");
    let position = get(&app, "/api/accounts/1").await["positions"][0].clone();
    assert_eq!((&position["symbol"], &position["use_tonight"]), (&json!(symbol), &json!(false)));
    let body = |qty| json!({ "symbol": symbol, "qty": qty });
    let (status, used) = send(&app, "POST", "/api/accounts/1/use", body(1)).await;
    assert_eq!((status, &used["price"]), (StatusCode::OK, &position["worth_now"]));
    assert_eq!(get(&app, "/api/accounts/1").await["positions"][0]["qty"], 1);
    let (status, _) = send(&app, "POST", "/api/accounts/1/use", body(2)).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_hedge_goes_on_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let hedge = json!({ "symbol": "NOVA", "band": 5 });
    let (status, hedges) = send(&app, "POST", "/api/accounts/1/hedge", hedge).await;
    assert_eq!((status, &hedges[0]["band"]), (StatusCode::OK, &json!(5)));
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let app = start(&path);
    assert_eq!(get(&app, "/api/accounts/1").await["hedges"], hedges);
    let order = json!({
        "account": 1, "client_order_id": "a", "symbol": "NOVA", "side": "buy", "type": "market", "qty": 9
    });
    send(&app, "POST", "/api/orders", order).await;
    send(&app, "POST", "/api/market/shock", json!({ "stocks": 1 })).await;
    let orders = get(&app, "/api/orders?account=1").await;
    assert_eq!((&orders[0]["side"], &orders[0]["qty"]), (&json!("sell"), &json!(9)));
    let off = json!({ "symbol": "NOVA", "band": null });
    let (_, hedges) = send(&app, "POST", "/api/accounts/1/hedge", off).await;
    assert_eq!(hedges, json!([]));
}

#[tokio::test]
async fn an_account_is_rebalanced_over_http() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let targets = json!({ "NOVA": 10, "ATLS": 5 });
    let path = "/api/accounts/1/rebalance";
    let body = json!({ "targets": targets });
    let (_, plan) = send(&app, "POST", &format!("{path}/preview"), body).await;
    assert_eq!((&plan[0]["symbol"], &plan[1]["target_pct"]), (&json!("ATLS"), &json!(10)));
    let body = json!({ "client_order_id": "r", "targets": targets });
    let (status, orders) = send(&app, "POST", path, body).await;
    assert_eq!((status, orders.as_array().unwrap().len()), (StatusCode::CREATED, 2));
    assert_eq!(orders[0]["qty"], plan[0]["change"]);
    let body = json!({ "client_order_id": "r", "targets": { "NOVA": -1 } });
    let (status, _) = send(&app, "POST", path, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn a_pair_trades_over_http_or_waits_through_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let mut pair = json!({
        "account": 1, "client_order_id": "p1", "side": "buy",
        "first": "NOVA", "first_qty": 1, "second": "ATLS", "second_qty": 2
    });
    let (status, traded) = send(&app, "POST", "/api/pairs", pair.clone()).await;
    assert_eq!((status, &traded["status"]), (StatusCode::CREATED, &json!("traded")), "{traded}");
    let (_, again) = send(&app, "POST", "/api/pairs", pair.clone()).await;
    assert_eq!(again, traded);
    pair["client_order_id"] = json!("p2");
    pair["limit"] = json!("0.5");
    let (_, waiting) = send(&app, "POST", "/api/pairs", pair).await;
    assert_eq!(waiting["status"], "waiting", "{waiting}");
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let app = start(&path);
    assert_eq!(get(&app, "/api/pairs?account=1").await, json!([waiting, traded]));
    let (status, canceled) = send(&app, "POST", "/api/pairs/2/cancel", Value::Null).await;
    assert_eq!((status, &canceled["status"]), (StatusCode::OK, &json!("ended")));
    let (status, _) = send(&app, "POST", "/api/pairs/2/cancel", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let chart = get(&app, "/api/pairs/chart?account=1&first=NOVA&second=ATLS").await;
    assert_eq!(chart["first"], "NOVA");
    send(&app, "POST", "/api/market/split", json!({ "symbol": "NOVA", "into": 2 })).await;
    let pairs = get(&app, "/api/pairs?account=1").await;
    assert_eq!((&pairs[1]["first_qty"], &pairs[1]["undo"]), (&json!(1), &json!([2, 2])));
}

#[tokio::test]
async fn an_alert_is_set_over_http_and_goes_off_after_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let alert = json!({ "account": 1, "symbol": "NOVA", "price": "150.00" });
    let (status, set) = send(&app, "POST", "/api/alerts", alert.clone()).await;
    assert_eq!((status, &set["rises"]), (StatusCode::CREATED, &json!(false)));
    let (status, _) = send(&app, "POST", "/api/alerts", alert).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "it is there already");
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let app = start(&path);
    assert_eq!(get(&app, "/api/accounts/1").await["alerts"], json!([set]));
    send(&app, "POST", "/api/market/shock", json!({ "stocks": -30 })).await;
    let alerts = get(&app, "/api/accounts/1").await["alerts"].clone();
    assert!(alerts[0]["reached_at"].as_u64().is_some(), "{alerts}");
    let (status, _) = send(&app, "POST", "/api/alerts/1/remove", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(get(&app, "/api/accounts/1").await["alerts"], json!([]));
    let (status, _) = send(&app, "POST", "/api/alerts/1/remove", Value::Null).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_split_survives_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let mut order = json!({
        "account": 1, "client_order_id": "a", "symbol": "ORBT", "side": "buy", "type": "market",
        "time_in_force": "ioc", "qty": 10
    });
    send(&app, "POST", "/api/orders", order.clone()).await;
    order["client_order_id"] = json!("b");
    order["type"] = json!("limit");
    order["limit_price"] = json!("200.00");
    order["time_in_force"] = json!("gtc");
    send(&app, "POST", "/api/orders", order).await;
    let split = json!({ "symbol": "ORBT", "into": 4 });
    let (status, _) = send(&app, "POST", "/api/market/split", split).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) =
        send(&app, "POST", "/api/market/split", json!({ "symbol": "ORBT", "into": 3 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let seen = async |app: &Router| {
        let paths = ["/api/accounts/1", "/api/orders/1", "/api/orders/2", "/api/market"];
        let mut seen = Vec::new();
        for path in paths {
            seen.push(get(app, path).await);
        }
        seen
    };
    let before = seen(&app).await;
    assert_eq!(before[0]["positions"][0]["qty"], 40);
    let order = &before[2];
    assert_eq!((&order["qty"], &order["limit_price"]), (&json!(40), &json!("50.00")));
    drop(app);
    assert_eq!(seen(&start_new(&path).await).await, before);
}

#[tokio::test]
async fn the_closing_auction_is_announced_and_held() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let order = json!({
        "account": 1, "client_order_id": "c", "symbol": "NOVA", "side": "buy", "type": "market",
        "time_in_force": "close", "qty": 10
    });
    let (_, order) = send(&app, "POST", "/api/orders", order).await;
    assert_eq!(order["status"], "new", "{order}");
    let auction = get(&app, "/api/book?symbol=NOVA").await["auction"].clone();
    assert!(auction["qty"].as_u64().unwrap() >= 10, "{auction}");
    assert_eq!(get(&app, "/api/book?symbol=OIL-JAN27").await["auction"], Value::Null);
    send(&app, "POST", "/api/day/end", Value::Null).await;
    let order = get(&app, "/api/orders/1").await;
    assert_eq!((&order["status"], &order["avg_price"]), (&json!("filled"), &auction["price"]));
    let market = get(&app, "/api/market").await;
    let nova =
        market["instruments"].as_array().unwrap().iter().find(|i| i["symbol"] == "NOVA").unwrap();
    assert_eq!(nova["last_close"], auction["price"]);
}

#[tokio::test]
async fn a_block_is_placed_over_http() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let second = json!({ "name": "Second", "deposit": "100000.00" });
    send(&app, "POST", "/api/accounts", second).await;
    let block = |qty| {
        json!({
            "client_order_id": "b", "symbol": "NOVA", "side": "buy", "type": "limit",
            "limit_price": "150.00",
            "shares": [{ "account": 1, "qty": 10 }, { "account": 2, "qty": qty }]
        })
    };
    let (status, orders) = send(&app, "POST", "/api/blocks", block(20)).await;
    assert_eq!(status, StatusCode::CREATED, "{orders}");
    assert_eq!((&orders[1]["account"], &orders[1]["qty"]), (&json!(2), &json!(20)));
    assert_eq!((&orders[0]["block"], &orders[1]["block"]), (&json!(1), &json!(1)));
    assert_eq!(send(&app, "POST", "/api/blocks", block(20)).await.1, orders);
    let (status, _) = send(&app, "POST", "/api/blocks", block(21)).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn other_websites_cannot_send_orders() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    for (origin, expected) in
        [("http://evil.example", 403), ("null", 403), ("http://localhost:8080", 200)]
    {
        let request = Request::post("/api/day/end")
            .header("host", "localhost:8080")
            .header("origin", origin)
            .body(Body::empty())
            .unwrap();
        let status = app.clone().oneshot(request).await.unwrap().status();
        assert_eq!(status.as_u16(), expected, "{origin}");
    }
}

#[tokio::test]
async fn everything_survives_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let paths = ["/api/accounts/1", "/api/orders?account=1", "/api/orders/2", "/api/market"];

    let mut before = Vec::new();
    {
        let app = start_new(&path).await;
        let market = json!({
            "account": 1, "client_order_id": "m", "symbol": "HELX", "side": "buy",
            "type": "market", "qty": 20
        });
        let (_, order) = send(&app, "POST", "/api/orders", market).await;
        assert_eq!(order["status"], "filled");
        send(&app, "POST", "/api/orders", limit_order("open", 10, "150.00")).await;
        for path in paths {
            before.push(get(&app, path).await);
        }
        let taken = Journal::open(&path);
        assert!(taken.is_err(), "a second server must not open the same file");
    }
    // The engine thread closes the file shortly after the last handle is dropped.
    let mut reopened = Journal::open(&path);
    for _ in 0..50 {
        if reopened.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        reopened = Journal::open(&path);
    }
    drop(reopened.unwrap());

    let app = start(&path);
    for (path, before) in paths.into_iter().zip(before) {
        assert_eq!(get(&app, path).await, before, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn orders_sent_at_the_same_time_cannot_overspend() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let tasks: Vec<_> = (0..100)
        .map(|n| {
            let app = app.clone();
            // Every order is sent twice, and there is cash for only 13 of them.
            let body = limit_order(&format!("order-{}", n / 2), 50, "150.00");
            tokio::spawn(async move { send(&app, "POST", "/api/orders", body).await })
        })
        .collect();
    for task in tasks {
        assert!(task.await.unwrap().0.is_success());
    }
    let all = get(&app, "/api/orders?account=1&limit=500").await;
    assert_eq!(all.as_array().unwrap().len(), 50);
    let open = get(&app, "/api/orders?account=1&open=true").await;
    assert_eq!(open.as_array().unwrap().len(), 13);
}

#[tokio::test]
async fn repos_risk_and_the_calendar_work_over_http() {
    let folder = tempfile::tempdir().unwrap();
    let app = start_new(&folder.path().join("urdu.db")).await;
    let market = get(&app, "/api/market").await;
    assert_eq!(market["date"], "2027-01-04");
    assert_eq!(market["rates"]["curve"].as_array().unwrap().len(), 6);
    let find = |symbol: &str| {
        let list = market["instruments"].as_array().unwrap();
        list.iter().find(|instrument| instrument["symbol"] == symbol).unwrap().clone()
    };
    assert!(find("GOV-JAN37")["bond"]["yield_to_maturity"].as_f64().unwrap() > 3.0);
    assert!(find("NOVA-15JAN27-185C")["greeks"]["delta"].as_f64().unwrap() > 0.4);

    let bonds = json!({
        "account": 1, "client_order_id": "b", "symbol": "GOV-JAN37", "side": "buy",
        "type": "market", "qty": 20
    });
    send(&app, "POST", "/api/orders", bonds).await;
    let repo = json!({
        "account": 1, "direction": "borrow", "symbol": "GOV-JAN37", "qty": 20, "days": 1
    });
    let (status, answer) = send(&app, "POST", "/api/repos", repo.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let (status, _) = send(&app, "POST", "/api/repos", repo).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(get(&app, "/api/repos?account=1").await[0]["interest"], "0.00");

    let risk = get(&app, "/api/accounts/1/risk").await;
    assert!(risk["sensitivities"][1]["profit"].as_f64().unwrap() < 0.0, "{risk}");
    let higher = json!({ "rates": 100.0 });
    let (_, answer) = send(&app, "POST", "/api/accounts/1/scenario", higher.clone()).await;
    assert!(answer["profit"].as_f64().unwrap() < -1_000.0, "{answer}");
    let (status, _) = send(&app, "POST", "/api/market/shock", json!({ "stocks": -99.0 })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(&app, "POST", "/api/market/shock", higher).await;
    assert_eq!(status, StatusCode::OK);

    let (_, day) = send(&app, "POST", "/api/day/end", Value::Null).await;
    assert_eq!(day["date"], "2027-01-05");
    assert_eq!(get(&app, "/api/repos?account=1").await, json!([]));
    let (_, day) = send(&app, "POST", "/api/day/end?days=5", Value::Null).await;
    assert_eq!(day["date"], "2027-01-12");
    let (status, _) = send(&app, "POST", "/api/day/end?days=999", Value::Null).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let performance = get(&app, "/api/accounts/1/performance").await;
    assert_eq!(performance["days"].as_array().unwrap().len(), 6);
    assert_eq!(performance["days"][0]["date"], "2027-01-04");
    assert!(performance["volatility"].is_number());
    let activity = get(&app, "/api/accounts/1/activity").await;
    let mut types = activity.as_array().unwrap().iter().map(|entry| &entry["event"]["type"]);
    assert_eq!(types.next().unwrap(), "interest_paid", "the newest comes first");
    assert!(types.any(|kind| kind == "repo_closed"), "{activity}");

    // The bonds were bought on the first day, although nine days have passed.
    let trades = download(&app, "/api/accounts/1/trades.csv").await;
    let rows: Vec<&str> = trades.lines().collect();
    assert!(rows.len() >= 2 && rows[1].starts_with("2027-01-04,"), "{trades}");
    let columns = rows[0].split(',').count();
    assert!(rows.iter().all(|row| row.split(',').count() == columns), "{trades}");
    assert!(rows[1].contains(",GOV-JAN37,") && rows[1].contains(",Buy,"), "{trades}");
    let days = download(&app, "/api/accounts/1/days.csv").await;
    assert_eq!(days.lines().count(), 7, "{days}");
}

#[tokio::test]
async fn a_loss_limit_is_set_over_http_and_survives_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("urdu.db");
    let app = start_new(&path).await;
    let (status, account) =
        send(&app, "POST", "/api/accounts/1/loss-limit", json!({ "amount": "1.00" })).await;
    assert_eq!((status, &account["limits"]["max_daily_loss"]), (StatusCode::OK, &json!("1.00")));
    let order = |id: &str| {
        json!({ "account": 1, "client_order_id": id, "symbol": "NOVA",
                "side": "buy", "type": "market", "qty": 100 })
    };
    let week = json!({ "amount": "5000.00", "period": "week" });
    let (_, account) = send(&app, "POST", "/api/accounts/1/loss-limit", week).await;
    let limits = &account["limits"];
    assert_eq!(limits["max_weekly_loss"], "5000.00");
    assert_eq!(limits["max_daily_loss"], "1.00", "the other limit stays");
    let (_, first) = send(&app, "POST", "/api/orders", order("a")).await;
    assert_ne!(first["status"], "rejected");
    // The spread and the fee already cost more than 1.00.
    let (_, second) = send(&app, "POST", "/api/orders", order("b")).await;
    assert_eq!(second["status"], "rejected", "{second}");
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let app = start(&path);
    let account = get(&app, "/api/accounts/1").await;
    assert!(account["stopped"].as_str().unwrap().contains("the limit for a day is 1.00"));
    assert_eq!(account["stopped_for"], "day");
    assert_eq!(account["profit_this_week"], account["profit_today"]);
    let (status, _) =
        send(&app, "POST", "/api/accounts/1/loss-limit", json!({ "amount": "-1.00" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
