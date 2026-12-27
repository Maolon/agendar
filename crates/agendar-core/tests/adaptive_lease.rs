mod support;

use std::collections::BTreeMap;

use agendar_core::model::{
    CLAIM_EXPIRY_S, CorrectionRule, Event, FeatureState, Lease, NodePath, ProjectSlug,
    ProjectState, State, UtcTime, Variance,
};
use agendar_core::reduce::claim::{Displacement, grace};
use agendar_core::reduce::{ReduceContext, motion, reduce, stats};
use serde_json::{Value, json};

const P: &str = "p";
const S1: &str = "00000000000000000000000101";
const S2: &str = "00000000000000000000000102";
const S3: &str = "00000000000000000000000103";
const HOST1: &str = "h-00000000000000000000000001";
const HOST2: &str = "h-00000000000000000000000002";
const MIN: i64 = 60;
const HOUR: i64 = 60 * MIN;
const DAY: i64 = 24 * HOUR;
const STEPS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "h"];

fn at(s: i64) -> UtcTime {
    UtcTime::parse("2026-01-01T00:00:00.000Z")
        .expect("timestamp")
        .add_seconds(s)
}

fn uid(value: u64) -> String {
    format!("{value:026}")
}

fn node(value: &str) -> NodePath {
    NodePath::parse(value).expect("node")
}

fn operator() -> String {
    format!("{HOST1}/operator")
}

fn reduce_at(events: &[Event], s: i64) -> State {
    reduce(events, &ReduceContext { as_of: at(s) })
}

fn project(state: &State) -> &ProjectState {
    &state.projects[&ProjectSlug::parse(P).expect("slug")]
}

fn step<'a>(state: &'a State, name: &str) -> &'a FeatureState {
    &project(state).features[&node(name)]
}

fn lease(events: &[Event], s: i64, name: &str) -> Option<Lease> {
    step(&reduce_at(events, s), name)
        .claim
        .as_ref()
        .map(|claim| claim.state)
}

fn agent(session: &str) -> Value {
    json!({"session": session, "harness": "generic"})
}

struct World {
    events: Vec<Event>,
    next_id: u64,
    seq: BTreeMap<String, u64>,
    hosts: BTreeMap<&'static str, &'static str>,
}

impl World {
    fn new() -> Self {
        let mut world = Self {
            events: Vec::new(),
            next_id: 1000,
            seq: BTreeMap::new(),
            hosts: BTreeMap::new(),
        };
        let op = operator();
        world.push(
            &op,
            0,
            "project.declared",
            json!({}),
            json!({"title": "Lease", "brief": "b", "goal": "g"}),
        );
        for name in STEPS {
            world.push(
                &op,
                0,
                "plan.feature",
                json!({"node": name}),
                json!({"title": name, "slice": "s", "demo_kind": "cli_transcript"}),
            );
        }
        world
    }

    fn writer(&self, session: &'static str) -> String {
        let host = self.hosts.get(session).copied().unwrap_or(HOST1);
        format!("{host}/s-{session}")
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

    fn start(&mut self, session: &'static str, name: &str, s: i64, max_s: i64) -> u64 {
        let writer = self.writer(session);
        self.push(
            &writer,
            s,
            "work.progress",
            json!({"node": name}),
            json!({"agent": agent(session), "status": "started",
                   "eta": {"min_s": max_s.min(600), "max_s": max_s}, "evidence": []}),
        )
    }

    fn done(&mut self, session: &'static str, name: &str, attempt: u64, s: i64) -> u64 {
        let writer = self.writer(session);
        self.push(
            &writer,
            s,
            "work.progress",
            json!({"node": name, "attempt": uid(attempt)}),
            json!({"agent": agent(session), "status": "done", "evidence": []}),
        )
    }

    fn pulse(&mut self, session: &'static str, name: &str, attempt: u64, s: i64) -> u64 {
        let writer = self.writer(session);
        self.push(
            &writer,
            s,
            "pulse",
            json!({"node": name, "attempt": uid(attempt)}),
            json!({"agent": agent(session), "message": "note", "boundary": false}),
        )
    }

    fn ask(&mut self, session: &'static str, name: &str, s: i64) -> u64 {
        let writer = self.writer(session);
        self.push(
            &writer,
            s,
            "decision.ask",
            json!({"node": name}),
            json!({"agent": agent(session), "card": support::card(), "policy": support::policy_eval()}),
        )
    }

    fn deliver(&mut self, session: &'static str, name: &str, attempt: u64, s: i64) -> u64 {
        let mut body = support::delivery_body();
        body["agent"] = agent(session);
        body["criteria"] = json!([]);
        let writer = self.writer(session);
        self.push(
            &writer,
            s,
            "delivery",
            json!({"node": name, "attempt": uid(attempt)}),
            body,
        )
    }

    fn owner_patch(&mut self, name: &str, s: i64, body: Value) -> u64 {
        let op = operator();
        self.push(&op, s, "plan.feature", json!({"node": name}), body)
    }

    fn agent_declare(&mut self, session: &'static str, name: &str, s: i64) -> u64 {
        let writer = self.writer(session);
        self.push(
            &writer,
            s,
            "plan.feature",
            json!({"node": name}),
            json!({"title": name, "slice": "s", "demo_kind": "cli_transcript",
                   "agent": agent(session)}),
        )
    }
}

fn free_at(events: &[Event], name: &str, from: i64, to: i64) -> i64 {
    let (mut low, mut high) = (from, to);
    assert_ne!(lease(events, low, name), Some(Lease::Free), "free already");
    assert_eq!(lease(events, high, name), Some(Lease::Free), "never free");
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        if lease(events, mid, name) == Some(Lease::Free) {
            high = mid;
        } else {
            low = mid;
        }
    }
    high
}

#[test]
fn the_grace_is_the_expected_step_duration_clamped_to_one_to_six_hours() {
    for (eta_s, grace_s) in [
        (20 * MIN, HOUR),
        (3 * HOUR, 3 * HOUR),
        (10 * HOUR, CLAIM_EXPIRY_S),
    ] {
        let mut world = World::new();
        world.start(S1, "a", 0, eta_s);
        let expiry = eta_s + grace_s;
        assert_eq!(
            free_at(&world.events, "a", eta_s, expiry + HOUR),
            expiry,
            "a {eta_s} s step"
        );
        let state = reduce_at(&world.events, expiry - 1);
        let claim = step(&state, "a").claim.clone().expect("claim");
        assert_eq!(claim.state, Lease::Stalled);
        assert_eq!(claim.since, at(eta_s));
        let state = reduce_at(&world.events, expiry);
        let feature = step(&state, "a");
        assert_eq!(feature.claim.as_ref().map(|c| c.since), Some(at(expiry)));
        assert_eq!(
            feature.correction.as_ref().map(|c| c.rule),
            Some(CorrectionRule::Silent)
        );
    }
    assert_eq!(CLAIM_EXPIRY_S, 6 * HOUR);
}

#[test]
fn the_grace_arithmetic_rounds_and_keeps_the_floor() {
    assert_eq!(grace(HOUR, Displacement::None), HOUR);
    assert_eq!(grace(HOUR, Displacement::Session), 30 * MIN);
    assert_eq!(grace(6 * HOUR, Displacement::Session), 90 * MIN);
    assert_eq!(grace(3 * HOUR, Displacement::Wavefront(2)), 2 * HOUR);
    assert_eq!(grace(3 * HOUR, Displacement::Wavefront(3)), 90 * MIN);
    assert_eq!(grace(3 * HOUR, Displacement::Wavefront(5)), HOUR);
    assert_eq!(grace(HOUR, Displacement::Wavefront(50)), 30 * MIN);
}

#[test]
fn a_quiet_agent_inside_its_eta_is_held_and_counted_running() {
    let mut world = World::new();
    world.start(S1, "a", 0, 2 * HOUR);
    let state = reduce_at(&world.events, HOUR);
    let project = project(&state);
    let feature = &project.features[&node("a")];
    assert_eq!(
        feature.liveness,
        agendar_core::model::state::Liveness::Quiet
    );
    assert_eq!(feature.claim.as_ref().map(|c| c.state), Some(Lease::Held));
    assert!(motion::is_moving(feature));
    assert_eq!(project.summary.active_agents, 0);
    assert_eq!(project.summary.variance, Variance::Active);
    assert_eq!(project.summary.stopped_steps, 0);
    let stats = stats::build(project, &world.events, at(HOUR));
    assert_eq!(stats.agents_running, 1);
}

#[test]
fn a_quiet_session_inside_its_eta_is_moving_on_the_owners_screens() {
    let mut world = World::new();
    world.start(S1, "a", 0, 2 * HOUR);
    let session = agendar_core::model::SessionId::parse(S1).expect("session");

    let state = reduce_at(&world.events, 51 * MIN);
    let project = project(&state);
    let agent = &project.sessions[&session];
    assert_eq!(agent.liveness, agendar_core::model::Liveness::Quiet);
    let feature = &project.features[&node("a")];
    assert_eq!(feature.claim.as_ref().map(|c| c.state), Some(Lease::Held));
    assert_eq!(
        motion::of_session(project, agent),
        motion::Motion::Moving {
            step: feature,
            since: feature.eta.as_ref().expect("eta").anchor,
        }
    );
    assert_eq!(motion::counts(project), (1, 0));

    let state = reduce_at(&world.events, 3 * HOUR);
    let project = self::project(&state);
    let feature = &project.features[&node("a")];
    assert_ne!(feature.claim.as_ref().map(|c| c.state), Some(Lease::Held));
    assert!(!motion::is_moving(feature));
    let agent = &project.sessions[&session];
    assert!(!matches!(
        motion::of_session(project, agent),
        motion::Motion::Moving { .. }
    ));
    assert_eq!(motion::counts(project).0, 0);

    let state = reduce_at(&world.events, 51 * MIN);
    let project = self::project(&state);
    let mut lost = project.sessions[&session].clone();
    lost.liveness = agendar_core::model::Liveness::Lost;
    assert!(!matches!(
        motion::of_session(project, &lost),
        motion::Motion::Moving { .. }
    ));
}

#[test]
fn a_session_that_moved_on_frees_its_old_step_after_the_floor() {
    let mut world = World::new();
    world.start(S1, "a", 0, 20 * MIN);
    world.start(S1, "b", 30 * MIN, 2 * HOUR);
    assert_eq!(
        free_at(&world.events, "a", 20 * MIN + 1, 3 * HOUR),
        20 * MIN + 30 * MIN,
        "a quarter of 1 h, floored at 30 min, from the ETA bound"
    );
    assert_eq!(lease(&world.events, HOUR, "b"), Some(Lease::Held));
}

#[test]
fn a_session_on_parallel_tracks_keeps_both_inside_their_window() {
    let mut world = World::new();
    world.start(S1, "a", 0, 2 * HOUR);
    world.start(S1, "b", 10 * MIN, 2 * HOUR);
    assert_eq!(lease(&world.events, 110 * MIN, "a"), Some(Lease::Held));
    assert_eq!(lease(&world.events, 110 * MIN, "b"), Some(Lease::Held));
    assert_eq!(
        free_at(&world.events, "a", 2 * HOUR + 1, 8 * HOUR),
        2 * HOUR + 30 * MIN
    );
}

#[test]
fn other_steps_moving_past_the_bound_shorten_the_grace() {
    let mut world = World::new();
    world.start(S1, "a", 0, 3 * HOUR);
    world.start(S2, "b", 3 * HOUR + 10 * MIN, 3 * HOUR);
    let alone = free_at(&world.events, "a", 3 * HOUR + 11 * MIN, DAY);
    assert_eq!(alone, 6 * HOUR);
    world.start(S3, "c", 3 * HOUR + 20 * MIN, 3 * HOUR);
    assert_eq!(
        free_at(&world.events, "a", 3 * HOUR + 21 * MIN, DAY),
        5 * HOUR
    );
    let mut early = World::new();
    early.start(S1, "a", 0, 3 * HOUR);
    early.start(S2, "b", HOUR, 3 * HOUR);
    early.start(S3, "c", 2 * HOUR, 3 * HOUR);
    assert_eq!(free_at(&early.events, "a", 3 * HOUR + 1, DAY), 6 * HOUR);
}

#[test]
fn a_free_step_parks_as_dormant_by_time_or_by_the_wavefront() {
    let mut world = World::new();
    world.start(S1, "a", 0, 20 * MIN);
    let state = reduce_at(&world.events, 80 * MIN);
    assert_eq!(
        step(&state, "a").claim.as_ref().map(|c| c.state),
        Some(Lease::Free)
    );
    assert!(!step(&state, "a").dormant);
    assert_eq!(project(&state).summary.stopped_steps, 1);
    assert_eq!(project(&state).summary.stale_steps, 1);
    assert_eq!(project(&state).summary.variance, Variance::Stopped);
    assert!(!step(&reduce_at(&world.events, 200 * MIN - 1), "a").dormant);
    let state = reduce_at(&world.events, 200 * MIN);
    let feature = step(&state, "a");
    assert!(feature.dormant);
    assert_eq!(feature.progress, agendar_core::model::Progress::Doing);
    let summary = &project(&state).summary;
    assert_eq!(summary.stopped_steps, 0, "dormant is parked, not stopped");
    assert_eq!(summary.stale_steps, 1);
    assert_eq!(summary.variance, Variance::Quiet);
    let wire = serde_json::to_value(feature).expect("json");
    assert_eq!(wire["dormant"], json!(true));

    let mut world = World::new();
    world.start(S1, "a", 0, 20 * MIN);
    world.start(S2, "b", 90 * MIN, 3 * HOUR);
    world.start(S2, "c", 91 * MIN, 3 * HOUR);
    assert!(!step(&reduce_at(&world.events, 92 * MIN), "a").dormant);
    world.start(S3, "d", 92 * MIN, 3 * HOUR);
    let state = reduce_at(&world.events, 93 * MIN);
    assert!(step(&state, "a").dormant);
    assert_eq!(project(&state).summary.variance, Variance::Active);
}

#[test]
fn a_host_behind_on_sync_keeps_its_full_grace_and_says_so() {
    let build = |lagging: bool| {
        let mut world = World::new();
        if lagging {
            world.hosts.insert(S1, HOST2);
        }
        world.start(S1, "a", 0, 3 * HOUR);
        world.start(S2, "b", 3 * HOUR + 10 * MIN, 3 * HOUR);
        world.start(S3, "c", 3 * HOUR + 20 * MIN, 3 * HOUR);
        world
    };
    let same = build(false);
    assert_eq!(free_at(&same.events, "a", 4 * HOUR, DAY), 5 * HOUR);
    let state = reduce_at(&same.events, 4 * HOUR);
    assert!(!step(&state, "a").claim.as_ref().expect("claim").sync_lag);

    let lagging = build(true);
    let state = reduce_at(&lagging.events, 4 * HOUR);
    let claim = step(&state, "a").claim.clone().expect("claim");
    assert_eq!(claim.state, Lease::Stalled);
    assert!(claim.sync_lag);
    let wire = serde_json::to_value(&claim).expect("json");
    assert_eq!(wire["sync_lag"], json!(true));
    assert_eq!(free_at(&lagging.events, "a", 4 * HOUR, DAY), 6 * HOUR);

    let mut short = World::new();
    short.hosts.insert(S1, HOST2);
    short.start(S1, "a", 0, 20 * MIN);
    short.start(S2, "b", 25 * MIN, HOUR);
    short.start(S3, "c", 30 * MIN, HOUR);
    let state = reduce_at(&short.events, 40 * MIN);
    assert!(!step(&state, "a").claim.as_ref().expect("claim").sync_lag);
    assert_eq!(free_at(&short.events, "a", 40 * MIN, DAY), 60 * MIN);
}

#[test]
fn decisions_reviews_pauses_and_open_questions_never_decay() {
    let mut world = World::new();
    world.start(S1, "a", 0, 20 * MIN);
    world.ask(S1, "a", MIN);
    let b = world.start(S2, "b", 0, 20 * MIN);
    world.deliver(S2, "b", b, 5 * MIN);
    world.start(S3, "c", 0, 20 * MIN);
    world.owner_patch("c", 2 * MIN, json!({"paused": true}));
    for (index, name) in ["e", "f", "g", "h"].iter().enumerate() {
        world.start(S2, name, HOUR + (index as i64) * MIN, 20 * MIN);
    }
    let state = reduce_at(&world.events, 30 * DAY);
    let a = step(&state, "a");
    assert_eq!(a.claim.as_ref().map(|c| c.state), Some(Lease::Held));
    assert!(a.claim.as_ref().is_some_and(|c| c.waiting_on.is_some()));
    assert!(!a.dormant);
    let b = step(&state, "b");
    assert_eq!(b.phase, Some(agendar_core::model::Phase::InReview));
    assert!(b.claim.is_none() && !b.dormant);
    let c = step(&state, "c");
    assert!(c.paused && c.claim.is_none() && !c.dormant);
    let summary = &project(&state).summary;
    for name in ["a", "b", "c"] {
        assert!(!step(&state, name).dormant, "{name}");
    }
    assert_eq!(summary.stale_steps, 4);

    let mut world = World::new();
    world.start(S1, "a", 0, 20 * MIN);
    world.ask(S1, "b", 5 * MIN);
    let state = reduce_at(&world.events, 30 * DAY);
    let claim = step(&state, "a").claim.clone().expect("claim");
    assert_eq!(claim.state, Lease::Held);
    assert!(claim.waiting_on.is_some());
    assert!(!step(&state, "a").dormant);
}

#[test]
fn abandoned_work_runs_no_demo_clock() {
    let mut world = World::new();
    world.start(S1, "a", 0, 20 * MIN);
    let state = reduce_at(&world.events, 5 * HOUR);
    assert_eq!(
        step(&state, "a").claim.as_ref().map(|c| c.state),
        Some(Lease::Free)
    );
    let budget = &project(&state).summary.budget;
    assert_eq!(budget.demo_gap_s, 0);
    assert_eq!(budget.demo_gap_node, None);
    assert!(!budget.blocked);
    assert_ne!(project(&state).summary.variance, Variance::NoDemo);
}

#[test]
fn live_work_stays_active_while_the_budget_reports_the_demo_gap() {
    let mut world = World::new();
    let attempt = world.start(S1, "a", 0, 6 * HOUR);
    let mut s = 0;
    while s < 5 * HOUR {
        s += 10 * MIN;
        world.pulse(S1, "a", attempt, s);
    }
    let state = reduce_at(&world.events, 5 * HOUR);
    let summary = &project(&state).summary;
    assert!(summary.budget.demo_gap_s >= 4 * 3600);
    assert!(summary.budget.blocked);
    assert_eq!(summary.budget.demo_gap_node, Some(node("a")));
    assert_eq!(summary.variance, Variance::Active);

    let state = reduce_at(&world.events, 6 * HOUR + 30 * MIN);
    assert_eq!(
        step(&state, "a").claim.as_ref().map(|c| c.state),
        Some(Lease::Stalled)
    );
    assert_eq!(project(&state).summary.variance, Variance::NoDemo);
}

#[test]
fn the_forecast_counts_abandoned_steps_but_no_work_for_them() {
    let mut world = World::new();
    for (index, name) in ["e", "f", "g"].iter().enumerate() {
        let start = (index as i64) * HOUR;
        let attempt = world.start(S2, name, start, HOUR);
        world.done(S2, name, attempt, start + 30 * MIN);
    }
    world.start(S1, "a", 0, 20 * MIN);
    world.start(S3, "b", 10 * HOUR, 2 * HOUR);
    let now = 10 * HOUR + 30 * MIN;
    let state = reduce_at(&world.events, now);
    let stats = stats::build(project(&state), &world.events, at(now));
    let forecast = stats.forecast.expect("forecast");
    assert_eq!(forecast.abandoned, 1);
    assert_eq!(forecast.agents, 1);
    assert_eq!(stats.agents_running, 1);
    assert_eq!(forecast.not_started, 3);
    let eta = step(&state, "b").eta.clone().expect("eta");
    let window = eta.likely_finish.unwrap_or(eta.agent_finish);
    let b_left = u64::try_from(window.latest.millis() - at(now).millis()).expect("left");
    let half_hour = 30 * 60 * 1000;
    assert_eq!(forecast.work_ms[1], b_left + 3 * half_hour);
}

#[test]
fn a_planned_step_the_project_moved_past_is_untouched_after_a_day() {
    let mut world = World::new();
    world.agent_declare(S1, "x", 0);
    for (index, name) in ["a", "b", "c"].iter().enumerate() {
        let start = HOUR + (index as i64) * HOUR;
        let attempt = world.start(S2, name, start, HOUR);
        world.done(S2, name, attempt, start + 30 * MIN);
    }
    assert!(!step(&reduce_at(&world.events, DAY - 1), "x").untouched);
    assert!(step(&reduce_at(&world.events, DAY), "x").untouched);
    let mut fewer = World::new();
    fewer.agent_declare(S1, "x", 0);
    for (index, name) in ["a", "b"].iter().enumerate() {
        let start = HOUR + (index as i64) * HOUR;
        let attempt = fewer.start(S2, name, start, HOUR);
        fewer.done(S2, name, attempt, start + 30 * MIN);
    }
    assert!(!step(&reduce_at(&fewer.events, 2 * DAY), "x").untouched);
    world.owner_patch("x", DAY + HOUR, json!({"priority": 1}));
    assert!(!step(&reduce_at(&world.events, 30 * DAY), "x").untouched);
}

#[test]
fn untouched_planned_steps_are_excluded_from_forecast_and_restore_when_kept() {
    let mut world = World::new();
    world.agent_declare(S1, "legacy/one", 0);
    world.agent_declare(S1, "legacy/two", 0);
    for (index, name) in ["a", "b", "c"].iter().enumerate() {
        let start = HOUR + (index as i64) * HOUR;
        let attempt = world.start(S2, name, start, HOUR);
        world.done(S2, name, attempt, start + 30 * MIN);
    }
    let now = DAY + 2 * HOUR;
    let state = reduce_at(&world.events, now);
    assert!(step(&state, "legacy/one").untouched);
    assert!(step(&state, "legacy/two").untouched);
    let built = stats::build(project(&state), &world.events, at(now));
    let forecast = built.forecast.expect("forecast");
    assert_eq!(forecast.not_started, 5);
    assert_eq!(forecast.open_steps, 5);
    assert_eq!(forecast.untouched, 2);
    let half_hour = 30 * 60 * 1000;
    assert_eq!(forecast.work_ms[1], 5 * half_hour);

    world.owner_patch("legacy/one", now + MIN, json!({"priority": 1}));
    let after = reduce_at(&world.events, now + 2 * MIN);
    assert!(!step(&after, "legacy/one").untouched);
    let built_after = stats::build(project(&after), &world.events, at(now + 2 * MIN));
    let forecast_after = built_after.forecast.expect("forecast after keep");
    assert_eq!(forecast_after.not_started, 6);
    assert_eq!(forecast_after.open_steps, 6);
    assert_eq!(forecast_after.untouched, 1);
    assert_eq!(forecast_after.work_ms[1], 6 * half_hour);
}

#[test]
fn cross_session_reconciled_free_step_does_not_pollute_calibration_or_stats() {
    let mut world = World::new();
    let abandoned = world.start(S1, "a", 0, 20 * MIN);
    let reconcile_at = 2 * DAY;
    assert_eq!(lease(&world.events, reconcile_at, "a"), Some(Lease::Free));

    let normal = world.start(S2, "b", reconcile_at - HOUR, HOUR);
    world.done(S2, "b", normal, reconcile_at - 30 * MIN);

    let s2_writer = world.writer(S2);
    world.push(
        &s2_writer,
        reconcile_at,
        "work.progress",
        json!({"node": "a", "attempt": uid(abandoned)}),
        json!({
            "agent": agent(S2),
            "status": "done",
            "evidence": [],
            "note": "Verified merged in 29802ecf0; cargo test green."
        }),
    );

    let state = reduce_at(&world.events, reconcile_at + MIN);
    let feature_a = step(&state, "a");
    assert_eq!(feature_a.progress, agendar_core::model::Progress::Done);
    assert_eq!(
        feature_a.claim, None,
        "reconciled done step clears active claim"
    );

    let (_, report) = agendar_core::reduce::reduce_with_report(
        &world.events,
        &ReduceContext {
            as_of: at(reconcile_at + MIN),
        },
    );
    let slug = agendar_core::model::ProjectSlug::parse(P).expect("slug");
    assert_eq!(report.calibration[&slug].samples.len(), 1);

    let built = stats::build(project(&state), &world.events, at(reconcile_at + MIN));
    assert_eq!(built.finished_24h, 1);
    assert_eq!(built.agent_ms_24h, 30 * 60 * 1000);
    assert_eq!(built.median_step_ms, Some(30 * 60 * 1000));

    let feed = agendar_core::reduce::activity::build(project(&state), &world.events);
    let entry = feed
        .iter()
        .find(|item| {
            item.node.as_ref().map(|n| n.as_str()) == Some("a")
                && item.msg.as_ref().map(|m| m.key.as_str()) == Some("act.finished")
        })
        .expect("reconciled finished activity entry");
    assert_eq!(
        entry.detail.as_deref(),
        Some("Verified merged in 29802ecf0; cargo test green.")
    );
}
