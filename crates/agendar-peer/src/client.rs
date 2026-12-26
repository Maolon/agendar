use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use rustls::{ClientConnection, StreamOwned};

use agendar_core::model::HostId;
use agendar_core::runtime::LocalPaths;
use agendar_core::vault::paths::Vault;

use crate::config::{PeerConfig, PeerIdentity, PeerStore, PinnedPeer, ensure_peer_cache_dir};
use crate::gc::run_overlay_gc;
use crate::protocol::{BlobGetMsg, Frame, write_frame};
use crate::sync::{
    DeltaOutcome, FRAME_IO_TIMEOUT, MAX_SEEDED_BLOB_GETS, PollFrame, SyncContext,
    apply_incoming_blob, apply_incoming_delta, build_local_hello, handle_blob_get,
    init_send_offsets, missing_cached_blob_requests, read_frame_blocking, read_frame_poll_with,
    send_relay_deltas_counted, validate_hello,
};
use crate::tls::{build_mtls_client_config, peer_server_name};
use crate::{HANDSHAKE_TIMEOUT, PeerError, Result};

pub const MIN_SYNC_TIMEOUT: Duration = Duration::from_millis(500);
pub const MAX_SYNC_TIMEOUT: Duration = Duration::from_secs(30);
pub const CONNECT_BUDGET: Duration = Duration::from_secs(2);
pub const PULL_QUIET: Duration = Duration::from_millis(350);
pub const PUSH_QUIET: Duration = Duration::from_millis(250);
pub const PUSH_QUIET_IDLE: Duration = Duration::from_millis(150);
const MAX_QUIET: Duration = Duration::from_millis(1500);
const QUIET_POLL: Duration = Duration::from_millis(80);
const DRAIN_POLL: Duration = Duration::from_millis(2);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncOnceReport {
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

pub fn sync_once(
    local: &LocalPaths,
    vault: &Vault,
    local_host: &HostId,
    pull: bool,
    timeout: Duration,
) -> Result<SyncOnceReport> {
    let cfg = PeerConfig::load(local)?;
    if !cfg.enabled {
        return Ok(SyncOnceReport::default());
    }
    let identity = PeerIdentity::load_or_create(local)?;
    let store = PeerStore::load(local)?;
    let eligible: Vec<(PinnedPeer, String)> = store
        .peers
        .into_iter()
        .filter(|peer| peer.allows_vault(vault.id()))
        .filter_map(|peer| {
            let addr = peer.static_addr.as_deref()?.trim().to_owned();
            (!addr.is_empty()).then_some((peer, addr))
        })
        .collect();
    let mut report = SyncOnceReport {
        enabled: true,
        ..SyncOnceReport::default()
    };
    if eligible.is_empty() {
        return Ok(report);
    }

    let peer_cache_dir = ensure_peer_cache_dir(local, vault)?;
    let ctx = SyncContext::new(vault.clone(), local_host.clone(), peer_cache_dir)?;
    let deadline = Instant::now() + timeout.clamp(MIN_SYNC_TIMEOUT, MAX_SYNC_TIMEOUT);

    for (peer, addr) in eligible {
        if Instant::now() >= deadline {
            break;
        }
        let mut outcome = PeerSyncOutcome {
            peer_id: peer.peer_id.clone(),
            label: peer.label.clone(),
            addr: addr.clone(),
            ..PeerSyncOutcome::default()
        };
        if let Err(error) = sync_peer(&ctx, &identity, &peer, &addr, pull, deadline, &mut outcome) {
            outcome.error = Some(error.to_string());
        }
        report.peers_tried += 1;
        if outcome.connected && outcome.error.is_none() {
            report.peers_synced += 1;
        }
        report.deltas_sent = report.deltas_sent.saturating_add(outcome.deltas_sent);
        report.bytes_sent = report.bytes_sent.saturating_add(outcome.bytes_sent);
        report.deltas_received = report
            .deltas_received
            .saturating_add(outcome.deltas_received);
        report.bytes_received = report.bytes_received.saturating_add(outcome.bytes_received);
        report.blobs_received = report.blobs_received.saturating_add(outcome.blobs_received);
        report.outcomes.push(outcome);
    }

    if report.deltas_received > 0 || report.blobs_received > 0 {
        let _cache_guard = ctx.lock_cache();
        let _ = run_overlay_gc(&ctx.vault, &ctx.peer_cache_dir);
    }
    Ok(report)
}

fn remaining(deadline: Instant, cap: Duration) -> Option<Duration> {
    let left = deadline.checked_duration_since(Instant::now())?;
    (!left.is_zero()).then(|| left.min(cap))
}

fn timed_out(what: &str) -> PeerError {
    PeerError::Io(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!("{what} timed out"),
    ))
}

fn connect(addr: &str, deadline: Instant) -> Result<TcpStream> {
    let resolved: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
    if resolved.is_empty() {
        return Err(PeerError::Validation(format!(
            "cannot resolve peer address: {addr}"
        )));
    }
    let connect_deadline = Instant::now()
        + CONNECT_BUDGET.min(
            deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_default(),
        );
    let mut last_error = None;
    for sock_addr in resolved {
        let Some(budget) = remaining(connect_deadline, CONNECT_BUDGET) else {
            break;
        };
        match TcpStream::connect_timeout(&sock_addr, budget) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(match last_error {
        Some(error) => PeerError::Io(error),
        None => timed_out("connect"),
    })
}

fn set_timeouts(stream: &TcpStream, timeout: Duration) -> Result<()> {
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(())
}

fn sync_peer(
    ctx: &SyncContext,
    identity: &PeerIdentity,
    peer: &PinnedPeer,
    addr: &str,
    pull: bool,
    deadline: Instant,
    outcome: &mut PeerSyncOutcome,
) -> Result<()> {
    let client_tls = build_mtls_client_config(identity, peer.pubkey_bytes()?)?;
    let mut stream = connect(addr, deadline)?;
    let _ = stream.set_nodelay(true);

    let mut conn = ClientConnection::new(client_tls, peer_server_name())?;
    let handshake_deadline = deadline.min(Instant::now() + HANDSHAKE_TIMEOUT);
    while conn.is_handshaking() {
        let budget = remaining(handshake_deadline, HANDSHAKE_TIMEOUT)
            .ok_or_else(|| timed_out("TLS handshake"))?;
        set_timeouts(&stream, budget)?;
        conn.complete_io(&mut stream)?;
    }
    let mut tls = StreamOwned::new(conn, stream);

    let result = run_session(ctx, peer, &mut tls, pull, deadline, outcome);

    let _ = tls.sock.set_write_timeout(Some(CLOSE_TIMEOUT));
    tls.conn.send_close_notify();
    let _ = tls.flush();
    let _ = tls.sock.shutdown(Shutdown::Both);
    result
}

fn run_session(
    ctx: &SyncContext,
    peer: &PinnedPeer,
    tls: &mut StreamOwned<ClientConnection, TcpStream>,
    pull: bool,
    deadline: Instant,
    outcome: &mut PeerSyncOutcome,
) -> Result<()> {
    let budget = remaining(deadline, HANDSHAKE_TIMEOUT).ok_or_else(|| timed_out("HELLO"))?;
    set_timeouts(&tls.sock, budget)?;
    let hello_sent = Instant::now();
    write_frame(tls, &Frame::Hello(build_local_hello(ctx)?))?;
    let remote_hello = match read_frame_blocking(tls)? {
        Some(Frame::Hello(hello)) => hello,
        Some(_) => {
            return Err(PeerError::Protocol(
                "expected HELLO as first frame after TLS handshake".into(),
            ));
        }
        None => {
            return Err(PeerError::Protocol(
                "peer closed the connection before HELLO".into(),
            ));
        }
    };
    let rtt = hello_sent.elapsed();
    let remote_host = validate_hello(ctx, peer, &remote_hello)?;
    outcome.connected = true;

    let mut remote_watermarks = remote_hello.watermarks;
    let mut send_offsets = init_send_offsets(ctx, &remote_host, &remote_watermarks)?;
    let mut pending_blob_gets: VecDeque<BlobGetMsg> = if pull {
        missing_cached_blob_requests(ctx, MAX_SEEDED_BLOB_GETS).into()
    } else {
        VecDeque::new()
    };
    let mut expected_blobs: HashMap<String, String> = HashMap::new();
    let rtt_floor = rtt.saturating_mul(2).min(MAX_QUIET);

    let mut push_done = false;
    let mut last_frame = Instant::now();
    loop {
        if Instant::now() >= deadline {
            break;
        }

        if !push_done {
            set_timeouts(&tls.sock, FRAME_IO_TIMEOUT.min(remaining_or_min(deadline)))?;
            let stats = send_relay_deltas_counted(
                ctx,
                &remote_host,
                &remote_watermarks,
                &mut send_offsets,
                tls,
            )?;
            outcome.deltas_sent = outcome.deltas_sent.saturating_add(stats.deltas);
            outcome.bytes_sent = outcome.bytes_sent.saturating_add(stats.bytes);
            if !stats.progressed {
                push_done = true;
                last_frame = Instant::now();
            }
        }

        if pull {
            while let Some(req) = pending_blob_gets.pop_front() {
                expected_blobs.insert(req.rel_path.clone(), req.expected_sha256.clone());
                write_frame(tls, &Frame::BlobGet(req))?;
            }
        }

        let poll = if push_done {
            let quiet = if pull {
                PULL_QUIET
            } else if outcome.deltas_sent == 0 {
                PUSH_QUIET_IDLE
            } else {
                PUSH_QUIET
            }
            .max(rtt_floor);
            let waiting_for_blobs = pull && !expected_blobs.is_empty();
            if last_frame.elapsed() >= quiet && !waiting_for_blobs {
                break;
            }
            QUIET_POLL
        } else {
            DRAIN_POLL
        };
        let Some(poll) = remaining(deadline, poll) else {
            break;
        };
        tls.sock.set_read_timeout(Some(poll))?;

        let frame = match read_frame_poll_with(tls, poll)? {
            PollFrame::Timeout => continue,
            PollFrame::Eof => break,
            PollFrame::Frame(frame) => frame,
        };
        last_frame = Instant::now();
        match frame {
            Frame::Hello(updated) => {
                let updated_host = validate_hello(ctx, peer, &updated)?;
                if updated_host != remote_host {
                    return Err(PeerError::Protocol(format!(
                        "mid-session HELLO changed host_id from {remote_host} to {updated_host}"
                    )));
                }
                remote_watermarks = updated.watermarks;
                send_offsets = init_send_offsets(ctx, &remote_host, &remote_watermarks)?;
                push_done = false;
            }
            Frame::Delta(delta) => {
                if !pull {
                    continue;
                }
                match apply_incoming_delta(ctx, &remote_host, &delta)? {
                    DeltaOutcome::Applied { new_blob_requests } => {
                        outcome.deltas_received = outcome.deltas_received.saturating_add(1);
                        outcome.bytes_received = outcome
                            .bytes_received
                            .saturating_add(delta.bytes.len() as u64);
                        let end = delta.byte_start.saturating_add(delta.bytes.len() as u64);
                        send_offsets
                            .entry(delta.rel_path.clone())
                            .and_modify(|offset| *offset = (*offset).max(end))
                            .or_insert(end);
                        for req in new_blob_requests {
                            if !expected_blobs.contains_key(&req.rel_path)
                                && !pending_blob_gets.iter().any(|p| p.rel_path == req.rel_path)
                            {
                                pending_blob_gets.push_back(req);
                            }
                        }
                    }
                    DeltaOutcome::NeedResync => {
                        write_frame(tls, &Frame::Hello(build_local_hello(ctx)?))?;
                    }
                }
            }
            Frame::BlobGet(req) => {
                let resp = handle_blob_get(ctx, &req)?;
                write_frame(tls, &Frame::BlobData(resp))?;
            }
            Frame::BlobData(data) => {
                let Some(expected) = expected_blobs.remove(&data.rel_path) else {
                    return Err(PeerError::Protocol(format!(
                        "unsolicited BLOB_DATA rejected: {}",
                        data.rel_path
                    )));
                };
                let found = !data.bytes.is_empty();
                apply_incoming_blob(ctx, &remote_host, &data, &expected)?;
                if found {
                    outcome.blobs_received = outcome.blobs_received.saturating_add(1);
                    outcome.bytes_received = outcome
                        .bytes_received
                        .saturating_add(data.bytes.len() as u64);
                }
            }
        }
    }
    Ok(())
}

fn remaining_or_min(deadline: Instant) -> Duration {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
        .unwrap_or(Duration::from_millis(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_is_capped_and_none_once_past() {
        let far = Instant::now() + Duration::from_secs(60);
        assert_eq!(
            remaining(far, Duration::from_secs(2)),
            Some(Duration::from_secs(2))
        );
        let past = Instant::now()
            .checked_sub(Duration::from_millis(1))
            .expect("past");
        assert_eq!(remaining(past, Duration::from_secs(2)), None);
        assert!(remaining_or_min(past) > Duration::ZERO);
    }

    #[test]
    fn disabled_config_dials_nothing() {
        use agendar_core::runtime::HostIdentity;
        use agendar_core::vault::writer::{Clock, SystemClock, UlidIdSource};

        let dir = tempfile::tempdir().expect("tempdir");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).expect("data dir");
        let local = LocalPaths::new(&data).expect("local");
        let vault =
            Vault::init(&dir.path().join("vault"), &SystemClock, &mut UlidIdSource).expect("vault");
        let host = HostIdentity::load_or_create(local.data_root(), SystemClock.now())
            .expect("identity")
            .host;
        let report =
            sync_once(&local, &vault, &host, true, Duration::from_secs(1)).expect("disabled");
        assert_eq!(report, SyncOnceReport::default());
        assert!(!PeerIdentity::identity_path(&local).exists());
        assert!(!local.peer_cache_dir(vault.id()).exists());
    }
}
