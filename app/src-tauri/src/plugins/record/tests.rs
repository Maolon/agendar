use std::fs;

use super::*;

const FIRST: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const SECOND: &str = "2222222222222222222222222222222222222222222222222222222222222222";

#[test]
fn first_seen_unchanged_and_changed_are_recorded_by_source_pack_and_id() {
    let root = tempfile::tempdir().expect("data root");
    let mut store = InstallRecordStore::load(root.path()).expect("empty store");
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "example.engine",
            FIRST,
            true,
            100
        ),
        RecordChange::FirstSeen
    );
    store.save().expect("first save");
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "example.engine",
            FIRST,
            true,
            200
        ),
        RecordChange::Unchanged
    );
    store.save().expect("unchanged is a no-op");

    let file = root.path().join(RECORD_FILE);
    let bytes = fs::read(&file).expect("record bytes");
    let json: serde_json::Value = serde_json::from_slice(&bytes).expect("record json");
    assert_eq!(json["format"], RECORD_FORMAT);
    assert_eq!(json["installs"][0]["recorded_at"], 100);
    assert!(
        !root
            .path()
            .join("themes/paper/plugin-installs.json")
            .exists()
    );

    let mut store = InstallRecordStore::load(root.path()).expect("reload");
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "example.engine",
            SECOND,
            true,
            300
        ),
        RecordChange::Changed
    );
    store.save().expect("changed save");
    let store = InstallRecordStore::load(root.path()).expect("reloaded change");
    let key = RecordKey {
        source: PackSource::Theme,
        pack: "paper".to_owned(),
        plugin_id: "example.engine".to_owned(),
    };
    assert_eq!(store.records[&key].digest, SECOND);
    assert_eq!(store.records[&key].recorded_at, 300);
}

#[test]
fn keys_are_isolated_and_failed_verification_never_replaces_a_digest() {
    let root = tempfile::tempdir().expect("data root");
    let mut store = InstallRecordStore::load(root.path()).expect("empty");
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "example.engine",
            FIRST,
            true,
            100
        ),
        RecordChange::FirstSeen
    );
    assert_eq!(
        store.observe_at(
            PackSource::Standalone,
            "paper",
            "example.engine",
            SECOND,
            true,
            101
        ),
        RecordChange::FirstSeen
    );
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "other",
            "example.engine",
            SECOND,
            true,
            102
        ),
        RecordChange::FirstSeen
    );
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "other.engine",
            SECOND,
            true,
            103
        ),
        RecordChange::FirstSeen
    );
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "example.engine",
            SECOND,
            false,
            200
        ),
        RecordChange::Changed
    );
    store.save().expect("save");

    let store = InstallRecordStore::load(root.path()).expect("reload");
    let key = RecordKey {
        source: PackSource::Theme,
        pack: "paper".to_owned(),
        plugin_id: "example.engine".to_owned(),
    };
    assert_eq!(store.records[&key].digest, FIRST);
    assert_eq!(store.records[&key].recorded_at, 100);
    assert_eq!(store.records.len(), 4);
}

#[test]
fn first_seen_invalid_plugin_is_not_recorded() {
    let root = tempfile::tempdir().expect("data root");
    let mut store = InstallRecordStore::load(root.path()).expect("empty");
    assert_eq!(
        store.observe_at(
            PackSource::Theme,
            "paper",
            "example.engine",
            FIRST,
            false,
            100
        ),
        RecordChange::FirstSeen
    );
    store.save().expect("nothing to save");
    assert!(!root.path().join(RECORD_FILE).exists());
}

#[test]
fn malformed_or_wrong_version_records_are_rejected() {
    let root = tempfile::tempdir().expect("data root");
    fs::write(root.path().join(RECORD_FILE), "not json").expect("bad record");
    assert!(InstallRecordStore::load(root.path()).is_err());
    fs::write(
        root.path().join(RECORD_FILE),
        r#"{"format":"agendar-plugin-installs/2","installs":[]}"#,
    )
    .expect("wrong version");
    assert!(InstallRecordStore::load(root.path()).is_err());
}
