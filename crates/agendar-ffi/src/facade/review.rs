#![forbid(unsafe_code)]

use std::sync::PoisonError;

use agendar_core::anchors::{AnchorDenial, AnchorError, resolve_comments};
use agendar_core::guard::{ReviewDenial, check_review};
use agendar_core::model::{
    DiffSide, MAX_REVIEW_COMMENTS, ReviewAnchor, ReviewComment, ReviewVerdict,
    validate_review_comment,
};
use agendar_core::vault::{Clock, SystemClock};
use agendar_core::{AgendarError, ErrorCode};

use super::activity::review_state;
use super::shared::{event_id, revision};
use super::write::{WRITES, find_event, next_need};
use super::{
    CommentPlace, FfiError, NewComment, RefusalCode, ReviewReceipt, SendBackDetail, Session,
    Verdict,
};

impl Session {
    pub fn review(
        &self,
        delivery_id: String,
        expected_revision: String,
        verdict: Verdict,
    ) -> Result<ReviewReceipt, FfiError> {
        let id = event_id("/delivery_id", &delivery_id)?;
        let expected = revision(&expected_revision)?;
        let (verdict, reason, mut comments) = match verdict {
            Verdict::Accept => (ReviewVerdict::Accept, None, Vec::new()),
            Verdict::SendBack { reason, comments } => {
                let reason = reason
                    .map(|reason| reason.trim().to_owned())
                    .filter(|reason| !reason.is_empty());
                let comments = new_comments(comments)?;
                if reason.is_none() && comments.is_empty() {
                    return Err(send_back_refused(
                        SendBackDetail::SendBackRequiresReason,
                        None,
                        "Say what to change, or comment on a demo, before sending a delivery back.",
                    ));
                }
                (ReviewVerdict::SendBack, reason, comments)
            }
        };
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = self.write_refresh()?;
        let checked = check_review(&fresh.state, &id, &expected).map_err(denied)?;
        self.refuse_while_waiting(&fresh, checked.slug, None)?;
        resolve_comments(
            self.service.vault(),
            checked.slug,
            &checked.delivery.demos,
            &mut comments,
        )
        .map_err(misplaced)?;
        let sends_back = verdict == ReviewVerdict::SendBack;
        let (review, _) = self
            .service
            .review_delivery_events(
                checked.slug,
                &checked.delivery.node,
                &id,
                verdict,
                reason,
                None,
                comments,
                checked.causes,
            )
            .map_err(|error| unwritten(sends_back, error))?;
        let after = self.service.refresh(SystemClock.now(), false)?;
        let delivery = after
            .state
            .projects
            .get(&review.project)
            .and_then(|project| project.deliveries.get(&id))
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::Index,
                    "The reviewed delivery is not in the index.",
                )
            })?;
        let written = find_event(&after, &review.id).unwrap_or(&review);
        Ok(ReviewReceipt {
            review_id: review.id.as_str().to_owned(),
            delivery_id,
            project: review.project.as_str().to_owned(),
            review: review_state(delivery.review),
            written_at: written.ts.to_string(),
            writer_file: self.writer_file(&after, written)?,
            next_need_id: next_need(&after, &id),
        })
    }
}

fn denied(denial: ReviewDenial) -> FfiError {
    let (code, message) = match denial {
        ReviewDenial::NotFound => (
            RefusalCode::NotSynced,
            "This device has not read this delivery yet. Try again when the Vault has synced.",
        ),
        ReviewDenial::Changed => (
            RefusalCode::StaleRevision,
            "This delivery changed after you opened it. Read it again before reviewing.",
        ),
        ReviewDenial::Superseded => (
            RefusalCode::StaleRevision,
            "A newer delivery replaced this one. Review the current delivery.",
        ),
        ReviewDenial::ReceiptNotCurrent => (
            RefusalCode::StaleRevision,
            "The answer this delivery was made for is no longer the current one.",
        ),
    };
    FfiError::refused(code, message)
}

fn send_back_refused(detail: SendBackDetail, comment: Option<usize>, sentence: &str) -> FfiError {
    FfiError::SendBackRefused {
        detail,
        comment: comment.map(number),
        message: format!("{sentence} [{}]", detail.as_str()),
    }
}

fn number(index: usize) -> u32 {
    u32::try_from(index + 1).unwrap_or(u32::MAX)
}

fn comment_refused(index: usize, detail: SendBackDetail, sentence: &str) -> FfiError {
    send_back_refused(
        detail,
        Some(index),
        &format!("Comment {}: {sentence}", index + 1),
    )
}

fn unwritten(sends_back: bool, error: AgendarError) -> FfiError {
    let about_reason = sends_back
        && error.code() == ErrorCode::Validation
        && error
            .field()
            .is_some_and(|field| field.ends_with("/reason"));
    match SendBackDetail::of(&error) {
        Some(detail) if about_reason => send_back_refused(detail, None, error.message()),
        _ => error.into(),
    }
}

fn new_comments(comments: Vec<NewComment>) -> Result<Vec<ReviewComment>, FfiError> {
    if comments.len() > MAX_REVIEW_COMMENTS {
        return Err(send_back_refused(
            SendBackDetail::TooManyComments,
            None,
            &format!("A review carries at most {MAX_REVIEW_COMMENTS} comments."),
        ));
    }
    comments
        .into_iter()
        .enumerate()
        .map(|(index, comment)| {
            let anchor = match comment.place {
                CommentPlace::DiffLine {
                    demo,
                    file,
                    old_side,
                    line,
                    ..
                } => ReviewAnchor::DiffLine {
                    demo,
                    file,
                    side: if old_side {
                        DiffSide::Old
                    } else {
                        DiffSide::New
                    },
                    line,
                    quote: String::new(),
                },
                CommentPlace::TranscriptLine { demo, line, .. } => ReviewAnchor::TranscriptLine {
                    demo,
                    line,
                    quote: String::new(),
                },
                CommentPlace::Region { demo, x, y, w, h } => {
                    ReviewAnchor::Region { demo, x, y, w, h }
                }
            };
            let comment = ReviewComment {
                anchor,
                text: comment.text,
            };
            validate_review_comment(&comment, &format!("/comments/{index}")).map_err(|error| {
                match SendBackDetail::of(&error) {
                    Some(detail) => comment_refused(index, detail, error.message()),
                    None => error.into(),
                }
            })?;
            Ok(comment)
        })
        .collect()
}

fn misplaced(error: AnchorError) -> FfiError {
    let index = error.index;
    let detail = match &error.denial {
        AnchorDenial::NoDemo => SendBackDetail::NoSuchDemo,
        AnchorDenial::KindMismatch => SendBackDetail::AnchorKindMismatch,
        AnchorDenial::LineNotInDiff => SendBackDetail::LineNotInDiff,
        AnchorDenial::LineNotInTranscript => SendBackDetail::LineNotInTranscript,
        AnchorDenial::NotText => SendBackDetail::DemoNotText,
        AnchorDenial::Blob(blob) if blob.code() == ErrorCode::NotFound => {
            return FfiError::SendBackRefused {
                detail: SendBackDetail::DemoNotOnDevice,
                comment: Some(number(index)),
                message: format!(
                    "Comment {}: the demo it points into is not on this device yet, so its \
                     line cannot be quoted. Nothing was written; try again when the file has \
                     downloaded.",
                    index + 1
                ),
            };
        }
        AnchorDenial::Blob(blob) => return blob.clone().into(),
    };
    comment_refused(index, detail, error.message())
}
