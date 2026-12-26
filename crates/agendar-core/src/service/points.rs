use super::*;
use crate::model::{PointCommand, PointEvent, PointUpdate, invalid_point};
use crate::reduce::points::{current, holds};

pub(super) fn require_open(state: &ProjectState, node: &NodePath) -> Result<()> {
    if let Some(point) = state
        .points
        .values()
        .find(|p| holds(p, &state.features, node))
    {
        return Err(AgendarError::new(
            ErrorCode::Policy,
            format!(
                "Step held by decision {} on {}. Read inbox; independent steps can continue.",
                point.id, point.node
            ),
        ));
    }
    Ok(())
}

impl Service {
    pub fn decision_points(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: Option<&NodePath>,
    ) -> Result<Vec<crate::model::PointState>> {
        self.require_session(session, project)?;
        let fresh = self.refresh(SystemClock.now(), true)?;
        let Some(state) = fresh.state.projects.get(project) else {
            return Ok(Vec::new());
        };
        Ok(state
            .points
            .values()
            .filter(|p| {
                !p.closed()
                    && current(p, &state.features)
                    && node.is_none_or(|n| n == &p.node)
                    && state.features[&p.node].session.as_ref() == Some(session)
            })
            .cloned()
            .collect())
    }

    pub fn report_point(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        attempt: &EventId,
        update: PointUpdate,
        request_id: Option<&str>,
    ) -> Result<Value> {
        update.validate(false)?;
        let registration = self.require_session(session, project)?;
        let input = json!({"node":node,"attempt":attempt,"update":update});
        if let Some(key) = request_id
            && let Some(entry) = self.runtime()?.operations.get(&format!("{session}/{key}"))
        {
            let record = known_operation(entry)?;
            if record.input_digest
                != Self::digest_input("point", project, session, request_id, &input)?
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
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let feature = state.features.get(node).ok_or_else(invalid_point)?;
        if state.summary.archived
            || feature.session.as_ref() != Some(session)
            || feature.attempt.as_ref() != Some(attempt)
            || feature.progress != Progress::Doing
        {
            return Err(invalid_point());
        }
        match &update {
            PointUpdate::Report { .. } => require_open(state, node)?,
            PointUpdate::Result { id, outcome, .. } => {
                let point = state.points.get(id).ok_or_else(invalid_point)?;
                if &point.attempt != attempt || &point.node != node || !point.accepts(&update) {
                    return Err(invalid_point());
                }
                if *outcome == crate::model::PointOutcome::Applied {
                    require_open(state, node)?;
                }
            }
            PointUpdate::Request { .. } => return Err(invalid_point()),
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                attempt: Some(attempt.clone()),
                causes: update.causes(),
                ..Refs::default()
            },
            payload: EventPayload::Point(PointEvent {
                agent: Some(Agent {
                    session: session.clone(),
                    harness: registration.harness,
                }),
                update: update.clone(),
            }),
        };
        self.run_operation(
            "point",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |written| {
                let after = self.refresh(SystemClock.now(), false)?;
                let state = self.project(&after, project)?;
                let id = match &update {
                    PointUpdate::Result { id, .. } => id,
                    _ => &written.event.id,
                };
                let point = state.points.get(id).ok_or_else(invalid_point)?;
                if point.revision != written.event.id {
                    return Err(invalid_point());
                }
                Ok(json!({"point":point,"runnable":attention::runnable_nodes(session,state)}))
            },
        )
    }

    pub fn request_point(
        &self,
        project: &ProjectSlug,
        id: &EventId,
        revision: &EventId,
        owner: &SessionId,
        action: PointCommand,
    ) -> Result<EventId> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let point = state.points.get(id).ok_or_else(invalid_point)?;
        let update = PointUpdate::Request {
            id: id.clone(),
            revision: revision.clone(),
            action,
        };
        if state.summary.archived
            || !current(point, &state.features)
            || !point.accepts(&update)
            || state.features[&point.node].session.as_ref() != Some(owner)
        {
            return Err(invalid_point());
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(point.node.clone()),
                attempt: Some(point.attempt.clone()),
                causes: update.causes(),
                ..Refs::default()
            },
            payload: EventPayload::Point(PointEvent {
                agent: None,
                update,
            }),
        };
        let result = self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id;
        let after = self.refresh(SystemClock.now(), false)?;
        if self
            .project(&after, project)?
            .points
            .get(id)
            .is_none_or(|p| p.revision != result)
        {
            return Err(invalid_point());
        }
        Ok(result)
    }
}
