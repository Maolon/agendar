mod support;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use agendar_core::error::ErrorCode;
use agendar_core::index::ingest::{
    current_source_digest, ingest, ingest_unless_current_until, is_overlay_path,
    overlay_stored_path,
};
use agendar_core::index::{meta, open_index, rebuild};
use agendar_core::model::{BlobExt, BlobRef, HostId, ProjectSlug, Sha256, canonical_json};
use agendar_core::runtime::{LocalPaths, VaultWatch, WaitOutcome};
use agendar_core::service::Service;
use agendar_core::vault::blobs::{read_blob, read_blob_with_overlay, verified_blob_path};
use agendar_core::vault::{
    SystemClock, UlidIdSource, Vault, blob_relative_path, validate_overlay_root,
    writer_relative_path,
};

fn write_event_to_root(root: &Path, event: &agendar_core::model::Event, segment: u32) -> String {
    let relative =
        writer_relative_path(&event.project, &event.writer, segment).expect("writer relative path");
    let target = root.join(&relative);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    let mut line = serde_json::to_string(event).expect("serialize event");
    line.push('\n');
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target)
        .expect("open writer file");
    std::io::Write::write_all(&mut file, line.as_bytes()).expect("write event line");
    file.sync_all().expect("sync writer file");
    relative
}

fn event_set_digest(index: &agendar_core::index::Index) -> String {
    meta(index.connection(), "event_set_digest")
        .expect("meta")
        .expect("event_set_digest present")
}

fn diagnostic_count(index: &agendar_core::index::Index) -> i64 {
    index
        .connection()
        .query_row("SELECT COUNT(*) FROM diagnostics", [], |row| row.get(0))
        .expect("count diagnostics")
}

fn source_paths(index: &agendar_core::index::Index) -> Vec<(String, String)> {
    let mut stmt = index
        .connection()
        .prepare("SELECT path, health FROM source_files ORDER BY path")
        .expect("prepare source_files");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query source_files")
        .map(|row| row.expect("row"))
        .collect()
}

fn event_source_paths(index: &agendar_core::index::Index) -> Vec<String> {
    let mut stmt = index
        .connection()
        .prepare("SELECT DISTINCT path FROM event_sources ORDER BY path")
        .expect("prepare event_sources");
    stmt.query_map([], |row| row.get(0))
        .expect("query event_sources")
        .map(|row| row.expect("row"))
        .collect()
}

fn raw_event_count(index: &agendar_core::index::Index) -> i64 {
    index
        .connection()
        .query_row("SELECT COUNT(*) FROM raw_events", [], |row| row.get(0))
        .expect("count raw_events")
}

#[test]
fn overlay_first_then_vault_converges_identically_with_zero_diagnostics() {
    let fixture = support::load_fixture("attempts");
    let temp = tempfile::tempdir().expect("tempdir");
    let vault_dir = temp.path().join("vault");
    let data_dir = temp.path().join("data");

    let (service, _) = Service::init(&vault_dir, &data_dir).expect("service init");
    let overlay_root = service
        .overlay_root()
        .expect("default peer-cache overlay root configured")
        .to_path_buf();
    assert_eq!(
        overlay_root,
        service.local().peer_cache_dir(service.vault().id())
    );
    assert!(
        !overlay_root.exists(),
        "agendar-core must not create overlay_root"
    );

    let empty_cursor = current_source_digest(service.vault()).expect("empty cursor");

    let mut rel_paths = std::collections::BTreeSet::new();
    for event in &fixture.events {
        rel_paths.insert(write_event_to_root(&overlay_root, event, 1));
    }

    let overlay_cursor = current_source_digest(service.vault()).expect("overlay cursor");
    assert_ne!(
        empty_cursor, overlay_cursor,
        "cursor_digest must change when overlay events arrive"
    );

    let fresh_overlay = service.refresh(fixture.as_of, false).expect("refresh");
    let overlay_digest = event_set_digest(&fresh_overlay.index);
    let overlay_state_json =
        canonical_json(&serde_json::to_value(&fresh_overlay.state).expect("state json"));
    assert_eq!(diagnostic_count(&fresh_overlay.index), 0);
    assert!(
        source_paths(&fresh_overlay.index)
            .iter()
            .all(|(path, health)| is_overlay_path(path) && health == "ok"),
        "expected only healthy overlay source rows"
    );
    for rel in &rel_paths {
        assert!(
            event_source_paths(&fresh_overlay.index).contains(&overlay_stored_path(rel)),
            "expected overlay provenance row for {rel}"
        );
    }

    for event in &fixture.events {
        write_event_to_root(service.vault().root(), event, 1);
    }

    let dual_cursor = current_source_digest(service.vault()).expect("dual cursor");
    assert_ne!(overlay_cursor, dual_cursor);

    let fresh_dual = service.refresh(fixture.as_of, false).expect("dual refresh");
    let dual_digest = event_set_digest(&fresh_dual.index);
    let dual_state_json =
        canonical_json(&serde_json::to_value(&fresh_dual.state).expect("dual state json"));

    assert_eq!(overlay_digest, dual_digest);
    assert_eq!(overlay_state_json, dual_state_json);
    assert_eq!(diagnostic_count(&fresh_dual.index), 0);
}

#[test]
fn overlay_gc_quietly_retires_rows_and_rebuild_matches_event_set_digest() {
    let fixture = support::load_fixture("attempts");
    let temp = tempfile::tempdir().expect("tempdir");
    let vault_dir = temp.path().join("vault");
    let data_dir = temp.path().join("data");
    let overlay_dir = temp.path().join("overlay");
    fs::create_dir_all(&overlay_dir).expect("overlay dir");

    let local = LocalPaths::new(&data_dir).expect("local paths");
    let mut ids = UlidIdSource;
    let vault = Vault::init(&vault_dir, &SystemClock, &mut ids)
        .expect("vault init")
        .with_overlay_root(&overlay_dir)
        .expect("attach overlay");

    for event in &fixture.events {
        write_event_to_root(&overlay_dir, event, 1);
    }
    let mut index = open_index(&local, &vault).expect("open index");
    ingest(&vault, &mut index, &[], fixture.as_of).expect("overlay ingest");
    let initial_digest = event_set_digest(&index);
    let initial_raw_count = raw_event_count(&index);
    assert!(initial_raw_count > 0);
    assert_eq!(diagnostic_count(&index), 0);

    let rebuilt_overlay_only =
        rebuild(&vault, &local, fixture.as_of).expect("rebuild with overlay-only events");
    assert_eq!(event_set_digest(&rebuilt_overlay_only), initial_digest);
    assert_eq!(diagnostic_count(&rebuilt_overlay_only), 0);
    drop(rebuilt_overlay_only);

    for event in &fixture.events {
        write_event_to_root(vault.root(), event, 1);
    }
    let dual_cursor = current_source_digest(&vault).expect("dual cursor");
    let report = ingest_unless_current_until(&vault, &mut index, &dual_cursor, fixture.as_of, None)
        .expect("dual ingest");
    assert!(report.is_some());
    assert_eq!(event_set_digest(&index), initial_digest);
    assert_eq!(diagnostic_count(&index), 0);

    let rebuilt_dual = rebuild(&vault, &local, fixture.as_of).expect("rebuild with dual roots");
    assert_eq!(event_set_digest(&rebuilt_dual), initial_digest);
    assert_eq!(diagnostic_count(&rebuilt_dual), 0);
    drop(rebuilt_dual);

    fs::remove_dir_all(overlay_dir.join("projects")).expect("gc overlay files");

    let gc_cursor = current_source_digest(&vault).expect("gc cursor");
    assert_ne!(dual_cursor, gc_cursor);
    let gc_report =
        ingest_unless_current_until(&vault, &mut index, &gc_cursor, fixture.as_of, None)
            .expect("gc ingest");
    assert!(gc_report.is_some());

    let sources = source_paths(&index);
    assert!(
        sources.iter().all(|(path, _)| !is_overlay_path(path)),
        "overlay source_files rows must be retired: {sources:?}"
    );
    assert!(
        sources.iter().all(|(_, health)| health == "ok"),
        "no missing health rows allowed after overlay GC: {sources:?}"
    );
    let es_paths = event_source_paths(&index);
    assert!(
        es_paths.iter().all(|path| !is_overlay_path(path)),
        "overlay event_sources rows must be retired: {es_paths:?}"
    );
    assert_eq!(diagnostic_count(&index), 0);
    assert_eq!(raw_event_count(&index), initial_raw_count);
    assert_eq!(event_set_digest(&index), initial_digest);

    assert!(
        ingest_unless_current_until(&vault, &mut index, &gc_cursor, fixture.as_of, None)
            .expect("noop ingest")
            .is_none()
    );

    let rebuilt = rebuild(&vault, &local, fixture.as_of).expect("rebuild after gc");
    assert_eq!(event_set_digest(&rebuilt), initial_digest);
    assert_eq!(diagnostic_count(&rebuilt), 0);
}

#[test]
fn overlay_blob_fallback_verifies_digest_length_and_rejects_tampering() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault_dir = temp.path().join("vault");
    let overlay_dir = temp.path().join("overlay");
    fs::create_dir_all(&overlay_dir).expect("overlay dir");

    let mut ids = UlidIdSource;
    let vault = Vault::init(&vault_dir, &SystemClock, &mut ids)
        .expect("vault init")
        .with_overlay_root(&overlay_dir)
        .expect("attach overlay");

    let project = ProjectSlug::parse("demo").expect("project");
    let host = HostId::parse("h-01j00000000000000000000001").expect("host");
    let payload = b"# Fast-path report\nverified bytes\n";
    let sha256 = Sha256::from_bytes(payload);
    let blob = BlobRef {
        host: host.clone(),
        sha256: sha256.clone(),
        ext: BlobExt::Md,
        bytes: payload.len() as u64,
    };
    let rel = blob_relative_path(&project, &host, &sha256, BlobExt::Md);
    let vault_blob = vault.root().join(&rel);
    let overlay_blob = overlay_dir.join(&rel);

    let missing = read_blob(&vault, &project, &blob).expect_err("missing blob");
    assert_eq!(missing.code(), ErrorCode::NotFound);
    assert_eq!(missing.detail(), Some("blob_missing"));

    fs::create_dir_all(overlay_blob.parent().expect("parent")).expect("overlay blob parent");
    fs::write(&overlay_blob, payload).expect("write valid overlay blob");
    let read = read_blob(&vault, &project, &blob).expect("read from overlay");
    assert_eq!(read, payload);
    let resolved = verified_blob_path(&vault, &project, &blob).expect("verified overlay path");
    assert_eq!(resolved, overlay_blob.canonicalize().expect("canonical"));

    let plain_vault = vault.clone().without_overlay_root();
    assert_eq!(
        read_blob_with_overlay(&plain_vault, Some(&overlay_dir), &project, &blob)
            .expect("explicit overlay read"),
        payload
    );

    let mut bad_digest = payload.to_vec();
    bad_digest[0] ^= 0xff;
    fs::write(&overlay_blob, &bad_digest).expect("write bad digest");
    let err = read_blob(&vault, &project, &blob).expect_err("tampered digest rejected");
    assert_eq!(err.code(), ErrorCode::BlobCorrupt);

    fs::write(&overlay_blob, b"short").expect("write short blob");
    let err = read_blob(&vault, &project, &blob).expect_err("tampered length rejected");
    assert_eq!(err.code(), ErrorCode::BlobCorrupt);

    #[cfg(unix)]
    {
        let external = temp.path().join("external.md");
        fs::write(&external, payload).expect("write external");
        fs::remove_file(&overlay_blob).expect("remove overlay blob");
        std::os::unix::fs::symlink(&external, &overlay_blob).expect("symlink blob");
        let err = read_blob(&vault, &project, &blob).expect_err("symlink blob rejected");
        assert_eq!(err.code(), ErrorCode::BlobCorrupt);
        fs::remove_file(&overlay_blob).expect("remove symlink");
    }

    fs::write(&overlay_blob, b"corrupt").expect("write corrupt overlay");
    fs::create_dir_all(vault_blob.parent().expect("vault blob parent")).expect("vault parent");
    fs::write(&vault_blob, payload).expect("write valid vault blob");
    assert_eq!(
        read_blob(&vault, &project, &blob).expect("vault wins"),
        payload
    );
    assert_eq!(
        verified_blob_path(&vault, &project, &blob).expect("vault path wins"),
        vault_blob
    );
}

#[test]
fn overlay_root_overlapping_vault_or_symlink_is_rejected() {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = temp.path().join("parent");
    let vault_dir = parent.join("vault");
    fs::create_dir_all(&vault_dir).expect("vault dir");

    let mut ids = UlidIdSource;
    let vault = Vault::init(&vault_dir, &SystemClock, &mut ids).expect("vault init");

    let err = validate_overlay_root(vault.root(), vault.root()).expect_err("same dir");
    assert_eq!(err.code(), ErrorCode::Validation);
    assert_eq!(err.detail(), Some("overlay_vault_overlap"));

    let child = vault.root().join("peer-cache");
    let err = vault
        .clone()
        .with_overlay_root(&child)
        .expect_err("non-existent child dir");
    assert_eq!(err.detail(), Some("overlay_vault_overlap"));
    fs::create_dir_all(&child).expect("create child");
    let err = vault
        .clone()
        .with_overlay_root(&child)
        .expect_err("existing child dir");
    assert_eq!(err.detail(), Some("overlay_vault_overlap"));

    let err = vault
        .clone()
        .with_overlay_root(&parent)
        .expect_err("parent dir");
    assert_eq!(err.detail(), Some("overlay_vault_overlap"));

    let file = temp.path().join("not-a-dir");
    fs::write(&file, b"hello").expect("write file");
    let err = vault
        .clone()
        .with_overlay_root(&file)
        .expect_err("regular file");
    assert_eq!(err.detail(), Some("not_a_directory"));

    #[cfg(unix)]
    {
        let outside = temp.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        let link_outside = temp.path().join("link-outside");
        std::os::unix::fs::symlink(&outside, &link_outside).expect("symlink outside");
        let err = vault
            .clone()
            .with_overlay_root(&link_outside)
            .expect_err("symlink outside");
        assert_eq!(err.detail(), Some("overlay_symlink"));

        let link_vault = temp.path().join("link-vault");
        std::os::unix::fs::symlink(vault.root(), &link_vault).expect("symlink vault");
        let err = vault
            .clone()
            .with_overlay_root(&link_vault)
            .expect_err("symlink vault");
        assert_eq!(err.detail(), Some("overlay_symlink"));
    }
}

#[test]
fn vault_watch_wakes_promptly_on_write_inside_overlay_root() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault_dir = temp.path().join("vault");
    let overlay_dir = temp.path().join("overlay");
    let overlay_host_dir = overlay_dir.join("projects/demo/peer-host");
    fs::create_dir_all(&overlay_host_dir).expect("overlay host dir");

    let mut ids = UlidIdSource;
    let vault = Vault::init(&vault_dir, &SystemClock, &mut ids)
        .expect("vault init")
        .with_overlay_root(&overlay_dir)
        .expect("attach overlay");

    let watch = VaultWatch::start(&vault).expect("start dual-root watch");
    let overlay_file = vault
        .overlay_root()
        .expect("canonical overlay root")
        .join("projects/demo/peer-host/operator.jsonl");
    fs::write(&overlay_file, b"{}\n").expect("write overlay file");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut woke = false;
    let mut named = false;
    while !named && Instant::now() < deadline {
        let (outcome, changes) = watch.wait_changes(Duration::from_secs(1));
        if outcome == WaitOutcome::Changed {
            woke = true;
            if changes.paths.contains(&overlay_file) {
                named = true;
            }
        }
    }
    assert!(woke, "VaultWatch did not wake on overlay write");
    assert!(named, "VaultWatch did not report the written overlay path");
}
