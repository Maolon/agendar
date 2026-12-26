use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::event::Agent;
use crate::model::ids::{BlobRef, EventId, Sha256, UtcTime};
use crate::model::mail::{
    AnnotationState, MailArtifact, MailAuthor, MailThreadState, TextQuoteAnchor,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationStatus {
    Open,
    Addressed,
    Declined,
    Question,
}

impl From<AnnotationState> for AnnotationStatus {
    fn from(state: AnnotationState) -> Self {
        match state {
            AnnotationState::Addressed => Self::Addressed,
            AnnotationState::Declined => Self::Declined,
            AnnotationState::Question => Self::Question,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationReplyView {
    pub message_id: EventId,
    pub state: AnnotationState,
    pub text: String,
    pub created_at: UtcTime,
    pub agent: Agent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationItemView {
    pub n: u8,
    pub anchor: TextQuoteAnchor,
    pub text: String,
    pub status: AnnotationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<AnnotationReplyView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<AnnotationReplyView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationBatchView {
    pub message_id: EventId,
    pub thread_id: EventId,
    pub created_at: UtcTime,
    pub author_role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_id: Option<EventId>,
    pub doc: BlobRef,
    pub items: Vec<AnnotationItemView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportAnnotationsView {
    pub doc_sha256: Sha256,
    pub batches: Vec<AnnotationBatchView>,
}

impl ReportAnnotationsView {
    pub fn open_count(&self) -> usize {
        self.batches
            .iter()
            .flat_map(|batch| &batch.items)
            .filter(|item| item.status == AnnotationStatus::Open)
            .count()
    }
}

pub fn annotation_batches<'a>(
    threads: impl IntoIterator<Item = &'a MailThreadState>,
    keep: impl Fn(&BlobRef) -> bool,
) -> Vec<AnnotationBatchView> {
    let mut batches: Vec<AnnotationBatchView> = Vec::new();
    for thread in threads {
        let first = batches.len();
        let mut index: BTreeMap<EventId, usize> = BTreeMap::new();
        for message in &thread.messages {
            for artifact in &message.artifacts {
                let MailArtifact::Annotations {
                    doc,
                    report_id,
                    items,
                } = artifact
                else {
                    continue;
                };
                if !keep(doc) {
                    continue;
                }
                index.insert(message.id.clone(), batches.len());
                batches.push(AnnotationBatchView {
                    message_id: message.id.clone(),
                    thread_id: thread.id.clone(),
                    created_at: message.created_at,
                    author_role: role(&message.author).to_owned(),
                    report_id: report_id.clone(),
                    doc: doc.clone(),
                    items: items
                        .iter()
                        .zip(1u8..)
                        .map(|(item, n)| AnnotationItemView {
                            n,
                            anchor: item.anchor.clone(),
                            text: item.text.clone(),
                            status: AnnotationStatus::Open,
                            reply: None,
                            history: Vec::new(),
                        })
                        .collect(),
                });
            }
        }
        if batches.len() == first {
            continue;
        }
        let mut replies: Vec<(UtcTime, &EventId, &Agent, &EventId, &[_])> = Vec::new();
        for message in &thread.messages {
            let MailAuthor::Agent { agent } = &message.author else {
                continue;
            };
            for artifact in &message.artifacts {
                if let MailArtifact::AnnotationReplies { to, items } = artifact {
                    replies.push((message.created_at, &message.id, agent, to, items.as_slice()));
                }
            }
        }
        replies.sort_by(|left, right| (left.0, left.1).cmp(&(right.0, right.1)));
        for (created_at, message_id, agent, to, items) in replies {
            let Some(&batch) = index.get(to) else {
                continue;
            };
            for answer in items {
                let Some(item) = batches[batch]
                    .items
                    .get_mut(usize::from(answer.n).wrapping_sub(1))
                else {
                    continue;
                };
                let view = AnnotationReplyView {
                    message_id: message_id.clone(),
                    state: answer.state,
                    text: answer.text.clone(),
                    created_at,
                    agent: agent.clone(),
                };
                item.status = answer.state.into();
                item.reply = Some(view.clone());
                item.history.push(view);
            }
        }
    }
    batches.sort_by(|left, right| {
        (left.created_at, &left.message_id).cmp(&(right.created_at, &right.message_id))
    });
    batches
}

pub fn report_annotations<'a>(
    threads: impl IntoIterator<Item = &'a MailThreadState>,
    doc_sha256: &Sha256,
) -> ReportAnnotationsView {
    ReportAnnotationsView {
        doc_sha256: doc_sha256.clone(),
        batches: annotation_batches(threads, |doc| &doc.sha256 == doc_sha256),
    }
}

const fn role(author: &MailAuthor) -> &'static str {
    match author {
        MailAuthor::Human => "human",
        MailAuthor::Agent { .. } => "agent",
    }
}
