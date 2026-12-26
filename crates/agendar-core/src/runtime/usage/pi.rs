use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;

use super::cache::{self, Cursor};
use super::{Counts, Hints, JsonlChunk, Record, Sink, files_with, modified_ms, subdirs};

pub const HARNESS: &str = "pi";

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "parentSession")]
    parent_session: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    role: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    input: Option<u64>,
    cache_write: Option<u64>,
    cache_read: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct Header {
    session: Option<String>,
    cwd: Option<String>,
    parent: Option<String>,
}

pub(crate) fn scan(dir: &Path, sink: &mut Sink<'_>) {
    for folder in subdirs(dir) {
        for path in files_with(&folder, "jsonl") {
            scan_file(&path, sink);
        }
    }
}

fn scan_file(path: &Path, sink: &mut Sink<'_>) {
    let Some(modified) = modified_ms(path) else {
        return;
    };
    if !sink.fresh(modified) {
        return;
    }
    let known = cache::cursor(sink.conn, path).unwrap_or_default();
    let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
    if known.byte_offset == size && known.mtime_ms == modified {
        return;
    }
    let Some(chunk) = JsonlChunk::read(path, known.byte_offset) else {
        return;
    };
    let text = |key: &str| {
        known
            .extra
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    let mut header = if chunk.start == 0 {
        Header::default()
    } else {
        Header {
            session: text("session"),
            cwd: text("cwd"),
            parent: text("parent"),
        }
    };
    for (_, line) in chunk.lines() {
        if let Some(record) = parse(line, &mut header) {
            sink.record(&record);
        }
    }
    if chunk.more {
        sink.partial(HARNESS, "budget");
    }
    let cursor = Cursor {
        size: i64::try_from(size).unwrap_or(i64::MAX),
        mtime_ms: modified,
        byte_offset: chunk.end,
        extra: json!({ "session": header.session, "cwd": header.cwd, "parent": header.parent }),
        ..Cursor::default()
    };
    let _ = cache::set_cursor(sink.conn, path, HARNESS, &cursor);
}

fn parse(line: &str, header: &mut Header) -> Option<Record> {
    let session_line = line.contains("\"session\"");
    if !session_line && !line.contains("\"usage\"") {
        return None;
    }
    let line: Line = serde_json::from_str(line).ok()?;
    match line.kind.as_deref() {
        Some("session") => {
            header.session = line.id;
            header.cwd = line.cwd;
            header.parent = line.parent_session;
            None
        }
        Some("message") => {
            let message = line.message?;
            if message.role.as_deref() != Some("assistant") {
                return None;
            }
            let usage = message.usage?;
            let output = usage.output.unwrap_or(0);
            let entry = line.id?;
            Some(Record {
                harness: HARNESS,
                key: format!("{}:{entry}", header.session.as_deref().unwrap_or("-")),
                ts_ms: super::rfc3339_ms(line.timestamp.as_deref()?)?,
                model: super::sanitize_model(message.model.as_deref()),
                counts: Counts {
                    input: usage.input.unwrap_or(0),
                    cache_write: usage.cache_write.unwrap_or(0),
                    cache_read: usage.cache_read.unwrap_or(0),
                    output,
                    reasoning: usage.reasoning.map(|reasoning| reasoning.min(output)),
                },
                hints: Hints {
                    session: header.session.clone(),
                    parent: header.parent.clone(),
                    cwd: header.cwd.as_ref().map(PathBuf::from),
                    workspaces: Vec::new(),
                },
            })
        }
        _ => None,
    }
}
