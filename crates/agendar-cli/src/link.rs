use serde_json::{Value, json};

use agendar_core::error::{AgendarError, Result};
use agendar_core::model::{ProjectSlug, SessionId, is_effort_label, usage::is_usage_model};
use agendar_core::service::{LinkRequest, Service};
use agendar_core::vault::{Clock, SystemClock};

pub const PARENT_ENV: &str = "AGENDAR_PARENT_SESSION";
pub const MODEL_ENV: &str = "AGENDAR_MODEL";
pub const EFFORT_ENV: &str = "AGENDAR_EFFORT";

#[derive(Debug, Default, Clone)]
pub struct LinkInput {
    pub request: LinkRequest,
    pub parent_from_flag: bool,
    pub notes: Vec<String>,
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn link_input(
    parent: Option<String>,
    model: Option<String>,
    effort: Option<String>,
) -> Result<LinkInput> {
    let mut input = LinkInput::default();
    match parent {
        Some(flag) => {
            input.request.parent = Some(SessionId::parse(flag.trim()).map_err(|_| {
                AgendarError::validation_at(
                    "/parent",
                    "invalid_parent",
                    "--parent is the parent's Agendar session ULID.",
                )
            })?);
            input.parent_from_flag = true;
        }
        None => {
            if let Some(value) = env_value(PARENT_ENV) {
                match SessionId::parse(&value) {
                    Ok(id) => input.request.parent = Some(id),
                    Err(_) => input
                        .notes
                        .push(format!("{PARENT_ENV} is not a session ULID; ignored.")),
                }
            }
        }
    }
    match model {
        Some(flag) => {
            let flag = flag.trim().to_owned();
            if !is_usage_model(&flag) {
                return Err(AgendarError::validation_at(
                    "/model",
                    "session_model",
                    "--model is 1 to 64 letters, digits, `.`, `_`, `:` or `-`.",
                ));
            }
            input.request.model = Some(flag);
        }
        None => {
            if let Some(value) = env_value(MODEL_ENV) {
                if is_usage_model(&value) {
                    input.request.model = Some(value);
                } else {
                    input
                        .notes
                        .push(format!("{MODEL_ENV} is not a model id; ignored."));
                }
            }
        }
    }
    match effort {
        Some(flag) => {
            let flag = flag.trim().to_ascii_lowercase();
            if !is_effort_label(&flag) {
                return Err(AgendarError::validation_at(
                    "/effort",
                    "session_effort",
                    "--effort is a short word such as low, medium, high or xhigh.",
                ));
            }
            input.request.effort = Some(flag);
        }
        None => {
            if let Some(value) = env_value(EFFORT_ENV).map(|value| value.to_ascii_lowercase()) {
                if is_effort_label(&value) {
                    input.request.effort = Some(value);
                } else {
                    input
                        .notes
                        .push(format!("{EFFORT_ENV} is not an effort level; ignored."));
                }
            }
        }
    }
    Ok(input)
}

pub fn env_input() -> LinkInput {
    link_input(None, None, None).unwrap_or_default()
}

pub fn check_flag_parent(
    service: &Service,
    project: &ProjectSlug,
    input: &LinkInput,
) -> Result<()> {
    let Some(parent) = input
        .request
        .parent
        .as_ref()
        .filter(|_| input.parent_from_flag)
    else {
        return Ok(());
    };
    let fresh = service.refresh(SystemClock.now(), false)?;
    let state = service.project(&fresh, project)?;
    if state.sessions.contains_key(parent) {
        return Ok(());
    }
    Err(AgendarError::new(
        agendar_core::error::ErrorCode::NotFound,
        format!(
            "Parent session {} is not a session of project {project}.",
            parent.as_str()
        ),
    )
    .with_detail("parent_not_found")
    .with_hint(
        "Pass the Agendar session of the orchestrator that started this one, in the same project.",
    ))
}

pub fn record(
    service: &Service,
    project: &ProjectSlug,
    session: &SessionId,
    input: &LinkInput,
) -> (Value, Vec<String>) {
    let mut notes = input.notes.clone();
    if input.request.is_empty() {
        return (Value::Null, notes);
    }
    let mut stated = input.request.clone();
    let mut outcome = service.link_session(project, session, &stated);
    if let Err(error) = &outcome
        && stated.parent.is_some()
    {
        notes.push(format!(
            "The parent link was not recorded: {}",
            error.message()
        ));
        stated.parent = None;
        outcome = service.link_session(project, session, &stated);
    }
    match outcome {
        Ok(event) => (
            json!({
                "parent": stated.parent,
                "model": stated.model,
                "effort": stated.effort,
                "event_id": event,
            }),
            notes,
        ),
        Err(error) => {
            notes.push(format!(
                "The session link was not recorded: {}",
                error.message()
            ));
            (Value::Null, notes)
        }
    }
}
