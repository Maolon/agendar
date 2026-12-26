use std::collections::{BTreeMap, BTreeSet};

use crate::model::handoff::{
    DEFAULT_HANDOFF_MAX_HOPS, HANDOFF_APPROVAL_EXTENSION, HandoffAction, HandoffStatus,
    MAX_HANDOFF_MAX_HOPS, MAX_HANDOFF_SUMMARY, MailHandoffEvent, MailHandoffState,
    MailThreadBacklink,
};
use crate::model::ids::{EventId, ProjectSlug, SessionId, UtcTime};
use crate::model::mail::{
    MAIL_ACK_EMOJI, MAX_MAIL_SUBJECT, MailAckSummary, MailArtifact, MailAuthor, MailMessageState,
    MailThreadState, MailThreadStatus,
};
use crate::model::state::ProjectState;
use crate::reduce::activity::harness_label;

pub const THREAD_LINK_PREFIX: &str = "agendar://thread/";
pub const HANDOFF_COMPLETE_EMOJI: &str = "✅";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffRecord {
    pub ts: UtcTime,
    pub id: EventId,
    pub project: ProjectSlug,
    pub body: MailHandoffEvent,
}

pub type ThreadKey = (ProjectSlug, EventId);

pub fn thread_links(
    text: &str,
    source: &ProjectSlug,
    projects: &BTreeMap<ProjectSlug, ProjectState>,
) -> Vec<ThreadKey> {
    let mut links = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(THREAD_LINK_PREFIX) {
        let tail = &rest[at + THREAD_LINK_PREFIX.len()..];
        let end = tail
            .find(|character: char| {
                !(character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '/' | '.'))
            })
            .unwrap_or(tail.len());
        let path = tail[..end].trim_end_matches(['.', '/']);
        if let Some(link) = resolve_thread_link(path, source, projects) {
            links.push(link);
        }
        rest = &tail[end..];
    }
    links
}

pub fn resolve_thread_link(
    path: &str,
    source: &ProjectSlug,
    projects: &BTreeMap<ProjectSlug, ProjectState>,
) -> Option<ThreadKey> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    if parts.len() > 1
        && let Some(named) = projects.keys().find(|slug| slug.as_str() == parts[0])
    {
        let id = EventId::parse(&parts[1..].join("/")).ok()?;
        return Some((named.clone(), id));
    }
    let id = EventId::parse(&parts.join("/")).ok()?;
    let owner = if projects
        .get(source)
        .is_some_and(|state| state.mail.contains_key(&id))
    {
        source.clone()
    } else {
        projects
            .iter()
            .find(|(_, state)| state.mail.contains_key(&id))
            .map_or_else(|| source.clone(), |(slug, _)| slug.clone())
    };
    Some((owner, id))
}

pub fn message_targets(
    message: &MailMessageState,
    source: &ProjectSlug,
    projects: &BTreeMap<ProjectSlug, ProjectState>,
    handoffs: bool,
) -> Vec<ThreadKey> {
    let mut targets: Vec<ThreadKey> = Vec::new();
    for artifact in &message.artifacts {
        let target = match artifact {
            MailArtifact::ThreadRef {
                project, thread_id, ..
            } => (project.clone(), thread_id.clone()),
            MailArtifact::Handoff {
                to_project,
                to_thread,
                ..
            } if handoffs => (to_project.clone(), to_thread.clone()),
            _ => continue,
        };
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    for target in thread_links(&message.body, source, projects) {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

pub fn project_title(projects: &BTreeMap<ProjectSlug, ProjectState>, slug: &ProjectSlug) -> String {
    projects
        .get(slug)
        .map(|state| state.summary.title.trim())
        .filter(|title| !title.is_empty())
        .map_or_else(|| slug.as_str().to_owned(), str::to_owned)
}

pub fn thread_title(thread: &MailThreadState) -> String {
    if let Some(subject) = thread
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|subject| !subject.is_empty())
    {
        return subject.to_owned();
    }
    thread
        .messages
        .first()
        .map(|message| one_line(&message_text(message), MAX_MAIL_SUBJECT))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| thread.id.as_str().to_owned())
}

fn message_text(message: &MailMessageState) -> String {
    if !message.body.trim().is_empty() {
        return message.body.clone();
    }
    message
        .artifacts
        .iter()
        .find(|artifact| !matches!(artifact, MailArtifact::Handoff { .. }))
        .map(MailArtifact::preview_label)
        .unwrap_or_default()
}

pub fn one_line(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[derive(Debug, Clone)]
struct Sent<'a> {
    id: EventId,
    project: ProjectSlug,
    thread: &'a MailThreadState,
    message: &'a MailMessageState,
    to_project: ProjectSlug,
    to_thread: EventId,
    in_reply_to: Option<EventId>,
    max_hops: Option<u8>,
    target_session: Option<SessionId>,
}

#[derive(Debug, Default)]
struct Actions<'a> {
    declined: bool,
    acked: bool,
    completed: bool,
    agent: Option<&'a HandoffRecord>,
    note: Option<&'a HandoffRecord>,
    updated_at: Option<UtcTime>,
}

#[derive(Debug, Default)]
struct ChainActions<'a> {
    stop: Option<&'a HandoffRecord>,
    approvals: Vec<(&'a HandoffRecord, u8)>,
}

pub fn project_cross_thread(
    projects: &mut BTreeMap<ProjectSlug, ProjectState>,
    actions: &[HandoffRecord],
) {
    let backlinks = backlinks(projects);
    let (incoming, outgoing) = handoffs(projects, actions);
    for (slug, state) in projects.iter_mut() {
        for (id, thread) in state.mail.iter_mut() {
            let key = (slug.clone(), id.clone());
            thread.referenced_by = backlinks.get(&key).cloned().unwrap_or_default();
            thread.incoming_handoffs = incoming.get(&key).cloned().unwrap_or_default();
            thread.outgoing_handoffs = outgoing.get(&key).cloned().unwrap_or_default();
            let open = thread.status == MailThreadStatus::Open;
            thread.needs_peer_handoff = open
                && thread
                    .incoming_handoffs
                    .iter()
                    .any(|handoff| handoff.status == HandoffStatus::Waiting);
            thread.has_pending_handoff_approval = open
                && thread
                    .outgoing_handoffs
                    .iter()
                    .any(|handoff| handoff.status.needs_human());
        }
    }
}

fn backlinks(
    projects: &BTreeMap<ProjectSlug, ProjectState>,
) -> BTreeMap<ThreadKey, Vec<MailThreadBacklink>> {
    let mut found: BTreeMap<ThreadKey, BTreeMap<ThreadKey, &MailMessageState>> = BTreeMap::new();
    for (slug, state) in projects {
        for (id, thread) in &state.mail {
            let source = (slug.clone(), id.clone());
            for message in &thread.messages {
                for target in message_targets(message, slug, projects, false) {
                    if target == source
                        || !projects
                            .get(&target.0)
                            .is_some_and(|state| state.mail.contains_key(&target.1))
                    {
                        continue;
                    }
                    let slot = found.entry(target).or_default();
                    let keep = slot.get(&source).is_none_or(|kept| {
                        (message.created_at, &message.id) > (kept.created_at, &kept.id)
                    });
                    if keep {
                        slot.insert(source.clone(), message);
                    }
                }
            }
        }
    }
    found
        .into_iter()
        .map(|(target, sources)| {
            let mut links: Vec<MailThreadBacklink> = sources
                .into_iter()
                .filter_map(|((project, thread_id), message)| {
                    let thread = projects.get(&project)?.mail.get(&thread_id)?;
                    Some(MailThreadBacklink {
                        project_title: project_title(projects, &project),
                        project,
                        thread_id,
                        message_id: message.id.clone(),
                        title: thread_title(thread),
                        status: thread.status,
                        created_at: message.created_at,
                        by_human: message.author.is_human(),
                    })
                })
                .collect();
            links.sort_by(|left, right| {
                (left.created_at, &left.project, &left.thread_id).cmp(&(
                    right.created_at,
                    &right.project,
                    &right.thread_id,
                ))
            });
            (target, links)
        })
        .collect()
}

type HandoffLists = BTreeMap<ThreadKey, Vec<MailHandoffState>>;

fn handoffs(
    projects: &BTreeMap<ProjectSlug, ProjectState>,
    actions: &[HandoffRecord],
) -> (HandoffLists, HandoffLists) {
    let sent = sent_handoffs(projects);
    if sent.is_empty() {
        return (BTreeMap::new(), BTreeMap::new());
    }
    let chains = chains(&sent);

    let mut ordered: Vec<&HandoffRecord> = actions.iter().collect();
    ordered.sort_by(|left, right| (left.ts, &left.id).cmp(&(right.ts, &right.id)));
    let mut direct: BTreeMap<&EventId, Actions> = BTreeMap::new();
    let mut by_chain: BTreeMap<&EventId, ChainActions> = BTreeMap::new();
    for record in ordered {
        let Some(handoff) = sent.get(&record.body.handoff_id) else {
            continue;
        };
        let from_its_projects = if record.body.action.human_only() {
            record.project == handoff.project || record.project == handoff.to_project
        } else {
            record.project == handoff.to_project
        };
        if !from_its_projects || record.body.action.human_only() != record.body.actor.is_human() {
            continue;
        }
        let (chain, hop) = &chains[&handoff.id];
        let entry = direct.entry(&handoff.id).or_default();
        entry.updated_at = Some(entry.updated_at.map_or(record.ts, |at| at.max(record.ts)));
        if record.body.note.is_some() {
            entry.note = Some(record);
        }
        match record.body.action {
            HandoffAction::Decline => entry.declined = true,
            HandoffAction::Ack => {
                entry.acked = true;
                entry.agent = Some(record);
            }
            HandoffAction::Complete => {
                entry.completed = true;
                entry.agent = Some(record);
            }
            HandoffAction::Stop => {
                let chain = by_chain.entry(chain).or_default();
                if chain.stop.is_none() {
                    chain.stop = Some(record);
                }
            }
            HandoffAction::Approve => {
                by_chain
                    .entry(chain)
                    .or_default()
                    .approvals
                    .push((record, *hop));
            }
        }
    }

    let mut answered: BTreeMap<&EventId, UtcTime> = BTreeMap::new();
    for handoff in sent.values() {
        if let Some(previous) = answers(handoff, &sent) {
            let at = answered
                .entry(&previous.id)
                .or_insert(handoff.message.created_at);
            *at = (*at).min(handoff.message.created_at);
        }
    }

    let mut incoming: HandoffLists = BTreeMap::new();
    let mut outgoing: HandoffLists = BTreeMap::new();
    for handoff in sent.values() {
        let (chain_id, hop) = &chains[&handoff.id];
        let root = &sent[chain_id];
        let chain = by_chain.get(chain_id);
        let budget = chain_budget(root, chain);
        let authorized = root.message.author.is_human()
            || chain.is_some_and(|chain| !chain.approvals.is_empty());
        let own = direct.get(&handoff.id);
        let stop = chain.and_then(|chain| chain.stop);
        let answered_at = answered.get(&handoff.id).copied();
        let status = if stop.is_some() {
            HandoffStatus::Stopped
        } else if own.is_some_and(|own| own.declined) {
            HandoffStatus::Declined
        } else if !authorized {
            HandoffStatus::PendingApproval
        } else if answered_at.is_some() || own.is_some_and(|own| own.completed) {
            HandoffStatus::Completed
        } else if *hop > budget {
            HandoffStatus::BudgetExhausted
        } else if own.is_some_and(|own| own.acked) {
            HandoffStatus::Accepted
        } else {
            HandoffStatus::Waiting
        };
        let mut updated_at = handoff.message.created_at;
        for at in [
            own.and_then(|own| own.updated_at),
            stop.map(|stop| stop.ts),
            answered_at,
        ]
        .into_iter()
        .flatten()
        {
            updated_at = updated_at.max(at);
        }
        let note = [own.and_then(|own| own.note), stop]
            .into_iter()
            .flatten()
            .max_by(|left, right| (left.ts, &left.id).cmp(&(right.ts, &right.id)))
            .and_then(|record| record.body.note.clone());
        let acked_by = own
            .and_then(|own| own.agent)
            .and_then(|record| match &record.body.actor {
                MailAuthor::Agent { agent } => Some(MailAckSummary {
                    emoji: if record.body.action == HandoffAction::Complete {
                        HANDOFF_COMPLETE_EMOJI.to_owned()
                    } else {
                        MAIL_ACK_EMOJI.to_owned()
                    },
                    agent_label: harness_label(agent.harness).to_owned(),
                    session: agent.session.clone(),
                    at: record.ts,
                }),
                MailAuthor::Human => None,
            });
        let target = projects
            .get(&handoff.to_project)
            .and_then(|state| state.mail.get(&handoff.to_thread));
        let (author_label, from_session) = match &handoff.message.author {
            MailAuthor::Human => ("You".to_owned(), None),
            MailAuthor::Agent { agent } => (
                harness_label(agent.harness).to_owned(),
                Some(agent.session.clone()),
            ),
        };
        let state = MailHandoffState {
            id: handoff.id.clone(),
            chain_id: chain_id.clone(),
            hop: *hop,
            max_hops: budget,
            from_project: handoff.project.clone(),
            from_project_title: project_title(projects, &handoff.project),
            from_thread: handoff.thread.id.clone(),
            from_thread_title: thread_title(handoff.thread),
            to_project: handoff.to_project.clone(),
            to_project_title: project_title(projects, &handoff.to_project),
            to_thread: handoff.to_thread.clone(),
            to_thread_title: target
                .map_or_else(|| handoff.to_thread.as_str().to_owned(), thread_title),
            in_reply_to: handoff.in_reply_to.clone(),
            from_human: handoff.message.author.is_human(),
            author_label,
            from_session,
            target_session: handoff.target_session.clone(),
            summary: one_line(&message_text(handoff.message), MAX_HANDOFF_SUMMARY),
            created_at: handoff.message.created_at,
            status,
            acked_by,
            updated_at,
            note,
        };
        if target.is_some() {
            incoming
                .entry((handoff.to_project.clone(), handoff.to_thread.clone()))
                .or_default()
                .push(state.clone());
        }
        outgoing
            .entry((handoff.project.clone(), handoff.thread.id.clone()))
            .or_default()
            .push(state);
    }
    for list in incoming.values_mut().chain(outgoing.values_mut()) {
        list.sort_by(|left, right| (left.created_at, &left.id).cmp(&(right.created_at, &right.id)));
    }
    (incoming, outgoing)
}

fn sent_handoffs(projects: &BTreeMap<ProjectSlug, ProjectState>) -> BTreeMap<EventId, Sent<'_>> {
    let mut sent = BTreeMap::new();
    for (slug, state) in projects {
        for thread in state.mail.values() {
            for message in &thread.messages {
                let Some(MailArtifact::Handoff {
                    to_project,
                    to_thread,
                    in_reply_to,
                    max_hops,
                    target_session,
                    ..
                }) = message
                    .artifacts
                    .iter()
                    .find(|artifact| matches!(artifact, MailArtifact::Handoff { .. }))
                else {
                    continue;
                };
                if to_project == slug && to_thread == &thread.id {
                    continue;
                }
                sent.insert(
                    message.id.clone(),
                    Sent {
                        id: message.id.clone(),
                        project: slug.clone(),
                        thread,
                        message,
                        to_project: to_project.clone(),
                        to_thread: to_thread.clone(),
                        in_reply_to: in_reply_to.clone(),
                        max_hops: *max_hops,
                        target_session: target_session.clone(),
                    },
                );
            }
        }
    }
    sent
}

fn answers<'s, 'a>(
    handoff: &Sent<'a>,
    sent: &'s BTreeMap<EventId, Sent<'a>>,
) -> Option<&'s Sent<'a>> {
    let previous = sent.get(handoff.in_reply_to.as_ref()?)?;
    (previous.id != handoff.id
        && previous.to_project == handoff.project
        && previous.to_thread == handoff.thread.id)
        .then_some(previous)
}

fn chains(sent: &BTreeMap<EventId, Sent<'_>>) -> BTreeMap<EventId, (EventId, u8)> {
    let mut done: BTreeMap<EventId, (EventId, u8)> = BTreeMap::new();
    for id in sent.keys() {
        let mut walk: Vec<&EventId> = Vec::new();
        let mut seen: BTreeSet<&EventId> = BTreeSet::new();
        let mut current = id;
        let base = loop {
            if let Some(placed) = done.get(current) {
                break Some(placed.clone());
            }
            if !seen.insert(current) {
                break None;
            }
            walk.push(current);
            match answers(&sent[current], sent) {
                Some(previous) => current = &previous.id,
                None => break None,
            }
        };
        let mut place = base;
        for id in walk.into_iter().rev() {
            let next = match &place {
                Some((chain, hop)) => (chain.clone(), hop.saturating_add(1)),
                None => (id.clone(), 1),
            };
            done.insert(id.clone(), next.clone());
            place = Some(next);
        }
    }
    done
}

fn chain_budget(root: &Sent<'_>, chain: Option<&ChainActions<'_>>) -> u8 {
    let mut budget = root
        .max_hops
        .unwrap_or(DEFAULT_HANDOFF_MAX_HOPS)
        .clamp(1, MAX_HANDOFF_MAX_HOPS);
    for (record, hop) in chain.map(|chain| chain.approvals.as_slice()).unwrap_or(&[]) {
        budget = match record.body.max_hops {
            Some(hops) => budget.max(hops.clamp(1, MAX_HANDOFF_MAX_HOPS)),
            None if *hop > budget => budget
                .saturating_add(HANDOFF_APPROVAL_EXTENSION)
                .min(MAX_HANDOFF_MAX_HOPS),
            None => budget,
        };
    }
    budget
}
