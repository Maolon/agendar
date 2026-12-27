#![forbid(unsafe_code)]
use super::shared::{event_id, project_slug, step_title};
use super::write::{WRITES, find_event};
use super::{
    FfiError, PointAction, PointMessage, PointOutcome, PointRow, RefusalCode, Session, Surface,
};
use agendar_core::model::{
    MailAuthor, MailThreadState, PointCommand, PointOutcome as ResultKind, PointState, Progress,
    ProjectState,
};
use agendar_core::reduce::activity::harness_label;

pub(super) fn live(project: &ProjectState, p: &PointState) -> bool {
    !project.summary.archived
        && !p.closed()
        && project.features.get(&p.node).is_some_and(|f| {
            f.progress == Progress::Doing
                && f.attempt.as_ref() == Some(&p.attempt)
                && f.session.as_ref() == Some(&p.agent.session)
        })
}

fn subject(p: &PointState) -> String {
    format!(
        "{} · {}",
        p.report.choice.chars().take(85).collect::<String>(),
        p.id
    )
}
fn thread<'a>(project: &'a ProjectState, p: &PointState) -> Option<&'a MailThreadState> {
    let key = subject(p);
    project.mail.values().find(|t| {
        t.node.as_ref() == Some(&p.node)
            && t.subject.as_ref() == Some(&key)
            && t.messages
                .first()
                .is_some_and(|m| m.author == MailAuthor::Human)
    })
}
pub(super) fn rows(project: &ProjectState) -> Vec<PointRow> {
    let mut rows = project
        .points
        .values()
        .map(|p| {
            let r = &p.report;
            let active = live(project, p);
            let messages = thread(project, p)
                .into_iter()
                .flat_map(|t| &t.messages)
                .map(|m| PointMessage {
                    id: m.id.to_string(),
                    author: m
                        .author
                        .agent()
                        .map(|a| harness_label(a.harness).to_owned()),
                    body: m.body.clone(),
                })
                .collect();
            let affected = project
                .features
                .get(&p.node)
                .into_iter()
                .flat_map(|f| &f.unblocks)
                .filter(|n| {
                    project
                        .features
                        .get(*n)
                        .is_some_and(|f| !f.progress.is_terminal())
                })
                .map(|n| step_title(project, n))
                .collect();
            PointRow {
                id: p.id.to_string(),
                revision: p.revision.to_string(),
                owner: p.agent.session.to_string(),
                node: p.node.to_string(),
                attempt: p.attempt.to_string(),
                step_title: step_title(project, &p.node),
                agent: harness_label(p.agent.harness).to_owned(),
                at: p.ts.to_string(),
                choice: r.choice.clone(),
                reason: r.reason.clone(),
                consequence: r.consequence.clone(),
                next: r.next.clone(),
                alternative: r.alternative.clone(),
                user_visible: r.user_visible,
                scope_change: r.scope_change,
                costly: r.costly,
                live: active,
                held: active && p.held,
                applied: p.applied,
                pending: p.pending.map(|a| match a {
                    PointCommand::Pause => PointAction::Pause,
                    PointCommand::Resume => PointAction::Resume,
                    PointCommand::Revert => PointAction::Revert,
                    PointCommand::Abort => PointAction::Abort,
                }),
                outcome: p.outcome.map(|v| match v {
                    ResultKind::Applied => PointOutcome::Applied,
                    ResultKind::Paused => PointOutcome::Paused,
                    ResultKind::Resumed => PointOutcome::Resumed,
                    ResultKind::Aborted => PointOutcome::Aborted,
                    ResultKind::Reverted => PointOutcome::Reverted,
                    ResultKind::Changed => PointOutcome::Changed,
                    ResultKind::Incomplete => PointOutcome::Incomplete,
                }),
                detail: p.detail.clone(),
                affected,
                messages,
            }
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| (b.held, b.live, &b.at).cmp(&(a.held, a.live, &a.at)));
    rows
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    pub fn request_point(
        &self,
        project: String,
        id: String,
        expected_revision: String,
        owner: String,
        action: PointAction,
        message: Option<String>,
        surface: Surface,
    ) -> Result<String, FfiError> {
        if surface != Surface::App {
            return Err(FfiError::refused(
                RefusalCode::SurfaceNotAllowed,
                "Open the decision on the iPhone to intervene.",
            ));
        }
        let slug = project_slug("/project", &project)?;
        let id = event_id("/id", &id)?;
        let expected = event_id("/expected_revision", &expected_revision)?;
        let _writes = WRITES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fresh = self.write_refresh()?;
        let project = self.service.project(&fresh, &slug)?;
        let stale = || {
            FfiError::refused(
                RefusalCode::StaleRevision,
                "Refresh the decision before acting.",
            )
        };
        let p = project
            .points
            .get(&id)
            .filter(|p| {
                live(project, p) && p.revision == expected && p.agent.session.as_str() == owner
            })
            .ok_or_else(stale)?;
        let writer = find_event(&fresh, &id).ok_or_else(stale)?;
        self.refuse_while_waiting(&fresh, &slug, Some(&writer.writer))?;
        let cmd = match action {
            PointAction::Discuss => {
                let body = message.filter(|m| !m.trim().is_empty()).ok_or_else(stale)?;
                let prior = thread(project, p);
                let w = self.service.mail_post_human(
                    &slug,
                    prior.map(|t| &t.id),
                    prior.is_none().then(|| subject(p)),
                    prior.is_none().then(|| p.node.clone()),
                    prior.is_none().then(|| p.agent.session.clone()),
                    body,
                    vec![],
                    vec![],
                )?;
                return Ok(w.message_id.to_string());
            }
            PointAction::Pause => PointCommand::Pause,
            PointAction::Resume => PointCommand::Resume,
            PointAction::Abort => PointCommand::Abort,
            PointAction::Revert => PointCommand::Revert,
        };
        if message.is_some() || p.pending.is_some() {
            return Err(stale());
        }
        self.service
            .request_point(&slug, &id, &expected, &p.agent.session, cmd)
            .map(|id| id.to_string())
            .map_err(|e| {
                if e.field() == Some("/point") {
                    stale()
                } else {
                    e.into()
                }
            })
    }
}
