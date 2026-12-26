use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::plugins::attachments::AttachmentStore;
use crate::plugins::manifest::verified_theme_plugins;
use crate::plugins::record::{InstallRecordStore, PackSource, RecordChange};
use crate::plugins::serve::{FileKind, MountTable, RegisteredMount, current_policy_platform};
use crate::plugins::standalone::{resolve_theme, standalone_enabled, verify_standalone_dir};
use crate::themes::{MAX_THEME_JSON_BYTES, is_valid_slug, read_confined};

#[derive(Debug, Clone, Deserialize)]
pub struct ThemePluginRequest {
    #[serde(rename = "themeSlug")]
    pub theme_slug: String,
    #[serde(rename = "pluginId")]
    pub plugin_id: String,
}

#[derive(Debug, Serialize)]
pub struct MountManifest {
    pub id: String,
    pub version: String,
    pub api: u64,
    pub slots: Value,
    pub entry: String,
}

#[derive(Debug, Serialize)]
pub struct ThemePluginMount {
    #[serde(flatten)]
    pub mount: RegisteredMount,
    pub manifest: MountManifest,
    pub grants: Vec<String>,
    pub digest: String,
    pub changed: bool,
}

pub fn mount_verified_theme_plugin(
    table: &MountTable,
    data_root: &Path,
    request: &ThemePluginRequest,
) -> Result<ThemePluginMount, String> {
    if !is_valid_slug(&request.theme_slug) {
        return Err("The theme plugin could not be found.".to_owned());
    }
    let themes = fs::canonicalize(data_root.join("themes"))
        .map_err(|_| "The theme plugin could not be found.".to_owned())?;
    let dir = fs::canonicalize(themes.join(&request.theme_slug))
        .map_err(|_| "The theme plugin could not be found.".to_owned())?;
    if !dir.starts_with(&themes) || dir == themes || !dir.is_dir() {
        return Err("The theme plugin could not be found.".to_owned());
    }
    let bytes = read_confined(&dir, Path::new("theme.json"), MAX_THEME_JSON_BYTES)
        .map_err(|_| "The theme plugin manifest could not be read.".to_owned())?;
    let raw: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "The theme plugin manifest is invalid.".to_owned())?;
    let object = raw
        .as_object()
        .ok_or_else(|| "The theme plugin manifest is invalid.".to_owned())?;
    let (fields, mut embedded_snapshots) = verified_theme_plugins(&dir, object);
    let (standalone, _) = verify_standalone_dir(&data_root.join("plugins"));
    let attachments =
        AttachmentStore::load(data_root).unwrap_or_else(|_| AttachmentStore::empty(data_root));
    let resolution = resolve_theme(
        &dir,
        &request.theme_slug,
        &fields,
        &standalone,
        &attachments,
        standalone_enabled(),
    );
    let selected = resolution
        .selection
        .as_ref()
        .and_then(|selection| selection.plugin.as_ref())
        .filter(|plugin| plugin.id == request.plugin_id && plugin.runnable)
        .ok_or_else(|| "The theme plugin could not be found.".to_owned())?;
    let (manifest, snapshot, source, pack_slug, record_digest) =
        if let Some(resolved) = resolution.standalone {
            let pack_slug = resolved.pack_slug.clone();
            let record_digest = standalone
                .iter()
                .find(|pack| pack.pack.slug == pack_slug)
                .and_then(|pack| pack.pack.plugin.as_ref())
                .map(|plugin| plugin.digest.clone())
                .ok_or_else(|| "The theme plugin failed verification.".to_owned())?;
            (
                resolved.manifest,
                resolved.snapshot,
                PackSource::Standalone,
                pack_slug,
                record_digest,
            )
        } else {
            let (manifest, snapshot) = embedded_snapshots
                .remove(&selected.id)
                .ok_or_else(|| "The theme plugin failed verification.".to_owned())?;
            let record_digest = snapshot.digest.clone();
            (
                manifest,
                snapshot,
                PackSource::Theme,
                request.theme_slug.clone(),
                record_digest,
            )
        };

    let mut records = InstallRecordStore::load(data_root)?;
    let change = records.observe(source, &pack_slug, &manifest.id, &record_digest, true);
    records.save()?;

    let files = snapshot
        .files
        .into_iter()
        .map(|(path, bytes)| {
            FileKind::for_path(&path)
                .map(|kind| (path, bytes, kind))
                .ok_or_else(|| "The theme plugin failed verification.".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let grants = manifest.capabilities.clone();
    let mount = table.register_mount(files, grants.iter().any(|grant| grant == "wasm"))?;
    Ok(ThemePluginMount {
        mount,
        manifest: MountManifest {
            id: manifest.id,
            version: manifest.version,
            api: manifest.api,
            slots: serde_json::json!({ "studio.actors": 1 }),
            entry: manifest.entry,
        },
        grants,
        digest: snapshot.digest,
        changed: change == RecordChange::Changed,
    })
}

pub fn dispose_mount_url(table: &MountTable, mount_url: &str) -> Result<(), String> {
    let origin = match current_policy_platform() {
        crate::plugins::serve::PolicyPlatform::Custom => "agendar-plugin://localhost/",
        crate::plugins::serve::PolicyPlatform::Windows => "http://agendar-plugin.localhost/",
    };
    let token = mount_url
        .strip_prefix(origin)
        .and_then(|path| path.strip_suffix("/runner.html"))
        .filter(|token| {
            token.len() == 32
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .ok_or_else(|| "Invalid plugin mount".to_owned())?;
    table.dispose_mount(token);
    Ok(())
}

#[tauri::command]
pub async fn mount_theme_plugin(
    request: ThemePluginRequest,
    window: tauri::WebviewWindow,
    table: tauri::State<'_, MountTable>,
    host: tauri::State<'_, crate::commands::HostHandle>,
) -> Result<ThemePluginMount, String> {
    crate::commands::caller(&window, "mount_theme_plugin").map_err(|error| error.message)?;
    if !crate::plugins::serve::plugins_enabled() {
        return Err("Theme plugins are unavailable on this platform".to_owned());
    }
    let table = table.inner().clone();
    let data_root = host.host.data_root().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        mount_verified_theme_plugin(&table, &data_root, &request)
    })
    .await
    .map_err(|_| "The theme plugin mount did not complete".to_owned())?
}

#[tauri::command]
pub fn dispose_plugin_mount(
    mount_url: String,
    window: tauri::WebviewWindow,
    table: tauri::State<'_, MountTable>,
) -> Result<(), String> {
    crate::commands::caller(&window, "dispose_plugin_mount").map_err(|error| error.message)?;
    if !crate::plugins::serve::plugins_enabled() {
        return Err("Theme plugins are unavailable on this platform".to_owned());
    }
    dispose_mount_url(&table, &mount_url)
}

#[cfg(test)]
mod tests;
