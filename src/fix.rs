//! Lets other programs trade with FIX 4.4, the message format of banks and brokers.
//!
//! A program connects, logs in to an account as `ACCOUNT-1`, and sends orders. It is told about
//! everything that happens to the orders of the account, wherever they came from. Reports are made
//! from the journal, so whatever happened while the program was away is told when it returns.
//!
//! * [`message`] is the text format.
//! * [`session`] keeps the message numbers, which is how both sides notice a loss.
//! * [`orders`] translates between messages and orders.
//! * [`store`] remembers what was sent, so it can be sent again.

pub mod message;
pub mod orders;
pub mod session;
pub mod store;

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{Instant, MissedTickBehavior, interval, timeout},
};

use self::{
    message::{Decoder, Message},
    orders::{Follow, PriceRequest},
    session::{SERVER, Session, Step},
    store::{Numbers, Store},
};
use crate::{
    desk::Desk,
    domain::{AccountId, Quote},
};

/// How long to wait for a login, for a slow reader, and for the last goodbye.
const PATIENCE: Duration = Duration::from_secs(10);
const REPORTS_AT_ONCE: usize = 500;
const MOST_PRICE_REQUESTS: usize = 100;
const LONGEST_HEARTBEAT: u64 = 3_600;

/// The accounts that are logged in. Each can only be connected once, or the numbers would clash.
type Online = Arc<Mutex<BTreeSet<AccountId>>>;

pub async fn serve(listener: TcpListener, desk: Desk, store: Store) {
    let online = Online::default();
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let connection = connect(stream, desk.clone(), store.clone(), online.clone());
                tokio::spawn(async move {
                    if let Err(error) = connection.await {
                        eprintln!("FIX: a connection ended: {error}");
                    }
                });
            }
            Err(error) => {
                eprintln!("FIX: could not accept a connection: {error}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// Frees the account when the connection ends, however it ends.
struct Seat {
    account: AccountId,
    online: Online,
}

impl Seat {
    fn take(account: AccountId, online: &Online) -> Option<Seat> {
        let is_free = online.lock().expect("no panics").insert(account);
        is_free.then(|| Seat { account, online: online.clone() })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.online.lock().expect("no panics").remove(&self.account);
    }
}

struct Connection {
    stream: TcpStream,
    decoder: Decoder,
    session: Session,
    desk: Desk,
    store: Store,
    account: AccountId,
    seat: Option<Seat>,
    price_requests: BTreeMap<String, PriceRequest>,
    /// The last price sent for each request and symbol.
    told: BTreeMap<(String, String), Quote>,
    last_sent: Instant,
    /// The message numbers as they are on disk.
    saved: (u64, u64),
}

async fn connect(
    mut stream: TcpStream,
    desk: Desk,
    store: Store,
    online: Online,
) -> io::Result<()> {
    // Small messages should leave at once instead of waiting for more.
    stream.set_nodelay(true)?;
    let mut decoder = Decoder::default();
    let first = timeout(PATIENCE, read_message(&mut stream, &mut decoder));
    // A browser that was tricked into connecting here ends up at the first error, too.
    let login = first.await.map_err(|_| other("nobody logged in"))??;
    let client = login.get(49).unwrap_or_default().to_owned();

    let nobody = Numbers { next_in: 1, next_out: 1, reported: 0 };
    let refuse = |stream, reason: String| turn_away(stream, client.clone(), nobody, reason);
    if login.kind != "A" {
        return refuse(stream, "log in first".into()).await;
    }
    if login.get(56) != Some(SERVER) {
        return refuse(stream, format!("TargetCompID (56) must be {SERVER}")).await;
    }
    let account = client.strip_prefix("ACCOUNT-").and_then(|id| id.parse::<AccountId>().ok());
    let found = desk
        .call(move |engine| {
            let account = account.filter(|id| engine.account(*id).is_ok())?;
            Some((account, engine.last_event()))
        })
        .await
        .map_err(other)?;
    let Some((account, last_event)) = found else {
        let text = "SenderCompID (49) must be an account that exists, such as ACCOUNT-1";
        return refuse(stream, text.into()).await;
    };
    let Some(seconds) = login.number(108).filter(|n| (1..=LONGEST_HEARTBEAT).contains(n)) else {
        let text = format!("HeartBtInt (108) must be 1 to {LONGEST_HEARTBEAT} seconds");
        return refuse(stream, text).await;
    };
    let Some(seat) = Seat::take(account, &online) else {
        return refuse(stream, "this account is already logged in".into()).await;
    };

    let saved = store.numbers(account).await.map_err(other)?;
    let mut numbers = saved.unwrap_or(Numbers { reported: last_event, ..nobody });
    // The journal may have been deleted to start over.
    numbers.reported = numbers.reported.min(last_event);
    let starts_over = login.is_yes(141);
    if starts_over {
        (numbers.next_in, numbers.next_out) = (1, 1);
    }
    let mut session = Session::new(client.clone(), numbers);
    let problem = session.log_in(&login, now()).err();
    let mut connection = Connection {
        stream,
        decoder,
        session,
        desk,
        store,
        account,
        seat: Some(seat),
        price_requests: BTreeMap::new(),
        told: BTreeMap::new(),
        last_sent: Instant::now(),
        saved: (0, 0),
    };
    if let Some(problem) = problem {
        return connection.log_out(Some(problem)).await;
    }
    connection.flush(starts_over).await?;
    println!("FIX: {client} logged in");
    let result = connection.run(Duration::from_secs(seconds)).await;
    println!("FIX: {client} left");
    result
}

/// Says goodbye to someone who was never logged in.
async fn turn_away(
    mut stream: TcpStream,
    client: String,
    nobody: Numbers,
    reason: String,
) -> io::Result<()> {
    let mut session = Session::new(client, nobody);
    session.send(Message::new("5").with(58, reason), now());
    write(&mut stream, &session.take_outgoing().0).await?;
    hang_up(&mut stream).await
}

impl Connection {
    async fn run(&mut self, heartbeat: Duration) -> io::Result<()> {
        let mut changes = self.desk.changes();
        let mut clock = interval(Duration::from_millis(100));
        clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_heard = Instant::now();
        let mut is_asked = false;
        // What happened while the client was away.
        self.tell_news().await?;
        loop {
            let mut bytes = [0; 8_192];
            tokio::select! {
                count = self.stream.read(&mut bytes) => {
                    let count = count?;
                    if count == 0 {
                        return Ok(());
                    }
                    (last_heard, is_asked) = (Instant::now(), false);
                    self.decoder.push(&bytes[..count]);
                    while let Some(message) = self.decoder.next_message().map_err(not_fix)? {
                        if let Some(goodbye) = self.receive(message).await? {
                            return self.log_out(goodbye).await;
                        }
                    }
                    self.tell_news().await?;
                }
                change = changes.changed() => {
                    if change.is_err() {
                        return self.log_out(Some("the order engine stopped".into())).await;
                    }
                    self.tell_news().await?;
                }
                _ = clock.tick() => {
                    // A little more than one heartbeat, because messages take time to arrive.
                    let silence = last_heard.elapsed();
                    if silence > heartbeat.mul_f64(2.4) {
                        return self.log_out(Some("nothing was heard from you".into())).await;
                    } else if silence > heartbeat.mul_f64(1.2) && !is_asked {
                        is_asked = true;
                        self.session.send(Message::new("1").with(112, "are you there?"), now());
                    } else if self.last_sent.elapsed() >= heartbeat {
                        self.session.send(Message::new("0"), now());
                    }
                    self.flush(false).await?;
                }
            }
        }
    }

    /// Deals with one message. It returns the goodbye if the connection should end.
    async fn receive(&mut self, message: Message) -> io::Result<Option<Option<String>>> {
        match self.session.receive(&message, now()) {
            Step::Nothing => {}
            Step::Handle => self.handle(message).await?,
            Step::SendAgain { from, to } => {
                // What is still waiting to be saved might be asked for as well.
                self.flush(false).await?;
                let sent = self.store.sent(self.account, from, to).await.map_err(other)?;
                self.session.send_again(sent, from, to, now());
            }
            Step::LogOut(reason) => return Ok(Some(reason)),
        }
        // The orders in this message are on disk by now, so it counts as received. If the server
        // stops in between, the client sends it again, and its order is not placed twice.
        self.flush(false).await?;
        Ok(None)
    }

    async fn handle(&mut self, message: Message) -> io::Result<()> {
        let result = match message.kind.as_str() {
            "D" | "F" | "G" | "H" => {
                let (account, request) = (self.account, message.clone());
                self.desk
                    .call(move |engine| orders::handle(engine, account, &request))
                    .await
                    .map_err(other)?
            }
            "V" => match PriceRequest::read(&message) {
                Ok(request) => Ok(self.follow_prices(request).await?),
                Err(error) => Err(error),
            },
            _ => Ok(vec![
                Message::new("j")
                    .with(45, message.number(34).unwrap_or_default())
                    .with(372, &message.kind)
                    .with(380, 3)
                    .with(58, "this type of message is not supported"),
            ]),
        };
        match result {
            Ok(answers) => {
                for answer in answers {
                    self.session.send_surely(answer, now());
                }
            }
            Err(bad) => {
                self.session.reject(&message, Some(bad.tag), bad.reason, &bad.text, now());
            }
        }
        Ok(())
    }

    /// Starts or stops following prices. Returns the answers that must not get lost.
    async fn follow_prices(&mut self, request: PriceRequest) -> io::Result<Vec<Message>> {
        if request.what == Follow::Stop {
            self.price_requests.remove(&request.name);
            self.told.retain(|(name, _), _| *name != request.name);
            return Ok(vec![]);
        }
        if self.price_requests.contains_key(&request.name) {
            return Ok(vec![request.refuse(1, "this MDReqID (262) is in use")]);
        }
        if self.price_requests.len() >= MOST_PRICE_REQUESTS {
            return Ok(vec![request.refuse(3, "you follow too many prices already")]);
        }
        let quotes = self.quotes(request.symbols.clone()).await?;
        if quotes.len() < request.symbols.len() {
            let is_known = |symbol: &&String| quotes.iter().any(|quote| quote.symbol == **symbol);
            let unknown = request.symbols.iter().find(|symbol| !is_known(symbol));
            let text = format!("{} does not trade here", unknown.map_or("it", String::as_str));
            return Ok(vec![request.refuse(0, &text)]);
        }
        for quote in quotes {
            self.session.send(request.answer(&quote), now());
            if request.what == Follow::Start {
                self.told.insert((request.name.clone(), quote.symbol.clone()), quote);
            }
        }
        if request.what == Follow::Start {
            self.price_requests.insert(request.name.clone(), request);
        }
        Ok(vec![])
    }

    async fn quotes(&self, symbols: Vec<String>) -> io::Result<Vec<Quote>> {
        let find = move |engine: &mut crate::domain::Engine| {
            symbols.iter().filter_map(|symbol| engine.quote(symbol).cloned()).collect()
        };
        self.desk.call(find).await.map_err(other)
    }

    /// Reports what happened to orders since the last time, and prices that changed.
    async fn tell_news(&mut self) -> io::Result<()> {
        loop {
            let (account, after) = (self.account, self.session.numbers.reported);
            let (reports, up_to) = self
                .desk
                .call(move |engine| orders::reports(engine, account, after, REPORTS_AT_ONCE))
                .await
                .map_err(other)?;
            let is_all = reports.len() < REPORTS_AT_ONCE;
            for report in reports {
                self.session.send_surely(report, now());
            }
            // Saved together with the reports, so none is ever left out or made twice.
            self.session.numbers.reported = up_to;
            if is_all {
                break;
            }
            self.flush(false).await?;
        }
        if !self.price_requests.is_empty() {
            let followed: BTreeSet<String> =
                self.price_requests.values().flat_map(|request| request.symbols.clone()).collect();
            let quotes = self.quotes(followed.into_iter().collect()).await?;
            for request in self.price_requests.values() {
                for quote in quotes.iter().filter(|quote| request.symbols.contains(&quote.symbol)) {
                    let key = (request.name.clone(), quote.symbol.clone());
                    if self.told.get(&key) != Some(quote) {
                        self.session.send(request.answer(quote), now());
                        self.told.insert(key, quote.clone());
                    }
                }
            }
        }
        self.flush(false).await
    }

    /// Saves the numbers and what must not get lost, and only then sends it.
    async fn flush(&mut self, forget: bool) -> io::Result<()> {
        let bytes = self.save(forget).await?;
        if !bytes.is_empty() {
            write(&mut self.stream, &bytes).await?;
            self.last_sent = Instant::now();
        }
        Ok(())
    }

    /// Returns the bytes that can be sent now.
    async fn save(&mut self, forget: bool) -> io::Result<Vec<u8>> {
        let (bytes, messages) = self.session.take_outgoing();
        let numbers = self.session.numbers;
        // Looking through the same events twice does no harm, so `reported` alone can wait.
        if self.saved != (numbers.next_in, numbers.next_out) || forget {
            self.store.save(self.account, numbers, messages, forget).await.map_err(other)?;
            self.saved = (numbers.next_in, numbers.next_out);
        }
        Ok(bytes)
    }

    async fn log_out(&mut self, reason: Option<String>) -> io::Result<()> {
        self.session.send(Message::new("5").with_some(58, reason), now());
        let bytes = self.save(false).await?;
        // Whoever reads the goodbye may log in again right away.
        self.seat = None;
        write(&mut self.stream, &bytes).await?;
        hang_up(&mut self.stream).await
    }
}

async fn read_message(stream: &mut TcpStream, decoder: &mut Decoder) -> io::Result<Message> {
    loop {
        if let Some(message) = decoder.next_message().map_err(not_fix)? {
            return Ok(message);
        }
        let mut bytes = [0; 8_192];
        let count = stream.read(&mut bytes).await?;
        if count == 0 {
            return Err(other("it closed before logging in"));
        }
        decoder.push(&bytes[..count]);
    }
}

async fn write(stream: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
    timeout(PATIENCE, stream.write_all(bytes)).await.map_err(|_| other("it reads too slowly"))?
}

/// Closing at once could throw away the last message before the client reads it.
async fn hang_up(stream: &mut TcpStream) -> io::Result<()> {
    stream.shutdown().await?;
    let mut bytes = [0; 1_024];
    let rest = async { while matches!(stream.read(&mut bytes).await, Ok(count) if count > 0) {} };
    let _ = timeout(Duration::from_secs(2), rest).await;
    Ok(())
}

fn not_fix(_: message::NotFix) -> io::Error {
    other("it does not speak FIX 4.4")
}

fn other(error: impl ToString) -> io::Error {
    io::Error::other(error.to_string())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as u64)
}
