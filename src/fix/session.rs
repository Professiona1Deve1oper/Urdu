//! Message numbers: how both sides notice that something got lost, and get it again.
//!
//! Each side numbers its messages 1, 2, 3 and so on. If number 7 arrives when 5 was expected, two
//! messages are missing, and the receiver asks for them. This part does no input or output.

use super::{
    message::Message,
    store::{Numbers, Sent},
};
use crate::domain::Date;

pub const SERVER: &str = "URDU";

/// What to do about a message that arrived.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// It is taken care of, or not meant for now.
    Nothing,
    /// It is a request, such as an order, and its turn has come.
    Handle,
    /// The client missed these messages of ours.
    SendAgain { from: u64, to: u64 },
    /// Say goodbye, with a reason if something is wrong.
    LogOut(Option<String>),
}

pub struct Session {
    client: String,
    pub numbers: Numbers,
    /// The highest number that was seen when messages were found missing. There is no point in
    /// asking again before that one is reached.
    asked_up_to: u64,
    outgoing: Vec<u8>,
    to_save: Vec<Sent>,
}

impl Session {
    pub fn new(client: String, numbers: Numbers) -> Session {
        Session { client, numbers, asked_up_to: 0, outgoing: Vec::new(), to_save: Vec::new() }
    }

    /// Bytes for the client, and the messages in them that have to be saved before they leave.
    pub fn take_outgoing(&mut self) -> (Vec<u8>, Vec<Sent>) {
        (std::mem::take(&mut self.outgoing), std::mem::take(&mut self.to_save))
    }

    /// Sends a message that is of no use later, so it is never sent again.
    pub fn send(&mut self, message: Message, now: u64) {
        let header = self.header(&message.kind, self.numbers.next_out, &timestamp(now));
        self.write(header, &message.body());
        self.numbers.next_out += 1;
    }

    /// Sends a message that the client must get, even if the connection breaks right now.
    pub fn send_surely(&mut self, message: Message, now: u64) {
        self.to_save.push(Sent {
            number: self.numbers.next_out,
            kind: message.kind.clone(),
            sent_at: timestamp(now),
            body: message.body(),
        });
        self.send(message, now);
    }

    fn header(&self, kind: &str, number: u64, time: &str) -> Message {
        Message::new(kind).with(49, SERVER).with(56, &self.client).with(34, number).with(52, time)
    }

    fn write(&mut self, header: Message, body: &str) {
        self.outgoing.extend(header.encode_with(body));
    }

    /// Answers a login. The error is the reason to refuse it.
    pub fn log_in(&mut self, login: &Message, now: u64) -> Result<(), String> {
        let number = login.number(34).ok_or("MsgSeqNum (34) is missing")?;
        let expected = self.numbers.next_in;
        if number < expected {
            return Err(too_low(expected, number));
        }
        let reset = login.is_yes(141);
        let answer = Message::new("A")
            .with(98, 0)
            .with(108, login.get(108).unwrap_or_default())
            .with_some(141, reset.then_some("Y"));
        self.send(answer, now);
        if number > expected {
            self.ask(number, now)
        } else {
            self.numbers.next_in += 1
        }
        Ok(())
    }

    pub fn receive(&mut self, message: &Message, now: u64) -> Step {
        let Some(number) = message.number(34) else {
            return Step::LogOut(Some("MsgSeqNum (34) is missing".into()));
        };
        if message.get(49) != Some(&self.client) || message.get(56) != Some(SERVER) {
            self.reject(message, None, 9, "SenderCompID or TargetCompID is wrong", now);
            return Step::LogOut(Some("SenderCompID or TargetCompID is wrong".into()));
        }
        // A reset that is not about filling a gap counts whatever its own number is.
        if message.kind == "4" && !message.is_yes(123) {
            self.skip_to(message, now);
            return Step::Nothing;
        }
        let expected = self.numbers.next_in;
        if number < expected {
            // The client may repeat messages when it is not sure that they arrived.
            return match message.is_yes(43) {
                true => Step::Nothing,
                false => Step::LogOut(Some(too_low(expected, number))),
            };
        }
        if number == expected {
            self.numbers.next_in += 1;
        } else if message.kind != "5" {
            self.ask(number, now);
            // Two sides that both miss something would wait for each other, so this is answered
            // out of turn.
            if message.kind != "2" {
                return Step::Nothing;
            }
        }
        if let Some(field) = &message.unreadable {
            self.reject(message, None, 0, &format!("\"{field}\" is not a field"), now);
            return Step::Nothing;
        }
        match message.kind.as_str() {
            "0" | "3" => Step::Nothing,
            "1" => {
                self.send(Message::new("0").with_some(112, message.get(112)), now);
                Step::Nothing
            }
            "2" => self.resend(message, now),
            "4" => {
                self.skip_to(message, now);
                Step::Nothing
            }
            "5" => Step::LogOut(None),
            "A" => Step::LogOut(Some("you are already logged in".into())),
            _ => Step::Handle,
        }
    }

    fn ask(&mut self, seen: u64, now: u64) {
        let from = self.numbers.next_in;
        if self.asked_up_to < from {
            self.asked_up_to = seen;
            // 0 means everything from there on.
            self.send(Message::new("2").with(7, from).with(16, 0), now);
        }
    }

    fn skip_to(&mut self, message: &Message, now: u64) {
        match message.number(36) {
            Some(next) if next >= self.numbers.next_in => self.numbers.next_in = next,
            Some(_) => self.reject(message, Some(36), 5, "NewSeqNo (36) goes backwards", now),
            None => self.reject(message, Some(36), 1, "NewSeqNo (36) is missing", now),
        }
    }

    fn resend(&mut self, message: &Message, now: u64) -> Step {
        let last = self.numbers.next_out - 1;
        let (Some(from), Some(to)) = (message.number(7), message.number(16)) else {
            self.reject(message, None, 1, "BeginSeqNo (7) or EndSeqNo (16) is missing", now);
            return Step::Nothing;
        };
        let to = if to == 0 { last } else { to.min(last) };
        if (1..=to).contains(&from) { Step::SendAgain { from, to } } else { Step::Nothing }
    }

    /// Sends old messages again under their old numbers. What is of no use anymore is skipped.
    pub fn send_again(&mut self, messages: Vec<Sent>, from: u64, to: u64, now: u64) {
        let mut next = from;
        for Sent { number, kind, sent_at, body } in messages {
            self.skip(next, number, now);
            let header =
                self.header(&kind, number, &timestamp(now)).with(43, "Y").with(122, sent_at);
            self.write(header, &body);
            next = number + 1;
        }
        self.skip(next, to + 1, now);
    }

    fn skip(&mut self, from: u64, to: u64, now: u64) {
        if from < to {
            let time = timestamp(now);
            let header = self.header("4", from, &time).with(43, "Y").with(122, time);
            self.write(header, &Message::new("4").with(123, "Y").with(36, to).body());
        }
    }

    /// Tells the client that a message could not be understood.
    pub fn reject(
        &mut self,
        message: &Message,
        tag: Option<u32>,
        reason: u32,
        text: &str,
        now: u64,
    ) {
        let reject = Message::new("3")
            .with(45, message.number(34).unwrap_or_default())
            .with_some(371, tag)
            .with(372, &message.kind)
            .with(373, reason)
            .with(58, text);
        self.send_surely(reject, now);
    }
}

fn too_low(expected: u64, number: u64) -> String {
    format!("MsgSeqNum too low, expecting {expected} but received {number}")
}

/// Such as `20270104-09:30:00.000`, in UTC.
pub fn timestamp(millis: u64) -> String {
    let (days, rest) = (millis / 86_400_000, millis % 86_400_000);
    let (year, month, day) = Date::new(1970, 1, 1).add_days(days as i32).parts();
    let (hours, minutes) = (rest / 3_600_000, rest / 60_000 % 60);
    let (seconds, millis) = (rest / 1_000 % 60, rest % 1_000);
    format!("{year:04}{month:02}{day:02}-{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fix::message::Decoder;

    fn session() -> Session {
        Session::new("ME".into(), Numbers { next_in: 1, next_out: 1, reported: 0 })
    }

    fn message(kind: &str, number: u64) -> Message {
        Message::new(kind).with(49, "ME").with(56, SERVER).with(34, number)
    }

    fn sent(session: &mut Session) -> Vec<Message> {
        let mut decoder = Decoder::default();
        decoder.push(&session.take_outgoing().0);
        std::iter::from_fn(|| decoder.next_message().unwrap()).collect()
    }

    #[test]
    fn a_gap_is_asked_for_once_and_nothing_is_handled_out_of_order() {
        let mut session = session();
        assert_eq!(session.receive(&message("D", 1), 0), Step::Handle);
        assert_eq!(session.receive(&message("D", 4), 0), Step::Nothing);
        assert_eq!(session.receive(&message("D", 5), 0), Step::Nothing);
        let asked = sent(&mut session);
        assert_eq!(asked.len(), 1);
        assert_eq!(
            (asked[0].kind.as_str(), asked[0].get(7), asked[0].get(16)),
            ("2", Some("2"), Some("0"))
        );

        // The client skips a heartbeat and repeats the orders.
        let skip = message("4", 2).with(43, "Y").with(123, "Y").with(36, 4);
        assert_eq!(session.receive(&skip, 0), Step::Nothing);
        for number in [4, 5] {
            assert_eq!(session.receive(&message("D", number).with(43, "Y"), 0), Step::Handle);
        }
        // The same again changes nothing, and a new gap is asked for again.
        assert_eq!(session.receive(&message("D", 5).with(43, "Y"), 0), Step::Nothing);
        assert_eq!(session.receive(&message("D", 8), 0), Step::Nothing);
        assert_eq!(sent(&mut session)[0].get(7), Some("6"));
        assert!(matches!(session.receive(&message("D", 5), 0), Step::LogOut(Some(_))));
    }

    #[test]
    fn missed_reports_are_repeated_and_the_rest_is_skipped() {
        let mut session = session();
        session.send(Message::new("0"), 0);
        session.send(Message::new("0"), 0);
        session.send_surely(Message::new("8").with(37, 7), 86_400_000);
        session.send(Message::new("0"), 0);
        let (_, saved) = session.take_outgoing();
        assert_eq!(saved.len(), 1);

        let request = message("2", 1).with(7, 1).with(16, 0);
        assert_eq!(session.receive(&request, 0), Step::SendAgain { from: 1, to: 4 });
        session.send_again(saved, 1, 4, 90_061_001);
        let again = sent(&mut session);
        let summary: Vec<_> =
            again.iter().map(|m| (m.kind.as_str(), m.get(34).unwrap(), m.get(36))).collect();
        assert_eq!(summary, [("4", "1", Some("3")), ("8", "3", None), ("4", "4", Some("5"))]);
        assert_eq!(again[1].get(37), Some("7"));
        assert_eq!(again[1].get(43), Some("Y"));
        assert_eq!(again[1].get(122), Some("19700102-00:00:00.000"));
        assert_eq!(again[1].get(52), Some("19700102-01:01:01.001"));
        assert_eq!(session.numbers.next_out, 5, "repeating uses no new numbers");
    }
}
