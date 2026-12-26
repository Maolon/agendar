use std::collections::{BTreeMap, BTreeSet};

use crate::model::ids::{EventId, NodePath, SessionId};
use crate::model::state::{ProjectState, Receipt, ReceiptSource};

use super::decisions::AskFold;
use super::plan::AttemptFold;

pub const CONFIRM_BUILT_ON: usize = 5;
pub const CONFIRM_AGE_S: i64 = 86_400;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Consumption {
    pub unconfirmed: Vec<EventId>,
    pub tainted: Vec<EventId>,
}

impl Consumption {}

pub fn is_confirmed(
    receipt: &EventId,
    decisions: &BTreeMap<EventId, crate::model::state::DecisionState>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> bool {
    let Some(assumed) = receipts.get(receipt) else {
        return false;
    };
    if assumed.source != ReceiptSource::Assumed {
        return false;
    }
    let Some(decision) = decisions.get(&assumed.ask) else {
        return false;
    };
    let Some(effective) = &decision.effective_receipt else {
        return false;
    };
    let Some(chosen) = receipts.get(effective) else {
        return false;
    };
    chosen.source == ReceiptSource::Human && chosen.chose.id == decision.card.recommended.option
}

pub fn unconfirmed(
    assumptions: &[EventId],
    decisions: &BTreeMap<EventId, crate::model::state::DecisionState>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> BTreeSet<EventId> {
    assumptions
        .iter()
        .filter(|receipt| !is_confirmed(receipt, decisions, receipts))
        .cloned()
        .collect()
}

fn consumed(
    attempt: &AttemptFold,
    consumed_choices: Option<&BTreeSet<EventId>>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> BTreeSet<EventId> {
    let mut consumed: BTreeSet<EventId> = attempt
        .applied
        .iter()
        .filter(|id| {
            receipts
                .get(*id)
                .is_some_and(|receipt| receipt.source == ReceiptSource::Assumed)
        })
        .cloned()
        .collect();
    if let Some(extra) = consumed_choices {
        consumed.extend(extra.iter().cloned());
    }
    consumed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Resolved,
    Assumed,
    Tainted,
}

fn classify(
    attempt: &AttemptFold,
    ask: &AskFold,
    effective: Option<&EventId>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> Fate {
    let recommended = &ask.card.recommended.option;
    let is_override = |id: &EventId| {
        receipts.get(id).is_some_and(|receipt| {
            receipt.source == ReceiptSource::Human && &receipt.chose.id != recommended
        })
    };
    let unapplied_override = ask.answers.iter().any(|answer| {
        is_override(&answer.id)
            && answer.order > attempt.order
            && !attempt.start_basis.contains(&answer.id)
    });
    if unapplied_override {
        return Fate::Tainted;
    }
    let Some(effective) = effective.and_then(|id| receipts.get(id)) else {
        return Fate::Assumed;
    };
    if effective.source != ReceiptSource::Human {
        return Fate::Assumed;
    }
    if &effective.chose.id == recommended {
        return Fate::Resolved;
    }
    if attempt.start_basis.contains(&effective.id) {
        Fate::Resolved
    } else {
        Fate::Tainted
    }
}

fn classify_attempt(
    attempt: &AttemptFold,
    consumed_choices: Option<&BTreeSet<EventId>>,
    asks: &BTreeMap<EventId, AskFold>,
    effective: &BTreeMap<EventId, Option<EventId>>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> Vec<(EventId, EventId, Fate)> {
    let mut out = Vec::new();
    for assumption in consumed(attempt, consumed_choices, receipts) {
        let Some(receipt) = receipts.get(&assumption) else {
            continue;
        };
        let Some(ask) = asks.get(&receipt.ask) else {
            continue;
        };
        let choice = effective.get(&receipt.ask).and_then(Option::as_ref);
        out.push((
            assumption,
            receipt.ask.clone(),
            classify(attempt, ask, choice, receipts),
        ));
    }
    out
}

fn lineage<'a>(
    current: &'a AttemptFold,
    feature: &'a super::plan::FeatureFold,
) -> Vec<&'a AttemptFold> {
    let mut chain: Vec<&AttemptFold> = Vec::new();
    let mut seen: BTreeSet<EventId> = BTreeSet::new();
    let mut cursor = Some(current.id.clone());
    while let Some(id) = cursor {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(attempt) = feature.attempts.get(&id) else {
            break;
        };
        chain.push(attempt);
        cursor = attempt
            .causes
            .iter()
            .find(|cause| feature.attempts.contains_key(*cause))
            .cloned();
    }
    chain.reverse();
    chain
}

fn cites_current_answer(
    attempt: &AttemptFold,
    ask: &EventId,
    effective: &BTreeMap<EventId, Option<EventId>>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> bool {
    let Some(receipt) = effective.get(ask).and_then(Option::as_ref) else {
        return false;
    };
    attempt.start_basis.contains(receipt)
        && receipts
            .get(receipt)
            .is_some_and(|receipt| receipt.source == ReceiptSource::Human)
}

pub fn feature_consumption(
    feature: &super::plan::FeatureFold,
    consumed_choices: &BTreeMap<EventId, BTreeSet<EventId>>,
    asks: &BTreeMap<EventId, AskFold>,
    effective: &BTreeMap<EventId, Option<EventId>>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> Consumption {
    let Some(current) = feature.current() else {
        return Consumption::default();
    };
    let chain = lineage(current, feature);
    let mut carried: BTreeMap<EventId, EventId> = BTreeMap::new();
    let mut own: Vec<(EventId, EventId, Fate)> = Vec::new();
    for attempt in chain {
        let pairs = classify_attempt(
            attempt,
            consumed_choices.get(&attempt.id),
            asks,
            effective,
            receipts,
        );
        carried.retain(|ask, _| !cites_current_answer(attempt, ask, effective, receipts));
        for (receipt, ask, fate) in &pairs {
            if *fate == Fate::Tainted {
                carried.insert(ask.clone(), receipt.clone());
            }
        }
        if attempt.id == current.id {
            own = pairs;
        }
    }
    let mut out = Consumption::default();
    for (receipt, ask, fate) in own {
        match fate {
            Fate::Resolved => {}
            Fate::Assumed => out.unconfirmed.push(receipt),
            Fate::Tainted => {
                out.tainted.push(ask);
                out.unconfirmed.push(receipt);
            }
        }
    }
    for (ask, receipt) in carried {
        out.tainted.push(ask);
        out.unconfirmed.push(receipt);
    }
    out.unconfirmed.sort();
    out.unconfirmed.dedup();
    out.tainted.sort();
    out.tainted.dedup();
    out
}

pub fn built_on_by_ask(
    consumed: &BTreeMap<crate::model::ids::NodePath, Consumption>,
    receipts: &BTreeMap<EventId, Receipt>,
) -> BTreeMap<EventId, Vec<crate::model::ids::NodePath>> {
    let mut by_ask: BTreeMap<EventId, BTreeSet<crate::model::ids::NodePath>> = BTreeMap::new();
    for (node, consumption) in consumed {
        for receipt in &consumption.unconfirmed {
            if let Some(receipt) = receipts.get(receipt) {
                by_ask
                    .entry(receipt.ask.clone())
                    .or_default()
                    .insert(node.clone());
            }
        }
    }
    by_ask
        .into_iter()
        .map(|(ask, nodes)| (ask, nodes.into_iter().collect()))
        .collect()
}

pub fn is_override(
    project: &ProjectState,
    ask: &EventId,
    receipts: &BTreeMap<EventId, Receipt>,
) -> bool {
    let Some(decision) = project.decisions.get(ask) else {
        return false;
    };
    let Some(effective) = &decision.effective_receipt else {
        return false;
    };
    receipts.get(effective).is_some_and(|receipt| {
        receipt.source == ReceiptSource::Human
            && receipt.chose.id != decision.card.recommended.option
    })
}

pub fn pivot_redo(project: &ProjectState, ask: &EventId) -> Vec<NodePath> {
    let mut redo: Vec<NodePath> = project
        .features
        .values()
        .filter(|feature| feature.taints.iter().any(|taint| taint == ask))
        .map(|feature| feature.node.clone())
        .collect();
    redo.sort();
    redo.dedup();
    redo
}

pub fn pivot_recipients(project: &ProjectState, ask: &EventId) -> Vec<SessionId> {
    let mut sessions: BTreeSet<SessionId> = BTreeSet::new();
    for node in pivot_redo(project, ask) {
        let Some(feature) = project.features.get(&node) else {
            continue;
        };
        let Some(session) = &feature.session else {
            continue;
        };
        let lost = project
            .sessions
            .get(session)
            .is_some_and(|state| state.liveness == crate::model::state::Liveness::Lost);
        if !lost {
            sessions.insert(session.clone());
        }
    }
    sessions.into_iter().collect()
}
