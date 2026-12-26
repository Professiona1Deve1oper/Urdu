# Learn from Urdu

Nineteen short lessons. Each has something to try on the trading screen, what to look for, and the code
behind it. They build on each other, but you can stop anywhere. Start the app first:

```bash
cargo run --release
```

The market is random, so your prices will differ from the examples.

## Part 1: Trading

### 1. The life of an order

1. Buy 10 ATLS with type **Market**. It fills at once, at the ask (the higher of the two prices).
2. Buy 10 more with type **Limit**, at a price 1.00 below the bid. It waits, with the status Working.
3. Click its number under **Orders** to see its history, then cancel it.
4. Buy 100 ATLS with a limit of 200.00. It is refused, because that is far above the market price.

**Look for:** you lose a little the moment you buy, because you buy at the ask and could only sell at
the bid. That difference is the *spread*, and it is how market makers are paid.

**Read:** `Order` and `Status` in `src/domain/order.rs`, then `place` and `trade` in
`src/domain/engine.rs`.

### 2. Checks before an order is accepted

Refusing bad orders is the main job of an order management system. A refused order is kept too, with
the reason.

1. Buy 3,000 NOVA with a limit 2.00 below the bid. It waits, and **Free to use** drops by more than
   half a million.
2. Do it again. This time it is refused, although nothing has been bought yet. Cancel the first one.
3. Press **Halt trading** and try any order. Then resume.
4. Press **Limits**, allow at most 5 percent of the account in one share, and ban QNTM. Try to buy 1,000
   NOVA, and then an option on QNTM. Remove both rules again.

**Look for:** open orders count as if they had already filled. Otherwise two orders could each pass
the check and together spend more than you have.

**Read:** `check` in `src/domain/risk.rs`. It is one function, from top to bottom.

### 3. Getting out

1. Buy 10 NOVA, and open **Protect it once it fills**. Set a stop loss 1.00 below the price and take
   profit 1.00 above it.
2. Watch **Orders**. A second order appears that closes the position at either price.

**Look for:** a stop loss does not promise a price. If the market jumps past it overnight, you sell at
the lower price.

**Read:** `protect` and `trail` in `src/domain/engine.rs`.

### 4. Large orders

1. Buy 1,000 NOVA with type **Market**. Usually only part of it fills, because only a few hundred
   shares are on offer. The rest is canceled.
2. Buy 3,000 NOVA with a limit 5.00 above the price. It takes everything on offer each second, and
   the price climbs away from you.
3. Do it again, spread over 1 minute. When it is done, click both orders. Each compares your average
   price with the price at the start.

**Look for:** taking everything on offer moves the price by 0.1%, so a hurried order pays more and
more. A slow one avoids that, but the price can wander off while you wait. Over 600 simulated markets,
buying 3,000 NOVA gave this:

| | Average cost | A single order varies by about |
|---|---|---|
| At once | 1,350 | 700 |
| Over 1 minute | 500 | 2,000 |
| Over 5 minutes | 500 | 4,500 |

Slower is cheaper on average, but less certain. Every trading desk has to make that choice.

**Read:** `due` and `slippage` in `src/domain/order.rs`, and `pressure` in `src/market.rs`.

## Part 2: The products

### 5. Bonds and the yield curve

1. Buy 20 GOV-JAN57. That is a loan to the government until January 2057.
2. In **Risk**, set stocks to 0 and rates to 100 basis points (1%), and press **Estimate**.
3. Do the same with a bond that ends soon.

**Look for:** the long bond loses far more. Its fixed payments are worth less when new loans pay more,
and it has 30 years of them.

**Read:** `rate_at` and the bond functions in `src/pricing.rs`.

### 6. Swaps: trading the interest itself

1. Buy 100 GOV-JAN37, which is 100,000 of face value. In **Risk**, look at "Rates up 1%" by estimating
   a scenario with stocks at 0 and rates at 100.
2. Sell 1 SWAP-JAN37 and estimate it again.
3. Press **End day** and open **Activity** to see what the swap paid or charged.

**Look for:** the loss nearly disappears. The bond pays you a fixed rate, and the swap passes a fixed
rate on and gives you a floating one. Together they behave like cash that earns the market rate. Banks
use swaps this way, because their loans often pay a fixed rate while their savers get a floating one.

**Read:** `swap` in `src/pricing.rs`, and `swap_interest` in `src/domain/instrument.rs`.

### 7. Futures and margin

1. Buy a stock index future. Compare its value with **Margin set aside**.
2. Press **End day** and open **Activity**.

**Look for:** you control a large amount with little money, and the profit or loss is paid in cash
every day. If losses eat too much of the margin, the system sells for you. That is a *margin call*.

**Read:** `src/domain/margin.rs`, then `enforce_margin` in `src/domain/settlement.rs`.

### 8. Options

1. Open **Market**, then **Strategies**, and choose **Long call**. The blue line is your profit at
   expiry for every price of the stock.
2. Go through the others. Compare the **Straddle** with the **Iron condor**: they are opposite bets.
3. Trade an iron condor, then choose **What I hold now** and press **End day** a few times.
4. Buy 5 NOVA calls, open **Risk**, and press the button under **Exposure to each stock** to hedge
   them. Now "Stocks up 1%" barely changes your profit. That is how option traders remove the risk of
   the stock itself.
5. Set stocks to 5 and press **Make it happen**. The button wants to sell more shares, because calls act
   like more shares the higher the stock is. Under the table, press **Hedge automatically** for NOVA, and
   the app does this by itself from now on.
6. End a few days and open **Where the profit came from** in the performance tab. NOVA and time are now
   the two sides of one bet: large moves up *or* down earn you money, and every day costs you some.
7. Set **Volatility** to 5 in your own scenario and press **Make it happen**. No stock has moved, but the
   calls are worth more. This is the risk that selling shares does not take away. To get rid of it, you
   would have to sell other options.

**Look for:** the grey line (profit today) moves towards the blue one as time passes. Options lose
value every day, so buyers pay for time and sellers earn it.

**Read:** `src/strategy.rs`, `src/hedge.rs`, and `src/domain/hedges.rs` for why the condor needs so little
margin.

### 9. How bad could it get?

1. Buy 100 NOVA and look at **How bad could tomorrow be?** in the risk tab.
2. Now buy one NOVA put, and look again.
3. Press **Limits** at the top and choose 1000 as the most it can lose in a day.
4. Set stocks to -20 and press **Make it happen**. Now try to buy something, and then to close what
   you hold.

**Look for:** the put is insurance, so the bad days get better. Also compare the -20% loss with the
"99 of 100 days" figure. It is far worse, and that is the known weakness of this measure: it says
nothing about how bad the last day in 100 gets.

The loss limit stops new trades but not the loss itself: the market jumped right past it. It is there to
stop people who want to win their money back, which is when the biggest mistakes are made.

There is one for a week too, because a limit for a day starts again every morning. Losing a little less
than it allows, every day, adds up to a lot. Set both, for example 1000 and 2500, and watch **Profit this
week** while you skip a few days with a large position.

When a day is over, the question turns around: why did I earn or lose this much? Buy 5 NOVA calls, end the
day, and open the **Performance** tab. **Where the profit came from** shows how much was NOVA moving and how
much was only time passing. Trading firms go through such a list every evening. If a large part of the profit
is in a line that nobody expected, something is wrong with the position or with the model.

**Read:** `tomorrow` in `src/scenario.rs`, `enforce_loss_limit` in `src/domain/engine.rs`, and `by_market` in
`src/explain.rs`, which moves the market one cause at a time.

## Part 3: The engineering

### 10. Nothing is ever forgotten

1. Trade a little, stop the server with Ctrl+C and start it again. Everything is still there.
2. If you have the `sqlite3` tool, stop the server and look at the last events:

```bash
sqlite3 data/urdu.db "SELECT body FROM events ORDER BY seq DESC LIMIT 5"
```

3. Start it again and open the **Look back** tab. Press **Back** a few times, and watch the cash and the
   positions go back in time.

**Look for:** balances are not stored anywhere. Only events are, such as "order 12 filled 10 at
84.21", and the balances are worked out from them again. This is called *event sourcing*. It means you
can always explain how an account got to where it is.

**Read:** `Event` in `src/domain/event.rs`, `apply` in `src/domain/engine.rs`, and all of
`src/desk.rs`, which is short. `src/past.rs` is what makes looking back work: a second engine that stops early. One thread handles all orders, so two of them can never spend the same
money, and nobody gets an answer before the events are on disk.

**Follow one feature:** price alerts are the smallest one that goes through every layer, so they are a
good place to start. Set an alert below the chart. Then find the button in `static/app.js` (`$('alert')`),
the address it calls in `src/api.rs` (`set_alert`), the rules in `src/domain/alert.rs`, and the event
`AlertSet` in `apply`.

### 11. Orders from another program

Banks and brokers send orders to each other as FIX messages. Each message is a list of numbered
fields: 55 is the symbol, 54 is the side, and 38 the quantity.

1. Keep the server running, and start the FIX client in a second terminal:

```bash
cargo run --example fix_client
```

2. Type `buy 10 NOVA` and find those three fields in the message it sent.
3. Buy something on the trading screen. The client hears about that as well.
4. Type `sell 5 NOVA 195.00`, which has to wait for its price, and then `quit`. Cancel that order on
   the trading screen, and start the client again.

**Look for:** the cancel that happened while the client was away arrives right after the login. A fill
would, too. Field 34
counts the messages, so if one gets lost, the next one leaves a gap and the receiver asks for it.

**Read:** `receive` in `src/fix/session.rs` for the counting, and `reports` in `src/fix/orders.rs`,
which turns saved events into messages.

### 12. Trading with each other

So far you traded with a simulated market, which always has something on offer. Real markets have an
*order book*: everyone's waiting orders, best prices first.

1. Pick **NOVA**. The order book is below the order ticket, with the sellers on top and the buyers
   below. The gap between them is what it costs to buy and sell again at once.
2. Place a **Limit** order to buy 50, at a price inside that gap. You are now the best buyer.
3. Open a second account from the list at the top, and sell 50 NOVA there with type **Market**.
4. Click both orders to see their history.

5. Now try to earn the gap. Pick **ORBT**, and place a **Limit** order to buy 100 one cent above the
   best buyer, and another to sell 100 one cent below the best seller. Simulated customers trade with
   whoever offers the best price, so one of them may come to you.

6. Buy 2,000 NOVA with a limit 0.50 below the market, and choose **Show others only a tenth of it at a
   time**. The order book shows 200, not 2,000. If everyone saw a large order coming, they would raise
   their prices.

**Look for:** the seller got your price, which was better than the simulated bid, and you paid less
than the ask. Both sides were better off, because you waited and the other one did not have to. If
nobody had come, or the price had run away, you would have had nothing. That is the price of waiting.
You also paid no fee: exchanges reward those who wait, because they give the others something to trade
with.

Step 5 looks like free money, but it is not. Over 600 simulated markets, both orders filled within a
minute 4 times out of 5, for a gain of about 10. In the other cases the price ran away after one side
had filled, or it moved past an order at once. On average it lost 36. Firms that do this all day are
called market makers. They move their orders many times a second to avoid exactly that.

**Read:** `offers` and `accepted` in `src/domain/book.rs`. They go through everyone who waits, best price
first, and stop at the first price that is not good enough.

### 13. One order for several accounts

Someone who invests for ten families does not place ten orders. The first family would get the best
price, and the last one the worst. They place one *block* and share the result.

1. Open a second account, and go back to your first one.
2. On the order ticket, pick **NOVA**, type **Limit** and a price 1.00 above the market. Enter 900 for
   yourself.
3. Open **Share it with other accounts**, enter 2,100 for the second account, and buy.
4. Look at the orders of both accounts while the block fills.

**Look for:** at any moment, both have about the same share of what they asked for, and the same average
price. Shares cannot be cut in pieces, so rounding leaves someone a share behind. Whoever is furthest
behind gets the next one.

**Read:** `split` in `src/domain/block.rs`. A test caught the first version of the block letting one of
its accounts trade with another one's waiting order, which would be trading with itself.

### 14. The closing auction

The last price of the day matters more than any other. Funds are valued with it, and options pay by it.
If it were just the last trade, one small order could decide it. So exchanges end the day with an
*auction*: everyone who still wants to trade does so at once, at a single price.

1. Pick **NOVA** and read the line below the order book. It says what the auction would do if the day
   ended now, and whether buyers or sellers are left over.
2. Take the other side. If there is demand for more, sell 500 with type **Market** and **At the close**.
   If there is supply, buy. Watch how the line changes.
3. Press **End day**, and click your order to see its price.
4. Do it again with an order for 5,000.

**Look for:** the price is the one at which the most shares change hands. Your 500 moved it a little,
and 5,000 moved it a lot, against you.

Step 2 looks like a good trade, because the larger side has to offer a better price. In a test on 1,648
days with a price at least 0.1% away from the market, taking the other side got a price 0.19% better
than the market. But the night moves prices much more than that. By the next morning, only 51% of those
trades had made money, even before fees.

**Read:** `find_price` in `src/domain/auction.rs`. It goes through all prices from low to high: buyers
drop out on the way up, and sellers join. The test `no_other_price_would_trade_more` compares it with
simply trying every price.

### 15. A stock split

A company whose shares have become expensive can cut each one into pieces. It is like changing a bill
for smaller ones: you have more of them, and the same money. For the software it is a day on which
every number changes at once, and a famous source of mistakes.

1. Buy 100 **NOVA** and 2 of its calls. Place an order to buy 50 more at a limit well below the price.
2. Write down **Total value**. Below the list of stocks, split NOVA so that 1 becomes 2.
3. Look at **Positions**, at your open order, and at the chart.

**Look for:** the total value only moved as much as it does every second. The call has a new name,
because its strike price is part of it. And the chart does not show a crash.

That last one matters more than it seems. The trading bot remembers the last 60 prices. If they were
not divided too, it would think that the price had halved, and sell everything. The stock index would
fall as well, and everybody with a future on it would lose money.

**Read:** `split_limit` and `split_stop` in `src/domain/split.rs`. They round in different directions.
Why? The test `open_orders_go_on_after_a_split_and_never_at_a_worse_price` has the answer.

### 16. One stock against another

Suppose you think NOVA is a better company than ATLS, but you have no idea where the market is going. Buy
one and sell the other for the same amount of money. If everything falls by a tenth, you lose on one side
what you earn on the other.

1. Open the **Pairs** tab, choose to buy 100 **NOVA** and sell **ATLS**, and trade the pair.
2. Write down **Total value**. Make all stocks fall by 10% on the **Risk** tab, and look again.
3. Now type 1 as the quantity of the second stock, trade that as well, and make stocks fall once more.

**Look for:** the first pair hardly noticed the crash. The second one did, because it is nearly all NOVA.

Do not expect to get rich with it here. In real markets some traders bet that the ratio of two similar
companies comes back to where it usually is. These prices are random, so the ratio has no such habit, and
each trade costs you the gap between bid and ask twice.

There is a trap in the code. Prices arrive one after the other. In the middle of a crash there is a moment
when one stock has its new price and the other still has the old one, and the ratio of those two never
existed. So waiting pairs are only looked at when every price is in.

**Read:** `trade_pairs` in `src/domain/pair.rs`, where it is called in `publish` in `src/market.rs`, and the
test `a_crash_of_all_stocks_does_not_set_off_a_pair`.

### 17. Right, and still losing

QNTM reports its results before trading starts on Tuesday 12 January. Start with a new database, or wait for
its next report: the list of stocks shows when.

1. Press **End day** until it is the evening before. Open **Options** and choose QNTM. Compare the
   volatility of options that end this week with those that end next month.
2. Buy 5 calls and 5 puts with the strike closest to the price, and end the day.
3. Open **Performance** and look at **Where the profit came from**.

**Look for:** you earned from the jump, whichever way it went, and lost because the results are out. Only a
jump that is larger than people expected makes up for that. With only the calls, you can be right about the
direction and still lose, because everybody knew that a jump was coming and it was in the price.

The options that end this week are priced for the most movement, because the same jump has to fit into fewer
days. After the report, the difference is gone.

**Read:** `volatility_until` in `src/market.rs`. A jump and ordinary movement add up as squares, because
they have nothing to do with each other.

### 18. When not to wait

NOVA pays its dividend on 10 February to everyone who had the share the evening before. Holders of a call get
nothing, and their call loses value because the share price drops.

1. Go to 9 February: **Skip a week**, and then **End day** until you are there.
2. Open **Options**, choose NOVA and the options that end in February. Buy 2 calls with the lowest strike.
   **Positions** now says that they are better used today.
3. Press **Use** and compare what it pays with what selling brings. Cancel, and keep them for now.
4. Sell 10 calls with the second lowest strike. The warning is the other way around for these.
5. Press **End day** and open **Activity**.

**Look for:** most of the calls you sold were used against you, and you had to pay for them. The ones you
kept lost about as much as the dividend. The right to use an option early is worth nothing on most days, and
those who sold options find out about the other days in the morning.

**Read:** `right_to_use_early` in `src/pricing.rs`. It builds a tree of possible prices and walks back from the
last day, asking at every point: is it better to use it here, or to go on? `src/domain/exercise.rs` has the
rules, and `use_sold_options` in `src/market.rs` decides for the other holders.

### 19. Break it on purpose

The tests are the best way to learn what the rules are for. Make one change, run `cargo test`, read
what fails, and undo it with `git checkout src`.

| Change | What it does |
|---|---|
| In `open_qty` in `engine.rs`, replace `self.can_fill(order)` with `0` | Forgets about open orders |
| In `take_offers` in `engine.rs`, delete the line with `quote.take(*side, qty)` | Sells the same shares to everyone |
| In `is_past_stop` in `order.rs`, swap `>=` and `<=` | Turns stop orders around |
| In `update` in `book.rs`, replace `order.priority` with `0` | Lets old orders jump the queue after a change |
| In `split_stop` in `split.rs`, swap `Round::Up` and `Round::Down` | Lets a split set off stop orders |

The test `the_books_always_balance` makes thousands of random trades and checks after each one that
no money appeared or disappeared. It found a real mistake while order spreading was being built: the
risk check counted only the piece that was due, so the same shares could be sold twice.

## Ideas to build yourself

From easy to hard:

1. Add a stock to `STOCKS` in `src/market.rs`.
2. Add a strategy to `STRATEGIES` in `static/app.js`, such as a *collar*: own the shares, buy a put
   below the price and sell a call above it.
3. Add a stress test to `STRESSES` in `src/scenario.rs`.
4. Add a limit on how much an account may lose in a month. Start with a new `Period` in
   `src/domain/account.rs`. The compiler then shows you most of the places that have to know about it.
5. Write a better trading bot in `src/bot.rs`. The one that is there loses money. After a change, run
   `cargo run --release --example try_bot`, which tests it on 40 simulated markets that are the same
   every time. Prices are random, so losing less is already a success.
