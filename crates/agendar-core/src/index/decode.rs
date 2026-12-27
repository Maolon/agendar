use std::cell::RefCell;

use rusqlite::Connection;

use crate::error::{AgendarError, Result};
use crate::model::{Event, EventId, Sha256, SourcePath, canonical_json, parse_event};

pub const DECODER_VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+w16");

const MAX_SEQ: u64 = 9_007_199_254_740_991;

pub const META_DECODER_VERSION: &str = "decoder_version";
pub const META_DECODER_GENERATION: &str = "decoder_generation";

pub fn decoder_version() -> String {
    OLDER.with(|older| {
        older
            .borrow()
            .as_ref()
            .map_or_else(|| DECODER_VERSION.to_owned(), |older| older.version.clone())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placeholder {
    pub id: EventId,
    pub digest: Sha256,
    pub writer: String,
    pub seq: u64,
    pub ts: String,
    pub project: String,
    pub kind: String,
    pub json: String,
}

pub(crate) enum LineOutcome {
    Event(Box<Event>),
    Deferred(Box<Placeholder>),
    Rejected(AgendarError),
}

pub(crate) fn decode_line_bytes(bytes: &[u8], source: &SourcePath) -> LineOutcome {
    match decode_event(bytes, source) {
        Ok(event) => LineOutcome::Event(Box::new(event)),
        Err(error) if curable(&error) => match placeholder(bytes) {
            Some(placeholder) => LineOutcome::Deferred(Box::new(placeholder)),
            None => LineOutcome::Rejected(error),
        },
        Err(error) => LineOutcome::Rejected(error),
    }
}

pub(crate) fn decode_event(bytes: &[u8], source: &SourcePath) -> Result<Event> {
    let event = parse_event(bytes, source)?;
    OLDER.with(|older| match older.borrow().as_ref() {
        Some(older) => older.check(&event, bytes).map(|()| event),
        None => Ok(event),
    })
}

fn curable(error: &AgendarError) -> bool {
    match error.detail() {
        Some(
            "unknown_kind"
            | "unknown_field"
            | "unsupported_version"
            | "object_shape_required"
            | "unknown_glyph"
            | "unknown_icon",
        ) => true,
        Some("invalid_body" | "invalid_refs") => {
            let message = error.message();
            message.contains("unknown field `") || message.contains("unknown variant `")
        }
        _ => false,
    }
}

fn placeholder(bytes: &[u8]) -> Option<Placeholder> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let object = value.as_object()?;
    let field = |key: &str| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let id = EventId::parse(object.get("id")?.as_str()?).ok()?;
    let seq = object
        .get("seq")?
        .as_u64()
        .filter(|seq| (1..=MAX_SEQ).contains(seq))?;
    let json = canonical_json(&value);
    Some(Placeholder {
        id,
        digest: Sha256::from_bytes(json.as_bytes()),
        writer: field("writer")?,
        seq,
        ts: field("ts")?,
        project: field("project")?,
        kind: field("kind")?,
        json,
    })
}

pub(crate) fn envelope_id(bytes: &[u8]) -> Option<EventId> {
    let value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    EventId::parse(value.get("id")?.as_str()?).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Redecode {
    Current,
    Stored,
    Legacy,
}

pub(crate) fn redecode_due(connection: &Connection) -> Result<Redecode> {
    let version = crate::index::meta(connection, META_DECODER_VERSION)?;
    let stamped = crate::index::meta(connection, META_DECODER_GENERATION)?;
    let generation = crate::index::meta(connection, "generation")?;
    Ok(match version {
        None => Redecode::Legacy,
        Some(_) if stamped != generation => Redecode::Legacy,
        Some(version) if version != decoder_version() => Redecode::Stored,
        Some(_) => Redecode::Current,
    })
}

pub(crate) fn current_cursor(connection: &Connection) -> Result<Option<Sha256>> {
    if redecode_due(connection)? != Redecode::Current {
        return Ok(None);
    }
    Ok(crate::index::meta(connection, "source_digest")?
        .and_then(|value| Sha256::parse(&value).ok()))
}

thread_local! {
    static OLDER: RefCell<Option<OlderReader>> = const { RefCell::new(None) };
}

#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct OlderReader {
    pub version: String,
    pub unknown_kinds: Vec<String>,
    pub unknown_body_fields: Vec<(String, String)>,
    pub rejected_kinds: Vec<String>,
    pub unknown_artifact_kinds: Vec<String>,
}

impl OlderReader {
    fn check(&self, event: &Event, bytes: &[u8]) -> Result<()> {
        let kind = event.kind();
        if self.unknown_kinds.iter().any(|known| known == kind) {
            return Err(AgendarError::validation_at(
                "/kind",
                "unknown_kind",
                format!("Unknown event kind `{kind}`."),
            ));
        }
        if self.rejected_kinds.iter().any(|rejected| rejected == kind) {
            return Err(AgendarError::validation_at(
                "/body",
                "older_rule",
                format!("{kind} fails a rule of the older version."),
            ));
        }
        let value = serde_json::from_slice::<serde_json::Value>(bytes).unwrap_or_default();
        let artifact_kinds = value["body"]["artifacts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|artifact| artifact["kind"].as_str());
        for artifact_kind in artifact_kinds {
            if self
                .unknown_artifact_kinds
                .iter()
                .any(|unknown| unknown == artifact_kind)
            {
                return Err(AgendarError::validation_at(
                    "/body",
                    "invalid_body",
                    format!("Invalid {kind} body: unknown variant `{artifact_kind}`."),
                ));
            }
        }
        for (field_kind, field) in &self.unknown_body_fields {
            if field_kind == kind && value["body"].get(field).is_some() {
                return Err(AgendarError::validation_at(
                    "/body",
                    "invalid_body",
                    format!("Invalid {kind} body: unknown field `{field}`."),
                ));
            }
        }
        Ok(())
    }
}

#[doc(hidden)]
pub struct OlderReaderGuard(());

impl Drop for OlderReaderGuard {
    fn drop(&mut self) {
        OLDER.with(|older| older.borrow_mut().take());
    }
}

#[doc(hidden)]
pub fn simulate_older_reader(reader: OlderReader) -> OlderReaderGuard {
    OLDER.with(|older| *older.borrow_mut() = Some(reader));
    OlderReaderGuard(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curable_line_without_an_envelope_is_not_kept() {
        assert!(placeholder(b"{\"kind\":\"x\"}\n").is_none());
        let kept = placeholder(
            b"{\"v\":1,\"id\":\"00000000000000000000000001\",\"seq\":3,\"writer\":\"w\",\"ts\":\"t\",\"project\":\"p\",\"kind\":\"k\"}\r\n",
        )
        .expect("an envelope is kept");
        assert_eq!(kept.seq, 3);
        assert_eq!(kept.digest, Sha256::from_bytes(kept.json.as_bytes()));
    }

    #[test]
    fn unknown_kind_and_field_are_curable() {
        let unknown_kind = AgendarError::validation_at("/kind", "unknown_kind", "x");
        assert!(curable(&unknown_kind));
        let field = AgendarError::validation_at(
            "/body",
            "invalid_body",
            "Invalid plan.feature body: unknown field `owner`, expected one of `title`",
        );
        assert!(curable(&field));
        let variant = AgendarError::validation_at(
            "/body",
            "invalid_body",
            "Invalid work.progress body: unknown variant `parked`, expected `planned`",
        );
        assert!(curable(&variant));
        let semantic = AgendarError::validation_at("/body", "invalid_body", "title too long");
        assert!(!curable(&semantic));
        let json = AgendarError::validation_at("/", "invalid_json", "unknown field `x`");
        assert!(!curable(&json));
    }
}
