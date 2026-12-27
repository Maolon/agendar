use super::ProjectFold;
use crate::model::{
    Event, EventId, FeatureState, Gate, GraphNodeId, NodePath, PointState, PointUpdate, Progress,
    WorkStatus,
};
use std::collections::BTreeMap;

pub(super) fn apply(fold: &mut ProjectFold, event: &Event, update: &PointUpdate) {
    let (Some(node), Some(attempt)) = (&event.refs.node, &event.refs.attempt) else {
        return;
    };
    let Some(current) = fold.features.get(node).and_then(|f| f.current()) else {
        return;
    };
    if attempt != &current.id
        || current.status != WorkStatus::Started
        || event
            .writer
            .session()
            .is_some_and(|s| s != &current.session)
    {
        return;
    }
    let id = match update {
        PointUpdate::Report { report } => {
            let Some(agent) = event.payload.agent() else {
                return;
            };
            fold.points.insert(
                event.id.clone(),
                PointState {
                    id: event.id.clone(),
                    node: node.clone(),
                    attempt: attempt.clone(),
                    agent: agent.clone(),
                    report: report.clone(),
                    revision: event.id.clone(),
                    ts: event.ts,
                    pending: None,
                    outcome: None,
                    detail: None,
                    applied: false,
                    held: report.costly,
                },
            );
            &event.id
        }
        PointUpdate::Request { id, .. } | PointUpdate::Result { id, .. } => {
            if let Some(point) = fold.points.get_mut(id)
                && &point.attempt == attempt
                && &point.node == node
                && point.accepts(update)
            {
                point.advance(event.id.clone(), event.ts, update);
            } else {
                return;
            }
            id
        }
    };
    fold.feature(node).heard(event);
    let waits = fold.point_waits.entry(id.clone()).or_default();
    match (
        fold.points[id].held,
        waits.last_mut().filter(|wait| wait.end.is_none()),
    ) {
        (true, None) => waits.push(super::eta::WaitAsk {
            node: node.clone(),
            source: id.clone(),
            start: event.ts,
            end: None,
        }),
        (false, Some(wait)) => wait.end = Some(event.ts.max(wait.start)),
        _ => {}
    }
}

pub(super) fn active(fold: &ProjectFold, point: &PointState) -> bool {
    fold.features[&point.node].current().is_some_and(|a| {
        a.id == point.attempt && a.status == WorkStatus::Started && a.accepted_at().is_none()
    })
}

pub(super) fn waits(fold: &ProjectFold) -> Vec<super::eta::WaitAsk> {
    let mut result = Vec::new();
    for (id, intervals) in &fold.point_waits {
        let point = &fold.points[id];
        let feature = &fold.features[&point.node];
        for mut wait in intervals.iter().cloned() {
            if wait.end.is_none() && !active(fold, point) {
                let attempt = &feature.attempts[&point.attempt];
                let end = attempt
                    .completion()
                    .map(|(_, ts)| ts)
                    .or(attempt.status_ts)
                    .or_else(|| feature.current().map(|a| a.started_at))
                    .unwrap_or(wait.start);
                wait.end = Some(wait.start.max(end));
            }
            result.push(wait);
        }
    }
    result
}

pub fn current(point: &PointState, features: &BTreeMap<NodePath, FeatureState>) -> bool {
    features.get(&point.node).is_some_and(|f| {
        f.attempt.as_ref() == Some(&point.attempt)
            && !matches!(
                f.progress,
                Progress::Done | Progress::Verified | Progress::Dropped
            )
    })
}

pub fn holds(
    point: &PointState,
    features: &BTreeMap<NodePath, FeatureState>,
    node: &NodePath,
) -> bool {
    point.held
        && current(point, features)
        && (&point.node == node || features[&point.node].unblocks.contains(node))
}

pub(super) fn gate(
    points: &BTreeMap<EventId, PointState>,
    features: &mut BTreeMap<NodePath, FeatureState>,
) {
    for point in points.values() {
        if !point.held || !current(point, features) {
            continue;
        }
        let root = features.get_mut(&point.node).expect("current step");
        root.gate = Gate::AwaitingDecision;
        let blocker = GraphNodeId::feature(&point.node);
        for node in root.unblocks.clone() {
            if let Some(f) = features.get_mut(&node) {
                if f.gate == Gate::Open {
                    f.gate = Gate::AwaitingUpstream;
                }
                if !f.waits_on.contains(&blocker) {
                    f.waits_on.push(blocker.clone());
                }
            }
        }
    }
}
