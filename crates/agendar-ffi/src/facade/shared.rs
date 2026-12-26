#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use agendar_core::error::details;
use agendar_core::model::{
    EventId, Harness, NodePath, OptionId, ProjectSlug, ProjectState, Sha256, UtcTime,
};
use agendar_core::service::Fresh;
use agendar_core::vault::{Clock, SystemClock};
use agendar_core::{AgendarError, ErrorCode};

use super::{FfiError, RefusalCode, Session};

impl Session {
    pub(super) fn cached(&self) -> Result<Fresh, FfiError> {
        Ok(self.service.refresh(SystemClock.now(), true)?)
    }

    pub(super) fn bounded_refresh(&self, deadline_ms: u32) -> Result<Fresh, FfiError> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(deadline_ms));
        self.service
            .refresh_until(SystemClock.now(), false, Some(deadline))
            .map_err(|error| {
                if error.code() == ErrorCode::Busy {
                    FfiError::refused(
                        RefusalCode::RefreshTimeout,
                        "The Vault index stayed busy; nothing was read.",
                    )
                } else {
                    error.into()
                }
            })
    }
}

pub(super) fn not_found(what: &str, id: &str) -> FfiError {
    AgendarError::new(ErrorCode::NotFound, format!("{what} {id} was not found."))
        .with_detail(details::NOT_FOUND)
        .into()
}

fn named<T>(
    parsed: agendar_core::Result<T>,
    field: &str,
    detail: &'static str,
) -> Result<T, FfiError> {
    parsed.map_err(|error| {
        let error = match error.field() {
            Some(_) => error,
            None => error.with_field(field),
        };
        match error.detail() {
            Some(_) => error,
            None => error.with_detail(detail),
        }
        .into()
    })
}

pub(super) fn event_id(field: &str, value: &str) -> Result<EventId, FfiError> {
    named(EventId::parse(value), field, details::INVALID_EVENT_ID)
}

pub(super) fn revision(value: &str) -> Result<Sha256, FfiError> {
    named(
        Sha256::parse(value),
        "/expected_revision",
        details::INVALID_REVISION,
    )
}

pub(super) fn option_id(field: &str, value: &str) -> Result<OptionId, FfiError> {
    named(OptionId::parse(value), field, details::INVALID_OPTION_ID)
}

pub(super) fn project_slug(field: &str, value: &str) -> Result<ProjectSlug, FfiError> {
    named(ProjectSlug::parse(value), field, details::INVALID_PROJECT)
}

pub(super) fn utc_time(field: &str, value: &str) -> Result<UtcTime, FfiError> {
    let canonical = match value
        .strip_suffix('Z')
        .map(|body| (body, body.split_once('.')))
    {
        Some((body, None)) => format!("{body}.000Z"),
        Some((_, Some((seconds, fraction))))
            if !fraction.is_empty() && fraction.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            let millis: String = fraction.chars().chain("00".chars()).take(3).collect();
            format!("{seconds}.{millis}Z")
        }
        _ => value.to_owned(),
    };
    named(UtcTime::parse(&canonical), field, details::INVALID_TIME)
}

pub(super) fn step_title(project: &ProjectState, node: &NodePath) -> String {
    project
        .features
        .get(node)
        .map_or_else(|| node.as_str().to_owned(), |feature| feature.title.clone())
}

pub(super) fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

pub(super) fn harness_name(harness: Harness) -> String {
    serde_json::to_value(harness)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
