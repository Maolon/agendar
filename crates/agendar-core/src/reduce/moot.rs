use std::collections::{BTreeMap, BTreeSet};

use crate::model::event::WorkStatus;
use crate::model::ids::{EventId, Mode, NodePath, UtcTime};
use crate::model::state::{ClosedStep, DecisionLifecycle, DecisionState, MOOT_FOLD_S};
use crate::reduce::plan::FeatureFold;

pub fn closed_steps(
    features: &BTreeMap<NodePath, FeatureFold>,
    event_ts: &BTreeMap<EventId, UtcTime>,
) -> BTreeMap<NodePath, UtcTime> {
    let mut closed = BTreeMap::new();
    for (node, feature) in features {
        if let Some(act) = &feature.owner_ruling {
            closed.insert(node.clone(), act.ts);
            continue;
        }
        let since = match feature.current() {
            None => feature
                .unstarted_drop
                .as_ref()
                .and_then(|drop| event_ts.get(drop).copied()),
            Some(attempt) => match attempt.status {
                WorkStatus::Dropped => attempt.status_ts,
                WorkStatus::Started => attempt
                    .accepted_at()
                    .and(attempt.settle.accepted.as_ref())
                    .map(|verdict| verdict.at),
                WorkStatus::Done | WorkStatus::Verified => {
                    attempt.settle.accepted.as_ref().map(|verdict| {
                        attempt
                            .status_ts
                            .map_or(verdict.at, |done| done.max(verdict.at))
                    })
                }
            },
        };
        if let Some(since) = since {
            closed.insert(node.clone(), since);
        }
    }
    closed
}

pub fn closed_step(
    decision: &DecisionState,
    closed: &BTreeMap<NodePath, UtcTime>,
    as_of: UtcTime,
) -> Option<ClosedStep> {
    if decision.lifecycle != DecisionLifecycle::Open || decision.mode != Mode::Ask {
        return None;
    }
    let since = *closed.get(&decision.node)?;
    Some(ClosedStep {
        since,
        folded: as_of >= since.add_seconds(MOOT_FOLD_S),
    })
}

pub fn folded(
    decisions: &BTreeMap<EventId, DecisionState>,
    closed: &BTreeMap<NodePath, UtcTime>,
    as_of: UtcTime,
) -> BTreeSet<EventId> {
    decisions
        .iter()
        .filter(|(_, decision)| {
            closed_step(decision, closed, as_of).is_some_and(|closed| closed.folded)
        })
        .map(|(ask, _)| ask.clone())
        .collect()
}
