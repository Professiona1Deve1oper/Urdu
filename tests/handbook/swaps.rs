//! Chapter 7: interest rate swaps.

use serde_json::json;
use urdu::{domain::*, market::View};

use super::{Chapter, picture, story::*};

const SWAP: &str = "SWAP-JAN32";

#[test]
fn chapter() {
    let mut chapter = Chapter::open("07-swaps");
    let mut story = Story::new("100000");
    let view = View::of(&story.engine);
    let mut rows = Vec::new();
    for (swap, _) in
        story.engine.market().filter(|(swap, _)| matches!(swap.product, Product::Swap { .. }))
    {
        let figures = view.theory(swap).swap.unwrap();
        let Product::Swap { fixed_bps, .. } = swap.product else { unreachable!() };
        rows.push(vec![
            format!("`{}`", swap.symbol),
            format!("{:.2}%", f64::from(fixed_bps) / 100.0),
            format!("{:.2}%", figures.market_rate),
            format!("{:.2}", view.price(swap)),
            format!("{:.2}", figures.dv01),
        ]);
    }
    chapter
        .show("all", &table(&["Symbol", "#Fixed rate", "#Market rate", "#Price", "#DV01"], &rows));

    // What is paid every night.
    let mut rows = Vec::new();
    story.trade(SWAP, Buy, 10);
    for (night, basis_points) in [
        ("Monday", 0.0),
        ("Tuesday", 0.0),
        ("Wednesday", -50.0),
        ("Thursday", 0.0),
        ("Friday", 0.0),
    ] {
        story.rates(basis_points);
        let floating = story.engine.rates().curve[0].rate;
        let days = story.engine.date().days_until(story.engine.date().next_business_day());
        story.end_day();
        let paid =
            story.engine.activity(1).iter().rev().find_map(|recorded| match recorded.event {
                Event::SwapInterestPaid { amount, .. } => Some(amount),
                _ => None,
            });
        rows.push(vec![
            night.into(),
            days.to_string(),
            "4.00%".into(),
            format!("{floating:.2}%"),
            signed(paid.unwrap()),
        ]);
    }
    chapter.show(
        "nights",
        &table(&["Night", "#Days", "#You receive", "#You pay", "#In cash, for 10 swaps"], &rows),
    );

    let mut rows = Vec::new();
    for change in [-100, -50, -10, 0, 10, 50, 100] {
        let run = |side| {
            let mut story = Story::new("100000");
            story.trade(SWAP, side, 1);
            story.rates(f64::from(change));
            (View::of(&story.engine).price(story.instrument(SWAP)), story.earned())
        };
        let (value, bought) = run(Buy);
        rows.push(vec![
            format!("{change:+}"),
            format!("{value:.2}"),
            signed(bought),
            signed(run(Sell).1),
        ]);
    }
    chapter.show("rates", &table(&["#Rates change by", "#Price", "#Bought 1", "#Sold 1"], &rows));

    // Taking the interest rate risk out of a bond.
    let mut rows = Vec::new();
    let story = Story::new("1000000");
    let view = View::of(&story.engine);
    let bond = view.theory(story.instrument("GOV-JAN32")).bond.unwrap().dv01 * 500.0;
    let swap = view.theory(story.instrument(SWAP)).swap.unwrap().dv01;
    let count = (bond / swap).round() as u64;
    chapter
        .says(&format!("DV01 of {bond:.2}, and one swap has {swap:.2}. So you sell {count} swaps"));
    for change in [-100, -50, 0, 50, 100] {
        let run = |hedged: bool| {
            let mut story = Story::new("1000000");
            story.trade("GOV-JAN32", Buy, 500);
            if hedged {
                story.trade(SWAP, Sell, count);
            }
            story.rates(f64::from(change));
            story.earned()
        };
        rows.push(vec![format!("{change:+}"), signed(run(false)), signed(run(true))]);
    }
    chapter.show(
        "hedge",
        &table(&["#Rates change by", "#500 bonds", &format!("#With {count} swaps sold")], &rows),
    );

    // A company with a loan at a floating rate.
    let mut rows = Vec::new();
    for floating in 2..=6 {
        let loan = Money::from_cents(-1_000_000 * (floating + 1));
        let swap = Money::from_cents(-1_000_000 * (4 - floating));
        rows.push(vec![format!("{floating}%"), signed(loan), signed(swap), signed(loan + swap)]);
    }
    chapter.show(
        "loan",
        &table(&["#Floating rate", "#Interest on the loan", "#From the swap", "#Together"], &rows),
    );

    let path = [4.3, 4.3, 4.1, 3.8, 3.8, 3.5, 3.5, 3.6, 3.9, 4.2, 4.6, 4.8, 4.8];
    let floating: Vec<(usize, f64)> = path.iter().copied().enumerate().collect();
    let fixed: Vec<(usize, f64)> = (0..path.len()).map(|month| (month, 4.0)).collect();
    picture(
        "swap-legs",
        json!({
            "title": "A year that could happen: who pays whom?", "x": "Month", "y": "Percent a year",
            "series": [{ "name": "Fixed rate, which the buyer receives", "points": fixed }, { "name": "Floating rate, which the buyer pays", "points": floating }],
            "marks": [{ "x": 6, "y": 3.5, "text": "Here the seller pays the buyer", "move": [16, -5] }, { "x": 11, "y": 4.8, "text": "Here the buyer pays the seller", "move": [-10, 10], "align": "right" }],
        }),
    );
    chapter.close();
}
