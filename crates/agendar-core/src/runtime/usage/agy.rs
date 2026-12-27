use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde_json::json;

use super::cache::{self, Cursor};
use super::proto;
use super::sqlite_ro::{self, Opened, ReadOnlyDb};
use super::{Counts, Hints, Record, Sink, files_with};

pub const HARNESS: &str = "agy";

const MAX_ROWS: i64 = 5_000;
const MAX_BLOB_BYTES: i64 = 32 * 1024 * 1024;
const MAX_COUNT: u64 = 1 << 40;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub workspaces: Vec<PathBuf>,
    pub parent: Option<String>,
}

#[derive(Debug, Default)]
pub struct Summaries {
    by_root: HashMap<PathBuf, (Option<ChangeKey>, BTreeMap<String, Summary>)>,
}

type ChangeKey = (i64, i64, i64, i64);

fn change_key(path: &Path) -> ChangeKey {
    let stat = |path: &Path| {
        std::fs::metadata(path).map_or((-1, -1), |meta| {
            (
                i64::try_from(meta.len()).unwrap_or(i64::MAX),
                meta.modified()
                    .ok()
                    .and_then(super::system_ms)
                    .unwrap_or(-1),
            )
        })
    };
    let (size, mtime) = stat(path);
    let (wal_size, wal_mtime) = stat(&sqlite_ro::sidecar(path, "-wal"));
    (size, mtime, wal_size, wal_mtime)
}

impl Summaries {
    fn load(&mut self, root: &Path) -> &BTreeMap<String, Summary> {
        let path = root.join("conversation_summaries.db");
        let key = Some(change_key(&path));
        let entry = self.by_root.entry(root.to_path_buf()).or_default();
        if entry.0 != key
            && let Some(map) = read_summaries(&path)
        {
            *entry = (key, map);
        }
        &entry.1
    }
}

fn read_summaries(path: &Path) -> Option<BTreeMap<String, Summary>> {
    let Opened::Db(db) = sqlite_ro::open(path) else {
        return None;
    };
    db.limit(sqlite_ro::DEFAULT_BUDGET);
    let mut map = BTreeMap::new();
    {
        let mut statement = db
            .conn
            .prepare(
                "SELECT conversation_id, workspace_uris, parent_conversation_id
                 FROM conversation_summaries",
            )
            .ok()?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1).unwrap_or(None),
                    row.get::<_, Option<String>>(2).unwrap_or(None),
                ))
            })
            .ok()?;
        for row in rows.flatten() {
            let (Some(id), uris, parent) = row else {
                continue;
            };
            let workspaces = uris
                .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
                .unwrap_or_default()
                .iter()
                .filter_map(|uri| super::attribute::file_uri_path(uri))
                .collect();
            map.insert(
                id,
                Summary {
                    workspaces,
                    parent: parent.filter(|parent| !parent.is_empty()),
                },
            );
        }
    }
    db.stable().then_some(map)
}

pub(crate) fn scan(root: &Path, summaries: &mut Summaries, sink: &mut Sink<'_>) {
    let databases = files_with(&root.join("conversations"), "db");
    if databases.is_empty() {
        return;
    }
    let summaries = summaries.load(root).clone();
    for path in databases {
        scan_db(&path, &summaries, sink);
    }
}

fn scan_db(path: &Path, summaries: &BTreeMap<String, Summary>, sink: &mut Sink<'_>) {
    let (size, mtime, wal_size, wal_mtime) = change_key(path);
    let modified = mtime.max(wal_mtime);
    if modified < 0 || !sink.fresh(modified) {
        return;
    }
    let known = cache::cursor(sink.conn, path).unwrap_or_default();
    let flag = |key: &str| known.extra.get(key).and_then(serde_json::Value::as_bool) == Some(true);
    let unchanged = (
        known.size,
        known.mtime_ms,
        known.wal_size,
        known.wal_mtime_ms,
    ) == (size, mtime, wal_size, wal_mtime);
    if unchanged && flag("drift") {
        sink.partial(HARNESS, "schema_drift");
        return;
    }
    if unchanged && !flag("more") {
        return;
    }
    let db = match sqlite_ro::open(path) {
        Opened::Db(db) => db,
        Opened::Busy => {
            sink.partial(HARNESS, "source_busy");
            return;
        }
        Opened::Failed => {
            sink.partial(HARNESS, "unreadable");
            return;
        }
    };
    let conversation = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_owned();
    let summary = summaries.get(&conversation).cloned().unwrap_or_default();
    let read = read_db(&db, known.max_idx, &conversation, &summary);
    let stable = db.stable();
    drop(db);
    let read = match read {
        Ok(read) if stable => read,
        Ok(_) => {
            sink.partial(HARNESS, "source_busy");
            return;
        }
        Err(reason) => {
            sink.partial(HARNESS, reason);
            return;
        }
    };
    if read.drifted {
        sink.partial(HARNESS, "schema_drift");
        let cursor = Cursor {
            size,
            mtime_ms: mtime,
            wal_size,
            wal_mtime_ms: wal_mtime,
            byte_offset: 0,
            max_idx: known.max_idx,
            extra: json!({ "drift": true }),
        };
        let _ = cache::set_cursor(sink.conn, path, HARNESS, &cursor);
        return;
    }
    for record in &read.records {
        sink.record(record);
    }
    if read.more {
        sink.partial(HARNESS, "budget");
    }
    let cursor = Cursor {
        size,
        mtime_ms: mtime,
        wal_size,
        wal_mtime_ms: wal_mtime,
        byte_offset: 0,
        max_idx: read.max_idx,
        extra: json!({ "more": read.more }),
    };
    let _ = cache::set_cursor(sink.conn, path, HARNESS, &cursor);
}

#[derive(Debug, Default)]
struct DbRead {
    records: Vec<Record>,
    max_idx: i64,
    more: bool,
    drifted: bool,
}

fn budget(db: &ReadOnlyDb) -> std::time::Duration {
    match db.mode {
        sqlite_ro::Mode::Wal => sqlite_ro::DEFAULT_BUDGET,
        sqlite_ro::Mode::Immutable => std::time::Duration::from_secs(2),
    }
}

fn read_db(
    db: &ReadOnlyDb,
    after_idx: i64,
    conversation: &str,
    summary: &Summary,
) -> Result<DbRead, &'static str> {
    let budget = budget(db);
    db.limit(budget);
    let conn = &db.conn;
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table'
             AND name IN ('gen_metadata', 'steps')",
        )
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|_| "unreadable")?;
    if tables.len() != 2 {
        return Err("schema");
    }
    conn.execute_batch("BEGIN DEFERRED")
        .map_err(|_| "unreadable")?;
    let result = read_rows(db, budget, after_idx, conversation, summary);
    let _ = conn.execute_batch("COMMIT");
    result
}

fn read_rows(
    db: &ReadOnlyDb,
    budget: std::time::Duration,
    after_idx: i64,
    conversation: &str,
    summary: &Summary,
) -> Result<DbRead, &'static str> {
    let conn = &db.conn;
    let mut statement = conn
        .prepare(
            "SELECT idx, length(data),
                    CASE WHEN typeof(data) = 'blob' AND length(data) <= ?3 THEN data END
             FROM gen_metadata WHERE idx > ?1 ORDER BY idx LIMIT ?2",
        )
        .map_err(|_| "schema")?;
    let mut rows = statement
        .query(params![after_idx, MAX_ROWS + 1, MAX_BLOB_BYTES])
        .map_err(|_| "unreadable")?;
    let mut read = DbRead {
        max_idx: after_idx,
        ..DbRead::default()
    };
    let mut generations: Vec<(i64, proto::Generation)> = Vec::new();
    let mut seen = 0_i64;
    let mut checked = 0_u64;
    let mut violations = 0_u64;
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(_) => {
                read.more = true;
                break;
            }
        };
        seen += 1;
        if seen > MAX_ROWS {
            read.more = true;
            break;
        }
        let idx: i64 = row.get(0).map_err(|_| "schema")?;
        read.max_idx = read.max_idx.max(idx);
        let Ok(Some(data)) = row.get::<_, Option<Vec<u8>>>(2) else {
            continue;
        };
        let Ok(generation) = proto::generation(&data) else {
            continue;
        };
        if !generation.has_usage {
            continue;
        }
        if let Some(total) = generation.total_output {
            checked += 1;
            let parts = generation
                .reasoning
                .unwrap_or(0)
                .saturating_add(generation.visible_output.unwrap_or(0));
            if total != parts {
                violations += 1;
            }
        }
        generations.push((idx, generation));
    }
    drop(rows);
    drop(statement);
    if checked > 0 && violations.saturating_mul(100) > checked {
        read.drifted = true;
        return Ok(read);
    }
    let needs_steps = generations
        .iter()
        .any(|(_, generation)| generation.ts_ms.is_none());
    let step_times = if needs_steps {
        db.limit(budget);
        step_times(conn)?
    } else {
        HashMap::new()
    };
    let hints = Hints {
        session: Some(conversation.to_owned()),
        parent: summary.parent.clone(),
        cwd: None,
        workspaces: summary.workspaces.clone(),
    };
    for (idx, generation) in generations {
        let ts_ms = generation.ts_ms.or_else(|| {
            generation
                .step_uuid
                .as_ref()
                .and_then(|uuid| step_times.get(uuid).copied())
        });
        let Some(ts_ms) = ts_ms else {
            continue;
        };
        let output = generation.total_output.unwrap_or_else(|| {
            generation
                .reasoning
                .unwrap_or(0)
                .saturating_add(generation.visible_output.unwrap_or(0))
        });
        let counts = Counts {
            input: generation.input.unwrap_or(0),
            cache_write: 0,
            cache_read: generation.cache_read.unwrap_or(0),
            output,
            reasoning: generation.reasoning.map(|reasoning| reasoning.min(output)),
        };
        if [
            counts.input,
            counts.cache_read,
            output,
            generation.reasoning.unwrap_or(0),
        ]
        .iter()
        .any(|count| *count > MAX_COUNT)
        {
            continue;
        }
        let key = generation
            .response_id
            .as_ref()
            .map_or_else(|| format!("c:{conversation}:{idx}"), |id| format!("r:{id}"));
        read.records.push(Record {
            harness: HARNESS,
            key,
            ts_ms,
            model: super::sanitize_model(generation.model.as_deref()),
            counts,
            hints: hints.clone(),
        });
    }
    Ok(read)
}

fn step_times(conn: &rusqlite::Connection) -> Result<HashMap<Vec<u8>, i64>, &'static str> {
    let mut statement = conn
        .prepare("SELECT metadata FROM steps WHERE typeof(metadata) = 'blob'")
        .map_err(|_| "schema")?;
    let mut rows = statement.query([]).map_err(|_| "unreadable")?;
    let mut times: HashMap<Vec<u8>, i64> = HashMap::new();
    loop {
        match rows.next() {
            Ok(Some(row)) => {
                let Ok(meta) = row.get::<_, Vec<u8>>(0) else {
                    continue;
                };
                if let Ok((Some(uuid), Some(ts))) = proto::step(&meta) {
                    times
                        .entry(uuid)
                        .and_modify(|known| *known = (*known).min(ts))
                        .or_insert(ts);
                }
            }
            Ok(None) => break,
            Err(_) => return Err("budget"),
        }
    }
    Ok(times)
}
