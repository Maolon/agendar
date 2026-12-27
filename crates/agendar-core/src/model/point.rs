use super::{Agent, EventId, NodePath, UtcTime};
use crate::error::{AgendarError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceReport {
    pub choice: String,
    pub reason: String,
    pub consequence: String,
    pub next: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alternative: Option<String>,
    #[serde(default)]
    pub user_visible: bool,
    #[serde(default)]
    pub scope_change: bool,
    pub costly: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointCommand {
    Pause,
    Resume,
    Abort,
    Revert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointOutcome {
    Applied,
    Paused,
    Resumed,
    Aborted,
    Reverted,
    Changed,
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PointUpdate {
    Report {
        report: ChoiceReport,
    },
    Request {
        id: EventId,
        revision: EventId,
        action: PointCommand,
    },
    Result {
        id: EventId,
        revision: EventId,
        outcome: PointOutcome,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    pub update: PointUpdate,
}

pub fn invalid_point() -> AgendarError {
    AgendarError::validation_at(
        "/point",
        "attempt_owner",
        "Decision or attempt changed, or action unavailable. Refresh before continuing.",
    )
}

impl PointUpdate {
    pub fn causes(&self) -> Vec<EventId> {
        match self {
            Self::Report { .. } => vec![],
            Self::Request { revision, .. } | Self::Result { revision, .. } => {
                vec![revision.clone()]
            }
        }
    }
    pub fn validate(&self, human: bool) -> Result<()> {
        use super::validate::strict_text;
        if human != matches!(self, Self::Request { .. }) {
            return Err(invalid_point());
        }
        match self {
            Self::Report { report: r } => {
                strict_text("/choice", &r.choice, 160, false)?;
                strict_text("/reason", &r.reason, 600, true)?;
                strict_text("/consequence", &r.consequence, 600, true)?;
                strict_text("/next", &r.next, 400, true)?;
                if let Some(a) = &r.alternative {
                    strict_text("/alternative", a, 400, true)?;
                }
            }
            Self::Result { detail, .. } => strict_text("/detail", detail, 1200, true)?,
            Self::Request { .. } => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointState {
    pub id: EventId,
    pub node: NodePath,
    pub attempt: EventId,
    pub agent: Agent,
    pub report: ChoiceReport,
    pub revision: EventId,
    pub ts: UtcTime,
    pub pending: Option<PointCommand>,
    pub outcome: Option<PointOutcome>,
    pub detail: Option<String>,
    pub applied: bool,
    pub held: bool,
}

impl PointState {
    pub fn closed(&self) -> bool {
        matches!(
            self.outcome,
            Some(PointOutcome::Aborted | PointOutcome::Reverted)
        )
    }

    pub fn accepts(&self, update: &PointUpdate) -> bool {
        use PointCommand::*;
        use PointOutcome::*;
        if self.closed() {
            return false;
        }
        match update {
            PointUpdate::Report { .. } => false,
            PointUpdate::Request {
                id,
                revision,
                action,
            } => {
                id == &self.id
                    && revision == &self.revision
                    && self.pending.is_none()
                    && match action {
                        Pause => !self.held,
                        Resume => self.held,
                        Abort => !self.applied,
                        Revert => self.applied,
                    }
            }
            PointUpdate::Result {
                id,
                revision,
                outcome,
                ..
            } => {
                id == &self.id
                    && revision == &self.revision
                    && match (self.pending, outcome) {
                        (None, Applied) => !self.applied && !self.held,
                        (Some(Pause), Paused)
                        | (Some(Resume), Resumed)
                        | (Some(Abort), Aborted)
                        | (Some(Revert), Reverted) => true,
                        (Some(Abort | Pause), Changed) => !self.applied,
                        (Some(_), Incomplete) => true,
                        _ => false,
                    }
            }
        }
    }

    pub fn advance(&mut self, revision: EventId, ts: UtcTime, update: &PointUpdate) {
        self.revision = revision;
        self.ts = ts;
        match update {
            PointUpdate::Request { action, .. } => {
                self.pending = Some(*action);
                self.held = true;
            }
            PointUpdate::Result {
                outcome, detail, ..
            } => {
                self.pending = None;
                self.outcome = Some(*outcome);
                self.detail = Some(detail.clone());
                self.applied |= matches!(outcome, PointOutcome::Applied | PointOutcome::Changed);
                self.held = matches!(
                    outcome,
                    PointOutcome::Paused | PointOutcome::Changed | PointOutcome::Incomplete
                );
            }
            PointUpdate::Report { .. } => unreachable!(),
        }
    }
}
