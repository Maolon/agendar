use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::ids::{EventId, Harness, HostId, ProjectSlug, SessionId, UtcTime};

pub const MAX_WAKE_PROFILES: usize = 16;
pub const MAX_WAKE_PROJECTS: usize = 64;
pub const MAX_WAKE_PROFILE_ID: usize = 32;
pub const MAX_WAKE_LABEL: usize = 48;
pub const MAX_WAKE_REASON: usize = 64;
pub const MAX_WAKE_REQUESTS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeProfileSummary {
    pub id: String,
    pub label: String,
    pub harness: Harness,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_wake_threads: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostWakeReady {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<WakeProfileSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectSlug>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub primary_projects: Vec<ProjectSlug>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WakeTrigger {
    Manual,
    Thread { thread_id: EventId },
}

impl WakeTrigger {
    pub const fn thread(&self) -> Option<&EventId> {
        match self {
            Self::Manual => None,
            Self::Thread { thread_id } => Some(thread_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeRequested {
    pub trigger: WakeTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<HostId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum WakeOutcome {
    Claimed,
    Started {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
        profile: String,
    },
    Skipped {
        reason: String,
    },
    Failed {
        reason: String,
    },
}

impl WakeOutcome {
    pub const fn status(&self) -> WakeStatus {
        match self {
            Self::Claimed => WakeStatus::Claimed,
            Self::Started { .. } => WakeStatus::Started,
            Self::Skipped { .. } => WakeStatus::Skipped,
            Self::Failed { .. } => WakeStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeLifecycle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<EventId>,
    pub trigger: WakeTrigger,
    pub outcome: WakeOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeStatus {
    Requested,
    Claimed,
    Started,
    Skipped,
    Failed,
}

impl WakeStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Claimed => "claimed",
            Self::Started => "started",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }

    pub const fn is_final(self) -> bool {
        matches!(self, Self::Started | Self::Skipped | Self::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectWakeHost {
    pub host: HostId,
    pub profiles: Vec<WakeProfileSummary>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
    pub updated_at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeRequestState {
    pub id: EventId,
    pub trigger: WakeTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<HostId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub status: WakeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    pub requested_at: UtcTime,
    pub updated_at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectWakeState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<ProjectWakeHost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<Box<WakeRequestState>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requests: BTreeMap<EventId, WakeRequestState>,
}

impl ProjectWakeState {
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty() && self.latest.is_none() && self.requests.is_empty()
    }

    pub fn host(&self, host: &HostId) -> Option<&ProjectWakeHost> {
        self.hosts.iter().find(|entry| &entry.host == host)
    }

    pub fn designated_host(&self, profile: Option<&str>) -> Option<&HostId> {
        let offers = |entry: &&ProjectWakeHost| {
            profile.is_none_or(|wanted| entry.profiles.iter().any(|p| p.id == wanted))
        };
        let mut candidates: Vec<&ProjectWakeHost> = self.hosts.iter().filter(offers).collect();
        candidates.sort_by(|left, right| left.host.cmp(&right.host));
        candidates
            .iter()
            .find(|entry| entry.primary)
            .or_else(|| candidates.first())
            .map(|entry| &entry.host)
    }

    pub fn handler_for<'a>(&'a self, request: &'a WakeRequestState) -> Option<&'a HostId> {
        match &request.target_host {
            Some(host) => Some(host),
            None => self.designated_host(request.profile.as_deref()),
        }
    }

    pub fn auto_host(&self) -> Option<&HostId> {
        let mut primaries: Vec<&ProjectWakeHost> = self
            .hosts
            .iter()
            .filter(|entry| entry.primary && entry.profiles.iter().any(|p| p.auto_wake_threads))
            .collect();
        primaries.sort_by(|left, right| left.host.cmp(&right.host));
        primaries.first().map(|entry| &entry.host)
    }
}

pub fn is_wake_profile_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    id.len() <= MAX_WAKE_PROFILE_ID
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

pub fn is_wake_label(label: &str) -> bool {
    !label.is_empty()
        && label == label.trim()
        && label.chars().count() <= MAX_WAKE_LABEL
        && !label.chars().any(char::is_control)
        && !label.contains(['/', '\\', '`', '$', ';', '|', '&', '<', '>', '"'])
        && !label.contains("..")
}

pub fn is_wake_reason(reason: &str) -> bool {
    !reason.is_empty()
        && reason.len() <= MAX_WAKE_REASON
        && reason.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.')
        })
}
