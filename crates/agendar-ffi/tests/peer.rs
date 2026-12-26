#![forbid(unsafe_code)]

use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use agendar_core::model::{EventPayload, ProjectDeclared, ProjectSlug, Refs, WriterId, WriterRole};
use agendar_core::service::Service;
use agendar_core::vault::writer::{EventDraft, SystemClock, UlidIdSource, WriterKey, append_event};
use agendar_ffi::{FfiError, MailImageUpload, Session};
use agendar_peer::config::PeerConfig;
use agendar_peer::daemon::{DaemonOptions, PeerDaemon};
use agendar_peer::pairing::PairingInvite;

const PROJECT: &str = "peer-mobile";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake-iphone-photo";

struct Mac {
    service: Service,
    data: PathBuf,
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

fn mac_and_phone(root: &Path) -> (Mac, Session, PathBuf) {
    let mac_vault = root.join("mac-vault");
    let mac_data = root.join("mac-data");
    let phone_vault = root.join("phone-vault");
    let phone_data = root.join("phone-data");
    for dir in [&mac_vault, &mac_data, &phone_vault, &phone_data] {
        fs::create_dir_all(dir).expect("dir");
    }
    let (service, _) = Service::init(&mac_vault, &mac_data).expect("init mac");
    fs::copy(mac_vault.join("vault.json"), phone_vault.join("vault.json")).expect("manifest");
    fs::create_dir_all(phone_vault.join("projects")).expect("projects");

    let slug = ProjectSlug::parse(PROJECT).expect("slug");
    append_event(
        service.vault(),
        service.local(),
        &WriterKey {
            project: slug,
            writer: WriterId::new(service.host().clone(), WriterRole::Operator),
        },
        EventDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(ProjectDeclared {
                title: Some("Peer Mobile".into()),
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
    .expect("declare on mac");

    let phone = Session::open(
        phone_vault.to_string_lossy().into_owned(),
        phone_data.to_string_lossy().into_owned(),
    )
    .expect("open phone session");
    (
        Mac {
            service,
            data: mac_data,
        },
        phone,
        phone_data,
    )
}

fn invite(mac: &Mac) -> (String, thread::JoinHandle<()>) {
    let invite = PairingInvite::start(
        mac.service.local(),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Some("127.0.0.1".into()),
        "mac-mini".into(),
        Some(mac.service.vault().id().as_str().to_owned()),
        Duration::from_secs(10),
    )
    .expect("invite");
    let uri = invite.uri().format();
    let local = mac.service.local().clone();
    let handle = thread::spawn(move || {
        invite.wait_for_join(&local).expect("phone joined");
    });
    (uri, handle)
}

fn core_code(error: FfiError) -> (String, Option<String>) {
    let FfiError::Core { code, detail, .. } = error else {
        panic!("a core error, got {error:?}");
    };
    (code, detail)
}

#[test]
fn a_phone_pairs_pulls_pushes_an_image_and_unpairs() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mac, phone, phone_data) = mac_and_phone(temp.path());

    let status = phone.peer_status().expect("status");
    assert!(!status.enabled && status.peers.is_empty());
    assert_eq!((status.peer_id, status.fingerprint), (None, None));
    assert!(!phone_data.join("peer-identity.json").exists());
    let off = phone.peer_sync_once(true, 1000).expect("sync while off");
    assert!(!off.enabled && off.outcomes.is_empty());

    let port = free_port();
    PeerConfig {
        enabled: true,
        listen_port: port,
        ..PeerConfig::default()
    }
    .save(mac.service.local())
    .expect("mac config");
    let (uri, inviter) = invite(&mac);
    let joined = phone
        .peer_join(uri, "iphone".into(), None)
        .expect("peer_join");
    inviter.join().expect("inviter thread");
    assert_eq!(joined.label, "mac-mini");
    assert_eq!(
        joined.static_addr.as_deref(),
        Some(format!("127.0.0.1:{port}").as_str())
    );

    let status = phone.peer_status().expect("status after join");
    assert!(status.enabled, "joining turns peer sync on");
    assert!(status.peer_id.is_some() && status.fingerprint.is_some());
    assert_eq!(status.peers, vec![joined.clone()]);
    let cache = phone_data
        .join("peer-cache")
        .join(mac.service.vault().id().as_str());
    assert!(cache.is_dir(), "joining creates the peer-cache");

    let daemon = PeerDaemon::start(
        mac.service.local(),
        mac.service.vault().clone(),
        mac.service.host().clone(),
        DaemonOptions::loopback(port),
    )
    .expect("mac daemon");

    let pulled = phone.peer_sync_once(true, 5000).expect("pull");
    assert_eq!(
        (pulled.peers_tried, pulled.peers_synced),
        (1, 1),
        "{pulled:?}"
    );
    assert!(pulled.deltas_received >= 1, "{pulled:?}");
    assert!(pulled.outcomes[0].connected && pulled.outcomes[0].error.is_none());
    phone.refresh(5000).expect("refresh");

    let write = phone
        .mail_post(
            PROJECT.into(),
            None,
            None,
            "Sent from iPhone".into(),
            vec![MailImageUpload {
                data: PNG.to_vec(),
                ext: "png".into(),
                caption: Some("photo".into()),
            }],
            Vec::new(),
            Vec::new(),
        )
        .expect("mail_post on the phone");
    assert!(!write.message_id.is_empty());
    let pushed = phone.peer_sync_once(false, 3000).expect("push");
    assert_eq!(pushed.peers_synced, 1, "{pushed:?}");
    assert!(
        pushed.deltas_sent >= 1 && pushed.bytes_sent > 0,
        "{pushed:?}"
    );

    let mac_cache = mac
        .data
        .join("peer-cache")
        .join(mac.service.vault().id().as_str());
    let images = find_files(&mac_cache, "png");
    assert_eq!(images.len(), 1, "the photo reached the Mac's peer-cache");
    assert_eq!(fs::read(&images[0]).expect("photo"), PNG);
    assert!(
        find_files(mac.service.vault().root(), "png").is_empty(),
        "nothing is written inside the Mac's Vault"
    );

    let cleared = phone
        .peer_set_addr("mac-mini".into(), Some("  ".into()))
        .expect("clear addr");
    assert_eq!(cleared.peers[0].static_addr, None);
    assert_eq!(
        phone
            .peer_sync_once(true, 1000)
            .expect("no address")
            .peers_tried,
        0
    );
    let set = phone
        .peer_set_addr(joined.peer_id.clone(), Some(format!("127.0.0.1:{port}")))
        .expect("set addr by id");
    assert_eq!(
        set.peers[0].static_addr.as_deref(),
        Some(format!("127.0.0.1:{port}").as_str())
    );
    assert_eq!(
        core_code(
            phone
                .peer_set_addr("nobody".into(), None)
                .expect_err("unknown")
        )
        .0,
        "E_NOT_FOUND"
    );

    let off = phone.peer_set_enabled(false).expect("disable");
    assert!(!off.enabled && off.peers.len() == 1);
    assert!(!phone.peer_sync_once(false, 1000).expect("off").enabled);
    assert!(phone.peer_set_enabled(true).expect("enable").enabled);

    let removed = phone.peer_remove("mac-mini".into()).expect("remove");
    assert!(removed.peers.is_empty() && removed.enabled);
    assert_eq!(
        core_code(phone.peer_remove("mac-mini".into()).expect_err("gone")).0,
        "E_NOT_FOUND"
    );

    daemon.stop();
}

#[test]
fn a_bad_invitation_or_label_is_a_validation_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (_mac, phone, phone_data) = mac_and_phone(temp.path());

    let error = phone
        .peer_join("https://example.com".into(), "iphone".into(), None)
        .expect_err("not a pairing uri");
    assert_eq!(core_code(error).0, "E_VALIDATION");

    let uri = dead_invitation();
    let blank = phone
        .peer_join(uri.clone(), "   ".into(), None)
        .expect_err("blank label");
    assert_eq!(
        core_code(blank),
        ("E_VALIDATION".into(), Some("blank_string".into()))
    );
    let control = phone
        .peer_join(uri, "two\nlines".into(), None)
        .expect_err("control character");
    assert_eq!(
        core_code(control),
        ("E_VALIDATION".into(), Some("control_character".into()))
    );
    assert!(!phone_data.join("peers.json").exists());
    assert!(!phone.peer_status().expect("status").enabled);
}

#[test]
fn an_unreachable_invitation_is_retryable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (_mac, phone, _) = mac_and_phone(temp.path());
    let FfiError::Core {
        code, retryable, ..
    } = phone
        .peer_join(dead_invitation(), "iphone".into(), None)
        .expect_err("nobody listening")
    else {
        panic!("a core error");
    };
    assert_eq!(code, "E_IO");
    assert!(retryable);
}

#[test]
fn the_udl_declares_the_peer_calls() {
    let udl = include_str!("../src/agendar.udl");
    for line in [
        "PeerStatus peer_status();",
        "PeerStatus peer_set_enabled(boolean enabled);",
        "PeerInfo peer_join(string pair_uri, string label, string? static_addr);",
        "PeerStatus peer_remove(string peer_id_or_label);",
        "PeerStatus peer_set_addr(string peer_id_or_label, string? static_addr);",
        "PeerSyncReport peer_sync_once(boolean pull, u32 timeout_ms);",
        "dictionary PeerInfo {",
        "dictionary PeerStatus {",
        "dictionary PeerSyncOutcome {",
        "dictionary PeerSyncReport {",
    ] {
        assert!(udl.contains(line), "missing from agendar.udl: {line}");
    }
}

fn dead_invitation() -> String {
    format!(
        "agendar-pair://v1/127.0.0.1:{}/{}/{}",
        free_port(),
        "ab".repeat(32),
        "cd".repeat(16)
    )
}

fn find_files(root: &Path, ext: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == ext) {
                found.push(path);
            }
        }
    }
    found
}
