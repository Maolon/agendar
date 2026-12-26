use std::collections::BTreeMap;
use std::time::Instant;

use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::local_state::read_json_value_bounded;
use super::sessions::{RUNTIME_VERSION, RuntimeState};
use super::{LocalPaths, acquire_lock_until, lock_wait};
use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::SessionId;
use crate::vault::{Clock, SystemClock, Vault};

const SCHEMA: &str = "
CREATE TABLE runtime_meta (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    vault TEXT NOT NULL,
    revision INTEGER NOT NULL,
    importing INTEGER NOT NULL
);
CREATE TABLE records (
    kind TEXT NOT NULL,
    key TEXT NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body)),
    PRIMARY KEY(kind, key)
) WITHOUT ROWID;
CREATE INDEX process_sessions ON records(json_extract(body, '$.pid'), json_extract(body, '$.process_start'))
    WHERE kind = 'sessions';
CREATE INDEX session_attempts ON records(json_extract(body, '$.session'))
    WHERE kind = 'delivery_attempts';
PRAGMA user_version = 1;
";

#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    All,
    Process(u32, u64),
    Session(&'a SessionId),
    Registration(&'a SessionId),
    Attempt(&'a str),
}

fn sql(error: rusqlite::Error) -> AgendarError {
    if matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    ) {
        return AgendarError::new(ErrorCode::Busy, "The local runtime database is busy.")
            .with_detail("lock_timeout")
            .with_retryable(true);
    }
    AgendarError::new(
        ErrorCode::Io,
        format!("Cannot access the local runtime database: {error}."),
    )
    .with_detail("runtime_database")
}

fn malformed(error: impl std::fmt::Display) -> AgendarError {
    AgendarError::validation_at(
        "/runtime",
        "runtime_malformed",
        format!("Invalid local runtime record: {error}."),
    )
}

fn connect(local: &LocalPaths, vault: &Vault, deadline: Option<Instant>) -> Result<Connection> {
    let path = local.runtime_path(vault.id());
    crate::index::validate_index_leaves(&path, vault)?;
    let db = Connection::open(path).map_err(sql)?;
    let wait = deadline.map_or_else(lock_wait, |end| {
        lock_wait().min(end.saturating_duration_since(Instant::now()))
    });
    db.busy_timeout(wait).map_err(sql)?;
    Ok(db)
}

fn ready(db: &Connection, vault: &Vault) -> Result<bool> {
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(sql)?;
    if version == 0 {
        return Ok(false);
    }
    if version != 1 {
        return Err(AgendarError::new(
            ErrorCode::Unsupported,
            "Unsupported runtime database version.",
        )
        .with_detail("runtime_version"));
    }
    let (id, importing): (String, bool) = db
        .query_row(
            "SELECT vault, importing FROM runtime_meta WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(sql)?;
    if id != vault.id().as_str() {
        return Err(malformed("database belongs to another Vault"));
    }
    Ok(!importing)
}

fn initialize(db: &mut Connection, local: &LocalPaths, vault: &Vault) -> Result<()> {
    if ready(db, vault)? {
        return Ok(());
    }
    let dir = local.vault_local_dir(vault.id());
    let legacy = dir.join("runtime.json");
    let source = read_json_value_bounded(&legacy, 64 * 1024 * 1024)?;
    let importing = source.is_some();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(sql)?;
    if version == 1 {
        return finish_import(db, &dir, source);
    }
    let state = match source.as_ref() {
        None => RuntimeState::default(),
        Some(value) => {
            let version = value.get("v").and_then(|v| v.as_u64()).ok_or_else(|| {
                AgendarError::validation_at(
                    "/runtime",
                    "runtime_missing_version",
                    "The local runtime journal has no version number.",
                )
            })?;
            if version != u64::from(RUNTIME_VERSION) {
                return Err(AgendarError::new(
                    ErrorCode::Unsupported,
                    "Unsupported runtime journal version.",
                )
                .with_detail("runtime_version"));
            }
            RuntimeState::deserialize(value).map_err(malformed)?
        }
    };
    db.pragma_update(None, "journal_mode", "WAL").map_err(sql)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    tx.execute_batch(SCHEMA).map_err(sql)?;
    tx.execute(
        "INSERT INTO runtime_meta VALUES(1, ?1, ?2, ?3)",
        params![
            vault.id().as_str(),
            i64::try_from(state.revision).map_err(malformed)?,
            importing
        ],
    )
    .map_err(sql)?;
    write_changes(&tx, &RuntimeState::default(), &state)?;
    tx.commit().map_err(sql)?;
    if importing {
        finish_import(db, &dir, source)?;
    }
    Ok(())
}

fn finish_import(
    db: &Connection,
    dir: &std::path::Path,
    source: Option<serde_json::Value>,
) -> Result<()> {
    let source = source.ok_or_else(|| malformed("missing import source"))?;
    let marker = serde_json::json!({"v": 2, "store": "runtime.sqlite"});
    let backup = dir.join("runtime.pre-sqlite.json");
    let legacy = dir.join("runtime.json");
    if source != marker {
        let imported = snapshot(db, Scope::All)?;
        if RuntimeState::deserialize(&source).map_err(malformed)? != imported {
            return Err(malformed("runtime changed during import"));
        }
        match std::fs::hard_link(&legacy, &backup) {
            Ok(()) => super::sync_dir(dir)?,
            Err(e)
                if e.kind() == std::io::ErrorKind::AlreadyExists
                    && read_json_value_bounded(&backup, 64 * 1024 * 1024)?.as_ref()
                        == Some(&source) => {}
            Err(e) => return Err(e.into()),
        }
        super::write_json_atomic(&legacy, &marker)?;
    }
    db.execute("UPDATE runtime_meta SET importing=0 WHERE singleton=1", [])
        .map_err(sql)?;
    Ok(())
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(malformed)
}

fn snapshot(db: &Connection, scope: Scope<'_>) -> Result<RuntimeState> {
    let revision: i64 = db
        .query_row(
            "SELECT revision FROM runtime_meta WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let mut state = RuntimeState {
        revision: u64::try_from(revision).map_err(malformed)?,
        ..RuntimeState::default()
    };
    if matches!(scope, Scope::All) {
        crate::probe::runtime_load();
    }
    let query = match scope {
        Scope::All => "SELECT kind,key,body FROM records",
        Scope::Process(..) => "SELECT kind,key,body FROM records WHERE kind='sessions'
            AND json_extract(body,'$.pid')=?1 AND json_extract(body,'$.process_start')=?2",
        Scope::Session(_) => "SELECT kind,key,body FROM records WHERE kind='sessions' AND key=?1
            UNION ALL SELECT kind,key,body FROM records WHERE kind='delivery_attempts' AND json_extract(body,'$.session')=?1",
        Scope::Registration(_) => "SELECT kind,key,body FROM records WHERE kind='sessions' AND key=?1",
        Scope::Attempt(_) => "SELECT kind,key,body FROM records WHERE kind='delivery_attempts' AND key=?1",
    };
    let mut statement = db.prepare(query).map_err(sql)?;
    let mut rows = match scope {
        Scope::All => statement.query([]),
        Scope::Process(pid, start) => {
            statement.query(params![pid, i64::try_from(start).map_err(malformed)?])
        }
        Scope::Session(id) | Scope::Registration(id) => statement.query([id.as_str()]),
        Scope::Attempt(key) => statement.query([key]),
    }
    .map_err(sql)?;
    while let Some(row) = rows.next().map_err(sql)? {
        let kind: String = row.get(0).map_err(sql)?;
        let key: String = row.get(1).map_err(sql)?;
        let body: String = row.get(2).map_err(sql)?;
        match kind.as_str() {
            "sessions" => {
                state
                    .sessions
                    .insert(SessionId::parse(&key)?, decode(&body)?);
            }
            "approvals" => {
                state.approvals.insert(key, decode(&body)?);
            }
            "delivery_obligations" => {
                state.delivery_obligations.insert(key, decode(&body)?);
            }
            "delivery_attempts" => {
                state.delivery_attempts.insert(key, decode(&body)?);
            }
            "wait_leases" => {
                state.wait_leases.insert(key, decode(&body)?);
            }
            "operations" => {
                state.operations.insert(key, decode(&body)?);
            }
            _ => return Err(malformed("unknown record kind")),
        }
    }
    Ok(state)
}

pub(crate) fn read(local: &LocalPaths, vault: &Vault, scope: Scope<'_>) -> Result<RuntimeState> {
    let layout = local.ensure_layout(vault.root(), vault.id())?;
    let mut db = connect(local, vault, None)?;
    if !ready(&db, vault)? {
        let _guard = acquire_lock_until(&layout.locks.join("runtime.lock"), None)?;
        initialize(&mut db, local, vault)?;
    }
    let tx = db.transaction().map_err(sql)?;
    let state = snapshot(&tx, scope)?;
    tx.commit().map_err(sql)?;
    Ok(state)
}

fn changes<K: Ord + std::fmt::Display, V: Serialize + PartialEq>(
    db: &Connection,
    kind: &str,
    before: &BTreeMap<K, V>,
    after: &BTreeMap<K, V>,
) -> Result<()> {
    for key in before.keys().filter(|key| !after.contains_key(key)) {
        db.execute(
            "DELETE FROM records WHERE kind=?1 AND key=?2",
            params![kind, key.to_string()],
        )
        .map_err(sql)?;
    }
    for (key, value) in after {
        if before.get(key) == Some(value) {
            continue;
        }
        let body = serde_json::to_string(value).map_err(malformed)?;
        db.prepare_cached(
            "INSERT INTO records(kind,key,body) VALUES(?1,?2,?3)
            ON CONFLICT(kind,key) DO UPDATE SET body=excluded.body",
        )
        .map_err(sql)?
        .execute(params![kind, key.to_string(), body])
        .map_err(sql)?;
    }
    Ok(())
}

fn write_changes(db: &Connection, old: &RuntimeState, new: &RuntimeState) -> Result<()> {
    changes(db, "sessions", &old.sessions, &new.sessions)?;
    changes(db, "approvals", &old.approvals, &new.approvals)?;
    changes(
        db,
        "delivery_obligations",
        &old.delivery_obligations,
        &new.delivery_obligations,
    )?;
    changes(
        db,
        "delivery_attempts",
        &old.delivery_attempts,
        &new.delivery_attempts,
    )?;
    changes(db, "wait_leases", &old.wait_leases, &new.wait_leases)?;
    changes(db, "operations", &old.operations, &new.operations)
}

pub(crate) fn update<T>(
    local: &LocalPaths,
    vault: &Vault,
    deadline: Option<Instant>,
    scope: Scope<'_>,
    action: impl FnOnce(&mut RuntimeState) -> Result<T>,
) -> Result<(T, u64)> {
    let layout = local.ensure_layout(vault.root(), vault.id())?;
    let _guard = acquire_lock_until(&layout.locks.join("runtime.lock"), deadline)?;
    let mut db = connect(local, vault, deadline)?;
    initialize(&mut db, local, vault)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let old = snapshot(&tx, scope)?;
    let mut state = old.clone();
    let result = action(&mut state)?;
    state.prune(SystemClock.now());
    write_changes(&tx, &old, &state)?;
    let revision = old.revision.saturating_add(1);
    tx.execute(
        "UPDATE runtime_meta SET revision=?1 WHERE singleton=1",
        [i64::try_from(revision).map_err(malformed)?],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok((result, revision))
}
