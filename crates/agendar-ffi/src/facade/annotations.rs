#![forbid(unsafe_code)]

use std::sync::PoisonError;

use agendar_core::model::{
    AnnotationState as CoreState, AnnotationStatus as CoreStatus, MailArtifact as CoreArtifact,
    ReportAnnotation as CoreAnnotation, SessionId, Sha256, TextQuoteAnchor as CoreAnchor,
    report_annotations,
};
use agendar_core::reduce::activity::harness_label;

use super::demo::attachment;
use super::mail::blob_from_attachment;
use super::shared::{event_id, harness_name, not_found, project_slug};
use super::write::WRITES;
use super::{
    AnnotationBatchView, AnnotationItemView, AnnotationReplyView, AnnotationState,
    AnnotationStatus, Attachment, FfiError, MailWriteResult, ReportAnnotation,
    ReportAnnotationsView, Session, TextQuoteAnchor,
};

impl Session {
    #[allow(clippy::too_many_arguments)]
    pub fn mail_post_annotations(
        &self,
        project: String,
        thread_id: Option<String>,
        subject: Option<String>,
        body: String,
        doc: Attachment,
        report_id: Option<String>,
        target_session: Option<String>,
        report_ids: Vec<String>,
        items: Vec<ReportAnnotation>,
    ) -> Result<MailWriteResult, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = thread_id
            .as_deref()
            .map(|id| event_id("/thread_id", id))
            .transpose()?;
        let doc = blob_from_attachment(&slug, &doc)?;
        let report_id = report_id
            .as_deref()
            .map(|id| event_id("/report_id", id))
            .transpose()?;
        let target_session = target_session
            .as_deref()
            .map(|session| {
                SessionId::parse(session)
                    .map_err(|error| FfiError::from(error.with_field("/target_session")))
            })
            .transpose()?;
        let reports = report_ids
            .iter()
            .enumerate()
            .map(|(index, id)| event_id(&format!("/report_ids/{index}"), id))
            .collect::<Result<Vec<_>, _>>()?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let mut artifacts = Vec::with_capacity(reports.len() + 1);
        for id in &reports {
            artifacts.push(self.service.resolve_report_artifact(&slug, id)?);
        }
        artifacts.push(CoreArtifact::Annotations {
            doc,
            report_id,
            items: items.into_iter().map(to_core_annotation).collect(),
        });
        let write = self.service.mail_post_human(
            &slug,
            thread.as_ref(),
            subject,
            None,
            target_session,
            body,
            Vec::new(),
            artifacts,
        )?;
        self.write_result(&slug, &write)
    }

    pub fn report_annotations(
        &self,
        project: String,
        doc_sha256: String,
    ) -> Result<ReportAnnotationsView, FfiError> {
        let slug = project_slug("/project", &project)?;
        let sha = Sha256::parse(&doc_sha256)
            .map_err(|error| FfiError::from(error.with_field("/doc_sha256")))?;
        let fresh = self.cached()?;
        let state = fresh
            .state
            .projects
            .get(&slug)
            .ok_or_else(|| not_found("Project", &project))?;
        let view = report_annotations(state.mail.values(), &sha);
        Ok(ReportAnnotationsView {
            doc_sha256: view.doc_sha256.as_str().to_owned(),
            open_count: u32::try_from(view.open_count()).unwrap_or(u32::MAX),
            batches: view
                .batches
                .into_iter()
                .map(|batch| AnnotationBatchView {
                    message_id: batch.message_id.as_str().to_owned(),
                    thread_id: batch.thread_id.as_str().to_owned(),
                    created_at: batch.created_at.to_string(),
                    author_role: batch.author_role,
                    report_id: batch.report_id.map(|id| id.as_str().to_owned()),
                    doc: attachment(&slug, &batch.doc),
                    items: batch
                        .items
                        .into_iter()
                        .map(|item| AnnotationItemView {
                            n: item.n,
                            anchor: to_ffi_anchor(&item.anchor),
                            text: item.text,
                            status: to_ffi_status(item.status),
                            reply: item.reply.map(|reply| AnnotationReplyView {
                                message_id: reply.message_id.as_str().to_owned(),
                                state: to_ffi_state(reply.state),
                                text: reply.text,
                                created_at: reply.created_at.to_string(),
                                agent_label: harness_label(reply.agent.harness).to_owned(),
                                harness: Some(harness_name(reply.agent.harness)),
                                session: reply.agent.session.as_str().to_owned(),
                            }),
                        })
                        .collect(),
                })
                .collect(),
        })
    }
}

pub(super) fn to_ffi_annotation(annotation: &CoreAnnotation) -> ReportAnnotation {
    ReportAnnotation {
        anchor: to_ffi_anchor(&annotation.anchor),
        text: annotation.text.clone(),
    }
}

pub(super) const fn to_ffi_state(state: CoreState) -> AnnotationState {
    match state {
        CoreState::Addressed => AnnotationState::Addressed,
        CoreState::Declined => AnnotationState::Declined,
        CoreState::Question => AnnotationState::Question,
    }
}

const fn to_ffi_status(status: CoreStatus) -> AnnotationStatus {
    match status {
        CoreStatus::Open => AnnotationStatus::Open,
        CoreStatus::Addressed => AnnotationStatus::Addressed,
        CoreStatus::Declined => AnnotationStatus::Declined,
        CoreStatus::Question => AnnotationStatus::Question,
    }
}

fn to_ffi_anchor(anchor: &CoreAnchor) -> TextQuoteAnchor {
    TextQuoteAnchor {
        block: anchor.block.clone(),
        line: anchor.line,
        quote: anchor.quote.clone(),
        prefix: anchor.prefix.clone(),
        suffix: anchor.suffix.clone(),
        section: anchor.section.clone(),
    }
}

fn to_core_annotation(annotation: ReportAnnotation) -> CoreAnnotation {
    let ReportAnnotation { anchor, text } = annotation;
    CoreAnnotation {
        anchor: CoreAnchor {
            block: anchor.block,
            line: anchor.line,
            quote: anchor.quote,
            prefix: anchor.prefix,
            suffix: anchor.suffix,
            section: anchor.section,
        },
        text,
    }
}
