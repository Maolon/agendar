use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use agendar_core::model::canonical_json;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::plugins::attachments::{AttachmentStore, PluginAttachment, STUDIO_ACTORS_SLOT};
use crate::plugins::manifest::{
    MAX_FILES_PER_PLUGIN, MAX_PLUGIN_BYTES, MAX_STANDALONE_PACKS, PluginErrorCode, PluginManifest,
    ThemePluginError, ThemePluginFields, ThemePluginInfo, VerifiedSnapshot, parse_standalone_pack,
    read_plugin_file, valid_image_magic, verify_plugin,
};
use crate::plugins::record::{InstallRecordStore, PackSource, RecordChange};
use crate::themes::{MAX_ENTRIES, MAX_THEME_JSON_BYTES, ThemeScan, is_valid_slug, read_confined};

const MAX_PLUGIN_JSON_BYTES: u64 = MAX_THEME_JSON_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StandalonePlugin {
    pub id: String,
    pub version: String,
    pub api: u64,
    pub slots: BTreeMap<String, u64>,
    pub digest: String,
    pub runnable: bool,
    pub changed: bool,
    pub name: Option<String>,
    pub built_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StandalonePack {
    pub slug: String,
    pub plugin: Option<StandalonePlugin>,
    pub plugin_errors: Vec<ThemePluginError>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StandaloneScan {
    pub packs: Vec<StandalonePack>,
    pub warnings: Vec<String>,
    pub retired_digests: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct VerifiedStandalone {
    pub pack: StandalonePack,
    pub manifest: Option<PluginManifest>,
    pub snapshot: Option<VerifiedSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSelectionSource {
    UserAttachment,
    Embedded,
    ThemeAttachment,
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemePluginSelection {
    pub slot: String,
    pub source: PluginSelectionSource,
    pub plugin: Option<ThemePluginInfo>,
    pub pack_slug: Option<String>,
}

#[derive(Debug)]
pub(crate) struct ResolvedStandalone {
    pub pack_slug: String,
    pub manifest: PluginManifest,
    pub snapshot: VerifiedSnapshot,
}

#[derive(Debug)]
pub(crate) struct ThemeResolution {
    pub selection: Option<ThemePluginSelection>,
    pub standalone: Option<ResolvedStandalone>,
    pub errors: Vec<ThemePluginError>,
}

#[derive(Debug)]
pub struct PluginCatalog {
    pub themes: ThemeScan,
    pub standalone: StandaloneScan,
    pub attachments: Vec<PluginAttachment>,
}

pub fn scan_plugin_catalog(data_root: &Path) -> PluginCatalog {
    let mut themes = crate::themes::scan_themes_dir(&data_root.join("themes"));
    let (mut verified, mut standalone_warnings) = verify_standalone_dir(&data_root.join("plugins"));
    let mut standalone = StandaloneScan {
        packs: verified.iter().map(|pack| pack.pack.clone()).collect(),
        warnings: std::mem::take(&mut standalone_warnings),
        retired_digests: Vec::new(),
    };
    let present: BTreeSet<String> = fs::read_dir(data_root.join("plugins"))
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .filter(|slug| is_valid_slug(slug))
                .collect()
        })
        .unwrap_or_else(|_| verified.iter().map(|pack| pack.pack.slug.clone()).collect());
    let mut retired_records = Vec::new();

    match InstallRecordStore::load(data_root) {
        Ok(mut records) => {
            retired_records = records.retain_standalone_packs(&present);
            for pack in &mut themes.packs {
                for plugin in &mut pack.plugins {
                    let change = records.observe(
                        PackSource::Theme,
                        &pack.slug,
                        &plugin.id,
                        &plugin.digest,
                        plugin.runnable,
                    );
                    plugin.changed = change == RecordChange::Changed;
                }
            }
            for pack in &mut standalone.packs {
                if let Some(plugin) = &mut pack.plugin {
                    let change = records.observe(
                        PackSource::Standalone,
                        &pack.slug,
                        &plugin.id,
                        &plugin.digest,
                        plugin.runnable,
                    );
                    plugin.changed = change == RecordChange::Changed;
                }
            }
            if let Err(message) = records.save() {
                standalone.warnings.push(message.clone());
                record_failure(&mut themes, &mut standalone, &message);
            }
        }
        Err(message) => {
            standalone.warnings.push(message.clone());
            record_failure(&mut themes, &mut standalone, &message);
        }
    }
    for (retained, public) in verified.iter_mut().zip(&standalone.packs) {
        retained.pack = public.clone();
    }

    let theme_slugs: Vec<String> = fs::read_dir(data_root.join("themes"))
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .filter(|slug| is_valid_slug(slug))
                .collect()
        })
        .unwrap_or_else(|_| themes.packs.iter().map(|pack| pack.slug.clone()).collect());
    let mut attachments = match AttachmentStore::load(data_root) {
        Ok(store) => store,
        Err(message) => {
            standalone.warnings.push(message);
            AttachmentStore::empty(data_root)
        }
    };
    attachments.retain_themes(theme_slugs.iter());
    if let Err(message) = attachments.save() {
        standalone.warnings.push(message);
    }
    let mut retired_digests = BTreeSet::new();
    for record in retired_records {
        retired_digests.insert(record.digest.clone());
        for pack in &themes.packs {
            for attach in &pack.attach {
                if attach.plugin == record.plugin_id {
                    let grants: Vec<(&String, &String)> = attach.assets.iter().collect();
                    retired_digests.insert(attachment_digest(&record.digest, &pack.slug, &grants));
                }
            }
            if attachments.get(&pack.slug, STUDIO_ACTORS_SLOT) == Some(record.plugin_id.as_str()) {
                retired_digests.insert(attachment_digest(&record.digest, &pack.slug, &[]));
            }
        }
    }
    standalone.retired_digests = retired_digests.into_iter().collect();
    themes.retired_digests = standalone.retired_digests.clone();
    for pack in &mut themes.packs {
        let Ok(dir) = fs::canonicalize(data_root.join("themes").join(&pack.slug)) else {
            continue;
        };
        let fields = ThemePluginFields {
            plugins: pack.plugins.clone(),
            plugin_errors: Vec::new(),
            attach: pack.attach.clone(),
        };
        let resolution = resolve_theme(
            &dir,
            &pack.slug,
            &fields,
            &verified,
            &attachments,
            standalone_enabled(),
        );
        if let Some(selection) = resolution.selection {
            pack.resolved_plugins.push(selection);
        }
        pack.plugin_errors.extend(resolution.errors);
    }
    themes.warnings.extend(standalone.warnings.iter().cloned());
    PluginCatalog {
        themes,
        standalone,
        attachments: attachments.list(),
    }
}

fn record_failure(themes: &mut ThemeScan, standalone: &mut StandaloneScan, message: &str) {
    for pack in &mut themes.packs {
        for plugin in &mut pack.plugins {
            if plugin.runnable {
                plugin.runnable = false;
                pack.plugin_errors.push(
                    ThemePluginError::new(PluginErrorCode::InstallRecord, message)
                        .for_plugin(&plugin.id),
                );
            }
        }
    }
    for pack in &mut standalone.packs {
        if let Some(plugin) = &mut pack.plugin
            && plugin.runnable
        {
            plugin.runnable = false;
            pack.plugin_errors.push(
                ThemePluginError::new(PluginErrorCode::InstallRecord, message)
                    .for_plugin(&plugin.id),
            );
        }
    }
}

pub(crate) fn verify_standalone_dir(plugins: &Path) -> (Vec<VerifiedStandalone>, Vec<String>) {
    let mut packs = Vec::new();
    let mut warnings = Vec::new();
    let Ok(meta) = fs::symlink_metadata(plugins) else {
        return (packs, warnings);
    };
    if !meta.is_dir() {
        warnings.push(
            "The plugins location is not a folder; no standalone packs were loaded.".to_owned(),
        );
        return (packs, warnings);
    }
    let Ok(root) = fs::canonicalize(plugins) else {
        return (packs, warnings);
    };
    let Ok(entries) = fs::read_dir(&root) else {
        warnings.push("The plugins folder could not be read.".to_owned());
        return (packs, warnings);
    };
    let mut slugs = Vec::new();
    let mut invalid = 0_usize;
    for entry in entries.flatten().take(MAX_ENTRIES) {
        match entry.file_name().to_str() {
            Some(name) if is_valid_slug(name) => slugs.push(name.to_owned()),
            Some(name) if name.starts_with('.') => {}
            _ => invalid += 1,
        }
    }
    if invalid > 0 {
        warnings.push(format!(
            "{invalid} plugin folder(s) with an invalid name were skipped."
        ));
    }
    slugs.sort();
    for slug in slugs {
        if packs.len() >= MAX_STANDALONE_PACKS {
            warnings.push(format!(
                "Only the first {MAX_STANDALONE_PACKS} standalone packs were loaded."
            ));
            break;
        }
        packs.push(verify_standalone_pack(&root, &slug));
    }
    (packs, warnings)
}

fn verify_standalone_pack(root: &Path, slug: &str) -> VerifiedStandalone {
    let invalid = |errors: Vec<ThemePluginError>| VerifiedStandalone {
        pack: StandalonePack {
            slug: slug.to_owned(),
            plugin: None,
            plugin_errors: errors,
        },
        manifest: None,
        snapshot: None,
    };
    let Ok(dir) = fs::canonicalize(root.join(slug)) else {
        return invalid(vec![error(
            PluginErrorCode::FileUnreadable,
            "The standalone pack folder could not be read.",
        )]);
    };
    if !dir.starts_with(root) || dir == root || !dir.is_dir() {
        return invalid(vec![error(
            PluginErrorCode::InvalidPath,
            "The standalone pack folder is outside the plugins folder.",
        )]);
    }
    let bytes = match read_confined(&dir, Path::new("plugin.json"), MAX_PLUGIN_JSON_BYTES) {
        Ok(bytes) => bytes,
        Err(_) => {
            return invalid(vec![error(
                PluginErrorCode::InvalidManifest,
                "The standalone plugin manifest could not be read.",
            )]);
        }
    };
    let parsed = parse_standalone_pack(slug, &bytes);
    let Some(manifest) = parsed.manifest else {
        return invalid(parsed.errors);
    };
    let verification = verify_plugin(&dir, &manifest);
    let mut errors: Vec<_> = parsed
        .errors
        .into_iter()
        .chain(verification.errors)
        .map(|error| error.for_plugin(&manifest.id))
        .collect();
    let mut unique = BTreeSet::new();
    errors.retain(|error| unique.insert((error.code, error.message.clone())));
    let snapshot = verification.snapshot.filter(|_| errors.is_empty());
    let runnable = snapshot.is_some();
    let plugin = StandalonePlugin {
        id: manifest.id.clone(),
        version: manifest.version.clone(),
        api: manifest.api,
        slots: manifest.slots.clone(),
        digest: verification.digest,
        runnable,
        changed: false,
        name: manifest.name.clone(),
        built_by: manifest.built_by.clone(),
    };
    VerifiedStandalone {
        pack: StandalonePack {
            slug: slug.to_owned(),
            plugin: Some(plugin),
            plugin_errors: errors,
        },
        manifest: Some(manifest),
        snapshot,
    }
}

pub fn remove_standalone_pack(data_root: &Path, slug: &str) -> Result<(), String> {
    if !is_valid_slug(slug) {
        return Err("The standalone plugin pack could not be found.".to_owned());
    }
    let root = data_root.join("plugins");
    let root_meta = fs::symlink_metadata(&root)
        .map_err(|_| "The standalone plugin pack could not be found.".to_owned())?;
    let dir = root.join(slug);
    let dir_meta = fs::symlink_metadata(&dir)
        .map_err(|_| "The standalone plugin pack could not be found.".to_owned())?;
    if root_meta.file_type().is_symlink()
        || dir_meta.file_type().is_symlink()
        || !root_meta.is_dir()
        || !dir_meta.is_dir()
    {
        return Err(
            "The standalone plugin pack must be a real folder inside a real plugins folder."
                .to_owned(),
        );
    }
    fs::remove_dir_all(&dir)
        .map_err(|_| "The standalone plugin pack could not be removed.".to_owned())?;
    let mut records = InstallRecordStore::load(data_root)?;
    records.remove_standalone_pack(slug);
    records.save()
}

pub const fn standalone_enabled() -> bool {
    crate::plugins::serve::plugins_enabled()
}

pub(crate) fn resolve_theme(
    theme_dir: &Path,
    theme_slug: &str,
    fields: &ThemePluginFields,
    standalone: &[VerifiedStandalone],
    attachments: &AttachmentStore,
    enabled: bool,
) -> ThemeResolution {
    let mut errors = Vec::new();
    let mut had_candidate = false;
    if let Some(id) = attachments.get(theme_slug, STUDIO_ACTORS_SLOT) {
        had_candidate = true;
        match resolve_standalone(theme_dir, theme_slug, id, &[], standalone, enabled, true) {
            Ok(resolved) => return winner(PluginSelectionSource::UserAttachment, resolved, errors),
            Err(problem) => errors.push(skip(id, "The user-attached plugin", &problem)),
        }
    }

    let embedded = fields
        .plugins
        .iter()
        .find(|plugin| plugin.slots.contains_key(STUDIO_ACTORS_SLOT));
    if let Some(plugin) = embedded {
        had_candidate = true;
        if plugin.slots.get(STUDIO_ACTORS_SLOT) == Some(&1) && plugin.runnable {
            return ThemeResolution {
                selection: Some(ThemePluginSelection {
                    slot: STUDIO_ACTORS_SLOT.to_owned(),
                    source: PluginSelectionSource::Embedded,
                    plugin: Some(plugin.clone()),
                    pack_slug: None,
                }),
                standalone: None,
                errors,
            };
        }
        errors.push(skip(
            &plugin.id,
            "The embedded plugin",
            "broken or incompatible",
        ));
    }

    if let Some(attach) = fields
        .attach
        .iter()
        .find(|attach| attach.slot == STUDIO_ACTORS_SLOT)
    {
        had_candidate = true;
        if embedded.is_some() {
            errors.push(skip(
                &attach.plugin,
                "The theme-declared attachment",
                "in conflict with an embedded slot",
            ));
        } else {
            let grants: Vec<(&String, &String)> = attach.assets.iter().collect();
            match resolve_standalone(
                theme_dir,
                theme_slug,
                &attach.plugin,
                &grants,
                standalone,
                enabled,
                false,
            ) {
                Ok(resolved) => {
                    return winner(PluginSelectionSource::ThemeAttachment, resolved, errors);
                }
                Err(problem) => errors.push(skip(
                    &attach.plugin,
                    "The theme-declared attachment",
                    &problem,
                )),
            }
        }
    }

    ThemeResolution {
        selection: had_candidate.then(|| ThemePluginSelection {
            slot: STUDIO_ACTORS_SLOT.to_owned(),
            source: PluginSelectionSource::Fallback,
            plugin: None,
            pack_slug: None,
        }),
        standalone: None,
        errors,
    }
}

fn winner(
    source: PluginSelectionSource,
    resolved: ResolvedStandalone,
    errors: Vec<ThemePluginError>,
) -> ThemeResolution {
    let info = ThemePluginInfo {
        id: resolved.manifest.id.clone(),
        version: resolved.manifest.version.clone(),
        slots: resolved.manifest.slots.clone(),
        digest: resolved.snapshot.digest.clone(),
        runnable: true,
        changed: false,
    };
    ThemeResolution {
        selection: Some(ThemePluginSelection {
            slot: STUDIO_ACTORS_SLOT.to_owned(),
            source,
            plugin: Some(info),
            pack_slug: Some(resolved.pack_slug.clone()),
        }),
        standalone: Some(resolved),
        errors,
    }
}

fn resolve_standalone(
    theme_dir: &Path,
    theme_slug: &str,
    id: &str,
    grants: &[(&String, &String)],
    standalone: &[VerifiedStandalone],
    enabled: bool,
    user: bool,
) -> Result<ResolvedStandalone, String> {
    if !enabled {
        return Err("turned off".to_owned());
    }
    let matches: Vec<_> = standalone
        .iter()
        .filter(|pack| {
            pack.manifest
                .as_ref()
                .is_some_and(|manifest| manifest.id == id)
        })
        .collect();
    if matches.is_empty() {
        return Err(if user { "dangling" } else { "missing" }.to_owned());
    }
    if matches.len() != 1 {
        return Err("ambiguous".to_owned());
    }
    let pack = matches[0];
    let manifest = pack.manifest.as_ref().expect("matched manifest");
    if manifest.api != 1 || manifest.slots.get(STUDIO_ACTORS_SLOT) != Some(&1) {
        return Err("incompatible".to_owned());
    }
    if !pack
        .pack
        .plugin
        .as_ref()
        .is_some_and(|plugin| plugin.runnable)
        || pack.snapshot.is_none()
    {
        return Err("broken".to_owned());
    }
    if manifest.files.keys().any(|path| path.starts_with("theme:")) {
        return Err("using the reserved theme asset namespace".to_owned());
    }
    let Some(plugin_snapshot) = &pack.snapshot else {
        return Err("broken".to_owned());
    };
    let granted = if grants.is_empty() {
        BTreeMap::new()
    } else {
        verify_grants(
            theme_dir,
            grants,
            plugin_snapshot.files.values().map(Vec::len).sum::<usize>(),
        )?
    };
    let digest = attachment_digest(&plugin_snapshot.digest, theme_slug, grants);
    let mut files = plugin_snapshot.files.clone();
    for (path, bytes) in granted {
        files.insert(format!("theme:{path}"), bytes);
    }
    Ok(ResolvedStandalone {
        pack_slug: pack.pack.slug.clone(),
        manifest: manifest.clone(),
        snapshot: VerifiedSnapshot { digest, files },
    })
}

fn verify_grants(
    theme_dir: &Path,
    grants: &[(&String, &String)],
    plugin_bytes: usize,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if grants.len() > MAX_FILES_PER_PLUGIN {
        return Err("granting too many assets".to_owned());
    }
    let mut total = plugin_bytes as u64;
    let mut files = BTreeMap::new();
    for (path, declared_hash) in grants {
        let bytes = read_plugin_file(theme_dir, Path::new(path))
            .map_err(|_| "with an unreadable or oversized theme asset".to_owned())?;
        total = total.saturating_add(bytes.len() as u64);
        if total > MAX_PLUGIN_BYTES {
            return Err("granting assets over the total size cap".to_owned());
        }
        if !valid_image_magic(path, &bytes)
            || hex::encode(Sha256::digest(&bytes)) != **declared_hash
        {
            return Err("with a theme asset hash mismatch".to_owned());
        }
        files.insert((*path).clone(), bytes);
    }
    Ok(files)
}

pub fn attachment_digest(
    plugin_digest: &str,
    theme_slug: &str,
    grants: &[(&String, &String)],
) -> String {
    let mut grants: Vec<[&str; 2]> = grants
        .iter()
        .map(|(path, hash)| [path.as_str(), hash.as_str()])
        .collect();
    grants.sort_by(|a, b| a[0].cmp(b[0]).then(a[1].cmp(b[1])));
    hex::encode(Sha256::digest(
        canonical_json(&json!({
            "plugin": plugin_digest, "theme": theme_slug, "grants": grants,
        }))
        .as_bytes(),
    ))
}

fn skip(id: &str, candidate: &str, problem: &str) -> ThemePluginError {
    ThemePluginError::new(
        PluginErrorCode::CandidateSkipped,
        format!("{candidate} was skipped ({problem}); trying the next candidate."),
    )
    .for_plugin(id)
}

fn error(code: PluginErrorCode, message: &str) -> ThemePluginError {
    ThemePluginError::new(code, message)
}

#[cfg(test)]
mod tests;
