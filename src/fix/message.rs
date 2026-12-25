//! The text format of FIX: `tag=value` fields, each closed by a special character (code 1).
//!
//! Every message starts with its version (8), length (9) and type (35), and ends with a checksum
//! (10): the sum of all bytes before it, modulo 256.

use std::fmt;

const END: char = '\u{1}';
const START: &[u8] = b"8=FIX.4.4\x019=";
/// The checksum field, such as `10=123` and its end.
const TRAILER: usize = 7;
const MAX_LENGTH: usize = 65_536;

/// The type and the fields of a message, without the version, length and checksum.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: String,
    fields: Vec<(u32, String)>,
    /// A field that is not a number and a value.
    pub unreadable: Option<String>,
}

impl Message {
    pub fn new(kind: &str) -> Message {
        Message { kind: kind.to_owned(), ..Message::default() }
    }

    pub fn with(mut self, tag: u32, value: impl fmt::Display) -> Message {
        // The end character inside a value would break the message.
        self.fields.push((tag, value.to_string().replace(END, " ")));
        self
    }

    pub fn with_some(self, tag: u32, value: Option<impl fmt::Display>) -> Message {
        match value {
            Some(value) => self.with(tag, value),
            None => self,
        }
    }

    pub fn get(&self, tag: u32) -> Option<&str> {
        self.all(tag).next()
    }

    /// Every value of a field that is repeated, as in a list of symbols.
    pub fn all(&self, tag: u32) -> impl Iterator<Item = &str> {
        self.fields.iter().filter(move |field| field.0 == tag).map(|field| field.1.as_str())
    }

    pub fn number(&self, tag: u32) -> Option<u64> {
        self.get(tag)?.parse().ok()
    }

    pub fn is_yes(&self, tag: u32) -> bool {
        self.get(tag) == Some("Y")
    }

    /// The fields as text, without the type.
    pub fn body(&self) -> String {
        self.fields.iter().map(|(tag, value)| format!("{tag}={value}{END}")).collect()
    }

    pub fn encode(&self) -> Vec<u8> {
        self.encode_with("")
    }

    /// Adds fields that were turned into text before, by `body`.
    pub fn encode_with(&self, more: &str) -> Vec<u8> {
        let content = format!("35={}{END}{}{more}", self.kind, self.body());
        let mut text = format!("8=FIX.4.4{END}9={}{END}{content}", content.len());
        let sum = checksum(text.as_bytes());
        text.push_str(&format!("10={sum:03}{END}"));
        text.into_bytes()
    }

    fn read(content: &[u8]) -> Message {
        let mut message = Message::default();
        for text in String::from_utf8_lossy(content).split_terminator(END) {
            let field =
                text.split_once('=').and_then(|(tag, value)| Some((tag.parse().ok()?, value)));
            match field {
                Some((35, kind)) if message.kind.is_empty() => message.kind = kind.to_owned(),
                Some((tag, value)) if !value.is_empty() => {
                    message.fields.push((tag, value.to_owned()));
                }
                _ => message.unreadable = Some(text.to_owned()),
            }
        }
        message
    }
}

/// With `|` between the fields, which is how people usually write FIX down.
impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "35={}|{}", self.kind, self.body().replace(END, "|"))
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, byte| sum.wrapping_add(*byte))
}

/// What arrived is not FIX 4.4, or a length is wrong, so there is no telling where the next message
/// starts.
#[derive(Debug, PartialEq)]
pub struct NotFix;

/// Cuts a stream of bytes into messages.
#[derive(Default)]
pub struct Decoder {
    buffer: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next message, once all of it has arrived. A message with a wrong checksum was damaged on
    /// the way. It is dropped, and the gap in the numbering makes the other side send it again.
    pub fn next_message(&mut self) -> Result<Option<Message>, NotFix> {
        loop {
            let known = self.buffer.len().min(START.len());
            if self.buffer[..known] != START[..known] {
                return Err(NotFix);
            }
            let rest = &self.buffer[known..];
            let Some(digits) = rest.iter().position(|byte| *byte == END as u8) else {
                return if rest.len() > 6 { Err(NotFix) } else { Ok(None) };
            };
            let length: usize = std::str::from_utf8(&rest[..digits])
                .ok()
                .and_then(|text| text.parse().ok())
                .filter(|length| (5..=MAX_LENGTH).contains(length))
                .ok_or(NotFix)?;
            let start = known + digits + 1;
            let end = start + length;
            if self.buffer.len() < end + TRAILER {
                return Ok(None);
            }
            let message: Vec<u8> = self.buffer.drain(..end + TRAILER).collect();
            let trailer = &message[end..];
            if message[end - 1] != END as u8 || !trailer.starts_with(b"10=") {
                return Err(NotFix);
            }
            if trailer == format!("10={:03}{END}", checksum(&message[..end])).as_bytes() {
                return Ok(Some(Message::read(&message[start..end])));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Result<Option<Message>, NotFix> {
        let mut decoder = Decoder::default();
        decoder.push(bytes);
        decoder.next_message()
    }

    #[test]
    fn a_message_is_written_with_its_length_and_checksum() {
        let message = Message::new("0").with(49, "A").with(56, "B").with(34, 12);
        let text = "8=FIX.4.4|9=21|35=0|49=A|56=B|34=12|10=";
        let bytes = message.encode();
        let sum: u32 = text[..text.len() - 3].replace('|', "\u{1}").bytes().map(u32::from).sum();
        assert_eq!(bytes, format!("{text}{:03}|", sum % 256).replace('|', "\u{1}").into_bytes());
        assert_eq!(decode(&bytes), Ok(Some(message)));
    }

    #[test]
    fn messages_can_arrive_in_any_pieces() {
        let messages = [Message::new("D").with(55, "NOVA").with(58, "a=b"), Message::new("0")];
        let bytes: Vec<u8> = messages.iter().flat_map(Message::encode).collect();
        for size in [1, 2, 7, bytes.len()] {
            let mut decoder = Decoder::default();
            let mut seen = Vec::new();
            for piece in bytes.chunks(size) {
                decoder.push(piece);
                while let Some(message) = decoder.next_message().unwrap() {
                    seen.push(message);
                }
            }
            assert_eq!(seen, messages);
        }
    }

    #[test]
    fn damaged_messages_are_dropped_and_other_text_is_refused() {
        let mut damaged = Message::new("D").with(55, "NOVA").encode();
        let place = damaged.iter().position(|byte| *byte == b'N').unwrap();
        damaged[place] = b'M';
        let good = Message::new("0").with(34, 2);
        damaged.extend(good.encode());
        assert_eq!(decode(&damaged), Ok(Some(good)));

        for text in ["GET / HTTP/1.1\r\n", "8=FIX.4.2\u{1}9=5\u{1}", "8=FIX.4.4\u{1}9=-1\u{1}"] {
            assert_eq!(decode(text.as_bytes()), Err(NotFix), "{text}");
        }
        for text in [
            "8=FIX.4.4\u{1}9=99999999",
            "8=FIX.4.4\u{1}9=0\u{1}10=000\u{1}",
            "8=FIX.4.4\u{1}9=5\u{1}35=0\u{1}10=0000000",
        ] {
            assert_eq!(decode(text.as_bytes()), Err(NotFix), "{text}");
        }
        assert_eq!(decode(b"8=FIX.4.4\x019=5"), Ok(None));
    }

    #[test]
    fn a_value_cannot_smuggle_in_another_field() {
        let message = Message::new("8").with(58, "x\u{1}39=2");
        assert_eq!(decode(&message.encode()).unwrap().unwrap().get(39), None);
    }
}
