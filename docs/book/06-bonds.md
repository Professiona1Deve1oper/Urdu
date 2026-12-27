# 6. Bonds

A bond is a loan that you can sell. A government or a company borrows money from many people at once. Each of them gets a promise: *interest twice
a year, and the money back on a certain day.*

`GOV-JAN29` is a loan to the government. One bond is 1,000.00. It pays 3.75% a year, so 18.75 every half year (the **coupon**), and on
4 January 2029 you get the 1,000.00 back (the **maturity**).

Prices are per 100, not per bond. A price of 99.63 means that you pay 996.30 for one.

The market for bonds is larger than the one for shares, and it decides what a mortgage costs. It has one idea, and everything else follows from it.

## Money later is worth less than money now

If your bank pays 4% a year, then 100 today is 104 in a year. Turned around, 104 in a year is worth 100 today, and 100 in a year is worth
about 96. Finding out what a later payment is worth now is called **discounting**.

A bond is a list of later payments. So its price is the sum of what each of them is worth now.

### Example 1: the price of a bond, by hand

<!-- payments -->

| Day | It pays | Rate until then | 1.00 then is worth now | Worth now |
| --- | ---: | ---: | ---: | ---: |
| 2027-07-04 | 1.875 | 4.23% | 0.9792 | 1.836 |
| 2028-01-04 | 1.875 | 4.10% | 0.9599 | 1.800 |
| 2028-07-04 | 1.875 | 4.00% | 0.9418 | 1.766 |
| 2029-01-04 | 101.875 | 3.90% | 0.9249 | 94.226 |
| **Together** |  |  |  | **99.627** |

<!-- /payments -->

You could do this with a calculator and get the price that the app shows. Here it is in the code:

```rust
// src/pricing.rs
pub fn discount(curve: &[CurvePoint], years: f64, spread: f64) -> f64 {
    (-(rate_at(curve, years) + spread) / 100.0 * years).exp()
}
```

```rust
// src/pricing.rs
pub fn present_value(payments: &[(f64, f64)], curve: &[CurvePoint], spread: f64) -> f64 {
    payments.iter().map(|(years, amount)| amount * discount(curve, *years, spread)).sum()
}
```

The second function is the whole theory of bonds in one line: *for each payment, take the amount times the discount, and add them up.*

## The yield curve

In the table, each payment has its own interest rate. Lending for 30 years is not the same as lending for three months. The rates for all terms together are the
**yield curve**:

![The yield curve of the app on its first day](pictures/bond-curve.png)

It usually rises, because you want more if you have to wait longer. Here it first falls. That happens when people expect the central bank to
lower its rate soon. If even long terms pay less than short ones, the curve is called *inverted*, and in the past a recession often followed.

## Prices and rates go in opposite directions

You own a bond that pays 4%. Tomorrow new ones pay 5%. Who would still give you 100 for yours? Nobody. You have to sell it cheaper, until the buyer gets
5% as well. So **when rates rise, bonds fall**. The coupon of an old bond never changes, so its price has to.

### Example 2: how much?

<!-- rates -->

| Rates change by | 2 years | 10 years | 30 years |
| ---: | ---: | ---: | ---: |
| -100 | 101.59 (+2.0%) | 108.96 (+8.6%) | 119.90 (+18.7%) |
| -50 | 100.60 (+1.0%) | 104.53 (+4.2%) | 109.88 (+8.8%) |
| -10 | 99.82 (+0.2%) | 101.13 (+0.8%) | 102.68 (+1.7%) |
| +0 | 99.63 (+0.0%) | 100.29 (+0.0%) | 100.99 (+0.0%) |
| +10 | 99.43 (-0.2%) | 99.47 (-0.8%) | 99.33 (-1.6%) |
| +50 | 98.66 (-1.0%) | 96.25 (-4.0%) | 93.07 (-7.8%) |
| +100 | 97.71 (-1.9%) | 92.40 (-7.9%) | 86.02 (-14.8%) |

<!-- /rates -->

![When rates rise, bonds fall](pictures/bond-rates.png)

If you hold a 30-year bond and rates rise by one point, you lose about as much as in a bad year with shares. "Safe" only means that the government
pays you back at the end. It does not mean that the price is steady on the way.

Look at the line for 30 years again. It is bent in your favour: you gain 18.7% when rates fall by a point, but lose only 14.8% when they
rise. This is **convexity**.

### Example 3: three numbers for each bond

<!-- all -->

| Symbol | Name | Price | Yield | Duration | DV01 |
| --- | --- | ---: | ---: | ---: | ---: |
| `ATLS-JAN32` | Atlas Freight 5.75% 2032 | 100.09 | 5.73% | 4.3 | 0.44 |
| `GOV-JAN29` | Government 3.75% 2029 | 99.63 | 3.94% | 1.9 | 0.19 |
| `GOV-JAN32` | Government 4% 2032 | 100.05 | 3.99% | 4.5 | 0.46 |
| `GOV-JAN37` | Government 4.25% 2037 | 100.29 | 4.21% | 8.1 | 0.83 |
| `GOV-JAN57` | Government 4.5% 2057 | 100.99 | 4.44% | 16.6 | 1.68 |
| `VRDE-JAN34` | Verde Foods 7.25% 2034 | 99.94 | 7.26% | 5.6 | 0.56 |

<!-- /all -->

- **Yield** is what you earn a year if you buy now and wait until the end. It puts coupon and price into one number, so you can compare bonds.
- **Duration** is how many percent you lose if rates rise by one point. `GOV-JAN37` has 8.1, and in example 2 it lost 7.9%. The rest is convexity. It is also, roughly, how many
  years you wait for your money on average.
- **DV01** is the same in money: what *one* bond loses if rates rise by a hundredth of a point. For 100 of the 30-year bonds that is 168.00.

There is no formula for the yield. The app guesses:

```rust
// src/pricing.rs
    let (mut low, mut high) = (-50.0, 200.0);
    for _ in 0..60 {
        let middle = (low + high) / 2.0;
        if value(middle) > price { low = middle } else { high = middle }
    }
    (low + high) / 2.0
```

It is the game "I am thinking of a number". Each guess halves what is left, and after 60 rounds the answer is exact to the last digit that a computer can hold. It is
called *bisection*, and it is worth remembering, because it solves every problem where "too high" and "too low" can be told apart.

## Interest that has built up

A coupon is paid twice a year to whoever has the bond *on that day*. If you sell the day before, the buyer would get your half year of interest. That is not fair, so the buyer
pays you for it, on top of the price.

### Example 4: buying between two coupons

`GOV-JAN29` paid on 4 January and pays again on 4 July. You buy 20 bonds on 5 April, half way. The price stays at 100.00 the whole time, to keep it simple:

<!-- coupon -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| 5 April: buy 20 bonds at 100.00 | 79,811.60 | 20,178.40 | 99,990.00 | -10.00 |
| 2 July: the interest has built up | 79,811.60 | 20,360.80 | 100,172.40 | +172.40 |
| 6 July: the coupon has been paid | 80,186.60 | 19,994.00 | 100,180.60 | +180.60 |

<!-- /coupon -->

20 bonds at 100.00 are 20,000. You paid 188.40 more: the interest of 91 days. In July you get 375.00, for the full half year. So you earned the difference, for the
part of the time that the bond was yours. On that day the position loses the same amount again. A coupon is no more a gift than
[a dividend](03-stocks.md#dividends).

The price without this interest is the **clean** price, and the one with it the **dirty** price. Screens show the clean one, because the other one jumps twice a year for no good
reason.

## Will they pay?

A company can go bankrupt. So it has to pay more than the government.

### Example 5: the price of doubt

<!-- risk -->

| Bond | Price | Yield |
| --- | ---: | ---: |
| Government, 2032 | 100.05 | 3.99% |
| Atlas Freight, 2032 | 100.09 | 5.73% |
| Verde Foods, 2034 | 99.94 | 7.26% |

<!-- /risk -->

The first two bonds run for the same time and cost the same, but Atlas Freight pays more. That difference is the **credit spread**. In the app it is a fixed number for each company, added to the
rate in `discount`. In real life it moves every day, and it jumps when a company gets into trouble. A yield much higher than all others is not a bargain. It is a warning.

### Example 6: every bond ends at 100

![Every bond ends at 100, if rates stay at 4%](pictures/bond-pull.png)

A bond that pays more than the market costs more than 100, and one that pays less costs less. But at the end all of them pay back 100. So the first one loses
a little every year, and the last one gains. All three earn 4% a year in total. "It costs less than 100, so it is cheap" is a mistake.

## The Rust in it

**A chain instead of a loop.** This builds the list of payments:

```rust
// src/pricing.rs
    let mut payments: Vec<(f64, f64)> = bond
        .coupon_dates(date, maturity)
        .into_iter()
        .map(|day| (date.years_until(day), coupon))
        .collect();
    payments.push((date.years_until(maturity), 100.0));
```

It is like a Java stream. `into_iter` takes the dates one by one, `map` turns each into a pair, and `collect` puts them into the type that you ask for, here a `Vec`. `(f64, f64)` is a **tuple**:
two values without a name, handy when a class would be too much. You take it apart right where you need it, as in `|(years, amount)|`.

**Counting without an end.** Coupon dates are found from the maturity *backwards*, because that is the day we know:

```rust
// src/domain/instrument.rs
        let mut dates: Vec<Date> = (0..)
            .map(|n| maturity.add_months(-6 * n))
            .take_while(|&date| date > from)
            .filter(|&date| date <= to)
            .collect();
```

`(0..)` never ends. That is fine, because iterators are lazy: nothing is computed until somebody asks, and `take_while` stops asking.

**`f64` here, but not there.** Prices from a formula are estimates, so ordinary decimal numbers are good enough. As soon as something is *paid*, like a coupon, it is `Money` in whole cents. The
border between these two worlds is `Price::nearest`, and it is only crossed in one direction.

## Try it on the screen

![The bonds, with yield, duration and DV01](pictures/app-bonds.png)

Compare the yields: the two companies pay the most. *Interest so far* is what has built up for each bond since its last coupon. The account below owns 20 bonds of the government and 5 of Verde Foods.

Prices are random, so yours will be different.

1. Open **Bonds** and compare the yields. Which bond pays the most, and why?
2. Buy 10 of `GOV-JAN57`. In **Risk**, under *Your own scenario*, let interest rates rise by one point and press **Estimate**. Do the same with `GOV-JAN29`.
3. Look at the **Yield curve** below the market, then end a few days and watch it move.
4. Keep the bonds until July. **Skip a week** makes that quick. The coupon then appears under **Activity**.

## Exercises

1. A bond pays 5% a year, once a year, and ends in two years. All rates are 4%. What is it worth? Use 1/1.04 = 0.9615 and 1/1.04² = 0.9246.
2. A bond has a duration of 6. Rates fall by half a point. What happens to its price?
3. You own bonds with a DV01 of 500 in total. What do you lose if rates rise by 0.20%?
4. Is the yield of a bond that costs 95 higher or lower than its coupon?
5. A bond with a coupon of 20.00 every half year was last paid 45 days ago, and the half year has 180 days. How much do you pay on top of the price?
6. In the bisection, why is `low = middle` right when the value is *above* the price?

<details>
<summary>Answers</summary>

1. 5 × 0.9615 + 105 × 0.9246 = 101.89. More than 100, because it pays more than the market.
2. It rises by about 6 × 0.5 = 3%.
3. 0.20% is 20 basis points: 500 × 20 = 10,000.
4. Higher. You also gain the 5 at the end.
5. 20.00 × 45 / 180 = 5.00.
6. A higher rate gives a lower value. If the value is too high, the rate we tried is too low, so the answer is above `middle`.

</details>

Next: [7. Swaps](07-swaps.md)
