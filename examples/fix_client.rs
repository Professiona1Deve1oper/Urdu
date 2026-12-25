//! Trade from the terminal with FIX, and see every message that goes back and forth.
//!
//! Start the server first, then:
//!
//!     cargo run --example fix_client
//!     cargo run --example fix_client -- 2        (for account 2)
//!
//! Then type a command, such as `buy 10 NOVA` or `help`.

use std::{
    env,
    error::Error,
    io::{BufRead, Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use urdu::fix::{
    message::{Decoder, Message},
    session::timestamp,
};

const HELP: &str = "\
buy 10 NOVA            buy at the market price
sell 10 NOVA 190.00    sell at 190.00 or better
change 1 20 185.00     change your first order to 20 at 185.00
cancel 1               cancel your first order
status 1               ask how it stands
prices NOVA            follow a price (and `stop NOVA`)
quit                   log out";
const HEARTBEAT: u64 = 20;

struct Client {
    stream: TcpStream,
    account: String,
    next: u64,
}

impl Client {
    fn send(&mut self, message: Message) -> std::io::Result<()> {
        let header = Message::new(&message.kind)
            .with(49, &self.account)
            .with(56, "URDU")
            .with(34, self.next)
            .with(52, timestamp(now()));
        self.next += 1;
        if message.kind != "0" {
            println!("  sent     {message}");
        }
        self.stream.write_all(&header.encode_with(&message.body()))
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let address = env::var("URDU_FIX_ADDRESS").unwrap_or_else(|_| "127.0.0.1:9878".into());
    let account = format!("ACCOUNT-{}", env::args().nth(1).unwrap_or_else(|| "1".into()));
    let stream = TcpStream::connect(&address)
        .map_err(|error| format!("cannot reach {address}, is the server running? {error}"))?;
    let incoming = stream.try_clone()?;
    let client = Arc::new(Mutex::new(Client { stream, account, next: 1 }));

    // A real program would remember its numbers. This one starts from 1 every time.
    let login = Message::new("A").with(98, 0).with(108, HEARTBEAT).with(141, "Y");
    client.lock().unwrap().send(login)?;
    let listener = client.clone();
    thread::spawn(move || {
        let result = listen(incoming, &listener);
        println!("Disconnected{}", result.err().map_or(".".into(), |error| format!(": {error}")));
        std::process::exit(0);
    });
    let beating = client.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(HEARTBEAT));
            if beating.lock().unwrap().send(Message::new("0")).is_err() {
                return;
            }
        }
    });

    println!("{HELP}");
    let mut orders = Orders { run: now() / 1_000 % 86_400, sent: Vec::new() };
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let words: Vec<&str> = line.split_whitespace().collect();
        match orders.command(&words) {
            Some(message) => client.lock().unwrap().send(message)?,
            None if words.is_empty() => {}
            None => println!("{HELP}"),
        }
    }
    client.lock().unwrap().send(Message::new("5"))?;
    thread::sleep(Duration::from_secs(1));
    Ok(())
}

/// The orders of this run. A cancel has to repeat what the order was about.
struct Orders {
    /// References have to be new every time, so they start with the time of day.
    run: u64,
    sent: Vec<Order>,
}

struct Order {
    reference: String,
    changes: u32,
    symbol: String,
    side: u32,
}

impl Orders {
    fn command(&mut self, words: &[&str]) -> Option<Message> {
        Some(match words {
            [side @ ("buy" | "sell"), qty, symbol, price @ ..] if price.len() <= 1 => {
                let order = Order {
                    reference: format!("{}-{}", self.run, self.sent.len() + 1),
                    changes: 0,
                    symbol: symbol.to_string(),
                    side: if *side == "buy" { 1 } else { 2 },
                };
                let message = order.message("D").with(11, &order.reference).with(38, qty);
                self.sent.push(order);
                match price.first() {
                    Some(price) => message.with(40, 2).with(44, price).with(59, 1),
                    None => message.with(40, 1).with(59, 3),
                }
            }
            ["change", number, qty, price @ ..] if price.len() <= 1 => {
                let message = self.find(number)?.change("G");
                message.with(38, qty).with(40, 2).with_some(44, price.first())
            }
            ["cancel", number] => self.find(number)?.change("F"),
            ["status", number] => {
                let order = self.find(number)?;
                order.message("H").with(11, &order.reference)
            }
            ["prices", symbol] => prices(symbol, 1),
            ["stop", symbol] => prices(symbol, 2),
            ["quit"] => Message::new("5"),
            _ => return None,
        })
    }

    fn find(&mut self, number: &str) -> Option<&mut Order> {
        self.sent.get_mut(number.parse::<usize>().ok()?.checked_sub(1)?)
    }
}

impl Order {
    fn message(&self, kind: &str) -> Message {
        let message = Message::new(kind).with(55, &self.symbol).with(54, self.side);
        message.with(60, timestamp(now()))
    }

    /// Each change has a reference of its own: 83649-1 becomes 83649-1-1, then 83649-1-2.
    fn change(&mut self, kind: &str) -> Message {
        self.changes += 1;
        let message = self.message(kind);
        message.with(11, format!("{}-{}", self.reference, self.changes)).with(41, &self.reference)
    }
}

/// Starts (1) or stops (2) following a price.
fn prices(symbol: &str, what: u32) -> Message {
    let request = Message::new("V").with(262, symbol).with(263, what).with(264, 1);
    request.with(267, 2).with(269, 0).with(269, 1).with(146, 1).with(55, symbol)
}

fn listen(mut stream: TcpStream, client: &Mutex<Client>) -> Result<(), Box<dyn Error>> {
    let mut decoder = Decoder::default();
    let mut bytes = [0; 8_192];
    loop {
        let count = stream.read(&mut bytes)?;
        if count == 0 {
            return Ok(());
        }
        decoder.push(&bytes[..count]);
        while let Some(message) =
            decoder.next_message().map_err(|_| "the server does not speak FIX")?
        {
            if message.kind == "1" {
                let answer = Message::new("0").with_some(112, message.get(112));
                client.lock().unwrap().send(answer)?;
            }
            if message.kind != "0" {
                println!("  received {message}\n{}", explain(&message));
            }
        }
    }
}

/// The message in words.
fn explain(message: &Message) -> String {
    let get = |tag| message.get(tag).unwrap_or("?");
    let reason = message.get(58).map(|text| format!(" ({text})")).unwrap_or_default();
    match message.kind.as_str() {
        "A" => "Logged in.".into(),
        "5" => format!("Logged out{reason}."),
        "3" | "j" => format!("The server did not understand message {}{reason}.", get(45)),
        "9" => format!("{} was refused{reason}.", get(11)),
        "Y" => format!("No prices{reason}."),
        "W" => {
            let prices: Vec<&str> = message.all(270).collect();
            format!("{} is now {}.", get(55), prices.join(" to "))
        }
        "8" => {
            let what = match get(150) {
                "0" => "is waiting".into(),
                "4" => "was canceled".into(),
                "5" => format!("was changed to {}", get(38)),
                "8" => "was rejected".into(),
                "C" => "expired".into(),
                "F" => format!("traded {} at {}", get(32), get(31)),
                "L" => "reached its stop price".into(),
                "D" => format!("moved its stop to {}", get(99)),
                _ => "stands like this".into(),
            };
            let numbers = format!("{} done, {} to go", get(14), get(151));
            format!("Order {} {what}: {numbers}{reason}.", get(11))
        }
        _ => String::new(),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as u64)
}
