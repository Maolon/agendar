mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use agendar_core::index::ingest::{prescan, stored_sources};
use agendar_core::index::source_reads::{ReadRequest, SourceReads, read_source};
use agendar_core::runtime::LocalPaths;
use agendar_core::service::Service;
use agendar_core::vault::{SystemClock, UlidIdSource, Vault};

struct Scratch {
    _temp: tempfile::TempDir,
    vault: Vault,
    local: LocalPaths,
    as_of: agendar_core::model::UtcTime,
}

fn scratch() -> Scratch {
    let fixture = support::load_fixture("one-question");
    let temp = tempfile::tempdir().expect("temporary directory");
    let root = temp.path().join("vault");
    let local = LocalPaths::new(temp.path().join("data")).expect("local paths");
    let vault = Vault::init(&root, &SystemClock, &mut UlidIdSource).expect("vault init");
    for event in &fixture.events {
        support::append_event_to_vault(&vault, event, 1).expect("append event");
    }
    let (service, _) = Service::init(vault.root(), local.data_root()).expect("service");
    service
        .refresh(fixture.as_of, false)
        .expect("first refresh");
    Scratch {
        _temp: temp,
        vault,
        local,
        as_of: fixture.as_of,
    }
}

fn counting_reads() -> (Arc<SourceReads>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let reads = SourceReads::new_with_unchanged_cache(
        Duration::from_secs(5),
        Arc::new(move |path: &Path, request: &ReadRequest| {
            seen.fetch_add(1, Ordering::SeqCst);
            read_source(path, request)
        }),
    );
    (Arc::new(reads), calls)
}

fn sources(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "jsonl") {
                found.push(path);
            }
        }
    }
    found
}

fn settle(root: &Path) -> usize {
    let files = sources(root);
    for path in &files {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open")
            .set_modified(SystemTime::now() - Duration::from_secs(600))
            .expect("set modified");
    }
    files.len()
}

fn append_pulse(vault: &Vault, seq: u64) -> agendar_core::model::EventId {
    let mut pulse = support::valid_event("pulse.session");
    pulse["id"] = serde_json::json!(ulid::Ulid::generate().to_string());
    pulse["seq"] = serde_json::json!(seq);
    let pulse = support::parse_value(&pulse).expect("pulse");
    support::append_event_to_vault(vault, &pulse, 1).expect("append pulse");
    pulse.id
}

#[test]
fn a_refresh_of_an_unchanged_vault_reads_nothing_again() {
    let scratch = scratch();
    let files = settle(scratch.vault.root());
    assert!(files > 0);
    let (reads, calls) = counting_reads();
    let mut service =
        Service::open(scratch.vault.root(), scratch.local.data_root()).expect("open service");
    service.set_source_reads(Arc::clone(&reads));

    service.refresh(scratch.as_of, false).expect("refresh");
    let first = calls.load(Ordering::SeqCst);
    assert!(first >= files, "the first refresh reads every source");
    assert_eq!(reads.verified_len(), files);
    for _ in 0..3 {
        service.refresh(scratch.as_of, false).expect("refresh");
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        first,
        "unchanged sources are not read again"
    );
    assert_eq!(reads.in_flight(), 0);

    let id = append_pulse(&scratch.vault, 2000);
    service.refresh(scratch.as_of, false).expect("refresh");
    assert_eq!(calls.load(Ordering::SeqCst), first + 1);
    let index = agendar_core::index::open_index(&scratch.local, &scratch.vault).expect("index");
    let copies: i64 = index
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM event_sources WHERE event_id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(copies, 1, "the appended event is ingested");
}

#[test]
fn an_unhealthy_stored_cursor_is_always_read() {
    let scratch = scratch();
    let files = settle(scratch.vault.root());
    let (reads, calls) = counting_reads();
    let index = agendar_core::index::open_index(&scratch.local, &scratch.vault).expect("index");
    let stored = stored_sources(&index).expect("stored");
    assert!(stored.values().all(|source| source.health == "ok"));

    prescan(&scratch.vault, &reads, &stored, &[]).expect("prescan");
    assert_eq!(calls.load(Ordering::SeqCst), files);
    prescan(&scratch.vault, &reads, &stored, &[]).expect("prescan");
    assert_eq!(calls.load(Ordering::SeqCst), files, "healthy and unchanged");

    for health in ["partial", "rewritten", "waiting"] {
        let mut unhealthy = stored.clone();
        for source in unhealthy.values_mut() {
            source.health = health.to_owned();
        }
        let before = calls.load(Ordering::SeqCst);
        prescan(&scratch.vault, &reads, &unhealthy, &[]).expect("prescan");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            before + files,
            "a {health} cursor is read again"
        );
    }
}
