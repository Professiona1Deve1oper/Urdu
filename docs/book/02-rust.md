# 2. The Rust you need

Ten ideas are enough to read this app. Each one comes with the place where it matters here, because Rust is easier
to learn from a program you care about. If you know Java, the comparisons will help.

## 1. Every value has one owner

In Java, any number of variables can point at the same object, and the garbage collector cleans up when the last
one is gone. In Rust, a value belongs to exactly one variable. When that variable goes out of scope, the value is
gone, right there. Giving it to a function *moves* it:

```rust
// Example: this does not compile
let order = new_order();
place(order);          // place() owns it now
println!("{}", order.id); // error: value borrowed here after move
```

To let a function only look, you lend it with `&`. To let it make changes, you lend it with `&mut`:

| You write | It means | In this app |
| --- | --- | --- |
| `order: Order` | Give it to me, for good | `place(request: OrderRequest)`: the engine keeps it |
| `order: &Order` | Let me look at it | `check(..., order: &Order, ...)`: a check changes nothing |
| `engine: &mut Engine` | Let me change it | `tick(engine: &mut Engine)`: moves the prices |

The rule that makes Rust special: while someone can change a value, nobody else can even look at it. Read the
signatures in `src/domain/risk.rs` with that in mind. `check` takes only `&`, so it *cannot* spend your money by
accident. In Java you would have to trust a comment.

## 2. A type for every meaning

A price and an amount of money are both numbers, but adding them makes no sense. So they are different types:

```rust
// src/domain/money.rs
impl std::ops::Add for Money {
    type Output = Money;
    fn add(self, other: Money) -> Money {
        Money(self.0 + other.0)
    }
}
```

`Money` holds a whole number of cents and nothing else, and `Price` holds millionths. `Money + Money` works because of
the lines above. `Money + Price` does not compile, because nobody wrote that. The wrapper costs nothing when
the program runs.

Why cents and not `f64`? Try `0.1 + 0.2` in any language with ordinary decimals: you get 0.30000000000000004. After
a million trades that is real money. Whole numbers of cents are exact.

## 3. Enums that carry data

A Java `enum` is a list of names. In Rust each case can have its own fields:

```rust
// src/domain/instrument.rs
pub enum Product {
    Stock,
    /// Settled in cash. No money changes hands up front, only margin is set aside.
    Future {
        underlying: String,
        expiry: Date,
        margin_bps: u32,
    },
```

A stock has no expiry, so there is no field for it that could be empty or wrong. You get the data out with
`match`:

```rust
// src/domain/instrument.rs
    pub fn total(self, value: Money, qty: Qty) -> Money {
        match self {
            Fee::Bps(bps) => value.bps(bps),
            Fee::PerUnit(fee) => fee.times(qty as i64),
        }
    }
```

If someone adds a third kind of fee, this no longer compiles until the new case is handled. In a program about
money, that is worth a lot. When you add a product to this app, the compiler gives you the list of places to visit.

## 4. No null

A value that may be missing has the type `Option<T>`: either `Some(value)` or `None`. You cannot use it as if it were
there. Stocks have no expiry, and this function says so in its type:

```rust
// src/domain/instrument.rs
    pub fn expiry(&self) -> Option<Date> {
        match self.product {
            Product::Future { expiry, .. } | Product::Option { expiry, .. } => Some(expiry),
            _ => None,
        }
    }
```

Three ways to deal with one, all common here:

```rust
// Example: what to do with an Option
if let Some(date) = instrument.expiry() { println!("ends on {date}"); }
let days = instrument.expiry().map_or(0, |date| today.days_until(date));
let Some(date) = instrument.expiry() else { return };   // leave now if there is none
```

## 5. Errors are values

Nothing is thrown. A function that can fail returns `Result<T, E>`: `Ok(value)` or `Err(reason)`. The question mark
means "if this is an error, stop here and return it":

```rust
// src/domain/exercise.rs
        let account = self.account(id)?;
        let price = self.worth_now(symbol).ok_or(Error::NotFound("option"))?;
```

Two ways to fail in two lines, and you can see both. `Rejection` in `src/domain/risk.rs` is the best example in the app:
an enum with one case for each reason, and the text for people right above it.

## 6. Traits

A trait is like a Java interface, but you can also add it to types you did not write. `#[derive(...)]` above a type
writes the simple ones for you:

| Trait | What you can do then |
| --- | --- |
| `Debug` | Print it for developers, with `{:?}` |
| `Clone` | Make a copy with `.clone()` |
| `Copy` | It is copied and not moved, for small things like `Price` |
| `PartialEq` | Compare with `==` |
| `Serialize`, `Deserialize` | Turn it into JSON and back |

`Display` is written by hand, because only you know how money should look. After that, `{}` works everywhere.

## 7. Closures and iterators

A closure is a small function without a name. `|x| x + 1` takes `x` and gives `x + 1`. Iterators use them to say what
you want and not how to loop:

```rust
// src/domain/settlement.rs
    pub(super) fn pledged(&self, account: AccountId, symbol: &str) -> Qty {
        self.repos(account)
            .filter(|repo| repo.direction == Direction::Borrow && repo.symbol == symbol)
            .map(|repo| repo.qty)
            .sum()
    }
```

Read it aloud: of the repos of this account, keep those that borrow against this bond, take their quantities, and
add them up. It runs as fast as a loop written by hand.

## 8. Lifetimes

Sometimes you see `'a`. It answers one question: how long may I keep this reference?

```rust
// src/domain/margin.rs
pub(super) struct Terms<'a> {
    pub instrument: &'a Instrument,
    pub quote: &'a Quote,
```

`Terms` does not own the instrument, it only points at it. `'a` tells the compiler that no `Terms` may live longer than
the instrument it points at. You write it rarely, and the compiler says when.

## 9. Threads that share nothing

The engine lives on its own thread. Others do not touch it, they send it work through a channel:

```rust
// src/desk.rs
type Reply = Box<dyn FnOnce() + Send>;
type Job = Box<dyn FnOnce(&mut Engine, &Journal) -> Reply + Send>;
```

Slowly, from the inside out. `FnOnce(&mut Engine, &Journal) -> Reply` is a function that can be called once, gets the
engine, and gives back a reply. `dyn` means any function of that shape. `Box` puts it on the heap, because functions
come in different sizes. `Send` promises that it is safe to hand to another thread. So a job is *a piece of work that
someone wants done with the engine*.

If you forget and share the engine between threads, it does not compile. Such mistakes cause the worst bugs
in Java, because they show up once a week and never while you are looking.

## 10. async and await

Waiting for the network should not keep a whole thread busy. An `async fn` can pause at each `.await` and let others work:

```rust
// src/desk.rs
        self.jobs.send(job).await.map_err(|_| Stopped)?;
        receiver.await.map_err(|_| Stopped)
```

Here it waits first for a place in the queue and then for the answer. Thousands of browsers can wait like that at the
same time, on a few threads. The engine itself has no `async` at all: it never waits, it only calculates.

You may have seen `.await??` in chapter 1. The first `?` is for "the engine has stopped" and the second for "the
engine said no". Two different problems, handled one after the other.

## Tests

The function has `#[test]` above it, and `assert_eq!` checks a result:

```rust
// tests/products.rs
#[test]
fn one_order_can_turn_a_long_position_into_a_short_one() {
    let mut desk = desk();
    desk.stock();
    desk.trade("NOVA", Buy, 10);
    desk.quote("NOVA", "110.00", "111.00");
    desk.trade("NOVA", Sell, 30);
```

The tests in `tests/products.rs` are short stories about trading, so they are a good place to look up how something
works. To run them all:

```bash
cargo test
```

To run only those with a word in their name:

```bash
cargo test dividend
```

## Exercises

1. What is the difference between `fn close(order: Order)` and `fn close(order: &mut Order)` for the caller?
2. `Money::from_cents(5) + Price::from_cents(5)` does not compile. Why is that good?
3. `account.position_qty("NOVA")` returns `i64`, but `Qty` is `u64`. Why are they not the same type?
4. What does `positions.get(symbol).map_or(0, |position| position.qty)` give for a stock you never traded?
5. Try it: add a case `Free` to `enum Fee` in `src/domain/instrument.rs`, and run `cargo check`. What do you see?

<details>
<summary>Answers</summary>

1. The first takes the order away from the caller for good. The second borrows it, changes it, and gives it back.
2. A price is per share, and money is a total. Adding them is always a mistake, and now you learn that
   before the program even runs.
3. A position can be negative, when you sold more than you had. The size of an order never is.
4. 0. `get` returns `None`, and `map_or` uses 0 for that.
5. An error in `total`, "non-exhaustive patterns: `Fee::Free` not covered", with the exact line. Undo it afterwards with
   `git checkout src/domain/instrument.rs`.

</details>

Next: [3. Stocks](03-stocks.md)
