# The Urdu book

Learn finance and Rust at the same time, from one program. Each chapter explains a kind of product from the beginning, works
through examples with real numbers, shows the code that makes it work, and ends with exercises and their
answers.

You need no knowledge of finance. If you have programmed before, in Java for example, you know enough.

| Chapter | What you learn about finance | What you learn about Rust |
| --- | --- | --- |
| [1. How the app works](01-the-app.md) | The life of an order | How a program is put together, with diagrams |
| [2. The Rust you need](02-rust.md) | | Ten ideas that are enough to read the code |
| [3. Stocks](03-stocks.md) | Bid and ask, selling short, dividends, volatility | One function for every trade |
| [4. Options](04-options.md) | Calls and puts, insurance, spreads, volatility, the Greeks | `match`, `Option`, and a tree in an array |
| [5. Futures](05-futures.md) | Margin, leverage, fair prices, protecting shares | One `match` arm for several cases, guards |
| [6. Bonds](06-bonds.md) | The value of time, the yield curve, duration, coupons | Iterators, tuples, and searching for an answer |
| [7. Swaps](07-swaps.md) | Fixed against floating, protecting bonds and loans | Signs, overflow, changing a copy |
| [8. Currencies](08-currencies.md) | Pairs, pips, protecting an invoice | Whole numbers for prices, `derive` |
| [9. Repos](09-repos.md) | Borrowing against bonds, haircuts, leverage | `?`, enums instead of booleans, decide first and record later |
| [10. All together](10-together.md) | Risk, bad days, where a profit came from | Building a product of your own, led by the compiler |

Any word you do not know is in the [glossary](glossary.md).

## How to study it

- **Read chapters 1 and 2 first.** After that, the products can be read in any order, but the later ones build on the earlier ones.
- **Keep the app open next to it.** Every chapter has something to try. How to start it is in the
  [README](../../README.md#run-it).
- **Do the exercises on paper** before you open the answers. Working out a number yourself teaches more than reading ten.
- **Open the file** when you see a piece of code. Its first line says where it is from.
- **Break things.** Change a number in the code, run `cargo test`, and see which test notices.

One chapter takes about an hour with the exercises. The [guide](../guide.md) is the shorter way in: small experiments on the
screen, without the explanations.

## Can I trust the numbers?

Yes. The tables are not typed in. The engine of the app works them out, and a test fails if one of them no longer matches the
program. The same test checks that every piece of code in here is really in the source. It is in `tests/handbook`.
The examples use round prices, like 100.00 for a share, so that you can check them in your head. On the screen you will see others.
The pictures of the app are screenshots, taken once, and not checked by the test.
