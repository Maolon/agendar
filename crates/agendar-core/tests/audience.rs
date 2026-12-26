mod support;

use std::collections::BTreeMap;

use agendar_core::model::{
    Event, EventId, Harness, Liveness, ProjectSlug, ProjectState, SessionId, SessionRole, UtcTime,
};
use agendar_core::reduce::audience::{Audience, Route, answer_route};
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::wake::waiting_items;
use serde_json::{Value, json};

const S1: &str = "00000000000000000000000101";
const S2: &str = "00000000000000000000000102";
const S3: &str = "00000000000000000000000103";
const HOST: &str = "h-00000000000000000000000001";
const OPERATOR: &str = "h-00000000000000000000000001/operator";
const STEWARD: &str = "h-00000000000000000000000001/steward";
const MIN: i64 = 60;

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

fn session(value: &str) -> SessionId {
    value.parse().expect("session")
}

struct World {
    events: Vec<Event>,
    next: u64,
    seq: BTreeMap<String, u64>,
}

impl World {
    fn new(sessions: &[&str]) -> Self {
        let mut world = Self {
            events: Vec::new(),
            next: 1_000,
            seq: BTreeMap::new(),
        };
        let project = json!({"title": "P", "brief": "b", "goal": "g"});
        world.push(OPERATOR, 0, "project.declared", json!({}), project);
        let step = json!({"title": "A", "slice": "core", "demo_kind": "cli_transcript"});
        world.push(OPERATOR, 0, "plan.feature", json!({"node": "core/a"}), step);
        for session in sessions {
            world.hello(session, 0);
        }
        world
    }

    fn push(&mut self, writer: &str, s: i64, kind: &str, refs: Value, body: Value) -> u64 {
        let event = self.next;
        self.next += 1;
        let seq = self.seq.entry(writer.to_owned()).or_insert(0);
        *seq += 1;
        let value = json!({
            "v": 1, "id": uid(event), "seq": *seq, "writer": writer, "ts": at(s),
            "project": "p", "refs": refs, "kind": kind, "body": body,
        });
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        event
    }

    fn by(&mut self, session: &str, s: i64, kind: &str, refs: Value, mut body: Value) -> u64 {
        body["agent"] = json!({"session": session, "harness": "claude_code"});
        self.push(&format!("{HOST}/s-{session}"), s, kind, refs, body)
    }

    fn hello(&mut self, session: &str, s: i64) {
        let body = json!({"message": "Session started", "boundary": false});
        self.by(session, s, "pulse", json!({}), body);
    }

    fn start(&mut self, session: &str, s: i64) {
        let eta = json!({"min_s": 600, "max_s": 1200});
        self.by(
            session,
            s,
            "work.progress",
            json!({"node": "core/a"}),
            json!({"status": "started", "eta": eta, "evidence": []}),
        );
    }

    fn ask(&mut self, session: &str, s: i64) -> u64 {
        let body = json!({"card": support::card(), "policy": support::policy_eval()});
        self.by(session, s, "decision.ask", json!({"node": "core/a"}), body)
    }

    fn answer(&mut self, ask: u64, s: i64) {
        let refs = json!({"node": "core/a", "ask": uid(ask), "causes": [uid(ask)]});
        let done_when = json!([{"id": "continues", "text": "It continues."}]);
        let body = json!({"option": "a", "done_when": done_when});
        self.push(OPERATOR, s, "decision.answer", refs, body);
    }

    fn say(&mut self, session: Option<&str>, s: i64, thread: Option<u64>) -> u64 {
        let (writer, author) = match session {
            Some(session) => (
                format!("{HOST}/s-{session}"),
                json!({"role": "agent", "agent": {"session": session, "harness": "claude_code"}}),
            ),
            None => (OPERATOR.to_owned(), json!({"role": "human"})),
        };
        let mut body = json!({"author": author, "body": "text"});
        let mut refs = json!({});
        match thread {
            Some(thread) => {
                body["thread_id"] = json!(uid(thread));
                refs = json!({"causes": [uid(thread)]});
            }
            None => body["subject"] = json!("Subject"),
        }
        self.push(&writer, s, "mail.posted", refs, body)
    }

    fn lost(&mut self, session: &str, s: i64) {
        let body = json!({"session": session, "process_start": 7, "reason": "exited"});
        self.push(STEWARD, s, "session.lost", json!({}), body);
    }

    fn continued(&mut self, session: &str, previous: &str, s: i64) {
        let body = json!({"session": session, "previous": previous});
        self.push(STEWARD, s, "session.continued", json!({}), body);
    }

    fn state(&self, s: i64) -> ProjectState {
        let mut state = reduce(&self.events, &ReduceContext { as_of: at(s) });
        state
            .projects
            .remove(&ProjectSlug::parse("p").expect("slug"))
            .expect("project")
    }
}

fn thread_route(state: &ProjectState, thread: u64, who: &str, since: i64, now: i64) -> Route {
    Audience::of_thread(state, &state.mail[&id(thread)]).route(
        state,
        Some(&session(who)),
        at(since),
        at(now),
    )
}

fn set(state: &mut ProjectState, who: &str, liveness: Liveness) {
    state
        .sessions
        .get_mut(&session(who))
        .expect("session")
        .liveness = liveness;
}

#[test]
fn a_reply_passes_to_one_other_agent_only_when_its_own_is_gone() {
    let mut world = World::new(&[S1, S2, S3]);
    let thread = world.say(Some(S1), MIN, None);
    world.say(None, 2 * MIN, Some(thread));
    let mut state = world.state(3 * MIN);
    let route = |state: &ProjectState, who: &str, waited: i64| {
        thread_route(state, thread, who, 2 * MIN, 2 * MIN + waited)
    };

    assert_eq!(route(&state, S1, 60 * MIN), Route::Yours);
    assert_eq!(route(&state, S2, 60 * MIN), Route::Taken);
    set(&mut state, S1, Liveness::Quiet);
    assert_eq!(route(&state, S2, 14 * MIN), Route::Taken);
    assert_eq!(route(&state, S2, 16 * MIN), Route::Inherited);
    assert_eq!(route(&state, S3, 16 * MIN), Route::Open, "one is asked");
    set(&mut state, S1, Liveness::Lost);
    assert_eq!(route(&state, S2, MIN), Route::Inherited);
    assert_eq!(route(&state, S3, MIN), Route::Open);
    assert_eq!(route(&state, S3, 600 * MIN), Route::Open, "never all");
    assert!(!Route::Inherited.holds_turn() && !Route::Open.tells() && !Route::Taken.tells());
}

#[test]
fn a_new_thread_is_offered_to_one_agent_leads_before_workers() {
    let mut world = World::new(&[S1, S2, S3]);
    let thread = world.say(None, 2 * MIN, None);
    let mut state = world.state(3 * MIN);
    let asked = |state: &ProjectState| -> Vec<&str> {
        [S1, S2, S3]
            .into_iter()
            .filter(|who| thread_route(state, thread, who, 2 * MIN, 3 * MIN) == Route::Offered)
            .collect()
    };
    assert_eq!(asked(&state), [S1], "the longest running");
    state.sessions.get_mut(&session(S1)).expect("S1").harness = Harness::Generic;
    assert_eq!(asked(&state), [S2], "no notice reaches a generic harness");
    state.sessions.get_mut(&session(S2)).expect("S2").role = SessionRole::Worker;
    assert_eq!(asked(&state), [S3], "a worker comes after a lead");
    set(&mut state, S3, Liveness::Quiet);
    assert_eq!(asked(&state), [S3], "even while the lead waits for it");
    state.sessions.get_mut(&session(S3)).expect("S3").role = SessionRole::Worker;
    assert_eq!(asked(&state), [S2], "only workers: still one");
}

#[test]
fn an_edited_message_waits_from_the_edit() {
    let mut world = World::new(&[S1, S2]);
    let thread = world.say(Some(S1), MIN, None);
    world.say(None, 2 * MIN, Some(thread));
    let mut state = world.state(60 * MIN);
    let thread = state.mail.get_mut(&id(thread)).expect("thread");
    thread.messages.last_mut().expect("message").edited_at = Some(at(59 * MIN));
    let items = waiting_items(&state, at(60 * MIN));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].at, at(59 * MIN));
}

#[test]
fn a_thread_reaches_one_of_its_agents_the_one_doing_the_step_first() {
    let mut world = World::new(&[S1, S2]);
    world.start(S1, MIN);
    let thread = world.say(Some(S2), 2 * MIN, None);
    world.say(None, 3 * MIN, Some(thread));
    let mut state = world.state(4 * MIN);
    state.mail.get_mut(&id(thread)).expect("thread").node = Some("core/a".parse().expect("node"));
    let route = |state: &ProjectState, who| thread_route(state, thread, who, 3 * MIN, 4 * MIN);
    assert_eq!(route(&state, S1), Route::Yours);
    assert_eq!(
        route(&state, S2),
        Route::Open,
        "both would act on one reply"
    );
    set(&mut state, S1, Liveness::Lost);
    assert_eq!(route(&state, S2), Route::Yours);
}

#[test]
fn a_conversation_that_was_lost_and_resumed_keeps_its_threads_and_answers() {
    let mut world = World::new(&[S1, S3]);
    let thread = world.say(Some(S1), MIN, None);
    let ask = world.ask(S1, 2 * MIN);
    world.lost(S1, 20 * MIN);
    world.hello(S2, 21 * MIN);
    world.continued(S2, S1, 21 * MIN);
    world.say(None, 22 * MIN, Some(thread));
    world.answer(ask, 22 * MIN);
    world.hello(S3, 22 * MIN);
    let state = world.state(23 * MIN);
    assert_eq!(state.sessions[&session(S1)].liveness, Liveness::Lost);
    let route = |who| thread_route(&state, thread, who, 22 * MIN, 23 * MIN);
    assert_eq!(route(S2), Route::Yours);
    assert_eq!(route(S3), Route::Taken);
    let decision = &state.decisions[&id(ask)];
    assert_eq!(decision.asked_by, session(S1));
    let answer = |who| answer_route(&state, decision, &session(who), at(23 * MIN));
    assert_eq!(answer(S2), Some(Route::Yours));
    assert_eq!(answer(S3), Some(Route::Taken));
}

#[test]
fn an_answer_is_told_to_the_asker_and_the_agent_doing_the_step_until_applied() {
    let mut world = World::new(&[S1, S2, S3]);
    world.start(S2, MIN);
    let ask = world.ask(S1, 2 * MIN);
    world.answer(ask, 3 * MIN);
    let mut state = world.state(4 * MIN);
    let answer = |state: &ProjectState, who| {
        answer_route(
            state,
            &state.decisions[&id(ask)],
            &session(who),
            at(4 * MIN),
        )
    };
    assert_eq!(answer(&state, S1), Some(Route::Yours));
    assert_eq!(answer(&state, S2), Some(Route::Yours));
    assert_eq!(answer(&state, S3), Some(Route::Taken));
    set(&mut state, S1, Liveness::Quiet);
    set(&mut state, S2, Liveness::Quiet);
    let late = |state: &ProjectState, who| {
        let decision = &state.decisions[&id(ask)];
        answer_route(state, decision, &session(who), at(600 * MIN))
    };
    assert_eq!(late(&state, S3), Some(Route::Taken), "silent, not gone");
    let mut gone = state.clone();
    set(&mut gone, S1, Liveness::Lost);
    set(&mut gone, S2, Liveness::Lost);
    assert_eq!(late(&gone, S3), Some(Route::Inherited));
    let applied = |state: &mut ProjectState, who| {
        state
            .decisions
            .get_mut(&id(ask))
            .expect("decision")
            .applied_sessions = vec![session(who)];
    };
    applied(&mut state, S2);
    assert_eq!(answer(&state, S1), None, "carried out: nothing left to ack");
    applied(&mut state, S1);
    assert_eq!(answer(&state, S2), Some(Route::Yours), "its step needs it");
    assert_eq!(answer(&state, S1), None);
}
