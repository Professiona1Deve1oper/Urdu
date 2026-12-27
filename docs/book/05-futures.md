# 5. Futures

A future is an agreement to trade something **later**, at a price fixed **now**. Unlike an option, it is a duty for both sides. And unlike a
share, you pay nothing for it today.

A baker needs flour in March and fears that it gets more expensive. A farmer will have wheat in March and fears that it gets cheaper.
They agree on a price today, and both sleep better. That is what futures were invented for, and it still is their most useful side.

In the app, three things have futures:

| Name | What it is | One contract is |
| --- | --- | --- |
| `OIL-JAN27` | Oil, in dollars a barrel | 1,000 barrels |
| `INDEX-MAR27` | All six stocks together: the sum of their prices, times 5 | 10 times the index |
| `NOTE-MAR27` | A government bond over 10 years that pays 6% | 1,000 times the price |

Nobody brings you a thousand barrels at the end. The profit is paid in cash.

## Paid every evening

If nothing is paid at the start, what stops the loser from running away? Two things: a deposit, called **margin**, and settling up *every day*.

### Example 1: three days with one oil contract

You buy one contract at 72.00. A move of 1.00 in the oil price is 1,000.00 for you:

<!-- daily -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Buy 1 contract at 72.00 | 99,998.50 | -10.00 | 99,988.50 | -11.50 |
| Monday closes at 73.00 | 100,998.50 | 0.00 | 100,998.50 | +998.50 |
| Tuesday closes at 71.50 | 99,498.50 | 0.00 | 99,498.50 | -501.50 |
| Wednesday closes at 74.20 | 102,198.50 | 0.00 | 102,198.50 | +2,198.50 |

<!-- /daily -->

Buying costs only the fee of 1.50. (The 10.00 below it is the spread, as in [chapter 3](03-stocks.md#two-prices-not-one).) Each evening the profit or loss of the day goes
to your cash, and the position is worth 0.00 again.

The tables in this chapter leave out the interest that your cash earns, because it has nothing to do with oil.

```rust
// src/domain/engine.rs
                let value = instrument.value(*price, position.qty);
                let profit = value - position.cost;
                position.cost = value;
                position.realized += profit;
                account.cash += profit;
```

Read it slowly, because it is all there is to it. The profit is what the position is worth now less what it "cost". Then the new value becomes the
cost, so tomorrow starts from zero.

## A small deposit moves a large amount

One contract is oil for 72,000. The margin is 10% of that, about 7,200. So you can hold it with 10,000 in your account.

### Example 2: leverage

<!-- leverage -->

| Oil moves | Price | Profit | Of your 10,000 |
| ---: | ---: | ---: | ---: |
| -14% | 61.92 | -10,081.50 | -101% |
| -10% | 64.80 | -7,201.50 | -72% |
| -5% | 68.40 | -3,601.50 | -36% |
| -1% | 71.28 | -721.50 | -7% |
| +1% | 72.72 | +718.50 | +7% |
| +5% | 75.60 | +3,598.50 | +36% |
| +10% | 79.20 | +7,198.50 | +72% |
| +14% | 82.08 | +10,078.50 | +101% |

<!-- /leverage -->

![One oil contract in an account with 10,000](pictures/future-leverage.png)

Your money moves seven times as fast as oil. If oil falls by 14%, which can happen in a bad week, you have lost more than you
had. With futures, the most you can lose is *not* what you put in.

### Example 3: the margin call

What happens on the way down? This is the same account while the price falls:

<!-- call -->

| Oil | Account | Margin | Free | The app |
| ---: | ---: | ---: | ---: | --- |
| 72.00 | 9,998.50 | 7,200.00 | 2,798.50 | Still open |
| 70.00 | 7,998.50 | 7,000.00 | 998.50 | Still open |
| 68.00 | 5,998.50 | 6,800.00 | -801.50 | Still open |
| 67.50 | 5,498.50 | 6,750.00 | -1,251.50 | Still open |
| 67.00 | 4,997.00 | 0.00 | 4,997.00 | Margin call: it is sold |

<!-- /call -->

"Free" is the account less the margin. Below zero you can no longer open anything new. When the missing part is larger than a
quarter of the margin, the app closes the position for you:

```rust
// src/domain/settlement.rs
            let free = self.funds_without_orders(account);
            if free + margin.bps(MARGIN_CALL_BPS) >= Money::ZERO {
                continue;
            }
```

That looks cruel, because the price might come back. But the broker has to pay if you cannot, and it does not want to bet on your luck. Professionals
use only a small part of what the margin would allow.

## What is the right price?

You could agree on March today. Or you could buy the shares today and keep them until March. Both ways you have them in March, so both must
cost the same. The difference is what happens on the way:

- With the future, you keep your money for now, and it **earns interest**. So the future costs more.
- With the shares, you get the **dividends**. So the future costs less.

### Example 4: the index in March and June

<!-- carry -->

| Delivery | Days | Interest saved | Dividends missed | Fair price |
| --- | ---: | ---: | ---: | ---: |
| Now | 0 | – | – | 3888.00 |
| `INDEX-MAR27` | 74 | +34.02 | -11.80 | 3910.12 |
| `INDEX-JUN27` | 165 | +75.30 | -26.26 | 3936.53 |

<!-- /carry -->

(The three parts do not add up to the last cent, because interest and dividends also work on each other.)

```rust
// src/market.rs
fn carry(curve: &[CurvePoint], date: Date, until: Date, pays: f64) -> f64 {
    let years = date.years_until(until).max(0.0);
    ((pricing::rate_at(curve, years) - pays) / 100.0 * years).exp()
}
```

This is called the **cost of carry**. Notice what is not in it: any opinion about where the index will be in March. A future is not a
forecast. If it cost more than this, people would buy the shares, sell the future, and collect the difference without risk, until the
price is right again.

### Example 5: oil has to be stored

Keeping oil pays no dividend. It costs money, about 2% a year for the tank. So both parts point the same way, and later months cost more:

<!-- oil -->

| Contract | Days left | Price |
| --- | ---: | ---: |
| `OIL-FEB27` | 46 | 72.58 |
| `OIL-JAN27` | 11 | 72.14 |

<!-- /oil -->

![A future gets closer to the price of today](pictures/future-converge.png)

On the last day a future *is* the thing itself, so the prices must meet. If you hold oil futures and the oil price does not move, you slowly
lose money. That surprises many people who buy funds that follow oil.

**Rolling.** `OIL-JAN27` ends on 15 January. If you still want oil after that, you sell it and buy `OIL-FEB27`. That is not a loss at that moment. You
get fewer dollars for the old one than you pay for the new one, but you do not own barrels, you own the *change* of the price from here on.

## Protecting what you have

### Example 6: shares without the market

You own 250 shares of each of the six stocks, worth 194,400. You want to keep them, but the next few weeks make you nervous. You could sell
everything and pay fees and perhaps tax. Or you sell 5 index futures:

> 5 contracts × 10 × 3,888.00 = 194,400

<!-- protect -->

| All shares move | Shares alone | With 5 futures sold |
| ---: | ---: | ---: |
| -20% | -38,992.23 | +75.27 |
| -10% | -19,554.73 | -37.23 |
| +0% | -112.23 | -144.73 |
| +10% | +19,325.27 | -257.23 |
| +20% | +38,767.77 | -364.73 |

<!-- /protect -->

Whatever the market does, almost nothing happens to you. This is **hedging**. You gave up the profit to get rid of the loss.

If your shares do better than the other ones, you keep exactly that difference. Funds live from this: they do not need to know where the market goes,
only which stocks are better than the rest. The **Pairs** view of the app is the same idea with two stocks.

### Example 7: a bet on interest rates

The note future follows a bond. Bonds fall when interest rates rise, and [the next chapter](06-bonds.md) explains why. A *basis point* is a hundredth of a
percent, so +25 means that rates go from 4.00% to 4.25%:

<!-- note -->

| Rates change by | Price of the future | Profit on 1 contract |
| ---: | ---: | ---: |
| -50 | 119.12 | +4,568.50 |
| -25 | 116.80 | +2,248.50 |
| +0 | 114.53 | -21.50 |
| +25 | 112.31 | -2,241.50 |
| +50 | 110.15 | -4,401.50 |

<!-- /note -->

The margin for this contract is only about 2,900. A bank that owns many bonds can sell these futures in a second and be protected, instead of selling hundreds of
bonds one by one.

## The Rust in it

**One arm for several cases.** Futures, currencies and swaps all have margin in percent, so they share one line:

```rust
// src/domain/margin.rs
            Product::Future { margin_bps, .. }
            | Product::Fx { margin_bps, .. }
            | Product::Swap { margin_bps, .. } => value.bps(*margin_bps),
            _ if qty >= 0 => Money::ZERO,
```

The `|` means "or". It works because `margin_bps` has the same type in all three. The next line is a *guard*: `_` matches everything that is left, but only if
the condition holds too. So the order of the lines matters. What you bought and paid for in full needs no margin, and the lines after that one only see things
that were sold short.

**`matches!` asks a yes-or-no question:**

```rust
// src/domain/instrument.rs
        matches!(self.product, Product::Future { .. } | Product::Fx { .. } | Product::Swap { .. })
```

The `!` tells you that it is a macro: it writes a small `match` for you that gives back `true` or `false`.

**What is not there.** `margin.bps(MARGIN_CALL_BPS)` works with whole numbers of cents and whole basis points, and rounds up. There is no `0.25` anywhere. When a
rule decides about somebody's money, it should give the same answer on every computer.

## Try it on the screen

![The futures, and a position in two of them](pictures/app-futures.png)

*One contract* is how much you really move, and *Margin* is all that is set aside for it. This account has sold one index future and bought one of oil.

Prices are random, so yours will be different.

1. Open **Futures** and compare the prices of the two index contracts with example 4.
2. Buy one `OIL` contract and look at your cash. Then press **End day**, and look again.
3. Open an account with 10,000, buy one oil contract, and in **Risk**, under *Your own scenario*, let oil fall by 8%. Press **Make it happen**, and read
   what happened under **Activity**.
4. Buy some of each stock and hedge them with the index. In **Risk**, *On a bad (or very good) day* should show small numbers.

## Exercises

1. You sell 2 oil contracts at 70.00 and oil falls to 68.50. What have you earned, without fees?
2. The index is at 4,000, interest is 5%, dividends are 2%. What is the fair price of a future that ends in a year? (Adding and
   subtracting is close enough.)
3. That future trades at 4,200. What do you do?
4. You own shares worth 390,000, and the index is at 3,900. How many futures protect you? What do you still earn or lose if your shares rise by 3% and
   the index by 2%?
5. A contract needs a margin of 7,000, and your account has 8,000. How much can you lose before the app closes the position? Assume that
   the margin stays the same.
6. Why does `PositionSettled` set `position.cost = value`? What would happen without this line?

<details>
<summary>Answers</summary>

1. 1.50 × 1,000 × 2 = 3,000.00. You sold first, so a falling price is good.
2. 4,000 × (1 + 0.05 − 0.02) = 4,120.
3. Sell the future, borrow 4,000 and buy the shares. After a year, deliver: you get 4,200 and 80 of dividends, and pay back 4,200. That leaves 80,
   whatever the index does.
4. 390,000 / (10 × 3,900) = 10, sold. The shares earn 11,700 and the futures lose 7,800, so you keep 3,900: the 1% by which you were better.
5. You have 1,000 free. A quarter of the margin is 1,750. So 2,750.
6. The profit of today would be paid again tomorrow, and the day after that.

</details>

Next: [6. Bonds](06-bonds.md)
