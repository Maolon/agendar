#![forbid(unsafe_code)]

use super::{
    ActivityRow, Attachment, DeliveryRow, EtaWindow, PointRow, ReportAsset, ReviewState, StepRow,
    TimeWindow,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClaimHold {
    Held,
    Stalled,
    Free,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepEndKind {
    Dropped,
    Completed,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepEnd {
    pub kind: StepEndKind,
    pub at: String,
    pub note: Option<String>,
    pub superseded_by: Option<String>,
    pub superseded_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepEta {
    pub claimed: EtaWindow,
    pub claimed_finish: TimeWindow,
    pub likely_finish: Option<TimeWindow>,
    pub ratio_milli: Option<u32>,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceImage {
    pub file: Attachment,
    pub alt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineEntry {
    pub id: String,
    pub row: ActivityRow,
    pub body: Option<String>,
    pub images: Vec<EvidenceImage>,
    pub report_id: Option<String>,
    pub ask_id: Option<String>,
    pub current: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecisionStanding {
    Open,
    Answered,
    Applied,
    Defaulted,
    Withdrawn,
    Replaced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionRow {
    pub ask_id: String,
    pub node: String,
    pub step_title: String,
    pub question: String,
    pub standing: DecisionStanding,
    pub chose: Option<String>,
    pub asked_at: String,
    pub answered_at: Option<String>,
    pub need_id: Option<String>,
    pub assumed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportRow {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub kind: Option<String>,
    pub domain: Option<String>,
    pub node: Option<String>,
    pub step_title: Option<String>,
    pub at: String,
    pub harness: String,
    pub session: String,
    pub file: Attachment,
    pub assets: Vec<ReportAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadLink {
    pub id: String,
    pub title: String,
    pub open: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentRole {
    Orchestrator,
    Worker,
    Solo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentPresence {
    Live,
    Quiet,
    Lost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentWork {
    Moving,
    NeedsYou,
    SentBack,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsageWindow {
    pub new_tokens: u64,
    pub cache_read: u64,
    pub requests: u64,
    pub price_micros: Option<u64>,
    pub price_partial: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelUsage {
    pub harness: String,
    pub model: String,
    pub usage: UsageWindow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCard {
    pub session: String,
    pub harness: String,
    pub host: String,
    pub this_host: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub role: AgentRole,
    pub presence: AgentPresence,
    pub work: AgentWork,
    pub since: String,
    pub last_event: String,
    pub node: Option<String>,
    pub step_title: Option<String>,
    pub parent: Option<String>,
    pub children: Vec<String>,
    pub steps_open: u32,
    pub steps_done: u32,
    pub week: Option<UsageWindow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepDetail {
    pub project: String,
    pub project_title: String,
    pub row: StepRow,
    pub slice: String,
    pub demo_kind: String,
    pub hold: Option<ClaimHold>,
    pub sync_lag: bool,
    pub started_at: Option<String>,
    pub eta: Option<StepEta>,
    pub end: Option<StepEnd>,
    pub agent: Option<AgentCard>,
    pub depends_on: Vec<StepRow>,
    pub unblocks: Vec<StepRow>,
    pub timeline: Vec<TimelineEntry>,
    pub timeline_total: u32,
    pub deliveries: Vec<DeliveryRow>,
    pub decisions: Vec<DecisionRow>,
    pub reports: Vec<ReportRow>,
    pub points: Vec<PointRow>,
    pub threads: Vec<ThreadLink>,
    pub can_complete: bool,
    pub can_drop: bool,
    pub can_supersede: bool,
    pub can_reopen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDetail {
    pub project: String,
    pub project_title: String,
    pub card: AgentCard,
    pub parent: Option<AgentCard>,
    pub children: Vec<AgentCard>,
    pub day: Option<UsageWindow>,
    pub month: Option<UsageWindow>,
    pub models: Vec<ModelUsage>,
    pub steps: Vec<StepRow>,
    pub decisions: Vec<DecisionRow>,
    pub timeline: Vec<TimelineEntry>,
    pub timeline_total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayCount {
    pub day: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRow {
    pub id: String,
    pub text: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDetail {
    pub slug: String,
    pub agents: Vec<AgentCard>,
    pub decisions: Vec<DecisionRow>,
    pub reports: Vec<ReportRow>,
    pub rules: Vec<RuleRow>,
    pub daily_finished: Vec<DayCount>,
    pub accepted: u32,
    pub sent_back: u32,
    pub median_wait_ms: Option<u64>,
    pub day: Option<UsageWindow>,
    pub week: Option<UsageWindow>,
    pub month: Option<UsageWindow>,
    pub models: Vec<ModelUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceChangeRow {
    pub id: String,
    pub at: String,
    pub by_owner: bool,
    pub kind: String,
    pub reason: String,
    pub amount: Option<u64>,
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRow {
    pub project: String,
    pub project_title: String,
    pub meter: String,
    pub label: String,
    pub unit: String,
    pub window: String,
    pub mode: String,
    pub session: Option<String>,
    pub limit: Option<u64>,
    pub planned: Option<u64>,
    pub actual: Option<u64>,
    pub remaining: Option<u64>,
    pub read_at: Option<String>,
    pub resets_at: Option<String>,
    pub source: Option<String>,
    pub confidence: Option<String>,
    pub stale: bool,
    pub overallocated: bool,
    pub conflicts: u32,
    pub history: Vec<ResourceChangeRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SearchKind {
    Need,
    Project,
    Step,
    Thread,
    Decision,
    Report,
    Delivery,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub kind: SearchKind,
    pub id: String,
    pub project: String,
    pub project_title: String,
    pub title: String,
    pub excerpt: Option<String>,
    pub node: Option<String>,
    pub at: Option<String>,
    pub open: bool,
    pub step: Option<StepRow>,
    pub review: Option<ReviewState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepCommand {
    Complete,
    Supersede,
    Drop,
    Reopen,
}
