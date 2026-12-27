use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::http::{Method, Request, StatusCode};

use super::*;
use crate::plugins::record::{InstallRecordStore, PackSource};
use crate::plugins::serve::{current_policy_platform, respond};

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn write_pack(root: &Path, source: &[u8], capabilities: &[&str]) -> Value {
    let theme = root.join("themes/example");
    fs::create_dir_all(theme.join("plugin")).expect("theme folder");
    fs::write(theme.join("plugin/main.mjs"), source).expect("plugin bytes");
    let manifest = json!({
        "id": "example.engine",
        "version": "1.0.0",
        "api": 1,
        "slots": { "studio.actors": 1, "studio.room": 1, "future.slot": 1 },
        "entry": "plugin/main.mjs",
        "files": { "plugin/main.mjs": hash(source) },
        "capabilities": capabilities,
    });
    fs::write(
        theme.join("theme.json"),
        serde_json::to_vec(&json!({ "name": "Example", "plugins": [manifest] })).unwrap(),
    )
    .expect("theme manifest");
    manifest
}

fn request() -> ThemePluginRequest {
    ThemePluginRequest {
        theme_slug: "example".to_owned(),
        plugin_id: "example.engine".to_owned(),
    }
}

#[test]
fn mounts_only_verified_snapshot_with_manifest_grants_and_filtered_slots() {
    let root = tempfile::tempdir().unwrap();
    let source = b"export function activate() {}";
    write_pack(root.path(), source, &["webgl2", "wasm"]);
    let table = MountTable::default();

    let first = mount_verified_theme_plugin(&table, root.path(), &request()).unwrap();
    assert!(!first.changed);
    assert_eq!(first.grants, ["webgl2", "wasm"]);
    assert_eq!(first.manifest.slots, json!({ "studio.actors": 1 }));
    assert_eq!(first.mount.files.len(), 1);
    assert_eq!(table.mount_count(), 1);

    let unchanged = mount_verified_theme_plugin(&table, root.path(), &request()).unwrap();
    assert_eq!(unchanged.digest, first.digest);
    assert!(!unchanged.changed);

    fs::write(
        root.path().join("themes/example/plugin/main.mjs"),
        b"tampered",
    )
    .unwrap();
    let url = &first.mount.files["plugin/main.mjs"];
    let request = Request::builder()
        .method(Method::GET)
        .uri(url)
        .body(Vec::new())
        .unwrap();
    let response = respond(&table, &request, current_policy_platform());
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.body(), source);
}

#[test]
fn verified_digest_change_is_recorded_and_invalid_change_never_mounts() {
    let root = tempfile::tempdir().unwrap();
    write_pack(root.path(), b"export const version = 1;", &["webgl2"]);
    let table = MountTable::default();
    let first = mount_verified_theme_plugin(&table, root.path(), &request()).unwrap();

    let changed_source = b"export const version = 2;";
    let mut manifest = write_pack(root.path(), changed_source, &["wasm"]);
    let changed = mount_verified_theme_plugin(&table, root.path(), &request()).unwrap();
    assert!(changed.changed);
    assert_ne!(changed.digest, first.digest);
    assert_eq!(changed.grants, ["wasm"]);
    assert_eq!(table.mount_count(), 2);

    manifest["files"]["plugin/main.mjs"] = Value::String(hash(b"not the bytes"));
    fs::write(
        root.path().join("themes/example/theme.json"),
        serde_json::to_vec(&json!({ "name": "Example", "plugins": [manifest] })).unwrap(),
    )
    .unwrap();
    assert!(mount_verified_theme_plugin(&table, root.path(), &request()).is_err());
    assert_eq!(table.mount_count(), 2);

    let mut records = InstallRecordStore::load(root.path()).unwrap();
    assert_eq!(
        records.observe(
            PackSource::Theme,
            "example",
            "example.engine",
            &changed.digest,
            true
        ),
        crate::plugins::record::RecordChange::Unchanged
    );
}

fn write_standalone(root: &Path, slug: &str) {
    let dir = root.join("plugins").join(slug);
    fs::create_dir_all(dir.join("plugin")).unwrap();
    let source = b"export function activate() {}";
    fs::write(dir.join("plugin/main.mjs"), source).unwrap();
    fs::write(dir.join("plugin/data.json"), b"plugin data").unwrap();
    fs::write(
        dir.join("plugin.json"),
        serde_json::to_vec(&json!({
            "format": "agendar-plugin-pack/1",
            "plugin": {
                "id": "standalone.engine", "version": "1.0.0", "api": 1,
                "slots": {"studio.actors": 1}, "entry": "plugin/main.mjs",
                "files": {
                    "plugin/main.mjs": hash(source),
                    "plugin/data.json": hash(b"plugin data")
                },
                "capabilities": ["webgl2"]
            }
        }))
        .unwrap(),
    )
    .unwrap();
}

fn write_attached_theme(root: &Path, slug: &str, with_grant: bool) {
    let dir = root.join("themes").join(slug);
    fs::create_dir_all(dir.join("room")).unwrap();
    fs::write(dir.join("room/grant.json"), b"granted").unwrap();
    fs::write(dir.join("room/private.json"), b"private").unwrap();
    let assets = if with_grant {
        json!({"room/grant.json": hash(b"granted")})
    } else {
        json!({})
    };
    fs::write(
        dir.join("theme.json"),
        serde_json::to_vec(&json!({
            "name": slug,
            "attach": [{"plugin": "standalone.engine", "slot": "studio.actors", "assets": assets}]
        }))
        .unwrap(),
    )
    .unwrap();
}

fn standalone_request(theme: &str) -> ThemePluginRequest {
    ThemePluginRequest {
        theme_slug: theme.to_owned(),
        plugin_id: "standalone.engine".to_owned(),
    }
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "plugins run on macOS only")]
fn theme_attachment_serves_exact_verified_files_and_grants_after_disk_mutation() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "checker");
    write_attached_theme(root.path(), "paper", true);
    let table = MountTable::default();
    let mounted =
        mount_verified_theme_plugin(&table, root.path(), &standalone_request("paper")).unwrap();
    assert_eq!(mounted.mount.files.len(), 3);
    assert!(mounted.mount.files.contains_key("theme:room/grant.json"));
    assert!(!mounted.mount.files.contains_key("room/grant.json"));
    assert!(!mounted.mount.files.contains_key("theme:room/private.json"));
    let plugin_digest = crate::plugins::manifest::snapshot_digest(&crate::plugins::manifest::parse_manifest(&json!({
        "id": "standalone.engine", "version": "1.0.0", "api": 1,
        "slots": {"studio.actors": 1}, "entry": "plugin/main.mjs",
        "files": {"plugin/main.mjs": hash(b"export function activate() {}"), "plugin/data.json": hash(b"plugin data")},
        "capabilities": ["webgl2"]
    })).manifest.unwrap());
    let expected = crate::plugins::standalone::attachment_digest(
        &plugin_digest,
        "paper",
        &[(&"room/grant.json".to_owned(), &hash(b"granted"))],
    );
    assert_eq!(mounted.digest, expected);

    fs::write(
        root.path().join("plugins/checker/plugin/data.json"),
        b"tampered",
    )
    .unwrap();
    fs::write(
        root.path().join("themes/paper/room/grant.json"),
        b"tampered",
    )
    .unwrap();
    for (path, expected) in [
        ("plugin/data.json", &b"plugin data"[..]),
        ("theme:room/grant.json", &b"granted"[..]),
    ] {
        let request = Request::builder()
            .method(Method::GET)
            .uri(&mounted.mount.files[path])
            .body(Vec::new())
            .unwrap();
        let response = respond(&table, &request, current_policy_platform());
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.body(), expected);
    }
    let raw = mounted
        .mount
        .mount_url
        .replace("runner.html", "theme:room/private.json");
    let request = Request::builder()
        .method(Method::GET)
        .uri(raw)
        .body(Vec::new())
        .unwrap();
    assert_eq!(
        respond(&table, &request, current_policy_platform()).status(),
        StatusCode::NOT_FOUND
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "plugins run on macOS only")]
fn user_attachment_gets_no_theme_files_and_two_themes_get_independent_mounts() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "checker");
    write_attached_theme(root.path(), "paper", true);
    write_attached_theme(root.path(), "other", true);
    let table = MountTable::default();
    let first =
        mount_verified_theme_plugin(&table, root.path(), &standalone_request("paper")).unwrap();
    let second =
        mount_verified_theme_plugin(&table, root.path(), &standalone_request("other")).unwrap();
    assert_ne!(first.mount.mount_url, second.mount.mount_url);
    assert_ne!(first.mount.nonce, second.mount.nonce);
    assert_ne!(
        first.mount.files["plugin/main.mjs"],
        second.mount.files["plugin/main.mjs"]
    );
    assert_ne!(first.digest, second.digest);

    let mut attachments = crate::plugins::attachments::AttachmentStore::load(root.path()).unwrap();
    attachments
        .set("paper", "studio.actors", Some("standalone.engine"))
        .unwrap();
    attachments.save().unwrap();
    let user =
        mount_verified_theme_plugin(&table, root.path(), &standalone_request("paper")).unwrap();
    assert_eq!(user.mount.files.len(), 2);
    assert!(
        !user
            .mount
            .files
            .keys()
            .any(|path| path.starts_with("theme:"))
    );
}

#[test]
fn dispose_revokes_production_mount_urls() {
    let root = tempfile::tempdir().unwrap();
    write_pack(root.path(), b"export function activate() {}", &[]);
    let table = MountTable::default();
    let mounted = mount_verified_theme_plugin(&table, root.path(), &request()).unwrap();
    let url = mounted.mount.mount_url.clone();
    dispose_mount_url(&table, &url).unwrap();
    assert_eq!(table.mount_count(), 0);
    let request = Request::builder()
        .method(Method::GET)
        .uri(&url)
        .body(Vec::new())
        .unwrap();
    assert_eq!(
        respond(&table, &request, current_policy_platform()).status(),
        StatusCode::NOT_FOUND
    );
}
