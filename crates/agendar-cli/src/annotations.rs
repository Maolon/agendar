use serde_json::Value;

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{
    AnnotationReplyItem, AnnotationState, EventId, MailArtifact, ProjectSlug,
};
use agendar_core::service::Service;

use crate::commands::read_json_input;

pub const ADDRESSED_DEFAULT: &str = "Addressed";

#[derive(Debug, Default)]
pub struct AnswerFlags {
    pub to: Option<String>,
    pub addressed: Vec<String>,
    pub declined: Vec<String>,
    pub questions: Vec<String>,
    pub json: Option<String>,
}

impl AnswerFlags {
    pub fn is_empty(&self) -> bool {
        self.to.is_none()
            && self.addressed.is_empty()
            && self.declined.is_empty()
            && self.questions.is_empty()
            && self.json.is_none()
    }
}

pub fn build(
    service: &Service,
    project: &ProjectSlug,
    thread: &EventId,
    flags: AnswerFlags,
) -> Result<Option<MailArtifact>> {
    if flags.is_empty() {
        return Ok(None);
    }
    let mut items = Vec::new();
    for value in &flags.addressed {
        if !value.contains('=') && value.contains(',') {
            for part in value.split(',') {
                items.push(answer(part, AnnotationState::Addressed, "--addressed")?);
            }
        } else {
            items.push(answer(value, AnnotationState::Addressed, "--addressed")?);
        }
    }
    for value in &flags.declined {
        items.push(answer(value, AnnotationState::Declined, "--declined")?);
    }
    for value in &flags.questions {
        items.push(answer(value, AnnotationState::Question, "--question")?);
    }
    let mut to = flags
        .to
        .as_deref()
        .map(|id| EventId::parse(id).map_err(|error| error.with_field("/annotation_to")))
        .transpose()?;
    if let Some(path) = &flags.json {
        let (json_to, json_items) = from_json(read_json_input(path)?)?;
        items.extend(json_items);
        if to.is_none() {
            to = json_to;
        }
    }
    if items.is_empty() {
        return Err(usage(
            "Answer at least one annotation with `--addressed N[=TEXT]`, `--declined N=TEXT` or `--question N=TEXT`.",
            "annotation_answers_missing",
        ));
    }
    let to = match to {
        Some(to) => to,
        None => only_batch(service, project, thread)?,
    };
    Ok(Some(MailArtifact::AnnotationReplies { to, items }))
}

fn answer(value: &str, state: AnnotationState, flag: &str) -> Result<AnnotationReplyItem> {
    let (number, text) = match value.split_once('=') {
        Some((number, text)) => (number.trim(), Some(text.trim())),
        None => (value.trim(), None),
    };
    let n = number
        .parse::<u8>()
        .ok()
        .filter(|n| *n >= 1)
        .ok_or_else(|| {
            usage(
                &format!(
                    "{flag} takes an annotation number from 1, like `{flag} 2=…`; got `{value}`."
                ),
                "annotation_answer_format",
            )
        })?;
    let text = match (text.filter(|text| !text.is_empty()), state) {
        (Some(text), _) => text.to_owned(),
        (None, AnnotationState::Addressed) => ADDRESSED_DEFAULT.to_owned(),
        (None, _) => {
            return Err(usage(
                &format!("{flag} needs a reason: `{flag} {n}=…`."),
                "annotation_answer_text",
            ));
        }
    };
    Ok(AnnotationReplyItem { n, state, text })
}

fn from_json(value: Value) -> Result<(Option<EventId>, Vec<AnnotationReplyItem>)> {
    let (to, items) = match value {
        Value::Array(_) => (None, value),
        Value::Object(mut object) => {
            let to = object
                .remove("to")
                .and_then(|to| to.as_str().map(str::to_owned));
            (to, object.remove("items").unwrap_or(Value::Null))
        }
        _ => (None, Value::Null),
    };
    let items: Vec<AnnotationReplyItem> = serde_json::from_value(items).map_err(|error| {
        usage(
            &format!(
                "--annotation-replies-json is `[{{\"n\": 1, \"state\": \"addressed\", \"text\": \"…\"}}]` or `{{\"to\": \"…\", \"items\": […]}}`: {error}."
            ),
            "annotation_answer_format",
        )
    })?;
    let to = to
        .as_deref()
        .map(|id| EventId::parse(id).map_err(|error| error.with_field("/annotation_to")))
        .transpose()?;
    Ok((to, items))
}

fn only_batch(service: &Service, project: &ProjectSlug, thread: &EventId) -> Result<EventId> {
    let batches = service.mail_read(project, thread, false)?.annotations;
    let open: Vec<&EventId> = batches
        .iter()
        .filter(|batch| batch.open > 0)
        .map(|batch| &batch.message_id)
        .collect();
    let candidates: Vec<&EventId> = if open.is_empty() {
        batches.iter().map(|batch| &batch.message_id).collect()
    } else {
        open
    };
    match candidates.as_slice() {
        [only] => Ok((*only).clone()),
        [] => Err(usage(
            "This thread has no report annotations to answer.",
            "annotation_target_missing",
        )),
        many => {
            let ids: Vec<&str> = many.iter().map(|id| id.as_str()).collect();
            Err(usage(
                "This thread has several annotation batches waiting: name one with `--annotation-to <MSG_ID>`.",
                "annotation_target_ambiguous",
            )
            .with_hint(format!("Batches with open items: {}.", ids.join(", "))))
        }
    }
}

fn usage(message: &str, detail: &str) -> AgendarError {
    AgendarError::new(ErrorCode::Usage, message)
        .with_field("/annotation_replies")
        .with_detail(detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_parse_numbers_and_texts() {
        let item = answer(
            "1=已拆分标准版与 Pro",
            AnnotationState::Addressed,
            "--addressed",
        )
        .expect("addressed with text");
        assert_eq!((item.n, item.text.as_str()), (1, "已拆分标准版与 Pro"));
        let item = answer("2", AnnotationState::Addressed, "--addressed").expect("default text");
        assert_eq!(item.text, ADDRESSED_DEFAULT);
        assert!(answer("3", AnnotationState::Declined, "--declined").is_err());
        assert!(answer("0=x", AnnotationState::Question, "--question").is_err());
        assert!(answer("x=y", AnnotationState::Question, "--question").is_err());
    }

    #[test]
    fn json_is_a_list_or_a_batch() {
        let (to, items) = from_json(serde_json::json!([
            {"n": 1, "state": "declined", "text": "Out of scope"}
        ]))
        .expect("list");
        assert!(to.is_none());
        assert_eq!(items[0].state, AnnotationState::Declined);
        let (to, items) = from_json(serde_json::json!({
            "to": "00000000000000000000000099",
            "items": [{"n": 2, "state": "question", "text": "Which one?"}]
        }))
        .expect("batch");
        assert_eq!(to.expect("to").as_str(), "00000000000000000000000099");
        assert_eq!(items[0].n, 2);
        assert!(from_json(serde_json::json!({"items": [{"n": 1}]})).is_err());
    }
}
