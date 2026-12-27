#![forbid(unsafe_code)]

use std::collections::VecDeque;

use serde::Serialize;

use crate::runtime::presence::{Observation, PresenceState};

pub const MAX_SEQUENCE_BYTES: usize = 4096;

pub const PROBE_REPLY: &str = "\x1b]7501;?\x1b\\";

pub const MAX_RECORDS: usize = 256;

const PREFIX: &[u8] = b"7501;";
const MAX_KEY_BYTES: usize = 16;
const MAX_ID_BYTES: usize = 128;
const MAX_ID_SEGMENTS: usize = 8;
const MAX_SEGMENT_BYTES: usize = 32;
const MAX_MSG_ENCODED: usize = 2732;
const MAX_MSG_DECODED: usize = 2048;
const MAX_TITLE_ENCODED: usize = 256;
const MAX_TITLE_DECODED: usize = 192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Osc7501BlockKind {
    Permission,
    Question,
    Auth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Osc7501State {
    Idle,
    Working,
    Blocked { kind: Option<Osc7501BlockKind> },
    Done,
    Error,
    Clear,
}

impl Osc7501State {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked { .. } => "blocked",
            Self::Done => "done",
            Self::Error => "error",
            Self::Clear => "clear",
        }
    }

    const fn priority(self) -> u8 {
        match self {
            Self::Blocked { .. } => 5,
            Self::Working => 4,
            Self::Error => 3,
            Self::Done => 2,
            Self::Idle => 1,
            Self::Clear => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Osc7501Status {
    pub state: Osc7501State,
    pub id: String,
    pub app: Option<String>,
    pub progress: Option<u8>,
    pub title: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc7501Event {
    Query,
    Status(Osc7501Status),
}

impl Osc7501Status {
    pub fn to_observation(&self) -> Option<Observation> {
        Some(match self.state {
            Osc7501State::Working => Observation::State(PresenceState::Working),
            Osc7501State::Blocked { .. } => Observation::State(PresenceState::Permission),
            Osc7501State::Idle | Osc7501State::Done | Osc7501State::Error => {
                Observation::State(PresenceState::Waiting)
            }
            Osc7501State::Clear if self.id.is_empty() => Observation::Ended,
            Osc7501State::Clear => return None,
        })
    }
}

impl Osc7501Event {
    pub fn to_observation(&self) -> Option<Observation> {
        match self {
            Self::Query => None,
            Self::Status(status) => status.to_observation(),
        }
    }
}

pub fn parse_osc7501_payload(payload: &str) -> Option<Osc7501Event> {
    let mut bytes = payload.as_bytes();
    if bytes.len() > MAX_SEQUENCE_BYTES {
        return None;
    }
    if let Some(rest) = bytes.strip_prefix(b"\x1b]") {
        bytes = rest
            .strip_suffix(b"\x1b\\")
            .or_else(|| rest.strip_suffix(b"\x07"))?;
    }
    let bytes = bytes.strip_prefix(PREFIX).unwrap_or(bytes);
    parse_params(bytes)
}

fn parse_params(params: &[u8]) -> Option<Osc7501Event> {
    if params == b"?" {
        return Some(Osc7501Event::Query);
    }
    parse_status(params).map(Osc7501Event::Status)
}

fn segment(value: &str) -> bool {
    (1..=MAX_SEGMENT_BYTES).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte))
}

fn valid_id(value: &str) -> bool {
    value.split('/').count() <= MAX_ID_SEGMENTS && value.split('/').all(segment)
}

fn text(value: &str, encoded_limit: usize, decoded_limit: usize) -> Option<String> {
    if value.len() > encoded_limit {
        return None;
    }
    let decoded = decode_base64(value.as_bytes())?;
    if decoded.len() > decoded_limit {
        return None;
    }
    let decoded = String::from_utf8(decoded).ok()?;
    (!decoded.chars().any(char::is_control)).then_some(decoded)
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let data = match input.iter().position(|byte| *byte == b'=') {
        Some(at) => {
            let padding = &input[at..];
            if !input.len().is_multiple_of(4)
                || padding.len() > 2
                || padding.iter().any(|b| *b != b'=')
            {
                return None;
            }
            &input[..at]
        }
        None => input,
    };
    if data.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &byte in data {
        let sextet = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(sextet);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    (buffer & ((1 << bits) - 1) == 0).then_some(out)
}

fn parse_status(params: &[u8]) -> Option<Osc7501Status> {
    let mut status = Osc7501Status {
        state: Osc7501State::Clear,
        id: String::new(),
        app: None,
        progress: None,
        title: None,
        message: None,
    };
    let mut state = None;
    let mut kind = None;
    for pair in params.split(|byte| *byte == b':') {
        let Some(equals) = pair.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let key = pair[..equals].trim_ascii();
        let value = pair[equals + 1..].trim_ascii();
        if key.len() > MAX_KEY_BYTES
            || (key == b"msg" && value.len() > MAX_MSG_ENCODED)
            || (key == b"title" && value.len() > MAX_TITLE_ENCODED)
            || (key == b"app" && value.len() > MAX_SEGMENT_BYTES)
            || (key == b"id" && value.len() > MAX_ID_BYTES)
        {
            return None;
        }
        if key == b"id" && std::str::from_utf8(value).is_err() {
            return None;
        }
        let (Ok(key), Ok(value)) = (std::str::from_utf8(key), std::str::from_utf8(value)) else {
            continue;
        };
        if key == "id" && !valid_id(value) {
            return None;
        }
        if key.is_empty()
            || !key.bytes().all(|byte| byte.is_ascii_lowercase())
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.,+/=-".contains(&byte))
        {
            continue;
        }
        match key {
            "state" => {
                state = match value {
                    "idle" => Some(Osc7501State::Idle),
                    "working" => Some(Osc7501State::Working),
                    "blocked" => Some(Osc7501State::Blocked { kind: None }),
                    "done" => Some(Osc7501State::Done),
                    "error" => Some(Osc7501State::Error),
                    "clear" => Some(Osc7501State::Clear),
                    _ => None,
                }
            }
            "id" => status.id = value.to_owned(),
            "kind" => {
                kind = match value {
                    "permission" => Some(Osc7501BlockKind::Permission),
                    "question" => Some(Osc7501BlockKind::Question),
                    "auth" => Some(Osc7501BlockKind::Auth),
                    _ => None,
                }
            }
            "progress" => {
                status.progress = value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit())
                    .then(|| value.parse::<u8>().ok())
                    .flatten()
                    .filter(|progress| *progress <= 100);
            }
            "app" => status.app = segment(value).then(|| value.to_owned()),
            "msg" => status.message = Some(text(value, MAX_MSG_ENCODED, MAX_MSG_DECODED)?),
            "title" => status.title = Some(text(value, MAX_TITLE_ENCODED, MAX_TITLE_DECODED)?),
            _ => {}
        }
    }
    status.state = match state? {
        Osc7501State::Blocked { .. } => Osc7501State::Blocked { kind },
        other => other,
    };
    if !matches!(
        status.state,
        Osc7501State::Working | Osc7501State::Blocked { .. }
    ) {
        status.progress = None;
    }
    Some(status)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
    String,
    StringEscape,
}

#[derive(Debug, Default)]
pub struct Osc7501StreamParser {
    mode: Mode,
    payload: Vec<u8>,
    length: usize,
    rejected: bool,
}

impl Osc7501StreamParser {
    pub fn new() -> Self {
        Self::default()
    }

    fn candidate(&self) -> bool {
        if self.rejected || self.length > MAX_SEQUENCE_BYTES {
            return false;
        }
        if self.payload.len() <= PREFIX.len() {
            PREFIX.starts_with(&self.payload)
        } else {
            self.payload.starts_with(PREFIX)
        }
    }

    fn start_osc(&mut self) -> Mode {
        self.payload.clear();
        self.length = 2;
        self.rejected = false;
        Mode::Osc
    }

    fn finish(&mut self) -> Option<Osc7501Event> {
        let event = if !self.rejected && self.length <= MAX_SEQUENCE_BYTES {
            self.payload.strip_prefix(PREFIX).and_then(parse_params)
        } else {
            None
        };
        self.payload.clear();
        event
    }

    fn after_escape(&mut self, byte: u8) -> Mode {
        match byte {
            b']' => self.start_osc(),
            b'P' | b'X' | b'^' | b'_' => Mode::String,
            0x1b => Mode::Escape,
            _ => Mode::Ground,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Osc7501Event> {
        let mut events = Vec::new();
        for &byte in bytes {
            self.mode = match self.mode {
                Mode::Ground => {
                    if byte == 0x1b {
                        Mode::Escape
                    } else {
                        Mode::Ground
                    }
                }
                Mode::Escape => self.after_escape(byte),
                Mode::Osc | Mode::OscEscape => {
                    self.length = (self.length + 1).min(MAX_SEQUENCE_BYTES + 1);
                    let escaped = self.mode == Mode::OscEscape;
                    match byte {
                        b'\\' if escaped => {
                            events.extend(self.finish());
                            Mode::Ground
                        }
                        0x07 if !escaped => {
                            events.extend(self.finish());
                            Mode::Ground
                        }
                        0x18 | 0x1a => {
                            self.payload.clear();
                            Mode::Ground
                        }
                        0x1b if !escaped => Mode::OscEscape,
                        _ if escaped => {
                            self.payload.clear();
                            self.after_escape(byte)
                        }
                        _ => {
                            if self.candidate() {
                                self.payload.push(byte);
                            }
                            if !self.rejected && !self.candidate() {
                                self.rejected = true;
                                self.payload.clear();
                            }
                            Mode::Osc
                        }
                    }
                }
                Mode::String | Mode::StringEscape => match byte {
                    b'\\' if self.mode == Mode::StringEscape => Mode::Ground,
                    0x18 | 0x1a => Mode::Ground,
                    0x1b => Mode::StringEscape,
                    _ => Mode::String,
                },
            };
        }
        events
    }
}

#[derive(Debug, Clone, Default)]
pub struct Osc7501Records {
    records: VecDeque<Osc7501Status>,
}

impl Osc7501Records {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, status: &Osc7501Status) {
        if status.state == Osc7501State::Clear {
            let prefix = format!("{}/", status.id);
            self.records.retain(|entry| {
                !status.id.is_empty() && entry.id != status.id && !entry.id.starts_with(&prefix)
            });
            return;
        }
        self.records.retain(|entry| entry.id != status.id);
        if self.records.len() == MAX_RECORDS {
            self.records.pop_front();
        }
        self.records.push_back(status.clone());
    }

    pub fn current(&self) -> Option<&Osc7501Status> {
        self.records
            .iter()
            .enumerate()
            .max_by_key(|(index, entry)| (entry.state.priority(), *index))
            .map(|(_, entry)| entry)
    }

    pub fn observation(&self) -> Observation {
        self.current()
            .and_then(Osc7501Status::to_observation)
            .unwrap_or(Observation::Ended)
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(payload: &str) -> Osc7501Status {
        match parse_osc7501_payload(payload) {
            Some(Osc7501Event::Status(status)) => status,
            other => panic!("{payload}: {other:?}"),
        }
    }

    fn states(events: &[Osc7501Event]) -> Vec<&'static str> {
        events
            .iter()
            .map(|event| match event {
                Osc7501Event::Query => "?",
                Osc7501Event::Status(status) => status.state.as_str(),
            })
            .collect()
    }

    const REAL: &[&str] = &[
        "\x1b]7501;state=idle:app=claude-code\x1b\\",
        "\x1b]7501;state=working:app=claude-code\x1b\\",
        "\x1b]7501;state=blocked:kind=permission:app=claude-code\x1b\\",
        "\x1b]7501;id=bg-1:app=claude-code:state=working\x1b\\",
        "\x1b]7501;state=clear:id=bg-1\x1b\\",
        "\x1b]7501;state=blocked:app=codex:kind=question\x1b\\",
        "\x1b]7501;state=done:app=codex\x1b\\",
        "\x1b]7501;state=error:app=codex\x1b\\",
        "\x1b]7501;state=working:app=agy\x07",
        "\x1b]7501;state=working:progress=50:app=agy\x07",
        "\x1b]7501;state=blocked:kind=permission:app=agy:msg=U2FtcGxlIGFwcHJvdmFs\x07",
        "\x1b]7501;state=error:app=agy:msg=c2FtcGxlIGZhaWx1cmU\x07",
        "\x1b]7501;state=working:msg=Q29tcGFjdGluZyBjb250ZXh0:app=pi\x1b\\",
        "\x1b]7501;state=blocked:kind=question:app=pi\x1b\\",
        "\x1b]7501;state=clear\x1b\\",
        "\x1b]7501;state=working:app=grok:msg=V2FpdGluZyBmb3IgcmVzcG9uc2XigKY\x1b\\",
        "\x1b]7501;state=done:app=grok:msg=VHVybiBjb21wbGV0ZSBpbiAyLjVzLg\x1b\\",
        "\x1b]7501;id=ses_111111111111:app=opencode:state=working\x1b\\",
        "\x1b]7501;state=working:app=opencode:title=U2FtcGxlIHR1cm4\x1b\\",
        "\x1b]7501;state=blocked:app=opencode:msg=MiBzZXNzaW9ucyBuZWVkIGlucHV0\x1b\\",
    ];

    #[test]
    fn real_world_sequences_parse_whole_and_from_the_stream() {
        for sequence in REAL {
            let one = parse_osc7501_payload(sequence).unwrap_or_else(|| panic!("{sequence:?}"));
            let streamed = Osc7501StreamParser::new().feed(sequence.as_bytes());
            assert_eq!(streamed, vec![one], "{sequence:?}");
        }
        let agy = status(REAL[11]);
        assert_eq!(agy.state, Osc7501State::Error);
        assert_eq!(agy.app.as_deref(), Some("agy"));
        assert_eq!(agy.message.as_deref(), Some("sample failure"));
        let blocked = status(REAL[10]);
        assert_eq!(
            blocked.state,
            Osc7501State::Blocked {
                kind: Some(Osc7501BlockKind::Permission)
            }
        );
        assert_eq!(blocked.message.as_deref(), Some("Sample approval"));
        assert_eq!(status(REAL[9]).progress, Some(50));
        assert_eq!(status(REAL[3]).id, "bg-1");
        assert_eq!(
            status(REAL[15]).message.as_deref(),
            Some("Waiting for response\u{2026}")
        );
        assert_eq!(status(REAL[18]).title.as_deref(), Some("Sample turn"));
        assert_eq!(
            parse_osc7501_payload("state=done:app=pi"),
            parse_osc7501_payload("7501;state=done:app=pi")
        );
        assert_eq!(
            parse_osc7501_payload("\x1b]7501;?\x07"),
            Some(Osc7501Event::Query)
        );
        assert_eq!(parse_osc7501_payload("?"), Some(Osc7501Event::Query));
    }

    #[test]
    fn every_split_and_both_terminators_yield_one_event() {
        for terminator in ["\x07", "\x1b\\"] {
            for params in ["?", "state=blocked:kind=question:app=pi:msg=SGVsbG8"] {
                let bytes = format!("before\x1b]7501;{params}{terminator}after");
                let bytes = bytes.as_bytes();
                for split in 0..=bytes.len() {
                    let mut parser = Osc7501StreamParser::new();
                    let mut events = parser.feed(&bytes[..split]);
                    events.extend(parser.feed(&bytes[split..]));
                    assert_eq!(events.len(), 1, "{params} split at {split}");
                }
                let mut parser = Osc7501StreamParser::new();
                let events: Vec<_> = bytes
                    .iter()
                    .flat_map(|byte| parser.feed(std::slice::from_ref(byte)))
                    .collect();
                assert_eq!(events.len(), 1, "one byte at a time");
                if let Osc7501Event::Status(status) = &events[0] {
                    assert_eq!(status.message.as_deref(), Some("Hello"));
                    assert_eq!(
                        status.state,
                        Osc7501State::Blocked {
                            kind: Some(Osc7501BlockKind::Question)
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn other_escapes_and_aborted_sequences_are_ignored() {
        let mut parser = Osc7501StreamParser::new();
        let noise = [
            &b"\x1b[31mred\x1b[0m"[..],
            b"\x1b]0;window title\x07",
            b"\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\",
            b"\x1b]133;A\x07",
            b"\x1b]75010;state=working\x07",
            b"\x1bP7501;state=working\x1b\\",
            b"\x1b_\x1b]7501;state=working\x07\x1b\\",
            b"\x1b]7501;state=working\x18",
            b"\x1b]7501;state=working\x1a",
            b"\x1b]7501;state=working\x1bX\x1b\\",
            b"\xff\xfe\x1b]7501;state=working:app=\xff\x07",
        ]
        .concat();
        let events = parser.feed(&noise);
        assert_eq!(states(&events), vec!["working"]);
        let events = parser.feed(b"\x1b]7501;state=working\x1b\x5d7501;state=done\x07");
        assert_eq!(states(&events), vec!["done"]);
        let events = parser.feed(b"a\x1b]7501;state=idle\x07b\x1b]7501;state=working\x1b\\c");
        assert_eq!(states(&events), vec!["idle", "working"]);
    }

    #[test]
    fn overlong_and_unterminated_sequences_stay_bounded() {
        let mut parser = Osc7501StreamParser::new();
        let mut long = b"\x1b]7501;state=working:pad=".to_vec();
        long.extend(std::iter::repeat_n(b'a', MAX_SEQUENCE_BYTES));
        long.push(0x07);
        assert!(parser.feed(&long).is_empty());
        assert!(parser.payload.len() <= MAX_SEQUENCE_BYTES);
        let mut other = b"\x1b]52;c;".to_vec();
        other.extend(std::iter::repeat_n(b'A', 1 << 20));
        assert!(parser.feed(&other).is_empty());
        assert!(parser.payload.is_empty());
        assert_eq!(
            states(&parser.feed(b"\x18\x1b]7501;state=idle\x07")),
            vec!["idle"]
        );
        let fits = |pad: usize| {
            let head = "\x1b]7501;state=working:pad=";
            format!("{head}{}\x07", "a".repeat(pad))
        };
        let exact = MAX_SEQUENCE_BYTES - fits(0).len();
        assert_eq!(parser.feed(fits(exact).as_bytes()).len(), 1);
        assert!(parser.feed(fits(exact + 1).as_bytes()).is_empty());
        assert!(parse_osc7501_payload(&"a".repeat(MAX_SEQUENCE_BYTES + 1)).is_none());
    }

    #[test]
    fn grammar_skips_bad_pairs_and_unknown_keys_and_last_value_wins() {
        let parsed = status(
            "bad:=x:bad-key=x:nope=$:future=yes: state = working :state=blocked:kind=future:progress=101:app=bad/name:msg=SGk=",
        );
        assert_eq!(parsed.state, Osc7501State::Blocked { kind: None });
        assert_eq!(parsed.progress, None);
        assert_eq!(parsed.app, None);
        assert_eq!(parsed.message.as_deref(), Some("Hi"));
        let done = status("state=done:kind=auth:progress=40");
        assert_eq!(done.state, Osc7501State::Done);
        assert_eq!(done.progress, None);
        assert_eq!(
            status("state=blocked:kind=auth:progress=40").state,
            Osc7501State::Blocked {
                kind: Some(Osc7501BlockKind::Auth)
            }
        );
        for rejected in [
            "",
            "app=test",
            "state=future",
            "state=working:state=future",
            "state=working:id=",
            "state=working:id=a!",
            "state=working:id=/a",
            "state=working:id=a//b",
            "state=working:id=a/b/c/d/e/f/g/h/i",
            "state=working:msg=-_-_",
            "state=working:msg=SGVsbG8K",
            "state=working:msg=SGl=",
            "state=working:keyistoolongforthelimit=x",
        ] {
            assert!(parse_osc7501_payload(rejected).is_none(), "{rejected}");
        }
        assert!(parse_osc7501_payload("state=working:msg=SGk").is_some());
        assert_eq!(status("state=working:msg=!!!!").message, None);
        assert!(parse_osc7501_payload("state=working:title=SGk=").is_some());
        let long_title = format!("state=working:title={}", "QUFB".repeat(65));
        assert!(parse_osc7501_payload(&long_title).is_none());
    }

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(decode_base64(b"").as_deref(), Some(&b""[..]));
        assert_eq!(decode_base64(b"TQ==").as_deref(), Some(&b"M"[..]));
        assert_eq!(decode_base64(b"TQ").as_deref(), Some(&b"M"[..]));
        assert_eq!(decode_base64(b"TWE=").as_deref(), Some(&b"Ma"[..]));
        assert_eq!(decode_base64(b"TWFu").as_deref(), Some(&b"Man"[..]));
        assert_eq!(
            decode_base64(b"+/+/").as_deref(),
            Some(&[0xfb, 0xff, 0xbf][..])
        );
        for bad in [&b"T"[..], b"TQ=", b"T===", b"TQ==TQ==", b"TR==", b"TW-u"] {
            assert!(decode_base64(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn reports_map_to_presence_and_records_reduce_like_runner() {
        let working = Observation::State(PresenceState::Working);
        let waiting = Observation::State(PresenceState::Waiting);
        let permission = Observation::State(PresenceState::Permission);
        for (payload, expected) in [
            ("state=working", Some(working.clone())),
            ("state=blocked:kind=permission", Some(permission.clone())),
            ("state=blocked:kind=question", Some(permission.clone())),
            ("state=blocked:kind=auth", Some(permission.clone())),
            ("state=blocked", Some(permission.clone())),
            ("state=idle", Some(waiting.clone())),
            ("state=done", Some(waiting.clone())),
            ("state=error", Some(waiting.clone())),
            ("state=clear", Some(Observation::Ended)),
            ("state=clear:id=bg-1", None),
        ] {
            let event = parse_osc7501_payload(payload).expect(payload);
            assert_eq!(event.to_observation(), expected, "{payload}");
        }
        assert_eq!(Osc7501Event::Query.to_observation(), None);

        let mut records = Osc7501Records::new();
        records.apply(&status("state=idle:app=claude-code"));
        assert_eq!(records.observation(), waiting);
        records.apply(&status("id=bg-1:app=claude-code:state=working"));
        assert_eq!(records.observation(), working);
        records.apply(&status("id=bg-1/sub:state=blocked:kind=permission"));
        assert_eq!(records.observation(), permission);
        records.apply(&status("state=clear:id=bg-1"));
        assert_eq!(records.observation(), waiting);
        records.apply(&status("id=a:state=done"));
        assert_eq!(records.current().map(|entry| entry.id.as_str()), Some("a"));
        records.apply(&status("state=clear"));
        assert!(records.is_empty());
        assert_eq!(records.observation(), Observation::Ended);
        for index in 0..=MAX_RECORDS {
            records.apply(&status(&format!("id=r{index}:state=idle")));
        }
        assert_eq!(records.records.len(), MAX_RECORDS);
    }
}
