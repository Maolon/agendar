use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::event::{Agent, EventPayload, Refs, SessionLinked};
use crate::model::ids::{EventId, ProjectSlug, SessionId, UtcTime, WriterId, WriterRole};
use crate::model::validate::validate_session_linked;
use crate::reduce::links::closes_cycle;
use crate::vault::{Clock, EventDraft as VaultDraft, SystemClock, WriterKey};

use super::Service;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkRequest {
    pub parent: Option<SessionId>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl LinkRequest {
    pub fn is_empty(&self) -> bool {
        self.parent.is_none() && self.model.is_none() && self.effort.is_none()
    }
}

impl Service {
    pub fn link_session(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        request: &LinkRequest,
    ) -> Result<Option<EventId>> {
        if request.is_empty() {
            return Ok(None);
        }
        let registration = self.require_session(session, project)?;
        let body = SessionLinked {
            agent: Agent {
                session: session.clone(),
                harness: registration.harness,
            },
            parent: request.parent.clone(),
            model: request.model.clone(),
            effort: request.effort.clone(),
        };
        validate_session_linked(&body)?;
        let now: UtcTime = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let current = state.sessions.get(session);
        if let Some(parent) = &request.parent {
            if !state.sessions.contains_key(parent) {
                return Err(AgendarError::new(
                    ErrorCode::NotFound,
                    format!(
                        "Parent session {} is not a session of project {project}.",
                        parent.as_str()
                    ),
                )
                .with_detail("parent_not_found")
                .with_hint(
                    "Pass the Agendar session of the orchestrator that started this one, in the same project.",
                ));
            }
            if closes_cycle(&state.sessions, session, parent) {
                return Err(AgendarError::validation_at(
                    "/parent",
                    "session_parent_cycle",
                    format!(
                        "Session {} already works for {}; it cannot be its parent.",
                        parent.as_str(),
                        session.as_str()
                    ),
                ));
            }
        }
        let unchanged = current.is_some_and(|state| {
            (request.parent.is_none() || request.parent == state.parent)
                && (request.model.is_none() || request.model == state.model)
                && (request.effort.is_none() || request.effort == state.effort)
        });
        if unchanged {
            return Ok(None);
        }
        let key = WriterKey {
            project: project.clone(),
            writer: WriterId::new(self.host().clone(), WriterRole::Agent(session.clone())),
        };
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::SessionLinked(body),
        };
        let appended = self.append(&key, draft, None)?;
        Ok(Some(appended.event.id))
    }
}
