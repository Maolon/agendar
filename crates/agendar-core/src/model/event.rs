use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::error::{AgendarError, Result};
use crate::model::cards::{
    CheckResult, Criterion, CriterionResult, DecisionCard, Demo, DemoKind, Disclosure,
    ObservationMethod, ReviewComment, ReviewVerdict,
};
use crate::model::handoff::MailHandoffEvent;
use crate::model::ids::{
    BlobRef, CriterionId, Domain, EtaRange, EventId, Harness, HostId, Mode, NodePath, OptionId,
    ProjectSlug, ReportKind, Reversibility, RuleId, SessionId, Sha256, UtcTime, WriterId,
    WriterRole,
};
use crate::model::mail::{
    MailArchived, MailDeleted, MailEdited, MailPosted, MailReacted, MailRead, MailStatusChanged,
    MailTagMerged, MailTagged,
};
use crate::model::wake::{HostWakeReady, WakeLifecycle, WakeRequested};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePath {
    pub project: ProjectSlug,
    pub writer: WriterId,
    pub segment: u32,
    pub relative_path: String,
}

impl SourcePath {
    pub fn from_relative_path(path: &str) -> Result<Self> {
        if path.is_empty() {
            return Err(source_error("Source path must not be blank."));
        }
        if path.starts_with('/') || path.contains('\\') || path.contains('\0') {
            return Err(source_error(
                "Source path must be a relative slash-separated path.",
            ));
        }
        if path.chars().any(char::is_control) {
            return Err(source_error(
                "Source path must not contain control characters.",
            ));
        }
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() != 4 {
            return Err(source_error(
                "Source path must be `projects/<slug>/<host>/<writer-file>`.",
            ));
        }
        if parts[0] != "projects" {
            return Err(source_error("Source path must start with `projects/`."));
        }
        if parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(source_error(
                "Source path must not contain empty, `.` or `..` segments.",
            ));
        }
        let project = ProjectSlug::parse(parts[1])?;
        let host = HostId::parse(parts[2])?;
        let (role, segment) = parse_writer_file(parts[3])?;
        Ok(Self {
            project,
            writer: WriterId::new(host, role),
            segment,
            relative_path: path.to_owned(),
        })
    }
}

fn source_error(message: &str) -> AgendarError {
    AgendarError::validation_at("/source", "invalid_source_path", message)
}

fn parse_writer_file(filename: &str) -> Result<(WriterRole, u32)> {
    let Some(stem) = filename.strip_suffix(".jsonl") else {
        return Err(source_error(
            "Writer file must end with the exact `.jsonl` suffix.",
        ));
    };
    if stem.is_empty() {
        return Err(source_error("Writer file stem must not be blank."));
    }
    let (base, segment) = match stem.rsplit_once('.') {
        Some((base, suffix)) => {
            if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(source_error(
                    "Writer segment suffix must be decimal digits.",
                ));
            }
            if suffix.len() > 1 && suffix.starts_with('0') {
                return Err(source_error(
                    "Writer segment suffix must not have leading zeros.",
                ));
            }
            let segment = suffix
                .parse::<u32>()
                .map_err(|_| source_error("Writer segment suffix is too large."))?;
            if segment < 2 {
                return Err(source_error(
                    "Writer segment suffix must be >= 2; the base file is segment 1.",
                ));
            }
            (base, segment)
        }
        None => (stem, 1),
    };
    if base.is_empty() {
        return Err(source_error("Writer file base name must not be blank."));
    }
    let role = if base == "operator" {
        WriterRole::Operator
    } else if base == "steward" {
        WriterRole::Steward
    } else if let Some(session) = base.strip_prefix("s-") {
        WriterRole::Agent(SessionId::parse(session)?)
    } else {
        return Err(source_error(
            "Writer file must be `operator.jsonl`, `steward.jsonl` or `s-<SessionId>.jsonl`.",
        ));
    };
    Ok((role, segment))
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causes: Vec<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub basis: Vec<EventId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Event {
    pub v: u8,
    pub id: EventId,
    pub seq: u64,
    pub writer: WriterId,
    pub ts: UtcTime,
    pub project: ProjectSlug,
    pub refs: Refs,
    #[serde(flatten)]
    pub payload: EventPayload,
}

impl Event {
    pub fn kind(&self) -> &'static str {
        self.payload.kind()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
#[allow(clippy::large_enum_variant)]
pub enum EventPayload {
    #[serde(rename = "project.declared")]
    ProjectDeclared(ProjectDeclared),
    #[serde(rename = "plan.feature")]
    PlanFeature(PlanFeature),
    #[serde(rename = "plan.dropped")]
    PlanDropped(PlanDropped),
    #[serde(rename = "plan.closed")]
    PlanClosed(PlanClosed),
    #[serde(rename = "plan.reopened")]
    PlanReopened(PlanReopened),
    #[serde(rename = "need.snoozed")]
    NeedSnoozed(NeedSnoozed),
    #[serde(rename = "work.progress")]
    WorkProgress(WorkProgress),
    #[serde(rename = "pulse")]
    Pulse(Pulse),
    #[serde(rename = "resource.changed")]
    Resource(super::ResourceEvent),
    #[serde(rename = "decision.point")]
    Point(super::PointEvent),
    #[serde(rename = "decision.ask")]
    DecisionAsk(DecisionAsk),
    #[serde(rename = "decision.assumed")]
    DecisionAssumed(DecisionChoice),
    #[serde(rename = "decision.auto")]
    DecisionAuto(DecisionChoice),
    #[serde(rename = "decision.withdrawn")]
    DecisionWithdrawn(DecisionWithdrawn),
    #[serde(rename = "decision.answer")]
    DecisionAnswer(DecisionAnswer),
    #[serde(rename = "decision.ack")]
    DecisionAck(DecisionAck),
    #[serde(rename = "delivery")]
    Delivery(Delivery),
    #[serde(rename = "evidence.observed")]
    EvidenceObserved(EvidenceObserved),
    #[serde(rename = "review.result")]
    ReviewResult(ReviewResult),
    #[serde(rename = "rule.set")]
    RuleSet(RuleSet),
    #[serde(rename = "policy.set")]
    PolicySet(PolicySet),
    #[serde(rename = "session.lost")]
    SessionLost(SessionLost),
    #[serde(rename = "session.continued")]
    SessionContinued(SessionContinued),
    #[serde(rename = "session.linked")]
    SessionLinked(SessionLinked),
    #[serde(rename = "delivered")]
    Delivered(Delivered),
    #[serde(rename = "report.published")]
    ReportPublished(ReportPublished),
    #[serde(rename = "session.observed")]
    SessionObserved(SessionObserved),
    #[serde(rename = "usage.reported")]
    UsageReported(crate::model::usage::UsageReported),
    #[serde(rename = "usage.by_session")]
    UsageBySession(crate::model::usage::UsageBySession),
    #[serde(rename = "mail.posted")]
    MailPosted(MailPosted),
    #[serde(rename = "mail.edited")]
    MailEdited(MailEdited),
    #[serde(rename = "mail.reacted")]
    MailReacted(MailReacted),
    #[serde(rename = "mail.status")]
    MailStatusChanged(MailStatusChanged),
    #[serde(rename = "mail.read")]
    MailRead(MailRead),
    #[serde(rename = "mail.archived")]
    MailArchived(MailArchived),
    #[serde(rename = "mail.deleted")]
    MailDeleted(MailDeleted),
    #[serde(rename = "mail.tagged")]
    MailTagged(MailTagged),
    #[serde(rename = "mail.tag_merged")]
    MailTagMerged(MailTagMerged),
    #[serde(rename = "mail.handoff")]
    MailHandoff(MailHandoffEvent),
    #[serde(rename = "host.wake_ready")]
    HostWakeReady(HostWakeReady),
    #[serde(rename = "wake.requested")]
    WakeRequested(WakeRequested),
    #[serde(rename = "wake.lifecycle")]
    WakeLifecycle(WakeLifecycle),
}

impl EventPayload {
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::ProjectDeclared(_) => "project.declared",
            Self::PlanFeature(_) => "plan.feature",
            Self::PlanDropped(_) => "plan.dropped",
            Self::PlanClosed(_) => "plan.closed",
            Self::PlanReopened(_) => "plan.reopened",
            Self::NeedSnoozed(_) => "need.snoozed",
            Self::WorkProgress(_) => "work.progress",
            Self::Resource(_) => "resource.changed",
            Self::Point(_) => "decision.point",
            Self::Pulse(_) => "pulse",
            Self::DecisionAsk(_) => "decision.ask",
            Self::DecisionAssumed(_) => "decision.assumed",
            Self::DecisionAuto(_) => "decision.auto",
            Self::DecisionWithdrawn(_) => "decision.withdrawn",
            Self::DecisionAnswer(_) => "decision.answer",
            Self::DecisionAck(_) => "decision.ack",
            Self::Delivery(_) => "delivery",
            Self::EvidenceObserved(_) => "evidence.observed",
            Self::ReviewResult(_) => "review.result",
            Self::RuleSet(_) => "rule.set",
            Self::PolicySet(_) => "policy.set",
            Self::SessionLost(_) => "session.lost",
            Self::SessionContinued(_) => "session.continued",
            Self::SessionLinked(_) => "session.linked",
            Self::Delivered(_) => "delivered",
            Self::ReportPublished(_) => "report.published",
            Self::SessionObserved(_) => "session.observed",
            Self::UsageReported(_) => "usage.reported",
            Self::UsageBySession(_) => "usage.by_session",
            Self::MailPosted(_) => "mail.posted",
            Self::MailEdited(_) => "mail.edited",
            Self::MailReacted(_) => "mail.reacted",
            Self::MailStatusChanged(_) => "mail.status",
            Self::MailRead(_) => "mail.read",
            Self::MailArchived(_) => "mail.archived",
            Self::MailDeleted(_) => "mail.deleted",
            Self::MailTagged(_) => "mail.tagged",
            Self::MailTagMerged(_) => "mail.tag_merged",
            Self::MailHandoff(_) => "mail.handoff",
            Self::HostWakeReady(_) => "host.wake_ready",
            Self::WakeRequested(_) => "wake.requested",
            Self::WakeLifecycle(_) => "wake.lifecycle",
        }
    }

    pub fn agent(&self) -> Option<&Agent> {
        match self {
            Self::ProjectDeclared(body) => body.agent.as_ref(),
            Self::PlanFeature(body) => body.agent.as_ref(),
            Self::WorkProgress(body) => Some(&body.agent),
            Self::Resource(body) => body.agent.as_ref(),
            Self::Point(body) => body.agent.as_ref(),
            Self::Pulse(body) => Some(&body.agent),
            Self::DecisionAsk(body) => Some(&body.agent),
            Self::DecisionAssumed(body) | Self::DecisionAuto(body) => Some(&body.agent),
            Self::DecisionWithdrawn(body) => Some(&body.agent),
            Self::DecisionAck(body) => Some(&body.agent),
            Self::Delivery(body) => Some(&body.agent),
            Self::ReportPublished(body) => Some(&body.agent),
            Self::SessionLinked(body) => Some(&body.agent),
            Self::MailPosted(body) => body.author.agent(),
            Self::MailEdited(body) => body.author.agent(),
            Self::MailReacted(body) => body.actor.agent(),
            Self::MailStatusChanged(body) => body.actor.agent(),
            Self::MailTagged(body) => body.actor.agent(),
            Self::MailTagMerged(body) => body.actor.agent(),
            Self::MailHandoff(body) => body.actor.agent(),
            Self::PlanDropped(_)
            | Self::PlanClosed(_)
            | Self::PlanReopened(_)
            | Self::NeedSnoozed(_)
            | Self::MailRead(_)
            | Self::MailArchived(_)
            | Self::MailDeleted(_)
            | Self::DecisionAnswer(_)
            | Self::EvidenceObserved(_)
            | Self::ReviewResult(_)
            | Self::RuleSet(_)
            | Self::PolicySet(_)
            | Self::SessionLost(_)
            | Self::SessionContinued(_)
            | Self::SessionObserved(_)
            | Self::UsageReported(_)
            | Self::UsageBySession(_)
            | Self::HostWakeReady(_)
            | Self::WakeRequested(_)
            | Self::WakeLifecycle(_)
            | Self::Delivered(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub session: SessionId,
    pub harness: Harness,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectDeclared {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<BlobRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DeadlineUpdate {
    Set { value: UtcTime },
    Clear,
}

impl<'de> Deserialize<'de> for DeadlineUpdate {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let Some(map) = value.as_object() else {
            return Err(serde::de::Error::custom("deadline must be an object"));
        };
        let Some(op) = map.get("op").and_then(Value::as_str) else {
            return Err(serde::de::Error::custom("deadline.op must be a string"));
        };
        match op {
            "set" => {
                if map.len() != 2 || !map.contains_key("value") {
                    return Err(serde::de::Error::custom(
                        "deadline set must contain exactly `op` and `value`",
                    ));
                }
                let value = serde_json::from_value(map["value"].clone())
                    .map_err(serde::de::Error::custom)?;
                Ok(Self::Set { value })
            }
            "clear" => {
                if map.len() != 1 {
                    return Err(serde::de::Error::custom(
                        "deadline clear must contain exactly `op`",
                    ));
                }
                Ok(Self::Clear)
            }
            _ => Err(serde::de::Error::custom("unknown deadline op")),
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FeatureKind {
    #[default]
    Task,
    Watch,
}

impl FeatureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Watch => "watch",
        }
    }

    pub const fn is_watch(self) -> bool {
        matches!(self, Self::Watch)
    }

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub const fn is_task(&self) -> bool {
        matches!(self, Self::Task)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanFeature {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<NodePath>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub demo_kind: Option<DemoKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<DeadlineUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handoff: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<FeatureKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat_s: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDropped {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseReason {
    Completed,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanClosed {
    pub reason: CloseReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<NodePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanReopened {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedSnoozed {
    pub need: String,
    pub revision: Sha256,
    pub until: UtcTime,
}

pub const MAX_SNOOZE_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

pub const MAX_NEED_ID_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStatus {
    Started,
    Done,
    Verified,
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkProgress {
    pub agent: Agent,
    pub status: WorkStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta: Option<EtaRange>,
    pub evidence: Vec<CriterionResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pulse {
    pub agent: Agent,
    pub message: String,
    pub boundary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eta: Option<EtaRange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<PulseEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PulseEvidence {
    Check {
        label: String,
        passed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    Ref {
        ref_kind: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Snippet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        text: String,
    },
    Image {
        blob: BlobRef,
        alt: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAsk {
    pub agent: Agent,
    pub card: DecisionCard,
    pub policy: PolicyEvaluation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceReason {
    Policy,
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionChoice {
    pub agent: Agent,
    pub option: OptionId,
    pub reason: ChoiceReason,
    pub policy: PolicyEvaluation,
}

pub const MAX_REPORT_ASSETS: usize = 12;
pub const MAX_REPORT_ASSET_NAME: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportAsset {
    pub name: String,
    pub blob: BlobRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<BlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportPublished {
    pub agent: Agent,
    pub title: String,
    pub summary: String,
    pub report: BlobRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ReportKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<Domain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<ReportAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionWithdrawn {
    pub agent: Agent,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAnswer {
    pub option: OptionId,
    pub done_when: Vec<Criterion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_eta: Option<EtaRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAck {
    pub agent: Agent,
    pub applied_option: OptionId,
    pub restarted: Vec<NodePath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub agent: Agent,
    pub name: String,
    pub demos: Vec<Demo>,
    pub criteria: Vec<CriterionResult>,
    pub disclosure: Disclosure,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<u8>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceObserved {
    pub criterion: CriterionId,
    pub method: ObservationMethod,
    pub started_at: UtcTime,
    pub finished_at: UtcTime,
    pub result: CheckResult,
    pub digest: Sha256,
    pub output: BlobRef,
    pub approval_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewResult {
    pub verdict: ReviewVerdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_rule: Option<RuleSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSet {
    pub rule_id: RuleId,
    pub text: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Balanced,
    Strict,
    Autopilot,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyCells {
    pub easy_local: Mode,
    pub easy_wide: Mode,
    pub costly_local: Mode,
    pub costly_wide: Mode,
    pub irreversible_local: Mode,
    pub irreversible_wide: Mode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub max_speculative_features: u32,
    pub max_pending_slices: u32,
    pub max_demo_gap_s: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicySet {
    pub preset: Preset,
    pub cells: PolicyCells,
    pub domain_floor: BTreeMap<Domain, Mode>,
    pub budget: Budget,
    pub require_human_review: bool,
    pub allow_timeouts: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LostReason {
    Exited,
    PidReused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionLost {
    pub session: SessionId,
    pub process_start: u64,
    pub reason: LostReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionContinued {
    pub session: SessionId,
    pub previous: SessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionLinked {
    pub agent: Agent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

pub const MAX_EFFORT_CHARS: usize = 16;

pub fn is_effort_label(effort: &str) -> bool {
    !effort.is_empty()
        && effort.len() <= MAX_EFFORT_CHARS
        && effort.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedState {
    Working,
    Waiting,
    Permission,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionObserved {
    pub observer_key: String,
    pub harness: Harness,
    pub state: ObservedState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

pub const MAX_OBSERVED_LABEL_CHARS: usize = 64;

pub fn is_safe_worktree_label(label: &str) -> bool {
    !label.is_empty()
        && label == label.trim()
        && label.chars().count() <= MAX_OBSERVED_LABEL_CHARS
        && !label.chars().any(char::is_control)
        && !label.starts_with(['/', '\\'])
        && !label.contains("..")
        && !label.contains(':')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveredOutcome {
    Accepted,
    InboxRead,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivered {
    pub session: SessionId,
    pub packet_id: Sha256,
    pub transport: Harness,
    pub outcome: DeliveredOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetUsage {
    pub speculative_features: u32,
    pub pending_slices: u32,
    pub demo_gap_s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demo_gap_node: Option<NodePath>,
    pub blocked: bool,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyEvaluation {
    pub requested: Mode,
    pub effective: Mode,
    pub reversibility: Reversibility,
    pub external: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_event: Option<EventId>,
    pub heuristic_hits: Vec<String>,
    pub budget: BudgetUsage,
}
