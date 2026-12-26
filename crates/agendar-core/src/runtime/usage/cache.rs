use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::ids::SessionId;
use crate::model::usage::USAGE_HOUR_MS;
use crate::model::{SessionBucketRow, UsageBucketRow};

use super::{Attributed, HarnessTokenUsage, Record};

pub const FILE: &str = "usage-cache.sqlite";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS source_cursors (
  path TEXT PRIMARY KEY,
  harness TEXT NOT NULL,
  size INTEGER NOT NULL,
  mtime_ms INTEGER NOT NULL,
  wal_size INTEGER NOT NULL DEFAULT -1,
  wal_mtime_ms INTEGER NOT NULL DEFAULT -1,
  byte_offset INTEGER NOT NULL DEFAULT 0,
  max_idx INTEGER NOT NULL DEFAULT -1,
  extra_json TEXT
);
CREATE TABLE IF NOT EXISTS seen_requests (
  harness TEXT NOT NULL,
  req_key TEXT NOT NULL,
  ts_ms INTEGER NOT NULL,
  hour_ms INTEGER NOT NULL,
  project TEXT NOT NULL,
  model TEXT NOT NULL,
  input INTEGER NOT NULL,
  cache_write INTEGER NOT NULL,
  cache_read INTEGER NOT NULL,
  output INTEGER NOT NULL,
  reasoning INTEGER,
  PRIMARY KEY (harness, req_key)
);
CREATE INDEX IF NOT EXISTS seen_project_hour ON seen_requests(project, hour_ms);
CREATE INDEX IF NOT EXISTS seen_hour ON seen_requests(hour_ms);
CREATE TABLE IF NOT EXISTS published_session_buckets (
  vault_id TEXT NOT NULL,
  project TEXT NOT NULL,
  hour_ms INTEGER NOT NULL,
  parser INTEGER NOT NULL,
  digest TEXT NOT NULL,
  PRIMARY KEY (vault_id, project, hour_ms)
);
CREATE TABLE IF NOT EXISTS published_buckets (
  vault_id TEXT NOT NULL,
  project TEXT NOT NULL,
  hour_ms INTEGER NOT NULL,
  parser INTEGER NOT NULL,
  digest TEXT NOT NULL,
  PRIMARY KEY (vault_id, project, hour_ms)
);
";

fn cache_error(error: &rusqlite::Error) -> AgendarError {
    AgendarError::new(
        ErrorCode::Io,
        format!("The local usage cache failed: {error}."),
    )
    .with_detail("usage_cache")
}

pub fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)
        .map_err(|error| cache_error(&error))?;
    migrate(conn)
}

fn migrate(conn: &Connection) -> Result<()> {
    let has_session = |conn: &Connection| {
        conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('seen_requests') WHERE name = 'session'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count > 0)
    };
    if has_session(conn).map_err(|error| cache_error(&error))? {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|error| cache_error(&error))?;
    let result = (|| {
        if has_session(conn)? {
            return Ok(());
        }
        conn.execute_batch(
            "ALTER TABLE seen_requests ADD COLUMN session TEXT NOT NULL DEFAULT '';
             ALTER TABLE seen_requests ADD COLUMN via_parent INTEGER NOT NULL DEFAULT 0;
             DELETE FROM source_cursors;",
        )
    })();
    match result {
        Ok(()) => conn
            .execute_batch("COMMIT")
            .map_err(|error| cache_error(&error)),
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(cache_error(&error))
        }
    }
}

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).map_err(|error| cache_error(&error))?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(|error| cache_error(&error))?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    init(&conn)?;
    Ok(conn)
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub size: i64,
    pub mtime_ms: i64,
    pub wal_size: i64,
    pub wal_mtime_ms: i64,
    pub byte_offset: u64,
    pub max_idx: i64,
    pub extra: serde_json::Value,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            size: -1,
            mtime_ms: -1,
            wal_size: -1,
            wal_mtime_ms: -1,
            byte_offset: 0,
            max_idx: -1,
            extra: serde_json::Value::Null,
        }
    }
}

pub fn cursor(conn: &Connection, path: &Path) -> Option<Cursor> {
    conn.query_row(
        "SELECT size, mtime_ms, wal_size, wal_mtime_ms, byte_offset, max_idx, extra_json
         FROM source_cursors WHERE path = ?1",
        params![path.to_string_lossy()],
        |row| {
            Ok(Cursor {
                size: row.get(0)?,
                mtime_ms: row.get(1)?,
                wal_size: row.get(2)?,
                wal_mtime_ms: row.get(3)?,
                byte_offset: unsigned(row.get(4)?),
                max_idx: row.get(5)?,
                extra: row
                    .get::<_, Option<String>>(6)?
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or(serde_json::Value::Null),
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

pub fn set_cursor(conn: &Connection, path: &Path, harness: &str, cursor: &Cursor) -> Result<()> {
    let extra = (!cursor.extra.is_null()).then(|| cursor.extra.to_string());
    conn.execute(
        "INSERT INTO source_cursors
           (path, harness, size, mtime_ms, wal_size, wal_mtime_ms, byte_offset, max_idx, extra_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(path) DO UPDATE SET
           harness = excluded.harness, size = excluded.size, mtime_ms = excluded.mtime_ms,
           wal_size = excluded.wal_size, wal_mtime_ms = excluded.wal_mtime_ms,
           byte_offset = excluded.byte_offset, max_idx = excluded.max_idx,
           extra_json = excluded.extra_json",
        params![
            path.to_string_lossy(),
            harness,
            cursor.size,
            cursor.mtime_ms,
            cursor.wal_size,
            cursor.wal_mtime_ms,
            signed(cursor.byte_offset),
            cursor.max_idx,
            extra,
        ],
    )
    .map(|_| ())
    .map_err(|error| cache_error(&error))
}

pub fn upsert(conn: &Connection, record: &Record, attributed: &Attributed) -> Result<()> {
    let counts = &record.counts;
    let mut statement = conn
        .prepare_cached(
            "INSERT INTO seen_requests
               (harness, req_key, ts_ms, hour_ms, project, model,
                input, cache_write, cache_read, output, reasoning, session, via_parent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(harness, req_key) DO UPDATE SET
               project = CASE WHEN seen_requests.project != '' THEN seen_requests.project
                              ELSE excluded.project END,
               session = CASE WHEN seen_requests.session != '' THEN seen_requests.session
                              WHEN seen_requests.project IN ('', excluded.project)
                                THEN excluded.session
                              ELSE '' END,
               via_parent = CASE WHEN seen_requests.session != '' THEN seen_requests.via_parent
                                 WHEN seen_requests.project IN ('', excluded.project)
                                   THEN excluded.via_parent
                                 ELSE 0 END,
               model = excluded.model,
               input = excluded.input,
               cache_write = excluded.cache_write,
               cache_read = excluded.cache_read,
               output = excluded.output,
               reasoning = excluded.reasoning",
        )
        .map_err(|error| cache_error(&error))?;
    statement
        .execute(params![
            record.harness,
            record.key,
            record.ts_ms,
            record.ts_ms - record.ts_ms.rem_euclid(USAGE_HOUR_MS),
            attributed.project.as_ref().map_or("", |slug| slug.as_str()),
            record.model,
            signed(counts.input),
            signed(counts.cache_write),
            signed(counts.cache_read),
            signed(counts.output),
            counts.reasoning.map(signed),
            attributed
                .session
                .as_ref()
                .map_or("", |session| session.as_str()),
            i64::from(attributed.session.is_some() && attributed.via_parent),
        ])
        .map(|_| ())
        .map_err(|error| cache_error(&error))
}

pub fn delete_keys(conn: &Connection, harness: &str, prefix: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM seen_requests WHERE harness = ?1 AND substr(req_key, 1, length(?2)) = ?2",
        params![harness, prefix],
    )
    .map(|_| ())
    .map_err(|error| cache_error(&error))
}

pub fn prune(conn: &Connection, before_ms: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM seen_requests WHERE ts_ms < ?1",
        params![before_ms],
    )
    .map_err(|error| cache_error(&error))?;
    conn.execute(
        "DELETE FROM source_cursors WHERE mtime_ms < ?1 AND (wal_mtime_ms < ?1)",
        params![before_ms],
    )
    .map(|_| ())
    .map_err(|error| cache_error(&error))
}

const SUMS: &str = "COUNT(*), SUM(input), SUM(cache_write), SUM(cache_read), SUM(output),
                    SUM(reasoning), COUNT(reasoning)";

fn harness_row(
    harness: String,
    row: &rusqlite::Row<'_>,
    at: usize,
) -> rusqlite::Result<HarnessTokenUsage> {
    let reasoning_rows: i64 = row.get(at + 6)?;
    Ok(HarnessTokenUsage {
        harness,
        requests: unsigned(row.get(at)?),
        input: unsigned(row.get::<_, Option<i64>>(at + 1)?.unwrap_or(0)),
        cache_write: unsigned(row.get::<_, Option<i64>>(at + 2)?.unwrap_or(0)),
        cache_read: unsigned(row.get::<_, Option<i64>>(at + 3)?.unwrap_or(0)),
        output: unsigned(row.get::<_, Option<i64>>(at + 4)?.unwrap_or(0)),
        reasoning: (reasoning_rows > 0).then(|| {
            unsigned(
                row.get::<_, Option<i64>>(at + 5)
                    .ok()
                    .flatten()
                    .unwrap_or(0),
            )
        }),
    })
}

pub fn harness_rows(conn: &Connection, since_ms: i64) -> Result<Vec<(String, HarnessTokenUsage)>> {
    let sql = format!(
        "SELECT project, harness, {SUMS} FROM seen_requests WHERE ts_ms >= ?1
         GROUP BY project, harness ORDER BY project, harness"
    );
    let mut statement = conn.prepare(&sql).map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![since_ms], |row| {
            let project: String = row.get(0)?;
            let harness: String = row.get(1)?;
            Ok((project, harness_row(harness, row, 2)?))
        })
        .map_err(|error| cache_error(&error))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| cache_error(&error))
}

pub fn host_rows(conn: &Connection, since_ms: i64) -> Result<Vec<HarnessTokenUsage>> {
    let sql = format!(
        "SELECT harness, {SUMS} FROM seen_requests WHERE ts_ms >= ?1
         GROUP BY harness ORDER BY harness"
    );
    let mut statement = conn.prepare(&sql).map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![since_ms], |row| harness_row(row.get(0)?, row, 1))
        .map_err(|error| cache_error(&error))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| cache_error(&error))
}

pub fn hour_rows(
    conn: &Connection,
    project: &str,
    from_ms: i64,
    to_ms: i64,
) -> Result<Vec<(i64, Vec<UsageBucketRow>)>> {
    let sql = format!(
        "SELECT hour_ms, harness, model, {SUMS} FROM seen_requests
         WHERE project = ?1 AND hour_ms >= ?2 AND hour_ms < ?3
         GROUP BY hour_ms, harness, model ORDER BY hour_ms, harness, model"
    );
    let mut statement = conn.prepare(&sql).map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![project, from_ms, to_ms], |row| {
            let hour: i64 = row.get(0)?;
            let model: String = row.get(2)?;
            let usage = harness_row(row.get(1)?, row, 3)?;
            Ok((
                hour,
                UsageBucketRow {
                    harness: usage.harness,
                    model,
                    requests: usage.requests,
                    input: usage.input,
                    cache_write: usage.cache_write,
                    cache_read: usage.cache_read,
                    output: usage.output,
                    reasoning: usage.reasoning,
                },
            ))
        })
        .map_err(|error| cache_error(&error))?;
    let mut hours: Vec<(i64, Vec<UsageBucketRow>)> = Vec::new();
    for row in rows {
        let (hour, row) = row.map_err(|error| cache_error(&error))?;
        match hours.last_mut() {
            Some((last, rows)) if *last == hour => rows.push(row),
            _ => hours.push((hour, vec![row])),
        }
    }
    Ok(hours)
}

pub fn model_rows(conn: &Connection, since_ms: i64) -> Result<Vec<(String, UsageBucketRow)>> {
    let sql = format!(
        "SELECT project, harness, model, {SUMS} FROM seen_requests WHERE ts_ms >= ?1
         GROUP BY project, harness, model ORDER BY project, harness, model"
    );
    let mut statement = conn.prepare(&sql).map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![since_ms], |row| {
            let project: String = row.get(0)?;
            let model: String = row.get(2)?;
            let usage = harness_row(row.get(1)?, row, 3)?;
            Ok((
                project,
                UsageBucketRow {
                    harness: usage.harness,
                    model,
                    requests: usage.requests,
                    input: usage.input,
                    cache_write: usage.cache_write,
                    cache_read: usage.cache_read,
                    output: usage.output,
                    reasoning: usage.reasoning,
                },
            ))
        })
        .map_err(|error| cache_error(&error))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| cache_error(&error))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub project: String,
    pub session: Option<SessionId>,
    pub sub_requests: u64,
    pub row: UsageBucketRow,
}

fn session_of(text: &str) -> Option<SessionId> {
    (!text.is_empty())
        .then(|| SessionId::parse(text).ok())
        .flatten()
}

pub fn session_hour_rows(
    conn: &Connection,
    project: &str,
    from_ms: i64,
    to_ms: i64,
) -> Result<Vec<(i64, Vec<SessionBucketRow>)>> {
    let sql = format!(
        "SELECT hour_ms, session, harness, model, {SUMS} FROM seen_requests
         WHERE project = ?1 AND hour_ms >= ?2 AND hour_ms < ?3
         GROUP BY hour_ms, session, harness, model ORDER BY hour_ms, session, harness, model"
    );
    let mut statement = conn.prepare(&sql).map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![project, from_ms, to_ms], |row| {
            let hour: i64 = row.get(0)?;
            let session: String = row.get(1)?;
            let model: String = row.get(3)?;
            let usage = harness_row(row.get(2)?, row, 4)?;
            Ok((
                hour,
                SessionBucketRow {
                    session: session_of(&session),
                    harness: usage.harness,
                    model,
                    requests: usage.requests,
                    input: usage.input,
                    cache_write: usage.cache_write,
                    cache_read: usage.cache_read,
                    output: usage.output,
                    reasoning: usage.reasoning,
                },
            ))
        })
        .map_err(|error| cache_error(&error))?;
    let mut hours: Vec<(i64, Vec<SessionBucketRow>)> = Vec::new();
    for row in rows {
        let (hour, row) = row.map_err(|error| cache_error(&error))?;
        match hours.last_mut() {
            Some((last, rows)) if *last == hour => rows.push(row),
            _ => hours.push((hour, vec![row])),
        }
    }
    Ok(hours)
}

pub fn session_rows(conn: &Connection, since_ms: i64) -> Result<Vec<SessionRow>> {
    let sql = format!(
        "SELECT project, session, harness, model, {SUMS}, SUM(via_parent) FROM seen_requests
         WHERE ts_ms >= ?1
         GROUP BY project, session, harness, model ORDER BY project, session, harness, model"
    );
    let mut statement = conn.prepare(&sql).map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![since_ms], |row| {
            let project: String = row.get(0)?;
            let session: String = row.get(1)?;
            let model: String = row.get(3)?;
            let usage = harness_row(row.get(2)?, row, 4)?;
            Ok(SessionRow {
                project,
                session: session_of(&session),
                sub_requests: unsigned(row.get::<_, Option<i64>>(11)?.unwrap_or(0)),
                row: UsageBucketRow {
                    harness: usage.harness,
                    model,
                    requests: usage.requests,
                    input: usage.input,
                    cache_write: usage.cache_write,
                    cache_read: usage.cache_read,
                    output: usage.output,
                    reasoning: usage.reasoning,
                },
            })
        })
        .map_err(|error| cache_error(&error))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| cache_error(&error))
}

pub fn projects_between(conn: &Connection, from_ms: i64, to_ms: i64) -> Result<Vec<String>> {
    let mut statement = conn
        .prepare(
            "SELECT DISTINCT project FROM seen_requests
             WHERE project != '' AND hour_ms >= ?1 AND hour_ms < ?2 ORDER BY project",
        )
        .map_err(|error| cache_error(&error))?;
    let rows = statement
        .query_map(params![from_ms, to_ms], |row| row.get::<_, String>(0))
        .map_err(|error| cache_error(&error))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| cache_error(&error))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Published {
    Reported,
    BySession,
}

impl Published {
    const fn table(self) -> &'static str {
        match self {
            Self::Reported => "published_buckets",
            Self::BySession => "published_session_buckets",
        }
    }
}

pub fn published(
    conn: &Connection,
    kind: Published,
    vault: &str,
    project: &str,
    hour_ms: i64,
) -> Option<(u32, String)> {
    let table = kind.table();
    conn.query_row(
        &format!(
            "SELECT parser, digest FROM {table}
             WHERE vault_id = ?1 AND project = ?2 AND hour_ms = ?3"
        ),
        params![vault, project, hour_ms],
        |row| Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

pub fn set_published(
    conn: &Connection,
    kind: Published,
    vault: &str,
    project: &str,
    hour_ms: i64,
    parser: u32,
    digest: &str,
) -> Result<()> {
    let table = kind.table();
    conn.execute(
        &format!(
            "INSERT INTO {table} (vault_id, project, hour_ms, parser, digest)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(vault_id, project, hour_ms) DO UPDATE SET
               parser = excluded.parser, digest = excluded.digest"
        ),
        params![vault, project, hour_ms, parser, digest],
    )
    .map(|_| ())
    .map_err(|error| cache_error(&error))
}
