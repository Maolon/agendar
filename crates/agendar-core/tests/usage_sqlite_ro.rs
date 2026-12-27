use std::path::{Path, PathBuf};
use std::process::Command;

use agendar_core::runtime::usage::sqlite_ro::{self, Mode, Opened};
use rusqlite::{Connection, OpenFlags};

const CHILD: &str = "AGENDAR_USAGE_RO_CHILD";
const RAW: &str = "AGENDAR_USAGE_RO_RAW";
const OWNER: &str = "AGENDAR_USAGE_RO_OWNER";

#[test]
fn child_owner_exits_without_closing() {
    let Some(path) = std::env::var_os(OWNER).map(PathBuf::from) else {
        return;
    };
    let conn = writer(&path);
    std::mem::forget(conn);
    std::process::exit(0);
}

#[test]
fn child_reader() {
    let Some(path) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    match sqlite_ro::open(&path) {
        Opened::Db(db) => {
            let count: i64 = db
                .conn
                .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
                .unwrap_or(-1);
            let mode = if db.mode == Mode::Wal {
                "wal"
            } else {
                "immutable"
            };
            println!("CHILD mode={mode} count={count} stable={}", db.stable());
        }
        Opened::Busy => println!("CHILD busy"),
        Opened::Failed => println!("CHILD failed"),
    }
    if std::env::var_os(RAW).is_none() {
        return;
    }
    let raw = Connection::open_with_flags(
        sqlite_ro::uri(&path, "mode=ro&readonly_shm=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .and_then(|conn| conn.query_row("SELECT COUNT(*) FROM t", [], |row| row.get::<_, i64>(0)));
    println!(
        "RAW {}",
        raw.map_or_else(|_| "err".to_owned(), |count| count.to_string())
    );
}

fn read_in_child(path: &Path, raw: bool) -> String {
    let mut command = Command::new(std::env::current_exe().expect("test binary"));
    command
        .args([
            "--exact",
            "child_reader",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(CHILD, path)
        .env_remove(RAW);
    if raw {
        command.env(RAW, "1");
    }
    let output = command.output().expect("child");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{stdout}");
    stdout
        .lines()
        .filter_map(|line| {
            ["CHILD ", "RAW "]
                .iter()
                .find_map(|tag| line.find(tag).map(|at| &line[at..]))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn stamp(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    (
        std::fs::read(path).expect("read"),
        std::fs::metadata(path)
            .expect("meta")
            .modified()
            .expect("mtime"),
    )
}

fn writer(path: &Path) -> Connection {
    let conn = Connection::open(path).expect("writer");
    conn.pragma_update(None, "journal_mode", "WAL")
        .expect("wal");
    conn.pragma_update(None, "wal_autocheckpoint", 0)
        .expect("no checkpoint");
    conn.execute_batch(
        "CREATE TABLE t (x INTEGER);
         INSERT INTO t VALUES (1), (2), (3);",
    )
    .expect("rows");
    conn
}

#[test]
fn a_live_wal_is_read_without_touching_the_shm() {
    let dir = tempfile::tempdir().expect("dir");
    let db = dir.path().join("live.db");
    let owner = writer(&db);
    let shm = sqlite_ro::sidecar(&db, "-shm");
    let wal = sqlite_ro::sidecar(&db, "-wal");
    assert!(shm.exists() && wal.exists());
    let main_only = dir.path().join("main-only.db");
    std::fs::copy(&db, &main_only).expect("copy");
    let bare: Result<i64, _> = Connection::open_with_flags(
        sqlite_ro::uri(&main_only, "mode=ro&immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .and_then(|conn| conn.query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0)));
    assert!(bare.is_err(), "the main file must not hold the rows yet");

    let shm_before = stamp(&shm);
    let wal_before = stamp(&wal);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let seen = read_in_child(&db, false);
    assert!(
        seen.contains("CHILD mode=wal count=3 stable=true"),
        "{seen}"
    );
    assert_eq!(stamp(&shm), shm_before, "the owner's -shm is untouched");
    assert_eq!(stamp(&wal), wal_before, "the owner's -wal is untouched");
    drop(owner);
}

#[test]
fn a_wal_without_its_shm_is_never_opened_and_no_shm_appears() {
    let dir = tempfile::tempdir().expect("dir");
    let db = dir.path().join("live.db");
    let owner = writer(&db);
    let bare = dir.path().join("bare.db");
    std::fs::copy(&db, &bare).expect("copy db");
    std::fs::copy(
        sqlite_ro::sidecar(&db, "-wal"),
        sqlite_ro::sidecar(&bare, "-wal"),
    )
    .expect("copy wal");
    let seen = read_in_child(&bare, cfg!(unix));
    assert!(seen.contains("CHILD busy"), "{seen}");
    assert!(
        cfg!(not(unix)) || seen.contains("RAW err"),
        "SQLite refuses readonly_shm without a -shm: {seen}"
    );
    assert!(
        !sqlite_ro::sidecar(&bare, "-shm").exists(),
        "no -shm was created"
    );
    drop(owner);
}

#[test]
fn a_resting_database_is_read_immutable() {
    let dir = tempfile::tempdir().expect("dir");
    let db = dir.path().join("rest.db");
    drop(writer(&db));
    assert!(!sqlite_ro::sidecar(&db, "-wal").exists());
    let before = stamp(&db);
    let seen = read_in_child(&db, false);
    assert!(
        seen.contains("CHILD mode=immutable count=3 stable=true"),
        "{seen}"
    );
    assert_eq!(stamp(&db), before);
    assert!(!sqlite_ro::sidecar(&db, "-wal").exists());
    assert!(!sqlite_ro::sidecar(&db, "-shm").exists());
}

#[test]
fn sidecars_an_owner_left_behind_survive_a_read() {
    let dir = tempfile::tempdir().expect("dir");
    let db = dir.path().join("left.db");
    let status = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "child_owner_exits_without_closing",
            "--test-threads",
            "1",
        ])
        .env(OWNER, &db)
        .status()
        .expect("owner");
    assert!(status.success());
    let shm = sqlite_ro::sidecar(&db, "-shm");
    let wal = sqlite_ro::sidecar(&db, "-wal");
    assert!(shm.exists() && wal.exists(), "the owner left its sidecars");
    let (db_before, shm_before, wal_before) = (stamp(&db), stamp(&shm), stamp(&wal));
    let seen = read_in_child(&db, false);
    assert!(seen.contains("CHILD mode=wal count=3"), "{seen}");
    assert!(shm.exists() && wal.exists(), "the reader deleted nothing");
    assert_eq!(stamp(&db), db_before, "no checkpoint into the main file");
    assert_eq!(stamp(&shm), shm_before);
    assert_eq!(stamp(&wal), wal_before);
}
