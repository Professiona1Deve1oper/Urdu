//! Chapter 6: bonds.

use serde_json::json;
use urdu::{domain::*, market::View, pricing};

use super::{Chapter, picture, story::*};

const SHORT: &str = "GOV-JAN29";
const LONG: &str = "GOV-JAN57";

#[test]
fn chapter() {
    let mut chapter = Chapter::open("06-bonds");
    let story = Story::new("100000");
    let view = View::of(&story.engine);
    let bonds: Vec<Instrument> = story
        .engine
        .market()
        .map(|(bond, _)| bond.clone())
        .filter(|bond| matches!(bond.product, Product::Bond { .. }))
        .collect();

    // The price is the sum of its payments.
    let today = story.engine.date();
    let bond = story.instrument(SHORT);
    let mut rows = Vec::new();
    let mut sum = 0.0;
    let maturity = bond.maturity().unwrap();
    for day in bond.coupon_dates(today, maturity) {
        let years = today.years_until(day);
        let paid = 3.75 / 2.0 + if day == maturity { 100.0 } else { 0.0 };
        let (rate, factor) = (
            pricing::rate_at(&story.engine.rates().curve, years),
            pricing::discount(&story.engine.rates().curve, years, 0.0),
        );
        sum += paid * factor;
        rows.push(vec![
            day.to_string(),
            format!("{paid:.3}"),
            format!("{rate:.2}%"),
            format!("{factor:.4}"),
            format!("{:.3}", paid * factor),
        ]);
    }
    rows.push(vec![
        "**Together**".into(),
        String::new(),
        String::new(),
        String::new(),
        format!("**{sum:.3}**"),
    ]);
    assert!((sum - view.price(bond)).abs() < 0.02);
    chapter.show(
        "payments",
        &table(
            &["Day", "#It pays", "#Rate until then", "#1.00 then is worth now", "#Worth now"],
            &rows,
        ),
    );

    let mut rows = Vec::new();
    for bond in &bonds {
        let figures = view.theory(bond).bond.unwrap();
        rows.push(vec![
            format!("`{}`", bond.symbol),
            bond.name.clone(),
            format!("{:.2}", view.price(bond)),
            format!("{:.2}%", figures.yield_to_maturity),
            format!("{:.1}", figures.duration),
            format!("{:.2}", figures.dv01),
        ]);
    }
    chapter
        .show("all", &table(&["Symbol", "Name", "#Price", "#Yield", "#Duration", "#DV01"], &rows));

    let value = |symbol: &str, basis_points: f64| {
        let mut story = Story::new("100000");
        story.rates(basis_points);
        View::of(&story.engine).price(story.instrument(symbol))
    };
    let mut rows = Vec::new();
    for change in [-100, -50, -10, 0, 10, 50, 100] {
        let cell = |symbol| {
            let (now, then) = (value(symbol, 0.0), value(symbol, f64::from(change)));
            format!("{then:.2} ({:+.1}%)", (then / now - 1.0) * 100.0)
        };
        rows.push(vec![format!("{change:+}"), cell(SHORT), cell("GOV-JAN37"), cell(LONG)]);
    }
    chapter
        .show("rates", &table(&["#Rates change by", "#2 years", "#10 years", "#30 years"], &rows));
    let points = |symbol: &str| -> Vec<(f64, f64)> {
        (-6..=6)
            .map(|step| (f64::from(step) / 2.0, round(value(symbol, f64::from(step) * 50.0), 2)))
            .collect()
    };
    picture(
        "bond-rates",
        json!({
            "title": "When rates rise, bonds fall, and long ones fall most", "x": "Change of interest rates in percentage points", "y": "Price",
            "series": [{ "name": "2 years", "points": points(SHORT) }, { "name": "10 years", "points": points("GOV-JAN37") }, { "name": "30 years", "points": points(LONG) }],
        }),
    );

    // Buying one between two coupons.
    let steady = |story: &mut Story, day: &str| {
        story.go_to(day);
        let quote = Quote {
            symbol: SHORT.into(),
            bid: price("99.95"),
            ask: price("100.00"),
            bid_size: 5_000,
            ask_size: 5_000,
        };
        story.engine.update_quote(quote).unwrap();
    };
    let mut story = Story::new("100000");
    steady(&mut story, "2027-04-05");
    story.note("You start with cash");
    story.trade(SHORT, Buy, 20);
    let accrued = story.instrument(SHORT).accrued(story.engine.date());
    chapter.says(&format!("You paid {} more", amount(accrued.times(20))));
    story.note("5 April: buy 20 bonds at 100.00");
    steady(&mut story, "2027-07-02");
    story.note("2 July: the interest has built up");
    steady(&mut story, "2027-07-06");
    story.note("6 July: the coupon has been paid");
    chapter.show("coupon", &story.told());

    let mut rows = Vec::new();
    let story = Story::new("100000");
    let view = View::of(&story.engine);
    for (label, symbol) in [
        ("Government, 2032", "GOV-JAN32"),
        ("Atlas Freight, 2032", "ATLS-JAN32"),
        ("Verde Foods, 2034", "VRDE-JAN34"),
    ] {
        let bond = story.instrument(symbol);
        let yields = view.theory(bond).bond.unwrap().yield_to_maturity;
        rows.push(vec![label.into(), format!("{:.2}", view.price(bond)), format!("{yields:.2}%")]);
    }
    chapter.show("risk", &table(&["Bond", "#Price", "#Yield"], &rows));

    // Towards 100.
    let pull = |coupon: f64| -> Vec<(f64, f64)> {
        (0..=20)
            .map(|half| {
                let left = 20 - half;
                let mut value = 100.0 / 1.02_f64.powi(left);
                value += (1..=left).map(|n| coupon / 2.0 / 1.02_f64.powi(n)).sum::<f64>();
                (f64::from(half) / 2.0, round(value, 2))
            })
            .collect()
    };
    picture(
        "bond-pull",
        json!({
            "title": "Every bond ends at 100, if rates stay at 4%", "x": "Years", "y": "Price",
            "series": [{ "name": "Pays 6% a year", "points": pull(6.0) }, { "name": "Pays 4% a year", "points": pull(4.0) }, { "name": "Pays 2% a year", "points": pull(2.0) }],
        }),
    );
    let curve: Vec<(f64, f64)> =
        story.engine.rates().curve.iter().map(|point| (point.years, point.rate)).collect();
    picture(
        "bond-curve",
        json!({
            "title": "The yield curve of the app on its first day", "x": "Years until the money is paid back", "y": "Percent a year",
            "series": [{ "name": "Rate", "points": curve }],
        }),
    );
    chapter.close();
}
