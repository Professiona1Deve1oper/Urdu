# 1. How the app works

Follow one order from the moment you press **Place order** until it is safe on disk. Once you know that path,
you know the whole app: everything else either happens before it, after it, or in the same way.

## The parts

```mermaid
flowchart LR
  subgraph browser [Your browser]
    screen["Trading screen<br>static/app.js"]
  end
  subgraph server [The server, written in Rust]
    api["HTTP interface<br>src/api.rs"]
    fix["FIX interface<br>src/fix/"]
    market["Simulated market<br>src/market.rs"]
    desk["Desk: one at a time<br>src/desk.rs"]
    engine["Engine: the rules<br>src/domain/"]
    pricing["Pricing models<br>src/pricing.rs"]
    journal["Journal<br>src/journal.rs"]
  end
  disk[("SQLite file<br>data/urdu.db")]
  screen -- JSON --> api
  api --> desk
  fix --> desk
  market -- new prices every second --> desk
  market --> pricing
  desk --> engine
  desk --> journal
  journal --> disk
```

No arrow leaves the engine. It does not know about browsers, files or
clocks, which has two big advantages. You can test every rule without starting a server, and you can read
`src/domain` on its own and find the whole business in it.

| Part | Its one job |
| --- | --- |
| `static/app.js` | Shows things and collects what you type |
| `src/api.rs` | Turns JSON into requests, and answers into JSON |
| `src/desk.rs` | Lets one request at a time through to the engine |
| `src/domain/` | Decides what is allowed, and what happens then |
| `src/journal.rs` | Saves what happened |
| `src/market.rs` | Makes prices move |
| `src/pricing.rs` | Says what an option, bond or swap should cost |

## The things it knows about

This is a *class diagram*. Each box is a type in the code with its most important fields. The lines say how
many of one belong to the other: an account has any number of positions (`*`), and each position is in one
instrument (`1`).

```mermaid
classDiagram
  class Engine {
    date: Date
    rates: Rates
    place(request)
    cancel(order)
    end_day()
  }
  class Account {
    name: String
    cash: Money
    deposited: Money
    fees: Money
    limits: Limits
  }
  class Position {
    qty: i64
    cost: Money
    realized: Money
  }
  class Order {
    id: OrderId
    status: Status
    filled: Qty
    fees: Money
  }
  class OrderRequest {
    symbol: String
    side: Side
    pricing: Pricing
    qty: Qty
    time_in_force: TimeInForce
  }
  class Instrument {
    symbol: String
    tick: Price
    multiplier: Qty
    fee: Fee
  }
  class Product {
    <<enumeration>>
    Stock
    Future
    Option
    Bond
    Swap
    Fx
  }
  class Quote {
    bid: Price
    ask: Price
  }
  Engine "1" *-- "*" Account
  Engine "1" *-- "*" Order
  Engine "1" *-- "*" Instrument
  Engine "1" *-- "*" Quote
  Account "1" *-- "*" Position
  Order "1" *-- "1" OrderRequest
  Instrument "1" *-- "1" Product
  Position "*" --> "1" Instrument
  Order "*" --> "1" Account
  Quote "1" --> "1" Instrument
```

Look at `Instrument`. A stock, an option and a swap are the same type, and only `Product` differs. That is why
orders, fees, positions and reports are written once and work for all of them.

## The path of one order

A *sequence diagram* reads from top to bottom, like time. You buy 10 NOVA at the market price:

```mermaid
sequenceDiagram
  actor You
  participant Screen as app.js
  participant Api as api.rs
  participant Desk as desk.rs
  participant Engine as engine.rs
  participant Risk as risk.rs
  participant Journal as journal.rs
  You->>Screen: Place order
  Screen->>Api: POST /api/orders (JSON)
  Api->>Desk: call(place this order)
  Note over Desk: Waits for its turn
  Desk->>Engine: place(request)
  Engine->>Risk: check(order)
  alt A rule says no
    Risk-->>Engine: Rejection
    Engine->>Engine: record(OrderRejected)
  else Everything is fine
    Risk-->>Engine: Ok
    Engine->>Engine: record(OrderAccepted)
    Engine->>Engine: trade, record(OrderFilled)
  end
  Engine-->>Desk: order number
  Desk->>Journal: save(events)
  Journal-->>Desk: it is on disk
  Desk-->>Api: the order
  Api-->>Screen: JSON
  Screen-->>You: Filled
```

Now the same path in code. You need very little Rust to read along, and [chapter 2](02-rust.md) explains the rest.

**1. The door.** The interface turns the JSON into an `OrderRequest`. If that fails, for example because the
quantity is a word, the answer is an error, and the engine never hears of it.

```rust
// src/api.rs
async fn place(State(desk): State<Desk>, body: Body<PlaceOrder>) -> ApiResult<Response> {
    let request = OrderRequest::try_from(body?.0)?;
    let (order, is_new) = desk
        .call(move |engine| {
            let (id, is_new) = engine.place(request)?;
            Ok::<_, Error>((OrderView::find(engine, id)?, is_new))
        })
        .await??;
```

`desk.call(...)` sends a piece of work to the engine and waits for the answer.

**2. The queue.** Hundreds of requests can arrive at the same moment, but the engine has a thread of its own
and does one thing at a time. Think about why. You have 1,000 left and send two orders for 1,000 each. If both
were checked at the same moment, both would see 1,000 and both would pass. In a queue the second one sees
what the first one left.

**3. The decision.** This is the heart of the app:

```rust
// src/domain/engine.rs
        match checked.and_then(|()| self.check_waits(&order, request.pricing)) {
            // Rejected orders are kept too: a record of what was refused, and why.
            Err(rejection) => {
                let reason = rejection.to_string();
                self.record(Event::OrderRejected { order: id, request, reason });
            }
            Ok(()) => {
                self.accept(id, request);
                self.trade(id);
            }
        }
```

**4. The record.** The engine never changes an account directly. It records an *event*, something that
happened, and one function called `apply` changes the numbers to match:

```rust
// src/domain/engine.rs
    pub(super) fn record(&mut self, event: Event) {
        let recorded = Recorded { seq: self.seq + 1, at: self.now, event };
        self.apply(&recorded);
        self.unsaved.push(recorded);
    }
```

**5. The disk.** The desk saves all new events and only then sends the answers. When the screen says
*Filled*, pulling the plug would not lose your order.

```rust
// src/desk.rs
        if !events.is_empty() || quotes != saved_quotes {
            if let Err(error) = journal.save(&events, changed, engine.rates()) {
                // Memory is now ahead of the disk. Stop instead of confirming unsaved orders.
                eprintln!("could not save to the journal, stopping the engine: {error}");
                return;
            }
```

### Example 1: what was saved

These are the two events from buying 10 NOVA, exactly as they are in the file:

<!-- events -->

```json
{"at":1798966800000,"event":{"order":1,"price":"100.00","request":{"account":1,"client_order_id":"1","pricing":"market","qty":10,"side":"buy","symbol":"NOVA","time_in_force":"ioc"},"type":"order_accepted"},"seq":84}
{"at":1798966800000,"event":{"accrued":"0.00","fee":"0.50","order":1,"price":"100.00","qty":10,"request":null,"type":"order_filled"},"seq":85}
```

<!-- /events -->

`seq` is the number of the event, and `at` is the time in milliseconds since 1970. Amounts are text, `"100.00"`
and not `100.0`, because many programs would turn a number into something like 99.99999999.

### Example 2: an order that is refused

The same account now tries to buy 5,000 NOVA. It is saved too, with the reason:

<!-- refused -->

```json
{"at":1798966800000,"event":{"order":2,"reason":"not enough funds: this needs 500250.00 and 98999.50 is available","request":{"account":1,"client_order_id":"2","pricing":"market","qty":5000,"side":"buy","symbol":"NOVA","time_in_force":"ioc"},"type":"order_rejected"},"seq":86}
```

<!-- /refused -->

A real broker has to be able to explain years later why an order did not go through. So does this app.

## Why save events and not balances?

Most programs save the latest state: cash is 98,999.50. This one saves what happened, and works out the cash
from it. That is called *event sourcing*. When the app starts, it begins with nothing and applies every event
again:

```rust
// src/domain/engine.rs
    pub fn replay(events: impl IntoIterator<Item = Recorded>) -> Self {
        let mut engine = Engine::default();
        for recorded in events {
            engine.apply(&recorded);
        }
        engine
    }
```

### Example 3: building an account again

The first 82 events list all the products. Then it gets interesting:

<!-- replay -->

| Event | Kind | Cash | NOVA held | Order 1 |
| ---: | --- | ---: | ---: | --- |
| 83 | `account_opened` | 100,000.00 | 0 | none yet |
| 84 | `order_accepted` | 100,000.00 | 0 | New |
| 85 | `order_filled` | 98,999.50 | 10 | Filled |

<!-- /replay -->

You get three things almost for free:

- **A complete history.** The **Look back** tab shows the account after any event, by stopping the replay early.
- **Proof.** If a number looks wrong, you can see which event made it so.
- **Safety.** A crash can never leave half a change behind, because events are saved whole or not at all.

It has a price. Old events have to stay readable for ever, so new fields need a default value. Look for
`#[serde(default)]` in `src/domain/event.rs`.

## The life of an order

A *state diagram* shows which states there are and what leads from one to another. The names are the ones in
`enum Status` in `src/domain/order.rs`.

```mermaid
stateDiagram-v2
  [*] --> New: accepted
  [*] --> Rejected: a rule says no
  New --> PartiallyFilled: some of it trades
  New --> Filled: all of it trades
  PartiallyFilled --> PartiallyFilled: some more
  PartiallyFilled --> Filled: the rest
  New --> Canceled: by you, or nothing on offer
  PartiallyFilled --> Canceled
  New --> Expired: the day ends
  PartiallyFilled --> Expired
  Filled --> [*]
  Rejected --> [*]
  Canceled --> [*]
  Expired --> [*]
```

Once an order is filled, rejected, canceled or expired, nothing leads out of there again. Bugs in trading
systems are often a missing arrow or one too many, so this picture is worth knowing by heart.

## What happens every second, and every evening

Once a second the market moves. The same queue carries that work, between two orders:

```mermaid
sequenceDiagram
  participant Market as market.rs
  participant Pricing as pricing.rs
  participant Engine as engine.rs
  Market->>Market: move stocks, currencies, oil, rates
  loop every product
    Market->>Pricing: what is it worth now?
    Pricing-->>Market: price
    Market->>Engine: update_quote(bid, ask)
    Engine->>Engine: fill waiting orders, trigger stops
  end
  Market->>Engine: enforce_margin()
  Market->>Engine: enforce_loss_limits()
```

**End day** does what happens at a real exchange between closing and the next morning:

```mermaid
flowchart TD
  a[Holders use options that you sold] --> b[Closing auction for every stock]
  b --> c[Day orders expire]
  c --> d[The market close is saved]
  d --> e[Options and futures that end today pay out]
  e --> f[Futures, swaps and currencies pay the profit of the day in cash]
  f --> g[A statement for every account]
  g --> h[The next business day begins]
  h --> i[Interest, coupons and repos]
  i --> j[Splits and dividends]
  j --> k[Overnight news: prices jump]
```

You can read it in the same order in `next_day` in `src/market.rs` and `end_day` in `src/domain/settlement.rs`.

## Exercises

1. Which file would you change to let accounts trade at most 50 times a day? Which one to show the number of
   trades on the screen?
2. The engine is asked to do 1,000 things a second and each takes 0.1 ms. How busy is it?
3. Someone suggests answering the browser before saving, because it is faster. What could go wrong?
4. An order for 100 shares has filled 40 when the day ends. Which states has it been in?
5. Why does a refused order get a number and an event, although nothing happened to the account?

<details>
<summary>Answers</summary>

1. The rule belongs in `src/domain/risk.rs`, next to the other rules, and the setting in `Limits` in
   `src/domain/account.rs`. The screen is `static/app.js`, with a new field in `src/api.rs` to send the number.
2. 1,000 × 0.1 ms = 100 ms of every second, so 10% busy. One thread is plenty.
3. The computer could stop between the answer and the save. You were told that you own the shares, and after
   the restart nobody knows about them.
4. New, PartiallyFilled, Expired. It keeps the 40 shares.
5. Because someone will ask why it did not trade. Also, sending the same order again has to give the same
   answer, and that only works if the first answer was kept.

</details>

Next: [2. The Rust you need](02-rust.md)
