# 7. Swaps

An interest rate **swap** is an agreement between two sides to pay each other interest. One pays a **fixed** rate, which never changes. The other pays the
**floating** rate, which is whatever the market charges for one night. Nobody lends anybody anything. Only the difference is paid.

Why would anybody want that? Think of two neighbours with the same mortgage. One has a fixed rate and believes that rates will fall. The other
has a rate that changes every month and cannot sleep. They could swap: each pays the interest of the other one. The banks do not even have to know.

Swaps are the largest market in this book. Their amounts add up to several hundred trillion dollars, and almost nobody outside of a bank has heard of them.

`SWAP-JAN32` ends in January 2032 and has a fixed rate of 4%. One contract is about 100,000. That amount is called the **notional**, because it only exists to calculate
with. In the app:

- **Buy** a swap: you *receive* the fixed rate and *pay* the floating one.
- **Sell** a swap: the other way round.

## Who pays whom?

![A year that could happen](pictures/swap-legs.png)

The buyer knows what they get and not what they have to pay. While the floating rate is below 4%, they earn. Above it, they pay.

### Example 1: five nights

You buy 10 swaps, so 1,000,000. On Wednesday all rates fall by half a point:

<!-- nights -->

| Night | Days | You receive | You pay | In cash, for 10 swaps |
| --- | ---: | ---: | ---: | ---: |
| Monday | 1 | 4.00% | 4.30% | -8.20 |
| Tuesday | 1 | 4.00% | 4.30% | -8.20 |
| Wednesday | 1 | 4.00% | 3.80% | +5.40 |
| Thursday | 1 | 4.00% | 3.80% | +5.40 |
| Friday | 3 | 4.00% | 3.80% | +16.40 |

<!-- /nights -->

On Monday the difference is 0.30% a year. For one night that is 1,000,000 × 0.30% / 365 = 8.22. (The app says 8.20, because it rounds each of the ten contracts down to a cent.)
From Friday to Monday are three nights.

```rust
// src/domain/instrument.rs
        let days = from.days_until(to.min(maturity)).max(0) as Qty;
        let difference = i64::from(fixed_bps) - floating_bps;
        SWAP_NOTIONAL
            .prorate(difference.unsigned_abs() * days, 10_000 * 365)
            .times(difference.signum())
```

Real swaps pay every few months instead of every night. The amounts are the same in the end.

## What is a swap worth?

At the start, nothing: the fixed rate is chosen so that both sides are happy. If rates fall afterwards, you still receive the old, higher rate. Now
everybody would like to have your swap, so it is worth something.

The price in the app is *100 plus the value*, so 100.23 means that you are 0.23% of the notional ahead. That makes it look like a bond, and there is a good reason for that:

> **Buying a swap is like borrowing money every night and buying a bond with it.**

The bond pays you the fixed rate. The loan costs you the floating rate. The money itself comes in and goes out again, so it cancels out. If you have understood bonds, you have understood
swaps.

### Example 2: when rates move

<!-- rates -->

| Rates change by | Price | Bought 1 | Sold 1 |
| ---: | ---: | ---: | ---: |
| -100 | 104.88 | +4,629.00 | -4,671.00 |
| -50 | 102.53 | +2,279.00 | -2,321.00 |
| -10 | 100.68 | +429.00 | -471.00 |
| +0 | 100.23 | -21.00 | -21.00 |
| +10 | 99.77 | -481.00 | +439.00 |
| +50 | 97.98 | -2,271.00 | +2,229.00 |
| +100 | 95.79 | -4,461.00 | +4,419.00 |

<!-- /rates -->

The buyer earns when rates *fall*, exactly like somebody who owns a bond. The seller earns when they rise. The −21.00 in the middle is the fee and the spread.

You do not pay the 100,000. Only the margin is set aside, 2% for this one. So a move of one point costs more than twice the margin.

### Example 3: all four swaps

<!-- all -->

| Symbol | Fixed rate | Market rate | Price | DV01 |
| --- | ---: | ---: | ---: | ---: |
| `SWAP-JAN29` | 4.00% | 3.91% | 100.18 | 19.27 |
| `SWAP-JAN32` | 4.00% | 3.95% | 100.23 | 45.43 |
| `SWAP-JAN37` | 4.25% | 4.17% | 100.66 | 81.96 |
| `SWAP-JAN57` | 4.50% | 4.39% | 101.81 | 166.65 |

<!-- /all -->

The **market rate** is the fixed rate that a new swap would have today. If it is below the fixed rate of yours, yours is worth more than 100. **DV01** is what one contract
gains or loses if rates move by a hundredth of a point. A swap over 30 years moves almost nine times as much as one over two years.

Here is the price in code. `fixed * one_percent` is what you receive, and `floating` what you pay, both in today's money:

```rust
// src/pricing.rs
    let one_percent = (ends + between) * step;
    let floating = 100.0 * (1.0 - discount(curve, years, 0.0));
    (100.0 + fixed * one_percent - floating, floating / one_percent)
```

The second line is a small miracle. Nobody knows the floating rates of the next five years. How can their value be known today? Like this: take 100, lend it every night at
the rate of that night, and keep the interest. At the end you still have the 100. All of it together started with 100, so it is worth 100 today. Take away the final 100, in today's money, and
what is left is the interest. No forecast needed.

The last value answers the question "which fixed rate would be fair?" Both sides must be worth the same, so divide one by the other.

## What swaps are for

### Example 4: a bond without the risk of rates

You own 500 bonds `GOV-JAN32`, worth half a million, and you must not lose if rates rise. Your bonds have a DV01 of 229.20, and one swap has 45.43. So you sell 5 swaps:

<!-- hedge -->

| Rates change by | 500 bonds | With 5 swaps sold |
| ---: | ---: | ---: |
| -100 | +23,400.00 | +45.00 |
| -50 | +11,500.00 | -105.00 |
| +0 | -100.00 | -205.00 |
| +50 | -11,400.00 | -255.00 |
| +100 | -22,450.00 | -355.00 |

<!-- /hedge -->

22,450 of possible loss have become 355. What do you have now? The bonds pay you a fixed rate, and you pass a fixed rate on. In return, you get the floating one. You have turned a bond into something like a
savings account, without selling it.

Banks do this all day. They pay their customers a rate that changes and lend for 30 years at one that does not. Without swaps, every move of the central bank could ruin them. In 2023 *Silicon Valley
Bank* failed. It had bought long bonds and had hardly any protection when rates rose.

### Example 5: a loan you can plan with

A company has borrowed 1,000,000. It pays the floating rate plus 1%. The owners would rather know what they pay, so they *sell* 10 swaps at 4%:

<!-- loan -->

| Floating rate | Interest on the loan | From the swap | Together |
| ---: | ---: | ---: | ---: |
| 2% | -30,000.00 | -20,000.00 | -50,000.00 |
| 3% | -40,000.00 | -10,000.00 | -50,000.00 |
| 4% | -50,000.00 | 0.00 | -50,000.00 |
| 5% | -60,000.00 | +10,000.00 | -50,000.00 |
| 6% | -70,000.00 | +20,000.00 | -50,000.00 |

<!-- /loan -->

(These are the plain numbers for one year, without fees.) The loan and the swap move in opposite directions, and the company pays 5% whatever happens. If rates fall to 2%, it will be annoyed, because it could have had
3%. A hedge is not there to win. It is there so that you can think about your business.

## The Rust in it

**Split the sign from the size.** Look again at the first piece of code. `prorate` takes a number that cannot be negative, but the difference can be. So the size goes in with
`unsigned_abs()`, and the sign is put back with `signum()`, which is −1, 0 or 1. It also means that rounding always goes towards zero, so both sides are treated alike: the buyer never
gets a cent that the seller did not pay.

**Room for large numbers.** Here is `prorate`:

```rust
// src/domain/money.rs
    pub fn prorate(self, numerator: Qty, denominator: Qty) -> Money {
        Money((i128::from(self.0) * i128::from(numerator) / i128::from(denominator)) as i64)
    }
```

It multiplies before it divides, because dividing first would throw away the cents. But the product may be too large for 64 bits. Java would silently continue with a wrong number. Rust stops the program in a
test build and says *attempt to multiply with overflow*. Here the calculation happens in 128 bits, and only the result goes back into 64.

**Two results.** `swap` returns `(f64, f64)`: the price and the fair rate. The caller takes them apart in the same line:

```rust
// src/market.rs
                let (price, market_rate) = pricing::swap(&self.curve, fixed, years);
```

**Change a copy.** How does the app find DV01? It copies the curve, raises every point a little, and prices the swap again:

```rust
// src/market.rs
                let mut higher = self.curve.clone();
                higher.iter_mut().for_each(|point| point.rate += 0.01);
                let loss = price - pricing::swap(&higher, fixed, years).0;
```

No formula is needed, and it works for every product. `iter_mut` hands out each point so that you may change it. The original stays as it is: `clone` is written out in the code, so you always
see where a copy is made.

## Try it on the screen

![The swaps, and a position of two](pictures/app-swaps.png)

The market rate of every swap is below its fixed rate here, so all prices are above 100. The two swaps in the account are about 201,000 of somebody's money, but only 4,027.20 of margin is set aside.

Prices are random, so yours will be different.

1. Open **Swaps** and compare the market rates with the yield curve below.
2. Buy 5 of `SWAP-JAN32`. In **Risk**, *Your own scenario*, let interest rates fall by one point and press **Estimate**. Compare it with 5 times example 2.
3. End the day and find the payment under **Activity**.
4. Buy 100 of `GOV-JAN32` and sell 1 swap. What does *If one thing moves* say now?

## Exercises

1. You buy 20 swaps at 4%. The floating rate is 4.50%. What do you pay or get for a normal night?
2. Rates rise. Who is happy: the buyer or the seller of a swap?
3. You own bonds with a DV01 of 830 in total. A 10-year swap has a DV01 of 82. What do you do?
4. A company has a loan with a *fixed* rate, but expects rates to fall. Which swap does it want?
5. The market rate for five years is 3.95%. Someone offers you a new swap in which you receive 3.80%. Should you take it?
6. What does `(5_i64).signum() * 3` give? And `(-5_i64).unsigned_abs()`?

<details>
<summary>Answers</summary>

1. 2,000,000 × 0.50% / 365 = 27.40. You pay it, because the floating rate is higher.
2. The seller, who receives the floating rate.
3. Sell 10 swaps: 830 / 82 ≈ 10.
4. It wants to receive fixed and pay floating, so it buys swaps.
5. No. A fair one would give you 3.95%. The 0.15% a year goes to the one who offers it.
6. 3, and 5.

</details>

Next: [8. Currencies](08-currencies.md)
