use std::fs;

use serde_json::{Map, Value, json};
use tempfile::TempDir;

use super::*;

const ENTRY_BYTES: &[u8] = b"export function activate() {}\n";
const ENTRY_HASH: &str = "e4329db679655f9238a43b326dbbd45de81ad1c7760ecdc528a387f0e336b045";
const VALID_DIGEST: &str = "fc78bd45fc3cc7a71e101e93ade350a8e01677d18557347251f176265e3a9121";

fn valid_manifest() -> Value {
    json!({
        "id": "example.engine",
        "version": "1.0.0",
        "api": 1,
        "slots": {"studio.actors": 1},
        "entry": "plugin/main.mjs",
        "files": {"plugin/main.mjs": ENTRY_HASH},
        "capabilities": ["webgl2", "wasm"],
        "name": "Example engine",
        "built_by": "example-packer 1.0"
    })
}

fn valid_pack() -> (TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("pack");
    fs::create_dir_all(dir.join("plugin")).expect("plugin dir");
    fs::write(dir.join("plugin/main.mjs"), ENTRY_BYTES).expect("entry");
    (root, dir)
}

fn parsed(manifest: Value) -> PluginManifest {
    let parsed = parse_manifest(&manifest);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    parsed.manifest.expect("manifest")
}

fn codes(errors: &[ThemePluginError]) -> Vec<PluginErrorCode> {
    errors.iter().map(|error| error.code).collect()
}

#[test]
fn valid_manifest_verifies_and_has_the_spec_canonical_digest() {
    let (_root, dir) = valid_pack();
    let manifest = parsed(valid_manifest());
    assert_eq!(snapshot_digest(&manifest), VALID_DIGEST);
    let verified = verify_plugin(&dir, &manifest);
    assert!(verified.errors.is_empty(), "{:?}", verified.errors);
    let snapshot = verified.snapshot.expect("verified snapshot");
    assert_eq!(snapshot.digest, VALID_DIGEST);
    assert_eq!(snapshot.files["plugin/main.mjs"], ENTRY_BYTES);
}

#[test]
fn hidden_names_are_plain_paths_but_dot_components_are_not() {
    let root = tempfile::tempdir().expect("pack");
    fs::create_dir_all(root.path().join("plugin/.hidden")).expect("hidden dir");
    fs::write(root.path().join("plugin/.hidden/main.mjs"), ENTRY_BYTES).expect("entry");
    let mut raw = valid_manifest();
    raw["entry"] = json!("plugin/.hidden/main.mjs");
    raw["files"] = json!({"plugin/.hidden/main.mjs": ENTRY_HASH});
    let manifest = parsed(raw);
    assert!(verify_plugin(root.path(), &manifest).snapshot.is_some());
}

#[test]
fn standalone_manifest_uses_the_common_shape() {
    let wrapper = json!({"format": "agendar-plugin-pack/1", "plugin": valid_manifest()});
    let parsed = parse_standalone_pack("example-engine", wrapper.to_string().as_bytes());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    assert_eq!(parsed.manifest.expect("plugin").id, "example.engine");
    assert!(
        parse_standalone_pack("Bad slug", wrapper.to_string().as_bytes())
            .manifest
            .is_none()
    );

    let wrong = json!({"format": "other/1", "plugin": valid_manifest()});
    assert!(
        parse_standalone_manifest(wrong.to_string().as_bytes())
            .manifest
            .is_none()
    );
    assert!(
        parse_standalone_manifest(br#"{"format":"agendar-plugin-pack/1"}"#)
            .manifest
            .is_none()
    );
}

#[test]
fn ids_versions_api_capabilities_and_metadata_are_validated() {
    for id in ["", "ab", "UPPER.case", "has_underscore", &"a".repeat(65)] {
        let mut raw = valid_manifest();
        raw["id"] = json!(id);
        assert!(codes(&parse_manifest(&raw).errors).contains(&PluginErrorCode::InvalidId));
    }
    for id in ["abc", "a.b-c", &"a".repeat(64)] {
        let mut raw = valid_manifest();
        raw["id"] = json!(id);
        assert!(!codes(&parse_manifest(&raw).errors).contains(&PluginErrorCode::InvalidId));
    }

    let mut raw = valid_manifest();
    raw["version"] = json!("x".repeat(65));
    assert!(codes(&parse_manifest(&raw).errors).contains(&PluginErrorCode::InvalidVersion));
    for api in [json!(2), json!(1.0), json!("1")] {
        let mut raw = valid_manifest();
        raw["api"] = api;
        assert!(codes(&parse_manifest(&raw).errors).contains(&PluginErrorCode::UnsupportedApi));
    }
    let mut raw = valid_manifest();
    raw["capabilities"] = json!(["network"]);
    assert!(codes(&parse_manifest(&raw).errors).contains(&PluginErrorCode::UnknownCapability));
    let mut raw = valid_manifest();
    raw["name"] = json!("bad\nname");
    assert!(codes(&parse_manifest(&raw).errors).contains(&PluginErrorCode::InvalidMetadata));
}

#[test]
fn every_path_rule_and_allowed_extension_is_enforced() {
    for path in [
        "/absolute/main.mjs",
        "../main.mjs",
        "plugin/../main.mjs",
        "./plugin/main.mjs",
        "plugin/./main.mjs",
        "plugin//main.mjs",
        "plugin\\main.mjs",
        "C:/main.mjs",
        "plugin/main.html",
        "plugin/main.svg",
        "plugin/main.txt",
        "plugin/main",
    ] {
        let mut raw = valid_manifest();
        raw["entry"] = json!(path);
        raw["files"] = json!({path: ENTRY_HASH});
        let errors = parse_manifest(&raw).errors;
        assert!(
            codes(&errors).contains(&PluginErrorCode::InvalidPath)
                || codes(&errors).contains(&PluginErrorCode::UnsupportedFileType),
            "{path}: {errors:?}"
        );
        assert!(errors.iter().all(|error| !error.message.contains(path)));
    }

    for path in [
        "plugin/main.mjs",
        "plugin/main.js",
        "plugin/engine.wasm",
        "plugin/data.json",
        "plugin/image.png",
        "plugin/image.webp",
        "plugin/data.bin",
        "plugin/.hidden/main.mjs",
    ] {
        let mut raw = valid_manifest();
        raw["entry"] = json!(path);
        raw["files"] = json!({path: ENTRY_HASH});
        let errors = parse_manifest(&raw).errors;
        assert!(
            !codes(&errors).contains(&PluginErrorCode::InvalidPath),
            "{path}"
        );
        assert!(
            !codes(&errors).contains(&PluginErrorCode::UnsupportedFileType),
            "{path}"
        );
    }
}

#[test]
fn hash_mismatch_bad_magic_and_unlisted_entry_disable_the_plugin() {
    let (_root, dir) = valid_pack();
    let mut raw = valid_manifest();
    raw["files"]["plugin/main.mjs"] = json!("0".repeat(64));
    let manifest = parsed(raw);
    let verified = verify_plugin(&dir, &manifest);
    assert!(codes(&verified.errors).contains(&PluginErrorCode::HashMismatch));
    assert!(verified.snapshot.is_none());

    let mut raw = valid_manifest();
    raw["files"] = json!({"plugin/other.mjs": ENTRY_HASH});
    let unlisted = parse_manifest(&raw);
    assert!(codes(&unlisted.errors).contains(&PluginErrorCode::InvalidEntry));
    let manifest = unlisted.manifest.expect("recoverable manifest");
    assert_ne!(
        snapshot_digest(&manifest),
        snapshot_digest(&parsed(valid_manifest()))
    );

    let image_dir = tempfile::tempdir().expect("image pack");
    fs::write(image_dir.path().join("fake.png"), b"not a png").expect("image");
    let bytes = b"not a png";
    let mut raw = valid_manifest();
    raw["entry"] = json!("fake.png");
    raw["files"] = json!({"fake.png": hex::encode(Sha256::digest(bytes))});
    let manifest = parsed(raw);
    assert!(
        codes(&verify_plugin(image_dir.path(), &manifest).errors)
            .contains(&PluginErrorCode::InvalidImage)
    );
}

#[test]
fn file_count_per_file_size_and_total_size_caps_are_enforced() {
    let mut raw = valid_manifest();
    let files = (0..65)
        .map(|index| (format!("plugin/{index}.mjs"), json!(ENTRY_HASH)))
        .collect::<Map<String, Value>>();
    raw["files"] = json!(files);
    let too_many = parse_manifest(&raw);
    assert!(codes(&too_many.errors).contains(&PluginErrorCode::TooManyFiles));
    let manifest = too_many.manifest.expect("recoverable manifest");
    let (_root, dir) = valid_pack();
    assert!(verify_plugin(&dir, &manifest).snapshot.is_none());

    let (_root, dir) = valid_pack();
    let large = vec![b'x'; MAX_FILE_BYTES as usize + 1];
    fs::write(dir.join("plugin/large.bin"), &large).expect("large file");
    let mut raw = valid_manifest();
    raw["files"]["plugin/large.bin"] = json!(hex::encode(Sha256::digest(&large)));
    let manifest = parsed(raw);
    assert!(codes(&verify_plugin(&dir, &manifest).errors).contains(&PluginErrorCode::FileTooLarge));

    let (_root, dir) = valid_pack();
    let mut raw = valid_manifest();
    let seven_mib = vec![b'x'; 7 * 1024 * 1024];
    let hash = hex::encode(Sha256::digest(&seven_mib));
    for index in 0..5 {
        let path = format!("plugin/blob-{index}.bin");
        fs::write(dir.join(&path), &seven_mib).expect("blob");
        raw["files"][&path] = json!(hash);
    }
    let manifest = parsed(raw);
    assert!(
        codes(&verify_plugin(&dir, &manifest).errors).contains(&PluginErrorCode::PluginTooLarge)
    );
}

#[test]
fn unknown_slots_are_ignored_but_no_usable_slot_is_an_error() {
    let mut with_unknown = valid_manifest();
    with_unknown["slots"]["future.slot"] = json!("not even an integer");
    let parsed = parse_manifest(&with_unknown);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let manifest = parsed.manifest.expect("manifest");
    assert_eq!(manifest.slots.len(), 1);
    assert_eq!(snapshot_digest(&manifest), VALID_DIGEST);

    let mut only_unknown = valid_manifest();
    only_unknown["slots"] = json!({"future.slot": 1});
    assert!(codes(&parse_manifest(&only_unknown).errors).contains(&PluginErrorCode::NoUsableSlot));
}

#[test]
fn digest_is_stable_under_file_order_and_tracks_security_relevant_fields() {
    let original = parsed(valid_manifest());
    let mut reversed = valid_manifest();
    reversed["files"] = json!({
        "plugin/z.bin": ENTRY_HASH,
        "plugin/main.mjs": ENTRY_HASH,
        "plugin/a.json": ENTRY_HASH
    });
    let first = parsed(reversed.clone());
    let second = parsed(json!({
        "id": reversed["id"].clone(),
        "version": reversed["version"].clone(),
        "api": reversed["api"].clone(),
        "slots": reversed["slots"].clone(),
        "entry": reversed["entry"].clone(),
        "files": {
            "plugin/a.json": ENTRY_HASH,
            "plugin/main.mjs": ENTRY_HASH,
            "plugin/z.bin": ENTRY_HASH
        },
        "capabilities": reversed["capabilities"].clone()
    }));
    assert_eq!(snapshot_digest(&first), snapshot_digest(&second));

    let mut variants = Vec::new();
    for (field, value) in [
        ("api", json!(2)),
        ("id", json!("other.engine")),
        ("version", json!("2.0.0")),
        ("entry", json!("plugin/other.mjs")),
        ("slots", json!({"studio.actors": 2})),
        ("capabilities", json!(["wasm"])),
        ("files", json!({"plugin/main.mjs": "0".repeat(64)})),
    ] {
        let mut changed = valid_manifest();
        changed[field] = value;
        variants.push(parse_manifest(&changed).manifest.expect("digest input"));
    }
    for variant in variants {
        assert_ne!(snapshot_digest(&original), snapshot_digest(&variant));
    }

    let mut display_only = valid_manifest();
    display_only["name"] = json!("New display name");
    display_only["built_by"] = json!("another packer");
    assert_eq!(
        snapshot_digest(&original),
        snapshot_digest(&parsed(display_only))
    );
}

#[test]
fn theme_plugins_report_caps_duplicate_ids_and_slot_conflicts_without_skipping_the_theme() {
    let (_root, dir) = valid_pack();
    let mut second = valid_manifest();
    second["id"] = json!("second.engine");
    let mut theme = Map::new();
    theme.insert("plugins".to_owned(), json!([valid_manifest(), second]));
    let loaded = load_theme_plugins(&dir, &theme);
    assert_eq!(loaded.plugins.len(), 2);
    assert!(codes(&loaded.plugin_errors).contains(&PluginErrorCode::SlotConflict));
    assert!(loaded.plugins.iter().all(|plugin| !plugin.runnable));

    let mut theme = Map::new();
    theme.insert(
        "plugins".to_owned(),
        json!([valid_manifest(), valid_manifest()]),
    );
    let loaded = load_theme_plugins(&dir, &theme);
    assert!(codes(&loaded.plugin_errors).contains(&PluginErrorCode::DuplicatePluginId));
    assert!(loaded.plugins.iter().all(|plugin| !plugin.runnable));

    let mut theme = Map::new();
    theme.insert(
        "plugins".to_owned(),
        json!((0..5).map(|_| valid_manifest()).collect::<Vec<_>>()),
    );
    let loaded = load_theme_plugins(&dir, &theme);
    assert_eq!(loaded.plugins.len(), 4);
    assert!(codes(&loaded.plugin_errors).contains(&PluginErrorCode::TooManyPlugins));
}

#[test]
fn attach_is_parsed_but_remains_inactive_and_cannot_claim_an_embedded_slot() {
    let (_root, dir) = valid_pack();
    let mut theme = Map::new();
    theme.insert("plugins".to_owned(), json!([valid_manifest()]));
    theme.insert(
        "attach".to_owned(),
        json!([{
            "plugin": "standalone.engine",
            "slot": "studio.actors",
            "assets": {"room/lighting.json": ENTRY_HASH}
        }]),
    );
    let loaded = load_theme_plugins(&dir, &theme);
    assert_eq!(loaded.attach.len(), 1);
    assert_eq!(loaded.attach[0].plugin, "standalone.engine");
    assert!(codes(&loaded.plugin_errors).contains(&PluginErrorCode::SlotConflict));
    assert!(!loaded.plugins[0].runnable);

    let mut theme = Map::new();
    theme.insert(
        "attach".to_owned(),
        json!(
            (0..5)
                .map(|_| json!({
                    "plugin": "standalone.engine", "slot": "studio.room"
                }))
                .collect::<Vec<_>>()
        ),
    );
    assert!(
        codes(&load_theme_plugins(&dir, &theme).plugin_errors)
            .contains(&PluginErrorCode::TooManyAttachments)
    );
}

#[test]
fn invalid_attachment_fields_and_assets_are_typed_errors() {
    let (_root, dir) = valid_pack();
    for attach in [
        json!({"plugin": "bad_id", "slot": "studio.actors"}),
        json!({"plugin": "standalone.engine", "slot": "future.slot"}),
        json!({"plugin": "standalone.engine", "slot": "studio.actors", "assets": {"../secret.png": ENTRY_HASH}}),
        json!({"plugin": "standalone.engine", "slot": "studio.actors", "assets": {"asset.json": "ABC"}}),
    ] {
        let mut theme = Map::new();
        theme.insert("attach".to_owned(), json!([attach]));
        let loaded = load_theme_plugins(&dir, &theme);
        assert!(loaded.attach.is_empty());
        assert!(!loaded.plugin_errors.is_empty());
    }

    let mut theme = Map::new();
    theme.insert(
        "attach".to_owned(),
        json!([
            {"plugin": "standalone.engine", "slot": "studio.room"},
            {"plugin": "other.engine", "slot": "studio.room"}
        ]),
    );
    let loaded = load_theme_plugins(&dir, &theme);
    assert_eq!(loaded.attach.len(), 1);
    assert!(codes(&loaded.plugin_errors).contains(&PluginErrorCode::InvalidAttachment));
}

#[cfg(unix)]
#[test]
fn symlinks_cannot_escape_the_pack() {
    use std::os::unix::fs::symlink;

    let (_root, dir) = valid_pack();
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("outside.mjs"), ENTRY_BYTES).expect("outside entry");
    symlink(
        outside.path().join("outside.mjs"),
        dir.join("plugin/linked.mjs"),
    )
    .expect("symlink");
    let mut raw = valid_manifest();
    raw["entry"] = json!("plugin/linked.mjs");
    raw["files"] = json!({"plugin/linked.mjs": ENTRY_HASH});
    let manifest = parsed(raw);
    let verified = verify_plugin(&dir, &manifest);
    assert!(codes(&verified.errors).contains(&PluginErrorCode::InvalidPath));
    assert!(verified.snapshot.is_none());
}
