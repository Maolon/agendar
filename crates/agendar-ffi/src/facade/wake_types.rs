#![forbid(unsafe_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WakeStatus {
    Requested,
    Claimed,
    Started,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeProfile {
    pub id: String,
    pub label: String,
    pub harness: String,
    pub auto_wake_threads: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeHost {
    pub host: String,
    pub profiles: Vec<WakeProfile>,
    pub primary: bool,
    pub is_this_device: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeRequest {
    pub id: String,
    pub thread_id: Option<String>,
    pub target_host: Option<String>,
    pub profile: Option<String>,
    pub status: WakeStatus,
    pub host: Option<String>,
    pub detail: Option<String>,
    pub automatic: bool,
    pub requested_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WakeState {
    pub hosts: Vec<WakeHost>,
    pub latest: Option<WakeRequest>,
    pub agent_live: bool,
}
