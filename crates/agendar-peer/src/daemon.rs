use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::{ClientConnection, ServerConnection, StreamOwned};

use agendar_core::model::HostId;
use agendar_core::runtime::LocalPaths;
use agendar_core::vault::paths::Vault;

use crate::cert::extract_ed25519_pubkey;
use crate::config::{
    DEFAULT_LISTEN_PORT, PeerConfig, PeerIdentity, PeerStore, PinnedPeer, ensure_peer_cache_dir,
};
use crate::gc::{purge_peer_cache, run_overlay_gc};
use crate::mdns::{
    MDNS_MULTICAST_V4, MDNS_PORT, bind_mdns_socket, build_announcement_packet, build_query_packet,
    compute_rotating_tag, current_window, match_announcement, now_unix_secs,
    parse_announcement_packet,
};
use crate::pairing::detect_lan_ipv4;
use crate::sync::{SyncContext, run_peer_session_with_cancel};
use crate::tls::{build_mtls_client_config, build_mtls_server_config, peer_server_name};
use crate::{HANDSHAKE_TIMEOUT, MAX_UNAUTH_HANDSHAKES, PeerError, Result};

const GC_INTERVAL: Duration = Duration::from_secs(30);
const MDNS_ANNOUNCE_INTERVAL: Duration = Duration::from_secs(15);
const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct DaemonOptions {
    pub bind_addr: SocketAddr,
    pub enable_mdns: bool,
    pub gc_interval: Duration,
}

impl DaemonOptions {
    pub fn from_config(cfg: &PeerConfig) -> Self {
        Self {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), cfg.listen_port),
            enable_mdns: true,
            gc_interval: GC_INTERVAL,
        }
    }

    pub fn loopback(port: u16) -> Self {
        Self {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            enable_mdns: false,
            gc_interval: GC_INTERVAL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionDirection {
    Inbound,
    Outbound,
}

struct ActiveSession {
    id: u64,
    direction: SessionDirection,
    cancel: Arc<AtomicBool>,
}

type ActivePeers = Arc<Mutex<HashMap<String, ActiveSession>>>;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

struct ActivePeerGuard {
    active_peers: ActivePeers,
    peer_id: String,
    session_id: u64,
    cancel: Arc<AtomicBool>,
}

impl ActivePeerGuard {
    fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.cancel
    }
}

impl Drop for ActivePeerGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.active_peers.lock()
            && guard
                .get(&self.peer_id)
                .is_some_and(|s| s.id == self.session_id)
        {
            guard.remove(&self.peer_id);
        }
    }
}

fn try_claim_outbound(active_peers: &ActivePeers, peer_id: &str) -> Option<ActivePeerGuard> {
    let mut guard = active_peers.lock().ok()?;
    if guard.contains_key(peer_id) {
        return None;
    }
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    guard.insert(
        peer_id.to_owned(),
        ActiveSession {
            id: session_id,
            direction: SessionDirection::Outbound,
            cancel: Arc::clone(&cancel),
        },
    );
    Some(ActivePeerGuard {
        active_peers: Arc::clone(active_peers),
        peer_id: peer_id.to_owned(),
        session_id,
        cancel,
    })
}

fn try_claim_inbound(
    active_peers: &ActivePeers,
    local_peer_id: &str,
    remote_peer_id: &str,
) -> Option<ActivePeerGuard> {
    let mut guard = active_peers.lock().ok()?;
    if let Some(existing) = guard.get(remote_peer_id) {
        if existing.direction == SessionDirection::Outbound && local_peer_id < remote_peer_id {
            return None;
        }
        existing.cancel.store(true, Ordering::SeqCst);
    }
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    guard.insert(
        remote_peer_id.to_owned(),
        ActiveSession {
            id: session_id,
            direction: SessionDirection::Inbound,
            cancel: Arc::clone(&cancel),
        },
    );
    Some(ActivePeerGuard {
        active_peers: Arc::clone(active_peers),
        peer_id: remote_peer_id.to_owned(),
        session_id,
        cancel,
    })
}

#[derive(Clone)]
struct Pairings {
    local: LocalPaths,
    store: Arc<RwLock<PeerStore>>,
    active: ActivePeers,
    ctx: SyncContext,
}

impl Pairings {
    fn reload(&self) {
        let Ok(fresh) = PeerStore::load(&self.local) else {
            return;
        };
        if let Ok(mut store) = self.store.write() {
            *store = fresh;
        }
        self.cancel_sessions(|peer_id| !self.allows(peer_id));
    }

    fn allows(&self, peer_id: &str) -> bool {
        self.store.read().is_ok_and(|store| {
            store
                .peers
                .iter()
                .any(|peer| peer.peer_id == peer_id && peer.allows_vault(self.ctx.vault.id()))
        })
    }

    fn cancel_sessions(&self, ended: impl Fn(&str) -> bool) {
        let Ok(active) = self.active.lock() else {
            return;
        };
        for (peer_id, session) in active.iter() {
            if ended(peer_id) {
                session.cancel.store(true, Ordering::SeqCst);
            }
        }
    }

    fn run_session(&self, claimed: ActivePeerGuard, session: impl FnOnce(&AtomicBool)) {
        if self.allows(&claimed.peer_id) {
            session(claimed.cancel_flag());
        }
        let removed = PeerStore::load(&self.local).is_ok_and(|store| {
            !store
                .peers
                .iter()
                .any(|peer| peer.peer_id == claimed.peer_id)
        });
        if removed {
            let cache_guard = self.ctx.lock_cache();
            let _ = purge_peer_cache(&self.local);
            drop(cache_guard);
            self.cancel_sessions(|_| true);
        }
    }
}

#[derive(Debug)]
pub struct DaemonLock {
    _file: File,
}

impl DaemonLock {
    pub fn lock_path(local: &LocalPaths) -> PathBuf {
        local.data_root().join("peer-daemon.lock")
    }

    pub fn acquire(local: &LocalPaths) -> Result<Self> {
        local.validate_not_a_vault()?;
        let path = Self::lock_path(local);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(PeerError::Io(std::io::Error::new(
                std::io::ErrorKind::ResourceBusy,
                format!(
                    "another Agendar peer daemon already runs for this data dir ({})",
                    path.display()
                ),
            ))),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DaemonStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub pid: u32,
    pub at: String,
}

impl DaemonStatus {
    pub fn status_path(local: &LocalPaths) -> PathBuf {
        local.data_root().join("peer-daemon-status.json")
    }

    pub fn load(local: &LocalPaths) -> Result<Option<Self>> {
        match std::fs::read(Self::status_path(local)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn record(
        local: &LocalPaths,
        state: &str,
        listen_addr: Option<SocketAddr>,
        error: Option<&PeerError>,
    ) {
        let status = Self {
            state: state.to_owned(),
            listen_addr: listen_addr.map(|a| a.to_string()),
            error: error.map(ToString::to_string),
            pid: std::process::id(),
            at: chrono::Utc::now().to_rfc3339(),
        };
        let _ = crate::config::write_json_atomic_restricted(&Self::status_path(local), &status);
    }

    fn record_failure(local: &LocalPaths, error: &PeerError) {
        let state = match error {
            PeerError::Io(io) if io.kind() == std::io::ErrorKind::ResourceBusy => "locked",
            _ => "error",
        };
        Self::record(local, state, None, Some(error));
    }
}

pub struct PeerDaemon {
    local: LocalPaths,
    _lock: DaemonLock,
    local_addr: SocketAddr,
    peer_cache_dir: PathBuf,
    active_peers: ActivePeers,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    dirty_gen: Arc<AtomicU64>,
    relay_scans: Arc<AtomicU64>,
}

impl PeerDaemon {
    pub fn start_if_enabled(
        local: &LocalPaths,
        vault: Vault,
        local_host: HostId,
    ) -> Result<Option<Self>> {
        let mut cfg = PeerConfig::load(local)?;
        if !cfg.enabled {
            return Ok(None);
        }
        let store = PeerStore::load(local)?;
        if store.is_empty() {
            return Ok(None);
        }
        if cfg.listen_port == 0 {
            cfg.listen_port = DEFAULT_LISTEN_PORT;
            cfg.save(local)?;
        }
        let opts = DaemonOptions::from_config(&cfg);
        Self::start(local, vault, local_host, opts).map(Some)
    }

    pub fn start(
        local: &LocalPaths,
        vault: Vault,
        local_host: HostId,
        options: DaemonOptions,
    ) -> Result<Self> {
        match Self::start_inner(local, vault, local_host, options) {
            Ok(daemon) => {
                DaemonStatus::record(local, "running", Some(daemon.local_addr), None);
                Ok(daemon)
            }
            Err(error) => {
                DaemonStatus::record_failure(local, &error);
                Err(error)
            }
        }
    }

    fn start_inner(
        local: &LocalPaths,
        vault: Vault,
        local_host: HostId,
        options: DaemonOptions,
    ) -> Result<Self> {
        let lock = DaemonLock::acquire(local)?;
        let store = PeerStore::load(local)?;
        if store.is_empty() {
            return Err(PeerError::Validation(
                "cannot start peer daemon with zero paired peers".into(),
            ));
        }
        let identity = PeerIdentity::load_or_create(local)?;
        let peer_cache_dir = ensure_peer_cache_dir(local, &vault)?;
        let ctx = SyncContext::new(vault, local_host, peer_cache_dir.clone())?;
        let dirty_gen = ctx.dirty_gen();
        let relay_scans = ctx.relay_scans();

        let listener = TcpListener::bind(options.bind_addr).map_err(|e| {
            PeerError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot listen on {}: {e}", options.bind_addr),
            ))
        })?;
        listener.set_nonblocking(true)?;
        let local_addr = listener.local_addr()?;

        let peers = Arc::new(RwLock::new(store));
        let server_tls = build_mtls_server_config(&identity, Arc::clone(&peers))?;
        let stop = Arc::new(AtomicBool::new(false));
        let active_peers: ActivePeers = Arc::new(Mutex::new(HashMap::new()));
        let unauth_inflight = Arc::new(AtomicUsize::new(0));

        let pairings = Pairings {
            local: local.clone(),
            store: peers,
            active: Arc::clone(&active_peers),
            ctx: ctx.clone(),
        };

        let mut threads = Vec::new();

        {
            let accept_ctx = AcceptContext {
                server_tls: Arc::clone(&server_tls),
                local_peer_id: identity.peer_id.clone(),
                pairings: pairings.clone(),
                unauth_inflight: Arc::clone(&unauth_inflight),
                stop: Arc::clone(&stop),
            };
            threads.push(thread::spawn(move || {
                accept_loop(listener, accept_ctx);
            }));
        }

        {
            let stop = Arc::clone(&stop);
            let identity = identity.clone();
            let pairings = pairings.clone();
            threads.push(thread::spawn(move || {
                static_dial_loop(identity, pairings, stop);
            }));
        }

        if options.enable_mdns {
            let stop = Arc::clone(&stop);
            let identity = identity.clone();
            let listen_port = local_addr.port();
            threads.push(thread::spawn(move || {
                mdns_loop(listen_port, identity, pairings, stop);
            }));
        }

        {
            let stop = Arc::clone(&stop);
            let ctx = ctx.clone();
            let interval = options.gc_interval;
            threads.push(thread::spawn(move || {
                let mut next = Instant::now() + interval;
                while !stop.load(Ordering::Relaxed) {
                    if Instant::now() >= next {
                        let _cache_guard = ctx.lock_cache();
                        let _ = run_overlay_gc(&ctx.vault, &ctx.peer_cache_dir);
                        drop(_cache_guard);
                        next = Instant::now() + interval;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }));
        }

        Ok(Self {
            local: local.clone(),
            _lock: lock,
            local_addr,
            peer_cache_dir,
            active_peers,
            stop,
            threads,
            dirty_gen,
            relay_scans,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn peer_cache_dir(&self) -> &PathBuf {
        &self.peer_cache_dir
    }

    pub fn notify_dirty(&self) {
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn dirty_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.dirty_gen)
    }

    pub fn relay_scans(&self) -> u64 {
        self.relay_scans.load(Ordering::Relaxed)
    }

    pub fn active_session_count(&self) -> usize {
        self.active_peers.lock().map(|m| m.len()).unwrap_or(0)
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        let was_running = !self.stop.swap(true, Ordering::SeqCst);
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
        if was_running {
            DaemonStatus::record(&self.local, "stopped", None, None);
        }
    }
}

impl Drop for PeerDaemon {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

pub fn connect_and_sync(
    identity: &PeerIdentity,
    peer: &PinnedPeer,
    addr: &str,
    ctx: &SyncContext,
    stop: &Arc<AtomicBool>,
) -> Result<()> {
    let never_cancel = AtomicBool::new(false);
    connect_and_sync_with_cancel(identity, peer, addr, ctx, stop, &never_cancel)
}

fn connect_and_sync_with_cancel(
    identity: &PeerIdentity,
    peer: &PinnedPeer,
    addr: &str,
    ctx: &SyncContext,
    stop: &Arc<AtomicBool>,
    cancel: &AtomicBool,
) -> Result<()> {
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let expected_pubkey = peer.pubkey_bytes()?;
    let client_tls = build_mtls_client_config(identity, expected_pubkey)?;

    let sock_addr = addr
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| PeerError::Validation(format!("cannot resolve peer address: {addr}")))?;
    let mut stream = TcpStream::connect_timeout(&sock_addr, HANDSHAKE_TIMEOUT)?;

    let mut conn = ClientConnection::new(client_tls, peer_server_name())?;
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    while conn.is_handshaking() {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(PeerError::Protocol("TLS handshake timed out".into()));
        };
        if remaining.is_zero() {
            return Err(PeerError::Protocol("TLS handshake timed out".into()));
        }
        stream.set_read_timeout(Some(remaining))?;
        stream.set_write_timeout(Some(remaining))?;
        conn.complete_io(&mut stream)?;
    }

    let mut tls = StreamOwned::new(conn, stream);
    run_peer_session_with_cancel(ctx, peer, &mut tls, stop, cancel)
}

struct HandshakePermit {
    counter: Arc<AtomicUsize>,
}

impl Drop for HandshakePermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire_handshake(counter: &Arc<AtomicUsize>) -> Option<HandshakePermit> {
    let mut cur = counter.load(Ordering::SeqCst);
    loop {
        if cur >= MAX_UNAUTH_HANDSHAKES {
            return None;
        }
        match counter.compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => {
                return Some(HandshakePermit {
                    counter: Arc::clone(counter),
                });
            }
            Err(observed) => cur = observed,
        }
    }
}

struct AcceptContext {
    server_tls: Arc<rustls::ServerConfig>,
    local_peer_id: String,
    pairings: Pairings,
    unauth_inflight: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

fn accept_loop(listener: TcpListener, state: AcceptContext) {
    while !state.stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((mut stream, _addr)) => {
                state.pairings.reload();
                let Some(permit) = try_acquire_handshake(&state.unauth_inflight) else {
                    drop(stream);
                    continue;
                };
                let server_tls = Arc::clone(&state.server_tls);
                let local_peer_id = state.local_peer_id.clone();
                let pairings = state.pairings.clone();
                let stop = Arc::clone(&state.stop);
                thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);

                    let Ok(mut conn) = ServerConnection::new(server_tls) else {
                        return;
                    };
                    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
                    while conn.is_handshaking() {
                        let Some(remaining) = deadline.checked_duration_since(Instant::now())
                        else {
                            return;
                        };
                        if remaining.is_zero() {
                            return;
                        }
                        if stream.set_read_timeout(Some(remaining)).is_err()
                            || stream.set_write_timeout(Some(remaining)).is_err()
                        {
                            return;
                        }
                        if conn.complete_io(&mut stream).is_err() {
                            return;
                        }
                    }
                    drop(permit);

                    let Some(peer_certs) = conn.peer_certificates() else {
                        return;
                    };
                    let Some(end_entity) = peer_certs.first() else {
                        return;
                    };
                    let Ok(pubkey) = extract_ed25519_pubkey(end_entity) else {
                        return;
                    };
                    let peer = {
                        let Ok(guard) = pairings.store.read() else {
                            return;
                        };
                        guard.find_by_pubkey(&pubkey).cloned()
                    };
                    let Some(peer) = peer else {
                        return;
                    };

                    let Some(active_guard) =
                        try_claim_inbound(&pairings.active, &local_peer_id, &peer.peer_id)
                    else {
                        return;
                    };

                    let mut tls = StreamOwned::new(conn, stream);
                    pairings.run_session(active_guard, |cancel| {
                        let _ = run_peer_session_with_cancel(
                            &pairings.ctx,
                            &peer,
                            &mut tls,
                            &stop,
                            cancel,
                        );
                    });
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

fn static_dial_loop(identity: PeerIdentity, pairings: Pairings, stop: Arc<AtomicBool>) {
    let mut backoffs: HashMap<String, (Duration, Instant)> = HashMap::new();
    let mut next_reload = Instant::now() + Duration::from_secs(2);

    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= next_reload {
            pairings.reload();
            next_reload = Instant::now() + Duration::from_secs(2);
        }
        let static_peers: Vec<(PinnedPeer, String)> = pairings
            .store
            .read()
            .map(|guard| {
                guard
                    .peers
                    .iter()
                    .filter_map(|p| p.static_addr.as_ref().map(|a| (p.clone(), a.clone())))
                    .collect()
            })
            .unwrap_or_default();

        let now = Instant::now();
        for (peer, addr) in static_peers {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if let Some((_, retry_at)) = backoffs.get(&peer.peer_id)
                && now < *retry_at
            {
                continue;
            }
            let Some(active_guard) = try_claim_outbound(&pairings.active, &peer.peer_id) else {
                continue;
            };

            let delay = backoffs
                .get(&peer.peer_id)
                .map(|(d, _)| (*d * 2).min(MAX_BACKOFF))
                .unwrap_or(INITIAL_BACKOFF);
            backoffs.insert(peer.peer_id.clone(), (delay, Instant::now() + delay));

            let identity = identity.clone();
            let pairings = pairings.clone();
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                pairings.run_session(active_guard, |cancel| {
                    let _ = connect_and_sync_with_cancel(
                        &identity,
                        &peer,
                        &addr,
                        &pairings.ctx,
                        &stop,
                        cancel,
                    );
                });
            });
        }

        thread::sleep(Duration::from_millis(100));
    }
}

fn mdns_loop(listen_port: u16, identity: PeerIdentity, pairings: Pairings, stop: Arc<AtomicBool>) {
    let Ok(sock) = bind_mdns_socket() else {
        return;
    };
    let multicast_dest = SocketAddr::new(IpAddr::V4(MDNS_MULTICAST_V4), MDNS_PORT);
    let mut next_announce = Instant::now();
    let mut buf = [0u8; 2048];

    while !stop.load(Ordering::Relaxed) {
        let now_secs = now_unix_secs();
        if Instant::now() >= next_announce {
            let tags: Vec<String> = pairings
                .store
                .read()
                .map(|guard| {
                    let w = current_window(now_secs);
                    guard
                        .peers
                        .iter()
                        .filter_map(|p| p.discovery_key_bytes().ok())
                        .map(|k| compute_rotating_tag(&k, w))
                        .collect()
                })
                .unwrap_or_default();

            if !tags.is_empty() {
                if let Ok(pkt) = build_announcement_packet(listen_port, detect_lan_ipv4(), &tags) {
                    let _ = sock.send_to(&pkt, multicast_dest);
                }
                if let Ok(query) = build_query_packet() {
                    let _ = sock.send_to(&query, multicast_dest);
                }
            }
            next_announce = Instant::now() + MDNS_ANNOUNCE_INTERVAL;
        }

        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                if let Some(ann) = parse_announcement_packet(&buf[..n])
                    && ann.port != 0
                {
                    let matched = pairings.store.read().ok().and_then(|guard| {
                        match_announcement(&ann, src.ip(), &guard.peers, now_secs)
                            .map(|(p, addr)| (p.clone(), addr))
                    });
                    if let Some((peer, addr)) = matched
                        && let Some(active_guard) =
                            try_claim_outbound(&pairings.active, &peer.peer_id)
                    {
                        let identity = identity.clone();
                        let pairings = pairings.clone();
                        let stop = Arc::clone(&stop);
                        thread::spawn(move || {
                            pairings.run_session(active_guard, |cancel| {
                                let _ = connect_and_sync_with_cancel(
                                    &identity,
                                    &peer,
                                    &addr.to_string(),
                                    &pairings.ctx,
                                    &stop,
                                    cancel,
                                );
                            });
                        });
                    }
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}
