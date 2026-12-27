//! Chapter 3: stocks.

use serde_json::json;
use urdu::domain::*;

use super::{Chapter, picture, story::*};

fn nova(bid: &str, ask: &str) -> Story {
    let mut story = Story::new("100000");
    story.quote("NOVA", bid, ask);
    story.note("You start with cash");
    story
}

#[test]
fn chapter() {
    let mut chapter = Chapter::open("03-stocks");

    let mut story = nova("99.90", "100.00");
    story.trade("NOVA", Buy, 100);
    story.note("Buy 100 NOVA at 100.00");
    story.quote("NOVA", "109.90", "110.00");
    story.note("NOVA rises to 109.90 / 110.00");
    story.trade("NOVA", Sell, 100);
    story.note("Sell 100 NOVA at 109.90");
    chapter.show("long", &story.told());

    let mut story = nova("99.90", "100.00");
    let mut rows = Vec::new();
    let mut row = |story: &Story, what: &str| {
        let position = story.summary().positions[0].clone();
        rows.push(vec![
            what.to_owned(),
            position.qty.to_string(),
            amount(position.cost),
            match position.qty {
                0 => "–".into(),
                qty => format!("{:.2}", position.cost.cents() as f64 / 100.0 / qty as f64),
            },
            signed(position.realized),
        ]);
    };
    story.trade("NOVA", Buy, 10);
    row(&story, "Buy 10 at 100.00");
    story.quote("NOVA", "119.90", "120.00");
    story.trade("NOVA", Buy, 30);
    row(&story, "Buy 30 at 120.00");
    story.quote("NOVA", "125.00", "125.10");
    story.trade("NOVA", Sell, 20);
    row(&story, "Sell 20 at 125.00");
    story.quote("NOVA", "105.00", "105.10");
    story.trade("NOVA", Sell, 20);
    row(&story, "Sell 20 at 105.00");
    let titles = ["What happens", "#Shares", "#Cost", "#Average", "#Realized profit"];
    chapter.show("average", &table(&titles, &rows));

    let mut story = nova("100.00", "100.10");
    story.trade("NOVA", Sell, 100);
    story.note("Sell 100 NOVA short at 100.00");
    let summary = story.summary();
    chapter.says(&format!("sets {} aside", amount(summary.margin)));
    story.quote("NOVA", "79.90", "80.00");
    story.note("NOVA falls to 79.90 / 80.00");
    story.trade("NOVA", Buy, 100);
    story.note("Buy 100 NOVA back at 80.00");
    chapter.show("short", &story.told());

    let mut story = nova("100.00", "100.10");
    story.trade("NOVA", Sell, 100);
    story.note("Sell 100 NOVA short at 100.00");
    for (bid, ask) in [("149.90", "150.00"), ("199.90", "200.00"), ("299.90", "300.00")] {
        story.quote("NOVA", bid, ask);
        story.note(&format!("NOVA rises to {ask}"));
    }
    chapter.show("short-loses", &story.told());

    let mut story = nova("99.95", "100.05");
    story.trade("NOVA", Buy, 100);
    story.note("Buy 100 NOVA at 100.05");
    story.engine.pay_dividend("NOVA", money("1.40")).unwrap();
    story.quote("NOVA", "98.55", "98.65");
    story.note("A dividend of 1.40, and the price drops by 1.40");
    chapter.show("dividend", &story.told());

    let mut story = nova("99.95", "100.05");
    story.trade("NOVA", Buy, 100);
    story.note("Buy 100 NOVA at 100.05");
    story.engine.split("NOVA", 4).unwrap();
    story.follow();
    let held = story.summary().account.position_qty("NOVA");
    story.note(&format!("A split: every share becomes 4, so you have {held}"));
    chapter.show("split", &story.told());

    let mut story = nova("99.90", "100.00");
    let waiting = story.place("NOVA", Buy, 100, Pricing::Limit(price("98.00")));
    story.note("Order 100 NOVA with a limit of 98.00. It waits");
    chapter.says(&format!("{} is set aside", amount(story.summary().reserved)));
    story.quote("NOVA", "98.40", "98.50");
    story.note("NOVA falls to 98.40 / 98.50. Still waiting");
    story.quote("NOVA", "97.80", "97.90");
    let filled = story.engine.order(waiting.id).unwrap().clone();
    assert_eq!(filled.status, Status::Filled);
    story.note("NOVA falls to 97.80 / 97.90. It fills");
    chapter.show("limit", &story.told());

    let mut story = nova("99.90", "100.00");
    story.trade("NOVA", Buy, 100);
    story.note("Buy 100 NOVA at 100.00");
    let stop = Pricing::Stop { stop: price("95.00"), limit: None };
    let stop = story.place("NOVA", Sell, 100, stop).id;
    story.note("Place a stop order to sell at 95.00");
    story.quote("NOVA", "91.00", "91.10");
    let order = story.engine.order(stop).unwrap().clone();
    assert_eq!((order.status, order.filled_value), (Status::Filled, money("9100")));
    story.note("Bad news overnight: NOVA opens at 91.00 / 91.10");
    chapter.show("gap", &story.told());

    let mut story = nova("99.90", "100.00");
    story.go_to("2027-01-08");
    let before = story.summary().account.cash;
    story.end_day();
    let weekend = story.summary().account.cash - before;
    chapter.says(&format!("pays {} for the weekend", amount(weekend)));

    // How prices wander: volatility is what a year of them is spread over.
    let mut random = fastrand::Rng::with_seed(12);
    let mut series = Vec::new();
    for name in ["one", "two", "three", "four", "five"] {
        let (mut spot, mut points) = (100.0_f64, vec![(0, 100.0)]);
        for day in 1..=252 {
            let normal = (0..12).map(|_| random.f64()).sum::<f64>() - 6.0;
            spot *= (0.32 / 252.0_f64.sqrt() * normal - 0.32 * 0.32 / 504.0).exp();
            points.push((day, (spot * 100.0).round() / 100.0));
        }
        series.push(json!({ "name": format!("Year {name}"), "points": points }));
    }
    picture(
        "stock-years",
        json!({
            "title": "Five years that could happen to a share with 32% volatility",
            "x": "Trading day", "y": "Price", "series": series, "alike": true,
        }),
    );
    let profit = |sign: i64| -> Vec<(i64, i64)> {
        (50..=150).step_by(10).map(|spot| (spot, (spot - 100) * 100 * sign)).collect()
    };
    picture(
        "stock-profit",
        json!({
            "title": "Profit on 100 shares at 100.00", "x": "Price of the share later", "y": "Profit",
            "series": [{ "name": "Bought", "points": profit(1) }, { "name": "Sold short", "points": profit(-1) }], "legend": "upper center",
        }),
    );
    chapter.close();
}
