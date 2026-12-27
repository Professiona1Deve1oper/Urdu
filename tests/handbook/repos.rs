//! Chapter 9: repos.

use serde_json::json;
use urdu::{domain::*, market::View};

use super::{Chapter, picture, story::*};

const BOND: &str = "GOV-JAN29";

#[test]
fn chapter() {
    let mut chapter = Chapter::open("09-repos");
    let mut story = Story::new("100000");
    let steady = |story: &mut Story| {
        let quote = Quote {
            symbol: BOND.into(),
            bid: price("100.00"),
            ask: price("100.01"),
            bid_size: 5_000,
            ask_size: 5_000,
        };
        story.engine.update_quote(quote).unwrap();
    };
    steady(&mut story);
    story.note("You start with cash");
    story.trade(BOND, Buy, 90);
    story.note("Buy 90 bonds at 100.01");
    let id = story.engine.open_repo(1, Direction::Borrow, BOND, 90, 7).unwrap();
    story.note("Borrow against all of them for 7 days");
    let repo = story.engine.repos(1).find(|repo| repo.id == id).unwrap().clone();
    let rate = f64::from(repo.rate_bps) / 100.0;
    chapter.says(&format!(
        "{} × {rate:.2}% × 7 / 360 = {}",
        amount(repo.cash).trim_end_matches(".00"),
        amount(repo.interest(repo.end))
    ));
    story.go_to("2027-01-11");
    steady(&mut story);
    story.note("7 days later: pay it back with interest");
    chapter.show("borrow", &story.told());
    let refused = {
        let mut story = Story::new("100000");
        story.trade(BOND, Buy, 90);
        story.engine.open_repo(1, Direction::Borrow, BOND, 90, 7).unwrap();
        story.place(BOND, Sell, 10, Pricing::Market).reason.unwrap()
    };
    chapter.says(&refused);

    let story = Story::new("100000");
    let mut rows = Vec::new();
    for (bond, quote) in story.engine.market() {
        let Product::Bond { haircut_bps, .. } = bond.product else { continue };
        let worth = bond.value(quote.bid, 10);
        let cash = worth - worth.bps(haircut_bps);
        rows.push(vec![
            format!("`{}`", bond.symbol),
            amount(worth),
            format!("{}%", f64::from(haircut_bps) / 100.0),
            amount(cash),
        ]);
    }
    chapter
        .show("haircut", &table(&["10 bonds of", "#Worth", "#Haircut", "#You can borrow"], &rows));

    // Buying more with borrowed money.
    let build = || {
        let mut story = Story::new("100000");
        steady(&mut story);
        let mut rows = Vec::new();
        for round in 1..=5 {
            let one = story.instrument(BOND).value(price("100.01"), 1);
            let qty = (story.summary().buying_power.cents() / one.cents()) as u64;
            story.trade(BOND, Buy, qty);
            if story.engine.open_repo(1, Direction::Borrow, BOND, qty, 1).is_err() {
                rows.push(vec![
                    round.to_string(),
                    qty.to_string(),
                    "refused".into(),
                    String::new(),
                    String::new(),
                ]);
                break;
            }
            let summary = story.summary();
            let held = summary.account.position_qty(BOND);
            rows.push(vec![
                round.to_string(),
                qty.to_string(),
                held.to_string(),
                amount(summary.borrowed),
                format!("{:.1} times", held as f64 * 1000.0 / 100_000.0),
            ]);
        }
        (story, rows)
    };
    let (story, rows) = build();
    chapter.show(
        "again",
        &table(
            &["#Round", "#Bonds bought", "#Bonds held", "#Borrowed", "#Your money at work"],
            &rows,
        ),
    );
    let held = story.summary().account.position_qty(BOND);
    let mut rows = Vec::new();
    for change in [-50, -25, 0, 25, 50] {
        let run = |leveraged: bool| {
            let mut story = if leveraged {
                build().0
            } else {
                let mut story = Story::new("100000");
                steady(&mut story);
                story.trade(BOND, Buy, 99);
                story
            };
            let before = story.summary().equity;
            let mut rates = story.engine.rates().clone();
            rates.curve.iter_mut().for_each(|point| point.rate += f64::from(change) / 100.0);
            let old = View::of(&story.engine).price(story.instrument(BOND));
            story.engine.update_rates(rates);
            let new = View::of(&story.engine).price(story.instrument(BOND));
            let bid = Price::nearest(100.0 + new - old, Price::from_cents(1));
            let quote = Quote {
                symbol: BOND.into(),
                bid,
                ask: Price::from_micros(bid.micros() + 10_000),
                bid_size: 5_000,
                ask_size: 5_000,
            };
            story.engine.update_quote(quote).unwrap();
            story.summary().equity - before
        };
        rows.push(vec![format!("{change:+}"), signed(run(false)), signed(run(true))]);
    }
    chapter.show(
        "moves",
        &table(
            &["#Rates change by", "#99 bonds, no loan", &format!("#{held} bonds with loans")],
            &rows,
        ),
    );

    let mut story = Story::new("100000");
    steady(&mut story);
    story.note("You start with cash");
    let id = story.engine.open_repo(1, Direction::Lend, BOND, 100, 30).unwrap();
    let repo = story.engine.repos(1).find(|repo| repo.id == id).unwrap().clone();
    let rate = f64::from(repo.rate_bps) / 100.0;
    chapter.says(&format!(
        "{} × {rate:.2}% × 30 / 360 = {}",
        amount(repo.cash).trim_end_matches(".00"),
        amount(repo.interest(repo.end))
    ));
    story.note("Lend against 100 bonds for 30 days");
    story.go_to("2027-02-03");
    story.note("30 days later: it is paid back with interest");
    chapter.show("lend", &story.told());

    let left = |times: i32| -> Vec<(i32, i32)> {
        (0..=10).map(|fall| (fall, (100 - times * fall).max(0))).collect()
    };
    picture(
        "repo-equity",
        json!({
            "title": "What is left of 100 if the bonds fall in value",
            "x": "How much the bonds fall, in percent", "y": "Your money", "legend": "below",
            "series": [
                { "name": "Without a loan", "points": left(1) },
                { "name": "4 times your money", "points": left(4) },
                { "name": "10 times your money", "points": left(10) },
                { "name": "25 times your money", "points": left(25) },
            ],
        }),
    );
    chapter.close();
}
