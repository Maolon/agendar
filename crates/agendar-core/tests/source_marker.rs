mod support;

use std::path::Path;
use std::time::{Duration, SystemTime};

use agendar_core::index::source_marker::current_source_change_marker;
use agendar_core::vault::{SystemClock, UlidIdSource, Vault, writer_relative_path};
use serde_json::Value;

fn new_vault(path: &Path) -> Vault {
    Vault::init(path, &SystemClock, &mut UlidIdSource).expect("vault init")
}

fn unique(mut event: Value) -> agendar_core::model::Event {
    event["id"] = serde_json::json!(ulid::Ulid::generate().to_string());
    support::parse_value(&event).expect("event")
}

fn settle_sources(root: &Path) {
    let mut pending = vec![root.join("projects")];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(path)
                    .expect("open source")
                    .set_modified(SystemTime::now() - Duration::from_secs(600))
                    .expect("settle source");
            }
        }
    }
}

#[test]
fn marker_tracks_appends_and_another_hosts_create_and_delete() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = new_vault(&temp.path().join("vault"));
    let empty = current_source_change_marker(&vault).expect("empty marker");
    assert!(empty.is_settled());

    let first = unique(support::valid_event("project.declared"));
    support::append_event_to_vault(&vault, &first, 1).expect("first append");
    let recent = current_source_change_marker(&vault).expect("recent marker");
    assert_ne!(recent, empty, "creating a writer changes discovery");
    assert!(!recent.is_settled(), "a recent source fails open");

    settle_sources(vault.root());
    let settled = current_source_change_marker(&vault).expect("settled marker");
    assert!(settled.is_settled());
    let second = unique(support::valid_event("project.declared"));
    support::append_event_to_vault(&vault, &second, 1).expect("second append");
    let appended = current_source_change_marker(&vault).expect("append marker");
    assert_ne!(appended, settled, "an append changes at least the size");

    let mut remote = support::valid_event("project.declared");
    remote["writer"] = serde_json::json!(format!("{}/operator", support::HOST2));
    let remote = unique(remote);
    support::append_event_to_vault(&vault, &remote, 1).expect("remote host append");
    let created = current_source_change_marker(&vault).expect("remote create marker");
    assert_ne!(created, appended, "every host directory is observed");

    let path = vault
        .root()
        .join(writer_relative_path(&remote.project, &remote.writer, 1).expect("writer path"));
    std::fs::remove_file(path).expect("delete scratch source");
    let deleted = current_source_change_marker(&vault).expect("delete marker");
    assert_ne!(deleted, created, "deleting a remote source is observed");
}

#[test]
fn marker_includes_the_configured_read_only_overlay() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = new_vault(&temp.path().join("vault"));
    let overlay = new_vault(&temp.path().join("overlay"));
    let before = current_source_change_marker(&vault).expect("empty marker");
    let event = unique(support::valid_event("project.declared"));
    support::append_event_to_vault(&overlay, &event, 1).expect("overlay append");
    let vault = vault
        .with_overlay_root(overlay.root())
        .expect("attach overlay");
    let with_overlay = current_source_change_marker(&vault).expect("overlay marker");
    assert_ne!(with_overlay, before);

    let path = overlay
        .root()
        .join(writer_relative_path(&event.project, &event.writer, 1).expect("writer path"));
    std::fs::remove_file(path).expect("delete scratch overlay source");
    let removed = current_source_change_marker(&vault).expect("overlay removal marker");
    assert_ne!(removed, with_overlay);
}
