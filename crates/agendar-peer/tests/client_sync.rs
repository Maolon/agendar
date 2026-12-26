#![forbid(unsafe_code)]

use std::fs;
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use agendar_core::model::{
    BlobExt, BlobRef, EventPayload, HostId, MailAttachment, ProjectDeclared, ProjectSlug, Refs,
    WriterId, WriterRole,
};
use agendar_core::runtime::{HostIdentity, LocalPaths};
use agendar_core::service::Service;
use agendar_core::vault::blobs::put_blob;
use agendar_core::vault::paths::{Vault, blob_relative_path};
use agendar_core::vault::writer::{
    Clock, EventDraft, SystemClock, UlidIdSource, WriterKey, append_event,
};

use agendar_peer::client::{PeerSyncOutcome, SyncOnceReport, sync_once};
use agendar_peer::config::{PeerConfig, PeerStore, PinnedPeer};
use agendar_peer::daemon::{DaemonOptions, PeerDaemon};
use agendar_peer::pairing::{PairingInvite, join_invite};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-iphone-screenshot-bytes";

struct Host {
    local: LocalPaths,
    vault: Vault,
    host: HostId,
}

fn host(root: &Path, name: &str, manifest: Option<&[u8]>) -> Host {
    let data_dir = root.join(format!("{name}-data"));
    let vault_dir = root.join(format!("{name}-vault"));
    fs::create_dir_all(&data_dir).expect("data dir");
    fs::create_dir_all(&vault_dir).expect("vault dir");
    let local = LocalPaths::new(&data_dir).expect("local paths");
    let vault = match manifest {
        Some(bytes) => {
            fs::write(vault_dir.join("vault.json"), bytes).expect("manifest");
            fs::create_dir_all(vault_dir.join("projects")).expect("projects");
            Vault::open(&vault_dir).expect("open vault")
        }
        None => Vault::init(&vault_dir, &SystemClock, &mut UlidIdSource).expect("init vault"),
    };
    let host = HostIdentity::load_or_create(local.data_root(), SystemClock.now())
        .expect("identity")
        .host;
    Host { local, vault, host }
}

fn mac_and_phone(root: &Path) -> (Host, Host) {
    let mac = host(root, "mac", None);
    let manifest = fs::read(mac.vault.root().join("vault.json")).expect("manifest");
    let phone = host(root, "phone", Some(&manifest));
    (mac, phone)
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

fn enable(local: &LocalPaths, listen_port: u16) {
    PeerConfig {
        enabled: true,
        listen_port,
        ..PeerConfig::default()
    }
    .save(local)
    .expect("save peer config");
}

fn pair(inviter: &Host, joiner: &Host, static_addr: Option<String>) -> (PinnedPeer, PinnedPeer) {
    let vault_id = inviter.vault.id().as_str().to_owned();
    let invite = PairingInvite::start(
        &inviter.local,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Some("127.0.0.1".into()),
        "mac-mini".into(),
        Some(vault_id.clone()),
        Duration::from_secs(10),
    )
    .expect("invite");
    let uri = invite.uri().format();
    let local = inviter.local.clone();
    let handle = thread::spawn(move || invite.wait_for_join(&local));
    let on_joiner = join_invite(
        &joiner.local,
        &uri,
        "iphone".into(),
        Some(vault_id),
        static_addr,
    )
    .expect("join");
    let on_inviter = handle.join().expect("thread").expect("invite ok");
    (on_inviter, on_joiner)
}

fn paired_with_daemon(root: &Path) -> (Host, Host, PeerDaemon) {
    let (mac, phone) = mac_and_phone(root);
    let port = free_port();
    enable(&mac.local, port);
    enable(&phone.local, 0);
    let (_, mac_on_phone) = pair(&mac, &phone, None);
    assert_eq!(
        mac_on_phone.static_addr.as_deref(),
        Some(format!("127.0.0.1:{port}").as_str()),
        "the joiner derives the daemon address from the advertised listen_port"
    );
    let daemon = PeerDaemon::start(
        &mac.local,
        mac.vault.clone(),
        mac.host.clone(),
        DaemonOptions::loopback(port),
    )
    .expect("daemon");
    (mac, phone, daemon)
}

fn declare(h: &Host, project: &ProjectSlug) {
    append_event(
        &h.vault,
        &h.local,
        &WriterKey {
            project: project.clone(),
            writer: WriterId::new(h.host.clone(), WriterRole::Operator),
        },
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                title: Some("Peer Demo".into()),
                brief: None,
                goal: None,
                archived: None,
                glyph: None,
                icon: None,
                agent: None,
            }),
        },
        &SystemClock,
        &mut UlidIdSource,
    )
    .expect("declare");
}

fn post_mail_with_image(h: &Host, project: &ProjectSlug, body: &str) -> BlobRef {
    declare(h, project);
    let blob = put_blob(
        &h.vault,
        &h.local,
        project,
        &h.host,
        BlobExt::Png,
        &mut Cursor::new(PNG),
    )
    .expect("put blob");
    let service = Service::open(h.vault.root(), h.local.data_root()).expect("service");
    service
        .mail_post_human(
            project,
            None,
            None,
            None,
            None,
            body.into(),
            vec![MailAttachment {
                blob: blob.clone(),
                caption: Some("from iPhone".into()),
            }],
            Vec::new(),
        )
        .expect("mail post");
    blob
}

fn operator_rel(project: &ProjectSlug, host: &HostId) -> String {
    format!(
        "projects/{}/{}/operator.jsonl",
        project.as_str(),
        host.as_str()
    )
}

fn wait_for_file(path: &Path, expected: &[u8], within: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < within {
        if fs::read(path).is_ok_and(|bytes| bytes == expected) {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

fn only(report: &SyncOnceReport) -> &PeerSyncOutcome {
    assert_eq!(report.outcomes.len(), 1, "{report:?}");
    &report.outcomes[0]
}

#[test]
fn pairing_advertises_listen_port_and_an_explicit_static_addr_wins() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone) = mac_and_phone(temp.path());

    let (_, unknown) = pair(&mac, &phone, None);
    assert_eq!(unknown.static_addr, None);

    enable(&mac.local, 47947);
    let (_, derived) = pair(&mac, &phone, None);
    assert_eq!(derived.static_addr.as_deref(), Some("127.0.0.1:47947"));

    let (_, blank) = pair(&mac, &phone, Some("  ".into()));
    assert_eq!(blank.static_addr.as_deref(), Some("127.0.0.1:47947"));

    let (_, explicit) = pair(&mac, &phone, Some("mac.tail.ts.net:5000".into()));
    assert_eq!(
        explicit.static_addr.as_deref(),
        Some("mac.tail.ts.net:5000")
    );

    let store = PeerStore::load(&phone.local).expect("phone store");
    assert_eq!(store.peers.len(), 1);
    let on_mac = PeerStore::load(&mac.local).expect("mac store");
    assert_eq!(on_mac.peers.len(), 1);
    assert_eq!(on_mac.peers[0].static_addr, None);
}

#[test]
fn push_delivers_a_write_and_its_image_on_the_same_connection() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone, daemon) = paired_with_daemon(temp.path());
    let project = ProjectSlug::parse("peer-push").expect("slug");
    let blob = post_mail_with_image(&phone, &project, "Reply from iPhone");

    let seg_rel = operator_rel(&project, &phone.host);
    let blob_rel = blob_relative_path(&project, &phone.host, &blob.sha256, blob.ext);
    let phone_seg = fs::read(phone.vault.root().join(&seg_rel)).expect("phone segment");

    let start = Instant::now();
    let report = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        false,
        Duration::from_secs(5),
    )
    .expect("sync once");
    let took = start.elapsed();

    let outcome = only(&report);
    assert!(report.enabled);
    assert_eq!(
        (report.peers_tried, report.peers_synced),
        (1, 1),
        "{report:?}"
    );
    assert!(outcome.connected && outcome.error.is_none(), "{outcome:?}");
    assert!(outcome.deltas_sent >= 1);
    assert_eq!(outcome.bytes_sent, phone_seg.len() as u64);
    assert_eq!(report.deltas_sent, outcome.deltas_sent);
    assert_eq!((outcome.deltas_received, outcome.blobs_received), (0, 0));
    assert!(took < Duration::from_secs(2), "push took {took:?}");

    let mac_cache = mac.local.peer_cache_dir(mac.vault.id());
    assert!(wait_for_file(
        &mac_cache.join(&seg_rel),
        &phone_seg,
        Duration::from_secs(1)
    ));
    assert_eq!(
        fs::read(mac_cache.join(&blob_rel)).expect("image reached the Mac"),
        PNG
    );
    assert!(!mac.vault.root().join(&seg_rel).exists());
    assert!(!mac.vault.root().join(&blob_rel).exists());

    let again = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        false,
        Duration::from_secs(5),
    )
    .expect("sync again");
    assert_eq!((again.peers_synced, again.deltas_sent), (1, 0), "{again:?}");

    daemon.stop();
}

#[test]
fn pull_receives_deltas_and_blobs_into_peer_cache_only() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone, daemon) = paired_with_daemon(temp.path());
    let project = ProjectSlug::parse("peer-pull").expect("slug");
    let blob = post_mail_with_image(&mac, &project, "Reply from the Mac");
    let seg_rel = operator_rel(&project, &mac.host);
    let blob_rel = blob_relative_path(&project, &mac.host, &blob.sha256, blob.ext);
    let mac_seg = fs::read(mac.vault.root().join(&seg_rel)).expect("mac segment");
    let phone_cache = phone.local.peer_cache_dir(phone.vault.id());

    let push = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        false,
        Duration::from_secs(5),
    )
    .expect("push");
    assert_eq!(
        (push.peers_synced, push.deltas_received),
        (1, 0),
        "{push:?}"
    );
    assert!(!phone_cache.join(&seg_rel).exists());

    let pull = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("pull");
    let outcome = only(&pull);
    assert!(outcome.connected && outcome.error.is_none(), "{outcome:?}");
    assert!(outcome.deltas_received >= 1, "{outcome:?}");
    assert_eq!(outcome.blobs_received, 1, "{outcome:?}");
    assert_eq!(
        outcome.bytes_received,
        mac_seg.len() as u64 + PNG.len() as u64
    );
    assert_eq!(
        fs::read(phone_cache.join(&seg_rel)).expect("segment"),
        mac_seg
    );
    assert_eq!(fs::read(phone_cache.join(&blob_rel)).expect("blob"), PNG);
    assert!(!phone.vault.root().join(&seg_rel).exists());
    assert!(!phone.vault.root().join(&blob_rel).exists());

    let service = Service::open(phone.vault.root(), phone.local.data_root()).expect("service");
    let fresh = service.refresh(SystemClock.now(), false).expect("refresh");
    assert_eq!(
        fresh
            .state
            .projects
            .get(&project)
            .expect("project via overlay")
            .summary
            .title,
        "Peer Demo"
    );

    let again = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("pull again");
    assert_eq!(
        (
            again.peers_synced,
            again.deltas_received,
            again.blobs_received
        ),
        (1, 0, 0),
        "{again:?}"
    );

    for rel in [&seg_rel, &blob_rel] {
        let dst = phone.vault.root().join(rel);
        fs::create_dir_all(dst.parent().expect("parent")).expect("mkdir");
        fs::copy(mac.vault.root().join(rel), &dst).expect("simulated iCloud copy");
    }
    declare(&mac, &project);
    let gc_pull = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("pull after iCloud");
    assert_eq!(gc_pull.deltas_received, 1, "{gc_pull:?}");
    assert_eq!(
        fs::read(phone_cache.join(&seg_rel)).expect("segment"),
        fs::read(mac.vault.root().join(&seg_rel)).expect("mac segment")
    );
    assert!(!phone_cache.join(&blob_rel).exists(), "GC retired the blob");

    daemon.stop();
}

#[test]
fn a_pull_asks_again_for_blobs_an_earlier_pull_never_received() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone, daemon) = paired_with_daemon(temp.path());
    let project = ProjectSlug::parse("peer-retry").expect("slug");
    let blob = post_mail_with_image(&mac, &project, "Four screenshots");
    let seg_rel = operator_rel(&project, &mac.host);
    let blob_rel = blob_relative_path(&project, &mac.host, &blob.sha256, blob.ext);
    let phone_cache = phone.local.peer_cache_dir(phone.vault.id());

    let first = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("pull");
    assert_eq!(only(&first).blobs_received, 1, "{first:?}");
    assert!(phone_cache.join(&seg_rel).exists());

    fs::remove_file(phone_cache.join(&blob_rel)).expect("drop cached blob");

    let again = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("pull again");
    let outcome = only(&again);
    assert!(outcome.connected && outcome.error.is_none(), "{outcome:?}");
    assert_eq!(outcome.deltas_received, 0, "{outcome:?}");
    assert_eq!(
        outcome.blobs_received, 1,
        "the missing blob is asked for again: {outcome:?}"
    );
    assert_eq!(fs::read(phone_cache.join(&blob_rel)).expect("blob"), PNG);

    let quiet = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("quiet pull");
    assert_eq!(
        (quiet.deltas_received, quiet.blobs_received),
        (0, 0),
        "{quiet:?}"
    );

    fs::remove_file(phone_cache.join(&blob_rel)).expect("drop cached blob");
    let push = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        false,
        Duration::from_secs(5),
    )
    .expect("push");
    assert_eq!(push.blobs_received, 0, "{push:?}");
    assert!(!phone_cache.join(&blob_rel).exists());

    daemon.stop();
}

#[test]
fn an_offline_peer_is_recorded_and_the_next_one_still_syncs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (_mac, phone, daemon) = paired_with_daemon(temp.path());

    let manifest = fs::read(phone.vault.root().join("vault.json")).expect("manifest");
    let offline = host(temp.path(), "offline", Some(&manifest));
    let (_, mut offline_on_phone) = pair(&offline, &phone, None);
    offline_on_phone.label = "offline-mbp".into();
    let mut store = PeerStore::load(&phone.local).expect("store");
    let dead = format!("127.0.0.1:{}", free_port());
    assert!(store.set_static_addr(&offline_on_phone.peer_id, Some(dead.clone())));
    store.peers.reverse();
    store.save(&phone.local).expect("save");

    let report = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(5),
    )
    .expect("sync once");
    assert_eq!(
        (report.peers_tried, report.peers_synced),
        (2, 1),
        "{report:?}"
    );
    let first = &report.outcomes[0];
    assert_eq!(first.addr, dead);
    assert!(!first.connected && first.error.is_some(), "{first:?}");
    let second = &report.outcomes[1];
    assert!(second.connected && second.error.is_none(), "{second:?}");

    daemon.stop();
}

#[test]
fn a_revoked_phone_is_refused_at_the_handshake_without_failing_the_call() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone, daemon) = paired_with_daemon(temp.path());
    let mut store = PeerStore::load(&mac.local).expect("mac store");
    assert!(store.remove_by_id_or_label("iphone").is_some());
    store.save(&mac.local).expect("save");

    let report = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        false,
        Duration::from_secs(3),
    )
    .expect("sync once");
    let outcome = only(&report);
    assert_eq!(report.peers_synced, 0);
    assert!(!outcome.connected && outcome.error.is_some(), "{outcome:?}");

    daemon.stop();
}

#[test]
fn nothing_is_dialed_without_an_eligible_peer() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone) = mac_and_phone(temp.path());
    enable(&phone.local, 0);

    let report = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(1),
    )
    .expect("unpaired");
    assert_eq!(
        report,
        SyncOnceReport {
            enabled: true,
            ..SyncOnceReport::default()
        }
    );

    let _ = pair(&mac, &phone, None);
    let report = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(1),
    )
    .expect("no address");
    assert_eq!(report.peers_tried, 0);

    PeerConfig::default().save(&phone.local).expect("disable");
    let report = sync_once(
        &phone.local,
        &phone.vault,
        &phone.host,
        true,
        Duration::from_secs(1),
    )
    .expect("disabled");
    assert!(!report.enabled);
}
