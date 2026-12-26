use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::Utc;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use agendar_core::model::VaultId;
use agendar_core::runtime::LocalPaths;
use agendar_core::vault::paths::{Vault, validate_overlay_root};

use crate::{PeerError, Result};

const SCHEMA_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerIdentity {
    pub v: u8,
    pub peer_id: String,
    pub ed25519_pubkey: String,
    pub ed25519_pkcs8: String,
    pub created_at: String,
}

impl PeerIdentity {
    pub fn identity_path(local: &LocalPaths) -> PathBuf {
        local.data_root().join("peer-identity.json")
    }

    pub fn load_or_create(local: &LocalPaths) -> Result<Self> {
        local.validate_not_a_vault()?;
        let path = Self::identity_path(local);
        if path.exists() {
            let bytes = fs::read(&path)?;
            let identity: Self = serde_json::from_slice(&bytes)?;
            identity.pubkey_bytes()?;
            identity.pkcs8_bytes()?;
            return Ok(identity);
        }

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| PeerError::Crypto("failed to generate Ed25519 keypair".into()))?;
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|e| PeerError::Crypto(format!("generated invalid PKCS#8: {e}")))?;
        let mut pubkey = [0u8; 32];
        pubkey.copy_from_slice(kp.public_key().as_ref());
        let peer_id = peer_id_from_pubkey(&pubkey);

        let identity = Self {
            v: SCHEMA_VERSION,
            peer_id,
            ed25519_pubkey: hex::encode(pubkey),
            ed25519_pkcs8: hex::encode(pkcs8.as_ref()),
            created_at: Utc::now().to_rfc3339(),
        };
        write_json_atomic_restricted(&path, &identity)?;
        Ok(identity)
    }

    pub fn pubkey_bytes(&self) -> Result<[u8; 32]> {
        decode_hex_32(&self.ed25519_pubkey, "ed25519_pubkey")
    }

    pub fn pkcs8_bytes(&self) -> Result<Vec<u8>> {
        hex::decode(&self.ed25519_pkcs8)
            .map_err(|e| PeerError::Validation(format!("invalid ed25519_pkcs8 hex: {e}")))
    }

    pub fn fingerprint(&self) -> Result<String> {
        Ok(crate::cert::pubkey_fingerprint(&self.pubkey_bytes()?))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinnedPeer {
    pub peer_id: String,
    pub label: String,
    pub ed25519_pubkey: String,
    pub pair_discovery_key: String,
    pub allowed_vault_ids: Vec<String>,
    #[serde(default)]
    pub static_addr: Option<String>,
    pub added_at: String,
}

impl PinnedPeer {
    pub fn pubkey_bytes(&self) -> Result<[u8; 32]> {
        decode_hex_32(&self.ed25519_pubkey, "ed25519_pubkey")
    }

    pub fn discovery_key_bytes(&self) -> Result<[u8; 32]> {
        decode_hex_32(&self.pair_discovery_key, "pair_discovery_key")
    }

    pub fn allows_vault(&self, vault_id: &VaultId) -> bool {
        self.allowed_vault_ids.is_empty()
            || self
                .allowed_vault_ids
                .iter()
                .any(|id| id == vault_id.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerStore {
    pub v: u8,
    pub peers: Vec<PinnedPeer>,
}

impl PeerStore {
    pub fn store_path(local: &LocalPaths) -> PathBuf {
        local.data_root().join("peers.json")
    }

    pub fn load(local: &LocalPaths) -> Result<Self> {
        let path = Self::store_path(local);
        if !path.exists() {
            return Ok(Self {
                v: SCHEMA_VERSION,
                peers: Vec::new(),
            });
        }
        let bytes = fs::read(&path)?;
        let store: Self = serde_json::from_slice(&bytes)?;
        Ok(store)
    }

    pub fn save(&self, local: &LocalPaths) -> Result<()> {
        local.validate_not_a_vault()?;
        let removed_any = Self::load(local).is_ok_and(|before| {
            before.peers.iter().any(|old| {
                !self
                    .peers
                    .iter()
                    .any(|p| p.ed25519_pubkey == old.ed25519_pubkey)
            })
        });
        let mut copy = self.clone();
        copy.v = SCHEMA_VERSION;
        write_json_atomic_restricted(&Self::store_path(local), &copy)?;
        if removed_any {
            crate::gc::purge_peer_cache(local)?;
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.peers.is_empty()
    }

    pub fn upsert(&mut self, peer: PinnedPeer) {
        if let Some(existing) = self
            .peers
            .iter_mut()
            .find(|p| p.ed25519_pubkey == peer.ed25519_pubkey || p.peer_id == peer.peer_id)
        {
            *existing = peer;
        } else {
            self.peers.push(peer);
        }
    }

    pub fn remove_by_id_or_label(&mut self, selector: &str) -> Option<PinnedPeer> {
        let pos = self
            .peers
            .iter()
            .position(|p| p.peer_id == selector || p.label == selector)?;
        Some(self.peers.remove(pos))
    }

    pub fn set_static_addr(&mut self, selector: &str, addr: Option<String>) -> bool {
        let Some(peer) = self
            .peers
            .iter_mut()
            .find(|p| p.peer_id == selector || p.label == selector)
        else {
            return false;
        };
        peer.static_addr = addr.map(|a| a.trim().to_owned()).filter(|a| !a.is_empty());
        true
    }

    pub fn find_by_pubkey(&self, pubkey: &[u8; 32]) -> Option<&PinnedPeer> {
        let hex_key = hex::encode(pubkey);
        self.peers.iter().find(|p| p.ed25519_pubkey == hex_key)
    }
}

pub const DEFAULT_LISTEN_PORT: u16 = 47947;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerConfig {
    pub v: u8,
    pub enabled: bool,
    #[serde(default)]
    pub listen_port: u16,
}

impl Default for PeerConfig {
    fn default() -> Self {
        Self {
            v: SCHEMA_VERSION,
            enabled: false,
            listen_port: 0,
        }
    }
}

impl PeerConfig {
    pub fn config_path(local: &LocalPaths) -> PathBuf {
        local.data_root().join("peer-config.json")
    }

    pub fn load(local: &LocalPaths) -> Result<Self> {
        let path = Self::config_path(local);
        if !path.exists() {
            return Ok(Self::default());
        }
        let bytes = fs::read(&path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn save(&self, local: &LocalPaths) -> Result<()> {
        local.validate_not_a_vault()?;
        let was_enabled = Self::load(local).is_ok_and(|before| before.enabled);
        let mut copy = self.clone();
        copy.v = SCHEMA_VERSION;
        if copy.enabled && copy.listen_port == 0 {
            copy.listen_port = DEFAULT_LISTEN_PORT;
        }
        write_json_atomic_restricted(&Self::config_path(local), &copy)?;
        if was_enabled && !copy.enabled {
            crate::gc::purge_peer_cache(local)?;
        }
        Ok(())
    }
}

pub fn ensure_peer_cache_dir(local: &LocalPaths, vault: &Vault) -> Result<PathBuf> {
    let dir = local.peer_cache_dir(vault.id());
    let validated = validate_overlay_root(vault.root(), &dir)?;
    fs::create_dir_all(&validated)?;
    let verified = validate_overlay_root(vault.root(), &validated)?;
    Ok(verified)
}

pub fn peer_id_from_pubkey(pubkey: &[u8; 32]) -> String {
    let digest = Sha256::digest(pubkey);
    hex::encode(&digest[..16])
}

pub fn decode_hex_32(input: &str, field: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(input)
        .map_err(|e| PeerError::Validation(format!("invalid hex in {field}: {e}")))?;
    if bytes.len() != 32 {
        return Err(PeerError::Validation(format!(
            "{field} must be 32 bytes (64 hex chars), got {}",
            bytes.len()
        )));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub(crate) fn write_json_atomic_restricted<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| PeerError::Validation("target path has no parent directory".into()))?;
    fs::create_dir_all(parent)?;
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');

    static TMP_NONCE: AtomicU64 = AtomicU64::new(0);
    let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.tmp-{}-{nonce}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("peer"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp_path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
    }

    fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_created_once_with_0600_and_reused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let local = LocalPaths::new(dir.path()).expect("local paths");
        let first = PeerIdentity::load_or_create(&local).expect("create");
        let second = PeerIdentity::load_or_create(&local).expect("reload");
        assert_eq!(first.peer_id, second.peer_id);
        assert_eq!(first.ed25519_pubkey, second.ed25519_pubkey);
        assert_eq!(first.ed25519_pkcs8, second.ed25519_pkcs8);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(PeerIdentity::identity_path(&local)).expect("meta");
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn set_static_addr_matches_id_or_label_and_trims_blank_to_none() {
        let peer = |id: &str, label: &str| PinnedPeer {
            peer_id: id.into(),
            label: label.into(),
            ed25519_pubkey: "00".repeat(32),
            pair_discovery_key: "11".repeat(32),
            allowed_vault_ids: Vec::new(),
            static_addr: None,
            added_at: "2026-11-25T00:00:00Z".into(),
        };
        let mut store = PeerStore {
            v: SCHEMA_VERSION,
            peers: vec![peer("id-a", "mac-mini"), peer("id-b", "mbp")],
        };
        assert!(store.set_static_addr("mac-mini", Some(" 100.64.0.1:47947 ".into())));
        assert_eq!(
            store.peers[0].static_addr.as_deref(),
            Some("100.64.0.1:47947")
        );
        assert!(store.set_static_addr("id-b", Some("mbp.ts.net:47947".into())));
        assert_eq!(
            store.peers[1].static_addr.as_deref(),
            Some("mbp.ts.net:47947")
        );
        assert!(store.set_static_addr("id-a", Some("   ".into())));
        assert_eq!(store.peers[0].static_addr, None);
        assert!(store.set_static_addr("mbp", None));
        assert_eq!(store.peers[1].static_addr, None);
        assert!(!store.set_static_addr("nobody", Some("1.2.3.4:5".into())));
    }

    #[test]
    fn peer_config_defaults_off_and_ephemeral_port() {
        let dir = tempfile::tempdir().expect("tempdir");
        let local = LocalPaths::new(dir.path()).expect("local paths");
        let cfg = PeerConfig::load(&local).expect("load");
        assert!(!cfg.enabled);
        assert_eq!(cfg.listen_port, 0);
    }
}
