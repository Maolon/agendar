mod support;

use std::collections::BTreeMap;
use std::path::Path;

use agendar_core::model::{
    Event, Harness, Liveness, OBSERVED_IDLE_WAITING_TTL_MS, OBSERVED_TTL_MS, ObservedState,
    ProjectSlug, ProjectState, SessionId, State, UtcTime,
};
use agendar_core::reduce::activity;
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::presence::{self, Observation, PresenceState, Sighting};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::{LocalSession, RuntimeState};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

const P: &str = "p";
const S1: &str = "00000000000000000000000101";
const OPERATOR: &str = "h-00000000000000000000000001/operator";
const STEWARD: &str = "h-00000000000000000000000001/steward";
const STEWARD2: &str = "h-00000000000000000000000002/steward";
const AGENT: &str = "h-00000000000000000000000001/s-00000000000000000000000101";
const MIN: i64 = 60;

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
            json!({"title": "Observed"}),
        );
        world.push(
            OPERATOR,
            0,
            "plan.feature",
            json!({"node": "a"}),
            json!({"title": "a", "slice": "s", "demo_kind": "cli_transcript"}),
        );
        world
    }

    fn push(&mut self, writer: &str, s: i64, kind: &str, refs: Value, body: Value) -> u64 {
        self.push_in(P, writer, s, kind, refs, body)
    }

    fn push_in(
        &mut self,
        project: &str,
        writer: &str,
        s: i64,
        kind: &str,
        refs: Value,
        body: Value,
    ) -> u64 {
        let event = self.next_id;
        self.next_id += 1;
        let seq = self.seq.entry(format!("{project}/{writer}")).or_insert(0);
        *seq += 1;
        let value = json!({
            "v": 1, "id": uid(event), "seq": *seq, "writer": writer, "ts": at(s),
            "project": project, "refs": refs, "kind": kind, "body": body,
        });
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        event
    }

    fn observe(&mut self, writer: &str, key: &str, state: &str, session: Option<&str>, s: i64) {
        let mut body = json!({"observer_key": key, "harness": "agy", "state": state,
                              "worktree": "feat/x"});
        if let Some(session) = session {
            body["session"] = json!(session);
        }
        self.push(writer, s, "session.observed", json!({}), body);
    }

    fn start(&mut self, s: i64) -> u64 {
        self.push(
            AGENT,
            s,
            "work.progress",
            json!({"node": "a"}),
            json!({"agent": {"session": S1, "harness": "agy"}, "status": "started",
                   "eta": {"min_s": 3600, "max_s": 7200}, "evidence": []}),
        )
    }
}

fn reduce_at(events: &[Event], s: i64) -> State {
    reduce(events, &ReduceContext { as_of: at(s) })
}

fn project(state: &State) -> &ProjectState {
    &state.projects[&ProjectSlug::parse(P).expect("slug")]
}

#[test]
fn an_observation_is_presence_not_history() {
    let mut world = World::new();
    let before = reduce_at(&world.events, 10 * MIN);
    world.observe(STEWARD, "k1", "working", None, 5 * MIN);
    let state = reduce_at(&world.events, 10 * MIN);
    let project = project(&state);

    assert_eq!(project.observed_agents.len(), 1);
    let window = &project.observed_agents[0];
    assert_eq!(window.observer_key, "k1");
    assert_eq!(window.harness, Harness::Agy);
    assert_eq!(window.state, ObservedState::Working);
    assert_eq!(window.worktree.as_deref(), Some("feat/x"));
    assert_eq!(window.since, at(5 * MIN));

    let quiet = &before.projects.values().next().expect("project").summary;
    assert_eq!(
        project.summary.last_event, quiet.last_event,
        "no last event"
    );
    assert_eq!(project.summary.host_as_of, quiet.host_as_of, "no sync mark");
    assert_eq!(project.summary.variance, quiet.variance);
    assert_eq!(
        activity::build(project, &world.events),
        activity::build(project, &before_events(&world)),
        "no activity row"
    );

    world.push_in(
        "elsewhere",
        STEWARD,
        6 * MIN,
        "session.observed",
        json!({}),
        json!({"observer_key": "k9", "harness": "pi", "state": "working"}),
    );
    let state = reduce_at(&world.events, 10 * MIN);
    assert!(
        !state
            .projects
            .contains_key(&ProjectSlug::parse("elsewhere").expect("slug"))
    );
}

fn before_events(world: &World) -> Vec<Event> {
    world
        .events
        .iter()
        .filter(|event| event.kind() != "session.observed")
        .cloned()
        .collect()
}

#[test]
fn the_latest_observation_is_the_state_until_it_ends_or_goes_stale() {
    let mut world = World::new();
    world.observe(STEWARD, "k1", "working", None, MIN);
    world.observe(STEWARD, "k1", "working", None, 11 * MIN);
    world.observe(STEWARD2, "k1", "waiting", Some(S1), 12 * MIN);
    let state = reduce_at(&world.events, 20 * MIN);
    let windows = &project(&state).observed_agents;
    assert_eq!(windows.len(), 2, "keyed by host and observer key");
    let own = windows
        .iter()
        .find(|window| window.host.as_str().ends_with('1'))
        .expect("own host");
    assert_eq!(own.since, at(MIN), "the same state keeps its start");
    assert_eq!(own.updated_at, at(11 * MIN));

    let state = reduce_at(&world.events, 41 * MIN + 1);
    assert_eq!(project(&state).observed_agents.len(), 1);
    assert_eq!(
        project(&state).observed_agents[0].state,
        ObservedState::Waiting
    );

    world.observe(STEWARD, "k1", "permission", None, 21 * MIN);
    let state = reduce_at(&world.events, 22 * MIN);
    let own = project(&state)
        .observed_agents
        .iter()
        .find(|window| window.host.as_str().ends_with('1'))
        .expect("own host")
        .clone();
    assert_eq!(own.state, ObservedState::Permission);
    assert_eq!(own.since, at(21 * MIN), "a new state starts again");

    world.observe(STEWARD, "k1", "ended", None, 23 * MIN);
    let state = reduce_at(&world.events, 24 * MIN);
    assert!(
        project(&state)
            .observed_agents
            .iter()
            .all(|window| !window.host.as_str().ends_with('1')),
        "an ended window is gone"
    );
}

#[test]
fn an_unbound_window_idle_at_its_prompt_goes_after_five_minutes() {
    assert_eq!(OBSERVED_IDLE_WAITING_TTL_MS, 5 * MIN * 1000);
    assert_eq!(OBSERVED_TTL_MS, 30 * MIN * 1000);
    let mut world = World::new();
    world.observe(STEWARD, "idle", "waiting", None, 0);
    world.observe(STEWARD, "busy", "working", None, 0);
    world.observe(STEWARD, "asks", "permission", None, 0);
    world.observe(STEWARD, "bound", "waiting", Some(S1), 0);
    let keys = |s: i64| -> Vec<String> {
        let state = reduce_at(&world.events, s);
        let mut keys: Vec<String> = project(&state)
            .observed_agents
            .iter()
            .map(|window| window.observer_key.clone())
            .collect();
        keys.sort();
        keys
    };

    assert_eq!(keys(5 * MIN), ["asks", "bound", "busy", "idle"]);
    assert_eq!(
        keys(5 * MIN + 1),
        ["asks", "bound", "busy"],
        "an unbound idle prompt is forgotten after five minutes"
    );
    assert_eq!(
        keys(30 * MIN),
        ["asks", "bound", "busy"],
        "working, permission and bound windows stay for thirty minutes"
    );
    assert!(keys(30 * MIN + 1).is_empty());
}

#[test]
fn a_tracked_session_is_not_shown_and_its_window_keeps_it_live() {
    let mut world = World::new();
    world.start(0);
    world.observe(STEWARD, "k1", "working", Some(S1), 20 * MIN);
    world.observe(STEWARD, "k1", "working", Some(S1), 40 * MIN);
    let session = SessionId::parse(S1).expect("session");

    let state = reduce_at(&world.events, 45 * MIN);
    let project = project(&state);
    assert_eq!(
        project.sessions[&session].liveness,
        Liveness::Live,
        "quiet for 45 minutes, but its window works"
    );
    assert_eq!(project.sessions[&session].last_event_ts, at(40 * MIN));
    assert!(
        project.observed_agents.is_empty(),
        "a session moving a step is on the board already"
    );

    let mut other = World::new();
    other.start(0);
    other.observe(STEWARD2, "k1", "working", Some(S1), 40 * MIN);
    let state = reduce_at(&other.events, 45 * MIN);
    assert_eq!(
        self::project(&state).sessions[&session].liveness,
        Liveness::Quiet
    );
}

fn sighting<'a>(key: &'a str, cwd: &'a Path, observation: Observation, s: i64) -> Sighting<'a> {
    Sighting {
        key,
        harness: Harness::Agy,
        cwd,
        pid: None,
        observation,
        session: None,
        owner_pid: None,
        context: Some("t1b1".to_owned()),
        now: at(s),
    }
}

#[test]
fn the_steward_reports_changes_and_a_coarse_keepalive_to_the_vault() {
    let scratch = tempfile::tempdir().expect("scratch");
    let vault = scratch.path().join("vault");
    let data = scratch.path().join("data");
    let repo = scratch.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let (service, _) = Service::init(&vault, &data).expect("init");
    let project = ProjectSlug::parse(P).expect("slug");

    let working = || Observation::State(PresenceState::Working);
    for (observation, s) in [
        (working(), 0),
        (working(), MIN),
        (working(), 9 * MIN),
        (working(), 10 * MIN),
        (Observation::State(PresenceState::Waiting), 11 * MIN),
        (Observation::State(PresenceState::Waiting), 12 * MIN),
        (Observation::Ended, 13 * MIN),
    ] {
        service
            .record_observed(&project, &sighting("agy:w1", &repo, observation, s))
            .expect("record");
    }
    let steward = vault
        .join("projects")
        .join(P)
        .join(service.host().as_str())
        .join("steward.jsonl");
    let lines: Vec<Value> = std::fs::read_to_string(&steward)
        .expect("steward file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    let states: Vec<&str> = lines
        .iter()
        .map(|line| line["body"]["state"].as_str().expect("state"))
        .collect();
    assert_eq!(states, ["working", "working", "waiting", "ended"]);
    for line in &lines {
        assert_eq!(line["kind"], "session.observed");
        let body = line["body"].as_object().expect("body");
        assert_eq!(body["observer_key"], presence::observer_key("agy:w1"));
        assert_eq!(body["context"], "t1b1");
        let text = line.to_string();
        assert!(
            !text.contains(&repo.to_string_lossy().into_owned()),
            "never a path"
        );
    }
    assert!(presence::load(&data).agents.is_empty(), "ended locally too");
}

#[test]
fn an_unbound_idle_prompt_gets_no_keepalive() {
    let at_ = |s: i64| at(s);
    let waiting = presence::Reported {
        state: ObservedState::Waiting,
        at: at_(0),
    };
    assert!(
        !presence::report_due(Some(waiting), ObservedState::Waiting, false, at_(60 * MIN)),
        "an unbound idle window is not refreshed"
    );
    assert!(
        presence::report_due(Some(waiting), ObservedState::Waiting, true, at_(10 * MIN)),
        "a bound window keeps its keepalive"
    );
    assert!(
        presence::report_due(Some(waiting), ObservedState::Working, false, at_(MIN)),
        "a change is always reported"
    );
    let working = presence::Reported {
        state: ObservedState::Working,
        at: at_(0),
    };
    assert!(!presence::report_due(
        Some(working),
        ObservedState::Working,
        false,
        at_(9 * MIN)
    ));
    assert!(presence::report_due(
        Some(working),
        ObservedState::Working,
        false,
        at_(10 * MIN)
    ));
}

fn untracked_keys(entries: &[(&str, presence::Presence)], runtime: &RuntimeState) -> Vec<String> {
    let file = presence::PresenceFile {
        agents: entries
            .iter()
            .map(|(key, entry)| ((*key).to_owned(), entry.clone()))
            .collect(),
    };
    presence::untracked(&file, runtime, SystemClock.now())
        .into_iter()
        .map(|(key, _)| key.to_owned())
        .collect()
}

fn seen(pid: Option<u32>, age_s: i64) -> presence::Presence {
    let then = SystemClock.now().add_seconds(-age_s);
    presence::Presence {
        since: then,
        updated_at: then,
        pid,
        ..local_window(PresenceState::Working, None)
    }
}

#[test]
fn a_closed_window_is_not_an_untracked_agent() {
    let mut child = std::process::Command::new(std::env::current_exe().expect("exe"))
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("child");
    let gone = child.id();
    child.wait().expect("exit");
    let shown = untracked_keys(
        &[
            ("claude_code:gone", seen(Some(gone), 0)),
            ("claude_code:open", seen(Some(std::process::id()), 0)),
            ("claude_code:unknown", seen(None, 0)),
            (
                "claude_code:reused",
                seen(Some(std::process::id()), 6 * 60 * MIN),
            ),
        ],
        &RuntimeState::default(),
    );
    assert_eq!(shown, ["claude_code:open", "claude_code:unknown"]);
}

#[test]
fn a_window_that_registered_a_session_is_never_an_untracked_agent() {
    let registered = presence::Presence {
        session: Some(SessionId::parse(S1).expect("session")),
        ..seen(Some(std::process::id()), 0)
    };
    let shown = untracked_keys(
        &[("claude_code:registered", registered)],
        &RuntimeState::default(),
    );
    assert!(shown.is_empty(), "{shown:?}");
}

fn local_window(state: PresenceState, session: Option<&str>) -> presence::Presence {
    presence::Presence {
        harness: "claude_code".to_owned(),
        cwd: Path::new("/work/app").to_path_buf(),
        state,
        since: at(0),
        updated_at: at(0),
        pid: None,
        session: session.map(|session| SessionId::parse(session).expect("session")),
        owner_pid: None,
        reported: None,
        context: None,
        worktree: None,
        project: None,
    }
}

#[test]
fn a_window_whose_process_reports_for_a_session_is_not_an_untracked_agent() {
    let pid = std::process::id();
    let started = process_identity(pid).expect("this process");
    let registry = |process_start: u64| {
        let session: LocalSession = serde_json::from_value(json!({
            "project": P,
            "harness": "claude_code",
            "harness_session_id": "a",
            "pid": pid,
            "process_start": process_start,
            "repo_root": "/work/app",
            "registered_at": at(0),
            "started": true,
            "lost": false,
            "sealed": false,
        }))
        .expect("session");
        let mut runtime = RuntimeState::default();
        runtime
            .sessions
            .insert(SessionId::parse(S1).expect("session"), session);
        runtime
    };
    let window = [("claude_code:a", seen(Some(pid), 0))];
    assert!(untracked_keys(&window, &registry(started)).is_empty());
    assert_eq!(
        untracked_keys(&window, &registry(started - 3600)),
        ["claude_code:a"]
    );
}

#[test]
fn a_local_idle_prompt_is_fresh_for_five_minutes() {
    let idle = local_window(PresenceState::Waiting, None);
    assert!(presence::presence_fresh(&idle, at(5 * MIN)));
    assert!(!presence::presence_fresh(&idle, at(5 * MIN + 1)));
    let bound = local_window(PresenceState::Waiting, Some(S1));
    assert!(presence::presence_fresh(&bound, at(60 * MIN)));
    let working = local_window(PresenceState::Working, None);
    assert!(presence::presence_fresh(&working, at(60 * MIN)));
}

#[test]
fn a_terminal_shows_one_window_its_latest() {
    let mut world = World::new();
    let observe_in = |world: &mut World, key: &str, context: Option<&str>, s: i64| {
        let mut body = json!({"observer_key": key, "harness": "agy", "state": "waiting",
                              "worktree": "feat/x"});
        if let Some(context) = context {
            body["context"] = json!(context);
        }
        world.push(STEWARD, s, "session.observed", json!({}), body);
    };
    observe_in(&mut world, "parent", Some("t3gh"), 0);
    observe_in(&mut world, "sub1", Some("t3gh"), 1);
    observe_in(&mut world, "sub2", Some("t3gh"), 2);
    observe_in(&mut world, "other", Some("t3h7"), 1);
    observe_in(&mut world, "bare1", None, 1);
    observe_in(&mut world, "bare2", None, 1);
    world.observe(STEWARD2, "remote", "waiting", None, 1);
    let state = reduce_at(&world.events, MIN);
    let mut keys: Vec<String> = project(&state)
        .observed_agents
        .iter()
        .map(|window| window.observer_key.clone())
        .collect();
    keys.sort();
    assert_eq!(keys, ["bare1", "bare2", "other", "remote", "sub2"]);
}
