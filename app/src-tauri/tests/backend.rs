#![allow(clippy::result_large_err)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempfile::TempDir;

use agendar_app::guard;
use agendar_app::host::{Host, NoticeAction, NoticeOutcome, Origin, WallClock};
use agendar_app::notifications::{
    Availability, NoticeSink, NoticeSpec, approve_eligible, notice_eligible,
};
use agendar_app::preferences::Preferences;
use agendar_app::ui::Ui;
use agendar_core::model::{
    Agent, BlobExt, BlobRef, Claim, CliTranscriptDemo, CriterionResult, DecisionCard, Delivery,
    Demo, DemoCheck, Disclosure, EventId, Harness, Mode, NeedsKind, NeedsYouItem, NodePath,
    ProjectSlug, ScreenshotDemo, UtcTime,
};
use agendar_core::runtime::Config;
use agendar_core::runtime::checks::{self as check_runtime, CheckProfile};
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::blobs::put_blob;

struct ManualClock {
    now: Mutex<UtcTime>,
}

impl ManualClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(UtcTime::parse("2026-01-01T00:00:00.000Z").expect("fixed time")),
        })
    }

    fn advance(&self, seconds: i64) {
        let mut now = self.now.lock().expect("clock");
        *now = now.add_millis(seconds * 1_000);
    }
}

impl WallClock for ManualClock {
    fn now(&self) -> UtcTime {
        *self.now.lock().expect("clock")
    }
}

#[derive(Default)]
struct FakeUi {
    shown_main: AtomicUsize,
    hidden: AtomicUsize,
    focus: Mutex<Vec<Value>>,
    settings: Mutex<Vec<String>>,
    inbox: AtomicUsize,
    changed: Mutex<Vec<Value>>,
    unblock: Mutex<Vec<Value>>,
    started: AtomicUsize,
    attention: Mutex<Vec<usize>>,
    working: Mutex<Vec<usize>>,
    projects: Mutex<Vec<usize>>,
    updates: Mutex<Vec<Value>>,
    uploads: Mutex<Vec<Value>>,
}

impl Ui for FakeUi {
    fn show_main(&self) {
        self.shown_main.fetch_add(1, Ordering::SeqCst);
    }

    fn hide_popover(&self) {
        self.hidden.fetch_add(1, Ordering::SeqCst);
    }

    fn focus(&self, focus: &Value) {
        self.focus.lock().expect("focus").push(focus.clone());
    }

    fn open_settings(&self, tab: &str) {
        self.settings.lock().expect("settings").push(tab.to_owned());
    }

    fn open_inbox(&self) {
        self.inbox.fetch_add(1, Ordering::SeqCst);
    }

    fn emit_changed(&self, event: &Value) {
        self.changed.lock().expect("changed").push(event.clone());
    }

    fn emit_unblock(&self, event: &Value) {
        self.unblock.lock().expect("unblock").push(event.clone());
    }

    fn emit_health(&self, _event: &Value) {}

    fn emit_update(&self, event: &Value) {
        self.updates.lock().expect("updates").push(event.clone());
    }

    fn emit_upload(&self, event: &Value) {
        self.uploads.lock().expect("uploads").push(event.clone());
    }

    fn start_notifications(&self) {
        self.started.fetch_add(1, Ordering::SeqCst);
    }

    fn attention(&self, needs: usize, working: usize, projects: usize) {
        self.attention.lock().expect("attention").push(needs);
        self.working.lock().expect("working").push(working);
        self.projects.lock().expect("projects").push(projects);
    }
}

#[derive(Default)]
struct FakeSink {
    shown: Mutex<Vec<NoticeSpec>>,
    withdrawn: Mutex<Vec<String>>,
    last_error: Mutex<Option<String>>,
    refreshed: AtomicUsize,
    fail: AtomicBool,
    available: AtomicBool,
}

impl FakeSink {
    fn available() -> Arc<Self> {
        Arc::new(Self {
            available: AtomicBool::new(true),
            ..Self::default()
        })
    }

    fn withdrawn(&self) -> Vec<String> {
        self.withdrawn.lock().expect("withdrawn").clone()
    }

    fn shown(&self) -> Vec<NoticeSpec> {
        self.shown.lock().expect("shown").clone()
    }
}

impl NoticeSink for FakeSink {
    fn show(&self, notice: &NoticeSpec) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            return Err("fake transport refused".to_owned());
        }
        self.shown.lock().expect("shown").push(notice.clone());
        Ok(())
    }

    fn withdraw(&self, id: &str) -> Result<(), String> {
        self.withdrawn
            .lock()
            .expect("withdrawn")
            .push(id.to_owned());
        Ok(())
    }

    fn last_error(&self) -> Option<String> {
        self.last_error.lock().expect("last error").clone()
    }

    fn refresh(&self) {
        self.refreshed.fetch_add(1, Ordering::SeqCst);
    }

    fn capability(&self) -> Availability {
        if self.available.load(Ordering::SeqCst) {
            Availability::Available
        } else {
            Availability::Unavailable
        }
    }

    fn reason(&self) -> Option<String> {
        if self.available.load(Ordering::SeqCst) {
            None
        } else {
            Some("notification permission was denied".to_owned())
        }
    }
}

struct Scratch {
    _root: TempDir,
    data: PathBuf,
    vault: PathBuf,
    project: ProjectSlug,
    asks: Vec<(EventId, String)>,
    session: agendar_core::model::SessionId,
}

fn card(reversibility: &str, confidence: &str, external: bool, why_now: &str) -> DecisionCard {
    let value = json!({
        "why_now": why_now,
        "question": "How should answers reach idle agents?",
        "reversibility": reversibility,
        "reach": "local",
        "external": external,
        "domain": "arch",
        "options": [
            {
                "id": "adapters",
                "label": "Use harness adapters",
                "consequence": "Use hooks for the current harness.",
                "reversibility": reversibility,
                "external": external,
                "eta": {"min_s": 1800, "max_s": 3600},
                "icon": "link"
            },
            {
                "id": "inbox",
                "label": "Use inbox on next start",
                "consequence": "Deliver on the next explicit inbox read.",
                "reversibility": reversibility,
                "external": external,
                "eta": {"min_s": 900, "max_s": 1800},
                "icon": "inbox"
            }
        ],
        "recommended": {
            "option": "adapters",
            "confidence": confidence,
            "because": "It preserves the original session when the spike succeeds."
        },
        "already_checked": [],
        "done_when": [
            {"id": "continues", "text": "The agent reads the receipt and acknowledges."}
        ],
        "on_timeout": {"kind": "hold"}
    });
    serde_json::from_value(value).expect("valid card")
}

fn scratch(cards: Vec<(&str, DecisionCard, bool)>) -> Scratch {
    let root = tempfile::tempdir().expect("root");
    let vault = root.path().join("vault");
    let data = root.path().join("data");
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let (service, _) = Service::init(&vault, &data).expect("init");
    let project = ProjectSlug::parse("demo").expect("project");
    service
        .select_config(Some(&project))
        .expect("select config");
    Config::map_repo(&data, &repo, &project).expect("link repo");
    let (pid, process_start) =
        agendar_core::runtime::sessions::process_identity(std::process::id())
            .map(|start| (std::process::id(), start))
            .expect("test process identity");
    let session = register_session(
        &service,
        SessionRegistration {
            project: project.clone(),
            harness: Harness::Generic,
            harness_session_id: "app-test".to_owned(),
            pid,
            process_start,
            repo_root: repo.clone(),
            terminal_id: None,
        },
    )
    .expect("register session");
    use agendar_core::model::{DemoKind, PlanFeature, ProjectDeclared};
    service
        .declare_project(
            &project,
            &session,
            ProjectDeclared {
                agent: None,
                title: Some("Demo".to_owned()),
                brief: Some("Scratch board.".to_owned()),
                goal: Some("Prove the app backend.".to_owned()),
                glyph: Some("radar".to_owned()),
                archived: None,
                icon: None,
            },
            None,
        )
        .expect("declare project");
    let mut asks = Vec::new();
    for (node_name, card, started) in cards {
        let node = NodePath::parse(node_name).expect("node");
        service
            .declare_feature(
                &project,
                &session,
                node.clone(),
                PlanFeature {
                    agent: None,
                    title: Some(format!("Feature {node_name}")),
                    depends_on: None,
                    slice: Some(node_name.to_owned()),
                    demo_kind: Some(DemoKind::CliTranscript),
                    milestone: None,
                    deadline: None,
                    priority: None,
                    paused: None,
                    handoff: None,
                    ..Default::default()
                },
                None,
            )
            .expect("declare feature");
        if started {
            service
                .progress_started(
                    &project,
                    &session,
                    &node,
                    agendar_core::model::EtaRange {
                        min_s: agendar_core::model::Seconds::new(600).expect("seconds"),
                        max_s: agendar_core::model::Seconds::new(1200).expect("seconds"),
                    },
                    None,
                    None,
                )
                .expect("start work");
        }
        let result = service
            .ask(&project, &session, &node, card, Mode::Ask, None)
            .expect("ask");
        asks.push((result.ask_id.clone(), node.as_str().to_owned()));
    }
    drop(service);
    Scratch {
        _root: root,
        data,
        vault,
        project,
        asks,
        session,
    }
}

impl Scratch {
    fn host(&self, clock: Arc<ManualClock>) -> (Arc<Host>, Arc<FakeUi>, Arc<FakeSink>) {
        let ui = Arc::new(FakeUi::default());
        let sink = FakeSink::available();
        let host = Arc::new(Host::new(&self.data, clock, ui.clone(), sink.clone()).expect("host"));
        (host, ui, sink)
    }

    fn service(&self) -> Service {
        Service::open(&self.vault, &self.data).expect("service")
    }

    fn answer_count(&self, host: &Host) -> usize {
        host.event_lines()
            .iter()
            .filter(|line| line.contains("\"kind\":\"decision.answer\""))
            .count()
    }

    fn snapshot(&self, host: &Host) -> Value {
        host.get_snapshot().expect("snapshot")
    }

    fn decision<'a>(&self, snapshot: &'a Value, ask: &EventId) -> &'a Value {
        &snapshot["state"]["projects"][self.project.as_str()]["decisions"][ask.as_str()]
    }

    fn need_id(&self, snapshot: &Value, ask: &EventId) -> String {
        snapshot["needs"]
            .as_array()
            .expect("needs")
            .iter()
            .find(|need| need["source"].as_str() == Some(ask.as_str()))
            .and_then(|need| need["id"].as_str())
            .expect("need for ask")
            .to_owned()
    }

    fn enable_notifications(&self, host: &Host, snapshot: &Value) {
        let revision = snapshot["preferences"]["revision"]
            .as_str()
            .expect("preferences revision");
        host.set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": revision,
            "notifications": true,
        }))
        .expect("enable notifications");
    }

    fn prepare(&self, host: &Host, ask: &EventId, option: &str, revision: &str) -> Value {
        host.prepare_answer(
            "main",
            &json!({
                "ask_id": ask.as_str(),
                "option_id": option,
                "expected_decision_revision": revision,
            }),
        )
        .expect("prepare")
    }

    fn answer(
        &self,
        host: &Host,
        token: &str,
        label: &str,
    ) -> Result<Value, agendar_app::error::AppError> {
        host.answer_decision(
            "main",
            &json!({
                "request_id": ulid::Ulid::generate().to_string(),
                "token": token,
                "echo_label": label,
            }),
        )
    }
}

fn revision(snapshot: &Value, project: &str, ask: &EventId) -> String {
    snapshot["state"]["projects"][project]["decisions"][ask.as_str()]["revision"]
        .as_str()
        .expect("decision revision")
        .to_owned()
}

#[test]
fn an_unconfigured_host_reports_the_setup_revision_tokens() {
    let root = tempfile::tempdir().expect("root");
    let ui = Arc::new(FakeUi::default());
    let sink = FakeSink::available();
    let host = Host::new(root.path(), ManualClock::new(), ui, sink).expect("host");
    let error = host.get_snapshot().expect_err("unconfigured");
    assert_eq!(error.code, "E_CONTEXT");
    let details = error.details.expect("setup details");
    let fields: Vec<&str> = details.iter().map(|detail| detail.field.as_str()).collect();
    assert!(fields.contains(&"expected_config_revision"));
    assert!(fields.contains(&"expected_preferences_revision"));
    assert!(details.iter().all(|detail| detail.message.len() == 64));
}

#[test]
fn the_tray_update_button_opens_settings_about_in_the_main_window() {
    let root = tempfile::tempdir().expect("root");
    let ui = Arc::new(FakeUi::default());
    let sink = FakeSink::available();
    let host = Host::new(root.path(), ManualClock::new(), ui.clone(), sink).expect("host");
    host.show_about();
    assert_eq!(
        *ui.settings.lock().expect("settings"),
        vec!["about".to_owned()]
    );
    assert!(ui.focus.lock().expect("focus").is_empty());
}

#[test]
fn the_tray_inbox_button_opens_the_inbox_in_the_main_window() {
    let root = tempfile::tempdir().expect("root");
    let ui = Arc::new(FakeUi::default());
    let sink = FakeSink::available();
    let host = Host::new(root.path(), ManualClock::new(), ui.clone(), sink).expect("host");
    host.show_inbox();
    assert_eq!(ui.inbox.load(Ordering::SeqCst), 1);
    assert!(ui.settings.lock().expect("settings").is_empty());
    assert!(ui.focus.lock().expect("focus").is_empty());
}

#[test]
fn commands_read_and_answer_a_real_temp_vault() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(clock);
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let need_id = fixture.need_id(&snapshot, &ask);
    assert!(!need_id.is_empty(), "the ask is an attention row");
    let rev = revision(&snapshot, "demo", &ask);
    assert_eq!(rev.len(), 64);

    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    assert_eq!(prepared["guard"], "easy");
    assert_eq!(prepared["label"], "Use harness adapters");
    assert_eq!(prepared["receipt"]["preview"], true);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();

    let answered = fixture.answer(&host, &token, &label).expect("answer");
    assert_eq!(answered["receipt"]["chose"]["label"], label);
    assert_eq!(answered["awaiting_ack"], true);
    assert_eq!(fixture.answer_count(&host), 1);
    assert!(host.publish_pending(), "the publisher converges the write");
    assert!(!ui.changed.lock().expect("changed").is_empty());

    let after = fixture.snapshot(&host);
    assert_eq!(
        fixture.decision(&after, &ask)["lifecycle"].as_str(),
        Some("answered")
    );
    assert!(
        after["needs"]
            .as_array()
            .expect("needs")
            .iter()
            .all(|need| need["source"].as_str() != Some(ask.as_str())),
        "the answered decision leaves the needs queue"
    );
}

#[test]
fn an_identical_request_retry_replays_the_committed_result() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();
    let request_id = ulid::Ulid::generate().to_string();
    let request = json!({
        "request_id": request_id,
        "token": token,
        "echo_label": label,
    });
    let first = host.answer_decision("main", &request).expect("answer");
    let second = host.answer_decision("main", &request).expect("retry");
    assert_eq!(first["event_id"], second["event_id"]);
    assert_eq!(fixture.answer_count(&host), 1, "one event for the retry");
}

#[test]
fn the_backend_refuses_an_answer_that_does_not_match_the_guard() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);

    let prepared = fixture.prepare(&host, &ask, "inbox", &rev);
    assert_eq!(prepared["guard"], "easy");
    let token = prepared["token"].as_str().expect("token").to_owned();
    let answered = fixture
        .answer(&host, &token, "Use inbox on next start")
        .expect("an explicit main-window alternative commits");
    assert_eq!(
        answered["receipt"]["chose"]["label"],
        "Use inbox on next start"
    );
    assert_eq!(fixture.answer_count(&host), 1);

    let assistant = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (assistant_host, _ui, _sink) = assistant.host(ManualClock::new());
    let assistant_snapshot = assistant.snapshot(&assistant_host);
    let (assistant_ask, _) = assistant.asks[0].clone();
    let assistant_rev = revision(&assistant_snapshot, "demo", &assistant_ask);
    let popover_error = assistant_host
        .prepare_answer(
            "popover",
            &json!({
                "ask_id": assistant_ask.as_str(),
                "option_id": "inbox",
                "expected_decision_revision": assistant_rev,
            }),
        )
        .expect_err("the popover may not prepare an alternative");
    assert_eq!(popover_error.code, "E_CONSENT");
    assert_eq!(assistant.answer_count(&assistant_host), 0);

    let costly = scratch(vec![(
        "core/wake",
        card("costly", "med", false, "Wake is blocked."),
        false,
    )]);
    let (costly_host, _ui, _sink) = costly.host(ManualClock::new());
    let costly_snapshot = costly.snapshot(&costly_host);
    let (costly_ask, _) = costly.asks[0].clone();
    let costly_rev = revision(&costly_snapshot, "demo", &costly_ask);
    let popover_error = costly_host
        .prepare_answer(
            "popover",
            &json!({
                "ask_id": costly_ask.as_str(),
                "option_id": "adapters",
                "expected_decision_revision": costly_rev,
            }),
        )
        .expect_err("the popover may not prepare a costly decision");
    assert_eq!(popover_error.code, "E_CONSENT");
    let prepared = costly.prepare(&costly_host, &costly_ask, "adapters", &costly_rev);
    assert_eq!(prepared["guard"], "choose");
    let token = prepared["token"].as_str().expect("token").to_owned();
    let error = costly
        .answer(&costly_host, &token, "something else")
        .expect_err("the echo must match");
    assert_eq!(error.code, "E_VALIDATION");
    assert_eq!(costly.answer_count(&costly_host), 0);
    costly
        .answer(&costly_host, &token, "Use harness adapters")
        .expect("the exact echo is accepted");
    assert_eq!(costly.answer_count(&costly_host), 1);
}

#[test]
fn the_snapshot_guard_matches_what_the_popover_may_prepare() {
    let fixture = scratch(vec![
        (
            "core/easy",
            card("easy", "med", false, "Wake is blocked."),
            true,
        ),
        (
            "core/deploy",
            card("easy", "high", false, "Fix memory, deploy r80, then retry."),
            false,
        ),
        (
            "core/unsure",
            card("easy", "low", false, "Wake is blocked."),
            false,
        ),
    ]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let expected = [
        ("easy", "easy", true),
        ("irreversible", "confirm", false),
        ("easy", "choose", false),
    ];
    for ((ask, _), (risk, guard, one_key)) in fixture.asks.iter().zip(expected) {
        let decision = &snapshot["state"]["projects"]["demo"]["decisions"][ask.as_str()];
        assert_eq!(decision["risk"], risk, "risk of {ask}");
        assert_eq!(decision["guard"], guard, "guard of {ask}");
        let prepared = host.prepare_answer(
            "popover",
            &json!({
                "ask_id": ask.as_str(),
                "option_id": "adapters",
                "expected_decision_revision": revision(&snapshot, "demo", ask),
            }),
        );
        match prepared {
            Ok(data) => {
                assert!(one_key, "the popover prepared a {guard} card");
                assert_eq!(data["guard"], guard);
            }
            Err(error) => {
                assert!(
                    !one_key,
                    "the popover refused an easy card: {}",
                    error.message
                );
                assert_eq!(error.code, "E_CONSENT");
            }
        }
    }
}

#[test]
fn a_prepare_token_expires_after_sixty_seconds() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    clock.advance(61);
    let error = fixture
        .answer(&host, &token, "Use harness adapters")
        .expect_err("expired token");
    assert_eq!(error.code, "E_STALE_ANSWER");
    assert_eq!(fixture.answer_count(&host), 0);
}

#[test]
fn a_changed_decision_rejects_the_stale_prepare_token() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();

    let service = fixture.service();
    let project = ProjectSlug::parse("demo").expect("project");
    let option = agendar_core::model::OptionId::parse("adapters").expect("option");
    service
        .answer_decision(&project, &ask, &option, None, None, None)
        .expect("direct answer");
    drop(service);

    let error = fixture
        .answer(&host, &token, "Use harness adapters")
        .expect_err("stale token");
    assert_eq!(error.code, "E_STALE_ANSWER");
    assert_eq!(
        fixture.answer_count(&host),
        1,
        "only the direct answer exists"
    );
}

#[test]
fn the_main_window_changes_an_answer_and_the_popover_and_notifications_never_do() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let (ask, _) = fixture.asks[0].clone();
    let snapshot = fixture.snapshot(&host);
    assert_eq!(fixture.decision(&snapshot, &ask)["change"], Value::Null);
    let prepared = fixture.prepare(&host, &ask, "adapters", &revision(&snapshot, "demo", &ask));
    fixture
        .answer(
            &host,
            prepared["token"].as_str().expect("token"),
            "Use harness adapters",
        )
        .expect("first answer");

    let snapshot = fixture.snapshot(&host);
    let decision = fixture.decision(&snapshot, &ask);
    assert_eq!(decision["lifecycle"], "answered");
    assert_eq!(
        decision["guard"], "choose",
        "an easy card is never one tap to change"
    );
    assert_eq!(decision["change"], json!({"acked": false}));
    let request = |snapshot: &Value, option: &str| {
        let decision = fixture.decision(snapshot, &ask);
        json!({
            "ask_id": ask.as_str(),
            "option_id": option,
            "expected_decision_revision": decision["revision"],
            "expected_receipt": decision["effective_receipt"],
        })
    };
    for surface in ["popover", "notification"] {
        let error = host
            .prepare_answer(surface, &request(&snapshot, "inbox"))
            .expect_err("only the main window changes an answer");
        assert_eq!(error.code, "E_STALE_ANSWER", "{surface}");
    }
    let same = host
        .prepare_answer("main", &request(&snapshot, "adapters"))
        .expect_err("the same option is no change");
    assert_eq!(same.code, "E_STALE_ANSWER");
    let prepared = host
        .prepare_answer("main", &request(&snapshot, "inbox"))
        .expect("main prepares a change");
    assert_eq!(prepared["guard"], "choose");
    let token = prepared["token"].as_str().expect("token");
    let other = host
        .answer_decision(
            "popover",
            &json!({
                "request_id": ulid::Ulid::generate().to_string(),
                "token": token,
                "echo_label": "Use inbox on next start",
            }),
        )
        .expect_err("popover commit");
    assert_eq!(other.code, "E_STALE_ANSWER");
    let changed = fixture
        .answer(&host, token, "Use inbox on next start")
        .expect("change");
    assert_eq!(fixture.answer_count(&host), 2);
    let changed_id = EventId::parse(changed["event_id"].as_str().expect("id")).expect("id");

    let snapshot = fixture.snapshot(&host);
    let before_ack = request(&snapshot, "adapters");
    fixture
        .service()
        .ack(
            &fixture.project,
            &fixture.session,
            &changed_id,
            Vec::new(),
            None,
        )
        .expect("ack");
    let snapshot = fixture.snapshot(&host);
    let decision = fixture.decision(&snapshot, &ask);
    assert_eq!(decision["lifecycle"], "acked");
    assert_eq!(decision["guard"], "confirm");
    assert_eq!(decision["change"], json!({"acked": true}));
    let stale = host
        .prepare_answer("main", &before_ack)
        .expect_err("a screen from before the ack");
    assert_eq!(stale.code, "E_STALE_ANSWER");
    let prepared = host
        .prepare_answer("main", &request(&snapshot, "adapters"))
        .expect("main prepares a pivot");
    assert_eq!(prepared["guard"], "confirm");
    fixture
        .answer(
            &host,
            prepared["token"].as_str().expect("token"),
            "Use harness adapters",
        )
        .expect("pivot");
    let snapshot = fixture.snapshot(&host);
    let decision = fixture.decision(&snapshot, &ask);
    assert_eq!(decision["lifecycle"], "amended");
    assert_eq!(decision["pending_pivot"], true);
    assert_eq!(fixture.answer_count(&host), 3);
}

#[test]
fn prepare_rejects_a_wrong_expected_revision() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let (ask, _) = fixture.asks[0].clone();
    let error = host
        .prepare_answer(
            "main",
            &json!({
                "ask_id": ask.as_str(),
                "option_id": "adapters",
                "expected_decision_revision": "0".repeat(64),
            }),
        )
        .expect_err("stale revision");
    assert_eq!(error.code, "E_STALE_ANSWER");
}

fn synthetic_need(ask: &EventId, kind: NeedsKind, stalled: u32) -> NeedsYouItem {
    NeedsYouItem {
        id: format!("need-{}", ask.as_str()),
        kind,
        project: ProjectSlug::parse("demo").expect("project"),
        node: Some(NodePath::parse("core/wake").expect("node")),
        source: ask.clone(),
        question: "How should answers reach idle agents?".to_owned(),
        since: UtcTime::parse("2026-01-01T00:00:00.000Z").expect("time"),
        stalled_agents: stalled,
        waiting_minutes: 5,
        weight_x2: 4,
        score_x2: 20,
        reason: "blocked".to_owned(),
        reason_msg: None,
        question_msg: None,
        unblocks: Vec::new(),
        closed_step: None,
        snoozed_until: None,
    }
}

#[test]
fn the_approve_eligibility_matrix() {
    let fixture = scratch(vec![
        (
            "core/easy",
            card("easy", "high", false, "Wake is blocked."),
            false,
        ),
        (
            "core/low",
            card("easy", "low", false, "Wake is blocked."),
            false,
        ),
        (
            "core/costly",
            card("costly", "high", false, "Wake is blocked."),
            false,
        ),
        (
            "core/irrev",
            card("irreversible", "high", false, "Wake is blocked."),
            false,
        ),
        (
            "core/ext",
            card("easy", "high", true, "Wake is blocked."),
            false,
        ),
        (
            "core/heuristic",
            card("easy", "high", false, "Deploy the migration tonight."),
            false,
        ),
    ]);
    let service = fixture.service();
    let now = UtcTime::parse("2026-01-01T00:00:00.000Z").expect("time");
    let fresh = service.refresh(now, false).expect("refresh");
    let project = &fresh.state.projects[&fixture.project];
    let decision = |node: &str| {
        let feature = &project.features[&NodePath::parse(node).expect("node")];
        let _ = feature;
        project
            .decisions
            .values()
            .find(|decision| decision.node.as_str() == node)
            .expect("decision")
    };
    let allowed = |node: &str, confidence: &str| {
        let decision = decision(node);
        let mut need = synthetic_need(&decision.id, NeedsKind::Decide, 1);
        need.node = Some(decision.node.clone());
        let eligible = approve_eligible(&need, Some(decision));
        if confidence == "none" {
            assert!(eligible.is_none(), "{node} must not offer approve");
        } else {
            let (option, label) = eligible.unwrap_or_else(|| panic!("{node} should offer approve"));
            assert_eq!(option.as_str(), "adapters");
            assert_eq!(label, "Use harness adapters");
        }
    };
    allowed("core/easy", "high");
    allowed("core/low", "none");
    allowed("core/costly", "none");
    allowed("core/irrev", "none");
    allowed("core/ext", "none");
    allowed("core/heuristic", "none");

    let easy = decision("core/easy");
    let mut answered = easy.clone();
    answered.lifecycle = agendar_core::model::DecisionLifecycle::Answered;
    let mut need = synthetic_need(&easy.id, NeedsKind::Decide, 1);
    need.node = Some(easy.node.clone());
    assert!(approve_eligible(&need, Some(&answered)).is_none());
    let unstalled = synthetic_need(&easy.id, NeedsKind::Decide, 0);
    assert!(notice_eligible(&unstalled));
    assert!(approve_eligible(&unstalled, Some(easy)).is_some());
    assert!(
        approve_eligible(&synthetic_need(&easy.id, NeedsKind::Confirm, 1), Some(easy)).is_none()
    );
    let rescue = synthetic_need(&easy.id, NeedsKind::Rescue, 0);
    assert!(notice_eligible(&rescue));
    assert!(approve_eligible(&rescue, None).is_none());
}

#[test]
fn notifications_offer_approve_only_for_eligible_items_and_answer_once() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, sink) = fixture.host(Arc::clone(&clock));
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    fixture.snapshot(&host);
    let notices = sink.shown();
    assert_eq!(notices.len(), 1, "one stalled decide item is announced");
    assert_eq!(
        notices[0].choices.first().map(String::as_str),
        Some("Use harness adapters"),
        "the recommended option leads, labelled with its own text"
    );
    assert!(ui.started.load(Ordering::SeqCst) >= 1);

    let notice = &notices[0];
    let outcome = host.handle_notice(&notice.id, NoticeAction::Choose(0), Origin::Live);
    assert_eq!(outcome, NoticeOutcome::Answered { duplicate: false });
    assert_eq!(fixture.answer_count(&host), 1);
    let repeated = host.handle_notice(&notice.id, NoticeAction::Choose(0), Origin::Live);
    assert_eq!(repeated, NoticeOutcome::Answered { duplicate: true });
    assert_eq!(
        fixture.answer_count(&host),
        1,
        "no duplicate operator event"
    );
}

#[test]
fn an_expired_notification_approval_only_routes_and_writes_nothing() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, sink) = fixture.host(Arc::clone(&clock));
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    let snapshot = fixture.snapshot(&host);
    let ask = fixture.asks[0].0.clone();
    let need_id = fixture.need_id(&snapshot, &ask);
    let notice = sink.shown().into_iter().next().expect("notice");
    clock.advance(61);
    let outcome = host.handle_notice(&notice.id, NoticeAction::Choose(0), Origin::Live);
    assert_eq!(
        outcome,
        NoticeOutcome::Routed {
            item_id: need_id.clone(),
            status: "review_current".to_owned()
        }
    );
    assert_eq!(fixture.answer_count(&host), 0);
    let focus = ui
        .focus
        .lock()
        .expect("focus")
        .last()
        .cloned()
        .expect("focus");
    assert_eq!(focus["item_id"], need_id);
}

#[test]
fn open_focuses_the_exact_item_not_the_top_row() {
    let fixture = scratch(vec![
        (
            "core/one",
            card("easy", "med", false, "Wake is blocked."),
            true,
        ),
        (
            "core/two",
            card("costly", "med", false, "Wake is blocked."),
            true,
        ),
    ]);
    let (host, ui, sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    let snapshot = fixture.snapshot(&host);
    let needs = snapshot["needs"].as_array().expect("needs").to_vec();
    assert!(needs.len() >= 2);
    let target = needs.last().expect("target").clone();
    let target_id = target["id"].as_str().expect("id").to_owned();
    let target_source = target["source"].as_str().expect("source").to_owned();
    let notice = sink
        .shown()
        .into_iter()
        .find(|notice| notice.item_id == target_id)
        .expect("notice for the target");
    assert!(notice.choices.is_empty(), "costly items get Open only");
    let outcome = host.handle_notice(&notice.id, NoticeAction::Open, Origin::Live);
    assert_eq!(
        outcome,
        NoticeOutcome::Focused {
            item_id: target_id.clone(),
            sequence: 1
        }
    );
    let focus = ui
        .focus
        .lock()
        .expect("focus")
        .last()
        .cloned()
        .expect("focus");
    assert_eq!(focus["item_id"], target_id);
    assert_eq!(focus["project"], "demo");
    let source_ask = fixture
        .asks
        .iter()
        .find(|(ask, _)| ask.as_str() == target_source)
        .map(|(ask, _)| ask.clone())
        .expect("ask for target");
    assert_eq!(focus["item_id"], fixture.need_id(&snapshot, &source_ask));
}

#[test]
fn two_open_clicks_keep_a_monotonic_focus_sequence() {
    let fixture = scratch(vec![(
        "core/one",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, ui, sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    fixture.snapshot(&host);
    let notice = sink.shown().into_iter().next().expect("notice");
    assert_eq!(
        host.handle_notice(&notice.id, NoticeAction::Open, Origin::Live),
        NoticeOutcome::Focused {
            item_id: notice.item_id.clone(),
            sequence: 1
        }
    );
    assert_eq!(
        host.handle_notice(&notice.id, NoticeAction::Open, Origin::Live),
        NoticeOutcome::Focused {
            item_id: notice.item_id.clone(),
            sequence: 2
        }
    );
    let focus = ui.focus.lock().expect("focus").clone();
    assert_eq!(focus.len(), 2);
    assert_eq!(focus[0]["sequence"], 1);
    assert_eq!(focus[1]["sequence"], 2);
    assert_eq!(focus[1]["item_id"], notice.item_id);
    let after = fixture.snapshot(&host);
    assert_eq!(after["notification_focus"]["sequence"], 2);
    assert_eq!(after["notification_focus"]["item_id"], notice.item_id);
}

#[test]
fn a_failed_transport_does_not_pretend_the_notice_was_shown() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    sink.fail.store(true, Ordering::SeqCst);
    fixture.snapshot(&host);
    assert!(sink.shown().is_empty());
    sink.fail.store(false, Ordering::SeqCst);
    fixture.snapshot(&host);
    assert_eq!(
        sink.shown().len(),
        1,
        "the notice is retried after recovery"
    );
}

#[test]
fn the_menu_bar_glyph_ignores_snoozed_items() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let item = snapshot["needs"][0]["id"]
        .as_str()
        .expect("need")
        .to_owned();
    let waiting = snapshot["needs"].as_array().expect("needs").len();
    assert_eq!(
        ui.attention.lock().expect("attention").last(),
        Some(&waiting),
        "the glyph counts what is waiting"
    );
    host.snooze_need(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "item_id": item,
        "until": "2026-01-01T01:00:00.000Z",
    }))
    .expect("snooze");
    assert!(host.publish_pending(), "the publisher converges the write");
    assert_eq!(
        ui.attention.lock().expect("attention").last(),
        Some(&(waiting - 1)),
        "a snoozed item no longer turns the glyph amber"
    );
    host.snooze_need(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "item_id": item,
        "until": "2026-01-01T00:00:00.000Z",
    }))
    .expect("restore");
    assert!(host.publish_pending(), "the publisher converges the write");
    assert_eq!(
        ui.attention.lock().expect("attention").last(),
        Some(&waiting)
    );
}

fn need_in<'a>(snapshot: &'a Value, item: &str) -> &'a Value {
    snapshot["needs"]
        .as_array()
        .expect("needs")
        .iter()
        .find(|need| need["id"] == item)
        .expect("the item is still listed")
}

#[test]
fn snooze_need_writes_the_owners_event_and_only_for_a_waiting_item() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let item = snapshot["needs"][0]["id"]
        .as_str()
        .expect("need")
        .to_owned();
    assert!(need_in(&snapshot, &item).get("snoozed_until").is_none());
    assert!(
        snapshot["preferences"].get("snoozed").is_none(),
        "snoozes are not preferences any more"
    );
    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "item_id": item,
        "until": "2026-01-01T01:00:00.000Z",
    });
    let snoozed = host
        .snooze_need(&request)
        .expect("no preferences revision is needed");
    let event = snoozed["event_id"].as_str().expect("event id").to_owned();
    let lines: Vec<String> = host
        .event_lines()
        .into_iter()
        .filter(|line| line.contains("\"kind\":\"need.snoozed\""))
        .collect();
    assert_eq!(lines.len(), 1);
    let line: Value = serde_json::from_str(&lines[0]).expect("json");
    assert_eq!(line["id"], json!(event));
    assert_eq!(line["body"]["need"], json!(item));
    assert_eq!(line["body"]["until"], "2026-01-01T01:00:00.000Z");
    assert_eq!(line["body"]["revision"], snapshot["needs"][0]["revision"]);
    assert!(
        line["writer"]
            .as_str()
            .expect("writer")
            .ends_with("/operator")
    );
    let after = fixture.snapshot(&host);
    assert_eq!(
        need_in(&after, &item)["snoozed_until"],
        "2026-01-01T01:00:00.000Z"
    );
    let in_project = &after["state"]["projects"][fixture.project.as_str()]["needs_you"];
    assert_eq!(in_project[0]["snoozed_until"], "2026-01-01T01:00:00.000Z");
    assert!(after["preferences"].get("snoozed").is_none());
    assert_eq!(host.snooze_need(&request).expect("replay"), snoozed);
    let unknown = host
        .snooze_need(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "item_id": "decide:not-waiting",
            "until": "2026-01-01T01:00:00.000Z",
        }))
        .expect_err("only an item waiting now can be snoozed");
    assert_eq!(unknown.code, "E_NOT_FOUND");
    let too_long = host
        .snooze_need(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "item_id": item,
            "until": "2026-01-09T00:00:00.000Z",
        }))
        .expect_err("over seven days");
    assert_eq!(too_long.code, "E_VALIDATION");
    let count = |host: &Host| {
        host.event_lines()
            .iter()
            .filter(|line| line.contains("\"kind\":\"need.snoozed\""))
            .count()
    };
    assert_eq!(count(&host), 1, "a refusal and a replay write nothing");
    host.snooze_need(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "item_id": item,
        "until": "2026-01-01T00:00:00.000Z",
    }))
    .expect("restore");
    assert_eq!(count(&host), 2);
    let restored = fixture.snapshot(&host);
    assert!(need_in(&restored, &item).get("snoozed_until").is_none());
}

#[test]
fn an_item_with_a_default_is_snoozed_until_fifteen_minutes_before_it() {
    let mut with_default = card("easy", "med", false, "Wake is blocked.");
    with_default.on_timeout = agendar_core::model::OnTimeout::ProceedAsAssumption {
        after_s: agendar_core::model::Seconds::new(7_200).expect("seconds"),
    };
    let fixture = scratch(vec![
        ("core/wake", with_default, true),
        (
            "core/hold",
            card("easy", "med", false, "Hold is blocked."),
            true,
        ),
    ]);
    let clock = ManualClock::new();
    let real = agendar_core::vault::Clock::now(&agendar_core::vault::SystemClock);
    clock.advance((real.millis() - clock.now().millis()) / 1_000);
    let now = clock.now();
    let (host, _ui, _sink) = fixture.host(clock);
    let snapshot = fixture.snapshot(&host);
    let item = format!("decide:{}", fixture.asks[0].0.as_str());
    let plain = format!("decide:{}", fixture.asks[1].0.as_str());
    let default_at = UtcTime::parse(
        fixture.decision(&snapshot, &fixture.asks[0].0)["default_at"]
            .as_str()
            .expect("default_at"),
    )
    .expect("time");
    let limit = default_at.add_seconds(-agendar_core::reduce::snooze::BEFORE_DEFAULT_S);
    assert_eq!(need_in(&snapshot, &item)["snooze_limit"], json!(limit));
    assert!(need_in(&snapshot, &plain).get("snooze_limit").is_none());

    let snoozed = host
        .snooze_need(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "item_id": item,
            "until": now.add_seconds(86_400),
        }))
        .expect("snooze");
    assert_eq!(snoozed["snoozed_until"], json!(limit));
    let after = fixture.snapshot(&host);
    assert_eq!(need_in(&after, &item)["snoozed_until"], json!(limit));
    let lines: Vec<Value> = host
        .event_lines()
        .iter()
        .filter(|line| line.contains("\"kind\":\"need.snoozed\""))
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["body"]["until"], json!(limit));
}

#[test]
fn a_snooze_from_another_host_hides_the_item_and_silences_its_notice() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let item = {
        let mobile_data = fixture.data.with_file_name("mobile-data");
        let now = UtcTime::parse("2026-01-01T00:00:00.000Z").expect("now");
        agendar_core::runtime::HostIdentity::load_or_create(&mobile_data, now).expect("identity");
        let mobile =
            Service::open(&fixture.vault, &mobile_data).expect("the mobile client opens the Vault");
        let fresh = mobile.refresh(now, false).expect("refresh");
        let item = fresh.state.projects[&fixture.project].needs_you[0]
            .id
            .clone();
        mobile
            .snooze_need(&fresh, &item, now.add_seconds(3_600))
            .expect("the mobile client snoozes");
        item
    };
    let clock = ManualClock::new();
    let (host, ui, sink) = fixture.host(clock.clone());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(
        need_in(&snapshot, &item)["snoozed_until"],
        "2026-01-01T01:00:00.000Z"
    );
    let waiting = snapshot["needs"].as_array().expect("needs").len();
    assert_eq!(
        ui.attention.lock().expect("attention").last(),
        Some(&(waiting - 1)),
        "the glyph does not count it"
    );
    fixture.enable_notifications(&host, &snapshot);
    fixture.snapshot(&host);
    assert!(sink.shown().is_empty(), "a snoozed item is not announced");

    clock.advance(3_600);
    let later = fixture.snapshot(&host);
    assert!(need_in(&later, &item).get("snoozed_until").is_none());
    assert_eq!(
        ui.attention.lock().expect("attention").last(),
        Some(&waiting)
    );
    assert_eq!(sink.shown().len(), 1);
}

#[test]
fn settings_sees_which_agent_kinds_reported_from_this_computer() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let session = snapshot["state"]["projects"]["demo"]["sessions"]
        .as_object()
        .expect("sessions")
        .values()
        .next()
        .expect("one session")
        .clone();
    let seen = host.last_seen_by_harness();
    let harness = session["harness"].as_str().expect("harness");
    assert_eq!(
        seen.get(harness).map(|ts| ts.canonical()),
        session["last_event_ts"].as_str().map(str::to_owned),
        "the session's newest event is the kind's last report"
    );
}

#[test]
fn a_snooze_an_earlier_build_stored_locally_is_ignored_and_the_file_still_loads() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let item = {
        let (host, _ui, _sink) = fixture.host(ManualClock::new());
        let snapshot = fixture.snapshot(&host);
        fixture.enable_notifications(&host, &snapshot);
        snapshot["needs"][0]["id"]
            .as_str()
            .expect("need")
            .to_owned()
    };
    let path = fixture.data.join("preferences.json");
    let mut file: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("preferences file"))
            .expect("json");
    assert_eq!(file["snoozed"], json!({}), "the key is still written");
    file["snoozed"] = json!({item.clone(): "2026-01-01T06:00:00.000Z"});
    std::fs::write(&path, serde_json::to_string(&file).expect("json")).expect("write");

    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    assert!(need_in(&snapshot, &item).get("snoozed_until").is_none());
    assert!(snapshot["preferences"].get("snoozed").is_none());
    assert_eq!(
        ui.attention.lock().expect("attention").last(),
        Some(&snapshot["needs"].as_array().expect("needs").len()),
        "the item counts: the local snooze lapsed"
    );
    let written = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": snapshot["preferences"]["revision"],
            "snooze": {"item_id": item, "until": "2026-01-01T01:00:00.000Z"},
            "motion": false,
        }))
        .expect("preferences");
    assert!(written["preferences"].get("snoozed").is_none());
    let after = fixture.snapshot(&host);
    assert!(need_in(&after, &item).get("snoozed_until").is_none());
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("preferences file"))
            .expect("json");
    assert_eq!(file["snoozed"], json!({}));
    assert_eq!(file["motion"], false);
}

#[test]
fn preferences_and_vault_configuration_are_local_and_revisioned() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let preferences = snapshot["preferences"]["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    let updated = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": preferences,
            "theme": "dark",
            "motion": false,
        }))
        .expect("preferences");
    assert_eq!(updated["preferences"]["theme"], "dark");
    assert_eq!(updated["preferences"]["motion"], false);
    let stale = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": preferences,
            "theme": "light",
        }))
        .expect_err("stale preferences revision");
    assert_eq!(stale.code, "E_STALE_ANSWER");

    let persisted = Preferences::load(&fixture.data).expect("load preferences");
    assert_eq!(persisted.theme, "dark");
    let config = Config::load(&fixture.data)
        .expect("config")
        .expect("config exists");
    assert!(config.vault.is_some());
}

#[test]
fn set_preferences_takes_a_skin_and_studio_mode_and_keeps_legacy_revisions() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(snapshot["preferences"]["skin"], "calm");
    assert_eq!(snapshot["preferences"]["studio_mode"], "off");
    let legacy = snapshot["preferences"]["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    assert_eq!(
        legacy,
        Preferences::default().wire_revision().as_str().to_owned()
    );

    for (field, value) in [
        ("skin", json!("neon")),
        ("skin", json!("pack:../escape")),
        ("skin", json!("pack:Upper")),
        ("skin", json!(7)),
        ("studio_mode", json!("on")),
        ("studio_mode", json!(true)),
    ] {
        let mut request = json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": legacy,
        });
        request[field] = value.clone();
        let error = host
            .set_preferences(&request)
            .expect_err("invalid skin or studio mode");
        assert_eq!(error.code, "E_VALIDATION", "{field} {value}");
    }

    let updated = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": legacy,
            "skin": "pack:night-owl",
            "studio_mode": "room",
        }))
        .expect("preferences");
    assert_eq!(updated["preferences"]["skin"], "pack:night-owl");
    assert_eq!(updated["preferences"]["studio_mode"], "room");
    let changed = updated["preferences"]["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    assert_ne!(changed, legacy);
    let persisted = Preferences::load(&fixture.data).expect("load preferences");
    assert_eq!(persisted.skin, "pack:night-owl");
    assert_eq!(persisted.studio_mode, "room");

    let back = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": changed,
            "skin": "calm",
            "studio_mode": "off",
        }))
        .expect("back to defaults");
    assert_eq!(back["preferences"]["skin"], "calm");
    let file: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.data.join("preferences.json")).expect("file"),
    )
    .expect("json");
    assert!(file.get("skin").is_none());
    assert!(file.get("studio_mode").is_none());
}

#[test]
fn list_theme_packs_returns_only_safe_packs_from_the_data_folder() {
    let root = tempfile::tempdir().expect("root");
    let ui = Arc::new(FakeUi::default());
    let sink = FakeSink::available();
    let host = Host::new(root.path(), ManualClock::new(), ui, sink).expect("host");
    let empty = host.list_theme_packs().expect("no themes folder");
    assert_eq!(empty, json!({"packs": [], "warnings": []}));

    let themes = root.path().join("themes");
    let write = |slug: &str, theme: Value| {
        let dir = themes.join(slug);
        std::fs::create_dir_all(&dir).expect("pack dir");
        std::fs::write(dir.join("theme.json"), theme.to_string()).expect("theme.json");
        dir
    };
    let good = write(
        "paper",
        json!({
            "name": "Paper",
            "tokens": {"--page": "#f4efe6", "--fg": "hsl(30, 20%, 15%)"},
            "sprites": {"cat": "cat.webp"}
        }),
    );
    std::fs::write(good.join("cat.webp"), b"RIFF\x04\0\0\0WEBPVP8 ").expect("webp");
    write(
        "css-inject",
        json!({"name": "x", "tokens": {"--fg": "#fff;} body{background:url(x)"}}),
    );
    write(
        "not-a-token",
        json!({"name": "x", "tokens": {"background-image": "#fff"}}),
    );
    write(
        "traversal",
        json!({"name": "x", "sprites": {"a": "../paper/cat.webp"}}),
    );
    let outside = tempfile::tempdir().expect("outside");
    std::fs::write(outside.path().join("x.png"), b"\x89PNG\r\n\x1a\n").expect("png");
    #[cfg(unix)]
    {
        let linked = write("symlink", json!({"name": "x", "sprites": {"a": "x.png"}}));
        std::os::unix::fs::symlink(outside.path().join("x.png"), linked.join("x.png"))
            .expect("sprite link");
        std::os::unix::fs::symlink(outside.path(), themes.join("dir-link")).expect("dir link");
    }

    let listed = host.list_theme_packs().expect("themes");
    let packs = listed["packs"].as_array().expect("packs");
    assert_eq!(packs.len(), 1, "{listed}");
    assert_eq!(packs[0]["id"], "pack:paper");
    assert_eq!(packs[0]["tokens"]["--page"], "#f4efe6");
    assert!(
        packs[0]["sprites"]["cat"]
            .as_str()
            .expect("sprite")
            .starts_with("data:image/webp;base64,")
    );
    let warnings = listed["warnings"].as_array().expect("warnings");
    let expected = if cfg!(unix) { 5 } else { 3 };
    assert_eq!(warnings.len(), expected, "{listed}");
    let root_text = root.path().to_string_lossy().into_owned();
    assert!(!listed.to_string().contains(&root_text), "no paths leak");
}

#[test]
fn list_theme_packs_returns_verified_plugins_and_change_notices() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().expect("root");
    let host = Host::new(
        root.path(),
        ManualClock::new(),
        Arc::new(FakeUi::default()),
        FakeSink::available(),
    )
    .expect("host");
    let pack = root.path().join("themes/plugin-demo");
    std::fs::create_dir_all(pack.join("plugin")).expect("plugin dir");
    let write_pack = |bytes: &[u8]| {
        std::fs::write(pack.join("plugin/main.mjs"), bytes).expect("entry");
        let hash = hex::encode(Sha256::digest(bytes));
        std::fs::write(
            pack.join("theme.json"),
            json!({
                "name": "Plugin demo",
                "plugins": [{
                    "id": "example.engine",
                    "version": "1.0.0",
                    "api": 1,
                    "slots": {"studio.actors": 1},
                    "entry": "plugin/main.mjs",
                    "files": {"plugin/main.mjs": hash},
                    "capabilities": ["wasm"]
                }]
            })
            .to_string(),
        )
        .expect("theme.json");
    };
    write_pack(b"export function activate() {}\n");

    let first = host.list_theme_packs().expect("first scan");
    let plugin = &first["packs"][0]["plugins"][0];
    assert_eq!(plugin["id"], "example.engine");
    assert_eq!(plugin["version"], "1.0.0");
    assert_eq!(plugin["slots"], json!({"studio.actors": 1}));
    assert_eq!(plugin["digest"].as_str().map(str::len), Some(64));
    assert_eq!(plugin["runnable"], true);
    assert_eq!(plugin["changed"], false);
    assert_eq!(first["packs"][0]["plugin_errors"], json!([]));
    assert!(root.path().join("plugin-installs.json").is_file());

    let unchanged = host.list_theme_packs().expect("unchanged scan");
    assert_eq!(unchanged["packs"][0]["plugins"][0]["changed"], false);
    assert_eq!(
        unchanged["packs"][0]["plugins"][0]["digest"],
        plugin["digest"]
    );

    write_pack(b"export function activate() { return; }\n");
    let changed = host.list_theme_packs().expect("changed scan");
    let changed_plugin = &changed["packs"][0]["plugins"][0];
    assert_eq!(changed_plugin["runnable"], true);
    assert_eq!(changed_plugin["changed"], true);
    assert_ne!(changed_plugin["digest"], plugin["digest"]);
    assert_eq!(changed["packs"][0]["plugin_errors"], json!([]));
    let record =
        std::fs::read_to_string(root.path().join("plugin-installs.json")).expect("install record");
    assert!(record.contains(changed_plugin["digest"].as_str().expect("digest")));

    std::fs::write(pack.join("plugin/main.mjs"), b"tampered").expect("tampered entry");
    let broken = host.list_theme_packs().expect("broken scan");
    let broken_plugin = &broken["packs"][0]["plugins"][0];
    assert_eq!(broken_plugin["runnable"], false);
    assert_eq!(broken_plugin["changed"], false);
    assert_eq!(
        broken["packs"][0]["plugin_errors"][0]["code"],
        "hash_mismatch"
    );
    assert_eq!(
        broken["packs"][0]["plugin_errors"][0]["plugin_id"],
        "example.engine"
    );
    assert!(
        !broken
            .to_string()
            .contains(&root.path().to_string_lossy().into_owned())
    );
}

#[test]
fn guard_classification_matches_design_6_3() {
    let easy = card("easy", "high", false, "Wake.");
    assert_eq!(guard::guard_for(&easy), guard::Guard::Easy);
    let low = card("easy", "low", false, "Wake.");
    assert_eq!(guard::guard_for(&low), guard::Guard::Choose);
    let costly = card("costly", "high", false, "Wake.");
    assert_eq!(guard::guard_for(&costly), guard::Guard::Choose);
    let irreversible = card("irreversible", "high", false, "Wake.");
    assert_eq!(guard::guard_for(&irreversible), guard::Guard::Confirm);
    let external = card("easy", "high", true, "Wake.");
    assert_eq!(guard::guard_for(&external), guard::Guard::Confirm);
    let heuristic = card("easy", "high", false, "Deploy the migration tonight.");
    assert_eq!(guard::guard_for(&heuristic), guard::Guard::Confirm);
}

#[test]
fn link_repo_records_a_local_mapping_without_a_vault_event() {
    let scratch = scratch(Vec::new());
    let clock = ManualClock::new();
    let (host, _ui, _sink) = scratch.host(clock);
    let other = scratch._root.path().join("other-repo");
    std::fs::create_dir_all(&other).expect("other repo");
    let event_lines_before = host.event_lines().len();
    let data = host
        .link_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": other.to_string_lossy(),
            "project": "demo",
        }))
        .expect("link repo");
    assert_eq!(data["project"], "demo");
    assert_eq!(
        host.event_lines().len(),
        event_lines_before,
        "no Vault event"
    );
    let config = Config::load(&scratch.data)
        .expect("config")
        .expect("present");
    let canonical = other.canonicalize().expect("canonical");
    assert_eq!(
        config.repos.get(&canonical.to_string_lossy().into_owned()),
        Some(&ProjectSlug::parse("demo").expect("slug"))
    );
    assert!(!scratch.vault.join("config.json").exists());
}

#[test]
fn unlink_repo_removes_only_the_local_mapping() {
    let scratch = scratch(Vec::new());
    let clock = ManualClock::new();
    let (host, _ui, _sink) = scratch.host(clock);
    let other = scratch._root.path().join("other-repo");
    std::fs::create_dir_all(&other).expect("other repo");
    let linked = host
        .link_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": other.to_string_lossy(),
            "project": "demo",
        }))
        .expect("link repo");
    let key = linked["repo"].as_str().expect("canonical key").to_owned();
    let event_lines_before = host.event_lines().len();
    let data = host
        .unlink_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": key,
            "expected_project": "demo",
        }))
        .expect("unlink repo");
    assert_eq!(data["removed"], true);
    assert_eq!(data["project"], "demo");
    assert_eq!(
        data["project_still_linked"], true,
        "the scratch repo still links demo"
    );
    assert_eq!(
        host.event_lines().len(),
        event_lines_before,
        "no Vault event"
    );
    let config = Config::load(&scratch.data)
        .expect("config")
        .expect("present");
    assert!(!config.repos.contains_key(&key), "the link is gone");
    assert!(other.is_dir(), "the repository itself is untouched");
    let again = host
        .unlink_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": key,
        }))
        .expect("unlink again");
    assert_eq!(again["removed"], false);
}

#[test]
fn unlink_repo_works_after_agents_rewrite_the_config_behind_settings() {
    let scratch = scratch(Vec::new());
    let clock = ManualClock::new();
    let (host, _ui, _sink) = scratch.host(clock);
    let _ = host.get_snapshot();
    let demo = ProjectSlug::parse("demo").expect("slug");
    let first = scratch._root.path().join("cli-repo");
    std::fs::create_dir_all(&first).expect("cli repo");
    Config::map_repo(&scratch.data, &first, &demo).expect("cli link");
    let local = host.get_local_config().expect("local config");
    let key = first
        .canonicalize()
        .expect("canonical")
        .to_string_lossy()
        .into_owned();
    assert!(
        local["repos"].get(&key).is_some(),
        "Settings lists the CLI link"
    );
    Config::select(
        &scratch.data,
        None,
        Some(&ProjectSlug::parse("other").expect("slug")),
    )
    .expect("agent start");
    let data = host
        .unlink_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": key,
            "expected_project": "demo",
        }))
        .expect("unlink is not refused by an unrelated config change");
    assert_eq!(data["removed"], true);
    assert_eq!(
        data["project_still_linked"], true,
        "the scratch repo still links demo, so Settings keeps the project"
    );
    let last = Config::load(&scratch.data)
        .expect("config")
        .expect("present")
        .repos
        .into_iter()
        .find(|(_, project)| project == &demo)
        .map(|(path, _)| path)
        .expect("the scratch repo link");
    let data = host
        .unlink_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": last,
            "expected_project": "demo",
        }))
        .expect("unlink the last folder");
    assert_eq!(
        data["project_still_linked"], false,
        "no folder links demo now"
    );
}

#[test]
fn unlink_repo_refuses_when_the_folder_now_links_another_project() {
    let scratch = scratch(Vec::new());
    let clock = ManualClock::new();
    let (host, _ui, _sink) = scratch.host(clock);
    let other = scratch._root.path().join("moved-repo");
    std::fs::create_dir_all(&other).expect("repo");
    Config::map_repo(
        &scratch.data,
        &other,
        &ProjectSlug::parse("other").expect("slug"),
    )
    .expect("link to other");
    let key = other
        .canonicalize()
        .expect("canonical")
        .to_string_lossy()
        .into_owned();
    let error = host
        .unlink_repo(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "repo": key,
            "expected_project": "demo",
        }))
        .expect_err("Settings showed demo, the folder now links other");
    assert_eq!(error.code, "E_STALE_ANSWER");
    let config = Config::load(&scratch.data)
        .expect("config")
        .expect("present");
    assert!(config.repos.contains_key(&key), "the link is kept");
}

#[cfg(unix)]
#[test]
fn resolve_rescue_hands_a_lost_feature_to_a_new_session() {
    use agendar_core::model::{DemoKind, PlanFeature, ProjectDeclared};

    let root = tempfile::tempdir().expect("root");
    let vault = root.path().join("vault");
    let data = root.path().join("data");
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let (service, _) = Service::init(&vault, &data).expect("init");
    let project = ProjectSlug::parse("demo").expect("project");
    service.select_config(Some(&project)).expect("select");
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn child");
    let dead_pid = child.id();
    let dead_start = agendar_core::runtime::sessions::process_identity(dead_pid).expect("identity");
    let session = register_session(
        &service,
        SessionRegistration {
            project: project.clone(),
            harness: Harness::Generic,
            harness_session_id: "first".to_owned(),
            pid: dead_pid,
            process_start: dead_start,
            repo_root: repo.clone(),
            terminal_id: None,
        },
    )
    .expect("register first session");
    service
        .declare_project(
            &project,
            &session,
            ProjectDeclared {
                agent: None,
                title: Some("Handoff".to_owned()),
                brief: Some("A lost session leaves one feature.".to_owned()),
                goal: Some("Hand it to the next session.".to_owned()),
                glyph: Some("radar".to_owned()),
                archived: None,
                icon: None,
            },
            None,
        )
        .expect("declare project");
    let node = NodePath::parse("core/lost").expect("node");
    service
        .declare_feature(
            &project,
            &session,
            node.clone(),
            PlanFeature {
                agent: None,
                title: Some("Lost work".to_owned()),
                depends_on: None,
                slice: Some("core".to_owned()),
                demo_kind: Some(DemoKind::CliTranscript),
                milestone: None,
                deadline: None,
                priority: None,
                paused: None,
                handoff: None,
                ..Default::default()
            },
            None,
        )
        .expect("declare feature");
    service
        .progress_started(
            &project,
            &session,
            &node,
            agendar_core::model::EtaRange {
                min_s: agendar_core::model::Seconds::new(600).expect("min"),
                max_s: agendar_core::model::Seconds::new(1_200).expect("max"),
            },
            None,
            None,
        )
        .expect("start work");
    child.kill().expect("kill child");
    child.wait().expect("reap child");
    agendar_core::runtime::steward::steward_tick(&service).expect("loss tick");

    let ui = Arc::new(FakeUi::default());
    let sink = FakeSink::available();
    let host = Host::new(&data, ManualClock::new(), ui, sink).expect("host");
    let snapshot = host.get_snapshot().expect("snapshot");
    let need = snapshot["needs"]
        .as_array()
        .expect("needs")
        .iter()
        .find(|need| {
            need["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("rescue:lost:"))
        })
        .expect("lost rescue")
        .clone();
    let decide = snapshot["needs"]
        .as_array()
        .expect("needs")
        .iter()
        .find(|need| need["kind"] != "rescue")
        .and_then(|need| need["id"].as_str())
        .map(str::to_owned);
    if let Some(decide) = decide {
        let refused = host
            .dismiss_need(&json!({
                "request_id": ulid::Ulid::generate().to_string(),
                "item_id": decide,
            }))
            .expect_err("only hand-off items can be dismissed");
        assert_eq!(refused.code, "E_NOT_FOUND");
    }
    let dismissed = host
        .dismiss_need(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "item_id": need["id"],
        }))
        .expect("dismiss the hand-off item");
    assert_eq!(dismissed["preferences"]["dismissed"], json!([need["id"]]));
    let revision = need["revision"].as_str().expect("revision").to_owned();
    let request_id = ulid::Ulid::generate().to_string();
    let first = host
        .resolve_rescue(&json!({
            "request_id": request_id,
            "item_id": need["id"],
            "expected_rescue_revision": revision,
            "action": "handoff",
        }))
        .expect("handoff");
    let retry = host
        .resolve_rescue(&json!({
            "request_id": request_id,
            "item_id": need["id"],
            "expected_rescue_revision": revision,
            "action": "handoff",
        }))
        .expect("idempotent retry");
    assert_eq!(first["event_id"], retry["event_id"]);

    let replacement = register_session(
        &service,
        SessionRegistration {
            project: project.clone(),
            harness: Harness::Generic,
            harness_session_id: "replacement".to_owned(),
            pid: std::process::id(),
            process_start: agendar_core::runtime::sessions::process_identity(std::process::id())
                .expect("identity"),
            repo_root: repo,
            terminal_id: None,
        },
    )
    .expect("register replacement");
    let started = service
        .progress_started(
            &project,
            &replacement,
            &node,
            agendar_core::model::EtaRange {
                min_s: agendar_core::model::Seconds::new(60).expect("min"),
                max_s: agendar_core::model::Seconds::new(120).expect("max"),
            },
            None,
            None,
        )
        .expect("replacement start");
    assert!(started["attempt"].is_string());
}

fn publish(fixture: &Scratch, ext: BlobExt, bytes: &[u8]) -> BlobRef {
    let service = fixture.service();
    let mut reader = bytes;
    put_blob(
        service.vault(),
        service.local(),
        &fixture.project,
        service.host(),
        ext,
        &mut reader,
    )
    .expect("publish blob")
}

struct DeliveryBoard {
    service: Service,
    node: NodePath,
    attempt: EventId,
    session: agendar_core::model::SessionId,
    receipt: EventId,
}

fn delivery_board(fixture: &Scratch) -> DeliveryBoard {
    let service = fixture.service();
    let fresh = service
        .refresh(
            UtcTime::parse("2026-01-01T00:10:00.000Z").expect("time"),
            false,
        )
        .expect("refresh");
    let project_state = &fresh.state.projects[&fixture.project];
    let (ask, node_name) = fixture.asks[0].clone();
    let node = NodePath::parse(&node_name).expect("node");
    let attempt = project_state.features[&node]
        .attempt
        .clone()
        .expect("attempt");
    let session = project_state
        .sessions
        .keys()
        .next()
        .cloned()
        .expect("session");
    let receipt = service
        .answer_decision(
            &fixture.project,
            &ask,
            &agendar_core::model::OptionId::parse("adapters").expect("option"),
            None,
            None,
            None,
        )
        .expect("answer");
    DeliveryBoard {
        service,
        node,
        attempt,
        session,
        receipt,
    }
}

fn deliver_body(name: &str, evidence: Option<BlobRef>, demo: Option<BlobRef>) -> Delivery {
    let criterion = || agendar_core::model::CriterionId::parse("continues").expect("criterion");
    Delivery {
        agent: Agent {
            session: agendar_core::model::SessionId::parse("00000000000000000000000101")
                .expect("session"),
            harness: Harness::Generic,
        },
        name: name.to_owned(),
        demos: vec![Demo::CliTranscript(CliTranscriptDemo {
            blob: demo.unwrap_or_else(|| BlobRef {
                host: agendar_core::model::HostId::parse("h-00000000000000000000000001")
                    .expect("host"),
                sha256: agendar_core::model::Sha256::from_bytes(b"fixture"),
                ext: BlobExt::Txt,
                bytes: 7,
            }),
            check: None,
        })],
        criteria: vec![CriterionResult {
            criterion: criterion(),
            status: agendar_core::model::CheckResult::Passed,
            claim: Claim::AgentSays,
            evidence,
            observation: None,
        }],
        disclosure: Disclosure {
            proven: vec!["Agent ran the demo".to_owned()],
            not_proven_yet: vec!["Independent check".to_owned()],
            faked_for_now: Vec::new(),
        },
        replies: Vec::new(),
    }
}

fn delivery_value<'a>(project: &'a Value, id: &EventId) -> &'a Value {
    project["project"]["deliveries"]
        .as_object()
        .expect("deliveries")
        .get(id.as_str())
        .expect("delivery value")
}

#[test]
fn review_delivery_guards_the_rendered_revision_and_saves_a_rule_once() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let board = delivery_board(&fixture);
    let body = deliver_body("Wake delivery", None, None);
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");
    let delivery_id =
        EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id");
    drop(board.service);

    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let delivery = delivery_value(&project, &delivery_id);
    let revision = delivery["revision"].as_str().expect("revision").to_owned();
    let snapshot = host.get_snapshot().expect("snapshot");
    assert!(
        snapshot["needs"]
            .as_array()
            .expect("needs")
            .iter()
            .any(|need| need["kind"] == "review"
                && need["source"].as_str() == Some(delivery_id.as_str())),
        "the pending delivery is routed to the review queue"
    );
    let before = host.event_lines().len();

    let stale = host
        .review_delivery(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "delivery_id": delivery_id,
            "expected_delivery_revision": "0".repeat(64),
            "verdict": "accept",
        }))
        .expect_err("stale revision");
    assert_eq!(stale.code, "E_STALE_ANSWER");
    assert_eq!(
        host.event_lines().len(),
        before,
        "no review event was written"
    );

    let accepted = host
        .review_delivery(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "delivery_id": delivery_id,
            "expected_delivery_revision": revision,
            "verdict": "accept",
        }))
        .expect("accept");
    assert!(accepted["event_id"].is_string());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_eq!(
        delivery_value(&project, &delivery_id)["review"].as_str(),
        Some("accepted")
    );
    let snapshot = host.get_snapshot().expect("snapshot");
    assert!(
        snapshot["needs"]
            .as_array()
            .expect("needs")
            .iter()
            .all(|need| need["source"].as_str() != Some(delivery_id.as_str())),
        "an accepted delivery leaves the review queue"
    );

    let revision = delivery_value(&project, &delivery_id)["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    let sent_back = host
        .review_delivery(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "delivery_id": delivery_id,
            "expected_delivery_revision": revision,
            "verdict": "send_back",
            "reason": "Check disagrees",
            "save_rule": {"rule_id": "check-bytes", "text": "Compare bytes before delivery"},
        }))
        .expect("send back");
    assert!(sent_back["rule_event"].is_string());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let project_value = &project["project"];
    assert_eq!(
        delivery_value(&project, &delivery_id)["review"].as_str(),
        Some("sent_back")
    );
    let rules = project_value["rules"].as_array().expect("rules");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["value"]["rule_id"], "check-bytes");
    assert!(host.publish_pending(), "the publisher converges the write");
    assert!(!ui.changed.lock().expect("changed").is_empty());
}

#[test]
fn review_delivery_accepts_and_sends_back_a_delivery_without_a_receipt() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let board = delivery_board(&fixture);
    let body = Delivery {
        criteria: Vec::new(),
        ..deliver_body("Wake shipped", None, None)
    };
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            None,
            None,
            body,
            None,
        )
        .expect("deliver");
    let delivery_id =
        EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id");
    drop(board.service);

    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let delivery = delivery_value(&project, &delivery_id);
    assert!(delivery.get("receipt").is_none(), "{delivery}");
    assert_eq!(delivery["review"].as_str(), Some("pending"));
    let revision = delivery["revision"].as_str().expect("revision").to_owned();
    host.review_delivery(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "delivery_id": delivery_id,
        "expected_delivery_revision": revision,
        "verdict": "accept",
    }))
    .expect("accept");
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_eq!(
        delivery_value(&project, &delivery_id)["review"].as_str(),
        Some("accepted")
    );
    let revision = delivery_value(&project, &delivery_id)["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    let missing_demo = host.review_delivery(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "delivery_id": delivery_id,
        "expected_delivery_revision": revision,
        "verdict": "send_back",
        "reason": "Show the Windows run",
        "comments": [{"anchor": {"kind": "transcript_line", "demo": 1, "line": 1}, "text": "x"}],
    }))
    .expect_err("no second demo");
    assert_eq!(
        missing_demo.field.as_deref(),
        Some("/comments/0/anchor/demo")
    );
    host.review_delivery(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "delivery_id": delivery_id,
        "expected_delivery_revision": revision,
        "verdict": "send_back",
        "reason": "Show the Windows run",
    }))
    .expect("send back");
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_eq!(
        delivery_value(&project, &delivery_id)["review"].as_str(),
        Some("sent_back")
    );
}

#[test]
fn review_delivery_checks_anchored_comments_against_the_demos_and_quotes_the_blob() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let board = delivery_board(&fixture);
    let excerpt = b"diff --git a/src/wake.rs b/src/wake.rs\n--- a/src/wake.rs\n+++ b/src/wake.rs\n@@ -838,2 +838,2 @@ fn wake()\n     let a = 1;\n-    let b = 2;\n+    let b = 3;\n";
    let body = Delivery {
        demos: vec![
            Demo::Diff(agendar_core::model::DiffDemo {
                blob: publish(&fixture, BlobExt::Txt, excerpt),
                commit: "a".repeat(40),
                files_total: 1,
                hunks_total: 1,
                added_total: 1,
                removed_total: 1,
                shown: vec![agendar_core::model::DiffShown {
                    path: "src/wake.rs".to_owned(),
                    hunk: 1,
                    why: "The wake value".to_owned(),
                }],
                omitted: Vec::new(),
            }),
            Demo::CliTranscript(CliTranscriptDemo {
                blob: publish(&fixture, BlobExt::Txt, b"$ wake\n\x1b[32mwoke\x1b[0m\n"),
                check: None,
            }),
            Demo::Screenshot(ScreenshotDemo {
                blob: publish(&fixture, BlobExt::Png, b"\x89PNG\r\n\x1a\nfake image bytes"),
                alt: "Wake screenshot".to_owned(),
                check: None,
            }),
        ],
        ..deliver_body("Wake shipped", None, None)
    };
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");
    let delivery_id =
        EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id");
    drop(board.service);

    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let revision = delivery_value(&project, &delivery_id)["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    let before = host.event_lines().len();
    let review = |comments: Value| {
        host.review_delivery(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "delivery_id": delivery_id,
            "expected_delivery_revision": revision,
            "verdict": "send_back",
            "comments": comments,
        }))
    };
    let diff = |side: &str, line: u32| json!({"anchor": {"kind": "diff_line", "demo": 0, "file": "src/wake.rs", "side": side, "line": line, "quote": "forged"}, "text": "Why 3?"});
    let rejected = |comments: Value, field: &str| {
        let error = review(comments).expect_err("rejected comment");
        assert_eq!(error.code, "E_VALIDATION", "{error:?}");
        assert_eq!(error.field.as_deref(), Some(field), "{error:?}");
    };
    rejected(
        json!([{"anchor": {"kind": "region", "demo": 0, "x": 0, "y": 0, "w": 10, "h": 10}, "text": "x"}]),
        "/comments/0/anchor/kind",
    );
    rejected(
        json!([{"anchor": {"kind": "transcript_line", "demo": 2, "line": 1, "quote": ""}, "text": "x"}]),
        "/comments/0/anchor/kind",
    );
    rejected(
        json!([{"anchor": {"kind": "region", "demo": 1, "x": 0, "y": 0, "w": 10, "h": 10}, "text": "x"}]),
        "/comments/0/anchor/kind",
    );
    let mut other_file = diff("new", 839);
    other_file["anchor"]["file"] = json!("src/other.rs");
    rejected(json!([other_file]), "/comments/0/anchor/line");
    rejected(json!([diff("new", 841)]), "/comments/0/anchor/line");
    rejected(json!([diff("old", 841)]), "/comments/0/anchor/line");
    rejected(
        json!([{"anchor": {"kind": "transcript_line", "demo": 1, "line": 3, "quote": ""}, "text": "x"}]),
        "/comments/0/anchor/line",
    );
    let accept = host
        .review_delivery(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "delivery_id": delivery_id,
            "expected_delivery_revision": revision,
            "verdict": "accept",
            "comments": [diff("new", 839)],
        }))
        .expect_err("accept with comments");
    assert_eq!(accept.field.as_deref(), Some("/comments"));
    assert_eq!(host.event_lines().len(), before, "nothing was written");

    review(json!([
        diff("new", 839),
        diff("old", 839),
        {"anchor": {"kind": "transcript_line", "demo": 1, "line": 2}, "text": "Say what woke"},
        {"anchor": {"kind": "region", "demo": 2, "x": 100, "y": 50, "w": 300, "h": 150}, "text": "Clipped"},
    ]))
    .expect("send back with comments");
    let event: Value = host
        .event_lines()
        .iter()
        .map(|line| serde_json::from_str::<Value>(line).expect("json"))
        .find(|event| event["kind"] == "review.result")
        .expect("review event");
    let comments = event["body"]["comments"].as_array().expect("comments");
    assert_eq!(comments.len(), 4);
    assert_eq!(comments[0]["anchor"]["quote"], "    let b = 3;");
    assert_eq!(comments[1]["anchor"]["quote"], "    let b = 2;");
    assert_eq!(comments[2]["anchor"]["quote"], "woke");
    assert_eq!(comments[3]["anchor"]["w"], 300);
    assert!(comments[3]["anchor"].get("quote").is_none());
    assert!(event["body"].get("reason").is_none());
}

fn wake_delivery(fixture: &Scratch) -> EventId {
    let board = delivery_board(fixture);
    let excerpt = b"diff --git a/src/wake.rs b/src/wake.rs\n--- a/src/wake.rs\n+++ b/src/wake.rs\n@@ -838,2 +838,2 @@ fn wake()\n     let a = 1;\n-    let b = 2;\n+    let b = 3;\n";
    let body = Delivery {
        demos: vec![
            Demo::Diff(agendar_core::model::DiffDemo {
                blob: publish(fixture, BlobExt::Txt, excerpt),
                commit: "a".repeat(40),
                files_total: 1,
                hunks_total: 1,
                added_total: 1,
                removed_total: 1,
                shown: vec![agendar_core::model::DiffShown {
                    path: "src/wake.rs".to_owned(),
                    hunk: 1,
                    why: "The wake value".to_owned(),
                }],
                omitted: Vec::new(),
            }),
            Demo::CliTranscript(CliTranscriptDemo {
                blob: publish(fixture, BlobExt::Txt, b"$ wake\n\x1b[32mwoke\x1b[0m\n"),
                check: None,
            }),
            Demo::Screenshot(ScreenshotDemo {
                blob: publish(fixture, BlobExt::Png, b"\x89PNG\r\n\x1a\nfake image bytes"),
                alt: "Wake screenshot".to_owned(),
                check: None,
            }),
        ],
        ..deliver_body("Wake shipped", None, None)
    };
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");
    EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id")
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("create dir");
    for entry in std::fs::read_dir(from).expect("read dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy file");
        }
    }
}

fn review_line_without_its_writer(lines: &[String]) -> String {
    let reviews: Vec<&String> = lines
        .iter()
        .filter(|line| {
            serde_json::from_str::<Value>(line).expect("json")["kind"] == "review.result"
        })
        .collect();
    assert_eq!(reviews.len(), 1, "one review: {reviews:?}");
    let raw = reviews[0];
    let event: Value = serde_json::from_str(raw).expect("json");
    let mut line = raw.clone();
    for (field, token) in [("id", "<id>"), ("writer", "<writer>"), ("ts", "<ts>")] {
        let value = event[field].as_str().expect("string field");
        assert_eq!(line.matches(value).count(), 1, "{field} appears once");
        line = line.replace(value, token);
    }
    let seq = format!("\"seq\":{}", event["seq"]);
    assert_eq!(line.matches(&seq).count(), 1, "seq appears once");
    line.replace(&seq, "\"seq\":0")
}

#[test]
fn mobile_facade_writes_the_review_event_the_desktop_writes() {
    use agendar_ffi::{CommentPlace, NewComment, Session, Verdict};

    let diff = |old_side: bool| CommentPlace::DiffLine {
        demo: 0,
        file: "src/wake.rs".to_owned(),
        old_side,
        line: 839,
        quote: "not what the file says".to_owned(),
    };
    let on = |place: CommentPlace, text: &str| NewComment {
        place,
        text: text.to_owned(),
    };
    let mobile_comments = || {
        vec![
            on(diff(false), "Why 3?"),
            on(diff(true), "Was 2 wrong?"),
            on(
                CommentPlace::TranscriptLine {
                    demo: 1,
                    line: 2,
                    quote: String::new(),
                },
                "Say what woke",
            ),
            on(
                CommentPlace::Region {
                    demo: 2,
                    x: 100,
                    y: 50,
                    w: 300,
                    h: 150,
                },
                "Clipped",
            ),
        ]
    };
    let desktop_comments = json!([
        {"anchor": {"kind": "diff_line", "demo": 0, "file": "src/wake.rs", "side": "new", "line": 839, "quote": "forged"}, "text": "Why 3?"},
        {"anchor": {"kind": "diff_line", "demo": 0, "file": "src/wake.rs", "side": "old", "line": 839}, "text": "Was 2 wrong?"},
        {"anchor": {"kind": "transcript_line", "demo": 1, "line": 2}, "text": "Say what woke"},
        {"anchor": {"kind": "region", "demo": 2, "x": 100, "y": 50, "w": 300, "h": 150}, "text": "Clipped"},
    ]);
    let cases: Vec<(&str, Value, Verdict)> = vec![
        ("accept", json!({"verdict": "accept"}), Verdict::Accept),
        (
            "reason",
            json!({"verdict": "send_back", "reason": "  Tighten the wake value.  "}),
            Verdict::SendBack {
                reason: Some("  Tighten the wake value.  ".to_owned()),
                comments: Vec::new(),
            },
        ),
        (
            "comments",
            json!({"verdict": "send_back", "comments": desktop_comments}),
            Verdict::SendBack {
                reason: None,
                comments: mobile_comments(),
            },
        ),
        (
            "reason and comments",
            json!({"verdict": "send_back", "reason": "Two things.", "comments": desktop_comments}),
            Verdict::SendBack {
                reason: Some("Two things.".to_owned()),
                comments: mobile_comments(),
            },
        ),
    ];
    for (case, mut request, verdict) in cases {
        let fixture = scratch(vec![(
            "core/wake",
            card("easy", "med", false, "Wake is blocked."),
            true,
        )]);
        let delivery_id = wake_delivery(&fixture);
        let mobile_vault = fixture._root.path().join("mobile-vault");
        copy_tree(&fixture.vault, &mobile_vault);

        let (host, _ui, _sink) = fixture.host(ManualClock::new());
        let project = host
            .get_project(&json!({"project": "demo"}))
            .expect("project");
        let revision = delivery_value(&project, &delivery_id)["revision"]
            .as_str()
            .expect("revision")
            .to_owned();
        request["request_id"] = json!(ulid::Ulid::generate().to_string());
        request["delivery_id"] = json!(delivery_id);
        request["expected_delivery_revision"] = json!(revision);
        host.review_delivery(&request).expect("the desktop reviews");
        let desktop = review_line_without_its_writer(&host.event_lines());

        let mobile = Session::open(
            mobile_vault.display().to_string(),
            fixture
                ._root
                .path()
                .join("mobile-data")
                .display()
                .to_string(),
        )
        .expect("open");
        mobile.refresh(2_000).expect("refresh");
        let read = mobile
            .delivery(delivery_id.as_str().to_owned())
            .expect("delivery");
        assert_eq!(
            read.revision, revision,
            "{case}: one revision on both hosts"
        );
        let receipt = mobile
            .review(delivery_id.as_str().to_owned(), read.revision, verdict)
            .expect("the mobile client reviews");
        let written = std::fs::read_to_string(mobile_vault.join(receipt.writer_file))
            .expect("the mobile client's operator file");
        let lines: Vec<String> = written.lines().map(str::to_owned).collect();
        let mobile = review_line_without_its_writer(&lines);

        assert_eq!(mobile, desktop, "{case}");
        let event: Value = serde_json::from_str(&desktop).expect("json");
        assert_eq!(event["refs"]["delivery"], json!(delivery_id), "{case}");
        assert!(
            !event["refs"]["causes"]
                .as_array()
                .expect("causes")
                .is_empty()
        );
        if case.contains("comments") {
            assert_eq!(
                event["body"]["comments"][0]["anchor"]["quote"],
                "    let b = 3;"
            );
            assert_eq!(
                event["body"]["comments"][1]["anchor"]["quote"],
                "    let b = 2;"
            );
            assert_eq!(event["body"]["comments"][2]["anchor"]["quote"], "woke");
        }
    }
}

#[test]
fn reports_are_source_text_and_media_is_referenced_and_expiring() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let html = publish(&fixture, BlobExt::Html, b"<script>alert(1)</script>");
    let image = publish(&fixture, BlobExt::Png, b"\x89PNG\r\n\x1a\nfake image bytes");
    let unreferenced = publish(&fixture, BlobExt::Txt, b"not attached to anything\n");
    let board = delivery_board(&fixture);
    let body = Delivery {
        demos: vec![
            Demo::CliTranscript(CliTranscriptDemo {
                blob: publish(&fixture, BlobExt::Txt, b"transcript\n"),
                check: None,
            }),
            Demo::Screenshot(ScreenshotDemo {
                blob: image.clone(),
                alt: "Wake screenshot".to_owned(),
                check: None,
            }),
        ],
        criteria: vec![CriterionResult {
            criterion: agendar_core::model::CriterionId::parse("continues").expect("criterion"),
            status: agendar_core::model::CheckResult::Passed,
            claim: Claim::AgentSays,
            evidence: Some(html.clone()),
            observation: None,
        }],
        ..deliver_body("Reports", Some(html.clone()), None)
    };
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");
    assert!(delivered["event_id"].is_string());
    drop(board.service);

    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
    let report = host
        .read_report(&json!({"project": "demo", "blob": html}))
        .expect("report");
    assert_eq!(report["mime"], "text/html");
    assert_eq!(report["text"], "<script>alert(1)</script>");
    assert!(
        report["media_token"].is_string(),
        "HTML also renders in the offline sandbox"
    );

    let media = host
        .read_report(&json!({"project": "demo", "blob": image}))
        .expect("media report");
    assert_eq!(media["mime"], "image/png");
    let token = media["media_token"].as_str().expect("token").to_owned();
    let (mime, bytes) = host
        .media_response(&format!("/{token}"))
        .expect("verified media");
    assert_eq!(mime, "image/png");
    assert!(bytes.starts_with(b"\x89PNG"));
    assert!(host.media_response(&format!("/../{token}")).is_err());
    assert!(
        host.media_response("/00000000000000000000000000000000")
            .is_err(),
        "unknown tokens are refused"
    );
    assert!(
        host.read_report(&json!({"project": "demo", "blob": unreferenced}))
            .is_err(),
        "an unreferenced blob is never readable"
    );
    clock.advance(61);
    assert!(
        host.media_response(&format!("/{token}")).is_err(),
        "media tokens expire after sixty seconds"
    );
}

#[test]
fn an_html_report_renders_in_the_offline_sandbox_and_never_in_the_popover() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let original = "<!DOCTYPE html><html lang=\"zh-CN\" data-theme=\"dark\"><head>\
        <style>.tab{color:red}</style>\
        <meta http-equiv=\"refresh\" content=\"0;url=https://evil.example/\">\
        <script src=\"https://evil.example/x.js\"></script>\
        <script>function switchTab(){}</script></head>\
        <body><img src=\"data:image/png;base64,AAAA\"><svg><rect/></svg></body></html>";
    let html = publish(&fixture, BlobExt::Html, original.as_bytes());
    let board = delivery_board(&fixture);
    board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            deliver_body("Html report", Some(html.clone()), None),
            None,
        )
        .expect("deliver");
    drop(board.service);

    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
    let report = host
        .read_report(&json!({"project": "demo", "blob": html}))
        .expect("report");
    assert_eq!(report["mime"], "text/html");
    assert_eq!(report["text"], original, "the Text view keeps the source");
    assert_eq!(report["sha256"], html.sha256.as_str());
    let token = report["media_token"].as_str().expect("token").to_owned();

    let (mime, bytes) = host
        .media_response(&format!("/{token}"))
        .expect("the sandboxed copy");
    assert_eq!(mime, "text/html; charset=utf-8");
    let served = String::from_utf8(bytes).expect("utf-8");
    assert!(
        served.contains("<script>function switchTab(){}</script>"),
        "{served}"
    );
    assert!(served.contains("<style>.tab{color:red}</style>"));
    assert!(served.contains("<img src=\"data:image/png;base64,AAAA\">"));
    assert!(!served.contains("evil.example"), "{served}");
    assert!(!served.contains("http-equiv=\"refresh\""), "{served}");
    assert!(served.contains("<html lang=\"zh-CN\" data-theme=\"dark\">"));
    let csp = served.find("Content-Security-Policy").expect("policy");
    assert!(csp < served.find("<style>").expect("style"));
    assert!(served.contains("connect-src 'none'"));

    let policy = agendar_app::media::content_security_policy(&mime);
    assert!(policy.starts_with("sandbox allow-scripts;"), "{policy}");
    for directive in [
        "default-src 'none'",
        "script-src 'unsafe-inline'",
        "connect-src 'none'",
        "frame-src 'none'",
        "form-action 'none'",
    ] {
        assert!(policy.contains(directive), "{directive}");
    }
    for loose in [
        "allow-same-origin",
        "allow-top-navigation",
        "allow-popups",
        "allow-forms",
        "unsafe-eval",
    ] {
        assert!(!policy.contains(loose), "{loose}");
    }
    for media in ["image/svg+xml", "image/png"] {
        let policy = agendar_app::media::content_security_policy(media);
        assert_eq!(
            policy,
            "default-src 'none'; style-src 'unsafe-inline'; sandbox"
        );
    }

    let error = host
        .read_report_for(&json!({"project": "demo", "blob": html}), true)
        .expect_err("the popover never reads a report");
    assert_eq!(error.code.as_str(), "E_CONSENT");

    clock.advance(61);
    assert!(
        host.media_response(&format!("/{token}")).is_err(),
        "the report token expires like any media token"
    );
}

#[test]
fn option_images_on_an_open_question_are_served_as_media() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let image = publish(
        &fixture,
        BlobExt::Png,
        b"\x89PNG\r\n\x1a\noption image bytes",
    );
    let clock = ManualClock::new();
    {
        let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
        assert!(
            host.read_report(&json!({"project": "demo", "blob": image}))
                .is_err(),
            "an image no card references is not readable"
        );
    }
    let service = fixture.service();
    let fresh = service
        .refresh(
            UtcTime::parse("2026-01-01T00:10:00.000Z").expect("time"),
            false,
        )
        .expect("refresh");
    let session = fresh.state.projects[&fixture.project]
        .sessions
        .keys()
        .next()
        .cloned()
        .expect("session");
    let mut pictured = card("easy", "med", false, "Pick the look.");
    pictured.options[1].image = Some(image.clone());
    service
        .ask(
            &fixture.project,
            &session,
            &NodePath::parse("core/wake").expect("node"),
            pictured,
            agendar_core::model::Mode::Ask,
            None,
        )
        .expect("ask with an option image");
    drop(service);

    let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
    let media = host
        .read_report(&json!({"project": "demo", "blob": image}))
        .expect("option image");
    assert_eq!(media["mime"], "image/png");
    let token = media["media_token"].as_str().expect("token");
    let (mime, bytes) = host
        .media_response(&format!("/{token}"))
        .expect("verified media");
    assert_eq!(mime, "image/png");
    assert!(bytes.ends_with(b"option image bytes"));
}

#[test]
fn a_media_request_returns_to_its_caller_before_the_vault_is_read() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let image = publish(
        &fixture,
        BlobExt::Png,
        b"\x89PNG\r\n\x1a\noption image bytes",
    );
    let service = fixture.service();
    let fresh = service
        .refresh(
            UtcTime::parse("2026-01-01T00:10:00.000Z").expect("time"),
            false,
        )
        .expect("refresh");
    let session = fresh.state.projects[&fixture.project]
        .sessions
        .keys()
        .next()
        .cloned()
        .expect("session");
    let mut pictured = card("easy", "med", false, "Pick the look.");
    pictured.options[1].image = Some(image.clone());
    service
        .ask(
            &fixture.project,
            &session,
            &NodePath::parse("core/wake").expect("node"),
            pictured,
            agendar_core::model::Mode::Ask,
            None,
        )
        .expect("ask with an option image");
    drop(service);

    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let media = host
        .read_report(&json!({"project": "demo", "blob": image}))
        .expect("option image");
    let token = media["media_token"].as_str().expect("token").to_owned();

    let (entered, has_entered) = std::sync::mpsc::channel::<()>();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    host.set_after_append(Some(Arc::new(move || {
        let _ = entered.send(());
        let _ = released.lock().expect("release").recv();
    })));
    let project = ProjectSlug::parse("demo").expect("project");
    let absent = agendar_core::model::rule_revision(
        &project,
        &agendar_core::model::RuleId::parse("no-shell").expect("rule"),
        None,
    );
    let writer = {
        let host = Arc::clone(&host);
        std::thread::spawn(move || {
            host.set_rule(&json!({
                "request_id": ulid::Ulid::generate().to_string(),
                "project": "demo",
                "expected_revision": absent,
                "rule": {"rule_id": "no-shell", "text": "Use explicit argv.", "enabled": true},
            }))
            .expect("create rule");
        })
    };
    let wait = std::time::Duration::from_secs(20);
    has_entered
        .recv_timeout(wait)
        .expect("the command holds the Host");

    let (reply, replied) = std::sync::mpsc::channel();
    let (back, is_back) = std::sync::mpsc::channel::<()>();
    let request = tauri::http::Request::builder()
        .uri(format!("agendar-media://localhost/{token}"))
        .body(Vec::new())
        .expect("request");
    let caller = {
        let host = Arc::clone(&host);
        std::thread::spawn(move || {
            agendar_app::media::serve(host, request, move |response| {
                let _ = reply.send(response);
            });
            let _ = back.send(());
        })
    };
    is_back
        .recv_timeout(wait)
        .expect("the request returned to its caller while the Host was held");
    assert!(
        replied.try_recv().is_err(),
        "the bytes wait for the Host; the caller does not"
    );

    release.send(()).expect("release the command");
    writer.join().expect("writer");
    caller.join().expect("caller");
    let response = replied.recv_timeout(wait).expect("media response");
    assert_eq!(response.status(), tauri::http::StatusCode::OK);
    assert_eq!(response.headers()["Content-Type"], "image/png");
    assert!(response.body().ends_with(b"option image bytes"));
}

#[test]
fn an_approved_check_publishes_a_seen_observation() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let board = delivery_board(&fixture);
    let repo = fixture._root.path().join("repo");
    let mut body = deliver_body("Checkable", None, None);
    if let Demo::CliTranscript(demo) = &mut body.demos[0] {
        demo.check = Some(DemoCheck {
            criterion: agendar_core::model::CriterionId::parse("continues").expect("criterion"),
            argv: vec!["agendar-check-probe".to_owned(), "file_digest".to_owned()],
            cwd: repo.to_string_lossy().into_owned(),
            timeout_s: 30,
        });
    }
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");
    let delivery_id =
        EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id");
    drop(board.service);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let delivery = delivery_value(&project, &delivery_id);
    assert_eq!(
        delivery["demos"][0]["body"]["check"]["criterion"], "continues",
        "the demo body is projected with its proposed check for the Delivery view"
    );
    let revision = delivery["revision"].as_str().expect("revision").to_owned();
    let exe = std::env::current_exe()
        .expect("test exe")
        .to_string_lossy()
        .into_owned();
    let profile = json!({
        "id": "continues-check",
        "criterion": "continues",
        "argv": [exe.clone(), "--list"],
        "cwd": repo.to_string_lossy(),
        "timeout_s": 30,
    });
    let normalized = CheckProfile {
        id: None,
        argv: vec![exe, "--list".to_owned()],
        args: Vec::new(),
        executable: None,
        cwd: Some(repo.to_string_lossy().into_owned()),
        repo_root: None,
        timeout_s: Some(30),
        delivery_id: None,
        criterion: Some(agendar_core::model::CriterionId::parse("continues").expect("criterion")),
    }
    .normalize()
    .expect("normalize");
    let approved = host
        .approve_check(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_approval_revision": check_runtime::absent_revision(&normalized),
            "profile": profile.clone(),
            "consent": true,
        }))
        .expect("approve");
    let approval_id = approved["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();

    let unapproved = host
        .run_check(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "delivery_id": delivery_id,
            "criterion": "continues",
            "approval_id": "0".repeat(64),
            "expected_delivery_revision": revision,
            "expected_approval_revision": "0".repeat(64),
        }))
        .expect_err("unapproved check");
    assert_eq!(unapproved.code, "E_NOT_FOUND");

    let ran = host
        .run_check(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "delivery_id": delivery_id,
            "criterion": "continues",
            "approval_id": approval_id,
            "expected_delivery_revision": revision,
            "expected_approval_revision": approval_id,
        }))
        .expect("run check");
    assert_eq!(ran["result"], "passed");
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let criterion = &delivery_value(&project, &delivery_id)["criteria"][0];
    assert_eq!(criterion["seen_result"], "passed");
    assert_eq!(criterion["provenance"], "seen");
    assert_eq!(criterion["agent_result"], "passed");
}

#[test]
fn set_rule_uses_the_expected_revision_and_keeps_one_identity() {
    let fixture = scratch(Vec::new());
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = ProjectSlug::parse("demo").expect("project");
    let absent = agendar_core::model::rule_revision(
        &project,
        &agendar_core::model::RuleId::parse("no-shell").expect("rule"),
        None,
    );
    let created = host
        .set_rule(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "expected_revision": absent,
            "rule": {"rule_id": "no-shell", "text": "Use explicit argv.", "enabled": true},
        }))
        .expect("create rule");
    assert!(created["event_id"].is_string());

    let after = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let rules = after["project"]["rules"].as_array().expect("rules");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["value"]["rule_id"], "no-shell");
    let current = rules[0]["revision"].as_str().expect("revision").to_owned();

    host.set_rule(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "expected_revision": current,
        "rule": {"rule_id": "no-shell", "text": "Use explicit argv, never a shell.", "enabled": true},
    }))
    .expect("update rule");

    let stale = host
        .set_rule(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "expected_revision": absent,
            "rule": {"rule_id": "no-shell", "text": "Stale write", "enabled": true},
        }))
        .expect_err("stale rule revision");
    assert_eq!(stale.code, "E_STALE_ANSWER");
}

#[test]
fn a_cli_proposed_check_is_projected_and_runs_only_after_approval() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let board = delivery_board(&fixture);
    let repo = fixture._root.path().join("repo");
    let demo = repo.join("demo.txt");
    std::fs::write(&demo, b"demo transcript\n").expect("demo");
    let evidence = repo.join("evidence.txt");
    std::fs::write(&evidence, b"aggregate: passed\n").expect("evidence");
    let exe = std::env::current_exe()
        .expect("test exe")
        .to_string_lossy()
        .into_owned();
    let cwd = repo.to_string_lossy().into_owned();
    let input: agendar_cli::delivery::DeliveryInput = serde_json::from_value(json!({
        "name": "Checkable delivery",
        "demos": [{
            "kind": "cli_transcript",
            "body": {
                "file": demo.to_string_lossy(),
                "ext": "txt",
                "check": {
                    "criterion": "continues",
                    "argv": [exe.clone(), "--list"],
                    "cwd": cwd.clone(),
                    "timeout_s": 30
                }
            }
        }],
        "criteria": [{
            "criterion": "continues",
            "status": "passed",
            "claim": "agent_says",
            "evidence": {"file": evidence.to_string_lossy(), "ext": "txt"}
        }],
        "disclosure": {
            "proven": ["Agent ran the demo"],
            "not_proven_yet": ["Independent check"],
            "faked_for_now": []
        },
        "checks": [{
            "criterion": "continues",
            "argv": [exe.clone(), "--help"],
            "cwd": cwd.clone(),
            "timeout_s": 15
        }]
    }))
    .expect("delivery input");
    let (body, _uploaded) = agendar_cli::delivery::build_body(
        &board.service,
        &fixture.project,
        &board.session,
        Harness::Generic,
        &input,
    )
    .expect("delivery body");
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");
    let delivery_id =
        EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id");
    agendar_cli::delivery::validate_proposals(
        &board.service,
        &fixture.project,
        Some(&delivery_id),
        &input,
    )
    .expect("store the journal proposal");
    drop(board.service);

    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let delivery = delivery_value(&project, &delivery_id);
    let proposal = &delivery["demos"][0]["body"]["check"];
    assert_eq!(proposal["criterion"], "continues");
    assert_eq!(proposal["argv"], json!([exe.clone(), "--list"]));
    assert_eq!(proposal["timeout_s"], 30);
    let projected_cwd = proposal["cwd"].as_str().expect("projected cwd").to_owned();
    assert_eq!(
        projected_cwd,
        repo.canonicalize()
            .expect("canonical repo")
            .to_string_lossy()
    );
    let journal = delivery["check_proposals"]
        .as_array()
        .expect("projected proposals");
    assert_eq!(journal.len(), 1, "one journal proposal");
    assert_eq!(journal[0]["criterion"], "continues");
    assert_eq!(journal[0]["argv"], json!([exe.clone(), "--help"]));
    assert_eq!(journal[0]["timeout_s"], 15);
    assert_eq!(
        journal[0]["digest"].as_str().map(str::len),
        Some(64),
        "the projection carries the profile digest"
    );

    let normalized = CheckProfile {
        id: None,
        argv: vec![exe.clone(), "--list".to_owned()],
        args: Vec::new(),
        executable: None,
        cwd: Some(projected_cwd.clone()),
        repo_root: None,
        timeout_s: Some(30),
        delivery_id: None,
        criterion: None,
    }
    .normalize()
    .expect("normalize");
    let profile = json!({
        "argv": [exe.clone(), "--list"],
        "cwd": projected_cwd,
        "timeout_s": 30
    });

    let stale = host
        .approve_check(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_approval_revision": "1".repeat(64),
            "profile": profile.clone(),
            "consent": true,
        }))
        .expect_err("stale approval revision");
    assert_eq!(stale.code, "E_STALE_ANSWER");

    let approved = host
        .approve_check(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_approval_revision": check_runtime::absent_revision(&normalized),
            "profile": profile.clone(),
            "consent": true,
        }))
        .expect("approve");
    let approval_id = approved["approval_id"]
        .as_str()
        .expect("approval id")
        .to_owned();
    assert_eq!(
        approval_id.as_str(),
        check_runtime::profile_digest(&normalized).as_str(),
        "the approval id is the profile digest"
    );

    let revision = delivery["revision"].as_str().expect("revision").to_owned();
    let ran = host
        .run_check(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "delivery_id": delivery_id,
            "criterion": "continues",
            "approval_id": approval_id,
            "expected_delivery_revision": revision,
            "expected_approval_revision": approval_id,
        }))
        .expect("run check");
    assert_eq!(ran["result"], "passed");
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let criterion = &delivery_value(&project, &delivery_id)["criteria"][0];
    assert_eq!(criterion["provenance"], "seen");
    assert_eq!(criterion["seen_result"], "passed");
}

#[test]
fn later_slice_commands_report_a_typed_unsupported_error() {
    for command in [
        "update_project",
        "update_feature",
        "set_policy",
        "open_preview",
    ] {
        let error = agendar_app::commands::unsupported_capability(command);
        assert_eq!(error.code, "E_UNSUPPORTED", "{command}");
        assert!(error.message.contains(command));
        assert!(!error.retryable);
    }
}

#[test]
fn agenda_and_policy_commands_guard_their_revisions() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());

    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let goal_token = project["project"]["field_revisions"]["goal"]
        .as_str()
        .expect("goal token")
        .to_owned();
    let request_id = ulid::Ulid::generate().to_string();
    let created = host
        .update_project(&json!({
            "request_id": request_id,
            "project": "demo",
            "expected_fields": {"goal": goal_token},
            "patch": {"goal": "Keep the plan human-owned"},
        }))
        .expect("update the goal");
    assert!(created["event_id"].is_string());

    let retry = host
        .update_project(&json!({
            "request_id": request_id,
            "project": "demo",
            "expected_fields": {"goal": goal_token},
            "patch": {"goal": "Keep the plan human-owned"},
        }))
        .expect("replay the journaled result");
    assert_eq!(retry, created);
    let conflict = host
        .update_project(&json!({
            "request_id": request_id,
            "project": "demo",
            "expected_fields": {"goal": goal_token},
            "patch": {"goal": "A different goal"},
        }))
        .expect_err("same request id, different payload");
    assert_eq!(conflict.code, "E_REQUEST_CONFLICT");

    let stale = host
        .update_project(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "expected_fields": {"goal": goal_token},
            "patch": {"goal": "Stale goal"},
        }))
        .expect_err("the first token is stale now");
    assert_eq!(stale.code, "E_STALE_ANSWER");
    assert!(!stale.hint.is_empty());

    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_eq!(
        project["project"]["summary"]["goal"],
        "Keep the plan human-owned"
    );
    let feature = &project["project"]["features"]["core/wake"];
    let title = feature["field_revisions"]["title"]
        .as_str()
        .expect("title token")
        .to_owned();
    let priority = feature["field_revisions"]["priority"]
        .as_str()
        .expect("priority token")
        .to_owned();
    host.update_feature(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "node": "core/wake",
        "expected_fields": {"title": title, "priority": priority},
        "patch": {"title": "Human feature", "priority": 0},
    }))
    .expect("update the feature");
    let missing = host
        .update_feature(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "node": "core/wake",
            "expected_fields": {"title": title},
            "patch": {"title": "No priority token", "priority": 1},
        }))
        .expect_err("expected_fields must match the patched fields");
    assert_eq!(missing.code, "E_VALIDATION");

    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_eq!(
        project["project"]["features"]["core/wake"]["title"],
        "Human feature"
    );
    assert_eq!(project["project"]["features"]["core/wake"]["priority"], 0);

    let policy = project["project"]["policy"].clone();
    let revision = policy["revision"].as_str().expect("revision").to_owned();
    let mut strict = policy["value"].clone();
    strict["preset"] = json!("strict");
    strict["cells"] = json!({
        "easy_local": "ask", "easy_wide": "ask",
        "costly_local": "ask", "costly_wide": "ask",
        "irreversible_local": "ask", "irreversible_wide": "ask",
    });
    strict["allow_timeouts"] = json!(false);
    host.set_policy(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "expected_revision": revision,
        "policy": strict,
    }))
    .expect("strict policy");
    let stale = host
        .set_policy(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "expected_revision": revision,
            "policy": strict,
        }))
        .expect_err("stale policy revision");
    assert_eq!(stale.code, "E_STALE_ANSWER");

    let mut loosened = strict.clone();
    loosened["preset"] = json!("custom");
    loosened["cells"]["irreversible_local"] = json!("auto");
    loosened["allow_timeouts"] = json!(true);
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let loosened_error = host
        .set_policy(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "expected_revision": project["project"]["policy"]["revision"],
            "policy": loosened,
        }))
        .expect_err("irreversible cells stay locked");
    assert_eq!(loosened_error.code, "E_VALIDATION");

    let snapshot = host.get_snapshot().expect("snapshot");
    assert_eq!(
        snapshot["state"]["projects"]["demo"]["policy"]["value"]["preset"],
        "strict"
    );
    for section in [
        "delivered",
        "coming_up",
        "needs_you",
        "if_you_wait",
        "by_default",
        "at_risk",
    ] {
        assert!(
            snapshot["brief"][section].is_array(),
            "brief section {section}"
        );
    }
}

#[test]
fn the_owner_drops_steps_and_the_project_says_who_dropped_them() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());

    let unknown = host
        .drop_steps(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "nodes": ["core/wake", "core/nowhere"],
        }))
        .expect_err("one unknown node refuses the list");
    assert_eq!(unknown.code, "E_NOT_FOUND");
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_ne!(
        project["project"]["features"]["core/wake"]["progress"],
        "dropped"
    );

    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "nodes": ["core/wake"],
        "note": "Not needed any more",
    });
    let dropped = host.drop_steps(&request).expect("drop");
    let ids = dropped["event_ids"].as_array().expect("event ids");
    assert_eq!(ids.len(), 1);
    assert_eq!(host.drop_steps(&request).expect("replay"), dropped);
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let feature = &project["project"]["features"]["core/wake"];
    assert_eq!(feature["progress"], "dropped");
    assert_eq!(feature["owner_drop"]["event"], ids[0]);
    assert_eq!(feature["owner_drop"]["note"], "Not needed any more");

    let again = host
        .drop_steps(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "nodes": ["core/wake"],
        }))
        .expect_err("already dropped");
    assert_eq!(again.code, "E_VALIDATION");
    assert_eq!(again.field.as_deref(), Some("/nodes/0"));
}

#[test]
fn the_owner_closes_and_reopens_steps_with_a_journaled_request() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());

    let bad_reason = host
        .close_steps(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "project": "demo",
            "nodes": ["core/wake"],
            "reason": "verified",
        }))
        .expect_err("unknown reason");
    assert_eq!(bad_reason.code, "E_VALIDATION");
    assert_eq!(bad_reason.field.as_deref(), Some("/reason"));

    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "nodes": ["core/wake"],
        "reason": "completed",
        "note": "Shipped by hand",
    });
    let closed = host.close_steps(&request).expect("close");
    let ids = closed["event_ids"].as_array().expect("event ids").clone();
    assert_eq!(ids.len(), 1);
    assert_eq!(host.close_steps(&request).expect("replay"), closed);
    let mut changed = request.clone();
    changed["note"] = json!("Other");
    assert_eq!(
        host.close_steps(&changed).expect_err("conflict").code,
        "E_REQUEST_CONFLICT"
    );
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let feature = &project["project"]["features"]["core/wake"];
    assert_eq!(feature["progress"], "done");
    assert_eq!(feature["owner_close"]["event"], ids[0]);
    assert_eq!(feature["owner_close"]["reason"], "completed");
    assert_eq!(feature["owner_close"]["note"], "Shipped by hand");

    let reopen = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "nodes": ["core/wake"],
    });
    let reopened = host.reopen_steps(&reopen).expect("reopen");
    assert_eq!(host.reopen_steps(&reopen).expect("replay"), reopened);
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let feature = &project["project"]["features"]["core/wake"];
    assert_eq!(feature["progress"], "planned");
    assert!(feature.get("owner_close").is_none());
}

fn append_foreign_pulse(
    scratch: &Scratch,
    host: &str,
    session: &str,
    node: &NodePath,
    attempt: &EventId,
    ts: &str,
    id: &str,
) {
    use std::io::Write as _;
    let vault = agendar_core::vault::Vault::open(&scratch.vault).expect("vault");
    let writer = agendar_core::model::WriterId::new(
        agendar_core::model::HostId::parse(host).expect("host id"),
        agendar_core::model::WriterRole::Agent(
            agendar_core::model::SessionId::parse(session).expect("session"),
        ),
    );
    let directory =
        agendar_core::vault::ensure_host_directory(vault.root(), &scratch.project, writer.host())
            .expect("host directory");
    let name = agendar_core::vault::writer_file_name(&writer, 1).expect("writer file");
    let value = json!({
        "v": 1,
        "id": id,
        "seq": 1,
        "writer": writer.to_string(),
        "ts": ts,
        "project": scratch.project.as_str(),
        "refs": {"node": node.as_str(), "attempt": attempt.as_str()},
        "kind": "pulse",
        "body": {
            "agent": {"session": session, "harness": "generic"},
            "message": "Still shaping the wake path.",
            "boundary": false,
        },
    });
    let mut line = serde_json::to_string(&value).expect("pulse serializes");
    line.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join(name))
        .expect("open writer file");
    file.write_all(line.as_bytes()).expect("append pulse");
    file.flush().expect("flush");
}

#[test]
fn a_change_batch_reports_each_new_pulse_once_with_its_own_origin() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    clock.advance(5 * 60);
    let (host, ui, _sink) = fixture.host(Arc::clone(&clock));
    let snapshot = fixture.snapshot(&host);
    let project = &snapshot["state"]["projects"]["demo"];
    let node = NodePath::parse("core/wake").expect("node");
    let attempt = EventId::parse(
        project["features"]["core/wake"]["attempt"]
            .as_str()
            .expect("attempt"),
    )
    .expect("attempt id");

    assert_eq!(ui.changed.lock().expect("changed").len(), 0);
    fixture.snapshot(&host);
    host.watch_tick("time");
    let quiet = ui.changed.lock().expect("changed").last().cloned();
    let quiet = quiet.expect("one quiet tick");
    assert_eq!(quiet["batch"], "time");
    assert_eq!(quiet["pulses"], json!([]));

    append_foreign_pulse(
        &fixture,
        "h-00000000000000000000000002",
        "00000000000000000000000201",
        &node,
        &attempt,
        "2026-01-01T00:07:30.000Z",
        "00000000000000000000000701",
    );
    clock.advance(1);
    fixture.snapshot(&host);
    host.watch_tick("sync");
    let synced = ui.changed.lock().expect("changed").last().cloned();
    let synced = synced.expect("one sync batch");
    assert_eq!(synced["batch"], "sync");
    let pulses = synced["pulses"].as_array().expect("pulses");
    assert_eq!(pulses.len(), 1);
    assert_eq!(pulses[0]["id"], "00000000000000000000000701");
    assert_eq!(pulses[0]["project"], "demo");
    assert_eq!(pulses[0]["node"], "core/wake");
    assert_eq!(pulses[0]["host"], "h-00000000000000000000000002");
    assert_eq!(pulses[0]["event_ts"], "2026-01-01T00:07:30.000Z");

    clock.advance(1);
    host.watch_tick("sync");
    let again = ui.changed.lock().expect("changed").last().cloned();
    let again = again.expect("second sync batch");
    assert_eq!(again["pulses"], json!([]));
    assert_eq!(again["batch"], "sync", "an empty scan keeps the scan kind");

    let service = fixture.service();
    let session = agendar_core::model::SessionId::parse(
        project["features"]["core/wake"]["session"]
            .as_str()
            .expect("session"),
    )
    .expect("session id");
    service
        .pulse(
            &fixture.project,
            &session,
            &node,
            &attempt,
            "Continuing here.".to_owned(),
            false,
            None,
            None,
        )
        .expect("local pulse");
    clock.advance(1);
    host.watch_tick("sync");
    let local = ui.changed.lock().expect("changed").last().cloned();
    let local = local.expect("local batch");
    assert_eq!(local["batch"], "local");
    let pulses = local["pulses"].as_array().expect("pulses");
    assert_eq!(pulses.len(), 1);
    assert_eq!(
        pulses[0]["host"],
        <agendar_core::model::HostId as AsRef<str>>::as_ref(service.host())
    );
    assert_ne!(pulses[0]["event_ts"], "2026-01-01T00:07:30.000Z");
}

#[test]
fn an_unblock_is_emitted_once_for_the_answer_and_once_for_the_ack() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(clock);
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();
    let answered = fixture.answer(&host, &token, &label).expect("answer");
    let answer_id = answered["event_id"].as_str().expect("event id").to_owned();
    assert_eq!(
        answered["released"],
        json!(["core/wake"]),
        "the reply carries the released set before any publication"
    );
    assert!(host.publish_pending(), "the publisher converges the write");

    let unblocks = ui.unblock.lock().expect("unblock").clone();
    assert_eq!(unblocks.len(), 1, "one answered unblock");
    assert_eq!(unblocks[0]["phase"], "answered");
    assert_eq!(unblocks[0]["answer_id"], answer_id);
    assert_eq!(unblocks[0]["project"], "demo");
    assert_eq!(unblocks[0]["from"], format!("decision:{ask}"));
    assert_eq!(
        unblocks[0]["released"],
        json!(["core/wake"]),
        "the answered feature is released when its own gate opens"
    );

    host.watch_tick("sync");
    assert_eq!(ui.unblock.lock().expect("unblock").len(), 1);

    let service = fixture.service();
    let session = agendar_core::model::SessionId::parse(
        fixture.snapshot(&host)["state"]["projects"]["demo"]["features"]["core/wake"]["session"]
            .as_str()
            .expect("session"),
    )
    .expect("session id");
    service
        .ack(
            &fixture.project,
            &session,
            &EventId::parse(&answer_id).expect("answer id"),
            Vec::new(),
            None,
        )
        .expect("ack");
    host.watch_tick("sync");
    let unblocks = ui.unblock.lock().expect("unblock").clone();
    assert_eq!(unblocks.len(), 2, "answered then acked");
    assert_eq!(unblocks[1]["phase"], "acked");
    assert_eq!(unblocks[1]["answer_id"], answer_id);
    assert_eq!(unblocks[1]["project"], "demo");
    assert_eq!(
        unblocks[1]["released"],
        json!(["core/wake"]),
        "the ack repeats the set the answer released"
    );

    service
        .ack(
            &fixture.project,
            &session,
            &EventId::parse(&answer_id).expect("answer id"),
            Vec::new(),
            None,
        )
        .expect("second ack");
    host.watch_tick("sync");
    assert_eq!(
        ui.unblock.lock().expect("unblock").len(),
        2,
        "one acked phase per answered decision"
    );

    host.watch_tick("sync");
    host.watch_tick("time");
    assert_eq!(ui.unblock.lock().expect("unblock").len(), 2);
}

#[test]
fn an_answer_publication_reports_a_foreign_pulse_that_arrived_before_it() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    clock.advance(5 * 60);
    let (host, ui, _sink) = fixture.host(Arc::clone(&clock));
    let snapshot = fixture.snapshot(&host);
    let project = &snapshot["state"]["projects"]["demo"];
    let node = NodePath::parse("core/wake").expect("node");
    let attempt = EventId::parse(
        project["features"]["core/wake"]["attempt"]
            .as_str()
            .expect("attempt"),
    )
    .expect("attempt id");
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();

    append_foreign_pulse(
        &fixture,
        "h-00000000000000000000000002",
        "00000000000000000000000201",
        &node,
        &attempt,
        "2026-01-01T00:07:30.000Z",
        "00000000000000000000000702",
    );
    clock.advance(1);
    fixture.answer(&host, &token, &label).expect("answer");
    assert!(host.publish_pending(), "the publisher converges the write");

    let published = ui.changed.lock().expect("changed").last().cloned();
    let published = published.expect("answer publication");
    assert_eq!(published["batch"], "sync");
    let pulses = published["pulses"].as_array().expect("pulses");
    assert_eq!(pulses.len(), 1);
    assert_eq!(pulses[0]["id"], "00000000000000000000000702");
    assert_eq!(pulses[0]["event_ts"], "2026-01-01T00:07:30.000Z");

    clock.advance(1);
    host.watch_tick("sync");
    let again = ui.changed.lock().expect("changed").last().cloned();
    assert_eq!(again.expect("tick")["pulses"], json!([]));
}

#[test]
fn the_tray_attention_count_follows_needs_you() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(clock);
    let snapshot = fixture.snapshot(&host);
    assert_eq!(ui.attention.lock().expect("attention").last(), Some(&1));

    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();
    fixture.answer(&host, &token, &label).expect("answer");
    assert!(host.publish_pending(), "the publisher converges the write");
    assert_eq!(ui.attention.lock().expect("attention").last(), Some(&0));
}

#[test]
fn the_menu_bar_glyph_is_hollow_without_a_project_on_the_board() {
    let root = tempfile::tempdir().expect("root");
    let ui = Arc::new(FakeUi::default());
    let host = Host::new(
        root.path(),
        ManualClock::new(),
        ui.clone(),
        FakeSink::available(),
    )
    .expect("host");
    host.watch_tick("time");
    assert_eq!(ui.projects.lock().expect("projects").last(), Some(&0));

    let fixture = scratch(vec![]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    fixture.snapshot(&host);
    assert_eq!(ui.projects.lock().expect("projects").last(), Some(&1));

    let service = fixture.service();
    let (pid, process_start) =
        agendar_core::runtime::sessions::process_identity(std::process::id())
            .map(|start| (std::process::id(), start))
            .expect("test process identity");
    let session = register_session(
        &service,
        SessionRegistration {
            project: fixture.project.clone(),
            harness: Harness::Generic,
            harness_session_id: "archive-test".to_owned(),
            pid,
            process_start,
            repo_root: fixture.data.clone(),
            terminal_id: None,
        },
    )
    .expect("register session");
    service
        .declare_project(
            &fixture.project,
            &session,
            agendar_core::model::ProjectDeclared {
                agent: None,
                title: None,
                brief: None,
                goal: None,
                glyph: None,
                archived: Some(true),
                icon: None,
            },
            None,
        )
        .expect("archive project");
    host.watch_tick("sync");
    assert_eq!(ui.projects.lock().expect("projects").last(), Some(&0));
}

#[test]
fn the_project_graph_is_the_reducer_dto() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(clock);
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let graph = &project["graph"];
    let (ask, _) = fixture.asks[0].clone();
    let mut ids: Vec<&str> = graph["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .map(|node| node["id"].as_str().expect("node id"))
        .collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        vec![format!("decision:{ask}").as_str(), "feature:core/wake",]
    );
    let decision = graph["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["kind"] == "decision")
        .expect("decision node");
    assert_eq!(decision["need_id"], format!("decide:{ask}"));
    assert_eq!(decision["feature"], "core/wake");
    assert_eq!(decision["state"], "open");
    let feature = graph["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["kind"] == "feature")
        .expect("feature node");
    assert_eq!(feature["state"], "doing");
    assert_eq!(feature["assumed"], false);
    assert!(feature.get("need_id").is_none(), "features own no need id");
    let edges = graph["edges"].as_array().expect("edges");
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["from"], format!("decision:{ask}"));
    assert_eq!(edges[0]["to"], "feature:core/wake");
    assert_eq!(edges[0]["source_event"], format!("{ask}"));
}

fn activity_texts(project: &Value) -> Vec<String> {
    project["activity"]
        .as_array()
        .expect("every project carries an activity array")
        .iter()
        .map(|item| item["text"].as_str().expect("text").to_owned())
        .collect()
}

#[test]
fn another_hosts_usage_reports_reach_the_project_stats() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(clock.clone());
    let mini = "h-00000000000000000000000009";
    let line = json!({
        "v": 1, "id": "01M8F9ZQK47M1GBXE138247599", "seq": 1,
        "writer": format!("{mini}/steward"), "ts": "2025-12-31T23:30:00.000Z",
        "project": "demo", "refs": {}, "kind": "usage.reported",
        "body": {"parser": 1, "through": "2025-12-31T23:30:00.000Z",
                 "partial": ["agy:source_busy"],
                 "buckets": [{"start": "2025-12-31T22:00:00.000Z", "rows": [
                     {"harness": "agy", "model": "gemini-4-neon", "requests": 61,
                      "input": 512340, "cache_write": 0, "cache_read": 15820113,
                      "output": 90412, "reasoning": 33870}]}]},
    });
    let dir = fixture.vault.join("projects/demo").join(mini);
    std::fs::create_dir_all(&dir).expect("host dir");
    std::fs::write(
        dir.join("steward.jsonl"),
        format!("{}\n", serde_json::to_string(&line).expect("line")),
    )
    .expect("write");
    let snapshot = fixture.snapshot(&host);
    let project = &snapshot["state"]["projects"]["demo"];
    let tokens = &project["stats"]["tokens"];
    assert_eq!(tokens["input"], 512340);
    assert_eq!(tokens["cache_write"], 0);
    assert_eq!(tokens["cache_read"], 15820113);
    assert_eq!(tokens["output"], 90412);
    assert_eq!(tokens["reasoning"], 33870);
    assert_eq!(tokens["coverage"], "partial");
    assert_eq!(tokens["partial_reasons"], json!(["agy:source_busy"]));
    assert_eq!(tokens["through"], "2025-12-31T23:30:00.000Z");
    assert_eq!(tokens["by_harness"][0]["harness"], "agy");
    assert_eq!(tokens["by_harness"][0]["requests"], 61);
    assert!(
        activity_texts(project)
            .iter()
            .all(|text| !text.contains("usage"))
    );
    clock.advance(25 * 60 * 60);
    let later = fixture.snapshot(&host);
    assert!(
        later["state"]["projects"]["demo"]["stats"]
            .get("tokens")
            .is_none()
    );
}

#[test]
fn another_hosts_session_usage_reaches_the_agents_analytics() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let mini = "h-00000000000000000000000009";
    let session = "01M9100000000000000000001R";
    let row = |output: u64| {
        json!({"harness": "claude_code", "model": "claude-opus-5-5", "requests": 2,
               "input": 100, "cache_write": 10, "cache_read": 1000, "output": output})
    };
    let mut named = row(30);
    named["session"] = json!(session);
    let line = |id: &str, seq: u64, kind: &str, rows: Value| {
        json!({
            "v": 1, "id": id, "seq": seq,
            "writer": format!("{mini}/steward"), "ts": "2025-12-31T23:30:00.000Z",
            "project": "demo", "refs": {}, "kind": kind,
            "body": {"parser": 1, "through": "2025-12-31T23:30:00.000Z",
                     "buckets": [{"start": "2025-12-31T22:00:00.000Z", "rows": rows}]},
        })
    };
    let mut total = row(35);
    total["requests"] = json!(4);
    total["input"] = json!(200);
    total["cache_write"] = json!(20);
    total["cache_read"] = json!(2000);
    let lines = [
        line(
            "01M8F9ZQK47M1GBXE138247598",
            1,
            "usage.reported",
            json!([total]),
        ),
        line(
            "01M8F9ZQK47M1GBXE138247599",
            2,
            "usage.by_session",
            json!([named, row(5)]),
        ),
    ];
    let dir = fixture.vault.join("projects/demo").join(mini);
    std::fs::create_dir_all(&dir).expect("host dir");
    let text: String = lines
        .iter()
        .map(|line| format!("{}\n", serde_json::to_string(line).expect("line")))
        .collect();
    std::fs::write(dir.join("steward.jsonl"), text).expect("write");
    let snapshot = fixture.snapshot(&host);
    let analytics = &snapshot["state"]["projects"]["demo"]["stats"]["analytics"];
    let week = analytics["token_sessions_7d"].as_array().expect("sessions");
    assert_eq!(week.len(), 2);
    assert_eq!(week[0]["session"], session);
    assert_eq!(week[0]["output"], 30);
    assert_eq!(week[0]["harnesses"], json!(["claude_code"]));
    assert!(week[0]["price"]["mix"]["total"].as_f64().expect("price") > 0.0);
    assert_eq!(week[0]["models"][0]["model"], "claude-opus-5-5");
    assert!(week[1]["session"].is_null());
    let sum: u64 = week
        .iter()
        .map(|row| {
            ["input", "cache_write", "cache_read", "output"]
                .iter()
                .map(|key| row[*key].as_u64().expect("count"))
                .sum::<u64>()
        })
        .sum();
    let tokens = &analytics["tokens_7d"];
    let total: u64 = ["input", "cache_write", "cache_read", "output"]
        .iter()
        .map(|key| tokens[*key].as_u64().expect("count"))
        .sum();
    assert_eq!(sum, total);
    assert_eq!(
        analytics["token_sessions_24h"],
        analytics["token_sessions_7d"]
    );
    assert_eq!(
        analytics["token_sessions_30d"],
        analytics["token_sessions_7d"]
    );
}

#[test]
fn every_snapshot_project_carries_its_activity_feed() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let project = &snapshot["state"]["projects"]["demo"];
    let items = project["activity"].as_array().expect("activity");
    assert!(!items.is_empty() && items.len() <= 40);
    let stats = project["stats"].as_object().expect("stats");
    for key in [
        "agents_running",
        "agents_idle",
        "agents_stalled",
        "finished_24h",
        "agent_ms_24h",
        "timed_steps",
        "instant_excluded",
    ] {
        assert!(stats[key].is_u64(), "{key} is a count");
    }
    assert!(stats.get("tokens").is_none(), "tokens are not reported yet");
    for item in items {
        let mut keys: Vec<&str> = item
            .as_object()
            .expect("item object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "actor",
                "actor_kind",
                "count",
                "detail",
                "icon",
                "msg",
                "node",
                "text",
                "ts"
            ]
        );
        assert!(item["count"].as_u64().is_some_and(|count| count >= 1));
    }
    let ask = items
        .iter()
        .find(|item| item["icon"] == "help-circle")
        .expect("the ask is in the feed");
    assert_eq!(
        ask["text"],
        "Agent asked you: How should answers reach idle agents?"
    );
    assert_eq!(ask["actor"], "Agent");
    assert_eq!(ask["actor_kind"], "agent");
    assert_eq!(ask["node"], "core/wake");
    assert!(
        activity_texts(project).contains(&"Agent described the project".to_owned()),
        "{:?}",
        activity_texts(project)
    );
    let exported = serde_json::to_value(
        fixture
            .service()
            .export_state(UtcTime::parse("2026-01-01T00:00:00.000Z").expect("time"))
            .expect("export"),
    )
    .expect("export json");
    assert!(exported["projects"]["demo"].get("activity").is_none());

    let (ask_id, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask_id);
    let prepared = fixture.prepare(&host, &ask_id, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    fixture
        .answer(&host, &token, "Use harness adapters")
        .expect("answer");
    let detail = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let answer = detail["project"]["activity"]
        .as_array()
        .expect("project activity")
        .iter()
        .find(|item| item["icon"] == "user")
        .expect("the answer is in the feed")
        .clone();
    assert_eq!(
        answer["text"],
        "You answered \u{201c}How should answers reach idle agents?\u{201d} \u{2192} Use harness adapters"
    );
    assert_eq!(answer["actor"], "You");
    assert_eq!(answer["actor_kind"], "human");
    assert_eq!(answer["count"], 1);
}

#[test]
fn a_finished_milestone_notifies_once_and_a_restart_does_not_replay_it() {
    use agendar_core::model::{DemoKind, PlanFeature, WorkStatus};
    let fixture = scratch(vec![]);
    let clock = ManualClock::new();
    let (host, _ui, sink) = fixture.host(clock.clone());
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    host.watch_tick("time");
    assert!(sink.shown().is_empty(), "the first tick only seeds");

    let service = fixture.service();
    let (pid, process_start) =
        agendar_core::runtime::sessions::process_identity(std::process::id())
            .map(|start| (std::process::id(), start))
            .expect("test process identity");
    let session = register_session(
        &service,
        SessionRegistration {
            project: fixture.project.clone(),
            harness: Harness::Generic,
            harness_session_id: "progress-test".to_owned(),
            pid,
            process_start,
            repo_root: fixture.data.clone(),
            terminal_id: None,
        },
    )
    .expect("register session");
    let node = NodePath::parse("m/one").expect("node");
    service
        .declare_feature(
            &fixture.project,
            &session,
            node.clone(),
            PlanFeature {
                agent: None,
                title: Some("Only step".to_owned()),
                depends_on: None,
                slice: Some("m".to_owned()),
                demo_kind: Some(DemoKind::CliTranscript),
                milestone: Some("M1".to_owned()),
                deadline: None,
                priority: None,
                paused: None,
                handoff: None,
                ..Default::default()
            },
            None,
        )
        .expect("declare feature");
    let started = service
        .progress_started(
            &fixture.project,
            &session,
            &node,
            agendar_core::model::EtaRange {
                min_s: agendar_core::model::Seconds::new(60).expect("seconds"),
                max_s: agendar_core::model::Seconds::new(120).expect("seconds"),
            },
            None,
            None,
        )
        .expect("start");
    let attempt = EventId::parse(started["attempt"].as_str().expect("attempt")).expect("id");
    host.watch_tick("sync");
    assert!(sink.shown().is_empty(), "starting is not news");

    service
        .progress_finished(
            &fixture.project,
            &session,
            &node,
            Some(&attempt),
            WorkStatus::Done,
            Vec::new(),
            None,
            None,
        )
        .expect("done");
    host.watch_tick("sync");
    let shown = sink.shown();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].title, "Demo · M1 finished");
    assert_eq!(shown[0].body, "1/1 done · all clear");
    assert_eq!(shown[0].item_id, "project:demo");
    assert!(shown[0].choices.is_empty(), "Open only");
    assert!(
        shown[0].sound,
        "milestone notices play the sound by default"
    );
    host.watch_tick("time");
    assert_eq!(sink.shown().len(), 1, "once");

    let (restarted, _ui, again) = fixture.host(clock);
    let snapshot = fixture.snapshot(&restarted);
    fixture.enable_notifications(&restarted, &snapshot);
    restarted.watch_tick("time");
    restarted.watch_tick("time");
    assert!(again.shown().is_empty());
}

#[test]
fn a_connected_agent_with_nothing_in_progress_is_idle_not_working() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let stats = &snapshot["state"]["projects"]["demo"]["stats"];
    assert_eq!(stats["agents_running"], 0);
    assert_eq!(stats["agents_idle"], 1);
    assert_eq!(
        ui.working.lock().expect("working").last(),
        Some(&0),
        "the menu bar counts no working project"
    );
}

#[test]
fn an_open_question_shows_whether_an_agent_is_waiting_for_it() {
    use std::sync::atomic::AtomicBool;
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let (ask, _) = fixture.asks[0].clone();
    let listening = |host: &Host| {
        fixture.snapshot(host)["state"]["projects"]["demo"]["listening"][ask.as_str()].clone()
    };
    assert_eq!(
        listening(&host),
        "connected",
        "connected, nobody waiting yet"
    );

    let snapshot = fixture.snapshot(&host);
    let session = snapshot["state"]["projects"]["demo"]["sessions"]
        .as_object()
        .and_then(|sessions| sessions.keys().next().cloned())
        .expect("a session");
    let session = agendar_core::model::SessionId::parse(&session).expect("session id");
    let cancel = Arc::new(AtomicBool::new(false));
    let waiter = {
        let service = fixture.service();
        let project = fixture.project.clone();
        let ask = ask.clone();
        let cancel = Arc::clone(&cancel);
        std::thread::spawn(move || {
            let options = agendar_core::service::WaitOptions {
                timeout: Some(std::time::Duration::from_secs(20)),
                cancel: Some(cancel),
                ..agendar_core::service::WaitOptions::default()
            };
            let mut observer = agendar_core::service::NoopWaitObserver;
            let _ = service.wait_for_answer(&project, &session, &ask, &options, &mut observer);
        })
    };
    let mut seen = Value::Null;
    for _ in 0..50 {
        seen = listening(&host);
        if seen == "waiting" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(seen, "waiting", "a blocked wait holds a fresh lease");
    cancel.store(true, Ordering::SeqCst);
    waiter.join().expect("waiter");
    assert_eq!(
        listening(&host),
        "connected",
        "the lease ends with the wait"
    );
}

#[test]
fn an_answered_question_takes_its_notice_down_but_a_late_click_still_routes() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, _ui, sink) = fixture.host(Arc::clone(&clock));
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    fixture.snapshot(&host);
    let notice = sink.shown().into_iter().next().expect("notice");

    let (ask, _) = fixture.asks[0].clone();
    let snapshot = fixture.snapshot(&host);
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();
    fixture.answer(&host, &token, &label).expect("answer");
    host.watch_tick("sync");
    host.watch_tick("sync");
    assert_eq!(
        sink.withdrawn(),
        vec![notice.id.clone()],
        "withdrawn exactly once"
    );
    let outcome = host.handle_notice(&notice.id, NoticeAction::Open, Origin::Live);
    assert_ne!(outcome, NoticeOutcome::Unknown);
}

#[test]
fn a_test_notice_shows_now_and_a_reported_refusal_reaches_the_snapshot() {
    let fixture = scratch(vec![]);
    let (host, _ui, sink) = fixture.host(ManualClock::new());
    let result = host.test_notice().expect("test notice");
    assert_eq!(result["sent"], true);
    let shown = sink.shown();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].body.starts_with("Test notification"));
    assert!(shown[0].choices.is_empty());
    assert!(
        sink.refreshed.load(Ordering::SeqCst) >= 1,
        "permission re-read"
    );

    *sink.last_error.lock().expect("last error") =
        Some("Notifications are not allowed for this application".to_owned());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(
        snapshot["local"]["notification_error"],
        "Notifications are not allowed for this application"
    );
}

#[test]
fn the_notification_sound_switch_reaches_every_notice_and_persists() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(snapshot["preferences"]["notification_sound"], true);
    let default_revision = snapshot["preferences"]["revision"].clone();

    fixture.enable_notifications(&host, &snapshot);
    fixture.snapshot(&host);
    host.test_notice().expect("test notice");
    let shown = sink.shown();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown.iter().all(|notice| notice.sound), "{shown:?}");
    let path = fixture.data.join("preferences.json");
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("preferences file"))
            .expect("json");
    assert!(file.get("notification_sound").is_none(), "{file}");

    let before = fixture.snapshot(&host);
    let off = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": before["preferences"]["revision"],
            "notification_sound": false,
        }))
        .expect("silence");
    assert_eq!(off["preferences"]["notification_sound"], false);
    assert_ne!(
        off["preferences"]["revision"], before["preferences"]["revision"],
        "the switch changes the revision"
    );
    assert_ne!(off["preferences"]["revision"], default_revision);
    assert!(
        !Preferences::load(&fixture.data)
            .expect("load")
            .notification_sound
    );
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("preferences file"))
            .expect("json");
    assert_eq!(file["notification_sound"], false);

    host.test_notice().expect("test notice");
    let silent = sink.shown();
    assert_eq!(silent.len(), 3);
    assert!(!silent[2].sound, "the test notice follows the switch");
    let (restarted, _ui, again) = fixture.host(ManualClock::new());
    let reloaded = fixture.snapshot(&restarted);
    assert_eq!(reloaded["preferences"]["notification_sound"], false);
    let needs = again.shown();
    assert_eq!(needs.len(), 1, "{needs:?}");
    assert!(!needs[0].sound, "the need notice follows the switch");

    let on = restarted
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": reloaded["preferences"]["revision"],
            "notification_sound": true,
        }))
        .expect("sound back on");
    assert_eq!(on["preferences"]["notification_sound"], true);
    assert!(
        Preferences::load(&fixture.data)
            .expect("load")
            .notification_sound
    );
    restarted.test_notice().expect("test notice");
    assert!(again.shown().last().expect("test notice").sound);
}

#[test]
fn each_option_of_an_easy_question_is_its_own_notification_button() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "low", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    fixture.enable_notifications(&host, &snapshot);
    fixture.snapshot(&host);
    let notice = sink.shown().into_iter().next().expect("notice");
    assert_eq!(
        notice.choices,
        vec![
            "Use harness adapters".to_owned(),
            "Use inbox on next start".to_owned()
        ],
        "every option, recommended first, even at low confidence: pressing one is explicit"
    );
    let outcome = host.handle_notice(&notice.id, NoticeAction::Choose(1), Origin::Live);
    assert_eq!(outcome, NoticeOutcome::Answered { duplicate: false });
    let (ask, _) = fixture.asks[0].clone();
    let snapshot = fixture.snapshot(&host);
    let receipt = fixture.decision(&snapshot, &ask)["effective_receipt"]
        .as_str()
        .expect("receipt")
        .to_owned();
    assert_eq!(
        snapshot["state"]["projects"]["demo"]["receipts"][receipt.as_str()]["chose"]["id"],
        "inbox"
    );
    let again = host.handle_notice(&notice.id, NoticeAction::Choose(0), Origin::Live);
    assert_eq!(again, NoticeOutcome::Answered { duplicate: true });
    assert_eq!(fixture.answer_count(&host), 1);
}

#[test]
fn an_untracked_window_shows_its_linked_project() {
    use agendar_core::runtime::presence::{Observation, PresenceState, record};
    let fixture = scratch(vec![]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let repo = fixture.data.parent().expect("root").join("repo");
    std::fs::create_dir_all(repo.join("src")).expect("src");
    let now = UtcTime::parse("2026-01-01T00:00:00.000Z").expect("time");
    record(
        &fixture.data,
        "claude_code:plain",
        "claude_code",
        &repo.join("src").canonicalize().expect("canonical"),
        None,
        Observation::State(PresenceState::Waiting),
        now,
    )
    .expect("record plain agent");
    let snapshot = fixture.snapshot(&host);
    let rows = snapshot["presence"].as_array().expect("presence");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["key"], "claude_code:plain");
    assert_eq!(rows[0]["state"], "waiting");
    assert_eq!(rows[0]["project"], "demo", "matched by its linked folder");
    assert_eq!(rows[0]["folder"], "src");
}

#[test]
fn presence_rows_match_folders_by_text_and_never_open_them() {
    use agendar_core::runtime::presence::{Presence, PresenceFile, PresenceState};
    let fixture = scratch(vec![]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let now = UtcTime::parse("2026-01-01T00:00:00.000Z").expect("time");
    let project = ProjectSlug::parse("demo").expect("slug");
    Config::update(&fixture.data, |config| {
        config.repos.insert(
            "/private/var/agendar-nowhere/umbrella/repo/".to_owned(),
            project.clone(),
        );
        Ok(())
    })
    .expect("link");
    let agent = |harness: &str, cwd: &str, worktree: Option<&str>| Presence {
        harness: harness.to_owned(),
        cwd: std::path::PathBuf::from(cwd),
        state: PresenceState::Working,
        since: now,
        updated_at: now,
        pid: None,
        session: None,
        owner_pid: None,
        reported: None,
        context: None,
        worktree: worktree.map(str::to_owned),
        project: None,
    };
    let file = PresenceFile {
        agents: [
            (
                "claude_code:inside".to_owned(),
                agent(
                    "claude_code",
                    "/var/agendar-nowhere/umbrella/repo/src/../lib",
                    Some("feat/wake"),
                ),
            ),
            (
                "codex:umbrella".to_owned(),
                agent("codex", "/var/agendar-nowhere/umbrella/", None),
            ),
            (
                "pi:elsewhere".to_owned(),
                agent("pi", "/var/agendar-nowhere/other", None),
            ),
            ("pi:top".to_owned(), agent("pi", "/var", None)),
        ]
        .into_iter()
        .collect(),
    };
    std::fs::write(
        fixture.data.join("presence.json"),
        serde_json::to_vec(&file).expect("json"),
    )
    .expect("presence");
    let snapshot = fixture.snapshot(&host);
    let rows = snapshot["presence"].as_array().expect("presence");
    let row = |key: &str| {
        rows.iter()
            .find(|row| row["key"] == key)
            .unwrap_or_else(|| panic!("{key} in {rows:?}"))
    };
    let inside = row("claude_code:inside");
    assert_eq!(inside["project"], "demo", "/var is /private/var");
    assert_eq!(
        inside["worktree"], "feat/wake",
        "the label the hook recorded"
    );
    assert_eq!(inside["folder"], "lib");
    let umbrella = row("codex:umbrella");
    assert_eq!(
        umbrella["project"], "demo",
        "the folder above the repository"
    );
    assert_eq!(umbrella["worktree"], "umbrella", "else the folder name");
    assert_eq!(row("pi:elsewhere")["project"], Value::Null);
    assert_eq!(
        row("pi:top")["project"],
        Value::Null,
        "a shallow folder is never an umbrella"
    );
}

#[test]
fn open_report_refuses_a_blob_the_project_never_referenced() {
    let fixture = scratch(vec![]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let error = host
        .open_report(&json!({
            "project": "demo",
            "blob": {
                "host": "h-00000000000000000000000001",
                "sha256": "e".repeat(64),
                "bytes": 10,
                "ext": "html",
            },
        }))
        .expect_err("an unreferenced blob never opens");
    assert_eq!(error.code.as_str(), "E_NOT_FOUND");
}

#[test]
fn an_svg_project_icon_is_served_as_media_with_its_exact_type() {
    use agendar_core::model::ProjectDeclared;
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let svg_bytes: &[u8] =
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#f80"/></svg>"##;
    let icon = publish(&fixture, BlobExt::Svg, svg_bytes);
    let stray = publish(
        &fixture,
        BlobExt::Svg,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    );
    let board = delivery_board(&fixture);
    board
        .service
        .declare_project(
            &fixture.project,
            &board.session,
            ProjectDeclared {
                agent: None,
                title: None,
                brief: None,
                goal: None,
                glyph: None,
                archived: None,
                icon: Some(icon.clone()),
            },
            None,
        )
        .expect("declare icon");
    drop(board.service);

    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let media = host
        .read_report(&json!({"project": "demo", "blob": icon}))
        .expect("icon media");
    assert_eq!(media["mime"], "image/svg+xml");
    let token = media["media_token"].as_str().expect("token");
    let (mime, bytes) = host.media_response(&format!("/{token}")).expect("bytes");
    assert_eq!(mime, "image/svg+xml");
    assert_eq!(bytes, svg_bytes);
    assert!(
        host.read_report(&json!({"project": "demo", "blob": stray}))
            .is_err(),
        "an svg that is not the project icon is never served"
    );
}

#[test]
fn the_popover_reads_only_the_active_project_icon() {
    use agendar_core::model::ProjectDeclared;
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\nicon bytes";
    let png_icon = publish(&fixture, BlobExt::Png, png_bytes);
    let svg_bytes: &[u8] =
        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#0af"/></svg>"##;
    let svg_icon = publish(&fixture, BlobExt::Svg, svg_bytes);
    let report = publish(&fixture, BlobExt::Md, b"# Wake report\n");
    let screenshot = publish(&fixture, BlobExt::Png, b"\x89PNG\r\n\x1a\nevidence bytes");
    let board = delivery_board(&fixture);
    let declare_icon = |icon: &BlobRef| {
        board
            .service
            .declare_project(
                &fixture.project,
                &board.session,
                ProjectDeclared {
                    agent: None,
                    title: None,
                    brief: None,
                    goal: None,
                    glyph: None,
                    archived: None,
                    icon: Some(icon.clone()),
                },
                None,
            )
            .expect("declare icon");
    };
    declare_icon(&png_icon);
    let body = Delivery {
        demos: vec![Demo::Screenshot(ScreenshotDemo {
            blob: screenshot.clone(),
            alt: "Wake screenshot".to_owned(),
            check: None,
        })],
        ..deliver_body("Reports", Some(report.clone()), None)
    };
    board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            body,
            None,
        )
        .expect("deliver");

    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let serve = |blob: &BlobRef, mime: &str, expected: &[u8]| {
        let media = host
            .read_report_for(&json!({"project": "demo", "blob": blob}), true)
            .expect("the popover reads the active icon");
        assert_eq!(media["mime"], mime);
        let token = media["media_token"].as_str().expect("token");
        let (served, bytes) = host.media_response(&format!("/{token}")).expect("bytes");
        assert_eq!(served, mime);
        assert_eq!(bytes, expected);
    };
    let forbidden = |blob: &BlobRef, why: &str| {
        let error = host
            .read_report_for(&json!({"project": "demo", "blob": blob}), true)
            .expect_err(why);
        assert_eq!(error.code.as_str(), "E_CONSENT", "{why}");
        assert_eq!(
            error.message, "The popover may only read project icons.",
            "{why}"
        );
    };

    serve(&png_icon, "image/png", png_bytes);
    forbidden(&report, "a text report never reaches the popover");
    forbidden(&screenshot, "an evidence image never reaches the popover");
    forbidden(&svg_icon, "an icon blob that is not active is refused");
    host.read_report(&json!({"project": "demo", "blob": report}))
        .expect("the main window still reads the report");
    host.read_report(&json!({"project": "demo", "blob": screenshot}))
        .expect("the main window still reads the evidence image");

    declare_icon(&svg_icon);
    drop(board.service);
    serve(&svg_icon, "image/svg+xml", svg_bytes);
    forbidden(&png_icon, "a replaced icon is no longer readable");
}

#[test]
fn an_answer_in_your_own_words_reaches_the_receipt() {
    let fixture = scratch(vec![(
        "core/wake",
        card("costly", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let own = |surface: &str, text: &str| {
        host.prepare_answer(
            surface,
            &json!({
                "ask_id": ask.as_str(),
                "option_id": "own",
                "own_answer": text,
                "expected_decision_revision": rev,
            }),
        )
    };
    assert!(
        own("popover", "Poll every minute").is_err(),
        "own words only from the main window"
    );
    assert_eq!(own("main", "   ").expect_err("empty").code, "E_VALIDATION");
    let text = "Neither: poll the inbox every minute,\nand log each wake.";
    let prepared = own("main", text).expect("prepare own answer");
    assert_eq!(prepared["receipt"]["chose"]["label"], "Your own answer");
    let token = prepared["token"].as_str().expect("token").to_owned();
    fixture
        .answer(&host, &token, "Your own answer")
        .expect("own answer commits");
    let after = fixture.snapshot(&host);
    let decision = &after["state"]["projects"]["demo"]["decisions"][ask.as_str()];
    let receipt_id = decision["effective_receipt"].as_str().expect("receipt");
    let receipt = &after["state"]["projects"]["demo"]["receipts"][receipt_id];
    assert_eq!(receipt["chose"]["id"], "own");
    assert_eq!(receipt["own_answer"], text);
    assert_eq!(
        receipt["ruled_out"].as_array().map(Vec::len),
        Some(2),
        "every card option is ruled out"
    );
}

#[test]
fn the_language_preference_is_saved_and_validated() {
    let fixture = scratch(vec![]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(
        snapshot["preferences"]["language"], "auto",
        "follows the system by default"
    );
    let revision = snapshot["preferences"]["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    let saved = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": revision,
            "language": "zh-Hant",
        }))
        .expect("save language");
    assert_eq!(saved["preferences"]["language"], "zh-Hant");
    let revision = saved["preferences"]["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    let refused = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": revision,
            "language": "fr",
        }))
        .expect_err("unknown language");
    assert_eq!(refused.code, "E_VALIDATION");
}

struct PriceListFixture {
    calls: AtomicUsize,
}

impl agendar_core::update::Fetcher for PriceListFixture {
    fn fetch(
        &self,
        _url: &str,
        _etag: Option<&str>,
    ) -> agendar_core::Result<agendar_core::update::Fetched> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut list = serde_json::Map::new();
        for index in 0..60 {
            list.insert(
                format!("model-{index}"),
                json!({"mode": "chat", "input_cost_per_token": 1e-6, "output_cost_per_token": 2e-6}),
            );
        }
        Ok(agendar_core::update::Fetched::Body {
            bytes: serde_json::to_vec(&list).expect("json"),
            etag: Some("\"p1\"".to_owned()),
        })
    }
}

#[test]
fn the_price_table_refreshes_once_a_day_and_only_while_checks_are_allowed() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
    let url = agendar_core::pricing::refresh::LITELLM_URL;
    assert_eq!(host.pricer().info().origin, "bundled");
    clock.advance(400 * 86_400);
    let fetcher = PriceListFixture {
        calls: AtomicUsize::new(0),
    };
    assert!(host.refresh_prices_with(&fetcher, url));
    assert_eq!(host.pricer().info().origin, "fetched");
    assert_eq!(host.pricer().table().models.len(), 60);
    assert!(fixture.data.join("litellm-prices.json").is_file());
    assert!(
        !host.refresh_prices_with(&fetcher, url),
        "not due within a day"
    );
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1);

    let snapshot = fixture.snapshot(&host);
    host.set_preferences(&json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "expected_revision": snapshot["preferences"]["revision"],
        "update_check": false,
    }))
    .expect("turn off");
    clock.advance(2 * 86_400);
    assert!(!host.refresh_prices_with(&fetcher, url), "checks are off");
    assert_eq!(fetcher.calls.load(Ordering::SeqCst), 1, "no request at all");
}

struct ReleaseFixture {
    calls: AtomicUsize,
}

impl agendar_core::update::Fetcher for ReleaseFixture {
    fn fetch(
        &self,
        _url: &str,
        _etag: Option<&str>,
    ) -> agendar_core::Result<agendar_core::update::Fetched> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(agendar_core::update::Fetched::Body {
            bytes: include_bytes!(
                "../../../crates/agendar-core/tests/fixtures/github-release-latest.json"
            )
            .to_vec(),
            etag: Some("\"e1\"".to_owned()),
        })
    }
}

#[test]
fn the_snapshot_carries_the_cached_update_status_and_the_switch_stops_requests() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let before = fixture.snapshot(&host);
    assert_eq!(before["update"]["enabled"], true);
    assert_eq!(before["update"]["latest"], Value::Null);
    assert_eq!(before["update"]["current"], env!("CARGO_PKG_VERSION"));
    assert_eq!(before["preferences"]["update_check"], true);

    let fetcher = ReleaseFixture {
        calls: AtomicUsize::new(0),
    };
    let checked = host
        .check_updates_with(&fetcher, agendar_core::update::LATEST_RELEASE_URL)
        .expect("check");
    assert_eq!(checked["update"]["latest"], "0.2.0");
    {
        let events = ui.updates.lock().expect("updates");
        assert_eq!(events.len(), 2, "start and finish");
        assert_eq!(events[0]["v"], 1);
        assert_eq!(events[0]["phase"], "started");
        assert_eq!(events[0]["update"]["checking"], true);
        assert_eq!(events[0]["update"]["latest"], Value::Null);
        assert_eq!(events[1]["phase"], "finished");
        assert_eq!(events[1]["update"]["checking"], false);
        assert_eq!(events[1]["update"]["latest"], "0.2.0");
    }
    assert_eq!(
        checked["update"]["checked_at"], "2026-01-01T00:00:00.000Z",
        "the host clock stamps the check"
    );
    let after = fixture.snapshot(&host);
    assert_eq!(after["update"]["latest"], "0.2.0");
    assert_eq!(after["update"]["channel"], "dev");
    assert_eq!(after["update"]["available"], false);
    assert!(fixture.data.join("update-check.json").is_file());

    let off = host
        .set_preferences(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "expected_revision": after["preferences"]["revision"],
            "update_check": false,
        }))
        .expect("turn off");
    assert_eq!(off["preferences"]["update_check"], false);
    assert_ne!(
        off["preferences"]["revision"], after["preferences"]["revision"],
        "the switch changes the revision"
    );
    let refused = host
        .check_updates_with(&fetcher, agendar_core::update::LATEST_RELEASE_URL)
        .expect_err("checks are off");
    assert_eq!(refused.code, "E_POLICY");
    host.background_update_check();
    assert_eq!(
        fetcher.calls.load(Ordering::SeqCst),
        1,
        "no request while off"
    );
    assert!(!Preferences::load(&fixture.data).expect("load").update_check);
    assert_eq!(fixture.snapshot(&host)["update"]["enabled"], false);
}

struct IngestHolder {
    path: PathBuf,
    held: Arc<Mutex<Option<std::fs::File>>>,
}

impl IngestHolder {
    fn new(fixture: &Scratch) -> Self {
        let vault = agendar_core::vault::Vault::open(&fixture.vault).expect("vault");
        let path = agendar_core::runtime::LocalPaths::new(&fixture.data)
            .expect("local paths")
            .ensure_layout(vault.root(), vault.id())
            .expect("layout")
            .locks
            .join("ingest.lock");
        Self {
            path,
            held: Arc::new(Mutex::new(None)),
        }
    }

    fn hold(&self) {
        let mut slot = self.held.lock().expect("holder");
        if slot.is_none() {
            *slot =
                Some(agendar_core::runtime::acquire_lock(&self.path).expect("take ingest lock"));
        }
    }

    fn arm(&self, host: &Host) {
        let path = self.path.clone();
        let held = Arc::clone(&self.held);
        host.set_after_append(Some(Arc::new(move || {
            let mut slot = held.lock().expect("holder");
            if slot.is_none() {
                *slot = Some(agendar_core::runtime::acquire_lock(&path).expect("take ingest lock"));
            }
        })));
    }

    fn holding(&self) -> bool {
        self.held.lock().expect("holder").is_some()
    }

    fn release(&self) {
        self.held.lock().expect("holder").take();
    }
}

fn downstream_delivery() -> (Scratch, EventId) {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let board = delivery_board(&fixture);
    board
        .service
        .declare_feature(
            &fixture.project,
            &board.session,
            NodePath::parse("core/after").expect("node"),
            agendar_core::model::PlanFeature {
                agent: None,
                title: Some("Feature core/after".to_owned()),
                depends_on: Some(vec![board.node.clone()]),
                slice: Some("core/after".to_owned()),
                demo_kind: Some(agendar_core::model::DemoKind::CliTranscript),
                milestone: None,
                deadline: None,
                priority: None,
                paused: None,
                handoff: None,
                ..Default::default()
            },
            None,
        )
        .expect("declare downstream feature");
    let delivered = board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            deliver_body("Wake delivery", None, None),
            None,
        )
        .expect("deliver");
    let evidence = publish(&fixture, BlobExt::Txt, b"agent evidence\n");
    board
        .service
        .progress_finished(
            &fixture.project,
            &board.session,
            &board.node,
            Some(&board.attempt),
            agendar_core::model::WorkStatus::Done,
            vec![CriterionResult {
                criterion: agendar_core::model::CriterionId::parse("continues").expect("criterion"),
                status: agendar_core::model::CheckResult::Passed,
                claim: Claim::AgentSays,
                evidence: Some(evidence),
                observation: None,
            }],
            None,
            None,
        )
        .expect("finish core/wake");
    let delivery_id =
        EventId::parse(delivered["event_id"].as_str().expect("delivery")).expect("id");
    (fixture, delivery_id)
}

#[test]
fn a_publisher_waiting_behind_a_successful_tick_does_not_publish_again() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    fixture
        .answer(
            &host,
            prepared["token"].as_str().expect("token"),
            prepared["label"].as_str().expect("label"),
        )
        .expect("answer leaves a write due");
    let published_before = ui.changed.lock().expect("changed").len();

    let (tick_entered_tx, tick_entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let tick_entered_tx = Mutex::new(Some(tick_entered_tx));
    let release_rx = Mutex::new(Some(release_rx));
    host.set_before_tick(Some(Arc::new(move || {
        if let Some(tx) = tick_entered_tx.lock().expect("entered").take() {
            tx.send(()).expect("entered notification");
        }
        if let Some(rx) = release_rx.lock().expect("release").take() {
            rx.recv().expect("release watcher");
        }
    })));
    let watcher = {
        let host = Arc::clone(&host);
        std::thread::spawn(move || host.watch_tick("sync"))
    };
    tick_entered_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("watcher owns the gate");

    let (publisher_entered_tx, publisher_entered_rx) = std::sync::mpsc::channel();
    let publisher_entered_tx = Mutex::new(Some(publisher_entered_tx));
    host.set_before_publish(Some(Arc::new(move || {
        if let Some(tx) = publisher_entered_tx.lock().expect("publisher").take() {
            tx.send(()).expect("publisher notification");
        }
    })));
    let publisher = {
        let host = Arc::clone(&host);
        std::thread::spawn(move || host.publish_pending())
    };
    publisher_entered_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("publisher saw the due write");
    release_tx.send(()).expect("release watcher");
    watcher.join().expect("watcher joins");
    assert!(publisher.join().expect("publisher joins"));
    host.set_before_publish(None);
    host.set_before_tick(None);

    assert_eq!(
        ui.changed.lock().expect("changed").len(),
        published_before + 1,
        "the successful watcher already published the durable write"
    );
    assert!(host.publish_pending(), "nothing remains due");
}

#[test]
fn unchanged_ui_reads_and_ticks_do_not_need_the_ingest_lock() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(Arc::clone(&clock));
    let before = fixture.snapshot(&host);
    let generation = before["generation"].as_u64().expect("generation");
    let holder = IngestHolder::new(&fixture);
    holder.hold();
    clock.advance(60);

    let after = fixture.snapshot(&host);
    assert_eq!(after["generation"].as_u64(), Some(generation));
    host.get_project(&json!({"project": "demo"}))
        .expect("project read uses the unchanged committed read");
    host.search(&json!({"text": "answers"}))
        .expect("search uses the unchanged committed read");
    let published_before = ui.changed.lock().expect("changed").len();
    let unblocks_before = ui.unblock.lock().expect("unblock").len();
    host.watch_tick("sync");

    let changed = ui.changed.lock().expect("changed");
    assert_eq!(changed.len(), published_before + 1);
    let tick = changed.last().expect("unchanged publication");
    assert_eq!(tick["generation"].as_u64(), Some(generation));
    assert_eq!(tick["as_of"], "2026-01-01T00:01:00.000Z");
    assert_eq!(tick["pulses"], json!([]));
    assert_eq!(tick["batch"], "sync");
    assert_eq!(ui.unblock.lock().expect("unblock").len(), unblocks_before);
    holder.release();
}

#[test]
fn an_accept_uses_the_committed_projection_while_the_index_is_busy() {
    let (fixture, delivery_id) = downstream_delivery();
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let revision = delivery_value(&project, &delivery_id)["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    fixture.snapshot(&host);
    let before = host.event_lines().len();

    let holder = IngestHolder::new(&fixture);
    holder.hold();
    let started = std::time::Instant::now();
    let accepted = host
        .review_delivery(&json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "delivery_id": delivery_id,
            "expected_delivery_revision": revision,
            "verdict": "accept",
        }))
        .expect("the unchanged committed projection admits the review");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "a busy index must not spend the normal five-second wait first"
    );
    assert_eq!(accepted["released"], json!(["core/after"]));
    assert_eq!(host.event_lines().len(), before + 1);
    holder.release();
}

#[test]
fn a_busy_index_never_uses_a_cached_projection_after_the_vault_changes() {
    let (fixture, delivery_id) = downstream_delivery();
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let revision = delivery_value(&project, &delivery_id)["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    fixture.snapshot(&host);

    fixture
        .service()
        .review_delivery(
            &fixture.project,
            &NodePath::parse("core/wake").expect("node"),
            &delivery_id,
            agendar_core::model::ReviewVerdict::Accept,
            None,
            None,
            Vec::new(),
            Vec::new(),
        )
        .expect("foreign review");
    let before = host.event_lines().len();
    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "delivery_id": delivery_id,
        "expected_delivery_revision": revision,
        "verdict": "accept",
    });

    let holder = IngestHolder::new(&fixture);
    holder.hold();
    let error = host
        .review_delivery(&request)
        .expect_err("a changed Vault is not the cached read");
    assert_eq!(error.code, "E_BUSY");
    assert_eq!(host.event_lines().len(), before, "no stale write");
    holder.release();

    let error = host
        .review_delivery(&request)
        .expect_err("the refreshed frontier is stale");
    assert_eq!(error.code, "E_STALE_ANSWER");
    assert_eq!(host.event_lines().len(), before, "still no stale write");
}

#[test]
fn an_accept_replies_at_once_while_another_process_holds_the_index_lock() {
    let (fixture, delivery_id) = downstream_delivery();
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let revision = delivery_value(&project, &delivery_id)["revision"]
        .as_str()
        .expect("revision")
        .to_owned();
    fixture.snapshot(&host);
    let before = host.event_lines().len();
    let published_before = ui.changed.lock().expect("changed").len();

    let holder = IngestHolder::new(&fixture);
    holder.arm(&host);
    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "delivery_id": delivery_id,
        "expected_delivery_revision": revision,
        "verdict": "accept",
    });
    let started = std::time::Instant::now();
    let accepted = host.review_delivery(&request).expect("accept replies");
    let took = started.elapsed();
    eprintln!("review_delivery with the ingest lock held: {took:?}");
    assert!(holder.holding(), "the lock was held during the reply");
    assert!(
        took < std::time::Duration::from_secs(1),
        "the reply never waits for the index: {took:?}"
    );
    let event_id = accepted["event_id"].as_str().expect("event id").to_owned();
    assert_eq!(
        accepted["released"],
        json!(["core/after"]),
        "the reply carries the downstream feature the accept releases"
    );
    assert_eq!(host.event_lines().len(), before + 1);

    assert!(!host.publish_pending(), "the refresh cannot get the lock");
    assert_eq!(ui.changed.lock().expect("changed").len(), published_before);

    let started = std::time::Instant::now();
    let retried = host.review_delivery(&request).expect("retry");
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
    assert_eq!(retried["event_id"], event_id);
    assert_eq!(retried, accepted);
    assert_eq!(host.event_lines().len(), before + 1, "no second review");

    holder.release();
    assert!(host.publish_pending(), "the refresh converges");
    assert_eq!(
        ui.changed.lock().expect("changed").len(),
        published_before + 1
    );
    let snapshot = fixture.snapshot(&host);
    assert!(
        snapshot["needs"]
            .as_array()
            .expect("needs")
            .iter()
            .all(|need| need["source"].as_str() != Some(delivery_id.as_str())),
        "the accepted delivery left the review queue"
    );
    assert_eq!(
        snapshot["state"]["projects"]["demo"]["deliveries"][delivery_id.as_str()]["review"],
        "accepted"
    );
    assert!(host.publish_pending(), "nothing is left due");
}

#[test]
fn an_answer_replies_at_once_while_another_process_holds_the_index_lock() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    let token = prepared["token"].as_str().expect("token").to_owned();
    let label = prepared["label"].as_str().expect("label").to_owned();

    let holder = IngestHolder::new(&fixture);
    holder.arm(&host);
    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "token": token,
        "echo_label": label,
    });
    let started = std::time::Instant::now();
    let answered = host
        .answer_decision("main", &request)
        .expect("answer replies");
    let took = started.elapsed();
    eprintln!("answer_decision with the ingest lock held: {took:?}");
    assert!(holder.holding(), "the lock was held during the reply");
    assert!(
        took < std::time::Duration::from_secs(1),
        "the reply never waits for the index: {took:?}"
    );
    let event_id = answered["event_id"].as_str().expect("event id").to_owned();
    assert_eq!(answered["receipt"]["id"], event_id);
    assert_eq!(answered["receipt"]["ask"], ask.as_str());
    assert_eq!(answered["receipt"]["chose"]["label"], label);
    assert_eq!(answered["released"], json!(["core/wake"]));
    assert_eq!(fixture.answer_count(&host), 1);

    assert!(!host.publish_pending(), "the refresh cannot get the lock");
    assert!(ui.unblock.lock().expect("unblock").is_empty());

    let retried = host.answer_decision("main", &request).expect("retry");
    assert_eq!(retried, answered, "the same answer, not a second one");
    assert_eq!(fixture.answer_count(&host), 1);

    holder.release();
    assert!(host.publish_pending(), "the refresh converges");
    let unblocks = ui.unblock.lock().expect("unblock").clone();
    assert_eq!(unblocks.len(), 1);
    assert_eq!(unblocks[0]["phase"], "answered");
    assert_eq!(unblocks[0]["answer_id"], event_id);
    assert_eq!(unblocks[0]["released"], answered["released"]);
    let after = fixture.snapshot(&host);
    assert_eq!(
        fixture.decision(&after, &ask)["effective_receipt"],
        event_id.as_str()
    );
}

#[test]
fn a_stray_vault_file_degrades_local_health_and_is_named() {
    let fixture = scratch(vec![]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(snapshot["local"]["health"], "healthy");
    let vault = agendar_core::vault::Vault::open(&fixture.vault).expect("vault");
    assert_eq!(snapshot["local"]["vault_id"], vault.id().as_str());
    assert_eq!(snapshot["local"]["diagnostics"], json!([]));

    let host_dir = std::fs::read_dir(fixture.vault.join("projects/demo"))
        .expect("project folder")
        .map(|entry| entry.expect("entry").path())
        .find(|path| path.is_dir())
        .expect("host folder");
    std::fs::write(host_dir.join("operator (1).jsonl"), b"{}\n").expect("stray file");
    let snapshot = fixture.snapshot(&host);
    assert_eq!(snapshot["local"]["health"], "degraded");
    let diagnostics = snapshot["local"]["diagnostics"]
        .as_array()
        .expect("diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["code"], "source_stray");
    assert_eq!(diagnostics[0]["retryable"], false);
    assert!(
        diagnostics[0]["path"]
            .as_str()
            .expect("path")
            .ends_with("/operator (1).jsonl")
    );
}

#[test]
fn storage_usage_is_the_prune_listing_without_the_file_list() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let transcript = publish(&fixture, BlobExt::Txt, b"transcript\n");
    let evidence = publish(&fixture, BlobExt::Txt, b"aggregate: passed\n");
    publish(&fixture, BlobExt::Txt, b"not attached to anything\n");
    let board = delivery_board(&fixture);
    board
        .service
        .deliver(
            &fixture.project,
            &board.session,
            &board.node,
            &board.attempt,
            Some(&board.receipt),
            None,
            deliver_body("Usage", Some(evidence), Some(transcript)),
            None,
        )
        .expect("deliver");

    let clock = ManualClock::new();
    let (host, _ui, _sink) = fixture.host(Arc::clone(&clock));
    let before = host.event_lines();
    let usage = host.get_storage_usage().expect("usage");
    assert_eq!(host.event_lines(), before, "a read writes no event");

    let fresh = board
        .service
        .refresh(
            UtcTime::parse(usage["evaluated_at"].as_str().expect("evaluated_at")).expect("time"),
            false,
        )
        .expect("refresh");
    let mut listing = json!(board.service.storage_usage(&fresh, None).expect("listing"));
    let project = &mut listing["projects"][0];
    assert_eq!(project["blobs"].as_array().expect("blobs").len(), 3);
    project.as_object_mut().expect("project").remove("blobs");
    assert_eq!(usage, listing);

    let project = &usage["projects"][0];
    assert_eq!(project["project"], "demo");
    assert_eq!(
        project["attachments"],
        json!({"count": 3, "bytes": 54, "local_bytes": 54})
    );
    assert_eq!(
        project["unreferenced"],
        json!({"count": 1, "bytes": 25, "local_bytes": 25})
    );
    assert_eq!(project["reclaimable"]["bytes"], 0);
    assert!(project.get("blobs").is_none());
}

struct FakeUploads {
    flag: Mutex<agendar_app::uploads::UploadFlag>,
    asked: Mutex<Vec<PathBuf>>,
}

impl FakeUploads {
    fn new(flag: agendar_app::uploads::UploadFlag) -> Arc<Self> {
        Arc::new(Self {
            flag: Mutex::new(flag),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn set(&self, flag: agendar_app::uploads::UploadFlag) {
        *self.flag.lock().expect("flag") = flag;
    }

    fn asked(&self) -> Vec<PathBuf> {
        self.asked.lock().expect("asked").clone()
    }
}

impl agendar_app::uploads::UploadReader for FakeUploads {
    fn supported(&self) -> bool {
        true
    }

    fn read(&self, file: &std::path::Path) -> agendar_app::uploads::UploadFlag {
        self.asked.lock().expect("asked").push(file.to_path_buf());
        *self.flag.lock().expect("flag")
    }
}

#[test]
fn an_answer_on_this_computer_is_marked_until_the_folder_says_it_is_uploaded() {
    use agendar_app::uploads::UploadFlag;
    use std::time::{Duration, Instant};

    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(clock.clone());
    let reader = FakeUploads::new(UploadFlag::Uploaded);
    host.set_upload_reader(reader.clone());
    let files = Arc::new(CountedFiles::default());
    host.set_upload_files(files.clone());
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);

    host.uploads_tick_at(at(0));
    host.uploads_tick_at(at(2));
    let launch_reads = reader.asked().len();
    assert!(launch_reads > 0);
    host.uploads_tick_at(at(60));
    assert_eq!(reader.asked().len(), launch_reads, "nothing waits: no read");
    assert!(ui.uploads.lock().expect("uploads").is_empty());
    let snapshot = fixture.snapshot(&host);
    assert!(snapshot["local"].get("upload").is_none());

    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);
    fixture
        .answer(
            &host,
            prepared["token"].as_str().expect("token"),
            prepared["label"].as_str().expect("label"),
        )
        .expect("answer");
    reader.set(UploadFlag::Waiting);
    assert_eq!(files.calls(), (1, 0, 0));
    host.uploads_tick_at(at(70));
    assert_eq!(files.calls(), (2, 0, 0));
    assert!(ui.uploads.lock().expect("uploads").is_empty());
    assert!(fixture.snapshot(&host)["local"].get("upload").is_none());
    let asked_once = reader.asked().len();
    clock.advance(16);
    host.uploads_tick_at(at(71));
    assert_eq!(reader.asked().len(), asked_once, "time alone, no read");
    {
        let events = ui.uploads.lock().expect("uploads");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["v"], 1);
        assert_eq!(events[0]["upload"]["state"], "waiting");
    }
    let local = fixture.snapshot(&host)["local"].clone();
    assert_eq!(local["upload"]["state"], "waiting");
    assert!(local["upload"]["since"].is_string());
    let own = host
        .current_vault_root()
        .expect("vault root")
        .join("projects/demo")
        .join(local["host"].as_str().expect("host"));
    let asked = reader.asked();
    assert_eq!(asked.len(), launch_reads + 1);
    assert_eq!(asked.last(), Some(&own.join("operator.jsonl")));
    assert!(asked.iter().all(|path| path.starts_with(&own)));

    clock.advance(130);
    host.uploads_tick_at(at(200));
    assert_eq!(
        ui.uploads.lock().expect("uploads").last().expect("event")["upload"]["state"],
        "late"
    );
    assert_eq!(fixture.snapshot(&host)["local"]["upload"]["state"], "late");

    reader.set(UploadFlag::Uploaded);
    host.uploads_tick_at(at(230));
    assert_eq!(
        ui.uploads.lock().expect("uploads").last().expect("event")["upload"],
        Value::Null
    );
    assert!(fixture.snapshot(&host)["local"].get("upload").is_none());
    let reads = reader.asked().len();
    host.uploads_tick_at(at(900));
    assert_eq!(reader.asked().len(), reads);
}

#[test]
fn a_vault_outside_icloud_shows_no_upload_line() {
    use agendar_app::uploads::{NoReader, UploadFlag};

    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, ui, _sink) = fixture.host(ManualClock::new());
    let reader = FakeUploads::new(UploadFlag::Unknown);
    host.set_upload_reader(reader.clone());
    let start = std::time::Instant::now();
    host.uploads_tick_at(start);
    host.uploads_tick_at(start + std::time::Duration::from_secs(600));
    assert!(ui.uploads.lock().expect("uploads").is_empty());
    assert!(fixture.snapshot(&host)["local"].get("upload").is_none());
    let reads = reader.asked().len();
    host.uploads_tick_at(start + std::time::Duration::from_secs(1200));
    assert_eq!(
        reader.asked().len(),
        reads,
        "unknown files are not asked again"
    );

    host.set_upload_reader(Arc::new(NoReader));
    assert!(!host.uploads_supported());
    host.uploads_tick_at(start + std::time::Duration::from_secs(1300));
    assert!(ui.uploads.lock().expect("uploads").is_empty());
}

#[derive(Default)]
struct CountedFiles {
    all: Mutex<usize>,
    project: Mutex<usize>,
    one: Mutex<Vec<PathBuf>>,
}

impl CountedFiles {
    fn calls(&self) -> (usize, usize, usize) {
        (
            *self.all.lock().expect("all"),
            *self.project.lock().expect("project"),
            self.one.lock().expect("one").len(),
        )
    }
}

impl agendar_app::uploads::OwnFiles for CountedFiles {
    fn all(
        &self,
        root: &std::path::Path,
        host: &agendar_core::model::HostId,
        wall: agendar_core::model::UtcTime,
    ) -> Vec<agendar_app::uploads::OwnFile> {
        *self.all.lock().expect("all") += 1;
        agendar_app::uploads::Disk.all(root, host, wall)
    }

    fn project(
        &self,
        root: &std::path::Path,
        project: &str,
        host: &agendar_core::model::HostId,
        wall: agendar_core::model::UtcTime,
    ) -> Vec<agendar_app::uploads::OwnFile> {
        *self.project.lock().expect("project") += 1;
        agendar_app::uploads::Disk.project(root, project, host, wall)
    }

    fn one(
        &self,
        file: &std::path::Path,
        wall: agendar_core::model::UtcTime,
    ) -> Option<agendar_app::uploads::OwnFile> {
        self.one.lock().expect("one").push(file.to_path_buf());
        agendar_app::uploads::Disk.one(file, wall)
    }
}

const ANOTHER_HOST: &str = "h-00000000000000000000000005";

fn named(paths: &[&PathBuf]) -> agendar_core::runtime::Changes {
    agendar_core::runtime::Changes {
        paths: paths.iter().map(|path| (*path).clone()).collect(),
        unclear: false,
    }
}

fn write_blob(folder: &std::path::Path, name: &str) -> PathBuf {
    let blobs = folder.join("blobs");
    std::fs::create_dir_all(&blobs).expect("blobs");
    let file = blobs.join(name);
    std::fs::write(&file, b"image").expect("blob");
    file
}

#[test]
fn an_attachment_written_here_is_marked_like_a_writer_file_and_another_hosts_never() {
    use agendar_app::uploads::UploadFlag;
    use std::time::{Duration, Instant};

    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(clock.clone());
    let reader = FakeUploads::new(UploadFlag::Uploaded);
    host.set_upload_reader(reader.clone());
    let files = Arc::new(CountedFiles::default());
    host.set_upload_files(files.clone());
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    host.uploads_tick_at(at(0));
    host.uploads_tick_at(at(2));
    assert_eq!(files.calls(), (1, 0, 0), "one listing at launch");
    let launch_reads = reader.asked().len();

    let project = host
        .current_vault_root()
        .expect("vault root")
        .join("projects/demo");
    let own = project.join(
        fixture.snapshot(&host)["local"]["host"]
            .as_str()
            .expect("host"),
    );

    let theirs = write_blob(&project.join(ANOTHER_HOST), "bb.png");
    reader.set(UploadFlag::Waiting);
    host.watch_changed(&named(&[&theirs]));
    host.uploads_tick_at(at(10));
    assert_eq!(files.calls(), (1, 0, 0));
    assert_eq!(reader.asked().len(), launch_reads);

    let mine = write_blob(&own, "aa.png");
    host.watch_changed(&named(&[&mine]));
    host.uploads_tick_at(at(20));
    assert_eq!(files.calls(), (1, 0, 1), "one stat of the named file");
    assert_eq!(reader.asked().last(), Some(&mine));
    assert!(ui.uploads.lock().expect("uploads").is_empty());
    clock.advance(16);
    host.uploads_tick_at(at(21));
    {
        let events = ui.uploads.lock().expect("uploads");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["upload"]["state"], "waiting");
    }
    assert_eq!(
        fixture.snapshot(&host)["local"]["upload"]["state"],
        "waiting"
    );

    clock.advance(130);
    host.uploads_tick_at(at(150));
    assert_eq!(
        ui.uploads.lock().expect("uploads").last().expect("event")["upload"]["state"],
        "late"
    );

    reader.set(UploadFlag::Uploaded);
    host.uploads_tick_at(at(180));
    assert_eq!(
        ui.uploads.lock().expect("uploads").last().expect("event")["upload"],
        Value::Null
    );
    assert!(reader.asked().iter().all(|path| path.starts_with(&own)));
    assert_eq!(files.calls(), (1, 0, 1));
}

#[test]
fn a_signal_about_another_host_costs_nothing_and_the_safety_listing_finds_a_missed_write() {
    use agendar_app::uploads::UploadFlag;
    use std::time::{Duration, Instant};

    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let clock = ManualClock::new();
    let (host, ui, _sink) = fixture.host(clock.clone());
    let reader = FakeUploads::new(UploadFlag::Uploaded);
    host.set_upload_reader(reader.clone());
    let files = Arc::new(CountedFiles::default());
    host.set_upload_files(files.clone());
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    host.uploads_tick_at(at(0));
    host.uploads_tick_at(at(2));
    assert_eq!(files.calls(), (1, 0, 0));
    let reads = reader.asked().len();

    let project = host
        .current_vault_root()
        .expect("vault root")
        .join("projects/demo");
    let own = project.join(
        fixture.snapshot(&host)["local"]["host"]
            .as_str()
            .expect("host"),
    );
    let other = project.join(ANOTHER_HOST);

    for second in 3..8 {
        host.watch_changed(&named(&[
            &other.join("agent.jsonl"),
            &other.join("blobs/bb.png"),
            &other,
            &project,
        ]));
        host.uploads_tick_at(at(second));
    }
    host.watch_tick("sync");
    host.watch_tick("time");
    host.uploads_tick_at(at(40));
    assert_eq!(files.calls(), (1, 0, 0), "no listing, no stat");
    assert_eq!(reader.asked().len(), reads);

    host.watch_changed(&named(&[&own]));
    host.uploads_tick_at(at(41));
    assert_eq!(files.calls(), (1, 1, 0));

    let missed = write_blob(&own, "cc.png");
    reader.set(UploadFlag::Waiting);
    host.watch_tick("time");
    host.uploads_tick_at(at(299));
    assert_eq!(files.calls(), (1, 1, 0), "not within five minutes");
    host.uploads_tick_at(at(301));
    assert_eq!(files.calls(), (1, 1, 0));
    host.watch_tick("time");
    host.uploads_tick_at(at(302));
    assert_eq!(files.calls(), (2, 1, 0), "the safety net lists once");
    assert_eq!(reader.asked().last(), Some(&missed));
    clock.advance(16);
    host.uploads_tick_at(at(303));
    assert_eq!(
        ui.uploads.lock().expect("uploads").last().expect("event")["upload"]["state"],
        "waiting"
    );
    host.watch_tick("time");
    host.uploads_tick_at(at(600));
    assert_eq!(files.calls(), (2, 1, 0));
}

const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUg==";

#[test]
fn mail_files_are_message_scoped_and_cannot_launch_programs() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let post = |name: &str| {
        host.mail_post(&json!({
            "project": "demo", "body": "", "files": [{"name": name, "data_base64": "AP8="}]
        }))
    };
    assert!(post("../escape").is_err());
    let posted = post("example.CMD").expect("store, not execute");
    let blob = &posted["artifacts"][0]["blob"];
    assert_eq!(blob["ext"], "bin");
    let mut request = json!({"project": "demo", "message_id": posted["message_id"], "blob": blob, "name": "example.CMD", "action": "open"});
    assert!(
        host.mail_file(&request)
            .unwrap_err()
            .message
            .contains("program")
    );
    for name in ["drawing.svg", "page.XHTML", "saved.mhtml", "data.xml"] {
        let posted = post(name).expect("store, not open");
        let open = json!({"project": "demo", "message_id": posted["message_id"], "blob": posted["artifacts"][0]["blob"], "name": name, "action": "open"});
        assert!(
            host.mail_file(&open)
                .unwrap_err()
                .message
                .contains("file manager"),
            "{name} would open with its scripts"
        );
    }
    request["name"] = json!("other.xlsx");
    assert!(
        host.mail_file(&request)
            .unwrap_err()
            .message
            .contains("not found")
    );
    request["message_id"] = json!("absent");
    request["action"] = json!("reveal");
    assert!(host.mail_file(&request).is_err());
}

#[test]
fn the_owner_writes_mail_with_images_and_retries_replay() {
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        false,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());

    let refused = host
        .mail_post(&json!({
            "project": "demo",
            "body": "Bigger",
            "images": [{"data_base64": PNG_BASE64, "ext": "jpg"}],
        }))
        .expect_err("png bytes are not a jpg");
    assert_eq!(refused.code, "E_VALIDATION");
    assert_eq!(refused.field.as_deref(), Some("/images/0/data_base64"));
    let refused = host
        .mail_post(&json!({"project": "demo", "body": ""}))
        .expect_err("empty");
    assert_eq!(refused.code, "E_VALIDATION");

    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "subject": "Logo",
        "node": "core/wake",
        "body": "Make the circled part bigger",
        "images": [{"data_base64": format!("data:image/png;base64,{PNG_BASE64}"), "ext": "png", "caption": "here"}],
    });
    let posted = host.mail_post(&request).expect("post");
    assert_eq!(host.mail_post(&request).expect("replay"), posted);
    let mut changed = request.clone();
    changed["body"] = json!("Other");
    assert_eq!(
        host.mail_post(&changed).expect_err("conflict").code,
        "E_REQUEST_CONFLICT"
    );
    let thread = posted["thread_id"].as_str().expect("thread").to_owned();
    assert_eq!(posted["message_id"], thread.as_str());
    let blob = posted["attachments"][0]["blob"].clone();
    assert_eq!(blob["ext"], "png");
    assert_eq!(posted["attachments"][0]["caption"], "here");
    let lines = host.event_lines();
    let event = lines
        .iter()
        .find(|line| line.contains("\"kind\":\"mail.posted\""))
        .expect("written");
    assert!(
        event.contains("/operator\""),
        "the human writes as the operator"
    );

    let media = host
        .read_report(&json!({"project": "demo", "blob": blob}))
        .expect("media");
    assert_eq!(media["mime"], "image/png");

    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert_eq!(project["project"]["summary"]["mail_open"], 1);
    assert_eq!(project["project"]["summary"]["mail_unacked"], 1);
    let shown = &project["project"]["mail"][thread.as_str()];
    assert_eq!(shown["subject"], "Logo");
    assert_eq!(shown["needs_agent_ack"], true);

    let edited = host
        .mail_edit(&json!({
            "project": "demo",
            "thread_id": thread,
            "message_id": thread,
            "body": "Make it bigger, and blue",
            "keep_attachments": [blob],
            "new_images": [{"data_base64": PNG_BASE64, "ext": "png"}],
        }))
        .expect("edit");
    assert_eq!(edited["attachments"].as_array().expect("images").len(), 2);
    assert_eq!(
        edited["attachments"][0]["caption"], "here",
        "kept as it was"
    );
    let refused = host
        .mail_edit(&json!({
            "project": "demo",
            "thread_id": thread,
            "message_id": thread,
            "body": "x",
            "keep_attachments": [{"host": blob["host"], "sha256": "ab".repeat(32), "ext": "png", "bytes": 3}],
        }))
        .expect_err("not its image");
    assert_eq!(refused.field.as_deref(), Some("/keep_attachments/0"));

    host.mail_react(&json!({
        "project": "demo", "thread_id": thread, "message_id": thread, "emoji": "👀",
    }))
    .expect("react");
    let resolved = host
        .mail_set_status(&json!({"project": "demo", "thread_id": thread, "status": "resolved"}))
        .expect("resolve");
    assert_eq!(resolved["status"], "resolved");
    assert_eq!(
        host.mail_set_status(&json!({"project": "demo", "thread_id": thread, "status": "done"}))
            .expect_err("status")
            .field
            .as_deref(),
        Some("/status")
    );
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let shown = &project["project"]["mail"][thread.as_str()];
    assert_eq!(shown["status"], "resolved");
    assert_eq!(shown["messages"][0]["body"], "Make it bigger, and blue");
    assert_eq!(shown["messages"][0]["reactions"][0]["emoji"], "👀");
    assert!(project["project"]["summary"].get("mail_open").is_none());
}

#[test]
fn the_owner_marks_a_thread_read_once_and_a_new_reply_revives_it() {
    let fixture = scratch(Vec::new());
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let posted = host
        .mail_post(&json!({"project": "demo", "subject": "CI", "body": "Why is CI red?"}))
        .expect("post");
    let thread = posted["thread_id"].as_str().expect("thread").to_owned();
    let thread_id = EventId::parse(&thread).expect("thread id");

    let service = fixture.service();
    let (pid, process_start) =
        agendar_core::runtime::sessions::process_identity(std::process::id())
            .map(|start| (std::process::id(), start))
            .expect("test process identity");
    let session = register_session(
        &service,
        SessionRegistration {
            project: fixture.project.clone(),
            harness: Harness::Generic,
            harness_session_id: "mail-reader".to_owned(),
            pid,
            process_start,
            repo_root: fixture._root.path().join("repo"),
            terminal_id: None,
        },
    )
    .expect("register session");
    let reply = |text: &str| {
        service
            .mail_reply_agent(
                &fixture.project,
                &session,
                &thread_id,
                text.to_owned(),
                Vec::new(),
                Vec::new(),
                false,
                None,
            )
            .expect("agent reply")["message_id"]
            .as_str()
            .expect("message id")
            .to_owned()
    };
    let read_lines = || {
        host.event_lines()
            .iter()
            .filter(|line| line.contains("\"kind\":\"mail.read\""))
            .count()
    };
    let shown = || {
        let project = host
            .get_project(&json!({"project": "demo"}))
            .expect("project");
        (
            project["project"]["mail"][thread.as_str()].clone(),
            project["project"]["summary"].clone(),
        )
    };

    let answer = reply("A flaky test; rerunning");
    let (before, summary) = shown();
    assert_eq!(before["needs_human_read"], true);
    assert_eq!(before["first_unread_message_id"], answer.as_str());
    assert_eq!(summary["mail_unread_replies"], 1);

    let marked = host
        .mail_mark_read(&json!({"project": "demo", "thread_id": thread}))
        .expect("mark read");
    assert_eq!(marked["already"], false);
    assert!(marked["event_id"].is_string());
    let (after, summary) = shown();
    assert_eq!(after["needs_human_read"], false);
    assert!(after.get("first_unread_message_id").is_none());
    assert_eq!(after["human_read_up_to"], answer.as_str());
    assert_eq!(after["status"], "open", "read is not resolved");
    assert_eq!(after["updated_at"], before["updated_at"]);
    assert_eq!(summary["mail_open"], 1);
    assert!(summary.get("mail_unread_replies").is_none());
    let line = host
        .event_lines()
        .into_iter()
        .find(|line| line.contains("\"kind\":\"mail.read\""))
        .expect("written");
    assert!(
        line.contains("/operator\""),
        "the human writes as the operator"
    );

    let again = host
        .mail_mark_read(&json!({"project": "demo", "thread_id": thread, "read_up_to": answer}))
        .expect("again");
    assert_eq!(again, json!({"event_id": null, "already": true}));
    assert_eq!(read_lines(), 1, "an already-read thread writes nothing");

    let next = reply("Rerun is green");
    let (revived, _) = shown();
    assert_eq!(revived["needs_human_read"], true);
    assert_eq!(revived["first_unread_message_id"], next.as_str());
    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "thread_id": thread,
        "read_up_to": next,
    });
    let marked = host.mail_mark_read(&request).expect("read the new reply");
    assert_eq!(marked["already"], false);
    assert_eq!(host.mail_mark_read(&request).expect("replay"), marked);
    assert_eq!(read_lines(), 2);
    assert_eq!(shown().0["needs_human_read"], false);

    let refused = host
        .mail_mark_read(&json!({"project": "demo", "thread_id": thread, "read_up_to": "nope"}))
        .expect_err("not an id");
    assert_eq!(refused.field.as_deref(), Some("/read_up_to"));
    let missing = host
        .mail_mark_read(
            &json!({"project": "demo", "thread_id": ulid::Ulid::generate().to_string()}),
        )
        .expect_err("no such thread");
    assert_eq!(missing.code, "E_NOT_FOUND");
}

#[test]
fn the_owner_tags_threads_and_merges_tags_writing_only_real_changes() {
    let fixture = scratch(Vec::new());
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let post = |body: &str| {
        host.mail_post(&json!({"project": "demo", "body": body}))
            .expect("post")["thread_id"]
            .as_str()
            .expect("thread")
            .to_owned()
    };
    let first = post("Ship the build");
    let second = post("Fix the iOS layout");
    let appends = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&appends);
    host.set_after_append(Some(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    })));
    let lines = |kind: &str| {
        let needle = format!("\"kind\":\"{kind}\"");
        host.event_lines()
            .iter()
            .filter(|line| line.contains(&needle))
            .count()
    };

    let refused = host
        .mail_set_tags(&json!({"project": "demo", "thread_id": first}))
        .expect_err("no tags");
    assert_eq!(refused.code, "E_VALIDATION");
    assert_eq!(refused.field.as_deref(), Some("/tags"));
    let refused = host
        .mail_set_tags(&json!({"project": "demo", "thread_id": first, "tags": [7]}))
        .expect_err("not a string");
    assert_eq!(refused.field.as_deref(), Some("/tags/0"));
    let refused = host
        .mail_set_tags(&json!({"project": "demo", "thread_id": "nope", "tags": []}))
        .expect_err("not an id");
    assert_eq!(refused.field.as_deref(), Some("/thread_id"));
    let refused = host
        .mail_set_tags(&json!({"project": "demo", "thread_id": first, "tags": ["!!!"]}))
        .expect_err("not a tag");
    assert_eq!(refused.code, "E_VALIDATION");
    assert_eq!(appends.load(Ordering::SeqCst), 0);

    let tagged = host
        .mail_set_tags(&json!({"project": "demo", "thread_id": first, "tags": ["#Build", "iOS"]}))
        .expect("tag");
    assert_eq!(tagged["already"], false);
    assert!(tagged["event_id"].is_string());
    assert_eq!(appends.load(Ordering::SeqCst), 1);
    let line = host
        .event_lines()
        .into_iter()
        .find(|line| line.contains("\"kind\":\"mail.tagged\""))
        .expect("written");
    assert!(
        line.contains("/operator\""),
        "the human writes as the operator"
    );

    let again = host
        .mail_set_tags(&json!({"project": "demo", "thread_id": first, "tags": ["build", "ios"]}))
        .expect("same set");
    assert_eq!(again, json!({"event_id": null, "already": true}));
    assert_eq!(appends.load(Ordering::SeqCst), 1, "nothing appended");
    assert_eq!(lines("mail.tagged"), 1);

    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "thread_id": second,
        "tags": ["ios"],
    });
    let written = host.mail_set_tags(&request).expect("tag second");
    assert_eq!(written["already"], false);
    assert_eq!(host.mail_set_tags(&request).expect("replay"), written);
    assert_eq!(lines("mail.tagged"), 2);

    let snapshot = host.get_snapshot().expect("snapshot");
    let project = &snapshot["state"]["projects"]["demo"];
    assert_eq!(
        project["mail"][first.as_str()]["tags"],
        json!(["build", "ios"])
    );
    assert_eq!(project["mail"][first.as_str()]["tags_by"], "human");
    assert_eq!(project["mail_tags"][0]["tag"], "ios");
    assert_eq!(project["mail_tags"][0]["threads"], 2);
    assert_eq!(project["mail_tags"][0]["open_threads"], 2);
    assert_eq!(project["mail_tags"][1]["tag"], "build");
    assert_eq!(project["mail_tags"][1]["threads"], 1);

    let refused = host
        .mail_merge_tags(&json!({"project": "demo", "from": "build", "to": "ios"}))
        .expect_err("from is a list");
    assert_eq!(refused.field.as_deref(), Some("/from"));
    let refused = host
        .mail_merge_tags(&json!({"project": "demo", "from": ["build"]}))
        .expect_err("no target");
    assert_eq!(refused.field.as_deref(), Some("/to"));
    host.mail_merge_tags(&json!({"project": "demo", "from": ["ios"], "to": "build"}))
        .expect("ios reads as build");
    let refused = host
        .mail_merge_tags(&json!({"project": "demo", "from": ["build"], "to": "ios"}))
        .expect_err("a cycle");
    assert_eq!(refused.code, "E_USAGE");
    assert_eq!(refused.field.as_deref(), Some("/to"));
    let undone = host
        .mail_merge_tags(&json!({"project": "demo", "from": ["ios"], "to": "ios"}))
        .expect("undo");
    assert_eq!(undone["already"], false);
    let before = appends.load(Ordering::SeqCst);
    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "from": ["build"],
        "to": "ios",
    });
    let merged = host.mail_merge_tags(&request).expect("merge");
    assert_eq!(merged["already"], false);
    assert_eq!(merged["to"], "ios");
    assert!(merged["event_id"].is_string());
    assert_eq!(host.mail_merge_tags(&request).expect("replay"), merged);
    assert_eq!(appends.load(Ordering::SeqCst), before + 1);
    let merges = lines("mail.tag_merged");

    let again = host
        .mail_merge_tags(&json!({"project": "demo", "from": ["build"], "to": "ios"}))
        .expect("in effect");
    assert_eq!(again["already"], true);
    assert_eq!(again["event_id"], Value::Null);
    assert_eq!(
        appends.load(Ordering::SeqCst),
        before + 1,
        "nothing appended"
    );
    assert_eq!(lines("mail.tag_merged"), merges);

    let snapshot = host.get_snapshot().expect("snapshot after merge");
    let project = &snapshot["state"]["projects"]["demo"];
    assert_eq!(project["mail"][first.as_str()]["tags"], json!(["ios"]));
    assert_eq!(project["mail_tag_aliases"]["build"], "ios");
    assert_eq!(
        project["mail_tags"],
        json!([project["mail_tags"][0].clone()])
    );
    assert_eq!(project["mail_tags"][0]["tag"], "ios");
    assert_eq!(project["mail_tags"][0]["threads"], 2);
    host.set_after_append(None);
}

#[test]
fn the_owner_arms_this_computer_and_asks_it_to_wake_an_agent() {
    let fixture = scratch(Vec::new());
    let (host, _ui, _sink) = fixture.host(ManualClock::new());

    let config = host.get_wake_config().expect("wake config");
    assert_eq!(config["exists"], false);
    assert_eq!(config["config"]["enabled"], false, "disabled by default");
    assert!(
        config["project_modes"]
            .as_object()
            .expect("modes")
            .values()
            .all(|mode| mode == "disabled"),
        "{config}"
    );
    let refused = host
        .request_wake(&json!({"project": "demo"}))
        .expect_err("no computer is armed");
    assert_eq!(refused.code, "E_CONTEXT");

    let mut wake = json!({
        "v": 1,
        "enabled": true,
        "primary_for_projects": ["demo"],
        "profiles": {
            "claude": {
                "label": "/bin/sh -c",
                "harness": "claude_code",
                "driver": "cli_headless",
                "executable": fixture._root.path().join("agendar-app-wake-test"),
                "cwd": fixture._root.path().join("repo"),
                "projects": ["demo"],
            }
        }
    });
    let refused = host
        .set_wake_config(&json!({"config": wake}))
        .expect_err("a label is a name");
    assert_eq!(refused.code, "E_VALIDATION");
    assert!(
        !host.get_wake_config().expect("config")["exists"]
            .as_bool()
            .expect("bool")
    );
    let refused = host
        .set_wake_config(&json!({"config": {"v": 1, "enabled": true, "shell": "sh"}}))
        .expect_err("unknown field");
    assert_eq!(refused.code, "E_VALIDATION");

    wake["profiles"]["claude"]["label"] = json!("Claude Code");
    let saved = host
        .set_wake_config(&json!({"config": wake}))
        .expect("save wake.json");
    assert_eq!(saved["exists"], true);
    assert_eq!(saved["config"]["enabled"], true);
    assert_eq!(saved["armed_projects"], json!(["demo"]));
    assert_eq!(saved["project_modes"]["demo"], "manual_only");
    let mut warm = wake.clone();
    warm["warm_wake_herdr"] = json!(true);
    let modes = host
        .set_wake_config(&json!({"config": warm}))
        .expect("warm");
    assert_eq!(modes["project_modes"]["demo"], "warm_only");
    let mut cold = warm.clone();
    cold["auto_wake_projects"] = json!(["demo"]);
    cold["profiles"]["claude"]["auto_wake_threads"] = json!(true);
    let modes = host
        .set_wake_config(&json!({"config": cold}))
        .expect("cold");
    assert_eq!(modes["project_modes"]["demo"], "cold_and_warm");
    assert_eq!(modes["armed_projects"], json!(["demo"]));
    cold["warm_wake_herdr"] = json!(false);
    let modes = host
        .set_wake_config(&json!({"config": cold}))
        .expect("cold only");
    assert_eq!(modes["project_modes"]["demo"], "cold_only");
    host.set_wake_config(&json!({"config": wake}))
        .expect("back to manual");

    host.wake_tick();
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let hosts = &project["project"]["wake"]["hosts"];
    assert_eq!(hosts[0]["profiles"][0]["id"], "claude");
    assert_eq!(hosts[0]["primary"], true);
    let this_host = hosts[0]["host"].as_str().expect("host").to_owned();
    let vault_text = vault_text(&fixture.vault);
    assert!(!vault_text.contains("agendar-app-wake-test"));
    assert!(!vault_text.contains("cli_headless"));

    let requested = host
        .request_wake(&json!({"project": "demo", "target_host": this_host, "profile": "claude"}))
        .expect("request");
    let request = requested["request_id"].as_str().expect("id").to_owned();
    host.wake_tick();
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    let entry = &project["project"]["wake"]["requests"][request.as_str()];
    assert_eq!(entry["status"], "skipped");
    assert_eq!(entry["detail"], "agent_live");

    let refused = host
        .request_wake(&json!({"project": "demo", "thread_id": "nope"}))
        .expect_err("thread id");
    assert_eq!(refused.field.as_deref(), Some("/thread_id"));

    wake["enabled"] = json!(false);
    host.set_wake_config(&json!({"config": wake}))
        .expect("disable");
    host.wake_tick();
    let project = host
        .get_project(&json!({"project": "demo"}))
        .expect("project");
    assert!(
        project["project"]["wake"].get("hosts").is_none(),
        "a disabled computer withdraws"
    );
}

fn vault_text(vault: &std::path::Path) -> String {
    let mut text = String::new();
    let mut pending = vec![vault.to_path_buf()];
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).expect("read dir") {
                pending.push(entry.expect("entry").path());
            }
        } else if let Ok(content) = std::fs::read_to_string(&path) {
            text.push_str(&content);
        }
    }
    text
}

#[test]
fn the_owner_annotates_a_report_and_every_entry_reads_the_same_highlights() {
    let fixture = scratch(Vec::new());
    let doc = publish(
        &fixture,
        BlobExt::Md,
        "# 结论\n\n**Siri 新架构**需 `A17 Pro` 及以上芯片。\n".as_bytes(),
    );
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let annotations = |quote: &str| {
        json!({
            "doc": doc,
            "items": [{
                "anchor": {"block": "1", "line": 3, "quote": quote, "section": ["结论"]},
                "text": "Only Pro?",
            }],
        })
    };

    let before = host.event_lines().len();
    let refused = host
        .mail_post(&json!({
            "project": "demo",
            "subject": "批注 · Siri",
            "body": "",
            "annotations": annotations("Siri 新架构需 A16 Bionic"),
        }))
        .expect_err("fabricated quote");
    assert_eq!(refused.code, "E_VALIDATION");
    assert_eq!(
        refused.field.as_deref(),
        Some("/artifacts/0/items/0/anchor/quote")
    );
    let refused = host
        .mail_post(&json!({
            "project": "demo",
            "body": "",
            "annotations": {"doc": doc, "items": []},
        }))
        .expect_err("no items");
    assert_eq!(refused.field.as_deref(), Some("/annotations"));
    assert_eq!(host.event_lines().len(), before);

    let posted = host
        .mail_post(&json!({
            "project": "demo",
            "subject": "批注 · Siri",
            "body": "",
            "annotations": annotations("Siri 新架构需 A17 Pro"),
        }))
        .expect("annotations");
    assert_eq!(posted["artifacts"][0]["kind"], "annotations");
    assert_eq!(posted["artifacts"][0]["items"][0]["anchor"]["line"], 3);

    let view = host
        .report_annotations(&json!({"project": "demo", "doc_sha256": doc.sha256}))
        .expect("report annotations");
    assert_eq!(view["doc_sha256"], json!(doc.sha256));
    let batch = &view["batches"][0];
    assert_eq!(batch["message_id"], posted["message_id"]);
    assert_eq!(batch["thread_id"], posted["thread_id"]);
    assert_eq!(batch["author_role"], "human");
    assert_eq!(batch["items"][0]["n"], 1);
    assert_eq!(batch["items"][0]["status"], "open");
    assert_eq!(
        batch["items"][0]["anchor"]["quote"],
        "Siri 新架构需 A17 Pro"
    );

    let other = host
        .report_annotations(&json!({"project": "demo", "doc_sha256": "0".repeat(64)}))
        .expect("another doc");
    assert_eq!(other["batches"], json!([]));
    assert_eq!(
        host.report_annotations(&json!({"project": "demo", "doc_sha256": "nope"}))
            .expect_err("bad sha")
            .code,
        "E_VALIDATION"
    );
}

#[test]
fn local_writes_and_watched_changes_signal_the_peer_daemon() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let fixture = scratch(vec![(
        "core/wake",
        card("easy", "med", false, "Wake is blocked."),
        true,
    )]);
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let snapshot = fixture.snapshot(&host);
    let (ask, _) = fixture.asks[0].clone();
    let rev = revision(&snapshot, "demo", &ask);
    let prepared = fixture.prepare(&host, &ask, "adapters", &rev);

    let dirty = Arc::new(AtomicU64::new(0));
    host.set_peer_dirty(Some(Arc::clone(&dirty)));
    host.answer_decision(
        "main",
        &json!({
            "request_id": ulid::Ulid::generate().to_string(),
            "token": prepared["token"],
            "echo_label": prepared["label"],
        }),
    )
    .expect("answer");
    let after_write = dirty.load(Ordering::Acquire);
    assert!(after_write >= 1, "a durable append signals the daemon");

    let vault = host.current_vault_root().expect("vault root");
    host.watch_changed(&named(&[&vault.join("projects/demo")]));
    assert_eq!(
        dirty.load(Ordering::Acquire),
        after_write + 1,
        "a watched change signals the daemon"
    );

    host.set_peer_dirty(None);
    host.watch_changed(&named(&[&vault.join("projects/demo")]));
    assert_eq!(dirty.load(Ordering::Acquire), after_write + 1);
}

fn icloud_host() -> (TempDir, PathBuf, Arc<Host>) {
    let root = tempfile::tempdir().expect("root");
    let vault = root
        .path()
        .join("Library")
        .join("Mobile Documents")
        .join("com~apple~CloudDocs")
        .join("AgendarVault");
    let data = root.path().join("data");
    let (service, _) = Service::init(&vault, &data).expect("init");
    service.select_config(None).expect("select config");
    drop(service);
    let ui = Arc::new(FakeUi::default());
    let host =
        Arc::new(Host::new(&data, ManualClock::new(), ui, FakeSink::available()).expect("host"));
    (root, vault, host)
}

fn counting_ticks(host: &Host) -> Arc<AtomicUsize> {
    let ticks = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&ticks);
    host.set_before_tick(Some(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    })));
    ticks
}

#[test]
fn the_icloud_nudge_skips_a_vault_outside_icloud_drive() {
    let fixture = scratch(Vec::new());
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let called = AtomicBool::new(false);
    let report = host.icloud_nudge_with(|_, _| {
        called.store(true, Ordering::SeqCst);
        agendar_icloud::NudgeReport::default()
    });
    assert_eq!(report, None);
    assert!(!called.load(Ordering::SeqCst), "CloudDocs is never asked");
}

#[test]
fn the_icloud_nudge_skips_an_unconfigured_or_quitting_host() {
    let root = tempfile::tempdir().expect("root");
    let host = Host::new(
        root.path(),
        ManualClock::new(),
        Arc::new(FakeUi::default()),
        FakeSink::available(),
    )
    .expect("host");
    assert_eq!(
        host.icloud_nudge_with(|_, _| panic!("no Vault: nothing to nudge")),
        None
    );

    let (_root, _vault, host) = icloud_host();
    host.cancel();
    assert_eq!(
        host.icloud_nudge_with(|_, _| panic!("quitting: nothing to nudge")),
        None
    );
    assert_eq!(host.icloud_nudge_tick(), None);
}

#[test]
fn a_quiet_icloud_nudge_neither_refreshes_nor_wakes_peers() {
    use std::sync::atomic::AtomicU64;
    let (_root, vault, host) = icloud_host();
    let ticks = counting_ticks(&host);
    let dirty = Arc::new(AtomicU64::new(0));
    host.set_peer_dirty(Some(Arc::clone(&dirty)));

    let expected_host = host
        .service_snapshot()
        .expect("service")
        .host()
        .as_str()
        .to_owned();
    let seen = Mutex::new(None);
    let report = host
        .icloud_nudge_with(|root, local_host| {
            *seen.lock().expect("seen") = Some((root.to_path_buf(), local_host.to_owned()));
            agendar_icloud::NudgeReport {
                candidates: 3,
                nudged: 3,
                changed: 0,
                timed_out: false,
            }
        })
        .expect("an iCloud Drive Vault is nudged");
    assert_eq!(report.nudged, 3);
    let (root, local_host) = seen.lock().expect("seen").clone().expect("called");
    assert_eq!(root, host.current_vault_root().expect("root"));
    assert!(root.ends_with("com~apple~CloudDocs/AgendarVault"));
    assert_eq!(local_host, expected_host, "the local host is excluded");
    assert!(vault.exists());
    assert_eq!(ticks.load(Ordering::SeqCst), 0);
    assert_eq!(dirty.load(Ordering::Acquire), 0);
    host.set_before_tick(None);
    host.set_peer_dirty(None);
}

#[test]
fn an_icloud_nudge_that_changed_a_stream_refreshes_and_wakes_peers() {
    use std::sync::atomic::AtomicU64;
    let (_root, _vault, host) = icloud_host();
    let ticks = counting_ticks(&host);
    let dirty = Arc::new(AtomicU64::new(0));
    host.set_peer_dirty(Some(Arc::clone(&dirty)));

    let report = host
        .icloud_nudge_with(|_, _| agendar_icloud::NudgeReport {
            candidates: 2,
            nudged: 2,
            changed: 1,
            timed_out: false,
        })
        .expect("nudged");
    assert_eq!(report.changed, 1);
    assert_eq!(ticks.load(Ordering::SeqCst), 1, "one refresh at once");
    assert_eq!(dirty.load(Ordering::Acquire), 1, "the peer daemon is woken");
    host.set_before_tick(None);
    host.set_peer_dirty(None);
}

#[test]
fn the_real_icloud_nudge_is_bounded_and_writes_nothing() {
    let (_root, vault, host) = icloud_host();
    let remote = vault.join("projects/demo/host-remote");
    std::fs::create_dir_all(&remote).expect("remote host dir");
    std::fs::write(remote.join(".operator.jsonl.icloud"), b"stub").expect("stub");
    std::fs::write(remote.join("agent.jsonl"), "{}\n").expect("stream");

    let started = std::time::Instant::now();
    let report = host.icloud_nudge_tick().expect("an iCloud Drive Vault");
    assert!(
        started.elapsed()
            < agendar_app::host::icloud::NUDGE_TIMEOUT + std::time::Duration::from_secs(2),
        "bounded by the nudge timeout"
    );
    if cfg!(target_os = "macos") {
        assert_eq!(report.candidates, 2);
    } else {
        assert_eq!(report, agendar_icloud::NudgeReport::default());
    }
    assert_eq!(report.changed, 0);
    assert_eq!(
        std::fs::read(remote.join(".operator.jsonl.icloud")).expect("stub"),
        b"stub"
    );
    assert!(!remote.join("operator.jsonl").exists());
}

#[test]
fn the_owner_links_threads_and_steers_handoffs_across_projects() {
    let fixture = scratch(Vec::new());
    let (host, _ui, _sink) = fixture.host(ManualClock::new());
    let ops = ProjectSlug::parse("ops").expect("ops");
    let repo = fixture.data.parent().expect("root").join("ops-repo");
    std::fs::create_dir_all(&repo).expect("ops repo");
    let service = fixture.service();
    let pid = std::process::id();
    let agent = register_session(
        &service,
        SessionRegistration {
            project: ops.clone(),
            harness: Harness::Generic,
            harness_session_id: "ops-agent".to_owned(),
            pid,
            process_start: agendar_core::runtime::sessions::process_identity(pid)
                .expect("process identity"),
            repo_root: repo,
            terminal_id: None,
        },
    )
    .expect("register ops");
    service
        .declare_project(
            &ops,
            &agent,
            serde_json::from_value(json!({"title": "Ops", "brief": "b", "goal": "g"}))
                .expect("patch"),
            None,
        )
        .expect("declare ops");
    let ops_thread = host
        .mail_post(&json!({"project": "ops", "subject": "Deploy", "body": "Deploy is red"}))
        .expect("ops thread")["thread_id"]
        .as_str()
        .expect("id")
        .to_owned();

    let missing = host
        .mail_post(&json!({
            "project": "demo", "body": "See",
            "thread_refs": [{"project": "ops", "thread_id": "00000000000000000000000042"}],
        }))
        .expect_err("missing thread");
    assert_eq!(missing.code, "E_NOT_FOUND");
    let malformed = host
        .mail_post(&json!({"project": "demo", "body": "x", "handoff": {"to": "ops"}}))
        .expect_err("malformed handoff");
    assert_eq!(malformed.field.as_deref(), Some("/handoff"));

    let request = json!({
        "request_id": ulid::Ulid::generate().to_string(),
        "project": "demo",
        "subject": "Release",
        "body": "Ops, please fix the deploy",
        "thread_refs": [{"project": "ops", "thread_id": ops_thread}],
        "handoff": {"to_project": "ops", "to_thread": ops_thread, "max_hops": 2},
    });
    let posted = host.mail_post(&request).expect("post with links");
    assert_eq!(host.mail_post(&request).expect("replay"), posted);
    assert_eq!(posted["artifacts"][0]["kind"], "thread_ref");
    assert_eq!(posted["artifacts"][1]["kind"], "handoff");
    let handoff = posted["message_id"].as_str().expect("handoff").to_owned();
    let demo_thread = posted["thread_id"].as_str().expect("thread").to_owned();
    let state = |project: &str, thread: &str| {
        let shown = fixture
            .service()
            .export_state(UtcTime::parse("2030-01-01T00:00:00.000Z").expect("now"))
            .expect("state");
        serde_json::to_value(
            &shown.projects[&ProjectSlug::parse(project).expect("slug")].mail
                [&EventId::parse(thread).expect("id")],
        )
        .expect("thread json")
    };
    let target = state("ops", &ops_thread);
    assert_eq!(target["incoming_handoffs"][0]["id"], handoff.as_str());
    assert_eq!(target["incoming_handoffs"][0]["status"], "waiting");
    assert_eq!(target["needs_peer_handoff"], true);
    assert_eq!(
        target["referenced_by"][0]["thread_id"],
        demo_thread.as_str()
    );

    let bad = host
        .mail_handoff_action(&json!({"project": "demo", "handoff_id": handoff, "action": "ack"}))
        .expect_err("agents ack");
    assert_eq!(bad.field.as_deref(), Some("/action"));
    let bad = host
        .mail_handoff_action(&json!({
            "project": "demo", "handoff_id": handoff, "action": "approve", "max_hops": 9,
        }))
        .expect_err("budget");
    assert_eq!(bad.code, "E_VALIDATION");

    let declined = host
        .mail_handoff_action(&json!({
            "project": "ops", "handoff_id": handoff, "action": "decline", "note": "Not ours",
        }))
        .expect("decline");
    assert_eq!(declined["already"], false);
    assert!(declined["event_id"].is_string());
    let again = host
        .mail_handoff_action(&json!({"project": "ops", "handoff_id": handoff, "action": "decline"}))
        .expect("decline again");
    assert_eq!(again["already"], true);
    let source = state("demo", &demo_thread);
    assert_eq!(source["outgoing_handoffs"][0]["status"], "declined");
    assert_eq!(source["outgoing_handoffs"][0]["note"], "Not ours");
    assert!(
        state("ops", &ops_thread)
            .get("needs_peer_handoff")
            .is_none()
    );
    let lines = host.event_lines();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("\"kind\":\"mail.handoff\""))
            .count(),
        1
    );
    assert!(
        lines
            .iter()
            .filter(|line| line.contains("\"kind\":\"mail.handoff\""))
            .all(|line| line.contains("\"project\":\"ops\"") && line.contains("/operator\"")),
        "the owner's action lands in the operator stream of the project it came from"
    );
}

#[test]
fn open_url_validates_strict_https_urls_only() {
    use agendar_app::host::{MAX_EXTERNAL_URL_BYTES, validate_external_url};

    assert_eq!(
        validate_external_url("https://github.com/steipete/CodexBar").expect("github"),
        "https://github.com/steipete/CodexBar"
    );
    assert_eq!(
        validate_external_url("https://example.com:8443/path?a=1&b=2#top").expect("query"),
        "https://example.com:8443/path?a=1&b=2#top"
    );

    for bad in [
        "",
        "http://example.com",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,hi",
        "mailto:test@example.com",
        "agendar://project/demo",
        "https://user:pass@example.com/",
        "https://user@example.com/",
        "https://",
        "https://example.com/with space",
        "https://example.com/with\nnewline",
        "https://example.com/with\0nul",
    ] {
        let error = validate_external_url(bad).expect_err(bad);
        assert_eq!(error.code, "E_VALIDATION", "rejected {bad:?}");
    }

    let oversized = format!("https://example.com/{}", "a".repeat(MAX_EXTERNAL_URL_BYTES));
    assert_eq!(
        validate_external_url(&oversized)
            .expect_err("oversized")
            .code,
        "E_VALIDATION"
    );

    let fixture = scratch(vec![]);
    let (host, _, _) = fixture.host(ManualClock::new());
    let refused = host
        .open_url(&json!({ "url": "file:///etc/passwd" }))
        .expect_err("file url");
    assert_eq!(refused.code, "E_VALIDATION");
}

#[test]
fn choice_alert_is_open_only_and_commands_require_the_current_revision() {
    use agendar_core::model::{EtaRange, Seconds};
    let fixture = scratch(vec![]);
    let svc = fixture.service();
    let node = NodePath::parse("search").expect("node");
    let project = &fixture.project;
    let session = &fixture.session;
    let feature = serde_json::from_value(json!({
        "title":"Search","slice":"desktop","demo_kind":"cli_transcript"
    }))
    .expect("feature");
    svc.declare_feature(project, session, node.clone(), feature, None)
        .expect("declare");
    let started = svc
        .progress_started(
            project,
            session,
            &node,
            EtaRange {
                min_s: Seconds::new(60).expect("min"),
                max_s: Seconds::new(600).expect("max"),
            },
            None,
            None,
        )
        .expect("start");
    let attempt = EventId::parse(started["attempt"].as_str().expect("attempt")).expect("id");
    let (host, _, sink) = fixture.host(ManualClock::new());
    fixture.enable_notifications(&host, &fixture.snapshot(&host));
    let report = |visible: bool| {
        let input = serde_json::from_value(json!({"kind":"report","report":{
            "choice":"Hide archives","reason":"Fewer duplicates","next":"Write tests",
            "consequence":"A filter reveals past work","user_visible":visible,"costly":false
        }}))
        .expect("report");
        svc.report_point(project, session, &node, &attempt, input, None)
            .expect("report choice")
    };
    report(false);
    fixture.snapshot(&host);
    let value = report(true);
    let id = value["point"]["id"].as_str().expect("point");
    let snapshot = fixture.snapshot(&host);
    assert_eq!(
        snapshot["state"]["projects"]["demo"]["points"][id]["held"],
        false
    );
    assert_eq!(snapshot["needs"], json!([]));
    fixture.snapshot(&host);
    let alerts: Vec<_> = sink
        .shown()
        .into_iter()
        .filter(|n| n.item_id.starts_with("point:"))
        .collect();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].item_id, format!("point:{id}"));
    assert!(alerts[0].choices.is_empty());
    let request = json!({"project":project,"id":id,"owner":session,"revision":id,
        "action":"pause","request_id":ulid::Ulid::generate().to_string()});
    let result = host.request_point(&request).expect("pause");
    assert_eq!(host.request_point(&request).expect("dedupe"), result);
    let mut stale = request;
    stale["request_id"] = json!(ulid::Ulid::generate().to_string());
    assert!(host.request_point(&stale).is_err());
    let snapshot = fixture.snapshot(&host);
    assert_eq!(
        snapshot["state"]["projects"]["demo"]["points"][id]["pending"],
        "pause"
    );
    assert_eq!(
        snapshot["state"]["projects"]["demo"]["activity"][0]["point"],
        id
    );
}

#[test]
fn resources_round_trip_through_main_window_and_new_host() {
    let fixture = scratch(vec![]);
    let service = fixture.service();
    let p = &fixture.project;
    let s = &fixture.session;
    let change = |base: Value, action: Value| json!({"meter":"gpu","reason":"train","base":base,"action":action});
    let declare = change(
        Value::Null,
        json!({"kind":"declare","unit":"CU","window":"lifetime","access":"CLI","capability":"training","label":"GPU"}),
    );
    let declared = service
        .report_resource(p, s, serde_json::from_value(declare).unwrap(), None)
        .unwrap();
    let (host, _, _) = fixture.host(ManualClock::new());
    let read = |snapshot: Value| snapshot["state"]["projects"]["demo"]["resources"]["gpu"].clone();
    assert_eq!(
        read(fixture.snapshot(&host))["revision"],
        declared["revision"]
    );
    let edit = |change: Value| json!({"request_id":ulid::Ulid::generate().to_string(),"project":p,"change":change});
    let grant = edit(change(
        declared["revision"].clone(),
        json!({"kind":"grant","limit":40000,"mode":"adaptive","session":s}),
    ));
    let granted = host.adjust_resource(&grant).unwrap();
    assert_eq!(host.adjust_resource(&grant).unwrap(), granted);
    let plan = edit(change(
        granted["revision"].clone(),
        json!({"kind":"allocate","planned":25000}),
    ));
    let saved = host.adjust_resource(&plan).unwrap();
    assert!(host.adjust_resource(&edit(plan["change"].clone())).is_err());
    let receipt = change(
        saved["revision"].clone(),
        json!({"kind":"receipt","status":"applied"}),
    );
    service
        .report_resource(p, s, serde_json::from_value(receipt).unwrap(), None)
        .unwrap();
    drop(host);
    let (after, _, _) = fixture.host(ManualClock::new());
    let row = read(fixture.snapshot(&after));
    assert_eq!(row["planned"], 25000);
    assert_eq!(row["adjustment"], "applied");
}
