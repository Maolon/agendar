use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::wake::{
    HostWakeReady, WakeLifecycle, WakeOutcome, WakeProfileSummary, WakeStatus, WakeTrigger,
    is_wake_label, is_wake_profile_id,
};
use crate::model::{
    EventId, HandoffStatus, Harness, HostId, Liveness, MailThreadStatus, ObservedState,
    ProjectSlug, ProjectState, ReceiptSource, ReviewStatus, SessionId, UtcTime,
};
use crate::reduce::audience::{Audience, Route, waiting_since};
use crate::runtime::local_state::{
    Config, acquire_lock, ensure_dir, normalize_lexical_path, read_json_value, write_json_atomic,
};
use crate::runtime::presence::{self, PresenceState};
use crate::runtime::sessions::{
    LocalSession, RuntimeState, process_identity, sanitize_terminal_id,
};
use crate::runtime::steward::record_session_terminal;
pub use crate::runtime::wake_log::{
    DECISION_LOG_KEEP, DECISION_LOG_MAX_BYTES, WAKE_LOG_DIR, WakeDecisionEntry, WakeDecisionKind,
    decision_log_path, recent_wake_decisions,
};
use crate::runtime::wake_log::{Decision, DecisionLog, WaitingCounts};
use crate::service::Service;
use crate::vault::{Clock, SystemClock};

pub const WAKE_CONFIG_VERSION: u8 = 1;
pub const WAKE_CONFIG_FILE: &str = "wake.json";
pub const WAKE_STATE_FILE: &str = "wake_state.json";
pub const WAKE_LOCK_FILE: &str = "wake.lock";
pub const WAKE_REQUEST_TTL_S: i64 = 60 * 60;
const HANDLED_TTL_S: i64 = 7 * 24 * 60 * 60;
const MAX_EXTRA_ARGS: usize = 32;
const MAX_ARG_BYTES: usize = 1_024;
const HOUR_MS: i64 = 60 * 60 * 1_000;
pub const WARM_WAKE_PROFILE: &str = "warm-herdr";
pub const WAKE_ROLE_ENV: &str = "AGENDAR_WAKE_ROLE";
pub const WAKE_ROLE_DISPATCHER: &str = "dispatcher";
const HC_SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const HC_LS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const HC_GET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const HC_DISCOVERY_BUDGET: std::time::Duration = std::time::Duration::from_secs(8);
const MAX_HC_GET: usize = 12;
const MAX_INSPECT_SESSIONS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeDriver {
    Herdr,
    CliHeadless,
    Acpx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeLimits {
    #[serde(default = "default_debounce")]
    pub debounce_s: u64,
    #[serde(default = "default_cooldown")]
    pub cooldown_s: u64,
    #[serde(default = "default_concurrent")]
    pub max_concurrent_per_project: u32,
    #[serde(default = "default_per_hour")]
    pub max_wakes_per_hour: u32,
}

const fn default_debounce() -> u64 {
    15
}
const fn default_cooldown() -> u64 {
    60
}
const fn default_concurrent() -> u32 {
    1
}
const fn default_per_hour() -> u32 {
    6
}

impl Default for WakeLimits {
    fn default() -> Self {
        Self {
            debounce_s: default_debounce(),
            cooldown_s: default_cooldown(),
            max_concurrent_per_project: default_concurrent(),
            max_wakes_per_hour: default_per_hour(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeProfileConfig {
    pub label: String,
    pub harness: Harness,
    pub driver: WakeDriver,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectSlug>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_wake_threads: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeConfig {
    pub v: u8,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub primary_for_projects: Vec<ProjectSlug>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_wake_projects: Vec<ProjectSlug>,
    #[serde(default)]
    pub limits: WakeLimits,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, WakeProfileConfig>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warm_wake_herdr: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatcher_profile: Option<String>,
}

impl Default for WakeConfig {
    fn default() -> Self {
        Self {
            v: WAKE_CONFIG_VERSION,
            enabled: false,
            primary_for_projects: Vec::new(),
            auto_wake_projects: Vec::new(),
            limits: WakeLimits::default(),
            profiles: BTreeMap::new(),
            warm_wake_herdr: false,
            dispatcher_profile: None,
        }
    }
}

fn config_error(
    field: impl Into<String>,
    detail: &str,
    message: impl Into<String>,
) -> AgendarError {
    AgendarError::validation_at(field, detail, message)
}

impl WakeConfig {
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join(WAKE_CONFIG_FILE)
    }

    pub fn load(data_root: &Path) -> Result<Option<Self>> {
        let Some(value) = read_json_value(&Self::path(data_root))? else {
            return Ok(None);
        };
        let version = value.get("v").and_then(serde_json::Value::as_u64);
        if version != Some(u64::from(WAKE_CONFIG_VERSION)) {
            return Err(AgendarError::new(
                ErrorCode::Unsupported,
                "wake.json has a missing or unsupported version.",
            )
            .with_detail("wake_config_version")
            .with_hint("Set \"v\": 1."));
        }
        let config: Self = serde_json::from_value(value).map_err(|error| {
            config_error(
                "/wake",
                "wake_config_malformed",
                format!("wake.json has an unexpected shape: {error}."),
            )
        })?;
        config.validate()?;
        Ok(Some(config))
    }

    pub fn load_or_default(data_root: &Path) -> Result<Self> {
        Ok(Self::load(data_root)?.unwrap_or_default())
    }

    pub fn save(&self, data_root: &Path) -> Result<()> {
        self.validate()?;
        let mut stored = self.clone();
        stored.v = WAKE_CONFIG_VERSION;
        let _lock = acquire_lock(&data_root.join(WAKE_LOCK_FILE))?;
        write_json_atomic(&Self::path(data_root), &stored)
    }

    pub fn validate(&self) -> Result<()> {
        for (id, profile) in &self.profiles {
            let at = format!("/profiles/{id}");
            if !is_wake_profile_id(id) {
                return Err(config_error(
                    at,
                    "wake_profile_id",
                    "A profile id is 1 to 32 of a-z, 0-9, `-` or `_`.",
                ));
            }
            if !is_wake_label(&profile.label) {
                return Err(config_error(
                    format!("{at}/label"),
                    "wake_label",
                    "A profile label is a short single-line name, never a path or command.",
                ));
            }
            if let Some(cwd) = &profile.cwd
                && !cwd.is_absolute()
            {
                return Err(config_error(
                    format!("{at}/cwd"),
                    "wake_cwd",
                    "A profile folder must be an absolute path.",
                ));
            }
            if let Some(executable) = &profile.executable {
                let text = executable.to_string_lossy();
                let bare = executable.components().count() == 1 && !executable.is_absolute();
                if text.is_empty()
                    || text.chars().any(char::is_control)
                    || !(bare || executable.is_absolute())
                {
                    return Err(config_error(
                        format!("{at}/executable"),
                        "wake_executable",
                        "A profile program is an absolute path or a bare command name.",
                    ));
                }
            }
            if profile.extra_args.len() > MAX_EXTRA_ARGS {
                return Err(config_error(
                    format!("{at}/extra_args"),
                    "wake_args_limit",
                    format!("A profile takes at most {MAX_EXTRA_ARGS} extra arguments."),
                ));
            }
            for (index, arg) in profile.extra_args.iter().enumerate() {
                if arg.len() > MAX_ARG_BYTES || arg.chars().any(char::is_control) {
                    return Err(config_error(
                        format!("{at}/extra_args/{index}"),
                        "wake_arg",
                        "An extra argument is one line of at most 1024 bytes.",
                    ));
                }
            }
            if profile.driver != WakeDriver::Acpx
                && profile.executable.is_none()
                && default_command(profile.harness).is_none()
            {
                return Err(config_error(
                    format!("{at}/executable"),
                    "wake_harness_command",
                    "This harness has no usual command; set `executable`.",
                ));
            }
            if profile.driver == WakeDriver::CliHeadless && headless_args(profile.harness).is_none()
            {
                return Err(config_error(
                    format!("{at}/driver"),
                    "wake_driver_unsupported",
                    "This harness has no headless mode; use the herdr or acpx driver.",
                ));
            }
        }
        if let Some(dispatcher) = &self.dispatcher_profile
            && !self.profiles.contains_key(dispatcher)
        {
            return Err(config_error(
                "/dispatcher_profile",
                "wake_dispatcher_missing",
                "The dispatcher must be one of the configured profiles.",
            ));
        }
        let limits = &self.limits;
        if limits.debounce_s > 3_600
            || limits.cooldown_s > 86_400
            || !(1..=8).contains(&limits.max_concurrent_per_project)
            || !(1..=60).contains(&limits.max_wakes_per_hour)
        {
            return Err(config_error(
                "/limits",
                "wake_limits",
                "Limits: debounce_s <= 3600, cooldown_s <= 86400, max_concurrent_per_project 1..=8, max_wakes_per_hour 1..=60.",
            ));
        }
        Ok(())
    }

    pub fn sample() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "claude".to_owned(),
            WakeProfileConfig {
                label: "Claude Code".to_owned(),
                harness: Harness::ClaudeCode,
                driver: WakeDriver::Herdr,
                cwd: None,
                executable: None,
                extra_args: Vec::new(),
                projects: Vec::new(),
                auto_wake_threads: false,
            },
        );
        Self {
            profiles,
            ..Self::default()
        }
    }

    pub fn is_dispatcher(&self, id: &str) -> bool {
        self.dispatcher_profile.as_deref() == Some(id)
    }

    pub fn profiles_for<'a>(
        &'a self,
        project: &ProjectSlug,
        linked: &BTreeSet<ProjectSlug>,
    ) -> Vec<(&'a String, &'a WakeProfileConfig)> {
        self.profiles
            .iter()
            .filter(|(_, profile)| {
                if profile.projects.is_empty() {
                    linked.contains(project)
                } else {
                    profile.projects.contains(project)
                }
            })
            .collect()
    }

    pub fn armed_projects(&self, linked: &BTreeSet<ProjectSlug>) -> BTreeSet<ProjectSlug> {
        if !self.enabled {
            return BTreeSet::new();
        }
        let mut armed = BTreeSet::new();
        for profile in self.profiles.values() {
            if profile.projects.is_empty() {
                armed.extend(linked.iter().cloned());
            } else {
                armed.extend(profile.projects.iter().cloned());
            }
        }
        armed
    }

    pub fn cold_auto_wake(&self, project: &ProjectSlug, linked: &BTreeSet<ProjectSlug>) -> bool {
        self.enabled
            && self.primary_for_projects.contains(project)
            && self.auto_wake_projects.contains(project)
            && self
                .profiles_for(project, linked)
                .into_iter()
                .any(|(id, profile)| profile.auto_wake_threads || self.is_dispatcher(id))
    }

    pub fn warm_wake_covers(&self, project: &ProjectSlug, linked: &BTreeSet<ProjectSlug>) -> bool {
        self.enabled
            && self.warm_wake_herdr
            && (linked.contains(project)
                || self.auto_wake_projects.contains(project)
                || !self.profiles_for(project, linked).is_empty())
    }

    pub fn project_wake_mode(
        &self,
        project: &ProjectSlug,
        linked: &BTreeSet<ProjectSlug>,
    ) -> ProjectWakeMode {
        if !self.enabled {
            return ProjectWakeMode::Disabled;
        }
        let cold = self.cold_auto_wake(project, linked);
        let warm = self.warm_wake_covers(project, linked);
        match (cold, warm) {
            (true, true) => ProjectWakeMode::ColdAndWarm,
            (true, false) => ProjectWakeMode::ColdOnly,
            (false, true) => ProjectWakeMode::WarmOnly,
            (false, false) if !self.profiles_for(project, linked).is_empty() => {
                ProjectWakeMode::ManualOnly
            }
            (false, false) => ProjectWakeMode::Disabled,
        }
    }

    pub fn project_modes(
        &self,
        linked: &BTreeSet<ProjectSlug>,
    ) -> BTreeMap<ProjectSlug, ProjectWakeMode> {
        let mut projects: BTreeSet<ProjectSlug> = linked.clone();
        projects.extend(self.armed_projects(linked));
        projects.extend(self.primary_for_projects.iter().cloned());
        projects.extend(self.auto_wake_projects.iter().cloned());
        projects
            .into_iter()
            .map(|project| {
                let mode = self.project_wake_mode(&project, linked);
                (project, mode)
            })
            .collect()
    }

    pub fn advertisement(
        &self,
        project: &ProjectSlug,
        linked: &BTreeSet<ProjectSlug>,
    ) -> HostWakeReady {
        let profiles: Vec<WakeProfileSummary> = if self.enabled {
            self.profiles_for(project, linked)
                .into_iter()
                .map(|(id, profile)| WakeProfileSummary {
                    id: id.clone(),
                    label: profile.label.clone(),
                    harness: profile.harness,
                    auto_wake_threads: (profile.auto_wake_threads
                        || self.dispatcher_profile.as_deref() == Some(id.as_str()))
                        && self.auto_wake_projects.contains(project),
                })
                .collect()
        } else {
            Vec::new()
        };
        if profiles.is_empty() {
            return HostWakeReady {
                profiles: Vec::new(),
                projects: Vec::new(),
                primary_projects: Vec::new(),
                enabled: false,
            };
        }
        let primary = self.primary_for_projects.contains(project);
        HostWakeReady {
            profiles,
            projects: vec![project.clone()],
            primary_projects: if primary {
                vec![project.clone()]
            } else {
                Vec::new()
            },
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectWakeMode {
    ColdAndWarm,
    ColdOnly,
    WarmOnly,
    ManualOnly,
    Disabled,
}

pub fn wake_enabled(data_root: &Path) -> bool {
    WakeConfig::load(data_root)
        .ok()
        .flatten()
        .is_some_and(|config| config.enabled)
}

pub fn wake_due(data_root: &Path) -> bool {
    wake_enabled(data_root)
        || WakeRuntime::load(data_root).is_ok_and(|runtime| !runtime.advertised.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeChild {
    pub project: ProjectSlug,
    pub profile: String,
    pub wake: EventId,
    pub pid: u32,
    pub process_start: u64,
    pub started_at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeRuntime {
    pub v: u8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub advertised: BTreeMap<ProjectSlug, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<WakeChild>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wakes: BTreeMap<ProjectSlug, Vec<UtcTime>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub handled_requests: BTreeMap<EventId, UtcTime>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub handled_threads: BTreeMap<String, UtcTime>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub handled_items: BTreeMap<String, UtcTime>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub warm_wakes: BTreeMap<ProjectSlug, Vec<UtcTime>>,
}

impl Default for WakeRuntime {
    fn default() -> Self {
        Self {
            v: WAKE_CONFIG_VERSION,
            advertised: BTreeMap::new(),
            children: Vec::new(),
            wakes: BTreeMap::new(),
            handled_requests: BTreeMap::new(),
            handled_threads: BTreeMap::new(),
            handled_items: BTreeMap::new(),
            warm_wakes: BTreeMap::new(),
        }
    }
}

impl WakeRuntime {
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join(WAKE_STATE_FILE)
    }

    pub fn load(data_root: &Path) -> Result<Self> {
        let Some(value) = read_json_value(&Self::path(data_root))? else {
            return Ok(Self::default());
        };
        serde_json::from_value(value).map_err(|error| {
            config_error(
                "/wake-state",
                "wake_state_malformed",
                format!("wake_state.json has an unexpected shape: {error}."),
            )
        })
    }

    fn save(&self, data_root: &Path) -> Result<()> {
        write_json_atomic(&Self::path(data_root), self)
    }

    pub fn live_children(&self, project: &ProjectSlug, launcher: &dyn WakeLauncher) -> usize {
        self.children
            .iter()
            .filter(|child| &child.project == project)
            .filter(|child| launcher.is_alive(child.pid, child.process_start))
            .count()
    }

    fn prune(&mut self, now: UtcTime, launcher: &dyn WakeLauncher) {
        self.children
            .retain(|child| launcher.is_alive(child.pid, child.process_start));
        for times in self.wakes.values_mut() {
            times.retain(|at| now.millis() - at.millis() < HOUR_MS);
        }
        self.wakes.retain(|_, times| !times.is_empty());
        for times in self.warm_wakes.values_mut() {
            times.retain(|at| now.millis() - at.millis() < HOUR_MS);
        }
        self.warm_wakes.retain(|_, times| !times.is_empty());
        let horizon = HANDLED_TTL_S * 1_000;
        self.handled_requests
            .retain(|_, at| now.millis() - at.millis() < horizon);
        self.handled_threads
            .retain(|_, at| now.millis() - at.millis() < horizon);
        self.handled_items
            .retain(|_, at| now.millis() - at.millis() < horizon);
    }

    pub fn is_handled(&self, item: &WaitingItem) -> bool {
        self.handled_items.contains_key(&item.key)
            || item
                .legacy_key()
                .is_some_and(|key| self.handled_threads.contains_key(&key))
    }

    fn mark_handled(&mut self, items: &[WaitingItem], now: UtcTime) {
        for item in items {
            self.handled_items.insert(item.key.clone(), now);
            if let Some(key) = item.legacy_key() {
                self.handled_threads.insert(key, now);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WakeLaunch {
    pub project: ProjectSlug,
    pub profile: String,
    pub driver: WakeDriver,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakeSpawned {
    pub pid: u32,
    pub process_start: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WarmWakeOutcome {
    Delivered,
    Busy,
    Blocked,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HerdrTerminal {
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground_pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_ms: Option<i64>,
}

impl HerdrTerminal {
    pub fn runs(&self, pid: u32) -> bool {
        self.foreground_pid == Some(pid) || self.pid == Some(pid)
    }
}

pub trait WakeLauncher {
    fn launch(&self, launch: &WakeLaunch) -> Result<WakeSpawned>;

    fn is_alive(&self, pid: u32, process_start: u64) -> bool {
        process_identity(pid) == Some(process_start)
    }

    fn warm_wake_herdr(&self, _terminal_id: &str, _signal: &str) -> WarmWakeOutcome {
        WarmWakeOutcome::Unavailable("unsupported".to_owned())
    }

    fn discover_herdr_terminals(&self, _cwds: &[PathBuf]) -> Vec<HerdrTerminal> {
        Vec::new()
    }
}

#[derive(Debug, Clone)]
pub struct ProcessWakeLauncher {
    log_dir: Option<PathBuf>,
    data_root: Option<PathBuf>,
    hc_path: Option<std::ffi::OsString>,
}

impl ProcessWakeLauncher {
    pub fn new(data_root: &Path) -> Self {
        Self {
            log_dir: Some(data_root.join(WAKE_LOG_DIR)),
            data_root: Some(data_root.to_path_buf()),
            hc_path: None,
        }
    }

    fn hc_path(&self) -> std::ffi::OsString {
        self.hc_path.clone().unwrap_or_else(wake_path)
    }

    fn blocked_at_rest(&self, path: &std::ffi::OsStr, terminal: &str) -> bool {
        let Some(data_root) = self.data_root.as_deref() else {
            return false;
        };
        let Ok(output) = run_hc(path, &["get", terminal, "--json"], HC_GET_TIMEOUT) else {
            return false;
        };
        if output.code != Some(0) {
            return false;
        }
        let Some(snapshot) = parse_hc_get_blocked(&output.stdout, terminal) else {
            return false;
        };
        blocked_reconciled_as_waiting(
            terminal,
            &snapshot,
            &presence::load(data_root),
            SystemClock.now(),
            |pid| process_identity(pid).is_some(),
        )
    }

    fn log_file(&self, launch: &WakeLaunch) -> Option<std::fs::File> {
        let directory = self.log_dir.as_ref()?;
        ensure_dir(directory).ok()?;
        let name = format!(
            "{}-{}-{}.log",
            launch.project,
            launch.profile,
            SystemClock.now().millis()
        );
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join(name))
            .ok()
    }
}

impl WakeLauncher for ProcessWakeLauncher {
    fn launch(&self, launch: &WakeLaunch) -> Result<WakeSpawned> {
        use std::process::Stdio;
        if launch.driver != WakeDriver::Herdr && !launch.cwd.is_dir() {
            return Err(launch_error(
                "cwd_missing",
                "The wake folder does not exist.",
            ));
        }
        let mut command = launch_command(launch, &wake_path());
        match self.log_file(launch) {
            Some(log) => {
                let err = log.try_clone().map_or_else(|_| Stdio::null(), Stdio::from);
                command.stdout(Stdio::from(log)).stderr(err);
            }
            None => {
                command.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        command.stdin(Stdio::null());
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                launch_error("executable_not_found", "The wake program was not found.")
            } else {
                launch_error("spawn_failed", "The wake program could not be started.")
            }
        })?;
        let pid = child.id();
        let process_start = process_identity(pid);
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(WakeSpawned { pid, process_start })
    }

    fn warm_wake_herdr(&self, terminal_id: &str, signal: &str) -> WarmWakeOutcome {
        let Some(terminal) = sanitize_terminal_id(terminal_id) else {
            return WarmWakeOutcome::Unavailable("terminal_invalid".to_owned());
        };
        let path = self.hc_path();
        let retry = |args: &[&str], done: WarmWakeOutcome| match hc_send(&path, args) {
            HcSend::Delivered => WarmWakeOutcome::Delivered,
            HcSend::Busy => WarmWakeOutcome::Busy,
            HcSend::Blocked => WarmWakeOutcome::Blocked,
            HcSend::Done => done,
            HcSend::Unavailable(code) => WarmWakeOutcome::Unavailable(code),
        };
        let terminal_done = || WarmWakeOutcome::Unavailable("terminal_done".to_owned());
        match hc_send(&path, &["send", "--if", "idle", &terminal, signal]) {
            HcSend::Done => retry(&["send", &terminal, signal], terminal_done()),
            HcSend::Blocked if self.blocked_at_rest(&path, &terminal) => {
                retry(&["send", "--force", &terminal, signal], terminal_done())
            }
            HcSend::Blocked => WarmWakeOutcome::Blocked,
            HcSend::Delivered => WarmWakeOutcome::Delivered,
            HcSend::Busy => WarmWakeOutcome::Busy,
            HcSend::Unavailable(code) => WarmWakeOutcome::Unavailable(code),
        }
    }

    fn discover_herdr_terminals(&self, cwds: &[PathBuf]) -> Vec<HerdrTerminal> {
        if cwds.is_empty() {
            return Vec::new();
        }
        let path = self.hc_path();
        let deadline = std::time::Instant::now() + HC_DISCOVERY_BUDGET;
        let listed = match run_hc(&path, &["ls", "--json"], HC_LS_TIMEOUT) {
            Ok(output) if output.code == Some(0) => output.stdout,
            _ => return Vec::new(),
        };
        discover_from_ls(&listed, cwds, home_dir().as_deref(), |address| {
            if std::time::Instant::now() >= deadline {
                return None;
            }
            match run_hc(&path, &["get", address, "--json"], HC_GET_TIMEOUT) {
                Ok(output) if output.code == Some(0) => Some(output.stdout),
                _ => None,
            }
        })
    }
}

fn launch_command(launch: &WakeLaunch, path: &std::ffi::OsStr) -> std::process::Command {
    let mut command = std::process::Command::new(resolve_program(&launch.program, path));
    command.args(&launch.args).env("PATH", path);
    if launch.driver == WakeDriver::Herdr {
        command.env_remove(HC_TERMINAL_ENV);
    } else {
        command.current_dir(&launch.cwd);
    }
    command.envs(launch.env.iter().map(|(key, value)| (key, value)));
    command
}

const HC_TERMINAL_ENV: &str = "HC_TERMINAL_ID";

fn hc_command(args: &[&str], path: &std::ffi::OsStr) -> std::process::Command {
    let mut command = std::process::Command::new(resolve_program(Path::new("hc"), path));
    command
        .args(args)
        .env("PATH", path)
        .env_remove(HC_TERMINAL_ENV);
    command
}

pub fn herdr_agent_matches_harness(agent: &str, harness: Harness) -> bool {
    let name = agent.trim().trim_start_matches('-');
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let name = name
        .strip_suffix(".exe")
        .unwrap_or(name)
        .to_ascii_lowercase();
    let names: &[&str] = match harness {
        Harness::ClaudeCode => &["claude", "claude-code", "claude_code", "claudecode"],
        Harness::Codex => &["codex"],
        Harness::Pi => &["pi"],
        Harness::OpenCode => &["opencode", "open-code"],
        Harness::Cursor => &["cursor", "cursor-agent"],
        Harness::Dsh => &["dsh", "deepseek"],
        Harness::Agy => &["agy", "antigravity"],
        Harness::Gemini => &["gemini", "gemini-cli"],
        Harness::Generic | Harness::Herdr => &[],
    };
    names.contains(&name.as_str())
}

const SHELLS: &[&str] = &[
    "zsh", "bash", "sh", "fish", "nu", "dash", "ksh", "tcsh", "csh", "pwsh", "cmd",
];

fn is_shell_agent(agent: &str) -> bool {
    let name = agent.trim().trim_start_matches('-');
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    SHELLS.iter().any(|shell| name.eq_ignore_ascii_case(shell))
}

fn cwd_matches_project(cwd: &Path, repo: &Path, home: Option<&Path>) -> bool {
    let cwd = normalize_lexical_path(cwd);
    let repo = normalize_lexical_path(repo);
    if cwd.starts_with(&repo) {
        return true;
    }
    if repo.parent() != Some(cwd.as_path()) || cwd.parent().is_none() {
        return false;
    }
    home.map(normalize_lexical_path)
        .is_none_or(|home| !home.starts_with(&cwd))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

fn json_str(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn json_pid(value: &serde_json::Value, key: &str) -> Option<u32> {
    value
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
}

fn in_project_folders(cwd: Option<&str>, cwds: &[PathBuf], home: Option<&Path>) -> bool {
    cwd.is_some_and(|cwd| {
        cwds.iter()
            .any(|repo| cwd_matches_project(Path::new(cwd), repo, home))
    })
}

fn parse_hc_ls_split(
    text: &str,
    cwds: &[PathBuf],
    home: Option<&Path>,
) -> (Vec<HerdrTerminal>, Vec<HerdrTerminal>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return (Vec::new(), Vec::new());
    };
    let entries = value
        .get("terminals")
        .and_then(serde_json::Value::as_array)
        .or_else(|| value.as_array())
        .cloned()
        .unwrap_or_default();
    entries
        .iter()
        .filter_map(|entry| {
            if entry.get("state").and_then(serde_json::Value::as_str) != Some("live") {
                return None;
            }
            let address = sanitize_terminal_id(entry.get("address")?.as_str()?)?;
            let agent = json_str(entry, "agent").filter(|agent| !is_shell_agent(agent))?;
            Some(HerdrTerminal {
                address,
                agent: Some(agent),
                cwd: json_str(entry, "cwd"),
                status: status_of(entry),
                pid: json_pid(entry, "pid"),
                foreground_pid: entry
                    .get("foreground")
                    .and_then(|foreground| json_pid(foreground, "pid")),
                status_ms: entry.get("status_ms").and_then(serde_json::Value::as_i64),
            })
        })
        .partition(|terminal| in_project_folders(terminal.cwd.as_deref(), cwds, home))
}

#[cfg(test)]
fn parse_hc_ls_with(text: &str, cwds: &[PathBuf], home: Option<&Path>) -> Vec<HerdrTerminal> {
    parse_hc_ls_split(text, cwds, home).0
}

fn discover_from_ls(
    listed: &str,
    cwds: &[PathBuf],
    home: Option<&Path>,
    mut get: impl FnMut(&str) -> Option<String>,
) -> Vec<HerdrTerminal> {
    let (launched_here, others) = parse_hc_ls_split(listed, cwds, home);
    launched_here
        .into_iter()
        .chain(others)
        .take(MAX_HC_GET)
        .filter_map(|terminal| {
            let terminal = match get(&terminal.address) {
                Some(text) => parse_hc_get(&text, terminal),
                None => terminal,
            };
            in_project_folders(terminal.cwd.as_deref(), cwds, home).then_some(terminal)
        })
        .collect()
}

fn status_of(value: &serde_json::Value) -> Option<String> {
    let status = value.get("status")?;
    status
        .as_str()
        .or_else(|| status.get("state").and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_ascii_lowercase)
}

fn parse_hc_get(text: &str, fallback: HerdrTerminal) -> HerdrTerminal {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim()) else {
        return fallback;
    };
    let value = value.get("terminal").cloned().unwrap_or(value);
    if let Some(address) = value.get("address").and_then(serde_json::Value::as_str)
        && address.trim() != fallback.address
    {
        return fallback;
    }
    let foreground = value.get("foreground");
    HerdrTerminal {
        pid: json_pid(&value, "pid").or(fallback.pid),
        foreground_pid: foreground
            .and_then(|foreground| json_pid(foreground, "pid"))
            .or(fallback.foreground_pid),
        status: status_of(&value).or(fallback.status),
        status_ms: value
            .get("status_ms")
            .and_then(serde_json::Value::as_i64)
            .or(fallback.status_ms),
        cwd: foreground
            .and_then(|foreground| json_str(foreground, "cwd"))
            .or_else(|| json_str(&value, "cwd"))
            .or(fallback.cwd),
        agent: fallback.agent,
        address: fallback.address,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HerdrBlockedSnapshot {
    live: bool,
    status_state: String,
    status_ms: Option<i64>,
    pid: Option<u32>,
    foreground_pid: Option<u32>,
}

fn parse_hc_get_blocked(text: &str, expected_address: &str) -> Option<HerdrBlockedSnapshot> {
    let value = serde_json::from_str::<serde_json::Value>(text.trim()).ok()?;
    let value = value.get("terminal").cloned().unwrap_or(value);
    if !value.is_object() {
        return None;
    }
    if let Some(address) = value.get("address").and_then(serde_json::Value::as_str)
        && address.trim() != expected_address
    {
        return None;
    }
    Some(HerdrBlockedSnapshot {
        live: value.get("state").and_then(serde_json::Value::as_str) == Some("live"),
        status_state: status_of(&value).unwrap_or_default(),
        status_ms: value.get("status_ms").and_then(serde_json::Value::as_i64),
        pid: json_pid(&value, "pid"),
        foreground_pid: value
            .get("foreground")
            .and_then(|foreground| json_pid(foreground, "pid")),
    })
}

const TURN_END_BLOCKED_SKEW_MS: i64 = 2_000;

fn blocked_reconciled_as_waiting(
    terminal_id: &str,
    snapshot: &HerdrBlockedSnapshot,
    presence: &presence::PresenceFile,
    now: UtcTime,
    pid_alive: impl Fn(u32) -> bool,
) -> bool {
    if !snapshot.live || snapshot.status_state != "blocked" {
        return false;
    }
    let Some(status_ms) = snapshot.status_ms else {
        return false;
    };
    let hooks: Vec<&presence::Presence> = presence
        .agents
        .values()
        .filter(|agent| agent.owner_pid.is_none() && presence::presence_fresh(agent, now))
        .collect();
    let runs_here = |pid: Option<u32>| {
        pid.is_some_and(|pid| snapshot.foreground_pid == Some(pid) || snapshot.pid == Some(pid))
    };
    let mut matched: Vec<&presence::Presence> = hooks
        .iter()
        .copied()
        .filter(|agent| runs_here(agent.pid))
        .collect();
    if matched.is_empty() {
        matched = hooks
            .iter()
            .copied()
            .filter(|agent| {
                agent.context.as_deref() == Some(terminal_id) && agent.pid.is_none_or(&pid_alive)
            })
            .collect();
    }
    if matched.iter().any(|agent| {
        matches!(
            agent.state,
            PresenceState::Working | PresenceState::Permission
        )
    }) {
        return false;
    }
    matched
        .iter()
        .max_by_key(|agent| agent.updated_at)
        .is_some_and(|latest| {
            latest.state == PresenceState::Waiting
                && status_ms
                    <= latest
                        .updated_at
                        .millis()
                        .saturating_add(TURN_END_BLOCKED_SKEW_MS)
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HcSend {
    Delivered,
    Busy,
    Blocked,
    Done,
    Unavailable(String),
}

struct HcOutput {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

const MAX_HC_OUTPUT: u64 = 1024 * 1024;

fn run_hc(
    path: &std::ffi::OsStr,
    args: &[&str],
    timeout: std::time::Duration,
) -> std::result::Result<HcOutput, String> {
    use std::io::Read as _;
    use std::process::Stdio;
    let child = hc_command(args, path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("hc_not_found".to_owned());
        }
        Err(_) => return Err("hc_failed".to_owned()),
    };
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(MAX_HC_OUTPUT).read_to_string(&mut text);
            }
            let _ = sender.send(text);
        });
        receiver
    };
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>),
    );
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("hc_timeout".to_owned());
            }
        }
    };
    let grace = std::time::Duration::from_millis(250);
    Ok(HcOutput {
        code: status.code(),
        stdout: stdout.recv_timeout(grace).unwrap_or_default(),
        stderr: stderr.recv_timeout(grace).unwrap_or_default(),
    })
}

fn hc_send(path: &std::ffi::OsStr, args: &[&str]) -> HcSend {
    match run_hc(path, args, HC_SEND_TIMEOUT) {
        Ok(output) => classify_hc_send(output.code, &output.stdout, &output.stderr),
        Err(code) => HcSend::Unavailable(code),
    }
}

fn classify_hc_send(code: Option<i32>, stdout: &str, stderr: &str) -> HcSend {
    if code == Some(0) {
        return HcSend::Delivered;
    }
    let error = [stderr, stdout].into_iter().find_map(|text| {
        text.lines().find_map(|line| {
            let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
            let error = value.get("error")?;
            Some((
                error
                    .get("kind")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
                error
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            ))
        })
    });
    let Some((kind, message)) = error else {
        return HcSend::Unavailable("hc_failed".to_owned());
    };
    match kind.as_str() {
        "status_mismatch" => {
            let status = message
                .split(" is ")
                .nth(1)
                .and_then(|rest| rest.split(',').next())
                .map(str::trim)
                .unwrap_or_default();
            match status {
                "blocked" => HcSend::Blocked,
                "working" | "draft" | "drafting" => HcSend::Busy,
                "done" => HcSend::Done,
                "silent" => HcSend::Unavailable("terminal_silent".to_owned()),
                "error" => HcSend::Unavailable("terminal_error".to_owned()),
                _ => HcSend::Busy,
            }
        }
        "not_found" => HcSend::Unavailable("terminal_not_found".to_owned()),
        "finished" => HcSend::Unavailable("terminal_finished".to_owned()),
        _ if message.contains("draft") || kind.contains("busy") => HcSend::Busy,
        _ if kind.contains("blocked") => HcSend::Blocked,
        _ => HcSend::Unavailable("hc_failed".to_owned()),
    }
}

#[cfg(unix)]
fn fallback_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = home {
        dirs.push(home.join(".cargo/bin"));
    }
    dirs
}

fn augmented_path(current: Option<&std::ffi::OsStr>, home: Option<&Path>) -> std::ffi::OsString {
    let dirs: Vec<PathBuf> = current
        .map(|path| std::env::split_paths(path).collect())
        .unwrap_or_default();
    #[cfg(unix)]
    let dirs = {
        let mut dirs = dirs;
        for dir in fallback_dirs(home) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs
    };
    #[cfg(not(unix))]
    let _ = home;
    std::env::join_paths(&dirs).unwrap_or_else(|_| {
        current
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default()
    })
}

fn wake_path() -> std::ffi::OsString {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    augmented_path(std::env::var_os("PATH").as_deref(), home.as_deref())
}

fn resolve_program(program: &Path, path: &std::ffi::OsStr) -> PathBuf {
    if program.is_absolute() || program.components().count() != 1 {
        return program.to_path_buf();
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
        .unwrap_or_else(|| program.to_path_buf())
}

fn is_executable(candidate: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(candidate) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

fn launch_error(code: &str, message: &str) -> AgendarError {
    AgendarError::new(ErrorCode::Context, message).with_detail(code)
}

pub const fn default_command(harness: Harness) -> Option<&'static str> {
    match harness {
        Harness::ClaudeCode => Some("claude"),
        Harness::Codex => Some("codex"),
        Harness::Agy => Some("agy"),
        Harness::Gemini => Some("gemini"),
        Harness::OpenCode => Some("opencode"),
        Harness::Cursor => Some("cursor-agent"),
        Harness::Pi => Some("pi"),
        Harness::Generic | Harness::Herdr | Harness::Dsh => None,
    }
}

pub const fn headless_args(harness: Harness) -> Option<&'static [&'static str]> {
    match harness {
        Harness::ClaudeCode | Harness::Agy | Harness::Gemini | Harness::Cursor => Some(&["-p"]),
        Harness::Codex => Some(&["exec"]),
        Harness::OpenCode => Some(&["run"]),
        Harness::Pi | Harness::Generic | Harness::Herdr | Harness::Dsh => None,
    }
}

pub fn bootstrap_prompt(project: &ProjectSlug, thread: Option<&EventId>) -> String {
    let mut prompt = format!(
        "Cold-woken by Agendar for project {project}. Run agendar board and agendar inbox, read waiting Threads with mail read, ack them, and proceed per the Agendar skill."
    );
    if let Some(thread) = thread {
        prompt.push_str(&format!(" Thread {thread} is waiting."));
    }
    prompt
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WakeTarget {
    Manual,
    Thread {
        thread_id: EventId,
    },
    Answer {
        ask_id: EventId,
        answer_id: EventId,
    },
    Verdict {
        delivery_id: EventId,
        review_id: EventId,
    },
    Handoff {
        thread_id: EventId,
        handoff_id: EventId,
        from_project: ProjectSlug,
        from_thread: EventId,
    },
}

impl WakeTarget {
    pub fn trigger(&self) -> WakeTrigger {
        match self {
            Self::Thread { thread_id } | Self::Handoff { thread_id, .. } => WakeTrigger::Thread {
                thread_id: thread_id.clone(),
            },
            Self::Manual | Self::Answer { .. } | Self::Verdict { .. } => WakeTrigger::Manual,
        }
    }

    pub const fn is_thread(&self) -> bool {
        matches!(self, Self::Thread { .. } | Self::Handoff { .. })
    }

    fn from_trigger(trigger: &WakeTrigger) -> Self {
        match trigger {
            WakeTrigger::Manual => Self::Manual,
            WakeTrigger::Thread { thread_id } => Self::Thread {
                thread_id: thread_id.clone(),
            },
        }
    }

    fn code(&self) -> String {
        match self {
            Self::Manual => "manual".to_owned(),
            Self::Thread { thread_id } => format!("thread:{thread_id}"),
            Self::Answer { ask_id, .. } => format!("answer:{ask_id}"),
            Self::Verdict { delivery_id, .. } => format!("verdict:{delivery_id}"),
            Self::Handoff { handoff_id, .. } => format!("handoff:{handoff_id}"),
        }
    }

    fn sentence(&self) -> String {
        match self {
            Self::Manual => "The human asked for an agent.".to_owned(),
            Self::Thread { thread_id } => format!("Thread {thread_id} is waiting."),
            Self::Answer { ask_id, answer_id } => {
                format!("Ask {ask_id} has a human answer {answer_id} to apply and ack.")
            }
            Self::Verdict {
                delivery_id,
                review_id,
            } => format!("Delivery {delivery_id} was sent back by review {review_id}."),
            Self::Handoff {
                thread_id,
                handoff_id,
                from_project,
                from_thread,
            } => format!(
                "Peer handoff {handoff_id} from project {from_project} (thread {from_thread}) is waiting on thread {thread_id}."
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WaitingItem {
    pub key: String,
    #[serde(flatten)]
    pub target: WakeTarget,
    pub at: UtcTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_session: Option<SessionId>,
}

impl WaitingItem {
    fn legacy_key(&self) -> Option<String> {
        self.key
            .strip_prefix("thread:")
            .map(std::borrow::ToOwned::to_owned)
    }
}

pub fn waiting_items(state: &ProjectState, now: UtcTime) -> Vec<WaitingItem> {
    let ttl_ms = WAKE_REQUEST_TTL_S * 1_000;
    let mut items = Vec::new();
    for thread in state
        .mail
        .values()
        .filter(|thread| thread.status == MailThreadStatus::Open)
    {
        for handoff in thread.incoming_handoffs.iter().filter(|handoff| {
            handoff.status == HandoffStatus::Waiting
                && now.millis() - handoff.updated_at.millis() <= ttl_ms
        }) {
            items.push(WaitingItem {
                key: format!("handoff:{}:{}", thread.id, handoff.id),
                target: WakeTarget::Handoff {
                    thread_id: thread.id.clone(),
                    handoff_id: handoff.id.clone(),
                    from_project: handoff.from_project.clone(),
                    from_thread: handoff.from_thread.clone(),
                },
                at: handoff.updated_at,
                owner_session: Audience::of_handoff(state, thread, handoff)
                    .expected()
                    .cloned(),
            });
        }
    }
    for thread in state.mail.values().filter(|thread| thread.needs_agent_ack) {
        let Some(message) = thread.latest_human().and_then(|at| thread.messages.get(at)) else {
            continue;
        };
        let owner = Audience::of_thread(state, thread).expected().cloned();
        items.push(WaitingItem {
            key: format!(
                "thread:{}:{}",
                thread.id,
                thread.human_revision().unwrap_or(&message.id)
            ),
            target: WakeTarget::Thread {
                thread_id: thread.id.clone(),
            },
            at: waiting_since(message),
            owner_session: owner,
        });
    }
    for decision in state.decisions.values() {
        if decision.withdrawn_by.is_some() || decision.superseded_by.is_some() {
            continue;
        }
        let Some(receipt) = decision
            .effective_receipt
            .as_ref()
            .and_then(|id| state.receipts.get(id))
        else {
            continue;
        };
        if receipt.source != ReceiptSource::Human
            || now.millis() - receipt.created_at.millis() > ttl_ms
        {
            continue;
        }
        if !decision.pending_pivot && decision.applied_answer.as_ref() == Some(&receipt.id) {
            continue;
        }
        let Some(audience) = Audience::of_answer(state, decision) else {
            continue;
        };
        items.push(WaitingItem {
            key: format!("answer:{}:{}", decision.id, receipt.id),
            target: WakeTarget::Answer {
                ask_id: decision.id.clone(),
                answer_id: receipt.id.clone(),
            },
            at: receipt.created_at,
            owner_session: audience.expected().cloned(),
        });
    }
    for delivery in state.deliveries.values() {
        if delivery.review != ReviewStatus::SentBack || delivery.superseded_by.is_some() {
            continue;
        }
        let Some(sent_back) = &delivery.sent_back else {
            continue;
        };
        if now.millis() - sent_back.at.millis() > ttl_ms {
            continue;
        }
        items.push(WaitingItem {
            key: format!("verdict:{}:{}", delivery.id, sent_back.review),
            target: WakeTarget::Verdict {
                delivery_id: delivery.id.clone(),
                review_id: sent_back.review.clone(),
            },
            at: sent_back.at,
            owner_session: Audience::of_verdict(state, &delivery.node)
                .expected()
                .cloned(),
        });
    }
    items.sort_by(|left, right| (right.at, &right.key).cmp(&(left.at, &left.key)));
    items
}

pub fn warm_wake_signal(project: &ProjectSlug, target: &WakeTarget) -> String {
    format!(
        "Agendar warm wake for project {project}. {} Run agendar inbox and agendar mail list, read and ack what waits, and proceed per the Agendar skill.",
        target.sentence()
    )
}

pub fn dispatcher_bootstrap_prompt(project: &ProjectSlug, target: &WakeTarget) -> String {
    format!(
        "Agendar dispatcher for project {project}. {} Do not do the project work yourself. \
1. Run agendar wake inspect --project {project} to see the waiting items and this computer's sessions. \
2. Pick the responsible session: the item's owner_session, else the best live or resumable session. \
3. If it is alive and reachable (Herdr: hc send --if idle <terminal_id>; tmux; a Codex queue), notify it with a short fixed line naming the project and ids, without interrupting a working turn. \
4. If it is closed and has a resume_command, resume it in its repo_root so it keeps its context. \
5. Otherwise start a fresh agent session in the linked repository. \
6. Exit as soon as it is dispatched; never stay open waiting. Never forward the human's words; pass only the project and ids.",
        target.sentence()
    )
}

fn terminal_name(project: &ProjectSlug, wake: &EventId) -> String {
    let slug: String = project.as_str().chars().take(16).collect();
    let id = wake.as_str().to_ascii_lowercase();
    let short = &id[id.len() - 6..];
    format!("agendar-{}-{short}", slug.trim_end_matches('-'))
}

pub fn plan_launch(
    profile_id: &str,
    profile: &WakeProfileConfig,
    project: &ProjectSlug,
    cwd: &Path,
    trigger: &WakeTrigger,
    wake: &EventId,
) -> Result<WakeLaunch> {
    let prompt = bootstrap_prompt(project, trigger.thread());
    plan_with(profile_id, profile, project, cwd, wake, prompt, false)
}

pub fn plan_dispatcher_launch(
    profile_id: &str,
    profile: &WakeProfileConfig,
    project: &ProjectSlug,
    cwd: &Path,
    target: &WakeTarget,
    wake: &EventId,
) -> Result<WakeLaunch> {
    let prompt = dispatcher_bootstrap_prompt(project, target);
    plan_with(profile_id, profile, project, cwd, wake, prompt, true)
}

fn plan_with(
    profile_id: &str,
    profile: &WakeProfileConfig,
    project: &ProjectSlug,
    cwd: &Path,
    wake: &EventId,
    prompt: String,
    dispatcher: bool,
) -> Result<WakeLaunch> {
    let harness_program = || -> Result<PathBuf> {
        profile
            .executable
            .clone()
            .or_else(|| default_command(profile.harness).map(PathBuf::from))
            .ok_or_else(|| launch_error("harness_unsupported", "This harness has no command."))
    };
    let (program, args) = match profile.driver {
        WakeDriver::Herdr => {
            let mut args: Vec<String> = vec![
                "run".into(),
                "--bg".into(),
                "--no-parent".into(),
                "--name".into(),
                terminal_name(project, wake),
                "--cwd".into(),
                cwd.to_string_lossy().into_owned(),
                "env".into(),
                format!("AGENDAR_PROJECT={project}"),
            ];
            if dispatcher {
                args.push(format!("{WAKE_ROLE_ENV}={WAKE_ROLE_DISPATCHER}"));
            }
            args.push(harness_program()?.to_string_lossy().into_owned());
            if profile.harness == Harness::Gemini {
                args.push("-i".into());
            }
            args.extend(profile.extra_args.iter().cloned());
            args.push(prompt);
            (PathBuf::from("hc"), args)
        }
        WakeDriver::CliHeadless => {
            let mode = headless_args(profile.harness).ok_or_else(|| {
                launch_error("driver_unsupported", "This harness has no headless mode.")
            })?;
            let mut args: Vec<String> = mode.iter().map(|arg| (*arg).to_owned()).collect();
            args.extend(profile.extra_args.iter().cloned());
            args.push(prompt);
            (harness_program()?, args)
        }
        WakeDriver::Acpx => {
            let mut args: Vec<String> = vec!["--cwd".into(), cwd.to_string_lossy().into_owned()];
            args.extend(profile.extra_args.iter().cloned());
            args.push(prompt);
            (
                profile
                    .executable
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("acpx")),
                args,
            )
        }
    };
    let mut env = vec![("AGENDAR_PROJECT".to_owned(), project.as_str().to_owned())];
    if dispatcher {
        env.push((WAKE_ROLE_ENV.to_owned(), WAKE_ROLE_DISPATCHER.to_owned()));
    }
    Ok(WakeLaunch {
        project: project.clone(),
        profile: profile_id.to_owned(),
        driver: profile.driver,
        program,
        args,
        cwd: cwd.to_path_buf(),
        env,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WakeAction {
    pub project: ProjectSlug,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake: Option<EventId>,
    pub trigger: WakeTrigger,
    pub status: WakeStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WakeDeferred {
    pub project: ProjectSlug,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WakeTickReport {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub advertised: Vec<ProjectSlug>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<WakeAction>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deferred: Vec<WakeDeferred>,
}

fn linked_repos(data_root: &Path, project: &ProjectSlug) -> Vec<String> {
    Config::load_or_default(data_root)
        .map(|config| {
            config
                .repos
                .into_iter()
                .filter(|(_, slug)| slug == project)
                .map(|(root, _)| root)
                .collect()
        })
        .unwrap_or_default()
}

pub fn linked_projects(data_root: &Path) -> BTreeSet<ProjectSlug> {
    Config::load_or_default(data_root)
        .map(|config| config.repos.values().cloned().collect())
        .unwrap_or_default()
}

pub fn wake_cwd(
    data_root: &Path,
    profile: &WakeProfileConfig,
    project: &ProjectSlug,
) -> Option<PathBuf> {
    if let Some(cwd) = &profile.cwd {
        return Some(cwd.clone());
    }
    let config = Config::load_or_default(data_root).ok()?;
    let mut roots = config
        .repos
        .iter()
        .filter(|(_, slug)| *slug == project)
        .map(|(root, _)| PathBuf::from(root));
    if profile.driver == WakeDriver::Herdr {
        roots.next()
    } else {
        roots.find(|root| root.is_dir())
    }
}

pub fn agent_live(state: &ProjectState) -> bool {
    state
        .sessions
        .values()
        .any(|session| session.liveness == Liveness::Live)
        || state.observed_agents.iter().any(|agent| {
            matches!(
                agent.state,
                ObservedState::Working | ObservedState::Permission
            )
        })
}

fn gate(
    state: &ProjectState,
    runtime: &WakeRuntime,
    limits: &WakeLimits,
    launcher: &dyn WakeLauncher,
    project: &ProjectSlug,
    current: Option<&EventId>,
    now: UtcTime,
) -> Option<&'static str> {
    if agent_live(state) {
        return Some("agent_live");
    }
    resource_gate(state, runtime, limits, launcher, project, current, now)
}

fn millis(seconds: u64) -> i64 {
    i64::try_from(seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000)
}

fn resource_gate(
    state: &ProjectState,
    runtime: &WakeRuntime,
    limits: &WakeLimits,
    launcher: &dyn WakeLauncher,
    project: &ProjectSlug,
    current: Option<&EventId>,
    now: UtcTime,
) -> Option<&'static str> {
    let cooldown_ms = millis(limits.cooldown_s);
    let recent_elsewhere = state.wake.requests.values().any(|request| {
        Some(&request.id) != current
            && matches!(request.status, WakeStatus::Claimed | WakeStatus::Started)
            && now.millis() - request.updated_at.millis() < cooldown_ms
    });
    let times = runtime.wakes.get(project).map(Vec::as_slice).unwrap_or(&[]);
    let recent_here = times
        .iter()
        .any(|at| now.millis() - at.millis() < cooldown_ms);
    if recent_elsewhere || recent_here {
        return Some("cooldown");
    }
    if runtime.live_children(project, launcher)
        >= usize::try_from(limits.max_concurrent_per_project).unwrap_or(usize::MAX)
    {
        return Some("busy");
    }
    let last_hour = times
        .iter()
        .filter(|at| now.millis() - at.millis() < HOUR_MS)
        .count();
    if last_hour >= usize::try_from(limits.max_wakes_per_hour).unwrap_or(usize::MAX) {
        return Some("rate_limited");
    }
    None
}

fn warm_gate(
    runtime: &WakeRuntime,
    limits: &WakeLimits,
    project: &ProjectSlug,
    now: UtcTime,
) -> Option<&'static str> {
    let cooldown_ms = millis(limits.cooldown_s);
    let times: Vec<&UtcTime> = runtime
        .wakes
        .get(project)
        .into_iter()
        .chain(runtime.warm_wakes.get(project))
        .flatten()
        .collect();
    if times
        .iter()
        .any(|at| now.millis() - at.millis() < cooldown_ms)
    {
        return Some("cooldown");
    }
    let last_hour = times
        .iter()
        .filter(|at| now.millis() - at.millis() < HOUR_MS)
        .count();
    if last_hour >= usize::try_from(limits.max_wakes_per_hour).unwrap_or(usize::MAX) {
        return Some("rate_limited");
    }
    None
}

fn failure_code(error: &AgendarError) -> String {
    error
        .detail()
        .filter(|detail| crate::model::wake::is_wake_reason(detail))
        .unwrap_or("spawn_failed")
        .to_owned()
}

pub fn wake_tick_now(service: &Service) -> Result<WakeTickReport> {
    let launcher = ProcessWakeLauncher::new(service.local().data_root());
    wake_tick(service, &launcher, SystemClock.now())
}

pub fn wake_tick(
    service: &Service,
    launcher: &dyn WakeLauncher,
    now: UtcTime,
) -> Result<WakeTickReport> {
    let data_root = service.local().data_root().to_path_buf();
    let config = WakeConfig::load_or_default(&data_root)?;
    let mut report = WakeTickReport {
        enabled: config.enabled,
        ..WakeTickReport::default()
    };
    let _lock = acquire_lock(&data_root.join(WAKE_LOCK_FILE))?;
    let mut runtime = WakeRuntime::load(&data_root)?;
    if !config.enabled && runtime.advertised.is_empty() {
        return Ok(report);
    }
    let linked = linked_projects(&data_root);
    let mut snapshot = tick_state(service, now)?;
    let mut persisted = runtime.clone();

    let armed = config.armed_projects(&linked);
    let mut projects: BTreeSet<ProjectSlug> = armed.clone();
    projects.extend(runtime.advertised.keys().cloned());
    for project in projects {
        let Some(project_state) = snapshot.projects.get(&project) else {
            continue;
        };
        let body = config.advertisement(&project, &linked);
        let digest = serde_json::to_string(&body).unwrap_or_default();
        let shown = project_state.wake.host(service.host());
        let in_sync = if body.enabled {
            runtime.advertised.get(&project) == Some(&digest)
                && shown.is_some_and(|entry| {
                    entry.profiles == body.profiles
                        && entry.primary == body.primary_projects.contains(&project)
                })
        } else {
            !runtime.advertised.contains_key(&project) && shown.is_none()
        };
        if in_sync {
            continue;
        }
        service.append_wake_ready(&project, body.clone())?;
        if body.enabled {
            runtime.advertised.insert(project.clone(), digest);
        } else {
            runtime.advertised.remove(&project);
        }
        runtime.save(&data_root)?;
        persisted = runtime.clone();
        report.advertised.push(project);
    }
    if !config.enabled {
        return Ok(report);
    }
    runtime.prune(now, launcher);
    if runtime != persisted {
        runtime.save(&data_root)?;
    }
    if !report.advertised.is_empty() {
        snapshot = std::sync::Arc::new(service.refresh(now, false)?.state);
    }

    let mut active = armed.clone();
    if config.warm_wake_herdr {
        active.extend(linked.iter().cloned());
    }
    active.extend(config.auto_wake_projects.iter().cloned());
    let sessions = if config.warm_wake_herdr || config.dispatcher_profile.is_some() {
        RuntimeState::load(service.local(), service.vault()).unwrap_or_default()
    } else {
        RuntimeState::default()
    };

    let me = service.host().clone();
    let mut ctx = Tick {
        service,
        launcher,
        config: &config,
        data_root: &data_root,
        runtime: &mut runtime,
        report: &mut report,
        me: &me,
        linked: &linked,
        sessions: &sessions,
        now,
        decisions: Vec::new(),
        warm_miss: None,
    };
    let mut log = DecisionLog::new(&data_root, now);
    let mut outcome = Ok(());
    for (project, state) in &snapshot.projects {
        if !active.contains(project) {
            continue;
        }
        let waiting = waiting_items(state, now);
        let armed_here = armed.contains(project);
        let counts = ctx.waiting_counts(state, &waiting, armed_here);
        let step = ctx.project(project, state, &waiting, armed_here);
        let mut decisions = std::mem::take(&mut ctx.decisions);
        ctx.warm_miss = None;
        if let Err(error) = &step {
            decisions.push(
                Decision::action(WakeDecisionKind::Error, "tick_failed").detail(Some(
                    error.detail().unwrap_or(error.code().as_str()).to_owned(),
                )),
            );
        }
        log.observe(project, counts, decisions);
        if step.is_err() {
            outcome = step;
            break;
        }
    }
    log.flush();
    outcome.map(|()| report)
}

struct TickState {
    vault_root: PathBuf,
    data_root: PathBuf,
    fingerprint: u64,
    at: UtcTime,
    state: std::sync::Arc<crate::model::State>,
}

static TICK_STATE: std::sync::Mutex<Option<TickState>> = std::sync::Mutex::new(None);

const TICK_STATE_MAX_AGE_MS: i64 = 30_000;

fn tick_state(service: &Service, now: UtcTime) -> Result<std::sync::Arc<crate::model::State>> {
    let vault_root = service.vault().root().to_path_buf();
    let data_root = service.local().data_root().to_path_buf();
    let fingerprint = event_files_fingerprint(service.vault());
    let mut cache = TICK_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let (Some(cached), Some(fingerprint)) = (cache.as_ref(), fingerprint) {
        let age = now.millis() - cached.at.millis();
        if cached.vault_root == vault_root
            && cached.data_root == data_root
            && cached.fingerprint == fingerprint
            && (0..TICK_STATE_MAX_AGE_MS).contains(&age)
        {
            return Ok(std::sync::Arc::clone(&cached.state));
        }
    }
    let state = std::sync::Arc::new(service.refresh(now, false)?.state);
    *cache = fingerprint.map(|fingerprint| TickState {
        vault_root,
        data_root,
        fingerprint,
        at: now,
        state: std::sync::Arc::clone(&state),
    });
    Ok(state)
}

pub(crate) fn event_files_fingerprint(vault: &crate::vault::paths::Vault) -> Option<u64> {
    use std::hash::{Hash, Hasher};

    fn file_facts(path: &Path, hasher: &mut std::collections::hash_map::DefaultHasher) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            0_u8.hash(hasher);
            return;
        };
        meta.len().hash(hasher);
        meta.modified().ok().hash(hasher);
        crate::index::source_reads::content_not_local(
            crate::index::source_reads::placeholder_bits(&meta),
        )
        .hash(hasher);
    }

    fn sorted_entries(dir: &Path) -> Option<Vec<(std::ffi::OsString, PathBuf, std::fs::FileType)>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            out.push((entry.file_name(), entry.path(), kind));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Some(out)
    }

    fn walk_root(root: &Path, hasher: &mut std::collections::hash_map::DefaultHasher) -> bool {
        let projects = root.join("projects");
        let Some(slugs) = sorted_entries(&projects) else {
            return !projects.exists();
        };
        for (slug, slug_dir, kind) in slugs {
            if !kind.is_dir() {
                continue;
            }
            slug.hash(hasher);
            let Some(hosts) = sorted_entries(&slug_dir) else {
                return false;
            };
            for (host, host_dir, kind) in hosts {
                if !kind.is_dir() {
                    continue;
                }
                host.hash(hasher);
                let Some(files) = sorted_entries(&host_dir) else {
                    return false;
                };
                for (name, path, kind) in files {
                    if kind.is_file() {
                        name.hash(hasher);
                        file_facts(&path, hasher);
                    }
                }
            }
        }
        true
    }

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    file_facts(&vault.root().join("vault.json"), &mut hasher);
    if !walk_root(vault.root(), &mut hasher) {
        return None;
    }
    if let Some(overlay) = vault.overlay_root() {
        "overlay".hash(&mut hasher);
        if overlay.is_dir() && !walk_root(overlay, &mut hasher) {
            return None;
        }
    }
    Some(hasher.finish())
}

struct Tick<'a> {
    service: &'a Service,
    launcher: &'a dyn WakeLauncher,
    config: &'a WakeConfig,
    data_root: &'a Path,
    runtime: &'a mut WakeRuntime,
    report: &'a mut WakeTickReport,
    me: &'a HostId,
    linked: &'a BTreeSet<ProjectSlug>,
    sessions: &'a RuntimeState,
    now: UtcTime,
    decisions: Vec<Decision>,
    warm_miss: Option<(String, String)>,
}

enum WarmStep {
    Done,
    FallThrough,
}

fn audience(state: &ProjectState, target: &WakeTarget) -> Option<Audience> {
    match target {
        WakeTarget::Manual => None,
        WakeTarget::Thread { thread_id } => {
            Some(Audience::of_thread(state, state.mail.get(thread_id)?))
        }
        WakeTarget::Answer { ask_id, .. } => {
            Audience::of_answer(state, state.decisions.get(ask_id)?)
        }
        WakeTarget::Verdict { delivery_id, .. } => {
            let delivery = state.deliveries.get(delivery_id)?;
            Some(Audience::of_verdict(state, &delivery.node))
        }
        WakeTarget::Handoff {
            thread_id,
            handoff_id,
            ..
        } => {
            let thread = state.mail.get(thread_id)?;
            let handoff = thread
                .incoming_handoffs
                .iter()
                .find(|handoff| &handoff.id == handoff_id)?;
            Some(Audience::of_handoff(state, thread, handoff))
        }
    }
}

fn route(
    state: &ProjectState,
    target: &WakeTarget,
    session: Option<&SessionId>,
    since: UtcTime,
    now: UtcTime,
) -> Route {
    audience(state, target).map_or(Route::Offered, |audience| {
        audience.route(state, session, since, now)
    })
}

impl<'a> Tick<'a> {
    fn project(
        &mut self,
        project: &ProjectSlug,
        state: &ProjectState,
        waiting: &[WaitingItem],
        armed: bool,
    ) -> Result<()> {
        if armed {
            self.requests(project, state)?;
        }
        self.automatic(project, state, waiting)
    }

    fn waiting_counts(
        &self,
        state: &ProjectState,
        waiting: &[WaitingItem],
        armed: bool,
    ) -> WaitingCounts {
        let mut counts = WaitingCounts::default();
        for item in waiting.iter().filter(|item| !self.runtime.is_handled(item)) {
            match item.target {
                WakeTarget::Thread { .. } | WakeTarget::Handoff { .. } => counts.threads += 1,
                WakeTarget::Answer { .. } | WakeTarget::Verdict { .. } => counts.asks += 1,
                WakeTarget::Manual => {}
            }
        }
        if armed {
            counts.requests = state
                .wake
                .requests
                .values()
                .filter(|request| {
                    !request.automatic
                        && request.status == WakeStatus::Requested
                        && !self.runtime.handled_requests.contains_key(&request.id)
                        && state.wake.handler_for(request) == Some(self.me)
                })
                .count();
        }
        counts
    }

    fn decide(&mut self, decision: Decision) {
        self.decisions.push(decision);
    }

    fn note(&mut self, reason: &str, detail: Option<&str>) {
        self.decide(Decision::hold(reason).detail(detail.map(str::to_owned)));
    }

    fn dispatcher_for(&self, project: &ProjectSlug) -> Option<(&'a String, &'a WakeProfileConfig)> {
        let config: &'a WakeConfig = self.config;
        let wanted = config.dispatcher_profile.as_deref()?;
        config
            .profiles_for(project, self.linked)
            .into_iter()
            .find(|(id, _)| id.as_str() == wanted)
    }

    fn live_herdr_candidates(
        &self,
        project: &ProjectSlug,
        state: &ProjectState,
        preferred: &[&SessionId],
        harness: Option<Harness>,
        may: &dyn Fn(Option<&SessionId>) -> bool,
    ) -> Vec<(Option<SessionId>, String)> {
        let wanted =
            |session: &LocalSession| harness.is_none_or(|wanted| session.harness == wanted);
        let alive = |session: &LocalSession| {
            !session.lost
                && !session.sealed
                && self.launcher.is_alive(session.pid, session.process_start)
        };
        let live: Vec<(&SessionId, &LocalSession)> = self
            .sessions
            .sessions
            .iter()
            .filter(|(_, session)| &session.project == project && alive(session))
            .collect();
        let mut terminals: BTreeMap<&SessionId, String> = live
            .iter()
            .filter_map(|(id, session)| Some((*id, session.terminal_id.clone()?)))
            .collect();
        let candidates = live.iter().filter(|(_, session)| wanted(session));
        let mut candidates = candidates.peekable();
        let unreached =
            candidates.peek().is_none() || candidates.any(|(id, _)| !terminals.contains_key(id));
        let discovered = if unreached {
            let mut cwds: Vec<PathBuf> = live
                .iter()
                .map(|(_, session)| PathBuf::from(&session.repo_root))
                .collect();
            cwds.extend(
                linked_repos(self.data_root, project)
                    .into_iter()
                    .map(PathBuf::from),
            );
            cwds.sort();
            cwds.dedup();
            if cwds.is_empty() {
                Vec::new()
            } else {
                self.launcher.discover_herdr_terminals(&cwds)
            }
        } else {
            Vec::new()
        };
        for (id, session) in &live {
            if terminals.contains_key(id) {
                continue;
            }
            if let Some(found) = discovered.iter().find(|found| found.runs(session.pid)) {
                let _ = record_session_terminal(self.service, id, &found.address);
                terminals.insert(id, found.address.clone());
            }
        }
        let activity = |id: &SessionId, session: &LocalSession| {
            state
                .sessions
                .get(id)
                .map_or(session.registered_at, |reported| reported.last_event_ts)
        };
        let mut reachable: Vec<&(&SessionId, &LocalSession)> = live
            .iter()
            .filter(|(id, session)| terminals.contains_key(id) && wanted(session) && may(Some(id)))
            .collect();
        reachable.sort_by(|left, right| {
            (activity(right.0, right.1), right.1.registered_at, right.0).cmp(&(
                activity(left.0, left.1),
                left.1.registered_at,
                left.0,
            ))
        });
        let mut candidates: Vec<(Option<SessionId>, String)> = Vec::new();
        let mut push = |session: Option<SessionId>, terminal: &String| {
            if !candidates.iter().any(|(_, known)| known == terminal) {
                candidates.push((session, terminal.clone()));
            }
        };
        let first = preferred
            .iter()
            .filter_map(|wanted| reachable.iter().find(|(id, _)| id == wanted));
        let rest = reachable.iter().filter(|(id, _)| !preferred.contains(id));
        for (id, _) in first.chain(rest) {
            if let Some(terminal) = terminals.get(id) {
                push(Some((*id).clone()), terminal);
            }
        }
        let elsewhere: Vec<&LocalSession> = self
            .sessions
            .sessions
            .values()
            .filter(|session| alive(session) && (&session.project != project || !wanted(session)))
            .collect();
        let mut unregistered: Vec<&HerdrTerminal> = discovered
            .iter()
            .filter(|_| may(None))
            .filter(|found| {
                matches!(
                    found.status.as_deref(),
                    Some("idle" | "done" | "working" | "blocked")
                )
            })
            .filter(|found| {
                harness.is_none_or(|harness| {
                    found
                        .agent
                        .as_deref()
                        .is_some_and(|agent| herdr_agent_matches_harness(agent, harness))
                })
            })
            .filter(|found| {
                !elsewhere.iter().any(|session| {
                    found.runs(session.pid)
                        || session.terminal_id.as_deref() == Some(found.address.as_str())
                })
            })
            .collect();
        unregistered.sort_by(|left, right| {
            (right.status_ms.unwrap_or(0), &right.address)
                .cmp(&(left.status_ms.unwrap_or(0), &left.address))
        });
        for found in unregistered {
            push(None, &found.address);
        }
        candidates
    }

    fn active_work(
        &self,
        project: &ProjectSlug,
        state: &ProjectState,
        owner: Option<&SessionId>,
    ) -> bool {
        let busy = |presence: PresenceState| {
            matches!(presence, PresenceState::Working | PresenceState::Permission)
        };
        let observed_busy = |observed: ObservedState| {
            matches!(observed, ObservedState::Working | ObservedState::Permission)
        };
        let now = self.now;
        let file = presence::load(self.data_root);
        let fresh = |agent: &presence::Presence| {
            busy(agent.state)
                && presence::presence_fresh(agent, now)
                && agent.pid.is_none_or(|pid| process_identity(pid).is_some())
        };
        match owner {
            Some(owner) => {
                file.agents
                    .values()
                    .any(|agent| agent.session.as_ref() == Some(owner) && fresh(agent))
                    || state.observed_agents.iter().any(|agent| {
                        agent.session.as_ref() == Some(owner) && observed_busy(agent.state)
                    })
            }
            None => {
                let config = Config::load_or_default(self.data_root).unwrap_or_default();
                let ours: BTreeSet<&SessionId> = self
                    .sessions
                    .sessions
                    .iter()
                    .filter(|(_, session)| &session.project == project)
                    .map(|(id, _)| id)
                    .collect();
                file.agents.values().any(|agent| {
                    fresh(agent)
                        && (agent.session.as_ref().is_some_and(|id| ours.contains(id))
                            || config.project_for_path_lexical(&agent.cwd).as_ref()
                                == Some(project))
                }) || state
                    .observed_agents
                    .iter()
                    .any(|agent| &agent.host == self.me && observed_busy(agent.state))
            }
        }
    }

    fn requests(&mut self, project: &ProjectSlug, state: &ProjectState) -> Result<()> {
        let mut pending: Vec<_> = state
            .wake
            .requests
            .values()
            .filter(|request| !request.automatic)
            .filter(|request| !self.runtime.handled_requests.contains_key(&request.id))
            .collect();
        pending.sort_by(|left, right| {
            (left.requested_at, &left.id).cmp(&(right.requested_at, &right.id))
        });
        for request in pending {
            if request.status == WakeStatus::Claimed && request.host.as_ref() == Some(self.me) {
                self.finish(project, &request.id, &request.trigger, None, "interrupted")?;
                continue;
            }
            if request.status != WakeStatus::Requested
                || state.wake.handler_for(request) != Some(self.me)
            {
                continue;
            }
            let trigger = request.trigger.clone();
            if self.now.millis() - request.requested_at.millis() > WAKE_REQUEST_TTL_S * 1_000 {
                self.skip(project, &request.id, &trigger, "expired")?;
                continue;
            }
            let target = WakeTarget::from_trigger(&trigger);
            if request.profile.is_none() {
                if self.config.warm_wake_herdr
                    && matches!(
                        self.warm_request(project, state, &request.id, &target, None)?,
                        WarmStep::Done
                    )
                {
                    continue;
                }
                if let Some((profile_id, profile)) = self.dispatcher_for(project) {
                    self.dispatch_request(
                        project,
                        state,
                        &request.id,
                        &target,
                        profile_id,
                        profile,
                    )?;
                    continue;
                }
            }
            let profiles = self.config.profiles_for(project, self.linked);
            let chosen = match &request.profile {
                Some(wanted) => profiles.into_iter().find(|(id, _)| *id == wanted),
                None => profiles.into_iter().next(),
            };
            let Some((profile_id, profile)) = chosen else {
                self.skip(project, &request.id, &trigger, "profile_unavailable")?;
                continue;
            };
            if self.config.is_dispatcher(profile_id) {
                self.dispatch_request(project, state, &request.id, &target, profile_id, profile)?;
                continue;
            }
            if request.profile.is_some()
                && self.config.warm_wake_herdr
                && matches!(
                    self.warm_request(project, state, &request.id, &target, Some(profile.harness))?,
                    WarmStep::Done
                )
            {
                continue;
            }
            if let Some(reason) = gate(
                state,
                self.runtime,
                &self.config.limits,
                self.launcher,
                project,
                Some(&request.id),
                self.now,
            ) {
                self.skip(project, &request.id, &trigger, reason)?;
                continue;
            }
            self.start(
                project,
                Some(request.id.clone()),
                &target,
                profile_id,
                profile,
                Vec::new(),
                false,
            )?;
        }
        Ok(())
    }

    fn warm_request(
        &mut self,
        project: &ProjectSlug,
        state: &ProjectState,
        request: &EventId,
        target: &WakeTarget,
        harness: Option<Harness>,
    ) -> Result<WarmStep> {
        let owner = audience(state, target).and_then(|audience| audience.expected().cloned());
        let preferred: Vec<&SessionId> = owner.iter().collect();
        let signal = warm_wake_signal(project, target);
        let since = match target {
            WakeTarget::Thread { thread_id } => state
                .mail
                .get(thread_id)
                .and_then(|thread| thread.messages.get(thread.latest_human()?))
                .map_or(self.now, waiting_since),
            _ => self.now,
        };
        let to = |session: Option<&SessionId>| route(state, target, session, since, self.now);
        let mut candidates =
            self.live_herdr_candidates(project, state, &preferred, harness, &|session| {
                harness.is_some() || to(session) != Route::Taken
            });
        candidates.sort_by_key(|(session, _)| !to(session.as_ref()).tells());
        for (session, terminal) in candidates {
            match self.launcher.warm_wake_herdr(&terminal, &signal) {
                WarmWakeOutcome::Delivered => {
                    self.warm_request_delivered(project, request, target, session, terminal)?;
                    return Ok(WarmStep::Done);
                }
                WarmWakeOutcome::Busy => {
                    self.defer_at(project, "working", Some(terminal));
                    return Ok(WarmStep::Done);
                }
                WarmWakeOutcome::Blocked => {
                    self.defer_at(project, "blocked", Some(terminal));
                    return Ok(WarmStep::Done);
                }
                WarmWakeOutcome::Unavailable(code) => {
                    self.warm_miss = Some((terminal, code));
                }
            }
        }
        Ok(WarmStep::FallThrough)
    }

    fn warm_request_delivered(
        &mut self,
        project: &ProjectSlug,
        request: &EventId,
        target: &WakeTarget,
        session: Option<SessionId>,
        terminal: String,
    ) -> Result<()> {
        let trigger = target.trigger();
        self.runtime
            .handled_requests
            .insert(request.clone(), self.now);
        self.runtime
            .warm_wakes
            .entry(project.clone())
            .or_default()
            .push(self.now);
        self.runtime.save(self.data_root)?;
        for outcome in [
            WakeOutcome::Claimed,
            WakeOutcome::Started {
                session,
                profile: WARM_WAKE_PROFILE.to_owned(),
            },
        ] {
            self.service.append_wake_lifecycle(
                project,
                WakeLifecycle {
                    request_id: Some(request.clone()),
                    trigger: trigger.clone(),
                    outcome,
                },
            )?;
        }
        self.report.actions.push(WakeAction {
            project: project.clone(),
            wake: Some(request.clone()),
            trigger,
            status: WakeStatus::Started,
            reason: None,
            profile: Some(WARM_WAKE_PROFILE.to_owned()),
            pid: None,
        });
        self.decide(
            Decision::action(WakeDecisionKind::WarmFired, "warm_herdr_sent")
                .terminal(Some(terminal))
                .profile(Some(WARM_WAKE_PROFILE.to_owned()))
                .detail(Some(format!("{} request:{request}", target.code()))),
        );
        Ok(())
    }

    fn dispatch_request(
        &mut self,
        project: &ProjectSlug,
        state: &ProjectState,
        request: &EventId,
        target: &WakeTarget,
        profile_id: &str,
        profile: &WakeProfileConfig,
    ) -> Result<()> {
        let trigger = target.trigger();
        let owner = audience(state, target).and_then(|audience| audience.expected().cloned());
        if self.active_work(project, state, owner.as_ref()) {
            return self.skip(project, request, &trigger, "working");
        }
        if let Some(reason) = resource_gate(
            state,
            self.runtime,
            &self.config.limits,
            self.launcher,
            project,
            Some(request),
            self.now,
        ) {
            return self.skip(project, request, &trigger, reason);
        }
        self.start(
            project,
            Some(request.clone()),
            target,
            profile_id,
            profile,
            Vec::new(),
            true,
        )
    }

    fn automatic(
        &mut self,
        project: &ProjectSlug,
        state: &ProjectState,
        waiting: &[WaitingItem],
    ) -> Result<()> {
        let config = self.config;
        let opted_in = config.auto_wake_projects.contains(project)
            && config.primary_for_projects.contains(project);
        let eligible = opted_in && state.wake.auto_host() == Some(self.me);
        let warm = config.warm_wake_herdr;
        let dispatcher = if eligible {
            self.dispatcher_for(project)
        } else {
            None
        };
        let cold = if eligible {
            config
                .profiles_for(project, self.linked)
                .into_iter()
                .find(|(id, profile)| profile.auto_wake_threads && !config.is_dispatcher(id))
        } else {
            None
        };
        let cold_reason = if !opted_in {
            "cold_not_enabled"
        } else if !eligible {
            "not_auto_host"
        } else {
            "no_auto_profile"
        };
        if !warm && dispatcher.is_none() && cold.is_none() {
            if waiting.iter().any(|item| !self.runtime.is_handled(item)) {
                self.note(cold_reason, None);
            }
            return Ok(());
        }
        let threads_only = !warm && dispatcher.is_none();
        let items: Vec<WaitingItem> = waiting
            .iter()
            .filter(|item| !threads_only || item.target.is_thread())
            .filter(|item| !self.runtime.is_handled(item))
            .cloned()
            .collect();
        let Some(newest) = items.first().cloned() else {
            if waiting.iter().any(|item| !self.runtime.is_handled(item)) {
                self.note("cold_threads_only", None);
            }
            return Ok(());
        };
        if self.now.millis() - newest.at.millis() < millis(config.limits.debounce_s) {
            self.defer(project, "debounce");
            return Ok(());
        }
        if warm && matches!(self.warm_automatic(project, state, &items)?, WarmStep::Done) {
            return Ok(());
        }
        if let Some((profile_id, profile)) = dispatcher {
            let owner = items.iter().find_map(|item| item.owner_session.clone());
            if self.active_work(project, state, owner.as_ref()) {
                self.defer(project, "working");
                return Ok(());
            }
            if let Some(reason) = resource_gate(
                state,
                self.runtime,
                &config.limits,
                self.launcher,
                project,
                None,
                self.now,
            ) {
                self.defer(project, reason);
                return Ok(());
            }
            return self.start(
                project,
                None,
                &newest.target,
                profile_id,
                profile,
                items,
                true,
            );
        }
        let Some((profile_id, profile)) = cold else {
            self.no_live_terminal(cold_reason);
            return Ok(());
        };
        let threads: Vec<WaitingItem> = items
            .into_iter()
            .filter(|item| item.target.is_thread())
            .collect();
        let Some(newest) = threads.first().cloned() else {
            self.no_live_terminal("cold_threads_only");
            return Ok(());
        };
        if let Some(reason) = gate(
            state,
            self.runtime,
            &config.limits,
            self.launcher,
            project,
            None,
            self.now,
        ) {
            self.defer(project, reason);
            return Ok(());
        }
        self.start(
            project,
            None,
            &newest.target,
            profile_id,
            profile,
            threads,
            false,
        )
    }

    fn warm_automatic(
        &mut self,
        project: &ProjectSlug,
        state: &ProjectState,
        items: &[WaitingItem],
    ) -> Result<WarmStep> {
        let owners: Vec<&SessionId> = items
            .iter()
            .filter_map(|item| item.owner_session.as_ref())
            .collect();
        let now = self.now;
        let idle = !state
            .sessions
            .values()
            .any(|session| session.liveness == Liveness::Live);
        let to = |item: &WaitingItem, session: Option<&SessionId>| {
            route(state, &item.target, session, item.at, now)
        };
        let told = |item: &WaitingItem, session: Option<&SessionId>| match to(item, session) {
            Route::Open => idle && item.target.is_thread(),
            Route::Inherited => item.target.is_thread(),
            route => route.tells(),
        };
        let mut candidates =
            self.live_herdr_candidates(project, state, &owners, None, &|session| {
                items.iter().any(|item| told(item, session))
            });
        candidates.sort_by_key(|(session, _)| {
            !items.iter().any(|item| to(item, session.as_ref()).tells())
        });
        let Some((_, first)) = candidates.first() else {
            return Ok(WarmStep::FallThrough);
        };
        if let Some(reason) = warm_gate(self.runtime, &self.config.limits, project, self.now) {
            self.defer_at(project, reason, Some(first.clone()));
            return Ok(WarmStep::Done);
        }
        for (session, terminal) in candidates {
            let items: Vec<WaitingItem> = items
                .iter()
                .filter(|item| told(item, session.as_ref()))
                .cloned()
                .collect();
            let target = items
                .iter()
                .find(|item| session.is_some() && item.owner_session == session)
                .or_else(|| items.first())
                .map_or(WakeTarget::Manual, |item| item.target.clone());
            let signal = warm_wake_signal(project, &target);
            match self.launcher.warm_wake_herdr(&terminal, &signal) {
                WarmWakeOutcome::Delivered => {
                    self.warm_automatic_delivered(project, &items, &target, terminal)?;
                    return Ok(WarmStep::Done);
                }
                WarmWakeOutcome::Busy => {
                    self.defer_at(project, "working", Some(terminal));
                    return Ok(WarmStep::Done);
                }
                WarmWakeOutcome::Blocked => {
                    self.defer_at(project, "blocked", Some(terminal));
                    return Ok(WarmStep::Done);
                }
                WarmWakeOutcome::Unavailable(code) => {
                    self.warm_miss = Some((terminal, code));
                }
            }
        }
        Ok(WarmStep::FallThrough)
    }

    fn warm_automatic_delivered(
        &mut self,
        project: &ProjectSlug,
        items: &[WaitingItem],
        target: &WakeTarget,
        terminal: String,
    ) -> Result<()> {
        self.runtime.mark_handled(items, self.now);
        self.runtime
            .warm_wakes
            .entry(project.clone())
            .or_default()
            .push(self.now);
        self.runtime.save(self.data_root)?;
        self.report.actions.push(WakeAction {
            project: project.clone(),
            wake: None,
            trigger: target.trigger(),
            status: WakeStatus::Started,
            reason: None,
            profile: Some(WARM_WAKE_PROFILE.to_owned()),
            pid: None,
        });
        self.decide(
            Decision::action(WakeDecisionKind::WarmFired, "warm_herdr_sent")
                .terminal(Some(terminal))
                .profile(Some(WARM_WAKE_PROFILE.to_owned()))
                .detail(Some(target.code())),
        );
        Ok(())
    }

    fn no_live_terminal(&mut self, cold: &str) {
        let (terminal, detail) = match self.warm_miss.take() {
            Some((terminal, code)) => (Some(terminal), format!("{cold} hc:{code}")),
            None => (None, cold.to_owned()),
        };
        self.decide(
            Decision::hold("no_live_terminal")
                .terminal(terminal)
                .detail(Some(detail)),
        );
    }

    fn defer(&mut self, project: &ProjectSlug, reason: &str) {
        self.defer_at(project, reason, None);
    }

    fn defer_at(&mut self, project: &ProjectSlug, reason: &str, terminal: Option<String>) {
        self.report.deferred.push(WakeDeferred {
            project: project.clone(),
            reason: reason.to_owned(),
        });
        self.decide(Decision::hold(reason).terminal(terminal));
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        project: &ProjectSlug,
        request: Option<EventId>,
        target: &WakeTarget,
        profile_id: &str,
        profile: &WakeProfileConfig,
        items: Vec<WaitingItem>,
        dispatcher: bool,
    ) -> Result<()> {
        let trigger = &target.trigger();
        let Some(cwd) = wake_cwd(self.data_root, profile, project) else {
            match &request {
                Some(id) => self.finish(project, id, trigger, None, "no_cwd")?,
                None => self.defer(project, "no_cwd"),
            }
            return Ok(());
        };
        let claim = self.service.append_wake_lifecycle(
            project,
            WakeLifecycle {
                request_id: request.clone(),
                trigger: trigger.clone(),
                outcome: WakeOutcome::Claimed,
            },
        )?;
        let wake = request.unwrap_or(claim);
        self.runtime.handled_requests.insert(wake.clone(), self.now);
        self.runtime.mark_handled(&items, self.now);
        self.runtime
            .wakes
            .entry(project.clone())
            .or_default()
            .push(self.now);
        self.runtime.save(self.data_root)?;

        let planned = if dispatcher {
            plan_dispatcher_launch(profile_id, profile, project, &cwd, target, &wake)
        } else {
            plan_launch(profile_id, profile, project, &cwd, trigger, &wake)
        };
        let launched = planned.and_then(|plan| self.launcher.launch(&plan));
        match launched {
            Ok(spawned) => {
                if let Some(process_start) = spawned.process_start {
                    self.runtime.children.push(WakeChild {
                        project: project.clone(),
                        profile: profile_id.to_owned(),
                        wake: wake.clone(),
                        pid: spawned.pid,
                        process_start,
                        started_at: self.now,
                    });
                    self.runtime.save(self.data_root)?;
                }
                self.service.append_wake_lifecycle(
                    project,
                    WakeLifecycle {
                        request_id: Some(wake.clone()),
                        trigger: trigger.clone(),
                        outcome: WakeOutcome::Started {
                            session: None,
                            profile: profile_id.to_owned(),
                        },
                    },
                )?;
                self.decide(
                    Decision::action(
                        WakeDecisionKind::ColdFired,
                        if dispatcher {
                            "dispatcher_spawned"
                        } else {
                            "cold_spawned"
                        },
                    )
                    .profile(Some(profile_id.to_owned()))
                    .detail(Some(format!(
                        "{} wake:{wake} pid:{}",
                        target.code(),
                        spawned.pid
                    ))),
                );
                self.report.actions.push(WakeAction {
                    project: project.clone(),
                    wake: Some(wake),
                    trigger: trigger.clone(),
                    status: WakeStatus::Started,
                    reason: None,
                    profile: Some(profile_id.to_owned()),
                    pid: Some(spawned.pid),
                });
            }
            Err(error) => {
                self.finish(
                    project,
                    &wake,
                    trigger,
                    Some(profile_id),
                    &failure_code(&error),
                )?;
            }
        }
        Ok(())
    }

    fn skip(
        &mut self,
        project: &ProjectSlug,
        request: &EventId,
        trigger: &WakeTrigger,
        reason: &str,
    ) -> Result<()> {
        self.answer(
            project,
            request,
            trigger,
            None,
            WakeOutcome::Skipped {
                reason: reason.to_owned(),
            },
        )
    }

    fn finish(
        &mut self,
        project: &ProjectSlug,
        request: &EventId,
        trigger: &WakeTrigger,
        profile: Option<&str>,
        reason: &str,
    ) -> Result<()> {
        self.answer(
            project,
            request,
            trigger,
            profile,
            WakeOutcome::Failed {
                reason: reason.to_owned(),
            },
        )
    }

    fn answer(
        &mut self,
        project: &ProjectSlug,
        request: &EventId,
        trigger: &WakeTrigger,
        profile: Option<&str>,
        outcome: WakeOutcome,
    ) -> Result<()> {
        let status = outcome.status();
        let reason = match &outcome {
            WakeOutcome::Skipped { reason } | WakeOutcome::Failed { reason } => {
                Some(reason.clone())
            }
            WakeOutcome::Claimed | WakeOutcome::Started { .. } => None,
        };
        self.runtime
            .handled_requests
            .insert(request.clone(), self.now);
        self.runtime.save(self.data_root)?;
        self.service.append_wake_lifecycle(
            project,
            WakeLifecycle {
                request_id: Some(request.clone()),
                trigger: trigger.clone(),
                outcome,
            },
        )?;
        let kind = if status == WakeStatus::Failed {
            WakeDecisionKind::Error
        } else {
            WakeDecisionKind::Skipped
        };
        self.decide(
            Decision::action(kind, reason.as_deref().unwrap_or("answered"))
                .profile(profile.map(str::to_owned))
                .detail(Some(format!("request:{request}"))),
        );
        self.report.actions.push(WakeAction {
            project: project.clone(),
            wake: Some(request.clone()),
            trigger: trigger.clone(),
            status,
            reason,
            profile: profile.map(str::to_owned),
            pid: None,
        });
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WakeWaiting {
    pub threads: Vec<WaitingItem>,
    pub answers: Vec<WaitingItem>,
    pub verdicts: Vec<WaitingItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub handoffs: Vec<WaitingItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InspectSession {
    pub session_id: SessionId,
    pub harness: Harness,
    pub harness_session_id: String,
    pub repo_root: String,
    pub pid: u32,
    pub alive: bool,
    pub resumable: bool,
    pub lost: bool,
    pub sealed: bool,
    pub terminal_id: Option<String>,
    pub presence_state: Option<PresenceState>,
    pub presence_updated_at: Option<UtcTime>,
    pub registered_at: UtcTime,
    pub last_event_ts: Option<UtcTime>,
    pub resume_command: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InspectProfile {
    pub id: String,
    pub label: String,
    pub harness: Harness,
    pub driver: WakeDriver,
    pub cwd: Option<PathBuf>,
    pub auto_wake_threads: bool,
    pub is_dispatcher: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WakeInspectReport {
    pub project: ProjectSlug,
    pub host: HostId,
    pub linked_repos: Vec<String>,
    pub waiting: WakeWaiting,
    pub sessions: Vec<InspectSession>,
    pub profiles: Vec<InspectProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub herdr_terminals: Vec<HerdrTerminal>,
    pub mode: ProjectWakeMode,
    pub recent_decisions: Vec<WakeDecisionEntry>,
}

pub const INSPECT_DECISIONS: usize = 20;

fn is_safe_resume_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

pub fn resume_command_for(harness: Harness, harness_session_id: &str) -> Option<Vec<String>> {
    if !is_safe_resume_id(harness_session_id) {
        return None;
    }
    let (program, flag) = match harness {
        Harness::ClaudeCode => ("claude", "--resume"),
        Harness::Agy => ("agy", "--conversation"),
        Harness::Codex => ("codex", "resume"),
        _ => return None,
    };
    Some(vec![
        program.to_owned(),
        flag.to_owned(),
        harness_session_id.to_owned(),
    ])
}

pub fn inspect_wake(
    service: &Service,
    project: &ProjectSlug,
    launcher: &dyn WakeLauncher,
    now: UtcTime,
) -> Result<WakeInspectReport> {
    let data_root = service.local().data_root();
    let fresh = service.refresh(now, false)?;
    let state = service.project(&fresh, project)?;
    let mut waiting = WakeWaiting::default();
    for item in waiting_items(state, now) {
        match item.target {
            WakeTarget::Thread { .. } => waiting.threads.push(item),
            WakeTarget::Answer { .. } => waiting.answers.push(item),
            WakeTarget::Verdict { .. } => waiting.verdicts.push(item),
            WakeTarget::Handoff { .. } => waiting.handoffs.push(item),
            WakeTarget::Manual => {}
        }
    }
    let linked_repos = linked_repos(data_root, project);
    let runtime = RuntimeState::load(service.local(), service.vault())?;
    let alive = |session: &LocalSession| {
        !session.lost && !session.sealed && launcher.is_alive(session.pid, session.process_start)
    };
    let mut cwds: Vec<PathBuf> = linked_repos.iter().map(PathBuf::from).collect();
    cwds.extend(
        runtime
            .sessions
            .values()
            .filter(|session| &session.project == project && alive(session))
            .map(|session| PathBuf::from(&session.repo_root)),
    );
    cwds.sort();
    cwds.dedup();
    let herdr_terminals = if cwds.is_empty() {
        Vec::new()
    } else {
        launcher.discover_herdr_terminals(&cwds)
    };
    let presence_file = presence::load(data_root);
    let mut sessions: Vec<InspectSession> = runtime
        .sessions
        .iter()
        .filter(|(_, session)| &session.project == project)
        .map(|(id, session)| {
            let alive = alive(session);
            let terminal_id = session.terminal_id.clone().or_else(|| {
                alive
                    .then(|| {
                        herdr_terminals
                            .iter()
                            .find(|found| found.runs(session.pid))
                            .map(|found| found.address.clone())
                    })
                    .flatten()
            });
            let key = format!(
                "{}:{}",
                presence::harness_name(session.harness),
                session.harness_session_id
            );
            let seen = presence_file
                .agents
                .iter()
                .filter(|(other, agent)| agent.session.as_ref() == Some(id) || **other == key)
                .map(|(_, agent)| agent)
                .max_by_key(|agent| agent.updated_at);
            let resume_command = resume_command_for(session.harness, &session.harness_session_id);
            InspectSession {
                session_id: id.clone(),
                harness: session.harness,
                harness_session_id: session.harness_session_id.clone(),
                repo_root: session.repo_root.clone(),
                pid: session.pid,
                alive,
                resumable: !alive && resume_command.is_some(),
                lost: session.lost,
                sealed: session.sealed,
                terminal_id,
                presence_state: seen.map(|agent| agent.state),
                presence_updated_at: seen.map(|agent| agent.updated_at),
                registered_at: session.registered_at,
                last_event_ts: state
                    .sessions
                    .get(id)
                    .map(|reported| reported.last_event_ts),
                resume_command,
            }
        })
        .collect();
    let rank = |session: &InspectSession| {
        if session.alive {
            0
        } else if session.resumable {
            1
        } else {
            2
        }
    };
    sessions.sort_by(|left, right| {
        rank(left).cmp(&rank(right)).then_with(|| {
            (right.registered_at, &right.session_id).cmp(&(left.registered_at, &left.session_id))
        })
    });
    sessions.truncate(MAX_INSPECT_SESSIONS);
    let config = WakeConfig::load_or_default(data_root)?;
    let linked = linked_projects(data_root);
    let profiles = config
        .profiles_for(project, &linked)
        .into_iter()
        .map(|(id, profile)| InspectProfile {
            id: id.clone(),
            label: profile.label.clone(),
            harness: profile.harness,
            driver: profile.driver,
            cwd: profile.cwd.clone(),
            auto_wake_threads: profile.auto_wake_threads,
            is_dispatcher: config.is_dispatcher(id),
        })
        .collect();
    Ok(WakeInspectReport {
        project: project.clone(),
        host: service.host().clone(),
        linked_repos,
        waiting,
        sessions,
        profiles,
        herdr_terminals,
        mode: config.project_wake_mode(project, &linked),
        recent_decisions: recent_wake_decisions(data_root, Some(project), INSPECT_DECISIONS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_event_files_fingerprint_moves_only_when_an_event_source_does() {
        let temp = tempfile::tempdir().expect("temp");
        let mut ids = crate::vault::UlidIdSource;
        let vault_root = temp.path().join("vault");
        std::fs::create_dir_all(&vault_root).expect("vault dir");
        let vault =
            crate::vault::paths::Vault::init(&vault_root, &crate::vault::SystemClock, &mut ids)
                .expect("vault");
        let host = vault_root.join("projects/demo/h-01j0000000000000000000000c");
        std::fs::create_dir_all(host.join("blobs")).expect("host dir");
        let stream = host.join("operator.jsonl");
        std::fs::write(&stream, "{}\n").expect("stream");

        let first = event_files_fingerprint(&vault).expect("listable");
        assert_eq!(
            event_files_fingerprint(&vault),
            Some(first),
            "idle: unchanged"
        );

        std::fs::write(host.join("blobs/x.png"), b"png").expect("blob");
        assert_eq!(event_files_fingerprint(&vault), Some(first));

        std::fs::write(&stream, "{}\n{}\n").expect("append");
        let appended = event_files_fingerprint(&vault).expect("listable");
        assert_ne!(appended, first);
        std::fs::write(host.join(".agent-x.jsonl.icloud"), b"stub").expect("stub");
        assert_ne!(event_files_fingerprint(&vault), Some(appended));

        let overlay = temp.path().join("data/peer-cache/v");
        std::fs::create_dir_all(overlay.join("projects/demo/h-01j0000000000000000000000d"))
            .expect("overlay dir");
        let with_overlay = vault.clone().with_overlay_root(&overlay).expect("overlay");
        let before = event_files_fingerprint(&with_overlay).expect("listable");
        std::fs::write(
            overlay.join("projects/demo/h-01j0000000000000000000000d/operator.jsonl"),
            "{}\n",
        )
        .expect("overlay stream");
        assert_ne!(event_files_fingerprint(&with_overlay), Some(before));
    }

    #[test]
    fn hc_send_results_are_classified_by_kind_and_status() {
        let err = |kind: &str, message: &str| {
            format!(r#"{{"error":{{"hint":"x","kind":"{kind}","message":"{message}"}}}}"#)
        };
        assert_eq!(classify_hc_send(Some(0), "{}", ""), HcSend::Delivered);
        assert_eq!(
            classify_hc_send(
                Some(10),
                "",
                &err("status_mismatch", "t9 is working, not idle")
            ),
            HcSend::Busy
        );
        assert_eq!(
            classify_hc_send(
                Some(10),
                "",
                &err("status_mismatch", "t9 is blocked, not idle")
            ),
            HcSend::Blocked
        );
        assert_eq!(
            classify_hc_send(
                Some(10),
                "",
                &err("status_mismatch", "t9 is drafting, not idle")
            ),
            HcSend::Busy
        );
        assert_eq!(
            classify_hc_send(Some(1), "", &err("terminal_blocked", "held")),
            HcSend::Blocked
        );
        assert_eq!(
            classify_hc_send(Some(1), "", &err("busy", "held")),
            HcSend::Busy
        );
        assert_eq!(
            classify_hc_send(
                Some(10),
                "",
                &err("status_mismatch", "t9 is done, not idle")
            ),
            HcSend::Done
        );
        assert_eq!(
            classify_hc_send(
                Some(10),
                "",
                &err("status_mismatch", "t9 is silent, not idle")
            ),
            HcSend::Unavailable("terminal_silent".to_owned())
        );
        assert_eq!(
            classify_hc_send(Some(3), "", &err("not_found", "no terminal t9")),
            HcSend::Unavailable("terminal_not_found".to_owned())
        );
        assert_eq!(
            classify_hc_send(Some(11), "", &err("finished", "t9 has finished")),
            HcSend::Unavailable("terminal_finished".to_owned())
        );
        assert_eq!(
            classify_hc_send(Some(1), "", &err("held", "a person is typing a draft")),
            HcSend::Busy
        );
        assert_eq!(
            classify_hc_send(Some(1), "", "garbage"),
            HcSend::Unavailable("hc_failed".to_owned())
        );
        assert_eq!(
            classify_hc_send(None, "", ""),
            HcSend::Unavailable("hc_failed".to_owned())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_wake_path_appends_missing_fallbacks_after_its_own_entries() {
        let home = Path::new("/home/u");
        let path = augmented_path(
            Some(std::ffi::OsStr::new("/custom/bin:/usr/local/bin:/usr/bin")),
            Some(home),
        );
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            dirs,
            [
                "/custom/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/home/u/.local/bin",
                "/opt/homebrew/bin",
                "/home/u/.cargo/bin",
            ]
            .map(PathBuf::from),
            "own entries first, each fallback once"
        );
        let bare: Vec<PathBuf> = std::env::split_paths(&augmented_path(None, None)).collect();
        assert_eq!(
            bare,
            ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from)
        );
    }

    #[cfg(unix)]
    #[test]
    fn bare_programs_resolve_on_the_wake_path_and_missing_ones_stay_bare() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = tempfile::tempdir().expect("temp");
        let (first, second) = (temp.path().join("first"), temp.path().join("second"));
        std::fs::create_dir_all(&first).expect("first");
        std::fs::create_dir_all(&second).expect("second");
        let write = |dir: &Path, mode: u32| {
            let file = dir.join("fake-hc");
            std::fs::write(&file, b"#!/bin/sh\n").expect("write");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).expect("mode");
            file
        };
        write(&first, 0o644);
        let runnable = write(&second, 0o755);
        let path = std::env::join_paths([&first, &second]).expect("path");
        assert_eq!(
            resolve_program(Path::new("fake-hc"), &path),
            runnable,
            "a file that cannot run is skipped"
        );
        let earlier = write(&first, 0o755);
        assert_eq!(
            resolve_program(Path::new("fake-hc"), &path),
            earlier,
            "earlier wins"
        );
        assert_eq!(
            resolve_program(Path::new("agendar-missing-program"), &path),
            PathBuf::from("agendar-missing-program")
        );
        assert_eq!(
            resolve_program(Path::new("/abs/hc"), &path),
            PathBuf::from("/abs/hc")
        );
        assert_eq!(
            resolve_program(Path::new("rel/hc"), &path),
            PathBuf::from("rel/hc")
        );
    }

    #[test]
    fn an_invalid_terminal_is_never_sent_to() {
        let launcher = ProcessWakeLauncher {
            log_dir: None,
            data_root: None,
            hc_path: None,
        };
        for bad in ["-x", "t 1", "mbp/t1", "", "$(id)"] {
            assert_eq!(
                launcher.warm_wake_herdr(bad, "signal"),
                WarmWakeOutcome::Unavailable("terminal_invalid".to_owned())
            );
        }
    }

    #[test]
    fn resume_commands_need_a_safe_id_and_a_known_harness() {
        assert_eq!(
            resume_command_for(Harness::ClaudeCode, "1b2c-3d"),
            Some(vec!["claude".into(), "--resume".into(), "1b2c-3d".into()])
        );
        assert_eq!(
            resume_command_for(Harness::Agy, "conv.1:a_b"),
            Some(vec![
                "agy".into(),
                "--conversation".into(),
                "conv.1:a_b".into()
            ])
        );
        assert_eq!(
            resume_command_for(Harness::Codex, "019a"),
            Some(vec!["codex".into(), "resume".into(), "019a".into()])
        );
        assert_eq!(resume_command_for(Harness::Gemini, "abc"), None);
        for bad in ["", "-rf", "a b", "a;b", "a/b", "$(id)"] {
            assert_eq!(
                resume_command_for(Harness::ClaudeCode, bad),
                None,
                "{bad:?}"
            );
        }
        assert_eq!(
            resume_command_for(Harness::ClaudeCode, &"a".repeat(129)),
            None
        );
        assert!(resume_command_for(Harness::ClaudeCode, &"a".repeat(128)).is_some());
    }

    struct Layout {
        _temp: tempfile::TempDir,
        home: PathBuf,
        umbrella: PathBuf,
        repo: PathBuf,
        worktree: PathBuf,
        sibling: PathBuf,
        other: PathBuf,
        in_home: PathBuf,
    }

    fn layout() -> Layout {
        let temp = tempfile::tempdir().expect("temp");
        let home = temp.path().join("home");
        let umbrella = home.join("work").join("umbrella");
        let repo = umbrella.join("repo");
        let worktree = repo.join(".wt").join("fix");
        let sibling = umbrella.join("repo-ios");
        let other = home.join("other");
        let in_home = home.join("direct");
        for dir in [&worktree, &sibling, &other, &in_home] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        Layout {
            _temp: temp,
            home,
            umbrella,
            repo,
            worktree,
            sibling,
            other,
            in_home,
        }
    }

    fn ls_entry(address: &str, agent: &str, cwd: &Path, state: &str) -> serde_json::Value {
        serde_json::json!({
            "address": address,
            "agent": agent,
            "cwd": cwd.to_string_lossy(),
            "state": state,
            "status": "done",
            "turn": 1,
            "where": "space/tab",
        })
    }

    #[test]
    fn hc_ls_keeps_live_local_agent_terminals_in_the_project_folders() {
        let at = layout();
        let ls = serde_json::json!({"terminals": [
            ls_entry("t1kb", "antigravity", &at.repo, "live"),
            ls_entry("t1wt", "claude", &at.worktree, "live"),
            ls_entry("t1um", "codex", &at.umbrella, "live"),
            ls_entry("t1fin", "claude", &at.repo, "finished"),
            ls_entry("mbp/t2cs", "claude", &at.repo, "live"),
            ls_entry("t1sh", "zsh", &at.repo, "live"),
            ls_entry("t1lg", "-bash", &at.repo, "live"),
            ls_entry("t1fi", "FISH", &at.repo, "live"),
            ls_entry("t1sib", "claude", &at.sibling, "live"),
            ls_entry("t1oth", "claude", &at.other, "live"),
            ls_entry("t1home", "claude", &at.home, "live"),
            {"address": "t1na", "cwd": at.repo.to_string_lossy(), "state": "live"},
            {"address": "t1nc", "agent": "claude", "state": "live"},
        ]})
        .to_string();
        let found = parse_hc_ls_with(&ls, std::slice::from_ref(&at.repo), Some(&at.home));
        let addresses: Vec<&str> = found.iter().map(|t| t.address.as_str()).collect();
        assert_eq!(addresses, ["t1kb", "t1wt", "t1um"]);
        assert_eq!(found[0].agent.as_deref(), Some("antigravity"));
        assert_eq!(found[0].status.as_deref(), Some("done"));
        assert_eq!(found[0].pid, None);

        let ls = serde_json::json!({"terminals": [
            ls_entry("t1home", "claude", &at.home, "live"),
            ls_entry("t1up", "claude", at.home.parent().expect("parent"), "live"),
            ls_entry("t1root", "claude", Path::new("/"), "live"),
            ls_entry("t1in", "claude", &at.in_home, "live"),
        ]})
        .to_string();
        let found = parse_hc_ls_with(&ls, std::slice::from_ref(&at.in_home), Some(&at.home));
        let addresses: Vec<&str> = found.iter().map(|t| t.address.as_str()).collect();
        assert_eq!(addresses, ["t1in"]);
        let found = parse_hc_ls_with(&ls, &[PathBuf::from("/agendar-nowhere")], None);
        assert!(found.is_empty(), "{found:?}");
        let ls = serde_json::json!({"terminals": [
            ls_entry("t1sib", "claude", &at.sibling, "live"),
            ls_entry("t1oth", "claude", &at.other, "live"),
        ]})
        .to_string();
        let found = parse_hc_ls_with(&ls, &[at.repo.clone(), at.other.clone()], Some(&at.home));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].address, "t1oth");
        assert!(parse_hc_ls_with("not json", std::slice::from_ref(&at.repo), None).is_empty());
        assert!(parse_hc_ls_with(&ls, &[], None).is_empty());
    }

    #[test]
    fn shells_are_not_agents() {
        for shell in [
            "zsh", "bash", "SH", "fish", "nu", "dash", "ksh", "tcsh", "csh",
        ] {
            assert!(is_shell_agent(shell), "{shell}");
        }
        for shell in ["pwsh", "cmd", "pwsh.exe", "-zsh", "/bin/bash", " zsh "] {
            assert!(is_shell_agent(shell), "{shell}");
        }
        for agent in [
            "claude",
            "antigravity",
            "codex",
            "pi",
            "opencode",
            "nushell-agent",
        ] {
            assert!(!is_shell_agent(agent), "{agent}");
        }
    }

    #[test]
    fn hc_get_fills_in_the_processes_and_the_status() {
        let listed = HerdrTerminal {
            address: "t1kb".to_owned(),
            agent: Some("antigravity".to_owned()),
            cwd: Some("/work/repo".to_owned()),
            status: Some("done".to_owned()),
            pid: None,
            foreground_pid: None,
            status_ms: None,
        };
        let get = serde_json::json!({
            "address": "t1kb",
            "cwd": "/work/repo/sub",
            "pid": 57_964,
            "foreground": {"name": "antigravity", "pid": 57_986, "cwd": "/work/repo"},
            "state": "live",
            "status": {"app": "antigravity", "state": "Idle", "msg": "waiting"},
            "status_ms": 1_795_496_031_617_i64,
        })
        .to_string();
        let full = parse_hc_get(&get, listed.clone());
        assert_eq!(full.address, "t1kb");
        assert_eq!(full.agent.as_deref(), Some("antigravity"));
        assert_eq!(full.pid, Some(57_964));
        assert_eq!(full.foreground_pid, Some(57_986));
        assert_eq!(full.status.as_deref(), Some("idle"));
        assert_eq!(full.status_ms, Some(1_795_496_031_617));
        assert_eq!(
            full.cwd.as_deref(),
            Some("/work/repo"),
            "the foreground process's folder wins"
        );
        assert!(full.runs(57_986) && full.runs(57_964) && !full.runs(1));
        let shell_only = parse_hc_get(
            r#"{"address":"t1kb","cwd":"/work/repo/sub","foreground":{"pid":9}}"#,
            listed.clone(),
        );
        assert_eq!(shell_only.cwd.as_deref(), Some("/work/repo/sub"));

        let partial = parse_hc_get(r#"{"address":"t1kb","pid":7}"#, listed.clone());
        assert_eq!(partial.status.as_deref(), Some("done"));
        assert_eq!(partial.pid, Some(7));
        assert_eq!(partial.foreground_pid, None);
        assert_eq!(
            parse_hc_get(r#"{"address":"t9","pid":7}"#, listed.clone()),
            listed
        );
        assert_eq!(parse_hc_get("{", listed.clone()), listed);
    }

    #[test]
    fn project_folders_match_by_text_alone() {
        let home = Path::new("/home/someone");
        let repo = Path::new("/private/var/folders/zz/agendar-nowhere/umbrella/repo");
        let matches = |cwd: &str| cwd_matches_project(Path::new(cwd), repo, Some(home));
        assert!(matches("/var/folders/zz/agendar-nowhere/umbrella/repo"));
        assert!(matches("/var/folders/zz/agendar-nowhere/umbrella/repo/"));
        assert!(matches(
            "/var/folders/zz/agendar-nowhere/umbrella/repo/.wt/fix"
        ));
        assert!(matches(
            "/private/var/folders/zz/agendar-nowhere/umbrella/repo/src/../lib"
        ));
        assert!(
            matches("/var/folders/zz/agendar-nowhere/umbrella//"),
            "the umbrella right above it"
        );
        assert!(!matches(
            "/var/folders/zz/agendar-nowhere/umbrella/repo-ios"
        ));
        assert!(!matches(
            "/var/folders/zz/agendar-nowhere/umbrella/repo/../repo-ios"
        ));
        assert!(!matches("/var/folders/zz/agendar-nowhere"), "two levels up");
        let in_home = Path::new("/home/someone/repo");
        assert!(!cwd_matches_project(
            Path::new("/"),
            Path::new("/repo"),
            None
        ));
        assert!(!cwd_matches_project(
            Path::new("/home/someone"),
            in_home,
            Some(home)
        ));
        assert!(!cwd_matches_project(
            Path::new("/home/someone/"),
            in_home,
            Some(Path::new("/home/someone/."))
        ));
        assert!(cwd_matches_project(
            Path::new("/home/someone/repo/src"),
            in_home,
            Some(home)
        ));
    }

    #[test]
    fn herdr_agents_are_matched_to_their_harness_only() {
        let cases: &[(Harness, &[&str])] = &[
            (
                Harness::ClaudeCode,
                &[
                    "claude",
                    "Claude",
                    "claude-code",
                    "claude_code",
                    "/usr/local/bin/claude",
                ],
            ),
            (Harness::Codex, &["codex", "codex.exe"]),
            (Harness::Agy, &["agy", "antigravity", " Antigravity "]),
            (Harness::OpenCode, &["opencode"]),
            (Harness::Pi, &["pi"]),
            (Harness::Cursor, &["cursor", "cursor-agent"]),
            (Harness::Gemini, &["gemini", "gemini-cli"]),
            (Harness::Dsh, &["dsh"]),
        ];
        let all = [
            Harness::ClaudeCode,
            Harness::Codex,
            Harness::Agy,
            Harness::OpenCode,
            Harness::Pi,
            Harness::Cursor,
            Harness::Gemini,
            Harness::Dsh,
            Harness::Generic,
            Harness::Herdr,
        ];
        for (harness, agents) in cases {
            for agent in *agents {
                for other in all {
                    assert_eq!(
                        herdr_agent_matches_harness(agent, other),
                        other == *harness,
                        "{agent} as {other:?}"
                    );
                }
            }
        }
        for agent in ["", "zsh", "node", "generic", "herdr", "claudex", "pipx"] {
            for harness in all {
                assert!(
                    !herdr_agent_matches_harness(agent, harness),
                    "{agent} as {harness:?}"
                );
            }
        }
    }

    fn sample_launch(driver: WakeDriver, program: &str, cwd: &Path) -> WakeLaunch {
        WakeLaunch {
            project: ProjectSlug::parse("demo").expect("slug"),
            profile: "p".to_owned(),
            driver,
            program: PathBuf::from(program),
            args: Vec::new(),
            cwd: cwd.to_path_buf(),
            env: vec![("AGENDAR_PROJECT".to_owned(), "demo".to_owned())],
        }
    }

    fn removed(command: &std::process::Command, key: &str) -> bool {
        command
            .get_envs()
            .any(|(name, value)| name == key && value.is_none())
    }

    #[test]
    fn hc_never_inherits_the_terminal_the_app_was_started_in() {
        let path = std::ffi::OsString::from("/agendar-nowhere");
        let command = hc_command(&["send", "t1", "x"], &path);
        assert!(removed(&command, "HC_TERMINAL_ID"));
        assert_eq!(command.get_program(), "hc");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["send", "t1", "x"]);

        let nowhere = Path::new("/agendar-nowhere/repo");
        let herdr = launch_command(&sample_launch(WakeDriver::Herdr, "hc", nowhere), &path);
        assert!(removed(&herdr, "HC_TERMINAL_ID"));
        assert_eq!(
            herdr.get_current_dir(),
            None,
            "Herdr starts it in the folder"
        );
        assert!(
            herdr
                .get_envs()
                .any(|(name, value)| name == "AGENDAR_PROJECT" && value.is_some())
        );
        let headless = launch_command(
            &sample_launch(WakeDriver::CliHeadless, "claude", nowhere),
            &path,
        );
        assert!(!removed(&headless, "HC_TERMINAL_ID"));
        assert_eq!(headless.get_current_dir(), Some(nowhere));
    }

    #[cfg(unix)]
    #[test]
    fn a_herdr_launch_never_checks_the_folder_here_but_others_do() {
        let temp = tempfile::tempdir().expect("temp");
        let launcher = ProcessWakeLauncher::new(temp.path());
        let missing = temp.path().join("gone");
        let spawned = launcher
            .launch(&sample_launch(WakeDriver::Herdr, "true", &missing))
            .expect("a Herdr launch never stats the folder");
        assert!(spawned.pid > 0);
        let refused = launcher
            .launch(&sample_launch(WakeDriver::CliHeadless, "true", &missing))
            .expect_err("a local start needs the folder");
        assert_eq!(refused.detail(), Some("cwd_missing"));
        let refused = launcher
            .launch(&sample_launch(WakeDriver::Acpx, "true", &missing))
            .expect_err("a local start needs the folder");
        assert_eq!(refused.detail(), Some("cwd_missing"));
    }

    #[test]
    fn a_herdr_profile_takes_the_linked_folder_unchecked() {
        let temp = tempfile::tempdir().expect("temp");
        let project = ProjectSlug::parse("demo").expect("slug");
        Config::update(temp.path(), |config| {
            config
                .repos
                .insert("/agendar-nowhere/repo".to_owned(), project.clone());
            Ok(())
        })
        .expect("config");
        let mut profile = WakeProfileConfig {
            label: "Claude".to_owned(),
            harness: Harness::ClaudeCode,
            driver: WakeDriver::Herdr,
            cwd: None,
            executable: None,
            extra_args: Vec::new(),
            projects: Vec::new(),
            auto_wake_threads: false,
        };
        assert_eq!(
            wake_cwd(temp.path(), &profile, &project),
            Some(PathBuf::from("/agendar-nowhere/repo"))
        );
        profile.driver = WakeDriver::CliHeadless;
        assert_eq!(wake_cwd(temp.path(), &profile, &project), None);
    }

    fn listed_terminal(address: &str, agent: &str, cwd: &str) -> serde_json::Value {
        serde_json::json!({
            "address": address,
            "agent": agent,
            "cwd": cwd,
            "state": "live",
            "status": "idle",
        })
    }

    #[test]
    fn discovery_follows_the_foreground_folder_and_checks_launch_matches_first() {
        let repo_b = PathBuf::from("/agendar-nowhere/b/repo-b");
        let mut terminals = vec![listed_terminal(
            "t1moved",
            "antigravity",
            "/agendar-nowhere/a/repo-a",
        )];
        terminals
            .extend((0..MAX_HC_GET + 3).map(|n| {
                listed_terminal(&format!("t9u{n}"), "claude", "/agendar-nowhere/c/other")
            }));
        terminals.extend([
            listed_terminal("t1home", "codex", "/agendar-nowhere/b/repo-b"),
            listed_terminal("t1left", "pi", "/agendar-nowhere/b/repo-b/sub"),
            listed_terminal("t1sh", "zsh", "/agendar-nowhere/b/repo-b"),
        ]);
        let ls = serde_json::json!({ "terminals": terminals }).to_string();
        let foreground = |address: &str, cwd: &str| {
            serde_json::json!({
                "address": address,
                "state": "live",
                "foreground": {"pid": 77, "cwd": cwd},
            })
            .to_string()
        };
        let mut asked: Vec<String> = Vec::new();
        let found = discover_from_ls(&ls, std::slice::from_ref(&repo_b), None, |address| {
            asked.push(address.to_owned());
            match address {
                "t1home" => Some(r#"{"address":"t1home","state":"live"}"#.to_owned()),
                "t1left" => Some(foreground("t1left", "/agendar-nowhere/c/other")),
                "t1moved" => Some(foreground("t1moved", "/agendar-nowhere/b/repo-b/.wt/x")),
                other => Some(foreground(other, "/agendar-nowhere/c/other")),
            }
        });
        assert_eq!(asked.len(), MAX_HC_GET, "bounded");
        assert_eq!(
            &asked[..3],
            ["t1home", "t1left", "t1moved"],
            "terminals launched in the project are asked first"
        );
        assert!(!asked.contains(&format!("t9u{}", MAX_HC_GET)), "{asked:?}");
        assert!(!asked.contains(&"t1sh".to_owned()));
        let addresses: Vec<&str> = found.iter().map(|t| t.address.as_str()).collect();
        assert_eq!(addresses, ["t1home", "t1moved"]);
        assert_eq!(
            found[1].cwd.as_deref(),
            Some("/agendar-nowhere/b/repo-b/.wt/x")
        );

        let found = discover_from_ls(&ls, std::slice::from_ref(&repo_b), None, |_| None);
        let addresses: Vec<&str> = found.iter().map(|t| t.address.as_str()).collect();
        assert_eq!(addresses, ["t1home", "t1left"]);
        assert!(discover_from_ls("{", std::slice::from_ref(&repo_b), None, |_| None).is_empty());
    }

    fn blocked_get(address: &str, status_ms: i64, foreground_pid: u32) -> String {
        serde_json::json!({"terminal": {
            "address": address,
            "pid": 500,
            "foreground": {"pid": foreground_pid, "cwd": "/agendar-nowhere/repo"},
            "state": "live",
            "status": {"state": "Blocked"},
            "status_ms": status_ms,
        }})
        .to_string()
    }

    #[test]
    fn hc_get_describes_a_blocked_terminal_or_nothing() {
        let snapshot = parse_hc_get_blocked(&blocked_get("t1", 1_234, 88), "t1").expect("parsed");
        assert_eq!(
            snapshot,
            HerdrBlockedSnapshot {
                live: true,
                status_state: "blocked".to_owned(),
                status_ms: Some(1_234),
                pid: Some(500),
                foreground_pid: Some(88),
            }
        );
        let bare =
            parse_hc_get_blocked(r#"{"address":"t1","state":"finished"}"#, "t1").expect("parsed");
        assert!(!bare.live);
        assert_eq!(bare.status_state, "");
        assert_eq!(bare.status_ms, None);
        assert_eq!(parse_hc_get_blocked(&blocked_get("t2", 1, 88), "t1"), None);
        assert_eq!(parse_hc_get_blocked("{", "t1"), None);
        assert_eq!(parse_hc_get_blocked("[1]", "t1"), None);
    }

    fn hook_record(
        harness: &str,
        state: PresenceState,
        at: UtcTime,
        pid: Option<u32>,
        context: Option<&str>,
        owner_pid: Option<u32>,
    ) -> presence::Presence {
        presence::Presence {
            harness: harness.to_owned(),
            cwd: PathBuf::from("/agendar-nowhere/repo"),
            state,
            since: at,
            updated_at: at,
            pid,
            session: None,
            owner_pid,
            reported: None,
            context: context.map(str::to_owned),
            worktree: None,
            project: None,
        }
    }

    fn presence_of(records: Vec<(&str, presence::Presence)>) -> presence::PresenceFile {
        presence::PresenceFile {
            agents: records
                .into_iter()
                .map(|(key, record)| (key.to_owned(), record))
                .collect(),
        }
    }

    fn snapshot_at(status_ms: Option<i64>, foreground_pid: Option<u32>) -> HerdrBlockedSnapshot {
        HerdrBlockedSnapshot {
            live: true,
            status_state: "blocked".to_owned(),
            status_ms,
            pid: Some(500),
            foreground_pid,
        }
    }

    #[test]
    fn a_blocked_terminal_is_at_rest_only_when_its_own_hooks_say_its_turn_ended() {
        use PresenceState::{Permission, Waiting, Working};
        let stop = SystemClock.now().add_millis(-60_000);
        let now = stop.add_millis(60_000);
        let t = stop.millis();
        let alive = |pid: u32| pid == 600;
        let reconciled = |snapshot: &HerdrBlockedSnapshot, file: &presence::PresenceFile| {
            blocked_reconciled_as_waiting("t1", snapshot, file, now, alive)
        };
        for harness in [
            "antigravity",
            "agy",
            "claude_code",
            "codex",
            "pi",
            "some-new-cli",
        ] {
            let by_pid = presence_of(vec![(
                "a:1",
                hook_record(harness, Waiting, stop, Some(88), None, None),
            )]);
            let by_context = presence_of(vec![(
                "a:1",
                hook_record(harness, Waiting, stop, None, Some("t1"), None),
            )]);
            for file in [&by_pid, &by_context] {
                for status_ms in [t + 39, t, t - 5_000, t + TURN_END_BLOCKED_SKEW_MS] {
                    assert!(
                        reconciled(&snapshot_at(Some(status_ms), Some(88)), file),
                        "{harness} {status_ms}"
                    );
                }
                assert!(!reconciled(&snapshot_at(Some(t + 5_000), Some(88)), file));
                assert!(!reconciled(
                    &snapshot_at(Some(t + TURN_END_BLOCKED_SKEW_MS + 1), Some(88)),
                    file
                ));
                let mut finished = snapshot_at(Some(t), Some(88));
                finished.live = false;
                assert!(!reconciled(&finished, file));
                let mut working = snapshot_at(Some(t), Some(88));
                working.status_state = "working".to_owned();
                assert!(!reconciled(&working, file));
                assert!(!reconciled(&snapshot_at(None, Some(88)), file));
            }
            for state in [Working, Permission] {
                let file = presence_of(vec![(
                    "a:1",
                    hook_record(harness, state, stop, Some(88), None, None),
                )]);
                assert!(
                    !reconciled(&snapshot_at(Some(t), Some(88)), &file),
                    "{state:?}"
                );
            }
        }
        let snapshot = snapshot_at(Some(t + 39), Some(88));
        let mcp = presence_of(vec![(
            "codex:w",
            hook_record("codex", Waiting, stop, Some(88), Some("t1"), Some(4_444)),
        )]);
        assert!(!reconciled(&snapshot, &mcp));
        assert!(!reconciled(&snapshot, &presence::PresenceFile::default()));
        let stale = presence_of(vec![(
            "a:1",
            hook_record(
                "codex",
                Waiting,
                stop.add_millis(-crate::model::state::OBSERVED_IDLE_WAITING_TTL_MS - 1),
                Some(88),
                None,
                None,
            ),
        )]);
        assert!(!reconciled(
            &snapshot_at(
                Some(t - crate::model::state::OBSERVED_IDLE_WAITING_TTL_MS),
                Some(88)
            ),
            &stale
        ));
        let earlier_waits = presence_of(vec![
            (
                "old:1",
                hook_record("codex", Waiting, stop, Some(77), Some("t1"), None),
            ),
            (
                "new:1",
                hook_record(
                    "codex",
                    Working,
                    stop.add_millis(-10),
                    Some(88),
                    Some("t1"),
                    None,
                ),
            ),
        ]);
        assert!(!reconciled(&snapshot, &earlier_waits));
        let gone = presence_of(vec![(
            "old:1",
            hook_record("codex", Waiting, stop, Some(77), Some("t1"), None),
        )]);
        assert!(!reconciled(&snapshot, &gone));
        let running = presence_of(vec![(
            "old:1",
            hook_record("codex", Waiting, stop, Some(600), Some("t1"), None),
        )]);
        assert!(reconciled(&snapshot, &running));
        let other = presence_of(vec![(
            "a:1",
            hook_record("codex", Waiting, stop, None, Some("t2"), None),
        )]);
        assert!(!reconciled(&snapshot, &other));
        let newer_waits = presence_of(vec![
            (
                "a:1",
                hook_record(
                    "codex",
                    Waiting,
                    stop.add_millis(-30_000),
                    Some(88),
                    None,
                    None,
                ),
            ),
            (
                "a:2",
                hook_record("codex", Waiting, stop, Some(500), None, None),
            ),
        ]);
        assert!(reconciled(&snapshot, &newer_waits));
        let one_works = presence_of(vec![
            (
                "a:1",
                hook_record(
                    "codex",
                    Working,
                    stop.add_millis(-30_000),
                    Some(88),
                    None,
                    None,
                ),
            ),
            (
                "a:2",
                hook_record("codex", Waiting, stop, Some(500), None, None),
            ),
        ]);
        assert!(!reconciled(&snapshot, &one_works));
    }

    #[cfg(unix)]
    fn fake_hc(dir: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        let script = r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$*" >> "$dir/calls.log"
case "$1" in
  get) while IFS= read -r line || [ -n "$line" ]; do printf '%s\n' "$line"; done < "$dir/get.json"; exit 0 ;;
  send)
    if [ "$2" = "--if" ]; then
      printf '%s\n' '{"error":{"kind":"status_mismatch","message":"t1 is blocked, not idle"}}' >&2
      exit 10
    fi
    exit 0 ;;
esac
exit 1
"#;
        let file = dir.join("hc");
        std::fs::write(&file, script).expect("write hc");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }

    #[cfg(unix)]
    #[test]
    fn a_blocked_terminal_is_forced_only_when_its_hooks_prove_the_turn_ended() {
        use PresenceState::{Permission, Waiting, Working};
        let temp = tempfile::tempdir().expect("temp");
        let bin = temp.path().join("bin");
        let data = temp.path().join("data");
        std::fs::create_dir_all(&bin).expect("bin");
        std::fs::create_dir_all(&data).expect("data");
        fake_hc(&bin);
        let stop = SystemClock.now().add_millis(-1_000);
        std::fs::write(
            bin.join("get.json"),
            blocked_get("t1", stop.millis() + 39, 88),
        )
        .expect("get");
        let launcher = ProcessWakeLauncher {
            log_dir: None,
            data_root: Some(data.clone()),
            hc_path: Some(bin.clone().into_os_string()),
        };
        let run = |file: &presence::PresenceFile| {
            write_json_atomic(&data.join("presence.json"), file).expect("presence");
            let _ = std::fs::remove_file(bin.join("calls.log"));
            let outcome = launcher.warm_wake_herdr("t1", "agendar-wake");
            let calls = std::fs::read_to_string(bin.join("calls.log")).unwrap_or_default();
            (
                outcome,
                calls.lines().map(str::to_owned).collect::<Vec<_>>(),
            )
        };
        let probe = [
            "send --if idle t1 agendar-wake".to_owned(),
            "get t1 --json".to_owned(),
        ];

        let waiting = presence_of(vec![(
            "codex:1",
            hook_record("codex", Waiting, stop, Some(88), Some("t1"), None),
        )]);
        let (outcome, calls) = run(&waiting);
        assert_eq!(outcome, WarmWakeOutcome::Delivered, "{calls:?}");
        assert_eq!(calls[..2], probe);
        assert_eq!(calls[2..], ["send --force t1 agendar-wake".to_owned()]);

        for file in [
            presence_of(vec![(
                "codex:1",
                hook_record("codex", Working, stop, Some(88), Some("t1"), None),
            )]),
            presence_of(vec![(
                "codex:1",
                hook_record("codex", Permission, stop, Some(88), Some("t1"), None),
            )]),
            presence::PresenceFile::default(),
        ] {
            let (outcome, calls) = run(&file);
            assert_eq!(outcome, WarmWakeOutcome::Blocked, "{file:?}");
            assert_eq!(calls, probe, "never forced: {file:?}");
        }

        let bare = ProcessWakeLauncher {
            data_root: None,
            ..launcher.clone()
        };
        write_json_atomic(&data.join("presence.json"), &waiting).expect("presence");
        let _ = std::fs::remove_file(bin.join("calls.log"));
        assert_eq!(
            bare.warm_wake_herdr("t1", "agendar-wake"),
            WarmWakeOutcome::Blocked
        );
        let calls = std::fs::read_to_string(bin.join("calls.log")).unwrap_or_default();
        assert_eq!(calls.lines().collect::<Vec<_>>(), [probe[0].as_str()]);
    }
}
