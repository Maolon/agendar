use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::model::{DeliveryState, EventId, ProjectSlug, ProjectState, Sha256, State};

use super::revision;

pub fn delivery_revision(
    project: &ProjectSlug,
    delivery: &DeliveryState,
    current_receipt: Option<&EventId>,
) -> Sha256 {
    let criteria: Vec<Value> = delivery
        .criteria
        .iter()
        .map(|criterion| {
            json!({
                "criterion": criterion.criterion.id,
                "agent": criterion.agent_result,
                "seen": criterion.seen_result,
                "observation": criterion.observation,
                "history": criterion.observation_history,
                "frontier": criterion.observation_frontier,
                "conflict": criterion.conflict,
            })
        })
        .collect();
    revision(json!([
        "delivery",
        project.as_str(),
        delivery.id.as_str(),
        delivery.node.as_str(),
        delivery.attempt.as_str(),
        delivery.receipt.as_ref().map(|id| id.as_str()),
        current_receipt.map(|id| id.as_str()),
        delivery.superseded_by.as_ref().map(|id| id.as_str()),
        delivery.review,
        delivery.review_history,
        delivery.review_frontier,
        criteria,
    ]))
}

pub fn find_delivery<'a>(
    state: &'a State,
    id: &EventId,
) -> Option<(&'a ProjectSlug, &'a ProjectState, &'a DeliveryState)> {
    state.projects.iter().find_map(|(slug, project)| {
        project
            .deliveries
            .get(id)
            .map(|delivery| (slug, project, delivery))
    })
}

pub fn current_receipt<'a>(
    project: &'a ProjectState,
    delivery: &DeliveryState,
) -> Option<&'a EventId> {
    project
        .receipts
        .get(delivery.receipt.as_ref()?)
        .and_then(|receipt| project.decisions.get(&receipt.ask))
        .and_then(|decision| decision.effective_receipt.as_ref())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReviewDenial {
    NotFound,
    Changed,
    Superseded,
    ReceiptNotCurrent,
}

#[derive(Debug, Clone)]
pub struct CheckedReview<'a> {
    pub slug: &'a ProjectSlug,
    pub project: &'a ProjectState,
    pub delivery: &'a DeliveryState,
    pub causes: Vec<EventId>,
}

pub fn check_review<'a>(
    state: &'a State,
    delivery_id: &EventId,
    expected_revision: &Sha256,
) -> Result<CheckedReview<'a>, ReviewDenial> {
    let (slug, project, delivery) =
        find_delivery(state, delivery_id).ok_or(ReviewDenial::NotFound)?;
    let current = current_receipt(project, delivery);
    if &delivery_revision(slug, delivery, current) != expected_revision {
        return Err(ReviewDenial::Changed);
    }
    if delivery.superseded_by.is_some() {
        return Err(ReviewDenial::Superseded);
    }
    if delivery
        .receipt
        .as_ref()
        .is_some_and(|receipt| current != Some(receipt))
    {
        return Err(ReviewDenial::ReceiptNotCurrent);
    }
    let mut causes: BTreeSet<EventId> = BTreeSet::new();
    causes.extend(delivery.receipt.iter().cloned());
    causes.extend(current.cloned());
    for criterion in &delivery.criteria {
        causes.extend(criterion.observation.iter().cloned());
        causes.extend(criterion.observation_frontier.iter().cloned());
    }
    causes.extend(delivery.review_frontier.iter().cloned());
    Ok(CheckedReview {
        slug,
        project,
        delivery,
        causes: causes.into_iter().collect(),
    })
}
