#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::OnceLock;

use agendar_core::index::query::{
    recent_project_events, usage_by_session_events, usage_reported_events,
};
use agendar_core::model::state::{Lease, Liveness, SessionRole};
use agendar_core::model::{
    CloseReason, DecisionLifecycle, DecisionState, Event, EventId, EventPayload, FeatureState,
    NodePath, Progress, ProjectState, PulseEvidence, ReceiptSource, ReportState, Resource,
    ResourceAction, SessionId, SessionState, UtcTime,
};
use agendar_core::pricing::{Pricer, WindowPrice};
use agendar_core::reduce::activity;
use agendar_core::reduce::attention::is_active_need;
use agendar_core::reduce::motion::{self, Motion, Stall};
use agendar_core::reduce::stats::{self, ModelTokenUsage, STATS_EVENT_WINDOW};
use agendar_core::reduce::usage_rollup::{LOOKBACK_MS, project_token_analytics};
use agendar_core::reduce::usage_sessions::{SessionTokenUsage, project_session_analytics};
use agendar_core::service::Fresh;

use super::activity::{activity_row, delivery_row};
use super::demo::attachment;
use super::mail::{domain_str, report_kind_str};
use super::read::{plan_order, step_row, time_window};
use super::shared::{count, harness_name, not_found, project_slug, step_title};
use super::{
    AgentCard, AgentDetail, AgentPresence, AgentRole, AgentWork, ClaimHold, DayCount, DecisionRow,
    DecisionStanding, EtaWindow, EvidenceImage, FfiError, ModelUsage, ProjectDetail, ReportAsset,
    ReportRow, ResourceChangeRow, ResourceRow, RuleRow, Session, StepDetail, StepEnd, StepEndKind,
    StepEta, StepRow, ThreadLink, TimelineEntry, UsageWindow,
};

pub const TIMELINE_MAX: usize = 200;
const RESOURCE_HISTORY_MAX: usize = 40;

impl Session {
    pub fn step_detail(&self, project: String, node: String) -> Result<StepDetail, FfiError> {
        let slug = project_slug("/project", &project)?;
        let fresh = self.cached()?;
        let state = self.service.project(&fresh, &slug)?;
        let feature = NodePath::parse(&node)
            .ok()
            .and_then(|path| state.features.get(&path))
            .ok_or_else(|| not_found("Step", &node))?;
        let current = feature.attempt.as_ref();
        let (timeline, timeline_total) = timeline(
            state,
            fresh.events.iter().filter(|event| {
                event.project == slug && node_of(state, event) == Some(&feature.node)
            }),
            current,
        );
        let started_at = current
            .and_then(|id| fresh.events.iter().find(|event| &event.id == id))
            .map(|event| event.ts.to_string());
        let steps = |nodes: &[NodePath]| -> Vec<StepRow> {
            nodes
                .iter()
                .filter_map(|node| state.features.get(node))
                .map(step_row)
                .collect()
        };
        let unfinished = matches!(feature.progress, Progress::Planned | Progress::Doing);
        let dropped = feature.progress == Progress::Dropped;
        let abandoned = feature.progress == Progress::Doing
            && feature
                .claim
                .as_ref()
                .is_some_and(|claim| claim.state != Lease::Held);
        Ok(StepDetail {
            project: slug.as_str().to_owned(),
            project_title: state.summary.title.clone(),
            row: step_row(feature),
            slice: feature.slice.clone(),
            demo_kind: wire(serde_json::to_value(feature.demo_kind)),
            hold: feature.claim.as_ref().map(|claim| match claim.state {
                Lease::Held => ClaimHold::Held,
                Lease::Stalled => ClaimHold::Stalled,
                Lease::Free => ClaimHold::Free,
            }),
            sync_lag: feature.claim.as_ref().is_some_and(|claim| claim.sync_lag),
            started_at,
            eta: feature.eta.as_ref().map(|eta| StepEta {
                claimed: EtaWindow {
                    min_s: eta.agent_range.min_s.get(),
                    max_s: eta.agent_range.max_s.get(),
                },
                claimed_finish: time_window(&eta.agent_finish),
                likely_finish: eta.likely_finish.as_ref().map(time_window),
                ratio_milli: eta.ratio_milli,
                paused: eta.paused,
            }),
            end: step_end(state, feature),
            agent: feature
                .session
                .as_ref()
                .and_then(|id| state.sessions.get(id))
                .map(|session| self.agent_card(state, session, &[])),
            depends_on: steps(&feature.depends_on),
            unblocks: steps(&feature.unblocks),
            timeline,
            timeline_total,
            deliveries: state
                .deliveries
                .values()
                .rev()
                .filter(|delivery| delivery.node == feature.node)
                .map(|delivery| delivery_row(state, delivery))
                .collect(),
            decisions: decisions(&fresh, state, |decision, _| decision.node == feature.node),
            reports: state
                .reports
                .iter()
                .filter(|report| report.node.as_ref() == Some(&feature.node))
                .map(|report| report_row(state, report))
                .collect(),
            points: super::points::rows(state)
                .into_iter()
                .filter(|point| point.node == feature.node.as_str())
                .collect(),
            threads: threads(state, &feature.node),
            can_complete: unfinished || dropped,
            can_drop: unfinished,
            can_supersede: unfinished,
            can_reopen: dropped || feature.owner_close.is_some() || abandoned,
        })
    }

    pub fn agent_detail(&self, project: String, session: String) -> Result<AgentDetail, FfiError> {
        let slug = project_slug("/project", &project)?;
        let fresh = self.cached()?;
        let state = self.service.project(&fresh, &slug)?;
        let agent = SessionId::parse(&session)
            .ok()
            .and_then(|id| state.sessions.get(&id))
            .ok_or_else(|| not_found("Agent", &session))?;
        let usage = self.session_usage(&fresh, state);
        let of = |rows: &[SessionTokenUsage]| {
            rows.iter()
                .find(|row| row.session.as_ref() == Some(&agent.id))
                .cloned()
        };
        let month = of(&usage.sessions_30d);
        let (timeline, timeline_total) = timeline(
            state,
            fresh
                .events
                .iter()
                .filter(|event| event.project == slug && event.writer.session() == Some(&agent.id)),
            None,
        );
        let mut steps: Vec<&FeatureState> = plan_order(&state.features)
            .into_iter()
            .filter(|feature| feature.session.as_ref() == Some(&agent.id))
            .collect();
        steps.sort_by_key(|feature| feature.progress.is_terminal());
        let card = |id: &SessionId| {
            state
                .sessions
                .get(id)
                .map(|session| self.agent_card(state, session, &usage.sessions_7d))
        };
        Ok(AgentDetail {
            project: slug.as_str().to_owned(),
            project_title: state.summary.title.clone(),
            card: self.agent_card(state, agent, &usage.sessions_7d),
            parent: agent.parent.as_ref().and_then(card),
            children: agent.children.iter().filter_map(card).collect(),
            day: of(&usage.sessions_24h).as_ref().map(session_window),
            month: month.as_ref().map(session_window),
            models: month.map_or_else(Vec::new, |row| model_rows(&row.models)),
            steps: steps.into_iter().map(step_row).collect(),
            decisions: decisions(&fresh, state, |_, ask| {
                ask.is_some_and(|event| event.writer.session() == Some(&agent.id))
            }),
            timeline,
            timeline_total,
        })
    }

    pub fn project_detail(&self, slug: String) -> Result<ProjectDetail, FfiError> {
        let slug = project_slug("/slug", &slug)?;
        let fresh = self.cached()?;
        let state = self.service.project(&fresh, &slug)?;
        let events =
            recent_project_events(&fresh.index, &slug, STATS_EVENT_WINDOW).unwrap_or_default();
        let analytics = stats::build(state, &events, fresh.now)
            .analytics
            .unwrap_or_default();
        let reported =
            usage_reported_events(&fresh.index, &slug, fresh.now.add_millis(-LOOKBACK_MS))
                .unwrap_or_default();
        let tokens = project_token_analytics(
            Some(self.service.host()),
            None,
            false,
            &reported,
            fresh.now,
            Some(pricer()),
        );
        let sessions = self.session_usage(&fresh, state);
        let mut agents: Vec<AgentCard> = state
            .sessions
            .values()
            .map(|session| self.agent_card(state, session, &sessions.sessions_7d))
            .collect();
        agents.sort_by(|left, right| {
            (agent_rank(left), &right.last_event).cmp(&(agent_rank(right), &left.last_event))
        });
        let mut waits: Vec<u64> = analytics.waits.iter().map(|wait| wait.wait_ms).collect();
        waits.sort_unstable();
        Ok(ProjectDetail {
            slug: slug.as_str().to_owned(),
            agents,
            decisions: decisions(&fresh, state, |_, _| true),
            reports: state
                .reports
                .iter()
                .map(|report| report_row(state, report))
                .collect(),
            rules: state
                .rules
                .iter()
                .map(|rule| RuleRow {
                    id: rule.value.rule_id.as_str().to_owned(),
                    text: rule.value.text.clone(),
                    enabled: rule.value.enabled,
                })
                .collect(),
            daily_finished: analytics
                .daily_finished
                .iter()
                .map(|day| DayCount {
                    day: day.day.to_string(),
                    count: day.count,
                })
                .collect(),
            accepted: analytics.reviews.accepted,
            sent_back: analytics.reviews.sent_back,
            median_wait_ms: waits.get(waits.len() / 2).copied(),
            day: models_window(&tokens.models_24h, tokens.price_24h.as_ref()),
            week: models_window(&tokens.models_7d, tokens.price_7d.as_ref()),
            month: models_window(&tokens.models_30d, tokens.price_30d.as_ref()),
            models: model_rows(&tokens.models_30d),
        })
    }

    pub fn resources(&self, project: Option<String>) -> Result<Vec<ResourceRow>, FfiError> {
        let wanted = project
            .as_deref()
            .map(|slug| project_slug("/project", slug))
            .transpose()?;
        let fresh = self.cached()?;
        if let Some(slug) = &wanted {
            self.service.project(&fresh, slug)?;
        }
        let mut rows: Vec<ResourceRow> = fresh
            .state
            .projects
            .iter()
            .filter(|(slug, state)| match &wanted {
                Some(wanted) => *slug == wanted,
                None => !state.summary.archived,
            })
            .flat_map(|(_, state)| {
                state
                    .resources
                    .iter()
                    .filter(|(_, resource)| !resource.is_hidden())
                    .map(move |(meter, resource)| resource_row(state, meter, resource))
            })
            .collect();
        rows.sort_by(|left, right| {
            (&left.meter, &left.project_title).cmp(&(&right.meter, &right.project_title))
        });
        Ok(rows)
    }

    fn session_usage(
        &self,
        fresh: &Fresh,
        project: &ProjectState,
    ) -> agendar_core::reduce::usage_sessions::SessionAnalytics {
        let since = fresh.now.add_millis(-LOOKBACK_MS);
        let slug = &project.summary.slug;
        let mut events = usage_reported_events(&fresh.index, slug, since).unwrap_or_default();
        events.extend(usage_by_session_events(&fresh.index, slug, since).unwrap_or_default());
        project_session_analytics(
            Some(self.service.host()),
            None,
            &events,
            fresh.now,
            Some(pricer()),
        )
    }

    fn agent_card(
        &self,
        project: &ProjectState,
        session: &SessionState,
        week: &[SessionTokenUsage],
    ) -> AgentCard {
        let (work, step, since) = match motion::of_session(project, session) {
            Motion::Moving { step, since } => (AgentWork::Moving, Some(step), since),
            Motion::Stalled { step, since, why } => (
                match why {
                    Stall::NeedsYou => AgentWork::NeedsYou,
                    Stall::SentBack => AgentWork::SentBack,
                },
                step,
                since,
            ),
            Motion::Neither => (AgentWork::Idle, None, session.last_event_ts),
        };
        let step = step.or_else(|| {
            session
                .current_node
                .as_ref()
                .and_then(|node| project.features.get(node))
        });
        let mine = || {
            project
                .features
                .values()
                .filter(|feature| feature.session.as_ref() == Some(&session.id))
        };
        AgentCard {
            session: session.id.as_str().to_owned(),
            harness: harness_name(session.harness),
            host: session.host.as_str().to_owned(),
            this_host: &session.host == self.service.host(),
            model: session.model.clone(),
            effort: session.effort.clone(),
            role: match session.role {
                SessionRole::Orchestrator => AgentRole::Orchestrator,
                SessionRole::Worker => AgentRole::Worker,
                SessionRole::Solo => AgentRole::Solo,
            },
            presence: match session.liveness {
                Liveness::Live => AgentPresence::Live,
                Liveness::Quiet => AgentPresence::Quiet,
                Liveness::Lost => AgentPresence::Lost,
            },
            work,
            since: since.to_string(),
            last_event: session.last_event_ts.to_string(),
            node: step.map(|feature| feature.node.as_str().to_owned()),
            step_title: step.map(|feature| feature.title.clone()),
            parent: session.parent.as_ref().map(|id| id.as_str().to_owned()),
            children: session
                .children
                .iter()
                .map(|id| id.as_str().to_owned())
                .collect(),
            steps_open: count(
                mine()
                    .filter(|feature| feature.progress == Progress::Doing)
                    .count(),
            ),
            steps_done: count(
                mine()
                    .filter(|feature| {
                        matches!(feature.progress, Progress::Done | Progress::Verified)
                    })
                    .count(),
            ),
            week: week
                .iter()
                .find(|row| row.session.as_ref() == Some(&session.id))
                .map(session_window),
        }
    }
}

fn pricer() -> &'static Pricer {
    static PRICER: OnceLock<Pricer> = OnceLock::new();
    PRICER.get_or_init(Pricer::bundled)
}

fn wire(value: serde_json::Result<serde_json::Value>) -> String {
    value
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

const fn agent_rank(card: &AgentCard) -> u8 {
    match (card.work, card.presence) {
        (AgentWork::NeedsYou, _) => 0,
        (AgentWork::SentBack, _) => 1,
        (AgentWork::Moving, _) => 2,
        (AgentWork::Idle, AgentPresence::Live) => 3,
        (AgentWork::Idle, AgentPresence::Quiet) => 4,
        (AgentWork::Idle, AgentPresence::Lost) => 5,
    }
}

fn node_of<'a>(project: &'a ProjectState, event: &'a Event) -> Option<&'a NodePath> {
    let refs = &event.refs;
    refs.node
        .as_ref()
        .or_else(|| {
            let ask = refs.ask.as_ref()?;
            project.decisions.get(ask).map(|decision| &decision.node)
        })
        .or_else(|| {
            let answer = refs.answer.as_ref()?;
            project.receipts.get(answer).map(|receipt| &receipt.node)
        })
        .or_else(|| {
            let delivery = refs.delivery.as_ref()?;
            project
                .deliveries
                .get(delivery)
                .map(|delivery| &delivery.node)
        })
}

fn timeline<'a>(
    project: &ProjectState,
    events: impl Iterator<Item = &'a Event>,
    attempt: Option<&EventId>,
) -> (Vec<TimelineEntry>, u32) {
    let mut events: Vec<&Event> = events.collect();
    events.sort_by(|left, right| (right.ts, right.id.as_str()).cmp(&(left.ts, left.id.as_str())));
    let mut total = 0_usize;
    let mut lines = Vec::new();
    for event in events {
        let Some(item) = activity::build(project, std::slice::from_ref(event)).pop() else {
            continue;
        };
        total += 1;
        if lines.len() == TIMELINE_MAX {
            continue;
        }
        let ask = match &event.payload {
            EventPayload::DecisionAsk(_) => Some(&event.id),
            _ => event.refs.ask.as_ref(),
        };
        lines.push(TimelineEntry {
            id: event.id.as_str().to_owned(),
            row: activity_row(project, &item),
            body: body_of(event),
            images: images_of(project, event),
            report_id: matches!(event.payload, EventPayload::ReportPublished(_))
                .then(|| event.id.as_str().to_owned()),
            ask_id: ask.map(|id| id.as_str().to_owned()),
            current: attempt.is_some() && item.attempt.as_ref() == attempt,
        });
    }
    (lines, count(total))
}

fn body_of(event: &Event) -> Option<String> {
    match &event.payload {
        EventPayload::Pulse(body) => Some(body.message.as_str()),
        EventPayload::WorkProgress(body) => body.note.as_deref(),
        EventPayload::DecisionAnswer(body) => body.own_answer.as_deref().or(body.note.as_deref()),
        EventPayload::ReviewResult(body) => body.reason.as_deref(),
        EventPayload::PlanDropped(body) => body.note.as_deref(),
        EventPayload::PlanClosed(body) => body.note.as_deref(),
        EventPayload::PlanReopened(body) => body.note.as_deref(),
        EventPayload::ReportPublished(body) => Some(body.summary.as_str()),
        _ => None,
    }
    .map(str::trim)
    .filter(|text| !text.is_empty())
    .map(str::to_owned)
}

fn images_of(project: &ProjectState, event: &Event) -> Vec<EvidenceImage> {
    let EventPayload::Pulse(body) = &event.payload else {
        return Vec::new();
    };
    body.evidence
        .iter()
        .filter_map(|item| match item {
            PulseEvidence::Image { blob, alt } => Some(EvidenceImage {
                file: attachment(&project.summary.slug, blob),
                alt: alt.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn step_end(project: &ProjectState, feature: &FeatureState) -> Option<StepEnd> {
    if let Some(close) = &feature.owner_close {
        return Some(StepEnd {
            kind: match close.reason {
                CloseReason::Completed => StepEndKind::Completed,
                CloseReason::Superseded => StepEndKind::Superseded,
            },
            at: close.at.to_string(),
            note: close.note.clone(),
            superseded_by: close.superseded_by.as_ref().map(ToString::to_string),
            superseded_title: close
                .superseded_by
                .as_ref()
                .map(|node| step_title(project, node)),
        });
    }
    feature.owner_drop.as_ref().map(|drop| StepEnd {
        kind: StepEndKind::Dropped,
        at: drop.at.to_string(),
        note: drop.note.clone(),
        superseded_by: None,
        superseded_title: None,
    })
}

fn decisions(
    fresh: &Fresh,
    project: &ProjectState,
    keep: impl Fn(&DecisionState, Option<&Event>) -> bool,
) -> Vec<DecisionRow> {
    let asks: BTreeMap<&EventId, &Event> = fresh
        .events
        .iter()
        .filter(|event| matches!(event.payload, EventPayload::DecisionAsk(_)))
        .map(|event| (&event.id, event))
        .collect();
    let mut rows: Vec<DecisionRow> = project
        .decisions
        .values()
        .map(|decision| (decision, asks.get(&decision.id).copied()))
        .filter(|(decision, ask)| keep(decision, *ask))
        .map(|(decision, ask)| decision_row(project, decision, ask.map(|event| event.ts)))
        .collect();
    rows.sort_by(|left, right| {
        (&right.asked_at, &right.ask_id).cmp(&(&left.asked_at, &left.ask_id))
    });
    rows
}

fn decision_row(
    project: &ProjectState,
    decision: &DecisionState,
    asked_at: Option<UtcTime>,
) -> DecisionRow {
    let receipt = decision
        .effective_receipt
        .as_ref()
        .and_then(|id| project.receipts.get(id));
    DecisionRow {
        ask_id: decision.id.as_str().to_owned(),
        node: decision.node.as_str().to_owned(),
        step_title: step_title(project, &decision.node),
        question: decision.card.question.clone(),
        standing: match decision.lifecycle {
            _ if decision.superseded_by.is_some() => DecisionStanding::Replaced,
            DecisionLifecycle::Open => DecisionStanding::Open,
            DecisionLifecycle::Answered | DecisionLifecycle::Amended => DecisionStanding::Answered,
            DecisionLifecycle::Acked => DecisionStanding::Applied,
            DecisionLifecycle::Withdrawn => DecisionStanding::Withdrawn,
            DecisionLifecycle::Defaulted => DecisionStanding::Defaulted,
        },
        chose: receipt.map(|receipt| {
            receipt
                .own_answer
                .clone()
                .unwrap_or_else(|| receipt.chose.label.clone())
        }),
        asked_at: asked_at.map(|at| at.to_string()).unwrap_or_default(),
        answered_at: receipt.map(|receipt| receipt.created_at.to_string()),
        need_id: project
            .needs_you
            .iter()
            .filter(|need| is_active_need(need))
            .find(|need| {
                need.source == decision.id
                    || project
                        .receipts
                        .get(&need.source)
                        .is_some_and(|receipt| receipt.ask == decision.id)
            })
            .map(|need| need.id.clone()),
        assumed: receipt.is_some_and(|receipt| receipt.source == ReceiptSource::Assumed),
    }
}

pub(super) fn report_row(project: &ProjectState, report: &ReportState) -> ReportRow {
    let slug = &project.summary.slug;
    ReportRow {
        id: report.id.as_str().to_owned(),
        title: report.title.clone(),
        summary: report.summary.clone(),
        kind: report.kind.map(report_kind_str),
        domain: report.domain.map(domain_str),
        node: report.node.as_ref().map(ToString::to_string),
        step_title: report.node.as_ref().map(|node| step_title(project, node)),
        at: report.ts.to_string(),
        harness: harness_name(report.harness),
        session: report.session.as_str().to_owned(),
        file: attachment(slug, &report.report),
        assets: report
            .assets
            .iter()
            .map(|asset| ReportAsset {
                name: asset.name.clone(),
                file: attachment(slug, &asset.blob),
                poster: asset.poster.as_ref().map(|poster| attachment(slug, poster)),
                caption: asset.caption.clone(),
                duration_ms: asset.duration_ms,
            })
            .collect(),
    }
}

fn threads(project: &ProjectState, node: &NodePath) -> Vec<ThreadLink> {
    let mut rows: Vec<_> = project
        .mail
        .values()
        .filter(|thread| thread.node.as_ref() == Some(node))
        .collect();
    rows.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    rows.into_iter()
        .map(|thread| ThreadLink {
            id: thread.id.as_str().to_owned(),
            title: thread_title(thread),
            open: thread.status == agendar_core::model::MailThreadStatus::Open && !thread.archived,
            updated_at: thread.updated_at.to_string(),
        })
        .collect()
}

pub(super) fn thread_title(thread: &agendar_core::model::MailThreadState) -> String {
    thread
        .subject
        .clone()
        .filter(|subject| !subject.trim().is_empty())
        .or_else(|| {
            let body = &thread.messages.first()?.body;
            let line = body.lines().find(|line| !line.trim().is_empty())?;
            Some(line.trim().chars().take(120).collect())
        })
        .unwrap_or_default()
}

fn price_of(price: Option<&WindowPrice>) -> (Option<u64>, bool) {
    let Some(price) = price else {
        return (None, false);
    };
    let mix = &price.mix;
    let usd = mix.input + mix.cache_write + mix.cache_read + mix.output;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let micros = (usd.max(0.0) * 1_000_000.0).round() as u64;
    ((micros > 0).then_some(micros), price.tokens_no_price > 0)
}

fn session_window(row: &SessionTokenUsage) -> UsageWindow {
    let (price_micros, price_partial) = price_of(row.price.as_ref());
    UsageWindow {
        new_tokens: row
            .input
            .saturating_add(row.cache_write)
            .saturating_add(row.output),
        cache_read: row.cache_read,
        requests: row.requests,
        price_micros,
        price_partial,
    }
}

fn model_window(row: &ModelTokenUsage) -> UsageWindow {
    let usd = row
        .price
        .as_ref()
        .map(|mix| mix.input + mix.cache_write + mix.cache_read + mix.output);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let price_micros = usd.map(|usd| (usd.max(0.0) * 1_000_000.0).round() as u64);
    UsageWindow {
        new_tokens: row
            .input
            .saturating_add(row.cache_write)
            .saturating_add(row.output),
        cache_read: row.cache_read,
        requests: row.requests,
        price_micros,
        price_partial: row.price.is_none(),
    }
}

fn models_window(rows: &[ModelTokenUsage], price: Option<&WindowPrice>) -> Option<UsageWindow> {
    if rows.is_empty() {
        return None;
    }
    let (price_micros, price_partial) = price_of(price);
    let mut sum = UsageWindow {
        price_micros,
        price_partial,
        ..UsageWindow::default()
    };
    for row in rows {
        let one = model_window(row);
        sum.new_tokens = sum.new_tokens.saturating_add(one.new_tokens);
        sum.cache_read = sum.cache_read.saturating_add(one.cache_read);
        sum.requests = sum.requests.saturating_add(one.requests);
    }
    Some(sum)
}

fn model_rows(rows: &[ModelTokenUsage]) -> Vec<ModelUsage> {
    rows.iter()
        .map(|row| ModelUsage {
            harness: row.harness.clone(),
            model: row.model.clone(),
            usage: model_window(row),
        })
        .collect()
}

fn resource_row(project: &ProjectState, meter: &str, resource: &Resource) -> ResourceRow {
    let reading = resource.observation.as_ref();
    let units = resource.history_units();
    ResourceRow {
        project: project.summary.slug.as_str().to_owned(),
        project_title: project.summary.title.clone(),
        meter: meter.to_owned(),
        label: resource.label.clone(),
        unit: resource.unit.clone(),
        window: wire(serde_json::to_value(resource.window)),
        mode: wire(serde_json::to_value(resource.mode)),
        session: resource.session.as_ref().map(|id| id.as_str().to_owned()),
        limit: resource.limit,
        planned: resource.planned,
        actual: resource.actual,
        remaining: reading.map(|reading| reading.remaining),
        read_at: reading.map(|reading| reading.at.to_string()),
        resets_at: reading.and_then(|reading| reading.reset.map(|at| at.to_string())),
        source: reading.map(|reading| reading.source.clone()),
        confidence: reading.map(|reading| wire(serde_json::to_value(reading.confidence))),
        stale: resource.stale,
        overallocated: resource.overallocated,
        conflicts: count(resource.conflicts.len()),
        history: resource
            .history
            .iter()
            .enumerate()
            .rev()
            .take(RESOURCE_HISTORY_MAX)
            .map(|(index, record)| {
                let (kind, amount) = match &record.change.action {
                    ResourceAction::Declare { .. } => ("declare", None),
                    ResourceAction::Observe { remaining, .. } => ("observe", Some(*remaining)),
                    ResourceAction::Grant { limit, .. } => ("grant", Some(*limit)),
                    ResourceAction::Allocate { planned } => ("allocate", Some(*planned)),
                    ResourceAction::Release {} => ("release", None),
                    ResourceAction::Consume { total, .. } => ("consume", Some(*total)),
                    ResourceAction::Receipt { .. } => ("receipt", None),
                    ResourceAction::Resolve { .. } => ("resolve", None),
                    ResourceAction::Remove {} => ("remove", None),
                };
                ResourceChangeRow {
                    id: record.id.as_str().to_owned(),
                    at: record.at.to_string(),
                    by_owner: record.session.is_none(),
                    kind: kind.to_owned(),
                    reason: record.change.reason.clone(),
                    amount: amount.filter(|_| units[index] == resource.unit),
                    conflict: record.conflict,
                }
            })
            .collect(),
    }
}
