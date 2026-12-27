#![forbid(unsafe_code)]

use std::sync::PoisonError;

use agendar_core::model::{CloseReason, NodePath};

use super::shared::{event_id, project_slug};
use super::write::WRITES;
use super::{FfiError, RefusalCode, Session, StepCommand, Surface};

impl Session {
    pub fn step_command(
        &self,
        project: String,
        node: String,
        command: StepCommand,
        superseded_by: Option<String>,
        note: Option<String>,
        surface: Surface,
    ) -> Result<String, FfiError> {
        if surface != Surface::App {
            return Err(FfiError::refused(
                RefusalCode::SurfaceNotAllowed,
                "Open the step on the iPhone to change it.",
            ));
        }
        let slug = project_slug("/project", &project)?;
        let node = step("/node", &node)?;
        let other = superseded_by
            .as_deref()
            .map(|other| step("/superseded_by", other))
            .transpose()?;
        let note = note.as_deref();
        let nodes = [node];
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let fresh = self.write_refresh()?;
        self.refuse_while_waiting(&fresh, &slug, None)?;
        let written = match command {
            StepCommand::Complete => self.service.close_steps(
                &slug,
                &nodes,
                CloseReason::Completed,
                other.as_ref(),
                note,
            ),
            StepCommand::Supersede => self.service.close_steps(
                &slug,
                &nodes,
                CloseReason::Superseded,
                other.as_ref(),
                note,
            ),
            StepCommand::Drop => self.service.drop_steps(&slug, &nodes, note),
            StepCommand::Reopen => self.service.reopen_steps(&slug, &nodes, note),
        }?;
        Ok(written
            .first()
            .map(|id| id.as_str().to_owned())
            .unwrap_or_default())
    }

    pub fn thread_archive(
        &self,
        project: String,
        thread_id: String,
        archived: bool,
    ) -> Result<Option<String>, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = event_id("/thread_id", &thread_id)?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(self
            .service
            .mail_archive_human(&slug, &thread, archived)?
            .map(|id| id.as_str().to_owned()))
    }

    pub fn thread_delete(&self, project: String, thread_id: String) -> Result<String, FfiError> {
        let slug = project_slug("/project", &project)?;
        let thread = event_id("/thread_id", &thread_id)?;
        let _writes = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(self
            .service
            .mail_delete_human(&slug, &thread)?
            .as_str()
            .to_owned())
    }
}

fn step(field: &str, value: &str) -> Result<NodePath, FfiError> {
    NodePath::parse(value).map_err(|error| error.with_field(field).into())
}
