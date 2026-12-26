use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::event::{Event, EventPayload, WorkStatus};
use crate::model::handoff::HandoffAction;
use crate::model::ids::{EventId, Harness, HostId, NodePath, SessionId, UtcTime};
use crate::model::mail::MailArtifact;
use crate::model::state::{Progress, ProjectState, ReviewStatus};
use crate::pricing::{PriceMix, TableInfo, WindowPrice};
use crate::reduce::calibration::MIN_SAMPLE_MS;
use crate::reduce::usage_rollup::PricedUsage;
use crate::runtime::usage::TokenUsage;

const DAY_MS: i64 = 86_400_000;

pub const STATS_EVENT_WINDOW: usize = 2_000;

const MAX_STEP_RUNS: usize = 160;
const MAX_HUMAN_WAITS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepRun {
    pub node: NodePath,
    pub title: String,
    pub session: SessionId,
    pub harness: Harness,
    pub host: HostId,
    pub started_at: UtcTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<UtcTime>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HumanWait {
    pub id: EventId,
    pub kind: String,
    pub label: String,
    pub host: HostId,
    pub asked_at: UtcTime,
    pub answered_at: UtcTime,
    pub wait_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<EventId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DailyFinished {
    pub day: UtcTime,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HarnessStepSummary {
    pub harness: Harness,
    pub sessions: u32,
    pub timed_steps: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub median_step_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_finished_at: Option<UtcTime>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReviewSummary {
    pub accepted: u32,
    pub sent_back: u32,
    pub corrected: u32,
    pub instant_excluded: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TokenHour {
    pub start: UtcTime,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelTokenUsage {
    pub harness: String,
    pub model: String,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    pub requests: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<PriceMix>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priced_as: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub price_approx: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TokenSlot {
    pub start: UtcTime,
    pub harness: String,
    pub new_tokens: u64,
    pub cache_read: u64,
    pub requests: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tokens_no_price: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TokenHostSource {
    pub host: HostId,
    pub is_local: bool,
    pub has_logs: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<UtcTime>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ProjectAnalytics {
    pub steps: Vec<StepRun>,
    pub waits: Vec<HumanWait>,
    pub daily_finished: Vec<DailyFinished>,
    pub by_harness: Vec<HarnessStepSummary>,
    pub reviews: ReviewSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_hours_24h: Vec<TokenHour>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_models_24h: Vec<ModelTokenUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_models_7d: Vec<ModelTokenUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_models_30d: Vec<ModelTokenUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_slots: Vec<TokenSlot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_hosts: Vec<TokenHostSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_7d: Option<TokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_30d: Option<TokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_24h: Option<WindowPrice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_7d: Option<WindowPrice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_30d: Option<WindowPrice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattributed_24h: Option<PricedUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattributed_7d: Option<PricedUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattributed_30d: Option<PricedUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_table: Option<TableInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_sessions_24h: Vec<crate::reduce::usage_sessions::SessionTokenUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_sessions_7d: Vec<crate::reduce::usage_sessions::SessionTokenUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub token_sessions_30d: Vec<crate::reduce::usage_sessions::SessionTokenUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectStats {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub delivery_usage: BTreeMap<EventId, super::delivery_usage::DeliveryUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_elapsed_ms: Option<u64>,
    pub agents_running: u32,
    pub agents_idle: u32,
    pub agents_stalled: u32,
    pub finished_24h: u32,
    pub agent_ms_24h: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub median_step_ms: Option<u64>,
    pub timed_steps: u32,
    pub instant_excluded: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<TokenUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forecast: Option<crate::reduce::forecast::Forecast>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analytics: Option<ProjectAnalytics>,
}

struct StartedAttempt {
    started_at: UtcTime,
    node: Option<NodePath>,
    session: SessionId,
    harness: Harness,
    host: HostId,
    note: Option<String>,
    owners: BTreeSet<SessionId>,
}

fn trim_note(note: Option<&str>) -> Option<String> {
    let text = note?.trim();
    if text.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= 160 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    Some(out)
}

fn median_u64(values: &mut [u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let n = values.len();
    Some(if n.is_multiple_of(2) {
        (values[n / 2 - 1] + values[n / 2]) / 2
    } else {
        values[n / 2]
    })
}

fn utc_day_start_ms(ms: i64) -> i64 {
    ms - ms.rem_euclid(DAY_MS)
}

pub fn build(project: &ProjectState, events: &[Event], now: UtcTime) -> ProjectStats {
    let mut started: BTreeMap<EventId, StartedAttempt> = BTreeMap::new();
    let mut durations: Vec<u64> = Vec::new();
    let mut step_runs: Vec<StepRun> = Vec::new();
    let mut harness_durations: BTreeMap<Harness, (Vec<u64>, Option<UtcTime>)> = BTreeMap::new();
    let mut instant = 0_u32;
    let mut finished_24h = 0_u32;
    let mut agent_ms_24h = 0_u64;

    let today_start = utc_day_start_ms(now.millis());
    let first_day_start = today_start - 6 * DAY_MS;
    let mut daily_counts = [0_u32; 7];

    let mut record = |attempt: StartedAttempt, at: UtcTime, done_note: Option<&str>| {
        if attempt
            .node
            .as_ref()
            .and_then(|node| project.features.get(node))
            .is_some_and(|feature| feature.kind.is_watch())
        {
            return;
        }
        let elapsed = u64::try_from(at.millis() - attempt.started_at.millis()).unwrap_or(0);
        if elapsed < MIN_SAMPLE_MS {
            instant += 1;
            return;
        }
        durations.push(elapsed);
        let h_entry = harness_durations.entry(attempt.harness).or_default();
        h_entry.0.push(elapsed);
        h_entry.1 = Some(h_entry.1.map_or(at, |prev| prev.max(at)));

        if now.millis() - at.millis() <= DAY_MS {
            finished_24h += 1;
            agent_ms_24h = agent_ms_24h.saturating_add(elapsed);
        }
        let day_start = utc_day_start_ms(at.millis());
        if day_start >= first_day_start && day_start <= today_start {
            let idx = usize::try_from((day_start - first_day_start) / DAY_MS).unwrap_or(0);
            if idx < daily_counts.len() {
                daily_counts[idx] = daily_counts[idx].saturating_add(1);
            }
        }
        if let Some(node) = attempt.node {
            let title = project
                .features
                .get(&node)
                .map(|f| f.title.clone())
                .unwrap_or_else(|| node.as_str().to_owned());
            let note = trim_note(done_note).or(attempt.note);
            step_runs.push(StepRun {
                node,
                title,
                session: attempt.session,
                harness: attempt.harness,
                host: attempt.host,
                started_at: attempt.started_at,
                finished_at: Some(at),
                duration_ms: elapsed,
                note,
            });
        }
    };

    let starts: Vec<&Event> = events
        .iter()
        .filter(|event| {
            matches!(&event.payload, EventPayload::WorkProgress(body) if body.status == WorkStatus::Started)
        })
        .collect();
    let owner_dropped: BTreeSet<&EventId> = events
        .iter()
        .filter(|event| {
            matches!(
                event.payload,
                EventPayload::PlanDropped(_)
                    | EventPayload::PlanClosed(_)
                    | EventPayload::PlanReopened(_)
            )
        })
        .flat_map(|drop| {
            let closed = |start: &&&Event| {
                start.project == drop.project
                    && start.refs.node == drop.refs.node
                    && !start.refs.causes.contains(&drop.id)
            };
            starts
                .iter()
                .filter(closed)
                .filter(|start| {
                    !starts
                        .iter()
                        .any(|later| closed(&later) && later.refs.causes.contains(&start.id))
                })
                .map(|start| &start.id)
                .collect::<Vec<_>>()
        })
        .collect();

    let mut asks: BTreeMap<EventId, (UtcTime, String, Option<NodePath>)> = BTreeMap::new();
    let mut answered_asks: BTreeSet<EventId> = BTreeSet::new();
    let mut handoff_posts: BTreeMap<EventId, (UtcTime, EventId)> = BTreeMap::new();
    let mut approved_handoffs: BTreeSet<EventId> = BTreeSet::new();
    let mut waits: Vec<HumanWait> = Vec::new();
    let wait_cutoff = now.millis() - 30 * DAY_MS;

    for event in events {
        match &event.payload {
            EventPayload::SessionContinued(body) => {
                for attempt in started.values_mut() {
                    if attempt.owners.contains(&body.previous) {
                        attempt.owners.insert(body.session.clone());
                    }
                }
            }
            EventPayload::WorkProgress(body) => match body.status {
                WorkStatus::Started => {
                    started.insert(
                        event.id.clone(),
                        StartedAttempt {
                            started_at: event.ts,
                            node: event.refs.node.clone(),
                            session: body.agent.session.clone(),
                            harness: body.agent.harness,
                            host: event.writer.host().clone(),
                            note: trim_note(body.note.as_deref()),
                            owners: BTreeSet::from([body.agent.session.clone()]),
                        },
                    );
                }
                WorkStatus::Done | WorkStatus::Verified => {
                    let Some(attempt_id) = event.refs.attempt.as_ref() else {
                        continue;
                    };
                    if owner_dropped.contains(attempt_id) {
                        continue;
                    }
                    let Some(attempt) = started.remove(attempt_id) else {
                        continue;
                    };
                    if !attempt.owners.contains(&body.agent.session) {
                        continue;
                    }
                    record(attempt, event.ts, body.note.as_deref());
                }
                WorkStatus::Dropped => {
                    started.remove(event.refs.attempt.as_ref().unwrap_or(&event.id));
                }
            },
            EventPayload::DecisionAsk(body) => {
                asks.insert(
                    event.id.clone(),
                    (
                        event.ts,
                        body.card.question.clone(),
                        event.refs.node.clone(),
                    ),
                );
            }
            EventPayload::DecisionAnswer(_) => {
                if let Some(ask_id) = event.refs.ask.as_ref()
                    && answered_asks.insert(ask_id.clone())
                    && event.ts.millis() >= wait_cutoff
                    && let Some((asked_at, question, node)) = asks.get(ask_id)
                {
                    let wait_ms = u64::try_from(event.ts.millis() - asked_at.millis()).unwrap_or(0);
                    waits.push(HumanWait {
                        id: ask_id.clone(),
                        kind: "decision".to_owned(),
                        label: question.clone(),
                        host: event.writer.host().clone(),
                        asked_at: *asked_at,
                        answered_at: event.ts,
                        wait_ms,
                        node: node.clone(),
                        thread_id: None,
                    });
                }
            }
            EventPayload::MailPosted(body) => {
                if body
                    .artifacts
                    .iter()
                    .any(|a| matches!(a, MailArtifact::Handoff { .. }))
                {
                    let thread_id = body.thread_id.clone().unwrap_or_else(|| event.id.clone());
                    handoff_posts.insert(event.id.clone(), (event.ts, thread_id));
                }
            }
            EventPayload::MailHandoff(body) => {
                if body.action == HandoffAction::Approve
                    && approved_handoffs.insert(body.handoff_id.clone())
                    && event.ts.millis() >= wait_cutoff
                    && let Some((asked_at, thread_id)) = handoff_posts.get(&body.handoff_id)
                {
                    let wait_ms = u64::try_from(event.ts.millis() - asked_at.millis()).unwrap_or(0);
                    waits.push(HumanWait {
                        id: body.handoff_id.clone(),
                        kind: "handoff".to_owned(),
                        label: "approved handoff".to_owned(),
                        host: event.writer.host().clone(),
                        asked_at: *asked_at,
                        answered_at: event.ts,
                        wait_ms,
                        node: None,
                        thread_id: Some(thread_id.clone()),
                    });
                }
            }
            _ => {}
        }
    }

    for feature in project.features.values() {
        if feature.progress != Progress::Done || feature.owner_close.is_some() {
            continue;
        }
        let Some(attempt_id) = feature.attempt.as_ref() else {
            continue;
        };
        if !crate::reduce::settle::accepted_by_owner(project, attempt_id) {
            continue;
        }
        let Some(attempt) = started.remove(attempt_id) else {
            continue;
        };
        let delivered = events
            .iter()
            .filter(|event| matches!(event.payload, EventPayload::Delivery(_)))
            .filter(|event| {
                project.deliveries.get(&event.id).is_some_and(|delivery| {
                    &delivery.attempt == attempt_id && delivery.superseded_by.is_none()
                })
            })
            .map(|event| event.ts)
            .max();
        if let Some(at) = delivered {
            record(attempt, at, None);
        }
    }

    for feature in project.features.values() {
        if feature.kind.is_watch() || feature.progress != Progress::Doing || feature.paused {
            continue;
        }
        let Some(attempt_id) = feature.attempt.as_ref() else {
            continue;
        };
        let (started_at, session, harness, host, note) = if let Some(open) = started.get(attempt_id)
        {
            (
                open.started_at,
                open.session.clone(),
                open.harness,
                open.host.clone(),
                open.note.clone(),
            )
        } else if let Some(session_id) = feature.session.as_ref()
            && let Some(session) = project.sessions.get(session_id)
            && let Some(claim) = feature.claim.as_ref()
        {
            (
                claim.since,
                session.id.clone(),
                session.harness,
                session.host.clone(),
                None,
            )
        } else {
            continue;
        };
        let duration_ms = u64::try_from(now.millis() - started_at.millis()).unwrap_or(0);
        step_runs.push(StepRun {
            node: feature.node.clone(),
            title: feature.title.clone(),
            session,
            harness,
            host,
            started_at,
            finished_at: None,
            duration_ms,
            note,
        });
    }

    step_runs.sort_by(|left, right| {
        left.started_at
            .cmp(&right.started_at)
            .then_with(|| left.node.cmp(&right.node))
    });
    if step_runs.len() > MAX_STEP_RUNS {
        step_runs.drain(0..(step_runs.len() - MAX_STEP_RUNS));
    }

    waits.sort_by(|left, right| {
        left.answered_at
            .cmp(&right.answered_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    if waits.len() > MAX_HUMAN_WAITS {
        waits.drain(0..(waits.len() - MAX_HUMAN_WAITS));
    }

    let median_step_ms = median_u64(&mut durations);

    let mut session_counts: BTreeMap<Harness, u32> = BTreeMap::new();
    let mut harness_last_seen: BTreeMap<Harness, UtcTime> = BTreeMap::new();
    for session in project.sessions.values() {
        *session_counts.entry(session.harness).or_insert(0) += 1;
        let last = harness_last_seen
            .entry(session.harness)
            .or_insert(session.last_event_ts);
        *last = (*last).max(session.last_event_ts);
    }
    let all_harnesses: BTreeSet<Harness> = session_counts
        .keys()
        .copied()
        .chain(harness_durations.keys().copied())
        .chain(project.summary.calibration.iter().map(|c| c.harness))
        .collect();
    let mut by_harness: Vec<HarnessStepSummary> = all_harnesses
        .into_iter()
        .map(|harness| {
            let (mut durs, last_done) = harness_durations
                .remove(&harness)
                .unwrap_or_else(|| (Vec::new(), None));
            let timed_steps = u32::try_from(durs.len()).unwrap_or(u32::MAX);
            let median = median_u64(&mut durs);
            let last_finished_at = last_done.or_else(|| harness_last_seen.get(&harness).copied());
            HarnessStepSummary {
                harness,
                sessions: session_counts.get(&harness).copied().unwrap_or(0),
                timed_steps,
                median_step_ms: median,
                last_finished_at,
            }
        })
        .collect();
    by_harness.sort_by(|left, right| {
        right
            .timed_steps
            .cmp(&left.timed_steps)
            .then_with(|| right.sessions.cmp(&left.sessions))
            .then_with(|| left.harness.cmp(&right.harness))
    });

    let daily_finished: Vec<DailyFinished> = (0..7_i64)
        .filter_map(|offset| {
            let day = crate::runtime::usage::utc_from_millis(first_day_start + offset * DAY_MS)?;
            Some(DailyFinished {
                day,
                count: daily_counts[offset as usize],
            })
        })
        .collect();

    let mut reviews = ReviewSummary {
        instant_excluded: instant,
        ..ReviewSummary::default()
    };
    for delivery in project.deliveries.values() {
        if delivery.superseded_by.is_some() {
            continue;
        }
        match delivery.review {
            ReviewStatus::Accepted => reviews.accepted = reviews.accepted.saturating_add(1),
            ReviewStatus::SentBack => reviews.sent_back = reviews.sent_back.saturating_add(1),
            ReviewStatus::Pending => {}
        }
    }
    for feature in project.features.values() {
        if feature.correction.is_some()
            || feature.owner_drop.is_some()
            || feature.owner_close.is_some()
        {
            reviews.corrected = reviews.corrected.saturating_add(1);
        }
    }

    let mut bound_working = BTreeSet::new();
    let mut moving_steps = 0usize;
    for feature in project.features.values() {
        if !feature.paused && crate::reduce::motion::is_moving(feature) {
            moving_steps += 1;
            if let Some(session) = &feature.session {
                bound_working.insert(session);
            }
        }
    }
    let observed_working = project
        .observed_agents
        .iter()
        .filter(|agent| agent.state == crate::model::ObservedState::Working)
        .count();
    let bound_running = u32::try_from(bound_working.len()).unwrap_or(u32::MAX);
    let agents_running = u32::try_from((bound_working.len() + observed_working).max(moving_steps))
        .unwrap_or(u32::MAX);
    ProjectStats {
        delivery_usage: super::delivery_usage::build(project, events),
        running_elapsed_ms: starts
            .iter()
            .filter(|e| {
                e.project == project.summary.slug
                    && e.refs
                        .node
                        .as_ref()
                        .and_then(|n| project.features.get(n))
                        .is_some_and(|f| {
                            f.attempt.as_ref() == Some(&e.id)
                                && f.progress == Progress::Doing
                                && !f.kind.is_watch()
                        })
            })
            .map(|e| e.ts)
            .min()
            .and_then(|start| u64::try_from(now.millis() - start.millis()).ok()),
        agents_running,
        agents_idle: project.summary.active_agents.saturating_sub(bound_running),
        agents_stalled: project.summary.stalled_agents,
        finished_24h,
        agent_ms_24h,
        median_step_ms,
        timed_steps: u32::try_from(durations.len()).unwrap_or(u32::MAX),
        instant_excluded: instant,
        tokens: None,
        forecast: crate::reduce::forecast::forecast(project, &durations, now),
        analytics: Some(ProjectAnalytics {
            steps: step_runs,
            waits,
            daily_finished,
            by_harness,
            reviews,
            ..ProjectAnalytics::default()
        }),
    }
}
