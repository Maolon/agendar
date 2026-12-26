use std::collections::BTreeMap;

use crate::model::event::{Event, EventPayload};
use crate::model::ids::{EventId, HostId, ProjectSlug, UtcTime};
use crate::model::wake::{
    HostWakeReady, MAX_WAKE_REQUESTS, ProjectWakeHost, ProjectWakeState, WakeOutcome,
    WakeRequestState, WakeStatus,
};
use crate::reduce::FoldNote;

pub const fn is_wake(event: &Event) -> bool {
    matches!(
        event.payload,
        EventPayload::HostWakeReady(_)
            | EventPayload::WakeRequested(_)
            | EventPayload::WakeLifecycle(_)
    )
}

#[derive(Debug, Default)]
pub struct WakeFold {
    ready: BTreeMap<HostId, (HostWakeReady, UtcTime)>,
    requests: BTreeMap<EventId, WakeRequestState>,
}

impl WakeFold {
    pub fn apply(&mut self, event: &Event) -> Option<FoldNote> {
        let host = event.writer.host().clone();
        match &event.payload {
            EventPayload::HostWakeReady(body) => {
                self.ready.insert(host, (body.clone(), event.ts));
                None
            }
            EventPayload::WakeRequested(body) => {
                self.requests.insert(
                    event.id.clone(),
                    WakeRequestState {
                        id: event.id.clone(),
                        trigger: body.trigger.clone(),
                        target_host: body.target_host.clone(),
                        profile: body.profile.clone(),
                        status: WakeStatus::Requested,
                        host: None,
                        session: None,
                        detail: None,
                        automatic: false,
                        requested_at: event.ts,
                        updated_at: event.ts,
                    },
                );
                None
            }
            EventPayload::WakeLifecycle(body) => {
                let Some(request_id) = &body.request_id else {
                    self.requests.insert(
                        event.id.clone(),
                        WakeRequestState {
                            id: event.id.clone(),
                            trigger: body.trigger.clone(),
                            target_host: None,
                            profile: None,
                            status: WakeStatus::Claimed,
                            host: Some(host),
                            session: None,
                            detail: None,
                            automatic: true,
                            requested_at: event.ts,
                            updated_at: event.ts,
                        },
                    );
                    return None;
                };
                let Some(request) = self.requests.get_mut(request_id) else {
                    return Some(FoldNote::history(format!(
                        "wake.lifecycle names unknown wake {request_id}."
                    )));
                };
                transition(request, &host, &body.outcome, event.ts)
            }
            _ => None,
        }
    }

    pub fn finish(&self, slug: &ProjectSlug) -> ProjectWakeState {
        let hosts = self
            .ready
            .iter()
            .filter(|(_, (ready, _))| ready.enabled && ready.projects.contains(slug))
            .map(|(host, (ready, ts))| ProjectWakeHost {
                host: host.clone(),
                profiles: ready.profiles.clone(),
                primary: ready.primary_projects.contains(slug),
                updated_at: *ts,
            })
            .collect();
        let mut newest: Vec<&WakeRequestState> = self.requests.values().collect();
        newest.sort_by(|left, right| {
            (right.requested_at, &right.id).cmp(&(left.requested_at, &left.id))
        });
        newest.truncate(MAX_WAKE_REQUESTS);
        let latest = newest.first().map(|request| Box::new((*request).clone()));
        let requests = newest
            .into_iter()
            .map(|request| (request.id.clone(), request.clone()))
            .collect();
        ProjectWakeState {
            hosts,
            latest,
            requests,
        }
    }
}

fn transition(
    request: &mut WakeRequestState,
    host: &HostId,
    outcome: &WakeOutcome,
    ts: UtcTime,
) -> Option<FoldNote> {
    if request.status.is_final() {
        return Some(FoldNote::history(format!(
            "Wake {} is already {}.",
            request.id,
            request.status.as_str()
        )));
    }
    if request.status == WakeStatus::Claimed && request.host.as_ref() != Some(host) {
        return Some(FoldNote::history(format!(
            "Wake {} is claimed by another host.",
            request.id
        )));
    }
    match outcome {
        WakeOutcome::Claimed => {
            if request.status == WakeStatus::Claimed {
                return Some(FoldNote::history(format!(
                    "Wake {} is already claimed.",
                    request.id
                )));
            }
        }
        WakeOutcome::Started { session, profile } => {
            request.session = session.clone();
            request.profile = Some(profile.clone());
            request.detail = None;
        }
        WakeOutcome::Skipped { reason } | WakeOutcome::Failed { reason } => {
            request.detail = Some(reason.clone());
        }
    }
    request.status = outcome.status();
    request.host = Some(host.clone());
    request.updated_at = request.updated_at.max(ts);
    None
}
