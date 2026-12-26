use super::*;
use crate::model::resource::refuse;
use crate::model::{ResourceChange, ResourceEvent, Resources, invalid_resource};
use crate::vault::IdSource;

pub(super) fn assigned(state: &ProjectState, session: &SessionId) -> Resources {
    state
        .resources
        .iter()
        .filter(|(_, row)| !row.removed && row.session.as_ref() == Some(session))
        .map(|(key, row)| (key.clone(), row.clone()))
        .collect()
}

impl Service {
    pub fn resources(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<Resources> {
        self.require_session(session, project)?;
        let fresh = self.refresh(SystemClock.now(), cached)?;
        Ok(fresh
            .state
            .projects
            .get(project)
            .map(|p| assigned(p, session))
            .unwrap_or_default())
    }
    pub fn report_resource(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        change: ResourceChange,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        let input = json!(change);
        if let Some(key) = request_id
            && let Some(entry) = self.runtime()?.operations.get(&format!("{session}/{key}"))
        {
            let record = known_operation(entry)?;
            if record.input_digest
                != Self::digest_input("resource", project, session, request_id, &input)?
            {
                return Err(AgendarError::new(
                    ErrorCode::RequestConflict,
                    "Request id was reused with different input.",
                )
                .with_detail("request_conflict"));
            }
            if record.status == OperationStatus::Committed
                && let Some(result) = &record.result
            {
                return Ok(replayed(result.clone()));
            }
        }
        let agent = Agent {
            session: session.clone(),
            harness: registration.harness,
        };
        let meter = change.meter.clone();
        let draft = self.resource_draft(
            project,
            ResourceEvent {
                agent: Some(agent),
                change,
            },
        )?;
        self.run_operation(
            "resource",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |written| self.resource_result(project, &meter, &written.event.id),
        )
    }

    pub fn adjust_resource(&self, project: &ProjectSlug, change: ResourceChange) -> Result<Value> {
        let meter = change.meter.clone();
        let draft = self.resource_draft(
            project,
            ResourceEvent {
                agent: None,
                change,
            },
        )?;
        let written = self.append(&self.operator_key(project), draft, None)?;
        self.resource_result(project, &meter, &written.event.id)
    }

    fn resource_draft(&self, project: &ProjectSlug, body: ResourceEvent) -> Result<VaultDraft> {
        body.change.check_new()?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        if let crate::model::ResourceAction::Consume {
            scope: Some(scope),
            at,
            ..
        } = &body.change.action
        {
            let valid = fresh.events.iter().any(|event| event.id == scope.attempt && &event.project == project
                && event.writer.session() == body.agent.as_ref().map(|a|&a.session)
                && event.ts <= *at
                && matches!(&event.payload,EventPayload::WorkProgress(progress) if progress.status == WorkStatus::Started));
            if !valid {
                return Err(refuse(
                    "action/scope/attempt",
                    "resource_scope",
                    "`scope.attempt` must be a start event of your own session in this project.",
                ));
            }
        }
        let mut rows = Resources::new();
        if let Some(state) = fresh.state.projects.get(project) {
            if state.summary.archived {
                return Err(refuse(
                    "meter",
                    "resource_archived",
                    "This project is archived.",
                ));
            }
            if let Some(row) = state.resources.get(&body.change.meter) {
                rows.insert(body.change.meter.clone(), row.clone());
            }
        }
        crate::reduce::resources::apply(
            &mut rows,
            &body,
            &UlidIdSource.next_event_id(),
            now,
            false,
        )?;
        Ok(VaultDraft {
            refs: Refs {
                causes: body.change.causes(),
                ..Default::default()
            },
            payload: EventPayload::Resource(body),
        })
    }
    fn resource_result(&self, project: &ProjectSlug, meter: &str, id: &EventId) -> Result<Value> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let row = self
            .project(&fresh, project)?
            .resources
            .get(meter)
            .ok_or_else(invalid_resource)?;
        if &row.revision != id {
            return Err(refuse(
                "base",
                "resource_conflict",
                "Another change landed first. This one is recorded as a conflict for the owner.",
            ));
        }
        Ok(
            json!({"event_id":id,"meter":meter,"revision":row.revision,"adjustment":row.adjustment,"conflicts":row.conflicts}),
        )
    }
}
