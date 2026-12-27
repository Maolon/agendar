use std::fs;
use std::path::{Path, PathBuf};

use agendar_core::model::HostId;
use agendar_core::runtime::{HostIdentity, LocalPaths};
use agendar_core::vault::paths::Vault;
use agendar_core::vault::writer::{Clock, SystemClock, UlidIdSource};

use agendar_peer::PeerError;
use agendar_peer::config::{
    DEFAULT_LISTEN_PORT, PeerConfig, PeerStore, PinnedPeer, ensure_peer_cache_dir,
};
use agendar_peer::daemon::{DaemonLock, DaemonOptions, DaemonStatus, PeerDaemon};
use agendar_peer::protocol::DeltaMsg;
use agendar_peer::sync::{DeltaOutcome, SyncContext, apply_incoming_delta};

const LINE1: &[u8] = b"{\"v\":1,\"seq\":1}\n";
const LINE2: &[u8] = b"{\"v\":1,\"seq\":2}\n";
const FORGED: &[u8] = b"{\"v\":1,\"seq\":1,\"forged\":true}\n";

struct Host {
    local: LocalPaths,
    vault: Vault,
    host: HostId,
}

fn host(root: &Path) -> Host {
    let data = root.join("data");
    let vault_dir = root.join("vault");
    fs::create_dir_all(&data).expect("data dir");
    fs::create_dir_all(&vault_dir).expect("vault dir");
    let local = LocalPaths::new(&data).expect("local paths");
    let vault = Vault::init(&vault_dir, &SystemClock, &mut UlidIdSource).expect("init vault");
    let identity =
        HostIdentity::load_or_create(local.data_root(), SystemClock.now()).expect("identity");
    Host {
        local,
        vault,
        host: identity.host,
    }
}

fn context(h: &Host) -> (SyncContext, PathBuf) {
    let cache = ensure_peer_cache_dir(&h.local, &h.vault).expect("cache dir");
    let ctx = SyncContext::new(h.vault.clone(), h.host.clone(), cache.clone()).expect("ctx");
    (ctx, cache)
}

fn hosts() -> (HostId, HostId) {
    (
        HostId::parse("h-01j0000000000000000000000a").expect("relay"),
        HostId::parse("h-01j0000000000000000000000c").expect("origin"),
    )
}

fn delta(rel: &str, byte_start: u64, bytes: &[u8]) -> DeltaMsg {
    DeltaMsg {
        rel_path: rel.to_owned(),
        byte_start,
        bytes: bytes.to_vec(),
    }
}

fn concat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn pinned(label: &str, key_byte: u8) -> PinnedPeer {
    PinnedPeer {
        peer_id: format!("peer-{label}"),
        label: label.into(),
        ed25519_pubkey: format!("{key_byte:02x}").repeat(32),
        pair_discovery_key: "11".repeat(32),
        allowed_vault_ids: Vec::new(),
        static_addr: None,
        added_at: "2026-11-25T00:00:00Z".into(),
    }
}

#[test]
fn relay_cannot_rewrite_a_third_party_stream_that_diverges() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let (ctx, cache) = context(&h);
    let (relay, origin) = hosts();
    let rel = format!("projects/relay/{}/operator.jsonl", origin.as_str());

    apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, LINE1)).expect("first relay");

    let forged = concat(&[FORGED, LINE2]);
    let err = apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, &forged))
        .expect_err("divergent relay rewrite refused");
    assert!(matches!(err, PeerError::Validation(_)), "{err}");
    assert_eq!(fs::read(cache.join(&rel)).expect("overlay"), LINE1);

    let err = apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, b"{}\n"))
        .expect_err("shorter divergent relay refused");
    assert!(matches!(err, PeerError::Validation(_)), "{err}");
    assert_eq!(fs::read(cache.join(&rel)).expect("overlay"), LINE1);
}

#[test]
fn relay_resending_the_whole_stream_may_only_extend_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let (ctx, cache) = context(&h);
    let (relay, origin) = hosts();
    let rel = format!("projects/relay/{}/operator.jsonl", origin.as_str());

    apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, LINE1)).expect("first relay");
    let both = concat(&[LINE1, LINE2]);
    let out = apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, &both)).expect("extension");
    assert!(matches!(out, DeltaOutcome::Applied { .. }));
    assert_eq!(fs::read(cache.join(&rel)).expect("overlay"), both);
}

#[test]
fn origin_host_may_still_rewrite_its_own_diverged_stream() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let (ctx, cache) = context(&h);
    let (_, origin) = hosts();
    let rel = format!("projects/relay/{}/operator.jsonl", origin.as_str());

    apply_incoming_delta(&ctx, &origin, &delta(&rel, 0, FORGED)).expect("first");
    let fixed = concat(&[LINE1, LINE2]);
    apply_incoming_delta(&ctx, &origin, &delta(&rel, 0, &fixed)).expect("owner resync");
    assert_eq!(fs::read(cache.join(&rel)).expect("overlay"), fixed);
}

#[test]
fn relay_must_agree_with_the_materialized_vault_copy() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let (ctx, cache) = context(&h);
    let (relay, origin) = hosts();
    let rel = format!("projects/relay/{}/operator.jsonl", origin.as_str());
    let vault_file = h.vault.root().join(&rel);
    fs::create_dir_all(vault_file.parent().unwrap()).expect("mkdir");
    fs::write(&vault_file, LINE1).expect("vault copy via iCloud");

    let forged = concat(&[FORGED, LINE2]);
    let err = apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, &forged))
        .expect_err("relay contradicting the Vault refused");
    assert!(matches!(err, PeerError::Validation(_)), "{err}");
    assert!(!cache.join(&rel).exists(), "nothing written to the overlay");
    assert_eq!(fs::read(&vault_file).expect("vault"), LINE1);

    let honest = concat(&[LINE1, LINE2]);
    apply_incoming_delta(&ctx, &relay, &delta(&rel, 0, &honest)).expect("honest relay");
    assert_eq!(fs::read(cache.join(&rel)).expect("overlay"), honest);
}

#[test]
fn removing_a_peer_purges_the_overlay_it_may_have_fed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let (_, cache) = context(&h);
    let mut store = PeerStore::load(&h.local).expect("load");
    store.upsert(pinned("mbp", 0xaa));
    store.upsert(pinned("mini", 0xbb));
    store.save(&h.local).expect("save");

    let seg = cache.join("projects/demo/h-01j0000000000000000000000c/operator.jsonl");
    fs::create_dir_all(seg.parent().unwrap()).expect("mkdir");
    fs::write(&seg, LINE1).expect("overlay segment");

    store.save(&h.local).expect("resave");
    assert!(seg.exists());

    store.remove_by_id_or_label("mbp").expect("removed");
    store.save(&h.local).expect("save after remove");
    assert!(
        !seg.exists(),
        "a removed peer's relayed data must not linger"
    );
    assert!(cache.is_dir(), "the overlay root itself stays for watchers");
    assert_eq!(PeerStore::load(&h.local).expect("reload").peers.len(), 1);
}

#[test]
fn turning_peer_sync_off_purges_the_overlay() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let (_, cache) = context(&h);
    let enabled = PeerConfig {
        enabled: true,
        ..PeerConfig::default()
    };
    enabled.save(&h.local).expect("enable");
    let blob = cache.join("projects/demo/h-01j0000000000000000000000c/blobs/x.png");
    fs::create_dir_all(blob.parent().unwrap()).expect("mkdir");
    fs::write(&blob, b"png").expect("cached blob");

    enabled.save(&h.local).expect("re-enable keeps the overlay");
    assert!(blob.exists());

    PeerConfig::default().save(&h.local).expect("disable");
    assert!(!blob.exists());
    assert!(cache.is_dir());
}

#[test]
fn enabling_without_a_port_persists_the_default_listen_port() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    PeerConfig {
        enabled: true,
        listen_port: 0,
        ..PeerConfig::default()
    }
    .save(&h.local)
    .expect("enable");
    assert_eq!(
        PeerConfig::load(&h.local).expect("load").listen_port,
        DEFAULT_LISTEN_PORT
    );

    PeerConfig {
        enabled: true,
        listen_port: 50123,
        ..PeerConfig::default()
    }
    .save(&h.local)
    .expect("explicit");
    assert_eq!(PeerConfig::load(&h.local).expect("load").listen_port, 50123);
    PeerConfig::default().save(&h.local).expect("disable");
    assert_eq!(PeerConfig::load(&h.local).expect("load").listen_port, 0);
}

#[test]
fn only_one_daemon_per_data_dir_and_its_status_is_recorded() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let mut store = PeerStore::load(&h.local).expect("load");
    store.upsert(pinned("mbp", 0xaa));
    store.save(&h.local).expect("save");

    let first = PeerDaemon::start(
        &h.local,
        h.vault.clone(),
        h.host.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("first daemon");
    let running = DaemonStatus::load(&h.local).expect("status").expect("some");
    assert_eq!(running.state, "running");
    assert_eq!(
        running.listen_addr.as_deref(),
        Some(first.local_addr().to_string().as_str())
    );

    let err = match PeerDaemon::start(
        &h.local,
        h.vault.clone(),
        h.host.clone(),
        DaemonOptions::loopback(0),
    ) {
        Ok(_) => panic!("a second daemon for the same data dir must not start"),
        Err(err) => err,
    };
    assert!(
        matches!(&err, PeerError::Io(io) if io.kind() == std::io::ErrorKind::ResourceBusy),
        "{err}"
    );
    let locked = DaemonStatus::load(&h.local).expect("status").expect("some");
    assert_eq!(locked.state, "locked");
    assert!(locked.error.is_some());

    first.stop();
    assert_eq!(
        DaemonStatus::load(&h.local)
            .expect("status")
            .expect("some")
            .state,
        "stopped"
    );
    let lock = DaemonLock::acquire(&h.local).expect("lock released on stop");
    drop(lock);
}

#[test]
fn a_bind_failure_is_recorded_not_swallowed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let h = host(temp.path());
    let mut store = PeerStore::load(&h.local).expect("load");
    store.upsert(pinned("mbp", 0xaa));
    store.save(&h.local).expect("save");

    let taken = std::net::TcpListener::bind("127.0.0.1:0").expect("occupy a port");
    let port = taken.local_addr().expect("addr").port();
    let err = match PeerDaemon::start(
        &h.local,
        h.vault.clone(),
        h.host.clone(),
        DaemonOptions::loopback(port),
    ) {
        Ok(_) => panic!("binding an occupied port must fail"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("cannot listen on"), "{err}");
    let status = DaemonStatus::load(&h.local).expect("status").expect("some");
    assert_eq!(status.state, "error");
    assert!(status.error.expect("error").contains("cannot listen on"));
    drop(DaemonLock::acquire(&h.local).expect("lock free"));
}
