mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use agendar_core::model::{
    CloseReason, EtaRange, Event, EventId, FeatureState, Gate, Harness, NodePath, PlanFeature,
    Progress, ProjectDeclared, ProjectSlug, ProjectState, PulseEvidence, Seconds, SessionId, State,
    UtcTime, canonical_json,
};
use agendar_core::reduce::activity;
use agendar_core::reduce::{ReduceContext, reduce, reduce_with_report};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

const P: &str = "p";
const S1: &str = "00000000000000000000000101";
const S2: &str = "00000000000000000000000102";
const OPERATOR: &str = "h-00000000000000000000000001/operator";
const MIN: i64 = 60;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;

fn at(s: i64) -> UtcTime {
    UtcTime::parse("2026-01-01T00:00:00.000Z")
        .expect("timestamp")
        .add_seconds(s)
}

fn uid(value: u64) -> String {
    format!("{value:026}")
}

fn id(value: u64) -> EventId {
    EventId::parse(&uid(value)).expect("event id")
}

fn node(value: &str) -> NodePath {
    NodePath::parse(value).expect("node")
}

fn slug() -> ProjectSlug {
    ProjectSlug::parse(P).expect("slug")
}

fn writer(session: &str) -> String {
    let host = if session == S2 { 2 } else { 1 };
    format!("h-{host:026}/s-{session}")
}

fn agent(session: &str) -> Value {
    json!({"session": session, "harness": "generic"})
}

fn reduce_at(events: &[Event], s: i64) -> State {
    reduce(events, &ReduceContext { as_of: at(s) })
}

fn project(state: &State) -> &ProjectState {
    &state.projects[&slug()]
}

fn step<'a>(state: &'a State, name: &str) -> &'a FeatureState {
    &project(state).features[&node(name)]
}

#[derive(Clone)]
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
            json!({"title": "Close", "brief": "b", "goal": "g"}),
        );
        for (name, depends_on) in [("a", json!([])), ("b", json!(["a"])), ("c", json!([]))] {
            world.push(
                OPERATOR,
                0,
                "plan.feature",
                json!({"node": name}),
                json!({"title": name, "slice": "s", "demo_kind": "cli_transcript",
                       "depends_on": depends_on}),
            );
        }
        for who in [S1, S2] {
            world.push(
                &writer(who),
                0,
                "pulse",
                json!({}),
                json!({"agent": agent(who), "message": "Session started", "boundary": false}),
            );
        }
        world
    }

    fn push(&mut self, writer: &str, s: i64, kind: &str, refs: Value, body: Value) -> u64 {
        let event = self.next_id;
        self.next_id += 1;
        let seq = self.seq.entry(writer.to_owned()).or_insert(0);
        *seq += 1;
        let value = json!({
            "v": 1, "id": uid(event), "seq": *seq, "writer": writer, "ts": at(s),
            "project": P, "refs": refs, "kind": kind, "body": body,
        });
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        event
    }

    fn close(&mut self, step: &str, body: Value, s: i64) -> u64 {
        self.push(OPERATOR, s, "plan.closed", json!({"node": step}), body)
    }

    fn complete(&mut self, step: &str, s: i64) -> u64 {
        self.close(
            step,
            json!({"reason": "completed", "note": "Done by hand."}),
            s,
        )
    }

    fn supersede(&mut self, step: &str, by: &str, s: i64) -> u64 {
        self.close(
            step,
            json!({"reason": "superseded", "superseded_by": by}),
            s,
        )
    }

    fn reopen(&mut self, step: &str, s: i64) -> u64 {
        self.push(
            OPERATOR,
            s,
            "plan.reopened",
            json!({"node": step}),
            json!({"note": "Back on the plan."}),
        )
    }

    fn drop_by_owner(&mut self, step: &str, s: i64) -> u64 {
        self.push(
            OPERATOR,
            s,
            "plan.dropped",
            json!({"node": step}),
            json!({}),
        )
    }

    fn start(&mut self, by: &str, step: &str, s: i64, causes: &[u64]) -> u64 {
        let causes: Vec<String> = causes.iter().map(|cause| uid(*cause)).collect();
        self.push(
            &writer(by),
            s,
            "work.progress",
            json!({"node": step, "causes": causes}),
            json!({"agent": agent(by), "status": "started",
                   "eta": {"min_s": 600, "max_s": 1200}, "evidence": []}),
        )
    }

    fn status(&mut self, by: &str, step: &str, attempt: u64, status: &str, s: i64) -> u64 {
        self.push(
            &writer(by),
            s,
            "work.progress",
            json!({"node": step, "attempt": uid(attempt)}),
            json!({"agent": agent(by), "status": status, "evidence": []}),
        )
    }

    fn pulse(&mut self, by: &str, step: &str, attempt: u64, s: i64, evidence: Value) -> u64 {
        self.push(
            &writer(by),
            s,
            "pulse",
            json!({"node": step, "attempt": uid(attempt)}),
            json!({"agent": agent(by), "message": "Tests pass", "boundary": false,
                   "evidence": evidence}),
        )
    }
}

fn assert_any_arrival_order(events: &[Event], s: i64) -> State {
    let expected = reduce_at(events, s);
    let text = canonical_json(&serde_json::to_value(&expected).expect("state"));
    let mut reversed = events.to_vec();
    reversed.reverse();
    let mut orders = vec![reversed];
    for shift in 1..events.len() {
        let mut rotated = events.to_vec();
        rotated.rotate_left(shift);
        orders.push(rotated);
    }
    for order in orders {
        let state = reduce_at(&order, s);
        assert_eq!(
            canonical_json(&serde_json::to_value(&state).expect("state")),
            text,
            "arrival order changed the state"
        );
    }
    expected
}

#[test]
fn a_completing_close_shows_done_and_opens_the_downstream_step() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", MIN, &[]);
    let close = world.complete("a", 30 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Done, "done, never verified");
    let owner = a.owner_close.as_ref().expect("the owner's close");
    assert_eq!(owner.event, id(close));
    assert_eq!(owner.at, at(30 * MIN));
    assert_eq!(owner.reason, CloseReason::Completed);
    assert_eq!(owner.note.as_deref(), Some("Done by hand."));
    assert!(a.owner_drop.is_none());
    assert_eq!(a.attempt, Some(id(attempt)));
    assert!(a.claim.is_none(), "no claim");
    assert!(a.eta.is_none(), "no ETA");
    let b = step(&state, "b");
    assert_eq!(b.gate, Gate::Open, "the downstream step opens");
    assert!(b.waits_on.is_empty());
}

#[test]
fn a_completing_close_opens_the_downstream_step_under_human_review_too() {
    let mut world = World::new();
    world.push(OPERATOR, 0, "policy.set", json!({}), {
        let mut policy = support::policy_set();
        policy["require_human_review"] = json!(true);
        policy
    });
    world.complete("a", 30 * MIN);
    let state = reduce_at(&world.events, HOUR);
    assert_eq!(step(&state, "a").progress, Progress::Done);
    assert_eq!(step(&state, "b").gate, Gate::Open);
}

#[test]
fn a_completing_close_is_never_an_agent_duration_sample() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", MIN, &[]);
    let close = world.complete("a", 30 * MIN);
    world.status(S1, "a", attempt, "done", 40 * MIN);
    let mut events = world.events.clone();
    events.sort_by_key(|event| (event.ts, event.id.clone()));
    let (state, report) = reduce_with_report(&events, &ReduceContext { as_of: at(HOUR) });
    assert_eq!(step(&state, "a").progress, Progress::Done);
    assert_eq!(
        step(&state, "a").owner_close.as_ref().expect("close").event,
        id(close)
    );
    let calibration = &report.calibration[&slug()];
    assert!(calibration.samples.is_empty(), "no calibration sample");
    assert_eq!(calibration.finished_features, 0);
    let stats = agendar_core::reduce::stats::build(project(&state), &events, at(HOUR));
    assert_eq!(stats.finished_24h, 0);
    assert_eq!(stats.timed_steps, 0);
}

#[test]
fn a_planned_step_can_be_completed_by_the_owner() {
    let mut world = World::new();
    let close = world.complete("a", 10 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Done);
    assert_eq!(a.attempt, None);
    assert_eq!(a.owner_close.as_ref().expect("close").event, id(close));
    assert_eq!(step(&state, "b").gate, Gate::Open);
}

#[test]
fn a_superseding_close_shows_dropped_and_names_the_replacement() {
    let mut world = World::new();
    world.start(S1, "a", MIN, &[]);
    let close = world.supersede("a", "c", 30 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Dropped);
    let owner = a.owner_close.as_ref().expect("the owner's close");
    assert_eq!(owner.event, id(close));
    assert_eq!(owner.reason, CloseReason::Superseded);
    assert_eq!(owner.superseded_by, Some(node("c")));
    assert!(a.owner_drop.is_none(), "not a plain drop");
    assert!(a.claim.is_none() && a.eta.is_none());
    assert_ne!(step(&state, "b").gate, Gate::Open, "nothing finished");
}

#[test]
fn a_reopen_after_a_drop_returns_the_step_to_planned() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", MIN, &[]);
    let drop = world.drop_by_owner("a", 10 * MIN);
    let reopen = world.reopen("a", 20 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Planned);
    assert!(a.owner_drop.is_none() && a.owner_close.is_none());
    assert_eq!(a.attempt, None, "no attempt");
    assert_eq!(a.session, None, "no session");
    assert!(a.claim.is_none() && a.eta.is_none());

    let restart = world.start(S2, "a", 30 * MIN, &[drop, reopen]);
    let state = assert_any_arrival_order(&world.events, HOUR);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Doing);
    assert_eq!(a.attempt, Some(id(restart)));
    assert_ne!(a.attempt, Some(id(attempt)));
    assert!(
        project(&state)
            .needs_you
            .iter()
            .all(|need| need.node.as_ref() != Some(&node("a"))),
        "no \"who should continue\" row: {:?}",
        project(&state).needs_you
    );
}

#[test]
fn a_reopen_ends_an_abandoned_attempt_and_a_new_start_need_not_cite_it() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", MIN, &[]);
    let reopen = world.reopen("a", 2 * DAY);
    let state = assert_any_arrival_order(&world.events, 2 * DAY + MIN);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Planned);
    assert_eq!(a.attempt, None);

    let restart = world.start(S2, "a", 2 * DAY + 5 * MIN, &[reopen]);
    let state = assert_any_arrival_order(&world.events, 2 * DAY + 10 * MIN);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Doing);
    assert_eq!(a.attempt, Some(id(restart)));
    assert!(a.taken_from.is_none(), "not a takeover: {:?}", a.taken_from);
    assert!(
        project(&state)
            .needs_you
            .iter()
            .all(|need| need.node.as_ref() != Some(&node("a"))),
        "no row on the step"
    );
    let _ = attempt;
}

#[test]
fn a_reopen_after_a_close_and_a_close_after_a_reopen() {
    let mut world = World::new();
    world.start(S1, "a", MIN, &[]);
    world.complete("a", 10 * MIN);
    world.reopen("a", 20 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    assert_eq!(step(&state, "a").progress, Progress::Planned);
    assert!(step(&state, "a").owner_close.is_none());
    assert_ne!(step(&state, "b").gate, Gate::Open, "no longer done");

    let close = world.supersede("a", "c", 30 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    let a = step(&state, "a");
    assert_eq!(a.progress, Progress::Dropped);
    assert_eq!(a.owner_close.as_ref().expect("close").event, id(close));
}

#[test]
fn a_reopen_never_reopens_an_agents_own_finished_work() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", MIN, &[]);
    world.status(S1, "a", attempt, "done", 10 * MIN);
    world.reopen("a", 20 * MIN);
    let state = assert_any_arrival_order(&world.events, HOUR);
    assert_eq!(step(&state, "a").progress, Progress::Done);
}

fn check(label: &str) -> Value {
    json!([{"kind": "check", "label": label, "passed": true}])
}

#[test]
fn a_pulse_with_evidence_restarts_the_unverified_work_clock() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", 0, &[]);
    let mut plain = world.clone();
    plain.pulse(S1, "a", attempt, HOUR, json!([]));
    world.pulse(S1, "a", attempt, HOUR, check("cargo test"));
    plain.pulse(S1, "a", attempt, 2 * HOUR + 30 * MIN, json!([]));
    world.pulse(S1, "a", attempt, 2 * HOUR + 30 * MIN, json!([]));
    let gap = |world: &World| {
        let state = reduce_at(&world.events, 3 * HOUR);
        let summary = &project(&state).summary;
        assert_eq!(summary.last_demo, None, "a pulse is no formal delivery");
        summary.budget.demo_gap_s
    };
    assert_eq!(gap(&plain), (3 * HOUR) as u64, "from the start");
    assert_eq!(gap(&world), (2 * HOUR) as u64, "from the evidence");
}

#[test]
fn the_feed_shows_closes_reopens_and_evidence_pulses_on_their_own_lines() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", MIN, &[]);
    world.pulse(S1, "a", attempt, 2 * MIN, json!([]));
    let evidence = world.pulse(S1, "a", attempt, 3 * MIN, check("cargo test"));
    world.pulse(S1, "a", attempt, 4 * MIN, json!([]));
    world.complete("a", 10 * MIN);
    world.supersede("c", "a", 11 * MIN);
    world.reopen("a", 12 * MIN);
    let state = reduce_at(&world.events, HOUR);
    let items = activity::build(project(&state), &world.events);
    let texts: Vec<&str> = items
        .iter()
        .take(6)
        .map(|item| item.text.as_str())
        .collect();
    assert_eq!(
        texts,
        [
            "You reopened a",
            "You marked c superseded by a",
            "You marked a done",
            "Agent: Tests pass",
            "Agent: Tests pass",
            "Agent started 1 step, sent 1 progress update",
        ]
    );
    let shown = items
        .iter()
        .find(|item| !item.evidence.is_empty())
        .expect("the evidence pulse");
    assert_eq!(shown.count, 1, "stands alone");
    assert_eq!(shown.attempt, Some(id(attempt)));
    assert_eq!(
        shown.evidence,
        vec![PulseEvidence::Check {
            label: "cargo test".to_owned(),
            passed: true,
            summary: None,
        }]
    );
    assert_eq!(shown.ts, at(3 * MIN));
    let _ = evidence;
}

fn register(service: &Service, repo: &Path, name: &str) -> SessionId {
    let pid = std::process::id();
    register_session(
        service,
        SessionRegistration {
            project: slug(),
            harness: Harness::Generic,
            harness_session_id: name.to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo.to_path_buf(),
            terminal_id: None,
        },
    )
    .expect("register")
}

fn declare(service: &Service, by: &SessionId, steps: &[&str]) {
    let patch: ProjectDeclared = serde_json::from_value(json!({
        "title": "Close", "brief": "The owner closes steps.", "goal": "A true board."
    }))
    .expect("project");
    service
        .declare_project(&slug(), by, patch, None)
        .expect("declare project");
    for name in steps {
        let patch: PlanFeature = serde_json::from_value(json!({
            "title": name, "slice": "core", "demo_kind": "cli_transcript"
        }))
        .expect("feature");
        service
            .declare_feature(&slug(), by, node(name), patch, None)
            .expect("declare feature");
    }
}

fn eta() -> EtaRange {
    EtaRange {
        min_s: Seconds::new(600).expect("min"),
        max_s: Seconds::new(1_200).expect("max"),
    }
}

fn feature(service: &Service, name: &str) -> FeatureState {
    let state = service.export_state(SystemClock.now()).expect("state");
    state.projects[&slug()].features[&node(name)].clone()
}

fn events(service: &Service) -> Vec<Event> {
    service
        .refresh(SystemClock.now(), false)
        .expect("refresh")
        .events
}

#[test]
fn the_owner_closes_and_reopens_steps_all_or_none() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let mine = register(&service, &repo, "agent-one");
    declare(&service, &mine, &["s/held", "s/idle", "s/new"]);
    let started = service
        .progress_started(&slug(), &mine, &node("s/held"), eta(), None, None)
        .expect("start");
    let held = EventId::parse(started["attempt"].as_str().expect("attempt")).expect("id");

    let before = events(&service).len();
    let refused = service
        .close_steps(
            &slug(),
            &[node("s/idle"), node("s/new")],
            CloseReason::Superseded,
            Some(&node("s/new")),
            None,
        )
        .expect_err("supersedes itself");
    assert_eq!(refused.detail(), Some("supersedes_itself"));
    assert_eq!(refused.field(), Some("/nodes/1"));
    let refused = service
        .close_steps(
            &slug(),
            &[node("s/idle")],
            CloseReason::Completed,
            Some(&node("s/new")),
            None,
        )
        .expect_err("completed by");
    assert_eq!(refused.detail(), Some("superseded_by_needs_superseded"));
    let refused = service
        .reopen_steps(&slug(), &[node("s/idle")], None)
        .expect_err("planned");
    assert_eq!(refused.detail(), Some("not_closed"));
    let refused = service
        .reopen_steps(&slug(), &[node("s/held")], None)
        .expect_err("held");
    assert_eq!(refused.detail(), Some("still_held"));
    assert_eq!(events(&service).len(), before, "nothing was written");

    let ids = service
        .close_steps(
            &slug(),
            &[node("s/held"), node("s/idle")],
            CloseReason::Superseded,
            Some(&node("s/new")),
            Some("  Merged  "),
        )
        .expect("close");
    assert_eq!(ids.len(), 2);
    let all = events(&service);
    let event = all
        .iter()
        .find(|event| event.id == ids[0])
        .expect("written");
    assert_eq!(event.kind(), "plan.closed");
    assert!(event.writer.is_operator());
    assert_eq!(
        serde_json::to_value(event).expect("event")["body"],
        json!({"reason": "superseded", "superseded_by": "s/new", "note": "Merged"})
    );
    let shown = feature(&service, "s/held");
    assert_eq!(shown.progress, Progress::Dropped);
    assert_eq!(shown.owner_close.expect("close").event, ids[0]);
    assert_eq!(shown.attempt, Some(held));

    let refused = service
        .close_steps(
            &slug(),
            &[node("s/held")],
            CloseReason::Superseded,
            None,
            None,
        )
        .expect_err("already");
    assert_eq!(refused.detail(), Some("already_dropped"));

    let reopened = service
        .reopen_steps(&slug(), &[node("s/held")], Some("Needed after all"))
        .expect("reopen");
    let shown = feature(&service, "s/held");
    assert_eq!(shown.progress, Progress::Planned);
    assert_eq!(shown.attempt, None);
    let again = service
        .progress_started(&slug(), &mine, &node("s/held"), eta(), None, None)
        .expect("start again");
    let again = EventId::parse(again["attempt"].as_str().expect("attempt")).expect("id");
    let all = events(&service);
    let start = all.iter().find(|event| event.id == again).expect("start");
    assert!(start.refs.causes.contains(&reopened[0]));
    assert!(start.refs.causes.contains(&ids[0]));
    let shown = feature(&service, "s/held");
    assert_eq!(shown.progress, Progress::Doing);
    assert_eq!(shown.attempt, Some(again));

    let done = service
        .close_steps(
            &slug(),
            &[node("s/new")],
            CloseReason::Completed,
            None,
            None,
        )
        .expect("complete");
    let shown = feature(&service, "s/new");
    assert_eq!(shown.progress, Progress::Done);
    assert_eq!(shown.owner_close.expect("close").event, done[0]);
    let refused = service
        .close_steps(
            &slug(),
            &[node("s/new")],
            CloseReason::Completed,
            None,
            None,
        )
        .expect_err("finished");
    assert_eq!(refused.detail(), Some("already_finished"));
    service
        .reopen_steps(&slug(), &[node("s/new")], None)
        .expect("reopen");
    assert_eq!(feature(&service, "s/new").progress, Progress::Planned);
}

#[test]
fn a_pulse_carries_evidence_and_an_image_must_be_readable() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let mine = register(&service, &repo, "agent-one");
    declare(&service, &mine, &["s/work"]);
    let started = service
        .progress_started(&slug(), &mine, &node("s/work"), eta(), None, None)
        .expect("start");
    let attempt = EventId::parse(started["attempt"].as_str().expect("attempt")).expect("id");
    let evidence = vec![
        PulseEvidence::Check {
            label: "cargo test".to_owned(),
            passed: true,
            summary: Some("596 passed".to_owned()),
        },
        PulseEvidence::Ref {
            ref_kind: "commit".to_owned(),
            value: "2d71f756f".to_owned(),
            label: None,
        },
    ];
    let sent = service
        .pulse_with_evidence(
            &slug(),
            &mine,
            &node("s/work"),
            &attempt,
            "Tests pass".to_owned(),
            true,
            None,
            evidence.clone(),
            None,
        )
        .expect("pulse");
    let id = EventId::parse(sent["event_id"].as_str().expect("id")).expect("id");
    let all = events(&service);
    let event = all.iter().find(|event| event.id == id).expect("written");
    let agendar_core::model::EventPayload::Pulse(body) = &event.payload else {
        panic!("a pulse");
    };
    assert_eq!(body.evidence, evidence);

    let missing: agendar_core::model::BlobRef = serde_json::from_value(json!({
        "host": "h-00000000000000000000000009",
        "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
        "ext": "png", "bytes": 4
    }))
    .expect("blob");
    let before = events(&service).len();
    service
        .pulse_with_evidence(
            &slug(),
            &mine,
            &node("s/work"),
            &attempt,
            "Screenshot".to_owned(),
            true,
            None,
            vec![PulseEvidence::Image {
                blob: missing,
                alt: "The page".to_owned(),
            }],
            None,
        )
        .expect_err("unreadable image");
    let four: Vec<PulseEvidence> = (0..4)
        .map(|n| PulseEvidence::Snippet {
            title: None,
            text: format!("line {n}"),
        })
        .collect();
    let refused = service
        .pulse_with_evidence(
            &slug(),
            &mine,
            &node("s/work"),
            &attempt,
            "Too much".to_owned(),
            true,
            None,
            four,
            None,
        )
        .expect_err("too many");
    assert_eq!(refused.detail(), Some("pulse_evidence_count"));
    assert_eq!(events(&service).len(), before);
}
