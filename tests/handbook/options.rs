//! Chapter 4: options.

use serde_json::json;
use urdu::{
    domain::*,
    market::View,
    pricing::{Contract, black_scholes},
    strategy,
};

use super::{Chapter, picture, story::*};

const CALL: &str = "QNTM-19FEB27-130C";
const PUT: &str = "QNTM-19FEB27-130P";

/// QNTM at 130.00, on a day without reports ahead.
fn quantum(day: &str) -> Story {
    let mut story = Story::new("100000");
    story.go_to(day);
    story.quote("QNTM", "129.95", "130.05");
    story
}

fn at(story: &mut Story, spot: i64) {
    let cents = |cents: i64| Price::from_cents(spot * 100 + cents).to_string();
    story.quote("QNTM", &cents(-5), &cents(5));
}

/// What some trades have earned once the options have expired, for each price of the stock.
fn at_expiry(legs: &[(&str, i64)], spots: &[i64]) -> Vec<Money> {
    let outcome = |spot: &i64| {
        let mut story = quantum("2027-01-13");
        story.together(legs);
        story.go_to("2027-02-19");
        at(&mut story, *spot);
        story.end_day();
        story.earned()
    };
    spots.iter().map(outcome).collect()
}

fn outcomes(spots: &[i64], columns: &[(&str, &[(&str, i64)])]) -> String {
    let results: Vec<Vec<Money>> = columns.iter().map(|(_, legs)| at_expiry(legs, spots)).collect();
    let mut rows = Vec::new();
    for (index, spot) in spots.iter().enumerate() {
        let profits = results.iter().map(|column| signed(column[index]));
        rows.push([format!("{spot}.00")].into_iter().chain(profits).collect());
    }
    let titles: Vec<String> = columns.iter().map(|(title, _)| format!("#{title}")).collect();
    let titles: Vec<&str> =
        ["#QNTM at expiry"].into_iter().chain(titles.iter().map(String::as_str)).collect();
    table(&titles, &rows)
}

#[test]
fn chapter() {
    let mut chapter = Chapter::open("04-options");
    let story = quantum("2027-01-13");
    let (call, put) = (story.ask(CALL), story.ask(PUT));
    let paid = (call.as_f64(), put.as_f64());
    chapter.says(&format!("The call costs {call} and the put {put}."));
    let spots = [100, 110, 120, 130, 140, 150, 160];
    chapter.show(
        "bought",
        &outcomes(&spots, &[("Bought call", &[(CALL, 1)]), ("Bought put", &[(PUT, 1)])]),
    );

    // The same money in shares and in calls.
    let count = 100 * 130 * 100 / call.micros().div_euclid(10_000) / 100;
    chapter.says(&format!("you could have {count} calls"));
    chapter.show(
        "lever",
        &outcomes(
            &[104, 117, 130, 143, 156],
            &[("100 shares", &[("QNTM", 100)]), (&format!("{count} calls"), &[(CALL, count)])],
        ),
    );

    chapter.show(
        "sold",
        &outcomes(&spots, &[("Sold call", &[(CALL, -1)]), ("Sold put", &[(PUT, -1)])]),
    );
    let mut story = quantum("2027-01-13");
    story.trade(CALL, Sell, 1);
    chapter.says(&format!("sets {} aside for the sold call", amount(story.summary().margin)));

    let low = "QNTM-19FEB27-120P";
    let high = "QNTM-19FEB27-140C";
    let story = quantum("2027-01-13");
    chapter.says(&format!("strike of 120 costs {}", story.ask(low)));
    chapter.says(&format!("strike of 140 and get {} for each share", story.bid(high)));
    chapter.show(
        "insured",
        &outcomes(
            &spots,
            &[
                ("100 shares", &[("QNTM", 100)]),
                ("Shares and a 120 put", &[("QNTM", 100), (low, 1)]),
            ],
        ),
    );
    chapter.show(
        "covered",
        &outcomes(
            &spots,
            &[
                ("100 shares", &[("QNTM", 100)]),
                ("Shares and a sold 140 call", &[("QNTM", 100), (high, -1)]),
            ],
        ),
    );
    let spread: &[(&str, i64)] = &[(CALL, 1), (high, -1)];
    chapter.show(
        "spread",
        &outcomes(&spots, &[("130 call alone", &[(CALL, 1)]), ("130/140 spread", spread)]),
    );
    let story = quantum("2027-01-13");
    let legs: Vec<_> = spread.iter().map(|(symbol, qty)| (symbol.to_string(), *qty)).collect();
    let payoff = strategy::preview(&story.engine, &legs).unwrap();
    let (most, least) = (payoff.best.unwrap(), payoff.worst.unwrap());
    let even = payoff.break_evens[0];
    chapter.says(&format!(
        "You risk {:.2} to earn at most {most:.2}, and break even at {even:.2}",
        -least
    ));

    // The night of a report.
    let mut rows = Vec::new();
    for percent in [-15_i64, -9, -5, 0, 5, 9, 15] {
        let mut story = quantum("2027-01-11");
        let near = ["QNTM-15JAN27-130C", "QNTM-15JAN27-130P"];
        story.together(&[(near[0], 1), (near[1], 1)]);
        let cost = story.ask(near[0]).micros() + story.ask(near[1]).micros();
        if percent == 0 {
            chapter.says(&format!("Together they cost {}", Price::from_micros(cost)));
        }
        story.end_day();
        let spot = 13_000 + 130 * percent;
        let around = [-5, 5].map(|cents| Price::from_cents(spot + cents).to_string());
        story.quote("QNTM", &around[0], &around[1]);
        let worth = near.map(|symbol| story.bid(symbol).to_string());
        rows.push(vec![
            format!("{percent:+}%"),
            worth[0].clone(),
            worth[1].clone(),
            signed(story.earned()),
        ]);
    }
    chapter.show("report", &table(&["#QNTM moves", "#Call", "#Put", "#Profit on both"], &rows));

    // Sensitivities.
    let story = quantum("2027-01-13");
    let view = View::of(&story.engine);
    let mut rows = Vec::new();
    for strike in [115, 120, 125, 130, 135, 140, 145] {
        let theory = view.theory(story.instrument(&format!("QNTM-19FEB27-{strike}C")));
        let greeks = theory.greeks.unwrap();
        rows.push(vec![
            strike.to_string(),
            format!("{:.2}", greeks.price),
            format!("{:.2}", greeks.delta),
            format!("{:.4}", greeks.gamma),
            format!("{:.3}", greeks.theta),
            format!("{:.3}", greeks.vega),
        ]);
    }
    chapter.show(
        "greeks",
        &table(&["#Strike", "#Price", "#Delta", "#Gamma", "#Theta", "#Vega"], &rows),
    );

    let mut rows = Vec::new();
    for percent in [20, 30, 44, 60, 80] {
        let value = |kind| {
            black_scholes(kind, 130.0, 130.0, 37.0 / 365.25, 0.043, f64::from(percent) / 100.0)
                .price
        };
        rows.push(vec![
            format!("{percent}%"),
            format!("{:.2}", value(OptionKind::Call)),
            format!("{:.2}", value(OptionKind::Put)),
        ]);
    }
    chapter.show("volatility", &table(&["#Volatility", "#Call", "#Put"], &rows));

    // A delta hedge.
    let mut rows = Vec::new();
    let delta = view.theory(story.instrument(CALL)).greeks.unwrap().delta;
    let hedge = (delta * 1_000.0).round() as u64;
    chapter.says(&format!("Their delta is {delta:.2}"));
    chapter.says(&format!("What if you buy {hedge} shares"));
    for move_by in [-10, -5, -2, 0, 2, 5, 10] {
        let run = |hedged: bool| {
            let mut story = quantum("2027-01-13");
            story.trade(CALL, Sell, 10);
            if hedged {
                story.trade("QNTM", Buy, hedge);
            }
            let start = story.earned();
            at(&mut story, 130 + move_by);
            story.earned() - start
        };
        rows.push(vec![format!("{move_by:+}"), signed(run(false)), signed(run(true))]);
    }
    chapter.show(
        "hedge",
        &table(&["#QNTM moves by", "#10 sold calls", &format!("#With {hedge} shares")], &rows),
    );

    // Parity.
    let years = 37.0 / 365.25;
    let [call, put] = [OptionKind::Call, OptionKind::Put]
        .map(|kind| black_scholes(kind, 130.0, 130.0, years, 0.043, 0.44).price);
    let strike = 130.0 * (-0.043 * years).exp();
    chapter.says(&format!("{call:.3} − {put:.3} = 130.00 − {strike:.3} = {:.3}", 130.0 - strike));
    let extra = view.theory(story.instrument(PUT)).price - put;
    chapter.says(&format!("about {:.0} cents more than {put:.3}", extra * 100.0));

    // Pictures.
    let expiry = |sign: f64, strike: f64, cost: f64| -> Vec<(i64, f64)> {
        (90..=170)
            .step_by(5)
            .map(|spot| (spot, ((sign * (spot as f64 - strike)).max(0.0) - cost) * 100.0))
            .map(|(x, y)| (x, (y * 100.0).round() / 100.0))
            .collect()
    };
    let today = |kind, cost: f64| -> Vec<(i64, f64)> {
        let value = |spot: i64| {
            let (spot, dividends) = (spot as f64, &[][..]);
            let (strike, rate, volatility) = (130.0, 0.043, 0.44);
            Contract { kind, spot, strike, years, rate, volatility, dividends }.price(0.0)
        };
        let profit = |spot| (spot, ((value(spot) - cost) * 100.0).round());
        (90..=170).step_by(5).map(profit).collect()
    };
    picture(
        "option-call",
        json!({
            "title": "A bought call: 1 contract with strike 130", "x": "Price of QNTM", "y": "Profit",
            "series": [{ "name": "On the last day", "points": expiry(1.0, 130.0, paid.0) }, { "name": "On the first day", "points": today(OptionKind::Call, paid.0), "dashed": true }],
        }),
    );
    picture(
        "option-put",
        json!({
            "title": "A bought put: 1 contract with strike 130", "x": "Price of QNTM", "y": "Profit",
            "series": [{ "name": "On the last day", "points": expiry(-1.0, 130.0, paid.1) }, { "name": "On the first day", "points": today(OptionKind::Put, paid.1), "dashed": true }],
        }),
    );
    let decay = |strike: f64| -> Vec<(i32, f64)> {
        (0..=90)
            .map(|left| {
                (
                    -left,
                    (black_scholes(
                        OptionKind::Call,
                        130.0,
                        strike,
                        f64::from(left) / 365.25,
                        0.043,
                        0.44,
                    )
                    .price
                        * 100.0)
                        .round()
                        / 100.0,
                )
            })
            .rev()
            .collect()
    };
    picture(
        "option-decay",
        json!({
            "title": "What a call is worth as time runs out, if QNTM stays at 130", "x": "Days left", "y": "Price of the option",
            "ticks": [[-90, "90"], [-75, "75"], [-60, "60"], [-45, "45"], [-30, "30"], [-15, "15"], [0, "0"]],
            "series": [{ "name": "Strike 120", "points": decay(120.0) }, { "name": "Strike 130", "points": decay(130.0) }, { "name": "Strike 140", "points": decay(140.0) }],
        }),
    );
    let delta = |left: f64| -> Vec<(i32, f64)> {
        (90..=170)
            .step_by(2)
            .map(|spot| {
                (
                    spot,
                    (black_scholes(
                        OptionKind::Call,
                        f64::from(spot),
                        130.0,
                        left / 365.25,
                        0.043,
                        0.44,
                    )
                    .delta
                        * 1000.0)
                        .round()
                        / 1000.0,
                )
            })
            .collect()
    };
    picture(
        "option-delta",
        json!({
            "title": "Delta of a call with strike 130", "x": "Price of QNTM", "y": "Delta",
            "series": [{ "name": "90 days left", "points": delta(90.0) }, { "name": "30 days left", "points": delta(30.0) }, { "name": "3 days left", "points": delta(3.0) }],
        }),
    );

    // Early use before a dividend.
    let mut story = Story::new("100000");
    story.go_to("2027-02-09");
    story.quote("NOVA", "187.35", "187.45");
    let view = View::of(&story.engine);
    let mut rows = Vec::new();
    let nova: Vec<Instrument> = story.engine.market().map(|(option, _)| option.clone()).filter(|option| matches!(&option.product, Product::Option { underlying, kind: OptionKind::Call, expiry, .. } if underlying == "NOVA" && *expiry == date("2027-02-19"))).collect();
    for option in nova {
        let used = story.engine.worth_now(&option.symbol).unwrap();
        rows.push(vec![
            option.strike().unwrap().to_string(),
            used.to_string(),
            story.bid(&option.symbol).to_string(),
            if view.is_better_used(&option) { "Use it" } else { "Keep it" }.into(),
        ]);
    }
    chapter.show(
        "early",
        &table(&["#Strike", "#Using it pays", "#Selling it pays", "Tonight"], &rows),
    );
    chapter.close();
}
