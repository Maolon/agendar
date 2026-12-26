use crate::model::{
    DecisionLifecycle, DecisionOption, DecisionState, EventId, OWN_ANSWER_MAX, OptionId,
    ProjectSlug, ProjectState, ReceiptSource, Reversibility, Sha256, State,
};

use super::{Guard, Surface, decision_revision, effective_risk, guard_for, surface_allows};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Refusal {
    NotSynced,
    StaleRevision,
    AlreadyAnswered,
    Withdrawn,
    SurfaceNotAllowed,
}

impl Refusal {
    pub const ALL: [Self; 5] = [
        Self::NotSynced,
        Self::StaleRevision,
        Self::AlreadyAnswered,
        Self::Withdrawn,
        Self::SurfaceNotAllowed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotSynced => "not_synced",
            Self::StaleRevision => "stale_revision",
            Self::AlreadyAnswered => "already_answered",
            Self::Withdrawn => "withdrawn",
            Self::SurfaceNotAllowed => "surface_not_allowed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice<'a> {
    Option(&'a OptionId),
    Own(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub struct AnswerRequest<'a> {
    pub ask: &'a EventId,
    pub choice: Choice<'a>,
    pub expected_revision: &'a Sha256,
    pub surface: Surface,
    pub echo_label: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedAnswer {
    pub project: ProjectSlug,
    pub chosen: DecisionOption,
    pub own_answer: Option<String>,
    pub guard: Guard,
    pub risk: Reversibility,
    pub revision: Sha256,
    pub stage: AnswerStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnswerStage {
    First,
    Change { acked: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerDenial {
    Refused {
        refusal: Refusal,
        revision_current: bool,
    },
    UnknownOption,
    OwnAnswerMissing,
    OwnAnswerTooLong,
    EchoMismatch,
    EchoMissing,
}

impl AnswerDenial {
    pub const fn refusal(&self) -> Option<Refusal> {
        match self {
            Self::Refused { refusal, .. } => Some(*refusal),
            _ => None,
        }
    }
}

pub fn find_decision<'a>(
    state: &'a State,
    ask: &EventId,
) -> Option<(&'a ProjectSlug, &'a DecisionState)> {
    state
        .projects
        .iter()
        .find_map(|(slug, project)| project.decisions.get(ask).map(|decision| (slug, decision)))
}

pub fn answer_stage(
    project: &ProjectState,
    decision: &DecisionState,
    surface: Surface,
) -> Result<AnswerStage, Refusal> {
    let acked = match decision.lifecycle {
        DecisionLifecycle::Open => return Ok(AnswerStage::First),
        DecisionLifecycle::Withdrawn => return Err(Refusal::Withdrawn),
        DecisionLifecycle::Defaulted => return Err(Refusal::AlreadyAnswered),
        DecisionLifecycle::Answered => false,
        DecisionLifecycle::Acked | DecisionLifecycle::Amended => true,
    };
    let human = decision
        .effective_receipt
        .as_ref()
        .and_then(|id| project.receipts.get(id))
        .is_some_and(|receipt| receipt.source == ReceiptSource::Human);
    if !human || surface != Surface::App {
        return Err(Refusal::AlreadyAnswered);
    }
    Ok(AnswerStage::Change { acked })
}

pub fn answer_guard(project: &ProjectState, decision: &DecisionState) -> Guard {
    let card = guard_for(&decision.card);
    match answer_stage(project, decision, Surface::App) {
        Ok(AnswerStage::Change { acked: true }) => Guard::Confirm,
        Ok(AnswerStage::Change { acked: false }) => card.max(Guard::Choose),
        Ok(AnswerStage::First) | Err(_) => card,
    }
}

pub fn same_as_effective(
    project: &ProjectState,
    decision: &DecisionState,
    choice: Choice<'_>,
) -> bool {
    let Some(receipt) = decision
        .effective_receipt
        .as_ref()
        .and_then(|id| project.receipts.get(id))
    else {
        return false;
    };
    match choice {
        Choice::Option(option) => receipt.own_answer.is_none() && &receipt.chose.id == option,
        Choice::Own(text) => receipt.own_answer.as_deref() == Some(text.trim()),
    }
}

pub fn check_answer(
    state: &State,
    request: &AnswerRequest<'_>,
) -> Result<CheckedAnswer, AnswerDenial> {
    let refused = |refusal, revision_current| AnswerDenial::Refused {
        refusal,
        revision_current,
    };
    let (project, decision) =
        find_decision(state, request.ask).ok_or(refused(Refusal::NotSynced, false))?;
    let project_state = &state.projects[project];
    let revision = decision_revision(project, decision, &project_state.policy.revision);
    let current = &revision == request.expected_revision;
    let stage = answer_stage(project_state, decision, request.surface)
        .map_err(|refusal| refused(refusal, current))?;
    if !current {
        return Err(refused(Refusal::StaleRevision, false));
    }
    let guard = answer_guard(project_state, decision);
    let own = matches!(request.choice, Choice::Own(_));
    if !surface_allows(guard, request.surface) || (own && request.surface != Surface::App) {
        return Err(refused(Refusal::SurfaceNotAllowed, true));
    }
    let (chosen, own_answer) = match request.choice {
        Choice::Option(option) => {
            let chosen = decision
                .card
                .options
                .iter()
                .find(|candidate| &candidate.id == option)
                .cloned()
                .ok_or(AnswerDenial::UnknownOption)?;
            (chosen, None)
        }
        Choice::Own(text) => {
            let text = text.trim();
            if text.is_empty() {
                return Err(AnswerDenial::OwnAnswerMissing);
            }
            if text.chars().count() > OWN_ANSWER_MAX {
                return Err(AnswerDenial::OwnAnswerTooLong);
            }
            (decision.card.own_option(text), Some(text.to_owned()))
        }
    };
    if matches!(stage, AnswerStage::Change { .. })
        && same_as_effective(project_state, decision, request.choice)
    {
        return Err(refused(Refusal::AlreadyAnswered, true));
    }
    match request.echo_label {
        Some(echo) => {
            if echo.trim() != chosen.label.trim() {
                return Err(AnswerDenial::EchoMismatch);
            }
            if guard != Guard::Easy && echo.trim().is_empty() {
                return Err(AnswerDenial::EchoMissing);
            }
        }
        None => {
            if guard != Guard::Easy {
                return Err(AnswerDenial::EchoMissing);
            }
        }
    }
    Ok(CheckedAnswer {
        project: project.clone(),
        chosen,
        own_answer,
        guard,
        risk: effective_risk(&decision.card),
        revision,
        stage,
    })
}
