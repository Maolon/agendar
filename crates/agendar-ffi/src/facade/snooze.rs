#![forbid(unsafe_code)]

use std::sync::PoisonError;

use agendar_core::{AgendarError, ErrorCode};

use super::shared::utc_time;
use super::write::WRITES;
use super::{FfiError, RefusalCode, Session};

impl Session {
    pub fn snooze(&self, need_id: String, until: String) -> Result<String, FfiError> {
        let until = utc_time("/until", &until)?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = self.write_refresh()?;
        let project = fresh
            .state
            .projects
            .values()
            .find(|project| project.needs_you.iter().any(|need| need.id == need_id))
            .map(|project| project.summary.slug.clone())
            .ok_or_else(gone)?;
        self.refuse_while_waiting(&fresh, &project, None)?;
        let event = self
            .service
            .snooze_need(&fresh, &need_id, until)
            .map_err(refused)?;
        Ok(event.event.as_str().to_owned())
    }
}

fn gone() -> FfiError {
    FfiError::refused(
        RefusalCode::StaleRevision,
        "This item is no longer waiting for you.",
    )
}

fn refused(error: AgendarError) -> FfiError {
    match (error.code(), error.detail()) {
        (ErrorCode::NotFound, Some("need_not_waiting")) => gone(),
        _ => error.into(),
    }
}
