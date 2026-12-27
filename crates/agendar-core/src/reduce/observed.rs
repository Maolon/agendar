use std::collections::BTreeMap;

use crate::model::event::{Event, EventPayload, ObservedState};
use crate::model::ids::{HostId, NodePath, SessionId, UtcTime};
use crate::model::state::{FeatureState, ObservedAgent, observed_ttl_ms};
#[cfg(doc)]
use crate::model::state::{OBSERVED_IDLE_WAITING_TTL_MS, OBSERVED_TTL_MS};

pub const fn is_observation(event: &Event) -> bool {
    matches!(event.payload, EventPayload::SessionObserved(_))
}

#[derive(Debug, Default)]
pub struct ObservedFold {
    windows: BTreeMap<(HostId, String), ObservedAgent>,
    working: BTreeMap<(SessionId, HostId), UtcTime>,
}

impl ObservedFold {
    pub fn apply(&mut self, event: &Event) {
        let EventPayload::SessionObserved(body) = &event.payload else {
            return;
        };
        let host = event.writer.host().clone();
        if let (Some(session), ObservedState::Working) = (&body.session, body.state) {
            let seen = self
                .working
                .entry((session.clone(), host.clone()))
                .or_insert(event.ts);
            *seen = (*seen).max(event.ts);
        }
        let key = (host.clone(), body.observer_key.clone());
        if body.state == ObservedState::Ended {
            self.windows.remove(&key);
            return;
        }
        let since = self
            .windows
            .get(&key)
            .filter(|known| known.state == body.state)
            .map_or(event.ts, |known| known.since);
        self.windows.insert(
            key,
            ObservedAgent {
                host,
                observer_key: body.observer_key.clone(),
                harness: body.harness,
                state: body.state,
                since,
                updated_at: event.ts,
                session: body.session.clone(),
                worktree: body.worktree.clone(),
                context: body.context.clone(),
            },
        );
    }

    pub fn working_at(&self, session: &SessionId, host: &HostId) -> Option<UtcTime> {
        self.working.get(&(session.clone(), host.clone())).copied()
    }

    pub fn shown(
        &self,
        features: &BTreeMap<NodePath, FeatureState>,
        as_of: UtcTime,
    ) -> Vec<ObservedAgent> {
        self.windows
            .values()
            .filter(|window| {
                as_of.millis() - window.updated_at.millis()
                    <= observed_ttl_ms(window.state, window.session.is_some())
            })
            .filter(|window| {
                window.session.as_ref().is_none_or(|session| {
                    !features.values().any(|feature| {
                        feature.session.as_ref() == Some(session)
                            && crate::reduce::motion::is_moving(feature)
                    })
                })
            })
            .fold(
                BTreeMap::<(HostId, Option<&str>, &str), &ObservedAgent>::new(),
                |mut latest, window| {
                    let terminal = match window.context.as_deref() {
                        Some(context) => (window.host.clone(), Some(context), ""),
                        None => (window.host.clone(), None, window.observer_key.as_str()),
                    };
                    latest
                        .entry(terminal)
                        .and_modify(|kept| {
                            if window.updated_at > kept.updated_at {
                                *kept = window;
                            }
                        })
                        .or_insert(window);
                    latest
                },
            )
            .into_values()
            .cloned()
            .collect()
    }
}
