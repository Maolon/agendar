#![forbid(unsafe_code)]

use std::sync::PoisonError;

use agendar_core::model::{HostId, WakeRequestState, WakeStatus as CoreStatus, WakeTrigger};
use agendar_core::runtime::wake::agent_live;

use super::shared::{event_id, harness_name, not_found, project_slug};
use super::write::WRITES;
use super::{FfiError, Session, WakeHost, WakeProfile, WakeRequest, WakeState, WakeStatus};

impl Session {
    pub fn wake_state(&self, project: String) -> Result<WakeState, FfiError> {
        let slug = project_slug("/project", &project)?;
        let fresh = self.cached()?;
        let state = fresh
            .state
            .projects
            .get(&slug)
            .ok_or_else(|| not_found("Project", &project))?;
        let here = self.service.host();
        Ok(WakeState {
            hosts: state
                .wake
                .hosts
                .iter()
                .map(|host| WakeHost {
                    host: host.host.as_str().to_owned(),
                    profiles: host
                        .profiles
                        .iter()
                        .map(|profile| WakeProfile {
                            id: profile.id.clone(),
                            label: profile.label.clone(),
                            harness: harness_name(profile.harness),
                            auto_wake_threads: profile.auto_wake_threads,
                        })
                        .collect(),
                    primary: host.primary,
                    is_this_device: &host.host == here,
                    updated_at: host.updated_at.canonical(),
                })
                .collect(),
            latest: state.wake.latest.as_deref().map(request),
            agent_live: agent_live(state),
        })
    }

    pub fn request_wake(
        &self,
        project: String,
        thread_id: Option<String>,
        target_host: Option<String>,
        profile: Option<String>,
    ) -> Result<String, FfiError> {
        let slug = project_slug("/project", &project)?;
        let trigger = match thread_id.as_deref() {
            Some(id) => WakeTrigger::Thread {
                thread_id: event_id("/thread_id", id)?,
            },
            None => WakeTrigger::Manual,
        };
        let target = target_host
            .as_deref()
            .map(|id| {
                HostId::parse(id).map_err(|error| FfiError::from(error.with_field("/target_host")))
            })
            .transpose()?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let id = self
            .service
            .wake_request_human(&slug, trigger, target, profile)?;
        Ok(id.as_str().to_owned())
    }
}

fn request(state: &WakeRequestState) -> WakeRequest {
    WakeRequest {
        id: state.id.as_str().to_owned(),
        thread_id: state.trigger.thread().map(|id| id.as_str().to_owned()),
        target_host: state
            .target_host
            .as_ref()
            .map(|host| host.as_str().to_owned()),
        profile: state.profile.clone(),
        status: match state.status {
            CoreStatus::Requested => WakeStatus::Requested,
            CoreStatus::Claimed => WakeStatus::Claimed,
            CoreStatus::Started => WakeStatus::Started,
            CoreStatus::Skipped => WakeStatus::Skipped,
            CoreStatus::Failed => WakeStatus::Failed,
        },
        host: state.host.as_ref().map(|host| host.as_str().to_owned()),
        detail: state.detail.clone(),
        automatic: state.automatic,
        requested_at: state.requested_at.canonical(),
        updated_at: state.updated_at.canonical(),
    }
}
