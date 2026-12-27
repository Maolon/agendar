#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use agendar_core::model::{HostId, Sha256};
use agendar_core::runtime::{HostIdentity, LocalPaths};
use agendar_core::vault::paths::Vault;
use agendar_core::vault::writer::{Clock, SystemClock, UlidIdSource};
use agendar_peer::client::sync_once;
use agendar_peer::config::{PeerConfig, PeerIdentity, PeerStore, ensure_peer_cache_dir};
use agendar_peer::daemon::{DaemonOptions, PeerDaemon};
use agendar_peer::pairing::{PairingInvite, join_invite};
use agendar_peer::sync::{SyncContext, run_peer_session};
use agendar_peer::tls::{build_mtls_client_config, peer_server_name};
use rustls::{ClientConnection, StreamOwned};

struct Host {
    local: LocalPaths,
    vault: Vault,
    id: HostId,
    cache: PathBuf,
}

fn host(root: &Path, name: &str, manifest: Option<&[u8]>) -> Host {
    let data = root.join(format!("{name}-data"));
    let dir = root.join(format!("{name}-vault"));
    fs::create_dir_all(&data).expect("data");
    fs::create_dir_all(dir.join("projects")).expect("vault");
    let local = LocalPaths::new(&data).expect("local");
    let vault = match manifest {
        Some(bytes) => {
            fs::write(dir.join("vault.json"), bytes).expect("manifest");
            Vault::open(&dir).expect("open")
        }
        None => {
            fs::remove_dir(dir.join("projects")).expect("empty");
            Vault::init(&dir, &SystemClock, &mut UlidIdSource).expect("init")
        }
    };
    let id = HostIdentity::load_or_create(local.data_root(), SystemClock.now())
        .expect("identity")
        .host;
    let cache = ensure_peer_cache_dir(&local, &vault).expect("cache");
    Host {
        local,
        vault,
        id,
        cache,
    }
}

fn hosts(root: &Path) -> (Host, Host) {
    let a = host(root, "a", None);
    let manifest = fs::read(a.vault.root().join("vault.json")).expect("manifest");
    let b = host(root, "b", Some(&manifest));
    (a, b)
}

fn stream(host: &Host, number: usize) -> String {
    format!("projects/demo/{}/s-{number:026}.jsonl", host.id.as_str())
}

fn write(host: &Host, rel: &str, bytes: &[u8]) {
    let path = host.vault.root().join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, bytes).expect("write");
}

struct Session {
    daemon: PeerDaemon,
    stop: Arc<AtomicBool>,
    client: JoinHandle<agendar_peer::Result<()>>,
}

impl Session {
    fn start(a: &Host, b: &Host) -> Self {
        let vault_id = a.vault.id().as_str().to_owned();
        let invite = PairingInvite::start(
            &a.local,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            Some("127.0.0.1".into()),
            "host-a".into(),
            Some(vault_id.clone()),
            Duration::from_secs(10),
        )
        .expect("invite");
        let uri = invite.uri().format();
        let inviter = a.local.clone();
        let waiting = thread::spawn(move || invite.wait_for_join(&inviter));
        let a_on_b =
            join_invite(&b.local, &uri, "host-b".into(), Some(vault_id), None).expect("join");
        waiting.join().expect("thread").expect("invite");

        let daemon = PeerDaemon::start(
            &a.local,
            a.vault.clone(),
            a.id.clone(),
            DaemonOptions::loopback(0),
        )
        .expect("daemon");
        let identity = PeerIdentity::load_or_create(&b.local).expect("identity");
        let config = build_mtls_client_config(&identity, a_on_b.pubkey_bytes().expect("key"))
            .expect("tls config");
        let mut socket = TcpStream::connect(daemon.local_addr()).expect("connect");
        let mut conn = ClientConnection::new(config, peer_server_name()).expect("conn");
        while conn.is_handshaking() {
            conn.complete_io(&mut socket).expect("handshake");
        }
        let ctx = SyncContext::new(b.vault.clone(), b.id.clone(), b.cache.clone()).expect("ctx");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let client = thread::spawn(move || {
            let mut tls = StreamOwned::new(conn, socket);
            run_peer_session(&ctx, &a_on_b, &mut tls, &stopped)
        });
        Self {
            daemon,
            stop,
            client,
        }
    }

    fn wait(&self, what: &str, ready: impl Fn() -> bool) {
        let started = Instant::now();
        while !ready() {
            assert!(
                !self.client.is_finished(),
                "the session ended before {what}"
            );
            assert!(started.elapsed() < Duration::from_secs(40), "no {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn finish(self) {
        self.stop.store(true, Ordering::Relaxed);
        self.client.join().expect("thread").expect("session");
        self.daemon.stop();
    }
}

fn holds(root: &Path, rel: &str, bytes: &[u8]) -> bool {
    fs::read(root.join(rel)).is_ok_and(|held| held == bytes)
}

#[test]
fn a_line_too_long_to_read_keeps_its_place_and_the_lines_after_it_arrive() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let long = stream(&a, 101);
    let mut bytes = b"{\"n\":1}\n".to_vec();
    bytes.extend_from_slice(&vec![b'x'; 100_000]);
    bytes.extend_from_slice(b"\n{\"n\":2}\n");
    write(&a, &long, &bytes);

    let huge = stream(&a, 102);
    let mut beyond_a_frame = b"{\"n\":1}\n".to_vec();
    let before = beyond_a_frame.clone();
    beyond_a_frame.extend_from_slice(&vec![b'x'; agendar_peer::MAX_FRAME_BYTES + 1]);
    beyond_a_frame.extend_from_slice(b"\n");
    write(&a, &huge, &beyond_a_frame);

    let session = Session::start(&a, &b);
    session.wait("the whole stream", || holds(&b.cache, &long, &bytes));
    session.wait("the lines before the huge one", || {
        holds(&b.cache, &huge, &before)
    });

    OpenOptions::new()
        .append(true)
        .open(a.vault.root().join(&long))
        .expect("open")
        .write_all(b"{\"n\":3}\n")
        .expect("append");
    bytes.extend_from_slice(b"{\"n\":3}\n");
    session.wait("the appended line", || holds(&b.cache, &long, &bytes));
    session.finish();
}

#[test]
fn one_attachment_named_by_several_events_is_asked_for_once() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let image = vec![7_u8; 50_000];
    let sha = Sha256::from_bytes(&image);
    let blob = format!("projects/demo/{}/blobs/{}.png", a.id.as_str(), sha.as_str());
    write(&a, &blob, &image);
    let event = format!(
        "{{\"blob\":{{\"host\":\"{}\",\"sha256\":\"{}\",\"ext\":\"png\"}}}}\n",
        a.id.as_str(),
        sha.as_str()
    );
    let first = stream(&a, 101);
    let second = stream(&a, 102);
    write(&a, &first, event.repeat(3).as_bytes());
    write(&a, &second, event.as_bytes());

    let session = Session::start(&a, &b);
    session.wait("the image", || holds(&b.cache, &blob, &image));
    let later = stream(&a, 103);
    write(&a, &later, b"{\"n\":1}\n");
    session.wait("a later stream", || holds(&b.cache, &later, b"{\"n\":1}\n"));
    session.finish();
}

#[test]
fn an_attachment_the_peer_gets_later_is_asked_for_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let image = vec![9_u8; 5_000];
    let sha = Sha256::from_bytes(&image);
    let blob = format!("projects/demo/{}/blobs/{}.png", a.id.as_str(), sha.as_str());
    let event = format!(
        "{{\"blob\":{{\"host\":\"{}\",\"sha256\":\"{}\",\"ext\":\"png\"}}}}\n",
        a.id.as_str(),
        sha.as_str()
    );
    let rel = stream(&a, 101);
    write(&a, &rel, event.as_bytes());

    let session = Session::start(&a, &b);
    session.wait("the event", || holds(&b.cache, &rel, event.as_bytes()));
    thread::sleep(Duration::from_millis(500));
    assert!(!b.cache.join(&blob).exists());
    write(&a, &blob, &image);
    session.wait("the late image", || holds(&b.cache, &blob, &image));
    session.finish();
}

fn event_naming(host: &Host, sha: &Sha256) -> String {
    format!(
        "{{\"blob\":{{\"host\":\"{}\",\"sha256\":\"{}\",\"ext\":\"png\"}}}}\n",
        host.id.as_str(),
        sha.as_str()
    )
}

fn events_cached_without_their_images(a: &Host, b: &Host) -> Vec<(String, Vec<u8>)> {
    let mut events = String::new();
    let mut images = Vec::new();
    for number in 0..210_u32 {
        let image = format!("image {number}").into_bytes();
        let sha = Sha256::from_bytes(&image);
        events.push_str(&event_naming(a, &sha));
        if number >= 70 {
            let blob = format!("projects/demo/{}/blobs/{}.png", a.id.as_str(), sha.as_str());
            write(a, &blob, &image);
            images.push((blob, image));
        }
    }
    let rel = stream(a, 102);
    write(a, &rel, events.as_bytes());
    let cached = b.cache.join(&rel);
    fs::create_dir_all(cached.parent().expect("parent")).expect("mkdir");
    fs::write(cached, events.as_bytes()).expect("cached events");
    images
}

#[test]
fn a_session_asks_for_every_missing_image_past_the_ones_nobody_has() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let images = events_cached_without_their_images(&a, &b);
    let session = Session::start(&a, &b);
    session.wait("every image", || {
        images
            .iter()
            .all(|(rel, bytes)| holds(&b.cache, rel, bytes))
    });
    session.finish();
}

#[test]
fn one_pull_asks_for_every_missing_image_past_the_ones_nobody_has() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let images = events_cached_without_their_images(&a, &b);
    let session = Session::start(&a, &b);
    session.stop.store(true, Ordering::Relaxed);
    let address = session.daemon.local_addr().to_string();
    session.client.join().expect("thread").expect("session");
    for (rel, _) in &images {
        let _ = fs::remove_file(b.cache.join(rel));
    }

    let mut store = PeerStore::load(&b.local).expect("store");
    store.peers[0].static_addr = Some(address);
    store.save(&b.local).expect("save");
    PeerConfig {
        enabled: true,
        ..PeerConfig::default()
    }
    .save(&b.local)
    .expect("enable");
    let report = sync_once(&b.local, &b.vault, &b.id, true, Duration::from_secs(20)).expect("pull");
    assert!(report.outcomes[0].error.is_none(), "{report:?}");
    assert_eq!(report.blobs_received as usize, images.len(), "{report:?}");
    session.daemon.stop();
}

#[test]
fn removing_a_connected_device_ends_its_session_and_leaves_nothing_of_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let before = stream(&b, 103);
    write(&b, &before, b"{\"text\":\"before\"}\n");
    let session = Session::start(&a, &b);
    session.wait("the first event", || a.cache.join(&before).exists());

    let mut store = PeerStore::load(&a.local).expect("store");
    let removed = store.peers.remove(0);
    store.save(&a.local).expect("save");
    write(&b, &stream(&b, 104), b"{\"text\":\"after\"}\n");

    let started = Instant::now();
    while !session.client.is_finished() || session.daemon.active_session_count() > 0 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{} is still connected",
            removed.peer_id
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fs::read_dir(&a.cache).expect("cache").count(), 0);
    session.daemon.stop();
}

#[test]
fn two_hosts_with_much_to_send_each_other_both_finish() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (a, b) = hosts(temp.path());
    let line = format!("{{\"text\":\"{}\"}}\n", "y".repeat(1_000));
    let bytes = line.repeat(240).into_bytes();
    for number in 0..80 {
        write(&a, &stream(&a, number), &bytes);
        write(&b, &stream(&b, number), &bytes);
    }

    let session = Session::start(&a, &b);
    session.wait("both sides", || {
        (0..80).all(|number| {
            holds(&b.cache, &stream(&a, number), &bytes)
                && holds(&a.cache, &stream(&b, number), &bytes)
        })
    });
    session.finish();
}
