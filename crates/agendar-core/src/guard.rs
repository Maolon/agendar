mod answer;
mod review;

use serde_json::{Value, json};

use crate::model::{
    Confidence, DecisionCard, DecisionLifecycle, DecisionOption, DecisionState, NeedsKind,
    NeedsYouItem, OptionId, ProjectSlug, Reversibility, Sha256, canonical_json,
};
use crate::reduce::attention::is_active_need;
use crate::reduce::policy::risk_scan;

pub use answer::{
    AnswerDenial, AnswerRequest, AnswerStage, CheckedAnswer, Choice, Refusal, answer_guard,
    answer_stage, check_answer, find_decision, same_as_effective,
};
pub use review::{
    CheckedReview, ReviewDenial, check_review, current_receipt, delivery_revision, find_delivery,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Guard {
    Easy,
    Choose,
    Confirm,
}

impl Guard {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Choose => "choose",
            Self::Confirm => "confirm",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Surface {
    App,
    Notification,
    Island,
    Watch,
}

impl Surface {
    pub const ALL: [Self; 4] = [Self::App, Self::Notification, Self::Island, Self::Watch];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Notification => "notification",
            Self::Island => "island",
            Self::Watch => "watch",
        }
    }
}

pub const fn surface_allows(guard: Guard, surface: Surface) -> bool {
    match surface {
        Surface::App => true,
        Surface::Notification | Surface::Island | Surface::Watch => matches!(guard, Guard::Easy),
    }
}

pub fn effective_risk(card: &DecisionCard) -> Reversibility {
    let (risk, external, _) = risk_scan(card);
    if external {
        Reversibility::Irreversible
    } else {
        risk
    }
}

pub fn guard_for(card: &DecisionCard) -> Guard {
    let risk = effective_risk(card);
    if risk == Reversibility::Easy
        && matches!(
            card.recommended.confidence,
            Confidence::Med | Confidence::High
        )
    {
        Guard::Easy
    } else if risk == Reversibility::Irreversible {
        Guard::Confirm
    } else {
        Guard::Choose
    }
}

pub fn revision(value: Value) -> Sha256 {
    Sha256::from_bytes(canonical_json(&value).as_bytes())
}

pub fn decision_revision(
    project: &ProjectSlug,
    decision: &DecisionState,
    policy: &Sha256,
) -> Sha256 {
    let receipt = decision.effective_receipt.as_ref().map_or_else(
        || Value::String("absent".to_owned()),
        |id| Value::String(id.as_str().to_owned()),
    );
    let card = serde_json::to_value(&decision.card).unwrap_or(Value::Null);
    let mut parts = vec![
        json!("decision"),
        json!(project.as_str()),
        json!(decision.id.as_str()),
        card,
        json!(policy),
        receipt,
    ];
    if let Some(applied) = &decision.applied_answer {
        parts.push(json!(["applied", applied.as_str()]));
    }
    revision(Value::Array(parts))
}

pub fn need_revision(
    need: &NeedsYouItem,
    decision: Option<&DecisionState>,
    policy: &Sha256,
) -> Sha256 {
    match decision {
        Some(decision) => decision_revision(&need.project, decision, policy),
        None => revision(json!([
            "need",
            need.project.as_str(),
            need.id,
            need.kind.as_str(),
            need.source.as_str(),
            need.node.as_ref().map(|node| node.as_str()),
        ])),
    }
}

pub const MAX_NOTICE_CHOICES: usize = 3;

fn open_and_unanswered(decision: &DecisionState) -> bool {
    decision.lifecycle == DecisionLifecycle::Open
        && decision.effective_receipt.is_none()
        && decision.superseded_by.is_none()
        && decision.withdrawn_by.is_none()
}

fn plainly_easy(card: &DecisionCard) -> bool {
    let (risk, external, hits) = risk_scan(card);
    risk == Reversibility::Easy && !external && hits.is_empty()
}

pub fn approve_eligible(
    need: &NeedsYouItem,
    decision: Option<&DecisionState>,
) -> Option<(OptionId, String)> {
    if need.kind != NeedsKind::Decide {
        return None;
    }
    let decision = decision?;
    if !open_and_unanswered(decision) {
        return None;
    }
    if !matches!(
        decision.card.recommended.confidence,
        Confidence::Med | Confidence::High
    ) {
        return None;
    }
    if !plainly_easy(&decision.card) {
        return None;
    }
    let recommended = decision
        .card
        .options
        .iter()
        .find(|option| option.id == decision.card.recommended.option)?;
    Some((recommended.id.clone(), recommended.label.clone()))
}

pub fn choice_options(
    need: &NeedsYouItem,
    decision: Option<&DecisionState>,
) -> Vec<(OptionId, String)> {
    if need.kind != NeedsKind::Decide {
        return Vec::new();
    }
    let Some(decision) = decision else {
        return Vec::new();
    };
    if !open_and_unanswered(decision) || !plainly_easy(&decision.card) {
        return Vec::new();
    }
    let recommended = &decision.card.recommended.option;
    let mut options: Vec<&DecisionOption> = decision.card.options.iter().collect();
    options.sort_by_key(|option| &option.id != recommended);
    options
        .into_iter()
        .take(MAX_NOTICE_CHOICES)
        .map(|option| (option.id.clone(), option.label.clone()))
        .collect()
}

pub fn notice_eligible(need: &NeedsYouItem) -> bool {
    matches!(need.kind, NeedsKind::Decide | NeedsKind::Rescue) && is_active_need(need)
}
