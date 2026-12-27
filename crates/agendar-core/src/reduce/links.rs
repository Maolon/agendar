use std::collections::BTreeMap;

use crate::model::event::{Event, EventPayload};
use crate::model::ids::SessionId;
use crate::model::state::{Diagnostic, SessionRole, SessionState};

#[derive(Debug, Default)]
pub struct LinkFold {
    links: Vec<Event>,
}

impl LinkFold {
    pub fn apply(&mut self, event: &Event) {
        if matches!(event.payload, EventPayload::SessionLinked(_)) {
            self.links.push(event.clone());
        }
    }

    pub fn resolve(&self, sessions: &mut BTreeMap<SessionId, SessionState>) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        for event in &self.links {
            let EventPayload::SessionLinked(body) = &event.payload else {
                continue;
            };
            let session = &body.agent.session;
            if !sessions.contains_key(session) {
                continue;
            }
            if let Some(parent) = &body.parent {
                let ignored = if !sessions.contains_key(parent) {
                    Some(format!(
                        "Parent {} is not a session of this project; the link is ignored.",
                        parent.as_str()
                    ))
                } else if closes_cycle(sessions, session, parent) {
                    Some(format!(
                        "Parent {} would close a cycle; the link is ignored.",
                        parent.as_str()
                    ))
                } else {
                    None
                };
                match ignored {
                    Some(message) => diagnostics.push(Diagnostic::new(
                        format!("session_link_ignored:{}", event.id.as_str()),
                        "session_link_ignored",
                        Some(event.project.clone()),
                        Some(event.id.clone()),
                        message,
                    )),
                    None => {
                        sessions.get_mut(session).expect("checked above").parent =
                            Some(parent.clone());
                    }
                }
            }
            let state = sessions.get_mut(session).expect("checked above");
            if let Some(model) = &body.model {
                state.model = Some(model.clone());
            }
            if let Some(effort) = &body.effort {
                state.effort = Some(effort.clone());
            }
        }
        let mut children: BTreeMap<SessionId, Vec<SessionId>> = BTreeMap::new();
        for (id, state) in sessions.iter() {
            if let Some(parent) = &state.parent {
                children.entry(parent.clone()).or_default().push(id.clone());
            }
        }
        for (id, state) in sessions.iter_mut() {
            state.children = children.remove(id).unwrap_or_default();
            state.role = role(state);
        }
        diagnostics
    }
}

pub fn role(state: &SessionState) -> SessionRole {
    if !state.children.is_empty() {
        SessionRole::Orchestrator
    } else if state.parent.is_some() {
        SessionRole::Worker
    } else {
        SessionRole::Solo
    }
}

pub fn closes_cycle(
    sessions: &BTreeMap<SessionId, SessionState>,
    session: &SessionId,
    parent: &SessionId,
) -> bool {
    let mut current = Some(parent);
    for _ in 0..=sessions.len() {
        match current {
            Some(id) if id == session => return true,
            Some(id) => current = sessions.get(id).and_then(|state| state.parent.as_ref()),
            None => return false,
        }
    }
    true
}
