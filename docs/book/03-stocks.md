# 3. Stocks

A share is a small piece of a company. If a company has a million shares and you own one, a millionth of it is yours:
of its profits, when it pays them out, and of its votes. You can sell that piece to someone else at any time, and
what they pay is the price.

The app has six: ATLS, HELX, NOVA, ORBT, QNTM and VRDE. Buy one now, if you like, and then read on.

## Two prices, not one

There is never just one price. There is what others *offer to pay* (the **bid**) and what others *ask for* (the
**ask**):

> NOVA 99.90 / 100.00

You buy at 100.00 and sell at 99.90. The gap is the **spread**. It is what traders earn who are always ready to
buy and sell, and it is a cost for you. In code it is two lines:

```rust
// src/domain/quote.rs
    pub fn price_for(&self, side: Side) -> Price {
        match side {
            Side::Buy => self.ask,
            Side::Sell => self.bid,
        }
    }
```

There is also a **fee** of 0.05% of the trade, or 5 *basis points*. A basis point is a hundredth of a percent. People
in finance use it all the time, because "rates rose by 1%" can mean two different things.

### Example 1: buying and selling

<!-- long -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Buy 100 NOVA at 100.00 | 89,995.00 | 9,990.00 | 99,985.00 | -15.00 |
| NOVA rises to 109.90 / 110.00 | 89,995.00 | 10,990.00 | 100,985.00 | +985.00 |
| Sell 100 NOVA at 109.90 | 100,979.50 | 0.00 | 100,979.50 | +979.50 |

<!-- /long -->

Look at the second line. You are down 15.00 although nothing has moved: 10.00 for the spread (0.10 × 100) and 5.00 for
the fee. Every trade starts like that, which is why trading a lot is expensive.

**Realized** profit is what you made on things you have sold. **Unrealized** profit is what you would make if you sold
now. In the third line all of the profit is unrealized, and it can still go away.

## What did my shares cost?

You buy the same share twice at different prices. When you sell some of them, which ones did you sell? This app uses
the *average cost*. Others say "the oldest first". Both are fine, but you have to choose one.

### Example 2: average cost

<!-- average -->

| What happens | Shares | Cost | Average | Realized profit |
| --- | ---: | ---: | ---: | ---: |
| Buy 10 at 100.00 | 10 | 1,000.00 | 100.00 | 0.00 |
| Buy 30 at 120.00 | 40 | 4,600.00 | 115.00 | 0.00 |
| Sell 20 at 125.00 | 20 | 2,300.00 | 115.00 | +200.00 |
| Sell 20 at 105.00 | 0 | 0.00 | – | 0.00 |

<!-- /average -->

10 shares for 1,000 and 30 for 3,600 make 40 shares for 4,600, or 115.00 each. Selling 20 at 125.00 earns 20 × 10.00.
Selling the last 20 at 105.00 loses the same again. Notice that selling does not change the average of what is left.

```rust
// src/domain/account.rs
        let closing = if self.qty.signum() == -direction { qty.min(held) } else { 0 };
        let opening = qty - closing;
        let realized = self.realized;
        if closing > 0 {
            // Closing everything removes exactly the cost that is left, so no cents go missing.
            let cost = self.cost.prorate(closing, held);
            self.realized -= instrument.value(price, closing as i64 * direction) + cost;
            self.cost -= cost;
        }
```

`direction` is +1 for a buy and -1 for a sale. An order against your position closes it first, and whatever is left over
opens a new one on the other side. One function handles all of it, for every product in the app.

`prorate(20, 40)` means "20 fortieths of it". It multiplies first and divides last, so nothing is lost to rounding on
the way.

## Selling what you do not have

You can also earn when a price falls. You borrow a share, sell it, buy it back later, and return it. If it got
cheaper, you keep the difference. That is **selling short**, and your position is negative.

### Example 3: a short sale that works

<!-- short -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Sell 100 NOVA short at 100.00 | 109,995.00 | -10,010.00 | 99,985.00 | -15.00 |
| NOVA falls to 79.90 / 80.00 | 109,995.00 | -8,000.00 | 101,995.00 | +1,995.00 |
| Buy 100 NOVA back at 80.00 | 101,991.00 | 0.00 | 101,991.00 | +1,991.00 |

<!-- /short -->

Your cash goes *up* when you sell, but the money is not really yours: you owe 100 shares, and buying them back now
costs 10,010.00. That is the negative number under Positions.

On top of that, the app sets 5,005.00 aside, half of what the shares are worth. That is **margin**: money you still own, but
cannot spend, in case the price goes the wrong way.

### Example 4: a short sale that goes wrong

<!-- short-loses -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Sell 100 NOVA short at 100.00 | 109,995.00 | -10,010.00 | 99,985.00 | -15.00 |
| NOVA rises to 150.00 | 109,995.00 | -15,000.00 | 94,995.00 | -5,005.00 |
| NOVA rises to 200.00 | 109,995.00 | -20,000.00 | 89,995.00 | -10,005.00 |
| NOVA rises to 300.00 | 109,995.00 | -30,000.00 | 79,995.00 | -20,005.00 |

<!-- /short-loses -->

If you buy a share for 100.00, you can lose 100.00 and no more. If you sell it short, there is no limit, because
there is no limit to how high a price can go. The picture shows both:

![Profit of buying and of selling short](pictures/stock-profit.png)

If the losses get too large compared with the margin, the app closes the position for you. That is a **margin call**. You
will meet it again with futures, where it happens more often.

## Dividends

Many companies pay some of their profit to their shareholders. Whoever has the share the evening before a certain day,
the **ex-date**, gets the dividend. NOVA pays 1.40 for each share, four times a year.

### Example 5: is a dividend free money?

<!-- dividend -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Buy 100 NOVA at 100.05 | 89,989.99 | 9,995.00 | 99,984.99 | -15.01 |
| A dividend of 1.40, and the price drops by 1.40 | 90,129.99 | 9,855.00 | 99,984.99 | -15.01 |

<!-- /dividend -->

No. The company has 1.40 less for each share, so the price falls by about that much. You are exactly as rich as before.
What you had in shares is now cash. If you had sold short, you would *pay* the dividend, for the same
reason.

## Splits

When a share gets expensive, a company may cut every share into several.

### Example 6: one becomes four

<!-- split -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Buy 100 NOVA at 100.05 | 89,989.99 | 9,995.00 | 99,984.99 | -15.01 |
| A split: every share becomes 4, so you have 400 | 89,989.99 | 9,995.00 | 99,984.99 | -15.01 |

<!-- /split -->

Nothing changes but the numbers. That sounds simple, and it is one of the harder things in this app: open orders,
stop prices, alerts, options and old charts all have to change at the same moment. Read `src/domain/split.rs` if you
want to see how many things depend on a price.

## Kinds of orders

| Order | What it does | Good for |
| --- | --- | --- |
| Market | Trades now, at whatever the price is | When you want to be sure that it trades |
| Limit | Trades at your price or better, or waits | When you want to be sure of the price |
| Stop | Sleeps until the price gets to a level, then becomes a market order | Limiting a loss |

You can be sure of the trade or of the price, but never of both.

### Example 7: a limit order that waits

<!-- limit -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Order 100 NOVA with a limit of 98.00. It waits | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| NOVA falls to 98.40 / 98.50. Still waiting | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| NOVA falls to 97.80 / 97.90. It fills | 90,205.10 | 9,780.00 | 99,985.10 | -14.90 |

<!-- /limit -->

While it waits, 9,804.90 is set aside for it: 100 × 98.00, plus the fee. Without that, you could promise the same money to
ten orders. It filled at 97.90, better than the limit, because the app looks for the best price on offer.

### Example 8: a stop does not promise a price

<!-- gap -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Buy 100 NOVA at 100.00 | 89,995.00 | 9,990.00 | 99,985.00 | -15.00 |
| Place a stop order to sell at 95.00 | 89,995.00 | 9,990.00 | 99,985.00 | -15.00 |
| Bad news overnight: NOVA opens at 91.00 / 91.10 | 99,090.45 | 0.00 | 99,090.45 | -909.55 |

<!-- /gap -->

You wanted to lose no more than about 500, and lost 909.55. The price jumped from 99.90 to 91.00 without ever being
95.00, so your order sold at the first price there was. That is a **gap**, and it mostly happens overnight, after news. A stop
is still useful, but do not count on the exact price.

## Volatility

How much does a price move? The usual measure is **volatility**: the size of the typical move in a year, in percent. NOVA has
32%. Roughly, in two years out of three it should end the year less than 32% away from where it started.

For a day, divide by the square root of the number of trading days, not by the number itself. Up and down moves partly
cancel each other out, so in four times as many days a price gets only twice as far.

- One day: 32% / √252 ≈ 32% / 15.9 ≈ 2.0%
- One month of 21 days: 2.0% × √21 ≈ 9.2%

Here are five years that are equally likely for such a share:

![Five possible years](pictures/stock-years.png)

They all come from the same rules, with different luck. Keep this picture in mind whenever someone explains
afterwards why a price *had* to go where it went.

## And the money you do not use?

It earns interest, a little less than the market rate. In the app, 100,000 in cash pays 31.68 for the weekend, because
interest counts calendar days and not trading days. That is not much, but it sets the bar: a trade has to earn more
than the interest you give up, or it was not worth the risk.

## Try it on the screen

![The app with three stocks](pictures/app-stocks.png)

This is the app after a few trades. You own 100 shares of ATLS and 60 of NOVA, and you are short 50 of VRDE, so its quantity and value are negative. Only the short
position needs margin: half of its value. The green triangle in the chart is where you bought ATLS. It has lost 200.00 since, from an average price of 84.19 to a bid of 82.19.

Prices are random, so yours will be different.

1. Buy 100 ATLS. Look at **Positions** at once: you are down by the spread and the fee.
2. Sell 200 ATLS. You are now short 100. Look for the margin under **Set aside**.
3. Place a limit order to buy 100 back, 1.00 below the price. Watch **Free to use** go down.
4. Press **End day** a few times, then open **Look back** and go through what happened, one step at a time.

## Exercises

1. A share is quoted 49.95 / 50.05. You buy 200 and sell them at once. What does it cost you, with a fee of 0.05% each time?
2. You buy 50 at 20.00 and 150 at 24.00, then sell 100 at 26.00. What is your average cost, and your realized profit without
   fees?
3. You are short 100 shares at 80.00 when a dividend of 2.00 is paid. What happens to your cash, and to your profit?
4. A share has a volatility of 48%. How far does it typically move in a day? In a quarter of 63 days?
5. In `Position::trade`, what are `closing` and `opening` if you hold 30 shares and sell 50?
6. Why does the app count an open limit order as if it had already filled, when it checks the next one?

<details>
<summary>Answers</summary>

1. The spread is 0.10 × 200 = 20.00. The fees are 10,010 × 0.05% = 5.01 (rounded up) and 9,990 × 0.05% = 5.00 (rounded up). Together
   30.01.
2. 1,000 + 3,600 = 4,600 for 200 shares, so 23.00. Selling 100 at 26.00 earns 3.00 × 100 = 300.00.
3. You pay 200.00. Your profit does not change, because the price drops by about 2.00, which earns you 200.00.
4. 48% / 15.9 ≈ 3.0% a day. 3.0% × √63 ≈ 24% in a quarter, which is exactly half of 48%: a quarter of the time, half of the way.
5. `closing` is 30 and `opening` is 20. You end up short 20.
6. Otherwise two orders could each pass the check and together spend more than you have.

</details>

Next: [4. Options](04-options.md)
