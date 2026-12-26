use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::*;
use crate::plugins::manifest::PluginErrorCode;

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn manifest(id: &str, bytes: &[u8]) -> Value {
    json!({
        "id": id, "version": "1.0.0", "api": 1,
        "slots": {"studio.actors": 1}, "entry": "plugin/main.mjs",
        "files": {"plugin/main.mjs": hash(bytes)}, "capabilities": ["webgl2"],
        "name": "Standalone checker", "built_by": "agendar-tests"
    })
}

fn write_standalone(root: &Path, slug: &str, id: &str, bytes: &[u8]) -> Value {
    let dir = root.join("plugins").join(slug);
    fs::create_dir_all(dir.join("plugin")).unwrap();
    fs::write(dir.join("plugin/main.mjs"), bytes).unwrap();
    let manifest = manifest(id, bytes);
    fs::write(
        dir.join("plugin.json"),
        serde_json::to_vec(&json!({
            "format": "agendar-plugin-pack/1", "plugin": manifest,
        }))
        .unwrap(),
    )
    .unwrap();
    manifest
}

fn write_theme(root: &Path, slug: &str, embedded: Option<Value>, attach: Option<Value>) {
    let dir = root.join("themes").join(slug);
    fs::create_dir_all(dir.join("plugin")).unwrap();
    let mut theme = json!({"name": slug});
    if let Some(manifest) = embedded {
        fs::write(
            dir.join("plugin/main.mjs"),
            b"export function activate() {}",
        )
        .unwrap();
        theme["plugins"] = json!([manifest]);
    }
    if let Some(attach) = attach {
        theme["attach"] = json!([attach]);
    }
    fs::write(dir.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
}

fn attach(id: &str) -> Value {
    json!({"plugin": id, "slot": "studio.actors"})
}

fn selected(scan: &ThemeScan, theme: &str) -> ThemePluginSelection {
    scan.packs
        .iter()
        .find(|pack| pack.slug == theme)
        .unwrap()
        .resolved_plugins
        .first()
        .unwrap()
        .clone()
}

fn skips<'a>(scan: &'a ThemeScan, theme: &str) -> Vec<&'a ThemePluginError> {
    scan.packs
        .iter()
        .find(|pack| pack.slug == theme)
        .unwrap()
        .plugin_errors
        .iter()
        .filter(|error| error.code == PluginErrorCode::CandidateSkipped)
        .collect()
}

#[test]
fn standalone_scan_verifies_records_and_prunes_only_deleted_folders() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(
        root.path(),
        "checker",
        "example.engine",
        b"export function activate() {}",
    );
    let first = scan_plugin_catalog(root.path());
    let plugin = first.standalone.packs[0].plugin.as_ref().unwrap();
    assert!(plugin.runnable);
    assert_eq!(plugin.name.as_deref(), Some("Standalone checker"));
    assert!(!plugin.changed);

    let second = scan_plugin_catalog(root.path());
    assert!(!second.standalone.packs[0].plugin.as_ref().unwrap().changed);
    fs::remove_dir_all(root.path().join("plugins/checker")).unwrap();
    let removed = scan_plugin_catalog(root.path());
    assert!(removed.standalone.packs.is_empty());
    assert_eq!(
        removed.standalone.retired_digests,
        std::slice::from_ref(&plugin.digest)
    );
    let records = InstallRecordStore::load(root.path()).unwrap();
    assert!(!records.contains(PackSource::Standalone, "checker", "example.engine"));
}

#[test]
fn broken_standalone_manifest_is_path_free_and_does_not_hide_other_packs() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("plugins/broken")).unwrap();
    fs::write(root.path().join("plugins/broken/plugin.json"), "{bad").unwrap();
    write_standalone(root.path(), "good", "good.engine", b"good");
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(scan.standalone.packs.len(), 2);
    assert!(scan.standalone.packs[0].plugin.is_none());
    assert!(
        scan.standalone.packs[0]
            .plugin_errors
            .iter()
            .all(|error| !error.message.contains("plugin.json"))
    );
    assert!(scan.standalone.packs[1].plugin.as_ref().unwrap().runnable);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "plugins run on macOS only")]
fn precedence_is_user_then_embedded_then_theme_attach_then_fallback() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "user", "user.engine", b"user");
    write_standalone(root.path(), "declared", "declared.engine", b"declared");
    write_theme(
        root.path(),
        "paper",
        Some(manifest(
            "embedded.engine",
            b"export function activate() {}",
        )),
        None,
    );
    let mut attachments = AttachmentStore::load(root.path()).unwrap();
    attachments
        .set("paper", STUDIO_ACTORS_SLOT, Some("user.engine"))
        .unwrap();
    attachments.save().unwrap();
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&scan.themes, "paper").source,
        PluginSelectionSource::UserAttachment
    );
    assert_eq!(
        selected(&scan.themes, "paper").pack_slug.as_deref(),
        Some("user")
    );

    let mut attachments = AttachmentStore::load(root.path()).unwrap();
    attachments.set("paper", STUDIO_ACTORS_SLOT, None).unwrap();
    attachments.save().unwrap();
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&scan.themes, "paper").source,
        PluginSelectionSource::Embedded
    );

    write_theme(root.path(), "other", None, Some(attach("declared.engine")));
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&scan.themes, "other").source,
        PluginSelectionSource::ThemeAttachment
    );

    write_theme(root.path(), "empty", None, None);
    let scan = scan_plugin_catalog(root.path());
    assert!(
        scan.themes
            .packs
            .iter()
            .find(|pack| pack.slug == "empty")
            .unwrap()
            .resolved_plugins
            .is_empty()
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "plugins run on macOS only")]
fn each_skipped_candidate_has_one_note_and_the_next_tier_wins() {
    let root = tempfile::tempdir().unwrap();
    let embedded = Some(manifest(
        "embedded.engine",
        b"export function activate() {}",
    ));
    write_theme(root.path(), "paper", embedded, None);
    let mut attachments = AttachmentStore::load(root.path()).unwrap();
    attachments
        .set("paper", STUDIO_ACTORS_SLOT, Some("missing.engine"))
        .unwrap();
    attachments.save().unwrap();
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&scan.themes, "paper").source,
        PluginSelectionSource::Embedded
    );
    assert_eq!(skips(&scan.themes, "paper").len(), 1);
    assert!(skips(&scan.themes, "paper")[0].message.contains("dangling"));

    write_standalone(root.path(), "broken", "broken.engine", b"broken");
    let manifest_path = root.path().join("plugins/broken/plugin.json");
    let mut wrapper: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    wrapper["plugin"]["files"]["plugin/main.mjs"] = json!("0".repeat(64));
    fs::write(&manifest_path, serde_json::to_vec(&wrapper).unwrap()).unwrap();
    let mut attachments = AttachmentStore::load(root.path()).unwrap();
    attachments
        .set("paper", STUDIO_ACTORS_SLOT, Some("broken.engine"))
        .unwrap();
    attachments.save().unwrap();
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&scan.themes, "paper").source,
        PluginSelectionSource::Embedded
    );
    assert_eq!(skips(&scan.themes, "paper").len(), 1);
    assert!(skips(&scan.themes, "paper")[0].message.contains("broken"));
}

#[test]
fn incompatible_and_turned_off_candidates_fall_through_with_one_note() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "future", "future.engine", b"future");
    let path = root.path().join("plugins/future/plugin.json");
    let mut wrapper: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    wrapper["plugin"]["api"] = json!(2);
    fs::write(&path, serde_json::to_vec(&wrapper).unwrap()).unwrap();
    write_theme(
        root.path(),
        "paper",
        Some(manifest(
            "embedded.engine",
            b"export function activate() {}",
        )),
        None,
    );
    let (standalone, _) = verify_standalone_dir(&root.path().join("plugins"));
    let pack = crate::themes::load_pack(
        &fs::canonicalize(root.path().join("themes")).unwrap(),
        "paper",
    )
    .unwrap();
    let fields = ThemePluginFields {
        plugins: pack.plugins,
        plugin_errors: vec![],
        attach: pack.attach,
    };
    let mut attachments = AttachmentStore::empty(root.path());
    attachments
        .set("paper", STUDIO_ACTORS_SLOT, Some("future.engine"))
        .unwrap();
    let incompatible = resolve_theme(
        &root.path().join("themes/paper"),
        "paper",
        &fields,
        &standalone,
        &attachments,
        true,
    );
    assert_eq!(
        incompatible.selection.unwrap().source,
        PluginSelectionSource::Embedded
    );
    assert_eq!(incompatible.errors.len(), 1);
    assert!(incompatible.errors[0].message.contains("incompatible"));

    let off = resolve_theme(
        &root.path().join("themes/paper"),
        "paper",
        &fields,
        &standalone,
        &attachments,
        false,
    );
    assert_eq!(
        off.selection.unwrap().source,
        PluginSelectionSource::Embedded
    );
    assert_eq!(off.errors.len(), 1);
    assert!(off.errors[0].message.contains("turned off"));
}

#[test]
fn checked_in_standalone_theme_has_the_minimal_studio_requirements() {
    let dir = fs::canonicalize(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../plugin-kit/fixtures/standalone-theme"),
    )
    .unwrap();
    let theme: Value = serde_json::from_slice(&fs::read(dir.join("theme.json")).unwrap()).unwrap();
    assert_eq!(theme["room"]["modular"], json!(true));
    match crate::theme_layout::load_layout(&dir, None) {
        crate::theme_layout::LayoutLoad::Valid(layout) => {
            assert_eq!(layout.grid.cols, 8);
            assert_eq!(layout.grid.spawn, [0, 7]);
        }
        other => panic!("fixture layout must be valid: {other:?}"),
    }
}

#[test]
fn attachment_digest_has_an_independent_canonical_vector_and_sorted_grants() {
    let path = "room/lighting.json".to_owned();
    let hash = "944c27e5b97ab7793e4b6e9ff29384890ece0c7c04d2e2bf81c5f763469cc66b".to_owned();
    let expected = "b504da9b4e205a8701401e82faf98d8ec4320f2ea7563e8f7a69c634fe28c899";
    assert_eq!(
        attachment_digest("base", "paper", &[(&path, &hash)]),
        expected
    );
    let other_path = "room/a.json".to_owned();
    let forward = attachment_digest("base", "paper", &[(&path, &hash), (&other_path, &hash)]);
    let reverse = attachment_digest("base", "paper", &[(&other_path, &hash), (&path, &hash)]);
    assert_eq!(forward, reverse);
    assert_ne!(
        attachment_digest("base", "other", &[(&path, &hash)]),
        expected
    );
    assert_ne!(attachment_digest("base", "paper", &[]), expected);
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "plugins run on macOS only")]
fn theme_grants_are_exact_digest_inputs_and_hash_mismatch_falls_back() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "checker", "example.engine", b"plugin");
    let theme = root.path().join("themes/paper");
    fs::create_dir_all(theme.join("room")).unwrap();
    fs::write(theme.join("room/lighting.json"), b"day").unwrap();
    fs::write(theme.join("room/private.json"), b"private").unwrap();
    let declared = json!({
        "plugin": "example.engine", "slot": "studio.actors",
        "assets": {"room/lighting.json": hash(b"day")}
    });
    write_theme(root.path(), "paper", None, Some(declared.clone()));
    let first = scan_plugin_catalog(root.path());
    let selection = selected(&first.themes, "paper");
    assert_eq!(selection.source, PluginSelectionSource::ThemeAttachment);
    let base = first.standalone.packs[0]
        .plugin
        .as_ref()
        .unwrap()
        .digest
        .clone();
    let expected = attachment_digest(
        &base,
        "paper",
        &[(&"room/lighting.json".to_owned(), &hash(b"day"))],
    );
    assert_eq!(selection.plugin.unwrap().digest, expected);
    assert_ne!(expected, base);

    let other = json!({"plugin": "example.engine", "slot": "studio.actors", "assets": {"room/lighting.json": hash(b"night")}});
    write_theme(root.path(), "other", None, Some(other));
    fs::create_dir_all(root.path().join("themes/other/room")).unwrap();
    fs::write(root.path().join("themes/other/room/lighting.json"), b"day").unwrap();
    let invalid = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&invalid.themes, "other").source,
        PluginSelectionSource::Fallback
    );
    assert_eq!(skips(&invalid.themes, "other").len(), 1);

    fs::remove_dir_all(root.path().join("plugins/checker")).unwrap();
    let removed = scan_plugin_catalog(root.path());
    assert!(removed.standalone.retired_digests.contains(&base));
    assert!(removed.standalone.retired_digests.contains(&expected));
    assert_eq!(
        removed.themes.retired_digests,
        removed.standalone.retired_digests
    );
    assert!(
        scan_plugin_catalog(root.path())
            .standalone
            .retired_digests
            .is_empty()
    );
}

#[test]
fn overlapping_embedded_and_attach_slots_are_a_manifest_fallback() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "checker", "example.engine", b"plugin");
    write_theme(
        root.path(),
        "paper",
        Some(manifest(
            "embedded.engine",
            b"export function activate() {}",
        )),
        Some(attach("example.engine")),
    );
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&scan.themes, "paper").source,
        PluginSelectionSource::Fallback
    );
    assert_eq!(skips(&scan.themes, "paper").len(), 2);
    assert!(
        scan.themes.packs[0]
            .plugin_errors
            .iter()
            .any(|error| error.code == PluginErrorCode::SlotConflict)
    );
}

#[cfg(unix)]
#[test]
fn removal_never_follows_a_pack_or_plugins_root_symlink() {
    use std::os::unix::fs::symlink;

    let sibling = tempfile::tempdir().unwrap();
    write_standalone(sibling.path(), "real", "real.engine", b"real");
    symlink("../real", sibling.path().join("plugins/link")).unwrap();
    assert!(remove_standalone_pack(sibling.path(), "link").is_err());
    assert!(sibling.path().join("plugins/real/plugin.json").exists());
    assert!(sibling.path().join("plugins/link").is_symlink());

    let outside_root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write_standalone(outside_root.path(), "real", "real.engine", b"real");
    fs::create_dir_all(outside.path().join("pack")).unwrap();
    fs::write(outside.path().join("pack/marker"), b"keep").unwrap();
    symlink(
        outside.path().join("pack"),
        outside_root.path().join("plugins/link"),
    )
    .unwrap();
    assert!(remove_standalone_pack(outside_root.path(), "link").is_err());
    assert!(outside.path().join("pack/marker").exists());

    let linked_root = tempfile::tempdir().unwrap();
    fs::create_dir_all(linked_root.path().join("elsewhere/plugins/real")).unwrap();
    fs::write(
        linked_root.path().join("elsewhere/plugins/real/marker"),
        b"keep",
    )
    .unwrap();
    symlink("elsewhere/plugins", linked_root.path().join("plugins")).unwrap();
    assert!(remove_standalone_pack(linked_root.path(), "real").is_err());
    assert!(
        linked_root
            .path()
            .join("elsewhere/plugins/real/marker")
            .exists()
    );
}

#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "plugins run on macOS only")]
fn confirmed_removal_deletes_the_folder_record_and_resolves_the_next_candidate() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "checker", "example.engine", b"plugin");
    write_theme(root.path(), "paper", None, Some(attach("example.engine")));
    let first = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&first.themes, "paper").source,
        PluginSelectionSource::ThemeAttachment
    );
    remove_standalone_pack(root.path(), "checker").unwrap();
    assert!(!root.path().join("plugins/checker").exists());
    let records = InstallRecordStore::load(root.path()).unwrap();
    assert!(!records.contains(PackSource::Standalone, "checker", "example.engine"));
    let removed = scan_plugin_catalog(root.path());
    assert_eq!(
        selected(&removed.themes, "paper").source,
        PluginSelectionSource::Fallback
    );
    assert_eq!(skips(&removed.themes, "paper").len(), 1);
}

#[test]
fn malformed_but_existing_theme_does_not_clear_its_user_attachments() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("themes/broken")).unwrap();
    fs::write(root.path().join("themes/broken/theme.json"), "{bad").unwrap();
    let mut attachments = AttachmentStore::load(root.path()).unwrap();
    attachments
        .set("broken", STUDIO_ACTORS_SLOT, Some("example.engine"))
        .unwrap();
    attachments.save().unwrap();
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(scan.attachments.len(), 1);
    assert_eq!(scan.attachments[0].theme, "broken");
}

#[test]
fn deleting_a_theme_clears_its_user_attachments() {
    let root = tempfile::tempdir().unwrap();
    write_standalone(root.path(), "checker", "example.engine", b"plugin");
    write_theme(root.path(), "paper", None, Some(attach("example.engine")));
    write_theme(root.path(), "other", None, Some(attach("example.engine")));
    let mut attachments = AttachmentStore::load(root.path()).unwrap();
    attachments
        .set("paper", STUDIO_ACTORS_SLOT, Some("example.engine"))
        .unwrap();
    attachments
        .set("other", STUDIO_ACTORS_SLOT, Some("example.engine"))
        .unwrap();
    attachments.save().unwrap();
    fs::remove_dir_all(root.path().join("themes/paper")).unwrap();
    let scan = scan_plugin_catalog(root.path());
    assert_eq!(scan.attachments.len(), 1);
    assert_eq!(scan.attachments[0].theme, "other");
    assert_eq!(AttachmentStore::load(root.path()).unwrap().list().len(), 1);
}

#[test]
fn a_computer_without_plugins_scans_clean_and_nothing_is_written() {
    let root = tempfile::tempdir().unwrap();
    let data_root = root.path().join("data");
    fs::create_dir(&data_root).unwrap();
    let catalog = scan_plugin_catalog(&data_root);
    assert!(catalog.themes.packs.is_empty());
    assert!(catalog.themes.warnings.is_empty());
    assert!(catalog.standalone.packs.is_empty());
    assert!(catalog.standalone.warnings.is_empty());
    assert!(catalog.attachments.is_empty());
    assert_eq!(fs::read_dir(&data_root).unwrap().count(), 0);
}
