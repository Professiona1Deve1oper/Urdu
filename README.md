# Urdu

An order management system for **paper trading** in stocks, options, futures, bonds, swaps,
currencies and repos, written in Rust with Axum. The money is simulated, the companies are made up,
and nothing connects to a real broker or market.

## Run it

```bash
cargo run --release
```

Then open <http://localhost:8080>. You start with one account holding 1,000,000.00. Data is kept in
`data/urdu.db`; delete that folder to start again.

| Setting | Default | |
|---|---|---|
| `URDU_ADDRESS` | `127.0.0.1:8080` | Where the server listens |
| `URDU_FIX_ADDRESS` | `127.0.0.1:9878` | Where programs connect with FIX |
| `URDU_DATABASE` | `data/urdu.db` | Where the data is kept |

There are no logins, so keep it on your own computer. Anyone who can reach the server can trade.

New to this? The [learning guide](docs/guide.md) has short lessons to try, with the code behind
each one.

## Learn from it

- [The Urdu book](docs/book/README.md) explains the finance and the Rust from the beginning, with worked examples,
  diagrams and exercises.
- [The guide](docs/guide.md) has short experiments to try on the screen.

## The products

| | One unit is | You pay |
|---|---|---|
| Stock | 1 share | The full price. Selling short sets aside 50% as margin |
| Option | A contract on 100 shares | The full price. Selling one you do not own sets aside margin |
| Future | A contract on the stock index, a 10-year note or oil | Only margin, 2.5% to 10% of the value |
| Bond | 1,000 of face value, priced per 100 | The price, plus the interest built up since the last coupon |
| Swap | A contract to exchange interest on 100,000 | Only margin, 1% to 7% of the value |
| Currency pair | 1,000 euros, pounds or Australian dollars | Only margin, 5% of the value |
| Repo | A loan backed by bonds | Interest, for 1, 7 or 30 days |

**Yield curve.** It shows the interest rate for each length of loan, and it moves all the time. Bonds,
swaps, futures and options are priced from it, so bonds fall when rates rise.

**Stocks.** Four of the six pay a dividend every three months, to whoever held the share the day before.
The share price drops by the same amount. If you sold the share short, you owe the dividend.
Two of them also split their shares: NOVA into 2 on 18 January, and ORBT into 4 on 1 March 2027. You
can split any stock yourself, below the list of stocks.

**Company results.** Every company reports its results four times a year, before trading starts, and its stock
jumps up or down. The list of stocks shows the next date. Options that end after a report cost extra because
of it, and lose the extra part as soon as the results are out. Of the calls bought the evening before, about
3 in 10 lost money in simulations even though the stock went up.

**Options.** You can use an option that you hold on any day, and it pays the difference in cash. Selling it
usually brings more. The exceptions are calls just before a dividend, which only goes to those who have the
share, and puts far above the price of the stock. If you sold an option, the holders decide: when it is better
for them, most of them use it in the evening, and you pay. The positions tab warns you.

Prices come from the Black-Scholes model, plus what the right to use the option early is worth. The option chain shows how each price reacts: delta is the change when the stock
gains 1.00, and "a day costs" is what one contract loses as a day passes.

**Volatility.** Options cost more when people expect a stock to move more. Each stock has its own volatility,
which wanders, rises when the stock falls, and slowly goes back to what is usual. It also decides how far the
stock really moves overnight, so on average options are worth what they cost. Below the option chain you see
how it has changed from day to day, and the profit breakdown shows what that did to you.

**Strategies.** The strategies tab combines a stock and its options into ten classics, such as a covered
call or an iron condor. It charts the profit at every price, today and at expiry, with the most you can
gain or lose and the prices where you break even. All parts trade together or not at all. It can also
chart what you already hold.

**Bonds.** They pay half their yearly interest every 6 months and 100% of face value at the end.
Company bonds pay more than government bonds, for the risk of lending to a company. DV01 is how many
dollars one bond loses when rates rise by 0.01%.

**Swaps.** One side pays a fixed interest rate and the other the floating rate, which is the shortest
rate of the yield curve. Buying a swap means you receive the fixed rate, so you gain when rates fall.
Selling means you pay it, so you gain when they rise. That makes selling a swap a hedge for a bond. Only
the difference is paid, every night. Real swaps pay every few months, but also settle their value daily,
so it comes to nearly the same. There are swaps of 2, 5, 10 and 30 years, and each ends at a price of 100.

**Repos.** You can borrow cash against bonds you own. You receive a little less than they are worth
(the haircut, 2% to 12%) and cannot sell them until the loan is paid back. If the cash is not there on
the last day, the loan is renewed for another day. You can also lend cash and earn interest. Borrowing
is limited to 3 times what the account is worth.

**The calendar.** The first day is 4 January 2027, and a day lasts until you press **End day**. Then
the closing auctions are held, day orders expire, futures, swaps and currencies pay their profit or loss in cash, expired contracts
pay out, interest is paid, repos end, and the date moves to the next business day. New contracts
replace expired ones. Prices also move overnight, so a day can start with a jump. The performance tab shows
how the account has done day by day.

**Risk.** The risk tab estimates what you would gain or lose if one thing moved, or on a day like a
stock market crash. For each stock it adds up your shares and options into one number of shares, and
fills in the order that would hedge them. You can estimate a scenario of your own, or really make it
happen. It also plays through 1,000 possible nights to show how much you could lose by tomorrow (value at risk).

**Automatic hedging.** For a stock of your choice, the app can keep your account independent of its price.
Whenever your shares and options together gain and lose like more shares than you allow, it buys or sells
shares to bring that back to zero. These orders pass the same checks as yours. If one is not allowed, for
example because trading is halted, hedging that stock stops and a message says why. Holding ten NOVA calls
for ten days, hedging made the result vary at least five times less in simulations, for about 130 in fees. Most of
what is left comes from changes in volatility, which shares cannot hedge.

## The rules

**Orders.** There are five types:

| | |
|---|---|
| `market` | Trades now at the market price |
| `limit` | Trades at the limit price or better |
| `stop` | Waits for the bid to fall to the stop price, then sells at the market price |
| `stop_limit` | Waits for the stop price, then becomes a limit order |
| `exit` | Closes a position at a profit or a loss, whichever comes first |

A stop order limits a loss but does not guarantee the price: if the market jumps past the stop, it
sells at the lower price. A stop order to buy needs a limit, so its cost is known in advance.

An exit has a target, a stop, or both. Its stop can also trail: it follows the best price at a fixed
distance and never moves back. An exit only makes a position smaller, and cancels itself when the
position is gone. Any order can bring its own exit, which is placed as soon as the order fills.

An order that takes everything on offer moves the price by 0.1%, so large orders get expensive. A limit
order can be spread over time with `spread_seconds`. It trades in 20 equal pieces, and
what a piece could not fill is added to the next one. Click an order to see how its average price
compares with the price when it was placed, which shows if spreading it was worth it.

The time in force decides what happens to the part that cannot trade at once:

| | |
|---|---|
| `day` | Waits until the day ends, then expires |
| `gtc` | Waits until it is filled or canceled |
| `ioc` | Fills what it can now and cancels the rest |
| `fok` | Fills completely now, or not at all |
| `close` | Waits for the closing auction of a stock. What it cannot fill there expires |

```text
new ──> partially_filled ──> filled
 └──────────────┴──────────> canceled, expired
rejected (refused by a risk check, never reaches the market)
```

**Trading.** Buyers pay the ask and sellers get the bid, up to the quantity on offer. When a
new quote arrives, the best-priced waiting order trades first, then the oldest. Raising an order's
quantity or changing its price sends it to the back of the queue.

**Order book.** Accounts also trade with each other. A limit order that waits is on offer to all
others, next to the simulated market, and an incoming order takes the best price first, whoever
offers it. The trade happens at the price of the order that was waiting. An account never trades with
itself: its own orders are passed over. Now and then a simulated customer also trades with an order
that waits at a better price than the market. When others come to an order that waits, it pays no fee.
An order can hide its size and show only a small piece at a time (`show_qty`). Each new piece goes to
the back of the line. It can also refuse to take what is on offer (`wait_only`), so it never pays a fee. Stop orders and exits stay out of the book until they trigger.

**Closing auction.** At the end of the day, everyone who waits to trade a stock does so together, at
one price: the one at which the most shares change hands. Orders in the book take part, and so do
orders placed for the close, with a limit or without. All get the same price, even if they would have
accepted a worse one, and all pay the usual fee. Orders without a limit go first, then the best limits,
then the oldest orders. An account never ends up on both sides. The price can be at most 3% away from
the market, so an order without a limit needs enough money for that. It becomes the closing price,
which also decides what options on the stock pay if they end that day.

**Stock splits.** Each share becomes 2, 4, 5, 10 or 20, and costs that much less. Nobody gains or loses:
- Positions have more shares, and what they cost in total stays the same.
- Open orders get the new quantity and price. If the price does not divide evenly, a limit is rounded in
  your favor, and a stop away from the market, so that the split cannot set it off.
- Options get more contracts and a lower strike price, and with it a new symbol.
- Dividends for each share get smaller, by part of a cent more if they do not divide evenly.
- Finished orders stay as they were. Charts show old prices as if there had always been this many shares.

A split into 3 is refused, because prices could not be divided exactly. So is one that would bring the
price below 5.00. Closing options costs more afterwards, because the fee is for each contract.

**Blocks.** One order can be shared by up to 20 accounts, each with its own quantity. The block trades
as one, and every trade is split in proportion to what each account asked for, at the same price.
Nobody gets the cheap part while someone else pays more. If one account fails its checks, nothing is
placed.

**Risk checks.** Before an order or an amendment is accepted, it is checked against the account's
trading halt, order size and value limits, position limit, free money, and a price band that catches
typing mistakes. The check assumes the worst: whichever open orders fill, at their worst prices, the
account must still have enough. Orders that reduce risk are always allowed.

**Account rules.** Press **Limits** to set two more rules for an account. It can be banned from trading
some products, including options and futures on them. And it can be told to put at most so many percent
of its value into one share or bond. Rules apply to new orders. They never force a sale, and what the
account already has can always be closed.

**Margin.** Losses on margin count against your free money at once, and gains only once they are paid
out. When losses have used up a quarter of the margin, the account gets a margin call: open orders are
canceled and its positions on margin are closed. If it still owes money, just enough of what it owns is
sold to pay the debt.

A hedge lowers the margin for options you sold. A call covered by 100 of your shares needs none, and
an option covered by a bought one with the same expiry needs only what the pair can lose.

**Where the profit came from.** The performance tab divides the profit of today, or of any day before, into its
causes: each stock that moved, currencies, oil, interest rates, time passing, your own trades, interest,
dividends and fees. The total comes from the books and is exact. To divide it, the market of the evening
before is moved to that of the day one cause at a time, and what you held is valued after each step. What is
left over is put down to your trades of the day and the gap between bid and ask.

**Monthly report.** Open it from the performance tab. It puts a month on one page: what the account gained
or lost and why, its best and worst finished trades, fees, and what it held at the end. Print it or save it as
a PDF. A trade counts from opening a position until nothing of it is left, with its dividends, interest and fees.

**Looking back.** The **Look back** tab shows the account right after any of its events: its cash, what it
held and which orders were open. Go through them with **Back** and **Forward** to see what each one changed.
None of this was saved. It is worked out again from the events, in the same way as at every start. Prices are not
saved, so positions show what they cost.

**Rebalancing.** On the **Rebalance** tab you say how many percent of the account's value should be in each
stock, and see what that takes. Press **Rebalance** to place the orders. Sales go first, because they
bring in the money for the rest, and changes worth less than 0.1% of the account are skipped. The orders
have a limit 0.5% past the market price and trade as shares come on offer, until the day ends. If the money
is not there yet, it buys as much as it can. Press again later for the rest. It refuses while you have
other open orders in those stocks, so that nothing is bought twice.

**Pairs.** The pairs tab buys one stock and sells another as a single trade. You earn if the first does
better than the second, even if both fall. The quantity of the second follows from the first, so that both
sides are worth the same, unless you type your own. Trade at once, or wait for a *ratio*, which is the
first price divided by the second. The ratio that counts is the one you would really get, buying at the ask
and selling at the bid. Both sides trade together or not at all, so a pair for more shares than are on
offer goes on waiting. A waiting pair sets no money aside. It is checked when you place it and again when it
trades, and ends if there is too little money by then. It also ends when trading is halted or a loss limit is
reached, and it follows a stock split. An account can have 50 waiting.

**Price alerts.** Choose a price below the chart, and a message at the top tells you when the product gets
there. It stays until you dismiss it, and the browser tab shows how many there are. The price that counts
is the middle between bid and ask. An alert goes off once, places no order, and also works while the
page is closed, as long as the program runs. It follows a stock split, and ends with its product. An
account can have 50.

**Loss limits.** Press **Limits** to choose the most an account can lose in a day, counted from the
evening before, and in a week, counted from the last evening of the week before. When one is reached,
open orders are canceled, and until the next day or the next Monday the account can only close positions,
with orders that trade at once. Take profits and stop losses keep working. Raising the limit afterwards
does not help until then. An account that is stopped for the day is stopped for the week if it goes on
losing. The loss can still end up larger than the limit,
because prices can jump and nothing is closed for you.

**Interest.** Cash earns the 3-month rate less 0.5% a year, and debt costs that rate plus 1.5%. Money from
shares you sold short earns nothing.

**Accounts.** Profit uses average cost. Fees are 0.05% for stocks and company bonds, 0.65 for an
option contract, 1.50 for a future and 0.03 for a currency lot. Government bonds are free to trade.
To start again without losing your history, choose **New account** in the list of accounts. An account
can be opened so it can only sell what it owns, which is `"limits": {"short_selling": false}` in the API.

**Trading bot.** An optional bot with its own account, started from the trading screen. It trades
stocks only, and compares the average price of the last 20 seconds with that of the last 60. When
the short average rises above the long one it buys about 5,000.00 of shares, and when it falls back
below, it sells. A stop order 1% below cost protects each position. The bot passes the same risk
checks as you do, and halting its account stops it. It is there to show how a strategy uses the
system, not to make money: simulated prices move at random, so there are no real trends to find, and
every trade costs fees. In 40 simulated markets of 4 hours it never made money, and lost about 6% on
average, mostly to fees. To run that test yourself, which takes about a minute:

```bash
cargo run --release --example try_bot
```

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
| `POST /api/alerts` | Set a price alert, with `account`, `symbol` and `price`. The account lists its alerts |
| `POST /api/alerts/{id}/remove` | Remove or dismiss an alert |
| `POST /api/accounts/{id}/loss-limit` | Set the most it can lose in a day: `{"amount": "2000.00"}`, or `null` for no limit. Add `"period": "week"` for a week |
| `POST /api/accounts/{id}/rules` | What it may not trade, and the most it can put into one share or bond: `{"banned": ["NOVA"], "max_share_pct": 20}` |
| `GET /api/accounts/{id}/activity` | Settlements, interest, coupons, dividends, repos and margin calls, newest first |
| `GET /api/accounts/{id}/performance` | The value at the end of each day, with the best and worst days |
| `GET /api/accounts/{id}/profit?date=2027-01-05` | Where the profit of a day came from. Without `date`, today so far |
| `GET /api/accounts/{id}/past?step=5` | The account right after its fifth event. Without `step`, after the latest |
| `GET /api/accounts/{id}/trades.csv`, `.../days.csv` | All trades or days as a file for a spreadsheet |
| `GET /api/accounts/{id}/risk` | Profit or loss in a set of scenarios |
| `POST /api/accounts/{id}/scenario` | The same for your own scenario, such as `{"stocks": -10, "rates": 50}` |
| `POST /api/blocks` | One order for several accounts: like an order, but with `"shares": [{"account": 1, "qty": 100}, ...]` |
| `GET /api/accounts/{id}/report?month=2027-01` | A month on one page. Without `month`, the latest one |
| `POST /api/accounts/{id}/use` | Use options that you hold: `{"symbol": "NOVA-15JAN27-185C", "qty": 1}` |
| `POST /api/accounts/{id}/hedge` | Keep the account independent of a stock: `{"symbol": "NOVA", "band": 10}` trades once it gains and loses like 10 shares or more. `null` turns it off |
| `POST /api/accounts/{id}/rebalance` | Bring stocks to a part of the account's value, in whole percent: `{"client_order_id": "r1", "targets": {"NOVA": 20, "ATLS": 0}}`. Stocks you leave out stay as they are |
| `POST /api/accounts/{id}/rebalance/preview` | What that would buy and sell, for a list of `targets` |
| `POST /api/pairs` | Buy one stock and sell another: `{"account": 1, "client_order_id": "p1", "side": "buy", "first": "NOVA", "first_qty": 100, "second": "ATLS", "second_qty": 222, "limit": "2.21"}`. Without `limit` it trades at once or not at all |
| `GET /api/pairs?account=1`, `POST /api/pairs/{id}/cancel` | List the latest pairs, or cancel a waiting one |
| `POST /api/strategies` | Trade several parts together: `{"account": 1, "client_order_id": "s1", "legs": [{"symbol": "NOVA", "qty": 100}, ...]}`, with negative quantities to sell |
| `POST /api/strategies/preview` | Profit at every price for a list of `legs` |
| `GET /api/accounts/{id}/payoff?underlying=NOVA` | The same for what the account holds |
| `GET /api/repos?account=1`, `POST /api/repos` | List or agree repos |
| `GET /api/market` | The date, the yield curve and every product with its prices, and the next dividend, split and results of each stock |
| `GET /api/market/volatility/NOVA` | How much a stock is expected to move, in percent a year: now, usually, and at the end of each day |
| `POST /api/market/split` | Split a stock now, with `symbol` and `into` |
| `POST /api/market/shock` | Really move the market, with the same body as a scenario |
| `POST /api/day/end?days=1` | End one or more days, at most 31 |
| `GET /api/chart?account=1&symbol=NOVA` | The last 15 minutes of prices, with your trades and open orders |
| `GET /api/book?symbol=NOVA&account=1` | Everything on offer, best prices first, how much of it is yours, and what the closing auction would do now |
| `GET /api/bot`, `POST /api/bot/start`, `.../stop` | See, start or stop the trading bot |

```bash
curl localhost:8080/api/orders -H 'content-type: application/json' -d '{
  "account": 1, "client_order_id": "my-first-order", "symbol": "NOVA",
  "side": "buy", "type": "limit", "qty": 10, "limit_price": "185.00"
}'
```

An order with its own protection, which takes the profit at 200.00 and trails the price by 5.00:

```json
{
  "account": 1, "client_order_id": "protected", "symbol": "NOVA", "side": "buy",
  "type": "market", "qty": 10, "exit": { "target": "200.00", "trail": "5.00" }
}
```

Sending the same `client_order_id` again returns the first order instead of placing a second one, so
it is safe to retry. An order that fails a risk check is still recorded: it comes back with the status
`rejected` and the reason.

## FIX

Banks and brokers send each other orders in a format called FIX. Programs that speak version 4.4 can
trade here too. To try it from a second terminal, while the server is running:

```bash
cargo run --example fix_client
```

It shows every message, and says in words what each answer means. For a program of your own, these are
the settings to connect with:

| | |
|---|---|
| Address | `127.0.0.1`, port `9878` |
| Version (`BeginString`) | `FIX.4.4` |
| Your name (`SenderCompID`) | `ACCOUNT-1` for account 1, and so on |
| Our name (`TargetCompID`) | `URDU` |

| You send | You get |
|---|---|
| `D` New order | `8` for everything that happens to it |
| `G` Change an order, `F` cancel it | `8`, or `9` if it is not possible |
| `H` Ask how an order stands | `8` |
| `V` Follow the order book, or just the best prices | `W` whenever it changes, or `Y` if it is not possible |

- Order types are market, limit, stop and stop limit. A market order marked as a day order counts as
  "immediate or cancel", because it never waits.
- After a stock split, every open order gets a report with `ExecType` (150) `D` and
  `ExecRestatementReason` (378) `0`, with the new quantities and prices.
- `TimeInForce` (59) set to `7` waits for the closing auction.
- `MaxFloor` (111) shows only that much of an order, and `ExecInst` (18) set to `6` makes it only wait.
- Reports cover all orders of the account, also those from the trading screen.
- Fills that happen while a program is away are reported when it logs in again.
- Both sides number their messages. If one gets lost, the other side notices the gap and asks for it.
- An account can be connected once at a time. There are no passwords, so keep the address private.

## How it works

- `src/domain` holds the business rules, with no web, database or clock code. Good places to start
  reading are `instrument.rs` (the products), `margin.rs` (how much money a position ties up) and
  `settlement.rs` (the end of a day, repos and margin calls).
- `src/pricing.rs` holds the models for options, bonds and the curve. Models only produce quotes and
  estimates. The accounts are kept in exact cents.
- `src/desk.rs` runs the engine on one thread, so two orders can never spend the same cash.
- `src/journal.rs` saves every event in SQLite. No order is confirmed before it is on disk, and
  replaying the events at startup rebuilds everything.
- `src/fix.rs` and `src/fix` let other programs trade with FIX. Reports are made from the saved events,
  so none can get lost.
- `src/domain/book.rs` finds whom an order trades with, `src/domain/auction.rs` finds the closing price,
  `src/domain/split.rs` splits stocks, `src/domain/alert.rs` watches prices,
  `src/domain/pair.rs` trades one stock against another, `src/domain/rebalance.rs` divides the money, and `src/domain/block.rs` shares orders fairly.
- `src/bot.rs` is the trading bot. It is off after every restart until you start it.
- `src/market.rs` simulates prices, `src/scenario.rs` estimates risk, `src/strategy.rs` works out what
  options earn, `src/performance.rs` looks back at each day, `src/past.rs` at each event, `src/explain.rs` says where profits came from, `src/report.rs` puts a month on one page,
  `src/hedge.rs` hedges automatically, and `src/export.rs` writes the files for
  spreadsheets. `src/api.rs` is the HTTP interface, and the trading screen is in `static`.

## Tests

```bash
cargo test
```

```bash
k6 run load/orders.js
```

The load test needs a running server and [k6](https://grafana.com/docs/k6/latest/set-up/install-k6/).
It ramps up to 50 virtual users and opens its own accounts.

One test trades every product at random through hundreds of days, with market shocks. After every step
the books must balance to the cent, and replaying the journal must give the same accounts.

## Not included

- Logins and connections to real brokers.
- Holidays, stock splits, companies that fail to pay, and exercising options early.
- Lower margin for hedges other than options.
- Extra security if bonds in a repo lose value before it ends.

All events stay in memory and are replayed at startup, so a very long history makes starting slower.
