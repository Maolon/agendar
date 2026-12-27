use std::fs;

use super::*;

#[test]
fn attach_detach_and_reload_stay_device_local() {
    let root = tempfile::tempdir().unwrap();
    let mut store = AttachmentStore::load(root.path()).unwrap();
    store
        .set("paper", STUDIO_ACTORS_SLOT, Some("example.engine"))
        .unwrap();
    store.save().unwrap();
    assert_eq!(store.list().len(), 1);
    assert!(!root.path().join("Vault/plugin-attachments.json").exists());

    let mut loaded = AttachmentStore::load(root.path()).unwrap();
    assert_eq!(
        loaded.get("paper", STUDIO_ACTORS_SLOT),
        Some("example.engine")
    );
    loaded.set("paper", STUDIO_ACTORS_SLOT, None).unwrap();
    loaded.save().unwrap();
    assert!(
        AttachmentStore::load(root.path())
            .unwrap()
            .list()
            .is_empty()
    );
}

#[test]
fn removing_a_theme_clears_only_its_attachments() {
    let root = tempfile::tempdir().unwrap();
    let mut store = AttachmentStore::load(root.path()).unwrap();
    store
        .set("paper", STUDIO_ACTORS_SLOT, Some("example.engine"))
        .unwrap();
    store
        .set("other", STUDIO_ACTORS_SLOT, Some("other.engine"))
        .unwrap();
    store.retain_themes([&"other".to_owned()]);
    store.save().unwrap();
    assert_eq!(
        store.list(),
        vec![PluginAttachment {
            theme: "other".to_owned(),
            slot: STUDIO_ACTORS_SLOT.to_owned(),
            plugin: "other.engine".to_owned(),
        }]
    );
    let persisted: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(ATTACHMENT_FILE)).unwrap()).unwrap();
    assert_eq!(persisted["attachments"].as_array().unwrap().len(), 1);
}

#[test]
fn malformed_duplicate_and_wrong_version_files_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join(ATTACHMENT_FILE),
        r#"{"format":"agendar-plugin-attachments/2","attachments":[]}"#,
    )
    .unwrap();
    assert!(AttachmentStore::load(root.path()).is_err());
    fs::write(root.path().join(ATTACHMENT_FILE), r#"{"format":"agendar-plugin-attachments/1","attachments":[{"theme":"paper","slot":"studio.actors","plugin":"bad_id"}]}"#).unwrap();
    assert!(AttachmentStore::load(root.path()).is_err());
}
