mod support;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use agendar_core::error::{AgendarError, ErrorCode};
use agendar_core::model::{
    Event, EventId, Harness, ProjectDeclared, ProjectSlug, ProjectState, SessionId, State, UtcTime,
    WakeStatus, WakeTrigger,
};
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::runtime::wake::{
    HerdrTerminal, ProjectWakeMode, WAKE_LOG_DIR, WARM_WAKE_PROFILE, WakeConfig, WakeDecisionEntry,
    WakeDecisionKind, WakeDriver, WakeLaunch, WakeLauncher, WakeLimits, WakeProfileConfig,
    WakeRuntime, WakeSpawned, WakeTarget, WarmWakeOutcome, agent_live, bootstrap_prompt,
    dispatcher_bootstrap_prompt, inspect_wake, plan_dispatcher_launch, plan_launch,
    recent_wake_decisions, waiting_items, wake_due, wake_tick, warm_wake_signal,
};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

use support::{OPERATOR, PROJECT, REF_ID, STEWARD};

const HOST_A: &str = "h-00000000000000000000000001";
const HOST_B: &str = "h-00000000000000000000000002";
const STEWARD_B: &str = "h-00000000000000000000000002/steward";

fn decode(kind: &str, writer: &str, refs: Value, body: Value) -> agendar_core::Result<Event> {
    support::parse_value(&support::event(kind, body, refs, writer))
}

fn profile(id: &str, auto: bool) -> Value {
    json!({"id": id, "label": "Claude Code", "harness": "claude_code", "auto_wake_threads": auto})
}

#[test]
fn readiness_is_a_steward_line_with_symbolic_profiles_only() {
    let ready = json!({"profiles": [profile("claude", false)], "projects": [PROJECT],
                       "primary_projects": [PROJECT], "enabled": true});
    decode("host.wake_ready", STEWARD, json!({}), ready.clone()).expect("steward advertises");
    let refused = decode("host.wake_ready", OPERATOR, json!({}), ready.clone())
        .expect_err("never the operator");
    assert_eq!(refused.detail(), Some("writer_role_forbidden"));

    for (field, value) in [
        ("command", json!("claude -p")),
        ("executable", json!("/usr/local/bin/claude")),
        ("cwd", json!("/Users/someone/repo")),
        ("env", json!({"AGENDAR_PROJECT": PROJECT})),
        ("extra_args", json!(["--dangerously-skip-permissions"])),
    ] {
        let mut body = ready.clone();
        body["profiles"][0][field] = value.clone();
        let refused = decode("host.wake_ready", STEWARD, json!({}), body)
            .expect_err("no recipe in a profile");
        assert!(
            matches!(
                refused.detail(),
                Some("invalid_body" | "object_shape_required")
            ),
            "{field}: {refused:?}"
        );
        let mut body = ready.clone();
        body[field] = value;
        decode("host.wake_ready", STEWARD, json!({}), body).expect_err("no recipe on the line");
    }

    for label in [
        "/usr/bin/claude",
        "C:\\agents",
        "claude; rm",
        "$(whoami)",
        "a\nb",
        "",
    ] {
        let mut body = ready.clone();
        body["profiles"][0]["label"] = json!(label);
        let refused =
            decode("host.wake_ready", STEWARD, json!({}), body).expect_err("unsafe label");
        assert_eq!(refused.detail(), Some("wake_label"), "{label:?}");
    }
    let mut body = ready.clone();
    body["profiles"][0]["id"] = json!("Claude Code");
    let refused = decode("host.wake_ready", STEWARD, json!({}), body).expect_err("bad id");
    assert_eq!(refused.detail(), Some("wake_profile_id"));

    let mut body = ready.clone();
    body["projects"] = json!([]);
    let refused = decode("host.wake_ready", STEWARD, json!({}), body).expect_err("primary ⊆ armed");
    assert_eq!(refused.detail(), Some("wake_primary_unarmed"));

    let mut body = ready;
    body["profiles"] = json!([profile("claude", false), profile("claude", true)]);
    let refused = decode("host.wake_ready", STEWARD, json!({}), body).expect_err("unique ids");
    assert_eq!(refused.detail(), Some("wake_profile_duplicate"));

    decode(
        "host.wake_ready",
        STEWARD,
        json!({}),
        json!({"enabled": false}),
    )
    .expect("a host withdraws with an empty line");
}

#[test]
fn a_request_is_the_humans_and_names_its_thread_in_causes() {
    let manual = json!({"trigger": {"type": "manual"}, "target_host": HOST_B, "profile": "claude"});
    decode("wake.requested", OPERATOR, json!({}), manual.clone()).expect("the human asks");
    let refused =
        decode("wake.requested", STEWARD, json!({}), manual).expect_err("never the steward");
    assert_eq!(refused.detail(), Some("writer_role_forbidden"));

    let thread = json!({"trigger": {"type": "thread", "thread_id": REF_ID}});
    let refused =
        decode("wake.requested", OPERATOR, json!({}), thread.clone()).expect_err("causes");
    assert_eq!(refused.detail(), Some("body_reference_missing_from_causes"));
    decode(
        "wake.requested",
        OPERATOR,
        json!({"causes": [REF_ID]}),
        thread,
    )
    .expect("thread");

    let refused = decode(
        "wake.requested",
        OPERATOR,
        json!({}),
        json!({"trigger": {"type": "manual"}, "command": "claude -p 'hi'"}),
    )
    .expect_err("no command");
    assert_eq!(refused.detail(), Some("invalid_body"));
    let refused = decode(
        "wake.requested",
        OPERATOR,
        json!({}),
        json!({"trigger": {"type": "manual"}, "profile": "../claude"}),
    )
    .expect_err("profile is an id");
    assert_eq!(refused.detail(), Some("wake_profile_id"));
}

#[test]
fn a_lifecycle_line_carries_outcome_codes_not_messages() {
    let causes = json!({"causes": [REF_ID]});
    for outcome in [
        json!({"status": "claimed"}),
        json!({"status": "started", "profile": "claude"}),
        json!({"status": "skipped", "reason": "agent_live"}),
        json!({"status": "failed", "reason": "executable_not_found"}),
    ] {
        decode(
            "wake.lifecycle",
            STEWARD,
            causes.clone(),
            json!({"request_id": REF_ID, "trigger": {"type": "manual"}, "outcome": outcome}),
        )
        .expect("lifecycle");
    }
    for reason in [
        "No such file: /usr/local/bin/claude",
        "spawn failed",
        "C:\\x",
    ] {
        let refused = decode(
            "wake.lifecycle",
            STEWARD,
            causes.clone(),
            json!({"request_id": REF_ID, "trigger": {"type": "manual"},
                   "outcome": {"status": "failed", "reason": reason}}),
        )
        .expect_err("a reason is a code");
        assert_eq!(refused.detail(), Some("wake_reason"), "{reason}");
    }
    let refused = decode(
        "wake.lifecycle",
        OPERATOR,
        causes.clone(),
        json!({"request_id": REF_ID, "trigger": {"type": "manual"},
               "outcome": {"status": "claimed"}}),
    )
    .expect_err("only a steward reports");
    assert_eq!(refused.detail(), Some("writer_role_forbidden"));

    decode(
        "wake.lifecycle",
        STEWARD,
        causes.clone(),
        json!({"trigger": {"type": "thread", "thread_id": REF_ID},
               "outcome": {"status": "claimed"}}),
    )
    .expect("automatic claim");
    let refused = decode(
        "wake.lifecycle",
        STEWARD,
        causes,
        json!({"trigger": {"type": "thread", "thread_id": REF_ID},
               "outcome": {"status": "started", "profile": "claude"}}),
    )
    .expect_err("a start names its claim");
    assert_eq!(refused.detail(), Some("wake_request_required"));
    let refused = decode(
        "wake.lifecycle",
        STEWARD,
        json!({}),
        json!({"trigger": {"type": "manual"}, "outcome": {"status": "claimed"}}),
    )
    .expect_err("automatic wakes answer Threads");
    assert_eq!(refused.detail(), Some("wake_auto_manual"));
}

fn at(s: i64) -> UtcTime {
    UtcTime::parse("2026-01-01T00:00:00.000Z")
        .expect("timestamp")
        .add_seconds(s)
}

fn uid(value: u64) -> String {
    format!("{value:026}")
}

struct World {
    events: Vec<Event>,
    next_id: u64,
    seq: BTreeMap<String, u64>,
}

impl World {
    fn new() -> Self {
        let mut world = Self {
            events: Vec::new(),
            next_id: 1000,
            seq: BTreeMap::new(),
        };
        world.push(
            OPERATOR,
            0,
            "project.declared",
            json!({}),
            json!({"title": "Wake"}),
        );
        world
    }

    fn push(&mut self, writer: &str, s: i64, kind: &str, refs: Value, body: Value) -> String {
        let event = uid(self.next_id);
        self.next_id += 1;
        let seq = self.seq.entry(writer.to_owned()).or_insert(0);
        *seq += 1;
        let value = json!({
            "v": 1, "id": event, "seq": *seq, "writer": writer, "ts": at(s),
            "project": PROJECT, "refs": refs, "kind": kind, "body": body,
        });
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        event
    }

    fn ready(&mut self, writer: &str, s: i64, primary: bool, enabled: bool) {
        let body = if enabled {
            json!({"profiles": [profile("claude", true)], "projects": [PROJECT],
                   "primary_projects": if primary { json!([PROJECT]) } else { json!([]) },
                   "enabled": true})
        } else {
            json!({"enabled": false})
        };
        self.push(writer, s, "host.wake_ready", json!({}), body);
    }

    fn lifecycle(&mut self, writer: &str, s: i64, request: &str, outcome: Value) -> String {
        self.push(
            writer,
            s,
            "wake.lifecycle",
            json!({"causes": [request]}),
            json!({"request_id": request, "trigger": {"type": "manual"}, "outcome": outcome}),
        )
    }
}

fn project_of(state: &State) -> &ProjectState {
    &state.projects[&ProjectSlug::parse(PROJECT).expect("slug")]
}

fn host(id: &str) -> agendar_core::model::HostId {
    agendar_core::model::HostId::parse(id).expect("host")
}

#[test]
fn an_idle_prompt_does_not_hold_a_wake_back_but_a_working_window_does() {
    let live_with = |state: &str| {
        let mut world = World::new();
        world.push(
            STEWARD,
            10,
            "session.observed",
            json!({}),
            json!({"observer_key": "k1", "harness": "claude_code", "state": state,
                   "context": "t1g0"}),
        );
        let reduced = reduce(&world.events, &ReduceContext { as_of: at(60) });
        assert_eq!(project_of(&reduced).observed_agents.len(), 1, "{state}");
        agent_live(project_of(&reduced))
    };
    assert!(
        !live_with("waiting"),
        "an unbound idle prompt handles nothing"
    );
    assert!(live_with("working"));
    assert!(live_with("permission"));
}

#[test]
fn the_latest_readiness_per_host_decides_who_is_armed() {
    let mut world = World::new();
    let before = reduce(&world.events, &ReduceContext { as_of: at(60) });
    world.ready(STEWARD, 10, false, true);
    world.ready(STEWARD_B, 11, true, true);
    let state = reduce(&world.events, &ReduceContext { as_of: at(60) });
    let wake = &project_of(&state).wake;
    assert_eq!(wake.hosts.len(), 2);
    assert_eq!(wake.hosts[0].host, host(HOST_A));
    assert!(!wake.hosts[0].primary);
    assert!(wake.hosts[1].primary);
    assert_eq!(
        wake.designated_host(None),
        Some(&host(HOST_B)),
        "primary first"
    );
    assert_eq!(wake.auto_host(), Some(&host(HOST_B)));
    assert_eq!(
        wake.designated_host(Some("other")),
        None,
        "nobody offers that profile"
    );
    assert_eq!(project_of(&state).summary, project_of(&before).summary);

    world.ready(STEWARD_B, 20, true, false);
    let state = reduce(&world.events, &ReduceContext { as_of: at(60) });
    let wake = &project_of(&state).wake;
    assert_eq!(wake.hosts.len(), 1, "a disabled host drops out");
    assert_eq!(
        wake.designated_host(None),
        Some(&host(HOST_A)),
        "the lowest armed host without a primary"
    );
    assert_eq!(wake.auto_host(), None, "automatic wakes need a primary");
}

#[test]
fn a_wake_moves_forward_once_and_the_first_claim_wins() {
    let mut world = World::new();
    world.ready(STEWARD, 1, true, true);
    let request = world.push(
        OPERATOR,
        2,
        "wake.requested",
        json!({}),
        json!({"trigger": {"type": "manual"}}),
    );
    let state = reduce(&world.events, &ReduceContext { as_of: at(60) });
    let latest = project_of(&state).wake.latest.clone().expect("latest");
    assert_eq!(latest.status, WakeStatus::Requested);

    world.lifecycle(STEWARD, 3, &request, json!({"status": "claimed"}));
    world.lifecycle(STEWARD_B, 4, &request, json!({"status": "claimed"}));
    world.lifecycle(
        STEWARD_B,
        5,
        &request,
        json!({"status": "skipped", "reason": "agent_live"}),
    );
    world.lifecycle(
        STEWARD,
        6,
        &request,
        json!({"status": "started", "profile": "claude"}),
    );
    world.lifecycle(
        STEWARD,
        7,
        &request,
        json!({"status": "failed", "reason": "spawn_failed"}),
    );
    let state = reduce(&world.events, &ReduceContext { as_of: at(60) });
    let wake = &project_of(&state).wake;
    let entry = &wake.requests[&EventId::parse(&request).expect("id")];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.host, Some(host(HOST_A)));
    assert_eq!(entry.profile.as_deref(), Some("claude"));
    assert_eq!(entry.detail, None);
    assert_eq!(entry.updated_at, at(6));
    assert_eq!(wake.latest.as_deref(), Some(entry));
    assert!(
        state
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_deref() == Some("semantic_history")),
        "the losing claim and the late lines are history"
    );
}

#[test]
fn the_wake_projection_converges_whatever_order_events_arrive_in() {
    let mut world = World::new();
    world.ready(STEWARD, 1, true, true);
    world.ready(STEWARD_B, 1, false, true);
    let request = world.push(
        OPERATOR,
        2,
        "wake.requested",
        json!({}),
        json!({"trigger": {"type": "manual"}, "target_host": HOST_B}),
    );
    world.lifecycle(STEWARD_B, 3, &request, json!({"status": "claimed"}));
    world.lifecycle(
        STEWARD_B,
        4,
        &request,
        json!({"status": "started", "profile": "claude"}),
    );
    let claim = world.push(
        STEWARD,
        5,
        "wake.lifecycle",
        json!({"causes": [REF_ID]}),
        json!({"trigger": {"type": "thread", "thread_id": REF_ID},
               "outcome": {"status": "claimed"}}),
    );
    let _ = claim;
    let forward = reduce(&world.events, &ReduceContext { as_of: at(60) });
    let mut reversed = world.events.clone();
    reversed.reverse();
    let backward = reduce(&reversed, &ReduceContext { as_of: at(60) });
    assert_eq!(project_of(&forward).wake, project_of(&backward).wake);
    let wake = &project_of(&forward).wake;
    let entry = &wake.requests[&EventId::parse(&request).expect("id")];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.host, Some(host(HOST_B)));
}

#[derive(Default)]
struct FakeLauncher {
    launches: RefCell<Vec<WakeLaunch>>,
    alive: RefCell<BTreeSet<u32>>,
    fail: Cell<bool>,
    warm: RefCell<Vec<(String, String)>>,
    warm_outcome: RefCell<Option<WarmWakeOutcome>>,
    warm_by_terminal: RefCell<BTreeMap<String, WarmWakeOutcome>>,
    discovered: RefCell<Vec<HerdrTerminal>>,
    discoveries: RefCell<Vec<Vec<PathBuf>>>,
}

impl FakeLauncher {
    fn count(&self) -> usize {
        self.launches.borrow().len()
    }

    fn exit_all(&self) {
        self.alive.borrow_mut().clear();
    }
}

impl WakeLauncher for FakeLauncher {
    fn launch(&self, launch: &WakeLaunch) -> agendar_core::Result<WakeSpawned> {
        if self.fail.get() {
            return Err(AgendarError::new(ErrorCode::Context, "not found")
                .with_detail("executable_not_found"));
        }
        self.launches.borrow_mut().push(launch.clone());
        let pid = 40_000 + u32::try_from(self.count()).expect("small");
        self.alive.borrow_mut().insert(pid);
        Ok(WakeSpawned {
            pid,
            process_start: Some(7),
        })
    }

    fn is_alive(&self, pid: u32, _process_start: u64) -> bool {
        self.alive.borrow().contains(&pid)
    }

    fn warm_wake_herdr(&self, terminal_id: &str, signal: &str) -> WarmWakeOutcome {
        self.warm
            .borrow_mut()
            .push((terminal_id.to_owned(), signal.to_owned()));
        if let Some(outcome) = self.warm_by_terminal.borrow().get(terminal_id) {
            return outcome.clone();
        }
        self.warm_outcome
            .borrow()
            .clone()
            .unwrap_or_else(|| WarmWakeOutcome::Unavailable("unsupported".to_owned()))
    }

    fn discover_herdr_terminals(&self, cwds: &[PathBuf]) -> Vec<HerdrTerminal> {
        self.discoveries.borrow_mut().push(cwds.to_vec());
        self.discovered.borrow().clone()
    }
}

fn slug() -> ProjectSlug {
    ProjectSlug::parse(PROJECT).expect("slug")
}

fn now() -> UtcTime {
    SystemClock.now()
}

fn quiet() -> UtcTime {
    now().add_seconds(20 * 60)
}

struct Fixture {
    temp: tempfile::TempDir,
    service: Service,
    session: SessionId,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let repo = temp.path().join("repo");
        fs::create_dir_all(&repo).expect("repo");
        let (service, _) =
            Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
        let pid = std::process::id();
        let session = register_session(
            &service,
            SessionRegistration {
                project: slug(),
                harness: Harness::Generic,
                harness_session_id: "agent-one".to_owned(),
                pid,
                process_start: process_identity(pid).expect("process identity"),
                repo_root: repo.clone(),
                terminal_id: None,
            },
        )
        .expect("register");
        let patch: ProjectDeclared = serde_json::from_value(json!({
            "title": "Wake", "brief": "Cold wake.", "goal": "Nothing waits."
        }))
        .expect("project");
        service
            .declare_project(&slug(), &session, patch, None)
            .expect("declare");
        Self {
            temp,
            service,
            session,
        }
    }

    fn repo(&self) -> PathBuf {
        self.temp.path().join("repo")
    }

    fn second_host(&self, name: &str) -> Service {
        let (service, _) = Service::init(
            &self.temp.path().join("vault"),
            &self.temp.path().join(name),
        )
        .expect("second host");
        service
    }
}

fn armed(cwd: &Path, primary: bool, auto: bool) -> WakeConfig {
    let mut config = WakeConfig {
        enabled: true,
        ..WakeConfig::default()
    };
    config.profiles.insert(
        "claude".to_owned(),
        WakeProfileConfig {
            label: "Claude Code".to_owned(),
            harness: Harness::ClaudeCode,
            driver: WakeDriver::CliHeadless,
            cwd: Some(cwd.to_path_buf()),
            executable: None,
            extra_args: vec!["--permission-mode".to_owned(), "acceptEdits".to_owned()],
            projects: vec![slug()],
            auto_wake_threads: auto,
        },
    );
    if primary {
        config.primary_for_projects.push(slug());
    }
    if auto {
        config.auto_wake_projects.push(slug());
    }
    config
}

fn data_root(service: &Service) -> &Path {
    service.local().data_root()
}

fn wake_state(service: &Service, now: UtcTime) -> agendar_core::model::ProjectWakeState {
    let fresh = service.refresh(now, false).expect("refresh");
    fresh.state.projects[&slug()].wake.clone()
}

fn steward_lines(service: &Service, host: &agendar_core::model::HostId, kind: &str) -> usize {
    let path = service
        .vault()
        .root()
        .join("projects")
        .join(PROJECT)
        .join(host.as_str())
        .join("steward.jsonl");
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(&format!("\"kind\":\"{kind}\"")))
        .count()
}

#[test]
fn a_disabled_host_is_inert() {
    let fixture = Fixture::new();
    let launcher = FakeLauncher::default();
    assert!(!wake_due(data_root(&fixture.service)));
    let report = wake_tick(&fixture.service, &launcher, quiet()).expect("tick");
    assert!(!report.enabled);
    assert!(report.advertised.is_empty() && report.actions.is_empty());
    assert_eq!(launcher.count(), 0);
    assert_eq!(
        steward_lines(&fixture.service, fixture.service.host(), "host.wake_ready"),
        0
    );
    assert!(wake_state(&fixture.service, quiet()).is_empty());
    let refused = fixture
        .service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect_err("nobody is armed");
    assert_eq!(refused.detail(), Some("no_wake_host"));
}

#[test]
fn readiness_is_written_only_when_it_changes_and_withdrawn_once() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = armed(&fixture.repo(), true, false);
    config.save(data_root(service)).expect("save");
    assert!(wake_due(data_root(service)));

    let report = wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(report.advertised, vec![slug()]);
    wake_tick(service, &launcher, quiet()).expect("tick");
    wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(steward_lines(service, service.host(), "host.wake_ready"), 1);
    let wake = wake_state(service, quiet());
    assert_eq!(wake.hosts.len(), 1);
    assert!(wake.hosts[0].primary);
    assert_eq!(wake.hosts[0].profiles[0].id, "claude");

    let line = fs::read_to_string(
        service
            .vault()
            .root()
            .join("projects")
            .join(PROJECT)
            .join(service.host().as_str())
            .join("steward.jsonl"),
    )
    .expect("steward file");
    let repo = fixture.repo().to_string_lossy().into_owned();
    for secret in [
        repo.as_str(),
        "acceptEdits",
        "--permission-mode",
        "cli_headless",
        "\"-p\"",
    ] {
        assert!(!line.contains(secret), "{secret} leaked into the Vault");
    }

    config.profiles.get_mut("claude").expect("profile").label = "Claude (headless)".to_owned();
    config.save(data_root(service)).expect("save");
    wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(steward_lines(service, service.host(), "host.wake_ready"), 2);

    config.enabled = false;
    config.save(data_root(service)).expect("save");
    assert!(wake_due(data_root(service)), "still advertised: withdraw");
    let report = wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(report.advertised, vec![slug()]);
    assert!(wake_state(service, quiet()).hosts.is_empty());
    assert!(!wake_due(data_root(service)), "inert after withdrawing");
    wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(steward_lines(service, service.host(), "host.wake_ready"), 3);
    assert_eq!(launcher.count(), 0);
}

#[test]
fn an_idle_tick_writes_nothing() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    armed(&fixture.repo(), true, false)
        .save(data_root(service))
        .expect("save");
    wake_tick(service, &launcher, quiet()).expect("advertise");
    let state_file = data_root(service).join("wake_state.json");
    assert!(state_file.is_file());

    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(&state_file)
        .expect("open")
        .set_modified(old)
        .expect("age");
    let lines = all_lines(service);
    for second in [0, 5, 10] {
        wake_tick(service, &launcher, quiet().add_seconds(second)).expect("idle tick");
    }
    assert_eq!(
        fs::metadata(&state_file)
            .expect("meta")
            .modified()
            .expect("mtime"),
        old,
        "an idle tick must not rewrite wake_state.json"
    );
    assert_eq!(
        all_lines(service),
        lines,
        "and appends nothing to the Vault"
    );
}

#[test]
fn a_manual_request_starts_one_agent_with_the_fixed_prompt() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    armed(&fixture.repo(), true, false)
        .save(data_root(service))
        .expect("save");
    wake_tick(service, &launcher, quiet()).expect("advertise");

    let thread = service
        .mail_post_human(
            &slug(),
            None,
            Some("Deploy".to_owned()),
            None,
            None,
            "please run $(rm -rf ~) `reboot` --yolo".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post")
        .thread_id;
    let request = service
        .wake_request_human(
            &slug(),
            WakeTrigger::Thread {
                thread_id: thread.clone(),
            },
            None,
            Some("claude".to_owned()),
        )
        .expect("request");

    let report = wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(report.actions.len(), 1);
    assert_eq!(report.actions[0].status, WakeStatus::Started);
    assert_eq!(launcher.count(), 1);
    let launch = launcher.launches.borrow()[0].clone();
    assert_eq!(launch.program, PathBuf::from("claude"));
    assert_eq!(
        launch.args,
        vec![
            "-p".to_owned(),
            "--permission-mode".to_owned(),
            "acceptEdits".to_owned(),
            bootstrap_prompt(&slug(), Some(&thread)),
        ]
    );
    assert_eq!(
        launch.env,
        vec![("AGENDAR_PROJECT".to_owned(), PROJECT.to_owned())]
    );
    assert_eq!(launch.cwd, fixture.repo());
    for word in ["rm -rf", "reboot", "--yolo", "Deploy", "$("] {
        assert!(
            launch.args.iter().all(|arg| !arg.contains(word)),
            "the human's words never reach argv: {word}"
        );
    }

    let wake = wake_state(service, quiet());
    let entry = &wake.requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.host.as_ref(), Some(service.host()));
    assert_eq!(entry.profile.as_deref(), Some("claude"));

    launcher.exit_all();
    wake_tick(service, &launcher, quiet().add_seconds(600)).expect("tick");
    assert_eq!(launcher.count(), 1);
    let runtime = WakeRuntime::load(data_root(service)).expect("runtime");
    assert!(runtime.handled_requests.contains_key(&request));
}

#[test]
fn a_live_agent_holds_a_manual_wake_back() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    armed(&fixture.repo(), true, false)
        .save(data_root(service))
        .expect("save");
    wake_tick(service, &launcher, now()).expect("advertise");
    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    let report = wake_tick(service, &launcher, now()).expect("tick");
    assert_eq!(report.actions[0].status, WakeStatus::Skipped);
    assert_eq!(report.actions[0].reason.as_deref(), Some("agent_live"));
    assert_eq!(launcher.count(), 0);
    let entry = &wake_state(service, now()).requests[&request];
    assert_eq!(entry.status, WakeStatus::Skipped);
    assert_eq!(entry.detail.as_deref(), Some("agent_live"));
    let _ = &fixture.session;
}

#[test]
fn a_failed_start_is_reported_as_a_code() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    armed(&fixture.repo(), true, false)
        .save(data_root(service))
        .expect("save");
    wake_tick(service, &launcher, quiet()).expect("advertise");
    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    launcher.fail.set(true);
    let report = wake_tick(service, &launcher, quiet()).expect("tick");
    assert_eq!(report.actions[0].status, WakeStatus::Failed);
    let entry = &wake_state(service, quiet()).requests[&request];
    assert_eq!(entry.status, WakeStatus::Failed);
    assert_eq!(entry.detail.as_deref(), Some("executable_not_found"));
}

#[test]
fn a_targeted_request_is_handled_only_by_its_host() {
    let fixture = Fixture::new();
    let host_a = &fixture.service;
    let host_b = fixture.second_host("data-b");
    let launcher_a = FakeLauncher::default();
    let launcher_b = FakeLauncher::default();
    armed(&fixture.repo(), true, false)
        .save(data_root(host_a))
        .expect("save a");
    armed(&fixture.repo(), false, false)
        .save(data_root(&host_b))
        .expect("save b");
    wake_tick(host_a, &launcher_a, quiet()).expect("advertise a");
    wake_tick(&host_b, &launcher_b, quiet()).expect("advertise b");
    assert_eq!(wake_state(host_a, quiet()).hosts.len(), 2);

    let request = host_a
        .wake_request_human(
            &slug(),
            WakeTrigger::Manual,
            Some(host_b.host().clone()),
            None,
        )
        .expect("request");
    wake_tick(host_a, &launcher_a, quiet()).expect("tick a");
    assert_eq!(launcher_a.count(), 0, "not A's request");
    assert_eq!(
        wake_state(host_a, quiet()).requests[&request].status,
        WakeStatus::Requested
    );
    wake_tick(&host_b, &launcher_b, quiet()).expect("tick b");
    assert_eq!(launcher_b.count(), 1);
    let entry = &wake_state(host_a, quiet()).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.host.as_ref(), Some(host_b.host()));
    wake_tick(host_a, &launcher_a, quiet()).expect("tick a again");
    assert_eq!(launcher_a.count(), 0);
}

#[test]
fn an_untargeted_request_goes_to_the_primary_host_only() {
    let fixture = Fixture::new();
    let host_a = &fixture.service;
    let host_b = fixture.second_host("data-b");
    let launcher_a = FakeLauncher::default();
    let launcher_b = FakeLauncher::default();
    armed(&fixture.repo(), false, false)
        .save(data_root(host_a))
        .expect("save a");
    armed(&fixture.repo(), true, false)
        .save(data_root(&host_b))
        .expect("save b");
    wake_tick(host_a, &launcher_a, quiet()).expect("advertise a");
    wake_tick(&host_b, &launcher_b, quiet()).expect("advertise b");
    let request = host_a
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    wake_tick(host_a, &launcher_a, quiet()).expect("tick a");
    wake_tick(&host_b, &launcher_b, quiet()).expect("tick b");
    wake_tick(host_a, &launcher_a, quiet()).expect("tick a");
    assert_eq!(launcher_a.count() + launcher_b.count(), 1);
    assert_eq!(launcher_b.count(), 1, "the primary host");
    assert_eq!(
        wake_state(host_a, quiet()).requests[&request].host.as_ref(),
        Some(host_b.host())
    );
}

fn post(service: &Service, text: &str) -> EventId {
    service
        .mail_post_human(
            &slug(),
            None,
            Some("Question".to_owned()),
            None,
            None,
            text.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post")
        .thread_id
}

#[test]
fn threads_wake_the_primary_host_after_the_debounce_and_only_once() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    armed(&fixture.repo(), true, true)
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    assert_eq!(wake_state(service, t0).auto_host(), Some(service.host()));

    let first = post(service, "Can you look at the build?");
    let second = post(service, "And the flaky test.");
    let latest = now();
    let report = wake_tick(service, &launcher, latest.add_seconds(5)).expect("tick");
    assert_eq!(report.deferred[0].reason, "debounce");
    assert_eq!(launcher.count(), 0);
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(launcher.count(), 1, "{report:?}");
    let launch = launcher.launches.borrow()[0].clone();
    assert!(
        launch
            .args
            .last()
            .expect("prompt")
            .contains(&second.to_string()),
        "names the newest Thread"
    );
    assert_eq!(
        report.actions[0].trigger,
        WakeTrigger::Thread {
            thread_id: second.clone()
        }
    );
    let wake = wake_state(service, t0);
    let entry = wake.latest.as_deref().expect("automatic wake");
    assert!(entry.automatic);
    assert_eq!(entry.status, WakeStatus::Started);
    let _ = first;

    launcher.exit_all();
    wake_tick(service, &launcher, t0.add_seconds(3_600)).expect("tick");
    assert_eq!(launcher.count(), 1);
}

#[test]
fn cooldown_concurrency_and_the_hourly_breaker_hold_automatic_wakes_back() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = armed(&fixture.repo(), true, true);
    config.limits = WakeLimits {
        debounce_s: 15,
        cooldown_s: 60,
        max_concurrent_per_project: 1,
        max_wakes_per_hour: 2,
    };
    config.save(data_root(service)).expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");

    post(service, "one");
    wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(launcher.count(), 1);

    post(service, "two");
    let report = wake_tick(service, &launcher, t0.add_seconds(30)).expect("tick");
    assert_eq!(report.deferred[0].reason, "cooldown");
    let report = wake_tick(service, &launcher, t0.add_seconds(120)).expect("tick");
    assert_eq!(
        report.deferred[0].reason, "busy",
        "the first agent still runs"
    );
    assert_eq!(launcher.count(), 1);
    launcher.exit_all();
    wake_tick(service, &launcher, t0.add_seconds(120)).expect("tick");
    assert_eq!(launcher.count(), 2);

    post(service, "three");
    launcher.exit_all();
    let report = wake_tick(service, &launcher, t0.add_seconds(300)).expect("tick");
    assert_eq!(report.deferred[0].reason, "rate_limited", "two per hour");
    assert_eq!(launcher.count(), 2);
    wake_tick(service, &launcher, t0.add_seconds(3_700)).expect("tick");
    assert_eq!(launcher.count(), 3, "the breaker resets after an hour");
}

#[test]
fn only_the_primary_host_wakes_on_its_own() {
    let fixture = Fixture::new();
    let host_a = &fixture.service;
    let host_b = fixture.second_host("data-b");
    let launcher_a = FakeLauncher::default();
    let launcher_b = FakeLauncher::default();
    let mut not_primary = armed(&fixture.repo(), true, true);
    not_primary.primary_for_projects.clear();
    not_primary.save(data_root(host_a)).expect("save a");
    armed(&fixture.repo(), true, true)
        .save(data_root(&host_b))
        .expect("save b");
    let t0 = quiet();
    wake_tick(host_a, &launcher_a, t0).expect("advertise a");
    wake_tick(&host_b, &launcher_b, t0).expect("advertise b");
    post(host_a, "anyone?");
    for _ in 0..3 {
        wake_tick(host_a, &launcher_a, t0).expect("tick a");
        wake_tick(&host_b, &launcher_b, t0).expect("tick b");
    }
    assert_eq!(launcher_a.count(), 0);
    assert_eq!(launcher_b.count(), 1);
}

#[test]
fn plans_never_carry_the_humans_text_and_name_the_project() {
    let project = slug();
    let wake = EventId::parse(REF_ID).expect("id");
    let thread = EventId::parse(REF_ID).expect("thread");
    let herdr = WakeProfileConfig {
        label: "Codex".to_owned(),
        harness: Harness::Codex,
        driver: WakeDriver::Herdr,
        cwd: None,
        executable: None,
        extra_args: Vec::new(),
        projects: Vec::new(),
        auto_wake_threads: false,
    };
    let cwd = Path::new("/tmp/agendar-wake-test");
    let plan = plan_launch(
        "codex",
        &herdr,
        &project,
        cwd,
        &WakeTrigger::Thread { thread_id: thread },
        &wake,
    )
    .expect("plan");
    assert_eq!(plan.program, PathBuf::from("hc"));
    assert_eq!(plan.args[..3], ["run", "--bg", "--no-parent"]);
    let name = &plan.args[4];
    assert!(
        name.len() <= 32 && name.starts_with("agendar-example-"),
        "{name}"
    );
    assert!(plan.args.contains(&format!("AGENDAR_PROJECT={PROJECT}")));
    assert_eq!(plan.args[plan.args.len() - 2], "codex");

    let headless = WakeProfileConfig {
        driver: WakeDriver::CliHeadless,
        ..herdr.clone()
    };
    let plan = plan_launch(
        "codex",
        &headless,
        &project,
        cwd,
        &WakeTrigger::Manual,
        &wake,
    )
    .expect("plan");
    assert_eq!(
        plan.args,
        vec!["exec".to_owned(), bootstrap_prompt(&project, None)]
    );

    let acpx = WakeProfileConfig {
        driver: WakeDriver::Acpx,
        extra_args: vec!["codex".to_owned()],
        ..herdr
    };
    let plan =
        plan_launch("codex", &acpx, &project, cwd, &WakeTrigger::Manual, &wake).expect("plan");
    assert_eq!(plan.program, PathBuf::from("acpx"));
    assert_eq!(plan.args[..3], ["--cwd", "/tmp/agendar-wake-test", "codex"]);
}

#[test]
fn the_local_config_is_validated_and_symlinks_are_refused() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path();
    assert!(WakeConfig::load(root).expect("missing").is_none());
    let sample = WakeConfig::sample();
    assert!(!sample.enabled, "the sample is disabled");
    sample.validate().expect("the sample is valid");

    let mut bad = armed(root, true, false);
    bad.profiles.get_mut("claude").expect("profile").label = "/bin/sh".to_owned();
    assert_eq!(
        bad.validate().expect_err("label").detail(),
        Some("wake_label")
    );
    let mut bad = armed(root, true, false);
    bad.profiles.get_mut("claude").expect("profile").cwd = Some(PathBuf::from("relative"));
    assert_eq!(bad.validate().expect_err("cwd").detail(), Some("wake_cwd"));
    let mut bad = armed(root, true, false);
    bad.profiles.get_mut("claude").expect("profile").extra_args = vec!["a\nb".to_owned()];
    assert_eq!(bad.validate().expect_err("arg").detail(), Some("wake_arg"));
    let mut bad = armed(root, true, false);
    bad.limits.max_wakes_per_hour = 0;
    assert_eq!(
        bad.validate().expect_err("limits").detail(),
        Some("wake_limits")
    );
    let mut bad = armed(root, true, false);
    let profile = bad.profiles.get_mut("claude").expect("profile");
    profile.harness = Harness::Generic;
    assert_eq!(
        bad.validate().expect_err("no command").detail(),
        Some("wake_harness_command")
    );

    fs::write(
        root.join("wake.json"),
        r#"{"v": 1, "enabled": true, "shell": "sh"}"#,
    )
    .expect("write");
    assert_eq!(
        WakeConfig::load(root).expect_err("unknown field").detail(),
        Some("wake_config_malformed")
    );
    fs::write(root.join("wake.json"), r#"{"v": 2}"#).expect("write");
    assert_eq!(
        WakeConfig::load(root).expect_err("version").detail(),
        Some("wake_config_version")
    );
    #[cfg(unix)]
    {
        fs::remove_file(root.join("wake.json")).expect("remove");
        let real = root.join("elsewhere.json");
        fs::write(&real, r#"{"v": 1, "enabled": true}"#).expect("write");
        std::os::unix::fs::symlink(&real, root.join("wake.json")).expect("symlink");
        assert_eq!(
            WakeConfig::load(root).expect_err("symlink").detail(),
            Some("local_state_symlink")
        );
        assert!(!wake_due(root), "a refused config is not enabled");
    }
}

fn herdr_session(
    fixture: &Fixture,
    launcher: &FakeLauncher,
    harness: Harness,
    id: &str,
    terminal: Option<&str>,
) -> SessionId {
    let pid = std::process::id();
    let session = register_session(
        &fixture.service,
        SessionRegistration {
            project: slug(),
            harness,
            harness_session_id: id.to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: fixture.repo(),
            terminal_id: terminal.map(str::to_owned),
        },
    )
    .expect("register");
    launcher.alive.borrow_mut().insert(pid);
    session
}

fn warm(cwd: &Path) -> WakeConfig {
    let mut config = armed(cwd, false, false);
    config.warm_wake_herdr = true;
    config
}

fn with_dispatcher(mut config: WakeConfig, cwd: &Path) -> WakeConfig {
    config.profiles.insert(
        "disp".to_owned(),
        WakeProfileConfig {
            label: "Dispatcher".to_owned(),
            harness: Harness::ClaudeCode,
            driver: WakeDriver::CliHeadless,
            cwd: Some(cwd.to_path_buf()),
            executable: None,
            extra_args: Vec::new(),
            projects: vec![slug()],
            auto_wake_threads: false,
        },
    );
    config.dispatcher_profile = Some("disp".to_owned());
    config
}

fn latest_human_message(service: &Service, thread: &EventId) -> EventId {
    let fresh = service.refresh(now(), false).expect("refresh");
    let thread = &fresh.state.projects[&slug()].mail[thread];
    thread.messages.last().expect("message").id.clone()
}

fn all_lines(service: &Service) -> usize {
    let root = service.vault().root().join("projects").join(PROJECT);
    let mut count = 0;
    for host in fs::read_dir(&root).expect("project").flatten() {
        for file in fs::read_dir(host.path()).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|ext| ext == "jsonl") {
                count += fs::read_to_string(file.path())
                    .unwrap_or_default()
                    .lines()
                    .count();
            }
        }
    }
    count
}

#[test]
fn a_session_remembers_its_herdr_terminal_locally() {
    use agendar_core::runtime::sessions::RuntimeState;
    use agendar_core::runtime::steward::record_session_terminal;
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let session = herdr_session(&fixture, &launcher, Harness::ClaudeCode, "c1", Some(" t5 "));
    let terminal = |service: &Service| {
        RuntimeState::load(service.local(), service.vault())
            .expect("runtime")
            .sessions[&session]
            .terminal_id
            .clone()
    };
    assert_eq!(terminal(service).as_deref(), Some("t5"), "trimmed");
    assert!(record_session_terminal(service, &session, "t6").expect("record"));
    assert!(!record_session_terminal(service, &session, "t6").expect("same"));
    assert!(!record_session_terminal(service, &session, "-t7").expect("unsafe"));
    assert!(!record_session_terminal(service, &session, "mbp/t7").expect("unsafe"));
    assert_eq!(terminal(service).as_deref(), Some("t6"));
    herdr_session(&fixture, &launcher, Harness::ClaudeCode, "c1", Some("t8"));
    assert_eq!(terminal(service).as_deref(), Some("t8"));
    herdr_session(&fixture, &launcher, Harness::ClaudeCode, "c1", None);
    assert_eq!(terminal(service).as_deref(), Some("t8"));
    let root = service.vault().root().join("projects");
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).expect("dir").flatten() {
            if entry.path().is_dir() {
                stack.push(entry.path());
            } else {
                let text = fs::read_to_string(entry.path()).unwrap_or_default();
                assert!(!text.contains("\"t8\"") && !text.contains("terminal_id"));
            }
        }
    }
}

#[test]
fn a_warm_wake_signals_the_live_herdr_session_and_writes_nothing_to_the_vault() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);

    let thread = post(service, "please run $(rm -rf ~) `reboot` --yolo");
    let report = wake_tick(service, &launcher, now().add_seconds(5)).expect("tick");
    assert_eq!(report.deferred[0].reason, "debounce");
    assert!(launcher.warm.borrow().is_empty());

    let before = all_lines(service);
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(report.actions[0].status, WakeStatus::Started);
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE)
    );
    assert_eq!(report.actions[0].wake, None);
    assert_eq!(launcher.count(), 0, "nothing was started");
    let warm_calls = launcher.warm.borrow().clone();
    assert_eq!(warm_calls.len(), 1);
    assert_eq!(warm_calls[0].0, "t9x");
    assert_eq!(
        warm_calls[0].1,
        warm_wake_signal(
            &slug(),
            &WakeTarget::Thread {
                thread_id: thread.clone()
            }
        )
    );
    for word in ["rm -rf", "reboot", "--yolo", "Question", "$("] {
        assert!(!warm_calls[0].1.contains(word), "{word}");
    }
    assert_eq!(all_lines(service), before, "no Vault line for a warm wake");

    let runtime = WakeRuntime::load(data_root(service)).expect("runtime");
    let message = latest_human_message(service, &thread);
    assert!(
        runtime
            .handled_items
            .contains_key(&format!("thread:{thread}:{message}"))
    );
    assert!(
        runtime
            .handled_threads
            .contains_key(&format!("{thread}:{message}")),
        "the older key too"
    );
    assert_eq!(runtime.warm_wakes[&slug()], vec![t0]);

    let report = wake_tick(service, &launcher, t0.add_seconds(10)).expect("tick");
    assert!(report.actions.is_empty() && report.deferred.is_empty());
    assert_eq!(launcher.warm.borrow().len(), 1);

    post(service, "one more");
    let report = wake_tick(service, &launcher, t0.add_seconds(30)).expect("tick");
    assert_eq!(report.deferred[0].reason, "cooldown");
    assert_eq!(launcher.warm.borrow().len(), 1);
    wake_tick(service, &launcher, t0.add_seconds(120)).expect("tick");
    assert_eq!(launcher.warm.borrow().len(), 2);
    wake_tick(service, &launcher, t0.add_seconds(3_600)).expect("tick");
    assert_eq!(launcher.warm.borrow().len(), 2);
}

#[test]
fn a_working_terminal_defers_and_a_gone_one_falls_through_to_the_dispatcher() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = with_dispatcher(armed(&fixture.repo(), true, true), &fixture.repo());
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Busy);
    let thread = post(service, "look at this");

    let before = all_lines(service);
    for _ in 0..2 {
        let report = wake_tick(service, &launcher, t0).expect("tick");
        assert_eq!(report.deferred[0].reason, "working", "{report:?}");
        assert!(report.actions.is_empty());
    }
    assert_eq!(launcher.count(), 0, "never cascades while it works");
    assert_eq!(all_lines(service), before);

    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Unavailable(
        "terminal_not_found".to_owned(),
    ));
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(launcher.count(), 1, "{report:?}");
    let launch = launcher.launches.borrow()[0].clone();
    assert_eq!(launch.profile, "disp");
    assert!(
        launch
            .env
            .contains(&("AGENDAR_WAKE_ROLE".to_owned(), "dispatcher".to_owned()))
    );
    assert_eq!(
        launch.args.last().expect("prompt"),
        &dispatcher_bootstrap_prompt(
            &slug(),
            &WakeTarget::Thread {
                thread_id: thread.clone()
            }
        )
    );
    let wake = wake_state(service, t0);
    let entry = wake.latest.as_deref().expect("automatic wake");
    assert!(entry.automatic);
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some("disp"));
    assert_eq!(
        entry.trigger,
        WakeTrigger::Thread {
            thread_id: thread.clone()
        }
    );
    let runtime = WakeRuntime::load(data_root(service)).expect("runtime");
    assert_eq!(runtime.children.len(), 1, "the dispatcher is tracked");
}

#[test]
fn a_blocked_terminal_defers_as_blocked_and_never_cascades() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = with_dispatcher(armed(&fixture.repo(), true, true), &fixture.repo());
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Blocked);
    post(service, "look at this");

    let before = all_lines(service);
    for _ in 0..2 {
        let report = wake_tick(service, &launcher, t0).expect("tick");
        assert_eq!(report.deferred.len(), 1, "{report:?}");
        assert_eq!(report.deferred[0].reason, "blocked", "{report:?}");
        assert!(report.actions.is_empty());
    }
    assert_eq!(launcher.count(), 0, "never cascades while it is blocked");
    assert_eq!(all_lines(service), before);
    let held = decisions(service)
        .into_iter()
        .rev()
        .find(|entry| entry.kind == WakeDecisionKind::Skipped)
        .expect("held");
    assert_eq!(held.reason, "blocked");
    assert_eq!(held.terminal_id.as_deref(), Some("t9x"));
    assert!(!reasons(service).contains(&"working".to_owned()));
}

#[test]
fn a_request_to_a_blocked_terminal_waits_as_blocked() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = with_dispatcher(armed(&fixture.repo(), true, false), &fixture.repo());
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Blocked);
    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.deferred.len(), 1, "{report:?}");
    assert_eq!(report.deferred[0].reason, "blocked");
    assert!(report.actions.is_empty());
    assert_eq!(launcher.count(), 0, "no dispatcher beside a blocked agent");
    assert_eq!(
        wake_state(service, t0).requests[&request].status,
        WakeStatus::Requested,
        "it waits for a later tick"
    );
    let held = decisions(service).pop().expect("held");
    assert_eq!(held.reason, "blocked");
    assert_eq!(held.terminal_id.as_deref(), Some("t9x"));
    assert_eq!(held.waiting_requests, 1);

    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    wake_tick(service, &launcher, t0.add_seconds(5)).expect("tick");
    assert_eq!(
        wake_state(service, t0).requests[&request].status,
        WakeStatus::Started
    );
}

#[test]
fn a_gone_terminal_gives_way_to_the_next_live_one_before_any_cold_start() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = with_dispatcher(armed(&fixture.repo(), true, true), &fixture.repo());
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    herdr_session(&fixture, &launcher, Harness::Codex, "conv-a", Some("t1aa"));
    tick_clock();
    let later = herdr_session(&fixture, &launcher, Harness::Agy, "conv-b", Some("t1bb"));
    launcher.warm_by_terminal.borrow_mut().insert(
        "t1aa".to_owned(),
        WarmWakeOutcome::Unavailable("terminal_not_found".to_owned()),
    );
    launcher
        .warm_by_terminal
        .borrow_mut()
        .insert("t1bb".to_owned(), WarmWakeOutcome::Delivered);
    post(service, "anyone?");

    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE)
    );
    assert_eq!(
        launcher.count(),
        0,
        "neither the dispatcher nor a cold start"
    );
    let tried: Vec<String> = launcher
        .warm
        .borrow()
        .iter()
        .map(|(terminal, _)| terminal.clone())
        .collect();
    assert_eq!(tried, ["t1aa", "t1bb"]);
    let fired = decisions(service).pop().expect("fired");
    assert_eq!(fired.kind, WakeDecisionKind::WarmFired);
    assert_eq!(fired.terminal_id.as_deref(), Some("t1bb"));

    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    wake_tick(service, &launcher, t0.add_seconds(120)).expect("tick");
    assert_eq!(launcher.count(), 0);
    let entry = &wake_state(service, t0.add_seconds(120)).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some(WARM_WAKE_PROFILE));
    assert_eq!(entry.session.as_ref(), Some(&later));
    assert_eq!(launcher.warm.borrow().len(), 3);

    launcher.warm_by_terminal.borrow_mut().insert(
        "t1bb".to_owned(),
        WarmWakeOutcome::Unavailable("terminal_not_found".to_owned()),
    );
    post(service, "still there?");
    let report = wake_tick(service, &launcher, t0.add_seconds(300)).expect("tick");
    assert_eq!(launcher.count(), 1, "{report:?}");
    assert_eq!(launcher.launches.borrow()[0].profile, "disp");
}

#[test]
fn a_warm_wake_never_types_into_a_session_another_agents_thread_is_not_for() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let lead = herdr_session(&fixture, &launcher, Harness::ClaudeCode, "lead", None);
    tick_clock();
    let worker = herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "worker",
        Some("t1bb"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    let thread = post(service, "Can we deploy?");
    service
        .mail_ack_agent(&slug(), &lead, &thread, None, None, None)
        .expect("ack");
    service
        .mail_post_human(
            &slug(),
            Some(&thread),
            None,
            None,
            None,
            "yes, deploy".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("reply");
    let soon = now().add_seconds(120);
    wake_tick(service, &launcher, soon).expect("tick");
    assert!(launcher.warm.borrow().is_empty(), "it waits for the lead");

    let own = post(service, "Worker, look");
    service
        .mail_ack_agent(&slug(), &worker, &own, None, None, None)
        .expect("ack");
    service
        .mail_post_human(
            &slug(),
            Some(&own),
            None,
            None,
            None,
            "and this".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("reply");
    wake_tick(service, &launcher, soon.add_seconds(120)).expect("tick");
    let warm = launcher.warm.borrow().clone();
    assert_eq!(warm.len(), 1);
    assert!(warm[0].1.contains(own.as_str()), "{}", warm[0].1);
    let handled = WakeRuntime::load(data_root(service))
        .expect("runtime")
        .handled_items;
    let has = |id: &EventId| handled.keys().any(|key| key.contains(id.as_str()));
    assert!(has(&own) && !has(&thread));
}

#[test]
fn a_request_for_an_unowned_thread_tries_the_agent_asked_first() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = armed(&fixture.repo(), true, false);
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    wake_tick(service, &launcher, quiet()).expect("advertise");
    let asked = herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-a",
        Some("t1aa"),
    );
    tick_clock();
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-b",
        Some("t1bb"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    let thread = post(service, "anyone?");
    let request = service
        .wake_request_human(
            &slug(),
            WakeTrigger::Thread { thread_id: thread },
            None,
            None,
        )
        .expect("request");
    let later = now().add_seconds(60);
    wake_tick(service, &launcher, later).expect("tick");
    let entry = &wake_state(service, later).requests[&request];
    assert_eq!(entry.session.as_ref(), Some(&asked), "{entry:?}");
    assert_eq!(launcher.warm.borrow()[0].0, "t1aa");
}

#[test]
fn the_dispatcher_ignores_an_idle_live_agent_but_waits_for_a_working_one() {
    use agendar_core::runtime::presence::{self, Observation, PresenceState, Sighting};
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    with_dispatcher(armed(&fixture.repo(), true, true), &fixture.repo())
        .save(data_root(service))
        .expect("save");
    let start = now();
    wake_tick(service, &launcher, start).expect("advertise");
    post(service, "are you there?");
    let at = now().add_seconds(30);
    let state = service.refresh(at, false).expect("refresh").state.projects[&slug()].clone();
    assert!(
        agent_live(&state),
        "the declaring session reported moments ago"
    );

    let observe = |observation: PresenceState| {
        presence::record_with(
            data_root(service),
            &Sighting {
                key: "claude_code:agent-one",
                harness: Harness::ClaudeCode,
                cwd: &fixture.repo(),
                pid: None,
                observation: Observation::State(observation),
                session: Some(fixture.session.clone()),
                owner_pid: None,
                context: None,
                now: at,
            },
            None::<fn(agendar_core::model::SessionObserved) -> agendar_core::Result<()>>,
        )
        .expect("presence");
    };
    observe(PresenceState::Working);
    let report = wake_tick(service, &launcher, at).expect("tick");
    assert_eq!(report.deferred[0].reason, "working", "{report:?}");
    assert_eq!(launcher.count(), 0);

    observe(PresenceState::Waiting);
    let report = wake_tick(service, &launcher, at).expect("tick");
    assert_eq!(launcher.count(), 1, "{report:?}");
    assert_eq!(launcher.launches.borrow()[0].profile, "disp");

    let entry = wake_state(service, at)
        .hosts
        .into_iter()
        .find(|entry| &entry.host == service.host())
        .expect("armed");
    assert!(
        entry
            .profiles
            .iter()
            .any(|profile| profile.id == "disp" && profile.auto_wake_threads)
    );
}

#[test]
fn a_manual_request_is_settled_by_a_warm_wake_or_the_dispatcher() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let mut config = with_dispatcher(armed(&fixture.repo(), true, false), &fixture.repo());
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    let herdr = herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);

    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE)
    );
    assert_eq!(launcher.count(), 0);
    let entry = &wake_state(service, t0).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some(WARM_WAKE_PROFILE));
    assert_eq!(entry.session.as_ref(), Some(&herdr));

    launcher.exit_all();
    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    let report = wake_tick(service, &launcher, t0.add_seconds(120)).expect("tick");
    assert_eq!(launcher.count(), 1, "{report:?}");
    assert_eq!(launcher.launches.borrow()[0].profile, "disp");
    let entry = &wake_state(service, t0.add_seconds(120)).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some("disp"));

    launcher.exit_all();
    let request = service
        .wake_request_human(
            &slug(),
            WakeTrigger::Manual,
            None,
            Some("claude".to_owned()),
        )
        .expect("request");
    wake_tick(service, &launcher, t0.add_seconds(300)).expect("tick");
    assert_eq!(launcher.count(), 2);
    let launch = launcher.launches.borrow()[1].clone();
    assert_eq!(launch.profile, "claude");
    assert!(!launch.env.iter().any(|(key, _)| key == "AGENDAR_WAKE_ROLE"));
    let _ = request;
}

#[test]
fn a_warm_wake_never_starts_another_agent_on_the_answer_of_one_that_is_gone() {
    use agendar_core::model::{DecisionCard, Mode, NodePath, OptionId, PlanFeature};
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let node = NodePath::parse("core/wake").expect("node");
    let patch: PlanFeature = serde_json::from_value(json!({
        "title": "Wake", "slice": "core", "demo_kind": "cli_transcript"
    }))
    .expect("feature");
    let asker = herdr_session(&fixture, &launcher, Harness::Agy, "asker", None);
    service
        .declare_feature(&slug(), &asker, node.clone(), patch, None)
        .expect("declare");
    let card: DecisionCard = serde_json::from_value(support::card()).expect("card");
    let ask = service
        .ask(&slug(), &asker, &node, card, Mode::Ask, None)
        .expect("ask")
        .ask_id;
    service
        .answer_decision(
            &slug(),
            &ask,
            &OptionId::parse("a").expect("option"),
            None,
            None,
            None,
        )
        .expect("answer");
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "idle",
        Some("t1bb"),
    );
    assert!(agendar_core::runtime::steward::end_exited_session(service, &asker).expect("end"));
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    let later = now().add_seconds(600);
    assert_eq!(
        waiting_items(
            &service.export_state(later).expect("state").projects[&slug()],
            later
        )
        .len(),
        1,
        "the answer still waits"
    );
    wake_tick(service, &launcher, later).expect("tick");
    assert!(launcher.warm.borrow().is_empty());

    post(service, "anyone?");
    wake_tick(service, &launcher, now().add_seconds(720)).expect("tick");
    assert_eq!(launcher.warm.borrow().len(), 1);
}

#[test]
fn answers_and_send_backs_wait_and_inspect_maps_the_local_sessions() {
    use agendar_core::model::{
        Agent, BlobRef, CliTranscriptDemo, DecisionCard, Delivery, Demo, Disclosure, EtaRange,
        Mode, NodePath, OptionId, PlanFeature, ReviewVerdict, Seconds, Sha256,
    };
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    let node = NodePath::parse("core/wake").expect("node");
    let patch: PlanFeature = serde_json::from_value(json!({
        "title": "Wake", "slice": "core", "demo_kind": "cli_transcript"
    }))
    .expect("feature");
    service
        .declare_feature(&slug(), &fixture.session, node.clone(), patch, None)
        .expect("declare");
    let started = service
        .progress_started(
            &slug(),
            &fixture.session,
            &node,
            EtaRange {
                min_s: Seconds::new(600).expect("min"),
                max_s: Seconds::new(1_200).expect("max"),
            },
            None,
            None,
        )
        .expect("start");
    let attempt = EventId::parse(started["attempt"].as_str().expect("attempt")).expect("id");
    let card: DecisionCard = serde_json::from_value(support::card()).expect("card");
    let ask = service
        .ask(&slug(), &fixture.session, &node, card, Mode::Ask, None)
        .expect("ask")
        .ask_id;
    let answer = service
        .answer_decision(
            &slug(),
            &ask,
            &OptionId::parse("a").expect("option"),
            None,
            None,
            None,
        )
        .expect("answer");
    let bytes = b"demo transcript\n";
    let body = Delivery {
        agent: Agent {
            session: fixture.session.clone(),
            harness: Harness::Generic,
        },
        name: "Wake".to_owned(),
        demos: vec![Demo::CliTranscript(CliTranscriptDemo {
            blob: BlobRef {
                host: service.host().clone(),
                sha256: Sha256::from_bytes(bytes),
                ext: agendar_core::model::BlobExt::Txt,
                bytes: bytes.len() as u64,
            },
            check: None,
        })],
        criteria: Vec::new(),
        disclosure: Disclosure {
            proven: vec!["Ran it".to_owned()],
            not_proven_yet: Vec::new(),
            faked_for_now: Vec::new(),
        },
        replies: Vec::new(),
    };
    let delivered = service
        .deliver(
            &slug(),
            &fixture.session,
            &node,
            &attempt,
            None,
            None,
            body,
            None,
        )
        .expect("deliver");
    let delivery = EventId::parse(delivered["event_id"].as_str().expect("event")).expect("id");
    let (review, _) = service
        .review_delivery(
            &slug(),
            &node,
            &delivery,
            ReviewVerdict::SendBack,
            Some("secret words".to_owned()),
            None,
            Vec::new(),
            Vec::new(),
        )
        .expect("send back");
    let thread = post(service, "hello");

    let at = now();
    let state = service.refresh(at, false).expect("refresh").state.projects[&slug()].clone();
    let items = waiting_items(&state, at);
    let find = |prefix: &str| {
        items
            .iter()
            .find(|item| item.key.starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix} in {items:?}"))
            .clone()
    };
    let answer_item = find("answer:");
    assert_eq!(answer_item.key, format!("answer:{ask}:{answer}"));
    assert_eq!(answer_item.owner_session.as_ref(), Some(&fixture.session));
    let verdict = find("verdict:");
    assert_eq!(verdict.key, format!("verdict:{delivery}:{review}"));
    assert_eq!(verdict.owner_session.as_ref(), Some(&fixture.session));
    assert!(
        find("thread:")
            .key
            .starts_with(&format!("thread:{thread}:"))
    );
    let later = at.add_seconds(2 * 60 * 60);
    assert!(
        waiting_items(&state, later)
            .iter()
            .all(|item| item.key.starts_with("thread:"))
    );
    let answer_target = WakeTarget::Answer {
        ask_id: ask.clone(),
        answer_id: answer.clone(),
    };
    assert!(warm_wake_signal(&slug(), &answer_target).contains(&ask.to_string()));
    assert_eq!(answer_target.trigger(), WakeTrigger::Manual);

    let mut config = with_dispatcher(armed(&fixture.repo(), true, true), &fixture.repo());
    config.warm_wake_herdr = true;
    config.save(data_root(service)).expect("save");
    let closed = herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-9",
        Some("t3"),
    );
    launcher.exit_all();
    let before = all_lines(service);
    let report = inspect_wake(service, &slug(), &launcher, at).expect("inspect");
    assert_eq!(all_lines(service), before, "read-only");
    assert_eq!(report.waiting.threads.len(), 1);
    assert_eq!(report.waiting.answers.len(), 1);
    assert_eq!(report.waiting.verdicts.len(), 1);
    let listed = report
        .sessions
        .iter()
        .find(|session| session.session_id == closed)
        .expect("listed");
    assert!(!listed.alive && listed.resumable);
    assert_eq!(listed.terminal_id.as_deref(), Some("t3"));
    assert_eq!(
        listed.resume_command,
        Some(vec![
            "claude".to_owned(),
            "--resume".to_owned(),
            "conv-9".to_owned()
        ])
    );
    let generic = report
        .sessions
        .iter()
        .find(|session| session.session_id == fixture.session)
        .expect("listed");
    assert!(generic.resume_command.is_none() && !generic.resumable);
    assert!(generic.last_event_ts.is_some());
    assert_eq!(report.sessions[0].session_id, closed, "resumable first");
    assert!(
        report
            .profiles
            .iter()
            .any(|profile| profile.id == "disp" && profile.is_dispatcher)
    );
    let text = serde_json::to_string(&report).expect("json");
    for word in ["hello", "secret words", "Question"] {
        assert!(!text.contains(word), "no human text: {word}");
    }

    launcher.exit_all();
    let tick_at = at.add_seconds(60);
    let report = wake_tick(service, &launcher, tick_at).expect("advertise");
    let report = if report.actions.is_empty() {
        wake_tick(service, &launcher, tick_at).expect("tick")
    } else {
        report
    };
    assert_eq!(launcher.count(), 1, "{report:?}");
    let runtime = WakeRuntime::load(data_root(service)).expect("runtime");
    assert!(runtime.handled_items.contains_key(&answer_item.key));
    assert!(runtime.handled_items.contains_key(&verdict.key));

    let replacement = herdr_session(&fixture, &launcher, Harness::Generic, "agent-two", None);
    assert_ne!(replacement, fixture.session);
    service
        .ack(&slug(), &replacement, &answer, Vec::new(), None)
        .expect("ack by the replacement");
    let acked_at = now();
    let state = service
        .refresh(acked_at, false)
        .expect("refresh")
        .state
        .projects[&slug()]
        .clone();
    let decision = &state.decisions[&ask];
    assert_eq!(decision.applied_answer.as_ref(), Some(&answer));
    assert!(!decision.applied_sessions.contains(&fixture.session));
    assert!(
        waiting_items(&state, acked_at)
            .iter()
            .all(|item| !item.key.starts_with("answer:")),
        "an acked answer stops waiting"
    );
}

#[test]
fn the_dispatcher_must_be_a_profile_and_old_files_still_load() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path();
    let mut config = armed(root, true, true);
    config.dispatcher_profile = Some("nope".to_owned());
    let error = config.validate().expect_err("missing dispatcher");
    assert_eq!(error.detail(), Some("wake_dispatcher_missing"));
    config.dispatcher_profile = Some("claude".to_owned());
    config.validate().expect("valid");

    let plain = serde_json::to_value(armed(root, true, true)).expect("json");
    assert!(plain.get("warm_wake_herdr").is_none());
    assert!(plain.get("dispatcher_profile").is_none());
    fs::write(
        root.join("wake.json"),
        r#"{"v": 1, "enabled": true, "warm_wake_herdr": true}"#,
    )
    .expect("write");
    assert!(
        WakeConfig::load(root)
            .expect("load")
            .expect("some")
            .warm_wake_herdr
    );

    fs::write(
        root.join("wake_state.json"),
        r#"{"v": 1, "handled_threads": {"a:b": "2026-11-01T00:00:00.000Z"}}"#,
    )
    .expect("write");
    let runtime = WakeRuntime::load(root).expect("old state");
    assert!(runtime.handled_items.is_empty() && runtime.warm_wakes.is_empty());
    let back = serde_json::to_value(&runtime).expect("json");
    assert!(back.get("handled_items").is_none() && back.get("warm_wakes").is_none());
}

#[test]
fn a_dispatcher_plan_carries_its_role_on_every_driver() {
    let project = slug();
    let wake = EventId::parse(&uid(42)).expect("wake");
    let target = WakeTarget::Verdict {
        delivery_id: EventId::parse(&uid(43)).expect("delivery"),
        review_id: EventId::parse(&uid(44)).expect("review"),
    };
    let profile = WakeProfileConfig {
        label: "Dispatcher".to_owned(),
        harness: Harness::Agy,
        driver: WakeDriver::Herdr,
        cwd: None,
        executable: None,
        extra_args: Vec::new(),
        projects: Vec::new(),
        auto_wake_threads: false,
    };
    let cwd = Path::new("/tmp/agendar-wake-test");
    let plan =
        plan_dispatcher_launch("disp", &profile, &project, cwd, &target, &wake).expect("plan");
    assert_eq!(plan.program, PathBuf::from("hc"));
    let env_at = plan.args.iter().position(|arg| arg == "env").expect("env");
    assert_eq!(
        plan.args[env_at..env_at + 4],
        [
            "env".to_owned(),
            format!("AGENDAR_PROJECT={PROJECT}"),
            "AGENDAR_WAKE_ROLE=dispatcher".to_owned(),
            "agy".to_owned()
        ]
    );
    let prompt = plan.args.last().expect("prompt");
    assert_eq!(prompt, &dispatcher_bootstrap_prompt(&project, &target));
    assert!(prompt.contains("agendar wake inspect --project"));
    assert!(prompt.contains(&uid(43)));
    let cold =
        plan_launch("disp", &profile, &project, cwd, &WakeTrigger::Manual, &wake).expect("cold");
    assert!(
        !cold
            .args
            .iter()
            .any(|arg| arg.contains("AGENDAR_WAKE_ROLE"))
    );
    assert_eq!(cold.env.len(), 1);
    let mut headless = profile;
    headless.driver = WakeDriver::CliHeadless;
    let plan =
        plan_dispatcher_launch("disp", &headless, &project, cwd, &target, &wake).expect("plan");
    assert_eq!(plan.args[0], "-p");
    assert!(
        plan.env
            .contains(&("AGENDAR_WAKE_ROLE".to_owned(), "dispatcher".to_owned()))
    );
}

fn found_terminal(
    address: &str,
    foreground_pid: Option<u32>,
    status: &str,
    status_ms: i64,
    cwd: &Path,
) -> HerdrTerminal {
    HerdrTerminal {
        address: address.to_owned(),
        agent: Some("antigravity".to_owned()),
        cwd: Some(cwd.to_string_lossy().into_owned()),
        status: Some(status.to_owned()),
        pid: foreground_pid.map(|pid| pid.wrapping_add(100_000)),
        foreground_pid,
        status_ms: Some(status_ms),
    }
}

fn recorded_terminal(service: &Service, session: &SessionId) -> Option<String> {
    use agendar_core::runtime::sessions::RuntimeState;
    RuntimeState::load(service.local(), service.vault())
        .expect("runtime")
        .sessions[session]
        .terminal_id
        .clone()
}

fn same_folder(left: &Path, right: &Path) -> bool {
    left.canonicalize().ok() == right.canonicalize().ok()
}

fn tick_clock() {
    std::thread::sleep(std::time::Duration::from_millis(5));
}

#[test]
fn a_live_session_without_a_terminal_is_found_by_its_process_and_remembered() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    let session = herdr_session(&fixture, &launcher, Harness::Agy, "conv-agy", None);
    assert_eq!(recorded_terminal(service, &session), None);
    let pid = std::process::id();
    *launcher.discovered.borrow_mut() = vec![
        found_terminal("t1zz", Some(pid + 1), "idle", 9_000, &fixture.repo()),
        found_terminal("t1kb", Some(pid), "done", 1_000, &fixture.repo()),
    ];
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);

    let thread = post(service, "a reply in the Thread");
    let before = all_lines(service);
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE)
    );
    assert_eq!(
        launcher.warm.borrow().clone(),
        vec![(
            "t1kb".to_owned(),
            warm_wake_signal(
                &slug(),
                &WakeTarget::Thread {
                    thread_id: thread.clone()
                }
            )
        )]
    );
    assert_eq!(launcher.count(), 0);
    assert_eq!(all_lines(service), before, "no Vault line for a warm wake");
    let discoveries = launcher.discoveries.borrow().clone();
    assert_eq!(discoveries.len(), 1);
    assert!(
        discoveries[0]
            .iter()
            .any(|cwd| same_folder(cwd, &fixture.repo())),
        "{discoveries:?}"
    );
    assert_eq!(
        recorded_terminal(service, &session).as_deref(),
        Some("t1kb")
    );

    post(service, "one more");
    let report = wake_tick(service, &launcher, t0.add_seconds(120)).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(launcher.warm.borrow().len(), 2);
    assert_eq!(launcher.warm.borrow()[1].0, "t1kb");
    assert_eq!(launcher.discoveries.borrow().len(), 1, "fast path");
}

#[cfg(unix)]
#[test]
fn a_thread_follows_its_decisions_step_to_the_session_that_holds_it() {
    use agendar_core::model::{DecisionCard, EtaRange, Mode, NodePath, PlanFeature, Seconds};
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");

    let node = NodePath::parse("core/wake").expect("node");
    let patch: PlanFeature = serde_json::from_value(json!({
        "title": "Wake", "slice": "core", "demo_kind": "cli_transcript"
    }))
    .expect("feature");
    service
        .declare_feature(&slug(), &fixture.session, node.clone(), patch, None)
        .expect("declare");
    service
        .progress_started(
            &slug(),
            &fixture.session,
            &node,
            EtaRange {
                min_s: Seconds::new(600).expect("min"),
                max_s: Seconds::new(1_200).expect("max"),
            },
            None,
            None,
        )
        .expect("start");
    let card: DecisionCard = serde_json::from_value(support::card()).expect("card");
    let ask = service
        .ask(&slug(), &fixture.session, &node, card, Mode::Ask, None)
        .expect("ask")
        .ask_id;
    let holder = herdr_session(
        &fixture,
        &launcher,
        Harness::Generic,
        "agent-one",
        Some("t1kb"),
    );
    assert_eq!(holder, fixture.session);

    let mut author_process = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let author_pid = author_process.id();
    let author = register_session(
        service,
        SessionRegistration {
            project: slug(),
            harness: Harness::Agy,
            harness_session_id: "conv-author".to_owned(),
            pid: author_pid,
            process_start: process_identity(author_pid).expect("identity"),
            repo_root: fixture.repo(),
            terminal_id: Some("t1au".to_owned()),
        },
    )
    .expect("register author");
    let thread = post(service, "# PageTurn");
    let link = service
        .resolve_decision_artifact(&slug(), &ask)
        .expect("decision link");
    service
        .mail_reply_agent(
            &slug(),
            &author,
            &thread,
            "See the decision.".to_owned(),
            Vec::new(),
            vec![link],
            false,
            None,
        )
        .expect("agent reply");
    let _ = author_process.kill();
    let _ = author_process.wait();

    tick_clock();
    let newer = herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-new",
        Some("t1g0"),
    );
    tick_clock();
    service
        .mail_post_human(
            &slug(),
            Some(&thread),
            None,
            None,
            None,
            "a reply".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human reply");

    let state = service.refresh(t0, false).expect("refresh").state.projects[&slug()].clone();
    assert!(
        state.sessions[&newer].last_event_ts > state.sessions[&holder].last_event_ts,
        "recency alone would pick the newer session"
    );
    let item = waiting_items(&state, t0)
        .into_iter()
        .find(|item| item.key.starts_with(&format!("thread:{thread}:")))
        .expect("the Thread waits");
    assert_eq!(item.owner_session.as_ref(), Some(&holder), "not the author");

    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    let warm_calls = launcher.warm.borrow().clone();
    assert_eq!(warm_calls.len(), 1);
    assert_eq!(warm_calls[0].0, "t1kb", "the session holding the step");
}

#[test]
fn without_an_owner_the_most_recently_active_session_is_woken() {
    use agendar_core::model::{NodePath, PlanFeature};
    use agendar_core::runtime::sessions::RuntimeState;
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    let earlier = herdr_session(&fixture, &launcher, Harness::Agy, "conv-old", Some("t1kb"));
    tick_clock();
    let later = herdr_session(&fixture, &launcher, Harness::Agy, "conv-late", Some("t1g0"));
    tick_clock();
    let patch: PlanFeature = serde_json::from_value(json!({
        "title": "Other", "slice": "core", "demo_kind": "cli_transcript"
    }))
    .expect("feature");
    service
        .declare_feature(
            &slug(),
            &earlier,
            NodePath::parse("core/other").expect("node"),
            patch,
            None,
        )
        .expect("declare");
    let runtime = RuntimeState::load(service.local(), service.vault()).expect("runtime");
    assert!(runtime.sessions[&earlier].registered_at < runtime.sessions[&later].registered_at);
    let state = service.refresh(t0, false).expect("refresh").state.projects[&slug()].clone();
    assert!(state.sessions[&earlier].last_event_ts > state.sessions[&later].last_event_ts);

    let thread = post(service, "anyone?");
    let fresh = service.refresh(t0, false).expect("refresh").state.projects[&slug()].clone();
    assert_eq!(fresh.mail[&thread].target_session, None);
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(launcher.warm.borrow()[0].0, "t1kb", "most recently active");
}

#[test]
fn an_unregistered_herdr_agent_is_woken_and_inspect_reports_terminals_read_only() {
    use agendar_core::runtime::local_state::Config;
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    Config::map_repo(data_root(service), &fixture.repo(), &slug()).expect("link");
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");
    *launcher.discovered.borrow_mut() = vec![
        found_terminal("t7u", Some(4_242), "done", 2_000, &fixture.repo()),
        found_terminal("t7v", Some(4_243), "silent", 9_000, &fixture.repo()),
        found_terminal("t7w", Some(4_244), "idle", 1_000, &fixture.repo()),
        found_terminal("t7x", Some(4_245), "error", 8_000, &fixture.repo()),
    ];
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    let thread = post(service, "is anyone here?");
    let before = all_lines(service);
    let report = wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE)
    );
    assert_eq!(
        launcher.warm.borrow().clone(),
        vec![(
            "t7u".to_owned(),
            warm_wake_signal(
                &slug(),
                &WakeTarget::Thread {
                    thread_id: thread.clone()
                }
            )
        )],
        "the newest status at rest or at work; silent and error are skipped"
    );
    assert_eq!(launcher.count(), 0);
    assert_eq!(all_lines(service), before);
    let discoveries = launcher.discoveries.borrow().clone();
    assert!(
        discoveries[0]
            .iter()
            .any(|cwd| same_folder(cwd, &fixture.repo())),
        "the linked repository: {discoveries:?}"
    );

    let pid = std::process::id();
    launcher.alive.borrow_mut().insert(pid);
    launcher.discovered.borrow_mut().push(found_terminal(
        "t7s",
        Some(pid),
        "idle",
        500,
        &fixture.repo(),
    ));
    assert_eq!(recorded_terminal(service, &fixture.session), None);
    let lines = all_lines(service);
    let report = inspect_wake(service, &slug(), &launcher, now()).expect("inspect");
    assert_eq!(all_lines(service), lines, "read-only");
    assert_eq!(
        recorded_terminal(service, &fixture.session),
        None,
        "runtime.sqlite untouched"
    );
    let addresses: Vec<&str> = report
        .herdr_terminals
        .iter()
        .map(|terminal| terminal.address.as_str())
        .collect();
    assert_eq!(addresses, ["t7u", "t7v", "t7w", "t7x", "t7s"]);
    let listed = report
        .sessions
        .iter()
        .find(|session| session.session_id == fixture.session)
        .expect("listed");
    assert!(listed.alive);
    assert_eq!(listed.terminal_id.as_deref(), Some("t7s"));
    let text = serde_json::to_value(&report).expect("json");
    assert_eq!(text["herdr_terminals"][4]["foreground_pid"], json!(pid));
    assert_eq!(text["herdr_terminals"][4]["status"], json!("idle"));
}

fn warm_with_profile(cwd: &Path, id: &str, harness: Harness) -> WakeConfig {
    let mut config = armed(cwd, true, false);
    config.warm_wake_herdr = true;
    config.profiles.insert(
        id.to_owned(),
        WakeProfileConfig {
            label: id.to_owned(),
            harness,
            driver: WakeDriver::CliHeadless,
            cwd: Some(cwd.to_path_buf()),
            executable: None,
            extra_args: Vec::new(),
            projects: vec![slug()],
            auto_wake_threads: false,
        },
    );
    config
}

fn agent_terminal(
    address: &str,
    agent: &str,
    pid: Option<u32>,
    ms: i64,
    cwd: &Path,
) -> HerdrTerminal {
    HerdrTerminal {
        agent: Some(agent.to_owned()),
        ..found_terminal(address, pid, "idle", ms, cwd)
    }
}

fn named_request(service: &Service, profile: &str) -> EventId {
    service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, Some(profile.to_owned()))
        .expect("request")
}

#[test]
fn a_named_profile_warm_wakes_a_live_herdr_session_of_its_harness_live_or_quiet() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm_with_profile(&fixture.repo(), "agy", Harness::Agy)
        .save(data_root(service))
        .expect("save");
    let start = now();
    wake_tick(service, &launcher, start).expect("advertise");
    let herdr = herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);

    let state = service.refresh(start, false).expect("refresh");
    assert!(agent_live(&state.state.projects[&slug()]));
    let request = named_request(service, "claude");
    let report = wake_tick(service, &launcher, start).expect("tick");
    assert_eq!(report.actions.len(), 1, "{report:?}");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE)
    );
    assert_eq!(launcher.count(), 0, "no second agent");
    assert_eq!(launcher.warm.borrow().len(), 1);
    assert_eq!(launcher.warm.borrow()[0].0, "t9x");
    let entry = &wake_state(service, start).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some(WARM_WAKE_PROFILE));
    assert_eq!(entry.session.as_ref(), Some(&herdr));

    let later = quiet();
    let state = service.refresh(later, false).expect("refresh");
    assert!(!agent_live(&state.state.projects[&slug()]));
    let request = named_request(service, "claude");
    let report = wake_tick(service, &launcher, later).expect("tick");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE),
        "{report:?}"
    );
    assert_eq!(launcher.count(), 0, "no duplicate terminal");
    assert_eq!(launcher.warm.borrow().len(), 2);
    let entry = &wake_state(service, later).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.session.as_ref(), Some(&herdr));

    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Busy);
    let request = named_request(service, "claude");
    let report = wake_tick(service, &launcher, later).expect("tick");
    assert_eq!(report.deferred[0].reason, "working", "{report:?}");
    assert_eq!(launcher.count(), 0);
    let entry = &wake_state(service, later).requests[&request];
    assert_eq!(entry.status, WakeStatus::Requested);
}

#[test]
fn a_named_profile_never_warm_wakes_another_harness() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm_with_profile(&fixture.repo(), "codex", Harness::Codex)
        .save(data_root(service))
        .expect("save");
    let later = quiet();
    wake_tick(service, &launcher, later).expect("advertise");
    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.discovered.borrow_mut() = vec![agent_terminal(
        "t9x",
        "claude",
        Some(std::process::id()),
        9_000,
        &fixture.repo(),
    )];
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);

    let request = named_request(service, "codex");
    let report = wake_tick(service, &launcher, later).expect("tick");
    assert!(
        launcher.warm.borrow().is_empty(),
        "the Claude session is left alone"
    );
    assert_eq!(launcher.count(), 1, "{report:?}");
    assert_eq!(launcher.launches.borrow()[0].profile, "codex");
    let entry = &wake_state(service, later).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some("codex"));
}

#[test]
fn a_named_profile_warm_wakes_an_unregistered_herdr_agent_of_its_harness() {
    use agendar_core::runtime::local_state::Config;
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    Config::map_repo(data_root(service), &fixture.repo(), &slug()).expect("link");
    warm_with_profile(&fixture.repo(), "agy", Harness::Agy)
        .save(data_root(service))
        .expect("save");
    let later = quiet();
    wake_tick(service, &launcher, later).expect("advertise");
    *launcher.discovered.borrow_mut() = vec![
        agent_terminal("t7a", "agy", Some(4_242), 1_000, &fixture.repo()),
        agent_terminal("t7c", "claude", Some(4_243), 9_000, &fixture.repo()),
    ];
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);

    let request = named_request(service, "agy");
    let report = wake_tick(service, &launcher, later).expect("tick");
    assert_eq!(
        report.actions[0].profile.as_deref(),
        Some(WARM_WAKE_PROFILE),
        "{report:?}"
    );
    assert_eq!(launcher.count(), 0);
    let warm_calls = launcher.warm.borrow().clone();
    assert_eq!(warm_calls.len(), 1);
    assert_eq!(
        warm_calls[0].0, "t7a",
        "the agy terminal, not the newer Claude one"
    );
    let entry = &wake_state(service, later).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some(WARM_WAKE_PROFILE));
    assert_eq!(entry.session, None);

    *launcher.discovered.borrow_mut() = vec![agent_terminal(
        "t7c",
        "claude",
        Some(4_243),
        9_000,
        &fixture.repo(),
    )];
    let request = named_request(service, "agy");
    wake_tick(service, &launcher, later.add_seconds(600)).expect("tick");
    assert_eq!(launcher.warm.borrow().len(), 1, "no warm wake of Claude");
    assert_eq!(launcher.count(), 1);
    assert_eq!(launcher.launches.borrow()[0].profile, "agy");
    let entry = &wake_state(service, later.add_seconds(600)).requests[&request];
    assert_eq!(entry.status, WakeStatus::Started);
    assert_eq!(entry.profile.as_deref(), Some("agy"));
}

fn decisions(service: &Service) -> Vec<WakeDecisionEntry> {
    let mut found = recent_wake_decisions(data_root(service), Some(&slug()), 100);
    found.reverse();
    found
}

fn reasons(service: &Service) -> Vec<String> {
    decisions(service)
        .into_iter()
        .map(|entry| entry.reason)
        .collect()
}

#[test]
fn the_decision_log_follows_a_warm_only_project_until_a_terminal_takes_it() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    warm(&fixture.repo())
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    for _ in 0..3 {
        wake_tick(service, &launcher, t0).expect("idle tick");
    }
    assert!(
        !data_root(service).join(WAKE_LOG_DIR).exists(),
        "an idle host writes no decision"
    );

    let thread = post(service, "anyone there?");
    for _ in 0..3 {
        wake_tick(service, &launcher, now().add_seconds(5)).expect("tick");
    }
    assert_eq!(reasons(service), vec!["debounce"]);
    let first = &decisions(service)[0];
    assert_eq!(first.kind, WakeDecisionKind::Skipped);
    assert_eq!(
        (
            first.waiting_threads,
            first.waiting_asks,
            first.waiting_requests
        ),
        (1, 0, 0)
    );

    for _ in 0..4 {
        let report = wake_tick(service, &launcher, t0).expect("tick");
        assert!(report.actions.is_empty(), "{report:?}");
    }
    assert_eq!(reasons(service), vec!["debounce", "no_live_terminal"]);
    let held = decisions(service)[1].clone();
    assert_eq!(held.detail.as_deref(), Some("cold_not_enabled"));
    assert_eq!(held.terminal_id, None);

    herdr_session(
        &fixture,
        &launcher,
        Harness::ClaudeCode,
        "conv-1",
        Some("t9x"),
    );
    *launcher.warm_outcome.borrow_mut() = Some(WarmWakeOutcome::Delivered);
    wake_tick(service, &launcher, t0).expect("tick");
    let fired = decisions(service)[2].clone();
    assert_eq!(fired.kind, WakeDecisionKind::WarmFired);
    assert_eq!(fired.reason, "warm_herdr_sent");
    assert_eq!(fired.terminal_id.as_deref(), Some("t9x"));
    assert_eq!(fired.profile.as_deref(), Some(WARM_WAKE_PROFILE));
    assert_eq!(fired.detail, Some(format!("thread:{thread}")));
    assert_eq!(fired.ts, t0.canonical());

    for step in 1..=4 {
        wake_tick(service, &launcher, t0.add_seconds(step * 5)).expect("tick");
    }
    assert_eq!(
        reasons(service),
        vec![
            "debounce",
            "no_live_terminal",
            "warm_herdr_sent",
            "waiting_cleared"
        ]
    );

    let logs = data_root(service).join(WAKE_LOG_DIR);
    for file in fs::read_dir(&logs).expect("logs").flatten() {
        let text = fs::read_to_string(file.path()).unwrap_or_default();
        assert!(!text.contains("anyone"), "{}", file.path().display());
    }

    let report = inspect_wake(service, &slug(), &launcher, t0.add_seconds(30)).expect("inspect");
    assert_eq!(report.mode, ProjectWakeMode::WarmOnly);
    let replay: Vec<&str> = report
        .recent_decisions
        .iter()
        .map(|entry| entry.reason.as_str())
        .collect();
    assert_eq!(
        replay,
        vec![
            "waiting_cleared",
            "warm_herdr_sent",
            "no_live_terminal",
            "debounce"
        ]
    );
    let json = serde_json::to_value(&report).expect("json");
    assert_eq!(json["mode"], "warm_only");
    assert_eq!(json["recent_decisions"][1]["kind"], "warm_fired");
}

#[test]
fn the_decision_log_records_cold_starts_and_their_failures() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let launcher = FakeLauncher::default();
    armed(&fixture.repo(), true, true)
        .save(data_root(service))
        .expect("save");
    let t0 = quiet();
    wake_tick(service, &launcher, t0).expect("advertise");

    let thread = post(service, "build is red");
    wake_tick(service, &launcher, t0).expect("tick");
    assert_eq!(launcher.count(), 1);
    let fired = decisions(service)[0].clone();
    assert_eq!(fired.kind, WakeDecisionKind::ColdFired);
    assert_eq!(fired.reason, "cold_spawned");
    assert_eq!(fired.profile.as_deref(), Some("claude"));
    let detail = fired.detail.expect("detail");
    assert!(
        detail.starts_with(&format!("thread:{thread} wake:")),
        "{detail}"
    );
    assert!(detail.ends_with(" pid:40001"), "{detail}");

    launcher.exit_all();
    launcher.fail.set(true);
    post(service, "still red");
    wake_tick(service, &launcher, t0.add_seconds(3_700)).expect("tick");
    let all = decisions(service);
    let failed = all.last().expect("failed");
    assert_eq!(failed.kind, WakeDecisionKind::Error, "{all:?}");
    assert_eq!(failed.reason, "executable_not_found");

    launcher.fail.set(false);
    let request = service
        .wake_request_human(&slug(), WakeTrigger::Manual, None, None)
        .expect("request");
    wake_tick(service, &launcher, now()).expect("tick");
    let all = decisions(service);
    let skipped = all
        .iter()
        .find(|entry| entry.detail.as_deref() == Some(&format!("request:{request}")))
        .expect("request line");
    assert_eq!(skipped.kind, WakeDecisionKind::Skipped);
    assert_eq!(skipped.reason, "agent_live");
    assert_eq!(skipped.waiting_requests, 1);

    let report = inspect_wake(service, &slug(), &launcher, now()).expect("inspect");
    assert_eq!(report.mode, ProjectWakeMode::ColdOnly);
    assert!(report.recent_decisions.len() >= 3);
}

#[test]
fn project_wake_modes_tell_cold_warm_and_manual_apart() {
    let alpha = ProjectSlug::parse("alpha").expect("slug");
    let beta = ProjectSlug::parse("beta").expect("slug");
    let gamma = ProjectSlug::parse("gamma").expect("slug");
    let delta = ProjectSlug::parse("delta").expect("slug");
    let linked: BTreeSet<ProjectSlug> = [alpha.clone(), beta.clone(), gamma.clone()].into();
    let profile = |projects: Vec<ProjectSlug>, auto: bool| WakeProfileConfig {
        label: "Claude Code".to_owned(),
        harness: Harness::ClaudeCode,
        driver: WakeDriver::Herdr,
        cwd: None,
        executable: None,
        extra_args: Vec::new(),
        projects,
        auto_wake_threads: auto,
    };
    let mut config = WakeConfig {
        enabled: true,
        primary_for_projects: vec![alpha.clone(), beta.clone(), delta.clone()],
        auto_wake_projects: vec![alpha.clone(), beta.clone()],
        ..WakeConfig::default()
    };
    config
        .profiles
        .insert("claude".to_owned(), profile(Vec::new(), false));
    config
        .profiles
        .insert("auto".to_owned(), profile(vec![alpha.clone()], true));
    let modes = |config: &WakeConfig| {
        config
            .project_modes(&linked)
            .into_iter()
            .map(|(slug, mode)| (slug.to_string(), mode))
            .collect::<BTreeMap<String, ProjectWakeMode>>()
    };
    use ProjectWakeMode::{ColdAndWarm, ColdOnly, Disabled, ManualOnly, WarmOnly};
    let expect = |pairs: &[(&str, ProjectWakeMode)]| {
        pairs
            .iter()
            .map(|(slug, mode)| ((*slug).to_owned(), *mode))
            .collect::<BTreeMap<String, ProjectWakeMode>>()
    };
    assert_eq!(
        modes(&config),
        expect(&[
            ("alpha", ColdOnly),
            ("beta", ManualOnly),
            ("delta", Disabled),
            ("gamma", ManualOnly)
        ])
    );
    assert_eq!(config.armed_projects(&linked), linked);

    config.warm_wake_herdr = true;
    assert_eq!(
        modes(&config),
        expect(&[
            ("alpha", ColdAndWarm),
            ("beta", WarmOnly),
            ("delta", Disabled),
            ("gamma", WarmOnly)
        ])
    );
    config.dispatcher_profile = Some("claude".to_owned());
    assert_eq!(config.project_wake_mode(&beta, &linked), ColdAndWarm);
    assert_eq!(config.project_wake_mode(&gamma, &linked), WarmOnly);
    config.warm_wake_herdr = false;
    assert_eq!(config.project_wake_mode(&gamma, &linked), ManualOnly);
    assert_eq!(config.project_wake_mode(&beta, &linked), ColdOnly);

    config.enabled = false;
    assert!(modes(&config).values().all(|mode| *mode == Disabled));
    assert!(config.armed_projects(&linked).is_empty());
    assert_eq!(
        serde_json::to_value(ColdAndWarm).expect("json"),
        json!("cold_and_warm")
    );
    assert_eq!(
        serde_json::to_value(ManualOnly).expect("json"),
        json!("manual_only")
    );
}
