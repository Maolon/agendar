use std::collections::{BTreeMap, BTreeSet};

use crate::model::event::{Event, EventPayload};
use crate::model::ids::{EventId, UtcTime};
use crate::model::mail::{
    MAX_MAIL_TAG_MERGE_FROM, MAX_MAIL_TAGS, MailAckSummary, MailArtifact, MailAuthor,
    MailMessageState, MailReactionState, MailTagSource, MailThreadState, MailThreadStatus,
    ProjectMailTag,
};
use crate::reduce::FoldNote;
use crate::reduce::activity::harness_label;
use crate::reduce::order::CausalIndex;

pub const MAIL_CAUSAL_EPOCH_MS: i64 = 1_795_564_800_000;

type ResolvedBy = (EventId, bool);

type ReactionKey = (EventId, String, String);

#[derive(Debug, Default)]
pub struct MailFold {
    threads: BTreeMap<EventId, MailThreadState>,
    raw_tags: BTreeMap<EventId, Vec<String>>,
    aliases: BTreeMap<String, String>,
    resolved_by: BTreeMap<EventId, ResolvedBy>,
    deleted: BTreeSet<EventId>,
    agent_acks: BTreeMap<EventId, BTreeMap<ReactionKey, EventId>>,
}

const MAX_ALIAS_DEPTH: usize = MAX_MAIL_TAG_MERGE_FROM;

impl MailFold {
    pub fn apply(&mut self, event: &Event) -> Option<FoldNote> {
        match &event.payload {
            EventPayload::MailPosted(body) => {
                let message = MailMessageState {
                    id: event.id.clone(),
                    author: body.author.clone(),
                    body: body.body.clone(),
                    attachments: body.attachments.clone(),
                    artifacts: body.artifacts.clone(),
                    created_at: event.ts,
                    edited_at: None,
                    edit_id: None,
                    reactions: Vec::new(),
                };
                let Some(thread_id) = &body.thread_id else {
                    self.threads.insert(
                        event.id.clone(),
                        MailThreadState {
                            id: event.id.clone(),
                            subject: body.subject.clone(),
                            node: body.node.clone(),
                            target_session: body.target_session.clone(),
                            status: MailThreadStatus::Open,
                            archived: false,
                            created_at: event.ts,
                            updated_at: event.ts,
                            messages: vec![message],
                            needs_agent_ack: false,
                            needs_human_read: false,
                            acked_by: Vec::new(),
                            human_read_up_to: None,
                            human_read_at: None,
                            first_unread_message_id: None,
                            tags: Vec::new(),
                            tags_by: None,
                            tagged_at: None,
                            referenced_by: Vec::new(),
                            incoming_handoffs: Vec::new(),
                            outgoing_handoffs: Vec::new(),
                            needs_peer_handoff: false,
                            has_pending_handoff_approval: false,
                        },
                    );
                    return None;
                };
                let thread = match self.thread(thread_id, event) {
                    Ok(thread) => thread,
                    Err(note) => return Some(note),
                };
                let human = body.author.is_human();
                if human {
                    thread.status = MailThreadStatus::Open;
                    thread.archived = false;
                }
                thread.messages.push(message);
                if human {
                    self.resolved_by.remove(thread_id);
                }
                None
            }
            EventPayload::MailEdited(body) => {
                let thread = match self.thread(&body.thread_id, event) {
                    Ok(thread) => thread,
                    Err(note) => return Some(note),
                };
                let Some(message) = thread
                    .messages
                    .iter_mut()
                    .find(|message| message.id == body.message_id)
                else {
                    return Some(FoldNote::history("the edited message is not in its thread"));
                };
                if !message.author.same_writer(&body.author) {
                    return Some(FoldNote::history("only a message's own writer edits it"));
                }
                let attachments = body
                    .attachments
                    .clone()
                    .unwrap_or_else(|| message.attachments.clone());
                let mut artifacts = body
                    .artifacts
                    .clone()
                    .unwrap_or_else(|| message.artifacts.clone());
                if let Some(handoff) = message
                    .artifacts
                    .iter()
                    .find(|artifact| matches!(artifact, MailArtifact::Handoff { .. }))
                {
                    artifacts.retain(|artifact| !matches!(artifact, MailArtifact::Handoff { .. }));
                    artifacts.push(handoff.clone());
                }
                if body.body.is_empty() && attachments.is_empty() && artifacts.is_empty() {
                    return Some(FoldNote::history("an edit may not leave a message empty"));
                }
                message.body = body.body.clone();
                message.attachments = attachments;
                message.artifacts = artifacts;
                message.edited_at = Some(event.ts);
                message.edit_id = Some(event.id.clone());
                None
            }
            EventPayload::MailReacted(body) => {
                let thread = match self.thread(&body.thread_id, event) {
                    Ok(thread) => thread,
                    Err(note) => return Some(note),
                };
                let Some(message) = thread
                    .messages
                    .iter_mut()
                    .find(|message| message.id == body.message_id)
                else {
                    return Some(FoldNote::history("the message is not in its thread"));
                };
                let key = body.actor.key();
                let existing = message.reactions.iter().position(|reaction| {
                    reaction.emoji == body.emoji && reaction.actor.key() == key
                });
                let ack_key = (body.message_id.clone(), body.emoji.clone(), key);
                let agent = !body.actor.is_human();
                match (existing, body.remove) {
                    (Some(index), true) => {
                        message.reactions.remove(index);
                        if agent && let Some(acks) = self.agent_acks.get_mut(&body.thread_id) {
                            acks.remove(&ack_key);
                        }
                    }
                    (None, false) => {
                        message.reactions.push(MailReactionState {
                            emoji: body.emoji.clone(),
                            actor: body.actor.clone(),
                            at: event.ts,
                        });
                        message.reactions.sort_by(|left, right| {
                            (left.at, &left.emoji, left.actor.key()).cmp(&(
                                right.at,
                                &right.emoji,
                                right.actor.key(),
                            ))
                        });
                        if agent {
                            self.agent_acks
                                .entry(body.thread_id.clone())
                                .or_default()
                                .insert(ack_key, event.id.clone());
                        }
                    }
                    (Some(_), false) if agent => {
                        if let Some(acks) = self.agent_acks.get_mut(&body.thread_id)
                            && let Some(slot) = acks.get_mut(&ack_key)
                        {
                            *slot = event.id.clone();
                        }
                    }
                    _ => {}
                }
                None
            }
            EventPayload::MailStatusChanged(body) => {
                let thread = match self.thread(&body.thread_id, event) {
                    Ok(thread) => thread,
                    Err(note) => return Some(note),
                };
                thread.status = body.status;
                match body.status {
                    MailThreadStatus::Resolved => {
                        self.resolved_by.insert(
                            body.thread_id.clone(),
                            (event.id.clone(), body.actor.is_human() || legacy(event.ts)),
                        );
                    }
                    MailThreadStatus::Open => {
                        self.resolved_by.remove(&body.thread_id);
                    }
                }
                None
            }
            EventPayload::MailArchived(body) => {
                let Some(thread) = self.threads.get_mut(&body.thread_id) else {
                    return Some(FoldNote::history("the mail thread is not in this project"));
                };
                thread.archived = body.archived;
                None
            }
            EventPayload::MailDeleted(body) => {
                if self.threads.remove(&body.thread_id).is_none() {
                    return Some(FoldNote::history("the mail thread is not in this project"));
                }
                self.raw_tags.remove(&body.thread_id);
                self.resolved_by.remove(&body.thread_id);
                self.agent_acks.remove(&body.thread_id);
                self.deleted.insert(body.thread_id.clone());
                None
            }
            EventPayload::MailRead(body) => {
                let Some(thread) = self.threads.get_mut(&body.thread_id) else {
                    return Some(FoldNote::history("the mail thread is not in this project"));
                };
                let Some(index) = thread.position(&body.read_up_to) else {
                    return Some(FoldNote::history("the read message is not in its thread"));
                };
                let current = thread
                    .human_read_up_to
                    .as_ref()
                    .and_then(|id| thread.position(id));
                let advances = match (current, thread.human_read_at) {
                    (Some(current), Some(at)) => {
                        index > current || (index == current && event.ts > at)
                    }
                    _ => true,
                };
                if advances {
                    thread.human_read_up_to = Some(body.read_up_to.clone());
                    thread.human_read_at = Some(event.ts);
                }
                None
            }
            EventPayload::MailTagged(body) => {
                let source = if body.actor.is_human() {
                    MailTagSource::Human
                } else {
                    MailTagSource::Agent
                };
                let mut skipped: Vec<String> = Vec::new();
                for assignment in &body.assignments {
                    let Some(thread) = self.threads.get_mut(&assignment.thread_id) else {
                        skipped.push(format!(
                            "{}: the mail thread is not in this project",
                            assignment.thread_id
                        ));
                        continue;
                    };
                    if source == MailTagSource::Agent
                        && thread.tags_by == Some(MailTagSource::Human)
                    {
                        skipped.push(format!("{}: the human's tags stand", assignment.thread_id));
                        continue;
                    }
                    thread.tags_by = Some(source);
                    thread.tagged_at = Some(event.ts);
                    self.raw_tags
                        .insert(assignment.thread_id.clone(), assignment.tags.clone());
                }
                if skipped.is_empty() {
                    None
                } else {
                    Some(FoldNote::history(format!(
                        "{} of {} tag assignments had no effect ({})",
                        skipped.len(),
                        body.assignments.len(),
                        skipped.join("; ")
                    )))
                }
            }
            EventPayload::MailTagMerged(body) => {
                if body.from.len() == 1 && body.from[0] == body.to {
                    self.aliases.remove(&body.to);
                    return None;
                }
                let mut aliases = self.aliases.clone();
                for from in &body.from {
                    aliases.insert(from.clone(), body.to.clone());
                }
                if body
                    .from
                    .iter()
                    .any(|from| !alias_chain_ends(&aliases, from))
                {
                    return Some(FoldNote::history(
                        "the tag merge would close an alias cycle or chain more than 8 aliases",
                    ));
                }
                self.aliases = aliases;
                None
            }
            _ => None,
        }
    }

    fn thread(
        &mut self,
        id: &EventId,
        event: &Event,
    ) -> std::result::Result<&mut MailThreadState, FoldNote> {
        let thread = self
            .threads
            .get_mut(id)
            .ok_or_else(|| FoldNote::history("the mail thread is not in this project"))?;
        thread.updated_at = thread.updated_at.max(event.ts);
        Ok(thread)
    }

    pub fn deleted(&self) -> BTreeSet<EventId> {
        self.deleted.clone()
    }

    pub fn finish(&self, causal: &CausalIndex) -> BTreeMap<EventId, MailThreadState> {
        let no_acks = BTreeMap::new();
        self.threads
            .iter()
            .map(|(id, thread)| {
                let mut thread = thread.clone();
                let acks = self.agent_acks.get(id).unwrap_or(&no_acks);
                let ack_events: Vec<&EventId> = acks.values().collect();
                if thread.status == MailThreadStatus::Resolved
                    && let Some((resolve, false)) = self.resolved_by.get(id)
                    && !agent_resolve_stands(&thread, resolve, causal)
                {
                    thread.status = MailThreadStatus::Open;
                }
                derive(&mut thread, &ack_events, causal);
                thread.tags = self
                    .raw_tags
                    .get(id)
                    .map(|raw| self.effective_tags(raw))
                    .unwrap_or_default();
                (id.clone(), thread)
            })
            .collect()
    }

    pub fn resolve_tag<'a>(&'a self, tag: &'a str) -> &'a str {
        resolve_alias(&self.aliases, tag)
    }

    fn effective_tags(&self, raw: &[String]) -> Vec<String> {
        let mut tags: Vec<String> = Vec::new();
        for tag in raw {
            let tag = self.resolve_tag(tag);
            if !tags.iter().any(|seen| seen == tag) {
                tags.push(tag.to_owned());
            }
        }
        tags.truncate(MAX_MAIL_TAGS);
        tags
    }

    pub fn aliases(&self) -> BTreeMap<String, String> {
        self.aliases
            .keys()
            .filter_map(|from| {
                let to = resolve_alias(&self.aliases, from);
                (to != from).then(|| (from.clone(), to.to_owned()))
            })
            .collect()
    }
}

fn resolve_alias<'a>(aliases: &'a BTreeMap<String, String>, tag: &'a str) -> &'a str {
    let mut current = tag;
    for _ in 0..MAX_ALIAS_DEPTH {
        match aliases.get(current) {
            Some(next) if next != current => current = next,
            _ => break,
        }
    }
    current
}

fn alias_chain_ends(aliases: &BTreeMap<String, String>, tag: &str) -> bool {
    let mut current = tag;
    for _ in 0..=MAX_ALIAS_DEPTH {
        match aliases.get(current) {
            Some(next) if next == tag => return false,
            Some(next) => current = next,
            None => return true,
        }
    }
    false
}

pub fn tag_counts(threads: &BTreeMap<EventId, MailThreadState>) -> Vec<ProjectMailTag> {
    let mut counts: BTreeMap<&str, ProjectMailTag> = BTreeMap::new();
    for thread in threads.values() {
        let Some(at) = thread.tagged_at else {
            continue;
        };
        let open = u32::from(thread.status == MailThreadStatus::Open);
        for tag in &thread.tags {
            let entry = counts.entry(tag).or_insert_with(|| ProjectMailTag {
                tag: tag.clone(),
                threads: 0,
                open_threads: 0,
                last_used_at: at,
            });
            entry.threads += 1;
            entry.open_threads += open;
            entry.last_used_at = entry.last_used_at.max(at);
        }
    }
    let mut tags: Vec<ProjectMailTag> = counts.into_values().collect();
    tags.sort_by(|left, right| {
        right
            .threads
            .cmp(&left.threads)
            .then_with(|| left.tag.cmp(&right.tag))
    });
    tags
}

pub fn read_watermark(thread: &MailThreadState) -> Option<(usize, UtcTime)> {
    let explicit = thread
        .human_read_up_to
        .as_ref()
        .and_then(|id| thread.position(id))
        .zip(thread.human_read_at);
    let written = thread.latest_human().map(|index| {
        let message = &thread.messages[index];
        (index, message.edited_at.unwrap_or(message.created_at))
    });
    let reacted = thread
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            message
                .reactions
                .iter()
                .filter(|reaction| reaction.actor.is_human())
                .map(|reaction| reaction.at)
                .max()
                .map(|at| (index, at))
        })
        .reduce(|left, right| (left.0.max(right.0), left.1.max(right.1)));
    [explicit, written, reacted]
        .into_iter()
        .flatten()
        .reduce(|left, right| (left.0.max(right.0), left.1.max(right.1)))
}

pub fn first_unread(thread: &MailThreadState) -> Option<usize> {
    let watermark = read_watermark(thread);
    thread
        .messages
        .iter()
        .enumerate()
        .position(|(index, message)| {
            if message.author.is_human() {
                return false;
            }
            match watermark {
                None => true,
                Some((read, at)) => index > read || message.edited_at.is_some_and(|edit| edit > at),
            }
        })
}

fn legacy(at: UtcTime) -> bool {
    at.millis() < MAIL_CAUSAL_EPOCH_MS
}

fn agent_resolve_stands(thread: &MailThreadState, resolve: &EventId, causal: &CausalIndex) -> bool {
    let legacy_cover = legacy_cover(thread);
    thread.messages.iter().enumerate().all(|(index, message)| {
        !message.author.is_human()
            || message.id == *resolve
            || causal.before(&message.id, resolve)
            || legacy_cover.is_some_and(|cover| index < cover)
    })
}

fn legacy_cover(thread: &MailThreadState) -> Option<usize> {
    thread
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            let replied = !message.author.is_human() && legacy(message.created_at);
            let acked = message
                .reactions
                .iter()
                .any(|reaction| !reaction.actor.is_human() && legacy(reaction.at));
            if acked {
                Some(index + 1)
            } else if replied {
                Some(index)
            } else {
                None
            }
        })
        .max()
}

pub fn unhandled_humans(
    thread: &MailThreadState,
    agent_acks: &[&EventId],
    causal: &CausalIndex,
) -> Vec<usize> {
    let legacy_cover = legacy_cover(thread);
    let agent_messages: Vec<&EventId> = thread
        .messages
        .iter()
        .filter(|message| !message.author.is_human())
        .map(|message| &message.id)
        .collect();
    thread
        .messages
        .iter()
        .enumerate()
        .filter(|(index, message)| {
            message.author.is_human()
                && legacy_cover.is_none_or(|cover| *index >= cover)
                && (message.edit_id.is_some()
                    || !message
                        .reactions
                        .iter()
                        .any(|reaction| !reaction.actor.is_human()))
                && !agent_acks
                    .iter()
                    .chain(agent_messages.iter())
                    .any(|later| causal.before(message.version_id(), later))
        })
        .map(|(index, _)| index)
        .collect()
}

fn derive(thread: &mut MailThreadState, agent_acks: &[&EventId], causal: &CausalIndex) {
    let open = thread.status == MailThreadStatus::Open && !thread.archived;
    let latest_human = thread.latest_human();
    thread.acked_by = latest_human
        .map(|index| {
            let mut acks: Vec<MailAckSummary> = Vec::new();
            for reaction in &thread.messages[index].reactions {
                let MailAuthor::Agent { agent } = &reaction.actor else {
                    continue;
                };
                if acks
                    .iter()
                    .any(|ack| ack.session == agent.session && ack.emoji == reaction.emoji)
                {
                    continue;
                }
                acks.push(MailAckSummary {
                    emoji: reaction.emoji.clone(),
                    agent_label: harness_label(agent.harness).to_owned(),
                    session: agent.session.clone(),
                    at: reaction.at,
                });
            }
            acks
        })
        .unwrap_or_default();
    thread.needs_agent_ack = open && !unhandled_humans(thread, agent_acks, causal).is_empty();
    thread.first_unread_message_id = if open {
        first_unread(thread).map(|index| thread.messages[index].id.clone())
    } else {
        None
    };
    thread.needs_human_read = thread.first_unread_message_id.is_some();
}

pub fn counts(threads: &BTreeMap<EventId, MailThreadState>) -> (usize, usize, usize) {
    let open = threads
        .values()
        .filter(|thread| thread.status == MailThreadStatus::Open && !thread.archived)
        .count();
    let unacked = threads
        .values()
        .filter(|thread| thread.needs_agent_ack)
        .count();
    let unread = threads
        .values()
        .filter(|thread| thread.needs_human_read)
        .count();
    (open, unacked, unread)
}

pub fn seen_humans(
    thread: &MailThreadState,
    frontier: &[EventId],
    causal: &CausalIndex,
) -> BTreeSet<usize> {
    thread
        .messages
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            message.author.is_human()
                && frontier.iter().any(|seen| {
                    seen == message.version_id() || causal.before(message.version_id(), seen)
                })
        })
        .map(|(index, _)| index)
        .collect()
}

pub fn human_causal_tips(
    thread: &MailThreadState,
    humans: &BTreeSet<usize>,
    causal: &CausalIndex,
) -> Vec<EventId> {
    let mut causes = vec![thread.id.clone()];
    for &index in humans {
        let Some(message) = thread.messages.get(index) else {
            continue;
        };
        let version = message.version_id();
        let covered = humans.iter().any(|&other| {
            other != index
                && thread
                    .messages
                    .get(other)
                    .is_some_and(|later| causal.before(version, later.version_id()))
        });
        if !covered && !causes.contains(version) {
            causes.push(version.clone());
        }
    }
    causes
}
