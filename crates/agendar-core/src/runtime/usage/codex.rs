use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::cache::{self, Cursor};
use super::{Counts, Hints, JsonlChunk, Record, Sink, files_with, modified_ms, subdirs};

pub const HARNESS: &str = "codex";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FileState {
    session: Option<String>,
    parent: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    last_total: Option<Vec<u64>>,
    ledger: bool,
}

impl FileState {
    fn load(value: &Value) -> Self {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Self {
            session: text("session"),
            parent: text("parent"),
            cwd: text("cwd"),
            model: text("model"),
            last_total: value
                .get("last_total")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| item.as_u64().unwrap_or(0))
                        .collect()
                }),
            ledger: value
                .get("ledger")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn save(&self) -> Value {
        json!({
            "session": self.session,
            "parent": self.parent,
            "cwd": self.cwd,
            "model": self.model,
            "last_total": self.last_total,
            "ledger": self.ledger,
        })
    }

    fn hints(&self) -> Hints {
        Hints {
            session: self.session.clone(),
            parent: self.parent.clone(),
            cwd: self.cwd.as_ref().map(PathBuf::from),
            workspaces: Vec::new(),
        }
    }
}

fn rollouts(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for year in subdirs(&root.join("sessions")) {
        for month in subdirs(&year) {
            for day in subdirs(&month) {
                files.extend(files_with(&day, "jsonl"));
            }
        }
    }
    files.extend(files_with(&root.join("archived_sessions"), "jsonl"));
    files
}

pub(crate) fn scan(root: &Path, sink: &mut Sink<'_>) {
    for path in rollouts(root) {
        let Some(modified) = modified_ms(&path) else {
            continue;
        };
        if !sink.fresh(modified) {
            continue;
        }
        let known = cache::cursor(sink.conn, &path).unwrap_or_default();
        let size = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        let mut state = FileState::load(&known.extra);
        if known.byte_offset == size && known.mtime_ms == modified {
            if state.parent.is_some() && !state.ledger {
                sink.partial(HARNESS, "legacy_fork");
            }
            continue;
        }
        let Some(chunk) = JsonlChunk::read(&path, known.byte_offset) else {
            continue;
        };
        if chunk.start == 0 && known.byte_offset != 0 {
            state = FileState::default();
        }
        let file_key = super::path_key(&path);
        let legacy_prefix = format!("legacy:{file_key}:");
        if !state.ledger && chunk.bytes.windows(18).any(|w| w == b"token_usage_record") {
            state.ledger = true;
            let _ = cache::delete_keys(sink.conn, HARNESS, &legacy_prefix);
        }
        for (offset, line) in chunk.lines() {
            if let Some(record) = parse(line, offset, &file_key, &mut state) {
                sink.record(&record);
            }
        }
        if chunk.more {
            sink.partial(HARNESS, "budget");
        }
        if state.parent.is_some() && !state.ledger {
            sink.partial(HARNESS, "legacy_fork");
        }
        let cursor = Cursor {
            size: i64::try_from(size).unwrap_or(i64::MAX),
            mtime_ms: modified,
            byte_offset: chunk.end,
            extra: state.save(),
            ..Cursor::default()
        };
        let _ = cache::set_cursor(sink.conn, &path, HARNESS, &cursor);
    }
}

fn count(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn counts(usage: &Value) -> Counts {
    let cached = count(usage, "cached_input_tokens");
    Counts {
        input: count(usage, "input_tokens").saturating_sub(cached),
        cache_write: count(usage, "cache_write_input_tokens"),
        cache_read: cached,
        output: count(usage, "output_tokens"),
        reasoning: usage
            .get("reasoning_output_tokens")
            .and_then(Value::as_u64)
            .map(|reasoning| reasoning.min(count(usage, "output_tokens"))),
    }
}

const TOTAL_KEYS: [&str; 5] = [
    "input_tokens",
    "cached_input_tokens",
    "cache_write_input_tokens",
    "output_tokens",
    "reasoning_output_tokens",
];

fn parse(line: &str, offset: u64, file_key: &str, state: &mut FileState) -> Option<Record> {
    let meta = line.contains("\"session_meta\"") || line.contains("\"turn_context\"");
    let ledger = line.contains("\"token_usage_record\"");
    let legacy = line.contains("\"token_count\"");
    if !meta && !ledger && !legacy {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    let kind = value.get("type").and_then(Value::as_str)?;
    let payload = value.get("payload")?;
    let text = |pointer: &str| {
        payload
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    match kind {
        "session_meta" => {
            state.session = text("/id")
                .or_else(|| text("/session_id"))
                .or(state.session.take());
            state.cwd = text("/cwd").or(state.cwd.take());
            state.parent = text("/forked_from_id")
                .or_else(|| text("/parent_thread_id"))
                .or_else(|| text("/parent_session_id"))
                .or_else(|| text("/source/subagent/thread_spawn/parent_thread_id"))
                .or(state.parent.take());
            None
        }
        "turn_context" => {
            state.cwd = text("/cwd").or(state.cwd.take());
            state.model = text("/model").or(state.model.take());
            None
        }
        "token_usage_record" => {
            let usage = payload.get("usage")?;
            if state.session.is_none() {
                state.session = text("/thread_id").or_else(|| text("/session_id"));
            }
            let key = text("/response_id")
                .map_or_else(|| format!("p:{file_key}:{offset}"), |id| format!("r:{id}"));
            Some(record(&value, key, counts(usage), state))
        }
        "event_msg" if !state.ledger && text("/type").as_deref() == Some("token_count") => {
            let info = payload.get("info")?;
            let last = info.get("last_token_usage")?;
            if let Some(total) = info.get("total_token_usage") {
                let total: Vec<u64> = TOTAL_KEYS.iter().map(|key| count(total, key)).collect();
                if state.last_total.as_ref() == Some(&total) {
                    return None;
                }
                state.last_total = Some(total);
            }
            Some(record(
                &value,
                format!("legacy:{file_key}:{offset}"),
                counts(last),
                state,
            ))
        }
        _ => None,
    }
    .and_then(|record| record)
}

fn record(value: &Value, key: String, counts: Counts, state: &FileState) -> Option<Record> {
    let ts_ms = super::rfc3339_ms(value.get("timestamp")?.as_str()?)?;
    Some(Record {
        harness: HARNESS,
        key,
        ts_ms,
        model: super::sanitize_model(state.model.as_deref()),
        counts,
        hints: state.hints(),
    })
}
