# Urdu

An order management system for **paper trading**, written in Rust with Axum. The money is simulated,
the companies are made up, and nothing connects to a real broker or market.

## Run it

```bash
cargo run --release
```

Then open <http://localhost:8080>. You start with one account holding 100,000.00. Data is kept in
`data/urdu.db`; delete that folder to start again.

| Setting | Default | |
|---|---|---|
| `URDU_ADDRESS` | `127.0.0.1:8080` | Where the server listens |
| `URDU_DATABASE` | `data/urdu.db` | Where the data is kept |

There are no logins, so keep it on your own computer. Anyone who can reach the server can trade.

## The rules

**Orders.** There are four types:

| | |
|---|---|
| `market` | Trades now at the market price |
| `limit` | Trades at the limit price or better |
| `stop` | Waits for the bid to fall to the stop price, then sells at the market price |
| `stop_limit` | Waits for the stop price, then becomes a limit order |

A stop order limits a loss but does not guarantee the price: if the market jumps past the stop, it
sells at the lower price. A stop order to buy needs a limit, so its cost is known in advance.

The time in force decides what happens to the part that cannot trade at once:

| | |
|---|---|
| `day` | Waits until the session closes, then expires |
| `gtc` | Waits until it is filled or canceled |
| `ioc` | Fills what it can now and cancels the rest |
| `fok` | Fills completely now, or not at all |

```text
new ──> partially_filled ──> filled
 └──────────────┴──────────> canceled, expired
rejected (refused by a risk check, never reaches the market)
```

**Trading.** Buyers pay the ask and sellers get the bid, up to the number of shares on offer. When a
new quote arrives, the best-priced waiting order trades first, then the oldest. Raising an order's
quantity or changing its price sends it to the back of the queue.

**Risk checks.** Before an order or an amendment is accepted, it is checked against the account's
trading halt, order size and value limits, position limit, available cash or shares, and a price band
that catches typing mistakes. Open orders reserve their cash, fees included, or their shares.

**Accounts.** These are cash accounts: no borrowing and no short selling. Profit uses average cost.
Fees default to 0.05%, rounded up to a cent per order.

**Trading bot.** An optional bot with its own account, started from the trading screen. It compares
the average price of the last 20 seconds with that of the last 60. When the short average rises above
the long one it buys about 5,000.00 of shares, and when it falls back below, it sells. A stop order 1%
below cost protects each position. The bot passes the same risk checks as you do, and halting its
account stops it. It is there to show how a strategy uses the system, not to make money: simulated
prices move at random, so there are no real trends to find, and every trade costs fees. In 40
simulated runs of 4 hours it lost money every time, about 5.8% on average, mostly to fees.

## API

Prices and amounts are text, such as `"187.40"`, so they are never rounded.

| | |
|---|---|
| `POST /api/orders` | Place an order |
| `GET /api/orders?account=1&open=true` | List orders, newest first |
| `GET /api/orders/{id}` | One order with its full history |
| `PATCH /api/orders/{id}` | Change `qty`, `limit_price` or `stop_price` |
| `POST /api/orders/{id}/cancel` | Cancel an order |
| `GET /api/accounts`, `POST /api/accounts` | List or open accounts |
| `GET /api/accounts/{id}` | Cash, profit and positions |
| `POST /api/accounts/{id}/halt`, `.../resume` | Stop trading and cancel open orders, or start again |
| `GET /api/quotes` | Current prices |
| `GET /api/chart?account=1&symbol=NOVA` | The last 15 minutes of prices, with your trades and open orders |
| `GET /api/bot`, `POST /api/bot/start`, `.../stop` | See, start or stop the trading bot |
| `POST /api/session/close` | End the day and expire day orders |

```bash
curl localhost:8080/api/orders -H 'content-type: application/json' -d '{
  "account": 1, "client_order_id": "my-first-order", "symbol": "NOVA",
  "side": "buy", "type": "limit", "qty": 10, "limit_price": "185.00"
}'
```

Sending the same `client_order_id` again returns the first order instead of placing a second one, so
it is safe to retry. An order that fails a risk check is still recorded: it comes back with the status
`rejected` and the reason.

## How it works

- `src/domain` holds the business rules, with no web, database or clock code.
- `src/desk.rs` runs the engine on one thread, so two orders can never spend the same cash.
- `src/journal.rs` saves every event in SQLite. No order is confirmed before it is on disk, and
  replaying the events at startup rebuilds everything.
- `src/bot.rs` is the trading bot. It is off after every restart until you start it.
- `src/market.rs` simulates prices, and `src/api.rs` is the HTTP interface.

## Tests

```bash
cargo test
```

```bash
k6 run load/orders.js
```

The load test needs a running server and [k6](https://grafana.com/docs/k6/latest/set-up/install-k6/).
It ramps up to 50 virtual users and opens its own accounts.

## Not included

Logins, short selling, margin, linked orders (such as a profit target and a stop on the same
shares), a trading calendar (the session is closed by hand) and
connections to real brokers. All events stay in memory and are replayed at startup, so a very long
history will make starting slower.
