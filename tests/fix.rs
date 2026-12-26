//! Trading over FIX, through a real network connection.

use std::{path::Path, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
    time::timeout,
};
use urdu::{
    desk::Desk,
    domain::*,
    fix::{
        self,
        message::{Decoder, Message},
        store::Store,
    },
    journal::Journal,
};

const SOON: Duration = Duration::from_secs(5);

struct Server {
    desk: Desk,
    address: std::net::SocketAddr,
    task: JoinHandle<()>,
}

impl Server {
    /// Starts with one stock at 99.00 to 101.00 and an account, unless they exist already.
    async fn start(folder: &Path) -> Server {
        let journal = Journal::open(&folder.join("urdu.db")).unwrap();
        let desk = Desk::start(journal).unwrap();
        desk.call(|engine| {
            if engine.accounts().next().is_none() {
                engine.start(Date::new(2027, 1, 4)).unwrap();
                engine.open_account("Test", money("100000"), Limits::default()).unwrap();
                engine
                    .list(Instrument {
                        symbol: "NOVA".into(),
                        name: "Nova Energy".into(),
                        tick: price("0.01"),
                        multiplier: 1,
                        fee: Fee::Bps(5),
                        product: Product::Stock,
                    })
                    .unwrap();
            }
        })
        .await
        .unwrap();
        let store = Store::open(&folder.join("urdu.fix.db")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(fix::serve(listener, desk.clone(), store));
        let server = Server { desk, address, task };
        server.quote("99.00", "101.00").await;
        server
    }

    async fn quote(&self, bid: &str, ask: &str) {
        let (symbol, bid, ask) = ("NOVA".into(), price(bid), price(ask));
        let quote = Quote { symbol, bid, ask, bid_size: 500, ask_size: 500 };
        self.desk.call(move |engine| engine.update_quote(quote)).await.unwrap().unwrap();
    }

    async fn orders(&self) -> usize {
        self.desk.call(|engine| engine.orders(1).len()).await.unwrap()
    }
}

struct Client {
    stream: TcpStream,
    decoder: Decoder,
    name: &'static str,
    next: u64,
}

impl Client {
    async fn connect(server: &Server) -> Client {
        let stream = TcpStream::connect(server.address).await.unwrap();
        Client { stream, decoder: Decoder::default(), name: "ACCOUNT-1", next: 1 }
    }

    /// Logs in with the next message being number `next`.
    async fn log_in(server: &Server, next: u64) -> Client {
        let mut client = Client::connect(server).await;
        client.next = next;
        client.send(login()).await;
        client.expect("A").await;
        client
    }

    async fn send(&mut self, message: Message) {
        let number = self.next;
        self.next += 1;
        self.send_as(number, message).await;
    }

    async fn send_as(&mut self, number: u64, message: Message) {
        let header = Message::new(&message.kind)
            .with(49, self.name)
            .with(56, "URDU")
            .with(34, number)
            .with(52, "20270104-10:00:00.000");
        self.stream.write_all(&header.encode_with(&message.body())).await.unwrap();
    }

    /// The next message, or nothing if the server hung up.
    async fn read(&mut self) -> Option<Message> {
        timeout(SOON, async {
            loop {
                if let Some(message) = self.decoder.next_message().unwrap() {
                    assert_eq!(message.unreadable, None);
                    return Some(message);
                }
                let mut bytes = [0; 4_096];
                match self.stream.read(&mut bytes).await {
                    Ok(0) | Err(_) => return None,
                    Ok(count) => self.decoder.push(&bytes[..count]),
                }
            }
        })
        .await
        .expect("the server answers soon")
    }

    async fn expect(&mut self, kind: &str) -> Message {
        let message = self.read().await.expect("the server is still there");
        assert_eq!(message.kind, kind, "{message}");
        message
    }

    /// Reads a report and checks what happened, and how the order stands.
    async fn report(&mut self, happened: &str, status: &str) -> Message {
        let report = self.expect("8").await;
        assert_eq!((report.get(150), report.get(39)), (Some(happened), Some(status)), "{report}");
        report
    }

    /// The server says nothing more, which an answer to a test request proves.
    async fn expect_nothing(&mut self) {
        self.send(Message::new("1").with(112, "quiet?")).await;
        assert_eq!(self.expect("0").await.get(112), Some("quiet?"));
    }

    async fn log_out(mut self) -> u64 {
        self.send(Message::new("5")).await;
        self.expect("5").await;
        assert_eq!(self.read().await, None);
        self.next
    }
}

fn price(text: &str) -> Price {
    text.parse().unwrap()
}

fn money(text: &str) -> Money {
    text.parse().unwrap()
}

fn login() -> Message {
    Message::new("A").with(98, 0).with(108, 30)
}

/// A limit order that lasts until it is canceled.
fn buy(name: &str, qty: u64, limit: &str) -> Message {
    order(name, qty).with(40, 2).with(44, limit).with(59, 1)
}

fn order(name: &str, qty: u64) -> Message {
    Message::new("D").with(11, name).with(55, "NOVA").with(54, 1).with(38, qty)
}

fn change(kind: &str, name: &str, original: &str) -> Message {
    Message::new(kind).with(11, name).with(41, original).with(55, "NOVA").with(54, 1)
}

fn folder() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// ---- Orders ----

#[tokio::test]
async fn an_order_is_reported_from_start_to_finish() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;

    client.send(buy("a", 10, "100.00")).await;
    let new = client.report("0", "0").await;
    let id = new.get(37).unwrap().to_owned();
    assert_eq!((new.get(11), new.get(151), new.get(44)), (Some("a"), Some("10"), Some("100.00")));

    client.send(change("G", "b", "a").with(38, 800).with(40, 2).with(44, "100.50")).await;
    let changed = client.report("5", "0").await;
    assert_eq!((changed.get(11), changed.get(41)), (Some("b"), Some("a")));
    assert_eq!((changed.get(38), changed.get(44)), (Some("800"), Some("100.50")));

    // Only 500 are on offer.
    server.quote("99.00", "100.25").await;
    let partly = client.report("F", "1").await;
    assert_eq!((partly.get(32), partly.get(31)), (Some("500"), Some("100.25")));
    assert_eq!((partly.get(14), partly.get(151)), (Some("500"), Some("300")));
    server.quote("99.00", "100.10").await;
    let done = client.report("F", "2").await;
    assert_eq!(
        (done.get(14), done.get(151), done.get(6)),
        (Some("800"), Some("0"), Some("100.19375"))
    );
    assert_eq!((done.get(11), done.get(41), done.get(37)), (Some("b"), None, Some(id.as_str())));

    client.send(change("F", "c", "b")).await;
    let refused = client.expect("9").await;
    assert_eq!(
        (refused.get(102), refused.get(39), refused.get(434)),
        (Some("0"), Some("2"), Some("1"))
    );
}

#[tokio::test]
async fn cancels_find_the_order_by_any_of_its_references() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    client.send(buy("a", 10, "90.00")).await;
    client.report("0", "0").await;
    client.send(change("G", "b", "a").with(38, 20)).await;
    client.report("5", "0").await;

    // A change that changes nothing is still answered, and so is one that is not allowed.
    client.send(change("G", "c", "b").with(38, 20)).await;
    client.report("5", "0").await;
    client.send(change("G", "d", "c").with(38, 20).with(44, "0.005")).await;
    assert_eq!(client.expect("9").await.get(102), Some("99"));
    client.send(change("F", "a2", "nothing")).await;
    let unknown = client.expect("9").await;
    assert_eq!((unknown.get(102), unknown.get(37)), (Some("1"), Some("NONE")));
    client.send(Message::new("H").with(11, "a").with(55, "NOVA").with(54, 1).with(790, "q")).await;
    let status = client.report("I", "0").await;
    assert_eq!((status.get(11), status.get(790)), (Some("c"), Some("q")));

    client.send(change("F", "e", "c")).await;
    let canceled = client.report("4", "4").await;
    assert_eq!((canceled.get(11), canceled.get(41)), (Some("e"), Some("c")));
    assert_eq!((canceled.get(151), canceled.get(58)), (Some("0"), Some("canceled by the trader")));
}

#[tokio::test]
async fn refused_orders_say_why() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;

    // Too expensive for the account: the order exists, and a risk check turned it down.
    client.send(buy("big", 5_000, "100.00")).await;
    let rejected = client.report("8", "8").await;
    assert_ne!(rejected.get(37), Some("NONE"));
    assert!(!rejected.get(58).unwrap().is_empty());

    let unknown = Message::new("D").with(11, "x").with(55, "WHAT").with(54, 1).with(38, 1);
    client.send(unknown.with(40, 1)).await;
    let rejected = client.report("8", "8").await;
    assert_eq!((rejected.get(103), rejected.get(37)), (Some("1"), Some("NONE")));

    // Messages that cannot be understood get another kind of answer.
    for (message, tag, reason) in [
        (order("y", 1), "40", "1"),
        (order("y", 1).with(40, "P"), "40", "5"),
        (order("y", 1).with(40, 2), "44", "1"),
        (order("y", 1).with(40, 2).with(44, "cheap"), "44", "6"),
        (order("y", 1).with(40, 1).with(59, 2), "59", "5"),
        (
            Message::new("D")
                .with(11, "y")
                .with(55, "NOVA")
                .with(54, 1)
                .with(40, 1)
                .with(38, "1.5"),
            "38",
            "6",
        ),
    ] {
        client.send(message).await;
        let reject = client.expect("3").await;
        assert_eq!((reject.get(371), reject.get(373)), (Some(tag), Some(reason)), "{reject}");
        assert_eq!(reject.number(45), Some(client.next - 1));
    }
    client.send(Message::new("AE")).await;
    assert_eq!(client.expect("j").await.get(380), Some("3"));
    assert_eq!(server.orders().await, 1);
}

#[tokio::test]
async fn orders_from_elsewhere_are_reported_too() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    let request = OrderRequest {
        account: 1,
        client_order_id: "screen".into(),
        symbol: "NOVA".into(),
        side: Side::Buy,
        pricing: Pricing::Market,
        qty: 5,
        time_in_force: TimeInForce::Ioc,
        exit: Some(Exit { stop: Some(price("97.00")), trail: Some(price("2.00")), target: None }),
        spread_seconds: None,
        show_qty: None,
        wait_only: false,
        block: None,
        parent: None,
    };
    server.desk.call(move |engine| engine.place(request)).await.unwrap().unwrap();
    assert_eq!(client.report("0", "0").await.get(11), Some("screen"));
    let fill = client.report("F", "2").await;
    assert_eq!(
        (fill.get(31), fill.get(12), fill.get(13)),
        (Some("101.00"), Some("0.26"), Some("3"))
    );
    // The protection that comes with it.
    let exit = client.report("0", "0").await;
    assert_eq!((exit.get(54), exit.get(99)), (Some("2"), Some("97.00")));
    server.quote("103.00", "104.00").await;
    assert_eq!(client.report("D", "0").await.get(99), Some("101.00"));
    server.quote("100.00", "102.00").await;
    client.report("L", "0").await;
    assert_eq!(client.report("F", "2").await.get(31), Some("100.00"));
}

// ---- When things go wrong ----

#[tokio::test]
async fn nothing_is_missed_while_away_not_even_through_a_restart() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    client.send(buy("a", 10, "95.00")).await;
    client.send(buy("b", 10, "94.00")).await;
    client.report("0", "0").await;
    let last = client.report("0", "0").await.number(34).unwrap();
    let next = client.log_out().await;

    server.quote("94.00", "94.50").await;
    server.task.abort();
    drop(server);
    // The journal is free once the engine's thread has ended.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, next).await;
    let fill = client.report("F", "2").await;
    assert_eq!((fill.get(11), fill.get(31)), (Some("a"), Some("94.50")));
    // The goodbye and the new login came in between.
    assert_eq!(fill.number(34), Some(last + 3));
    client.send(change("F", "c", "b")).await;
    client.report("4", "4").await;
    client.expect_nothing().await;
}

#[tokio::test]
async fn lost_messages_are_repeated_in_both_directions() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;

    // Order 2 never arrives, so order 3 has to wait for it.
    client.send_as(3, buy("b", 1, "90.00")).await;
    let missing = client.expect("2").await;
    assert_eq!((missing.get(7), missing.get(16)), (Some("2"), Some("0")));
    client.send_as(2, buy("a", 1, "90.00").with(43, "Y")).await;
    client.send_as(3, buy("b", 1, "90.00").with(43, "Y")).await;
    client.next = 4;
    let first = client.report("0", "0").await;
    let second = client.report("0", "0").await;
    assert_eq!((first.get(11), second.get(11)), (Some("a"), Some("b")));

    // Now the client missed everything since the login.
    client.send(Message::new("2").with(7, 1).with(16, 0)).await;
    let skip = client.expect("4").await;
    assert_eq!((skip.get(34), skip.get(36), skip.get(123)), (Some("1"), Some("3"), Some("Y")));
    for report in [first, second] {
        let again = client.report("0", "0").await;
        assert_eq!((again.get(43), again.get(122)), (Some("Y"), report.get(52)));
        for tag in [34, 11, 17, 37] {
            assert_eq!(again.get(tag), report.get(tag));
        }
    }
    client.expect_nothing().await;
    assert_eq!(server.orders().await, 2);
}

#[tokio::test]
async fn an_order_that_is_sent_twice_is_placed_once() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    client.send(buy("a", 1, "90.00")).await;
    client.report("0", "0").await;
    client.send(buy("a", 1, "90.00")).await;
    client.report("I", "0").await;
    client.send(buy("a", 2, "90.00")).await;
    assert_eq!(client.report("8", "8").await.get(103), Some("6"));
    client.send(change("F", "b", "a")).await;
    client.report("4", "4").await;
    client.send(change("F", "b", "a")).await;
    client.report("I", "4").await;
    assert_eq!(server.orders().await, 1);
}

#[tokio::test]
async fn wrong_numbers_and_strangers_are_shown_out() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let next = Client::log_in(&server, 1).await.log_out().await;

    let mut client = Client::connect(&server).await;
    client.send(login()).await;
    let goodbye = client.expect("5").await;
    assert!(goodbye.get(58).unwrap().contains("expecting 3 but received 1"), "{goodbye}");
    assert_eq!(client.read().await, None);

    for name in ["ACCOUNT-2", "ACCOUNT-", "ME"] {
        let mut client = Client::connect(&server).await;
        client.name = name;
        client.send(login()).await;
        client.expect("5").await;
        assert_eq!(client.read().await, None);
    }
    // A page in a browser can send text to any port on this computer.
    let mut browser = Client::connect(&server).await;
    let mut request = b"POST / HTTP/1.1\r\n\r\n".to_vec();
    request.extend(Message::new("A").with(49, "ACCOUNT-1").encode());
    browser.stream.write_all(&request).await.unwrap();
    assert_eq!(browser.read().await, None);

    // Starting over from 1 is possible if the client asks for it.
    let mut client = Client::log_in(&server, next).await;
    let mut second = Client::connect(&server).await;
    second.next = next + 1;
    second.send(login()).await;
    assert!(second.expect("5").await.get(58).unwrap().contains("already logged in"));
    client.send(Message::new("0")).await;
    client.log_out().await;
    let mut client = Client::connect(&server).await;
    client.send(login().with(141, "Y")).await;
    let answer = client.expect("A").await;
    assert_eq!((answer.get(34), answer.get(141)), (Some("1"), Some("Y")));
    client.send(buy("a", 1, "90.00")).await;
    assert_eq!(client.report("0", "0").await.get(34), Some("2"));
}

#[tokio::test]
async fn silence_is_noticed() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::connect(&server).await;
    client.send(Message::new("A").with(98, 0).with(108, 1)).await;
    client.expect("A").await;
    let mut kinds = Vec::new();
    while let Some(message) = client.read().await {
        kinds.push(message.kind);
    }
    assert!(kinds.contains(&"0".into()) && kinds.contains(&"1".into()), "{kinds:?}");
    assert_eq!(kinds.last().unwrap(), "5");
}

// ---- Prices ----

#[tokio::test]
async fn prices_are_sent_when_they_change() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    let follow = |name: &str, what: u32, symbol: &str| {
        Message::new("V")
            .with(262, name)
            .with(263, what)
            .with(264, 1)
            .with(267, 2)
            .with(269, 0)
            .with(269, 1)
            .with(146, 1)
            .with(55, symbol)
    };
    client.send(follow("p", 1, "NOVA")).await;
    let prices = client.expect("W").await;
    assert_eq!(prices.all(270).collect::<Vec<_>>(), ["99.00", "101.00"]);
    server.quote("99.50", "100.50").await;
    let prices = client.expect("W").await;
    assert_eq!(prices.all(270).collect::<Vec<_>>(), ["99.50", "100.50"]);
    assert_eq!((prices.get(262), prices.get(268)), (Some("p"), Some("2")));

    client.send(follow("p", 1, "NOVA")).await;
    assert_eq!(client.expect("Y").await.get(281), Some("1"));
    client.send(follow("q", 1, "WHAT")).await;
    assert_eq!(client.expect("Y").await.get(281), Some("0"));
    client.send(follow("p", 2, "NOVA")).await;
    client.expect_nothing().await;
    server.quote("98.00", "99.00").await;
    client.expect_nothing().await;
    client.send(follow("once", 0, "NOVA")).await;
    client.expect("W").await;
}

#[tokio::test]
async fn the_whole_order_book_can_be_followed() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    let follow = Message::new("V")
        .with(262, "book")
        .with(263, 1)
        .with(264, 0)
        .with(267, 1)
        .with(269, 0)
        .with(146, 1)
        .with(55, "NOVA");
    client.send(follow).await;
    assert_eq!(client.expect("W").await.get(268), Some("1"));
    client.send(buy("wait", 40, "100.00")).await;
    let book = loop {
        let message = client.read().await.unwrap();
        if message.kind == "W" {
            break message;
        }
    };
    assert_eq!(book.all(270).collect::<Vec<_>>(), ["100.00", "99.00"]);
    assert_eq!(book.all(271).collect::<Vec<_>>(), ["40", "500"]);
}

#[tokio::test]
async fn orders_can_hide_their_size_or_only_wait() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    client.send(buy("a", 40, "100.00").with(111, 5)).await;
    let new = client.report("0", "0").await;
    assert_eq!((new.get(38), new.get(111)), (Some("40"), Some("5")));
    client.send(buy("b", 40, "101.00").with(18, 6)).await;
    let refused = client.report("8", "8").await;
    assert_eq!(refused.get(18), Some("6"));
    client.send(buy("c", 40, "101.00")).await;
    client.report("0", "0").await;
    assert_eq!(client.report("F", "2").await.get(851), Some("2"));
}

#[tokio::test]
async fn an_order_for_the_close_is_filled_when_the_day_ends() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    client.send(order("a", 10).with(40, 1).with(59, 7)).await;
    assert_eq!(client.report("0", "0").await.get(59), Some("7"));
    let crowd = vec![CrowdOrder { side: Side::Sell, limit: None, qty: 10 }];
    let close = move |engine: &mut Engine| {
        engine.update_crowd("NOVA", crowd).unwrap();
        engine.end_day();
    };
    server.desk.call(close).await.unwrap();
    let filled = client.report("F", "2").await;
    assert_eq!((filled.get(31), filled.get(851)), (Some("100.00"), None));
}

#[tokio::test]
async fn a_split_is_reported_for_every_open_order() {
    let folder = folder();
    let server = Server::start(folder.path()).await;
    let mut client = Client::log_in(&server, 1).await;
    client.send(order("a", 10).with(40, 2).with(44, "90.00").with(59, 1)).await;
    client.report("0", "0").await;
    server.desk.call(|engine| engine.split("NOVA", 2)).await.unwrap().unwrap();
    let report = client.report("D", "0").await;
    let numbers = [38, 151, 44, 378].map(|field| report.get(field).unwrap().to_owned());
    assert_eq!(numbers, ["20", "20", "45.00", "0"]);
}
