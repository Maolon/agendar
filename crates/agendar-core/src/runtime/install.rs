use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::{Harness, Sha256, canonical_json};
use crate::service::shell_quote;

pub const MAX_SETTINGS_BYTES: u64 = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookChange {
    pub event: String,
    pub command: String,
    pub timeout_s: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub async_rewake: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPlan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<Harness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
    pub changes: Vec<HookChange>,
    pub requires_consent: bool,
    pub plan_digest: Sha256,
    pub already_installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli_path: Option<String>,
}

impl InstallPlan {
    fn seal(mut self) -> Result<Self> {
        let mut value = serde_json::to_value(&self).map_err(|error| {
            AgendarError::new(
                ErrorCode::Io,
                format!("Cannot serialize the installation plan: {error}."),
            )
            .with_detail("install_plan_serialize")
        })?;
        if let Value::Object(map) = &mut value {
            map.remove("plan_digest");
        }
        self.plan_digest = Sha256::from_bytes(canonical_json(&value).as_bytes());
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookSet {
    Skill,
    Observe,
    Codex,
}

impl HookSet {
    pub fn harness(self) -> Harness {
        match self {
            Self::Codex => Harness::Codex,
            Self::Skill | Self::Observe => Harness::ClaudeCode,
        }
    }
}

fn commands_for(set: HookSet, cli: &Path) -> Result<Vec<HookChange>> {
    match set {
        HookSet::Skill => hook_commands(cli),
        HookSet::Codex => {
            let quoted = shell_quote(&cli.to_string_lossy());
            Ok([
                ("SessionStart", "session-start", 60),
                ("UserPromptSubmit", "user-prompt-submit", 10),
                ("PostToolUse", "post-tool-use", 10),
                ("Stop", "stop", 60),
            ]
            .into_iter()
            .map(|(event, action, timeout_s)| HookChange {
                event: event.to_owned(),
                command: format!("{quoted} hook --harness codex {action}"),
                timeout_s,
                async_rewake: false,
            })
            .collect())
        }
        HookSet::Observe => {
            let quoted = shell_quote(&cli.to_string_lossy());
            Ok(["UserPromptSubmit", "Stop", "Notification", "SessionEnd"]
                .into_iter()
                .map(|event| HookChange {
                    event: event.to_owned(),
                    command: format!("{quoted} hook observe"),
                    timeout_s: 5,
                    async_rewake: false,
                })
                .collect())
        }
    }
}

fn hook_commands(cli: &Path) -> Result<Vec<HookChange>> {
    let quoted = shell_quote(&cli.to_string_lossy());
    Ok(vec![
        HookChange {
            event: "SessionStart".to_owned(),
            command: format!("{quoted} hook session-start"),
            timeout_s: 60,
            async_rewake: false,
        },
        HookChange {
            event: "UserPromptSubmit".to_owned(),
            command: format!("{quoted} hook user-prompt-submit"),
            timeout_s: 10,
            async_rewake: false,
        },
        HookChange {
            event: "PostToolUse".to_owned(),
            command: format!("{quoted} hook post-tool-use"),
            timeout_s: 10,
            async_rewake: false,
        },
        HookChange {
            event: "Stop".to_owned(),
            command: format!("{quoted} hook stop"),
            timeout_s: 60,
            async_rewake: false,
        },
        HookChange {
            event: "Stop".to_owned(),
            command: format!("{quoted} hook rewake"),
            timeout_s: 3600,
            async_rewake: true,
        },
    ])
}

pub fn home_dir() -> Result<PathBuf> {
    home_from(std::env::var_os("HOME"), std::env::var_os("USERPROFILE"))
}

pub fn home_from(
    home: Option<std::ffi::OsString>,
    userprofile: Option<std::ffi::OsString>,
) -> Result<PathBuf> {
    home.filter(|value| !value.is_empty())
        .or_else(|| userprofile.filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .ok_or_else(|| {
            AgendarError::new(
                ErrorCode::Context,
                "Neither HOME nor USERPROFILE is set, so the agent settings files cannot be resolved.",
            )
            .with_detail("missing_home")
            .with_hint("Set HOME (USERPROFILE on Windows) or pass an explicit --settings path.")
        })
}

pub fn claude_dir(home: &Path) -> PathBuf {
    env_dir("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"))
}

pub fn codex_dir(home: &Path) -> PathBuf {
    env_dir("CODEX_HOME").unwrap_or_else(|| home.join(".codex"))
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub fn claude_settings_path(home: &Path, settings: Option<&Path>) -> PathBuf {
    match settings {
        Some(path) => path.to_path_buf(),
        None => claude_dir(home).join("settings.json"),
    }
}

pub fn hook_file_path(set: HookSet, home: &Path, settings: Option<&Path>) -> PathBuf {
    match (set, settings) {
        (_, Some(path)) => path.to_path_buf(),
        (HookSet::Codex, None) => codex_dir(home).join("hooks.json"),
        (_, None) => claude_settings_path(home, None),
    }
}

fn refuse_symlinked_target(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(symlink_refusal(path));
    }
    let home = home_dir().ok();
    let anchored = home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok().map(|rest| (home, rest)));
    if let Some((home, rest)) = anchored {
        let mut current = home.to_path_buf();
        for component in rest.components() {
            current.push(component);
            if current == path {
                break;
            }
            if fs::symlink_metadata(&current)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(symlink_refusal(&current));
            }
        }
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && fs::symlink_metadata(parent)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
    {
        return Err(symlink_refusal(parent));
    }
    Ok(())
}

fn symlink_refusal(path: &Path) -> AgendarError {
    AgendarError::new(
        ErrorCode::Unsupported,
        format!("Refusing to follow a symlink at {}.", path.display()),
    )
    .with_detail("symlink_target")
    .with_hint("Point the installer at a real settings path.")
}

fn tilde_path(path: &Path) -> String {
    if let Ok(home) = home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        if rest.as_os_str().is_empty() {
            return "~".to_owned();
        }
        return Path::new("~").join(rest).display().to_string();
    }
    path.display().to_string()
}

pub(crate) fn io_write_error(path: &Path, error: std::io::Error) -> AgendarError {
    io_path_error("write", path, error)
}

fn io_read_error(path: &Path, error: std::io::Error) -> AgendarError {
    io_path_error("read", path, error)
}

fn io_path_error(verb: &str, path: &Path, error: std::io::Error) -> AgendarError {
    let display = tilde_path(path);
    AgendarError::new(ErrorCode::Io, format!("Cannot {verb} {display}: {error}"))
        .with_detail("config_write")
}

fn read_settings(path: &Path) -> Result<Value> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(json!({}));
        }
        Err(error) => return Err(io_read_error(path, error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(AgendarError::new(
            ErrorCode::Unsupported,
            "Refusing to edit a symlinked settings file.",
        )
        .with_detail("symlink_target"));
    }
    if !metadata.is_file() {
        return Err(AgendarError::validation_at(
            "/settings",
            "not_a_file",
            "The agent config path is not a regular file.",
        ));
    }
    if metadata.len() > MAX_SETTINGS_BYTES {
        return Err(AgendarError::validation_at(
            "/settings",
            "settings_too_large",
            "The agent config file is larger than 1 MiB.",
        ));
    }
    let bytes = fs::read(path).map_err(|error| io_read_error(path, error))?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
        AgendarError::validation_at(
            "/settings",
            "settings_malformed",
            format!("The existing settings file is not valid JSON: {error}."),
        )
        .with_hint("Fix or remove the file; nothing was changed.")
    })?;
    if !value.is_object() {
        return Err(AgendarError::validation_at(
            "/settings",
            "settings_not_an_object",
            "The settings file must contain one JSON object.",
        ));
    }
    Ok(value)
}

fn has_command(entries: &[Value], command: &str) -> bool {
    entries.iter().any(|entry| {
        entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hooks| {
                hooks.iter().any(|hook| {
                    hook.get("type").and_then(Value::as_str) == Some("command")
                        && hook.get("command").and_then(Value::as_str) == Some(command)
                })
            })
    })
}

fn event_entries<'a>(hooks: &'a Map<String, Value>, event: &str) -> Result<&'a Vec<Value>> {
    match hooks.get(event) {
        Some(Value::Array(entries)) => Ok(entries),
        Some(_) => Err(AgendarError::validation_at(
            format!("/hooks/{event}"),
            "hook_event_malformed",
            format!("The existing {event} hook value is not an array."),
        )),
        None => Ok(&EMPTY_ENTRIES),
    }
}

static EMPTY_ENTRIES: Vec<Value> = Vec::new();

fn planned_value(current: &Value, changes: &[HookChange]) -> Result<(Value, Vec<HookChange>)> {
    let mut value = current.clone();
    let object = value.as_object_mut().ok_or_else(|| {
        AgendarError::validation_at(
            "/settings",
            "settings_not_an_object",
            "The settings file must contain one JSON object.",
        )
    })?;
    let hooks_value = object
        .entry("hooks".to_owned())
        .or_insert_with(|| json!({}));
    let hooks = hooks_value.as_object_mut().ok_or_else(|| {
        AgendarError::validation_at(
            "/hooks",
            "hooks_not_an_object",
            "The settings `hooks` value must be an object.",
        )
    })?;
    let mut missing = Vec::new();
    for change in changes {
        let entries = event_entries(hooks, &change.event)?;
        if has_command(entries, &change.command) {
            continue;
        }
        missing.push(change.clone());
        let mut hook = json!({
            "type": "command",
            "command": change.command,
            "timeout": change.timeout_s,
        });
        if change.async_rewake {
            hook["asyncRewake"] = json!(true);
        }
        let entry = if change.event == "PostToolUse" {
            json!({"matcher": ".*", "hooks": [hook]})
        } else {
            json!({"hooks": [hook]})
        };
        hooks
            .entry(change.event.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .expect("event entry checked above")
            .push(entry);
    }
    Ok((value, missing))
}

pub fn plan_claude_hooks(cli: &Path, settings: Option<&Path>, home: &Path) -> Result<InstallPlan> {
    plan_claude_hook_set(HookSet::Skill, cli, settings, home)
}

pub fn plan_claude_hook_set(
    set: HookSet,
    cli: &Path,
    settings: Option<&Path>,
    home: &Path,
) -> Result<InstallPlan> {
    let settings_path = hook_file_path(set, home, settings);
    refuse_symlinked_target(&settings_path)?;
    let current = read_settings(&settings_path)?;
    let changes = commands_for(set, cli)?;
    let (_, missing) = planned_value(&current, &changes)?;
    InstallPlan {
        harness: Some(set.harness()),
        settings_path: Some(settings_path.to_string_lossy().into_owned()),
        changes: missing.clone(),
        requires_consent: true,
        plan_digest: Sha256::from_bytes(b""),
        already_installed: missing.is_empty(),
        destination: None,
        command: None,
        cli_path: Some(cli.to_string_lossy().into_owned()),
    }
    .seal()
}

struct McpTarget {
    path: PathBuf,
    servers_key: &'static str,
    entry: Value,
}

fn mcp_target(harness: Harness, cli: &Path, home: &Path) -> Result<McpTarget> {
    let cli = cli.to_string_lossy().into_owned();
    let standard = |path: PathBuf, name: &str| McpTarget {
        path,
        servers_key: "mcpServers",
        entry: json!({"command": cli, "args": ["mcp", "--harness", name]}),
    };
    let config_home = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    match harness {
        Harness::Pi => Ok(standard(
            env_dir("PI_CODING_AGENT_DIR")
                .unwrap_or_else(|| home.join(".pi").join("agent"))
                .join("mcp.json"),
            "pi",
        )),
        Harness::Cursor => Ok(standard(home.join(".cursor").join("mcp.json"), "cursor")),
        Harness::Agy => Ok(standard(
            home.join(".gemini").join("config").join("mcp_config.json"),
            "agy",
        )),
        Harness::Gemini => Ok(standard(
            env_dir("GEMINI_CLI_HOME")
                .unwrap_or_else(|| home.to_path_buf())
                .join(".gemini")
                .join("settings.json"),
            "gemini",
        )),
        Harness::OpenCode => Ok(McpTarget {
            path: config_home.join("opencode").join("opencode.json"),
            servers_key: "mcp",
            entry: json!({
                "type": "local",
                "command": [cli, "mcp", "--harness", "opencode"],
                "enabled": true,
            }),
        }),
        Harness::Dsh => Err(AgendarError::new(
            ErrorCode::Unsupported,
            "dsh keeps MCP servers in its Cordis YAML config; add Agendar there by hand.",
        )
        .with_detail("mcp_manual")
        .with_hint(format!(
            "Add an MCP server row to dsh's mcp-client config: transport stdio, command `{cli}`, args `mcp --harness dsh`, then restart dsh."
        ))),
        _ => Err(AgendarError::new(
            ErrorCode::Unsupported,
            "This harness uses Agendar's hooks (install-hooks) or the CLI with the skill.",
        )
        .with_detail("mcp_harness_unsupported")
        .with_hint("Use --harness pi, opencode, cursor or agy.")),
    }
}

fn refuse_deprecated_gemini(harness: Harness) -> Result<()> {
    if harness == Harness::Gemini {
        return Err(AgendarError::new(
            ErrorCode::Usage,
            "Gemini CLI is deprecated; use `agy` instead.",
        )
        .with_detail("gemini_deprecated")
        .with_hint("Use --harness agy."));
    }
    Ok(())
}

pub fn plan_mcp(harness: Harness, cli: &Path, home: &Path) -> Result<InstallPlan> {
    refuse_deprecated_gemini(harness)?;
    let target = mcp_target(harness, cli, home)?;
    refuse_symlinked_target(&target.path)?;
    let current = read_settings(&target.path)?;
    let installed = current
        .get(target.servers_key)
        .and_then(|servers| servers.get("agendar"))
        == Some(&target.entry);
    InstallPlan {
        harness: Some(harness),
        settings_path: Some(target.path.to_string_lossy().into_owned()),
        changes: Vec::new(),
        requires_consent: true,
        plan_digest: Sha256::from_bytes(b""),
        already_installed: installed,
        destination: None,
        command: Some(canonical_json(&target.entry)),
        cli_path: Some(cli.to_string_lossy().into_owned()),
    }
    .seal()
}

pub fn install_mcp(
    harness: Harness,
    cli: &Path,
    home: &Path,
    expected_plan_digest: &Sha256,
) -> Result<InstallPlan> {
    let plan = plan_mcp(harness, cli, home)?;
    if &plan.plan_digest != expected_plan_digest {
        return Err(AgendarError::new(
            ErrorCode::StaleAnswer,
            "The MCP config changed after the plan was shown.",
        )
        .with_detail("install_plan_stale")
        .with_hint("Review the new plan and consent again."));
    }
    if plan.already_installed {
        return Ok(plan);
    }
    let target = mcp_target(harness, cli, home)?;
    let mut value = read_settings(&target.path)?;
    let root = value.as_object_mut().ok_or_else(|| {
        AgendarError::validation_at(
            "/settings",
            "settings_not_object",
            "The MCP config is not a JSON object.",
        )
    })?;
    let servers = root
        .entry(target.servers_key.to_owned())
        .or_insert_with(|| json!({}));
    let servers = servers.as_object_mut().ok_or_else(|| {
        AgendarError::validation_at(
            "/settings",
            "mcp_servers_not_object",
            format!(
                "`{}` in the MCP config is not an object.",
                target.servers_key
            ),
        )
    })?;
    servers.insert("agendar".to_owned(), target.entry.clone());
    if let Some(parent) = target.path.parent() {
        refuse_symlinked_target(parent)?;
        fs::create_dir_all(parent).map_err(|error| io_write_error(parent, error))?;
    }
    if target.path.exists() {
        backup_once(&target.path)?;
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot serialize the MCP config: {error}."),
        )
        .with_detail("settings_serialize")
    })?;
    write_atomic(&target.path, &bytes)?;
    Ok(plan)
}

pub fn install_claude_hooks(
    cli: &Path,
    settings: Option<&Path>,
    home: &Path,
    expected_plan_digest: &Sha256,
) -> Result<InstallPlan> {
    install_claude_hook_set(HookSet::Skill, cli, settings, home, expected_plan_digest)
}

pub fn install_claude_hook_set(
    set: HookSet,
    cli: &Path,
    settings: Option<&Path>,
    home: &Path,
    expected_plan_digest: &Sha256,
) -> Result<InstallPlan> {
    let plan = plan_claude_hook_set(set, cli, settings, home)?;
    if &plan.plan_digest != expected_plan_digest {
        return Err(AgendarError::new(
            ErrorCode::StaleAnswer,
            "The hook settings changed after the plan was shown.",
        )
        .with_detail("install_plan_stale")
        .with_hint("Review the new plan and consent again."));
    }
    if plan.already_installed {
        return Ok(plan);
    }
    let settings_path = hook_file_path(set, home, settings);
    let current = read_settings(&settings_path)?;
    let commands = commands_for(set, cli)?;
    let (value, missing) = planned_value(&current, &commands)?;
    if missing.is_empty() {
        return Ok(plan);
    }
    if let Some(parent) = settings_path.parent() {
        refuse_symlinked_target(parent)?;
        fs::create_dir_all(parent).map_err(|error| io_write_error(parent, error))?;
    }
    if settings_path.exists() {
        backup_once(&settings_path)?;
    }
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot serialize the settings file: {error}."),
        )
        .with_detail("settings_serialize")
    })?;
    write_atomic(&settings_path, &bytes)?;
    Ok(plan)
}

fn backup_once(path: &Path) -> Result<PathBuf> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    for attempt in 0..1000u32 {
        let suffix = if attempt == 0 {
            format!("agendar-backup-{stamp}")
        } else {
            format!("agendar-backup-{stamp}-{attempt}")
        };
        let candidate = path.with_file_name(format!(
            "{}.{}",
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "settings.json".to_owned()),
            suffix
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => {
                fs::copy(path, &candidate).map_err(|error| io_write_error(&candidate, error))?;
                if let Ok(metadata) = fs::metadata(path) {
                    let _ = fs::set_permissions(&candidate, metadata.permissions());
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_write_error(&candidate, error)),
        }
    }
    Err(
        AgendarError::new(ErrorCode::Io, "Cannot create a unique settings backup.")
            .with_detail("settings_backup"),
    )
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| {
        AgendarError::validation_at(
            "/settings",
            "settings_parent",
            "The settings path has no parent directory.",
        )
    })?;
    let (file, temp) = create_staging_file(parent, path)?;
    let staged = stage_and_rename(path, parent, &temp, file, bytes);
    if staged.is_err() {
        let _ = fs::remove_file(&temp);
    }
    staged
}

fn stage_and_rename(
    path: &Path,
    parent: &Path,
    temp: &Path,
    mut file: fs::File,
    bytes: &[u8],
) -> Result<()> {
    use std::io::Write as _;

    file.write_all(bytes)
        .map_err(|error| io_write_error(path, error))?;
    file.sync_all()
        .map_err(|error| io_write_error(path, error))?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(path)
            .map(|metadata| metadata.permissions().mode())
            .unwrap_or(0o600);
        fs::set_permissions(temp, fs::Permissions::from_mode(mode))
            .map_err(|error| io_write_error(path, error))?;
    }
    fs::rename(temp, path).map_err(|error| io_write_error(path, error))?;
    crate::runtime::sync_dir(parent)?;
    Ok(())
}

fn create_staging_file(parent: &Path, target_path: &Path) -> Result<(fs::File, PathBuf)> {
    for _ in 0..8 {
        let candidate = parent.join(format!(
            ".agendar-settings-{}-{}.tmp",
            std::process::id(),
            ulid::Ulid::generate()
        ));
        match open_new_leaf(&candidate) {
            Ok(file) => return Ok((file, candidate)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_write_error(target_path, error)),
        }
    }
    Err(AgendarError::new(
        ErrorCode::Io,
        "Cannot create a private settings staging file.",
    )
    .with_detail("settings_staging"))
}

fn open_new_leaf(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

const VERSION_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

fn is_own_dangling_link(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.file_type().is_symlink() {
        return false;
    }
    if !matches!(
        fs::metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    ) {
        return false;
    }
    fs::read_link(path)
        .ok()
        .and_then(|target| target.file_name().map(|name| name == "agendar"))
        .unwrap_or(false)
}

#[cfg(unix)]
fn replace_symlink_atomic(cli: &Path, destination: &Path) -> Result<()> {
    let parent = destination.parent().ok_or_else(|| {
        AgendarError::validation_at(
            "/destination",
            "path_link_parent",
            "The PATH destination has no parent directory.",
        )
    })?;
    for _ in 0..8 {
        let temp = parent.join(format!(
            ".agendar-link-{}-{}.tmp",
            std::process::id(),
            ulid::Ulid::generate()
        ));
        match std::os::unix::fs::symlink(cli, &temp) {
            Ok(()) => {
                if let Err(error) = fs::rename(&temp, destination) {
                    let _ = fs::remove_file(&temp);
                    return Err(io_write_error(destination, error));
                }
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_write_error(destination, error)),
        }
    }
    Err(AgendarError::new(
        ErrorCode::Io,
        format!(
            "Cannot write {}: too many staging collisions.",
            tilde_path(destination)
        ),
    )
    .with_detail("config_write"))
}

#[cfg(not(unix))]
fn replace_symlink_atomic(_cli: &Path, _destination: &Path) -> Result<()> {
    Ok(())
}

pub fn plan_path_link(cli: &Path, destination: Option<&Path>, home: &Path) -> Result<InstallPlan> {
    let destination = destination
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_path_link(home));
    let installed = path_link_matches(cli, &destination)?;
    let own_dangling = !installed && is_own_dangling_link(&destination);
    if !installed {
        if own_dangling {
            if let Some(parent) = destination.parent() {
                refuse_symlinked_target(parent)?;
            }
        } else {
            refuse_symlinked_target(&destination)?;
        }
    }
    let command = if cfg!(windows) {
        format!(
            "copy /Y \"{}\" \"{}\"",
            cli.display(),
            destination.display()
        )
    } else if own_dangling {
        format!(
            "ln -sf {} {}",
            shell_quote(&cli.to_string_lossy()),
            shell_quote(&destination.to_string_lossy())
        )
    } else {
        format!(
            "ln -s {} {}",
            shell_quote(&cli.to_string_lossy()),
            shell_quote(&destination.to_string_lossy())
        )
    };
    InstallPlan {
        harness: None,
        settings_path: None,
        changes: Vec::new(),
        requires_consent: true,
        plan_digest: Sha256::from_bytes(b""),
        already_installed: installed,
        destination: Some(destination.to_string_lossy().into_owned()),
        command: Some(command),
        cli_path: Some(cli.to_string_lossy().into_owned()),
    }
    .seal()
}

fn cli_name() -> &'static str {
    if cfg!(windows) {
        "agendar.exe"
    } else {
        "agendar"
    }
}

pub fn default_path_link(home: &Path) -> PathBuf {
    home.join(".local").join("bin").join(cli_name())
}

fn path_link_matches(cli: &Path, destination: &Path) -> Result<bool> {
    match fs::symlink_metadata(destination) {
        Ok(_) => Ok(same_cli(destination, cli)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_read_error(destination, error)),
    }
}

fn same_cli(candidate: &Path, cli: &Path) -> bool {
    match (candidate.canonicalize(), cli.canonicalize()) {
        (Ok(left), Ok(right)) => left == right || (cfg!(not(unix)) && same_contents(&left, &right)),
        _ => false,
    }
}

fn same_contents(left: &Path, right: &Path) -> bool {
    let len = |path: &Path| fs::metadata(path).map(|metadata| metadata.len()).ok();
    len(left).is_some()
        && len(left) == len(right)
        && matches!((fs::read(left), fs::read(right)), (Ok(a), Ok(b)) if a == b)
}

pub fn stable_cli_path(cli: &Path, home: &Path) -> PathBuf {
    let link = default_path_link(home);
    if path_link_matches(cli, &link).unwrap_or(false) {
        link
    } else {
        cli.to_path_buf()
    }
}

pub fn repair_path_link(cli: &Path, home: &Path) -> Result<bool> {
    if cfg!(not(unix)) {
        return Ok(false);
    }
    let destination = default_path_link(home);
    if !is_own_dangling_link(&destination) {
        return Ok(false);
    }
    if let Some(parent) = destination.parent() {
        refuse_symlinked_target(parent)?;
    }
    replace_symlink_atomic(cli, &destination)?;
    Ok(true)
}

pub fn refresh_path_copy(cli: &Path, home: &Path) -> Result<bool> {
    if cfg!(unix) {
        return Ok(false);
    }
    refresh_copy(cli, &default_path_link(home))
}

fn parse_cli_version(stdout: &str) -> Option<semver::Version> {
    let mut parts = stdout.split_whitespace();
    let program = parts.next()?;
    let version = parts.next()?;
    if parts.next().is_some() || (program != "agendar" && program != "agendar.exe") {
        return None;
    }
    crate::update::parse_version(version)
}

fn read_cli_version(executable: &Path) -> Option<semver::Version> {
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let mut child = Command::new(executable)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + VERSION_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let mut stdout = String::new();
    let mut pipe = child.stdout.take()?;
    pipe.read_to_string(&mut stdout).ok()?;
    parse_cli_version(&stdout)
}

fn should_refresh_copy(
    cli_version: Option<&semver::Version>,
    copy_version: Option<&semver::Version>,
) -> bool {
    matches!(
        (copy_version, cli_version),
        (Some(copy), Some(cli)) if copy.cmp_precedence(cli) == std::cmp::Ordering::Less
    )
}

fn refresh_copy(cli: &Path, copy: &Path) -> Result<bool> {
    let is_file = fs::symlink_metadata(copy).is_ok_and(|metadata| metadata.is_file());
    if !is_file || same_contents(cli, copy) {
        return Ok(false);
    }
    let cli_version = read_cli_version(cli);
    let copy_version = read_cli_version(copy);
    if !should_refresh_copy(cli_version.as_ref(), copy_version.as_ref()) {
        return Ok(false);
    }
    let bytes = fs::read(cli).map_err(|error| io_read_error(cli, error))?;
    write_atomic(copy, &bytes)?;
    Ok(true)
}

pub fn install_path_link(
    cli: &Path,
    destination: Option<&Path>,
    home: &Path,
    expected_plan_digest: &Sha256,
) -> Result<InstallPlan> {
    let plan = plan_path_link(cli, destination, home)?;
    if &plan.plan_digest != expected_plan_digest {
        return Err(AgendarError::new(
            ErrorCode::StaleAnswer,
            "The PATH destination changed after the plan was shown.",
        )
        .with_detail("install_plan_stale")
        .with_hint("Review the new plan and consent again."));
    }
    if plan.already_installed {
        return Ok(plan);
    }
    let destination = PathBuf::from(
        plan.destination
            .as_deref()
            .expect("a path-link plan always names a destination"),
    );
    if is_own_dangling_link(&destination) {
        if let Some(parent) = destination.parent() {
            refuse_symlinked_target(parent)?;
        }
        replace_symlink_atomic(cli, &destination)?;
        return Ok(plan);
    }
    refuse_symlinked_target(&destination)?;
    if let Ok(metadata) = fs::symlink_metadata(&destination) {
        if metadata.file_type().is_symlink() {
            return Err(AgendarError::new(
                ErrorCode::Unsupported,
                "Refusing to overwrite a symlink that points somewhere else.",
            )
            .with_detail("path_link_conflict"));
        }
        return Err(AgendarError::new(
            ErrorCode::Unsupported,
            "Refusing to overwrite an unrelated file in the PATH directory.",
        )
        .with_detail("path_link_conflict"));
    }
    if let Some(parent) = destination.parent() {
        refuse_symlinked_target(parent)?;
        fs::create_dir_all(parent).map_err(|error| io_write_error(parent, error))?;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(cli, &destination)
            .map_err(|error| io_write_error(&destination, error))?;
    }
    #[cfg(not(unix))]
    {
        fs::copy(cli, &destination).map_err(|error| io_write_error(&destination, error))?;
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_home_is_a_context_error() {
        let home = Path::new("/tmp/agendar-home");
        assert_eq!(
            claude_settings_path(home, None),
            Path::new("/tmp/agendar-home/.claude/settings.json")
        );
        let override_path = Path::new("/tmp/custom.json");
        assert_eq!(
            claude_settings_path(home, Some(override_path)),
            override_path
        );
    }

    #[test]
    fn the_observe_set_adds_only_its_silent_hooks_beside_existing_ones() {
        let home = tempfile::tempdir().expect("home");
        let settings = home.path().join(".claude/settings.json");
        std::fs::create_dir_all(settings.parent().expect("dir")).expect("dir");
        std::fs::write(
            &settings,
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"my-own-stop"}]}]}}"#,
        )
        .expect("settings");
        let cli = Path::new("/opt/agendar/bin/agendar");
        let plan = plan_claude_hook_set(HookSet::Observe, cli, None, home.path()).expect("plan");
        let events: Vec<&str> = plan
            .changes
            .iter()
            .map(|change| change.event.as_str())
            .collect();
        assert_eq!(
            events,
            ["UserPromptSubmit", "Stop", "Notification", "SessionEnd"]
        );
        assert!(
            plan.changes
                .iter()
                .all(|change| change.command.ends_with("hook observe"))
        );
        let done =
            install_claude_hook_set(HookSet::Observe, cli, None, home.path(), &plan.plan_digest)
                .expect("install");
        assert!(!done.already_installed);
        let written = std::fs::read_to_string(&settings).expect("written");
        assert!(written.contains("my-own-stop"), "the user's own hook stays");
        assert_eq!(written.matches("hook observe").count(), 4);
        assert!(
            plan_claude_hook_set(HookSet::Observe, cli, None, home.path())
                .expect("again")
                .already_installed
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_preexisting_staging_symlink_is_never_followed() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("dir");
        let victim = dir.path().join("victim.json");
        fs::write(&victim, br#"{"permissions":{"allow":["Bash(ls)"]}}"#).expect("victim");
        let settings = dir.path().join("settings.json");
        let planted = dir
            .path()
            .join(format!(".agendar-settings-{}.tmp", std::process::id()));
        symlink(&victim, &planted).expect("planted symlink");

        write_atomic(&settings, br#"{"hooks":{}}"#).expect("atomic write");

        assert_eq!(
            fs::read(&victim).expect("victim bytes"),
            br#"{"permissions":{"allow":["Bash(ls)"]}}"#,
            "the victim behind a staging symlink must never be written"
        );
        let metadata = fs::symlink_metadata(&settings).expect("settings metadata");
        assert!(
            metadata.file_type().is_file(),
            "the settings leaf must be a regular file, not a symlink"
        );
        assert_eq!(
            fs::read(&settings).expect("settings bytes"),
            br#"{"hooks":{}}"#
        );
        assert!(
            fs::symlink_metadata(&planted)
                .expect("planted metadata")
                .file_type()
                .is_symlink(),
            "the planted leaf is left as it was"
        );
        let leftovers = fs::read_dir(dir.path())
            .expect("dir")
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".agendar-settings-")
            })
            .count();
        assert_eq!(leftovers, 1, "only the planted symlink remains");
    }

    #[cfg(unix)]
    #[test]
    fn an_exclusive_staging_open_refuses_a_symlink_leaf() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("dir");
        let victim = dir.path().join("victim.json");
        fs::write(&victim, b"untouched").expect("victim");
        let leaf = dir.path().join("staged.tmp");
        symlink(&victim, &leaf).expect("symlink leaf");

        let error = open_new_leaf(&leaf).expect_err("an existing leaf is never opened");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&victim).expect("victim"), b"untouched");
        assert!(
            fs::symlink_metadata(&leaf)
                .expect("leaf")
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn an_executable_round_trips_through_its_quoting() {
        for path in ["/opt/agendar/bin/agendar", "/Users/o'neil/My Apps/agendar"] {
            assert_eq!(unquote(&shell_quote(path)), path);
        }
        assert_eq!(unquote("/plain/agendar"), "/plain/agendar");
    }

    #[cfg(unix)]
    #[test]
    fn the_stable_path_is_the_path_link_only_while_it_runs_this_cli() {
        let home = tempfile::tempdir().expect("home");
        let cli = home.path().join("App/agendar");
        let other = home.path().join("Other/agendar");
        for path in [&cli, &other] {
            fs::create_dir_all(path.parent().expect("dir")).expect("dir");
            fs::write(path, b"cli").expect("cli");
        }
        assert_eq!(stable_cli_path(&cli, home.path()), cli);
        let link = default_path_link(home.path());
        fs::create_dir_all(link.parent().expect("dir")).expect("dir");
        std::os::unix::fs::symlink(&other, &link).expect("link");
        assert_eq!(stable_cli_path(&cli, home.path()), cli, "links elsewhere");
        fs::remove_file(&link).expect("unlink");
        std::os::unix::fs::symlink(&cli, &link).expect("link");
        assert_eq!(stable_cli_path(&cli, home.path()), link);
        assert!(same_cli(&cli, &link));
        assert!(!same_cli(&other, &link));
    }

    #[test]
    fn version_comparison_refreshes_only_strictly_older_copies() {
        let v01 = parse_cli_version("agendar 0.1.0\n").expect("v01");
        let v02 = parse_cli_version("agendar.exe 0.2.0\r\n").expect("v02");
        let v03 = parse_cli_version("agendar 0.3.0").expect("v03");
        assert!(parse_cli_version("other 0.2.0").is_none());
        assert!(parse_cli_version("agendar not-a-version").is_none());
        assert!(parse_cli_version("").is_none());

        assert!(should_refresh_copy(Some(&v02), Some(&v01)));
        assert!(!should_refresh_copy(Some(&v02), Some(&v02)));
        assert!(!should_refresh_copy(Some(&v02), Some(&v03)));
        assert!(!should_refresh_copy(Some(&v02), None));
        assert!(!should_refresh_copy(None, Some(&v01)));
        assert!(!should_refresh_copy(None, None));
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_path_copy_is_refreshed_and_newer_or_unreadable_copies_are_kept() {
        use std::os::unix::fs::PermissionsExt as _;

        fn write_cli_stub(path: &Path, body: &str) {
            fs::write(path, body).expect("write stub");
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
        }

        let dir = tempfile::tempdir().expect("dir");
        let cli = dir.path().join("agendar-cli");
        let copy = dir.path().join("agendar-copy");
        let cli_body = "#!/bin/sh\necho 'agendar 0.2.0'\n";
        write_cli_stub(&cli, cli_body);

        assert!(!refresh_copy(&cli, &copy).expect("absent"));
        assert!(!copy.exists());

        let newer_body = "#!/bin/sh\necho 'agendar 0.3.0'\n";
        write_cli_stub(&copy, newer_body);
        assert!(!refresh_copy(&cli, &copy).expect("newer"));
        assert_eq!(fs::read_to_string(&copy).expect("copy"), newer_body);

        let broken_body = "#!/bin/sh\nexit 1\n";
        write_cli_stub(&copy, broken_body);
        assert!(!refresh_copy(&cli, &copy).expect("unreadable"));
        assert_eq!(fs::read_to_string(&copy).expect("copy"), broken_body);

        let older_body = "#!/bin/sh\necho 'agendar 0.1.0'\n";
        write_cli_stub(&copy, older_body);
        assert!(refresh_copy(&cli, &copy).expect("refresh"));
        assert_eq!(fs::read_to_string(&copy).expect("copy"), cli_body);
        assert!(!refresh_copy(&cli, &copy).expect("current"));
    }

    #[cfg(unix)]
    #[test]
    fn dangling_own_path_link_is_repaired_while_conflicts_remain_refused() {
        use std::os::unix::fs::symlink;

        let home = tempfile::tempdir().expect("home");
        let cli = home.path().join("App/agendar");
        fs::create_dir_all(cli.parent().expect("cli dir")).expect("cli dir");
        fs::write(&cli, b"cli").expect("cli");

        let link = default_path_link(home.path());
        fs::create_dir_all(link.parent().expect("bin dir")).expect("bin dir");

        let old_cli = home.path().join("OldApp/agendar");
        symlink(&old_cli, &link).expect("dangling own link");
        let plan = plan_path_link(&cli, None, home.path()).expect("plan repair");
        assert!(!plan.already_installed);
        install_path_link(&cli, None, home.path(), &plan.plan_digest).expect("repair install");
        assert_eq!(fs::read_link(&link).expect("repaired target"), cli);

        fs::remove_file(&link).expect("unlink");
        symlink(&old_cli, &link).expect("dangling own link");
        assert!(repair_path_link(&cli, home.path()).expect("startup repair"));
        assert_eq!(fs::read_link(&link).expect("repaired target"), cli);
        assert!(!repair_path_link(&cli, home.path()).expect("already live"));

        fs::remove_file(&link).expect("unlink");
        let other_dangling = home.path().join("OldApp/not-agendar");
        symlink(&other_dangling, &link).expect("dangling other link");
        assert!(plan_path_link(&cli, None, home.path()).is_err());
        assert!(!repair_path_link(&cli, home.path()).expect("skip other dangling"));
        assert_eq!(fs::read_link(&link).expect("kept"), other_dangling);

        fs::remove_file(&link).expect("unlink");
        fs::write(&link, b"unrelated").expect("regular file");
        let file_plan = plan_path_link(&cli, None, home.path()).expect("plan");
        let conflict = install_path_link(&cli, None, home.path(), &file_plan.plan_digest)
            .expect_err("regular file conflict");
        assert_eq!(conflict.detail(), Some("path_link_conflict"));
        assert!(!repair_path_link(&cli, home.path()).expect("skip regular file"));
        assert_eq!(fs::read(&link).expect("kept"), b"unrelated");
    }

    #[test]
    fn the_plan_digest_changes_when_a_change_changes() {
        let plan = InstallPlan {
            harness: Some(Harness::ClaudeCode),
            settings_path: Some("/tmp/settings.json".to_owned()),
            changes: vec![HookChange {
                event: "Stop".to_owned(),
                command: "a hook stop".to_owned(),
                timeout_s: 60,
                async_rewake: false,
            }],
            requires_consent: true,
            plan_digest: Sha256::from_bytes(b""),
            already_installed: false,
            destination: None,
            command: None,
            cli_path: None,
        }
        .seal()
        .expect("seal");
        let mut other = plan.clone();
        other.changes[0].command = "b hook stop".to_owned();
        let other = other.seal().expect("seal");
        assert_ne!(plan.plan_digest, other.plan_digest);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingKind {
    Hooks,
    Mcp,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingState {
    Bound,
    NotBound,
    Stale,
    Unreadable,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub harness: Harness,
    pub kind: BindingKind,
    pub state: BindingState,
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub older_path: bool,
}

pub const BINDABLE: [Harness; 7] = [
    Harness::ClaudeCode,
    Harness::Codex,
    Harness::Cursor,
    Harness::Agy,
    Harness::OpenCode,
    Harness::Pi,
    Harness::Dsh,
];

pub fn binding_kind(harness: Harness) -> Option<BindingKind> {
    match harness {
        Harness::ClaudeCode | Harness::Codex => Some(BindingKind::Hooks),
        Harness::Pi | Harness::OpenCode | Harness::Cursor | Harness::Agy | Harness::Gemini => {
            Some(BindingKind::Mcp)
        }
        Harness::Dsh => Some(BindingKind::Manual),
        Harness::Generic | Harness::Herdr => None,
    }
}

pub fn detect_harness() -> Option<Harness> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("CURSOR_AGENT") || set("CURSOR_CONVERSATION_ID") {
        Some(Harness::Cursor)
    } else if set("ANTIGRAVITY_AGENT") {
        Some(Harness::Agy)
    } else if set("PI_CODING_AGENT") || set("PI_SESSION_ID") {
        Some(Harness::Pi)
    } else if set("OPENCODE") || set("OPENCODE_PID") {
        Some(Harness::OpenCode)
    } else if set("DSH_SHELL") || set("DSH_SESSION_ID") {
        Some(Harness::Dsh)
    } else if set("CODEX_THREAD_ID") {
        Some(Harness::Codex)
    } else if set("CLAUDECODE") || set("CLAUDE_CODE_ENTRYPOINT") {
        Some(Harness::ClaudeCode)
    } else {
        None
    }
}

fn hook_set_for(harness: Harness) -> Option<HookSet> {
    match harness {
        Harness::ClaudeCode => Some(HookSet::Skill),
        Harness::Codex => Some(HookSet::Codex),
        _ => None,
    }
}

fn is_agendar_hook(set: HookSet, command: &str) -> bool {
    let actions: &[&str] = match set {
        HookSet::Skill => &[
            "hook session-start",
            "hook user-prompt-submit",
            "hook post-tool-use",
            "hook stop",
            "hook rewake",
        ],
        HookSet::Codex => &[
            "hook --harness codex session-start",
            "hook --harness codex user-prompt-submit",
            "hook --harness codex post-tool-use",
            "hook --harness codex stop",
        ],
        HookSet::Observe => &["hook observe"],
    };
    command.to_ascii_lowercase().contains("agendar")
        && actions
            .iter()
            .any(|action| command.trim_end().ends_with(action))
}

fn hook_commands_in(value: &Value) -> Vec<String> {
    let mut commands = Vec::new();
    if let Some(hooks) = value.get("hooks").and_then(Value::as_object) {
        for entries in hooks.values().filter_map(Value::as_array) {
            for entry in entries {
                if let Some(list) = entry.get("hooks").and_then(Value::as_array) {
                    commands.extend(
                        list.iter()
                            .filter_map(|hook| hook.get("command").and_then(Value::as_str))
                            .map(str::to_owned),
                    );
                }
            }
        }
    }
    commands
}

fn executable_found(harness: Harness, home: &Path) -> bool {
    let names: &[&str] = match harness {
        Harness::ClaudeCode => &["claude"],
        Harness::Codex => &["codex"],
        Harness::Pi => &["pi"],
        Harness::OpenCode => &["opencode"],
        Harness::Cursor => &["cursor-agent"],
        Harness::Agy => &["agy"],
        Harness::Gemini => &["gemini"],
        Harness::Dsh => &["dsh"],
        Harness::Generic | Harness::Herdr => &[],
    };
    let suffixes: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            names.iter().any(|name| {
                suffixes
                    .iter()
                    .any(|suffix| dir.join(format!("{name}{suffix}")).is_file())
            })
        })
    });
    on_path || (harness == Harness::Dsh && home.join(".dsh").is_dir())
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        text[1..text.len() - 1].replace("'\\''", "'")
    } else if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text[1..text.len() - 1].replace("\\\"", "\"")
    } else {
        text.to_owned()
    }
}

fn names_cli(command: &str, suffix: &str, cli: &Path) -> bool {
    command
        .trim_end()
        .strip_suffix(suffix)
        .is_some_and(|executable| same_cli(Path::new(&unquote(executable)), cli))
}

fn mcp_entry_cli(entry: &Value) -> Option<&str> {
    let command = entry.get("command")?;
    command
        .as_str()
        .or_else(|| command.get(0).and_then(Value::as_str))
}

fn with_mcp_cli(entry: &Value, cli: &str) -> Value {
    let mut entry = entry.clone();
    match entry.get_mut("command") {
        Some(Value::String(command)) => *command = cli.to_owned(),
        Some(Value::Array(command)) if !command.is_empty() => command[0] = json!(cli),
        _ => {}
    }
    entry
}

pub fn binding_status(harness: Harness, cli: &Path, home: &Path) -> Option<Binding> {
    inspect(harness, cli, home).map(|(binding, _)| binding)
}

fn inspect(harness: Harness, cli: &Path, home: &Path) -> Option<(Binding, bool)> {
    let kind = binding_kind(harness)?;
    let found = executable_found(harness, home);
    let binding = |state, path: Option<PathBuf>, detail: &str| Binding {
        harness,
        kind,
        state,
        found,
        path: path.map(|path| path.to_string_lossy().into_owned()),
        detail: detail.to_owned(),
        older_path: false,
    };
    Some(match kind {
        BindingKind::Hooks => {
            let set = hook_set_for(harness)?;
            let path = hook_file_path(set, home, None);
            match read_settings(&path) {
                Err(error) => (
                    binding(BindingState::Unreadable, Some(path), error.message()),
                    false,
                ),
                Ok(current) => {
                    let wanted = commands_for(set, cli).unwrap_or_default();
                    let quoted = shell_quote(&cli.to_string_lossy());
                    let suffixes: Vec<&str> = wanted
                        .iter()
                        .filter_map(|change| change.command.strip_prefix(&quoted))
                        .collect();
                    let present = hook_commands_in(&current);
                    let all = suffixes.iter().all(|suffix| {
                        present
                            .iter()
                            .any(|command| names_cli(command, suffix, cli))
                    });
                    let ours: Vec<&String> = present
                        .iter()
                        .filter(|command| is_agendar_hook(set, command))
                        .collect();
                    let foreign = ours.iter().any(|command| {
                        !suffixes
                            .iter()
                            .any(|suffix| names_cli(command, suffix, cli))
                    });
                    if all && !foreign {
                        let mut bound =
                            binding(BindingState::Bound, Some(path), "Hooks installed.");
                        bound.older_path = !wanted
                            .iter()
                            .all(|change| present.contains(&change.command));
                        (bound, false)
                    } else if !ours.is_empty() {
                        (
                            binding(
                                BindingState::Stale,
                                Some(path),
                                "Hooks point to another Agendar install or are incomplete; rebind.",
                            ),
                            foreign,
                        )
                    } else {
                        (
                            binding(BindingState::NotBound, Some(path), "No Agendar hooks."),
                            false,
                        )
                    }
                }
            }
        }
        BindingKind::Mcp => {
            let target = mcp_target(harness, cli, home).ok()?;
            match read_settings(&target.path) {
                Err(error) => (
                    binding(BindingState::Unreadable, Some(target.path), error.message()),
                    false,
                ),
                Ok(current) => match current
                    .get(target.servers_key)
                    .and_then(|servers| servers.get("agendar"))
                {
                    None => (
                        binding(
                            BindingState::NotBound,
                            Some(target.path),
                            "No agendar MCP server.",
                        ),
                        false,
                    ),
                    Some(entry) => {
                        let this = mcp_entry_cli(entry)
                            .is_some_and(|executable| same_cli(Path::new(executable), cli));
                        if this && with_mcp_cli(entry, &cli.to_string_lossy()) == target.entry {
                            let mut bound = binding(
                                BindingState::Bound,
                                Some(target.path),
                                "MCP server added.",
                            );
                            bound.older_path = entry != &target.entry;
                            (bound, false)
                        } else {
                            (
                                binding(
                                    BindingState::Stale,
                                    Some(target.path),
                                    "The agendar MCP entry points elsewhere; rebind.",
                                ),
                                !this,
                            )
                        }
                    }
                },
            }
        }
        BindingKind::Manual => (
            binding(
                BindingState::Manual,
                None,
                &format!(
                    "Add an MCP server row to dsh's mcp-client config: stdio, command `{}`, args `mcp --harness dsh`.",
                    cli.to_string_lossy()
                ),
            ),
            false,
        ),
    })
}

pub fn bindings(cli: &Path, home: &Path) -> Vec<Binding> {
    let mut rows: Vec<Binding> = BINDABLE
        .iter()
        .filter_map(|harness| binding_status(*harness, cli, home))
        .collect();
    if let Some(gemini) = binding_status(Harness::Gemini, cli, home)
        && matches!(gemini.state, BindingState::Bound | BindingState::Stale)
    {
        rows.push(gemini);
    }
    rows
}

pub fn bind(harness: Harness, cli: &Path, home: &Path) -> Result<Binding> {
    refuse_deprecated_gemini(harness)?;
    match binding_kind(harness) {
        Some(BindingKind::Hooks) => {
            let set = hook_set_for(harness).expect("hooks kind has a set");
            unbind_hooks(set, home)?;
            let plan = plan_claude_hook_set(set, cli, None, home)?;
            install_claude_hook_set(set, cli, None, home, &plan.plan_digest)?;
        }
        Some(BindingKind::Mcp) => {
            let plan = plan_mcp(harness, cli, home)?;
            install_mcp(harness, cli, home, &plan.plan_digest)?;
            if harness == Harness::Agy {
                install_agy_hooks(cli, home)?;
            }
        }
        Some(BindingKind::Manual) | None => {
            let detail = binding_status(harness, cli, home)
                .map(|binding| binding.detail)
                .unwrap_or_default();
            return Err(AgendarError::new(
                ErrorCode::Unsupported,
                "This harness is bound by hand.",
            )
            .with_detail("bind_manual")
            .with_hint(detail));
        }
    }
    binding_status(harness, cli, home)
        .ok_or_else(|| AgendarError::new(ErrorCode::Io, "The binding could not be read back."))
}

pub fn next_step(harness: Harness) -> &'static str {
    match harness {
        Harness::ClaudeCode => "Restart Claude Code (or open /hooks) so the Agendar hooks load.",
        Harness::Codex => {
            "Open /hooks in Codex and trust the Agendar hooks; Codex trusts each hook by its command, so trust them again whenever the Agendar path changes."
        }
        _ => "Restart the agent so it loads the agendar MCP server, then call its `board` tool.",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindResult {
    Bound,
    WouldBind,
    AlreadyBound,
    OtherAgendar,
    Manual,
    Failed,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindOutcome {
    pub harness: Harness,
    pub result: BindResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<InstallPlan>,
}

pub fn bind_all(cli: &Path, home: &Path, dry_run: bool, replace: bool) -> Vec<BindOutcome> {
    BINDABLE
        .iter()
        .filter_map(|harness| inspect(*harness, cli, home))
        .map(|(binding, foreign)| {
            let harness = binding.harness;
            let outcome = |result, next_step: Option<String>, plan| BindOutcome {
                harness,
                result,
                path: binding.path.clone(),
                next_step,
                plan,
            };
            if !binding.found {
                return outcome(BindResult::NotFound, None, None);
            }
            match binding.state {
                BindingState::Bound => return outcome(BindResult::AlreadyBound, None, None),
                BindingState::Manual => {
                    return outcome(BindResult::Manual, Some(binding.detail.clone()), None);
                }
                BindingState::Unreadable => {
                    return outcome(BindResult::Failed, Some(binding.detail.clone()), None);
                }
                BindingState::Stale if foreign && !replace => {
                    return outcome(
                        BindResult::OtherAgendar,
                        Some(
                            "Bound to another Agendar; pass --replace to switch it to this one."
                                .to_owned(),
                        ),
                        None,
                    );
                }
                BindingState::Stale | BindingState::NotBound => {}
            }
            let failed = |error: AgendarError| {
                let message = match error.hint() {
                    Some(hint) => format!("{} {hint}", error.message()),
                    None => error.message().to_owned(),
                };
                outcome(BindResult::Failed, Some(message), None)
            };
            if dry_run {
                let plan = match hook_set_for(harness) {
                    Some(set) => plan_claude_hook_set(set, cli, None, home),
                    None => plan_mcp(harness, cli, home),
                };
                return match plan {
                    Ok(plan) => outcome(
                        BindResult::WouldBind,
                        Some(next_step(harness).to_owned()),
                        Some(plan),
                    ),
                    Err(error) => failed(error),
                };
            }
            match bind(harness, cli, home) {
                Ok(_) => outcome(BindResult::Bound, Some(next_step(harness).to_owned()), None),
                Err(error) => failed(error),
            }
        })
        .collect()
}

pub fn unbind(harness: Harness, cli: &Path, home: &Path) -> Result<Binding> {
    match binding_kind(harness) {
        Some(BindingKind::Hooks) => {
            unbind_hooks(hook_set_for(harness).expect("hooks kind has a set"), home)?;
        }
        Some(BindingKind::Mcp) => {
            let target = mcp_target(harness, cli, home)?;
            let mut value = read_settings(&target.path)?;
            let removed = value
                .get_mut(target.servers_key)
                .and_then(Value::as_object_mut)
                .and_then(|servers| servers.remove("agendar"))
                .is_some();
            if removed {
                write_settings(&target.path, &value)?;
            }
            if harness == Harness::Agy {
                unbind_agy_hooks(home)?;
            }
        }
        Some(BindingKind::Manual) | None => {
            return Err(AgendarError::new(
                ErrorCode::Unsupported,
                "This harness is bound by hand; remove the row from its config.",
            )
            .with_detail("bind_manual"));
        }
    }
    binding_status(harness, cli, home)
        .ok_or_else(|| AgendarError::new(ErrorCode::Io, "The binding could not be read back."))
}

fn agy_hooks_path(home: &Path) -> PathBuf {
    home.join(".gemini").join("config").join("hooks.json")
}

fn agy_hooks_entry(cli: &Path) -> Value {
    let quoted = shell_quote(&cli.to_string_lossy());
    json!({
        "SessionStart": [
            {
                "type": "command",
                "command": format!("{quoted} hook --harness agy session-start"),
                "timeout": 15
            }
        ],
        "PreInvocation": [
            {
                "type": "command",
                "command": format!("{quoted} hook --harness agy user-prompt-submit"),
                "timeout": 10
            }
        ],
        "Stop": [
            {
                "type": "command",
                "command": format!("{quoted} hook --harness agy stop"),
                "timeout": 60
            }
        ]
    })
}

fn install_agy_hooks(cli: &Path, home: &Path) -> Result<()> {
    let path = agy_hooks_path(home);
    refuse_symlinked_target(&path)?;
    let mut value = read_settings(&path)?;
    let entry = agy_hooks_entry(cli);
    if value.get("agendar") == Some(&entry) {
        return Ok(());
    }
    let root = value.as_object_mut().ok_or_else(|| {
        AgendarError::validation_at(
            "/settings",
            "settings_not_object",
            "hooks.json must be a JSON object.",
        )
    })?;
    root.insert("agendar".to_owned(), entry);
    write_settings(&path, &value)
}

fn unbind_agy_hooks(home: &Path) -> Result<()> {
    let path = agy_hooks_path(home);
    if !path.exists() {
        return Ok(());
    }
    refuse_symlinked_target(&path)?;
    let mut value = read_settings(&path)?;
    let removed = value
        .as_object_mut()
        .and_then(|root| root.remove("agendar"))
        .is_some();
    if removed {
        write_settings(&path, &value)?;
    }
    Ok(())
}

fn unbind_hooks(set: HookSet, home: &Path) -> Result<()> {
    let path = hook_file_path(set, home, None);
    let mut value = read_settings(&path)?;
    let mut changed = false;
    if let Some(hooks) = value.get_mut("hooks").and_then(Value::as_object_mut) {
        for entries in hooks.values_mut().filter_map(Value::as_array_mut) {
            for entry in entries.iter_mut() {
                if let Some(list) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                    let before = list.len();
                    list.retain(|hook| {
                        !hook
                            .get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|command| is_agendar_hook(set, command))
                    });
                    changed |= list.len() != before;
                }
            }
            entries.retain(|entry| {
                entry
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_none_or(|list| !list.is_empty())
            });
        }
        hooks.retain(|_, entries| entries.as_array().is_none_or(|list| !list.is_empty()));
    }
    if changed {
        write_settings(&path, &value)?;
    }
    Ok(())
}

fn write_settings(path: &Path, value: &Value) -> Result<()> {
    refuse_symlinked_target(path)?;
    if path.exists() {
        backup_once(path)?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot serialize the settings file: {error}."),
        )
        .with_detail("settings_serialize")
    })?;
    write_atomic(path, &bytes)
}
