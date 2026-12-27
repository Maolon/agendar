use serde::Serialize;

use crate::model::event::{CloseReason, Event, EventPayload};
use crate::model::ids::{EventId, NodePath, ProjectSlug, SessionId, UtcTime};
use crate::model::state::{Progress, ProjectState};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Nudge {
    pub kind: NudgeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<EventId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_at: Option<UtcTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_by_s: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<EventId>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NudgeKind {
    DecisionPoint,
    EtaOverdue,
    PlanChanged,
    TakenOver,
}

pub fn plan_changes(
    ordered: &[Event],
    project: &ProjectSlug,
    after: Option<&EventId>,
    since: UtcTime,
) -> Vec<Nudge> {
    let cursor = after.and_then(|cursor| ordered.iter().position(|event| &event.id == cursor));
    let start = cursor.map_or(0, |index| index + 1);
    ordered[start.min(ordered.len())..]
        .iter()
        .filter(|event| &event.project == project && event.writer.is_operator())
        .filter(|event| cursor.is_some() || event.ts >= since)
        .filter_map(|event| {
            let (node, text) = describe(event)?;
            Some(Nudge {
                kind: NudgeKind::PlanChanged,
                node,
                attempt: None,
                due_at: None,
                late_by_s: None,
                event: Some(event.id.clone()),
                text,
            })
        })
        .collect()
}

fn describe(event: &Event) -> Option<(Option<NodePath>, String)> {
    match &event.payload {
        EventPayload::ProjectDeclared(body) => {
            let mut parts = Vec::new();
            if let Some(goal) = &body.goal {
                parts.push(format!("the goal is now: {goal}"));
            }
            if let Some(brief) = &body.brief {
                parts.push(format!("the brief is now: {brief}"));
            }
            if let Some(title) = &body.title {
                parts.push(format!("the project is now called {title}"));
            }
            match body.archived {
                Some(true) => parts.push("the project was archived".to_owned()),
                Some(false) => parts.push("the project was restored".to_owned()),
                None => {}
            }
            (!parts.is_empty()).then(|| {
                (
                    None,
                    format!("A human changed the project: {}.", parts.join("; ")),
                )
            })
        }
        EventPayload::PlanFeature(body) => {
            let node = event.refs.node.clone()?;
            let mut fields = Vec::new();
            for (present, name) in [
                (body.title.is_some(), "title"),
                (body.depends_on.is_some(), "depends_on"),
                (body.milestone.is_some(), "milestone"),
                (body.deadline.is_some(), "deadline"),
                (body.priority.is_some(), "priority"),
                (body.slice.is_some(), "slice"),
                (body.demo_kind.is_some(), "demo_kind"),
                (body.kind.is_some(), "kind"),
                (body.watch_for.is_some(), "watch_for"),
                (body.heartbeat_s.is_some(), "heartbeat_s"),
            ] {
                if present {
                    fields.push(name);
                }
            }
            let mut text = if fields.is_empty() {
                String::new()
            } else {
                format!("A human changed {node}: {}.", fields.join(", "))
            };
            match body.paused {
                Some(true) => text.push_str(&format!(" {node} is paused.")),
                Some(false) => text.push_str(&format!(" {node} is resumed.")),
                None => {}
            }
            if body.handoff == Some(true) {
                text.push_str(&format!(" {node} was handed off to another agent."));
            }
            let text = text.trim().to_owned();
            (!text.is_empty()).then(|| (Some(node), format!("{text} Read board before going on.")))
        }
        EventPayload::PlanDropped(body) => {
            let node = event.refs.node.clone()?;
            let note = body
                .note
                .as_deref()
                .map(|note| format!(" ({})", note.trim()))
                .unwrap_or_default();
            let text = format!("The owner dropped {node}{note}. Stop work on it; read board.");
            Some((Some(node), text))
        }
        EventPayload::PlanClosed(body) => {
            let node = event.refs.node.clone()?;
            let note = note_suffix(body.note.as_deref());
            let text = match (body.reason, &body.superseded_by) {
                (CloseReason::Completed, _) => {
                    format!("The owner marked {node} done{note}. Stop work on it; read board.")
                }
                (CloseReason::Superseded, Some(other)) => format!(
                    "The owner marked {node} superseded by {other}{note}. Stop work on it; read board."
                ),
                (CloseReason::Superseded, None) => format!(
                    "The owner marked {node} superseded{note}. Stop work on it; read board."
                ),
            };
            Some((Some(node), text))
        }
        EventPayload::PlanReopened(body) => {
            let node = event.refs.node.clone()?;
            let note = note_suffix(body.note.as_deref());
            let text = format!(
                "The owner reopened {node}{note}: it is planned again and any agent may start it. \
                 An attempt you had on it is over; read board."
            );
            Some((Some(node), text))
        }
        EventPayload::RuleSet(_) => Some((
            None,
            "A human changed the house rules; read rules before going on.".to_owned(),
        )),
        EventPayload::PolicySet(_) => Some((
            None,
            "A human changed the decision policy; it applies to your next ask.".to_owned(),
        )),
        _ => None,
    }
}

fn note_suffix(note: Option<&str>) -> String {
    note.map(|note| format!(" ({})", note.trim()))
        .unwrap_or_default()
}

pub fn for_session(project: &ProjectState, session: &SessionId) -> Vec<Nudge> {
    let mut nudges = overdue(project, session);
    nudges.extend(taken_over(project, session));
    for point in project
        .points
        .values()
        .filter(|p| p.held && super::points::current(p, &project.features))
    {
        let root = &project.features[&point.node];
        for node in std::iter::once(&point.node).chain(&root.unblocks) {
            let Some(feature) = project.features.get(node) else {
                continue;
            };
            if feature.session.as_ref() != Some(session) || feature.progress.is_terminal() {
                continue;
            }
            let text = if node == &point.node
                && let Some(action) = point.pending
            {
                format!(
                    "Decision {} on {node}: {action:?} requested at revision {}. Check the current revision with inbox before acting. Report the safe outcome via point. Abort never authorizes revert.",
                    point.id, point.revision
                )
            } else {
                format!(
                    "Hold {node} at a safe point for decision {} on {}. Independent work can continue.",
                    point.id, point.node
                )
            };
            nudges.push(Nudge {
                kind: NudgeKind::DecisionPoint,
                node: Some(node.clone()),
                attempt: feature.attempt.clone(),
                due_at: None,
                late_by_s: None,
                event: Some(point.revision.clone()),
                text,
            });
        }
    }
    nudges
}

fn taken_over(project: &ProjectState, session: &SessionId) -> Vec<Nudge> {
    project
        .features
        .values()
        .filter(|feature| !feature.progress.is_terminal())
        .filter_map(|feature| {
            let from = feature.taken_from.as_ref()?;
            if &from.session != session || feature.session.as_ref() == Some(session) {
                return None;
            }
            let holder = feature.session.as_ref()?;
            let why = if project
                .sessions
                .get(session)
                .is_some_and(|state| state.lost_event.is_some())
            {
                "your session had stopped"
            } else if feature.handoff_consumed_by.is_some() {
                "the owner handed it over"
            } else if from.granted_by.is_some() {
                "the owner let another agent continue it"
            } else {
                "your ETA had passed and no word came from you for a day"
            };
            Some(Nudge {
                kind: NudgeKind::TakenOver,
                text: format!(
                    "{} was freed ({why}); now with session {}. Do not go on with it; \
                     read board.",
                    feature.node,
                    holder.as_str()
                ),
                node: Some(feature.node.clone()),
                attempt: feature.attempt.clone(),
                due_at: None,
                late_by_s: None,
                event: None,
            })
        })
        .collect()
}

fn overdue(project: &ProjectState, session: &SessionId) -> Vec<Nudge> {
    project
        .features
        .values()
        .filter(|feature| feature.progress == Progress::Doing)
        .filter(|feature| feature.session.as_ref() == Some(session))
        .filter_map(|feature| {
            let attempt = feature.attempt.clone()?;
            let eta = feature.eta.as_ref()?;
            if eta.late_by_s == 0
                || eta.paused
                || feature
                    .claim
                    .as_ref()
                    .is_some_and(|claim| claim.waiting_on_handoff.is_some())
            {
                return None;
            }
            let due_at = eta
                .likely_finish
                .as_ref()
                .map_or(eta.agent_finish.latest, |range| range.latest);
            Some(Nudge {
                kind: NudgeKind::EtaOverdue,
                text: format!(
                    "Your ETA for {} passed {} ago. Still working: pulse with --eta \
                     to re-estimate. Finished: report done.",
                    feature.node,
                    short_duration(eta.late_by_s)
                ),
                node: Some(feature.node.clone()),
                attempt: Some(attempt),
                due_at: Some(due_at),
                late_by_s: Some(eta.late_by_s),
                event: None,
            })
        })
        .collect()
}

pub fn short_duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    if seconds < 60 {
        format!("{seconds}s")
    } else if minutes < 60 {
        format!("{minutes}m")
    } else if hours < 24 {
        format!("{hours}h{:02}m", minutes % 60)
    } else {
        format!("{days}d{}h", hours % 24)
    }
}

#[cfg(test)]
mod tests {
    use super::short_duration;

    #[test]
    fn durations_stay_short() {
        assert_eq!(short_duration(45), "45s");
        assert_eq!(short_duration(12 * 60 + 30), "12m");
        assert_eq!(short_duration(65 * 60), "1h05m");
        assert_eq!(short_duration(51 * 3600), "2d3h");
    }
}
