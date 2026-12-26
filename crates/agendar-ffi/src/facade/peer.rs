#![forbid(unsafe_code)]

use std::io::ErrorKind;
use std::time::Duration;

use agendar_core::runtime::LocalPaths;
use agendar_core::{AgendarError, ErrorCode};
use agendar_peer::PeerError;
use agendar_peer::client::{self, SyncOnceReport};
use agendar_peer::config::{
    PeerConfig, PeerIdentity, PeerStore, PinnedPeer, ensure_peer_cache_dir,
};
use agendar_peer::pairing::join_invite;

use super::shared::not_found;
use super::{FfiError, PeerInfo, PeerStatus, PeerSyncOutcome, PeerSyncReport, Session};

impl Session {
    pub fn peer_status(&self) -> Result<PeerStatus, FfiError> {
        status(self.service.local())
    }

    pub fn peer_set_enabled(&self, enabled: bool) -> Result<PeerStatus, FfiError> {
        let local = self.service.local();
        if enabled {
            PeerIdentity::load_or_create(local).map_err(peer_error)?;
            ensure_peer_cache_dir(local, self.service.vault()).map_err(peer_error)?;
        }
        save_enabled(local, enabled)?;
        status(local)
    }

    pub fn peer_join(
        &self,
        pair_uri: String,
        label: String,
        static_addr: Option<String>,
    ) -> Result<PeerInfo, FfiError> {
        let label = label.trim().to_owned();
        if label.is_empty() {
            return Err(AgendarError::validation_at(
                "/label",
                "blank_string",
                "The device label must not be blank.",
            )
            .into());
        }
        if label.chars().any(char::is_control) {
            return Err(AgendarError::validation_at(
                "/label",
                "control_character",
                "The device label must be one line of text.",
            )
            .into());
        }
        let local = self.service.local();
        let vault = self.service.vault();
        let pinned = join_invite(
            local,
            &pair_uri,
            label,
            Some(vault.id().as_str().to_owned()),
            static_addr,
        )
        .map_err(peer_error)?;
        save_enabled(local, true)?;
        ensure_peer_cache_dir(local, vault).map_err(peer_error)?;
        Ok(info(&pinned))
    }

    pub fn peer_remove(&self, peer_id_or_label: String) -> Result<PeerStatus, FfiError> {
        let local = self.service.local();
        let mut store = PeerStore::load(local).map_err(peer_error)?;
        if store.remove_by_id_or_label(&peer_id_or_label).is_none() {
            return Err(not_found("Peer", &peer_id_or_label));
        }
        store.save(local).map_err(peer_error)?;
        status(local)
    }

    pub fn peer_set_addr(
        &self,
        peer_id_or_label: String,
        static_addr: Option<String>,
    ) -> Result<PeerStatus, FfiError> {
        let local = self.service.local();
        let mut store = PeerStore::load(local).map_err(peer_error)?;
        if !store.set_static_addr(&peer_id_or_label, static_addr) {
            return Err(not_found("Peer", &peer_id_or_label));
        }
        store.save(local).map_err(peer_error)?;
        status(local)
    }

    pub fn peer_sync_once(&self, pull: bool, timeout_ms: u32) -> Result<PeerSyncReport, FfiError> {
        let report = client::sync_once(
            self.service.local(),
            self.service.vault(),
            self.service.host(),
            pull,
            Duration::from_millis(u64::from(timeout_ms)),
        )
        .map_err(peer_error)?;
        Ok(sync_report(report))
    }
}

fn save_enabled(local: &LocalPaths, enabled: bool) -> Result<(), FfiError> {
    let mut cfg = PeerConfig::load(local).map_err(peer_error)?;
    cfg.enabled = enabled;
    cfg.save(local).map_err(peer_error)
}

fn status(local: &LocalPaths) -> Result<PeerStatus, FfiError> {
    let cfg = PeerConfig::load(local).map_err(peer_error)?;
    let identity = if PeerIdentity::identity_path(local).exists() {
        Some(PeerIdentity::load_or_create(local).map_err(peer_error)?)
    } else {
        None
    };
    let fingerprint = identity
        .as_ref()
        .map(PeerIdentity::fingerprint)
        .transpose()
        .map_err(peer_error)?;
    let store = PeerStore::load(local).map_err(peer_error)?;
    Ok(PeerStatus {
        enabled: cfg.enabled,
        peer_id: identity.map(|id| id.peer_id),
        fingerprint,
        peers: store.peers.iter().map(info).collect(),
    })
}

fn info(peer: &PinnedPeer) -> PeerInfo {
    PeerInfo {
        peer_id: peer.peer_id.clone(),
        label: peer.label.clone(),
        static_addr: peer.static_addr.clone(),
        added_at: peer.added_at.clone(),
    }
}

fn sync_report(report: SyncOnceReport) -> PeerSyncReport {
    PeerSyncReport {
        enabled: report.enabled,
        peers_tried: report.peers_tried,
        peers_synced: report.peers_synced,
        deltas_sent: report.deltas_sent,
        bytes_sent: report.bytes_sent,
        deltas_received: report.deltas_received,
        bytes_received: report.bytes_received,
        blobs_received: report.blobs_received,
        outcomes: report
            .outcomes
            .into_iter()
            .map(|o| PeerSyncOutcome {
                peer_id: o.peer_id,
                label: o.label,
                addr: o.addr,
                connected: o.connected,
                deltas_sent: o.deltas_sent,
                bytes_sent: o.bytes_sent,
                deltas_received: o.deltas_received,
                bytes_received: o.bytes_received,
                blobs_received: o.blobs_received,
                error: o.error,
            })
            .collect(),
    }
}

fn peer_error(error: PeerError) -> FfiError {
    let error = match error {
        PeerError::Core(core) => return core.into(),
        other => other,
    };
    let (code, retryable) = match &error {
        PeerError::Core(_) => (ErrorCode::Context, false),
        PeerError::Pairing(_) | PeerError::Validation(_) => (ErrorCode::Validation, false),
        PeerError::Io(io) if matches!(io.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
            (ErrorCode::Timeout, true)
        }
        PeerError::Io(_) => (ErrorCode::Io, true),
        PeerError::Tls(_) | PeerError::Protocol(_) => (ErrorCode::Context, true),
        PeerError::Json(_) | PeerError::Cert(_) | PeerError::Crypto(_) => {
            (ErrorCode::Context, false)
        }
    };
    AgendarError::new(code, error.to_string())
        .with_retryable(retryable)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_of(error: FfiError) -> (String, bool) {
        let FfiError::Core {
            code, retryable, ..
        } = error
        else {
            panic!("a core error");
        };
        (code, retryable)
    }

    #[test]
    fn peer_errors_cross_with_a_stable_code() {
        let cases = [
            (
                PeerError::Pairing("pairing URI must start with agendar-pair://v1/".into()),
                ("E_VALIDATION", false),
            ),
            (PeerError::Validation("bad".into()), ("E_VALIDATION", false)),
            (
                PeerError::Io(std::io::Error::from(ErrorKind::TimedOut)),
                ("E_TIMEOUT", true),
            ),
            (
                PeerError::Io(std::io::Error::from(ErrorKind::ConnectionRefused)),
                ("E_IO", true),
            ),
            (PeerError::Protocol("no".into()), ("E_CONTEXT", true)),
            (PeerError::Crypto("no".into()), ("E_CONTEXT", false)),
        ];
        for (error, (code, retryable)) in cases {
            assert_eq!(code_of(peer_error(error)), (code.to_owned(), retryable));
        }
        let core = AgendarError::validation_at("/x", "blank_string", "Blank.");
        assert_eq!(
            peer_error(PeerError::Core(core.clone())),
            FfiError::from(core)
        );
    }
}
