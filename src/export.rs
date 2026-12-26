//! Files for spreadsheet programs, with one row per line and commas between the columns.

use std::fmt::Write;

use crate::domain::{AccountId, Date, Engine, Error, Event, Side};

/// Every fill of an account, oldest first.
pub fn trades(engine: &Engine, account: AccountId) -> Result<String, Error> {
    engine.account(account)?;
    let mut fills: Vec<_> = engine
        .orders(account)
        .flat_map(|order| {
            // An option changes its symbol when its stock is split.
            let mut symbol = "";
            engine.order_history(order.id).iter().map(move |recorded| {
                match &recorded.event {
                    Event::OrderAccepted { request, .. } => symbol = &request.symbol,
                    Event::OrderSplit { symbol: new, .. } => symbol = new,
                    _ => {}
                }
                (order, symbol, recorded)
            })
        })
        .collect();
    fills.sort_by_key(|(_, _, recorded)| recorded.seq);

    let mut file = String::from(
        "Trading day,Time (UTC),Order,Symbol,Name,Side,Quantity,Price,Value,Bond interest,Fee\n",
    );
    for (order, symbol, recorded) in fills {
        let Event::OrderFilled { qty, price, fee, accrued, .. } = &recorded.event else {
            continue;
        };
        let instrument = engine.instrument(symbol).ok_or(Error::NotFound("symbol"))?;
        let side = if order.request.side == Side::Buy { "Buy" } else { "Sell" };
        let (day, time, id) = (engine.date_of(recorded.seq), clock(recorded.at), order.id);
        let (name, value) = (quoted(&instrument.name), instrument.value(*price, *qty as i64));
        writeln!(
            file,
            "{day},{time},{id},{symbol},{name},{side},{qty},{price},{value},{accrued},{fee}"
        )
        .expect("text can always grow");
    }
    Ok(file)
}

/// What an account was worth at the end of every day.
pub fn days(engine: &Engine, account: AccountId) -> Result<String, Error> {
    engine.account(account)?;
    let mut file =
        String::from("Day,Total value,Realized profit,Unrealized profit,Interest,Dividends,Fees\n");
    for day in engine.statements(account) {
        writeln!(
            file,
            "{},{},{},{},{},{},{}",
            day.date,
            day.equity,
            day.realized,
            day.unrealized,
            day.interest,
            day.dividends,
            day.fees
        )
        .expect("text can always grow");
    }
    Ok(file)
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

fn clock(at: u64) -> String {
    let seconds = at / 1_000;
    let day = Date::new(1970, 1, 1).add_days((seconds / 86_400) as i32);
    let (hours, minutes) = (seconds / 3_600 % 24, seconds / 60 % 60);
    format!("{day} {hours:02}:{minutes:02}:{:02}", seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_names_are_written_for_spreadsheets() {
        assert_eq!(clock(1_798_161_088_999), "2026-12-25 01:11:28");
        assert_eq!(quoted("A \"B\", C"), "\"A \"\"B\"\", C\"");
    }
}
