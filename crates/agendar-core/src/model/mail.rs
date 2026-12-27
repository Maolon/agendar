use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{AgendarError, Result};
use crate::model::event::{Agent, PulseEvidence, ReportAsset};
use crate::model::handoff::{MailHandoffState, MailThreadBacklink};
use crate::model::ids::{
    BlobRef, Domain, EventId, NodePath, ProjectSlug, ReportKind, SessionId, UtcTime,
};

pub const MAX_MAIL_BODY: usize = 4000;
pub const MAX_MAIL_SUBJECT: usize = 120;
pub const MAX_MAIL_ATTACHMENTS: usize = 6;
pub const MAX_MAIL_VIDEOS: usize = 2;
pub const MAX_MAIL_ARTIFACTS: usize = 6;
pub const MAX_MAIL_ARTIFACT_TITLE: usize = 120;
pub const MAX_MAIL_ARTIFACT_SUMMARY: usize = 600;
pub const MAX_MAIL_ARTIFACT_QUESTION: usize = 240;
pub const MAX_MAIL_CAPTION: usize = 200;
pub const MAX_MAIL_EMOJI_BYTES: usize = 16;
pub const MAIL_ACK_EMOJI: &str = "👍";
pub const MAX_MAIL_TAGS: usize = 4;
pub const MAX_MAIL_TAG_CHARS: usize = 24;
pub const MAX_MAIL_TAG_BATCH: usize = 50;
pub const MAX_MAIL_TAG_MERGE_FROM: usize = 8;
pub const MAIL_TAG_VOCAB_SOFT_CAP: usize = 24;
pub const RESERVED_MAIL_TAGS: [&str; 6] = ["open", "waiting", "resolved", "all", "untagged", "tag"];
pub const STANDARD_TRIAGE_TAGS: [&str; 5] = ["feature", "bug", "question", "polish", "plan"];
pub const MAX_UNREAD_AGENT_THREADS: usize = 3;
pub const MAX_UNREAD_AGENT_THREADS_FORCE: usize = 6;
pub const MAX_ANNOTATIONS: usize = 20;
pub const MAX_ANNOTATION_BLOCK: usize = 64;
pub const MAX_ANNOTATION_QUOTE: usize = 200;
pub const MAX_ANNOTATION_CONTEXT: usize = 32;
pub const MAX_ANNOTATION_SECTIONS: usize = 6;
pub const MAX_ANNOTATION_SECTION: usize = 80;
pub const MAX_ANNOTATION_TEXT: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case", deny_unknown_fields)]
pub enum MailAuthor {
    Human,
    Agent { agent: Agent },
}

impl MailAuthor {
    pub const fn agent(&self) -> Option<&Agent> {
        match self {
            Self::Human => None,
            Self::Agent { agent } => Some(agent),
        }
    }

    pub const fn is_human(&self) -> bool {
        matches!(self, Self::Human)
    }

    pub fn key(&self) -> String {
        match self {
            Self::Human => "human".to_owned(),
            Self::Agent { agent } => agent.session.as_str().to_owned(),
        }
    }

    pub fn same_writer(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailAttachment {
    pub blob: BlobRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MailArtifact {
    File {
        name: String,
        blob: BlobRef,
    },
    Report {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_id: Option<EventId>,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_kind: Option<ReportKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        domain: Option<Domain>,
        blob: BlobRef,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        assets: Vec<ReportAsset>,
    },
    Video {
        blob: BlobRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        poster: Option<BlobRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
    },
    Diff {
        title: String,
        blob: BlobRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        added: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        removed: Option<u32>,
    },
    Evidence {
        item: PulseEvidence,
    },
    Decision {
        ask_id: EventId,
        question: String,
    },
    Annotations {
        doc: BlobRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_id: Option<EventId>,
        items: Vec<ReportAnnotation>,
    },
    AnnotationReplies {
        to: EventId,
        items: Vec<AnnotationReplyItem>,
    },
    ThreadRef {
        project: ProjectSlug,
        thread_id: EventId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Handoff {
        to_project: ProjectSlug,
        to_thread: EventId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chain_id: Option<EventId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<EventId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_hops: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_session: Option<SessionId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextQuoteAnchor {
    pub block: String,
    pub line: u32,
    pub quote: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub suffix: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub section: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportAnnotation {
    pub anchor: TextQuoteAnchor,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationState {
    Addressed,
    Declined,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationReplyItem {
    pub n: u8,
    pub state: AnnotationState,
    pub text: String,
}

impl MailArtifact {
    pub fn blob(&self) -> Option<&BlobRef> {
        match self {
            Self::File { blob, .. }
            | Self::Report { blob, .. }
            | Self::Diff { blob, .. }
            | Self::Video { blob, .. } => Some(blob),
            Self::Evidence {
                item: PulseEvidence::Image { blob, .. },
            } => Some(blob),
            Self::Annotations { doc, .. } => Some(doc),
            Self::Evidence { .. }
            | Self::Decision { .. }
            | Self::AnnotationReplies { .. }
            | Self::ThreadRef { .. }
            | Self::Handoff { .. } => None,
        }
    }

    pub fn preview_label(&self) -> String {
        match self {
            Self::Report { title, .. } => format!("Report: {title}"),
            Self::Video { caption, .. } => match caption {
                Some(caption) => format!("Video: {caption}"),
                None => "Video".to_owned(),
            },
            Self::File { name, .. } => format!("File: {name}"),
            Self::Diff { title, .. } => format!("Diff: {title}"),
            Self::Decision { question, .. } => format!("Decision: {question}"),
            Self::Annotations { items, .. } => format!("Annotations: {}", items.len()),
            Self::AnnotationReplies { items, .. } => {
                format!("Annotation replies: {}", items.len())
            }
            Self::ThreadRef {
                project,
                thread_id,
                title,
            } => match title {
                Some(title) => format!("Thread: {title}"),
                None => format!("Thread: {project}/{thread_id}"),
            },
            Self::Handoff {
                to_project,
                to_thread,
                ..
            } => format!("Handoff: {to_project}/{to_thread}"),
            Self::Evidence { item } => match item {
                PulseEvidence::Check { label, passed, .. } => {
                    format!("{} {label}", if *passed { "✓" } else { "✗" })
                }
                PulseEvidence::Ref {
                    ref_kind,
                    value,
                    label,
                } => label
                    .clone()
                    .unwrap_or_else(|| format!("{ref_kind}: {value}")),
                PulseEvidence::Snippet { title, .. } => {
                    title.clone().unwrap_or_else(|| "Snippet".to_owned())
                }
                PulseEvidence::Image { alt, .. } => alt.clone(),
            },
        }
    }
}

pub fn summarize_unified_diff(diff: &str) -> (u32, u32, u32) {
    let mut files: u32 = 0;
    let mut added: u32 = 0;
    let mut removed: u32 = 0;
    let mut saw_git_header = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            saw_git_header = true;
            files = files.saturating_add(1);
        } else if !saw_git_header && line.starts_with("+++ ") {
            files = files.saturating_add(1);
        } else if line.starts_with('+') && !line.starts_with("+++") {
            added = added.saturating_add(1);
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed = removed.saturating_add(1);
        }
    }
    (files, added, removed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailThreadStatus {
    Open,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailPosted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<EventId>,
    pub author: MailAuthor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session: Option<SessionId>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MailAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<MailArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailEdited {
    pub thread_id: EventId,
    pub message_id: EventId,
    pub author: MailAuthor,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<MailAttachment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<Vec<MailArtifact>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailReacted {
    pub thread_id: EventId,
    pub message_id: EventId,
    pub actor: MailAuthor,
    pub emoji: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remove: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailStatusChanged {
    pub thread_id: EventId,
    pub actor: MailAuthor,
    pub status: MailThreadStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailRead {
    pub thread_id: EventId,
    pub read_up_to: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailArchived {
    pub thread_id: EventId,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailDeleted {
    pub thread_id: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailReactionState {
    pub emoji: String,
    pub actor: MailAuthor,
    pub at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailMessageState {
    pub id: EventId,
    pub author: MailAuthor,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MailAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<MailArtifact>,
    pub created_at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<UtcTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_id: Option<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<MailReactionState>,
}

impl MailMessageState {
    pub fn version_id(&self) -> &EventId {
        self.edit_id.as_ref().unwrap_or(&self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailAckSummary {
    pub emoji: String,
    pub agent_label: String,
    pub session: SessionId,
    pub at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailThreadState {
    pub id: EventId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session: Option<SessionId>,
    pub status: MailThreadStatus,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    pub created_at: UtcTime,
    pub updated_at: UtcTime,
    pub messages: Vec<MailMessageState>,
    pub needs_agent_ack: bool,
    pub needs_human_read: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acked_by: Vec<MailAckSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_read_up_to: Option<EventId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_read_at: Option<UtcTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_unread_message_id: Option<EventId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags_by: Option<MailTagSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagged_at: Option<UtcTime>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_by: Vec<MailThreadBacklink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incoming_handoffs: Vec<MailHandoffState>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outgoing_handoffs: Vec<MailHandoffState>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_peer_handoff: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_pending_handoff_approval: bool,
}

impl MailThreadState {
    pub fn latest_human(&self) -> Option<usize> {
        self.messages
            .iter()
            .rposition(|message| message.author.is_human())
    }

    pub fn human_revision(&self) -> Option<&EventId> {
        let latest = &self.messages[self.latest_human()?];
        let edit = self
            .messages
            .iter()
            .filter(|message| message.author.is_human())
            .filter_map(|message| message.edited_at.map(|at| (at, message)))
            .max_by_key(|(at, _)| *at);
        Some(match edit {
            Some((at, message)) if at > latest.created_at => message.version_id(),
            _ => &latest.id,
        })
    }

    pub fn position(&self, id: &EventId) -> Option<usize> {
        self.messages.iter().position(|message| &message.id == id)
    }

    pub fn message(&self, id: &EventId) -> Option<&MailMessageState> {
        self.messages.iter().find(|message| &message.id == id)
    }
}

pub fn is_canonical_mail_tag(tag: &str) -> bool {
    is_mail_tag_slug(tag) && !is_reserved_mail_tag(tag)
}

pub fn is_reserved_mail_tag(tag: &str) -> bool {
    RESERVED_MAIL_TAGS.contains(&tag)
}

pub fn is_standard_triage_tag(tag: &str) -> bool {
    STANDARD_TRIAGE_TAGS.contains(&tag)
}

pub fn canonical_triage_alias(slug: &str) -> &str {
    match slug {
        "feature-request" | "feature-requests" | "feat" => "feature",
        "bug-report" | "bug-reports" | "bugfix" => "bug",
        other => other,
    }
}

fn is_mail_tag_slug(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= MAX_MAIL_TAG_CHARS
        && tag.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

pub fn normalize_mail_tag(raw: &str) -> Result<String> {
    let slug = normalize_mail_tag_slug(raw)?;
    Ok(canonical_triage_alias(&slug).to_owned())
}

pub fn normalize_mail_tag_slug(raw: &str) -> Result<String> {
    let folded: String = raw
        .chars()
        .map(|character| match character {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => {
                char::from_u32(character as u32 - 0xFF01 + 0x21).unwrap_or(character)
            }
            other => other,
        })
        .collect();
    let lowered = folded.trim().to_lowercase();
    let mut rest = lowered.as_str();
    loop {
        let stripped = rest
            .strip_prefix('#')
            .or_else(|| rest.strip_prefix("tag:"))
            .map(str::trim_start);
        match stripped {
            Some(next) => rest = next,
            None => break,
        }
    }
    let mut slug = String::with_capacity(rest.len());
    for character in rest.chars() {
        let character = if character.is_whitespace() || matches!(character, '_' | '.' | '/') {
            '-'
        } else {
            character
        };
        if character == '-' && (slug.is_empty() || slug.ends_with('-')) {
            continue;
        }
        slug.push(character);
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if !is_mail_tag_slug(&slug) {
        return Err(AgendarError::validation_at(
            "/tags",
            "mail_tag_format",
            format!(
                "Tag `{}` is not a tag: use lowercase ASCII letters, digits and single dashes, at most {MAX_MAIL_TAG_CHARS} characters (like `ui` or `cold-wake`).",
                raw.trim()
            ),
        ));
    }
    if is_reserved_mail_tag(&slug) {
        return Err(AgendarError::validation_at(
            "/tags",
            "mail_tag_reserved",
            format!("`{slug}` is a reserved word and cannot be a tag."),
        ));
    }
    Ok(slug)
}

pub fn normalize_mail_tags(raw: &[String]) -> Result<Vec<String>> {
    let mut tags: Vec<String> = Vec::new();
    for tag in raw {
        let tag = normalize_mail_tag(tag)?;
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    if tags.len() > MAX_MAIL_TAGS {
        return Err(AgendarError::validation_at(
            "/tags",
            "mail_tag_count",
            format!("A thread carries at most {MAX_MAIL_TAGS} tags."),
        ));
    }
    Ok(order_mail_tags(tags))
}

pub fn order_mail_tags(tags: Vec<String>) -> Vec<String> {
    let (mut triage, scope): (Vec<String>, Vec<String>) = tags
        .into_iter()
        .partition(|tag| is_standard_triage_tag(tag));
    triage.sort_by_key(|tag| {
        STANDARD_TRIAGE_TAGS
            .iter()
            .position(|standard| standard == tag)
    });
    triage.extend(scope);
    triage
}

pub fn near_duplicate_mail_tag(candidate: &str, existing: &str) -> bool {
    if candidate == existing {
        return false;
    }
    if candidate.strip_suffix('s') == Some(existing)
        || existing.strip_suffix('s') == Some(candidate)
    {
        return true;
    }
    candidate.len() >= 4 && existing.len() >= 4 && edit_distance(candidate, existing) <= 1
}

pub fn edit_distance(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];
    for (i, a) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, b) in right.iter().enumerate() {
            let substitution = previous[j] + usize::from(a != b);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailTagAssignment {
    pub thread_id: EventId,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailTagged {
    pub actor: MailAuthor,
    pub assignments: Vec<MailTagAssignment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailTagMerged {
    pub actor: MailAuthor,
    pub from: Vec<String>,
    pub to: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailTagSource {
    Human,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailTagActor {
    Human,
    Agent(SessionId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectMailTag {
    pub tag: String,
    pub threads: u32,
    pub open_threads: u32,
    pub last_used_at: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailTagVocab {
    pub tags: Vec<ProjectMailTag>,
    pub aliases: BTreeMap<String, String>,
    pub untagged_open: u32,
}
