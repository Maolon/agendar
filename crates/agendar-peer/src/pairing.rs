use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use chrono::Utc;
use ring::rand::{SecureRandom, SystemRandom};
use rustls::{ClientConnection, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};

use agendar_core::runtime::LocalPaths;

use crate::config::{
    PeerConfig, PeerIdentity, PeerStore, PinnedPeer, decode_hex_32, peer_id_from_pubkey,
};
use crate::tls::{build_pairing_client_config, build_pairing_server_config, peer_server_name};
use crate::{HANDSHAKE_TIMEOUT, PeerError, Result};

const PAIR_URI_PREFIX: &str = "agendar-pair://v1/";
const MAX_PAIR_FRAME_BYTES: usize = 16 * 1024;
const MAX_PAIR_ATTEMPTS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairUri {
    pub addr: String,
    pub pubkey_fp: String,
    pub token: String,
}

impl PairUri {
    pub fn format(&self) -> String {
        format!(
            "{PAIR_URI_PREFIX}{}/{}/{}",
            self.addr, self.pubkey_fp, self.token
        )
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let rest = raw.trim().strip_prefix(PAIR_URI_PREFIX).ok_or_else(|| {
            PeerError::Pairing("pairing URI must start with agendar-pair://v1/".into())
        })?;
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
            return Err(PeerError::Pairing(
                "pairing URI must have format agendar-pair://v1/<addr>/<pubkey_fp>/<token>".into(),
            ));
        }
        let addr = parts[0].to_owned();
        let pubkey_fp = parts[1].to_ascii_lowercase();
        let token = parts[2].to_ascii_lowercase();
        if pubkey_fp.len() != 64 || hex::decode(&pubkey_fp).is_err() {
            return Err(PeerError::Pairing(
                "invalid pubkey fingerprint in pairing URI".into(),
            ));
        }
        if token.len() != 32 || hex::decode(&token).is_err() {
            return Err(PeerError::Pairing(
                "invalid 128-bit token in pairing URI".into(),
            ));
        }
        Ok(Self {
            addr,
            pubkey_fp,
            token,
        })
    }
}

pub struct PairingInvite {
    listener: TcpListener,
    local_addr: SocketAddr,
    uri: PairUri,
    identity: PeerIdentity,
    label: String,
    vault_id: Option<String>,
    ttl: Duration,
    inviter_listen_port: Option<u16>,
}

impl PairingInvite {
    pub fn start(
        local: &LocalPaths,
        bind_addr: SocketAddr,
        advertised_host: Option<String>,
        label: String,
        vault_id: Option<String>,
        ttl: Duration,
    ) -> Result<Self> {
        let identity = PeerIdentity::load_or_create(local)?;
        let inviter_listen_port = PeerConfig::load(local)
            .ok()
            .map(|cfg| cfg.listen_port)
            .filter(|&port| port > 0);
        let listener = TcpListener::bind(bind_addr)?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;

        let host_str = match advertised_host {
            Some(h) if !h.is_empty() => h,
            _ => match local_addr.ip() {
                IpAddr::V4(ip) if !ip.is_unspecified() => ip.to_string(),
                IpAddr::V6(ip) if !ip.is_unspecified() => format!("[{ip}]"),
                _ => detect_lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST).to_string(),
            },
        };
        let addr = if host_str.contains(':') && !host_str.starts_with('[') {
            format!("[{host_str}]:{}", local_addr.port())
        } else {
            format!("{host_str}:{}", local_addr.port())
        };

        let rng = SystemRandom::new();
        let mut token_bytes = [0u8; 16];
        rng.fill(&mut token_bytes)
            .map_err(|_| PeerError::Crypto("failed to generate pairing token".into()))?;

        let uri = PairUri {
            addr,
            pubkey_fp: identity.fingerprint()?,
            token: hex::encode(token_bytes),
        };

        Ok(Self {
            listener,
            local_addr,
            uri,
            identity,
            label,
            vault_id,
            ttl,
            inviter_listen_port,
        })
    }

    pub fn listen_port(&self) -> Option<u16> {
        self.inviter_listen_port
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn uri(&self) -> &PairUri {
        &self.uri
    }

    pub fn wait_for_join(self, local: &LocalPaths) -> Result<PinnedPeer> {
        let tls_config = build_pairing_server_config(&self.identity)?;
        let deadline = Instant::now() + self.ttl;
        let mut attempts = 0usize;

        while Instant::now() < deadline {
            match self.listener.accept() {
                Ok((stream, _peer_addr)) => {
                    attempts += 1;
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));

                    match handle_pair_connection(
                        stream,
                        &tls_config,
                        &self.identity,
                        &self.uri.token,
                        &self.label,
                        self.vault_id.as_deref(),
                        self.inviter_listen_port,
                    ) {
                        Ok(pinned) => {
                            let mut store = PeerStore::load(local)?;
                            store.upsert(pinned.clone());
                            store.save(local)?;
                            return Ok(pinned);
                        }
                        Err(e) => {
                            if attempts >= MAX_PAIR_ATTEMPTS {
                                return Err(PeerError::Pairing(format!(
                                    "pairing aborted after {MAX_PAIR_ATTEMPTS} failed attempts: {e}"
                                )));
                            }
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => return Err(PeerError::Io(e)),
            }
        }

        Err(PeerError::Pairing("pairing invitation expired".into()))
    }
}

pub fn join_invite(
    local: &LocalPaths,
    raw_uri: &str,
    label: String,
    vault_id: Option<String>,
    static_addr: Option<String>,
) -> Result<PinnedPeer> {
    let uri = PairUri::parse(raw_uri)?;
    let static_addr = static_addr
        .map(|addr| addr.trim().to_owned())
        .filter(|addr| !addr.is_empty());
    let identity = PeerIdentity::load_or_create(local)?;
    let tls_config = build_pairing_client_config(uri.pubkey_fp.clone())?;

    let stream = TcpStream::connect(&uri.addr)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    let conn = ClientConnection::new(tls_config, peer_server_name())?;
    let mut tls = StreamOwned::new(conn, stream);

    let req = PairRequest {
        v: 1,
        token: uri.token.clone(),
        ed25519_pubkey: identity.ed25519_pubkey.clone(),
        label,
        vault_id: vault_id.clone(),
        static_addr: None,
    };
    write_pair_json(&mut tls, &req)?;

    let resp: PairResponse = read_pair_json(&mut tls)?;
    match resp {
        PairResponse::Accept {
            v,
            ed25519_pubkey,
            label: inviter_label,
            pair_discovery_key,
            vault_id: inviter_vault_id,
            listen_port,
        } => {
            if v != 1 {
                return Err(PeerError::Pairing(format!(
                    "unsupported pairing version {v}"
                )));
            }
            let pubkey = decode_hex_32(&ed25519_pubkey, "inviter ed25519_pubkey")?;
            let actual_fp = crate::cert::pubkey_fingerprint(&pubkey);
            if !crate::ct_eq(actual_fp.as_bytes(), uri.pubkey_fp.as_bytes()) {
                return Err(PeerError::Pairing(
                    "inviter pubkey does not match pinned URI fingerprint".into(),
                ));
            }
            let _ = decode_hex_32(&pair_discovery_key, "pair_discovery_key")?;

            let mut allowed_vault_ids = Vec::new();
            if let Some(vid) = vault_id {
                allowed_vault_ids.push(vid);
            }
            if let Some(vid) = inviter_vault_id
                && !allowed_vault_ids.contains(&vid)
            {
                allowed_vault_ids.push(vid);
            }

            let pinned = PinnedPeer {
                peer_id: peer_id_from_pubkey(&pubkey),
                label: inviter_label,
                ed25519_pubkey,
                pair_discovery_key,
                allowed_vault_ids,
                static_addr: static_addr.or_else(|| {
                    listen_port
                        .filter(|&port| port > 0)
                        .and_then(|port| with_port(&uri.addr, port))
                }),
                added_at: Utc::now().to_rfc3339(),
            };
            let mut store = PeerStore::load(local)?;
            store.upsert(pinned.clone());
            store.save(local)?;
            Ok(pinned)
        }
        PairResponse::Reject { reason } => Err(PeerError::Pairing(format!(
            "pairing rejected by inviter: {reason}"
        ))),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRequest {
    v: u8,
    token: String,
    ed25519_pubkey: String,
    label: String,
    #[serde(default)]
    vault_id: Option<String>,
    #[serde(default)]
    static_addr: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum PairResponse {
    Accept {
        v: u8,
        ed25519_pubkey: String,
        label: String,
        pair_discovery_key: String,
        #[serde(default)]
        vault_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        listen_port: Option<u16>,
    },
    Reject {
        reason: String,
    },
}

fn handle_pair_connection(
    stream: TcpStream,
    tls_config: &std::sync::Arc<rustls::ServerConfig>,
    identity: &PeerIdentity,
    expected_token: &str,
    inviter_label: &str,
    inviter_vault_id: Option<&str>,
    inviter_listen_port: Option<u16>,
) -> Result<PinnedPeer> {
    let conn = ServerConnection::new(std::sync::Arc::clone(tls_config))?;
    let mut tls = StreamOwned::new(conn, stream);

    let req: PairRequest = read_pair_json(&mut tls)?;
    if req.v != 1 {
        let _ = write_pair_json(
            &mut tls,
            &PairResponse::Reject {
                reason: "unsupported version".into(),
            },
        );
        return Err(PeerError::Pairing("unsupported pairing version".into()));
    }

    if !crate::ct_eq(
        req.token.to_ascii_lowercase().as_bytes(),
        expected_token.as_bytes(),
    ) {
        let _ = write_pair_json(
            &mut tls,
            &PairResponse::Reject {
                reason: "invalid token".into(),
            },
        );
        return Err(PeerError::Pairing("invalid pairing token".into()));
    }

    let joiner_pubkey = decode_hex_32(&req.ed25519_pubkey, "joiner ed25519_pubkey")?;

    let rng = SystemRandom::new();
    let mut discovery_key = [0u8; 32];
    rng.fill(&mut discovery_key)
        .map_err(|_| PeerError::Crypto("failed to generate pair_discovery_key".into()))?;
    let discovery_key_hex = hex::encode(discovery_key);

    let resp = PairResponse::Accept {
        v: 1,
        ed25519_pubkey: identity.ed25519_pubkey.clone(),
        label: inviter_label.to_owned(),
        pair_discovery_key: discovery_key_hex.clone(),
        vault_id: inviter_vault_id.map(str::to_owned),
        listen_port: inviter_listen_port,
    };
    write_pair_json(&mut tls, &resp)?;

    let mut allowed_vault_ids = Vec::new();
    if let Some(vid) = inviter_vault_id {
        allowed_vault_ids.push(vid.to_owned());
    }
    if let Some(vid) = req.vault_id
        && !allowed_vault_ids.contains(&vid)
    {
        allowed_vault_ids.push(vid);
    }

    Ok(PinnedPeer {
        peer_id: peer_id_from_pubkey(&joiner_pubkey),
        label: req.label,
        ed25519_pubkey: hex::encode(joiner_pubkey),
        pair_discovery_key: discovery_key_hex,
        allowed_vault_ids,
        static_addr: req.static_addr,
        added_at: Utc::now().to_rfc3339(),
    })
}

fn write_pair_json<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_PAIR_FRAME_BYTES {
        return Err(PeerError::Pairing("pairing message too large".into()));
    }
    let len = u32::try_from(bytes.len())
        .map_err(|_| PeerError::Pairing("pairing length overflow".into()))?;
    writer.write_all(&len.to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

fn read_pair_json<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_PAIR_FRAME_BYTES {
        return Err(PeerError::Pairing(format!(
            "invalid pairing message length {len}"
        )));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

pub fn with_port(addr: &str, port: u16) -> Option<String> {
    let (host, old_port) = addr.trim().rsplit_once(':')?;
    if host.is_empty() || old_port.parse::<u16>().is_err() {
        return None;
    }
    if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
        return None;
    }
    Some(format!("{host}:{port}"))
}

pub fn detect_lan_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_port_replaces_the_ephemeral_port_of_every_address_form() {
        assert_eq!(
            with_port("100.64.1.2:55123", 47947).as_deref(),
            Some("100.64.1.2:47947")
        );
        assert_eq!(
            with_port("[fd7a:115c:a1e0::1]:55123", 47947).as_deref(),
            Some("[fd7a:115c:a1e0::1]:47947")
        );
        assert_eq!(
            with_port("mac.tail1234.ts.net:55123", 47947).as_deref(),
            Some("mac.tail1234.ts.net:47947")
        );
        for bad in [
            "",
            "no-port",
            ":55123",
            "host:notaport",
            "fd7a::1",
            "host:99999",
        ] {
            assert_eq!(with_port(bad, 47947), None, "{bad}");
        }
    }

    #[test]
    fn accept_listen_port_is_optional_on_the_wire() {
        let old = r#"{"status":"accept","v":1,"ed25519_pubkey":"aa","label":"mac","pair_discovery_key":"bb"}"#;
        let PairResponse::Accept { listen_port, .. } =
            serde_json::from_str::<PairResponse>(old).expect("old inviter")
        else {
            panic!("accept");
        };
        assert_eq!(listen_port, None);

        let none = PairResponse::Accept {
            v: 1,
            ed25519_pubkey: "aa".into(),
            label: "mac".into(),
            pair_discovery_key: "bb".into(),
            vault_id: None,
            listen_port: None,
        };
        let json = serde_json::to_string(&none).expect("encode");
        assert!(!json.contains("listen_port"), "{json}");

        let some = PairResponse::Accept {
            v: 1,
            ed25519_pubkey: "aa".into(),
            label: "mac".into(),
            pair_discovery_key: "bb".into(),
            vault_id: None,
            listen_port: Some(47947),
        };
        let json = serde_json::to_string(&some).expect("encode");
        assert!(json.contains("\"listen_port\":47947"), "{json}");
    }
}
