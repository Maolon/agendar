#![forbid(unsafe_code)]

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub peer_id: String,
    pub label: String,
    pub static_addr: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerStatus {
    pub enabled: bool,
    pub peer_id: Option<String>,
    pub fingerprint: Option<String>,
    pub peers: Vec<PeerInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSyncOutcome {
    pub peer_id: String,
    pub label: String,
    pub addr: String,
    pub connected: bool,
    pub deltas_sent: u32,
    pub bytes_sent: u64,
    pub deltas_received: u32,
    pub bytes_received: u64,
    pub blobs_received: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSyncReport {
    pub enabled: bool,
    pub peers_tried: u32,
    pub peers_synced: u32,
    pub deltas_sent: u32,
    pub bytes_sent: u64,
    pub deltas_received: u32,
    pub bytes_received: u64,
    pub blobs_received: u32,
    pub outcomes: Vec<PeerSyncOutcome>,
}
