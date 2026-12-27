use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::wake::{HostWakeReady, WakeLifecycle, WakeRequested, WakeTrigger};
use crate::model::{EventId, EventPayload, HostId, ProjectSlug, Refs};
use crate::vault::{Clock, EventDraft as VaultDraft, SystemClock};

use super::{Service, cli_token};

impl Service {
    pub fn wake_request_human(
        &self,
        project: &ProjectSlug,
        trigger: WakeTrigger,
        target_host: Option<HostId>,
        profile: Option<String>,
    ) -> Result<EventId> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        if let Some(thread) = trigger.thread()
            && !state.mail.contains_key(thread)
        {
            return Err(AgendarError::new(
                ErrorCode::NotFound,
                format!("Thread {thread} was not found."),
            )
            .with_detail("mail_thread_not_found"));
        }
        let wake = &state.wake;
        if wake.hosts.is_empty() {
            return Err(AgendarError::new(
                ErrorCode::Context,
                format!("No computer is armed to wake an agent for {project}."),
            )
            .with_detail("no_wake_host")
            .with_hint(format!(
                "On the computer that should start agents, run `{} wake init-sample`, enable it, then `{} wake tick`.",
                cli_token(),
                cli_token()
            )));
        }
        let offers = |host: &HostId| {
            wake.host(host).is_some_and(|entry| {
                profile
                    .as_deref()
                    .is_none_or(|wanted| entry.profiles.iter().any(|p| p.id == wanted))
            })
        };
        let handler = match &target_host {
            Some(host) => offers(host).then_some(host),
            None => wake.designated_host(profile.as_deref()),
        };
        if handler.is_none() {
            return Err(AgendarError::new(
                ErrorCode::Context,
                "No armed computer offers that wake target.",
            )
            .with_detail("wake_target_unavailable")
            .with_hint(format!(
                "Run `{} wake status` to see the armed computers and their profiles.",
                cli_token()
            )));
        }
        let causes = trigger.thread().into_iter().cloned().collect();
        let draft = VaultDraft {
            refs: Refs {
                causes,
                ..Refs::default()
            },
            payload: EventPayload::WakeRequested(WakeRequested {
                trigger,
                target_host,
                profile,
            }),
        };
        Ok(self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id)
    }

    pub fn append_wake_ready(&self, project: &ProjectSlug, body: HostWakeReady) -> Result<EventId> {
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::HostWakeReady(body),
        };
        Ok(self
            .append(&self.steward_key(project), draft, None)?
            .event
            .id)
    }

    pub fn append_wake_lifecycle(
        &self,
        project: &ProjectSlug,
        body: WakeLifecycle,
    ) -> Result<EventId> {
        let causes = match &body.request_id {
            Some(request) => vec![request.clone()],
            None => body.trigger.thread().into_iter().cloned().collect(),
        };
        let draft = VaultDraft {
            refs: Refs {
                causes,
                ..Refs::default()
            },
            payload: EventPayload::WakeLifecycle(body),
        };
        Ok(self
            .append(&self.steward_key(project), draft, None)?
            .event
            .id)
    }
}
