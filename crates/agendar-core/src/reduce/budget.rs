use std::collections::{BTreeMap, BTreeSet};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::event::{Budget, BudgetUsage};
use crate::model::ids::{EventId, NodePath, UtcTime};
use crate::model::state::{
    DecisionState, DeliveryState, FeatureState, Lease, Progress, Receipt, ReviewStatus,
};
use crate::reduce::assumptions;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Activity<'a> {
    pub speculative_features: u32,
    pub pending_slices: u32,
    pub demo_gap_s: u64,
    pub demo_step: Option<DemoStep<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DemoStep<'a> {
    pub node: &'a NodePath,
    pub title: &'a str,
    pub attempt: Option<&'a EventId>,
}

impl<'a> DemoStep<'a> {
    pub fn of(
        node: Option<&NodePath>,
        features: &'a BTreeMap<NodePath, FeatureState>,
    ) -> Option<Self> {
        let feature = features.get(node?)?;
        Some(Self {
            node: &feature.node,
            title: &feature.title,
            attempt: feature.attempt.as_ref(),
        })
    }
}

impl Activity<'_> {}

pub fn speculative_nodes(
    features: &BTreeMap<NodePath, FeatureState>,
    decisions: &BTreeMap<EventId, DecisionState>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> BTreeSet<NodePath> {
    features
        .iter()
        .filter(|(_, feature)| feature.progress != Progress::Dropped)
        .filter(|(_, feature)| {
            !assumptions::unconfirmed(&feature.assumptions, decisions, receipts).is_empty()
        })
        .map(|(node, _)| node.clone())
        .collect()
}

pub fn speculative_features(
    features: &BTreeMap<NodePath, FeatureState>,
    decisions: &BTreeMap<EventId, DecisionState>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> u32 {
    speculative_nodes(features, decisions, receipts)
        .len()
        .try_into()
        .unwrap_or(u32::MAX)
}

pub fn pending_slices(
    deliveries: &BTreeMap<EventId, DeliveryState>,
    features: &BTreeMap<NodePath, FeatureState>,
) -> u32 {
    let mut keys: BTreeSet<(String, Option<EventId>)> = BTreeSet::new();
    for delivery in deliveries.values() {
        if delivery.superseded_by.is_some() || delivery.review != ReviewStatus::Pending {
            continue;
        }
        let slice = features
            .get(&delivery.node)
            .map(|feature| feature.slice.clone())
            .unwrap_or_default();
        keys.insert((slice, delivery.receipt.clone()));
    }
    keys.len().try_into().unwrap_or(u32::MAX)
}

pub fn demo_gap(
    as_of: UtcTime,
    last_demo: Option<UtcTime>,
    earliest_active_start: Option<UtcTime>,
    active: bool,
) -> u64 {
    if !active {
        return 0;
    }
    let base = match (last_demo, earliest_active_start) {
        (Some(demo), Some(start)) => demo.max(start),
        (Some(demo), None) => demo,
        (None, Some(start)) => start,
        (None, None) => as_of,
    };
    u64::try_from((as_of.millis() - base.millis()).max(0) / 1000).unwrap_or(0)
}

fn demo_gap_reason(activity: Activity<'_>, max_gap: u64) -> String {
    let gap = duration_label(activity.demo_gap_s);
    let limit = duration_label(max_gap);
    match activity.demo_step {
        Some(step) => format!(
            "No demo for {gap} (limit {limit}): {} ({}) is started, not delivered; agendar deliver on it clears the clock.",
            step.title,
            step.node.as_str()
        ),
        None => format!("No demo for {gap} (limit {limit})."),
    }
}

fn refusal_hint(demo_step: Option<DemoStep<'_>>) -> String {
    match demo_step {
        Some(step) => format!(
            "Deliver what works so far: agendar deliver --node {} --attempt {} --json delivery.json",
            step.node.as_str(),
            step.attempt.map_or("<attempt-id>", EventId::as_str)
        ),
        None => "Ask the human or work on a feature without unconfirmed choices.".to_owned(),
    }
}

fn duration_label(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

pub fn usage(budget: &Budget, activity: Activity<'_>) -> BudgetUsage {
    let mut reasons = Vec::new();
    if activity.speculative_features > budget.max_speculative_features {
        reasons.push(format!(
            "{} features are built on unconfirmed choices (limit {}).",
            activity.speculative_features, budget.max_speculative_features
        ));
    }
    if activity.pending_slices >= budget.max_pending_slices {
        reasons.push(format!(
            "{} slices await review (limit {}).",
            activity.pending_slices, budget.max_pending_slices
        ));
    }
    let max_gap = u64::from(budget.max_demo_gap_s);
    if activity.demo_gap_s >= max_gap {
        reasons.push(demo_gap_reason(activity, max_gap));
    }
    BudgetUsage {
        speculative_features: activity.speculative_features,
        pending_slices: activity.pending_slices,
        demo_gap_s: activity.demo_gap_s,
        demo_gap_node: activity.demo_step.map(|step| step.node.clone()),
        blocked: !reasons.is_empty(),
        reasons,
    }
}

pub fn refuse_new_speculation(
    budget: &Budget,
    activity: Activity<'_>,
    projected_speculative: u32,
) -> Option<AgendarError> {
    let mut reasons = Vec::new();
    let mut over_gap = false;
    if projected_speculative > budget.max_speculative_features {
        reasons.push(format!(
            "{} features would be built on unconfirmed choices (limit {}).",
            projected_speculative, budget.max_speculative_features
        ));
    }
    if activity.pending_slices >= budget.max_pending_slices {
        reasons.push(format!(
            "{} slices await review (limit {}).",
            activity.pending_slices, budget.max_pending_slices
        ));
    }
    let max_gap = u64::from(budget.max_demo_gap_s);
    if activity.demo_gap_s >= max_gap {
        reasons.push(demo_gap_reason(activity, max_gap));
        over_gap = true;
    }
    if reasons.is_empty() {
        return None;
    }
    Some(
        AgendarError::new(
            ErrorCode::Budget,
            format!("Speculation budget exceeded: {}", reasons.join(" ")),
        )
        .with_detail("budget_exceeded")
        .with_hint(refusal_hint(activity.demo_step.filter(|_| over_gap))),
    )
}

pub fn admit_speculation(
    budget: &Budget,
    activity: Activity<'_>,
    node: &NodePath,
    speculative: &BTreeSet<NodePath>,
) -> Result<()> {
    let already_speculative = speculative.contains(node);
    let projected = activity
        .speculative_features
        .saturating_add(u32::from(!already_speculative));
    match refuse_new_speculation(budget, activity, projected) {
        None => Ok(()),
        Some(error) => Err(error),
    }
}

pub fn in_flight(feature: &FeatureState, review_pending: &BTreeSet<&NodePath>) -> bool {
    if feature.kind.is_watch() {
        return false;
    }
    let claimed = feature
        .claim
        .as_ref()
        .is_none_or(|claim| claim.state != Lease::Free);
    let doing =
        feature.progress == Progress::Doing && claimed && !feature.paused && !feature.dormant;
    let awaiting_review =
        feature.progress == Progress::Done && review_pending.contains(&feature.node);
    doing || awaiting_review
}

pub fn review_pending_nodes(deliveries: &BTreeMap<EventId, DeliveryState>) -> BTreeSet<&NodePath> {
    deliveries
        .values()
        .filter(|delivery| {
            delivery.superseded_by.is_none() && delivery.review == ReviewStatus::Pending
        })
        .map(|delivery| &delivery.node)
        .collect()
}
