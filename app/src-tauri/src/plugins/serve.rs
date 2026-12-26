use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::http::{Method, Request, Response, StatusCode};

const RUNNER_HTML: &[u8] = include_bytes!("runner.html");
const RUNNER_MJS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runner.mjs"));
#[cfg(debug_assertions)]
const TEST_RUNNER_MJS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runner.test.mjs"));
const ERROR_POLICY: &str = "sandbox; default-src 'none'";

fn runner_script() -> &'static [u8] {
    #[cfg(debug_assertions)]
    if std::env::var_os("AGENDAR_DEV_PLUGIN_FIXTURE").is_some() {
        return TEST_RUNNER_MJS;
    }
    RUNNER_MJS
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyPlatform {
    Custom,
    Windows,
}

pub const fn current_policy_platform() -> PolicyPlatform {
    if cfg!(target_os = "windows") {
        PolicyPlatform::Windows
    } else {
        PolicyPlatform::Custom
    }
}

pub const fn plugins_enabled() -> bool {
    cfg!(target_os = "macos")
}

pub const fn scheme(platform: PolicyPlatform) -> &'static str {
    match platform {
        PolicyPlatform::Custom => "agendar-plugin:",
        PolicyPlatform::Windows => "http://agendar-plugin.localhost",
    }
}

pub fn runner_policy(platform: PolicyPlatform, wasm: bool) -> String {
    let scheme = scheme(platform);
    format!(
        "sandbox allow-scripts; default-src 'none'; script-src {scheme}{}; worker-src blob:; connect-src {scheme}; frame-src 'none'; child-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'",
        if wasm { " 'wasm-unsafe-eval'" } else { "" }
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileKind {
    JavaScript,
    Wasm,
    Json,
    Png,
    Webp,
    Binary,
}

impl FileKind {
    fn content_type(self) -> &'static str {
        match self {
            Self::JavaScript => "text/javascript",
            Self::Wasm => "application/wasm",
            Self::Json => "application/json",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Binary => "application/octet-stream",
        }
    }

    pub(crate) fn for_path(path: &str) -> Option<Self> {
        match path.rsplit('.').next() {
            Some("mjs" | "js") => Some(Self::JavaScript),
            Some("wasm") => Some(Self::Wasm),
            Some("json") => Some(Self::Json),
            Some("png") => Some(Self::Png),
            Some("webp") => Some(Self::Webp),
            Some("bin") => Some(Self::Binary),
            _ => None,
        }
    }
}

struct SnapshotFile {
    bytes: Vec<u8>,
    kind: FileKind,
}

struct Mount {
    files: HashMap<String, SnapshotFile>,
    wasm: bool,
}

#[derive(Clone, Default)]
pub struct MountTable {
    mounts: Arc<Mutex<HashMap<String, Mount>>>,
}

#[derive(Debug, Serialize)]
pub struct RegisteredMount {
    #[serde(rename = "mountUrl")]
    pub mount_url: String,
    pub files: HashMap<String, String>,
    pub nonce: String,
    #[serde(skip)]
    pub mount_token: String,
}

impl MountTable {
    pub fn register_mount(
        &self,
        files: Vec<(String, Vec<u8>, FileKind)>,
        wasm: bool,
    ) -> Result<RegisteredMount, String> {
        let mount_token = token()?;
        let nonce = token()?;
        let mut mounted_files = HashMap::new();
        let mut urls = HashMap::new();
        let prefix = mount_prefix(current_policy_platform(), &mount_token);
        for (path, bytes, kind) in files {
            let file_token = token()?;
            urls.insert(path, format!("{prefix}{file_token}"));
            mounted_files.insert(file_token, SnapshotFile { bytes, kind });
        }
        self.mounts
            .lock()
            .map_err(|_| "Plugin mount table unavailable".to_owned())?
            .insert(
                mount_token.clone(),
                Mount {
                    files: mounted_files,
                    wasm,
                },
            );
        Ok(RegisteredMount {
            mount_url: format!("{prefix}runner.html"),
            files: urls,
            nonce,
            mount_token,
        })
    }

    pub fn clear(&self) {
        if let Ok(mut mounts) = self.mounts.lock() {
            mounts.clear();
        }
    }

    #[cfg(test)]
    pub fn mount_count(&self) -> usize {
        self.mounts.lock().map(|mounts| mounts.len()).unwrap_or(0)
    }

    pub fn dispose_mount(&self, mount_token: &str) -> bool {
        self.mounts
            .lock()
            .map(|mut mounts| mounts.remove(mount_token).is_some())
            .unwrap_or(false)
    }
}

pub fn respond(
    table: &MountTable,
    request: &Request<Vec<u8>>,
    platform: PolicyPlatform,
) -> Response<Vec<u8>> {
    if !matches!(request.method(), &Method::GET | &Method::HEAD) || request.uri().query().is_some()
    {
        return not_found();
    }
    let mut segments = request.uri().path().split('/');
    if segments.next() != Some("") {
        return not_found();
    }
    let (Some(mount_token), Some(file_token), None) =
        (segments.next(), segments.next(), segments.next())
    else {
        return not_found();
    };
    if !valid_token(mount_token) {
        return not_found();
    }
    let mounts = match table.mounts.lock() {
        Ok(mounts) => mounts,
        Err(_) => return not_found(),
    };
    let Some(mount) = mounts.get(mount_token) else {
        return not_found();
    };
    let head = request.method() == Method::HEAD;
    if file_token == "runner.html" {
        return response(
            RUNNER_HTML,
            "text/html; charset=utf-8",
            &runner_policy(platform, mount.wasm),
            head,
            false,
        );
    }
    if file_token == "runner.mjs" {
        return response(runner_script(), "text/javascript", ERROR_POLICY, head, true);
    }
    if !valid_token(file_token) {
        return not_found();
    }
    let Some(file) = mount.files.get(file_token) else {
        return not_found();
    };
    response(
        &file.bytes,
        file.kind.content_type(),
        ERROR_POLICY,
        head,
        true,
    )
}

fn response(
    bytes: &[u8],
    content_type: &str,
    policy: &str,
    head: bool,
    cors: bool,
) -> Response<Vec<u8>> {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header("Content-Security-Policy", policy)
        .header("Content-Type", content_type)
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Referrer-Policy", "no-referrer");
    if cors {
        builder = builder.header("Access-Control-Allow-Origin", "*");
    }
    builder
        .body(if head { Vec::new() } else { bytes.to_vec() })
        .unwrap_or_else(|_| not_found())
}

pub fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header("Content-Security-Policy", ERROR_POLICY)
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(Vec::new())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn token() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Cannot generate plugin mount token".to_owned())?;
    Ok(hex::encode(bytes))
}

fn valid_token(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn mount_prefix(platform: PolicyPlatform, mount: &str) -> String {
    match platform {
        PolicyPlatform::Custom => format!("agendar-plugin://localhost/{mount}/"),
        PolicyPlatform::Windows => format!("http://agendar-plugin.localhost/{mount}/"),
    }
}

#[cfg(debug_assertions)]
#[derive(serde::Deserialize)]
pub struct DevFixtureRequest {
    fixture: String,
    #[serde(default)]
    preserve_existing: bool,
}

#[derive(Debug, Serialize)]
pub struct DevFixtureMount {
    #[serde(flatten)]
    mount: RegisteredMount,
    manifest: serde_json::Value,
    grants: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<serde_json::Value>,
}

#[cfg(debug_assertions)]
fn fixture_family(fixture: &str) -> Option<&'static str> {
    if fixture == "checker"
        || fixture == "install-changes"
        || fixture.starts_with("perf-checker")
        || fixture.starts_with("ab-")
    {
        Some("checker")
    } else if fixture == "loopback" {
        Some("loopback")
    } else if fixture == "files" || fixture == "files-wasm" {
        Some("files")
    } else if fixture == "multi-module" {
        Some("multi-module")
    } else if fixture == "gl-atlas" || fixture.starts_with("perf-gl-atlas") {
        Some("gl-atlas")
    } else if fixture.starts_with("hostile-")
        || fixture.starts_with("ladder-")
        || fixture == "dispose-workers"
    {
        Some("hostile")
    } else {
        None
    }
}

#[cfg(debug_assertions)]
fn fixture_files(fixture: &str) -> Option<Vec<(&'static str, &'static [u8])>> {
    match fixture_family(fixture)? {
        "checker" => Some(vec![(
            "plugin/main.mjs",
            include_bytes!("../../../plugin-kit/fixtures/checker.mjs"),
        )]),
        "loopback" => Some(vec![
            (
                "plugin/main.mjs",
                include_bytes!("../../../plugin-kit/fixtures/loopback.mjs"),
            ),
            (
                "plugin/nested.mjs",
                include_bytes!("../../../plugin-kit/fixtures/nested.mjs"),
            ),
            (
                "plugin/probe-core.mjs",
                include_bytes!("../../../plugin-kit/fixtures/probe-core.mjs"),
            ),
        ]),
        "files" => Some(vec![
            (
                "plugin/main.mjs",
                include_bytes!("../../../plugin-kit/fixtures/files.mjs"),
            ),
            (
                "plugin/image.webp",
                include_bytes!("../../../plugin-kit/fixtures/graded-alpha.webp"),
            ),
            (
                "plugin/image.png",
                include_bytes!("../../../plugin-kit/fixtures/graded-alpha.png"),
            ),
            (
                "plugin/data.json",
                include_bytes!("../../../plugin-kit/fixtures/data.json"),
            ),
            (
                "plugin/alpha.bin",
                include_bytes!("../../../plugin-kit/fixtures/graded-alpha.bin"),
            ),
            (
                "plugin/add.wasm",
                include_bytes!("../../../plugin-kit/fixtures/add.wasm"),
            ),
        ]),
        "multi-module" => Some(vec![
            (
                "plugin/main.mjs",
                include_bytes!("../../../plugin-kit/fixtures/multi-module.mjs"),
            ),
            (
                "plugin/chunk.mjs",
                include_bytes!("../../../plugin-kit/fixtures/chunk.mjs"),
            ),
        ]),
        "gl-atlas" => Some(vec![(
            "plugin/main.mjs",
            include_bytes!("../../../plugin-kit/fixtures/gl-atlas.mjs"),
        )]),
        "hostile" => Some(vec![(
            "plugin/main.mjs",
            include_bytes!("../../../plugin-kit/fixtures/hostile.mjs"),
        )]),
        _ => None,
    }
}

#[cfg(debug_assertions)]
#[tauri::command]
pub fn mount_dev_plugin_fixture(
    request: DevFixtureRequest,
    window: tauri::WebviewWindow,
    table: tauri::State<'_, MountTable>,
) -> Result<DevFixtureMount, String> {
    if window.label() != "main" || !plugins_enabled() {
        return Err("Plugin fixtures are unavailable".to_owned());
    }
    if std::env::var("AGENDAR_DEV_PLUGIN_FIXTURE").ok().as_deref() != Some(request.fixture.as_str())
    {
        return Err("Plugin fixture flag is not enabled".to_owned());
    }
    if request.fixture == "install-changes" {
        table.clear();
        return install_change_fixture(&table);
    }
    if request.fixture == "standalone-ac" {
        table.clear();
        return standalone_ac_fixture(&table);
    }
    let files =
        fixture_files(&request.fixture).ok_or_else(|| "Unknown plugin fixture".to_owned())?;
    if !request.preserve_existing {
        IPC_PROBE_COUNT.store(0, std::sync::atomic::Ordering::SeqCst);
    }
    if !request.preserve_existing {
        table.clear();
    }
    let snapshot = files
        .iter()
        .map(|(path, bytes)| {
            FileKind::for_path(path)
                .map(|kind| ((*path).to_owned(), bytes.to_vec(), kind))
                .ok_or_else(|| "Invalid fixture file type".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let family = fixture_family(&request.fixture).expect("validated fixture");
    let wasm = request.fixture == "files-wasm";
    let mount = table.register_mount(snapshot, wasm)?;
    let mut grants = vec!["webgl2".to_owned()];
    if wasm {
        grants.push("wasm".to_owned());
    }
    Ok(DevFixtureMount {
        mount,
        manifest: serde_json::json!({
            "id": format!("fixture.{family}"),
            "version": "1.0.0",
            "api": 1,
            "slots": { "studio.actors": 1 },
            "entry": "plugin/main.mjs"
        }),
        grants,
        report: None,
    })
}

#[cfg(debug_assertions)]
fn install_change_fixture(table: &MountTable) -> Result<DevFixtureMount, String> {
    use crate::plugins::manifest::{parse_manifest, verify_plugin};
    use crate::plugins::record::{InstallRecordStore, PackSource, RecordChange};
    use sha2::Digest;
    use std::path::Path;

    let root = std::path::PathBuf::from(
        std::env::var_os("AGENDAR_DEV_PLUGIN_GATE_SCRATCH")
            .ok_or_else(|| "Plugin gate scratch path is not set".to_owned())?,
    )
    .join("install-changes");
    let _ = std::fs::remove_dir_all(&root);
    let theme = root.join("themes/a5-fixture");
    std::fs::create_dir_all(theme.join("plugin"))
        .map_err(|_| "Cannot create install fixture".to_owned())?;
    let original = include_bytes!("../../../plugin-kit/fixtures/checker.mjs").as_slice();
    std::fs::write(theme.join("plugin/main.mjs"), original)
        .map_err(|_| "Cannot write install fixture".to_owned())?;
    let hash = |bytes: &[u8]| hex::encode(sha2::Sha256::digest(bytes));
    let mut manifest = serde_json::json!({
        "id": "fixture.checker", "version": "1.0.0", "api": 1,
        "slots": { "studio.actors": 1 }, "entry": "plugin/main.mjs",
        "files": { "plugin/main.mjs": hash(original) }, "capabilities": ["webgl2"]
    });
    let write_theme = |manifest: &serde_json::Value| {
        std::fs::write(
            theme.join("theme.json"),
            serde_json::to_vec(&serde_json::json!({
                "name": "A5 install fixture", "plugins": [manifest]
            }))
            .expect("serialize install fixture"),
        )
        .map_err(|_| "Cannot write install manifest".to_owned())
    };
    let scan = |root: &Path| crate::themes::scan_theme_packs(root);
    let verified_mount = |table: &MountTable, theme: &Path, manifest: &serde_json::Value| {
        let parsed = parse_manifest(manifest)
            .manifest
            .ok_or_else(|| "Invalid install fixture manifest".to_owned())?;
        let verified = verify_plugin(theme, &parsed);
        let snapshot = verified
            .snapshot
            .ok_or_else(|| "Install fixture did not verify".to_owned())?;
        let files = snapshot
            .files
            .into_iter()
            .map(|(path, bytes)| {
                let kind = FileKind::for_path(&path)
                    .ok_or_else(|| "Invalid install fixture type".to_owned())?;
                Ok((path, bytes, kind))
            })
            .collect::<Result<Vec<_>, String>>()?;
        table.register_mount(
            files,
            parsed.capabilities.iter().any(|grant| grant == "wasm"),
        )
    };

    write_theme(&manifest)?;
    let first = scan(&root);
    if !first
        .packs
        .first()
        .and_then(|pack| pack.plugins.first())
        .is_some_and(|plugin| plugin.runnable)
    {
        return Err("Initial install fixture did not verify".to_owned());
    }
    let first_mount = verified_mount(table, &theme, &manifest)?;
    let mut notices = 0;
    let mut digests = vec![first.packs[0].plugins[0].digest.clone()];

    let changed_bytes = [original, b"\n// A5 verified file change\n"].concat();
    std::fs::write(theme.join("plugin/main.mjs"), &changed_bytes)
        .map_err(|_| "Cannot change install fixture".to_owned())?;
    manifest["files"]["plugin/main.mjs"] = serde_json::Value::String(hash(&changed_bytes));
    write_theme(&manifest)?;
    let changed = scan(&root);
    if changed.packs[0].plugins[0].changed {
        notices += 1;
    }
    verified_mount(table, &theme, &manifest)?;
    digests.push(changed.packs[0].plugins[0].digest.clone());

    std::fs::write(theme.join("plugin/alternate.mjs"), &changed_bytes)
        .map_err(|_| "Cannot change install entry".to_owned())?;
    manifest["entry"] = serde_json::Value::String("plugin/alternate.mjs".to_owned());
    manifest["files"]["plugin/alternate.mjs"] = serde_json::Value::String(hash(&changed_bytes));
    write_theme(&manifest)?;
    let entry = scan(&root);
    if entry.packs[0].plugins[0].changed {
        notices += 1;
    }
    verified_mount(table, &theme, &manifest)?;
    digests.push(entry.packs[0].plugins[0].digest.clone());

    manifest["capabilities"] = serde_json::json!(["webgl2", "wasm"]);
    write_theme(&manifest)?;
    let capability = scan(&root);
    if capability.packs[0].plugins[0].changed {
        notices += 1;
    }
    let final_mount = verified_mount(table, &theme, &manifest)?;
    digests.push(capability.packs[0].plugins[0].digest.clone());

    let final_digest = digests.last().cloned().expect("final digest");
    std::fs::write(
        theme.join("plugin/alternate.mjs"),
        b"not the verified module",
    )
    .map_err(|_| "Cannot invalidate install fixture".to_owned())?;
    manifest["files"]["plugin/alternate.mjs"] =
        serde_json::Value::String(hash(b"declared but mismatched"));
    write_theme(&manifest)?;
    let invalid = scan(&root);
    let invalid_rejected = !invalid.packs[0].plugins[0].runnable;
    let invalid_digest = invalid.packs[0].plugins[0].digest.clone();
    let mut records = InstallRecordStore::load(&root)?;
    let record_retained = records.observe(
        PackSource::Theme,
        "a5-fixture",
        "fixture.checker",
        &final_digest,
        true,
    ) == RecordChange::Unchanged
        && invalid_digest != final_digest
        && records.observe(
            PackSource::Theme,
            "a5-fixture",
            "fixture.checker",
            &invalid_digest,
            false,
        ) == RecordChange::Changed;
    let old_request = Request::builder()
        .method(Method::GET)
        .uri(&first_mount.files["plugin/main.mjs"])
        .body(Vec::new())
        .expect("old mount request");
    let old_snapshot = respond(table, &old_request, current_policy_platform());
    let old_file_retained =
        old_snapshot.status() == StatusCode::OK && old_snapshot.body() == original;
    let pass = notices == 3
        && digests.windows(2).all(|pair| pair[0] != pair[1])
        && invalid_rejected
        && record_retained
        && old_file_retained;
    let parsed = parse_manifest(&manifest).manifest.expect("final manifest");
    Ok(DevFixtureMount {
        mount: final_mount,
        manifest: serde_json::json!({
            "id": parsed.id, "version": parsed.version, "api": parsed.api,
            "slots": parsed.slots, "entry": parsed.entry, "capabilities": parsed.capabilities
        }),
        grants: vec!["webgl2".to_owned(), "wasm".to_owned()],
        report: Some(serde_json::json!({
            "row": "t", "context": "native", "pass": pass,
            "details": { "fileEntryCapabilityChanges": 3, "notices": notices,
                "newSnapshotsMounted": 4, "invalidChangeRanNothing": invalid_rejected,
                "installRecordRetained": record_retained, "priorSnapshotBytesRetained": old_file_retained }
        })),
    })
}

#[cfg(debug_assertions)]
fn standalone_ac_fixture(table: &MountTable) -> Result<DevFixtureMount, String> {
    use crate::plugins::attachments::{AttachmentStore, STUDIO_ACTORS_SLOT};
    use crate::plugins::manifest::PluginErrorCode;
    use crate::plugins::mount::{ThemePluginRequest, mount_verified_theme_plugin};
    use crate::plugins::standalone::PluginSelectionSource;

    let root = std::path::PathBuf::from(
        std::env::var_os("AGENDAR_DEV_PLUGIN_GATE_SCRATCH")
            .ok_or_else(|| "Plugin gate scratch path is not set".to_owned())?,
    )
    .join("standalone-ac");
    let _ = std::fs::remove_dir_all(&root);
    let write = |relative: &str, bytes: &[u8]| -> Result<(), String> {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|_| "Cannot create standalone gate fixture".to_owned())?;
        }
        std::fs::write(path, bytes).map_err(|_| "Cannot write standalone gate fixture".to_owned())
    };
    write(
        "plugins/checker/plugin.json",
        include_bytes!("../../../plugin-kit/fixtures/standalone-checker/plugin.json"),
    )?;
    write(
        "plugins/checker/plugin/main.mjs",
        include_bytes!("../../../plugin-kit/fixtures/standalone-checker/plugin/main.mjs"),
    )?;
    let theme_json = include_bytes!("../../../plugin-kit/fixtures/standalone-theme/theme.json");
    let grant = include_bytes!("../../../plugin-kit/fixtures/standalone-theme/room/lighting.json");
    for theme in ["paper", "other"] {
        write(&format!("themes/{theme}/theme.json"), theme_json)?;
        write(&format!("themes/{theme}/room/lighting.json"), grant)?;
        write(&format!("themes/{theme}/room/private.json"), b"private")?;
    }
    let request = |theme: &str| ThemePluginRequest {
        theme_slug: theme.to_owned(),
        plugin_id: "fixture.standalone".to_owned(),
    };
    let get = |url: &str| {
        let request = Request::builder()
            .method(Method::GET)
            .uri(url)
            .body(Vec::new())
            .expect("standalone gate request");
        respond(table, &request, current_policy_platform())
    };

    let declared = mount_verified_theme_plugin(table, &root, &request("paper"))?;
    let other = mount_verified_theme_plugin(table, &root, &request("other"))?;
    let mut declared_files: Vec<_> = declared.mount.files.keys().cloned().collect();
    declared_files.sort();
    let exact_declared = declared_files
        == [
            "plugin/main.mjs".to_owned(),
            "theme:room/lighting.json".to_owned(),
        ];
    let grant_ok = get(&declared.mount.files["theme:room/lighting.json"]).body() == grant;
    let raw_private = declared
        .mount
        .mount_url
        .replace("runner.html", "theme:room/private.json");
    let other_url_404 = get(&raw_private).status() == StatusCode::NOT_FOUND;
    let independent = declared.mount.mount_url != other.mount.mount_url
        && declared.mount.nonce != other.mount.nonce
        && declared.mount.files["plugin/main.mjs"] != other.mount.files["plugin/main.mjs"]
        && declared.digest != other.digest;

    let mut attachments = AttachmentStore::load(&root)?;
    attachments.set("paper", STUDIO_ACTORS_SLOT, Some("fixture.standalone"))?;
    attachments.save()?;
    let user = mount_verified_theme_plugin(table, &root, &request("paper"))?;
    let user_has_no_theme_files = user.mount.files.len() == 1
        && user.mount.files.contains_key("plugin/main.mjs")
        && !user
            .mount
            .files
            .keys()
            .any(|path| path.starts_with("theme:"));

    attachments.set("paper", STUDIO_ACTORS_SLOT, Some("missing.engine"))?;
    attachments.save()?;
    let catalog = crate::plugins::standalone::scan_plugin_catalog(&root);
    let paper = catalog
        .themes
        .packs
        .iter()
        .find(|pack| pack.slug == "paper")
        .ok_or_else(|| "Standalone precedence theme is missing".to_owned())?;
    let skip_notes = paper
        .plugin_errors
        .iter()
        .filter(|error| error.code == PluginErrorCode::CandidateSkipped)
        .count();
    let precedence = paper
        .resolved_plugins
        .first()
        .is_some_and(|selection| selection.source == PluginSelectionSource::ThemeAttachment)
        && skip_notes == 1;
    let pass = exact_declared
        && grant_ok
        && other_url_404
        && independent
        && user_has_no_theme_files
        && precedence;
    let details = serde_json::json!({
        "themeDeclaredFiles": declared_files,
        "grantedAssetBytesVerified": grant_ok,
        "otherUrl404": other_url_404,
        "userChosenFiles": user.mount.files.keys().collect::<Vec<_>>(),
        "independentThemeMounts": independent,
        "danglingUserSkippedToThemeAttachment": precedence,
        "skipNotes": skip_notes,
    });
    Ok(DevFixtureMount {
        mount: declared.mount,
        manifest: serde_json::to_value(&declared.manifest)
            .map_err(|_| "Cannot serialize standalone gate manifest".to_owned())?,
        grants: declared.grants,
        report: Some(serde_json::json!({
            "row": "ac", "context": "native", "pass": pass, "details": details,
        })),
    })
}

#[cfg(debug_assertions)]
pub fn dev_report_response(request: &Request<Vec<u8>>) -> Option<Response<Vec<u8>>> {
    if std::env::var_os("AGENDAR_DEV_PLUGIN_FIXTURE").is_none()
        || request.uri().path() != "/dev-plugin-report"
        || !matches!(request.method(), &Method::GET | &Method::HEAD)
    {
        return None;
    }
    let body = include_bytes!("../../../plugin-kit/fixtures/report.html").as_slice();
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Security-Policy", crate::media::HTML_REPORT_POLICY)
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Referrer-Policy", "no-referrer")
        .body(if request.method() == Method::HEAD {
            Vec::new()
        } else {
            body.to_vec()
        })
        .ok()
}

#[cfg(debug_assertions)]
static IPC_PROBE_COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(debug_assertions)]
#[tauri::command]
pub fn probe_dev_plugin_ipc(window: tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Plugin probes are unavailable".to_owned());
    }
    IPC_PROBE_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Ok(())
}

#[cfg(debug_assertions)]
#[tauri::command]
pub fn read_dev_plugin_ipc(window: tauri::WebviewWindow) -> Result<u64, String> {
    if window.label() != "main" {
        return Err("Plugin probes are unavailable".to_owned());
    }
    Ok(IPC_PROBE_COUNT.load(std::sync::atomic::Ordering::SeqCst))
}

#[cfg(debug_assertions)]
#[tauri::command]
pub fn write_dev_plugin_gate(
    report: serde_json::Value,
    window: tauri::WebviewWindow,
) -> Result<(), String> {
    if window.label() != "main" || std::env::var_os("AGENDAR_DEV_PLUGIN_FIXTURE").is_none() {
        return Err("Plugin gate output is unavailable".to_owned());
    }
    let output = std::env::var_os("AGENDAR_DEV_PLUGIN_GATE_OUT")
        .ok_or_else(|| "Plugin gate output path is not set".to_owned())?;
    let bytes = serde_json::to_vec_pretty(&report).map_err(|_| "Invalid gate report".to_owned())?;
    std::fs::write(output, bytes).map_err(|_| "Cannot write plugin gate output".to_owned())
}

#[cfg(debug_assertions)]
#[tauri::command]
pub fn dispose_dev_plugin_fixture(
    mount_url: String,
    window: tauri::WebviewWindow,
    table: tauri::State<'_, MountTable>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Plugin fixtures are unavailable".to_owned());
    }
    let origin = match current_policy_platform() {
        PolicyPlatform::Custom => "agendar-plugin://localhost/",
        PolicyPlatform::Windows => "http://agendar-plugin.localhost/",
    };
    let token = mount_url
        .strip_prefix(origin)
        .and_then(|path| path.strip_suffix("/runner.html"))
        .filter(|token| valid_token(token))
        .ok_or_else(|| "Invalid plugin mount".to_owned())?;
    table.dispose_mount(token);
    Ok(())
}

#[cfg(test)]
mod tests;
