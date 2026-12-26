use crate::error::Result;
use crate::model::InboxPacket;

use super::{Adapter, AdapterCapabilities, TransportResult, capabilities_for};

#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeAdapter {
    pub running: bool,
}

impl Adapter for ClaudeAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        capabilities_for(crate::model::Harness::ClaudeCode, self.running)
    }

    fn deliver(&self, _packet: &InboxPacket) -> Result<TransportResult> {
        Ok(TransportResult::PullRequired)
    }
}
