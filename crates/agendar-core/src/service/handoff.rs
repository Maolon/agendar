use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::handoff::{
    HandoffAction, HandoffStatus, MAX_HANDOFF_MAX_HOPS, MAX_HANDOFF_NOTE, MailHandoffEvent,
    MailHandoffState,
};
use crate::model::mail::{
    MAX_MAIL_ARTIFACT_TITLE, MailArtifact, MailAttachment, MailAuthor, MailPosted, MailThreadState,
    MailThreadStatus, normalize_mail_tag,
};
use crate::model::{
    EventId, EventPayload, ProjectSlug, Refs, SessionId, State, UtcTime, WriterId, WriterRole,
};
use crate::reduce::audience::{Audience, Route};
use crate::reduce::mail_links::{message_targets, one_line, project_title, thread_title};
use crate::vault::{Clock, EventDraft as VaultDraft, SystemClock};

use super::mail::{MailListItem, list_item, message_preview};
use super::{Service, cli_token};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailReferencedThread {
    pub project: ProjectSlug,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_title: Option<String>,
    pub thread_id: EventId,
    pub found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<MailThreadStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_from: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<UtcTime>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailHandoffInboxItem {
    pub handoff_id: EventId,
    pub chain_id: EventId,
    pub hop: u8,
    pub max_hops: u8,
    pub thread_id: EventId,
    pub from_project: ProjectSlug,
    pub from_thread: EventId,
    pub from_human: bool,
    pub author_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_session: Option<SessionId>,
    pub route: Route,
    pub summary: String,
    pub created_at: UtcTime,
    pub read_source: String,
    pub ack: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandoffSpec {
    pub to_project: Option<ProjectSlug>,
    pub to_thread: Option<EventId>,
    pub in_reply_to: Option<EventId>,
    pub max_hops: Option<u8>,
    pub target_session: Option<SessionId>,
}

impl Service {
    pub fn resolve_thread_refs(
        &self,
        project: &ProjectSlug,
        raws: &[String],
    ) -> Result<Vec<MailArtifact>> {
        if raws.is_empty() {
            return Ok(Vec::new());
        }
        let fresh = self.refresh(SystemClock.now(), false)?;
        raws.iter()
            .enumerate()
            .map(|(index, raw)| {
                thread_ref(&fresh.state, project, raw)
                    .map_err(|error| error.with_field(format!("/thread_refs/{index}")))
            })
            .collect()
    }

    pub fn handoff_artifact(
        &self,
        project: &ProjectSlug,
        from_thread: Option<&EventId>,
        spec: HandoffSpec,
    ) -> Result<MailArtifact> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        handoff_artifact(&fresh.state, project, from_thread, spec)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_handoff_send_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        thread_id: &EventId,
        spec: HandoffSpec,
        body: String,
        attachments: Vec<MailAttachment>,
        mut artifacts: Vec<MailArtifact>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        if body.trim().is_empty() {
            return Err(AgendarError::validation_at(
                "/message",
                "mail_handoff_message",
                "A handoff needs a message saying what you ask of the other thread.",
            ));
        }
        self.check_images(project, &attachments)?;
        self.check_artifacts(project, &artifacts)?;
        let author = self.agent_author(project, session)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        if !state.mail.contains_key(thread_id) {
            return Err(thread_not_found(project, thread_id));
        }
        let handoff = handoff_artifact(&fresh.state, project, Some(thread_id), spec)?;
        artifacts.push(handoff);
        crate::model::validate::validate_mail_artifacts(&artifacts)?;
        check_thread_links(&fresh.state, project, Some(thread_id), &artifacts)?;
        let draft = VaultDraft {
            refs: Refs {
                causes: vec![thread_id.clone()],
                ..Refs::default()
            },
            payload: EventPayload::MailPosted(MailPosted {
                thread_id: Some(thread_id.clone()),
                author,
                subject: None,
                node: None,
                target_session: None,
                body: body.clone(),
                attachments: attachments.clone(),
                artifacts: artifacts.clone(),
            }),
        };
        let input = json!({
            "thread_id": thread_id,
            "body": body,
            "attachments": attachments,
            "artifacts": artifacts,
        });
        let mut value = self.run_operation(
            "mail_handoff_send",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "thread_id": thread_id,
                    "message_id": appended.event.id,
                    "handoff_id": appended.event.id,
                }))
            },
        )?;
        if let Some(handoff_id) = value["handoff_id"]
            .as_str()
            .and_then(|id| EventId::parse(id).ok())
            && let Ok(fresh) = self.refresh(SystemClock.now(), false)
            && let Some(handoff) = find_handoff(&fresh.state, &handoff_id)
        {
            value["chain_id"] = json!(handoff.chain_id);
            value["hop"] = json!(handoff.hop);
            value["max_hops"] = json!(handoff.max_hops);
            value["status"] = json!(handoff.status);
            value["needs_human_approval"] = json!(handoff.status.needs_human());
            value["to_project"] = json!(handoff.to_project);
            value["to_thread"] = json!(handoff.to_thread);
        }
        Ok(value)
    }

    pub fn mail_handoff_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        handoff_id: &EventId,
        action: HandoffAction,
        note: Option<String>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        if action.human_only() {
            return Err(AgendarError::new(
                ErrorCode::Policy,
                format!(
                    "Only the human may {} a handoff; an agent acks or completes it.",
                    action.as_str()
                ),
            )
            .with_field("/action")
            .with_detail("mail_handoff_actor"));
        }
        let note = clean_note(note)?;
        let author = self.agent_author(project, session)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let handoff =
            find_handoff(&fresh.state, handoff_id).ok_or_else(|| handoff_not_found(handoff_id))?;
        if &handoff.to_project != project {
            return Err(AgendarError::new(
                ErrorCode::Context,
                format!(
                    "Handoff {handoff_id} goes to project {}, not {project}: only its target project's agents ack or complete it.",
                    handoff.to_project
                ),
            )
            .with_field("/handoff")
            .with_detail("mail_handoff_not_incoming"));
        }
        let journaled = match request_id {
            Some(id) => self
                .runtime()?
                .operations
                .contains_key(&format!("{session}/{id}")),
            None => false,
        };
        if !journaled {
            match (action, handoff.status) {
                (_, HandoffStatus::Completed) | (HandoffAction::Ack, HandoffStatus::Accepted) => {
                    return Ok(json!({
                        "handoff_id": handoff_id,
                        "event_id": Value::Null,
                        "status": handoff.status,
                        "already": true,
                    }));
                }
                (
                    _,
                    HandoffStatus::PendingApproval
                    | HandoffStatus::Declined
                    | HandoffStatus::Stopped,
                ) => return Err(not_actionable(handoff, action)),
                _ => {}
            }
        }
        let draft = handoff_draft(handoff, author, action, note.clone(), None);
        let input = json!({"handoff_id": handoff_id, "action": action, "note": note});
        let command = match action {
            HandoffAction::Complete => "mail_handoff_complete",
            _ => "mail_handoff_ack",
        };
        let status = match action {
            HandoffAction::Complete => HandoffStatus::Completed,
            _ => HandoffStatus::Accepted,
        };
        self.run_operation(
            command,
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "handoff_id": handoff_id,
                    "event_id": appended.event.id,
                    "status": status,
                    "already": false,
                }))
            },
        )
    }

    pub fn mail_handoff_human(
        &self,
        project: &ProjectSlug,
        handoff_id: &EventId,
        action: HandoffAction,
        note: Option<String>,
        max_hops: Option<u8>,
    ) -> Result<Option<EventId>> {
        if !action.human_only() {
            return Err(AgendarError::validation_at(
                "/action",
                "mail_handoff_actor",
                "The human approves, declines or stops a handoff; agents ack and complete.",
            ));
        }
        if let Some(hops) = max_hops {
            if action != HandoffAction::Approve {
                return Err(AgendarError::validation_at(
                    "/max_hops",
                    "mail_handoff_max_hops",
                    "Only an approval sets a chain's hop budget.",
                ));
            }
            if hops == 0 || hops > MAX_HANDOFF_MAX_HOPS {
                return Err(AgendarError::validation_at(
                    "/max_hops",
                    "mail_handoff_max_hops",
                    format!("A handoff chain allows 1 to {MAX_HANDOFF_MAX_HOPS} hops."),
                ));
            }
        }
        let note = clean_note(note)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        self.project(&fresh, project)?;
        let handoff =
            find_handoff(&fresh.state, handoff_id).ok_or_else(|| handoff_not_found(handoff_id))?;
        if &handoff.from_project != project && &handoff.to_project != project {
            return Err(AgendarError::new(
                ErrorCode::Context,
                format!(
                    "Handoff {handoff_id} joins projects {} and {}; act on it from one of them.",
                    handoff.from_project, handoff.to_project
                ),
            )
            .with_field("/project")
            .with_detail("mail_handoff_project"));
        }
        let status = handoff.status;
        let already = match action {
            HandoffAction::Approve => match status {
                HandoffStatus::PendingApproval => false,
                HandoffStatus::BudgetExhausted => false,
                HandoffStatus::Waiting | HandoffStatus::Accepted
                    if max_hops.is_some_and(|hops| hops > handoff.max_hops) =>
                {
                    false
                }
                HandoffStatus::Waiting | HandoffStatus::Accepted => true,
                HandoffStatus::Completed | HandoffStatus::Declined | HandoffStatus::Stopped => {
                    return Err(not_actionable(handoff, action));
                }
            },
            HandoffAction::Decline => match status {
                HandoffStatus::Declined => true,
                HandoffStatus::Completed | HandoffStatus::Stopped => {
                    return Err(not_actionable(handoff, action));
                }
                _ => false,
            },
            HandoffAction::Stop => status == HandoffStatus::Stopped,
            HandoffAction::Ack | HandoffAction::Complete => {
                return Err(AgendarError::validation_at(
                    "/action",
                    "mail_handoff_actor",
                    "The human approves, declines or stops a handoff.",
                ));
            }
        };
        if already {
            return Ok(None);
        }
        let draft = handoff_draft(handoff, MailAuthor::Human, action, note, max_hops);
        Ok(Some(
            self.append(&self.operator_key(project), draft, None)?
                .event
                .id,
        ))
    }

    pub fn mail_handoff_inbox(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<Vec<MailHandoffInboxItem>> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        Ok(handoff_inbox(self.project(&fresh, project)?, session, now))
    }

    pub fn mail_handoff_list(
        &self,
        project: &ProjectSlug,
        thread: Option<&EventId>,
        cached: bool,
    ) -> Result<Value> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        let state = self.project(&fresh, project)?;
        if let Some(thread) = thread
            && !state.mail.contains_key(thread)
        {
            return Err(thread_not_found(project, thread));
        }
        let threads = state
            .mail
            .values()
            .filter(|candidate| thread.is_none_or(|wanted| &candidate.id == wanted));
        let mut incoming: Vec<&MailHandoffState> = Vec::new();
        let mut outgoing: Vec<&MailHandoffState> = Vec::new();
        for candidate in threads {
            incoming.extend(&candidate.incoming_handoffs);
            outgoing.extend(&candidate.outgoing_handoffs);
        }
        for list in [&mut incoming, &mut outgoing] {
            list.sort_by(|left, right| {
                (left.created_at, &left.id).cmp(&(right.created_at, &right.id))
            });
        }
        Ok(json!({"incoming": incoming, "outgoing": outgoing}))
    }

    pub fn mail_list_all(
        &self,
        include_resolved: bool,
        cached: bool,
        tags: &[String],
        untagged: bool,
    ) -> Result<Vec<MailListItem>> {
        let wanted = tags
            .iter()
            .map(|tag| normalize_mail_tag(tag))
            .collect::<Result<Vec<_>>>()?;
        let fresh = self.refresh(SystemClock.now(), cached)?;
        let mut items: Vec<MailListItem> = Vec::new();
        for (slug, state) in &fresh.state.projects {
            if state.summary.archived {
                continue;
            }
            let wanted: Vec<&str> = wanted
                .iter()
                .map(|tag| {
                    state
                        .mail_tag_aliases
                        .get(tag)
                        .map_or(tag.as_str(), String::as_str)
                })
                .collect();
            items.extend(
                state
                    .mail
                    .values()
                    .filter(|thread| include_resolved || thread.status == MailThreadStatus::Open)
                    .filter(|thread| !untagged || thread.tags_by.is_none())
                    .filter(|thread| {
                        wanted
                            .iter()
                            .all(|tag| thread.tags.iter().any(|have| have == tag))
                    })
                    .map(|thread| {
                        let mut item = list_item(thread);
                        item.project = Some(slug.clone());
                        item
                    }),
            );
        }
        items.sort_by(|left, right| {
            (right.updated_at, &right.project, &right.thread_id).cmp(&(
                left.updated_at,
                &left.project,
                &left.thread_id,
            ))
        });
        Ok(items)
    }
}

fn handoff_inbox(
    state: &crate::model::ProjectState,
    session: &SessionId,
    now: UtcTime,
) -> Vec<MailHandoffInboxItem> {
    let mut items: Vec<MailHandoffInboxItem> = state
        .mail
        .values()
        .filter(|thread| thread.status == MailThreadStatus::Open)
        .flat_map(|thread| {
            thread
                .incoming_handoffs
                .iter()
                .filter(|handoff| handoff.status == HandoffStatus::Waiting)
                .map(move |handoff| {
                    let route = Audience::of_handoff(state, thread, handoff).route(
                        state,
                        Some(session),
                        handoff.updated_at,
                        now,
                    );
                    (handoff, route)
                })
                .filter(|(_, route)| *route != Route::Taken)
                .map(move |(handoff, route)| MailHandoffInboxItem {
                    handoff_id: handoff.id.clone(),
                    chain_id: handoff.chain_id.clone(),
                    hop: handoff.hop,
                    max_hops: handoff.max_hops,
                    thread_id: thread.id.clone(),
                    from_project: handoff.from_project.clone(),
                    from_thread: handoff.from_thread.clone(),
                    from_human: handoff.from_human,
                    author_label: handoff.author_label.clone(),
                    target_session: handoff.target_session.clone(),
                    route,
                    summary: handoff.summary.clone(),
                    created_at: handoff.created_at,
                    read_source: format!(
                        "{} mail read --from-project {} --thread {}",
                        cli_token(),
                        handoff.from_project,
                        handoff.from_thread
                    ),
                    ack: format!("{} mail handoff ack --handoff {}", cli_token(), handoff.id),
                })
        })
        .collect();
    items.sort_by(|left, right| {
        (left.created_at, &left.handoff_id).cmp(&(right.created_at, &right.handoff_id))
    });
    items
}

pub fn find_handoff<'a>(state: &'a State, id: &EventId) -> Option<&'a MailHandoffState> {
    state.projects.values().find_map(|project| {
        project.mail.values().find_map(|thread| {
            thread
                .outgoing_handoffs
                .iter()
                .find(|handoff| &handoff.id == id)
        })
    })
}

pub fn referenced_threads(
    state: &State,
    project: &ProjectSlug,
    thread: &MailThreadState,
) -> Vec<MailReferencedThread> {
    let mut targets = Vec::new();
    for message in &thread.messages {
        for target in message_targets(message, project, &state.projects, true) {
            if (&target.0, &target.1) != (project, &thread.id) && !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    targets
        .into_iter()
        .map(|(slug, thread_id)| {
            let known = state.projects.get(&slug);
            let found = known.and_then(|target| target.mail.get(&thread_id));
            let latest = found.and_then(|found| found.messages.last());
            MailReferencedThread {
                project_title: known.map(|_| project_title(&state.projects, &slug)),
                project: slug,
                thread_id,
                found: found.is_some(),
                title: found.map(thread_title),
                status: found.map(|found| found.status),
                latest_from: latest.map(|message| {
                    if message.author.is_human() {
                        "human"
                    } else {
                        "agent"
                    }
                }),
                preview: latest.map(message_preview),
                updated_at: found.map(|found| found.updated_at),
                tags: found.map(|found| found.tags.clone()).unwrap_or_default(),
            }
        })
        .collect()
}

pub(super) fn check_thread_links(
    state: &State,
    project: &ProjectSlug,
    thread: Option<&EventId>,
    artifacts: &[MailArtifact],
) -> Result<()> {
    for (index, artifact) in artifacts.iter().enumerate() {
        let (target_project, target_thread, self_code) = match artifact {
            MailArtifact::ThreadRef {
                project, thread_id, ..
            } => (project, thread_id, "mail_thread_ref_self"),
            MailArtifact::Handoff {
                to_project,
                to_thread,
                ..
            } => (to_project, to_thread, "mail_handoff_self"),
            _ => continue,
        };
        let field = format!("/artifacts/{index}");
        if target_project == project && thread == Some(target_thread) {
            return Err(AgendarError::validation_at(
                field,
                self_code,
                "A thread does not link or hand off to itself.",
            ));
        }
        let exists = state
            .projects
            .get(target_project)
            .is_some_and(|target| target.mail.contains_key(target_thread));
        if !exists {
            return Err(thread_not_found(target_project, target_thread).with_field(field));
        }
    }
    Ok(())
}

fn thread_ref(state: &State, project: &ProjectSlug, raw: &str) -> Result<MailArtifact> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix(crate::reduce::mail_links::THREAD_LINK_PREFIX)
        .unwrap_or(raw);
    let (slug, thread_id) = match raw.split_once('/') {
        Some((slug, id)) => (Some(ProjectSlug::parse(slug)?), EventId::parse(id)?),
        None => (None, EventId::parse(raw)?),
    };
    let owner = match slug {
        Some(slug) => slug,
        None if state
            .projects
            .get(project)
            .is_some_and(|own| own.mail.contains_key(&thread_id)) =>
        {
            project.clone()
        }
        None => state
            .projects
            .iter()
            .find(|(_, candidate)| candidate.mail.contains_key(&thread_id))
            .map(|(slug, _)| slug.clone())
            .ok_or_else(|| thread_not_found(project, &thread_id))?,
    };
    let thread = state
        .projects
        .get(&owner)
        .and_then(|target| target.mail.get(&thread_id))
        .ok_or_else(|| thread_not_found(&owner, &thread_id))?;
    Ok(MailArtifact::ThreadRef {
        project: owner,
        thread_id,
        title: Some(one_line(&thread_title(thread), MAX_MAIL_ARTIFACT_TITLE)),
    })
}

fn handoff_artifact(
    state: &State,
    project: &ProjectSlug,
    from_thread: Option<&EventId>,
    spec: HandoffSpec,
) -> Result<MailArtifact> {
    let (chain_id, default_target) = match &spec.in_reply_to {
        Some(answered) => {
            if spec.max_hops.is_some() {
                return Err(AgendarError::validation_at(
                    "/max_hops",
                    "mail_handoff_max_hops",
                    "Only a chain's first handoff sets its hop budget; the human approves more.",
                ));
            }
            let incoming = from_thread
                .and_then(|thread| state.projects.get(project)?.mail.get(thread))
                .and_then(|thread| {
                    thread
                        .incoming_handoffs
                        .iter()
                        .find(|handoff| &handoff.id == answered)
                })
                .ok_or_else(|| {
                    AgendarError::new(
                        ErrorCode::NotFound,
                        format!("Handoff {answered} was not sent to this thread."),
                    )
                    .with_field("/in_reply_to")
                    .with_detail("mail_handoff_not_incoming")
                    .with_hint(format!(
                        "`{} mail handoff list --thread <THREAD>` lists the handoffs sent to it.",
                        cli_token()
                    ))
                })?;
            if matches!(
                incoming.status,
                HandoffStatus::PendingApproval | HandoffStatus::Stopped | HandoffStatus::Declined
            ) {
                return Err(not_actionable(incoming, HandoffAction::Ack)
                    .with_field("/in_reply_to")
                    .with_detail("mail_handoff_chain_closed"));
            }
            (
                Some(incoming.chain_id.clone()),
                Some((incoming.from_project.clone(), incoming.from_thread.clone())),
            )
        }
        None => (None, None),
    };
    let (to_project, to_thread) = match (spec.to_project, spec.to_thread, default_target) {
        (Some(project), Some(thread), _) => (project, thread),
        (None, None, Some(target)) => target,
        (Some(project), None, Some((default_project, thread))) if project == default_project => {
            (project, thread)
        }
        _ => {
            return Err(AgendarError::new(
                ErrorCode::Usage,
                "Name the target with both a project and a thread (an answer defaults to the handoff it answers).",
            )
            .with_field("/to_thread")
            .with_detail("mail_handoff_target"));
        }
    };
    if let Some(hops) = spec.max_hops
        && (hops == 0 || hops > MAX_HANDOFF_MAX_HOPS)
    {
        return Err(AgendarError::validation_at(
            "/max_hops",
            "mail_handoff_max_hops",
            format!("A handoff chain allows 1 to {MAX_HANDOFF_MAX_HOPS} hops."),
        ));
    }
    if &to_project == project && from_thread == Some(&to_thread) {
        return Err(AgendarError::validation_at(
            "/to_thread",
            "mail_handoff_self",
            "A handoff goes to another thread, never to its own.",
        ));
    }
    let target = state
        .projects
        .get(&to_project)
        .ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Project {to_project} was not found."),
            )
            .with_field("/to_project")
            .with_detail("project_not_found")
        })?
        .mail
        .get(&to_thread)
        .ok_or_else(|| thread_not_found(&to_project, &to_thread).with_field("/to_thread"))?;
    if target.status != MailThreadStatus::Open {
        return Err(AgendarError::new(
            ErrorCode::Conflict,
            format!("Thread {to_project}/{to_thread} is resolved; a handoff waits only on an open thread."),
        )
        .with_field("/to_thread")
        .with_detail("mail_handoff_target_resolved")
        .with_hint("Ask the human to reopen it, or hand off to an open thread."));
    }
    Ok(MailArtifact::Handoff {
        to_project,
        to_thread,
        chain_id,
        in_reply_to: spec.in_reply_to,
        max_hops: spec.max_hops,
        target_session: spec.target_session,
    })
}

fn handoff_draft(
    handoff: &MailHandoffState,
    actor: MailAuthor,
    action: HandoffAction,
    note: Option<String>,
    max_hops: Option<u8>,
) -> VaultDraft {
    VaultDraft {
        refs: Refs::default(),
        payload: EventPayload::MailHandoff(MailHandoffEvent {
            handoff_id: handoff.id.clone(),
            chain_id: handoff.chain_id.clone(),
            actor,
            action,
            note,
            max_hops,
        }),
    }
}

fn clean_note(note: Option<String>) -> Result<Option<String>> {
    let note = note
        .map(|note| note.trim().to_owned())
        .filter(|note| !note.is_empty());
    if let Some(note) = &note {
        crate::model::validate::strict_text("/note", note, MAX_HANDOFF_NOTE, true)?;
    }
    Ok(note)
}

fn not_actionable(handoff: &MailHandoffState, action: HandoffAction) -> AgendarError {
    AgendarError::new(
        ErrorCode::Conflict,
        format!(
            "Handoff {} is {}: `{}` does not apply to it now.",
            handoff.id,
            handoff.status.as_str().replace('_', " "),
            action.as_str()
        ),
    )
    .with_field("/handoff")
    .with_detail("mail_handoff_not_actionable")
}

fn handoff_not_found(id: &EventId) -> AgendarError {
    AgendarError::new(ErrorCode::NotFound, format!("Handoff {id} was not found."))
        .with_field("/handoff")
        .with_detail("mail_handoff_not_found")
        .with_hint(format!(
            "`{} mail handoff list` lists this project's handoffs.",
            cli_token()
        ))
}

fn thread_not_found(project: &ProjectSlug, id: &EventId) -> AgendarError {
    AgendarError::new(
        ErrorCode::NotFound,
        format!("Mail thread {project}/{id} was not found."),
    )
    .with_detail("mail_thread_not_found")
    .with_hint(format!(
        "`{} mail list --all-projects` lists the threads of every project.",
        cli_token()
    ))
}

pub fn project_handoffs(state: &crate::model::ProjectState) -> BTreeMap<EventId, MailHandoffState> {
    state
        .mail
        .values()
        .flat_map(|thread| {
            thread
                .incoming_handoffs
                .iter()
                .chain(&thread.outgoing_handoffs)
        })
        .map(|handoff| (handoff.id.clone(), handoff.clone()))
        .collect()
}
