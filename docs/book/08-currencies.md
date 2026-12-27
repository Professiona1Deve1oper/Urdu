# 8. Currencies

`EURUSD` at 1.0850 means: **one euro costs 1.0850 dollars**. That is all. The first currency is the thing you trade, and the second one is what you pay with. It is like the price
of a loaf of bread, only that the bread is money too.

So there is no "up" or "down" for money itself. If `EURUSD` rises, the euro gets more expensive *and* the dollar gets cheaper. It is the same sentence twice.

| Pair | Price on the first day | Read it as |
| --- | ---: | --- |
| `EURUSD` | 1.0850 | One euro costs 1.0850 dollars |
| `GBPUSD` | 1.2700 | One pound costs 1.2700 dollars |
| `AUDUSD` | 0.6550 | One Australian dollar costs 65.5 US cents |

One unit in the app is 1,000 of the first currency. The smallest usual step, 0.0001, is called a **pip**. For 1,000 euros a pip is 10 cents. For a million euros it is 100 dollars.

It is the largest market of the world by what is traded in a day, several trillions of dollars. It has no building and no closing bell: it follows the sun from Sydney to New York.

## Trading a pair

### Example 1: buying euros

You have 10,000 dollars, think that the euro will rise, and buy 50,000 euros:

<!-- long -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 10,000.00 | 0.00 | 10,000.00 | 0.00 |
| Buy 50,000 euros at 1.0850 | 9,998.50 | -5.00 | 9,993.50 | -6.50 |
| The euro rises to 1.0950 | 9,998.50 | 500.00 | 10,498.50 | +498.50 |
| The day ends, and the profit is paid | 10,501.00 | -2.50 | 10,498.50 | +498.50 |
| The euro falls to 1.0900 | 10,501.00 | -252.50 | 10,248.50 | +248.50 |
| Sell 50,000 euros at 1.0900 | 10,247.00 | 0.00 | 10,247.00 | +247.00 |

<!-- /long -->

50,000 euros cost 54,250 dollars, and you only have 10,000. It works because this is a trade on **margin**, like a [future](05-futures.md). The app sets 5% aside, about 2,712, and pays profits and
losses every evening. You never see an actual euro.

The euro rose by 100 pips, which is 100 × 5.00 = 500.00 for you. Then it lost half of that again. After both fees of 1.50 and the spread, 247.00 are left.

### Example 2: selling euros

You can also sell what you do not have. That is not strange here at all: selling euros *is* buying dollars.

<!-- short -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 10,000.00 | 0.00 | 10,000.00 | 0.00 |
| Sell 50,000 euros at 1.0850 | 9,998.50 | -5.00 | 9,993.50 | -6.50 |
| The euro falls to 1.0650 | 9,998.50 | 1,000.00 | 10,998.50 | +998.50 |

<!-- /short -->

### Example 3: small moves, large amounts

A pair moves by about half a percent on a normal day. That sounds boring, so people trade with a lot of leverage. Here are 170,000 euros in the same account with 10,000 dollars:

<!-- leverage -->

| Euro moves | Profit | Of your 10,000 | Afterwards |
| ---: | ---: | ---: | --- |
| -4% | -7,383.10 | -74% | Closed |
| -2% | -3,694.10 | -37% | Closed |
| -1% | -1,849.60 | -18% | Open |
| +1% | +1,839.40 | +18% | Open |
| +2% | +3,683.90 | +37% | Open |
| +4% | +7,372.90 | +74% | Open |

<!-- /leverage -->

A move of 2% happens every month or two. It takes more than a third of the money, and the app closes the position. Many brokers let private customers do much more than this, and they have to
print on their websites how many of them lose money. It is usually around three out of four.

## What companies need it for

### Example 4: an invoice in euros

You run a company in Boston and have sold a machine to Germany for 200,000 euros. They pay in three months. At today's price that is 217,000 dollars. Your costs are 205,000 dollars, so
you expect to earn 12,000. But what will a euro be worth in three months?

You sell 200 units of `EURUSD` today:

<!-- invoice -->

| Euro in 3 months | The invoice brings | The hedge earns | Together |
| ---: | ---: | ---: | ---: |
| 0.9500 | 190,000.00 | +26,994.00 | 216,994.00 |
| 1.0000 | 200,000.00 | +16,994.00 | 216,994.00 |
| 1.0500 | 210,000.00 | +6,994.00 | 216,994.00 |
| 1.0850 | 217,000.00 | -6.00 | 216,994.00 |
| 1.1000 | 220,000.00 | -3,006.00 | 216,994.00 |
| 1.1500 | 230,000.00 | -13,006.00 | 216,994.00 |
| 1.2000 | 240,000.00 | -23,006.00 | 216,994.00 |

<!-- /invoice -->

![An invoice of 200,000 euros](pictures/currency-invoice.png)

If the euro falls to 1.00, the invoice only brings 200,000, and without protection you would have *lost* money on a machine that you sold well. With it, you get 216,994 in every row.
If the euro rises, you miss a gift, and that is fine. You build machines, you do not bet on currencies.

It is the same picture as with the [index and your shares](05-futures.md#protecting-what-you-have), and with [swaps and bonds](07-swaps.md#what-swaps-are-for). Own one thing, sell something that
moves like it, and the risk is gone.

## Why do prices move?

- **Interest rates.** If dollars pay 5% and euros 3%, many people want dollars. This is the strongest force from month to month.
- **Trade.** Whoever buys German machines needs euros.
- **Fear.** In a crisis, everybody wants dollars, even if the crisis started in America.
- **Inflation.** Over many years, the currency of a country where prices rise quickly gets weaker.

In real life, the first point has a consequence that this app leaves out. If you hold a pair over night, you get the interest of what you bought and pay the interest of what you sold. In the
app, currencies move at random and holding them costs nothing. Adding it would be a good exercise: look at how `SwapInterestPaid` is made in `end_day`.

## The Rust in it

**Six decimals.** Shares have prices like 187.40, and two decimals would do. Currencies need five. So a `Price` counts *millionths*:

```rust
// src/domain/money.rs
/// A price in millionths, which is fine enough for currencies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Price(i64);
```

1.0850 is stored as 1,085,000. One type serves everything from Australian dollars to an index at 3,888.

The line that starts with `#[derive` asks the compiler to write code for you. `PartialEq` and `Eq` are for `==`, `Ord` is for `<` and for sorting, `Copy` means that a price is simply copied like a number, and `Debug` prints
it in a failed test. In Java you would write `equals`, `hashCode` and `compareTo`, or use a `record`.

**One function for every product.** Money is made from a price in exactly one place:

```rust
// src/domain/instrument.rs
    pub fn value(&self, price: Price, qty: i64) -> Money {
        let micros = i128::from(price.micros()) * i128::from(qty) * i128::from(self.multiplier);
        Money::from_cents((micros / 10_000) as i64)
    }
```

A share has a multiplier of 1, an option 100, a currency 1,000. There are 10,000 millionths in a cent, which explains the division. For 50 units at 1.0850:

> 1,085,000 × 50 × 1,000 / 10,000 = 5,425,000 cents = 54,250.00

**Whose turn is it to be wrong?** `quote.closing_price(qty)` gives the bid for what you own and the ask for what you are short, so a position is always worth what you would really get for it. That is why example 1 starts with −6.50 and not
with zero.

## Try it on the screen

![The three currency pairs, and a position in euros](pictures/app-currencies.png)

10 units are 10,000 euros. They are worth 10,923.30 dollars, and 546.17 of that is margin.

Prices are random, so yours will be different.

1. Open **Currencies** and buy 10 units of `EURUSD`. How large is the spread in pips?
2. In **Risk**, look at *If one thing moves*. What does a move of the dollar do to you?
3. Sell 10 units of `GBPUSD` as well. You are now long the euro and short the pound. You have made your own pair, `EURGBP`, and the dollar hardly matters.
4. Set an alert on `EURUSD` a little above the current price, and end a few days.

## Exercises

1. `GBPUSD` is at 1.2700. How many pounds do you get for 10,000 dollars?
2. You buy 30 units of `AUDUSD` at 0.6550 and sell at 0.6620. What do you earn, without fees?
3. `EURUSD` is 1.0850 and `GBPUSD` is 1.2700. What does a euro cost in pounds?
4. You live in Paris and own American shares worth 50,000 dollars. The shares rise by 5% and `EURUSD` goes from 1.08 to 1.15. Did you earn anything in euros?
5. How do you protect yourself in exercise 4?
6. Why is `Price` an `i64` and not an `f64`? Give one reason that has to do with `==`.

<details>
<summary>Answers</summary>

1. 10,000 / 1.27 = 7,874.02.
2. 0.0070 × 30,000 = 210.00.
3. 1.0850 / 1.2700 = 0.8543.
4. Before: 50,000 / 1.08 = 46,296. After: 52,500 / 1.15 = 45,652. You lost 644 euros although your shares rose.
5. Buy euros against dollars, so buy `EURUSD`, for about 46,000 euros. It earns when the dollar falls.
6. With `f64`, 1.1 + 2.2 is not equal to 3.3. An order that waits for exactly 3.30 might never be filled. Whole numbers are equal or they are not.

</details>

Next: [9. Repos](09-repos.md)
