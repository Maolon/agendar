use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path};

use agendar_core::model::canonical_json;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const MAX_PLUGINS_PER_THEME: usize = 4;
pub const MAX_ATTACHMENTS_PER_THEME: usize = 4;
pub const MAX_STANDALONE_PACKS: usize = 32;
pub const MAX_FILES_PER_PLUGIN: usize = 64;
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_PLUGIN_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_VERSION_BYTES: usize = 64;

const SUPPORTED_API: u64 = 1;
const ACTIVE_SLOT: &str = "studio.actors";
const ACTIVE_SLOT_MAJOR: u64 = 1;
const KNOWN_SLOTS: &[&str] = &["studio.actors", "studio.room", "studio.fx", "studio.props"];
const GRANTABLE_CAPABILITIES: &[&str] = &["webgl2", "wasm"];
const ALLOWED_EXTENSIONS: &[&str] = &["mjs", "js", "wasm", "json", "png", "webp", "bin"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginErrorCode {
    InvalidManifest,
    InvalidId,
    InvalidVersion,
    UnsupportedApi,
    InvalidSlots,
    NoUsableSlot,
    InvalidEntry,
    InvalidFiles,
    TooManyFiles,
    FileTooLarge,
    PluginTooLarge,
    InvalidPath,
    UnsupportedFileType,
    InvalidHash,
    FileUnreadable,
    HashMismatch,
    InvalidImage,
    UnknownCapability,
    InvalidMetadata,
    TooManyPlugins,
    DuplicatePluginId,
    SlotConflict,
    TooManyAttachments,
    InvalidAttachment,
    InstallRecord,
    CandidateSkipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemePluginError {
    pub code: PluginErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
}

impl ThemePluginError {
    pub(crate) fn new(code: PluginErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            plugin_id: None,
        }
    }

    pub(crate) fn for_plugin(mut self, id: &str) -> Self {
        self.plugin_id = Some(id.to_owned());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: String,
    pub version: String,
    pub api: u64,
    pub slots: BTreeMap<String, u64>,
    pub entry: String,
    pub files: BTreeMap<String, String>,
    pub capabilities: Vec<String>,
    pub name: Option<String>,
    pub built_by: Option<String>,
}

impl PluginManifest {}

#[derive(Debug, Clone)]
pub struct ParsedManifest {
    pub manifest: Option<PluginManifest>,
    pub errors: Vec<ThemePluginError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSnapshot {
    pub digest: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug)]
pub struct PluginVerification {
    pub digest: String,
    pub errors: Vec<ThemePluginError>,
    pub snapshot: Option<VerifiedSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemePluginInfo {
    pub id: String,
    pub version: String,
    pub slots: BTreeMap<String, u64>,
    pub digest: String,
    pub runnable: bool,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeAttach {
    pub plugin: String,
    pub slot: String,
    pub assets: BTreeMap<String, String>,
}

#[derive(Debug, Default)]
pub struct ThemePluginFields {
    pub plugins: Vec<ThemePluginInfo>,
    pub plugin_errors: Vec<ThemePluginError>,
    pub attach: Vec<ThemeAttach>,
}

pub fn parse_manifest(raw: &Value) -> ParsedManifest {
    let mut errors = Vec::new();
    let Some(object) = raw.as_object() else {
        return ParsedManifest {
            manifest: None,
            errors: vec![ThemePluginError::new(
                PluginErrorCode::InvalidManifest,
                "The plugin manifest must be an object.",
            )],
        };
    };

    let id = match object.get("id").and_then(Value::as_str) {
        Some(id) if is_valid_plugin_id(id) => Some(id.to_owned()),
        _ => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidId,
                "The plugin id must be 3-64 lowercase letters, digits, dots or hyphens.",
            ));
            None
        }
    };
    let version = match object.get("version").and_then(Value::as_str) {
        Some(version) if version.len() <= MAX_VERSION_BYTES => Some(version.to_owned()),
        _ => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidVersion,
                "The plugin version must be text of at most 64 bytes.",
            ));
            None
        }
    };
    let api = match object.get("api").and_then(Value::as_u64) {
        Some(api) => {
            if api != SUPPORTED_API {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::UnsupportedApi,
                    "The plugin API major is not supported by this host.",
                ));
            }
            Some(api)
        }
        None => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::UnsupportedApi,
                "The plugin API must be a supported JSON integer.",
            ));
            None
        }
    };

    let slots = match object.get("slots").and_then(Value::as_object) {
        Some(raw_slots) => {
            let mut slots = BTreeMap::new();
            for (slot, major) in raw_slots {
                if !KNOWN_SLOTS.contains(&slot.as_str()) {
                    continue;
                }
                match major.as_u64() {
                    Some(major) => {
                        slots.insert(slot.clone(), major);
                    }
                    None => errors.push(ThemePluginError::new(
                        PluginErrorCode::InvalidSlots,
                        "A known plugin slot major must be a JSON integer.",
                    )),
                }
            }
            if !slots.contains_key(ACTIVE_SLOT)
                || slots.get(ACTIVE_SLOT) != Some(&ACTIVE_SLOT_MAJOR)
            {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::NoUsableSlot,
                    "The plugin has no usable v1 slot.",
                ));
            }
            Some(slots)
        }
        None => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidSlots,
                "The plugin slots field must be an object.",
            ));
            None
        }
    };

    let entry = match object.get("entry").and_then(Value::as_str) {
        Some(entry) => {
            if let Some(code) = path_problem(entry) {
                errors.push(ThemePluginError::new(
                    code,
                    "The plugin entry path is invalid.",
                ));
            }
            Some(entry.to_owned())
        }
        None => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidEntry,
                "The plugin entry must be a relative module path.",
            ));
            None
        }
    };

    let files = match object.get("files").and_then(Value::as_object) {
        Some(raw_files) => {
            if raw_files.len() > MAX_FILES_PER_PLUGIN {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::TooManyFiles,
                    "The plugin declares more than 64 files.",
                ));
            }
            let mut files = BTreeMap::new();
            for (path, hash) in raw_files {
                if let Some(code) = path_problem(path) {
                    errors.push(ThemePluginError::new(
                        code,
                        "A plugin file path is invalid.",
                    ));
                }
                match hash.as_str() {
                    Some(hash) => {
                        if !is_sha256_hex(hash) {
                            errors.push(ThemePluginError::new(
                                PluginErrorCode::InvalidHash,
                                "A plugin file hash must be 64 lowercase hexadecimal characters.",
                            ));
                        }
                        files.insert(path.clone(), hash.to_owned());
                    }
                    None => errors.push(ThemePluginError::new(
                        PluginErrorCode::InvalidHash,
                        "A plugin file hash must be text.",
                    )),
                }
            }
            Some(files)
        }
        None => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidFiles,
                "The plugin files field must be an object.",
            ));
            None
        }
    };

    if let (Some(entry), Some(files)) = (&entry, &files)
        && !files.contains_key(entry)
    {
        errors.push(ThemePluginError::new(
            PluginErrorCode::InvalidEntry,
            "The plugin entry is not listed in its files.",
        ));
    }

    let capabilities = match object.get("capabilities") {
        None => Some(Vec::new()),
        Some(Value::Array(raw_capabilities)) => {
            let mut capabilities = Vec::with_capacity(raw_capabilities.len());
            let mut valid = true;
            for capability in raw_capabilities {
                match capability.as_str() {
                    Some(capability) => {
                        if !GRANTABLE_CAPABILITIES.contains(&capability) {
                            errors.push(ThemePluginError::new(
                                PluginErrorCode::UnknownCapability,
                                "The plugin requests an unknown or ungrantable capability.",
                            ));
                        }
                        capabilities.push(capability.to_owned());
                    }
                    None => {
                        valid = false;
                        errors.push(ThemePluginError::new(
                            PluginErrorCode::UnknownCapability,
                            "Every requested capability must be text.",
                        ));
                    }
                }
            }
            valid.then_some(capabilities)
        }
        Some(_) => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::UnknownCapability,
                "The plugin capabilities field must be an array.",
            ));
            None
        }
    };

    let metadata = |field: &str, errors: &mut Vec<ThemePluginError>| match object.get(field) {
        None => Some(None),
        Some(Value::String(text)) if is_safe_text(text) => Some(Some(text.clone())),
        Some(_) => {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidMetadata,
                "Plugin display metadata must be non-empty text without control characters.",
            ));
            None
        }
    };
    let name = metadata("name", &mut errors);
    let built_by = metadata("built_by", &mut errors);

    let manifest = match (
        id,
        version,
        api,
        slots,
        entry,
        files,
        capabilities,
        name,
        built_by,
    ) {
        (
            Some(id),
            Some(version),
            Some(api),
            Some(slots),
            Some(entry),
            Some(files),
            Some(capabilities),
            Some(name),
            Some(built_by),
        ) => Some(PluginManifest {
            id,
            version,
            api,
            slots,
            entry,
            files,
            capabilities,
            name,
            built_by,
        }),
        _ => None,
    };
    ParsedManifest { manifest, errors }
}

pub fn parse_standalone_pack(pack_slug: &str, bytes: &[u8]) -> ParsedManifest {
    if !crate::themes::is_valid_slug(pack_slug) {
        return ParsedManifest {
            manifest: None,
            errors: vec![ThemePluginError::new(
                PluginErrorCode::InvalidManifest,
                "The standalone plugin pack folder slug is invalid.",
            )],
        };
    }
    parse_standalone_manifest(bytes)
}

pub fn parse_standalone_manifest(bytes: &[u8]) -> ParsedManifest {
    let raw: Value = match serde_json::from_slice(bytes) {
        Ok(raw) => raw,
        Err(_) => {
            return ParsedManifest {
                manifest: None,
                errors: vec![ThemePluginError::new(
                    PluginErrorCode::InvalidManifest,
                    "The standalone plugin manifest is not valid JSON.",
                )],
            };
        }
    };
    let Some(object) = raw.as_object() else {
        return ParsedManifest {
            manifest: None,
            errors: vec![ThemePluginError::new(
                PluginErrorCode::InvalidManifest,
                "The standalone plugin pack must be an object.",
            )],
        };
    };
    if object.get("format").and_then(Value::as_str) != Some("agendar-plugin-pack/1") {
        return ParsedManifest {
            manifest: None,
            errors: vec![ThemePluginError::new(
                PluginErrorCode::InvalidManifest,
                "The standalone plugin pack format is not supported.",
            )],
        };
    }
    match object.get("plugin") {
        Some(plugin) => parse_manifest(plugin),
        None => ParsedManifest {
            manifest: None,
            errors: vec![ThemePluginError::new(
                PluginErrorCode::InvalidManifest,
                "The standalone plugin pack must contain exactly one plugin manifest.",
            )],
        },
    }
}

pub fn snapshot_digest(manifest: &PluginManifest) -> String {
    let files: Vec<[&str; 2]> = manifest
        .files
        .iter()
        .map(|(path, hash)| [path.as_str(), hash.as_str()])
        .collect();
    let canonical = json!({
        "api": manifest.api,
        "id": manifest.id,
        "version": manifest.version,
        "entry": manifest.entry,
        "slots": manifest.slots,
        "capabilities": manifest.capabilities,
        "files": files,
    });
    hex::encode(Sha256::digest(canonical_json(&canonical).as_bytes()))
}

pub fn verify_plugin(dir: &Path, manifest: &PluginManifest) -> PluginVerification {
    let digest = snapshot_digest(manifest);
    let mut errors = Vec::new();
    let mut files = BTreeMap::new();
    let mut total = 0_u64;

    if !manifest.files.contains_key(&manifest.entry) {
        errors.push(ThemePluginError::new(
            PluginErrorCode::InvalidEntry,
            "The plugin entry is not listed in its files.",
        ));
    }
    if manifest.files.len() > MAX_FILES_PER_PLUGIN {
        errors.push(ThemePluginError::new(
            PluginErrorCode::TooManyFiles,
            "The plugin declares more than 64 files.",
        ));
    } else if let Ok(dir) = fs::canonicalize(dir) {
        for (path, declared_hash) in &manifest.files {
            if let Some(code) = path_problem(path) {
                errors.push(ThemePluginError::new(
                    code,
                    "A plugin file path is invalid.",
                ));
                continue;
            }
            if !is_sha256_hex(declared_hash) {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::InvalidHash,
                    "A plugin file hash must be 64 lowercase hexadecimal characters.",
                ));
                continue;
            }
            let bytes = match read_plugin_file(&dir, Path::new(path)) {
                Ok(bytes) => bytes,
                Err(code) => {
                    errors.push(ThemePluginError::new(
                        code,
                        "A declared plugin file is missing, unreadable, outside the pack or too large.",
                    ));
                    continue;
                }
            };
            total = total.saturating_add(bytes.len() as u64);
            if total > MAX_PLUGIN_BYTES {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::PluginTooLarge,
                    "The plugin's declared files exceed 32 MiB in total.",
                ));
                files.clear();
                break;
            }
            if !valid_image_magic(path, &bytes) {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::InvalidImage,
                    "A declared PNG or WebP plugin file has invalid magic bytes.",
                ));
            }
            if hex::encode(Sha256::digest(&bytes)) != *declared_hash {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::HashMismatch,
                    "A declared plugin file does not match its SHA-256.",
                ));
            }
            files.insert(path.clone(), bytes);
        }
    } else {
        errors.push(ThemePluginError::new(
            PluginErrorCode::FileUnreadable,
            "The plugin pack folder is missing or unreadable.",
        ));
    }

    let snapshot = errors.is_empty().then(|| VerifiedSnapshot {
        digest: digest.clone(),
        files,
    });
    PluginVerification {
        digest,
        errors,
        snapshot,
    }
}

pub fn load_theme_plugins(dir: &Path, theme: &serde_json::Map<String, Value>) -> ThemePluginFields {
    verified_theme_plugins(dir, theme).0
}

pub(crate) fn verified_theme_plugins(
    dir: &Path,
    theme: &serde_json::Map<String, Value>,
) -> (
    ThemePluginFields,
    BTreeMap<String, (PluginManifest, VerifiedSnapshot)>,
) {
    struct Candidate {
        info: ThemePluginInfo,
        errors: Vec<ThemePluginError>,
        manifest: PluginManifest,
        snapshot: Option<VerifiedSnapshot>,
    }

    let mut result = ThemePluginFields::default();
    let mut candidates: Vec<Candidate> = Vec::new();
    match theme.get("plugins") {
        None => {}
        Some(Value::Array(raw_plugins)) => {
            if raw_plugins.len() > MAX_PLUGINS_PER_THEME {
                result.plugin_errors.push(ThemePluginError::new(
                    PluginErrorCode::TooManyPlugins,
                    "The theme declares more than four plugins; extra entries were ignored.",
                ));
            }
            for raw in raw_plugins.iter().take(MAX_PLUGINS_PER_THEME) {
                let parsed = parse_manifest(raw);
                let Some(manifest) = parsed.manifest else {
                    result.plugin_errors.extend(parsed.errors);
                    continue;
                };
                let verification = verify_plugin(dir, &manifest);
                let mut errors: Vec<_> = parsed
                    .errors
                    .into_iter()
                    .chain(verification.errors)
                    .map(|error| error.for_plugin(&manifest.id))
                    .collect();
                let mut unique = BTreeSet::new();
                errors.retain(|error| unique.insert((error.code, error.message.clone())));
                candidates.push(Candidate {
                    info: ThemePluginInfo {
                        id: manifest.id.clone(),
                        version: manifest.version.clone(),
                        slots: manifest.slots.clone(),
                        digest: verification.digest,
                        runnable: false,
                        changed: false,
                    },
                    errors,
                    manifest,
                    snapshot: verification.snapshot,
                });
            }
        }
        Some(_) => result.plugin_errors.push(ThemePluginError::new(
            PluginErrorCode::InvalidManifest,
            "The theme plugins field must be an array.",
        )),
    }

    let mut blocked = BTreeSet::new();
    let mut ids = BTreeMap::<String, usize>::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if let Some(first) = ids.insert(candidate.info.id.clone(), index) {
            blocked.insert(first);
            blocked.insert(index);
        }
    }
    for index in &blocked {
        let id = candidates[*index].info.id.clone();
        candidates[*index].errors.push(
            ThemePluginError::new(
                PluginErrorCode::DuplicatePluginId,
                "Plugin ids must be unique within a theme.",
            )
            .for_plugin(&id),
        );
    }

    let mut slot_owners = BTreeMap::<String, usize>::new();
    let mut slot_conflicts = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        for slot in candidate.info.slots.keys() {
            if let Some(first) = slot_owners.insert(slot.clone(), index)
                && first != index
            {
                slot_conflicts.push((first, index));
            }
        }
    }
    for (first, second) in slot_conflicts {
        blocked.insert(first);
        blocked.insert(second);
        for index in [first, second] {
            let id = candidates[index].info.id.clone();
            candidates[index].errors.push(
                ThemePluginError::new(
                    PluginErrorCode::SlotConflict,
                    "Theme plugins must declare disjoint slots.",
                )
                .for_plugin(&id),
            );
        }
    }

    let (attach, mut attach_errors) = parse_attachments(theme.get("attach"));
    result.plugin_errors.append(&mut attach_errors);
    for attachment in &attach {
        for (index, candidate) in candidates.iter_mut().enumerate() {
            if candidate.info.slots.contains_key(&attachment.slot) {
                blocked.insert(index);
                let id = candidate.info.id.clone();
                candidate.errors.push(
                    ThemePluginError::new(
                        PluginErrorCode::SlotConflict,
                        "A theme attachment and embedded plugin claim the same slot.",
                    )
                    .for_plugin(&id),
                );
            }
        }
    }
    result.attach = attach;

    let mut verified = BTreeMap::new();
    for (index, mut candidate) in candidates.into_iter().enumerate() {
        candidate.info.runnable = candidate.errors.is_empty() && !blocked.contains(&index);
        result.plugin_errors.append(&mut candidate.errors);
        if candidate.info.runnable
            && let Some(snapshot) = candidate.snapshot
        {
            verified.insert(
                candidate.manifest.id.clone(),
                (candidate.manifest, snapshot),
            );
        }
        result.plugins.push(candidate.info);
    }
    (result, verified)
}

fn parse_attachments(raw: Option<&Value>) -> (Vec<ThemeAttach>, Vec<ThemePluginError>) {
    let mut errors = Vec::new();
    let mut attachments = Vec::new();
    let Some(raw) = raw else {
        return (attachments, errors);
    };
    let Some(raw_attachments) = raw.as_array() else {
        return (
            attachments,
            vec![ThemePluginError::new(
                PluginErrorCode::InvalidAttachment,
                "The theme attach field must be an array.",
            )],
        );
    };
    if raw_attachments.len() > MAX_ATTACHMENTS_PER_THEME {
        errors.push(ThemePluginError::new(
            PluginErrorCode::TooManyAttachments,
            "The theme declares more than four attachments; extra entries were ignored.",
        ));
    }
    let mut used_slots = BTreeSet::new();
    for raw in raw_attachments.iter().take(MAX_ATTACHMENTS_PER_THEME) {
        let Some(object) = raw.as_object() else {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidAttachment,
                "A theme attachment must be an object.",
            ));
            continue;
        };
        let plugin = object
            .get("plugin")
            .and_then(Value::as_str)
            .filter(|id| is_valid_plugin_id(id));
        let slot = object
            .get("slot")
            .and_then(Value::as_str)
            .filter(|slot| KNOWN_SLOTS.contains(slot));
        let (Some(plugin), Some(slot)) = (plugin, slot) else {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidAttachment,
                "A theme attachment needs a valid plugin id and known slot.",
            ));
            continue;
        };
        if !used_slots.insert(slot.to_owned()) {
            errors.push(ThemePluginError::new(
                PluginErrorCode::InvalidAttachment,
                "Theme attachments must use disjoint slots.",
            ));
            continue;
        }
        let mut assets = BTreeMap::new();
        let mut valid = true;
        match object.get("assets") {
            None => {}
            Some(Value::Object(raw_assets)) => {
                if raw_assets.len() > MAX_FILES_PER_PLUGIN {
                    errors.push(ThemePluginError::new(
                        PluginErrorCode::TooManyFiles,
                        "A theme attachment grants more than 64 assets.",
                    ));
                    valid = false;
                }
                for (path, hash) in raw_assets {
                    if path_problem(path).is_some() {
                        errors.push(ThemePluginError::new(
                            PluginErrorCode::InvalidAttachment,
                            "A theme attachment asset path is invalid.",
                        ));
                        valid = false;
                        continue;
                    }
                    match hash.as_str().filter(|hash| is_sha256_hex(hash)) {
                        Some(hash) => {
                            assets.insert(path.clone(), hash.to_owned());
                        }
                        None => {
                            errors.push(ThemePluginError::new(
                                PluginErrorCode::InvalidAttachment,
                                "A theme attachment asset hash is invalid.",
                            ));
                            valid = false;
                        }
                    }
                }
            }
            Some(_) => {
                errors.push(ThemePluginError::new(
                    PluginErrorCode::InvalidAttachment,
                    "Theme attachment assets must be an object.",
                ));
                valid = false;
            }
        }
        if valid {
            attachments.push(ThemeAttach {
                plugin: plugin.to_owned(),
                slot: slot.to_owned(),
                assets,
            });
        }
    }
    (attachments, errors)
}

pub(crate) fn is_valid_plugin_id(id: &str) -> bool {
    (3..=64).contains(&id.len())
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-')
        })
}

pub(crate) fn is_known_slot(slot: &str) -> bool {
    KNOWN_SLOTS.contains(&slot)
}

pub(crate) fn is_sha256_hex(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn is_safe_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn path_problem(path: &str) -> Option<PluginErrorCode> {
    let windows_drive =
        path.len() >= 2 && path.as_bytes()[0].is_ascii_alphabetic() && path.as_bytes()[1] == b':';
    if path.is_empty()
        || path.contains('\\')
        || path.starts_with('/')
        || windows_drive
        || path.chars().any(char::is_control)
        || path
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
        || !Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Some(PluginErrorCode::InvalidPath);
    }
    let extension = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    if !extension.is_some_and(|extension| ALLOWED_EXTENSIONS.contains(&extension.as_str())) {
        return Some(PluginErrorCode::UnsupportedFileType);
    }
    None
}

pub(crate) fn read_plugin_file(dir: &Path, path: &Path) -> Result<Vec<u8>, PluginErrorCode> {
    let resolved = fs::canonicalize(dir.join(path)).map_err(|_| PluginErrorCode::FileUnreadable)?;
    if !resolved.starts_with(dir) {
        return Err(PluginErrorCode::InvalidPath);
    }
    let metadata = fs::metadata(&resolved).map_err(|_| PluginErrorCode::FileUnreadable)?;
    if !metadata.is_file() {
        return Err(PluginErrorCode::FileUnreadable);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(PluginErrorCode::FileTooLarge);
    }
    let file = fs::File::open(&resolved).map_err(|_| PluginErrorCode::FileUnreadable)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PluginErrorCode::FileUnreadable)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(PluginErrorCode::FileTooLarge);
    }
    Ok(bytes)
}

pub(crate) fn valid_image_magic(path: &str, bytes: &[u8]) -> bool {
    match Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        Some("webp") => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => true,
    }
}

#[cfg(test)]
mod tests;
