# 10. All together

You now know seven products. This chapter puts them into one account, looks at them as a risk manager would, and ends with you
building a product of your own.

## They are all the same few ideas

| | You pay at the start | What you get | It ends | You can lose |
| --- | --- | --- | --- | --- |
| [Stock](03-stocks.md) | The full price | A part of a company, dividends | Never | What you paid |
| [Bought option](04-options.md) | A small price | A right | On its expiry | What you paid |
| [Sold option](04-options.md#the-other-side) | Nothing, you get money | A duty | On its expiry | Much more than you got |
| [Future](05-futures.md) | Nothing, only margin | The change of a price | On its expiry | More than the margin |
| [Bond](06-bonds.md) | The full price | Interest, and 100 at the end | On its maturity | What you paid |
| [Swap](07-swaps.md) | Nothing, only margin | A fixed rate for a floating one | On its maturity | More than the margin |
| [Currency](08-currencies.md) | Nothing, only margin | The change of a rate | Never | More than the margin |
| [Repo](09-repos.md) | Bonds, or cash | Cash, or bonds | After its term | What the haircut does not cover |

And they are connected. Interest rates are at the centre, because money later is worth less than money now, whatever it is for:

```mermaid
flowchart LR
    rates([Interest rates]) --> bonds[Bonds]
    rates --> swaps[Swaps]
    rates --> repos[Repos]
    rates --> futures[Futures]
    rates --> options[Options]
    stocks[Stocks] --> options
    stocks --> futures
    volatility([Volatility]) --> options
    oil([Oil]) --> futures
    bonds --> repos
```

An arrow means "changes the price of". In the code, almost all of these arrows are in one function: `theory` in `src/market.rs`. It takes the state of the market and a product, and gives back a price. (Only repos are
set somewhere else: `with_repo_rates` in the same file.)

## What if everything happens at once?

### Example 1: four unusual days

An account with 1,000,000 has a bit of everything. The **Risk** tab plays through four days that have happened in one form or another:

<!-- stress -->

| You have | Crash | Rate shock | Oil spike | Rally |
| --- | ---: | ---: | ---: | ---: |
| 500 `NOVA` | -18,740 | -4,685 | -3,748 | +9,370 |
| 5 `QNTM-19FEB27-130P` | +9,578 | +1,557 | +1,238 | -2,763 |
| sold 2 `INDEX-MAR27` | +15,735 | +3,759 | +3,090 | -7,820 |
| 1 `OIL-FEB27` | -10,945 | +91 | +21,804 | 0 |
| 200 `GOV-JAN37` | +12,846 | -15,793 | -4,087 | 0 |
| 100 `ATLS-JAN32` | +3,376 | -4,318 | -1,099 | 0 |
| sold 3 `SWAP-JAN32` | -10,413 | +13,309 | +3,388 | 0 |
| 50 `EURUSD` | -1,628 | 0 | 0 | 0 |
| **Together** | **-190** | **-6,079** | **+20,586** | **-1,213** |

<!-- /stress -->

- **Crash:** stocks −20%, volatility up by 25 points, rates down by 0.75%, oil −15%.
- **Rate shock:** rates up by one point, stocks −5%.
- **Oil spike:** oil +30%, stocks −4%, rates up by a quarter of a point.
- **Rally:** stocks +10%, volatility down by 8 points.

Read the first column. The shares lose almost 19,000 in the crash, but the put and the sold index earn more than that. Oil loses, bonds win, because rates usually fall in a crash. In the end almost nothing happens.

Now read the third column. This account looks well protected, but it is really a bet on oil. You would never have seen that by looking at one position after the other. That is why there is a risk
report.

How does it work? The app makes a copy of the market with all changes in it, prices everything again, and subtracts:

```rust
// src/scenario.rs
    pub fn profit(&self, shock: &Shock) -> f64 {
        cents(self.value(&self.view.shocked(shock)) - self.value(&self.view))
    }
```

There is no formula for risk in it, and nothing about options or bonds. If a new product has a price, it has a risk report as well.

### How bad could tomorrow be?

Disasters are rare. For a normal day, the app plays through 1,000 made-up nights, sorts the results, and looks at the bad end. For this account it says that 19 of 20 days should lose less than 3,584. This is called
**value at risk**, and every bank reports it.

It is a useful number and a dangerous one. It says nothing about the 20th day. In 2007 the finance chief of a large bank said that they were seeing things that should happen once in many thousand years, *several days in a row*. The world was
fine. The model was wrong.

## Why did I make money today?

### Example 2: one day, taken apart

The next day. NOVA rose, QNTM fell, oil fell a little, rates went up by 0.05%, and you sold 100 shares of NOVA:

<!-- profit -->

| Why | Profit |
| --- | ---: |
| `NOVA` moved | +1,493.90 |
| `QNTM` moved | +835.33 |
| `EURUSD` moved | +152.50 |
| Oil moved | -666.91 |
| Interest rates moved | -370.30 |
| Time passed | -41.64 |
| What the trades cost against the middle price | +19.12 |
| Interest | +105.10 |
| Fees | -9.56 |
| **The whole day** | **+1,517.54** |

<!-- /profit -->

This is under **Performance**, and it is the question a good trader asks every evening. Did you earn money for the reason that you had in mind? If you bought NOVA because you believed in it, then yes. If you had
only earned because oil moved, it was luck, and luck turns.

The parts add up to the total *to the cent*. That is not easy, because the causes also affect each other. `src/explain.rs` moves one thing at a time, from the prices of yesterday to those of today, and
whatever the last step cannot explain is written down as what it is.

## Build your own

You learn a program by changing it. Here are three changes, from one line to one weekend. I have tried the first two, so you can compare.

### 1. A bond without coupons (one line)

A **zero-coupon bond** pays no interest at all. You buy it cheap and get 100 at the end. What does one over 10 years cost if rates are at 4.2%? Write down a guess first.

In `src/market.rs`, find `BONDS`. Change the `6` in its type to `7`, and add this line:

```rust
// Example: a bond that pays nothing until the end
    ("ZERO", "Zero", 10, 0, 300, 0.0),
```

Start the app and open **Bonds**. `ZERO-JAN37` costs about 65.66, and its duration is 10.0. It has to be: all of the money comes after 10 years, so you wait exactly 10 years for it.

You did not write anything about its price, its yield, its risk or its repos. All of that follows from the payments.

Then run `cargo test`. Three tests of this book fail, in chapters 1, 6 and 9. They show lists of all bonds, and now there is one more. This is what tests are for: they tell you what else your change
touched. (`WRITE_BOOK=1 cargo test --test handbook` writes the tables again.)

### 2. A new kind of product (let the compiler lead you)

Say you want to trade gold: you own it and pay for it in full, and it pays nothing. In `src/domain/instrument.rs`, add a line with `Gold,` to `enum Product`, and run `cargo check`:

```text
error[E0004]: non-exhaustive patterns: `&instrument::Product::Gold` not covered
  --> src/domain/margin.rs:45:15
error[E0004]: non-exhaustive patterns: `&instrument::Product::Gold` not covered
  --> src/market.rs:404:15
error[E0004]: non-exhaustive patterns: `instrument::Product::Gold` not covered
  --> src/market.rs:820:37
```

(The line numbers may be a little different by now.) That is a to-do list, made by the compiler:

1. **Margin:** what has to be set aside if somebody sells gold short?
2. **Theory:** what should it cost?
3. **Quote:** how far apart are bid and ask?

For all three, look at what `Product::Stock` does. In Java you would search the whole program for `instanceof` and hope that you found everything.

### 3. Finish it (a weekend)

The compiler cannot find every place. Where the code says `_ => {}` ("everything else: do nothing") or `matches!`, a new product silently falls into "everything else". So search for `Product::Stock` and decide for
each place whether gold belongs there. These are the important ones:

- `View::of` in `src/market.rs` remembers today's prices.
- `end_day` in `src/domain/settlement.rs` saves the closing prices.
- `list_products` in `src/market.rs` puts it on the market.
- The part of `src/market.rs` that moves the prices every second.
- `PRODUCTS` in `static/app.js` is the row of tabs on the screen.

Write the test first: *I buy 10 ounces, the price rises by 5.00, and I have earned 50.00 less the fee.* The existing tests in `tests/` show you how. When it passes, you have read most of this program.

More ideas are at the end of the [guide](../guide.md#ideas-to-build-yourself).

## The Rust in it

**Copy, change, compare.** You have seen this three times: DV01, stress tests, and the breakdown of a day. The original is never touched, because each function takes `&self`, which only allows reading. So
many of these calculations could run at the same time, and none could disturb another. In Java you would have to promise it in a comment.

**The size of a list is part of its type.** That is why you had to change the `6`. `[T; 6]` is an array of exactly six, stored inside of the program. A `Vec<T>` can grow. The compiler counts for you, and it
does not let you forget.

**What `_` costs.** It is short and convenient in a `match`. But you give up the compiler's to-do list. Good Rust code names all cases when a new one would matter, and uses `_` when it would not.

## Last exercises

1. Look at the row of the sold swaps in example 1. Why do they lose in the crash and win in the rate shock?
2. How would you get rid of the bet on oil?
3. The crash costs this account 190. Is it therefore safe?
4. Explain to a friend, without a single number, why a bond falls when interest rates rise.
5. Which of the seven products would you use if you own a bakery? An airline? A bank?

<details>
<summary>Answers</summary>

1. Who sold a swap pays the fixed rate. If new swaps are cheaper because rates fell, they overpay. If rates rise, they pay less than everybody else.
2. Sell the oil contract. If you need to keep it, buy a put on oil, if there is one. Here there is not, which is a good project.
3. No. It is safe against *this* crash. What if stocks and bonds fall together, as they did in 2022? The rate shock gives you a taste of it.
4. For example: "My old bond pays what was normal when I bought it. If new ones pay more, nobody wants mine, unless I make it cheaper."
5. For example: a bakery buys wheat futures. An airline buys fuel futures and sells the currencies in which it is paid. A bank needs swaps and repos every single day.

</details>

You made it. Every word that you want to look up again is in the [glossary](glossary.md).
