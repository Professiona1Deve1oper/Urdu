# 9. Repos

You own bonds and need cash for a week. You could sell the bonds. Or you could sell them *and agree at the same time to buy them back in a week*, for a little more. That is a **repo**, short for
*repurchase agreement*.

Look at what really happens: you get money, you give something valuable as security, and later you pay back a bit more. It is a pawn shop, for banks. The "bit more" is the interest.

Every night, trillions of dollars are borrowed like this. When it stops working, as in September 2008, everything else stops too.

## Borrowing

### Example 1: cash for a week

You own 90 bonds of `GOV-JAN29`, worth 90,000. You have 10,000 left and need more:

<!-- borrow -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Buy 90 bonds at 100.01 | 9,991.00 | 90,000.00 | 99,991.00 | -9.00 |
| Borrow against all of them for 7 days | 98,191.00 | 1,800.00 | 99,991.00 | -9.00 |
| 7 days later: pay it back with interest | 9,917.60 | 90,064.80 | 99,982.40 | -17.60 |

<!-- /borrow -->

You get 88,200 and not 90,000. The missing 2% is the **haircut**. If you disappear, the lender sells your bonds, and wants to have its money back even if the price has fallen by then.

The interest is 88,200 × 4.28% × 7 / 360 = 73.40. Yes, 360. The money market pretends that a year has 360 days, because that was easier before there were computers.

Look at the row where you borrowed: *Together* did not change. You have more cash and owe exactly as much. **Borrowing does not make you richer.**
A week later the bonds have earned 64.80 of interest and the loan has cost 73.40. (The cash in your account earned something as well. The tables in this chapter leave that out.)

The bonds are still yours in every way that matters. You get their coupons, and you win or lose when their price moves. But you cannot sell them, because somebody else has them. If you try, the
app says:

> not enough to sell: this sells 10 and 0 are available

### Example 2: not every bond is as good

<!-- haircut -->

| 10 bonds of | Worth | Haircut | You can borrow |
| --- | ---: | ---: | ---: |
| `ATLS-JAN32` | 10,008.00 | 8% | 9,207.36 |
| `GOV-JAN29` | 9,962.00 | 2% | 9,762.76 |
| `GOV-JAN32` | 10,004.00 | 2% | 9,803.92 |
| `GOV-JAN37` | 10,028.00 | 3% | 9,727.16 |
| `GOV-JAN57` | 10,098.00 | 5% | 9,593.10 |
| `VRDE-JAN34` | 9,993.00 | 12% | 8,793.84 |

<!-- /haircut -->

The haircut is larger if the price can move a lot (30 years) or if the company might not pay (Verde Foods). A haircut tells you how much a lender trusts a bond. In 2008, haircuts for some risky ones went from almost nothing to nearly half within months.
Whoever lived on borrowed money had to sell, which pushed prices down, which raised haircuts again.

## The loop

Now something clever, and dangerous. With the cash you borrowed, you buy *more* bonds. Then you borrow against those too.

### Example 3: again, and again

You start with 100,000:

<!-- again -->

| Round | Bonds bought | Bonds held | Borrowed | Your money at work |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 99 | 99 | 97,020.00 | 1.0 times |
| 2 | 98 | 197 | 193,060.00 | 2.0 times |
| 3 | 96 | 293 | 287,140.00 | 2.9 times |
| 4 | 94 | refused |  |  |

<!-- /again -->

After three rounds you own bonds for almost three times your money. In the fourth round the app refuses, because it allows at most 3 times your own money as loans. With a haircut of 2% and no other limit, you could reach 50 times.

Why would you do that? If a bond yields 4.5% and the loan costs 4.3%, you earn the small difference many times over. What can go wrong?

### Example 4: what a small move does

<!-- moves -->

| Rates change by | 99 bonds, no loan | 387 bonds with loans |
| ---: | ---: | ---: |
| -50 | +960.30 | +3,753.90 |
| -25 | +485.10 | +1,896.30 |
| +0 | 0.00 | 0.00 |
| +25 | -475.20 | -1,857.60 |
| +50 | -950.40 | -3,715.20 |

<!-- /moves -->

The same quarter of a percent hurts four times as much. ([Chapter 6](06-bonds.md) explains why bonds fall when rates rise.)

![What is left of 100 if the bonds fall in value](pictures/repo-equity.png)

With 25 times your money, a fall of 4% wipes you out. That was about the leverage of *Long-Term Capital Management* in 1998, whose partners included two winners of the Nobel prize, the very one for the option formula of
[chapter 4](04-options.md). They were right about most of their trades. They just ran out of money before the market agreed.

## Lending

### Example 5: the other side

You have cash and want to be sure to get it back. So you lend it against bonds. This is a **reverse repo**:

<!-- lend -->

| What happens | Cash | Positions | Together | Profit |
| --- | ---: | ---: | ---: | ---: |
| You start with cash | 100,000.00 | 0.00 | 100,000.00 | 0.00 |
| Lend against 100 bonds for 30 days | 2,000.00 | 98,000.00 | 100,000.00 | 0.00 |
| 30 days later: it is paid back with interest | 100,343.00 | 0.00 | 100,343.00 | +343.00 |

<!-- /lend -->

30 days later is a Wednesday, 3 February. You earn 98,000 × 4.20% × 30 / 360 = 343.00, a bit more than your cash would earn by itself, and you hold bonds worth 100,000 in the meantime. The borrower pays 4.30% and you get 4.20%: the
difference is what the bank in the middle keeps. Money market funds, where many people park their savings, do little else.

## What if the money is not there?

You borrowed for a week and spent the cash on more bonds. The week is over, and you cannot pay. In real life you call around and look for somebody who lends to you again. That is called **rolling**, and it works every day, until the day it
does not. The app always finds somebody, for one day at a time:

```rust
// src/domain/settlement.rs
        if repo.direction == Direction::Borrow && short && outlives {
            let rate_bps = self.rates.repo.first().map_or(repo.rate_bps, borrowing_rate);
            let (id, start) = (self.repo_count + 1, self.date);
            let renewed = Repo { id, cash: -cash, rate_bps, start, end, ..repo };
            self.record(Event::RepoOpened { repo: renewed });
        }
```

The new loan is for the old amount *and* its interest. So the debt grows by itself, as long as nothing is paid back.

Compare this with the 30-year bonds that you bought with it. You lend for 30 years and borrow for a day. This is what every bank does, and it is why there are central banks: somebody has to
lend when nobody else wants to.

## The Rust in it

**Errors with a question mark.** `open_repo` starts by looking for everything it needs:

```rust
// src/domain/settlement.rs
        let owner = self.account(account)?;
        let terms = self.terms(symbol).ok_or(Error::NotFound("symbol"))?;
        let Product::Bond { maturity, haircut_bps, .. } = terms.instrument.product else {
            return invalid("a repo needs bonds as security");
        };
```

The `?` means: *if this failed, leave the function and hand the error to whoever called it.* It is like an exception, but visible. You see every place where the function can stop, and the return type says that it can.
`ok_or` turns "nothing" into an error with a name.

**Copy the rest.** In the piece of code about renewing, `..repo` fills in all the fields that are not named: account, direction, symbol and quantity stay as they were. In Java you would call a constructor with nine arguments and hope that they are in the
right order.

**An enum instead of a boolean.** The direction could have been `is_lending: bool`. But compare `open_repo(1, true, ...)` with `open_repo(1, Direction::Lend, ...)`. And the `match` puts both sides next to each other:

```rust
// src/domain/repo.rs
        match self.direction {
            Direction::Borrow => -(self.cash + self.interest(date)),
            Direction::Lend => self.cash + self.interest(date),
        }
```

That is the whole difference between borrowing and lending: a minus sign.

**Decide first, record later.** `open_repo` checks everything and changes nothing until its last lines, where it records one event. If anything is wrong, it leaves early and the account is untouched. There is no half-done repo to clean up. The whole
engine is built like this, as you saw in [chapter 1](01-the-app.md#why-save-events-and-not-balances).

## Try it on the screen

![The repo desk with one open loan](pictures/app-repos.png)

The form tells you what you will get before you agree. Below it is an open loan: 19,568.83 for 20 bonds, at 4.16%, until 14 January.

Prices are random, so yours will be different.

1. Buy 50 of `GOV-JAN29`, open the **Repo desk**, and borrow against them for 7 days. Check the amount and the interest by hand.
2. Try to sell the bonds.
3. Do the loop of example 3 until the app refuses.
4. In **Risk**, *Your own scenario*, let interest rates rise by one point. Compare the result with your own money.
5. End the days until the loan is due, and read what happened under **Activity**.

## Exercises

1. You borrow against 200 bonds at a price of 98.00 with a haircut of 5%. How much cash do you get?
2. You borrow 50,000 for 30 days at 4.30%. What does it cost?
3. With a haircut of 10%, how often can you do the loop? What is the most you could own for each 1.00 of your own? (The amounts get smaller by the same factor each time.)
4. A fund owns bonds worth 20 times its own money. They fall by 3%. What is left?
5. A bond yields 4.4% and repos cost 4.3%. You use 10 times your own money. What do you earn a year, in percent of your own money? What happens if repos cost 4.6% next month?
6. `finish_repo` begins with `let repo = self.repos[&id].clone();`. Why does it copy the repo?

<details>
<summary>Answers</summary>

1. 200 × 980 = 196,000, less 5%: 186,200.
2. 50,000 × 4.30% × 30 / 360 = 179.17.
3. As often as you like, but each time you get only 90% of the last one: 1 + 0.9 + 0.81 + ... = 1 / 0.1 = 10.
4. 20 × 3% = 60% is lost, so 40% is left.
5. 10 × 4.4% − 9 × 4.3% = 5.3%. With 4.6% it is 10 × 4.4% − 9 × 4.6% = 2.6%, less than without any loan.
6. The function goes on to call `self.record(...)`, which changes `self`. That is not allowed while something still borrows a part of it. With its own copy, nothing is borrowed any more.

</details>

Next: [10. All together](10-together.md)
