//! Chapter 10: everything in one account.

use urdu::{domain::*, explain, scenario::Portfolio};

use super::{Chapter, story::*};

const HOLDINGS: [(&str, Side, u64); 8] = [
    ("NOVA", Buy, 500),
    ("QNTM-19FEB27-130P", Buy, 5),
    ("INDEX-MAR27", Sell, 2),
    ("OIL-FEB27", Buy, 1),
    ("GOV-JAN37", Buy, 200),
    ("ATLS-JAN32", Buy, 100),
    ("SWAP-JAN32", Sell, 3),
    ("EURUSD", Buy, 50),
];

fn whole(profit: f64) -> String {
    let text = signed(Money::from_cents((profit.round() as i64) * 100));
    text.trim_end_matches(".00").to_owned()
}

#[test]
fn chapter() {
    let mut chapter = Chapter::open("10-together");

    // Every holding on every bad day.
    let stresses = |holdings: &[(&str, Side, u64)]| -> Vec<f64> {
        let mut story = Story::new("1000000");
        for &(symbol, side, qty) in holdings {
            story.trade(symbol, side, qty);
        }
        let report = Portfolio::of(&story.engine, 1).unwrap().report();
        report.stresses.iter().map(|outcome| outcome.profit).collect()
    };
    let row = |name: String, profits: Vec<f64>, bold: bool| -> Vec<String> {
        let mark = if bold { "**" } else { "" };
        let profits = profits.into_iter().map(|profit| format!("{mark}{}{mark}", whole(profit)));
        [name].into_iter().chain(profits).collect()
    };
    let mut rows: Vec<Vec<String>> = HOLDINGS
        .iter()
        .map(|holding| {
            let (symbol, side, qty) = holding;
            let sold = if *side == Sell { "sold " } else { "" };
            row(format!("{sold}{qty} `{symbol}`"), stresses(&[*holding]), false)
        })
        .collect();
    rows.push(row("**Together**".into(), stresses(&HOLDINGS), true));
    let titles = ["You have", "#Crash", "#Rate shock", "#Oil spike", "#Rally"];
    chapter.show("stress", &table(&titles, &rows));

    // One day, taken apart.
    let mut story = Story::new("1000000");
    for (symbol, side, qty) in HOLDINGS {
        story.trade(symbol, side, qty);
    }
    let tomorrow = Portfolio::of(&story.engine, 1).unwrap().report().tomorrow;
    let loss = whole(tomorrow.one_in_20);
    let loss = loss.trim_start_matches('+');
    chapter.says(&format!("19 of 20 days should lose less than {loss}"));
    story.end_day();
    story.quote("NOVA", "191.10", "191.18");
    story.quote("QNTM", "126.00", "126.05");
    story.quote("OIL-FEB27", "71.90", "71.91");
    story.quote("EURUSD", "1.0880", "1.0881");
    story.rates(5.0);
    story.trade("NOVA", Sell, 100);
    let day = explain::of(&story.engine, 1, None).unwrap();
    let mut rows: Vec<Vec<String>> = day
        .parts
        .iter()
        .map(|part| {
            let name = match part.cause {
                explain::Cause::Stock => "moved",
                explain::Cause::Currency => "moved",
                explain::Cause::Oil => "Oil moved",
                explain::Cause::Rates => "Interest rates moved",
                explain::Cause::Time => "Time passed",
                explain::Cause::Trades => "What the trades cost against the middle price",
                explain::Cause::Interest => "Interest",
                explain::Cause::Fees => "Fees",
                other => panic!("no name for {other:?}"),
            };
            let name = match &part.symbol {
                Some(symbol) => format!("`{symbol}` {name}"),
                None => name.into(),
            };
            vec![name, signed(part.amount)]
        })
        .collect();
    assert_eq!(day.parts.iter().map(|part| part.amount).sum::<Money>(), day.total);
    rows.push(vec!["**The whole day**".into(), format!("**{}**", signed(day.total))]);
    chapter.show("profit", &table(&["Why", "#Profit"], &rows));
    chapter.close();
}
