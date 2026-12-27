#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::fs;
use std::path::Path;

use agendar_core::model::{Harness, ProjectDeclared, ProjectSlug};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::runtime::wake::{
    WakeConfig, WakeDriver, WakeLaunch, WakeLauncher, WakeProfileConfig, WakeSpawned, wake_tick,
};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use agendar_ffi::{FfiError, Session, WakeStatus};

const PROJECT: &str = "mobile";

#[derive(Default)]
struct FakeLauncher {
    launches: RefCell<Vec<WakeLaunch>>,
}

impl WakeLauncher for FakeLauncher {
    fn launch(&self, launch: &WakeLaunch) -> agendar_core::Result<WakeSpawned> {
        self.launches.borrow_mut().push(launch.clone());
        Ok(WakeSpawned {
            pid: 1,
            process_start: None,
        })
    }

    fn is_alive(&self, _pid: u32, _process_start: u64) -> bool {
        false
    }
}

fn slug() -> ProjectSlug {
    ProjectSlug::parse(PROJECT).expect("slug")
}

fn open_pair() -> (tempfile::TempDir, Service, Session) {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let mac_data = temp.path().join("mac-data");
    let ios_data = temp.path().join("ios-data");
    let repo = temp.path().join("repo");
    for dir in [&vault, &mac_data, &ios_data, &repo] {
        fs::create_dir_all(dir).expect("dir");
    }
    let (mac, _) = Service::init(&vault, &mac_data).expect("init mac");
    let pid = std::process::id();
    let session = register_session(
        &mac,
        SessionRegistration {
            project: slug(),
            harness: Harness::Generic,
            harness_session_id: "ffi-wake-test".to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo,
            terminal_id: None,
        },
    )
    .expect("register session");
    let patch: ProjectDeclared = serde_json::from_value(serde_json::json!({
        "title": "Mobile", "brief": "Cold wake from the phone", "goal": "Agents on call"
    }))
    .expect("project patch");
    mac.declare_project(&slug(), &session, patch, None)
        .expect("declare project");
    let mobile = Session::open(
        vault.to_string_lossy().into_owned(),
        ios_data.to_string_lossy().into_owned(),
    )
    .expect("open mobile session");
    (temp, mac, mobile)
}

fn arm(mac: &Service, cwd: &Path) {
    let mut config = WakeConfig {
        enabled: true,
        primary_for_projects: vec![slug()],
        ..WakeConfig::default()
    };
    config.profiles.insert(
        "codex".to_owned(),
        WakeProfileConfig {
            label: "Codex".to_owned(),
            harness: Harness::Codex,
            driver: WakeDriver::CliHeadless,
            cwd: Some(cwd.to_path_buf()),
            executable: None,
            extra_args: Vec::new(),
            projects: vec![slug()],
            auto_wake_threads: false,
        },
    );
    config
        .save(mac.local().data_root())
        .expect("save wake.json");
}

#[test]
fn the_phone_sees_armed_computers_and_asks_one_to_wake_an_agent() {
    let (temp, mac, mobile) = open_pair();
    mobile.refresh(2_000).expect("refresh");
    let empty = mobile.wake_state(PROJECT.to_owned()).expect("wake state");
    assert!(empty.hosts.is_empty() && empty.latest.is_none());
    assert!(empty.agent_live, "the declaring session reported just now");
    let refused = mobile
        .request_wake(PROJECT.to_owned(), None, None, None)
        .expect_err("nobody is armed");
    assert!(
        matches!(&refused, FfiError::Core { code, message, .. }
            if code == "E_CONTEXT" && message.contains("no_wake_host")),
        "{refused:?}"
    );

    arm(&mac, temp.path());
    let launcher = FakeLauncher::default();
    let quiet = SystemClock.now().add_seconds(20 * 60);
    wake_tick(&mac, &launcher, quiet).expect("advertise");

    mobile.refresh(2_000).expect("refresh");
    let state = mobile.wake_state(PROJECT.to_owned()).expect("wake state");
    assert_eq!(state.hosts.len(), 1);
    let host = &state.hosts[0];
    assert_eq!(host.host, mac.host().as_str());
    assert!(host.primary);
    assert!(!host.is_this_device);
    assert_eq!(host.profiles[0].id, "codex");
    assert_eq!(host.profiles[0].label, "Codex");
    assert_eq!(host.profiles[0].harness, "codex");

    let request = mobile
        .request_wake(
            PROJECT.to_owned(),
            None,
            Some(mac.host().as_str().to_owned()),
            Some("codex".to_owned()),
        )
        .expect("request");
    mobile.refresh(2_000).expect("refresh");
    let latest = mobile
        .wake_state(PROJECT.to_owned())
        .expect("wake state")
        .latest
        .expect("latest");
    assert_eq!(latest.id, request);
    assert_eq!(latest.status, WakeStatus::Requested);
    assert_eq!(latest.target_host.as_deref(), Some(mac.host().as_str()));

    wake_tick(&mac, &launcher, quiet).expect("tick");
    assert_eq!(launcher.launches.borrow().len(), 1);
    mobile.refresh(2_000).expect("refresh");
    let latest = mobile
        .wake_state(PROJECT.to_owned())
        .expect("wake state")
        .latest
        .expect("latest");
    assert_eq!(latest.status, WakeStatus::Started);
    assert_eq!(latest.host.as_deref(), Some(mac.host().as_str()));
    assert_eq!(latest.profile.as_deref(), Some("codex"));

    let bad = mobile
        .request_wake(
            PROJECT.to_owned(),
            Some("not-a-ulid".to_owned()),
            None,
            None,
        )
        .expect_err("thread id");
    assert!(matches!(bad, FfiError::Core { .. }), "{bad:?}");
}
