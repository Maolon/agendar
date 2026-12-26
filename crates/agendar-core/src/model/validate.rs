use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

use crate::error::{AgendarError, Result};
use crate::model::cards::{
    CardEvidence, CheckResult, Claim, Criterion, CriterionResult, DecisionCard, Demo,
    ObservationMethod, ReviewAnchor, ReviewComment, ReviewVerdict,
};
use crate::model::event::{
    Budget, DecisionAck, DecisionAnswer, DecisionAsk, DecisionChoice, DecisionWithdrawn, Delivered,
    Delivery, Event, EventPayload, EvidenceObserved, MAX_NEED_ID_CHARS, MAX_OBSERVED_LABEL_CHARS,
    MAX_SNOOZE_MS, NeedSnoozed, PlanClosed, PlanDropped, PlanFeature, PlanReopened, PolicyCells,
    PolicyEvaluation, PolicySet, Preset, ProjectDeclared, Pulse, PulseEvidence, Refs, Reply,
    ReportPublished, ReviewResult, RuleSet, SessionContinued, SessionLinked, SessionLost,
    SessionObserved, SourcePath, WorkProgress, WorkStatus,
};
use crate::model::handoff::{MAX_HANDOFF_MAX_HOPS, MAX_HANDOFF_NOTE, MailHandoffEvent};
use crate::model::ids::{BlobExt, BlobRef, EventId, Mode, WriterRole};
use crate::model::mail::{
    AnnotationReplyItem, MAX_ANNOTATION_BLOCK, MAX_ANNOTATION_CONTEXT, MAX_ANNOTATION_QUOTE,
    MAX_ANNOTATION_SECTION, MAX_ANNOTATION_SECTIONS, MAX_ANNOTATION_TEXT, MAX_ANNOTATIONS,
    ReportAnnotation, TextQuoteAnchor,
};
use crate::model::mail::{
    MAX_MAIL_ARTIFACT_SUMMARY, MAX_MAIL_ARTIFACT_TITLE, MAX_MAIL_ARTIFACTS, MAX_MAIL_ATTACHMENTS,
    MAX_MAIL_BODY, MAX_MAIL_CAPTION, MAX_MAIL_EMOJI_BYTES, MAX_MAIL_SUBJECT, MAX_MAIL_TAG_BATCH,
    MAX_MAIL_TAG_CHARS, MAX_MAIL_TAG_MERGE_FROM, MAX_MAIL_TAGS, MailArchived, MailArtifact,
    MailAttachment, MailAuthor, MailDeleted, MailEdited, MailPosted, MailReacted, MailRead,
    MailStatusChanged, MailTagMerged, MailTagged, is_canonical_mail_tag, is_reserved_mail_tag,
};
use crate::model::wake::{
    HostWakeReady, MAX_WAKE_PROFILES, MAX_WAKE_PROJECTS, WakeLifecycle, WakeOutcome,
    WakeProfileSummary, WakeRequested, WakeTrigger, is_wake_label, is_wake_profile_id,
    is_wake_reason,
};

const MAX_LINE_BYTES: usize = 65_536;
const MAX_SEQ: u64 = 9_007_199_254_740_991;
const MAX_JSON_DEPTH: usize = 32;
const ENVELOPE_KEYS: [&str; 9] = [
    "v", "id", "seq", "writer", "ts", "project", "refs", "kind", "body",
];

pub const ICON_NAMES: [&str; 44] = [
    "git-branch",
    "package",
    "circle-dashed",
    "alert-triangle",
    "eye",
    "message-square",
    "help-circle",
    "undo-2",
    "hourglass",
    "lock",
    "clock",
    "timer",
    "gauge",
    "shield",
    "bot",
    "user",
    "check",
    "x",
    "flag",
    "badge-check",
    "drama",
    "arrow-right",
    "refresh-cw",
    "pause-circle",
    "eye-off",
    "file-text",
    "file-video",
    "search",
    "chevron-right",
    "corner-down-left",
    "inbox",
    "target",
    "star",
    "link",
    "radar",
    "radio",
    "server",
    "cloud",
    "terminal",
    "hand",
    "columns-2",
    "box",
    "circle-dot",
    "library",
];

pub const PROJECT_GLYPHS: [&str; 10] = [
    "radar",
    "radio",
    "box",
    "columns-2",
    "circle-dot",
    "library",
    "file-text",
    "server",
    "cloud",
    "terminal",
];

pub mod limits {
    pub const CARD_WHY_NOW: usize = 140;
    pub const CARD_QUESTION: usize = 110;
    pub const OPTION_LABEL: usize = 50;
    pub const OPTION_CONSEQUENCE: usize = 130;
    pub const OPTION_COST: usize = 100;
    pub const RECOMMENDED_BECAUSE: usize = 130;
    pub const CRITERION_TEXT: usize = 140;
    pub const FACT_TEXT: usize = 140;
    pub const FEATURE_TITLE: usize = 110;
    pub const FEATURE_SLICE: usize = 100;
    pub const FEATURE_MILESTONE: usize = 100;
    pub const FEATURE_WATCH_FOR: usize = 200;
    pub const FEATURE_DEPENDS_ON: usize = 64;
    pub const PROJECT_TITLE: usize = 100;
    pub const PROJECT_BRIEF: usize = 220;
    pub const PROJECT_GOAL: usize = 220;
    pub const NOTE: usize = 240;
    pub const PULSE_MESSAGE: usize = 240;
    pub const REPORT_TITLE: usize = 110;
    pub const REPORT_SUMMARY: usize = 800;
    pub const PULSE_EVIDENCE_ITEMS: usize = 3;
    pub const EVIDENCE_LABEL: usize = 100;
    pub const EVIDENCE_SUMMARY: usize = 240;
    pub const EVIDENCE_REF_VALUE: usize = 200;
    pub const EVIDENCE_REF_KIND: usize = 24;
    pub const EVIDENCE_SNIPPET_TITLE: usize = 100;
    pub const EVIDENCE_SNIPPET_TEXT: usize = 800;
    pub const EVIDENCE_SNIPPET_LINES: usize = 12;
    pub const EVIDENCE_IMAGE_ALT: usize = 200;
}

pub const fn grace(max: usize) -> usize {
    max + max / 4
}

fn validation_at(
    field: impl Into<String>,
    detail: impl Into<String>,
    message: impl Into<String>,
) -> AgendarError {
    AgendarError::validation_at(field, detail, message)
}

pub fn parse_event(line: &[u8], source: &SourcePath) -> Result<Event> {
    let text = complete_line(line)?;
    let StrictValue(root) = serde_json::from_str::<StrictValue>(text).map_err(|error| {
        validation_at("/", "invalid_json", format!("Invalid event JSON: {error}"))
    })?;
    if json_depth(&root) > MAX_JSON_DEPTH {
        return Err(validation_at(
            "/",
            "json_nesting_limit",
            format!("Event JSON nesting must be at most {MAX_JSON_DEPTH}."),
        ));
    }
    let Some(object) = root.as_object() else {
        return Err(validation_at(
            "/",
            "invalid_envelope",
            "Event envelope must be a JSON object.",
        ));
    };
    validate_envelope_keys(object)?;
    validate_wire_shape(&root, "")?;

    let version = map_u64(object, "v")?;
    if version != 1 {
        return Err(validation_at(
            "/v",
            "unsupported_version",
            "Event version must be exactly 1.",
        ));
    }
    let id = EventId::parse(map_str(object, "id")?).map_err(|error| error.with_field("/id"))?;
    let seq = map_u64(object, "seq")?;
    if !(1..=MAX_SEQ).contains(&seq) {
        return Err(validation_at(
            "/seq",
            "sequence_range",
            format!("Event seq must be 1..={MAX_SEQ}; got {seq}."),
        ));
    }
    let writer = crate::model::ids::WriterId::parse(map_str(object, "writer")?)
        .map_err(|error| error.with_field("/writer"))?;
    let ts = crate::model::ids::UtcTime::parse(map_str(object, "ts")?)
        .map_err(|error| error.with_field("/ts"))?;
    let project = crate::model::ids::ProjectSlug::parse(map_str(object, "project")?)
        .map_err(|error| error.with_field("/project"))?;
    let refs_value = object
        .get("refs")
        .ok_or_else(|| validation_at("/refs", "missing_field", "Event refs must be present."))?;
    let (refs, presence) = decode_refs(refs_value)?;
    let kind = map_str(object, "kind")?;
    let body = object
        .get("body")
        .ok_or_else(|| validation_at("/body", "missing_field", "Event body must be present."))?;
    let payload = decode_payload(kind, body)?;

    let event = Event {
        v: 1,
        id,
        seq,
        writer,
        ts,
        project,
        refs,
        payload,
    };
    validate_event(&event, source, &presence)?;
    Ok(event)
}

fn complete_line(line: &[u8]) -> Result<&str> {
    if line.len() > MAX_LINE_BYTES {
        return Err(validation_at(
            "/",
            "line_size",
            format!("Event line must be at most {MAX_LINE_BYTES} bytes including LF."),
        ));
    }
    let Some((&b'\n', mut body)) = line.split_last() else {
        return Err(validation_at(
            "/",
            "line_terminator",
            "Event line must end with LF or CRLF.",
        ));
    };
    if body.last() == Some(&b'\r') {
        body = &body[..body.len() - 1];
    }
    if body.contains(&b'\n') || body.contains(&b'\r') {
        return Err(validation_at(
            "/",
            "line_terminator",
            "Event line must contain exactly one complete line.",
        ));
    }
    std::str::from_utf8(body).map_err(|_| {
        validation_at(
            "/",
            "invalid_utf8",
            "Event line must be complete UTF-8 after line assembly.",
        )
    })
}

fn map_u64(object: &Map<String, Value>, key: &str) -> Result<u64> {
    object.get(key).and_then(Value::as_u64).ok_or_else(|| {
        validation_at(
            format!("/{key}"),
            "invalid_type",
            format!("Envelope field `{key}` must be an unsigned integer."),
        )
    })
}

fn map_str<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    object.get(key).and_then(Value::as_str).ok_or_else(|| {
        validation_at(
            format!("/{key}"),
            "invalid_type",
            format!("Envelope field `{key}` must be a string."),
        )
    })
}

fn validate_envelope_keys(object: &Map<String, Value>) -> Result<()> {
    for key in object.keys() {
        if !ENVELOPE_KEYS.contains(&key.as_str()) {
            return Err(validation_at(
                format!("/{key}"),
                "unknown_field",
                format!("Unknown envelope field `{key}`."),
            ));
        }
    }
    for key in ENVELOPE_KEYS {
        if !object.contains_key(key) {
            return Err(validation_at(
                format!("/{key}"),
                "missing_field",
                format!("Missing envelope field `{key}`."),
            ));
        }
    }
    Ok(())
}

const SEMANTIC_ARRAYS: [&str; 40] = [
    "refs/causes",
    "refs/basis",
    "body/depends_on",
    "body/evidence",
    "body/criteria",
    "body/demos",
    "body/demos/*/body/check/argv",
    "body/demos/*/body/shown",
    "body/demos/*/body/omitted",
    "body/done_when",
    "body/comments",
    "body/replies",
    "body/restarted",
    "body/disclosure/proven",
    "body/disclosure/not_proven_yet",
    "body/disclosure/faked_for_now",
    "body/card/options",
    "body/card/already_checked",
    "body/card/done_when",
    "body/card/evidence/items",
    "body/card/evidence/rows",
    "body/card/evidence/rows/*",
    "body/policy/heuristic_hits",
    "body/policy/budget/reasons",
    "body/attachments",
    "body/artifacts",
    "body/artifacts/*/items",
    "body/artifacts/*/items/*/anchor/section",
    "body/profiles",
    "body/projects",
    "body/primary_projects",
    "body/assignments",
    "body/assignments/*/tags",
    "body/from",
    "body/partial",
    "body/buckets",
    "body/buckets/*/rows",
    "body/assets",
    "body/artifacts/*/assets",
    "body/card/media",
];

fn validate_wire_shape(value: &Value, path: &str) -> Result<()> {
    match value {
        Value::Array(items) => {
            if !SEMANTIC_ARRAYS
                .iter()
                .any(|pattern| path_matches(pattern, path))
            {
                return Err(validation_at(
                    format!("/{path}"),
                    "object_shape_required",
                    format!(
                        "Object-shaped wire value `/{path}` must be a JSON object; positional arrays are not accepted."
                    ),
                ));
            }
            for (index, item) in items.iter().enumerate() {
                validate_wire_shape(item, &format!("{path}/{index}"))?;
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}/{key}")
                };
                validate_wire_shape(item, &child)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn path_matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    pattern.len() == path.len()
        && pattern
            .iter()
            .zip(path)
            .all(|(expected, actual)| *expected == "*" || *expected == actual)
}

#[derive(Debug, Clone, Copy, Default)]
struct RefPresence {
    basis: bool,
}
fn decode_refs(value: &Value) -> Result<(Refs, RefPresence)> {
    let Some(object) = value.as_object() else {
        return Err(validation_at(
            "/refs",
            "invalid_type",
            "Event refs must be an object.",
        ));
    };
    const REF_KEYS: [&str; 9] = [
        "node",
        "ask",
        "answer",
        "delivery",
        "receipt",
        "attempt",
        "supersedes",
        "causes",
        "basis",
    ];
    for key in object.keys() {
        if !REF_KEYS.contains(&key.as_str()) {
            return Err(validation_at(
                format!("/refs/{key}"),
                "unknown_field",
                format!("Unknown refs field `{key}`."),
            ));
        }
    }
    let presence = RefPresence {
        basis: object.contains_key("basis"),
    };
    let refs = serde_json::from_value::<Refs>(value.clone()).map_err(|error| {
        validation_at("/refs", "invalid_refs", format!("Invalid refs: {error}"))
    })?;
    Ok((refs, presence))
}

fn body_error(kind: &str, error: &serde_json::Error) -> AgendarError {
    validation_at(
        "/body",
        "invalid_body",
        format!("Invalid {kind} body: {error}"),
    )
}

fn decode_payload(kind: &str, body: &Value) -> Result<EventPayload> {
    let Some(object) = body.as_object() else {
        return Err(validation_at(
            "/body",
            "invalid_type",
            "Event body must be an object.",
        ));
    };
    if matches!(kind, "policy.set" | "rule.set")
        && object.contains_key("value")
        && object.contains_key("revision")
    {
        return Err(validation_at(
            "/body",
            "projection_wrapper_as_body",
            "Projection wrappers (value + revision) are never event bodies.",
        ));
    }
    macro_rules! decode_body {
        ($variant:path, $ty:ty) => {
            serde_json::from_value::<$ty>(body.clone())
                .map($variant)
                .map_err(|error| body_error(kind, &error))
        };
    }
    match kind {
        "project.declared" => decode_body!(EventPayload::ProjectDeclared, ProjectDeclared),
        "plan.feature" => decode_body!(EventPayload::PlanFeature, PlanFeature),
        "plan.dropped" => decode_body!(EventPayload::PlanDropped, PlanDropped),
        "plan.closed" => decode_body!(EventPayload::PlanClosed, PlanClosed),
        "plan.reopened" => decode_body!(EventPayload::PlanReopened, PlanReopened),
        "need.snoozed" => decode_body!(EventPayload::NeedSnoozed, NeedSnoozed),
        "work.progress" => decode_body!(EventPayload::WorkProgress, WorkProgress),
        "resource.changed" => decode_body!(EventPayload::Resource, super::ResourceEvent),
        "decision.point" => decode_body!(EventPayload::Point, super::PointEvent),
        "pulse" => decode_body!(EventPayload::Pulse, Pulse),
        "decision.ask" => decode_body!(EventPayload::DecisionAsk, DecisionAsk),
        "decision.assumed" => decode_body!(EventPayload::DecisionAssumed, DecisionChoice),
        "decision.auto" => decode_body!(EventPayload::DecisionAuto, DecisionChoice),
        "report.published" => decode_body!(EventPayload::ReportPublished, ReportPublished),
        "decision.withdrawn" => {
            decode_body!(EventPayload::DecisionWithdrawn, DecisionWithdrawn)
        }
        "decision.answer" => decode_body!(EventPayload::DecisionAnswer, DecisionAnswer),
        "decision.ack" => decode_body!(EventPayload::DecisionAck, DecisionAck),
        "delivery" => decode_body!(EventPayload::Delivery, Delivery),
        "evidence.observed" => {
            decode_body!(EventPayload::EvidenceObserved, EvidenceObserved)
        }
        "review.result" => decode_body!(EventPayload::ReviewResult, ReviewResult),
        "rule.set" => decode_body!(EventPayload::RuleSet, RuleSet),
        "policy.set" => decode_body!(EventPayload::PolicySet, PolicySet),
        "session.lost" => decode_body!(EventPayload::SessionLost, SessionLost),
        "session.continued" => decode_body!(EventPayload::SessionContinued, SessionContinued),
        "session.linked" => decode_body!(EventPayload::SessionLinked, SessionLinked),
        "session.observed" => decode_body!(EventPayload::SessionObserved, SessionObserved),
        "usage.reported" => decode_body!(
            EventPayload::UsageReported,
            crate::model::usage::UsageReported
        ),
        "usage.by_session" => decode_body!(
            EventPayload::UsageBySession,
            crate::model::usage::UsageBySession
        ),
        "delivered" => decode_body!(EventPayload::Delivered, Delivered),
        "mail.posted" => decode_body!(EventPayload::MailPosted, MailPosted),
        "mail.edited" => decode_body!(EventPayload::MailEdited, MailEdited),
        "mail.reacted" => decode_body!(EventPayload::MailReacted, MailReacted),
        "mail.status" => decode_body!(EventPayload::MailStatusChanged, MailStatusChanged),
        "mail.read" => decode_body!(EventPayload::MailRead, MailRead),
        "mail.archived" => decode_body!(EventPayload::MailArchived, MailArchived),
        "mail.deleted" => decode_body!(EventPayload::MailDeleted, MailDeleted),
        "mail.tagged" => decode_body!(EventPayload::MailTagged, MailTagged),
        "mail.tag_merged" => decode_body!(EventPayload::MailTagMerged, MailTagMerged),
        "mail.handoff" => decode_body!(EventPayload::MailHandoff, MailHandoffEvent),
        "host.wake_ready" => decode_body!(EventPayload::HostWakeReady, HostWakeReady),
        "wake.requested" => decode_body!(EventPayload::WakeRequested, WakeRequested),
        "wake.lifecycle" => decode_body!(EventPayload::WakeLifecycle, WakeLifecycle),
        other => Err(validation_at(
            "/kind",
            "unknown_kind",
            format!("Unknown event kind `{other}`."),
        )),
    }
}

fn validate_event(event: &Event, source: &SourcePath, presence: &RefPresence) -> Result<()> {
    validate_source(event, source)?;
    if event.v != 1 {
        return Err(validation_at(
            "/v",
            "unsupported_version",
            "Event version must be exactly 1.",
        ));
    }
    if !(1..=MAX_SEQ).contains(&event.seq) {
        return Err(validation_at(
            "/seq",
            "sequence_range",
            "Event seq is outside the JS-safe range.",
        ));
    }
    validate_role_and_agent(event)?;
    validate_self_references(event)?;
    validate_duplicate_refs(event)?;
    validate_ref_matrix(event, presence)?;
    validate_body(event)?;
    validate_body_references(event)?;
    Ok(())
}

fn validate_source(event: &Event, source: &SourcePath) -> Result<()> {
    let parsed = SourcePath::from_relative_path(&source.relative_path).map_err(|_| {
        validation_at(
            "/source",
            "inconsistent_source_path",
            "Source path fields do not match their relative path.",
        )
    })?;
    if parsed.project != source.project
        || parsed.writer != source.writer
        || parsed.segment != source.segment
    {
        return Err(validation_at(
            "/source",
            "inconsistent_source_path",
            "SourcePath fields must equal the parsed relative path.",
        ));
    }
    if event.project != parsed.project {
        return Err(validation_at(
            "/project",
            "source_project_mismatch",
            "Envelope project does not match the source path.",
        ));
    }
    if event.writer != parsed.writer {
        return Err(validation_at(
            "/writer",
            "source_writer_mismatch",
            "Envelope writer does not match the source path.",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoleRule {
    HumanOrAgent,
    HumanOnly,
    StewardOnly,
    AgentOnly,
}

fn role_rule(kind: &str) -> RoleRule {
    match kind {
        "project.declared" | "plan.feature" | "mail.posted" | "mail.edited" | "mail.reacted"
        | "mail.status" | "mail.tagged" | "mail.tag_merged" | "mail.handoff"
        | "resource.changed" | "decision.point" => RoleRule::HumanOrAgent,
        "decision.answer" | "review.result" | "rule.set" | "policy.set" | "plan.dropped"
        | "plan.closed" | "plan.reopened" | "need.snoozed" | "mail.read" | "mail.archived"
        | "mail.deleted" | "wake.requested" => RoleRule::HumanOnly,
        "evidence.observed" | "session.lost" | "session.continued" | "session.observed"
        | "usage.reported" | "usage.by_session" | "delivered" | "host.wake_ready"
        | "wake.lifecycle" => RoleRule::StewardOnly,
        _ => RoleRule::AgentOnly,
    }
}

fn validate_role_and_agent(event: &Event) -> Result<()> {
    let role = event.writer.role();
    let rule = role_rule(event.kind());
    let kind = event.kind();
    match rule {
        RoleRule::HumanOrAgent => match role {
            WriterRole::Operator => {
                if event.payload.agent().is_some() {
                    return Err(validation_at(
                        "/agent",
                        "agent_forbidden",
                        format!("{kind} by an operator writer must omit agent."),
                    ));
                }
            }
            WriterRole::Agent(session) => {
                let Some(agent) = event.payload.agent() else {
                    return Err(validation_at(
                        "/agent",
                        "agent_required",
                        format!("{kind} by an agent writer requires agent."),
                    ));
                };
                if &agent.session != session {
                    return Err(agent_session_mismatch());
                }
            }
            WriterRole::Steward => {
                return Err(role_forbidden(kind, "a human or agent"));
            }
        },
        RoleRule::HumanOnly => {
            if !event.writer.is_operator() {
                return Err(role_forbidden(kind, "an operator"));
            }
        }
        RoleRule::StewardOnly => {
            if !event.writer.is_steward() {
                return Err(role_forbidden(kind, "a steward"));
            }
        }
        RoleRule::AgentOnly => {
            let WriterRole::Agent(session) = role else {
                return Err(role_forbidden(kind, "an agent"));
            };
            let Some(agent) = event.payload.agent() else {
                return Err(validation_at(
                    "/agent",
                    "agent_required",
                    format!("{kind} requires agent."),
                ));
            };
            if &agent.session != session {
                return Err(agent_session_mismatch());
            }
        }
    }
    Ok(())
}

fn role_forbidden(kind: &str, expected: &str) -> AgendarError {
    validation_at(
        "/writer",
        "writer_role_forbidden",
        format!("{kind} requires {expected} writer."),
    )
}

fn agent_session_mismatch() -> AgendarError {
    validation_at(
        "/agent/session",
        "agent_session_mismatch",
        "Agent session must equal the writer session.",
    )
}

fn validate_self_references(event: &Event) -> Result<()> {
    let refs = &event.refs;
    for (field, id) in scalar_refs(refs) {
        if id == &event.id {
            return Err(validation_at(
                field,
                "self_reference",
                "An event must not reference itself.",
            ));
        }
    }
    for (index, id) in refs.causes.iter().enumerate() {
        if id == &event.id {
            return Err(validation_at(
                format!("/refs/causes/{index}"),
                "self_reference",
                "An event must not reference itself.",
            ));
        }
    }
    for (index, id) in refs.basis.iter().enumerate() {
        if id == &event.id {
            return Err(validation_at(
                format!("/refs/basis/{index}"),
                "self_reference",
                "An event must not reference itself.",
            ));
        }
    }
    Ok(())
}

fn validate_duplicate_refs(event: &Event) -> Result<()> {
    let refs = &event.refs;
    if refs.causes.len() > 128 {
        return Err(validation_at(
            "/refs/causes",
            "refs_limit",
            "refs.causes must contain at most 128 IDs.",
        ));
    }
    if refs.basis.len() > 128 {
        return Err(validation_at(
            "/refs/basis",
            "refs_limit",
            "refs.basis must contain at most 128 IDs.",
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, id) in refs.causes.iter().enumerate() {
        if !seen.insert(id.as_str()) {
            return Err(validation_at(
                format!("/refs/causes/{index}"),
                "duplicate_ref",
                "Duplicate IDs are not allowed in refs.causes.",
            ));
        }
    }
    seen.clear();
    for (index, id) in refs.basis.iter().enumerate() {
        if !seen.insert(id.as_str()) {
            return Err(validation_at(
                format!("/refs/basis/{index}"),
                "duplicate_ref",
                "Duplicate IDs are not allowed in refs.basis.",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefName {
    Node,
    Ask,
    Answer,
    Delivery,
    Receipt,
    Attempt,
    Supersedes,
}

const ALL_SCALAR_REFS: [RefName; 7] = [
    RefName::Node,
    RefName::Ask,
    RefName::Answer,
    RefName::Delivery,
    RefName::Receipt,
    RefName::Attempt,
    RefName::Supersedes,
];

#[derive(Debug, Clone, Copy)]
struct RefRule {
    required: &'static [RefName],
    allowed: &'static [RefName],
    basis: bool,
}

const NONE_REFS: &[RefName] = &[];
const NODE_REFS: &[RefName] = &[RefName::Node];
const NODE_ATTEMPT_REFS: &[RefName] = &[RefName::Node, RefName::Attempt];
const NODE_ASK_REFS: &[RefName] = &[RefName::Node, RefName::Ask];
const NODE_ASK_ANSWER_REFS: &[RefName] = &[RefName::Node, RefName::Ask, RefName::Answer];
const NODE_DELIVERY_REFS: &[RefName] = &[RefName::Node, RefName::Delivery];
const NODE_SUPERSEDES_REFS: &[RefName] = &[RefName::Node, RefName::Supersedes];
const NODE_ASK_ATTEMPT_REFS: &[RefName] = &[RefName::Node, RefName::Ask, RefName::Attempt];
const NODE_ATTEMPT_RECEIPT_SUPERSEDES_REFS: &[RefName] = &[
    RefName::Node,
    RefName::Attempt,
    RefName::Receipt,
    RefName::Supersedes,
];

fn ref_name_key(name: RefName) -> &'static str {
    match name {
        RefName::Node => "node",
        RefName::Ask => "ask",
        RefName::Answer => "answer",
        RefName::Delivery => "delivery",
        RefName::Receipt => "receipt",
        RefName::Attempt => "attempt",
        RefName::Supersedes => "supersedes",
    }
}

fn ref_present(name: RefName, refs: &Refs) -> bool {
    match name {
        RefName::Node => refs.node.is_some(),
        RefName::Ask => refs.ask.is_some(),
        RefName::Answer => refs.answer.is_some(),
        RefName::Delivery => refs.delivery.is_some(),
        RefName::Receipt => refs.receipt.is_some(),
        RefName::Attempt => refs.attempt.is_some(),
        RefName::Supersedes => refs.supersedes.is_some(),
    }
}

fn ref_rule(event: &Event) -> Result<RefRule> {
    let rule = match &event.payload {
        EventPayload::ProjectDeclared(_)
        | EventPayload::RuleSet(_)
        | EventPayload::PolicySet(_)
        | EventPayload::NeedSnoozed(_)
        | EventPayload::MailPosted(_)
        | EventPayload::MailEdited(_)
        | EventPayload::MailReacted(_)
        | EventPayload::MailStatusChanged(_)
        | EventPayload::MailRead(_)
        | EventPayload::MailArchived(_)
        | EventPayload::MailDeleted(_)
        | EventPayload::MailTagged(_)
        | EventPayload::MailTagMerged(_)
        | EventPayload::MailHandoff(_)
        | EventPayload::HostWakeReady(_)
        | EventPayload::WakeRequested(_)
        | EventPayload::WakeLifecycle(_) => RefRule {
            required: NONE_REFS,
            allowed: NONE_REFS,
            basis: false,
        },
        EventPayload::PlanFeature(_)
        | EventPayload::PlanDropped(_)
        | EventPayload::PlanClosed(_)
        | EventPayload::PlanReopened(_) => RefRule {
            required: NODE_REFS,
            allowed: NODE_REFS,
            basis: false,
        },
        EventPayload::WorkProgress(body) => {
            if body.status == WorkStatus::Started {
                RefRule {
                    required: NODE_REFS,
                    allowed: NODE_REFS,
                    basis: true,
                }
            } else if body.status == WorkStatus::Dropped {
                RefRule {
                    required: NODE_REFS,
                    allowed: NODE_ATTEMPT_REFS,
                    basis: true,
                }
            } else {
                RefRule {
                    required: NODE_ATTEMPT_REFS,
                    allowed: NODE_ATTEMPT_REFS,
                    basis: true,
                }
            }
        }
        EventPayload::Resource(_) => RefRule {
            required: NONE_REFS,
            allowed: NONE_REFS,
            basis: false,
        },
        EventPayload::Point(_) => RefRule {
            required: NODE_ATTEMPT_REFS,
            allowed: NODE_ATTEMPT_REFS,
            basis: false,
        },
        EventPayload::Pulse(_) => match (&event.refs.node, &event.refs.attempt) {
            (Some(_), Some(_)) => RefRule {
                required: NODE_ATTEMPT_REFS,
                allowed: NODE_ATTEMPT_REFS,
                basis: false,
            },
            (None, None) => RefRule {
                required: NONE_REFS,
                allowed: NONE_REFS,
                basis: false,
            },
            _ => {
                return Err(validation_at(
                    "/refs/node",
                    "pulse_node_attempt_pair",
                    "Pulse node and attempt must both be present or both be absent.",
                ));
            }
        },
        EventPayload::DecisionAsk(_) => RefRule {
            required: NODE_REFS,
            allowed: NODE_SUPERSEDES_REFS,
            basis: false,
        },
        EventPayload::DecisionAssumed(_) | EventPayload::DecisionAuto(_) => RefRule {
            required: NODE_ASK_REFS,
            allowed: NODE_ASK_ATTEMPT_REFS,
            basis: false,
        },
        EventPayload::ReportPublished(_) => RefRule {
            required: NONE_REFS,
            allowed: NODE_REFS,
            basis: false,
        },
        EventPayload::DecisionWithdrawn(_) | EventPayload::DecisionAnswer(_) => RefRule {
            required: NODE_ASK_REFS,
            allowed: NODE_ASK_REFS,
            basis: false,
        },
        EventPayload::DecisionAck(_) => RefRule {
            required: NODE_ASK_ANSWER_REFS,
            allowed: NODE_ASK_ANSWER_REFS,
            basis: false,
        },
        EventPayload::Delivery(_) => RefRule {
            required: NODE_ATTEMPT_REFS,
            allowed: NODE_ATTEMPT_RECEIPT_SUPERSEDES_REFS,
            basis: false,
        },
        EventPayload::EvidenceObserved(_) | EventPayload::ReviewResult(_) => RefRule {
            required: NODE_DELIVERY_REFS,
            allowed: NODE_DELIVERY_REFS,
            basis: false,
        },
        EventPayload::SessionLost(_) => RefRule {
            required: NONE_REFS,
            allowed: NODE_REFS,
            basis: false,
        },
        EventPayload::SessionContinued(_)
        | EventPayload::SessionLinked(_)
        | EventPayload::SessionObserved(_)
        | EventPayload::UsageReported(_)
        | EventPayload::UsageBySession(_) => RefRule {
            required: NONE_REFS,
            allowed: NONE_REFS,
            basis: false,
        },
        EventPayload::Delivered(_) => {
            if event.refs.delivery.is_some() {
                if event.refs.causes.is_empty() {
                    return Err(validation_at(
                        "/refs/causes",
                        "delivered_review_requires_causes",
                        "A delivered review packet requires a nonempty causes list.",
                    ));
                }
                RefRule {
                    required: NODE_DELIVERY_REFS,
                    allowed: NODE_DELIVERY_REFS,
                    basis: false,
                }
            } else {
                RefRule {
                    required: NODE_ASK_ANSWER_REFS,
                    allowed: NODE_ASK_ANSWER_REFS,
                    basis: false,
                }
            }
        }
    };
    Ok(rule)
}

fn validate_ref_matrix(event: &Event, presence: &RefPresence) -> Result<()> {
    let rule = ref_rule(event)?;
    let refs = &event.refs;
    for name in ALL_SCALAR_REFS {
        if ref_present(name, refs) && !rule.allowed.contains(&name) {
            return Err(validation_at(
                format!("/refs/{}", ref_name_key(name)),
                "forbidden_ref",
                format!(
                    "{} ref is not allowed for {}.",
                    ref_name_key(name),
                    event.kind()
                ),
            ));
        }
    }
    for name in rule.required {
        if !ref_present(*name, refs) {
            return Err(validation_at(
                format!("/refs/{}", ref_name_key(*name)),
                "required_ref_missing",
                format!(
                    "{} ref is required for {}.",
                    ref_name_key(*name),
                    event.kind()
                ),
            ));
        }
    }
    if presence.basis && !rule.basis {
        return Err(validation_at(
            "/refs/basis",
            "forbidden_ref",
            format!("refs.basis is not allowed for {}.", event.kind()),
        ));
    }
    Ok(())
}

fn scalar_refs(refs: &Refs) -> Vec<(&'static str, &EventId)> {
    let mut values = Vec::new();
    if let Some(id) = &refs.ask {
        values.push(("/refs/ask", id));
    }
    if let Some(id) = &refs.answer {
        values.push(("/refs/answer", id));
    }
    if let Some(id) = &refs.delivery {
        values.push(("/refs/delivery", id));
    }
    if let Some(id) = &refs.receipt {
        values.push(("/refs/receipt", id));
    }
    if let Some(id) = &refs.attempt {
        values.push(("/refs/attempt", id));
    }
    if let Some(id) = &refs.supersedes {
        values.push(("/refs/supersedes", id));
    }
    values
}

fn validate_body(event: &Event) -> Result<()> {
    match &event.payload {
        EventPayload::ProjectDeclared(body) => validate_project_declared(body),
        EventPayload::PlanFeature(body) => validate_plan_feature(body, event),
        EventPayload::PlanDropped(body) => match &body.note {
            Some(note) => validate_note(note),
            None => Ok(()),
        },
        EventPayload::PlanClosed(body) => validate_plan_closed(body, event),
        EventPayload::PlanReopened(body) => match &body.note {
            Some(note) => validate_note(note),
            None => Ok(()),
        },
        EventPayload::NeedSnoozed(body) => validate_need_snoozed(body, event),
        EventPayload::WorkProgress(body) => validate_work_progress(body),
        EventPayload::Resource(body) => {
            if event.refs.causes != body.change.causes() {
                return Err(super::invalid_resource());
            }
            body.change.validate(body.agent.is_none())
        }
        EventPayload::Point(body) => {
            if event.refs.causes != body.update.causes() {
                return Err(super::invalid_point());
            }
            body.update.validate(body.agent.is_none())
        }
        EventPayload::Pulse(body) => validate_pulse(body),
        EventPayload::DecisionAsk(body) => validate_decision_ask(body),
        EventPayload::DecisionAssumed(body) => validate_decision_choice(body, false),
        EventPayload::DecisionAuto(body) => validate_decision_choice(body, true),
        EventPayload::DecisionWithdrawn(body) => validate_decision_withdrawn(body),
        EventPayload::ReportPublished(body) => validate_report_published(body),
        EventPayload::DecisionAnswer(body) => validate_decision_answer(body),
        EventPayload::DecisionAck(body) => validate_decision_ack(body),
        EventPayload::Delivery(body) => validate_delivery(body, event),
        EventPayload::EvidenceObserved(body) => validate_evidence_observed(body, event),
        EventPayload::ReviewResult(body) => validate_review_result(body),
        EventPayload::RuleSet(body) => validate_rule_set(body, "/"),
        EventPayload::PolicySet(body) => validate_policy_set(body),
        EventPayload::SessionLost(body) => validate_session_lost(body),
        EventPayload::SessionContinued(body) => validate_session_continued(body),
        EventPayload::SessionLinked(body) => validate_session_linked(body),
        EventPayload::SessionObserved(body) => validate_session_observed(body),
        EventPayload::UsageReported(body) => validate_usage_reported(body),
        EventPayload::UsageBySession(body) => validate_usage_by_session(body),
        EventPayload::Delivered(body) => validate_delivered(body),
        EventPayload::MailPosted(body) => {
            validate_mail_posted(body)?;
            validate_mail_handoff_target(event, body)
        }
        EventPayload::MailEdited(body) => validate_mail_edited(body),
        EventPayload::MailReacted(body) => validate_mail_emoji(&body.emoji),
        EventPayload::MailStatusChanged(body) => validate_mail_status(body),
        EventPayload::MailRead(_) => Ok(()),
        EventPayload::MailArchived(_) | EventPayload::MailDeleted(_) => Ok(()),
        EventPayload::MailTagged(body) => validate_mail_tagged(body),
        EventPayload::MailTagMerged(body) => validate_mail_tag_merged(body),
        EventPayload::MailHandoff(body) => validate_mail_handoff(body),
        EventPayload::HostWakeReady(body) => validate_host_wake_ready(body),
        EventPayload::WakeRequested(body) => validate_wake_requested(body),
        EventPayload::WakeLifecycle(body) => validate_wake_lifecycle(body),
    }
}

fn validate_host_wake_ready(body: &HostWakeReady) -> Result<()> {
    if body.profiles.len() > MAX_WAKE_PROFILES {
        return Err(validation_at(
            "/profiles",
            "wake_profiles_limit",
            format!("A host advertises at most {MAX_WAKE_PROFILES} wake profiles."),
        ));
    }
    let mut ids = BTreeSet::new();
    for (index, profile) in body.profiles.iter().enumerate() {
        validate_wake_profile(&format!("/profiles/{index}"), profile)?;
        if !ids.insert(profile.id.as_str()) {
            return Err(validation_at(
                format!("/profiles/{index}/id"),
                "wake_profile_duplicate",
                "Wake profile ids must be unique.",
            ));
        }
    }
    for (field, projects) in [
        ("/projects", &body.projects),
        ("/primary_projects", &body.primary_projects),
    ] {
        if projects.len() > MAX_WAKE_PROJECTS {
            return Err(validation_at(
                field,
                "wake_projects_limit",
                format!("{field} names at most {MAX_WAKE_PROJECTS} projects."),
            ));
        }
        let unique: BTreeSet<_> = projects.iter().collect();
        if unique.len() != projects.len() {
            return Err(validation_at(
                field,
                "wake_project_duplicate",
                format!("{field} must not repeat a project."),
            ));
        }
    }
    if let Some(project) = body
        .primary_projects
        .iter()
        .find(|project| !body.projects.contains(project))
    {
        return Err(validation_at(
            "/primary_projects",
            "wake_primary_unarmed",
            format!("Primary project {project} must also be in /projects."),
        ));
    }
    Ok(())
}

fn validate_wake_profile(prefix: &str, profile: &WakeProfileSummary) -> Result<()> {
    validate_wake_profile_id(&format!("{prefix}/id"), &profile.id)?;
    if !is_wake_label(&profile.label) {
        return Err(validation_at(
            format!("{prefix}/label"),
            "wake_label",
            "A wake profile label is a short single-line name, never a path or command.",
        ));
    }
    Ok(())
}

fn validate_wake_profile_id(field: &str, id: &str) -> Result<()> {
    if is_wake_profile_id(id) {
        return Ok(());
    }
    Err(validation_at(
        field,
        "wake_profile_id",
        format!("{field} is 1 to 32 of a-z, 0-9, `-` or `_`, starting with a letter or digit."),
    ))
}

fn validate_wake_requested(body: &WakeRequested) -> Result<()> {
    if let Some(profile) = &body.profile {
        validate_wake_profile_id("/profile", profile)?;
    }
    Ok(())
}

fn validate_wake_lifecycle(body: &WakeLifecycle) -> Result<()> {
    match &body.outcome {
        WakeOutcome::Claimed => {}
        WakeOutcome::Started { profile, .. } => {
            validate_wake_profile_id("/outcome/profile", profile)?;
        }
        WakeOutcome::Skipped { reason } | WakeOutcome::Failed { reason } => {
            if !is_wake_reason(reason) {
                return Err(validation_at(
                    "/outcome/reason",
                    "wake_reason",
                    "A wake reason is a short code of a-z, 0-9, `_`, `-` or `.`.",
                ));
            }
        }
    }
    if body.request_id.is_none() && !matches!(body.outcome, WakeOutcome::Claimed) {
        return Err(validation_at(
            "/request_id",
            "wake_request_required",
            "Only an automatic wake's claim may omit request_id.",
        ));
    }
    if body.request_id.is_none() && matches!(body.trigger, WakeTrigger::Manual) {
        return Err(validation_at(
            "/trigger",
            "wake_auto_manual",
            "An automatic wake is triggered by a Thread.",
        ));
    }
    Ok(())
}

fn validate_mail_posted(body: &MailPosted) -> Result<()> {
    if body.thread_id.is_some() {
        for (field, present) in [
            ("/subject", body.subject.is_some()),
            ("/node", body.node.is_some()),
            ("/target_session", body.target_session.is_some()),
        ] {
            if present {
                return Err(validation_at(
                    field,
                    "mail_reply_field",
                    format!("A reply does not carry {field}; only a new thread does."),
                ));
            }
        }
    }
    if let Some(subject) = &body.subject {
        strict_text("/subject", subject, MAX_MAIL_SUBJECT, false)?;
    }
    validate_mail_attachments(&body.attachments)?;
    validate_mail_artifacts(&body.artifacts)?;
    validate_mail_artifact_author(&body.author, &body.artifacts)?;
    validate_mail_body(
        &body.body,
        !body.attachments.is_empty() || !body.artifacts.is_empty(),
    )
}

fn validate_mail_edited(body: &MailEdited) -> Result<()> {
    let has_images = match &body.attachments {
        Some(attachments) => {
            validate_mail_attachments(attachments)?;
            !attachments.is_empty()
        }
        None => true,
    };
    let has_artifacts = match &body.artifacts {
        Some(artifacts) => {
            if let Some(index) = artifacts
                .iter()
                .position(|artifact| matches!(artifact, MailArtifact::Handoff { .. }))
            {
                return Err(validation_at(
                    format!("/artifacts/{index}/kind"),
                    "mail_handoff_edit",
                    "A handoff is sent once: an edit neither adds nor changes one.",
                ));
            }
            validate_mail_artifacts(artifacts)?;
            validate_mail_artifact_author(&body.author, artifacts)?;
            !artifacts.is_empty()
        }
        None => true,
    };
    validate_mail_body(&body.body, has_images || has_artifacts)
}

pub(crate) fn validate_mail_body(text: &str, has_media_or_artifacts: bool) -> Result<()> {
    if text.is_empty() {
        if has_media_or_artifacts {
            return Ok(());
        }
        return Err(validation_at(
            "/body",
            "mail_empty",
            "A message needs text, an image, or an artifact.",
        ));
    }
    strict_text("/body", text, MAX_MAIL_BODY, true)
}

const REPORT_EXTS: [BlobExt; 3] = [BlobExt::Md, BlobExt::Html, BlobExt::Txt];
const DIFF_EXTS: [BlobExt; 1] = [BlobExt::Txt];

pub fn validate_mail_artifacts(artifacts: &[MailArtifact]) -> Result<()> {
    if artifacts.len() > MAX_MAIL_ARTIFACTS {
        return Err(validation_at(
            "/artifacts",
            "mail_artifact_count",
            format!("A message carries at most {MAX_MAIL_ARTIFACTS} artifacts."),
        ));
    }
    for (index, artifact) in artifacts.iter().enumerate() {
        let prefix = format!("/artifacts/{index}");
        match artifact {
            MailArtifact::Report {
                title,
                summary,
                blob,
                assets,
                ..
            } => {
                strict_text(
                    &format!("{prefix}/title"),
                    title,
                    MAX_MAIL_ARTIFACT_TITLE,
                    false,
                )?;
                if let Some(summary) = summary {
                    strict_text(
                        &format!("{prefix}/summary"),
                        summary,
                        MAX_MAIL_ARTIFACT_SUMMARY,
                        false,
                    )?;
                }
                validate_demo_blob(&format!("{prefix}/blob"), blob, &REPORT_EXTS, "mail report")?;
                validate_report_assets(&format!("{prefix}/assets"), assets)?;
            }
            MailArtifact::Video {
                blob,
                poster,
                caption,
                ..
            } => {
                validate_mp4_blob(&format!("{prefix}/blob"), blob, "mail video")?;
                if let Some(poster) = poster {
                    validate_demo_blob(
                        &format!("{prefix}/poster"),
                        poster,
                        &POSTER_EXTS,
                        "mail video poster",
                    )?;
                }
                if let Some(caption) = caption {
                    strict_text(
                        &format!("{prefix}/caption"),
                        caption,
                        MAX_MAIL_CAPTION,
                        false,
                    )?;
                }
            }
            MailArtifact::File { name, blob } => {
                strict_text(&format!("{prefix}/name"), name, 255, false)?;
                if matches!(name.as_str(), "." | "..") || name.contains(['/', '\\', '\0']) {
                    return Err(AgendarError::validation_at(
                        "/name",
                        "file_name",
                        "Expected a filename, not a path.",
                    ));
                }
                validate_demo_blob(
                    &format!("{prefix}/blob"),
                    blob,
                    &[BlobExt::Bin],
                    "mail file",
                )?;
            }
            MailArtifact::Diff { title, blob, .. } => {
                strict_text(
                    &format!("{prefix}/title"),
                    title,
                    MAX_MAIL_ARTIFACT_TITLE,
                    false,
                )?;
                validate_demo_blob(&format!("{prefix}/blob"), blob, &DIFF_EXTS, "mail diff")?;
            }
            MailArtifact::Evidence { item } => {
                validate_one_pulse_evidence(&format!("{prefix}/item"), item)?;
            }
            MailArtifact::Decision { question, .. } => {
                strict_text(
                    &format!("{prefix}/question"),
                    question,
                    crate::model::MAX_MAIL_ARTIFACT_QUESTION,
                    false,
                )?;
            }
            MailArtifact::Annotations { doc, items, .. } => {
                validate_demo_blob(
                    &format!("{prefix}/doc"),
                    doc,
                    &REPORT_EXTS,
                    "report annotation",
                )?;
                validate_annotations(&prefix, items)?;
            }
            MailArtifact::AnnotationReplies { items, .. } => {
                validate_annotation_replies(&prefix, items)?;
            }
            MailArtifact::ThreadRef { title, .. } => {
                if let Some(title) = title {
                    strict_text(
                        &format!("{prefix}/title"),
                        title,
                        MAX_MAIL_ARTIFACT_TITLE,
                        false,
                    )?;
                }
            }
            MailArtifact::Handoff {
                max_hops,
                in_reply_to,
                chain_id,
                ..
            } => {
                if let Some(hops) = max_hops {
                    validate_handoff_hops(&format!("{prefix}/max_hops"), *hops)?;
                }
                if chain_id.is_some() && in_reply_to.is_none() {
                    return Err(validation_at(
                        format!("{prefix}/chain_id"),
                        "mail_handoff_chain",
                        "Only a handoff that answers another (`in_reply_to`) names its chain.",
                    ));
                }
            }
        }
    }
    let handoffs = artifacts
        .iter()
        .filter(|artifact| matches!(artifact, MailArtifact::Handoff { .. }))
        .count();
    if handoffs > 1 {
        return Err(validation_at(
            "/artifacts",
            "mail_handoff_artifact_count",
            "A message carries at most one handoff.",
        ));
    }
    let videos = artifacts
        .iter()
        .filter(|artifact| matches!(artifact, MailArtifact::Video { .. }))
        .count();
    if videos > crate::model::MAX_MAIL_VIDEOS {
        return Err(validation_at(
            "/artifacts",
            "mail_video_artifact_count",
            format!(
                "A message carries at most {} videos.",
                crate::model::MAX_MAIL_VIDEOS
            ),
        ));
    }
    for (kind, count) in [
        (
            "annotations",
            artifacts
                .iter()
                .filter(|artifact| matches!(artifact, MailArtifact::Annotations { .. }))
                .count(),
        ),
        (
            "annotation_replies",
            artifacts
                .iter()
                .filter(|artifact| matches!(artifact, MailArtifact::AnnotationReplies { .. }))
                .count(),
        ),
    ] {
        if count > 1 {
            return Err(validation_at(
                "/artifacts",
                "mail_annotation_artifact_count",
                format!("A message carries at most one {kind} artifact."),
            ));
        }
    }
    Ok(())
}

fn validate_mail_artifact_author(author: &MailAuthor, artifacts: &[MailArtifact]) -> Result<()> {
    for (index, artifact) in artifacts.iter().enumerate() {
        let refused = match artifact {
            MailArtifact::Annotations { .. } if !author.is_human() => {
                "Only the human posts report annotations."
            }
            MailArtifact::AnnotationReplies { .. } if author.is_human() => {
                "Only an agent answers report annotations."
            }
            _ => continue,
        };
        return Err(validation_at(
            format!("/artifacts/{index}/kind"),
            "mail_annotation_author",
            refused,
        ));
    }
    Ok(())
}

fn validate_annotations(prefix: &str, items: &[ReportAnnotation]) -> Result<()> {
    if items.is_empty() || items.len() > MAX_ANNOTATIONS {
        return Err(validation_at(
            format!("{prefix}/items"),
            "annotation_count",
            format!("An annotations artifact carries 1 to {MAX_ANNOTATIONS} annotations."),
        ));
    }
    for (index, item) in items.iter().enumerate() {
        let field = format!("{prefix}/items/{index}");
        validate_annotation_anchor(&format!("{field}/anchor"), &item.anchor)?;
        strict_text(
            &format!("{field}/text"),
            &item.text,
            MAX_ANNOTATION_TEXT,
            true,
        )?;
    }
    Ok(())
}

fn validate_annotation_anchor(field: &str, anchor: &TextQuoteAnchor) -> Result<()> {
    let block_ok = !anchor.block.is_empty()
        && anchor.block.len() <= MAX_ANNOTATION_BLOCK
        && anchor
            .block
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'));
    if !block_ok {
        return Err(validation_at(
            format!("{field}/block"),
            "annotation_block",
            format!(
                "A block path is 1 to {MAX_ANNOTATION_BLOCK} ASCII letters, digits, `.`, `_` or `-`."
            ),
        ));
    }
    validate_anchor_line(field, anchor.line)?;
    if anchor.quote.trim().is_empty() {
        return Err(validation_at(
            format!("{field}/quote"),
            "blank_string",
            "An annotation quotes some text.",
        ));
    }
    annotation_span(
        &format!("{field}/quote"),
        &anchor.quote,
        MAX_ANNOTATION_QUOTE,
    )?;
    annotation_span(
        &format!("{field}/prefix"),
        &anchor.prefix,
        MAX_ANNOTATION_CONTEXT,
    )?;
    annotation_span(
        &format!("{field}/suffix"),
        &anchor.suffix,
        MAX_ANNOTATION_CONTEXT,
    )?;
    if anchor.section.len() > MAX_ANNOTATION_SECTIONS {
        return Err(validation_at(
            format!("{field}/section"),
            "annotation_section_depth",
            format!("A heading breadcrumb has at most {MAX_ANNOTATION_SECTIONS} headings."),
        ));
    }
    for (index, heading) in anchor.section.iter().enumerate() {
        strict_text(
            &format!("{field}/section/{index}"),
            heading,
            MAX_ANNOTATION_SECTION,
            false,
        )?;
    }
    Ok(())
}

fn annotation_span(field: &str, value: &str, max: usize) -> Result<()> {
    let count = value.chars().count();
    if count > max {
        return Err(validation_at(
            field,
            "length",
            format!("{field} is {count} characters; keep it to {max}."),
        ));
    }
    if value
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
    {
        return Err(validation_at(
            field,
            "control_character",
            format!("{field} must not contain control characters other than line breaks and tabs."),
        ));
    }
    Ok(())
}

fn validate_annotation_replies(prefix: &str, items: &[AnnotationReplyItem]) -> Result<()> {
    if items.is_empty() || items.len() > MAX_ANNOTATIONS {
        return Err(validation_at(
            format!("{prefix}/items"),
            "annotation_reply_count",
            format!("An annotation_replies artifact carries 1 to {MAX_ANNOTATIONS} answers."),
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let field = format!("{prefix}/items/{index}");
        if item.n == 0 || usize::from(item.n) > MAX_ANNOTATIONS {
            return Err(validation_at(
                format!("{field}/n"),
                "annotation_n_out_of_range",
                format!("n numbers an annotation from 1 to {MAX_ANNOTATIONS}."),
            ));
        }
        if !seen.insert(item.n) {
            return Err(validation_at(
                format!("{field}/n"),
                "annotation_n_duplicate",
                format!("Annotation {} is answered twice.", item.n),
            ));
        }
        strict_text(
            &format!("{field}/text"),
            &item.text,
            MAX_ANNOTATION_TEXT,
            true,
        )?;
    }
    Ok(())
}

pub fn validate_mail_attachments(attachments: &[MailAttachment]) -> Result<()> {
    if attachments.len() > MAX_MAIL_ATTACHMENTS {
        return Err(validation_at(
            "/attachments",
            "mail_attachment_count",
            format!("A message carries at most {MAX_MAIL_ATTACHMENTS} images."),
        ));
    }
    for (index, attachment) in attachments.iter().enumerate() {
        let field = format!("/attachments/{index}");
        validate_demo_blob(
            &format!("{field}/blob"),
            &attachment.blob,
            &IMAGE_EXTS,
            "mail image",
        )?;
        if let Some(caption) = &attachment.caption {
            strict_text(
                &format!("{field}/caption"),
                caption,
                MAX_MAIL_CAPTION,
                false,
            )?;
        }
    }
    Ok(())
}

pub fn validate_mail_emoji(emoji: &str) -> Result<()> {
    if emoji.is_empty()
        || emoji.len() > MAX_MAIL_EMOJI_BYTES
        || emoji
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(validation_at(
            "/emoji",
            "mail_emoji",
            format!("/emoji is one emoji of at most {MAX_MAIL_EMOJI_BYTES} bytes, without spaces."),
        ));
    }
    Ok(())
}

fn validate_mail_tagged(body: &MailTagged) -> Result<()> {
    if body.assignments.is_empty() || body.assignments.len() > MAX_MAIL_TAG_BATCH {
        return Err(validation_at(
            "/assignments",
            "mail_tag_batch",
            format!("mail.tagged assigns 1 to {MAX_MAIL_TAG_BATCH} threads."),
        ));
    }
    let mut threads = BTreeSet::new();
    for (index, assignment) in body.assignments.iter().enumerate() {
        let field = format!("/assignments/{index}");
        if !threads.insert(assignment.thread_id.as_str()) {
            return Err(validation_at(
                format!("{field}/thread_id"),
                "mail_tag_duplicate",
                "mail.tagged assigns each thread once.",
            ));
        }
        if assignment.tags.len() > MAX_MAIL_TAGS {
            return Err(validation_at(
                format!("{field}/tags"),
                "mail_tag_count",
                format!("A thread carries at most {MAX_MAIL_TAGS} tags."),
            ));
        }
        validate_mail_tag_list(&format!("{field}/tags"), &assignment.tags)?;
    }
    Ok(())
}

fn validate_mail_tag_merged(body: &MailTagMerged) -> Result<()> {
    if body.from.is_empty() || body.from.len() > MAX_MAIL_TAG_MERGE_FROM {
        return Err(validation_at(
            "/from",
            "mail_tag_count",
            format!("mail.tag_merged folds 1 to {MAX_MAIL_TAG_MERGE_FROM} tags."),
        ));
    }
    validate_mail_tag_list("/from", &body.from)?;
    validate_mail_tag("/to", &body.to)?;
    let undo = body.from.len() == 1 && body.from[0] == body.to;
    if !undo && body.from.contains(&body.to) {
        return Err(validation_at(
            "/from",
            "mail_tag_duplicate",
            "A tag is not merged into itself; `from` equal to `[to]` alone undoes its alias.",
        ));
    }
    Ok(())
}

fn validate_mail_tag_list(field: &str, tags: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for (index, tag) in tags.iter().enumerate() {
        validate_mail_tag(&format!("{field}/{index}"), tag)?;
        if !seen.insert(tag.as_str()) {
            return Err(validation_at(
                format!("{field}/{index}"),
                "mail_tag_duplicate",
                format!("Tag `{tag}` appears twice."),
            ));
        }
    }
    Ok(())
}

fn validate_mail_tag(field: &str, tag: &str) -> Result<()> {
    if is_canonical_mail_tag(tag) {
        return Ok(());
    }
    if is_reserved_mail_tag(tag) {
        return Err(validation_at(
            field,
            "mail_tag_reserved",
            format!("`{tag}` is a reserved word and cannot be a tag."),
        ));
    }
    Err(validation_at(
        field,
        "mail_tag_format",
        format!(
            "A tag is a lowercase ASCII slug of at most {MAX_MAIL_TAG_CHARS} characters (`^[a-z0-9]+(-[a-z0-9]+)*$`)."
        ),
    ))
}

fn validate_handoff_hops(field: &str, hops: u8) -> Result<()> {
    if hops == 0 || hops > MAX_HANDOFF_MAX_HOPS {
        return Err(validation_at(
            field,
            "mail_handoff_max_hops",
            format!("A handoff chain allows 1 to {MAX_HANDOFF_MAX_HOPS} hops."),
        ));
    }
    Ok(())
}

fn validate_mail_handoff_target(event: &Event, body: &MailPosted) -> Result<()> {
    let own_thread = body.thread_id.as_ref().unwrap_or(&event.id);
    for (index, artifact) in body.artifacts.iter().enumerate() {
        let MailArtifact::Handoff {
            to_project,
            to_thread,
            in_reply_to,
            chain_id,
            ..
        } = artifact
        else {
            continue;
        };
        if to_project == &event.project && to_thread == own_thread {
            return Err(validation_at(
                format!("/artifacts/{index}/to_thread"),
                "mail_handoff_self",
                "A handoff goes to another thread, never to its own.",
            ));
        }
        if in_reply_to.as_ref() == Some(&event.id) || chain_id.as_ref() == Some(&event.id) {
            return Err(validation_at(
                format!("/artifacts/{index}/in_reply_to"),
                "self_reference",
                "A handoff must not answer itself.",
            ));
        }
    }
    Ok(())
}

fn validate_mail_handoff(body: &MailHandoffEvent) -> Result<()> {
    if body.action.human_only() != body.actor.is_human() {
        let who = if body.action.human_only() {
            "the human"
        } else {
            "an agent of the target project"
        };
        return Err(validation_at(
            "/action",
            "mail_handoff_actor",
            format!("Only {who} may {} a handoff.", body.action.as_str()),
        ));
    }
    if let Some(hops) = body.max_hops {
        if body.action != crate::model::handoff::HandoffAction::Approve {
            return Err(validation_at(
                "/max_hops",
                "mail_handoff_max_hops",
                "Only an approval sets a chain's hop budget.",
            ));
        }
        validate_handoff_hops("/max_hops", hops)?;
    }
    if let Some(note) = &body.note {
        strict_text("/note", note, MAX_HANDOFF_NOTE, true)?;
    }
    Ok(())
}

fn validate_mail_status(body: &MailStatusChanged) -> Result<()> {
    match &body.note {
        Some(note) => strict_text("/note", note, limits::NOTE, false),
        None => Ok(()),
    }
}

fn validate_project_declared(body: &ProjectDeclared) -> Result<()> {
    if body.title.is_none()
        && body.brief.is_none()
        && body.goal.is_none()
        && body.glyph.is_none()
        && body.archived.is_none()
        && body.icon.is_none()
    {
        return Err(validation_at(
            "/body",
            "empty_patch",
            "project.declared must contain at least one patch field.",
        ));
    }
    if let Some(icon) = &body.icon {
        icon.validate("/icon")?;
    }
    if let Some(icon) = &body.icon
        && !ICON_EXTS.contains(&icon.ext)
    {
        return Err(validation_at(
            "/icon",
            "icon_not_image",
            "A project icon must be a png, jpg, webp or svg image.",
        ));
    }
    if let Some(title) = &body.title {
        validate_text("/title", title, 1, limits::PROJECT_TITLE, false)?;
    }
    if let Some(brief) = &body.brief {
        validate_text("/brief", brief, 1, limits::PROJECT_BRIEF, false)?;
    }
    if let Some(goal) = &body.goal {
        validate_text("/goal", goal, 1, limits::PROJECT_GOAL, false)?;
    }
    if let Some(glyph) = &body.glyph
        && !PROJECT_GLYPHS.contains(&glyph.as_str())
    {
        return Err(validation_at(
            "/glyph",
            "unknown_glyph",
            format!("glyph {glyph:?} is not a project glyph."),
        )
        .with_hint(format!("Use one of: {}.", PROJECT_GLYPHS.join(", "))));
    }
    Ok(())
}

fn validate_plan_feature(body: &PlanFeature, event: &Event) -> Result<()> {
    if body.title.is_none()
        && body.depends_on.is_none()
        && body.slice.is_none()
        && body.demo_kind.is_none()
        && body.milestone.is_none()
        && body.deadline.is_none()
        && body.priority.is_none()
        && body.paused.is_none()
        && body.handoff.is_none()
        && body.kind.is_none()
        && body.watch_for.is_none()
        && body.heartbeat_s.is_none()
    {
        return Err(validation_at(
            "/body",
            "empty_patch",
            "plan.feature must contain at least one patch field.",
        ));
    }
    if let Some(title) = &body.title {
        validate_text("/title", title, 1, limits::FEATURE_TITLE, false)?;
    }
    if let Some(slice) = &body.slice {
        validate_text("/slice", slice, 1, limits::FEATURE_SLICE, false)?;
    }
    if let Some(milestone) = &body.milestone {
        validate_text("/milestone", milestone, 1, limits::FEATURE_MILESTONE, false)?;
    }
    if let Some(watch_for) = &body.watch_for {
        validate_text("/watch_for", watch_for, 1, limits::FEATURE_WATCH_FOR, false)?;
    }
    if let Some(heartbeat_s) = body.heartbeat_s
        && (heartbeat_s == 0 || heartbeat_s > crate::model::ids::MAX_SECONDS)
    {
        return Err(validation_at(
            "/heartbeat_s",
            "heartbeat_range",
            format!(
                "heartbeat_s must be 1..={}.",
                crate::model::ids::MAX_SECONDS
            ),
        ));
    }
    if let Some(depends_on) = &body.depends_on {
        if depends_on.len() > limits::FEATURE_DEPENDS_ON {
            return Err(validation_at(
                "/depends_on",
                "depends_on_limit",
                "depends_on must contain at most 64 node paths.",
            ));
        }
        let mut seen = BTreeSet::new();
        for (index, node) in depends_on.iter().enumerate() {
            if !seen.insert(node.as_str()) {
                return Err(validation_at(
                    format!("/depends_on/{index}"),
                    "duplicate_node",
                    "depends_on must not contain duplicate node paths.",
                ));
            }
        }
    }
    if let Some(priority) = body.priority
        && priority > 3
    {
        return Err(validation_at(
            "/priority",
            "priority_range",
            "priority must be 0..=3.",
        ));
    }
    if body.paused.is_some() && !event.writer.is_operator() {
        return Err(validation_at(
            "/paused",
            "human_only_field",
            "paused is human-only from the first write.",
        ));
    }
    if body.handoff.is_some() && !event.writer.is_operator() {
        return Err(validation_at(
            "/handoff",
            "human_only_field",
            "handoff is human-only from the first write.",
        ));
    }
    Ok(())
}

fn validate_work_progress(body: &WorkProgress) -> Result<()> {
    match body.status {
        WorkStatus::Started => {}
        WorkStatus::Done | WorkStatus::Verified | WorkStatus::Dropped => {
            if body.eta.is_some() {
                return Err(validation_at(
                    "/eta",
                    "eta_only_started",
                    "eta is only allowed on work.progress started.",
                ));
            }
        }
    }
    if let Some(eta) = &body.eta {
        eta.validate("/eta")?;
    }
    if body.evidence.len() > 3 {
        return Err(validation_at(
            "/evidence",
            "evidence_limit",
            "work.progress evidence must contain at most 3 results.",
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, result) in body.evidence.iter().enumerate() {
        if !seen.insert(result.criterion.as_str()) {
            return Err(validation_at(
                format!("/evidence/{index}/criterion"),
                "duplicate_criterion",
                "work.progress evidence must not repeat a criterion.",
            ));
        }
        validate_criterion_result(
            &format!("/evidence/{index}"),
            result,
            CriterionContext::Progress,
        )?;
    }
    if let Some(note) = &body.note {
        validate_text("/note", note, 1, limits::NOTE, false)?;
    }
    if body.status == WorkStatus::Verified
        && !body.evidence.iter().any(|result| {
            result.status == CheckResult::Passed
                && (result.evidence.is_some() || result.observation.is_some())
        })
    {
        return Err(validation_at(
            "/evidence",
            "verified_requires_passed_evidence",
            "work.progress verified requires at least one passed result with a blob or observation.",
        ));
    }
    Ok(())
}

fn validate_pulse(body: &Pulse) -> Result<()> {
    validate_text("/message", &body.message, 1, limits::PULSE_MESSAGE, false)?;
    if let Some(eta) = &body.eta {
        eta.validate("/eta")?;
    }
    validate_pulse_evidence(&body.evidence)
}

pub fn normalize_card_input(card: &mut serde_json::Value) -> Result<()> {
    use serde_json::Value;
    let Some(object) = card.as_object_mut() else {
        return Err(validation_at(
            "/json",
            "json_input_shape",
            "The card must be one JSON object (see `agendar schema card`).",
        ));
    };
    let inherited: Vec<(&str, Value)> = ["reversibility", "external"]
        .into_iter()
        .filter_map(|key| object.get(key).cloned().map(|value| (key, value)))
        .collect();
    if let Some(Value::Array(options)) = object.get_mut("options") {
        for option in options.iter_mut().filter_map(Value::as_object_mut) {
            for (key, value) in &inherited {
                if !option.contains_key(*key) {
                    option.insert((*key).to_owned(), value.clone());
                }
            }
        }
    }
    let mut missing: Vec<String> = Vec::new();
    let absent = |object: &serde_json::Map<String, Value>, key: &str| {
        object.get(key).is_none_or(Value::is_null)
    };
    for key in [
        "why_now",
        "question",
        "reversibility",
        "reach",
        "external",
        "domain",
        "options",
        "recommended",
        "done_when",
        "on_timeout",
    ] {
        if absent(object, key) {
            missing.push(format!("/{key}"));
        }
    }
    for (list, keys) in [
        (
            "options",
            &["id", "label", "consequence", "reversibility", "external"][..],
        ),
        ("done_when", &["id", "text"][..]),
        ("already_checked", &["text", "claim"][..]),
    ] {
        if let Some(Value::Array(items)) = object.get(list) {
            for (index, item) in items.iter().enumerate() {
                match item.as_object() {
                    Some(item) => {
                        for key in keys {
                            if absent(item, key) {
                                missing.push(format!("/{list}/{index}/{key}"));
                            }
                        }
                    }
                    None => missing.push(format!("/{list}/{index}")),
                }
            }
        }
    }
    if let Some(recommended) = object.get("recommended").and_then(Value::as_object) {
        for key in ["option", "confidence", "because"] {
            if absent(recommended, key) {
                missing.push(format!("/recommended/{key}"));
            }
        }
    }
    match missing.first() {
        None => Ok(()),
        Some(first) => Err(validation_at(
            first.clone(),
            "card_missing_fields",
            format!(
                "The card is missing {} required field{}: {}.",
                missing.len(),
                if missing.len() == 1 { "" } else { "s" },
                missing.join(", ")
            ),
        )
        .with_hint("See `agendar schema card` for a complete example; options inherit the card's reversibility and external when they omit them.")),
    }
}

pub const EVIDENCE_REF_KINDS: [&str; 5] = ["commit", "deploy", "pr", "url", "artifact"];

pub fn check_evidence_ref_kind(field: &str, kind: &str) -> Result<()> {
    if EVIDENCE_REF_KINDS.contains(&kind) {
        return Ok(());
    }
    Err(validation_at(
        field,
        "evidence_ref_kind",
        format!(
            "Unknown reference kind `{kind}`: use {}.",
            EVIDENCE_REF_KINDS.join(", ")
        ),
    )
    .with_hint("A ticket or issue link is a url (url:https://…); anything else goes in a snippet."))
}

pub fn check_evidence_input(evidence: &[PulseEvidence]) -> Result<()> {
    for (index, item) in evidence.iter().enumerate() {
        if let PulseEvidence::Ref { ref_kind, .. } = item {
            check_evidence_ref_kind(&format!("/evidence/{index}/ref_kind"), ref_kind)?;
        }
    }
    Ok(())
}

pub fn validate_pulse_evidence(evidence: &[PulseEvidence]) -> Result<()> {
    if evidence.len() > limits::PULSE_EVIDENCE_ITEMS {
        return Err(validation_at(
            "/evidence",
            "pulse_evidence_count",
            format!(
                "A pulse carries at most {} evidence items.",
                limits::PULSE_EVIDENCE_ITEMS
            ),
        ));
    }
    for (index, item) in evidence.iter().enumerate() {
        validate_one_pulse_evidence(&format!("/evidence/{index}"), item)?;
    }
    Ok(())
}

fn validate_one_pulse_evidence(prefix: &str, item: &PulseEvidence) -> Result<()> {
    let field = |name: &str| format!("{prefix}/{name}");
    match item {
        PulseEvidence::Check { label, summary, .. } => {
            strict_text(&field("label"), label, limits::EVIDENCE_LABEL, false)?;
            if let Some(summary) = summary {
                strict_text(&field("summary"), summary, limits::EVIDENCE_SUMMARY, false)?;
            }
        }
        PulseEvidence::Ref {
            ref_kind,
            value,
            label,
        } => {
            let known = matches!(
                ref_kind.as_str(),
                "commit" | "deploy" | "pr" | "url" | "artifact"
            );
            let word = (1..=limits::EVIDENCE_REF_KIND).contains(&ref_kind.len())
                && ref_kind.bytes().all(|byte| byte.is_ascii_lowercase());
            if !known && !word {
                return Err(validation_at(
                    field("ref_kind"),
                    "pulse_evidence_ref_kind",
                    "ref_kind is commit, deploy, pr, url, artifact or another lowercase word of at most 24 letters.",
                ));
            }
            strict_text(&field("value"), value, limits::EVIDENCE_REF_VALUE, false)?;
            if let Some(label) = label {
                strict_text(&field("label"), label, limits::EVIDENCE_LABEL, false)?;
            }
        }
        PulseEvidence::Snippet { title, text } => {
            if let Some(title) = title {
                strict_text(
                    &field("title"),
                    title,
                    limits::EVIDENCE_SNIPPET_TITLE,
                    false,
                )?;
            }
            if text.contains('\t') {
                return Err(validation_at(
                    field("text"),
                    "control_character",
                    format!("{} must not contain tabs.", field("text")),
                ));
            }
            strict_text(&field("text"), text, limits::EVIDENCE_SNIPPET_TEXT, true)?;
            if text.trim().lines().count() > limits::EVIDENCE_SNIPPET_LINES {
                return Err(validation_at(
                    field("text"),
                    "pulse_evidence_lines",
                    format!(
                        "A snippet is at most {} lines.",
                        limits::EVIDENCE_SNIPPET_LINES
                    ),
                ));
            }
        }
        PulseEvidence::Image { blob, alt } => {
            validate_demo_blob(&field("blob"), blob, &IMAGE_EXTS, "pulse image")?;
            strict_text(&field("alt"), alt, limits::EVIDENCE_IMAGE_ALT, false)?;
        }
    }
    Ok(())
}

pub(crate) fn strict_text(field: &str, value: &str, max: usize, multiline: bool) -> Result<()> {
    validate_text(field, value, 1, usize::MAX, multiline)?;
    let count = value.trim().chars().count();
    if count > max {
        return Err(validation_at(
            field,
            "length",
            format!("{field} is {count} characters; keep it to {max}."),
        ));
    }
    Ok(())
}

fn validate_plan_closed(body: &PlanClosed, event: &Event) -> Result<()> {
    if let Some(note) = &body.note {
        validate_note(note)?;
    }
    if let Some(by) = &body.superseded_by {
        if body.reason != crate::model::event::CloseReason::Superseded {
            return Err(validation_at(
                "/superseded_by",
                "superseded_by_needs_superseded",
                "superseded_by applies only to reason superseded.",
            ));
        }
        if event.refs.node.as_ref() == Some(by) {
            return Err(validation_at(
                "/superseded_by",
                "supersedes_itself",
                "A step cannot be superseded by itself.",
            ));
        }
    }
    Ok(())
}

fn validate_decision_ask(body: &DecisionAsk) -> Result<()> {
    validate_card(&body.card)?;
    validate_policy_evaluation(&body.policy, "/policy")
}

fn validate_decision_choice(body: &DecisionChoice, is_auto: bool) -> Result<()> {
    if is_auto && body.reason == crate::model::event::ChoiceReason::Timeout {
        return Err(validation_at(
            "/reason",
            "auto_cannot_timeout",
            "decision.auto cannot use reason timeout.",
        ));
    }
    validate_policy_evaluation(&body.policy, "/policy")
}

pub fn validate_report_text(title: &str, summary: &str) -> Result<()> {
    validate_text("/title", title, 1, limits::REPORT_TITLE, false)?;
    validate_text("/summary", summary, 1, limits::REPORT_SUMMARY, true)
}

fn validate_report_published(body: &ReportPublished) -> Result<()> {
    validate_report_text(&body.title, &body.summary)?;
    if !matches!(body.report.ext, BlobExt::Html | BlobExt::Md | BlobExt::Txt) {
        return Err(validation_at(
            "/report",
            "report_not_document",
            "A report is an html, md or txt document.",
        ));
    }
    validate_report_assets("/assets", &body.assets)?;
    Ok(())
}

fn validate_decision_withdrawn(body: &DecisionWithdrawn) -> Result<()> {
    validate_text("/reason", &body.reason, 1, 160, true)
}

fn validate_decision_answer(body: &DecisionAnswer) -> Result<()> {
    if body.done_when.is_empty() || body.done_when.len() > 3 {
        return Err(validation_at(
            "/done_when",
            "done_when_count",
            "done_when must contain 1..=3 criteria.",
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, criterion) in body.done_when.iter().enumerate() {
        if !seen.insert(criterion.id.as_str()) {
            return Err(validation_at(
                format!("/done_when/{index}/id"),
                "duplicate_criterion",
                "done_when must not repeat a criterion ID.",
            ));
        }
        validate_criterion(&format!("/done_when/{index}"), criterion)?;
    }
    if let Some(eta) = &body.expected_eta {
        eta.validate("/expected_eta")?;
    }
    if let Some(note) = &body.note {
        validate_text("/note", note, 1, 500, false)?;
    }
    let own = body.option.as_str() == crate::model::cards::OWN_OPTION;
    match (&body.own_answer, own) {
        (Some(text), true) => validate_text(
            "/own_answer",
            text,
            1,
            crate::model::cards::OWN_ANSWER_MAX,
            true,
        )?,
        (None, true) => {
            return Err(validation_at(
                "/own_answer",
                "own_answer_missing",
                "An answer in your own words needs its text.",
            ));
        }
        (Some(_), false) => {
            return Err(validation_at(
                "/own_answer",
                "own_answer_with_option",
                "own_answer goes only with option `own`.",
            ));
        }
        (None, false) => {}
    }
    Ok(())
}

fn validate_decision_ack(body: &DecisionAck) -> Result<()> {
    if body.restarted.len() > 128 {
        return Err(validation_at(
            "/restarted",
            "restarted_limit",
            "restarted must contain at most 128 node paths.",
        ));
    }
    let mut seen = BTreeSet::new();
    for (index, node) in body.restarted.iter().enumerate() {
        if !seen.insert(node.as_str()) {
            return Err(validation_at(
                format!("/restarted/{index}"),
                "duplicate_node",
                "restarted must not contain duplicate node paths.",
            ));
        }
    }
    Ok(())
}

fn validate_delivery(body: &Delivery, event: &Event) -> Result<()> {
    validate_text("/name", &body.name, 1, 80, false)?;
    if event.refs.receipt.is_none() && !body.criteria.is_empty() {
        return Err(validation_at(
            "/criteria",
            "delivery_criteria_without_receipt",
            "A delivery without a receipt must list no criteria.",
        ));
    }
    if body.demos.is_empty() || body.demos.len() > 3 {
        return Err(validation_at(
            "/demos",
            "demo_count",
            "demos must contain 1..=3 entries.",
        ));
    }
    for (index, demo) in body.demos.iter().enumerate() {
        validate_demo(&format!("/demos/{index}"), demo)?;
    }
    let mut seen = BTreeSet::new();
    for (index, result) in body.criteria.iter().enumerate() {
        if !seen.insert(result.criterion.as_str()) {
            return Err(validation_at(
                format!("/criteria/{index}/criterion"),
                "duplicate_criterion",
                "delivery criteria must not repeat a criterion.",
            ));
        }
        validate_criterion_result(
            &format!("/criteria/{index}"),
            result,
            CriterionContext::Delivery,
        )?;
    }
    validate_disclosure(&body.disclosure)?;
    validate_replies(&body.replies, event)
}

fn validate_replies(replies: &[Reply], event: &Event) -> Result<()> {
    if replies.is_empty() {
        return Ok(());
    }
    if event.refs.supersedes.is_none() {
        return Err(validation_at(
            "/replies",
            "delivery_replies_without_supersedes",
            "replies are only allowed on a delivery that supersedes another.",
        ));
    }
    if replies.len() > MAX_REVIEW_COMMENTS + 1 {
        return Err(validation_at(
            "/replies",
            "too_many_replies",
            format!(
                "A delivery carries at most {} replies: one to the reason and one per comment.",
                MAX_REVIEW_COMMENTS + 1
            ),
        ));
    }
    let mut targets = BTreeSet::new();
    for (index, reply) in replies.iter().enumerate() {
        if reply.comment == Some(0) {
            return Err(validation_at(
                format!("/replies/{index}/comment"),
                "reply_comment_out_of_range",
                "comment numbers count from 1.",
            ));
        }
        if !targets.insert(reply.comment) {
            return Err(validation_at(
                format!("/replies/{index}"),
                "duplicate_reply",
                "At most one reply per comment, and one to the reason.",
            ));
        }
        validate_text(
            &format!("/replies/{index}/text"),
            &reply.text,
            1,
            300,
            false,
        )?;
    }
    Ok(())
}

fn validate_evidence_observed(body: &EvidenceObserved, event: &Event) -> Result<()> {
    if body.finished_at < body.started_at {
        return Err(validation_at(
            "/finished_at",
            "finished_before_started",
            "finished_at must be >= started_at.",
        ));
    }
    if body.digest != body.output.sha256 {
        return Err(validation_at(
            "/digest",
            "digest_output_mismatch",
            "digest must equal output.sha256.",
        ));
    }
    body.output.validate("/output")?;
    not_svg(&body.output, "/output")?;
    if body.output.host != *event.writer.host() {
        return Err(validation_at(
            "/output/host",
            "output_host_mismatch",
            "The observing steward must own the output blob host.",
        ));
    }
    match &body.method {
        ObservationMethod::BlobDigest { .. } => {}
        ObservationMethod::Command { check_id, .. } => {
            validate_text("/method/check_id", check_id, 1, usize::MAX, false)?;
        }
    }
    validate_text("/approval_id", &body.approval_id, 1, usize::MAX, false)
}

fn validate_review_result(body: &ReviewResult) -> Result<()> {
    match body.verdict {
        ReviewVerdict::SendBack => match &body.reason {
            Some(reason) => validate_text("/reason", reason, 1, 500, true)?,
            None if body.comments.is_empty() => {
                return Err(validation_at(
                    "/reason",
                    "send_back_requires_reason",
                    "review.result send_back requires a nonblank reason or at least one comment.",
                ));
            }
            None => {}
        },
        ReviewVerdict::Accept => {
            if let Some(reason) = &body.reason {
                validate_text("/reason", reason, 1, 500, true)?;
            }
            if !body.comments.is_empty() {
                return Err(validation_at(
                    "/comments",
                    "comments_require_send_back",
                    "comments are only allowed with send_back.",
                ));
            }
        }
    }
    if body.save_rule.is_some() && body.verdict != ReviewVerdict::SendBack {
        return Err(validation_at(
            "/save_rule",
            "save_rule_requires_send_back",
            "save_rule is only allowed with send_back.",
        ));
    }
    if let Some(rule) = &body.save_rule {
        validate_rule_set(rule, "/save_rule")?;
    }
    if body.comments.len() > MAX_REVIEW_COMMENTS {
        return Err(validation_at(
            "/comments",
            "too_many_comments",
            format!("A review carries at most {MAX_REVIEW_COMMENTS} comments."),
        ));
    }
    for (index, comment) in body.comments.iter().enumerate() {
        validate_review_comment(comment, &format!("/comments/{index}"))?;
    }
    Ok(())
}

pub const MAX_REVIEW_COMMENTS: usize = 20;
pub const MAX_REVIEW_QUOTE: usize = 200;

pub fn validate_review_comment(comment: &ReviewComment, field: &str) -> Result<()> {
    validate_text(&format!("{field}/text"), &comment.text, 1, 300, false)?;
    let anchor = format!("{field}/anchor");
    if usize::from(comment.anchor.demo()) >= 3 {
        return Err(validation_at(
            format!("{anchor}/demo"),
            "demo_out_of_range",
            "A delivery has at most 3 demos; demo must be 0, 1 or 2.",
        ));
    }
    match &comment.anchor {
        ReviewAnchor::DiffLine {
            file, line, quote, ..
        } => {
            validate_text(&format!("{anchor}/file"), file, 1, 300, false)?;
            validate_anchor_line(&anchor, *line)?;
            validate_quote(&anchor, quote)?;
        }
        ReviewAnchor::TranscriptLine { line, quote, .. } => {
            validate_anchor_line(&anchor, *line)?;
            validate_quote(&anchor, quote)?;
        }
        ReviewAnchor::Region { x, y, w, h, .. } => {
            let fits = *w >= 1
                && *h >= 1
                && u32::from(*x) + u32::from(*w) <= 1000
                && u32::from(*y) + u32::from(*h) <= 1000;
            if !fits {
                return Err(validation_at(
                    anchor,
                    "region_out_of_range",
                    "A region is per-mille of the image: w and h at least 1, x+w and y+h at most 1000.",
                ));
            }
        }
    }
    Ok(())
}

fn validate_anchor_line(anchor: &str, line: u32) -> Result<()> {
    if line == 0 {
        return Err(validation_at(
            format!("{anchor}/line"),
            "line_out_of_range",
            "Lines are numbered from 1.",
        ));
    }
    Ok(())
}

fn validate_quote(anchor: &str, quote: &str) -> Result<()> {
    let field = format!("{anchor}/quote");
    if quote.chars().count() > MAX_REVIEW_QUOTE {
        return Err(validation_at(
            field,
            "length",
            format!("A quote is at most {MAX_REVIEW_QUOTE} characters."),
        ));
    }
    if quote.chars().any(|c| c.is_control() && c != '\t') {
        return Err(validation_at(
            field,
            "control_character",
            "A quote must not contain control characters other than tab.",
        ));
    }
    Ok(())
}

fn validate_session_continued(body: &SessionContinued) -> Result<()> {
    if body.session == body.previous {
        return Err(validation_at(
            "/previous",
            "session_continues_itself",
            "A session cannot continue itself.",
        ));
    }
    Ok(())
}

pub fn validate_session_linked(body: &SessionLinked) -> Result<()> {
    if body.parent.is_none() && body.model.is_none() && body.effort.is_none() {
        return Err(validation_at(
            "/",
            "session_link_empty",
            "session.linked states at least one of parent, model or effort.",
        ));
    }
    if body.parent.as_ref() == Some(&body.agent.session) {
        return Err(validation_at(
            "/parent",
            "session_parent_itself",
            "A session cannot be its own parent.",
        ));
    }
    if let Some(model) = &body.model
        && !crate::model::usage::is_usage_model(model)
    {
        return Err(validation_at(
            "/model",
            "session_model",
            "/model is 1 to 64 letters, digits, `.`, `_`, `:` or `-`.",
        ));
    }
    if let Some(effort) = &body.effort
        && !crate::model::is_effort_label(effort)
    {
        return Err(validation_at(
            "/effort",
            "session_effort",
            format!(
                "/effort is 1 to {} lowercase letters, digits, `-` or `_`.",
                crate::model::MAX_EFFORT_CHARS
            ),
        ));
    }
    Ok(())
}

fn validate_session_observed(body: &SessionObserved) -> Result<()> {
    let key = &body.observer_key;
    if key.is_empty()
        || key.len() > MAX_OBSERVED_LABEL_CHARS
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
    {
        return Err(validation_at(
            "/observer_key",
            "observer_key",
            format!(
                "/observer_key is 1 to {MAX_OBSERVED_LABEL_CHARS} letters, digits, `-`, `_`, `.` or `:`."
            ),
        ));
    }
    if let Some(worktree) = &body.worktree {
        validate_observed_label("/worktree", worktree)?;
        if worktree.starts_with(['/', '\\']) || worktree.contains("..") || worktree.contains(':') {
            return Err(validation_at(
                "/worktree",
                "worktree_path",
                "/worktree is a branch or folder name, never a path.",
            ));
        }
    }
    if let Some(context) = &body.context {
        validate_observed_label("/context", context)?;
    }
    Ok(())
}

fn validate_usage_reported(body: &crate::model::usage::UsageReported) -> Result<()> {
    use crate::model::usage::MAX_USAGE_ROWS;
    validate_usage_header(body.parser, &body.partial, body.buckets.len())?;
    for (index, bucket) in body.buckets.iter().enumerate() {
        validate_usage_bucket(index, bucket.start, bucket.rows.len(), MAX_USAGE_ROWS)?;
        for (row_index, row) in bucket.rows.iter().enumerate() {
            validate_usage_row(&format!("/buckets/{index}/rows/{row_index}"), row)?;
        }
    }
    Ok(())
}

fn validate_usage_by_session(body: &crate::model::usage::UsageBySession) -> Result<()> {
    use crate::model::usage::MAX_SESSION_ROWS;
    validate_usage_header(body.parser, &body.partial, body.buckets.len())?;
    for (index, bucket) in body.buckets.iter().enumerate() {
        validate_usage_bucket(index, bucket.start, bucket.rows.len(), MAX_SESSION_ROWS)?;
        let mut seen = BTreeSet::new();
        for (row_index, row) in bucket.rows.iter().enumerate() {
            let at = format!("/buckets/{index}/rows/{row_index}");
            validate_usage_row(&at, &row.usage())?;
            if !seen.insert((&row.session, &row.harness, &row.model)) {
                return Err(validation_at(
                    &at,
                    "usage_duplicate_row",
                    "A bucket names each (session, harness, model) once.",
                ));
            }
        }
    }
    Ok(())
}

fn validate_usage_header(parser: u32, partial: &[String], buckets: usize) -> Result<()> {
    use crate::model::usage::{MAX_USAGE_BUCKETS, MAX_USAGE_PARTIAL, is_usage_reason};
    if parser == 0 {
        return Err(validation_at(
            "/parser",
            "usage_parser",
            "/parser is at least 1.",
        ));
    }
    if partial.len() > MAX_USAGE_PARTIAL {
        return Err(validation_at(
            "/partial",
            "usage_partial",
            format!("/partial names at most {MAX_USAGE_PARTIAL} reasons."),
        ));
    }
    for (at, reason) in partial.iter().enumerate() {
        if !is_usage_reason(reason) {
            return Err(validation_at(
                format!("/partial/{at}"),
                "usage_partial",
                "A partial reason is 1 to 64 of `a-z`, `0-9`, `_`, `:` or `-`.",
            ));
        }
    }
    if buckets == 0 || buckets > MAX_USAGE_BUCKETS {
        return Err(validation_at(
            "/buckets",
            "usage_buckets",
            format!("/buckets holds 1 to {MAX_USAGE_BUCKETS} hours."),
        ));
    }
    Ok(())
}

fn validate_usage_bucket(
    index: usize,
    start: crate::model::ids::UtcTime,
    rows: usize,
    max_rows: usize,
) -> Result<()> {
    use crate::model::usage::USAGE_HOUR_MS;
    if start.millis().rem_euclid(USAGE_HOUR_MS) != 0 {
        return Err(validation_at(
            format!("/buckets/{index}/start"),
            "usage_bucket_start",
            "A bucket starts on a whole UTC hour.",
        ));
    }
    if rows == 0 || rows > max_rows {
        return Err(validation_at(
            format!("/buckets/{index}/rows"),
            "usage_rows",
            format!("A bucket holds 1 to {max_rows} rows."),
        ));
    }
    Ok(())
}

fn validate_usage_row(at: &str, row: &crate::model::usage::UsageBucketRow) -> Result<()> {
    use crate::model::usage::{MAX_USAGE_COUNT, is_usage_harness, is_usage_model};
    if !is_usage_harness(&row.harness) {
        return Err(validation_at(
            format!("{at}/harness"),
            "usage_harness",
            "A harness is 1 to 32 of `a-z`, `0-9`, `_` or `-`.",
        ));
    }
    if !is_usage_model(&row.model) {
        return Err(validation_at(
            format!("{at}/model"),
            "usage_model",
            "A model is 1 to 64 of `A-Z`, `a-z`, `0-9`, `.`, `_`, `:` or `-`.",
        ));
    }
    let counts = [
        row.requests,
        row.input,
        row.cache_write,
        row.cache_read,
        row.output,
        row.reasoning.unwrap_or(0),
    ];
    if counts.iter().any(|count| *count > MAX_USAGE_COUNT) {
        return Err(validation_at(
            at,
            "usage_count",
            "A usage count is at most 2^44.",
        ));
    }
    if row.reasoning.unwrap_or(0) > row.output {
        return Err(validation_at(
            format!("{at}/reasoning"),
            "usage_reasoning",
            "/reasoning is part of /output and never larger.",
        ));
    }
    Ok(())
}

fn validate_observed_label(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() || value != value.trim() {
        return Err(validation_at(
            field,
            "blank_string",
            format!("{field} must not be blank or padded."),
        ));
    }
    if value.chars().count() > MAX_OBSERVED_LABEL_CHARS {
        return Err(validation_at(
            field,
            "length",
            format!("{field} is at most {MAX_OBSERVED_LABEL_CHARS} characters."),
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(validation_at(
            field,
            "control_character",
            format!("{field} must not contain control characters."),
        ));
    }
    Ok(())
}

pub(crate) fn validate_note(note: &str) -> Result<()> {
    validate_text("/note", note, 1, limits::NOTE, false)
}

fn validate_need_snoozed(body: &NeedSnoozed, event: &Event) -> Result<()> {
    let need = &body.need;
    if need.is_empty() || need != need.trim() {
        return Err(validation_at(
            "/need",
            "blank_string",
            "/need must be the id of a Needs-you row.",
        ));
    }
    if need.chars().count() > MAX_NEED_ID_CHARS {
        return Err(validation_at(
            "/need",
            "length",
            format!("/need is at most {MAX_NEED_ID_CHARS} characters."),
        ));
    }
    if need.chars().any(char::is_control) {
        return Err(validation_at(
            "/need",
            "control_character",
            "/need must not contain control characters.",
        ));
    }
    if body.until.millis() - event.ts.millis() > MAX_SNOOZE_MS {
        return Err(validation_at(
            "/until",
            "snooze_too_long",
            "A snooze can last at most seven days.",
        ));
    }
    Ok(())
}

fn validate_session_lost(_body: &SessionLost) -> Result<()> {
    Ok(())
}

fn validate_delivered(_body: &Delivered) -> Result<()> {
    Ok(())
}

fn validate_rule_set(body: &RuleSet, prefix: &str) -> Result<()> {
    validate_text(&join_field(prefix, "text"), &body.text, 1, 500, false)
}

fn validate_policy_set(body: &PolicySet) -> Result<()> {
    validate_budget(&body.budget)?;
    let cells = &body.cells;
    if cells.irreversible_local != Mode::Ask {
        return Err(locked_irreversible("/cells/irreversible_local"));
    }
    if cells.irreversible_wide != Mode::Ask {
        return Err(locked_irreversible("/cells/irreversible_wide"));
    }
    let expected = match body.preset {
        Preset::Balanced => Some(PolicyCells {
            easy_local: Mode::Auto,
            easy_wide: Mode::Assume,
            costly_local: Mode::Assume,
            costly_wide: Mode::Ask,
            irreversible_local: Mode::Ask,
            irreversible_wide: Mode::Ask,
        }),
        Preset::Strict => Some(PolicyCells {
            easy_local: Mode::Ask,
            easy_wide: Mode::Ask,
            costly_local: Mode::Ask,
            costly_wide: Mode::Ask,
            irreversible_local: Mode::Ask,
            irreversible_wide: Mode::Ask,
        }),
        Preset::Autopilot => Some(PolicyCells {
            easy_local: Mode::Auto,
            easy_wide: Mode::Auto,
            costly_local: Mode::Assume,
            costly_wide: Mode::Assume,
            irreversible_local: Mode::Ask,
            irreversible_wide: Mode::Ask,
        }),
        Preset::Custom => None,
    };
    if let Some(expected) = expected {
        check_cell("/cells/easy_local", cells.easy_local, expected.easy_local)?;
        check_cell("/cells/easy_wide", cells.easy_wide, expected.easy_wide)?;
        check_cell(
            "/cells/costly_local",
            cells.costly_local,
            expected.costly_local,
        )?;
        check_cell(
            "/cells/costly_wide",
            cells.costly_wide,
            expected.costly_wide,
        )?;
        check_cell(
            "/cells/irreversible_local",
            cells.irreversible_local,
            expected.irreversible_local,
        )?;
        check_cell(
            "/cells/irreversible_wide",
            cells.irreversible_wide,
            expected.irreversible_wide,
        )?;
        let expected_timeouts = !matches!(body.preset, Preset::Strict);
        if body.allow_timeouts != expected_timeouts {
            return Err(validation_at(
                "/allow_timeouts",
                "preset_timeout_mismatch",
                "allow_timeouts must match the selected preset; use preset=custom to edit it.",
            ));
        }
    }
    Ok(())
}

fn locked_irreversible(field: &str) -> AgendarError {
    validation_at(
        field,
        "locked_irreversible_cell",
        "Irreversible policy cells are locked to ask.",
    )
}

fn check_cell(field: &str, actual: Mode, expected: Mode) -> Result<()> {
    if actual != expected {
        return Err(validation_at(
            field,
            "preset_cells_mismatch",
            "Policy cells must match the selected preset; use preset=custom to edit them.",
        ));
    }
    Ok(())
}

fn validate_budget(budget: &Budget) -> Result<()> {
    if !(1..=1000).contains(&budget.max_speculative_features) {
        return Err(validation_at(
            "/budget/max_speculative_features",
            "budget_bounds",
            "max_speculative_features must be 1..=1000.",
        ));
    }
    if !(1..=100).contains(&budget.max_pending_slices) {
        return Err(validation_at(
            "/budget/max_pending_slices",
            "budget_bounds",
            "max_pending_slices must be 1..=100.",
        ));
    }
    if !(60..=604_800).contains(&budget.max_demo_gap_s) {
        return Err(validation_at(
            "/budget/max_demo_gap_s",
            "budget_bounds",
            "max_demo_gap_s must be 60..=604800.",
        ));
    }
    Ok(())
}

fn validate_policy_evaluation(policy: &PolicyEvaluation, prefix: &str) -> Result<()> {
    if policy.effective < policy.requested {
        return Err(validation_at(
            join_field(prefix, "effective"),
            "effective_below_requested",
            "policy.effective must not be lower than policy.requested.",
        ));
    }
    for (index, hit) in policy.heuristic_hits.iter().enumerate() {
        validate_text(
            &join_field(prefix, &format!("heuristic_hits/{index}")),
            hit,
            1,
            usize::MAX,
            false,
        )?;
    }
    for (index, reason) in policy.budget.reasons.iter().enumerate() {
        validate_text(
            &join_field(prefix, &format!("budget/reasons/{index}")),
            reason,
            1,
            usize::MAX,
            false,
        )?;
    }
    Ok(())
}

fn validate_card(card: &DecisionCard) -> Result<()> {
    validate_text(
        "/card/why_now",
        &card.why_now,
        1,
        limits::CARD_WHY_NOW,
        false,
    )?;
    validate_text(
        "/card/question",
        &card.question,
        1,
        limits::CARD_QUESTION,
        false,
    )?;
    if card.options.len() < 2 || card.options.len() > 4 {
        return Err(validation_at(
            "/card/options",
            "option_count",
            "A decision card must have 2..=4 options.",
        ));
    }
    let mut option_ids = BTreeSet::new();
    for (index, option) in card.options.iter().enumerate() {
        if !option_ids.insert(option.id.as_str()) {
            return Err(validation_at(
                format!("/card/options/{index}/id"),
                "duplicate_option",
                "Decision option IDs must be unique.",
            ));
        }
        let field = format!("/card/options/{index}");
        if option.id.as_str() == crate::model::cards::OWN_OPTION {
            return Err(validation_at(
                format!("{field}/id"),
                "reserved_option",
                "Option id `own` is reserved for the human's own answer.",
            ));
        }
        validate_text(
            &format!("{field}/label"),
            &option.label,
            1,
            limits::OPTION_LABEL,
            false,
        )?;
        validate_text(
            &format!("{field}/consequence"),
            &option.consequence,
            1,
            limits::OPTION_CONSEQUENCE,
            false,
        )?;
        if let Some(cost) = &option.cost {
            validate_text(
                &format!("{field}/cost"),
                cost,
                1,
                limits::OPTION_COST,
                false,
            )?;
        }
        if let Some(eta) = &option.eta {
            eta.validate(&format!("{field}/eta"))?;
        }
        if let Some(icon) = &option.icon
            && !ICON_NAMES.contains(&icon.as_str())
        {
            return Err(validation_at(
                format!("{field}/icon"),
                "unknown_icon",
                format!("Option icon {icon:?} is not in the icon set."),
            )
            .with_hint(format!(
                "Use one of: {}; or leave icon out.",
                ICON_NAMES.join(", ")
            )));
        }
        if let Some(image) = &option.image {
            validate_demo_blob(
                &format!("{field}/image"),
                image,
                &IMAGE_EXTS,
                "option image",
            )?;
        }
    }
    if !option_ids.contains(card.recommended.option.as_str()) {
        return Err(validation_at(
            "/card/recommended/option",
            "unknown_recommendation",
            "recommended.option must name an option on this card.",
        ));
    }
    validate_text(
        "/card/recommended/because",
        &card.recommended.because,
        1,
        limits::RECOMMENDED_BECAUSE,
        false,
    )?;
    if card.already_checked.len() > 3 {
        return Err(validation_at(
            "/card/already_checked",
            "facts_limit",
            "already_checked must contain at most 3 facts.",
        ));
    }
    for (index, fact) in card.already_checked.iter().enumerate() {
        validate_fact(&format!("/card/already_checked/{index}"), fact)?;
    }
    if card.done_when.is_empty() || card.done_when.len() > 3 {
        return Err(validation_at(
            "/card/done_when",
            "done_when_count",
            "done_when must contain 1..=3 criteria.",
        ));
    }
    let mut criterion_ids = BTreeSet::new();
    for (index, criterion) in card.done_when.iter().enumerate() {
        if !criterion_ids.insert(criterion.id.as_str()) {
            return Err(validation_at(
                format!("/card/done_when/{index}/id"),
                "duplicate_criterion",
                "done_when must not repeat a criterion ID.",
            ));
        }
        validate_criterion(&format!("/card/done_when/{index}"), criterion)?;
    }
    if let Some(evidence) = &card.evidence {
        validate_card_evidence(evidence)?;
    }
    if let Some(report) = &card.report {
        report.validate("/card/report")?;
        not_svg(report, "/card/report")?;
    }
    validate_card_media("/card/media", &card.media)?;
    Ok(())
}

pub fn validate_card_input(card: &DecisionCard) -> Result<()> {
    validate_card(card)
}

fn validate_card_evidence(evidence: &CardEvidence) -> Result<()> {
    match evidence {
        CardEvidence::Bullets { items } => {
            if items.is_empty() || items.len() > 3 {
                return Err(validation_at(
                    "/card/evidence/items",
                    "bullets_count",
                    "Bullets evidence must contain 1..=3 items.",
                ));
            }
            for (index, item) in items.iter().enumerate() {
                validate_text(
                    &format!("/card/evidence/items/{index}"),
                    item,
                    1,
                    120,
                    false,
                )?;
            }
        }
        CardEvidence::Table { rows } => {
            if rows.is_empty() || rows.len() > 4 {
                return Err(validation_at(
                    "/card/evidence/rows",
                    "table_rows",
                    "Table evidence must contain 1..=4 rows.",
                ));
            }
            let columns = rows[0].len();
            if columns == 0 || columns > 4 {
                return Err(validation_at(
                    "/card/evidence/rows/0",
                    "table_columns",
                    "Table evidence rows must contain 1..=4 cells.",
                ));
            }
            for (row_index, row) in rows.iter().enumerate() {
                if row.len() != columns {
                    return Err(validation_at(
                        format!("/card/evidence/rows/{row_index}"),
                        "table_columns",
                        "Table evidence rows must have equal columns.",
                    ));
                }
                for (cell_index, cell) in row.iter().enumerate() {
                    validate_text(
                        &format!("/card/evidence/rows/{row_index}/{cell_index}"),
                        cell,
                        1,
                        120,
                        false,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn validate_criterion(field: &str, criterion: &Criterion) -> Result<()> {
    validate_text(
        &format!("{field}/text"),
        &criterion.text,
        1,
        limits::CRITERION_TEXT,
        false,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CriterionContext {
    Progress,
    Delivery,
}

fn validate_criterion_result(
    field: &str,
    result: &CriterionResult,
    context: CriterionContext,
) -> Result<()> {
    if let Some(evidence) = &result.evidence {
        evidence.validate(&format!("{field}/evidence"))?;
        not_svg(evidence, &format!("{field}/evidence"))?;
    }
    match context {
        CriterionContext::Delivery => {
            if result.claim == Claim::Seen {
                return Err(validation_at(
                    format!("{field}/claim"),
                    "delivery_seen_requires_later_observation",
                    "Delivery criteria must claim agent_says and omit observation.",
                ));
            }
            if result.observation.is_some() {
                return Err(validation_at(
                    format!("{field}/observation"),
                    "delivery_observation_forbidden",
                    "Delivery criteria must omit observation.",
                ));
            }
        }
        CriterionContext::Progress => match result.claim {
            Claim::Seen => {
                if result.observation.is_none() {
                    return Err(validation_at(
                        format!("{field}/observation"),
                        "seen_requires_observation",
                        "claim seen requires a matching observation reference.",
                    ));
                }
            }
            Claim::AgentSays => {
                if result.observation.is_some() {
                    return Err(validation_at(
                        format!("{field}/observation"),
                        "agent_says_forbids_observation",
                        "claim agent_says must omit observation.",
                    ));
                }
            }
        },
    }
    Ok(())
}

fn validate_fact(field: &str, fact: &crate::model::cards::Fact) -> Result<()> {
    validate_text(
        &format!("{field}/text"),
        &fact.text,
        1,
        limits::FACT_TEXT,
        false,
    )?;
    match fact.claim {
        Claim::Seen => {
            if fact.observation.is_none() {
                return Err(validation_at(
                    format!("{field}/observation"),
                    "seen_requires_observation",
                    "claim seen requires a matching observation reference.",
                ));
            }
        }
        Claim::AgentSays => {
            if fact.observation.is_some() {
                return Err(validation_at(
                    format!("{field}/observation"),
                    "agent_says_forbids_observation",
                    "claim agent_says must omit observation.",
                ));
            }
        }
    }
    Ok(())
}

const IMAGE_EXTS: [BlobExt; 4] = [BlobExt::Png, BlobExt::Jpg, BlobExt::Webp, BlobExt::Gif];
const POSTER_EXTS: [BlobExt; 3] = [BlobExt::Png, BlobExt::Jpg, BlobExt::Webp];
fn not_svg(blob: &BlobRef, field: &str) -> Result<()> {
    if blob.ext == BlobExt::Svg {
        return Err(validation_at(
            format!("{field}/ext"),
            "svg_icon_only",
            "SVG is accepted only as a project icon.",
        ));
    }
    Ok(())
}

pub const ICON_EXTS: [BlobExt; 4] = [BlobExt::Png, BlobExt::Jpg, BlobExt::Webp, BlobExt::Svg];
const TEXT_EXTS: [BlobExt; 3] = [BlobExt::Txt, BlobExt::Md, BlobExt::Html];
const VIDEO_EXTS: [BlobExt; 2] = [BlobExt::Mp4, BlobExt::Webm];
const MP4_EXTS: [BlobExt; 1] = [BlobExt::Mp4];

fn validate_gif_size(field: &str, blob: &BlobRef) -> Result<()> {
    if blob.ext == BlobExt::Gif && blob.bytes > crate::model::MAX_GIF_BYTES {
        return Err(validation_at(
            format!("{field}/bytes"),
            "gif_size",
            format!(
                "An animated GIF must be at most {} bytes (10 MiB); got {}.",
                crate::model::MAX_GIF_BYTES,
                blob.bytes
            ),
        ));
    }
    Ok(())
}

fn validate_mp4_blob(field: &str, blob: &BlobRef, what: &str) -> Result<()> {
    validate_demo_blob(field, blob, &MP4_EXTS, what)?;
    if blob.bytes > crate::model::MAX_VIDEO_BYTES {
        return Err(validation_at(
            format!("{field}/bytes"),
            "video_size",
            format!(
                "A {what} must be at most {} bytes (25 MiB); got {}.",
                crate::model::MAX_VIDEO_BYTES,
                blob.bytes
            ),
        ));
    }
    Ok(())
}

fn validate_media_blob(field: &str, blob: &BlobRef, what: &str) -> Result<()> {
    if blob.ext == BlobExt::Mp4 {
        validate_mp4_blob(field, blob, what)
    } else {
        validate_demo_blob(field, blob, &IMAGE_EXTS, what)
    }
}

fn validate_report_asset_name(field: &str, name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > crate::model::MAX_REPORT_ASSET_NAME
        || name == "."
        || name == ".."
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || !ch.is_ascii())
    {
        return Err(validation_at(
            field,
            "report_asset_name",
            format!(
                "{field} must be 1..={} ASCII filename characters with no spaces or path separators.",
                crate::model::MAX_REPORT_ASSET_NAME
            ),
        ));
    }
    Ok(())
}

pub fn validate_report_assets(field: &str, assets: &[crate::model::ReportAsset]) -> Result<()> {
    if assets.len() > crate::model::MAX_REPORT_ASSETS {
        return Err(validation_at(
            field,
            "report_asset_count",
            format!(
                "A report carries at most {} media assets.",
                crate::model::MAX_REPORT_ASSETS
            ),
        ));
    }
    let mut names = BTreeSet::new();
    for (index, asset) in assets.iter().enumerate() {
        let item_field = format!("{field}/{index}");
        validate_report_asset_name(&format!("{item_field}/name"), &asset.name)?;
        if !names.insert(asset.name.as_str()) {
            return Err(validation_at(
                format!("{item_field}/name"),
                "report_asset_duplicate",
                format!("Report asset `{}` appears twice.", asset.name),
            ));
        }
        validate_media_blob(&format!("{item_field}/blob"), &asset.blob, "report asset")?;
        if let Some(poster) = &asset.poster {
            if asset.blob.ext != BlobExt::Mp4 {
                return Err(validation_at(
                    format!("{item_field}/poster"),
                    "poster_requires_video",
                    "Only an mp4 video asset may carry a poster image.",
                ));
            }
            validate_demo_blob(
                &format!("{item_field}/poster"),
                poster,
                &POSTER_EXTS,
                "report video poster",
            )?;
        }
        if let Some(caption) = &asset.caption {
            strict_text(
                &format!("{item_field}/caption"),
                caption,
                MAX_MAIL_CAPTION,
                false,
            )?;
        }
    }
    Ok(())
}

fn validate_card_media(field: &str, media: &[crate::model::CardMedia]) -> Result<()> {
    if media.len() > crate::model::MAX_CARD_MEDIA {
        return Err(validation_at(
            field,
            "card_media_count",
            format!(
                "A decision card carries at most {} media items.",
                crate::model::MAX_CARD_MEDIA
            ),
        ));
    }
    for (index, item) in media.iter().enumerate() {
        let item_field = format!("{field}/{index}");
        validate_media_blob(&format!("{item_field}/blob"), &item.blob, "card media")?;
        if let Some(poster) = &item.poster {
            if item.blob.ext != BlobExt::Mp4 {
                return Err(validation_at(
                    format!("{item_field}/poster"),
                    "poster_requires_video",
                    "Only an mp4 video item may carry a poster image.",
                ));
            }
            validate_demo_blob(
                &format!("{item_field}/poster"),
                poster,
                &POSTER_EXTS,
                "card video poster",
            )?;
        }
        if let Some(caption) = &item.caption {
            strict_text(
                &format!("{item_field}/caption"),
                caption,
                MAX_MAIL_CAPTION,
                false,
            )?;
        }
    }
    Ok(())
}

fn validate_demo_blob(field: &str, blob: &BlobRef, allowed: &[BlobExt], what: &str) -> Result<()> {
    blob.validate(field)?;
    if !allowed.contains(&blob.ext) {
        let allowed: Vec<&str> = allowed.iter().map(|ext| ext.as_str()).collect();
        return Err(validation_at(
            format!("{field}/ext"),
            "demo_extension_mismatch",
            format!(
                "A {what} requires a {} blob; got `{}`.",
                allowed.join(", "),
                blob.ext.as_str()
            ),
        ));
    }
    validate_gif_size(field, blob)?;
    Ok(())
}

fn validate_demo_check(field: &str, check: &crate::model::cards::DemoCheck) -> Result<()> {
    if check.argv.is_empty() || check.argv.len() > 32 {
        return Err(validation_at(
            format!("{field}/argv"),
            "check_argv_count",
            "A proposed check needs 1..=32 argv entries.",
        ));
    }
    for (index, argument) in check.argv.iter().enumerate() {
        validate_text(&format!("{field}/argv/{index}"), argument, 1, 4096, false)?;
    }
    validate_text(&format!("{field}/cwd"), &check.cwd, 1, 1024, false)?;
    if !(1..=120).contains(&check.timeout_s) {
        return Err(validation_at(
            format!("{field}/timeout_s"),
            "check_timeout",
            "A proposed check timeout must be 1..=120 seconds.",
        ));
    }
    Ok(())
}

fn validate_demo(field: &str, demo: &Demo) -> Result<()> {
    match demo {
        Demo::Screenshot(body) => {
            validate_demo_blob(
                &format!("{field}/body/blob"),
                &body.blob,
                &IMAGE_EXTS,
                "screenshot demo",
            )?;
            validate_text(&format!("{field}/body/alt"), &body.alt, 1, 160, false)?;
            if let Some(check) = &body.check {
                validate_demo_check(&format!("{field}/body/check"), check)?;
            }
        }
        Demo::CliTranscript(body) => {
            validate_demo_blob(
                &format!("{field}/body/blob"),
                &body.blob,
                &TEXT_EXTS,
                "CLI transcript demo",
            )?;
            if let Some(check) = &body.check {
                validate_demo_check(&format!("{field}/body/check"), check)?;
            }
        }
        Demo::PreviewUrl(body) => {
            validate_preview_url(&format!("{field}/body/url"), &body.url)?;
        }
        Demo::Recording(body) => {
            validate_demo_blob(
                &format!("{field}/body/blob"),
                &body.blob,
                &VIDEO_EXTS,
                "recording demo",
            )?;
            validate_demo_blob(
                &format!("{field}/body/poster"),
                &body.poster,
                &IMAGE_EXTS,
                "recording poster",
            )?;
        }
        Demo::Diff(body) => validate_diff_demo(field, body)?,
    }
    Ok(())
}

pub const DIFF_SHOWN_MAX: usize = 12;
pub const DIFF_OMITTED_MAX: usize = 200;

fn validate_diff_demo(field: &str, body: &crate::model::cards::DiffDemo) -> Result<()> {
    validate_demo_blob(
        &format!("{field}/body/blob"),
        &body.blob,
        &[BlobExt::Txt],
        "diff demo",
    )?;
    let commit = &body.commit;
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(validation_at(
            format!("{field}/body/commit"),
            "diff_commit",
            "A diff demo commit must be a full 40-character lowercase hex sha.",
        ));
    }
    if body.shown.is_empty() || body.shown.len() > DIFF_SHOWN_MAX {
        return Err(validation_at(
            format!("{field}/body/shown"),
            "diff_shown_count",
            format!("A diff demo shows 1..={DIFF_SHOWN_MAX} hunks."),
        ));
    }
    for (index, shown) in body.shown.iter().enumerate() {
        let at = format!("{field}/body/shown/{index}");
        validate_text(&format!("{at}/path"), &shown.path, 1, 300, false)?;
        validate_text(&format!("{at}/why"), &shown.why, 1, 160, false)?;
        if shown.hunk == 0 {
            return Err(validation_at(
                format!("{at}/hunk"),
                "diff_hunk_index",
                "A hunk index is 1-based.",
            ));
        }
    }
    if body.omitted.len() > DIFF_OMITTED_MAX {
        return Err(validation_at(
            format!("{field}/body/omitted"),
            "diff_omitted_count",
            format!("A diff demo lists at most {DIFF_OMITTED_MAX} omitted files."),
        ));
    }
    for (index, file) in body.omitted.iter().enumerate() {
        validate_text(
            &format!("{field}/body/omitted/{index}/path"),
            &file.path,
            1,
            300,
            false,
        )?;
    }
    Ok(())
}

fn validate_preview_url(field: &str, value: &str) -> Result<()> {
    if value.trim().chars().count() > 2048 {
        return Err(validation_at(
            field,
            "length",
            format!("{field} must be at most 2048 characters."),
        ));
    }
    validate_text(field, value, 1, 2048, false)?;
    let url = url::Url::parse(value)
        .map_err(|_| validation_at(field, "preview_url_invalid", "Preview URL must be valid."))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(validation_at(
            field,
            "preview_url_scheme",
            "Preview URL must use http or https.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(validation_at(
            field,
            "preview_url_credentials",
            "Preview URL must not contain credentials.",
        ));
    }
    if url.host_str().is_none() {
        return Err(validation_at(
            field,
            "preview_url_host",
            "Preview URL must contain a host.",
        ));
    }
    Ok(())
}

fn validate_disclosure(disclosure: &crate::model::cards::Disclosure) -> Result<()> {
    for (name, values) in [
        ("proven", &disclosure.proven),
        ("not_proven_yet", &disclosure.not_proven_yet),
        ("faked_for_now", &disclosure.faked_for_now),
    ] {
        if values.len() > 10 {
            return Err(validation_at(
                format!("/disclosure/{name}"),
                "disclosure_limit",
                "Each disclosure list must contain at most 10 strings.",
            ));
        }
        for (index, value) in values.iter().enumerate() {
            validate_text(&format!("/disclosure/{name}/{index}"), value, 1, 240, true)?;
        }
    }
    Ok(())
}

fn validate_text(field: &str, value: &str, min: usize, max: usize, multiline: bool) -> Result<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(validation_at(
            field,
            "blank_string",
            format!("{field} must not be blank."),
        ));
    }
    let count = trimmed.chars().count();
    if count < min {
        return Err(validation_at(
            field,
            "length",
            format!("{field} must be at least {min} characters after trimming; got {count}."),
        ));
    }
    if max != usize::MAX && count > grace(max) {
        return Err(validation_at(
            field,
            "length",
            format!(
                "{field} is {count} characters; keep it to {max} (up to {} is accepted).",
                grace(max)
            ),
        )
        .with_hint(format!(
            "Shorten {field} by {} or more characters: keep the essentials and move detail to a note, a report or another field.",
            count - grace(max)
        )));
    }
    for character in value.chars() {
        if character == '\0' {
            return Err(validation_at(
                field,
                "control_character",
                format!("{field} must not contain NUL."),
            ));
        }
        if character == '\n' || character == '\t' {
            if multiline {
                continue;
            }
            return Err(validation_at(
                field,
                "control_character",
                format!("{field} must not contain LF or tab."),
            ));
        }
        if character.is_control() {
            return Err(validation_at(
                field,
                "control_character",
                format!("{field} must not contain control characters."),
            ));
        }
    }
    Ok(())
}

fn join_field(prefix: &str, name: &str) -> String {
    if prefix == "/" {
        format!("/{name}")
    } else {
        format!("{prefix}/{name}")
    }
}

fn validate_body_references(event: &Event) -> Result<()> {
    for (field, id) in body_references(&event.payload) {
        if !event.refs.causes.contains(&id) {
            return Err(validation_at(
                field,
                "body_reference_missing_from_causes",
                "Body event references must also appear in refs.causes.",
            ));
        }
    }
    Ok(())
}

fn body_references(payload: &EventPayload) -> Vec<(String, EventId)> {
    let mut references = Vec::new();
    match payload {
        EventPayload::DecisionAsk(body) => {
            for (index, fact) in body.card.already_checked.iter().enumerate() {
                if let Some(observation) = &fact.observation {
                    references.push((
                        format!("/card/already_checked/{index}/observation"),
                        observation.clone(),
                    ));
                }
            }
            if let Some(policy_event) = &body.policy.policy_event {
                references.push(("/policy/policy_event".to_owned(), policy_event.clone()));
            }
        }
        EventPayload::DecisionAssumed(body) | EventPayload::DecisionAuto(body) => {
            if let Some(policy_event) = &body.policy.policy_event {
                references.push(("/policy/policy_event".to_owned(), policy_event.clone()));
            }
        }
        EventPayload::MailPosted(body) => {
            if let Some(thread) = &body.thread_id {
                references.push(("/thread_id".to_owned(), thread.clone()));
            }
        }
        EventPayload::MailEdited(MailEdited {
            thread_id,
            message_id,
            ..
        })
        | EventPayload::MailReacted(MailReacted {
            thread_id,
            message_id,
            ..
        }) => {
            references.push(("/thread_id".to_owned(), thread_id.clone()));
            references.push(("/message_id".to_owned(), message_id.clone()));
        }
        EventPayload::MailStatusChanged(body) => {
            references.push(("/thread_id".to_owned(), body.thread_id.clone()));
        }
        EventPayload::MailRead(body) => {
            references.push(("/thread_id".to_owned(), body.thread_id.clone()));
            references.push(("/read_up_to".to_owned(), body.read_up_to.clone()));
        }
        EventPayload::MailArchived(MailArchived { thread_id, .. })
        | EventPayload::MailDeleted(MailDeleted { thread_id }) => {
            references.push(("/thread_id".to_owned(), thread_id.clone()));
        }
        EventPayload::MailTagged(body) => {
            for (index, assignment) in body.assignments.iter().enumerate() {
                references.push((
                    format!("/assignments/{index}/thread_id"),
                    assignment.thread_id.clone(),
                ));
            }
        }
        EventPayload::WakeRequested(body) => {
            if let Some(thread) = body.trigger.thread() {
                references.push(("/trigger/thread_id".to_owned(), thread.clone()));
            }
        }
        EventPayload::WakeLifecycle(body) => match &body.request_id {
            Some(request) => references.push(("/request_id".to_owned(), request.clone())),
            None => {
                if let Some(thread) = body.trigger.thread() {
                    references.push(("/trigger/thread_id".to_owned(), thread.clone()));
                }
            }
        },
        EventPayload::WorkProgress(body) => {
            for (index, result) in body.evidence.iter().enumerate() {
                if let Some(observation) = &result.observation {
                    references.push((
                        format!("/evidence/{index}/observation"),
                        observation.clone(),
                    ));
                }
            }
        }
        _ => {}
    }
    references
}

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer
            .deserialize_any(StrictValueVisitor)
            .map(StrictValue)
    }
}

struct StrictValueVisitor;

impl<'de> Visitor<'de> for StrictValueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Err(E::custom("floats are not permitted"))
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Err(E::custom("null is not permitted"))
    }

    fn visit_none<E>(self) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        Err(E::custom("null is not permitted"))
    }

    fn visit_seq<A>(self, mut access: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(value) = access.next_element::<StrictValue>()? {
            values.push(value.0);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A>(self, mut access: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut object = Map::new();
        while let Some(key) = access.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom(format!("duplicate object key `{key}`")));
            }
            let value = access.next_value::<StrictValue>()?;
            object.insert(key, value.0);
        }
        Ok(Value::Object(object))
    }
}

fn json_depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(json_depth).max().unwrap_or(0),
        Value::Object(map) => 1 + map.values().map(json_depth).max().unwrap_or(0),
        _ => 1,
    }
}
