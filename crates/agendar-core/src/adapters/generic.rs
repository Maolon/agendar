use crate::error::Result;
use crate::model::InboxPacket;

use super::{Adapter, AdapterCapabilities, TransportResult, capabilities_for};

#[derive(Debug, Clone, Copy, Default)]
pub struct GenericAdapter {
    pub running: bool,
}

impl Adapter for GenericAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        capabilities_for(crate::model::Harness::Generic, self.running)
    }

    fn deliver(&self, _packet: &InboxPacket) -> Result<TransportResult> {
        Ok(TransportResult::PullRequired)
    }
}
