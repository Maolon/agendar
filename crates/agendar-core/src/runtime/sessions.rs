use std::collections::BTreeMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "ios"))]
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::error::Result;
use crate::model::{EventId, Harness, ProjectSlug, SessionId, Sha256, UtcTime};
use crate::runtime::{LocalPaths, runtime_store};
use crate::vault::{EventDraft, Vault};

pub const RUNTIME_VERSION: u8 = 1;

pub const WAIT_LEASE_TTL_S: u64 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Reserved,
    Committed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationRecord {
    pub command: String,
    pub project: ProjectSlug,
    pub session: SessionId,
    pub writer: String,
    pub input_digest: Sha256,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserved_event: Option<EventId>,
    pub draft: EventDraft,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub following: Vec<ReservedFollower>,
    pub status: OperationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    pub updated_at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReservedFollower {
    pub reserved_event: EventId,
    pub draft: EventDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OperationEntry {
    Known(Box<OperationRecord>),
    Foreign(serde_json::Value),
}

impl OperationEntry {
    fn committed_at(&self) -> Option<UtcTime> {
        match self {
            Self::Known(record) => {
                (record.status == OperationStatus::Committed).then_some(record.updated_at)
            }
            Self::Foreign(value) => {
                if value.get("status").and_then(serde_json::Value::as_str) != Some("committed") {
                    return None;
                }
                value
                    .get("updated_at")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|text| UtcTime::parse(text).ok())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalSession {
    pub project: ProjectSlug,
    pub harness: Harness,
    pub harness_session_id: String,
    pub pid: u32,
    pub process_start: u64,
    pub repo_root: String,
    pub registered_at: UtcTime,
    pub started: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_event: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_reserved: Option<EventId>,
    pub lost: bool,
    pub sealed: bool,
    #[serde(default)]
    pub resumable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_event: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_reserved: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agenda_seen: Option<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminded: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mail_seen: BTreeMap<EventId, Vec<EventId>>,
}

pub const MAX_MAIL_SEEN_THREADS: usize = 64;

pub const MAX_MAIL_SEEN_TIPS: usize = 16;

pub const MAX_TERMINAL_ID: usize = 32;

pub fn sanitize_terminal_id(raw: &str) -> Option<String> {
    let value = raw.trim();
    let first = value.chars().next()?;
    if value.len() > MAX_TERMINAL_ID
        || !first.is_ascii_alphanumeric()
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    Some(value.to_owned())
}

pub const MAX_REMINDED: usize = 64;

impl LocalSession {
    pub fn matches_identity(
        &self,
        project: &ProjectSlug,
        harness: Harness,
        harness_session_id: &str,
        pid: u32,
        process_start: u64,
    ) -> bool {
        !self.sealed
            && !self.lost
            && &self.project == project
            && self.harness == harness
            && self.harness_session_id == harness_session_id
            && self.pid == pid
            && self.process_start == process_start
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryAttempt {
    pub packet: Sha256,
    pub session: SessionId,
    pub outcome: String,
    pub delivered_at: UtcTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserved: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<crate::adapters::QueuedOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitLease {
    pub session: SessionId,
    pub ask: EventId,
    pub updated_at: UtcTime,
    pub ttl_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeState {
    pub v: u8,
    pub revision: u64,
    pub sessions: BTreeMap<SessionId, LocalSession>,
    pub approvals: BTreeMap<String, serde_json::Value>,
    pub delivery_obligations: BTreeMap<String, serde_json::Value>,
    pub delivery_attempts: BTreeMap<String, DeliveryAttempt>,
    pub wait_leases: BTreeMap<String, WaitLease>,
    pub operations: BTreeMap<String, OperationEntry>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            v: RUNTIME_VERSION,
            revision: 0,
            sessions: BTreeMap::new(),
            approvals: BTreeMap::new(),
            delivery_obligations: BTreeMap::new(),
            delivery_attempts: BTreeMap::new(),
            wait_leases: BTreeMap::new(),
            operations: BTreeMap::new(),
        }
    }
}

impl RuntimeState {
    pub fn load(local: &LocalPaths, vault: &Vault) -> Result<Self> {
        runtime_store::read(local, vault, runtime_store::Scope::All)
    }

    pub fn for_process(local: &LocalPaths, vault: &Vault, pid: u32, start: u64) -> Result<Self> {
        runtime_store::read(local, vault, runtime_store::Scope::Process(pid, start))
    }

    pub fn for_session(local: &LocalPaths, vault: &Vault, id: &SessionId) -> Result<Self> {
        runtime_store::read(local, vault, runtime_store::Scope::Session(id))
    }

    pub fn session_for_harness(
        &self,
        project: &ProjectSlug,
        harness: Harness,
        harness_session_id: &str,
    ) -> Option<(SessionId, &LocalSession)> {
        self.sessions
            .iter()
            .find(|(_, session)| {
                &session.project == project
                    && session.harness == harness
                    && session.harness_session_id == harness_session_id
                    && !session.lost
            })
            .map(|(id, session)| (id.clone(), session))
    }

    pub fn live_session(
        &self,
        project: &ProjectSlug,
        harness: Harness,
        harness_session_id: &str,
        pid: u32,
        process_start: u64,
    ) -> Option<SessionId> {
        self.sessions
            .iter()
            .filter(|(_, session)| {
                session.matches_identity(project, harness, harness_session_id, pid, process_start)
            })
            .max_by(|left, right| {
                (left.1.registered_at.canonical(), left.0.as_str())
                    .cmp(&(right.1.registered_at.canonical(), right.0.as_str()))
            })
            .map(|(id, _)| id.clone())
    }

    pub fn process_sessions(
        &self,
        harness: Harness,
        pid: u32,
        process_start: u64,
    ) -> Vec<SessionId> {
        let mut found: Vec<(&SessionId, &LocalSession)> = self
            .sessions
            .iter()
            .filter(|(_, session)| {
                session.harness == harness
                    && session.pid == pid
                    && session.process_start == process_start
                    && !session.lost
                    && !session.sealed
            })
            .collect();
        found.sort_by(|left, right| {
            (left.1.registered_at.canonical(), left.0.as_str())
                .cmp(&(right.1.registered_at.canonical(), right.0.as_str()))
        });
        found.into_iter().map(|(id, _)| id.clone()).collect()
    }

    pub fn registered(&self, session: &SessionId) -> Option<&LocalSession> {
        self.sessions
            .get(session)
            .filter(|registration| !registration.lost && !registration.sealed)
    }

    pub fn prune(&mut self, now: UtcTime) {
        self.wait_leases.retain(|_, lease| {
            lease
                .updated_at
                .add_seconds(lease.ttl_s.min(i64::MAX as u64) as i64)
                >= now
        });
        const MAX_COMMITTED_OPERATIONS: usize = 128;
        let cutoff = now.add_seconds(-7 * 24 * 60 * 60);
        let mut committed: Vec<(String, UtcTime)> = self
            .operations
            .iter()
            .filter_map(|(key, entry)| entry.committed_at().map(|at| (key.clone(), at)))
            .collect();
        committed.sort_by(|left, right| right.1.cmp(&left.1));
        let mut removed = std::collections::BTreeSet::new();
        for (index, (key, updated_at)) in committed.into_iter().enumerate() {
            if index >= MAX_COMMITTED_OPERATIONS || updated_at < cutoff {
                removed.insert(key);
            }
        }
        for key in removed {
            self.operations.remove(&key);
        }
    }
}

pub fn update_runtime<T>(
    local: &LocalPaths,
    vault: &Vault,
    action: impl FnOnce(&mut RuntimeState) -> Result<T>,
) -> Result<(T, u64)> {
    update_runtime_until(local, vault, None, action)
}

pub fn update_runtime_until<T>(
    local: &LocalPaths,
    vault: &Vault,
    deadline: Option<Instant>,
    action: impl FnOnce(&mut RuntimeState) -> Result<T>,
) -> Result<(T, u64)> {
    runtime_store::update(local, vault, deadline, runtime_store::Scope::All, action)
}

pub fn new_session_id() -> Result<SessionId> {
    SessionId::parse(&ulid::Ulid::generate().to_string())
}

pub fn new_event_id() -> Result<EventId> {
    EventId::parse(&ulid::Ulid::generate().to_string())
}

pub fn process_identity(pid: u32) -> Option<u64> {
    ProcessTable::scan().identity(pid)
}

pub struct ProcessTable {
    #[cfg(not(target_os = "ios"))]
    system: System,
}

impl ProcessTable {
    #[cfg(not(target_os = "ios"))]
    pub fn scan() -> Self {
        crate::probe::process_scan();
        let mut system = System::new();
        system.refresh_processes(ProcessesToUpdate::All, true);
        Self { system }
    }

    #[cfg(target_os = "ios")]
    pub fn scan() -> Self {
        Self {}
    }

    #[cfg(not(target_os = "ios"))]
    pub fn of(pids: &[u32]) -> Self {
        let mut system = System::new();
        if !pids.is_empty() {
            let mut pids: Vec<Pid> = pids.iter().copied().map(Pid::from_u32).collect();
            pids.sort_unstable();
            pids.dedup();
            system.refresh_processes(ProcessesToUpdate::Some(&pids), true);
        }
        Self { system }
    }

    #[cfg(target_os = "ios")]
    pub fn of(_pids: &[u32]) -> Self {
        Self {}
    }

    #[cfg(not(target_os = "ios"))]
    pub fn identity(&self, pid: u32) -> Option<u64> {
        let process = self.system.process(Pid::from_u32(pid))?;
        Some(System::boot_time().saturating_add(process.start_time()))
    }

    #[cfg(target_os = "ios")]
    pub fn identity(&self, _pid: u32) -> Option<u64> {
        None
    }

    #[cfg(not(target_os = "ios"))]
    pub fn started_at(&self, pid: u32) -> Option<u64> {
        Some(self.system.process(Pid::from_u32(pid))?.start_time())
    }

    #[cfg(target_os = "ios")]
    pub fn started_at(&self, _pid: u32) -> Option<u64> {
        None
    }
}

pub fn process_parent(pid: u32) -> Option<(u32, String)> {
    process_parent_with_script(pid).map(|(parent, name, _)| (parent, name))
}

#[cfg(not(target_os = "ios"))]
fn process_parent_with_script(pid: u32) -> Option<(u32, String, Option<String>)> {
    crate::probe::process_scan();
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let process = system.process(Pid::from_u32(pid))?;
    let parent = process.parent()?;
    let parent_process = system.process(parent)?;
    let name = parent_process
        .exe()
        .and_then(std::path::Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| Some(parent_process.name().to_string_lossy().into_owned()))?;
    let script = parent_process
        .cmd()
        .get(1)
        .map(|argument| argument.to_string_lossy().replace('\\', "/"));
    Some((parent.as_u32(), name, script))
}

#[cfg(target_os = "ios")]
fn process_parent_with_script(_pid: u32) -> Option<(u32, String, Option<String>)> {
    None
}

fn harness_markers(
    harness: crate::model::Harness,
) -> (&'static [&'static str], &'static [&'static str]) {
    use crate::model::Harness;
    match harness {
        Harness::Codex => (&["codex"], &["@openai/codex"]),
        Harness::Pi => (&["pi"], &["pi-coding-agent"]),
        Harness::OpenCode => (&["opencode"], &["opencode-ai"]),
        Harness::Cursor => (&["cursor-agent"], &["cursor-agent/versions/"]),
        Harness::Dsh => (&["dsh"], &["@deepseek-ai/dsh", "deepseek-harness/"]),
        Harness::Agy => (&["agy", "antigravity"], &[]),
        Harness::Gemini => (&["gemini"], &["@google/gemini-cli"]),
        _ => (&["claude", "claude-code"], &["@anthropic-ai/claude-code"]),
    }
}

pub fn is_harness_process(
    harness: crate::model::Harness,
    name: &str,
    script: Option<&str>,
) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    let (names, packages) = harness_markers(harness);
    if names
        .iter()
        .any(|expected| stem == *expected || stem.starts_with(&format!("{expected}-")))
    {
        return true;
    }
    let runtime = matches!(stem, "node" | "bun" | "deno");
    runtime && script.is_some_and(|script| packages.iter().any(|package| script.contains(package)))
}

pub fn find_harness_process() -> Option<(u32, u64)> {
    find_harness_process_for(crate::model::Harness::ClaudeCode)
}

pub fn find_harness_process_for(harness: crate::model::Harness) -> Option<(u32, u64)> {
    let configured = std::env::var("AGENDAR_HARNESS_EXE").ok();
    let mut pid = std::process::id();
    for _ in 0..8 {
        let (parent, name, script) = process_parent_with_script(pid)?;
        let matches = match configured.as_deref() {
            Some(expected) => name == expected,
            None => is_harness_process(harness, &name, script.as_deref()),
        };
        if matches {
            return process_identity(parent).map(|start| (parent, start));
        }
        pid = parent;
    }
    None
}

#[cfg(test)]
mod harness_process_tests {
    use super::is_harness_process;
    use crate::model::Harness;

    #[test]
    fn harness_processes_match_on_every_platform() {
        assert!(is_harness_process(Harness::ClaudeCode, "claude", None));
        assert!(
            is_harness_process(Harness::ClaudeCode, "claude.exe", None),
            "Windows"
        );
        assert!(is_harness_process(Harness::ClaudeCode, "Claude.EXE", None));
        assert!(
            is_harness_process(
                Harness::ClaudeCode,
                "node",
                Some("/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js")
            ),
            "npm install on Linux"
        );
        assert!(
            is_harness_process(
                Harness::ClaudeCode,
                "node.exe",
                Some(
                    "C:/Users/a/AppData/Roaming/npm/node_modules/@anthropic-ai/claude-code/cli.js"
                )
            ),
            "npm install on Windows"
        );
        assert!(!is_harness_process(
            Harness::ClaudeCode,
            "node",
            Some("/srv/app.js")
        ));
        assert!(is_harness_process(Harness::Codex, "codex.exe", None));
        assert!(!is_harness_process(Harness::Codex, "claude", None));
        assert!(is_harness_process(
            Harness::Pi,
            "node",
            Some(
                "/opt/homebrew/lib/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js"
            )
        ));
    }
}

#[cfg(test)]
mod terminal_id_tests {
    use super::sanitize_terminal_id;

    #[test]
    fn terminal_ids_are_short_safe_handles() {
        assert_eq!(sanitize_terminal_id("t1f4"), Some("t1f4".to_owned()));
        assert_eq!(sanitize_terminal_id("  t7\n"), Some("t7".to_owned()));
        assert_eq!(
            sanitize_terminal_id("agendar-web_2"),
            Some("agendar-web_2".to_owned())
        );
        assert_eq!(
            sanitize_terminal_id(&"a".repeat(32)).map(|v| v.len()),
            Some(32)
        );
        for bad in [
            "", "   ", "-t7", "_t7", "t 7", "t7/../x", "mbp/t7", "t7;rm", "t\u{7}7", "$(id)",
            "t\u{e9}",
        ] {
            assert_eq!(sanitize_terminal_id(bad), None, "{bad:?}");
        }
        assert_eq!(sanitize_terminal_id(&"a".repeat(33)), None);
    }
}

#[cfg(test)]
mod operation_tests {
    use super::*;

    #[test]
    fn a_foreign_operation_round_trips_unchanged_and_ages_out_like_any_other() {
        let foreign = serde_json::json!({
            "command": "report",
            "status": "committed",
            "updated_at": "2026-01-01T00:00:00.000Z",
            "from_the_future": true
        });
        let fresh = serde_json::json!({
            "command": "report",
            "status": "committed",
            "updated_at": "2026-03-01T00:00:00.000Z",
            "from_the_future": true
        });
        let mut runtime = RuntimeState::default();
        runtime
            .operations
            .insert("s/old".to_owned(), OperationEntry::Foreign(foreign.clone()));
        runtime
            .operations
            .insert("s/new".to_owned(), OperationEntry::Foreign(fresh.clone()));

        let text = serde_json::to_string(&runtime).expect("serialize");
        let back: RuntimeState = serde_json::from_str(&text).expect("parse");
        assert_eq!(back.operations["s/old"], OperationEntry::Foreign(foreign));

        let mut pruned = back;
        pruned.prune(UtcTime::parse("2026-03-02T00:00:00.000Z").expect("now"));
        assert!(
            !pruned.operations.contains_key("s/old"),
            "older than a week"
        );
        assert_eq!(pruned.operations["s/new"], OperationEntry::Foreign(fresh));
    }
}

#[cfg(test)]
mod delivery_attempt_tests {
    use super::*;

    #[test]
    fn an_attempt_written_before_the_via_field_still_loads_and_is_rewritten_unchanged() {
        let packet = Sha256::from_bytes(b"packet");
        let old = serde_json::json!({
            "packet": packet,
            "session": "00000000000000000000000101",
            "outcome": "accepted",
            "delivered_at": "2026-11-10T17:22:25.877Z",
        });
        let attempt: DeliveryAttempt = serde_json::from_value(old.clone()).expect("old attempt");
        assert_eq!(attempt.via, None);
        assert_eq!(serde_json::to_value(&attempt).expect("json"), old);

        let mut traced = attempt;
        traced.via = Some("PostToolUse".to_owned());
        let value = serde_json::to_value(&traced).expect("json");
        assert_eq!(value["via"], "PostToolUse");
        let back: DeliveryAttempt = serde_json::from_value(value).expect("traced attempt");
        assert_eq!(back, traced);
    }
}
