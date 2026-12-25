use std::{env, error::Error, net::SocketAddr, path::PathBuf, time::Duration};

use urdu::{
    api,
    bot::SharedBot,
    desk::Desk,
    domain::{Engine, Limits, Money},
    fix::{self, store::Store},
    journal::Journal,
    market::{self, SharedHistory},
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Only this computer can connect by default, because there are no logins.
    let address: SocketAddr = setting("URDU_ADDRESS", "127.0.0.1:8080").parse()?;
    let fix_address: SocketAddr = setting("URDU_FIX_ADDRESS", "127.0.0.1:9878").parse()?;
    let path = PathBuf::from(setting("URDU_DATABASE", "data/urdu.db"));
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }

    let desk = Desk::start(Journal::open(&path)?)?;
    desk.call(prepare).await??;
    let bot = SharedBot::default();
    let history = SharedHistory::default();
    let every = Duration::from_secs(1);
    tokio::spawn(market::run(desk.clone(), bot.clone(), history.clone(), every));

    let listener = tokio::net::TcpListener::bind(address).await?;
    let fix_listener = tokio::net::TcpListener::bind(fix_address)
        .await
        .map_err(|error| format!("cannot use {fix_address} (URDU_FIX_ADDRESS): {error}"))?;
    let store = Store::open(&path.with_extension("fix.db"))?;
    println!("Programs can trade with FIX at {}", fix_listener.local_addr()?);
    tokio::spawn(fix::serve(fix_listener, desk.clone(), store));
    println!("Urdu is running at http://{}", listener.local_addr()?);
    axum::serve(listener, api::router(desk, bot, history))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn prepare(engine: &mut Engine) -> Result<(), urdu::domain::Error> {
    market::list_products(engine)?;
    if engine.accounts().next().is_none() {
        engine.open_account("Paper account", Money::from_cents(1_000_000_00), Limits::default())?;
    }
    Ok(())
}

fn setting(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.to_owned())
}
