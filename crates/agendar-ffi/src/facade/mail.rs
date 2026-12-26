#![forbid(unsafe_code)]

use std::io::Cursor;
use std::sync::PoisonError;

use agendar_core::model::{
    BlobExt, BlobRef, DecisionLifecycle, Domain, HandoffAction, HandoffStatus as CoreHandoffStatus,
    HostId, MAX_MAIL_ARTIFACTS, MAX_MAIL_ATTACHMENTS, MailAckSummary, MailArtifact as CoreArtifact,
    MailAttachment, MailAuthor, MailHandoffState, MailMessageState, MailTagSource,
    MailThreadBacklink as CoreBacklink, MailThreadState, MailThreadStatus as CoreStatus, NodePath,
    ProjectSlug, ProjectState, PulseEvidence, ReportKind, SessionId, Sha256,
};
use agendar_core::reduce::activity::harness_label;
use agendar_core::reduce::attention::is_active_need;
use agendar_core::service::HandoffSpec;
use agendar_core::vault::blobs::put_blob;
use agendar_core::vault::{blob_relative_path, writer_relative_path};
use agendar_core::{AgendarError, ErrorCode};

use super::demo::{TEXT_MAX_BYTES, attachment, text_of_bounded};
use super::shared::{event_id, harness_name, not_found, project_slug, step_title};
use super::write::WRITES;
use super::{
    Attachment, FfiError, HandoffHumanAction, HandoffStatus, MailAck, MailArtifact, MailHandoff,
    MailImage, MailImageUpload, MailMessage, MailReaction, MailReportOption, MailTagCount,
    MailTextBlob, MailThread, MailThreadBacklink, MailThreadStatus, MailWriteResult, NewHandoff,
    NewThreadRef, Session,
};

const MAX_MAIL_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const HTML_REPORT_MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const REPORT_TEXT_MAX_BYTES: u64 = 4 * 1024 * 1024;

fn text_blob_max_bytes(ext: BlobExt) -> u64 {
    match ext {
        BlobExt::Html => HTML_REPORT_MAX_BYTES,
        BlobExt::Md | BlobExt::Txt => REPORT_TEXT_MAX_BYTES,
        _ => TEXT_MAX_BYTES,
    }
}

impl Session {
    pub fn mail_threads(
        &self,
        project: Option<String>,
        include_resolved: bool,
    ) -> Result<Vec<MailThread>, FfiError> {
        let filter = project
            .as_deref()
            .map(|slug| project_slug("/project", slug))
            .transpose()?;
        let fresh = self.cached()?;
        let mut threads: Vec<(agendar_core::model::UtcTime, MailThread)> = Vec::new();
        for (slug, state) in &fresh.state.projects {
            if let Some(wanted) = &filter {
                if slug != wanted {
                    continue;
                }
            } else if state.summary.archived {
                continue;
            }
            for thread in state.mail.values() {
                if !include_resolved && thread.status != CoreStatus::Open {
                    continue;
                }
                threads.push((thread.updated_at, project_thread(slug, state, thread)));
            }
        }
        threads.sort_by(|left, right| (right.0, &right.1.id).cmp(&(left.0, &left.1.id)));
        Ok(threads.into_iter().map(|(_, thread)| thread).collect())
    }

    pub fn project_reports(&self, project: String) -> Result<Vec<MailReportOption>, FfiError> {
        let slug = project_slug("/project", &project)?;
        let fresh = self.cached()?;
        let state = fresh
            .state
            .projects
            .get(&slug)
            .ok_or_else(|| not_found("Project", &project))?;
        Ok(state
            .reports
            .iter()
            .map(|report| MailReportOption {
                id: report.id.as_str().to_owned(),
                title: report.title.clone(),
                summary: report.summary.clone(),
                kind: report.kind.map(report_kind_str),
                domain: report.domain.map(domain_str),
                assets: report
                    .assets
                    .iter()
                    .map(|asset| super::ReportAsset {
                        name: asset.name.clone(),
                        file: attachment(&slug, &asset.blob),
                        poster: asset
                            .poster
                            .as_ref()
                            .map(|poster| attachment(&slug, poster)),
                        caption: asset.caption.clone(),
                        duration_ms: asset.duration_ms,
                    })
                    .collect(),
            })
            .collect())
    }

    pub fn mail_text_blob(
        &self,
        project: String,
        file: Attachment,
    ) -> Result<MailTextBlob, FfiError> {
        let slug = project_slug("/project", &project)?;
        let blob = blob_from_attachment(&slug, &file)?;
        let max_bytes = text_blob_max_bytes(blob.ext);
        let (state, text) = text_of_bounded(self.service.vault(), &slug, &blob, max_bytes);
        Ok(MailTextBlob { state, text })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_post(
        &self,
        project: String,
        thread_id: Option<String>,
        node: Option<String>,
        body: String,
        images: Vec<MailImageUpload>,
        report_ids: Vec<String>,
        ask_ids: Vec<String>,
    ) -> Result<MailWriteResult, FfiError> {
        self.mail_post_with_links(
            project,
            thread_id,
            node,
            body,
            images,
            report_ids,
            ask_ids,
            Vec::new(),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn mail_post_with_links(
        &self,
        project: String,
        thread_id: Option<String>,
        node: Option<String>,
        body: String,
        images: Vec<MailImageUpload>,
        report_ids: Vec<String>,
        ask_ids: Vec<String>,
        thread_refs: Vec<NewThreadRef>,
        handoff: Option<NewHandoff>,
    ) -> Result<MailWriteResult, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = thread_id
            .as_deref()
            .map(|id| event_id("/thread_id", id))
            .transpose()?;
        let step = node
            .as_deref()
            .map(|value| {
                NodePath::parse(value).map_err(|error| FfiError::from(error.with_field("/node")))
            })
            .transpose()?;
        if images.len() > MAX_MAIL_ATTACHMENTS {
            return Err(AgendarError::validation_at(
                "/images",
                "length",
                format!("A message carries at most {MAX_MAIL_ATTACHMENTS} images."),
            )
            .into());
        }
        if report_ids.len() + ask_ids.len() + thread_refs.len() + usize::from(handoff.is_some())
            > MAX_MAIL_ARTIFACTS
        {
            return Err(AgendarError::validation_at(
                "/report_ids",
                "length",
                format!("A message carries at most {MAX_MAIL_ARTIFACTS} artifacts."),
            )
            .into());
        }
        let parsed_reports: Vec<_> = report_ids
            .iter()
            .enumerate()
            .map(|(i, id)| event_id(&format!("/report_ids/{i}"), id))
            .collect::<Result<_, _>>()?;
        let parsed_asks: Vec<_> = ask_ids
            .iter()
            .enumerate()
            .map(|(i, id)| event_id(&format!("/ask_ids/{i}"), id))
            .collect::<Result<_, _>>()?;
        let refs: Vec<String> = thread_refs
            .iter()
            .enumerate()
            .map(|(i, link)| {
                let slug = project_slug(&format!("/thread_refs/{i}/project"), &link.project)?;
                let id = event_id(&format!("/thread_refs/{i}/thread_id"), &link.thread_id)?;
                Ok(format!("{slug}/{id}"))
            })
            .collect::<Result<_, FfiError>>()?;
        let spec = handoff.map(handoff_spec).transpose()?;

        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let attachments = self.store_mail_images(&slug, &images)?;
        let mut artifacts = Vec::with_capacity(parsed_reports.len() + parsed_asks.len());
        for report_id in &parsed_reports {
            artifacts.push(self.service.resolve_report_artifact(&slug, report_id)?);
        }
        for ask_id in &parsed_asks {
            artifacts.push(self.service.resolve_decision_artifact(&slug, ask_id)?);
        }
        artifacts.extend(self.service.resolve_thread_refs(&slug, &refs)?);
        if let Some(spec) = spec {
            artifacts.push(
                self.service
                    .handoff_artifact(&slug, thread.as_ref(), spec)?,
            );
        }
        let write = self.service.mail_post_human(
            &slug,
            thread.as_ref(),
            None,
            step,
            None,
            body,
            attachments,
            artifacts,
        )?;
        self.write_result(&slug, &write)
    }

    pub(super) fn write_result(
        &self,
        slug: &ProjectSlug,
        write: &agendar_core::service::MailWrite,
    ) -> Result<MailWriteResult, FfiError> {
        let writer_file = writer_relative_path(
            slug,
            &agendar_core::model::WriterId::new(
                self.service.host().clone(),
                agendar_core::model::WriterRole::Operator,
            ),
            1,
        )?;
        Ok(MailWriteResult {
            thread_id: write.thread_id.as_str().to_owned(),
            message_id: write.message_id.as_str().to_owned(),
            writer_file,
        })
    }

    pub fn mail_handoff_action(
        &self,
        project: String,
        handoff_id: String,
        action: HandoffHumanAction,
        note: Option<String>,
        max_hops: Option<u8>,
    ) -> Result<Option<String>, FfiError> {
        let slug = project_slug("/project", &project)?;
        let handoff = event_id("/handoff_id", &handoff_id)?;
        let action = match action {
            HandoffHumanAction::Approve => HandoffAction::Approve,
            HandoffHumanAction::Decline => HandoffAction::Decline,
            HandoffHumanAction::Stop => HandoffAction::Stop,
        };
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let id = self
            .service
            .mail_handoff_human(&slug, &handoff, action, note, max_hops)?;
        Ok(id.map(|id| id.as_str().to_owned()))
    }

    pub fn mail_react(
        &self,
        project: String,
        thread_id: String,
        message_id: String,
        emoji: String,
        remove: bool,
    ) -> Result<String, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = event_id("/thread_id", &thread_id)?;
        let message = event_id("/message_id", &message_id)?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let id = self
            .service
            .mail_react_human(&slug, &thread, &message, emoji, remove)?;
        Ok(id.as_str().to_owned())
    }

    pub fn mail_set_status(
        &self,
        project: String,
        thread_id: String,
        status: MailThreadStatus,
    ) -> Result<String, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = event_id("/thread_id", &thread_id)?;
        let core_status = match status {
            MailThreadStatus::Open => CoreStatus::Open,
            MailThreadStatus::Resolved => CoreStatus::Resolved,
        };
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let id = self
            .service
            .mail_set_status_human(&slug, &thread, core_status, None)?;
        Ok(id.as_str().to_owned())
    }

    pub fn mail_mark_read(
        &self,
        project: String,
        thread_id: String,
        read_up_to: Option<String>,
    ) -> Result<Option<String>, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = event_id("/thread_id", &thread_id)?;
        let up_to = read_up_to
            .as_deref()
            .map(|id| event_id("/read_up_to", id))
            .transpose()?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let id = self
            .service
            .mail_mark_read_human(&slug, &thread, up_to.as_ref())?;
        Ok(id.map(|id| id.as_str().to_owned()))
    }

    pub fn mail_tags(&self, project: String) -> Result<Vec<MailTagCount>, FfiError> {
        let slug = project_slug("/project", &project)?;
        let vocab = self.service.mail_tags(&slug, false)?;
        Ok(vocab
            .tags
            .into_iter()
            .map(|tag| MailTagCount {
                tag: tag.tag,
                threads: tag.threads,
                open_threads: tag.open_threads,
                last_used_at: tag.last_used_at.to_string(),
            })
            .collect())
    }

    pub fn mail_set_tags(
        &self,
        project: String,
        thread_id: String,
        tags: Vec<String>,
    ) -> Result<Option<String>, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = event_id("/thread_id", &thread_id)?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let id = self.service.mail_tag_human(&slug, &thread, tags)?;
        Ok(id.map(|id| id.as_str().to_owned()))
    }

    fn store_mail_images(
        &self,
        project: &ProjectSlug,
        uploads: &[MailImageUpload],
    ) -> Result<Vec<MailAttachment>, FfiError> {
        let mut stored = Vec::with_capacity(uploads.len());
        for (index, upload) in uploads.iter().enumerate() {
            let ext = match upload.ext.to_ascii_lowercase().as_str() {
                "png" => BlobExt::Png,
                "jpg" | "jpeg" => BlobExt::Jpg,
                "webp" => BlobExt::Webp,
                "gif" => BlobExt::Gif,
                _ => {
                    return Err(AgendarError::new(
                        ErrorCode::Validation,
                        "An image is png, jpg or webp.",
                    )
                    .with_field(format!("/images/{index}/ext"))
                    .into());
                }
            };
            if upload.data.is_empty() || upload.data.len() > MAX_MAIL_IMAGE_BYTES {
                return Err(AgendarError::validation_at(
                    format!("/images/{index}/data"),
                    "length",
                    "An image must be 1 byte to 10 MiB.",
                )
                .into());
            }
            if !magic_matches(&upload.data, ext) {
                return Err(AgendarError::new(
                    ErrorCode::Validation,
                    format!("The image bytes do not match {}.", ext.as_str()),
                )
                .with_field(format!("/images/{index}/data"))
                .into());
            }
            let blob = put_blob(
                self.service.vault(),
                self.service.local(),
                project,
                self.service.host(),
                ext,
                &mut Cursor::new(&upload.data),
            )?;
            stored.push(MailAttachment {
                blob,
                caption: upload
                    .caption
                    .as_deref()
                    .map(str::trim)
                    .filter(|caption| !caption.is_empty())
                    .map(str::to_owned),
            });
        }
        Ok(stored)
    }
}

fn magic_matches(bytes: &[u8], ext: BlobExt) -> bool {
    match ext {
        BlobExt::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        BlobExt::Jpg => bytes.starts_with(b"\xff\xd8\xff"),
        BlobExt::Webp => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        BlobExt::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        _ => false,
    }
}

pub(super) fn blob_from_attachment(
    project: &ProjectSlug,
    file: &Attachment,
) -> Result<BlobRef, FfiError> {
    let ext = match file.ext.as_str() {
        "txt" => BlobExt::Txt,
        "md" => BlobExt::Md,
        "html" => BlobExt::Html,
        "png" => BlobExt::Png,
        "jpg" => BlobExt::Jpg,
        "webp" => BlobExt::Webp,
        "gif" => BlobExt::Gif,
        "mp4" => BlobExt::Mp4,
        "webm" => BlobExt::Webm,
        "svg" => BlobExt::Svg,
        _ => {
            return Err(AgendarError::new(
                ErrorCode::Validation,
                format!("Unsupported blob extension {:?}.", file.ext),
            )
            .into());
        }
    };
    let sha256 = Sha256::parse(&file.sha256)?;
    let prefix = format!("projects/{}/", project.as_str());
    let rest = file.path.strip_prefix(&prefix).ok_or_else(|| {
        AgendarError::new(
            ErrorCode::Validation,
            "Attachment path does not match project.",
        )
    })?;
    let host_part = rest.split('/').next().ok_or_else(|| {
        AgendarError::new(ErrorCode::Validation, "Attachment path is missing host.")
    })?;
    let host = HostId::parse(host_part)?;
    let expected = blob_relative_path(project, &host, &sha256, ext);
    if file.path != expected {
        return Err(
            AgendarError::new(ErrorCode::Validation, "Attachment path is not canonical.").into(),
        );
    }
    Ok(BlobRef {
        host,
        sha256,
        ext,
        bytes: file.bytes,
    })
}

fn project_thread(
    slug: &ProjectSlug,
    state: &ProjectState,
    thread: &MailThreadState,
) -> MailThread {
    MailThread {
        id: thread.id.as_str().to_owned(),
        project: slug.as_str().to_owned(),
        project_title: state.summary.title.clone(),
        subject: thread.subject.clone(),
        node: thread.node.as_ref().map(|node| node.as_str().to_owned()),
        step_title: thread.node.as_ref().map(|node| step_title(state, node)),
        archived: thread.archived,
        status: match thread.status {
            CoreStatus::Open => MailThreadStatus::Open,
            CoreStatus::Resolved => MailThreadStatus::Resolved,
        },
        created_at: thread.created_at.to_string(),
        updated_at: thread.updated_at.to_string(),
        messages: thread
            .messages
            .iter()
            .map(|message| project_message(slug, state, thread, message))
            .collect(),
        needs_agent_ack: thread.needs_agent_ack,
        needs_human_read: thread.needs_human_read,
        human_read_up_to: thread
            .human_read_up_to
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        first_unread_message_id: thread
            .first_unread_message_id
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        acked_by: thread
            .acked_by
            .iter()
            .map(|ack| MailAck {
                emoji: ack.emoji.clone(),
                agent_label: ack.agent_label.clone(),
                session: ack.session.as_str().to_owned(),
                at: ack.at.to_string(),
            })
            .collect(),
        tags: thread.tags.clone(),
        tags_by: thread.tags_by.map(tag_source_str),
        referenced_by: thread.referenced_by.iter().map(to_ffi_backlink).collect(),
        incoming_handoffs: thread
            .incoming_handoffs
            .iter()
            .map(to_ffi_handoff)
            .collect(),
        outgoing_handoffs: thread
            .outgoing_handoffs
            .iter()
            .map(to_ffi_handoff)
            .collect(),
        needs_peer_handoff: thread.needs_peer_handoff,
        has_pending_handoff_approval: thread.has_pending_handoff_approval,
    }
}

fn handoff_spec(handoff: NewHandoff) -> Result<HandoffSpec, FfiError> {
    let optional_slug = |value: &str| -> Result<Option<ProjectSlug>, FfiError> {
        let value = value.trim();
        (!value.is_empty())
            .then(|| project_slug("/handoff/to_project", value))
            .transpose()
    };
    let to_thread = handoff.to_thread.trim();
    Ok(HandoffSpec {
        to_project: optional_slug(&handoff.to_project)?,
        to_thread: (!to_thread.is_empty())
            .then(|| event_id("/handoff/to_thread", to_thread))
            .transpose()?,
        in_reply_to: handoff
            .in_reply_to
            .as_deref()
            .map(|id| event_id("/handoff/in_reply_to", id))
            .transpose()?,
        max_hops: handoff.max_hops,
        target_session: handoff
            .target_session
            .as_deref()
            .map(|id| {
                SessionId::parse(id)
                    .map_err(|error| FfiError::from(error.with_field("/handoff/target_session")))
            })
            .transpose()?,
    })
}

fn to_ffi_status(status: CoreStatus) -> MailThreadStatus {
    match status {
        CoreStatus::Open => MailThreadStatus::Open,
        CoreStatus::Resolved => MailThreadStatus::Resolved,
    }
}

pub(super) fn to_ffi_handoff_status(status: CoreHandoffStatus) -> HandoffStatus {
    match status {
        CoreHandoffStatus::PendingApproval => HandoffStatus::PendingApproval,
        CoreHandoffStatus::Waiting => HandoffStatus::Waiting,
        CoreHandoffStatus::Accepted => HandoffStatus::Accepted,
        CoreHandoffStatus::Completed => HandoffStatus::Completed,
        CoreHandoffStatus::Declined => HandoffStatus::Declined,
        CoreHandoffStatus::Stopped => HandoffStatus::Stopped,
        CoreHandoffStatus::BudgetExhausted => HandoffStatus::BudgetExhausted,
    }
}

fn to_ffi_ack(ack: &MailAckSummary) -> MailAck {
    MailAck {
        emoji: ack.emoji.clone(),
        agent_label: ack.agent_label.clone(),
        session: ack.session.as_str().to_owned(),
        at: ack.at.to_string(),
    }
}

fn to_ffi_backlink(link: &CoreBacklink) -> MailThreadBacklink {
    MailThreadBacklink {
        project: link.project.as_str().to_owned(),
        project_title: link.project_title.clone(),
        thread_id: link.thread_id.as_str().to_owned(),
        message_id: link.message_id.as_str().to_owned(),
        title: link.title.clone(),
        status: to_ffi_status(link.status),
        created_at: link.created_at.to_string(),
        by_owner: link.by_human,
    }
}

fn to_ffi_handoff(handoff: &MailHandoffState) -> MailHandoff {
    MailHandoff {
        id: handoff.id.as_str().to_owned(),
        chain_id: handoff.chain_id.as_str().to_owned(),
        hop: handoff.hop,
        max_hops: handoff.max_hops,
        from_project: handoff.from_project.as_str().to_owned(),
        from_project_title: handoff.from_project_title.clone(),
        from_thread: handoff.from_thread.as_str().to_owned(),
        from_thread_title: handoff.from_thread_title.clone(),
        to_project: handoff.to_project.as_str().to_owned(),
        to_project_title: handoff.to_project_title.clone(),
        to_thread: handoff.to_thread.as_str().to_owned(),
        to_thread_title: handoff.to_thread_title.clone(),
        in_reply_to: handoff
            .in_reply_to
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        from_owner: handoff.from_human,
        author_label: handoff.author_label.clone(),
        from_session: handoff
            .from_session
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        target_session: handoff
            .target_session
            .as_ref()
            .map(|id| id.as_str().to_owned()),
        summary: handoff.summary.clone(),
        created_at: handoff.created_at.to_string(),
        status: to_ffi_handoff_status(handoff.status),
        acked_by: handoff.acked_by.as_ref().map(to_ffi_ack),
        updated_at: handoff.updated_at.to_string(),
        note: handoff.note.clone(),
    }
}

fn tag_source_str(source: MailTagSource) -> String {
    match source {
        MailTagSource::Human => "human".to_owned(),
        MailTagSource::Agent => "agent".to_owned(),
    }
}

fn project_message(
    slug: &ProjectSlug,
    state: &ProjectState,
    thread: &MailThreadState,
    message: &MailMessageState,
) -> MailMessage {
    let (by_owner, author_label, harness) = author_fields(&message.author);
    MailMessage {
        id: message.id.as_str().to_owned(),
        by_owner,
        author_label,
        harness,
        body: message.body.clone(),
        attachments: message
            .attachments
            .iter()
            .map(|item| MailImage {
                file: attachment(slug, &item.blob),
                caption: item.caption.clone(),
            })
            .collect(),
        artifacts: message
            .artifacts
            .iter()
            .map(|item| project_artifact(slug, state, thread, &message.id, item))
            .collect(),
        created_at: message.created_at.to_string(),
        edited_at: message.edited_at.map(|at| at.to_string()),
        reactions: message
            .reactions
            .iter()
            .map(|reaction| {
                let (by_owner, actor_label, _) = author_fields(&reaction.actor);
                MailReaction {
                    emoji: reaction.emoji.clone(),
                    by_owner,
                    actor_label,
                    at: reaction.at.to_string(),
                }
            })
            .collect(),
    }
}

fn project_artifact(
    slug: &ProjectSlug,
    state: &ProjectState,
    thread: &MailThreadState,
    message_id: &agendar_core::model::EventId,
    artifact: &CoreArtifact,
) -> MailArtifact {
    match artifact {
        CoreArtifact::File { name, blob } => MailArtifact::File {
            name: name.clone(),
            file: attachment(slug, blob),
        },
        CoreArtifact::Report {
            report_id,
            title,
            summary,
            report_kind,
            domain,
            blob,
            assets,
        } => MailArtifact::Report {
            report_id: report_id.as_ref().map(|id| id.as_str().to_owned()),
            title: title.clone(),
            summary: summary.clone(),
            report_kind: report_kind.map(report_kind_str),
            domain: domain.map(domain_str),
            file: attachment(slug, blob),
            assets: assets
                .iter()
                .map(|asset| super::ReportAsset {
                    name: asset.name.clone(),
                    file: attachment(slug, &asset.blob),
                    poster: asset.poster.as_ref().map(|poster| attachment(slug, poster)),
                    caption: asset.caption.clone(),
                    duration_ms: asset.duration_ms,
                })
                .collect(),
        },
        CoreArtifact::Video {
            blob,
            poster,
            caption,
            duration_ms,
        } => MailArtifact::Video {
            file: attachment(slug, blob),
            poster: poster.as_ref().map(|poster| attachment(slug, poster)),
            caption: caption.clone(),
            duration_ms: *duration_ms,
        },
        CoreArtifact::Diff {
            title,
            blob,
            files,
            added,
            removed,
        } => MailArtifact::Diff {
            title: title.clone(),
            file: attachment(slug, blob),
            files: *files,
            added: *added,
            removed: *removed,
        },
        CoreArtifact::Evidence { item } => match item {
            PulseEvidence::Check {
                label,
                passed,
                summary,
            } => MailArtifact::Check {
                label: label.clone(),
                passed: *passed,
                summary: summary.clone(),
            },
            PulseEvidence::Ref {
                ref_kind,
                value,
                label,
            } => MailArtifact::Ref {
                ref_kind: ref_kind.clone(),
                value: value.clone(),
                label: label.clone(),
            },
            PulseEvidence::Snippet { title, text } => MailArtifact::Snippet {
                title: title.clone(),
                text: text.clone(),
            },
            PulseEvidence::Image { blob, alt } => MailArtifact::EvidenceImage {
                file: attachment(slug, blob),
                alt: alt.clone(),
            },
        },
        CoreArtifact::Decision { ask_id, question } => {
            let decision = state.decisions.get(ask_id);
            let need_id = state
                .needs_you
                .iter()
                .find(|need| {
                    is_active_need(need)
                        && (need.source == *ask_id
                            || state
                                .receipts
                                .get(&need.source)
                                .is_some_and(|receipt| receipt.ask == *ask_id))
                })
                .map(|need| need.id.clone());
            let receipt = decision
                .and_then(|d| d.effective_receipt.as_ref())
                .and_then(|id| state.receipts.get(id));
            let is_open = need_id.is_some()
                || decision.is_some_and(|d| d.lifecycle == DecisionLifecycle::Open);
            MailArtifact::Decision {
                ask_id: ask_id.as_str().to_owned(),
                question: decision
                    .map(|d| d.card.question.clone())
                    .unwrap_or_else(|| question.clone()),
                is_open,
                need_id,
                chose_label: receipt.map(|r| r.chose.label.clone()),
            }
        }
        CoreArtifact::Annotations {
            doc,
            report_id,
            items,
        } => MailArtifact::Annotations {
            doc: attachment(slug, doc),
            report_id: report_id.as_ref().map(|id| id.as_str().to_owned()),
            items: items
                .iter()
                .map(super::annotations::to_ffi_annotation)
                .collect(),
        },
        CoreArtifact::AnnotationReplies { to, items } => MailArtifact::AnnotationReplies {
            to: to.as_str().to_owned(),
            items: items
                .iter()
                .map(|item| super::AnnotationReplyItem {
                    n: item.n,
                    state: super::annotations::to_ffi_state(item.state),
                    text: item.text.clone(),
                })
                .collect(),
        },
        CoreArtifact::ThreadRef {
            project,
            thread_id,
            title,
        } => MailArtifact::ThreadRef {
            project: project.as_str().to_owned(),
            thread_id: thread_id.as_str().to_owned(),
            title: title.clone(),
        },
        CoreArtifact::Handoff {
            to_project,
            to_thread,
            max_hops,
            ..
        } => {
            let projected = thread
                .outgoing_handoffs
                .iter()
                .find(|handoff| &handoff.id == message_id);
            MailArtifact::Handoff {
                handoff_id: message_id.as_str().to_owned(),
                chain_id: projected.map_or_else(
                    || message_id.as_str().to_owned(),
                    |handoff| handoff.chain_id.as_str().to_owned(),
                ),
                to_project: to_project.as_str().to_owned(),
                to_project_title: projected.map_or_else(
                    || to_project.as_str().to_owned(),
                    |handoff| handoff.to_project_title.clone(),
                ),
                to_thread: to_thread.as_str().to_owned(),
                to_thread_title: projected.map_or_else(
                    || to_thread.as_str().to_owned(),
                    |handoff| handoff.to_thread_title.clone(),
                ),
                hop: projected.map_or(1, |handoff| handoff.hop),
                max_hops: projected.map_or_else(
                    || max_hops.unwrap_or(agendar_core::model::DEFAULT_HANDOFF_MAX_HOPS),
                    |handoff| handoff.max_hops,
                ),
                status: projected.map_or(HandoffStatus::PendingApproval, |handoff| {
                    to_ffi_handoff_status(handoff.status)
                }),
            }
        }
    }
}

fn author_fields(author: &MailAuthor) -> (bool, String, Option<String>) {
    match author {
        MailAuthor::Human => (true, "You".to_owned(), None),
        MailAuthor::Agent { agent } => (
            false,
            harness_label(agent.harness).to_owned(),
            Some(harness_name(agent.harness).to_owned()),
        ),
    }
}

pub(super) fn report_kind_str(kind: ReportKind) -> String {
    match kind {
        ReportKind::Proposal => "proposal".to_owned(),
        ReportKind::Finding => "finding".to_owned(),
    }
}

pub(super) fn domain_str(domain: Domain) -> String {
    match domain {
        Domain::Arch => "arch".to_owned(),
        Domain::Code => "code".to_owned(),
        Domain::Ux => "ux".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_get_their_own_caps_and_other_blobs_keep_the_demo_cap() {
        assert_eq!(text_blob_max_bytes(BlobExt::Html), HTML_REPORT_MAX_BYTES);
        assert_eq!(text_blob_max_bytes(BlobExt::Md), REPORT_TEXT_MAX_BYTES);
        assert_eq!(text_blob_max_bytes(BlobExt::Txt), REPORT_TEXT_MAX_BYTES);
        for ext in [
            BlobExt::Png,
            BlobExt::Jpg,
            BlobExt::Webp,
            BlobExt::Mp4,
            BlobExt::Webm,
            BlobExt::Svg,
        ] {
            assert_eq!(text_blob_max_bytes(ext), TEXT_MAX_BYTES);
        }
        const { assert!(HTML_REPORT_MAX_BYTES > REPORT_TEXT_MAX_BYTES) };
        const { assert!(REPORT_TEXT_MAX_BYTES > TEXT_MAX_BYTES) };
    }
}
