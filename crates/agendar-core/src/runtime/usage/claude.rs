use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::cache::{self, Cursor};
use super::{Counts, Hints, JsonlChunk, Record, Sink, files_with, modified_ms, subdirs};

pub const HARNESS: &str = "claude_code";

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "sessionId")]
    session_id: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
}

fn transcripts(root: &Path) -> Vec<(PathBuf, Option<String>)> {
    let mut files = Vec::new();
    for project in subdirs(&root.join("projects")) {
        files.extend(
            files_with(&project, "jsonl")
                .into_iter()
                .map(|path| (path, None)),
        );
        for session in subdirs(&project) {
            let parent = session
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
            files.extend(
                files_with(&session.join("subagents"), "jsonl")
                    .into_iter()
                    .map(|path| (path, parent.clone())),
            );
        }
    }
    files
}

pub(crate) fn scan(root: &Path, sink: &mut Sink<'_>) {
    for (path, parent) in transcripts(root) {
        let Some(modified) = modified_ms(&path) else {
            continue;
        };
        if !sink.fresh(modified) {
            continue;
        }
        let known = cache::cursor(sink.conn, &path).unwrap_or_default();
        let size = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        if known.byte_offset == size && known.mtime_ms == modified {
            continue;
        }
        let Some(chunk) = JsonlChunk::read(&path, known.byte_offset) else {
            continue;
        };
        let file_key = super::path_key(&path);
        for (offset, line) in chunk.lines() {
            if let Some(record) = parse(line, offset, &file_key, parent.as_deref()) {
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
            ..Cursor::default()
        };
        let _ = cache::set_cursor(sink.conn, &path, HARNESS, &cursor);
    }
}

fn parse(line: &str, offset: u64, file_key: &str, parent: Option<&str>) -> Option<Record> {
    if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
        return None;
    }
    let line: Line = serde_json::from_str(line).ok()?;
    if line.kind.as_deref() != Some("assistant") {
        return None;
    }
    let message = line.message?;
    let usage = message.usage?;
    let ts_ms = super::rfc3339_ms(line.timestamp.as_deref()?)?;
    let key = match (&message.id, &line.request_id, &line.session_id) {
        (Some(id), Some(request), _) => format!("m:{id}:{request}"),
        (Some(id), None, Some(session)) => format!("s:{session}:{id}"),
        _ => format!("p:{file_key}:{offset}"),
    };
    Some(Record {
        harness: HARNESS,
        key,
        ts_ms,
        model: super::sanitize_model(message.model.as_deref()),
        counts: Counts {
            input: usage.input_tokens.unwrap_or(0),
            cache_write: usage.cache_creation_input_tokens.unwrap_or(0),
            cache_read: usage.cache_read_input_tokens.unwrap_or(0),
            output: usage.output_tokens.unwrap_or(0),
            reasoning: None,
        },
        hints: Hints {
            session: line.session_id,
            parent: parent.map(str::to_owned),
            cwd: line.cwd.map(PathBuf::from),
            workspaces: Vec::new(),
        },
    })
}
