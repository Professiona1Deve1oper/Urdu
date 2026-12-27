//! Chapter 1: how the app works.

use serde_json::{Value, json};
use urdu::domain::*;

use super::{Chapter, story::*};

fn json_lines(events: &[Recorded]) -> String {
    let shorten = |event: &Recorded| {
        let mut value = serde_json::to_value(event).unwrap();
        // Fields that are not used are left out here.
        if let Some(request) = value["event"]["request"].as_object_mut() {
            request.retain(|_, value| *value != Value::Null && *value != json!(false));
        }
        value.to_string()
    };
    let lines: Vec<String> = events.iter().map(shorten).collect();
    format!("```json\n{}\n```", lines.join("\n"))
}

#[test]
fn chapter() {
    let mut chapter = Chapter::open("01-the-app");
    let mut story = Story::new("100000");
    story.quote("NOVA", "99.90", "100.00");
    let mut journal = story.engine.take_unsaved();
    story.engine.set_time(1_798_966_800_000);
    story.trade("NOVA", Buy, 10);
    let events = story.engine.take_unsaved();
    chapter.show("events", &json_lines(&events));
    journal.extend(events.clone());

    let refused = story.place("NOVA", Buy, 5_000, Pricing::Market);
    chapter.show("refused", &json_lines(&story.engine.take_unsaved()));
    assert_eq!(refused.status, Status::Rejected);

    // The same account, built again one event at a time.
    let mut engine = Engine::default();
    let mut rows = Vec::new();
    for recorded in &journal {
        engine.replay_next(recorded);
        let Ok(account) = engine.account(1) else { continue };
        let kind = serde_json::to_value(&recorded.event).unwrap()["type"].clone();
        let order =
            engine.order(1).map_or("none yet".into(), |order| format!("{:?}", order.status));
        rows.push(vec![
            recorded.seq.to_string(),
            format!("`{}`", kind.as_str().unwrap()),
            amount(account.cash),
            account.position_qty("NOVA").to_string(),
            order,
        ]);
    }
    assert_eq!(engine.account(1), story.engine.account(1));
    chapter.show("replay", &table(&["#Event", "Kind", "#Cash", "#NOVA held", "Order 1"], &rows));
    chapter.close();
}
