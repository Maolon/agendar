#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use rustls::{ClientConnection, StreamOwned};

use agendar_core::model::{
    BlobExt, EventPayload, HostId, ProjectDeclared, ProjectSlug, Pulse, Refs, SessionId, Sha256,
    WriterId, WriterRole,
};
use agendar_core::runtime::watch::VaultWatch;
use agendar_core::runtime::{HostIdentity, LocalPaths};
use agendar_core::service::Service;
use agendar_core::vault::blobs::{put_blob, read_blob};
use agendar_core::vault::paths::{Vault, blob_relative_path};
use agendar_core::vault::writer::{
    Clock, EventDraft, SystemClock, UlidIdSource, WriterKey, append_event,
};

use agendar_peer::config::{
    PeerConfig, PeerIdentity, PeerStore, PinnedPeer, ensure_peer_cache_dir, peer_id_from_pubkey,
};
use agendar_peer::daemon::{DaemonOptions, PeerDaemon, connect_and_sync};
use agendar_peer::gc::run_overlay_gc;
use agendar_peer::mdns::{
    build_announcement_packet, compute_rotating_tag, current_window, match_announcement,
    parse_announcement_packet,
};
use agendar_peer::pairing::{PairingInvite, join_invite};
use agendar_peer::protocol::{
    BlobDataMsg, BlobGetMsg, DeltaMsg, Frame, HelloMsg, read_frame, write_frame,
};
use agendar_peer::sync::{
    DeltaOutcome, SyncContext, apply_incoming_blob, apply_incoming_delta, handle_blob_get,
};
use agendar_peer::tls::{build_mtls_client_config, peer_server_name};

fn setup_host_with_vault(
    root: &std::path::Path,
    name: &str,
    vault_manifest_bytes: Option<&[u8]>,
) -> (LocalPaths, Vault, HostId) {
    let data_dir = root.join(format!("{name}-data"));
    let vault_dir = root.join(format!("{name}-vault"));
    fs::create_dir_all(&data_dir).expect("data dir");
    fs::create_dir_all(&vault_dir).expect("vault dir");

    let local = LocalPaths::new(&data_dir).expect("local paths");
    let vault = if let Some(manifest) = vault_manifest_bytes {
        fs::write(vault_dir.join("vault.json"), manifest).expect("write manifest");
        fs::create_dir_all(vault_dir.join("projects")).expect("projects dir");
        Vault::open(&vault_dir).expect("open vault")
    } else {
        let mut ids = UlidIdSource;
        Vault::init(&vault_dir, &SystemClock, &mut ids).expect("init vault")
    };
    let identity =
        HostIdentity::load_or_create(local.data_root(), SystemClock.now()).expect("core identity");
    (local, vault, identity.host)
}

fn pair_two_hosts(
    local_a: &LocalPaths,
    local_b: &LocalPaths,
    vault_id: &str,
    static_addr_of_a: Option<String>,
) -> (PinnedPeer, PinnedPeer) {
    let invite = PairingInvite::start(
        local_a,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Some("127.0.0.1".into()),
        "host-a".into(),
        Some(vault_id.into()),
        Duration::from_secs(10),
    )
    .expect("start invite");
    let uri = invite.uri().format();
    let local_a_clone = local_a.clone();
    let handle = thread::spawn(move || invite.wait_for_join(&local_a_clone));

    let peer_a_on_b = join_invite(
        local_b,
        &uri,
        "host-b".into(),
        Some(vault_id.into()),
        static_addr_of_a,
    )
    .expect("join invite");
    let peer_b_on_a = handle.join().expect("join thread").expect("invite ok");
    (peer_b_on_a, peer_a_on_b)
}

#[test]
fn loopback_end_to_end_sync_watch_convergence_and_gc() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "a", None);
    let manifest_bytes = fs::read(vault_a.root().join("vault.json")).expect("read manifest");
    let (local_b, vault_b_raw, host_b) =
        setup_host_with_vault(temp.path(), "b", Some(&manifest_bytes));
    assert_ne!(host_a, host_b);
    assert_eq!(vault_a.id(), vault_b_raw.id());

    let _ = pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);

    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("start daemon A");
    let addr_a = daemon_a.local_addr().to_string();

    let mut store_b = PeerStore::load(&local_b).expect("load B store");
    store_b.peers[0].static_addr = Some(addr_a);
    store_b.save(&local_b).expect("save B store");

    let cache_dir_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("ensure cache B");
    let vault_b = vault_b_raw
        .with_overlay_root(&cache_dir_b)
        .expect("attach overlay");

    let watch_b = VaultWatch::start(&vault_b).expect("start watch B");

    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("start daemon B");

    let project = ProjectSlug::parse("sync-demo").expect("slug");
    let blob_bytes = b"hello fast-sync blob payload";
    let blob_ref = put_blob(
        &vault_a,
        &local_a,
        &project,
        &host_a,
        BlobExt::Txt,
        &mut Cursor::new(blob_bytes),
    )
    .expect("put_blob on A");

    let session_id = SessionId::parse("01J00000000000000000000001").expect("sid");
    let writer_key = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Agent(session_id.clone())),
    };
    let draft = EventDraft {
        refs: Refs::default(),
        payload: EventPayload::Pulse(Pulse {
            agent: agendar_core::model::Agent {
                session: session_id,
                harness: agendar_core::model::Harness::Generic,
            },
            message: format!("blob={}", blob_ref.sha256.as_str()),
            boundary: true,
            eta: None,
            evidence: Vec::new(),
        }),
    };
    let mut ids = UlidIdSource;
    let declare_key = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Operator),
    };
    let declare_draft = EventDraft {
        refs: Refs::default(),
        payload: EventPayload::ProjectDeclared(ProjectDeclared {
            agent: None,
            title: Some("Sync Demo".into()),
            brief: None,
            goal: None,
            glyph: None,
            icon: None,
            archived: None,
        }),
    };
    let start = Instant::now();
    append_event(
        &vault_a,
        &local_a,
        &declare_key,
        declare_draft,
        &SystemClock,
        &mut ids,
    )
    .expect("declare project on A");
    append_event(
        &vault_a,
        &local_a,
        &writer_key,
        draft,
        &SystemClock,
        &mut ids,
    )
    .expect("append event on A");

    let service_b = Service::open(vault_b.root(), local_b.data_root()).expect("service B");
    let mut observed = false;
    while start.elapsed() < Duration::from_millis(2000) {
        let _ = watch_b.wait(Duration::from_millis(50));
        let fresh = service_b
            .refresh(SystemClock.now(), false)
            .expect("refresh B");
        if let Some(proj) = fresh.state.projects.get(&project)
            && proj.summary.title == "Sync Demo"
            && !proj.sessions.is_empty()
        {
            observed = true;
            break;
        }
    }
    let elapsed = start.elapsed();
    assert!(
        observed,
        "Host B did not observe Host A's events via peer-cache"
    );
    assert!(
        elapsed < Duration::from_millis(500),
        "expected fast-sync delivery in <500ms, took {elapsed:?}"
    );

    let op_rel = format!(
        "projects/{}/{}/operator.jsonl",
        project.as_str(),
        host_a.as_str()
    );
    let seg_rel = format!(
        "projects/{}/{}/s-01J00000000000000000000001.jsonl",
        project.as_str(),
        host_a.as_str()
    );
    assert!(
        !vault_b.root().join(&seg_rel).exists() && !vault_b.root().join(&op_rel).exists(),
        "agendar-peer must NEVER write inside vault.root()"
    );
    assert!(
        cache_dir_b.join(&seg_rel).exists() && cache_dir_b.join(&op_rel).exists(),
        "segments must exist in peer-cache"
    );

    let digest_overlay = service_b
        .refresh(SystemClock.now(), false)
        .expect("refresh overlay")
        .state
        .event_set_digest;

    for rel in [&op_rel, &seg_rel] {
        let dst = vault_b.root().join(rel);
        fs::create_dir_all(dst.parent().unwrap()).expect("create dst parent");
        fs::copy(vault_a.root().join(rel), &dst).expect("simulate iCloud segment copy");
    }

    let blob_rel = blob_relative_path(&project, &host_a, &blob_ref.sha256, blob_ref.ext);
    let dst_blob = vault_b.root().join(&blob_rel);
    fs::create_dir_all(dst_blob.parent().unwrap()).expect("create blob parent");
    fs::copy(vault_a.root().join(&blob_rel), &dst_blob).expect("simulate iCloud blob copy");

    let after_icloud = service_b
        .refresh(SystemClock.now(), false)
        .expect("refresh after iCloud");
    assert_eq!(
        after_icloud.state.event_set_digest, digest_overlay,
        "delayed Vault arrival must yield identical event_set_digest"
    );
    assert!(
        after_icloud.state.diagnostics.is_empty(),
        "expected zero diagnostics after iCloud arrival, got {:?}",
        after_icloud.state.diagnostics
    );

    let gc = run_overlay_gc(&vault_b, &cache_dir_b).expect("run GC");
    assert_eq!(gc.removed_segments, 2);
    assert!(!cache_dir_b.join(&seg_rel).exists());
    assert!(!cache_dir_b.join(&op_rel).exists());

    let after_gc = service_b
        .refresh(SystemClock.now(), false)
        .expect("refresh after GC");
    assert_eq!(after_gc.state.event_set_digest, digest_overlay);
    assert!(
        after_gc.state.diagnostics.is_empty(),
        "expected zero diagnostics after GC, got {:?}",
        after_gc.state.diagnostics
    );
    assert_eq!(
        read_blob(&vault_b, &project, &blob_ref).expect("read blob"),
        blob_bytes
    );

    daemon_b.stop();
    daemon_a.stop();
}

#[test]
fn multi_user_lan_unknown_client_cert_rejected_at_tls_handshake() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "alice", None);
    let manifest = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, _vault_b, _host_b) = setup_host_with_vault(temp.path(), "bob", Some(&manifest));

    let _ = pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);
    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a,
        DaemonOptions::loopback(0),
    )
    .expect("start alice daemon");

    let eve_dir = temp.path().join("eve-data");
    fs::create_dir_all(&eve_dir).expect("eve dir");
    let local_eve = LocalPaths::new(&eve_dir).expect("eve local");
    let eve_identity = PeerIdentity::load_or_create(&local_eve).expect("eve identity");
    let alice_identity = PeerIdentity::load_or_create(&local_a).expect("alice identity");

    let client_tls = build_mtls_client_config(
        &eve_identity,
        alice_identity.pubkey_bytes().expect("alice pubkey"),
    )
    .expect("eve client tls");

    let stream = TcpStream::connect(daemon_a.local_addr()).expect("tcp connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");

    let conn = ClientConnection::new(client_tls, peer_server_name()).expect("client conn");
    let mut tls = StreamOwned::new(conn, stream);

    let hello = Frame::Hello(HelloMsg {
        v: agendar_peer::PROTOCOL_VERSION,
        vault_id: vault_a.id().as_str().into(),
        host_id: "h-eve".into(),
        watermarks: BTreeMap::new(),
    });
    let write_res = write_frame(&mut tls, &hello);
    let read_res = read_frame(&mut tls);
    assert!(
        write_res.is_err() || matches!(read_res, Err(_) | Ok(None)),
        "unknown peer must be rejected at TLS handshake without exchanging app bytes: write={write_res:?} read={read_res:?}"
    );

    daemon_a.stop();
}

#[test]
fn multi_user_lan_distinct_pairs_have_non_overlapping_mdns_tags() {
    let key_alice = [0x11u8; 32];
    let key_bob = [0x22u8; 32];
    let now = 1_700_000_400u64;
    let w = current_window(now);

    let tag_alice = compute_rotating_tag(&key_alice, w);
    let tag_bob = compute_rotating_tag(&key_bob, w);
    assert_ne!(tag_alice, tag_bob);

    let pkt_alice =
        build_announcement_packet(41000, Some(Ipv4Addr::new(192, 168, 1, 2)), &[tag_alice])
            .expect("alice pkt");
    let ann_alice = parse_announcement_packet(&pkt_alice).expect("parse alice");

    let bob_peer = PinnedPeer {
        peer_id: "bob-peer".into(),
        label: "bob".into(),
        ed25519_pubkey: hex::encode([0x33u8; 32]),
        pair_discovery_key: hex::encode(key_bob),
        allowed_vault_ids: vec![],
        static_addr: None,
        added_at: "2026-11-21T00:00:00Z".into(),
    };
    let alice_peer = PinnedPeer {
        peer_id: "alice-peer".into(),
        label: "alice".into(),
        ed25519_pubkey: hex::encode([0x44u8; 32]),
        pair_discovery_key: hex::encode(key_alice),
        allowed_vault_ids: vec![],
        static_addr: None,
        added_at: "2026-11-21T00:00:00Z".into(),
    };

    assert!(
        match_announcement(
            &ann_alice,
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 2)),
            &[bob_peer],
            now
        )
        .is_none()
    );
    assert!(
        match_announcement(
            &ann_alice,
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 2)),
            &[alice_peer],
            now
        )
        .is_some()
    );
}

#[test]
fn fail_closed_on_mismatched_vault_id_and_colliding_host_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "va", None);
    let (local_b, vault_b, host_b) = setup_host_with_vault(temp.path(), "vb", None);
    assert_ne!(vault_a.id(), vault_b.id());

    let (_peer_b_on_a, peer_a_on_b) =
        pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);
    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");

    let id_b = PeerIdentity::load_or_create(&local_b).expect("id B");
    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b).expect("cache B");
    let ctx_b_mismatch = SyncContext::new(vault_b.clone(), host_b, cache_b).expect("ctx B");
    let stop = Arc::new(AtomicBool::new(false));

    let res_vault = connect_and_sync(
        &id_b,
        &peer_a_on_b,
        &daemon_a.local_addr().to_string(),
        &ctx_b_mismatch,
        &stop,
    );
    assert!(
        res_vault.is_err(),
        "mismatched vault_id must close Fail-Closed, got {res_vault:?}"
    );

    let manifest_a = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_c, vault_c, _) = setup_host_with_vault(temp.path(), "vc", Some(&manifest_a));
    let cache_c = ensure_peer_cache_dir(&local_c, &vault_c).expect("cache C");
    let ctx_colliding = SyncContext::new(vault_c, host_a, cache_c).expect("ctx C");
    let res_host = connect_and_sync(
        &id_b,
        &peer_a_on_b,
        &daemon_a.local_addr().to_string(),
        &ctx_colliding,
        &stop,
    );
    assert!(
        res_host.is_err(),
        "colliding host_id must close Fail-Closed, got {res_host:?}"
    );

    daemon_a.stop();
}

#[test]
fn pairing_round_trip_and_wrong_or_expired_token_rejected() {
    let temp = tempfile::tempdir().expect("tempdir");
    let local_a = LocalPaths::new(temp.path().join("a")).expect("a");
    let local_b = LocalPaths::new(temp.path().join("b")).expect("b");

    let (peer_b_on_a, peer_a_on_b) = pair_two_hosts(&local_a, &local_b, "01JV1", None);
    assert_eq!(
        peer_b_on_a.pair_discovery_key,
        peer_a_on_b.pair_discovery_key
    );
    let id_a = PeerIdentity::load_or_create(&local_a).expect("id a");
    let id_b = PeerIdentity::load_or_create(&local_b).expect("id b");
    assert_eq!(peer_a_on_b.ed25519_pubkey, id_a.ed25519_pubkey);
    assert_eq!(peer_b_on_a.ed25519_pubkey, id_b.ed25519_pubkey);
    assert_eq!(
        peer_a_on_b.peer_id,
        peer_id_from_pubkey(&id_a.pubkey_bytes().unwrap())
    );

    let local_c = LocalPaths::new(temp.path().join("c")).expect("c");
    let local_d = LocalPaths::new(temp.path().join("d")).expect("d");
    let invite = PairingInvite::start(
        &local_c,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Some("127.0.0.1".into()),
        "c".into(),
        None,
        Duration::from_millis(500),
    )
    .expect("invite c");
    let mut bad_uri = invite.uri().clone();
    bad_uri.token = "00000000000000000000000000000000".into();
    let local_c_clone = local_c.clone();
    let handle = thread::spawn(move || invite.wait_for_join(&local_c_clone));

    let join_res = join_invite(&local_d, &bad_uri.format(), "d".into(), None, None);
    assert!(join_res.is_err(), "wrong pairing token must be rejected");
    let inv_res = handle.join().expect("thread");
    assert!(inv_res.is_err(), "expired invite after bad token must fail");
    assert!(PeerStore::load(&local_c).unwrap().is_empty());
    assert!(PeerStore::load(&local_d).unwrap().is_empty());
}

#[test]
fn tampered_blob_and_path_traversal_rejected_before_touching_peer_cache() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local, vault, local_host) = setup_host_with_vault(temp.path(), "host", None);
    let cache_dir = ensure_peer_cache_dir(&local, &vault).expect("cache dir");
    let ctx = SyncContext::new(vault, local_host.clone(), cache_dir.clone()).expect("ctx");
    let remote_host = HostId::parse("h-01j00000000000000000000002").expect("remote host");

    let good_bytes = b"authentic bytes";
    let expected_sha = Sha256::from_bytes(good_bytes);
    let blob_rel = format!(
        "projects/demo/{}/blobs/{}.txt",
        remote_host.as_str(),
        expected_sha.as_str()
    );
    let tampered = BlobDataMsg {
        rel_path: blob_rel.clone(),
        sha256: expected_sha.as_str().to_owned(),
        bytes: b"tampered bytes!".to_vec(),
    };
    let err = apply_incoming_blob(&ctx, &remote_host, &tampered, expected_sha.as_str());
    assert!(err.is_err(), "tampered BLOB_DATA must be rejected");
    assert!(
        !cache_dir.join(&blob_rel).exists(),
        "tampered blob must not touch peer-cache"
    );

    let bad_delta = DeltaMsg {
        rel_path: "projects/demo/../../escape.jsonl".into(),
        byte_start: 0,
        bytes: b"{}\n".to_vec(),
    };
    assert!(apply_incoming_delta(&ctx, &remote_host, &bad_delta).is_err());

    let wrong_host_delta = DeltaMsg {
        rel_path: format!("projects/demo/{}/operator.jsonl", local_host.as_str()),
        byte_start: 0,
        bytes: b"{}\n".to_vec(),
    };
    assert!(apply_incoming_delta(&ctx, &remote_host, &wrong_host_delta).is_err());

    let bad_blob_get = BlobGetMsg {
        rel_path: format!(
            "projects/demo/{}/blobs/../../../etc/passwd",
            local_host.as_str()
        ),
        expected_sha256: expected_sha.as_str().to_owned(),
    };
    assert!(handle_blob_get(&ctx, &bad_blob_get).is_err());
}

#[test]
fn daemon_inactive_by_default_and_when_unpaired() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local, vault, host) = setup_host_with_vault(temp.path(), "idle", None);

    assert!(
        PeerDaemon::start_if_enabled(&local, vault.clone(), host.clone())
            .expect("start_if_enabled")
            .is_none()
    );

    let cfg = PeerConfig {
        v: 1,
        enabled: true,
        listen_port: 0,
    };
    cfg.save(&local).expect("save cfg");
    assert!(
        PeerDaemon::start_if_enabled(&local, vault, host)
            .expect("start_if_enabled")
            .is_none()
    );
}

#[test]
fn unsolicited_blob_data_rejected_without_touching_peer_cache() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "ua", None);
    let manifest = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, _vault_b, host_b) = setup_host_with_vault(temp.path(), "ub", Some(&manifest));

    let (_peer_b_on_a, peer_a_on_b) =
        pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);
    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a,
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");

    let id_b = PeerIdentity::load_or_create(&local_b).expect("id B");
    let client_tls =
        build_mtls_client_config(&id_b, peer_a_on_b.pubkey_bytes().expect("alice pubkey"))
            .expect("client tls");
    let mut stream = TcpStream::connect(daemon_a.local_addr()).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut conn = ClientConnection::new(client_tls, peer_server_name()).expect("conn");
    while conn.is_handshaking() {
        conn.complete_io(&mut stream).expect("handshake");
    }
    let mut tls = StreamOwned::new(conn, stream);

    let hello = Frame::Hello(HelloMsg {
        v: agendar_peer::PROTOCOL_VERSION,
        vault_id: vault_a.id().as_str().into(),
        host_id: host_b.as_str().into(),
        watermarks: BTreeMap::new(),
    });
    write_frame(&mut tls, &hello).expect("send hello");
    let _ = read_frame(&mut tls)
        .expect("read server hello")
        .expect("some");

    let payload = b"unsolicited stuffing payload";
    let sha = Sha256::from_bytes(payload);
    let rel = format!(
        "projects/demo/{}/blobs/{}.txt",
        host_b.as_str(),
        sha.as_str()
    );
    write_frame(
        &mut tls,
        &Frame::BlobData(BlobDataMsg {
            rel_path: rel.clone(),
            sha256: sha.as_str().into(),
            bytes: payload.to_vec(),
        }),
    )
    .expect("send unsolicited blob");

    let next = read_frame(&mut tls);
    assert!(
        matches!(next, Ok(None) | Err(_)),
        "expected server to close session on unsolicited BLOB_DATA, got {next:?}"
    );
    assert!(
        !daemon_a.peer_cache_dir().join(&rel).exists(),
        "unsolicited BLOB_DATA must never be written to peer-cache"
    );

    daemon_a.stop();
}

#[test]
fn revoked_peer_is_rejected_on_subsequent_mtls_handshake() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "ra", None);
    let manifest = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, _vault_b, _host_b) = setup_host_with_vault(temp.path(), "rb", Some(&manifest));
    let (local_c, _vault_c, _host_c) = setup_host_with_vault(temp.path(), "rc", Some(&manifest));

    let (bob_on_a, alice_on_b) = pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);
    let _ = pair_two_hosts(&local_a, &local_c, vault_a.id().as_str(), None);

    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a,
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");

    let mut store_a = PeerStore::load(&local_a).expect("load store A");
    assert!(store_a.remove_by_id_or_label(&bob_on_a.peer_id).is_some());
    store_a.save(&local_a).expect("save store A");

    let id_b = PeerIdentity::load_or_create(&local_b).expect("id B");
    let client_tls =
        build_mtls_client_config(&id_b, alice_on_b.pubkey_bytes().expect("alice pubkey"))
            .expect("client tls");
    let stream = TcpStream::connect(daemon_a.local_addr()).expect("tcp connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let conn = ClientConnection::new(client_tls, peer_server_name()).expect("conn");
    let mut tls = StreamOwned::new(conn, stream);

    let hello = Frame::Hello(HelloMsg {
        v: agendar_peer::PROTOCOL_VERSION,
        vault_id: vault_a.id().as_str().into(),
        host_id: "h-01j00000000000000000000009".into(),
        watermarks: BTreeMap::new(),
    });
    let write_res = write_frame(&mut tls, &hello);
    let read_res = read_frame(&mut tls);
    assert!(
        write_res.is_err() || matches!(read_res, Err(_) | Ok(None)),
        "revoked peer must be rejected at mTLS handshake: write={write_res:?} read={read_res:?}"
    );

    daemon_a.stop();
}

#[test]
fn blob_get_and_blob_data_wire_transfer_into_peer_cache() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "ba", None);
    let manifest = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, vault_b_raw, host_b) = setup_host_with_vault(temp.path(), "bb", Some(&manifest));

    let (_peer_b_on_a, peer_a_on_b) =
        pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);

    let project = ProjectSlug::parse("blob-wire").expect("slug");
    let payload = b"verified mTLS blob wire transfer";
    let blob_ref = put_blob(
        &vault_a,
        &local_a,
        &project,
        &host_a,
        BlobExt::Txt,
        &mut Cursor::new(payload),
    )
    .expect("put_blob on A");

    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");

    let id_b = PeerIdentity::load_or_create(&local_b).expect("id B");
    let client_tls =
        build_mtls_client_config(&id_b, peer_a_on_b.pubkey_bytes().expect("alice pubkey"))
            .expect("client tls");
    let mut stream = TcpStream::connect(daemon_a.local_addr()).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut conn = ClientConnection::new(client_tls, peer_server_name()).expect("conn");
    while conn.is_handshaking() {
        conn.complete_io(&mut stream).expect("handshake");
    }
    let mut tls = StreamOwned::new(conn, stream);

    write_frame(
        &mut tls,
        &Frame::Hello(HelloMsg {
            v: agendar_peer::PROTOCOL_VERSION,
            vault_id: vault_a.id().as_str().into(),
            host_id: host_b.as_str().into(),
            watermarks: BTreeMap::new(),
        }),
    )
    .expect("send hello");
    let _ = read_frame(&mut tls).expect("server hello").expect("some");

    let blob_rel = blob_relative_path(&project, &host_a, &blob_ref.sha256, blob_ref.ext);
    write_frame(
        &mut tls,
        &Frame::BlobGet(BlobGetMsg {
            rel_path: blob_rel.clone(),
            expected_sha256: blob_ref.sha256.as_str().into(),
        }),
    )
    .expect("send BLOB_GET");

    let resp = match read_frame(&mut tls)
        .expect("read BLOB_DATA")
        .expect("frame")
    {
        Frame::BlobData(d) => d,
        other => panic!("expected BLOB_DATA, got {other:?}"),
    };
    assert_eq!(resp.sha256, blob_ref.sha256.as_str());
    assert_eq!(resp.bytes, payload);

    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("cache B");
    let vault_b = vault_b_raw
        .with_overlay_root(&cache_b)
        .expect("attach overlay");
    let ctx_b = SyncContext::new(vault_b.clone(), host_b, cache_b).expect("ctx B");
    apply_incoming_blob(&ctx_b, &host_a, &resp, blob_ref.sha256.as_str())
        .expect("apply verified blob");
    assert!(!vault_b.root().join(&blob_rel).exists());
    assert_eq!(
        read_blob(&vault_b, &project, &blob_ref).expect("read_blob from overlay"),
        payload
    );

    daemon_a.stop();
}

#[test]
fn concurrent_apply_incoming_delta_never_duplicates_lines() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local, vault, local_host) = setup_host_with_vault(temp.path(), "conc", None);
    let cache_dir = ensure_peer_cache_dir(&local, &vault).expect("cache dir");
    let ctx = SyncContext::new(vault, local_host, cache_dir.clone()).expect("ctx");
    let remote_host = HostId::parse("h-01j00000000000000000000008").expect("remote host");
    let rel_path = format!("projects/demo/{}/operator.jsonl", remote_host.as_str());

    let line1 = b"{\"seq\":1,\"msg\":\"first\"}\n".to_vec();
    let line2 = b"{\"seq\":2,\"msg\":\"second\"}\n".to_vec();

    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let ctx = ctx.clone();
        let remote_host = remote_host.clone();
        let rel_path = rel_path.clone();
        let line1 = line1.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            apply_incoming_delta(
                &ctx,
                &remote_host,
                &DeltaMsg {
                    rel_path,
                    byte_start: 0,
                    bytes: line1,
                },
            )
            .expect("apply line1")
        }));
    }
    for h in handles {
        assert!(matches!(h.join().unwrap(), DeltaOutcome::Applied { .. }));
    }

    let on_disk = fs::read(cache_dir.join(&rel_path)).expect("read after line1");
    assert_eq!(on_disk, line1, "concurrent byte_start=0 must not duplicate");

    let barrier2 = Arc::new(Barrier::new(8));
    let mut handles2 = Vec::new();
    for _ in 0..8 {
        let ctx = ctx.clone();
        let remote_host = remote_host.clone();
        let rel_path = rel_path.clone();
        let line2 = line2.clone();
        let offset = line1.len() as u64;
        let barrier2 = Arc::clone(&barrier2);
        handles2.push(thread::spawn(move || {
            barrier2.wait();
            apply_incoming_delta(
                &ctx,
                &remote_host,
                &DeltaMsg {
                    rel_path,
                    byte_start: offset,
                    bytes: line2,
                },
            )
            .expect("apply line2")
        }));
    }
    for h in handles2 {
        assert!(matches!(h.join().unwrap(), DeltaOutcome::Applied { .. }));
    }

    let mut expected = line1;
    expected.extend_from_slice(&line2);
    let on_disk2 = fs::read(cache_dir.join(&rel_path)).expect("read after line2");
    assert_eq!(
        on_disk2, expected,
        "concurrent non-zero offset append must not duplicate"
    );
}

#[test]
fn diverged_peer_cache_self_heals_without_need_resync_loop() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "heal-a", None);
    let manifest_bytes = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, vault_b_raw, host_b) =
        setup_host_with_vault(temp.path(), "heal-b", Some(&manifest_bytes));

    let _ = pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);

    let project = ProjectSlug::parse("heal-demo").expect("slug");
    let mut ids = UlidIdSource;
    let op_key = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Operator),
    };
    append_event(
        &vault_a,
        &local_a,
        &op_key,
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                agent: None,
                title: Some("Heal Demo".into()),
                brief: None,
                goal: None,
                glyph: None,
                icon: None,
                archived: None,
            }),
        },
        &SystemClock,
        &mut ids,
    )
    .expect("declare on A");

    let op_rel = format!("projects/heal-demo/{}/operator.jsonl", host_a.as_str());
    let real_bytes = fs::read(vault_a.root().join(&op_rel)).expect("read A segment");
    let mut corrupted = real_bytes.clone();
    corrupted.extend_from_slice(&real_bytes);

    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("cache B");
    let corrupted_dst = cache_b.join(&op_rel);
    fs::create_dir_all(corrupted_dst.parent().unwrap()).expect("mkdir");
    fs::write(&corrupted_dst, &corrupted).expect("write corrupted cache");

    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");
    let mut store_b = PeerStore::load(&local_b).expect("load store B");
    store_b.peers[0].static_addr = Some(daemon_a.local_addr().to_string());
    store_b.save(&local_b).expect("save store B");

    let vault_b = vault_b_raw
        .with_overlay_root(&cache_b)
        .expect("attach overlay");
    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b,
        DaemonOptions::loopback(0),
    )
    .expect("daemon B");

    append_event(
        &vault_a,
        &local_a,
        &op_key,
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                agent: None,
                title: Some("Heal Demo Updated".into()),
                brief: None,
                goal: None,
                glyph: None,
                icon: None,
                archived: None,
            }),
        },
        &SystemClock,
        &mut ids,
    )
    .expect("second event on A");

    let expected_bytes = fs::read(vault_a.root().join(&op_rel)).expect("read updated A segment");
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(actual) = fs::read(&corrupted_dst)
            && actual == expected_bytes
        {
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    let healed = fs::read(&corrupted_dst).expect("read healed cache");
    assert_eq!(
        healed, expected_bytes,
        "diverged peer-cache must self-heal to exact byte parity with sender's Vault"
    );

    let service_b = Service::open(vault_b.root(), local_b.data_root()).expect("service B");
    let snap = service_b
        .refresh(SystemClock.now(), false)
        .expect("refresh B");
    assert_eq!(
        snap.state.projects.get(&project).unwrap().summary.title,
        "Heal Demo Updated"
    );
    assert!(
        snap.state.diagnostics.is_empty(),
        "expected zero diagnostics after self-heal, got {:?}",
        snap.state.diagnostics
    );

    daemon_b.stop();
    daemon_a.stop();
}

#[test]
fn bidirectional_dual_daemon_deduplicates_sessions_and_rapid_appends() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a_raw, host_a) = setup_host_with_vault(temp.path(), "bidi-a", None);
    let manifest_bytes = fs::read(vault_a_raw.root().join("vault.json")).expect("manifest");
    let (local_b, vault_b_raw, host_b) =
        setup_host_with_vault(temp.path(), "bidi-b", Some(&manifest_bytes));

    let _ = pair_two_hosts(&local_a, &local_b, vault_a_raw.id().as_str(), None);

    let cache_a = ensure_peer_cache_dir(&local_a, &vault_a_raw).expect("cache A");
    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("cache B");
    let vault_a = vault_a_raw.with_overlay_root(&cache_a).expect("overlay A");
    let vault_b = vault_b_raw.with_overlay_root(&cache_b).expect("overlay B");

    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");
    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon B");

    let mut store_a = PeerStore::load(&local_a).expect("store A");
    store_a.peers[0].static_addr = Some(daemon_b.local_addr().to_string());
    store_a.save(&local_a).expect("save store A");

    let mut store_b = PeerStore::load(&local_b).expect("store B");
    store_b.peers[0].static_addr = Some(daemon_a.local_addr().to_string());
    store_b.save(&local_b).expect("save store B");

    let connect_deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < connect_deadline {
        if daemon_a.active_session_count() == 1 && daemon_b.active_session_count() == 1 {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(daemon_a.active_session_count(), 1);
    assert_eq!(daemon_b.active_session_count(), 1);

    let project = ProjectSlug::parse("bidi-demo").expect("slug");
    let mut ids = UlidIdSource;
    let op_a = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Operator),
    };
    append_event(
        &vault_a,
        &local_a,
        &op_a,
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                agent: None,
                title: Some("Bidi Demo".into()),
                brief: None,
                goal: None,
                glyph: None,
                icon: None,
                archived: None,
            }),
        },
        &SystemClock,
        &mut ids,
    )
    .expect("declare project");

    let sid_a = SessionId::parse("01J0000000000000000000001A").expect("sid a");
    let sid_b = SessionId::parse("01J0000000000000000000001B").expect("sid b");
    let key_a = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Agent(sid_a.clone())),
    };
    let key_b = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_b.clone(), WriterRole::Agent(sid_b.clone())),
    };

    for i in 0..12 {
        append_event(
            &vault_a,
            &local_a,
            &key_a,
            EventDraft {
                refs: Refs::default(),
                payload: EventPayload::Pulse(Pulse {
                    agent: agendar_core::model::Agent {
                        session: sid_a.clone(),
                        harness: agendar_core::model::Harness::Generic,
                    },
                    message: format!("from-a-{i}"),
                    boundary: true,
                    eta: None,
                    evidence: Vec::new(),
                }),
            },
            &SystemClock,
            &mut ids,
        )
        .expect("append on A");
        append_event(
            &vault_b,
            &local_b,
            &key_b,
            EventDraft {
                refs: Refs::default(),
                payload: EventPayload::Pulse(Pulse {
                    agent: agendar_core::model::Agent {
                        session: sid_b.clone(),
                        harness: agendar_core::model::Harness::Generic,
                    },
                    message: format!("from-b-{i}"),
                    boundary: true,
                    eta: None,
                    evidence: Vec::new(),
                }),
            },
            &SystemClock,
            &mut ids,
        )
        .expect("append on B");
    }

    let seg_a_rel = format!(
        "projects/bidi-demo/{}/s-01J0000000000000000000001A.jsonl",
        host_a.as_str()
    );
    let seg_b_rel = format!(
        "projects/bidi-demo/{}/s-01J0000000000000000000001B.jsonl",
        host_b.as_str()
    );
    let expected_a = fs::read(vault_a.root().join(&seg_a_rel)).expect("read vault A seg");
    let expected_b = fs::read(vault_b.root().join(&seg_b_rel)).expect("read vault B seg");

    let sync_deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < sync_deadline {
        let got_a_on_b = fs::read(cache_b.join(&seg_a_rel)).ok();
        let got_b_on_a = fs::read(cache_a.join(&seg_b_rel)).ok();
        if got_a_on_b.as_deref() == Some(expected_a.as_slice())
            && got_b_on_a.as_deref() == Some(expected_b.as_slice())
        {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }

    assert_eq!(
        fs::read(cache_b.join(&seg_a_rel)).expect("cache B seg A"),
        expected_a,
        "Host B peer-cache must match Host A Vault byte-for-byte with zero duplicate lines"
    );
    assert_eq!(
        fs::read(cache_a.join(&seg_b_rel)).expect("cache A seg B"),
        expected_b,
        "Host A peer-cache must match Host B Vault byte-for-byte with zero duplicate lines"
    );
    assert_eq!(daemon_a.active_session_count(), 1);
    assert_eq!(daemon_b.active_session_count(), 1);

    let service_a = Service::open(vault_a.root(), local_a.data_root()).expect("service A");
    let service_b = Service::open(vault_b.root(), local_b.data_root()).expect("service B");
    let snap_a = service_a
        .refresh(SystemClock.now(), false)
        .expect("refresh A");
    let snap_b = service_b
        .refresh(SystemClock.now(), false)
        .expect("refresh B");
    assert_eq!(snap_a.state.event_set_digest, snap_b.state.event_set_digest);
    assert!(snap_a.state.diagnostics.is_empty());
    assert!(snap_b.state.diagnostics.is_empty());

    daemon_b.stop();
    daemon_a.stop();
}

#[test]
fn third_party_host_delta_and_blob_relayed_with_gap_free_vault_seeding_and_gc() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "a", None);
    let manifest = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, vault_b_raw, host_b) = setup_host_with_vault(temp.path(), "b", Some(&manifest));
    let (local_c, vault_c, host_c) = setup_host_with_vault(temp.path(), "c", Some(&manifest));

    let project = ProjectSlug::parse("relay-demo").expect("slug");
    let mut ids = UlidIdSource;
    let key_c = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_c.clone(), WriterRole::Operator),
    };

    append_event(
        &vault_c,
        &local_c,
        &key_c,
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                title: Some("Relay Demo".into()),
                brief: Some("Third-party host broadcast".into()),
                goal: Some("Zero-conflict relay".into()),
                archived: None,
                glyph: None,
                icon: None,
                agent: None,
            }),
        },
        &SystemClock,
        &mut ids,
    )
    .expect("declare on C");

    let seg_c_rel = format!("projects/relay-demo/{}/operator.jsonl", host_c.as_str());
    let prefix_bytes = fs::read(vault_c.root().join(&seg_c_rel)).expect("prefix bytes");
    for v in [&vault_a, &vault_b_raw] {
        let dst = v.root().join(&seg_c_rel);
        fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
        fs::write(&dst, &prefix_bytes).expect("seed prefix");
    }

    let png_bytes = b"\x89PNG\r\n\x1a\nfake-iphone-screenshot-bytes";
    let blob_ref = put_blob(
        &vault_c,
        &local_c,
        &project,
        &host_c,
        BlobExt::Png,
        &mut Cursor::new(png_bytes),
    )
    .expect("put blob on C");
    let blob_rel = blob_relative_path(&project, &host_c, &blob_ref.sha256, blob_ref.ext);
    let blob_on_a = vault_a.root().join(&blob_rel);
    fs::create_dir_all(blob_on_a.parent().expect("parent")).expect("mkdir blob");
    fs::copy(vault_c.root().join(&blob_rel), &blob_on_a).expect("copy blob to A");

    let service_c = Service::open(vault_c.root(), local_c.data_root()).expect("service C");
    let mail = service_c
        .mail_post_human(
            &project,
            None,
            None,
            None,
            None,
            "Reply from iPhone over iCloud".into(),
            vec![agendar_core::model::MailAttachment {
                blob: blob_ref.clone(),
                caption: Some("from iPhone".into()),
            }],
            Vec::new(),
        )
        .expect("mail post on C");
    let full_bytes_c = fs::read(vault_c.root().join(&seg_c_rel)).expect("full bytes C");
    assert!(full_bytes_c.len() > prefix_bytes.len());
    fs::write(vault_a.root().join(&seg_c_rel), &full_bytes_c).expect("sync full to A");

    let _ = pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);
    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");
    let mut store_b = PeerStore::load(&local_b).expect("store B");
    store_b.peers[0].static_addr = Some(daemon_a.local_addr().to_string());
    store_b.save(&local_b).expect("save B");

    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("cache B");
    let vault_b = vault_b_raw.with_overlay_root(&cache_b).expect("overlay B");
    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon B");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let got_seg = fs::read(cache_b.join(&seg_c_rel)).ok();
        let got_blob = fs::read(cache_b.join(&blob_rel)).ok();
        if got_seg.as_deref() == Some(full_bytes_c.as_slice())
            && got_blob.as_deref() == Some(png_bytes.as_slice())
        {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }

    assert_eq!(
        fs::read(cache_b.join(&seg_c_rel)).expect("relayed seg on B"),
        full_bytes_c,
        "Host B peer-cache must hold complete gap-free host_c stream"
    );
    assert_eq!(
        fs::read(cache_b.join(&blob_rel)).expect("relayed blob on B"),
        png_bytes,
        "Host B peer-cache must hold verified third-party blob"
    );
    assert_eq!(
        fs::read(vault_b.root().join(&seg_c_rel)).expect("vault B untouched"),
        prefix_bytes,
        "agendar-peer must NEVER write to canonical vault.root()"
    );
    assert!(
        !vault_b.root().join(&blob_rel).exists(),
        "blob must land only in peer-cache overlay"
    );

    let service_b = Service::open(vault_b.root(), local_b.data_root()).expect("service B");
    let snap_b = service_b
        .refresh(SystemClock.now(), false)
        .expect("refresh B");
    let thread = snap_b.state.projects[&project]
        .mail
        .get(&mail.thread_id)
        .expect("relayed iPhone thread visible on Host B");
    assert_eq!(thread.messages[0].body, "Reply from iPhone over iCloud");
    let read_back = read_blob(&vault_b, &project, &blob_ref).expect("read relayed blob");
    assert_eq!(read_back, png_bytes);

    daemon_b.stop();
    daemon_a.stop();
    fs::write(vault_b.root().join(&seg_c_rel), &full_bytes_c).expect("icloud catchup seg");
    fs::create_dir_all(vault_b.root().join(&blob_rel).parent().expect("parent")).expect("mkdir");
    fs::write(vault_b.root().join(&blob_rel), png_bytes).expect("icloud catchup blob");
    let gc = run_overlay_gc(&vault_b, &cache_b).expect("gc");
    assert_eq!(gc.removed_segments, 1);
    assert_eq!(gc.removed_blobs, 1);
    assert!(!cache_b.join(&seg_c_rel).exists());
    assert!(!cache_b.join(&blob_rel).exists());
}

#[test]
fn three_node_multihop_gossip_converges_without_echo_loop() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a, host_a) = setup_host_with_vault(temp.path(), "a", None);
    let manifest = fs::read(vault_a.root().join("vault.json")).expect("manifest");
    let (local_b, vault_b_raw, host_b) = setup_host_with_vault(temp.path(), "b", Some(&manifest));
    let (local_c, vault_c_raw, host_c) = setup_host_with_vault(temp.path(), "c", Some(&manifest));

    let _ = pair_two_hosts(&local_a, &local_b, vault_a.id().as_str(), None);
    let _ = pair_two_hosts(&local_b, &local_c, vault_a.id().as_str(), None);

    let cache_a = ensure_peer_cache_dir(&local_a, &vault_a).expect("cache A");
    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("cache B");
    let cache_c = ensure_peer_cache_dir(&local_c, &vault_c_raw).expect("cache C");
    let vault_b = vault_b_raw.with_overlay_root(&cache_b).expect("overlay B");
    let vault_c = vault_c_raw.with_overlay_root(&cache_c).expect("overlay C");

    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");
    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon B");

    let mut store_b = PeerStore::load(&local_b).expect("store B");
    for p in &mut store_b.peers {
        if p.label == "host-a" {
            p.static_addr = Some(daemon_a.local_addr().to_string());
        }
    }
    store_b.save(&local_b).expect("save B");
    let mut store_c = PeerStore::load(&local_c).expect("store C");
    store_c.peers[0].static_addr = Some(daemon_b.local_addr().to_string());
    store_c.save(&local_c).expect("save C");

    daemon_b.stop();
    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon B restarted");
    let mut store_c = PeerStore::load(&local_c).expect("store C2");
    store_c.peers[0].static_addr = Some(daemon_b.local_addr().to_string());
    store_c.save(&local_c).expect("save C2");
    let daemon_c = PeerDaemon::start(
        &local_c,
        vault_c.clone(),
        host_c.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon C");

    let project = ProjectSlug::parse("mesh-demo").expect("slug");
    let key_a = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Operator),
    };
    let mut ids = UlidIdSource;
    append_event(
        &vault_a,
        &local_a,
        &key_a,
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                title: Some("Mesh Demo".into()),
                brief: Some("A -> B -> C".into()),
                goal: Some("Loop-free gossip".into()),
                archived: None,
                glyph: None,
                icon: None,
                agent: None,
            }),
        },
        &SystemClock,
        &mut ids,
    )
    .expect("write A");

    let seg_a_rel = format!("projects/mesh-demo/{}/operator.jsonl", host_a.as_str());
    let expected_a = fs::read(vault_a.root().join(&seg_a_rel)).expect("read A");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if fs::read(cache_c.join(&seg_a_rel)).ok().as_deref() == Some(expected_a.as_slice()) {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(
        fs::read(cache_c.join(&seg_a_rel)).expect("seg A on C"),
        expected_a,
        "Host C must receive Host A's segment via multi-hop relay through Host B"
    );
    assert!(
        !cache_a.join(&seg_a_rel).exists(),
        "Host A must never have its own host written into its peer-cache"
    );

    thread::sleep(Duration::from_millis(200));
    assert_eq!(fs::read(cache_b.join(&seg_a_rel)).expect("B"), expected_a);
    assert_eq!(fs::read(cache_c.join(&seg_a_rel)).expect("C"), expected_a);

    daemon_c.stop();
    daemon_b.stop();
    daemon_a.stop();
}

#[test]
fn diamond_relay_anti_shrink_and_self_host_blob_refusal() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local, vault, local_host) = setup_host_with_vault(temp.path(), "d", None);
    let cache_dir = ensure_peer_cache_dir(&local, &vault).expect("cache dir");
    let ctx = SyncContext::new(vault, local_host.clone(), cache_dir.clone()).expect("ctx");

    let relay_a = HostId::parse("h-01j0000000000000000000000a").expect("relay A");
    let relay_b = HostId::parse("h-01j0000000000000000000000b").expect("relay B");
    let origin_c = HostId::parse("h-01j0000000000000000000000c").expect("origin C");

    let rel = format!("projects/diamond/{}/operator.jsonl", origin_c.as_str());
    let line1 = b"{\"v\":1,\"seq\":1}\n";
    let line2 = b"{\"v\":1,\"seq\":2}\n";
    let mut both = Vec::new();
    both.extend_from_slice(line1);
    both.extend_from_slice(line2);

    let fast = apply_incoming_delta(
        &ctx,
        &relay_a,
        &DeltaMsg {
            rel_path: rel.clone(),
            byte_start: 0,
            bytes: both.clone(),
        },
    )
    .expect("fast relay");
    assert!(matches!(fast, DeltaOutcome::Applied { .. }));

    let slow = apply_incoming_delta(
        &ctx,
        &relay_b,
        &DeltaMsg {
            rel_path: rel.clone(),
            byte_start: 0,
            bytes: line1.to_vec(),
        },
    )
    .expect("slow relay no-op");
    assert!(matches!(slow, DeltaOutcome::Applied { .. }));
    assert_eq!(
        fs::read(cache_dir.join(&rel)).expect("preserved full overlay"),
        both,
        "anti-shrink must preserve the longer valid overlay copy"
    );

    let good = b"forged self blob";
    let sha = Sha256::from_bytes(good);
    let self_blob = format!(
        "projects/diamond/{}/blobs/{}.txt",
        local_host.as_str(),
        sha.as_str()
    );
    let err = apply_incoming_blob(
        &ctx,
        &relay_a,
        &BlobDataMsg {
            rel_path: self_blob.clone(),
            sha256: sha.as_str().to_owned(),
            bytes: good.to_vec(),
        },
        sha.as_str(),
    );
    assert!(err.is_err(), "blob targeting local_host must be refused");
    assert!(!cache_dir.join(&self_blob).exists());

    let v1_hello = HelloMsg {
        v: 1,
        vault_id: ctx.vault.id().as_str().to_owned(),
        host_id: relay_a.as_str().to_owned(),
        watermarks: BTreeMap::new(),
    };
    let peer = PinnedPeer {
        peer_id: "peer-a".into(),
        label: "a".into(),
        ed25519_pubkey: String::new(),
        pair_discovery_key: String::new(),
        allowed_vault_ids: vec![ctx.vault.id().as_str().to_owned()],
        static_addr: None,
        added_at: "2026-01-01T00:00:00Z".into(),
    };
    assert!(
        agendar_peer::sync::validate_hello(&ctx, &peer, &v1_hello).is_err(),
        "v1 HELLO must be rejected Fail-Closed by v2"
    );
}

fn wait_for_deep_idle(daemon: &PeerDaemon) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last = daemon.relay_scans();
    let mut last_at = Instant::now();
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
        let scans = daemon.relay_scans();
        if scans != last {
            if last_at.elapsed() >= Duration::from_millis(1800) {
                return;
            }
            last = scans;
            last_at = Instant::now();
        }
    }
    panic!("the idle session never backed off to the deep-idle interval");
}

fn wait_for_next_scan(daemon: &PeerDaemon) -> Instant {
    let before = daemon.relay_scans();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if daemon.relay_scans() != before {
            return Instant::now();
        }
        thread::sleep(Duration::from_millis(2));
    }
    panic!("no relay scan within 5 s");
}

fn wait_for_bytes(path: &std::path::Path, expected: &[u8], within: Duration) -> Option<Duration> {
    let started = Instant::now();
    while started.elapsed() < within {
        if fs::read(path).ok().as_deref() == Some(expected) {
            return Some(started.elapsed());
        }
        thread::sleep(Duration::from_millis(5));
    }
    None
}

#[test]
fn idle_session_backs_off_and_notify_dirty_relays_a_new_delta_at_once() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (local_a, vault_a_raw, host_a) = setup_host_with_vault(temp.path(), "idle-a", None);
    let manifest_bytes = fs::read(vault_a_raw.root().join("vault.json")).expect("manifest");
    let (local_b, vault_b_raw, host_b) =
        setup_host_with_vault(temp.path(), "idle-b", Some(&manifest_bytes));
    let _ = pair_two_hosts(&local_a, &local_b, vault_a_raw.id().as_str(), None);

    let cache_b = ensure_peer_cache_dir(&local_b, &vault_b_raw).expect("cache B");
    let vault_b = vault_b_raw.with_overlay_root(&cache_b).expect("overlay B");
    let daemon_a = PeerDaemon::start(
        &local_a,
        vault_a_raw.clone(),
        host_a.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon A");
    let daemon_b = PeerDaemon::start(
        &local_b,
        vault_b.clone(),
        host_b.clone(),
        DaemonOptions::loopback(0),
    )
    .expect("daemon B");
    let mut store_b = PeerStore::load(&local_b).expect("store B");
    store_b.peers[0].static_addr = Some(daemon_a.local_addr().to_string());
    store_b.save(&local_b).expect("save store B");
    let connect_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < connect_deadline
        && !(daemon_a.active_session_count() == 1 && daemon_b.active_session_count() == 1)
    {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(daemon_a.active_session_count(), 1);

    let project = ProjectSlug::parse("idle-demo").expect("slug");
    let mut ids = UlidIdSource;
    let key = WriterKey {
        project: project.clone(),
        writer: WriterId::new(host_a.clone(), WriterRole::Operator),
    };
    let mut append = |title: &str| {
        append_event(
            &vault_a_raw,
            &local_a,
            &key,
            EventDraft {
                refs: Refs::default(),
                payload: EventPayload::ProjectDeclared(ProjectDeclared {
                    agent: None,
                    title: Some(title.into()),
                    brief: None,
                    goal: None,
                    glyph: None,
                    icon: None,
                    archived: None,
                }),
            },
            &SystemClock,
            &mut ids,
        )
        .expect("append on A");
    };
    let rel = format!("projects/idle-demo/{}/operator.jsonl", host_a.as_str());
    let source = vault_a_raw.root().join(&rel);
    let relayed = cache_b.join(&rel);

    append("first");
    let expected = fs::read(&source).expect("read A");
    assert!(
        wait_for_bytes(&relayed, &expected, Duration::from_secs(5)).is_some(),
        "the first write is relayed"
    );

    wait_for_deep_idle(&daemon_a);
    let before = daemon_a.relay_scans();
    thread::sleep(Duration::from_secs(4));
    let idle_scans = daemon_a.relay_scans() - before;
    assert!(
        idle_scans <= 4,
        "an idle session scans at most every 2 s, ran {idle_scans} scans in 4 s"
    );

    append("second");
    let expected = fs::read(&source).expect("read A");
    assert!(
        wait_for_bytes(&relayed, &expected, Duration::from_secs(4)).is_some(),
        "an unsignalled write is relayed by the next idle scan"
    );

    wait_for_deep_idle(&daemon_a);
    wait_for_next_scan(&daemon_a);
    append("third");
    daemon_a.notify_dirty();
    let expected = fs::read(&source).expect("read A");
    let latency = wait_for_bytes(&relayed, &expected, Duration::from_secs(4))
        .expect("the signalled write is relayed");
    assert!(
        latency < Duration::from_millis(1000),
        "notify_dirty must not wait out the 2 s idle interval (took {latency:?})"
    );

    daemon_b.stop();
    daemon_a.stop();
}

#[test]
fn blob_get_for_a_copy_that_cannot_be_served_answers_not_found() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (_local, vault, local_host) = setup_host_with_vault(temp.path(), "serve", None);
    let cache_dir = temp.path().join("serve-cache");
    fs::create_dir_all(&cache_dir).expect("cache");
    let ctx = SyncContext::new(vault.clone(), local_host.clone(), cache_dir).expect("ctx");

    let good = b"\x89PNG\r\n\x1a\nauthentic";
    let sha = Sha256::from_bytes(good);
    let rel = format!(
        "projects/demo/{}/blobs/{}.png",
        local_host.as_str(),
        sha.as_str()
    );
    let path = vault.root().join(&rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, b"\x89PNG\r\n\x1a\nhalf-sync").expect("damaged copy");

    let req = BlobGetMsg {
        rel_path: rel.clone(),
        expected_sha256: sha.as_str().to_owned(),
    };
    let resp = handle_blob_get(&ctx, &req).expect("a damaged copy is not a session error");
    assert_eq!(resp.rel_path, rel);
    assert!(resp.sha256.is_empty() && resp.bytes.is_empty(), "{resp:?}");

    fs::write(&path, good).expect("good copy");
    let served = handle_blob_get(&ctx, &req).expect("served");
    assert_eq!(served.bytes, good);
    assert_eq!(served.sha256, sha.as_str());
}
