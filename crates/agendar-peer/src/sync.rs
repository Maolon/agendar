use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpStream;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rustls::{ConnectionCommon, SideData, StreamOwned};

use agendar_core::index::source_reads::{content_not_local, placeholder_bits};
use agendar_core::model::{BlobExt, HostId, MAX_BLOB_BYTES, ProjectSlug, Sha256, SourcePath};
use agendar_core::vault::paths::{
    Vault, blob_relative_path, contained_path, validate_overlay_root,
};
use agendar_core::vault::reader::read_complete_lines;

use crate::config::PinnedPeer;
use crate::duplex::Duplex;
use crate::gc::hash_prefix;
use crate::protocol::{
    BlobDataMsg, BlobGetMsg, DeltaMsg, Frame, HelloMsg, decode_frame, write_frame,
};
use crate::{HANDSHAKE_TIMEOUT, MAX_FRAME_BYTES, PROTOCOL_VERSION, PeerError, Result};

const DELTA_CHUNK_BYTES: usize = 256 * 1024;
const MAX_DELTA_BYTES: u64 = MAX_SERVED_BLOB_BYTES;
const SEND_PASS_BYTES: u64 = 4 * 1024 * 1024;
pub(crate) const POLL_TIMEOUT: Duration = Duration::from_millis(80);
pub(crate) const FRAME_IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct SyncContext {
    pub vault: Vault,
    pub local_host: HostId,
    pub peer_cache_dir: PathBuf,
    cache_lock: Arc<Mutex<()>>,
    dirty_gen: Arc<AtomicU64>,
    relay_scans: Arc<AtomicU64>,
}

impl SyncContext {
    pub fn new(vault: Vault, local_host: HostId, peer_cache_dir: PathBuf) -> Result<Self> {
        let validated = validate_overlay_root(vault.root(), &peer_cache_dir)?;
        Ok(Self {
            vault,
            local_host,
            peer_cache_dir: validated,
            cache_lock: Arc::new(Mutex::new(())),
            dirty_gen: Arc::new(AtomicU64::new(0)),
            relay_scans: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn notify_dirty(&self) {
        self.dirty_gen.fetch_add(1, Ordering::Release);
    }

    pub fn dirty_gen(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.dirty_gen)
    }

    pub fn relay_scans(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.relay_scans)
    }

    fn dirty_now(&self) -> u64 {
        self.dirty_gen.load(Ordering::Acquire)
    }

    pub(crate) fn lock_cache(&self) -> MutexGuard<'_, ()> {
        self.cache_lock.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(crate) fn scan_interval(idle_scans: u32) -> Duration {
    match idle_scans {
        0..=5 => Duration::from_millis(80),
        6..=10 => Duration::from_millis(250),
        11..=15 => Duration::from_millis(500),
        16..=20 => Duration::from_millis(1000),
        _ => Duration::from_millis(2000),
    }
}

#[derive(Debug)]
pub(crate) struct ScanPacer {
    last_scan_at: Option<Instant>,
    last_dirty: u64,
    idle_scans: u32,
}

impl ScanPacer {
    pub(crate) fn new(dirty: u64) -> Self {
        Self {
            last_scan_at: None,
            last_dirty: dirty,
            idle_scans: 0,
        }
    }

    pub(crate) fn due(&self, dirty: u64, now: Instant) -> bool {
        match self.last_scan_at {
            None => true,
            Some(at) => {
                dirty != self.last_dirty
                    || now.saturating_duration_since(at) >= scan_interval(self.idle_scans)
            }
        }
    }

    pub(crate) fn scanned(&mut self, dirty: u64, sent_any: bool, now: Instant) {
        if sent_any || dirty != self.last_dirty {
            self.idle_scans = 0;
        } else {
            self.idle_scans = self.idle_scans.saturating_add(1);
        }
        self.last_dirty = dirty;
        self.last_scan_at = Some(now);
    }

    pub(crate) fn activity(&mut self) {
        self.idle_scans = 0;
    }

    pub(crate) fn rescan(&mut self) {
        self.last_scan_at = None;
        self.idle_scans = 0;
    }

    #[cfg(test)]
    pub(crate) fn idle_scans(&self) -> u32 {
        self.idle_scans
    }
}

pub fn run_peer_session<C, S>(
    ctx: &SyncContext,
    peer: &PinnedPeer,
    tls: &mut StreamOwned<C, TcpStream>,
    stop: &Arc<AtomicBool>,
) -> Result<()>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    let never_cancel = AtomicBool::new(false);
    run_peer_session_with_cancel(ctx, peer, tls, stop, &never_cancel)
}

pub(crate) fn run_peer_session_with_cancel<C, S>(
    ctx: &SyncContext,
    peer: &PinnedPeer,
    tls: &mut StreamOwned<C, TcpStream>,
    stop: &Arc<AtomicBool>,
    cancel: &AtomicBool,
) -> Result<()>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return Ok(());
    }

    tls.sock.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    tls.sock.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;

    let local_hello = build_local_hello(ctx)?;
    write_frame(tls, &Frame::Hello(local_hello))?;

    let remote_hello = match read_frame_blocking(tls)? {
        Some(Frame::Hello(h)) => h,
        Some(_) => {
            return Err(PeerError::Protocol(
                "expected HELLO as first frame after TLS handshake".into(),
            ));
        }
        None => return Ok(()),
    };

    let remote_host = validate_hello(ctx, peer, &remote_hello)?;

    let tls = &mut Duplex::new(tls);
    let mut remote_watermarks = remote_hello.watermarks;
    let mut send_offsets = init_send_offsets(ctx, &remote_host, &remote_watermarks)?;
    let mut missing_blobs = MissingBlobs::default();
    let mut pending_blob_gets: VecDeque<BlobGetMsg> = missing_blobs.next_batch(ctx).into();
    let mut expected_blobs: HashMap<String, String> = HashMap::new();
    let mut blob_retries = BlobRetries::default();

    tls.sock().set_read_timeout(Some(POLL_TIMEOUT))?;
    tls.sock().set_write_timeout(Some(FRAME_IO_TIMEOUT))?;

    let mut pacer = ScanPacer::new(ctx.dirty_now());
    while !stop.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
        let dirty = ctx.dirty_now();
        if pacer.due(dirty, Instant::now()) {
            ctx.relay_scans.fetch_add(1, Ordering::Relaxed);
            let stats = send_relay_deltas(
                ctx,
                &remote_host,
                &remote_watermarks,
                &mut send_offsets,
                tls,
            )?;
            pacer.scanned(dirty, stats.deltas > 0, Instant::now());
            if stats.more {
                pacer.rescan();
            }
        }

        queue_blob_gets(
            blob_retries.take_due(ctx, Instant::now()),
            &expected_blobs,
            &mut pending_blob_gets,
        );
        if expected_blobs.is_empty() && pending_blob_gets.is_empty() {
            pending_blob_gets.extend(missing_blobs.next_batch(ctx));
        }
        while let Some(req) = pending_blob_gets.pop_front() {
            expected_blobs.insert(req.rel_path.clone(), req.expected_sha256.clone());
            write_frame(tls, &Frame::BlobGet(req))?;
        }

        match read_frame_poll(tls)? {
            PollFrame::Timeout => continue,
            PollFrame::Eof => break,
            PollFrame::Frame(frame) => match frame {
                Frame::Hello(updated) => {
                    let updated_host = validate_hello(ctx, peer, &updated)?;
                    if updated_host != remote_host {
                        return Err(PeerError::Protocol(format!(
                            "mid-session HELLO changed host_id from {remote_host} to {updated_host}"
                        )));
                    }
                    remote_watermarks = updated.watermarks;
                    send_offsets = init_send_offsets(ctx, &remote_host, &remote_watermarks)?;
                    pacer.rescan();
                }
                Frame::Delta(delta) => match apply_incoming_delta(ctx, &remote_host, &delta)? {
                    DeltaOutcome::Applied { new_blob_requests } => {
                        pacer.activity();
                        let end = delta.byte_start.saturating_add(delta.bytes.len() as u64);
                        send_offsets
                            .entry(delta.rel_path.clone())
                            .and_modify(|offset| *offset = (*offset).max(end))
                            .or_insert(end);
                        queue_blob_gets(new_blob_requests, &expected_blobs, &mut pending_blob_gets);
                    }
                    DeltaOutcome::NeedResync => {
                        let resync = build_local_hello(ctx)?;
                        write_frame(tls, &Frame::Hello(resync))?;
                    }
                },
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
                    apply_incoming_blob(ctx, &remote_host, &data, &expected)?;
                    let found = !data.bytes.is_empty();
                    blob_retries.answered(data.rel_path, expected, found, Instant::now());
                }
            },
        }
    }

    Ok(())
}

pub fn validate_hello(ctx: &SyncContext, peer: &PinnedPeer, remote: &HelloMsg) -> Result<HostId> {
    if remote.v != PROTOCOL_VERSION {
        return Err(PeerError::Protocol(format!(
            "unsupported protocol version {}",
            remote.v
        )));
    }
    if remote.vault_id != ctx.vault.id().as_str() {
        return Err(PeerError::Protocol(format!(
            "vault_id mismatch: local={} remote={}",
            ctx.vault.id().as_str(),
            remote.vault_id
        )));
    }
    if !peer.allows_vault(ctx.vault.id()) {
        return Err(PeerError::Protocol(format!(
            "peer {} is not authorized for vault {}",
            peer.peer_id,
            ctx.vault.id().as_str()
        )));
    }
    if remote.host_id == ctx.local_host.as_str() {
        return Err(PeerError::Protocol(format!(
            "colliding host_id rejected (Fail-Closed): {}",
            remote.host_id
        )));
    }
    let host_id = HostId::parse(&remote.host_id)
        .map_err(|e| PeerError::Protocol(format!("invalid remote host_id: {e}")))?;
    Ok(host_id)
}

pub fn validate_incoming_delta_path(rel_path: &str, local_host: &HostId) -> Result<SourcePath> {
    let parsed = parse_safe_source_path(rel_path)?;
    if parsed.writer.host() == local_host {
        return Err(PeerError::Validation(format!(
            "DELTA path host {} cannot overwrite local host {}",
            parsed.writer.host(),
            local_host
        )));
    }
    Ok(parsed)
}

fn parse_safe_source_path(rel_path: &str) -> Result<SourcePath> {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.contains('\\')
        || rel_path.contains('\0')
        || rel_path.contains("..")
    {
        return Err(PeerError::Validation(format!(
            "invalid DELTA relative path: {rel_path}"
        )));
    }
    SourcePath::from_relative_path(rel_path)
        .map_err(|e| PeerError::Validation(format!("DELTA path is not a valid SourcePath: {e}")))
}

fn parse_safe_blob_path(rel_path: &str) -> Result<(ProjectSlug, HostId, Sha256, BlobExt)> {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.contains('\\')
        || rel_path.contains('\0')
        || rel_path.contains("..")
    {
        return Err(PeerError::Validation(format!(
            "invalid blob relative path: {rel_path}"
        )));
    }
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() != 5 || parts[0] != "projects" || parts[3] != "blobs" {
        return Err(PeerError::Validation(format!(
            "blob path must be projects/<slug>/<host>/blobs/<sha256>.<ext>: {rel_path}"
        )));
    }
    let project = ProjectSlug::parse(parts[1])
        .map_err(|e| PeerError::Validation(format!("invalid blob project slug: {e}")))?;
    let host = HostId::parse(parts[2])
        .map_err(|e| PeerError::Validation(format!("invalid blob host id: {e}")))?;
    let (sha_str, ext_str) = parts[4]
        .rsplit_once('.')
        .ok_or_else(|| PeerError::Validation("blob filename missing extension".into()))?;
    let sha = Sha256::parse(sha_str)
        .map_err(|e| PeerError::Validation(format!("invalid blob sha256 in path: {e}")))?;
    let ext = parse_blob_ext(ext_str).ok_or_else(|| {
        PeerError::Validation(format!("invalid blob extension in path: {ext_str}"))
    })?;
    Ok((project, host, sha, ext))
}

fn parse_blob_ext(s: &str) -> Option<BlobExt> {
    match s {
        "bin" => Some(BlobExt::Bin),
        "txt" => Some(BlobExt::Txt),
        "md" => Some(BlobExt::Md),
        "html" => Some(BlobExt::Html),
        "png" => Some(BlobExt::Png),
        "jpg" => Some(BlobExt::Jpg),
        "webp" => Some(BlobExt::Webp),
        "gif" => Some(BlobExt::Gif),
        "mp4" => Some(BlobExt::Mp4),
        "webm" => Some(BlobExt::Webm),
        "svg" => Some(BlobExt::Svg),
        _ => None,
    }
}

pub fn apply_incoming_delta(
    ctx: &SyncContext,
    remote_host: &HostId,
    delta: &DeltaMsg,
) -> Result<DeltaOutcome> {
    let parsed = validate_incoming_delta_path(&delta.rel_path, &ctx.local_host)?;
    let origin_host = parsed.writer.host().clone();
    let target = contained_path(&ctx.peer_cache_dir, &delta.rel_path)?;

    if delta.bytes.is_empty() || !delta.bytes.ends_with(b"\n") {
        return Err(PeerError::Protocol(
            "DELTA payload must be non-empty and LF-terminated".into(),
        ));
    }

    let _cache_guard = ctx.lock_cache();

    let current_len = match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(PeerError::Validation(
                    "peer-cache target is not a regular file".into(),
                ));
            }
            meta.len()
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e.into()),
    };

    let vault_file = materialized_vault_file(ctx.vault.root(), &delta.rel_path);
    let vault_len = vault_file.as_ref().map_or(0, |(_, len)| *len);
    let delta_len = delta.bytes.len() as u64;
    let delta_end = delta.byte_start.checked_add(delta_len);

    let covered_by_vault = delta_end.is_some_and(|end| {
        end <= vault_len
            && vault_file.as_ref().is_some_and(|(vp, _)| {
                file_range_equals(vp, delta.byte_start, &delta.bytes).unwrap_or(false)
            })
    });

    let is_origin = &origin_host == remote_host;
    if !is_origin
        && let Some((vp, vlen)) = vault_file.as_ref()
        && !overlap_matches(vp, *vlen, delta.byte_start, &delta.bytes)?
    {
        return Err(relay_divergence(&origin_host, remote_host, &delta.rel_path));
    }

    let mut wrote = false;
    if delta.byte_start == current_len {
        if !(current_len == 0 && covered_by_vault) {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = OpenOptions::new().create(true).append(true).open(&target)?;
            file.write_all(&delta.bytes)?;
            file.sync_all()?;
            wrote = true;
        }
    } else if current_len == 0 && delta.byte_start > 0 && vault_len >= delta.byte_start {
        if !covered_by_vault {
            let (vp, _) = vault_file
                .as_ref()
                .expect("vault_len > 0 implies vault_file");
            let mut seeded = read_range(vp, 0, delta.byte_start)?;
            seeded.extend_from_slice(&delta.bytes);
            atomic_write_cache_file(&ctx.peer_cache_dir, &target, &seeded)?;
            wrote = true;
        }
    } else if delta.byte_start == 0 && current_len > 0 {
        if delta_len <= current_len && file_range_equals(&target, 0, &delta.bytes).unwrap_or(false)
        {
        } else if is_origin {
            atomic_write_cache_file(&ctx.peer_cache_dir, &target, &delta.bytes)?;
            wrote = true;
        } else if delta_len > current_len
            && file_range_equals(&target, 0, &delta.bytes[..current_len as usize]).unwrap_or(false)
        {
            let mut file = OpenOptions::new().append(true).open(&target)?;
            file.write_all(&delta.bytes[current_len as usize..])?;
            file.sync_all()?;
            wrote = true;
        } else {
            return Err(relay_divergence(&origin_host, remote_host, &delta.rel_path));
        }
    } else if let Some(end) = delta_end
        && end <= current_len
        && file_range_equals(&target, delta.byte_start, &delta.bytes).unwrap_or(false)
    {
    } else if covered_by_vault {
    } else {
        return Ok(DeltaOutcome::NeedResync);
    }

    if wrote {
        ctx.notify_dirty();
    }

    let new_blob_requests =
        extract_missing_blob_requests(ctx, &parsed.project, &origin_host, &delta.bytes);

    Ok(DeltaOutcome::Applied { new_blob_requests })
}

fn relay_divergence(origin: &HostId, relay: &HostId, rel_path: &str) -> PeerError {
    PeerError::Validation(format!(
        "relayed DELTA from {relay} for {origin}'s stream {rel_path} diverges from the bytes \
         already held: only the origin host may rewrite its stream"
    ))
}

fn overlap_matches(vault_path: &Path, vault_len: u64, offset: u64, bytes: &[u8]) -> Result<bool> {
    if offset >= vault_len {
        return Ok(true);
    }
    let overlap = usize::try_from((vault_len - offset).min(bytes.len() as u64))
        .map_err(|_| PeerError::Validation("segment overlap length overflow".into()))?;
    Ok(file_range_equals(vault_path, offset, &bytes[..overlap])?)
}

fn materialized_vault_file(vault_root: &Path, rel_path: &str) -> Option<(PathBuf, u64)> {
    let path = contained_path(vault_root, rel_path).ok()?;
    let meta = fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    if content_not_local(placeholder_bits(&meta)) {
        return None;
    }
    Some((path, meta.len()))
}

fn read_range(path: &Path, start: u64, end: u64) -> Result<Vec<u8>> {
    let len = usize::try_from(end - start)
        .map_err(|_| PeerError::Validation("segment range length overflow".into()))?;
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn file_range_equals(path: &Path, offset: u64, expected: &[u8]) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; expected.len()];
    file.read_exact(&mut buf)?;
    Ok(buf == expected)
}

fn atomic_write_cache_file(cache_root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    static CACHE_TMP_NONCE: AtomicU64 = AtomicU64::new(0);
    let nonce = CACHE_TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".delta-{}-{nonce}.tmp", std::process::id());
    let tmp_path = target.parent().unwrap_or(cache_root).join(tmp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp_path, target)?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeltaOutcome {
    Applied { new_blob_requests: Vec<BlobGetMsg> },
    NeedResync,
}

pub fn handle_blob_get(ctx: &SyncContext, req: &BlobGetMsg) -> Result<BlobDataMsg> {
    let (_project, _host, path_sha, _ext) = parse_safe_blob_path(&req.rel_path)?;
    let expected = Sha256::parse(&req.expected_sha256)
        .map_err(|e| PeerError::Validation(format!("invalid expected_sha256: {e}")))?;
    if path_sha != expected {
        return Err(PeerError::Validation(
            "BLOB_GET expected_sha256 does not match filename".into(),
        ));
    }

    let source_path =
        if let Some((vp, _)) = materialized_vault_file(ctx.vault.root(), &req.rel_path) {
            Some(vp)
        } else {
            let _cache_guard = ctx.lock_cache();
            let cp = contained_path(&ctx.peer_cache_dir, &req.rel_path)?;
            match fs::symlink_metadata(&cp) {
                Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => Some(cp),
                _ => None,
            }
        };

    let not_found = || BlobDataMsg {
        rel_path: req.rel_path.clone(),
        sha256: String::new(),
        bytes: Vec::new(),
    };
    let Some(path) = source_path else {
        return Ok(not_found());
    };

    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(not_found());
    }
    if meta.len() == 0 || meta.len() > MAX_BLOB_BYTES || meta.len() > MAX_SERVED_BLOB_BYTES {
        return Ok(not_found());
    }
    let bytes = fs::read(&path)?;
    let actual = Sha256::from_bytes(&bytes);
    if actual != expected {
        return Ok(not_found());
    }

    Ok(BlobDataMsg {
        rel_path: req.rel_path.clone(),
        sha256: actual.as_str().to_owned(),
        bytes,
    })
}

pub fn apply_incoming_blob(
    ctx: &SyncContext,
    _remote_host: &HostId,
    data: &BlobDataMsg,
    expected_sha256: &str,
) -> Result<()> {
    let (_project, blob_host, path_sha, _ext) = parse_safe_blob_path(&data.rel_path)?;
    if blob_host == ctx.local_host {
        return Err(PeerError::Validation(format!(
            "BLOB_DATA host {blob_host} cannot overwrite local host {}",
            ctx.local_host
        )));
    }
    if data.sha256.is_empty() && data.bytes.is_empty() {
        return Ok(());
    }
    let expected = Sha256::parse(expected_sha256)
        .map_err(|e| PeerError::Validation(format!("invalid expected_sha256: {e}")))?;
    if path_sha != expected {
        return Err(PeerError::Validation(
            "BLOB_DATA path sha256 does not match expected_sha256".into(),
        ));
    }
    if data.bytes.is_empty() || data.bytes.len() as u64 > MAX_BLOB_BYTES {
        return Err(PeerError::Validation(format!(
            "BLOB_DATA size {} outside 1..={MAX_BLOB_BYTES}",
            data.bytes.len()
        )));
    }
    let actual = Sha256::from_bytes(&data.bytes);
    if actual != expected || actual.as_str() != data.sha256 {
        return Err(PeerError::Validation(format!(
            "tampered BLOB_DATA rejected: expected {}, got {}",
            expected.as_str(),
            actual.as_str()
        )));
    }

    let _cache_guard = ctx.lock_cache();
    let target = contained_path(&ctx.peer_cache_dir, &data.rel_path)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    static BLOB_TMP_NONCE: AtomicU64 = AtomicU64::new(0);
    let nonce = BLOB_TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".blob-{}-{}-{nonce}.tmp",
        actual.as_str(),
        std::process::id()
    );
    let tmp_path = target
        .parent()
        .unwrap_or(&ctx.peer_cache_dir)
        .join(tmp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)?;
    file.write_all(&data.bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp_path, &target)?;
    Ok(())
}

pub(crate) fn build_local_hello(ctx: &SyncContext) -> Result<HelloMsg> {
    let _cache_guard = ctx.lock_cache();
    let mut watermarks = BTreeMap::new();
    collect_segment_watermarks(ctx.vault.root(), &ctx.local_host, true, &mut watermarks)?;
    collect_segment_watermarks(&ctx.peer_cache_dir, &ctx.local_host, false, &mut watermarks)?;
    Ok(HelloMsg {
        v: PROTOCOL_VERSION,
        vault_id: ctx.vault.id().as_str().to_owned(),
        host_id: ctx.local_host.as_str().to_owned(),
        watermarks,
    })
}

fn collect_segment_watermarks(
    root: &Path,
    skip_host: &HostId,
    skip_placeholders: bool,
    out: &mut BTreeMap<String, (u64, String)>,
) -> Result<()> {
    walk_segments(root, skip_host, skip_placeholders, |segment| {
        let len = segment.metadata.len();
        if out
            .get(&segment.rel_path)
            .is_some_and(|(existing_len, _)| *existing_len >= len)
        {
            return;
        }
        let Ok(prefix) = hash_prefix(&segment.path, len) else {
            return;
        };
        out.insert(segment.rel_path, (len, prefix));
    });
    Ok(())
}

pub(crate) fn init_send_offsets(
    ctx: &SyncContext,
    remote_host: &HostId,
    remote_watermarks: &BTreeMap<String, (u64, String)>,
) -> Result<HashMap<String, u64>> {
    let mut offsets = HashMap::new();
    for seg in list_relayable_segments(ctx, remote_host)? {
        let start = compute_initial_offset(&seg, &ctx.local_host, remote_watermarks);
        offsets.insert(seg.rel_path, start);
    }
    Ok(offsets)
}

fn compute_initial_offset(
    seg: &RelaySegment,
    local_host: &HostId,
    remote_watermarks: &BTreeMap<String, (u64, String)>,
) -> u64 {
    let Some((peer_offset, peer_prefix_sha)) = remote_watermarks.get(&seg.rel_path) else {
        return 0;
    };
    if *peer_offset == 0 {
        return 0;
    }
    if seg.len >= *peer_offset {
        if let Ok(local_prefix) = hash_prefix(&seg.path, *peer_offset)
            && local_prefix == *peer_prefix_sha
        {
            return *peer_offset;
        }
        if &seg.origin_host == local_host || seg.len > *peer_offset {
            return 0;
        }
        return seg.len;
    }
    if &seg.origin_host == local_host {
        0
    } else {
        seg.len
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SendStats {
    pub deltas: u32,
    pub bytes: u64,
    pub more: bool,
}

pub(crate) fn send_relay_deltas<W: Write>(
    ctx: &SyncContext,
    remote_host: &HostId,
    remote_watermarks: &BTreeMap<String, (u64, String)>,
    send_offsets: &mut HashMap<String, u64>,
    writer: &mut W,
) -> Result<SendStats> {
    let mut stats = SendStats::default();
    for seg in list_relayable_segments(ctx, remote_host)? {
        let offset = match send_offsets.get(&seg.rel_path).copied() {
            Some(existing) => existing,
            None => {
                let initial = compute_initial_offset(&seg, &ctx.local_host, remote_watermarks);
                send_offsets.insert(seg.rel_path.clone(), initial);
                initial
            }
        };
        if offset >= seg.len {
            continue;
        }
        if stats.bytes >= SEND_PASS_BYTES {
            stats.more = true;
            break;
        }
        let Ok(batch) = read_complete_lines(&seg.path, offset, DELTA_CHUNK_BYTES) else {
            continue;
        };
        let Some(end) = batch
            .lines
            .iter()
            .map(|line| line.end)
            .take_while(|end| end - offset <= MAX_DELTA_BYTES)
            .last()
        else {
            continue;
        };
        let Ok(bytes) = read_range(&seg.path, offset, end) else {
            continue;
        };
        write_frame(
            writer,
            &Frame::Delta(DeltaMsg {
                rel_path: seg.rel_path.clone(),
                byte_start: offset,
                bytes,
            }),
        )?;
        stats.deltas = stats.deltas.saturating_add(1);
        stats.bytes = stats.bytes.saturating_add(end - offset);
        send_offsets.insert(seg.rel_path, end);
    }
    Ok(stats)
}

struct RelaySegment {
    rel_path: String,
    origin_host: HostId,
    path: PathBuf,
    len: u64,
}

fn list_relayable_segments(ctx: &SyncContext, remote_host: &HostId) -> Result<Vec<RelaySegment>> {
    let mut best: BTreeMap<String, RelaySegment> = BTreeMap::new();
    scan_relay_root(ctx.vault.root(), remote_host, true, &mut best);
    {
        let _cache_guard = ctx.lock_cache();
        scan_relay_root(&ctx.peer_cache_dir, remote_host, false, &mut best);
    }
    Ok(best.into_values().collect())
}

fn scan_relay_root(
    root: &Path,
    skip_host: &HostId,
    skip_placeholders: bool,
    best: &mut BTreeMap<String, RelaySegment>,
) {
    walk_segments(root, skip_host, skip_placeholders, |segment| {
        let len = segment.metadata.len();
        if best
            .get(&segment.rel_path)
            .is_none_or(|existing| len > existing.len)
        {
            best.insert(
                segment.rel_path.clone(),
                RelaySegment {
                    rel_path: segment.rel_path,
                    origin_host: segment.origin_host,
                    path: segment.path,
                    len,
                },
            );
        }
    });
}

struct WalkedSegment {
    rel_path: String,
    origin_host: HostId,
    path: PathBuf,
    metadata: fs::Metadata,
}

fn safe_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && !name.chars().any(char::is_control)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
}

fn walk_segments(
    root: &Path,
    skip_host: &HostId,
    skip_placeholders: bool,
    mut visit: impl FnMut(WalkedSegment),
) {
    let projects_dir = root.join("projects");
    if !is_real_dir(&projects_dir) {
        return;
    }
    let Ok(projects) = fs::read_dir(&projects_dir) else {
        return;
    };
    for proj in projects.flatten() {
        let Some(slug) = proj.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !safe_component(&slug) || ProjectSlug::parse(&slug).is_err() {
            continue;
        }
        let project_dir = proj.path();
        if !is_real_dir(&project_dir) {
            continue;
        }
        let Ok(hosts) = fs::read_dir(&project_dir) else {
            continue;
        };
        for host_entry in hosts.flatten() {
            let Some(host_str) = host_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if host_str == skip_host.as_str() || !safe_component(&host_str) {
                continue;
            }
            let Ok(origin_host) = HostId::parse(&host_str) else {
                continue;
            };
            let host_dir = host_entry.path();
            if !is_real_dir(&host_dir) {
                continue;
            }
            let Ok(files) = fs::read_dir(&host_dir) else {
                continue;
            };
            for file in files.flatten() {
                let Some(fname) = file.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !fname.ends_with(".jsonl") || !safe_component(&fname) {
                    continue;
                }
                let rel = format!("projects/{slug}/{host_str}/{fname}");
                if SourcePath::from_relative_path(&rel).is_err() {
                    continue;
                }
                let path = file.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    continue;
                }
                if skip_placeholders && content_not_local(placeholder_bits(&metadata)) {
                    continue;
                }
                visit(WalkedSegment {
                    rel_path: rel,
                    origin_host: origin_host.clone(),
                    path,
                    metadata,
                });
            }
        }
    }
}

fn extract_missing_blob_requests(
    ctx: &SyncContext,
    project: &ProjectSlug,
    origin_host: &HostId,
    jsonl_bytes: &[u8],
) -> Vec<BlobGetMsg> {
    let mut reqs = Vec::new();
    for line in jsonl_bytes.split(|&b| b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        collect_blob_refs_from_json(&val, project, origin_host, ctx, &mut reqs);
    }
    reqs
}

pub(crate) const MAX_SERVED_BLOB_BYTES: u64 = (MAX_FRAME_BYTES - 64 * 1024) as u64;

const MISSING_BLOB_BATCH: usize = 64;

#[derive(Default)]
pub(crate) struct MissingBlobs {
    asked: HashSet<String>,
    exhausted: bool,
}

impl MissingBlobs {
    pub(crate) fn next_batch(&mut self, ctx: &SyncContext) -> Vec<BlobGetMsg> {
        if self.exhausted {
            return Vec::new();
        }
        let batch = missing_cached_blob_requests(ctx, MISSING_BLOB_BATCH, &self.asked);
        self.exhausted = batch.len() < MISSING_BLOB_BATCH;
        self.asked
            .extend(batch.iter().map(|req| req.rel_path.clone()));
        batch
    }
}

const FIRST_BLOB_RETRY: Duration = Duration::from_secs(1);
const LAST_BLOB_RETRY: Duration = Duration::from_secs(64);

struct BlobRetry {
    sha256: String,
    wait: Duration,
    due: Instant,
}

#[derive(Default)]
struct BlobRetries(HashMap<String, BlobRetry>);

impl BlobRetries {
    fn answered(&mut self, rel_path: String, sha256: String, found: bool, now: Instant) {
        if found {
            self.0.remove(&rel_path);
            return;
        }
        let wait = self.0.get(&rel_path).map_or(FIRST_BLOB_RETRY, |retry| {
            (retry.wait * 2).min(LAST_BLOB_RETRY)
        });
        let due = now + wait;
        self.0.insert(rel_path, BlobRetry { sha256, wait, due });
    }

    fn take_due(&mut self, ctx: &SyncContext, now: Instant) -> Vec<BlobGetMsg> {
        let mut due = Vec::new();
        self.0.retain(|rel_path, retry| {
            if retry.due > now {
                return true;
            }
            if blob_is_held(ctx, rel_path) {
                return false;
            }
            retry.due = now + LAST_BLOB_RETRY;
            due.push(BlobGetMsg {
                rel_path: rel_path.clone(),
                expected_sha256: retry.sha256.clone(),
            });
            true
        });
        due
    }
}

fn blob_is_held(ctx: &SyncContext, rel_path: &str) -> bool {
    materialized_vault_file(ctx.vault.root(), rel_path).is_some()
        || contained_path(&ctx.peer_cache_dir, rel_path).is_ok_and(|path| path.exists())
}

pub(crate) fn queue_blob_gets(
    found: Vec<BlobGetMsg>,
    expected: &HashMap<String, String>,
    pending: &mut VecDeque<BlobGetMsg>,
) {
    for req in found {
        if !expected.contains_key(&req.rel_path)
            && !pending.iter().any(|held| held.rel_path == req.rel_path)
        {
            pending.push_back(req);
        }
    }
}

fn missing_cached_blob_requests(
    ctx: &SyncContext,
    limit: usize,
    asked: &HashSet<String>,
) -> Vec<BlobGetMsg> {
    let mut reqs: Vec<BlobGetMsg> = Vec::new();
    let mut segments = Vec::new();
    {
        let _cache_guard = ctx.lock_cache();
        walk_segments(&ctx.peer_cache_dir, &ctx.local_host, false, |segment| {
            segments.push(segment);
        });
    }
    for segment in segments {
        if reqs.len() >= limit {
            break;
        }
        let Some(project) = segment
            .rel_path
            .split('/')
            .nth(1)
            .and_then(|slug| ProjectSlug::parse(slug).ok())
        else {
            continue;
        };
        let Ok(bytes) = fs::read(&segment.path) else {
            continue;
        };
        for req in extract_missing_blob_requests(ctx, &project, &segment.origin_host, &bytes) {
            if reqs.len() >= limit {
                break;
            }
            if !asked.contains(&req.rel_path)
                && !reqs.iter().any(|held| held.rel_path == req.rel_path)
            {
                reqs.push(req);
            }
        }
    }
    reqs
}

fn collect_blob_refs_from_json(
    val: &serde_json::Value,
    project: &ProjectSlug,
    origin_host: &HostId,
    ctx: &SyncContext,
    out: &mut Vec<BlobGetMsg>,
) {
    match val {
        serde_json::Value::Object(map) => {
            if let (Some(host), Some(sha), Some(ext)) = (
                map.get("host").and_then(|v| v.as_str()),
                map.get("sha256").and_then(|v| v.as_str()),
                map.get("ext").and_then(|v| v.as_str()),
            ) && host == origin_host.as_str()
                && let (Ok(parsed_sha), Some(parsed_ext)) =
                    (Sha256::parse(sha), parse_blob_ext(ext))
            {
                let rel = blob_relative_path(project, origin_host, &parsed_sha, parsed_ext);
                if !blob_is_held(ctx, &rel) {
                    out.push(BlobGetMsg {
                        rel_path: rel,
                        expected_sha256: parsed_sha.as_str().to_owned(),
                    });
                }
            }
            for child in map.values() {
                collect_blob_refs_from_json(child, project, origin_host, ctx, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_blob_refs_from_json(item, project, origin_host, ctx, out);
            }
        }
        _ => {}
    }
}

pub(crate) enum PollFrame {
    Timeout,
    Eof,
    Frame(Frame),
}

pub(crate) fn read_frame_blocking<R: Read>(reader: &mut R) -> Result<Option<Frame>> {
    crate::protocol::read_frame(reader)
}

fn read_frame_poll<C, S>(tls: &mut Duplex<'_, C, S>) -> Result<PollFrame>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    read_frame_poll_with(tls, POLL_TIMEOUT)
}

pub(crate) fn read_frame_poll_with<C, S>(
    tls: &mut Duplex<'_, C, S>,
    poll_timeout: Duration,
) -> Result<PollFrame>
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    let mut first = [0u8; 1];
    match tls.read(&mut first) {
        Ok(0) => return Ok(PollFrame::Eof),
        Ok(1) => {}
        Ok(_) => unreachable!(),
        Err(e)
            if e.kind() == std::io::ErrorKind::WouldBlock
                || e.kind() == std::io::ErrorKind::TimedOut =>
        {
            return Ok(PollFrame::Timeout);
        }
        Err(e) => return Err(PeerError::Io(e)),
    }

    tls.sock().set_read_timeout(Some(FRAME_IO_TIMEOUT))?;
    let mut len_buf = [first[0], 0, 0, 0];
    tls.read_exact(&mut len_buf[1..])?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        let _ = tls.sock().set_read_timeout(Some(poll_timeout));
        return Err(PeerError::Protocol(format!(
            "invalid frame length {len} (max {MAX_FRAME_BYTES})"
        )));
    }
    let mut payload = vec![0u8; len];
    tls.read_exact(&mut payload)?;
    tls.sock().set_read_timeout(Some(poll_timeout))?;
    decode_frame(&payload).map(PollFrame::Frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_scan_interval_backs_off_in_steps() {
        let expected = [
            (0, 80),
            (5, 80),
            (6, 250),
            (10, 250),
            (11, 500),
            (15, 500),
            (16, 1000),
            (20, 1000),
            (21, 2000),
            (u32::MAX, 2000),
        ];
        for (idle, millis) in expected {
            assert_eq!(
                scan_interval(idle),
                Duration::from_millis(millis),
                "idle={idle}"
            );
        }
        for idle in 0..64 {
            assert!(scan_interval(idle) <= scan_interval(idle + 1));
        }
    }

    #[test]
    fn the_pacer_backs_off_while_idle_and_resets_on_activity() {
        let start = Instant::now();
        let mut pacer = ScanPacer::new(7);
        assert!(pacer.due(7, start), "the first scan runs at once");
        pacer.scanned(7, false, start);
        assert_eq!(pacer.idle_scans(), 1);

        let mut now = start;
        for _ in 0..30 {
            let interval = scan_interval(pacer.idle_scans());
            assert!(!pacer.due(7, now + interval - Duration::from_millis(1)));
            now += interval;
            assert!(pacer.due(7, now));
            pacer.scanned(7, false, now);
        }
        assert_eq!(pacer.idle_scans(), 31);
        assert!(!pacer.due(7, now + Duration::from_millis(1999)));

        assert!(pacer.due(8, now + Duration::from_millis(1)));
        pacer.scanned(8, false, now + Duration::from_millis(1));
        assert_eq!(pacer.idle_scans(), 0);
        assert!(!pacer.due(8, now + Duration::from_millis(2)));

        for _ in 0..25 {
            pacer.scanned(8, false, now);
        }
        assert_eq!(pacer.idle_scans(), 25);
        pacer.scanned(8, true, now);
        assert_eq!(pacer.idle_scans(), 0);

        for _ in 0..25 {
            pacer.scanned(8, false, now);
        }
        pacer.activity();
        assert_eq!(pacer.idle_scans(), 0);
        assert!(pacer.due(8, now + scan_interval(0)));

        pacer.scanned(8, false, now);
        pacer.rescan();
        assert!(pacer.due(8, now));
    }

    #[test]
    fn notify_dirty_is_shared_by_every_clone_of_a_context() {
        let temp = tempfile::tempdir().expect("tempdir");
        let vault = Vault::init(
            &temp.path().join("vault"),
            &agendar_core::vault::SystemClock,
            &mut agendar_core::vault::UlidIdSource,
        )
        .expect("vault");
        let host = HostId::parse("h-00000000000000000000000001").expect("host");
        let ctx = SyncContext::new(vault, host, temp.path().join("cache")).expect("ctx");
        let clone = ctx.clone();
        let before = clone.dirty_now();
        ctx.notify_dirty();
        assert_eq!(clone.dirty_now(), before + 1);
        ctx.dirty_gen().fetch_add(1, Ordering::Release);
        assert_eq!(clone.dirty_now(), before + 2);
    }

    #[test]
    fn component_names_follow_contained_path_rules() {
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b", "a\nb", "a\u{7f}b"] {
            assert!(!safe_component(bad), "{bad:?}");
        }
        for good in [
            "projects",
            "demo",
            "h-00000000000000000000000001",
            "s-x.jsonl",
        ] {
            assert!(safe_component(good), "{good:?}");
        }
    }

    const HOST_A: &str = "h-00000000000000000000000001";
    const HOST_B: &str = "h-00000000000000000000000002";
    const HOST_C: &str = "h-00000000000000000000000003";

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, bytes).expect("write");
    }

    fn walked(root: &Path, skip: &str) -> Vec<String> {
        let skip = HostId::parse(skip).expect("host");
        let mut seen = Vec::new();
        walk_segments(root, &skip, true, |segment| {
            assert_eq!(segment.path, root.join(&segment.rel_path));
            assert_eq!(
                segment.origin_host.as_str(),
                segment.rel_path.split('/').nth(2).expect("host part")
            );
            seen.push(segment.rel_path);
        });
        seen.sort();
        seen
    }

    #[test]
    fn the_walk_finds_valid_segments_and_skips_the_remote_host_and_bad_names() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let good_a = format!("projects/demo/{HOST_A}/operator.jsonl");
        let good_c = format!("projects/other/{HOST_C}/operator.jsonl");
        write(&root.join(&good_a), b"{}\n");
        write(&root.join(&good_c), b"{}\n");
        write(
            &root.join(format!("projects/demo/{HOST_B}/operator.jsonl")),
            b"{}\n",
        );
        write(
            &root.join(format!("projects/demo/{HOST_A}/notes.jsonl")),
            b"{}\n",
        );
        write(
            &root.join(format!("projects/demo/{HOST_A}/operator.txt")),
            b"{}\n",
        );
        write(
            &root.join(format!("projects/Bad Slug/{HOST_A}/operator.jsonl")),
            b"{}\n",
        );
        write(
            &root.join("projects/demo/not-a-host/operator.jsonl"),
            b"{}\n",
        );
        fs::create_dir_all(root.join(format!("projects/demo/{HOST_A}/s-dir.jsonl")))
            .expect("mkdir");

        let mut expected = vec![good_a, good_c];
        expected.sort();
        assert_eq!(walked(root, HOST_B), expected);
        assert!(walked(&root.join("missing"), HOST_B).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_walk_never_follows_a_symlink_at_any_level() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().expect("tempdir");
        let outside = temp.path().join("outside");
        write(
            &outside.join(format!("projects/demo/{HOST_A}/operator.jsonl")),
            b"{}\n",
        );

        let root = temp.path().join("root-projects");
        fs::create_dir_all(&root).expect("mkdir");
        symlink(outside.join("projects"), root.join("projects")).expect("symlink");
        assert!(walked(&root, HOST_B).is_empty());

        let root = temp.path().join("root-slug");
        fs::create_dir_all(root.join("projects")).expect("mkdir");
        symlink(outside.join("projects/demo"), root.join("projects/demo")).expect("symlink");
        assert!(walked(&root, HOST_B).is_empty());

        let root = temp.path().join("root-host");
        fs::create_dir_all(root.join("projects/demo")).expect("mkdir");
        symlink(
            outside.join(format!("projects/demo/{HOST_A}")),
            root.join(format!("projects/demo/{HOST_A}")),
        )
        .expect("symlink");
        assert!(walked(&root, HOST_B).is_empty());

        let root = temp.path().join("root-file");
        let real = format!("projects/demo/{HOST_A}/operator.jsonl");
        write(&root.join(&real), b"{}\n");
        symlink(
            outside.join(format!("projects/demo/{HOST_A}/operator.jsonl")),
            root.join(format!(
                "projects/demo/{HOST_A}/s-00000000000000000000000101.jsonl"
            )),
        )
        .expect("symlink");
        assert_eq!(walked(&root, HOST_B), vec![real]);
    }

    #[test]
    fn relay_and_watermark_scans_share_the_walk() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path();
        let rel = format!("projects/demo/{HOST_A}/operator.jsonl");
        write(&root.join(&rel), b"{\"a\":1}\n{\"a\":2}\n");
        let skip = HostId::parse(HOST_B).expect("host");

        let mut best = BTreeMap::new();
        scan_relay_root(root, &skip, true, &mut best);
        let segment = best.get(&rel).expect("relay segment");
        assert_eq!(segment.len, 16);
        assert_eq!(segment.origin_host.as_str(), HOST_A);

        let mut marks = BTreeMap::new();
        collect_segment_watermarks(root, &skip, true, &mut marks).expect("marks");
        let (len, prefix) = marks.get(&rel).expect("watermark");
        assert_eq!(*len, 16);
        assert_eq!(prefix, &hash_prefix(&root.join(&rel), 16).expect("hash"));

        let mut best = BTreeMap::new();
        best.insert(
            rel.clone(),
            RelaySegment {
                rel_path: rel.clone(),
                origin_host: HostId::parse(HOST_A).expect("host"),
                path: root.join("elsewhere"),
                len: 99,
            },
        );
        scan_relay_root(root, &skip, true, &mut best);
        assert_eq!(best[&rel].len, 99);
    }
}
