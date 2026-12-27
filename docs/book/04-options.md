# 4. Options

An option is a *right*. A **call** is the right to buy a share at a fixed price, the **strike**, until a certain day, the
**expiry**. A **put** is the right to sell at that price. You pay for the right once, and you never have to use it.

Think of a house. You pay the owner 5,000, and in return you may buy the house for 300,000 at any time in the next three
months. If a new train station is announced and the house is suddenly worth 350,000, you use your right and are 45,000 better
off. If not, you walk away and have lost 5,000. That contract is a call.

The names tell you everything. `QNTM-19FEB27-130C` is a call on QNTM with a strike of 130.00 that ends on
19 February 2027. A `P` at the end is a put. One **contract** is for 100 shares, so a price of 7.54 means that you pay 754.00.

In all examples of this chapter, QNTM costs 130.00, it is 13 January, and the options end on 19 February, in
37 days.

## What an option is worth at the end

On the last day there is nothing left to guess:

- A call is worth *price − strike*, or nothing if that is negative.
- A put is worth *strike − price*, or nothing if that is negative.

```rust
// src/domain/settlement.rs
        let worth = match kind {
            OptionKind::Call => spot - strike.micros(),
            OptionKind::Put => strike.micros() - spot,
        }
        .max(0);
```

The `.max(0)` is what you pay for. It is the difference between a right and a duty.

An option that would pay something now is **in the money**. One that would not is **out of the money**. **At the money** means that
the strike is about where the stock is.

### Example 1: one call, one put

The call costs 7.54 and the put 7.02. With a fee of 0.65, this is what each has earned after the last day:

<!-- bought -->

| QNTM at expiry | Bought call | Bought put |
| ---: | ---: | ---: |
| 100.00 | -754.65 | +2,297.35 |
| 110.00 | -754.65 | +1,297.35 |
| 120.00 | -754.65 | +297.35 |
| 130.00 | -754.65 | -702.65 |
| 140.00 | +245.35 | -702.65 |
| 150.00 | +1,245.35 | -702.65 |
| 160.00 | +2,245.35 | -702.65 |

<!-- /bought -->

The most you can lose is what you paid. The call has to end above 137.55 before you earn anything: the strike, plus what
you paid. That is the **break-even**.

![Profit of a bought call](pictures/option-call.png)

The dashed line is the first day. It is above the other one everywhere, because there are still 37 days in which something
could happen. That distance is the **time value**, and it melts away.

![Profit of a bought put](pictures/option-put.png)

### Example 2: the same money, in options

100 shares cost 13,000. For about the same money you could have 17 calls, which means 1,700 shares:

<!-- lever -->

| QNTM at expiry | 100 shares | 17 calls |
| ---: | ---: | ---: |
| 104.00 | -2,616.51 | -12,829.05 |
| 117.00 | -1,316.51 | -12,829.05 |
| 130.00 | -16.51 | -12,829.05 |
| 143.00 | +1,283.49 | +9,270.95 |
| 156.00 | +2,583.49 | +31,370.95 |

<!-- /lever -->

If QNTM rises by 10%, the shares earn 10% and the calls more than 70%. But in three of the five rows the calls lose
*everything*, even in the row where the stock has not moved. This is called **leverage**. Most people who lose all their
money with options lose it like this.

## The other side

For every buyer there is a seller, who gets the money and takes on the duty.

### Example 3: selling options

<!-- sold -->

| QNTM at expiry | Sold call | Sold put |
| ---: | ---: | ---: |
| 100.00 | +751.35 | -2,300.65 |
| 110.00 | +751.35 | -1,300.65 |
| 120.00 | +751.35 | -300.65 |
| 130.00 | +751.35 | +699.35 |
| 140.00 | -248.65 | +699.35 |
| 150.00 | -1,248.65 | +699.35 |
| 160.00 | -2,248.65 | +699.35 |

<!-- /sold -->

Compare it with example 1. It is the same table with the signs turned around, except for the spread and the fees, which both sides pay. An
option is a bet between two people, and what one wins, the other loses.

Sellers win often and a little, and lose rarely and a lot. That feels like free money until it does not. The app sets
2,600.01 aside for the sold call:

```rust
// src/domain/margin.rs
            // 20% of the underlying less how far it is out of the money, and at least 10%.
            Product::Option { kind, strike, .. } => {
                let spot = self.underlying.unwrap_or(*strike).micros();
                let out_of_money = match kind {
                    OptionKind::Call => (strike.micros() - spot).max(0),
                    OptionKind::Put => (spot - strike.micros()).max(0),
                };
                let per_unit = (spot / 5 - out_of_money).max(spot / 10);
```

A fifth of 130.00 is 26.00, times 100 shares. The last cent makes sure that rounding never leaves the margin too small.

## Building with options

Options become really useful when you combine them. The **Strategies** tab draws the profit of any combination before you
trade it.

### Example 4: insurance

You have 100 shares and worry about a crash. A put with a strike of 120 costs 3.23:

<!-- insured -->

| QNTM at expiry | 100 shares | Shares and a 120 put |
| ---: | ---: | ---: |
| 100.00 | -3,016.51 | -1,340.16 |
| 110.00 | -2,016.51 | -1,340.16 |
| 120.00 | -1,016.51 | -1,340.16 |
| 130.00 | -16.51 | -340.16 |
| 140.00 | +983.49 | +659.84 |
| 150.00 | +1,983.49 | +1,659.84 |
| 160.00 | +2,983.49 | +2,659.84 |

<!-- /insured -->

However far QNTM falls, you never lose more than 1,340.16. You can still earn, always 323.65 less than without it, which is the price of
the insurance. It works like insurance for a car: you hope that the money was wasted.

### Example 5: rent from your shares

You have 100 shares and do not expect much to happen. You sell a call with a strike of 140 and get 3.43 for each share:

<!-- covered -->

| QNTM at expiry | 100 shares | Shares and a sold 140 call |
| ---: | ---: | ---: |
| 100.00 | -3,016.51 | -2,674.16 |
| 110.00 | -2,016.51 | -1,674.16 |
| 120.00 | -1,016.51 | -674.16 |
| 130.00 | -16.51 | +325.84 |
| 140.00 | +983.49 | +1,325.84 |
| 150.00 | +1,983.49 | +1,325.84 |
| 160.00 | +2,983.49 | +1,325.84 |

<!-- /covered -->

You are better off in every row up to 140, and give up everything above it. This is a **covered call**. If the call is used
against you, the shares are there to pay for it, so no margin is needed.

### Example 6: a cheaper bet with a ceiling

You think that QNTM will rise, but not by much. Buy the 130 call and sell the 140 call:

<!-- spread -->

| QNTM at expiry | 130 call alone | 130/140 spread |
| ---: | ---: | ---: |
| 100.00 | -754.65 | -412.30 |
| 110.00 | -754.65 | -412.30 |
| 120.00 | -754.65 | -412.30 |
| 130.00 | -754.65 | -412.30 |
| 140.00 | +245.35 | +587.70 |
| 150.00 | +1,245.35 | +587.70 |
| 160.00 | +2,245.35 | +587.70 |

<!-- /spread -->

The sold call pays for almost half of the bought one. You risk 412.30 to earn at most 587.70, and break even at 134.12. The app
buys both or neither (`place_together` in `src/domain/engine.rs`), because having only one half would be a different bet.

### Example 7: betting on a surprise

QNTM reports its results on 12 January. You do not know if they will be good or bad, but you expect a big move. The evening before, you buy a
call *and* a put with strike 130 that end three days later. Together they cost 10.50. This is a **straddle**:

<!-- report -->

| QNTM moves | Call | Put | Profit on both |
| ---: | ---: | ---: | ---: |
| -15% | 0.01 | 19.49 | +898.70 |
| -9% | 0.01 | 11.69 | +118.70 |
| -5% | 0.20 | 6.67 | -364.30 |
| +0% | 2.08 | 2.04 | -639.30 |
| +5% | 6.84 | 0.30 | -337.30 |
| +9% | 11.78 | 0.03 | +129.70 |
| +15% | 19.54 | 0.01 | +903.70 |

<!-- /report -->

A move of 5% is a lot for one day, and you still lose. The market knew that the report was coming, so the options were
expensive before it. You only win if the surprise is bigger than everyone expected. The usual report of QNTM moves
it by 9%, which gets you about even.

## What is an option worth before the end?

This is the famous question, and the answer won a Nobel prize in 1997. Five things decide the price:

| | If it goes up, a call | If it goes up, a put |
| --- | --- | --- |
| Price of the stock | costs more | costs less |
| Strike | costs less | costs more |
| Time left | costs more | usually costs more |
| **Volatility** | **costs more** | **costs more** |
| Interest rate | costs a little more | costs a little less |

You can look up four of them. Only volatility is an opinion, so trading options really means trading opinions about
volatility.

What is missing? Whether you think that the stock will rise. That surprises everybody at first. The reason is that the seller can
protect itself: it buys some shares and adjusts the number as the price moves. What that costs does not depend on where the stock
goes, only on how much it shakes on the way. The price of the option is the cost of that protection.

### Example 8: the price of uncertainty

The same options with strike 130 and 37 days, for different volatilities:

<!-- volatility -->

| Volatility | Call | Put |
| ---: | ---: | ---: |
| 20% | 3.58 | 3.02 |
| 30% | 5.23 | 4.66 |
| 44% | 7.53 | 6.96 |
| 60% | 10.15 | 9.59 |
| 80% | 13.43 | 12.86 |

<!-- /volatility -->

Twice the volatility is about twice the price. You can also read the table backwards. If you see a call that
costs 10.15, the market must expect 60%. That is the **implied volatility**, and it is what professionals quote to each other.

The formula is called *Black-Scholes*, and in code it is short:

```rust
// src/pricing.rs
    let spread = volatility * years.sqrt();
    let d1 = ((spot / strike).ln() + (rate + volatility * volatility / 2.0) * years) / spread;
    let d2 = d1 - spread;
    let owed = strike * (-rate * years).exp();
```

```rust
// src/pricing.rs
        price: sign * (spot * normal(sign * d1) - owed * normal(sign * d2)),
```

In words, for a call: *what you get* minus *what you pay*, each times how likely it is.

- `spread` is how far the price typically moves until the end. There is the square root of time again, from [chapter 3](03-stocks.md#volatility).
- `owed` is the strike in today's money. Paying 130 later is cheaper than paying it now, because your money earns interest in the
  meantime.
- `normal(d2)` is the chance that the option ends in the money, in a world where shares grow as fast as savings.
- `sign` is +1 for a call and −1 for a put, so one formula does both.

### Example 9: calls and puts belong together

Buy a call and sell a put with the same strike. Whatever happens, you end up buying the share for 130.00: if it is above,
you use the call, and if it is below, the put is used against you. So the two together must cost the same as the share, less
130.00 in today's money:

> call − put = stock − strike in today's money
>
> 7.527 − 6.962 = 130.00 − 129.435 = 0.565

This is **put-call parity**. If it did not hold, you could buy the cheap side, sell the expensive one, and keep the difference
without any risk. The put on the screen costs about 4 cents more than 6.962, and you will see why further down.

## The Greeks

How does the price react? Each answer has a Greek letter. These are the February calls:

<!-- greeks -->

| Strike | Price | Delta | Gamma | Theta | Vega |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 115 | 17.53 | 0.82 | 0.0134 | -0.080 | 0.108 |
| 120 | 13.73 | 0.74 | 0.0169 | -0.093 | 0.134 |
| 125 | 10.37 | 0.65 | 0.0200 | -0.102 | 0.154 |
| 130 | 7.53 | 0.54 | 0.0218 | -0.105 | 0.164 |
| 135 | 5.22 | 0.43 | 0.0221 | -0.101 | 0.163 |
| 140 | 3.44 | 0.32 | 0.0207 | -0.089 | 0.149 |
| 145 | 2.15 | 0.23 | 0.0179 | -0.073 | 0.126 |

<!-- /greeks -->

| Name | The question | For the 130 call |
| --- | --- | --- |
| **Delta** | How much does it gain if the stock rises by 1.00? | 0.54, so it acts like 54 shares |
| **Gamma** | How much does delta change if the stock rises by 1.00? | 0.0218 |
| **Theta** | What does it lose in a day? | 0.105, or 10.50 for a contract |
| **Vega** | What does it gain if volatility rises by one point, from 44% to 45%? | 0.164 |

Delta is the most useful of them. It is also, roughly, the chance that the option ends in the money.

![Delta of a call](pictures/option-delta.png)

Shortly before the end, delta jumps from 0 to 1 around the strike. The option can still go either way, and every small move changes
the answer.

### Example 10: time runs out

![What a call is worth as time runs out](pictures/option-decay.png)

All three lines assume that QNTM stays exactly at 130. The call with strike 130 loses slowly at first and quickly at the end. The one with
strike 120 ends at 10.00, which is what it is worth without any time. Theta is not a cost that someone charges. It is hope that
runs out.

### Example 11: making the direction go away

You sold 10 calls. Their delta is 0.54, so you lose about as much as someone who is short 540 shares. What if you buy 540
shares?

<!-- hedge -->

| QNTM moves by | 10 sold calls | With 540 shares |
| ---: | ---: | ---: |
| -10 | +4,580.00 | -820.00 |
| -5 | +2,590.00 | -110.00 |
| -2 | +1,110.00 | +30.00 |
| +0 | 0.00 | 0.00 |
| +2 | -1,190.00 | -110.00 |
| +5 | -3,120.00 | -420.00 |
| +10 | -6,710.00 | -1,310.00 |

<!-- /hedge -->

This is a **delta hedge**. The large losses become small ones, whichever way the stock goes. They do not disappear, because delta changes on
the way: that is gamma. So you have to adjust, again and again, and each time it costs a little. In return you earn theta every day.
Whether that is enough depends on how much the stock really moves, compared with the volatility you sold.

The **Risk** tab can do it for you (*Automatic hedging*). Read `src/hedge.rs`, it has only 36 lines.

## Using an option before its last day

US stock options can be used on any day. Usually you should not, because you throw away the time value. Selling the option
brings more. There are two exceptions:

- **A call just before a dividend.** Only those who have the share get the dividend. The share then falls, and your call with it.
- **A put deep in the money.** You could have the strike now and earn interest on it.

### Example 12: the evening before a dividend

NOVA costs 187.40 and pays 1.40 tomorrow. These are its February calls:

<!-- early -->

| Strike | Using it pays | Selling it pays | Tonight |
| ---: | ---: | ---: | --- |
| 170.00 | 17.40 | 17.41 | Use it |
| 175.00 | 12.40 | 12.42 | Use it |
| 180.00 | 7.40 | 7.90 | Keep it |
| 185.00 | 2.40 | 4.56 | Keep it |
| 190.00 | 0.00 | 2.31 | Keep it |
| 195.00 | 0.00 | 0.98 | Keep it |
| 200.00 | 0.00 | 0.34 | Keep it |

<!-- /early -->

For low strikes, using the option pays as much as selling it, and by tomorrow it will have lost most of the dividend. For
the others the time value is still larger than that.

If you *sold* such a call, this is your problem: tonight, others will use it against you.

How do you price such a right? With a tree. The stock can go up a bit or down a bit, then up or down again, 60 times. At the end you
know what the option is worth. Then you walk back, one step at a time, and ask at every point: *is it better to use it here, or to go
on?*

```rust
// src/pricing.rs
                for ups in 0..=at {
                    value[ups] = rise * value[ups + 1] + fall * value[ups];
                }
```

```rust
// src/pricing.rs
                    let used = sign * (low * times + less);
                    // Quicker than `max`, which also looks after values that are not numbers.
                    *value = if used > *value { used } else { *value };
```

The first piece is "go on": the average of up and down, in today's money. The second is "use it here". Those few lines are where the
4 cents of example 9 come from.

## The Rust in it

**`match` gives back a value.** In the first piece of code of this chapter, `let worth = match kind { ... }.max(0);` is one expression. In Java you would declare
a variable and fill it in a `switch`. The compiler checks that every kind has an answer. If somebody adds a third kind of option,
the program does not compile until all the places that look at it have been dealt with.

**`let ... else` is for leaving early.** A final price only needs calculating for options:

```rust
// src/domain/settlement.rs
        let Product::Option { underlying, kind, strike, .. } = &instrument.product else {
            return self.settlement_price(symbol).unwrap_or(NOTHING);
        };
```

It says: *if this is an option, take out these three parts. If not, do this and leave.* After that line `strike` is simply there.
In Java it would be `if (!(product instanceof Option option)) return ...;`. The `..` skips the parts you do not need.

**Two meanings of the word.** Rust has a type called `Option` too, and it has nothing to do with trading. `Option<Price>` is "a price or
nothing", like `Optional<Price>` in Java. `Product::Option` is ours. The part before the `::` tells you which one it is.

**An array on the stack.** The tree has 61 prices after its last step:

```rust
// src/pricing.rs
        let mut with: [f64; STEPS + 1] =
            std::array::from_fn(|ups| (sign * (price(STEPS, ups) - self.strike)).max(0.0));
```

`from_fn` calls the closure for 0, 1, 2 and so on, and puts the results into an array. Its size is part of the type, so nothing has to be
allocated, unlike with a `Vec` or a Java array. That matters here, because every option on the screen is priced again each time its
stock moves. The loop then writes each step over the previous one, so the whole tree fits into one row.

## Try it on the screen

![The options on QNTM, and the risk of two calls](pictures/app-options.png)

Calls are on the left, puts on the right, and the strikes in the middle. Find the row for 130.00. Below is the **Risk** tab of an account that bought two of these calls: they
move like 117 shares, become like 4.9 shares more if QNTM rises by 1%, and lose 14.48 a day. That is delta, gamma and theta in plain words.

Prices are random, so yours will be different.

1. Open **Options**, choose QNTM, and find the strike closest to the price. Compare the price of the call and the put.
2. Buy one call. Look at **Exposure to each stock** in the **Risk** tab. It shows about 50 shares, although you own none.
3. In the **Strategies** tab, build the spread of example 6. Compare the chance of a profit with what you can win and lose.
4. Buy a call that ends soon and press **End day** a few times. The profit breakdown under **Performance** has a line *Time
   passed*.

## Exercises

1. A stock costs 50.00. A put with strike 45 costs 1.20. What do you earn or lose for one contract if the stock ends at 48, at 45, and at
   40, without fees?
2. You own 100 shares at 60.00, sell a call with strike 65 for 2.00, and the stock ends at 75.00. What did you earn? What would you
   have earned without the call?
3. A call costs 4.00, has a delta of 0.40, and a theta of −0.08. The stock rises by 2.00 today. What will it cost tomorrow, roughly?
4. A call with strike 100 costs 6.00 and the put 3.00. The stock is at 102.50, and interest is zero. Is that possible?
5. The market prices a share for a volatility of 30%, and you are sure that it will only be 20%. What do you do, and what do you
   have to do every day?
6. In *The Rust in it*, `let ... else` returns if the product is not an option. What would the compiler say if you left out the
   `return`?

<details>
<summary>Answers</summary>

1. At 48 and at 45 it is worth nothing: −120.00. At 40 it is worth 5.00: +380.00.
2. 5.00 on the shares up to the strike, plus 2.00: 700.00. Without the call 1,500.00.
3. 4.00 + 2 × 0.40 − 0.08 = 4.72. A little more in reality, because delta grows on the way (gamma).
4. No. Call − put should be 102.50 − 100 = 2.50, but it is 3.00. Sell the call, buy the put and buy the share: 0.50 a share
   without risk.
5. Sell options and hedge them with shares. Every day you have to adjust the number of shares as delta changes.
6. It refuses. After the line, `strike` has to exist, so the `else` part must leave the function (or the loop). Rust calls that
   *diverging*.

</details>

Next: [5. Futures](05-futures.md)
