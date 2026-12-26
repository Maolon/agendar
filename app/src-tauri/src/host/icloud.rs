use std::path::Path;
use std::time::Duration;

use agendar_icloud::{DEFAULT_NUDGE_FILES, NudgeReport};

use super::Host;

pub const NUDGE_INTERVAL: Duration = Duration::from_secs(30);

pub const NUDGE_TIMEOUT: Duration = Duration::from_secs(5);

impl Host {
    pub fn icloud_nudge_tick(&self) -> Option<NudgeReport> {
        self.icloud_nudge_with(|root, host| {
            agendar_icloud::nudge_remote_events(root, host, DEFAULT_NUDGE_FILES, NUDGE_TIMEOUT)
        })
    }

    pub fn icloud_nudge_with<F>(&self, nudge: F) -> Option<NudgeReport>
    where
        F: FnOnce(&Path, &str) -> NudgeReport,
    {
        if self.is_shutdown() {
            return None;
        }
        let service = self.service_cloned()?;
        let root = service.vault().root();
        if !agendar_icloud::is_icloud_drive_path(root) {
            return None;
        }
        let report = nudge(root, service.host().as_str());
        if report.changed > 0 && !self.is_shutdown() {
            self.signal_peer_dirty();
            self.watch_tick("sync");
        }
        Some(report)
    }
}
