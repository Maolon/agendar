#![forbid(unsafe_code)]

use agendar_core::model::{
    DeliveryState, Harness, NeedsKind, NeedsYouItem, ProjectState, ReviewStatus,
};
use agendar_core::reduce::activity::{ActivityItem, ActorKind, harness_label};
use agendar_core::reduce::stats::ProjectStats as CoreStats;
use agendar_core::runtime::usage::{TokenUsage as CoreTokens, UsageCoverage as CoreCoverage};

use super::shared::{count, harness_name, step_title};
use super::{
    ActivityKind, ActivityRow, CalibrationRow, DeliveryRow, HarnessTokenUsage, ProjectStats,
    ReviewState, TokenUsage, UsageCoverage,
};

const HARNESSES: [Harness; 10] = [
    Harness::ClaudeCode,
    Harness::Codex,
    Harness::Generic,
    Harness::Pi,
    Harness::Herdr,
    Harness::OpenCode,
    Harness::Cursor,
    Harness::Dsh,
    Harness::Agy,
    Harness::Gemini,
];

fn kind(item: &ActivityItem) -> ActivityKind {
    if item.point.is_some() {
        return ActivityKind::Other;
    }
    let key = item.msg.as_ref().map(|msg| msg.key.as_str());
    match item.icon {
        "bot" => ActivityKind::SessionStarted,
        "refresh-cw" => ActivityKind::SessionBack,
        "pause-circle" => ActivityKind::SessionEnded,
        "target" => ActivityKind::ProjectDescribed,
        "git-branch" => ActivityKind::PlanUpdated,
        "clock" => ActivityKind::Started,
        "check" => ActivityKind::Finished,
        "x" if key == Some("act.withdrew") => ActivityKind::Withdrawn,
        "x" => ActivityKind::Dropped,
        "radio" => ActivityKind::Update,
        "help-circle" => ActivityKind::Asked,
        "user" => ActivityKind::Answered,
        "badge-check" => ActivityKind::Applied,
        "file-text" => ActivityKind::Report,
        _ => ActivityKind::Other,
    }
}

pub(super) fn activity_row(project: &ProjectState, item: &ActivityItem) -> ActivityRow {
    let harness = (item.actor_kind == ActorKind::Agent)
        .then(|| {
            HARNESSES
                .into_iter()
                .find(|harness| harness_label(*harness) == item.actor)
        })
        .flatten();
    ActivityRow {
        at: item.ts.to_string(),
        kind: kind(item),
        text: item.text.clone(),
        msg_json: item
            .msg
            .as_ref()
            .and_then(|msg| serde_json::to_string(msg).ok()),
        detail: item.detail.clone(),
        node: item.node.as_ref().map(|node| node.as_str().to_owned()),
        step_title: item.node.as_ref().map(|node| step_title(project, node)),
        actor: item.actor.clone(),
        harness: harness.map(harness_name),
        by_owner: item.actor_kind == ActorKind::Human,
        events: item.count,
        has_report: item.report.is_some(),
        point_id: item.point.as_ref().map(ToString::to_string),
        attempt: item.attempt.as_ref().map(ToString::to_string),
        delivery_id: item.delivery.as_ref().map(ToString::to_string),
        proof: item
            .evidence
            .iter()
            .map(|entry| {
                use agendar_core::model::PulseEvidence::*;
                let (label, passed, detail) = match entry {
                    Check {
                        label,
                        passed,
                        summary,
                    } => (label.clone(), Some(*passed), summary.clone()),
                    Ref {
                        ref_kind,
                        value,
                        label,
                    } => (
                        label.clone().unwrap_or_else(|| ref_kind.clone()),
                        None,
                        Some(value.clone()),
                    ),
                    Snippet { title, text } => {
                        (title.clone().unwrap_or_default(), None, Some(text.clone()))
                    }
                    Image { alt, .. } => (alt.clone(), None, None),
                };
                super::ActivityProof {
                    label,
                    passed,
                    detail,
                }
            })
            .collect(),
    }
}

pub(super) fn project_stats(stats: &CoreStats) -> ProjectStats {
    ProjectStats {
        agents_running: stats.agents_running,
        agents_idle: stats.agents_idle,
        agents_stalled: stats.agents_stalled,
        finished_24h: stats.finished_24h,
        agent_ms_24h: stats.agent_ms_24h,
        median_step_ms: stats.median_step_ms,
        timed_steps: stats.timed_steps,
        instant_excluded: stats.instant_excluded,
        tokens: stats.tokens.as_ref().map(token_usage),
    }
}

fn token_usage(usage: &CoreTokens) -> TokenUsage {
    TokenUsage {
        input: usage.input,
        cache_write: usage.cache_write,
        cache_read: usage.cache_read,
        output: usage.output,
        reasoning: usage.reasoning,
        coverage: match usage.coverage {
            CoreCoverage::Complete => UsageCoverage::Complete,
            CoreCoverage::Partial => UsageCoverage::Partial,
            CoreCoverage::Unavailable => UsageCoverage::Unavailable,
        },
        partial_reasons: usage.partial_reasons.clone(),
        through: usage.through.map(|at| at.to_string()),
        by_harness: usage
            .by_harness
            .iter()
            .map(|row| HarnessTokenUsage {
                harness: row.harness.clone(),
                input: row.input,
                cache_write: row.cache_write,
                cache_read: row.cache_read,
                output: row.output,
                reasoning: row.reasoning,
                requests: row.requests,
            })
            .collect(),
    }
}

pub(super) fn calibration(project: &ProjectState) -> Vec<CalibrationRow> {
    project
        .summary
        .calibration
        .iter()
        .map(|row| CalibrationRow {
            harness: harness_name(row.harness),
            samples: row.samples,
            ratio_milli: row.ratio_milli,
        })
        .collect()
}

pub(super) const fn review_state(status: ReviewStatus) -> ReviewState {
    match status {
        ReviewStatus::Pending => ReviewState::Pending,
        ReviewStatus::Accepted => ReviewState::Accepted,
        ReviewStatus::SentBack => ReviewState::SentBack,
    }
}

pub(super) fn review_need<'a>(
    project: &'a ProjectState,
    delivery: &DeliveryState,
) -> Option<&'a NeedsYouItem> {
    project
        .needs_you
        .iter()
        .find(|need| need.kind == NeedsKind::Review && need.source == delivery.id)
}

pub(super) fn delivery_rows(project: &ProjectState) -> Vec<DeliveryRow> {
    project
        .deliveries
        .values()
        .rev()
        .filter(|delivery| delivery.superseded_by.is_none())
        .map(|delivery| delivery_row(project, delivery))
        .collect()
}

pub(super) fn delivery_row(project: &ProjectState, delivery: &DeliveryState) -> DeliveryRow {
    DeliveryRow {
        delivery_id: delivery.id.as_str().to_owned(),
        name: delivery.name.clone(),
        node: delivery.node.as_str().to_owned(),
        step_title: step_title(project, &delivery.node),
        review: review_state(delivery.review),
        need_id: review_need(project, delivery).map(|need| need.id.clone()),
        demos: count(delivery.demos.len()),
    }
}
