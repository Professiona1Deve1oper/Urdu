//! Chapter 8: currencies.

use serde_json::json;

use super::{Chapter, picture, story::*};

const EURO: &str = "EURUSD";

#[test]
fn chapter() {
    let mut chapter = Chapter::open("08-currencies");
    let mut story = Story::new("10000");
    story.quote(EURO, "1.0849", "1.0850");
    story.note("You start with cash");
    story.trade(EURO, Buy, 50);
    story.note("Buy 50,000 euros at 1.0850");
    assert_eq!(amount(story.summary().margin), "2,712.25");
    story.quote(EURO, "1.0950", "1.0951");
    story.note("The euro rises to 1.0950");
    story.end_day();
    story.note("The day ends, and the profit is paid");
    story.quote(EURO, "1.0900", "1.0901");
    story.note("The euro falls to 1.0900");
    story.trade(EURO, Sell, 50);
    story.note("Sell 50,000 euros at 1.0900");
    chapter.show("long", &story.told());

    let mut story = Story::new("10000");
    story.quote(EURO, "1.0850", "1.0851");
    story.note("You start with cash");
    story.trade(EURO, Sell, 50);
    story.note("Sell 50,000 euros at 1.0850");
    story.quote(EURO, "1.0649", "1.0650");
    story.note("The euro falls to 1.0650");
    chapter.show("short", &story.told());

    let mut rows = Vec::new();
    let (mut open, mut fixed) = (Vec::new(), Vec::new());
    for cents in [95, 100, 105, 1085, 110, 115, 120] {
        let rate = if cents == 1085 { 1.085 } else { f64::from(cents) / 100.0 };
        let mut story = Story::new("100000");
        story.quote(EURO, "1.0850", "1.0851");
        story.trade(EURO, Sell, 200);
        story.quote(EURO, &format!("{:.5}", rate - 0.0001), &format!("{rate:.5}"));
        let hedge = story.earned();
        let invoice = 200_000.0 * rate;
        let together = invoice + hedge.cents() as f64 / 100.0;
        open.push((rate, round(invoice, 2)));
        fixed.push((rate, round(together, 2)));
        rows.push(vec![
            format!("{rate:.4}"),
            amount(format!("{invoice:.2}")),
            signed(hedge),
            amount(format!("{together:.2}")),
        ]);
    }
    chapter.show(
        "invoice",
        &table(
            &["#Euro in 3 months", "#The invoice brings", "#The hedge earns", "#Together"],
            &rows,
        ),
    );
    picture(
        "currency-invoice",
        json!({
            "title": "An invoice of 200,000 euros, paid in three months", "x": "Dollars for one euro then", "y": "Dollars you get",
            "series": [{ "name": "Without protection", "points": open }, { "name": "With 200,000 euros sold today", "points": fixed }],
        }),
    );

    let mut rows = Vec::new();
    for percent in [-4, -2, -1, 1, 2, 4] {
        let mut story = Story::new("10000");
        story.quote(EURO, "1.0849", "1.0850");
        story.trade(EURO, Buy, 170);
        let bid = 1.085 * (1.0 + f64::from(percent) / 100.0);
        story.quote(EURO, &format!("{bid:.5}"), &format!("{:.5}", bid + 0.0001));
        let earned = story.earned();
        story.engine.enforce_margin();
        let is_closed = story.summary().account.position_qty(EURO) == 0;
        rows.push(vec![
            format!("{percent:+}%"),
            signed(earned),
            format!("{:+.0}%", earned.cents() as f64 / 10_000.0),
            if is_closed { "Closed" } else { "Open" }.into(),
        ]);
    }
    chapter.show(
        "leverage",
        &table(&["#Euro moves", "#Profit", "#Of your 10,000", "Afterwards"], &rows),
    );
    chapter.close();
}
