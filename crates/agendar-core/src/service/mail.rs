use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::annotations::{
    AnnotationBatchView, AnnotationStatus, ReportAnnotationsView, annotation_batches,
    report_annotations,
};
use crate::model::mail::{
    AnnotationReplyItem, AnnotationState, MAIL_ACK_EMOJI, MAIL_TAG_VOCAB_SOFT_CAP,
    MAX_MAIL_SUBJECT, MAX_MAIL_TAG_BATCH, MAX_MAIL_TAG_MERGE_FROM, MAX_UNREAD_AGENT_THREADS,
    MAX_UNREAD_AGENT_THREADS_FORCE, MailAckSummary, MailArchived, MailArtifact, MailAttachment,
    MailAuthor, MailDeleted, MailEdited, MailMessageState, MailPosted, MailReacted,
    MailRead as MailReadBody, MailStatusChanged, MailTagActor, MailTagAssignment, MailTagMerged,
    MailTagSource, MailTagVocab, MailTagged, MailThreadState, MailThreadStatus, ProjectMailTag,
    STANDARD_TRIAGE_TAGS, TextQuoteAnchor, canonical_triage_alias, edit_distance,
    is_standard_triage_tag, near_duplicate_mail_tag, normalize_mail_tag, normalize_mail_tag_slug,
    normalize_mail_tags, order_mail_tags, summarize_unified_diff,
};
use crate::model::{
    Agent, BlobExt, BlobRef, EventId, EventPayload, NodePath, ProjectSlug, ProjectState, Refs,
    SessionId, Sha256, UtcTime, WriterId, WriterRole,
};
use crate::reduce::audience::{Audience, Route, waiting_since};
use crate::reduce::mail::{
    first_unread, human_causal_tips, read_watermark, seen_humans, unhandled_humans,
};
use crate::reduce::order::CausalIndex;
use crate::runtime::paths::display_path;
use crate::runtime::sessions::{MAX_MAIL_SEEN_THREADS, MAX_MAIL_SEEN_TIPS, update_runtime_until};
use crate::runtime::watch::{VaultWatch, WaitOutcome};
use crate::vault::blobs::{put_blob, read_blob, verified_blob_path};
use crate::vault::{Clock, EventDraft as VaultDraft, SystemClock};

use super::handoff::{MailReferencedThread, check_thread_links, referenced_threads};
use super::{Fresh, Service, cli_token};

const PREVIEW_CHARS: usize = 160;
const TAG_SUGGESTIONS: usize = 3;
const MAIL_SEEN_LOCK_BUDGET: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailWrite {
    pub thread_id: EventId,
    pub message_id: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailInboxItem {
    pub thread_id: EventId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_session: Option<SessionId>,
    pub latest_message_id: EventId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_id: Option<EventId>,
    pub preview: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachment_paths: Vec<String>,
    pub created_at: UtcTime,
    pub read: String,
    pub ack: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub route: Route,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailListItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSlug>,
    pub thread_id: EventId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<NodePath>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_session: Option<SessionId>,
    pub status: MailThreadStatus,
    pub created_at: UtcTime,
    pub updated_at: UtcTime,
    pub messages: usize,
    pub needs_agent_ack: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<Route>,
    pub needs_human_read: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub acked_by: Vec<MailAckSummary>,
    pub latest_from: &'static str,
    pub preview: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_peer_handoff: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_pending_handoff_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailImageFile {
    pub message_id: EventId,
    pub index: usize,
    pub ext: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailArtifactFile {
    pub message_id: EventId,
    pub index: usize,
    pub kind: &'static str,
    pub label: String,
    pub ext: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailRead {
    pub thread: MailThreadState,
    pub images: Vec<MailImageFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifact_files: Vec<MailArtifactFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_tags: Vec<ProjectMailTag>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<MailAnnotationsRead>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotation_replies: Vec<MailAnnotationRepliesRead>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_threads: Vec<MailReferencedThread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailAnnotationsRead {
    pub message_id: EventId,
    pub doc_sha256: Sha256,
    pub doc_ext: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_id: Option<EventId>,
    pub open: usize,
    pub items: Vec<MailAnnotationItemRead>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailAnnotationItemRead {
    pub n: u8,
    pub line: u32,
    pub block: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub section: Vec<String>,
    pub quote: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub suffix: String,
    pub text: String,
    pub status: AnnotationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<MailAnnotationReplyRead>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailAnnotationReplyRead {
    pub message_id: EventId,
    pub state: AnnotationState,
    pub text: String,
    pub created_at: UtcTime,
    pub session: SessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MailAnnotationRepliesRead {
    pub message_id: EventId,
    pub to: EventId,
    pub items: Vec<AnnotationReplyItem>,
}

impl Service {
    pub fn upload_mail_file(
        &self,
        project: &ProjectSlug,
        name: String,
        bytes: &[u8],
    ) -> Result<MailArtifact> {
        let suffix = std::path::Path::new(&name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        use crate::model::{
            MAX_GIF_BYTES, MAX_MAIL_ARTIFACT_TITLE, MAX_MAIL_CAPTION, MAX_VIDEO_BYTES,
            PulseEvidence,
        };
        let size = bytes.len() as u64;
        let length = name.chars().count();
        let ext = match suffix.as_str() {
            "png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => BlobExt::Png,
            "jpg" | "jpeg" if bytes.starts_with(&[255, 216, 255]) => BlobExt::Jpg,
            "webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => {
                BlobExt::Webp
            }
            "gif"
                if size <= MAX_GIF_BYTES
                    && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) =>
            {
                BlobExt::Gif
            }
            "mp4" if size <= MAX_VIDEO_BYTES && bytes.get(4..8) == Some(b"ftyp") => BlobExt::Mp4,
            "md" | "markdown" => BlobExt::Md,
            "html" | "htm" => BlobExt::Html,
            "txt" => BlobExt::Txt,
            _ => BlobExt::Bin,
        };
        let ext = match ext {
            BlobExt::Md | BlobExt::Html | BlobExt::Txt
                if length > MAX_MAIL_ARTIFACT_TITLE || std::str::from_utf8(bytes).is_err() =>
            {
                BlobExt::Bin
            }
            _ if length > MAX_MAIL_CAPTION => BlobExt::Bin,
            _ => ext,
        };
        let blob = put_blob(
            &self.vault,
            &self.local,
            project,
            &self.host.host,
            ext,
            &mut Cursor::new(bytes),
        )?;
        let artifact = if ext == BlobExt::Bin {
            MailArtifact::File { name, blob }
        } else if ext.is_image() {
            MailArtifact::Evidence {
                item: PulseEvidence::Image { blob, alt: name },
            }
        } else if ext.is_video() {
            MailArtifact::Video {
                blob,
                poster: None,
                caption: Some(name),
                duration_ms: None,
            }
        } else {
            MailArtifact::Report {
                report_id: None,
                title: name,
                summary: None,
                report_kind: None,
                domain: None,
                blob,
                assets: Vec::new(),
            }
        };
        crate::model::validate::validate_mail_artifacts(std::slice::from_ref(&artifact))?;
        Ok(artifact)
    }

    pub fn resolve_report_artifact(
        &self,
        project: &ProjectSlug,
        report_id: &EventId,
    ) -> Result<MailArtifact> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let report = state
            .reports
            .iter()
            .find(|report| &report.id == report_id)
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Report {} was not found.", report_id.as_str()),
                )
                .with_detail("report_not_found")
            })?;
        read_blob(&self.vault, project, &report.report)?;
        let summary = (!report.summary.trim().is_empty()).then(|| report.summary.clone());
        Ok(MailArtifact::Report {
            report_id: Some(report.id.clone()),
            title: report.title.clone(),
            summary,
            report_kind: report.kind,
            domain: report.domain,
            blob: report.report.clone(),
            assets: report.assets.clone(),
        })
    }

    pub fn resolve_decision_artifact(
        &self,
        project: &ProjectSlug,
        ask_id: &EventId,
    ) -> Result<MailArtifact> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let decision = state.decisions.get(ask_id).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Decision {} was not found.", ask_id.as_str()),
            )
            .with_detail("decision_not_found")
        })?;
        Ok(MailArtifact::Decision {
            ask_id: decision.id.clone(),
            question: decision.card.question.clone(),
        })
    }

    pub fn upload_diff_artifact(
        &self,
        project: &ProjectSlug,
        title: String,
        diff_text: &str,
    ) -> Result<MailArtifact> {
        if diff_text.trim().is_empty() {
            return Err(AgendarError::validation_at(
                "/diff",
                "mail_diff_empty",
                "Diff text must not be empty.",
            ));
        }
        let (files, added, removed) = summarize_unified_diff(diff_text);
        let blob = put_blob(
            &self.vault,
            &self.local,
            project,
            &self.host.host,
            BlobExt::Txt,
            &mut Cursor::new(diff_text.as_bytes()),
        )?;
        Ok(MailArtifact::Diff {
            title,
            blob,
            files: (files > 0).then_some(files),
            added: Some(added),
            removed: Some(removed),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_post_human(
        &self,
        project: &ProjectSlug,
        thread_id: Option<&EventId>,
        subject: Option<String>,
        node: Option<NodePath>,
        target_session: Option<SessionId>,
        body: String,
        attachments: Vec<MailAttachment>,
        artifacts: Vec<MailArtifact>,
    ) -> Result<MailWrite> {
        self.check_images(project, &attachments)?;
        self.check_artifacts(project, &artifacts)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        if let Some(thread) = thread_id {
            mail_thread(state, thread)?;
        }
        check_thread_links(&fresh.state, project, thread_id, &artifacts)?;
        let target_session = match (thread_id, target_session) {
            (None, None) => artifacts.iter().find_map(|artifact| match artifact {
                MailArtifact::Annotations {
                    report_id: Some(id),
                    ..
                } => state
                    .reports
                    .iter()
                    .find(|report| &report.id == id)
                    .map(|report| report.session.clone()),
                _ => None,
            }),
            (_, target_session) => target_session,
        };
        if let Some(node) = &node
            && !state.features.contains_key(node)
        {
            return Err(AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found"));
        }
        let draft = mail_draft(
            thread_id.into_iter().cloned().collect(),
            EventPayload::MailPosted(MailPosted {
                thread_id: thread_id.cloned(),
                author: MailAuthor::Human,
                subject,
                node,
                target_session,
                body,
                attachments,
                artifacts,
            }),
        );
        let event = self.append(&self.operator_key(project), draft, None)?.event;
        Ok(MailWrite {
            thread_id: thread_id.cloned().unwrap_or_else(|| event.id.clone()),
            message_id: event.id,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_edit_human(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        message_id: &EventId,
        body: String,
        attachments: Option<Vec<MailAttachment>>,
        artifacts: Option<Vec<MailArtifact>>,
    ) -> Result<EventId> {
        if let Some(attachments) = &attachments {
            self.check_images(project, attachments)?;
        }
        if let Some(artifacts) = &artifacts {
            self.check_artifacts(project, artifacts)?;
        }
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let message = mail_message(mail_thread(state, thread_id)?, message_id)?;
        if !message.author.is_human() {
            return Err(AgendarError::validation_at(
                "/message_id",
                "mail_not_own",
                "You can edit only your own messages.",
            ));
        }
        let artifacts = artifacts
            .map(|artifacts| keep_annotations(&message.artifacts, artifacts))
            .transpose()?;
        if let Some(artifacts) = &artifacts {
            crate::model::validate::validate_mail_artifacts(artifacts)?;
        }
        let draft = mail_draft(
            causes(thread_id, message_id),
            EventPayload::MailEdited(MailEdited {
                thread_id: thread_id.clone(),
                message_id: message_id.clone(),
                author: MailAuthor::Human,
                body,
                attachments,
                artifacts,
            }),
        );
        Ok(self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id)
    }

    pub fn mail_react_human(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        message_id: &EventId,
        emoji: String,
        remove: bool,
    ) -> Result<EventId> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        mail_message(mail_thread(state, thread_id)?, message_id)?;
        let draft = mail_draft(
            causes(thread_id, message_id),
            EventPayload::MailReacted(MailReacted {
                thread_id: thread_id.clone(),
                message_id: message_id.clone(),
                actor: MailAuthor::Human,
                emoji,
                remove,
            }),
        );
        Ok(self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id)
    }

    pub fn mail_set_status_human(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        status: MailThreadStatus,
        note: Option<String>,
    ) -> Result<EventId> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let thread = mail_thread(state, thread_id)?;
        let causes = match status {
            MailThreadStatus::Resolved => {
                let humans = human_indices(thread);
                human_causal_tips(thread, &humans, &fresh.resolution.ancestors)
            }
            MailThreadStatus::Open => vec![thread_id.clone()],
        };
        let draft = status_draft(causes, thread_id, MailAuthor::Human, status, note);
        Ok(self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id)
    }

    pub fn mail_archive_human(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        archived: bool,
    ) -> Result<Option<EventId>> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let thread = mail_thread(self.project(&fresh, project)?, thread_id)?;
        if thread.archived == archived {
            return Ok(None);
        }
        let draft = mail_draft(
            vec![thread_id.clone()],
            EventPayload::MailArchived(MailArchived {
                thread_id: thread_id.clone(),
                archived,
            }),
        );
        Ok(Some(
            self.append(&self.operator_key(project), draft, None)?
                .event
                .id,
        ))
    }

    pub fn mail_delete_human(&self, project: &ProjectSlug, thread_id: &EventId) -> Result<EventId> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let thread = mail_thread(self.project(&fresh, project)?, thread_id)?;
        if !thread.archived {
            return Err(AgendarError::validation_at(
                "/thread_id",
                "mail_not_archived",
                "Archive the thread before deleting it.",
            ));
        }
        let draft = mail_draft(
            vec![thread_id.clone()],
            EventPayload::MailDeleted(MailDeleted {
                thread_id: thread_id.clone(),
            }),
        );
        Ok(self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id)
    }

    pub fn mail_mark_read_human(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        read_up_to: Option<&EventId>,
    ) -> Result<Option<EventId>> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let thread = mail_thread(state, thread_id)?;
        let target = match read_up_to {
            Some(id) => mail_message(thread, id)?,
            None => thread
                .messages
                .last()
                .ok_or_else(|| mail_not_found("message", thread_id))?,
        };
        let index = thread
            .position(&target.id)
            .ok_or_else(|| mail_not_found("message", &target.id))?;
        let watermark = read_watermark(thread);
        let read_past = watermark.is_some_and(|(read, _)| read >= index);
        let unread_before = first_unread(thread).is_some_and(|unread| unread <= index);
        if read_past && !unread_before {
            return Ok(None);
        }
        let target = &thread.messages[watermark.map_or(index, |(read, _)| read.max(index))];
        let draft = mail_draft(
            causes(thread_id, &target.id),
            EventPayload::MailRead(MailReadBody {
                thread_id: thread_id.clone(),
                read_up_to: target.id.clone(),
            }),
        );
        Ok(Some(
            self.append(&self.operator_key(project), draft, None)?
                .event
                .id,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_reply_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        thread_id: &EventId,
        body: String,
        attachments: Vec<MailAttachment>,
        artifacts: Vec<MailArtifact>,
        resolve: bool,
        request_id: Option<&str>,
    ) -> Result<Value> {
        self.check_images(project, &attachments)?;
        self.check_artifacts(project, &artifacts)?;
        let author = self.agent_author(project, session)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let thread = mail_thread(self.project(&fresh, project)?, thread_id)?;
        check_annotation_replies(thread, &artifacts)?;
        check_thread_links(&fresh.state, project, Some(thread_id), &artifacts)?;
        let view = ThreadView::of(self, &fresh, project, thread, session);
        let reply_causes = view.causes(thread, &fresh.resolution.ancestors);
        let pending = view.pending_ids(thread);
        let draft = mail_draft(
            reply_causes.clone(),
            EventPayload::MailPosted(MailPosted {
                thread_id: Some(thread_id.clone()),
                author: author.clone(),
                subject: None,
                node: None,
                target_session: None,
                body: body.clone(),
                attachments: attachments.clone(),
                artifacts: artifacts.clone(),
            }),
        );
        let resolved = status_draft(
            reply_causes,
            thread_id,
            author,
            MailThreadStatus::Resolved,
            None,
        );
        let write_resolve = resolve && pending.is_empty();
        let following = move |_: &EventId| {
            if write_resolve {
                vec![(resolved.clone(), None)]
            } else {
                Vec::new()
            }
        };
        let input = json!({
            "thread_id": thread_id,
            "body": body,
            "attachments": attachments,
            "artifacts": artifacts,
            "resolve": resolve,
        });
        self.run_operation_batch(
            "mail_reply",
            project,
            session,
            agent_writer(self, session),
            draft,
            &following,
            request_id,
            &input,
            |written| {
                let mut value = json!({
                    "thread_id": thread_id,
                    "message_id": written[0].event.id,
                });
                if let Some(status) = written.get(1) {
                    value["status_event_id"] = json!(status.event.id);
                    value["status"] = json!(MailThreadStatus::Resolved);
                } else if resolve {
                    value["resolve_skipped"] = json!(true);
                    value["status"] = json!(MailThreadStatus::Open);
                }
                add_pending(&mut value, thread_id, &pending);
                Ok(value)
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_open_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        subject: String,
        node: Option<NodePath>,
        body: String,
        attachments: Vec<MailAttachment>,
        artifacts: Vec<MailArtifact>,
        tags: Vec<String>,
        new_tag: bool,
        force: bool,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let subject = subject.trim().to_owned();
        if subject.is_empty() {
            return Err(AgendarError::validation_at(
                "/subject",
                "blank_string",
                "A thread opened by an agent needs a subject.",
            ));
        }
        crate::model::validate::strict_text("/subject", &subject, MAX_MAIL_SUBJECT, false)?;
        crate::model::validate::validate_mail_body(
            &body,
            !attachments.is_empty() || !artifacts.is_empty(),
        )?;
        if tags.is_empty() {
            return Err(AgendarError::validation_at(
                "/tags",
                "mail_tag_missing",
                "Name at least one tag (e.g. plan, question, bug, feature, polish) when opening a thread.",
            ));
        }
        let tags = normalize_mail_tags(&tags).map_err(|error| error.with_field("/tags"))?;
        self.check_images(project, &attachments)?;
        self.check_artifacts(project, &artifacts)?;
        let author = self.agent_author(project, session)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        if let Some(node) = &node
            && !state.features.contains_key(node)
        {
            return Err(AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found"));
        }
        check_thread_links(&fresh.state, project, None, &artifacts)?;
        let tags = resolve_tags(&state.mail_tag_aliases, &tags);
        let input = json!({
            "subject": subject,
            "node": node,
            "body": body,
            "attachments": attachments,
            "artifacts": artifacts,
            "tags": tags,
            "new_tag": new_tag,
            "force": force,
        });
        let journaled = match request_id {
            Some(id) => self
                .runtime()?
                .operations
                .contains_key(&format!("{session}/{id}")),
            None => false,
        };
        if !journaled {
            let (existing, known) = tag_vocabulary(state);
            if let TagOutcome::Reject(reject) =
                check_new_tags(&tags, &existing, &known, new_tag, force)
            {
                return Err(reject.error("/tags", ""));
            }
            check_agent_thread_cap(state, session, force)?;
        }
        let draft = mail_draft(
            Vec::new(),
            EventPayload::MailPosted(MailPosted {
                thread_id: None,
                author: author.clone(),
                subject: Some(subject.clone()),
                node,
                target_session: Some(session.clone()),
                body,
                attachments,
                artifacts,
            }),
        );
        let assigned = tags.clone();
        let following = move |root_id: &EventId| {
            vec![(
                tagged_draft(
                    author.clone(),
                    vec![MailTagAssignment {
                        thread_id: root_id.clone(),
                        tags: assigned.clone(),
                    }],
                ),
                None,
            )]
        };
        self.run_operation_batch(
            "mail_open",
            project,
            session,
            agent_writer(self, session),
            draft,
            &following,
            request_id,
            &input,
            |written| {
                let root = &written[0].event.id;
                Ok(json!({
                    "thread_id": root,
                    "message_id": root,
                    "subject": subject,
                    "tags": tags,
                    "target_session": session,
                    "status": MailThreadStatus::Open,
                    "tag_event_id": written.get(1).map(|tagged| tagged.event.id.clone()),
                }))
            },
        )
    }

    pub fn mail_ack_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        thread_id: &EventId,
        message_id: Option<&EventId>,
        emoji: Option<String>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let author = self.agent_author(project, session)?;
        let emoji = emoji.unwrap_or_else(|| MAIL_ACK_EMOJI.to_owned());
        crate::model::validate::validate_mail_emoji(&emoji)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let thread = mail_thread(self.project(&fresh, project)?, thread_id)?;
        if thread.latest_human().is_none() {
            return Err(AgendarError::new(
                ErrorCode::Usage,
                "Nothing to acknowledge: the human has not written in this thread yet.",
            )
            .with_field("/thread")
            .with_detail("no_human_message")
            .with_hint(format!(
                "The human's reply comes back through inbox; add to the thread with `{} mail reply --thread {thread_id}`.",
                cli_token()
            )));
        }
        let key = author.key();
        let view = ThreadView::of(self, &fresh, project, thread, session);
        let target = match message_id {
            Some(id) => thread
                .position(id)
                .ok_or_else(|| mail_not_found("message", id))?,
            None => view.ack_target(thread, &key, &emoji),
        };
        let message = &thread.messages[target];
        let causal = &fresh.resolution.ancestors;
        let mut cited = view.seen.clone();
        if message.author.is_human() {
            cited.insert(target);
        }
        let mut ack_causes = human_causal_tips(thread, &cited, causal);
        if !ack_causes.contains(message.version_id()) {
            ack_causes.push(message.version_id().clone());
        }
        let pending: Vec<EventId> = view
            .pending
            .iter()
            .filter(|&&index| {
                index != target
                    && !causal.before(thread.messages[index].version_id(), message.version_id())
            })
            .map(|&index| thread.messages[index].id.clone())
            .collect();
        let journaled = match request_id {
            Some(id) => self
                .runtime()?
                .operations
                .contains_key(&format!("{session}/{id}")),
            None => false,
        };
        if !journaled
            && message
                .reactions
                .iter()
                .any(|reaction| reaction.emoji == emoji && reaction.actor.key() == key)
            && (message.edit_id.is_none() || !view.unhandled.contains(&target))
        {
            let mut value = json!({
                "thread_id": thread_id,
                "message_id": message.id,
                "emoji": emoji,
                "event_id": Value::Null,
                "already": true,
            });
            add_pending(&mut value, thread_id, &pending);
            return Ok(value);
        }
        let input = json!({"thread_id": thread_id, "message_id": message_id, "emoji": emoji});
        let message_id = message.id.clone();
        let draft = mail_draft(
            ack_causes,
            EventPayload::MailReacted(MailReacted {
                thread_id: thread_id.clone(),
                message_id: message_id.clone(),
                actor: author,
                emoji: emoji.clone(),
                remove: false,
            }),
        );
        self.run_operation(
            "mail_ack",
            project,
            session,
            agent_writer(self, session),
            draft,
            request_id,
            &input,
            |appended| {
                let mut value = json!({
                    "thread_id": thread_id,
                    "message_id": message_id,
                    "emoji": emoji,
                    "event_id": appended.event.id,
                    "already": false,
                });
                add_pending(&mut value, thread_id, &pending);
                Ok(value)
            },
        )
    }

    pub fn mail_set_status_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        thread_id: &EventId,
        status: MailThreadStatus,
        note: Option<String>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let author = self.agent_author(project, session)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let thread = mail_thread(self.project(&fresh, project)?, thread_id)?;
        let causes = match status {
            MailThreadStatus::Resolved => {
                let view = ThreadView::of(self, &fresh, project, thread, session);
                let pending = view.pending_ids(thread);
                let journaled = match request_id {
                    Some(id) => self
                        .runtime()?
                        .operations
                        .contains_key(&format!("{session}/{id}")),
                    None => false,
                };
                if !pending.is_empty() && !journaled {
                    return Err(unseen_human_message(thread_id, &pending));
                }
                view.causes(thread, &fresh.resolution.ancestors)
            }
            MailThreadStatus::Open => vec![thread_id.clone()],
        };
        let draft = status_draft(causes, thread_id, author, status, note.clone());
        let input = json!({"thread_id": thread_id, "status": status, "note": note});
        self.run_operation(
            "mail_status",
            project,
            session,
            agent_writer(self, session),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "thread_id": thread_id,
                    "status": status,
                    "event_id": appended.event.id,
                }))
            },
        )
    }

    pub fn mail_tag_human(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        tags: Vec<String>,
    ) -> Result<Option<EventId>> {
        let tags = normalize_mail_tags(&tags)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let thread = mail_thread(state, thread_id)?;
        let tags = resolve_tags(&state.mail_tag_aliases, &tags);
        if thread.tags == tags && thread.tags_by == Some(MailTagSource::Human) {
            return Ok(None);
        }
        let draft = tagged_draft(
            MailAuthor::Human,
            vec![MailTagAssignment {
                thread_id: thread_id.clone(),
                tags,
            }],
        );
        Ok(Some(
            self.append(&self.operator_key(project), draft, None)?
                .event
                .id,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_tag_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        assignments: Vec<MailTagAssignment>,
        allow_new: bool,
        force: bool,
        dry_run: bool,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let author = self.agent_author(project, session)?;
        let requested = normalize_assignments(assignments)?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let plan = plan_agent_tags(state, &requested, allow_new, force);
        let results: Vec<Value> = plan.iter().map(TagPlan::to_json).collect();
        let writes: Vec<MailTagAssignment> = plan
            .iter()
            .filter(|entry| entry.outcome == TagOutcome::Write)
            .map(|entry| MailTagAssignment {
                thread_id: entry.thread_id.clone(),
                tags: entry.tags.clone(),
            })
            .collect();
        if dry_run {
            return Ok(json!({
                "results": results,
                "event_ids": [],
                "dry_run": true,
                "already": writes.is_empty(),
            }));
        }
        if let Some(rejected) = plan
            .iter()
            .find(|entry| matches!(entry.outcome, TagOutcome::Reject(_)))
        {
            return Err(rejected.error(plan.iter().filter(|e| e.is_reject()).count()));
        }
        let journaled = match request_id {
            Some(id) => self
                .runtime()?
                .operations
                .contains_key(&format!("{session}/{id}")),
            None => false,
        };
        if writes.is_empty() && !journaled {
            return Ok(json!({"results": results, "event_ids": [], "already": true}));
        }
        let source = if writes.is_empty() {
            &requested
        } else {
            &writes
        };
        let mut chunks: Vec<Vec<MailTagAssignment>> = source
            .chunks(MAX_MAIL_TAG_BATCH)
            .map(<[MailTagAssignment]>::to_vec)
            .collect();
        let first = tagged_draft(author.clone(), chunks.remove(0));
        let rest: Vec<VaultDraft> = chunks
            .into_iter()
            .map(|chunk| tagged_draft(author.clone(), chunk))
            .collect();
        let following = move |_: &EventId| {
            rest.iter()
                .map(|draft| (draft.clone(), None))
                .collect::<Vec<_>>()
        };
        let input = json!({
            "assignments": requested,
            "allow_new": allow_new,
            "force": force,
        });
        self.run_operation_batch(
            "mail_tag",
            project,
            session,
            agent_writer(self, session),
            first,
            &following,
            request_id,
            &input,
            |written| {
                Ok(json!({
                    "results": results,
                    "event_ids": written.iter().map(|w| w.event.id.clone()).collect::<Vec<_>>(),
                    "already": false,
                }))
            },
        )
    }

    pub fn mail_tag_merge(
        &self,
        project: &ProjectSlug,
        actor: MailTagActor,
        from: Vec<String>,
        to: String,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let to_slug = normalize_mail_tag_slug(&to).map_err(|error| error.with_field("/to"))?;
        let mut sources: Vec<String> = Vec::new();
        for tag in &from {
            let tag = normalize_mail_tag_slug(tag).map_err(|error| error.with_field("/from"))?;
            if !sources.contains(&tag) {
                sources.push(tag);
            }
        }
        if sources.is_empty() || sources.len() > MAX_MAIL_TAG_MERGE_FROM {
            return Err(AgendarError::validation_at(
                "/from",
                "mail_tag_count",
                format!("A merge folds 1 to {MAX_MAIL_TAG_MERGE_FROM} tags."),
            ));
        }
        let undo = sources.len() == 1 && sources[0] == to_slug;
        let to = if undo {
            to_slug
        } else {
            canonical_triage_alias(&to_slug).to_owned()
        };
        if !undo && sources.contains(&to) {
            return Err(AgendarError::validation_at(
                "/from",
                "mail_tag_duplicate",
                format!("`{to}` is the merge target; leave it out of `from`."),
            )
            .with_hint(format!(
                "`--from {to} --to {to}` alone undoes the alias `{to}` has."
            )));
        }
        let author = match &actor {
            MailTagActor::Human => MailAuthor::Human,
            MailTagActor::Agent(session) => self.agent_author(project, session)?,
        };
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let aliases = &state.mail_tag_aliases;
        let target = resolve_tag(aliases, &to);
        if !undo && sources.iter().any(|tag| tag == target) {
            return Err(AgendarError::new(
                ErrorCode::Usage,
                format!("`{to}` already reads as `{target}`: this merge would close a cycle."),
            )
            .with_field("/to")
            .with_detail("mail_tag_cycle")
            .with_hint(format!(
                "To make `{to}` the name, first undo its alias with `--from {to} --to {to}`."
            )));
        }
        let already = if undo {
            !aliases.contains_key(&to)
        } else {
            sources
                .iter()
                .all(|tag| resolve_tag(aliases, tag) == target)
        };
        let journaled = match (&actor, request_id) {
            (MailTagActor::Agent(session), Some(id)) => self
                .runtime()?
                .operations
                .contains_key(&format!("{session}/{id}")),
            _ => false,
        };
        if already && !journaled {
            return Ok(json!({
                "from": sources,
                "to": to,
                "event_id": Value::Null,
                "already": true,
            }));
        }
        let draft = mail_draft(
            Vec::new(),
            EventPayload::MailTagMerged(MailTagMerged {
                actor: author,
                from: sources.clone(),
                to: to.clone(),
            }),
        );
        match actor {
            MailTagActor::Human => {
                let event = self.append(&self.operator_key(project), draft, None)?.event;
                Ok(json!({
                    "from": sources,
                    "to": to,
                    "event_id": event.id,
                    "already": false,
                }))
            }
            MailTagActor::Agent(session) => {
                let input = json!({"from": sources, "to": to});
                self.run_operation(
                    "mail_tag_merge",
                    project,
                    &session,
                    agent_writer(self, &session),
                    draft,
                    request_id,
                    &input,
                    |appended| {
                        Ok(json!({
                            "from": sources,
                            "to": to,
                            "event_id": appended.event.id,
                            "already": false,
                        }))
                    },
                )
            }
        }
    }

    pub fn mail_tags(&self, project: &ProjectSlug, cached: bool) -> Result<MailTagVocab> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        let state = self.project(&fresh, project)?;
        Ok(MailTagVocab {
            tags: state.mail_tags.clone(),
            aliases: state.mail_tag_aliases.clone(),
            untagged_open: u32::try_from(
                state
                    .mail
                    .values()
                    .filter(|thread| {
                        thread.status == MailThreadStatus::Open && thread.tags_by.is_none()
                    })
                    .count(),
            )
            .unwrap_or(u32::MAX),
        })
    }

    pub fn mail_list(
        &self,
        project: &ProjectSlug,
        session: Option<&SessionId>,
        include_resolved: bool,
        cached: bool,
        tags: &[String],
        untagged: bool,
    ) -> Result<Vec<MailListItem>> {
        let wanted = tags
            .iter()
            .map(|tag| normalize_mail_tag(tag))
            .collect::<Result<Vec<_>>>()?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        let state = self.project(&fresh, project)?;
        let wanted: Vec<&str> = wanted
            .iter()
            .map(|tag| resolve_tag(&state.mail_tag_aliases, tag))
            .collect();
        let mut items: Vec<MailListItem> = state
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
                if let (true, Some(session), Some(message)) = (
                    thread.needs_agent_ack,
                    session,
                    thread.latest_human().and_then(|at| thread.messages.get(at)),
                ) {
                    item.route = Some(thread_route(state, thread, message, session, now));
                }
                item
            })
            .collect();
        items.sort_by(|left, right| {
            (right.updated_at, &right.thread_id).cmp(&(left.updated_at, &left.thread_id))
        });
        Ok(items)
    }

    pub fn mail_read(
        &self,
        project: &ProjectSlug,
        thread_id: &EventId,
        cached: bool,
    ) -> Result<MailRead> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        self.read_thread(&fresh, project, thread_id)
    }

    pub fn mail_read_agent(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        thread_id: &EventId,
        cached: bool,
    ) -> Result<MailRead> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        let read = self.read_thread(&fresh, project, thread_id)?;
        self.record_mail_read(session, &read.thread, &fresh.resolution.ancestors);
        Ok(read)
    }

    pub fn record_mail_read(
        &self,
        session: &SessionId,
        thread: &MailThreadState,
        causal: &CausalIndex,
    ) {
        let humans = human_indices(thread);
        if humans.is_empty() {
            return;
        }
        let tips = human_causal_tips(thread, &humans, causal);
        let deadline = Instant::now() + MAIL_SEEN_LOCK_BUDGET;
        let _ = update_runtime_until(&self.local, &self.vault, Some(deadline), |runtime| {
            let Some(local) = runtime.sessions.get_mut(session) else {
                return Ok(());
            };
            let known = local.mail_seen.get(&thread.id).cloned().unwrap_or_default();
            let merged = merge_seen(thread, known.into_iter().chain(tips), causal);
            local.mail_seen.insert(thread.id.clone(), merged);
            while local.mail_seen.len() > MAX_MAIL_SEEN_THREADS {
                let Some(oldest) = local.mail_seen.keys().find(|id| **id != thread.id).cloned()
                else {
                    break;
                };
                local.mail_seen.remove(&oldest);
            }
            Ok(())
        });
    }

    fn read_thread(
        &self,
        fresh: &Fresh,
        project: &ProjectSlug,
        thread_id: &EventId,
    ) -> Result<MailRead> {
        let state = self.project(fresh, project)?;
        let thread = mail_thread(state, thread_id)?.clone();
        let project_tags = state
            .mail_tags
            .iter()
            .take(MAIL_TAG_VOCAB_SOFT_CAP)
            .cloned()
            .collect();
        let images = thread
            .messages
            .iter()
            .flat_map(|message| {
                message
                    .attachments
                    .iter()
                    .enumerate()
                    .map(|(index, attachment)| MailImageFile {
                        message_id: message.id.clone(),
                        index,
                        ext: attachment.blob.ext.as_str(),
                        caption: attachment.caption.clone(),
                        path: self.blob_path(project, &attachment.blob),
                    })
            })
            .collect();
        let artifact_files = thread
            .messages
            .iter()
            .flat_map(|message| {
                message
                    .artifacts
                    .iter()
                    .enumerate()
                    .filter_map(|(index, artifact)| {
                        let blob = artifact.blob()?;
                        let kind = match artifact {
                            MailArtifact::Report { .. } => "report",
                            MailArtifact::Video { .. } => "video",
                            MailArtifact::File { .. } => "file",
                            MailArtifact::Diff { .. } => "diff",
                            MailArtifact::Evidence { .. } => "evidence",
                            MailArtifact::Decision { .. } => "decision",
                            MailArtifact::Annotations { .. } => "annotations",
                            MailArtifact::AnnotationReplies { .. } => "annotation_replies",
                            MailArtifact::ThreadRef { .. } => "thread_ref",
                            MailArtifact::Handoff { .. } => "handoff",
                        };
                        Some(MailArtifactFile {
                            message_id: message.id.clone(),
                            index,
                            kind,
                            label: artifact.preview_label(),
                            ext: blob.ext.as_str(),
                            path: self.blob_path(project, blob),
                        })
                    })
            })
            .collect();
        let annotations = annotation_batches([&thread], |_| true)
            .into_iter()
            .map(|batch| self.annotations_read(project, batch))
            .collect();
        let annotation_replies = thread
            .messages
            .iter()
            .flat_map(|message| {
                message
                    .artifacts
                    .iter()
                    .filter_map(|artifact| match artifact {
                        MailArtifact::AnnotationReplies { to, items } => {
                            Some(MailAnnotationRepliesRead {
                                message_id: message.id.clone(),
                                to: to.clone(),
                                items: items.clone(),
                            })
                        }
                        _ => None,
                    })
            })
            .collect();
        let referenced_threads = referenced_threads(&fresh.state, project, &thread);
        Ok(MailRead {
            thread,
            images,
            artifact_files,
            project_tags,
            annotations,
            annotation_replies,
            referenced_threads,
        })
    }

    pub fn report_annotations(
        &self,
        project: &ProjectSlug,
        doc_sha256: &Sha256,
        cached: bool,
    ) -> Result<ReportAnnotationsView> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        let state = self.project(&fresh, project)?;
        Ok(report_annotations(state.mail.values(), doc_sha256))
    }

    fn annotations_read(
        &self,
        project: &ProjectSlug,
        batch: AnnotationBatchView,
    ) -> MailAnnotationsRead {
        let items: Vec<MailAnnotationItemRead> = batch
            .items
            .into_iter()
            .map(|item| {
                let TextQuoteAnchor {
                    block,
                    line,
                    quote,
                    prefix,
                    suffix,
                    section,
                } = item.anchor;
                MailAnnotationItemRead {
                    n: item.n,
                    line,
                    block,
                    section,
                    quote,
                    prefix,
                    suffix,
                    text: item.text,
                    status: item.status,
                    reply: item.reply.map(|reply| MailAnnotationReplyRead {
                        message_id: reply.message_id,
                        state: reply.state,
                        text: reply.text,
                        created_at: reply.created_at,
                        session: reply.agent.session,
                    }),
                }
            })
            .collect();
        MailAnnotationsRead {
            message_id: batch.message_id,
            doc_sha256: batch.doc.sha256.clone(),
            doc_ext: batch.doc.ext.as_str(),
            path: self.blob_path(project, &batch.doc),
            report_id: batch.report_id,
            open: items
                .iter()
                .filter(|item| item.status == AnnotationStatus::Open)
                .count(),
            items,
        }
    }

    pub fn mail_waiting(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<Vec<MailInboxItem>> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        let state = self.project(&fresh, project)?;
        Ok(self.mail_inbox(project, state, Some(session)))
    }

    pub fn wait_for_mail(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        thread_id: Option<&EventId>,
        timeout: Option<Duration>,
    ) -> Result<MailRead> {
        self.require_session(session, project)?;
        let watch = VaultWatch::start(&self.vault).ok();
        let deadline = timeout.map(|duration| Instant::now() + duration);
        let reconcile = Duration::from_secs(5);
        let mut next_reconcile = Instant::now() + reconcile;

        let check = || -> Result<Option<MailRead>> {
            let waiting = match thread_id {
                Some(_) => self.refresh(SystemClock.now(), false).and_then(|fresh| {
                    Ok(self.mail_inbox(project, self.project(&fresh, project)?, None))
                }),
                None => self.mail_waiting(project, session, false),
            };
            let waiting = match waiting {
                Ok(items) => items,
                Err(error) if error.code() == ErrorCode::Busy => return Ok(None),
                Err(error) => return Err(error),
            };
            let found = waiting.into_iter().find(|item| {
                thread_id.map_or(item.route.tells(), |wanted| &item.thread_id == wanted)
            });
            match found {
                Some(item) => Ok(Some(self.mail_read_agent(
                    project,
                    session,
                    &item.thread_id,
                    true,
                )?)),
                None => Ok(None),
            }
        };

        if let Some(read) = check()? {
            return Ok(read);
        }

        loop {
            let now = Instant::now();
            if deadline.is_some_and(|limit| now >= limit) {
                if let Some(read) = check()? {
                    return Ok(read);
                }
                return Err(AgendarError::new(
                    ErrorCode::Timeout,
                    "No new human thread message arrived before the wait timeout.",
                )
                .with_detail("mail_wait_timeout")
                .with_hint("Run `agendar mail wait` again to keep waiting.")
                .with_retryable(true));
            }
            let until = deadline.unwrap_or(next_reconcile).min(next_reconcile);
            let bounded = until
                .saturating_duration_since(now)
                .max(Duration::from_millis(1))
                .min(Duration::from_millis(250));
            let outcome = match &watch {
                Some(watch) => watch.wait(bounded),
                None => {
                    std::thread::sleep(bounded);
                    WaitOutcome::TimedOut
                }
            };
            let should_check = matches!(outcome, WaitOutcome::Changed)
                || Instant::now() >= next_reconcile
                || deadline.is_some_and(|limit| Instant::now() >= limit);
            if should_check {
                next_reconcile = Instant::now() + reconcile;
                if let Some(read) = check()? {
                    return Ok(read);
                }
            }
        }
    }

    pub fn mail_inbox(
        &self,
        project: &ProjectSlug,
        state: &ProjectState,
        session: Option<&SessionId>,
    ) -> Vec<MailInboxItem> {
        let now = SystemClock.now();
        let mut items: Vec<MailInboxItem> = state
            .mail
            .values()
            .filter(|thread| thread.needs_agent_ack)
            .filter_map(|thread| {
                let message = thread.messages.get(thread.latest_human()?)?;
                let route = session.map_or(Route::Open, |session| {
                    thread_route(state, thread, message, session, now)
                });
                if route == Route::Taken {
                    return None;
                }
                Some(MailInboxItem {
                    thread_id: thread.id.clone(),
                    subject: thread.subject.clone(),
                    node: thread.node.clone(),
                    target_session: thread.target_session.clone(),
                    latest_message_id: message.id.clone(),
                    edit_id: thread
                        .human_revision()
                        .filter(|revision| **revision != message.id)
                        .cloned(),
                    preview: message_preview(message),
                    attachment_paths: message
                        .attachments
                        .iter()
                        .filter_map(|attachment| self.blob_path(project, &attachment.blob))
                        .collect(),
                    created_at: message.created_at,
                    read: format!("{} mail read --thread {}", cli_token(), thread.id),
                    ack: format!("{} mail ack --thread {}", cli_token(), thread.id),
                    tags: thread.tags.clone(),
                    route,
                })
            })
            .collect();
        items.sort_by(|left, right| {
            (left.created_at, &left.thread_id).cmp(&(right.created_at, &right.thread_id))
        });
        items
    }

    pub(super) fn check_images(
        &self,
        project: &ProjectSlug,
        attachments: &[MailAttachment],
    ) -> Result<()> {
        crate::model::validate::validate_mail_attachments(attachments)?;
        for attachment in attachments {
            read_blob(&self.vault, project, &attachment.blob)?;
        }
        Ok(())
    }

    pub(super) fn check_artifacts(
        &self,
        project: &ProjectSlug,
        artifacts: &[MailArtifact],
    ) -> Result<()> {
        crate::model::validate::validate_mail_artifacts(artifacts)?;
        for (index, artifact) in artifacts.iter().enumerate() {
            if let MailArtifact::Annotations { doc, items, .. } = artifact {
                crate::annotation_anchors::ground_annotations(
                    &self.vault,
                    project,
                    doc,
                    items,
                    &format!("/artifacts/{index}"),
                )?;
            } else if let Some(blob) = artifact.blob() {
                read_blob(&self.vault, project, blob)?;
            }
        }
        Ok(())
    }

    fn blob_path(&self, project: &ProjectSlug, blob: &BlobRef) -> Option<String> {
        verified_blob_path(&self.vault, project, blob)
            .ok()
            .map(|path| display_path(&path))
    }

    pub(super) fn agent_author(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Result<MailAuthor> {
        let registration = self.require_session(session, project)?;
        Ok(MailAuthor::Agent {
            agent: Agent {
                session: session.clone(),
                harness: registration.harness,
            },
        })
    }
}

fn keep_annotations(
    current: &[MailArtifact],
    mut replacement: Vec<MailArtifact>,
) -> Result<Vec<MailArtifact>> {
    let is_annotations =
        |artifact: &&MailArtifact| matches!(artifact, MailArtifact::Annotations { .. });
    let kept = current.iter().find(is_annotations);
    let given = replacement.iter().find(is_annotations);
    match (kept, given) {
        (_, Some(given)) if kept != Some(given) => Err(AgendarError::validation_at(
            "/artifacts",
            "mail_annotations_fixed",
            "A message's annotations cannot be added or changed by an edit; post them in a new message.",
        )),
        (Some(kept), None) => {
            replacement.insert(0, kept.clone());
            Ok(replacement)
        }
        _ => Ok(replacement),
    }
}

fn check_annotation_replies(thread: &MailThreadState, artifacts: &[MailArtifact]) -> Result<()> {
    for (index, artifact) in artifacts.iter().enumerate() {
        let MailArtifact::AnnotationReplies { to, items } = artifact else {
            continue;
        };
        let field = format!("/artifacts/{index}");
        let count = thread
            .message(to)
            .and_then(|message| {
                message
                    .artifacts
                    .iter()
                    .find_map(|artifact| match artifact {
                        MailArtifact::Annotations { items, .. } => Some(items.len()),
                        _ => None,
                    })
            })
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::NotFound,
                    format!(
                        "Message {to} is not a message with annotations in thread {}.",
                        thread.id
                    ),
                )
                .with_field(format!("{field}/to"))
                .with_detail("annotation_target_not_found")
            })?;
        for (position, item) in items.iter().enumerate() {
            if usize::from(item.n) > count {
                return Err(AgendarError::validation_at(
                    format!("{field}/items/{position}/n"),
                    "annotation_n_out_of_range",
                    format!(
                        "Message {to} has {count} annotations; there is no {}.",
                        item.n
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn agent_writer(service: &Service, session: &SessionId) -> WriterId {
    WriterId::new(
        service.host.host.clone(),
        WriterRole::Agent(session.clone()),
    )
}

fn mail_draft(causes: Vec<EventId>, payload: EventPayload) -> VaultDraft {
    VaultDraft {
        refs: Refs {
            causes,
            ..Refs::default()
        },
        payload,
    }
}

fn tagged_draft(actor: MailAuthor, assignments: Vec<MailTagAssignment>) -> VaultDraft {
    mail_draft(
        assignments
            .iter()
            .map(|assignment| assignment.thread_id.clone())
            .collect(),
        EventPayload::MailTagged(MailTagged { actor, assignments }),
    )
}

fn resolve_tag<'a>(aliases: &'a BTreeMap<String, String>, tag: &'a str) -> &'a str {
    aliases.get(tag).map_or(tag, String::as_str)
}

fn resolve_tags(aliases: &BTreeMap<String, String>, tags: &[String]) -> Vec<String> {
    let mut resolved: Vec<String> = Vec::new();
    for tag in tags {
        let tag = resolve_tag(aliases, tag);
        if !resolved.iter().any(|seen| seen == tag) {
            resolved.push(tag.to_owned());
        }
    }
    order_mail_tags(resolved)
}

fn normalize_assignments(assignments: Vec<MailTagAssignment>) -> Result<Vec<MailTagAssignment>> {
    if assignments.is_empty() {
        return Err(AgendarError::validation_at(
            "/assignments",
            "mail_tag_batch",
            "Name at least one thread to tag.",
        ));
    }
    let mut seen = BTreeSet::new();
    assignments
        .into_iter()
        .enumerate()
        .map(|(index, assignment)| {
            if !seen.insert(assignment.thread_id.clone()) {
                return Err(AgendarError::validation_at(
                    format!("/assignments/{index}/thread_id"),
                    "mail_tag_duplicate",
                    format!("Thread {} is named twice.", assignment.thread_id),
                ));
            }
            let tags = normalize_mail_tags(&assignment.tags)
                .map_err(|error| error.with_field(format!("/assignments/{index}/tags")))?;
            Ok(MailTagAssignment {
                thread_id: assignment.thread_id,
                tags,
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagSkip {
    Same,
    HumanTags,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TagReject {
    NewTag { tag: String, closest: Vec<String> },
    NearDuplicate { tag: String, existing: String },
    VocabCap { tag: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TagOutcome {
    Write,
    Skip(TagSkip),
    Reject(TagReject),
}

#[derive(Debug, Clone)]
struct TagPlan {
    index: usize,
    thread_id: EventId,
    tags: Vec<String>,
    outcome: TagOutcome,
}

impl TagPlan {
    fn is_reject(&self) -> bool {
        matches!(self.outcome, TagOutcome::Reject(_))
    }

    fn to_json(&self) -> Value {
        let mut value = json!({"thread_id": self.thread_id, "tags": self.tags});
        match &self.outcome {
            TagOutcome::Write => value["outcome"] = json!("write"),
            TagOutcome::Skip(skip) => {
                value["outcome"] = json!("skip");
                value["reason"] = json!(match skip {
                    TagSkip::Same => "same",
                    TagSkip::HumanTags => "human_tags",
                    TagSkip::NotFound => "not_found",
                });
            }
            TagOutcome::Reject(reject) => {
                value["outcome"] = json!("reject");
                match reject {
                    TagReject::NewTag { tag, closest } => {
                        value["reason"] = json!("new_tag");
                        value["tag"] = json!(tag);
                        value["suggest"] = json!(closest);
                    }
                    TagReject::NearDuplicate { tag, existing } => {
                        value["reason"] = json!("near_duplicate");
                        value["tag"] = json!(tag);
                        value["suggest"] = json!([existing]);
                    }
                    TagReject::VocabCap { tag } => {
                        value["reason"] = json!("vocab_cap");
                        value["tag"] = json!(tag);
                    }
                }
            }
        }
        value
    }

    fn error(&self, rejected: usize) -> AgendarError {
        let TagOutcome::Reject(reject) = &self.outcome else {
            return AgendarError::new(ErrorCode::Usage, "The tag plan was refused.");
        };
        let others = if rejected > 1 {
            format!(" ({rejected} assignments refused; `--dry-run` lists them)")
        } else {
            String::new()
        };
        reject.error(&format!("/assignments/{}/tags", self.index), &others)
    }
}

impl TagReject {
    fn error(&self, field: &str, others: &str) -> AgendarError {
        let (detail, message, hint) = match self {
            TagReject::NewTag { tag, closest } => (
                "mail_tag_new",
                format!("`{tag}` is not a tag of this project yet{others}."),
                if closest.is_empty() {
                    format!("Pass `--new` to create `{tag}`.")
                } else {
                    format!(
                        "Reuse one of: {}. Or pass `--new` to create `{tag}`.",
                        closest.join(", ")
                    )
                },
            ),
            TagReject::NearDuplicate { tag, existing } => (
                "mail_tag_near_duplicate",
                format!("`{tag}` is too close to the existing tag `{existing}`{others}."),
                format!("Use `{existing}`; `--force` keeps `{tag}`."),
            ),
            TagReject::VocabCap { tag } => (
                "mail_tag_vocab_cap",
                format!(
                    "The project already has {MAIL_TAG_VOCAB_SOFT_CAP} tags; `{tag}` would add one more{others}."
                ),
                format!(
                    "Reuse a tag or merge some first (`{} mail tag-merge`); `--force` adds it anyway.",
                    cli_token()
                ),
            ),
        };
        AgendarError::new(ErrorCode::Usage, message)
            .with_field(field)
            .with_detail(detail)
            .with_hint(hint)
    }
}

fn plan_agent_tags(
    state: &ProjectState,
    assignments: &[MailTagAssignment],
    allow_new: bool,
    force: bool,
) -> Vec<TagPlan> {
    let (existing, mut known) = tag_vocabulary(state);
    assignments
        .iter()
        .enumerate()
        .map(|(index, assignment)| {
            let tags = resolve_tags(&state.mail_tag_aliases, &assignment.tags);
            let outcome = match state.mail.get(&assignment.thread_id) {
                None => TagOutcome::Skip(TagSkip::NotFound),
                Some(thread) if thread.tags_by == Some(MailTagSource::Human) => {
                    TagOutcome::Skip(TagSkip::HumanTags)
                }
                Some(thread) if thread.tags == tags => TagOutcome::Skip(TagSkip::Same),
                Some(_) => check_new_tags(&tags, &existing, &known, allow_new, force),
            };
            if outcome == TagOutcome::Write {
                known.extend(tags.iter().cloned());
            }
            TagPlan {
                index,
                thread_id: assignment.thread_id.clone(),
                tags,
                outcome,
            }
        })
        .collect()
}

fn tag_vocabulary(state: &ProjectState) -> (Vec<&str>, BTreeSet<String>) {
    let mut existing: Vec<&str> = state.mail_tags.iter().map(|tag| tag.tag.as_str()).collect();
    for standard in STANDARD_TRIAGE_TAGS {
        if !existing.contains(&standard) {
            existing.push(standard);
        }
    }
    let known = existing.iter().map(|tag| (*tag).to_owned()).collect();
    (existing, known)
}

fn check_agent_thread_cap(state: &ProjectState, session: &SessionId, force: bool) -> Result<()> {
    let unread: Vec<&EventId> = state
        .mail
        .values()
        .filter(|thread| {
            thread.status == MailThreadStatus::Open
                && thread.needs_human_read
                && thread.messages.first().is_some_and(|message| {
                    message
                        .author
                        .agent()
                        .is_some_and(|agent| &agent.session == session)
                })
        })
        .map(|thread| &thread.id)
        .collect();
    let cap = if force {
        MAX_UNREAD_AGENT_THREADS_FORCE
    } else {
        MAX_UNREAD_AGENT_THREADS
    };
    if unread.len() < cap {
        return Ok(());
    }
    let ids: Vec<String> = unread.iter().map(ToString::to_string).collect();
    let error = AgendarError::new(
        ErrorCode::Budget,
        format!(
            "{} threads you opened are still unread by the human: {}.",
            unread.len(),
            ids.join(", ")
        ),
    )
    .with_field("/subject")
    .with_detail("agent_thread_cap");
    let reply = format!("`{} mail reply --thread <id>`", cli_token());
    Err(if force {
        error.with_hint(format!(
            "{MAX_UNREAD_AGENT_THREADS_FORCE} is the most even with --force (MCP: force: true). Continue in one of your threads ({reply}), or wait for the human to read them."
        ))
    } else {
        error.with_hint(format!(
            "Continue in one of your threads ({reply}), or wait for the human to read them. Pass `--force` (MCP: force: true) only when this is urgent and distinct."
        ))
    })
}

fn check_new_tags(
    tags: &[String],
    existing: &[&str],
    known: &BTreeSet<String>,
    allow_new: bool,
    force: bool,
) -> TagOutcome {
    let mut vocabulary = known
        .iter()
        .filter(|tag| !is_standard_triage_tag(tag))
        .count();
    for tag in tags.iter().filter(|tag| !known.contains(*tag)) {
        let close = STANDARD_TRIAGE_TAGS
            .iter()
            .find(|standard| near_duplicate_mail_tag(tag, standard))
            .map(|standard| (*standard).to_owned())
            .or_else(|| {
                known
                    .iter()
                    .find(|existing| near_duplicate_mail_tag(tag, existing))
                    .cloned()
            });
        if !force && let Some(close) = close {
            return TagOutcome::Reject(TagReject::NearDuplicate {
                tag: tag.clone(),
                existing: close,
            });
        }
        if !allow_new {
            return TagOutcome::Reject(TagReject::NewTag {
                tag: tag.clone(),
                closest: closest_tags(tag, existing),
            });
        }
        if !force && vocabulary >= MAIL_TAG_VOCAB_SOFT_CAP {
            return TagOutcome::Reject(TagReject::VocabCap { tag: tag.clone() });
        }
        vocabulary += 1;
    }
    TagOutcome::Write
}

fn closest_tags(tag: &str, existing: &[&str]) -> Vec<String> {
    let mut ranked: Vec<(usize, usize, &str)> = existing
        .iter()
        .enumerate()
        .map(|(rank, candidate)| (edit_distance(tag, candidate), rank, *candidate))
        .collect();
    ranked.sort();
    ranked
        .into_iter()
        .take(TAG_SUGGESTIONS)
        .map(|(_, _, candidate)| candidate.to_owned())
        .collect()
}

fn status_draft(
    causes: Vec<EventId>,
    thread_id: &EventId,
    actor: MailAuthor,
    status: MailThreadStatus,
    note: Option<String>,
) -> VaultDraft {
    mail_draft(
        causes,
        EventPayload::MailStatusChanged(MailStatusChanged {
            thread_id: thread_id.clone(),
            actor,
            status,
            note,
        }),
    )
}

fn causes(thread_id: &EventId, message_id: &EventId) -> Vec<EventId> {
    let mut causes = vec![thread_id.clone()];
    if message_id != thread_id {
        causes.push(message_id.clone());
    }
    causes
}

fn mail_thread<'a>(state: &'a ProjectState, id: &EventId) -> Result<&'a MailThreadState> {
    state
        .mail
        .get(id)
        .ok_or_else(|| mail_not_found("thread", id))
}

fn mail_message<'a>(
    thread: &'a MailThreadState,
    id: &EventId,
) -> Result<&'a crate::model::mail::MailMessageState> {
    thread
        .message(id)
        .ok_or_else(|| mail_not_found("message", id))
}

fn mail_not_found(what: &str, id: &EventId) -> AgendarError {
    AgendarError::new(
        ErrorCode::NotFound,
        format!("Mail {what} {} was not found.", id.as_str()),
    )
    .with_detail(format!("mail_{what}_not_found"))
    .with_hint(format!(
        "`{} mail list --all` lists the threads.",
        cli_token()
    ))
}

fn thread_route(
    state: &ProjectState,
    thread: &MailThreadState,
    message: &MailMessageState,
    session: &SessionId,
    now: UtcTime,
) -> Route {
    Audience::of_thread(state, thread).route(state, Some(session), waiting_since(message), now)
}

pub(super) fn list_item(thread: &MailThreadState) -> MailListItem {
    let latest = thread.messages.last();
    MailListItem {
        project: None,
        thread_id: thread.id.clone(),
        subject: thread.subject.clone(),
        node: thread.node.clone(),
        target_session: thread.target_session.clone(),
        status: thread.status,
        created_at: thread.created_at,
        updated_at: thread.updated_at,
        messages: thread.messages.len(),
        needs_agent_ack: thread.needs_agent_ack,
        route: None,
        needs_human_read: thread.needs_human_read,
        acked_by: thread.acked_by.clone(),
        latest_from: match latest {
            Some(message) if !message.author.is_human() => "agent",
            _ => "human",
        },
        preview: latest.map(message_preview).unwrap_or_default(),
        tags: thread.tags.clone(),
        needs_peer_handoff: thread.needs_peer_handoff,
        has_pending_handoff_approval: thread.has_pending_handoff_approval,
    }
}

pub(super) fn message_preview(message: &MailMessageState) -> String {
    let text = preview(&message.body);
    if !text.is_empty() {
        return text;
    }
    if let Some(artifact) = message.artifacts.first() {
        return preview(&artifact.preview_label());
    }
    if !message.attachments.is_empty() {
        return "(image)".to_owned();
    }
    String::new()
}

pub fn preview(body: &str) -> String {
    let line = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= PREVIEW_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(PREVIEW_CHARS - 1).collect();
    cut.push('…');
    cut
}

struct ThreadView {
    seen: BTreeSet<usize>,
    pending: Vec<usize>,
    unhandled: Vec<usize>,
}

impl ThreadView {
    fn of(
        service: &Service,
        fresh: &Fresh,
        project: &ProjectSlug,
        thread: &MailThreadState,
        session: &SessionId,
    ) -> Self {
        let causal = &fresh.resolution.ancestors;
        let mut frontier: Vec<EventId> = service
            .runtime()
            .ok()
            .and_then(|runtime| {
                runtime
                    .sessions
                    .get(session)
                    .and_then(|local| local.mail_seen.get(&thread.id).cloned())
            })
            .unwrap_or_default();
        let own = session.as_str();
        let mut acks: BTreeMap<(EventId, String, String), EventId> = BTreeMap::new();
        for event in &fresh.resolution.ordered {
            if &event.project != project {
                continue;
            }
            match &event.payload {
                EventPayload::MailReacted(body) if body.thread_id == thread.id => {
                    if body.actor.is_human() {
                        continue;
                    }
                    let key = body.actor.key();
                    if key == own {
                        frontier.push(event.id.clone());
                    }
                    let slot = (body.message_id.clone(), body.emoji.clone(), key);
                    if body.remove {
                        acks.remove(&slot);
                    } else {
                        acks.insert(slot, event.id.clone());
                    }
                }
                EventPayload::MailPosted(body)
                    if body.thread_id.as_ref() == Some(&thread.id) && body.author.key() == own =>
                {
                    frontier.push(event.id.clone());
                }
                EventPayload::MailStatusChanged(body)
                    if body.thread_id == thread.id && body.actor.key() == own =>
                {
                    frontier.push(event.id.clone());
                }
                _ => {}
            }
        }
        let seen = seen_humans(thread, &frontier, causal);
        let pending = thread
            .messages
            .iter()
            .enumerate()
            .filter(|(index, message)| {
                message.author.is_human()
                    && (message.id != thread.id || message.edit_id.is_some())
                    && !seen.contains(index)
            })
            .map(|(index, _)| index)
            .collect();
        let ack_events: Vec<&EventId> = acks.values().collect();
        let unhandled = unhandled_humans(thread, &ack_events, causal);
        Self {
            seen,
            pending,
            unhandled,
        }
    }

    fn causes(&self, thread: &MailThreadState, causal: &CausalIndex) -> Vec<EventId> {
        human_causal_tips(thread, &self.seen, causal)
    }

    fn pending_ids(&self, thread: &MailThreadState) -> Vec<EventId> {
        self.pending
            .iter()
            .map(|&index| thread.messages[index].id.clone())
            .collect()
    }

    fn ack_target(&self, thread: &MailThreadState, key: &str, emoji: &str) -> usize {
        let reacted = |index: usize, emoji: Option<&str>| {
            thread.messages[index].reactions.iter().any(|reaction| {
                reaction.actor.key() == key && emoji.is_none_or(|emoji| reaction.emoji == emoji)
            })
        };
        let Some(latest) = thread.latest_human() else {
            return thread.messages.len().saturating_sub(1);
        };
        let mut target = match self.seen.last() {
            Some(&seen) if !self.pending.is_empty() && !reacted(seen, None) => seen,
            _ => latest,
        };
        if reacted(target, Some(emoji))
            && let Some(&unhandled) = self.unhandled.last()
        {
            target = unhandled;
        }
        target
    }
}

fn human_indices(thread: &MailThreadState) -> BTreeSet<usize> {
    thread
        .messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.author.is_human())
        .map(|(index, _)| index)
        .collect()
}

fn merge_seen(
    thread: &MailThreadState,
    ids: impl IntoIterator<Item = EventId>,
    causal: &CausalIndex,
) -> Vec<EventId> {
    let mut known: BTreeMap<usize, BTreeSet<EventId>> = BTreeMap::new();
    for id in ids {
        if let Some(index) = thread
            .messages
            .iter()
            .position(|message| message.id == id || message.version_id() == &id)
        {
            known.entry(index).or_default().insert(id);
        }
    }
    let all: Vec<(usize, EventId)> = known
        .into_iter()
        .flat_map(|(index, ids)| ids.into_iter().map(move |id| (index, id)))
        .collect();
    let tips: Vec<EventId> = all
        .iter()
        .filter(|(_, id)| {
            !all.iter()
                .any(|(_, other)| other != id && causal.before(id, other))
        })
        .map(|(_, id)| id.clone())
        .collect();
    let skip = tips.len().saturating_sub(MAX_MAIL_SEEN_TIPS);
    tips.into_iter().skip(skip).collect()
}

fn add_pending(value: &mut Value, thread_id: &EventId, pending: &[EventId]) {
    if pending.is_empty() {
        return;
    }
    value["pending_human_messages"] = json!(pending);
    value["hint"] = json!(format!(
        "The human wrote again since you last read this thread: run `{token} mail read --thread {thread_id}`, then `{token} mail ack --thread {thread_id}` and answer before resolving.",
        token = cli_token()
    ));
}

fn unseen_human_message(thread_id: &EventId, pending: &[EventId]) -> AgendarError {
    let ids: Vec<&str> = pending.iter().map(EventId::as_str).collect();
    AgendarError::new(
        ErrorCode::Conflict,
        format!(
            "The human wrote in this thread since you last read it ({}); resolving would close a message you have not seen.",
            ids.join(", ")
        ),
    )
    .with_field("/thread")
    .with_detail("unseen_human_message")
    .with_hint(format!(
        "Run `{token} mail read --thread {thread_id}`, then `{token} mail ack --thread {thread_id}`, answer, and resolve again.",
        token = cli_token()
    ))
}
