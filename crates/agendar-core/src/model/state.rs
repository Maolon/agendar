use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AgendarError, Result};
use crate::model::cards::{
    CheckResult, Criterion, DecisionCard, DecisionOption, Demo, DemoKind, Disclosure, ReviewComment,
};
use crate::model::event::{
    BudgetUsage, FeatureKind, ObservedState, PolicySet, Reply, ReviewResult, RuleSet,
};
use crate::model::ids::{
    EtaRange, EventId, Harness, HostId, Mode, NodePath, ProjectSlug, RuleId, SessionId, Sha256,
    UtcTime,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyState {
    pub value: PolicySet,
    pub revision: Sha256,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleState {
    pub value: RuleSet,
    pub revision: Sha256,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Planned,
    Doing,
    Done,
    Verified,
    Dropped,
}

impl Progress {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Doing => "doing",
            Self::Done => "done",
            Self::Verified => "verified",
            Self::Dropped => "dropped",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Verified | Self::Dropped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    InReview,
    SentBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lease {
    Held,
    Stalled,
    Free,
}

pub const CLAIM_EXPIRY_S: i64 = 6 * 60 * 60;

pub const CLAIM_GRACE_MIN_S: i64 = 60 * 60;

pub const CLAIM_GRACE_FLOOR_S: i64 = 30 * 60;

pub const UNTOUCHED_AFTER_S: i64 = 14 * 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerHandoffHold {
    pub handoff_id: EventId,
    pub project: ProjectSlug,
    pub thread_id: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimState {
    pub state: Lease,
    pub since: UtcTime,
    pub last_word: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on_handoff: Option<PeerHandoffHold>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sync_lag: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionRule {
    Accepted,
    SentBack,
    Lost,
    Silent,
    ClosedAfterAccept,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Correction {
    pub rule: CorrectionRule,
    pub since: UtcTime,
    pub evidence: Vec<EventId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakenFrom {
    pub attempt: EventId,
    pub session: SessionId,
    pub at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_by: Option<EventId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeoverGrant {
    pub session: SessionId,
    pub ask: EventId,
    pub answer: EventId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Open,
    AwaitingDecision,
    AwaitingUpstream,
}

impl Gate {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::AwaitingDecision => "awaiting_decision",
            Self::AwaitingUpstream => "awaiting_upstream",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Firm,
    Assumed,
    Tainted,
}

impl Basis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Firm => "firm",
            Self::Assumed => "assumed",
            Self::Tainted => "tainted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Liveness {
    Live,
    Quiet,
    Lost,
}

impl Liveness {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Quiet => "quiet",
            Self::Lost => "lost",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionLifecycle {
    Open,
    Answered,
    Acked,
    Withdrawn,
    Defaulted,
    Amended,
}

impl DecisionLifecycle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Answered => "answered",
            Self::Acked => "acked",
            Self::Withdrawn => "withdrawn",
            Self::Defaulted => "defaulted",
            Self::Amended => "amended",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptSource {
    Human,
    Assumed,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedsKind {
    Decide,
    Rescue,
    Confirm,
    Review,
}

impl NeedsKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Decide => "decide",
            Self::Rescue => "rescue",
            Self::Confirm => "confirm",
            Self::Review => "review",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RescueAction {
    Handoff,
    Pause,
}

impl RescueAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Handoff => "handoff",
            Self::Pause => "pause",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variance {
    Rework,
    Stopped,
    NoDemo,
    Active,
    Quiet,
}

impl Variance {
    pub const fn rank(self) -> u8 {
        match self {
            Self::Rework => 0,
            Self::Stopped => 1,
            Self::NoDemo => 2,
            Self::Active => 3,
            Self::Quiet => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Pending,
    Accepted,
    SentBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Seen,
    AgentSays,
    NotProvenYet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacketKind {
    Answer,
    Pivot,
    Review,
    TimeoutDue,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GraphNodeId(String);

impl GraphNodeId {
    pub fn parse(value: &str) -> Result<Self> {
        match value.split_once(':') {
            Some(("feature", node)) => {
                NodePath::parse(node)?;
            }
            Some(("decision" | "review", id)) => {
                EventId::parse(id)?;
            }
            _ => {
                return Err(AgendarError::validation(format!(
                    "GraphNodeId must be `feature:<node>`, `decision:<id>` or `review:<id>`; got `{value}`."
                )));
            }
        }
        Ok(Self(value.to_owned()))
    }

    pub fn feature(node: &NodePath) -> Self {
        Self(format!("feature:{}", node.as_str()))
    }

    pub fn decision(ask: &EventId) -> Self {
        Self(format!("decision:{}", ask.as_str()))
    }

    pub fn review(delivery: &EventId) -> Self {
        Self(format!("review:{}", delivery.as_str()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    Feature,
    Decision,
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphNode {
    pub id: GraphNodeId,
    pub kind: GraphNodeKind,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub need_id: Option<String>,
    pub state: String,
    pub assumed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphEdge {
    pub from: GraphNodeId,
    pub to: GraphNodeId,
    pub source_event: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeRange {
    pub earliest: UtcTime,
    pub latest: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EtaState {
    pub agent_range: EtaRange,
    pub anchor: UtcTime,
    pub paused_s: u64,
    pub agent_finish: TimeRange,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub likely_finish: Option<TimeRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio_milli: Option<u32>,
    pub late_by_s: u64,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibration {
    pub harness: Harness,
    pub samples: u32,
    pub ratio_milli: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureState {
    pub node: NodePath,
    pub title: String,
    pub slice: String,
    pub demo_kind: DemoKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<UtcTime>,
    pub priority: u8,
    pub paused: bool,
    pub handoff: bool,
    pub depends_on: Vec<NodePath>,
    pub accepted_depends_on: Vec<NodePath>,
    pub complete: bool,
    pub field_sources: BTreeMap<String, EventId>,
    pub progress: Progress,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<Phase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<ClaimState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<Correction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_from: Option<TakenFrom>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub takeover_grants: Vec<TakeoverGrant>,
    pub gate: Gate,
    pub basis: Basis,
    pub liveness: Liveness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    pub assumptions: Vec<EventId>,
    pub taints: Vec<EventId>,
    pub waits_on: Vec<GraphNodeId>,
    pub unblocks: Vec<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta: Option<EtaState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_pulse: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff_event: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff_consumed_by: Option<EventId>,
    pub handoff_pending: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untouched: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dormant: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_drop: Option<OwnerDrop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_close: Option<OwnerClose>,
    #[serde(default, skip_serializing_if = "FeatureKind::is_task")]
    pub kind: FeatureKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_s: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watching_since: Option<UtcTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerClose {
    pub event: EventId,
    pub at: UtcTime,
    pub reason: crate::model::event::CloseReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<NodePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerDrop {
    pub event: EventId,
    pub at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionState {
    pub id: EventId,
    pub node: NodePath,
    pub card: DecisionCard,
    pub mode: Mode,
    pub lifecycle: DecisionLifecycle,
    pub asked_by: SessionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_receipt: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_answer: Option<EventId>,
    pub answer_history: Vec<EventId>,
    pub ack_history: Vec<EventId>,
    pub applied_sessions: Vec<SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_at: Option<UtcTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assumed_at: Option<UtcTime>,
    pub built_on: Vec<NodePath>,
    pub pending_pivot: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withdrawn_by: Option<EventId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub id: EventId,
    pub ask: EventId,
    pub node: NodePath,
    pub source: ReceiptSource,
    pub chose: DecisionOption,
    pub ruled_out: Vec<DecisionOption>,
    pub done_when: Vec<Criterion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_eta: Option<EtaRange>,
    pub created_at: UtcTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_finish: Option<TimeRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectedCriterion {
    pub criterion: Criterion,
    pub agent_result: CheckResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen_result: Option<CheckResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation: Option<EventId>,
    pub observation_history: Vec<EventId>,
    pub observation_frontier: Vec<EventId>,
    pub provenance: Provenance,
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryState {
    pub id: EventId,
    pub node: NodePath,
    pub attempt: EventId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<EventId>,
    pub name: String,
    pub demos: Vec<Demo>,
    pub criteria: Vec<ProjectedCriterion>,
    pub disclosure: Disclosure,
    pub review: ReviewStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_event: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<EventId>,
    pub review_history: Vec<EventId>,
    pub review_frontier: Vec<EventId>,
    pub review_conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_back: Option<SentBackNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SentBackNote {
    pub review: EventId,
    pub at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionState {
    pub id: SessionId,
    pub host: HostId,
    pub harness: Harness,
    pub last_event: EventId,
    pub last_event_ts: UtcTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_node: Option<NodePath>,
    pub liveness: Liveness,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost_event: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued_by: Option<SessionId>,
    pub stalled_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SessionId>,
    #[serde(default, skip_serializing_if = "SessionRole::is_solo")]
    pub role: SessionRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    Orchestrator,
    Worker,
    #[default]
    Solo,
}

impl SessionRole {
    pub fn is_solo(&self) -> bool {
        *self == Self::Solo
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsYouItem {
    pub id: String,
    pub kind: NeedsKind,
    pub project: ProjectSlug,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    pub source: EventId,
    pub question: String,
    pub since: UtcTime,
    pub stalled_agents: u32,
    pub waiting_minutes: u64,
    pub weight_x2: u8,
    pub score_x2: u64,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_msg: Option<crate::model::Msg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_msg: Option<crate::model::Msg>,
    pub unblocks: Vec<NodePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_step: Option<ClosedStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<UtcTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosedStep {
    pub since: UtcTime,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
}

pub const MOOT_FOLD_S: i64 = 24 * 60 * 60;

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSummary {
    pub slug: ProjectSlug,
    pub title: String,
    pub brief: String,
    pub goal: String,
    pub glyph: String,
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<crate::model::BlobRef>,
    pub variance: Variance,
    pub active_agents: u32,
    pub stalled_agents: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub stopped_steps: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub stale_steps: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub watching_count: u32,
    pub needs_count: u32,
    pub feature_counts: BTreeMap<Progress, u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_demo: Option<UtcTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_event: Option<UtcTime>,
    pub host_as_of: BTreeMap<HostId, UtcTime>,
    pub budget: BudgetUsage,
    pub calibration: Vec<Calibration>,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub mail_open: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub mail_unacked: usize,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub mail_unread_replies: usize,
}

fn is_zero_usize(value: &usize) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resources: super::Resources,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub points: BTreeMap<EventId, super::PointState>,
    pub summary: ProjectSummary,
    pub features: BTreeMap<NodePath, FeatureState>,
    pub decisions: BTreeMap<EventId, DecisionState>,
    pub receipts: BTreeMap<EventId, Receipt>,
    pub deliveries: BTreeMap<EventId, DeliveryState>,
    pub rules: Vec<RuleState>,
    pub policy: PolicyState,
    pub sessions: BTreeMap<SessionId, SessionState>,
    pub needs_you: Vec<NeedsYouItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<ReportState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observed_agents: Vec<ObservedAgent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mail: BTreeMap<EventId, crate::model::mail::MailThreadState>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub mail_deleted: BTreeSet<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mail_tags: Vec<crate::model::mail::ProjectMailTag>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mail_tag_aliases: BTreeMap<String, String>,
    #[serde(
        default,
        skip_serializing_if = "crate::model::wake::ProjectWakeState::is_empty"
    )]
    pub wake: crate::model::wake::ProjectWakeState,
}

pub const OBSERVED_TTL_MS: i64 = 30 * 60 * 1000;

pub const OBSERVED_IDLE_WAITING_TTL_MS: i64 = 5 * 60 * 1000;

pub const fn observed_ttl_ms(state: ObservedState, bound: bool) -> i64 {
    if matches!(state, ObservedState::Waiting) && !bound {
        OBSERVED_IDLE_WAITING_TTL_MS
    } else {
        OBSERVED_TTL_MS
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedAgent {
    pub host: HostId,
    pub observer_key: String,
    pub harness: Harness,
    pub state: ObservedState,
    pub since: UtcTime,
    pub updated_at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

pub const MAX_REPORTS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportState {
    pub id: EventId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    pub title: String,
    pub summary: String,
    pub report: crate::model::BlobRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<crate::model::ReportKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<crate::model::Domain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<crate::model::ReportAsset>,
    pub ts: UtcTime,
    pub session: SessionId,
    pub harness: Harness,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSlug>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<EventId>,
    pub message: String,
}

impl Diagnostic {
    pub fn new(
        id: impl Into<String>,
        code: impl Into<String>,
        project: Option<ProjectSlug>,
        event: Option<EventId>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            code: Some(code.into()),
            project,
            event,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub projects: BTreeMap<ProjectSlug, ProjectState>,
    pub diagnostics: Vec<Diagnostic>,
    pub event_set_digest: Sha256,
    pub evaluated_at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboxPacket {
    pub id: Sha256,
    pub project: ProjectSlug,
    pub node: NodePath,
    pub kind: PacketKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<EventId>,
    pub source: EventId,
    pub redo: Vec<NodePath>,
    pub created_at: UtcTime,
}

impl InboxPacket {
    pub fn compute_id(
        kind: PacketKind,
        project: &ProjectSlug,
        node: &NodePath,
        source: &EventId,
        redo: &[NodePath],
    ) -> Sha256 {
        let value = serde_json::json!({
            "kind": kind,
            "project": project,
            "node": node,
            "source": source,
            "redo": redo,
        });
        Sha256::from_bytes(canonical_json(&value).as_bytes())
    }

    pub fn pivot_text(&self) -> Option<String> {
        if self.kind != PacketKind::Pivot {
            return None;
        }
        let redo: Vec<&str> = self.redo.iter().map(NodePath::as_str).collect();
        let mut text =
            String::from("Pivot: this decision was answered differently from the assumption.");
        if let Some(answer) = &self.answer {
            text.push_str(" New receipt ");
            text.push_str(answer.as_str());
            text.push('.');
        }
        if let Some(receipt) = &self.receipt {
            text.push_str(" Chosen option: ");
            text.push_str(&receipt.chose.label);
            text.push('.');
        }
        if redo.is_empty() {
            text.push_str(" No feature is marked for redo.");
        } else {
            text.push_str(" Redo (restart each with this answer in your basis): ");
            text.push_str(&redo.join(", "));
            text.push('.');
        }
        Some(text)
    }
}

pub fn canonical_json(value: &Value) -> String {
    let mut output = String::new();
    write_canonical(value, &mut output);
    output
}

fn write_canonical(value: &Value, output: &mut String) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(boolean) => output.push_str(if *boolean { "true" } else { "false" }),
        Value::Number(number) => output.push_str(&number.to_string()),
        Value::String(string) => {
            output.push_str(
                &serde_json::to_string(string).expect("serializing a string cannot fail"),
            );
        }
        Value::Array(items) => {
            output.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_canonical(item, output);
            }
            output.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            output.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output
                    .push_str(&serde_json::to_string(key).expect("serializing a key cannot fail"));
                output.push(':');
                if let Some(item) = map.get(key) {
                    write_canonical(item, output);
                }
            }
            output.push('}');
        }
    }
}

fn revision(parts: &[&str]) -> Sha256 {
    let value = Value::Array(
        parts
            .iter()
            .map(|part| Value::String((*part).to_owned()))
            .collect(),
    );
    Sha256::from_bytes(canonical_json(&value).as_bytes())
}

pub fn policy_revision(project: &ProjectSlug, source: Option<&EventId>) -> Sha256 {
    let source = source.map_or("absent", EventId::as_str);
    revision(&["policy", project.as_str(), source])
}

pub fn rule_revision(project: &ProjectSlug, rule_id: &RuleId, source: Option<&EventId>) -> Sha256 {
    let source = source.map_or("absent", EventId::as_str);
    revision(&["rule", project.as_str(), rule_id.as_str(), source])
}

pub const FEATURE_FIELDS: [&str; 12] = [
    "title",
    "slice",
    "demo_kind",
    "milestone",
    "deadline",
    "priority",
    "paused",
    "handoff",
    "depends_on",
    "kind",
    "watch_for",
    "heartbeat_s",
];

pub fn feature_field_revision(
    project: &ProjectSlug,
    node: &NodePath,
    field: &str,
    source: Option<&EventId>,
) -> Sha256 {
    let source = source.map_or("absent", EventId::as_str);
    revision(&["field", project.as_str(), node.as_str(), field, source])
}

pub fn graph_revision(project: &ProjectSlug, node: &NodePath, source: Option<&EventId>) -> Sha256 {
    let source = source.map_or("absent", EventId::as_str);
    revision(&["graph", project.as_str(), node.as_str(), source])
}

pub fn project_field_revision(
    project: &ProjectSlug,
    field: &str,
    value: &serde_json::Value,
) -> Sha256 {
    let value = canonical_json(value);
    revision(&["project_field", project.as_str(), field, &value])
}

pub fn feature_field_revisions(
    project: &ProjectSlug,
    feature: &FeatureState,
) -> BTreeMap<String, Sha256> {
    FEATURE_FIELDS
        .iter()
        .map(|field| {
            let source = feature.field_sources.get(*field);
            (
                (*field).to_owned(),
                feature_field_revision(project, &feature.node, field, source),
            )
        })
        .collect()
}

pub fn project_field_revisions(
    project: &ProjectSlug,
    summary: &ProjectSummary,
) -> BTreeMap<String, Sha256> {
    let values: [(&str, serde_json::Value); 5] = [
        ("title", Value::String(summary.title.clone())),
        ("brief", Value::String(summary.brief.clone())),
        ("goal", Value::String(summary.goal.clone())),
        ("glyph", Value::String(summary.glyph.clone())),
        ("archived", Value::Bool(summary.archived)),
    ];
    values
        .into_iter()
        .map(|(field, value)| {
            (
                field.to_owned(),
                project_field_revision(project, field, &value),
            )
        })
        .collect()
}
