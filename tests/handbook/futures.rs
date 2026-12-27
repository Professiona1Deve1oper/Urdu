//! Chapter 5: futures.

use serde_json::json;
use urdu::{domain::*, market::View, pricing};

use super::{Chapter, picture, story::*};

const OIL: &str = "OIL-JAN27";

#[test]
fn chapter() {
    let mut chapter = Chapter::open("05-futures");
    let story = Story::new("100000");

    // Why the price is what it is.
    let view = View::of(&story.engine);
    let index = view.index();
    let mut rows =
        vec![vec!["Now".into(), "0".into(), "–".into(), "–".into(), format!("{index:.2}")]];
    for symbol in ["INDEX-MAR27", "INDEX-JUN27"] {
        let future = story.instrument(symbol);
        let years = story.engine.date().years_until(future.expiry().unwrap());
        let rate = pricing::rate_at(&story.engine.rates().curve, years);
        rows.push(vec![
            format!("`{symbol}`"),
            story.engine.date().days_until(future.expiry().unwrap()).to_string(),
            format!("+{:.2}", index * ((rate / 100.0 * years).exp() - 1.0)),
            format!("{:.2}", -index * (1.0 - (-0.015 * years).exp())),
            format!("{:.2}", view.price(future)),
        ]);
    }
    chapter.show(
        "carry",
        &table(
            &["Delivery", "#Days", "#Interest saved", "#Dividends missed", "#Fair price"],
            &rows,
        ),
    );

    let mut story = Story::new("100000");
    story.quote(OIL, "71.99", "72.00");
    story.note("You start with cash");
    story.trade(OIL, Buy, 1);
    story.note("Buy 1 contract at 72.00");
    assert_eq!(amount(story.summary().margin), "7,199.00");
    for (day, bid, ask) in [
        ("Monday", "73.00", "73.01"),
        ("Tuesday", "71.50", "71.51"),
        ("Wednesday", "74.20", "74.21"),
    ] {
        story.quote(OIL, bid, ask);
        story.end_day();
        story.note(&format!("{day} closes at {bid}"));
    }
    chapter.show("daily", &story.told());

    let mut rows = Vec::new();
    let mut points = Vec::new();
    for percent in [-14_i64, -10, -5, -1, 1, 5, 10, 14] {
        let mut story = Story::new("10000");
        story.quote(OIL, "71.99", "72.00");
        story.trade(OIL, Buy, 1);
        let cents = 7_200 + 72 * percent;
        story.quote(
            OIL,
            &Price::from_cents(cents).to_string(),
            &Price::from_cents(cents + 1).to_string(),
        );
        let profit = story.earned();
        points.push((format!("{percent:+}%"), profit.cents() / 100));
        rows.push(vec![
            format!("{percent:+}%"),
            Price::from_cents(cents).to_string(),
            signed(profit),
            format!("{:+.0}%", profit.cents() as f64 / 10_000.0),
        ]);
    }
    chapter
        .show("leverage", &table(&["#Oil moves", "#Price", "#Profit", "#Of your 10,000"], &rows));
    picture(
        "future-leverage",
        json!({ "title": "One oil contract in an account with 10,000", "x": "How much the oil price moves", "y": "Profit", "bars": points }),
    );

    let mut story = Story::new("10000");
    story.quote(OIL, "71.99", "72.00");
    story.trade(OIL, Buy, 1);
    let mut rows = Vec::new();
    for bid in ["72.00", "70.00", "68.00", "67.50", "67.00"] {
        let ask = (price(bid).micros() + 10_000).to_string();
        story.quote(OIL, bid, &Price::from_micros(ask.parse().unwrap()).to_string());
        story.engine.enforce_margin();
        let summary = story.summary();
        rows.push(vec![
            bid.into(),
            amount(summary.equity),
            amount(summary.margin),
            amount(summary.equity - summary.margin),
            if summary.account.position_qty(OIL) == 0 {
                "Margin call: it is sold"
            } else {
                "Still open"
            }
            .into(),
        ]);
    }
    chapter.show("call", &table(&["#Oil", "#Account", "#Margin", "#Free", "The app"], &rows));

    // Protecting shares.
    let mut rows = Vec::new();
    let stocks = ["ATLS", "HELX", "NOVA", "ORBT", "QNTM", "VRDE"];
    for percent in [-20_i64, -10, 0, 10, 20] {
        let run = |hedged: bool| {
            let mut story = Story::new("1000000");
            for symbol in stocks {
                let mid = story.engine.quote(symbol).unwrap().mid();
                let cents = mid.micros() / 10_000;
                story.quote(
                    symbol,
                    &Price::from_cents(cents).to_string(),
                    &Price::from_cents(cents + 1).to_string(),
                );
            }
            for symbol in stocks {
                story.trade(symbol, Buy, 250);
            }
            if hedged {
                story.trade("INDEX-MAR27", Sell, 5);
            }
            for symbol in stocks {
                let cents = story.bid(symbol).micros() / 10_000 * (100 + percent) / 100;
                story.quote(
                    symbol,
                    &Price::from_cents(cents).to_string(),
                    &Price::from_cents(cents + 1).to_string(),
                );
            }
            if percent == 0 && !hedged {
                let worth = story.summary().equity - story.summary().account.cash;
                assert_eq!(amount(worth), "194,400.00");
            }
            story.earned()
        };
        rows.push(vec![format!("{percent:+}%"), signed(run(false)), signed(run(true))]);
    }
    chapter.show(
        "protect",
        &table(&["#All shares move", "#Shares alone", "#With 5 futures sold"], &rows),
    );

    // The curve of oil.
    let story = Story::new("100000");
    let mut rows = Vec::new();
    let view = View::of(&story.engine);
    for (instrument, _) in story.engine.market().filter(|(instrument, _)| matches!(&instrument.product, Product::Future { underlying, .. } if underlying == "OIL")) {
        rows.push(vec![format!("`{}`", instrument.symbol), story.engine.date().days_until(instrument.expiry().unwrap()).to_string(), format!("{:.2}", view.price(instrument))]);
    }
    chapter.show("oil", &table(&["Contract", "#Days left", "#Price"], &rows));

    let mut rows = Vec::new();
    for basis_points in [-50, -25, 0, 25, 50] {
        let mut story = Story::new("100000");
        story.trade("NOTE-MAR27", Buy, 1);
        story.rates(f64::from(basis_points));
        rows.push(vec![
            format!("{basis_points:+}"),
            story.bid("NOTE-MAR27").to_string(),
            signed(story.earned()),
        ]);
    }
    chapter.show(
        "note",
        &table(&["#Rates change by", "#Price of the future", "#Profit on 1 contract"], &rows),
    );

    let fair = |pays: f64| -> Vec<(i32, f64)> {
        (0..181)
            .step_by(10)
            .map(|left| (-left, round(100.0 * ((0.043 - pays) * f64::from(left) / 365.0).exp(), 3)))
            .rev()
            .collect()
    };
    picture(
        "future-converge",
        json!({
            "title": "A future gets closer to the price of today as its last day comes near",
            "x": "Days left", "y": "Price, if the thing itself stays at 100",
            "ticks": [[-180, "180"], [-150, "150"], [-120, "120"], [-90, "90"], [-60, "60"], [-30, "30"], [0, "0"]],
            "series": [{ "name": "Oil: costs 2% a year to store", "points": fair(-0.02) }, { "name": "Index: pays 1.5% a year", "points": fair(0.015) }, { "name": "Something that pays 6% a year", "points": fair(0.06) }],
        }),
    );
    chapter.close();
}
