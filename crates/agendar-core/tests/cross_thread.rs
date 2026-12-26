mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use agendar_core::ErrorCode;
use agendar_core::model::{
    Event, EventId, HandoffAction, HandoffStatus, Harness, MailArtifact, MailHandoffState,
    MailThreadState, ProjectDeclared, ProjectSlug, SessionId, State, UtcTime,
};
use agendar_core::reduce::audience::{Audience, Route};
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::sessions::{RuntimeState, process_identity};
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::runtime::wake::{WakeTarget, waiting_items, warm_wake_signal};
use agendar_core::service::{HandoffSpec, Service};
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

const ALPHA: &str = "alpha";
const BETA: &str = "beta";
const OPERATOR: &str = "h-00000000000000000000000001/operator";
const PHONE: &str = "h-00000000000000000000000002/operator";
const AGENT_A: &str = "h-00000000000000000000000001/s-00000000000000000000000101";
const AGENT_B: &str = "h-00000000000000000000000001/s-00000000000000000000000102";
const SESSION_A: &str = "00000000000000000000000101";
const SESSION_B: &str = "00000000000000000000000102";

fn at(s: i64) -> UtcTime {
    UtcTime::parse("2026-12-01T00:00:00.000Z")
        .expect("timestamp")
        .add_seconds(s)
}

fn uid(value: u64) -> String {
    format!("{value:026}")
}

fn slug(name: &str) -> ProjectSlug {
    ProjectSlug::parse(name).expect("slug")
}

fn human() -> Value {
    json!({"role": "human"})
}

fn agent(session: &str) -> Value {
    json!({"role": "agent", "agent": {"session": session, "harness": "claude_code"}})
}

#[derive(Clone, Copy)]
struct By {
    project: &'static str,
    writer: &'static str,
    session: Option<&'static str>,
}

const HUMAN_A: By = By {
    project: ALPHA,
    writer: OPERATOR,
    session: None,
};
const HUMAN_B: By = By {
    project: BETA,
    writer: PHONE,
    session: None,
};
const BOT_A: By = By {
    project: ALPHA,
    writer: AGENT_A,
    session: Some(SESSION_A),
};
const BOT_B: By = By {
    project: BETA,
    writer: AGENT_B,
    session: Some(SESSION_B),
};

impl By {
    fn author(self) -> Value {
        self.session.map_or_else(human, agent)
    }
}

struct World {
    events: Vec<Event>,
    next: u64,
    seq: BTreeMap<(String, String), u64>,
}

impl World {
    fn new() -> Self {
        let mut world = Self {
            events: Vec::new(),
            next: 1000,
            seq: BTreeMap::new(),
        };
        for (by, title) in [(HUMAN_A, "Alpha app"), (HUMAN_B, "Beta service")] {
            world.push(
                by,
                0,
                "project.declared",
                json!([]),
                json!({"title": title, "brief": "b", "goal": "g"}),
            );
        }
        world
    }

    fn value(&mut self, by: By, s: i64, kind: &str, causes: Value, body: Value) -> Value {
        let event = self.next;
        self.next += 1;
        let seq = self
            .seq
            .entry((by.project.to_owned(), by.writer.to_owned()))
            .or_insert(0);
        *seq += 1;
        json!({
            "v": 1, "id": uid(event), "seq": *seq, "writer": by.writer, "ts": at(s),
            "project": by.project, "refs": {"causes": causes}, "kind": kind, "body": body,
        })
    }

    fn push(&mut self, by: By, s: i64, kind: &str, causes: Value, body: Value) -> EventId {
        let value = self.value(by, s, kind, causes, body);
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        EventId::parse(value["id"].as_str().expect("id")).expect("event id")
    }

    fn open(&mut self, by: By, s: i64, subject: &str) -> EventId {
        self.push(
            by,
            s,
            "mail.posted",
            json!([]),
            json!({"author": by.author(), "subject": subject, "body": format!("{subject} body")}),
        )
    }

    fn reply(&mut self, by: By, s: i64, thread: &EventId, body: &str, artifacts: Value) -> EventId {
        self.push(
            by,
            s,
            "mail.posted",
            json!([thread]),
            json!({"thread_id": thread, "author": by.author(), "body": body, "artifacts": artifacts}),
        )
    }

    fn handoff(
        &mut self,
        by: By,
        s: i64,
        thread: &EventId,
        to: (&str, &EventId),
        extra: Value,
    ) -> EventId {
        let mut artifact = json!({"kind": "handoff", "to_project": to.0, "to_thread": to.1});
        for (key, value) in extra.as_object().into_iter().flatten() {
            artifact[key] = value.clone();
        }
        self.reply(by, s, thread, "Please take this on", json!([artifact]))
    }

    fn act(
        &mut self,
        by: By,
        s: i64,
        handoff: &EventId,
        action: &str,
        max_hops: Option<u8>,
    ) -> EventId {
        let mut body = json!({
            "handoff_id": handoff, "chain_id": handoff, "actor": by.author(), "action": action,
        });
        if let Some(hops) = max_hops {
            body["max_hops"] = json!(hops);
        }
        self.push(by, s, "mail.handoff", json!([]), body)
    }
}

fn converged(events: &[Event], as_of: UtcTime) -> State {
    let context = ReduceContext { as_of };
    let forward = reduce(events, &context);
    let mut reversed = events.to_vec();
    reversed.reverse();
    let mut rotated = events.to_vec();
    rotated.rotate_left(events.len() / 3);
    let interleaved: Vec<Event> = events
        .iter()
        .skip(1)
        .step_by(2)
        .chain(events.iter().step_by(2))
        .cloned()
        .collect();
    for other in [reversed, rotated, interleaved] {
        assert_eq!(reduce(&other, &context), forward, "order-independent state");
    }
    forward
}

fn thread<'a>(state: &'a State, project: &str, id: &EventId) -> &'a MailThreadState {
    &state.projects[&slug(project)].mail[id]
}

fn outgoing<'a>(state: &'a State, project: &str, id: &EventId) -> &'a [MailHandoffState] {
    &thread(state, project, id).outgoing_handoffs
}

fn status(state: &State, handoff: &EventId) -> HandoffStatus {
    state
        .projects
        .values()
        .flat_map(|project| project.mail.values())
        .flat_map(|thread| &thread.outgoing_handoffs)
        .find(|candidate| &candidate.id == handoff)
        .expect("handoff projected")
        .status
}

fn handoff_items(state: &State, project: &str, now: UtcTime) -> Vec<EventId> {
    waiting_items(&state.projects[&slug(project)], now)
        .into_iter()
        .filter_map(|item| match item.target {
            WakeTarget::Handoff { handoff_id, .. } => Some(handoff_id),
            _ => None,
        })
        .collect()
}

#[test]
fn thread_refs_and_links_become_backlinks_across_projects() {
    let mut world = World::new();
    let a = world.open(HUMAN_A, 10, "Login is slow");
    let b = world.open(HUMAN_B, 20, "Auth API latency");
    let b2 = world.open(HUMAN_B, 25, "Token cache");
    let first = world.reply(
        BOT_A,
        30,
        &a,
        "Linked",
        json!([{"kind": "thread_ref", "project": BETA, "thread_id": b, "title": "Auth API latency"}]),
    );
    let latest = world.reply(
        BOT_A,
        40,
        &a,
        &format!("Still blocked on agendar://thread/{BETA}/{b}."),
        json!([]),
    );
    world.reply(
        HUMAN_B,
        50,
        &b,
        &format!(
            "From agendar://thread/{ALPHA}/{a} and agendar://thread/{b2}, not agendar://thread/{b}"
        ),
        json!([]),
    );
    let state = converged(&world.events, at(100));

    let to_b = &thread(&state, BETA, &b).referenced_by;
    assert_eq!(to_b.len(), 1, "one backlink per linking thread");
    assert_eq!(to_b[0].project, slug(ALPHA));
    assert_eq!(to_b[0].project_title, "Alpha app");
    assert_eq!(to_b[0].thread_id, a);
    assert_eq!(to_b[0].message_id, latest, "the latest linking message");
    assert_ne!(to_b[0].message_id, first);
    assert_eq!(to_b[0].title, "Login is slow");
    assert!(!to_b[0].by_human);

    let to_a = &thread(&state, ALPHA, &a).referenced_by;
    assert_eq!(to_a.len(), 1);
    assert_eq!((&to_a[0].project, &to_a[0].thread_id), (&slug(BETA), &b));
    assert!(to_a[0].by_human);
    assert_eq!(thread(&state, BETA, &b2).referenced_by.len(), 1);
    assert!(thread(&state, BETA, &b).incoming_handoffs.is_empty());
    assert!(!thread(&state, BETA, &b).needs_peer_handoff);
}

#[test]
fn a_human_handoff_wakes_the_target_until_acked_answered_exhausted_or_stopped() {
    let mut world = World::new();
    let a = world.open(HUMAN_A, 10, "Login is slow");
    let b = world.open(BOT_B, 20, "Auth API latency");
    let h1 = world.handoff(HUMAN_A, 30, &a, (BETA, &b), json!({"max_hops": 2}));
    let state = converged(&world.events, at(40));
    let incoming = &thread(&state, BETA, &b).incoming_handoffs;
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].status, HandoffStatus::Waiting);
    assert_eq!((incoming[0].hop, incoming[0].max_hops), (1, 2));
    assert_eq!(incoming[0].chain_id, h1);
    assert_eq!(incoming[0].from_project_title, "Alpha app");
    assert_eq!(incoming[0].to_thread_title, "Auth API latency");
    assert_eq!(incoming[0].author_label, "You");
    assert!(thread(&state, BETA, &b).needs_peer_handoff);
    assert!(
        !thread(&state, BETA, &b).needs_agent_ack,
        "a peer handoff never stands in for the human's ack"
    );
    assert_eq!(outgoing(&state, ALPHA, &a)[0], incoming[0]);
    assert_eq!(
        handoff_items(&state, BETA, at(40)),
        std::slice::from_ref(&h1)
    );
    let item = waiting_items(&state.projects[&slug(BETA)], at(40))
        .into_iter()
        .find(|item| matches!(item.target, WakeTarget::Handoff { .. }))
        .expect("handoff item");
    assert_eq!(item.key, format!("handoff:{b}:{h1}"));
    assert_eq!(
        warm_wake_signal(&slug(BETA), &item.target),
        format!(
            "Agendar warm wake for project beta. Peer handoff {h1} from project alpha (thread {a}) is waiting on thread {b}. Run agendar inbox and agendar mail list, read and ack what waits, and proceed per the Agendar skill."
        )
    );
    assert_eq!(
        item.owner_session.as_ref().map(SessionId::as_str),
        Some(SESSION_B)
    );
    let beta = &state.projects[&slug(BETA)];
    let route = |who: &str| {
        let who = who.parse().expect("session");
        Audience::of_handoff(beta, &beta.mail[&b], &incoming[0]).route(
            beta,
            Some(&who),
            incoming[0].updated_at,
            at(40),
        )
    };
    assert_eq!(route(SESSION_B), Route::Yours);
    assert_eq!(route(SESSION_A), Route::Taken);
    assert!(handoff_items(&state, BETA, at(30 + 2 * 3600)).is_empty());

    world.act(BOT_B, 50, &h1, "ack", None);
    let state = converged(&world.events, at(60));
    assert_eq!(status(&state, &h1), HandoffStatus::Accepted);
    assert!(handoff_items(&state, BETA, at(60)).is_empty());
    assert!(!thread(&state, BETA, &b).needs_peer_handoff);
    let acked = thread(&state, BETA, &b).incoming_handoffs[0]
        .acked_by
        .clone()
        .expect("acked by");
    assert_eq!(acked.session.as_str(), SESSION_B);

    let h2 = world.handoff(BOT_B, 70, &b, (ALPHA, &a), json!({"in_reply_to": h1}));
    let state = converged(&world.events, at(80));
    assert_eq!(status(&state, &h1), HandoffStatus::Completed);
    let back = &thread(&state, ALPHA, &a).incoming_handoffs[0];
    assert_eq!((back.hop, back.status), (2, HandoffStatus::Waiting));
    assert_eq!(back.chain_id, h1);
    assert_eq!(
        handoff_items(&state, ALPHA, at(80)),
        std::slice::from_ref(&h2)
    );
    assert!(handoff_items(&state, BETA, at(80)).is_empty());

    let h3 = world.handoff(BOT_A, 90, &a, (BETA, &b), json!({"in_reply_to": h2}));
    let state = converged(&world.events, at(100));
    assert_eq!(status(&state, &h2), HandoffStatus::Completed);
    assert_eq!(status(&state, &h3), HandoffStatus::BudgetExhausted);
    assert!(handoff_items(&state, BETA, at(100)).is_empty());
    assert!(thread(&state, ALPHA, &a).has_pending_handoff_approval);

    world.act(HUMAN_B, 110, &h3, "approve", None);
    let state = converged(&world.events, at(120));
    assert_eq!(status(&state, &h3), HandoffStatus::Waiting);
    assert_eq!(outgoing(&state, ALPHA, &a)[1].max_hops, 6);
    assert_eq!(
        handoff_items(&state, BETA, at(120)),
        std::slice::from_ref(&h3)
    );
    assert!(!thread(&state, ALPHA, &a).has_pending_handoff_approval);

    world.act(HUMAN_A, 130, &h3, "stop", None);
    let state = converged(&world.events, at(140));
    for id in [&h1, &h2, &h3] {
        assert_eq!(status(&state, id), HandoffStatus::Stopped);
    }
    assert!(handoff_items(&state, BETA, at(140)).is_empty());
    assert!(handoff_items(&state, ALPHA, at(140)).is_empty());
}

#[test]
fn an_agents_handoff_waits_for_approval_and_can_be_declined() {
    let mut world = World::new();
    let a = world.open(HUMAN_A, 10, "Login is slow");
    let b = world.open(HUMAN_B, 20, "Auth API latency");
    let h1 = world.handoff(BOT_A, 30, &a, (BETA, &b), json!({}));
    let state = converged(&world.events, at(40));
    assert_eq!(status(&state, &h1), HandoffStatus::PendingApproval);
    assert!(
        handoff_items(&state, BETA, at(40)).is_empty(),
        "no wake before approval"
    );
    assert!(!thread(&state, BETA, &b).needs_peer_handoff);
    assert!(thread(&state, ALPHA, &a).has_pending_handoff_approval);

    world.act(BOT_A, 45, &h1, "ack", None);
    let state = converged(&world.events, at(46));
    assert_eq!(status(&state, &h1), HandoffStatus::PendingApproval);

    world.act(HUMAN_A, 50, &h1, "approve", None);
    let state = converged(&world.events, at(60));
    assert_eq!(status(&state, &h1), HandoffStatus::Waiting);
    assert_eq!(
        handoff_items(&state, BETA, at(60)),
        std::slice::from_ref(&h1)
    );
    assert_eq!(outgoing(&state, ALPHA, &a)[0].updated_at, at(50));

    let h2 = world.handoff(BOT_A, 70, &a, (BETA, &b), json!({}));
    world.act(HUMAN_B, 80, &h2, "decline", None);
    let state = converged(&world.events, at(90));
    assert_eq!(status(&state, &h2), HandoffStatus::Declined);
    assert_eq!(
        status(&state, &h1),
        HandoffStatus::Waiting,
        "chains are apart"
    );
    assert_eq!(handoff_items(&state, BETA, at(90)), [h1]);
}

#[test]
fn a_handoff_that_answers_nothing_it_received_starts_its_own_chain() {
    let mut world = World::new();
    let a = world.open(HUMAN_A, 10, "Login is slow");
    let a2 = world.open(HUMAN_A, 12, "Other alpha thread");
    let b = world.open(HUMAN_B, 20, "Auth API latency");
    let h1 = world.handoff(HUMAN_A, 30, &a, (BETA, &b), json!({}));
    let forged = world.handoff(BOT_A, 40, &a2, (BETA, &b), json!({"in_reply_to": h1}));
    let state = converged(&world.events, at(50));
    let projected = outgoing(&state, ALPHA, &a2)[0].clone();
    assert_eq!(projected.id, forged);
    assert_eq!((projected.hop, &projected.chain_id), (1, &forged));
    assert_eq!(projected.status, HandoffStatus::PendingApproval);
    assert_eq!(status(&state, &h1), HandoffStatus::Waiting);
}

#[test]
fn the_wire_refuses_self_loops_agent_approvals_and_extra_handoffs() {
    let mut world = World::new();
    let a = world.open(HUMAN_A, 10, "Login is slow");
    let b = world.open(HUMAN_B, 20, "Auth API latency");
    let detail = |value: &Value| {
        support::parse_value(value)
            .expect_err("refused")
            .detail()
            .map(str::to_owned)
    };
    let to_self = world.value(
        HUMAN_A,
        30,
        "mail.posted",
        json!([a]),
        json!({"thread_id": a, "author": human(), "body": "x",
               "artifacts": [{"kind": "handoff", "to_project": ALPHA, "to_thread": a}]}),
    );
    assert_eq!(detail(&to_self).as_deref(), Some("mail_handoff_self"));
    let two = world.value(
        HUMAN_A,
        30,
        "mail.posted",
        json!([a]),
        json!({"thread_id": a, "author": human(), "body": "x", "artifacts": [
            {"kind": "handoff", "to_project": BETA, "to_thread": b},
            {"kind": "handoff", "to_project": BETA, "to_thread": b},
        ]}),
    );
    assert_eq!(detail(&two).as_deref(), Some("mail_handoff_artifact_count"));
    let budget = world.value(
        HUMAN_A,
        30,
        "mail.posted",
        json!([a]),
        json!({"thread_id": a, "author": human(), "body": "x",
               "artifacts": [{"kind": "handoff", "to_project": BETA, "to_thread": b, "max_hops": 9}]}),
    );
    assert_eq!(detail(&budget).as_deref(), Some("mail_handoff_max_hops"));
    let chain = world.value(
        HUMAN_A,
        30,
        "mail.posted",
        json!([a]),
        json!({"thread_id": a, "author": human(), "body": "x",
               "artifacts": [{"kind": "handoff", "to_project": BETA, "to_thread": b, "chain_id": b}]}),
    );
    assert_eq!(detail(&chain).as_deref(), Some("mail_handoff_chain"));
    let edit = world.value(
        HUMAN_A,
        30,
        "mail.edited",
        json!([a]),
        json!({"thread_id": a, "message_id": a, "author": human(), "body": "x",
               "artifacts": [{"kind": "handoff", "to_project": BETA, "to_thread": b}]}),
    );
    assert_eq!(detail(&edit).as_deref(), Some("mail_handoff_edit"));
    for action in ["approve", "decline", "stop"] {
        let forged = world.value(
            BOT_B,
            30,
            "mail.handoff",
            json!([]),
            json!({"handoff_id": a, "chain_id": a, "actor": agent(SESSION_B), "action": action}),
        );
        assert_eq!(
            detail(&forged).as_deref(),
            Some("mail_handoff_actor"),
            "{action}"
        );
    }
    let human_ack = world.value(
        HUMAN_B,
        30,
        "mail.handoff",
        json!([]),
        json!({"handoff_id": a, "chain_id": a, "actor": human(), "action": "ack"}),
    );
    assert_eq!(detail(&human_ack).as_deref(), Some("mail_handoff_actor"));
}

#[test]
fn approvals_raise_the_budget_up_to_eight_and_never_past_it() {
    let mut world = World::new();
    let a = world.open(HUMAN_A, 10, "Login is slow");
    let b = world.open(HUMAN_B, 20, "Auth API latency");
    let h1 = world.handoff(BOT_A, 30, &a, (BETA, &b), json!({"max_hops": 1}));
    world.act(HUMAN_A, 31, &h1, "approve", Some(8));
    let mut previous = h1.clone();
    let sides = [(BOT_B, &b, (ALPHA, &a)), (BOT_A, &a, (BETA, &b))];
    for hop in 2..=9_i64 {
        let (by, from, to) = sides[usize::from(hop % 2 == 1)];
        previous = world.handoff(
            by,
            30 + hop * 10,
            from,
            to,
            json!({"in_reply_to": previous}),
        );
    }
    let state = converged(&world.events, at(200));
    let ninth = status(&state, &previous);
    assert_eq!(ninth, HandoffStatus::BudgetExhausted, "hop 9 is past 8");
    world.act(HUMAN_B, 210, &previous, "approve", None);
    let state = converged(&world.events, at(220));
    assert_eq!(status(&state, &previous), HandoffStatus::BudgetExhausted);
}

struct Two {
    _temp: tempfile::TempDir,
    service: Service,
    alpha: SessionId,
    beta: SessionId,
}

fn open_two() -> Two {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let alpha = register(&service, &repo, ALPHA, "agent-alpha");
    let beta = register(&service, &repo, BETA, "agent-beta");
    for (project, session, title) in [(ALPHA, &alpha, "Alpha app"), (BETA, &beta, "Beta service")] {
        let patch: ProjectDeclared = serde_json::from_value(json!({
            "title": title, "brief": "Cross-project threads.", "goal": "Hand work over."
        }))
        .expect("project");
        service
            .declare_project(&slug(project), session, patch, None)
            .expect("declare");
    }
    Two {
        _temp: temp,
        service,
        alpha,
        beta,
    }
}

fn register(service: &Service, repo: &Path, project: &str, harness_session: &str) -> SessionId {
    let pid = std::process::id();
    register_session(
        service,
        SessionRegistration {
            project: slug(project),
            harness: Harness::Generic,
            harness_session_id: harness_session.to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo.to_path_buf(),
            terminal_id: None,
        },
    )
    .expect("register")
}

fn human_post(
    service: &Service,
    project: &str,
    thread: Option<&EventId>,
    body: &str,
    artifacts: Vec<MailArtifact>,
) -> EventId {
    service
        .mail_post_human(
            &slug(project),
            thread,
            thread.is_none().then(|| body.to_owned()),
            None,
            None,
            body.to_owned(),
            Vec::new(),
            artifacts,
        )
        .expect("human post")
        .message_id
}

fn state(service: &Service) -> State {
    service.export_state(SystemClock.now()).expect("state")
}

fn id_of(value: &Value, key: &str) -> EventId {
    EventId::parse(value[key].as_str().expect(key)).expect("event id")
}

#[test]
fn other_projects_read_read_only_and_reads_expand_referenced_threads() {
    let two = open_two();
    let service = &two.service;
    let b = human_post(service, BETA, None, "Auth API latency", Vec::new());
    let refs = service
        .resolve_thread_refs(&slug(ALPHA), &[format!("{BETA}/{b}")])
        .expect("thread ref");
    assert!(matches!(
        &refs[0],
        MailArtifact::ThreadRef { project, title: Some(title), .. }
            if project == &slug(BETA) && title == "Auth API latency"
    ));
    let opened = service
        .mail_open_agent(
            &slug(ALPHA),
            &two.alpha,
            "Login is slow".to_owned(),
            None,
            "Depends on beta".to_owned(),
            Vec::new(),
            refs,
            vec!["question".to_owned()],
            false,
            false,
            None,
        )
        .expect("open");
    let a = id_of(&opened, "thread_id");

    let read = service
        .mail_read_agent(&slug(ALPHA), &two.alpha, &a, false)
        .expect("read own");
    assert_eq!(read.referenced_threads.len(), 1);
    let linked = &read.referenced_threads[0];
    assert!(linked.found);
    assert_eq!(linked.project, slug(BETA));
    assert_eq!(linked.project_title.as_deref(), Some("Beta service"));
    assert_eq!(linked.title.as_deref(), Some("Auth API latency"));
    assert_eq!(linked.latest_from, Some("human"));

    let backlinks = &state(service).projects[&slug(BETA)].mail[&b].referenced_by;
    assert_eq!(backlinks.len(), 1);
    assert_eq!(backlinks[0].thread_id, a);

    let other = service
        .mail_read(&slug(BETA), &b, false)
        .expect("read beta");
    assert_eq!(other.thread.id, b);
    assert_eq!(other.referenced_threads.len(), 0);
    let runtime = RuntimeState::load(service.local(), service.vault()).expect("runtime");
    assert!(!runtime.sessions[&two.alpha].mail_seen.contains_key(&b));

    let all = service
        .mail_list_all(false, false, &[], false)
        .expect("all projects");
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|item| item.project.is_some()));

    let refused = service
        .mail_reply_agent(
            &slug(BETA),
            &two.alpha,
            &b,
            "Hi".to_owned(),
            Vec::new(),
            Vec::new(),
            false,
            None,
        )
        .expect_err("cross-project write");
    assert_eq!(refused.code(), ErrorCode::Context);
    assert_eq!(refused.detail(), Some("session_project_mismatch"));

    let missing = service
        .resolve_thread_refs(&slug(ALPHA), &[format!("{BETA}/{}", uid(42))])
        .expect_err("missing thread");
    assert_eq!(missing.code(), ErrorCode::NotFound);
}

#[test]
fn handoffs_flow_between_projects_through_the_service() {
    let two = open_two();
    let service = &two.service;
    let a = human_post(service, ALPHA, None, "Login is slow", Vec::new());
    let b = human_post(service, BETA, None, "Auth API latency", Vec::new());

    let own = service
        .handoff_artifact(
            &slug(ALPHA),
            Some(&a),
            HandoffSpec {
                to_project: Some(slug(ALPHA)),
                to_thread: Some(a.clone()),
                ..HandoffSpec::default()
            },
        )
        .expect_err("self");
    assert_eq!(own.detail(), Some("mail_handoff_self"));

    let artifact = service
        .handoff_artifact(
            &slug(ALPHA),
            Some(&a),
            HandoffSpec {
                to_project: Some(slug(BETA)),
                to_thread: Some(b.clone()),
                max_hops: Some(3),
                ..HandoffSpec::default()
            },
        )
        .expect("handoff");
    let h1 = human_post(
        service,
        ALPHA,
        Some(&a),
        "Beta, the token endpoint takes 2s",
        vec![artifact],
    );
    let inbox = service
        .mail_handoff_inbox(&slug(BETA), &two.beta, false)
        .expect("beta inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].handoff_id, h1);
    assert_eq!(inbox[0].from_project, slug(ALPHA));
    assert!(inbox[0].read_source.contains("--from-project alpha"));
    assert!(
        service
            .mail_handoff_inbox(&slug(ALPHA), &two.alpha, false)
            .expect("alpha inbox")
            .is_empty()
    );

    let wrong = service
        .mail_handoff_agent(
            &slug(ALPHA),
            &two.alpha,
            &h1,
            HandoffAction::Ack,
            None,
            None,
        )
        .expect_err("not incoming");
    assert_eq!(wrong.detail(), Some("mail_handoff_not_incoming"));
    let approve = service
        .mail_handoff_agent(
            &slug(BETA),
            &two.beta,
            &h1,
            HandoffAction::Approve,
            None,
            None,
        )
        .expect_err("agents never approve");
    assert_eq!(approve.code(), ErrorCode::Policy);

    let acked = service
        .mail_handoff_agent(
            &slug(BETA),
            &two.beta,
            &h1,
            HandoffAction::Ack,
            Some("On it".into()),
            None,
        )
        .expect("ack");
    assert_eq!(acked["status"], "accepted");
    assert!(
        service
            .mail_handoff_inbox(&slug(BETA), &two.beta, false)
            .expect("inbox")
            .is_empty()
    );
    let again = service
        .mail_handoff_agent(&slug(BETA), &two.beta, &h1, HandoffAction::Ack, None, None)
        .expect("ack again");
    assert_eq!(again["already"], true);

    let sent = service
        .mail_handoff_send_agent(
            &slug(BETA),
            &two.beta,
            &b,
            HandoffSpec {
                in_reply_to: Some(h1.clone()),
                ..HandoffSpec::default()
            },
            "Cached the token; please retest".to_owned(),
            Vec::new(),
            Vec::new(),
            Some("answer-1"),
        )
        .expect("answer");
    assert_eq!(sent["hop"], 2);
    assert_eq!(sent["status"], "waiting");
    assert_eq!(sent["needs_human_approval"], false);
    assert_eq!(id_of(&sent, "chain_id"), h1);
    let h2 = id_of(&sent, "handoff_id");
    let replay = service
        .mail_handoff_send_agent(
            &slug(BETA),
            &two.beta,
            &b,
            HandoffSpec {
                in_reply_to: Some(h1.clone()),
                ..HandoffSpec::default()
            },
            "Cached the token; please retest".to_owned(),
            Vec::new(),
            Vec::new(),
            Some("answer-1"),
        )
        .expect("replay");
    assert_eq!(id_of(&replay, "handoff_id"), h2);
    let shown = state(service);
    assert_eq!(status(&shown, &h1), HandoffStatus::Completed);
    let alpha_inbox = service
        .mail_handoff_inbox(&slug(ALPHA), &two.alpha, false)
        .expect("alpha inbox");
    assert_eq!(alpha_inbox.len(), 1);
    assert_eq!(alpha_inbox[0].handoff_id, h2);

    let c = human_post(service, BETA, None, "Rate limits", Vec::new());
    let own_chain = service
        .mail_handoff_send_agent(
            &slug(ALPHA),
            &two.alpha,
            &a,
            HandoffSpec {
                to_project: Some(slug(BETA)),
                to_thread: Some(c.clone()),
                ..HandoffSpec::default()
            },
            "Can beta raise our limit?".to_owned(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .expect("agent chain");
    assert_eq!(own_chain["status"], "pending_approval");
    assert_eq!(own_chain["needs_human_approval"], true);
    let h3 = id_of(&own_chain, "handoff_id");
    assert!(
        !service
            .mail_handoff_inbox(&slug(BETA), &two.beta, false)
            .expect("inbox")
            .iter()
            .any(|item| item.handoff_id == h3)
    );
    let approved = service
        .mail_handoff_human(&slug(BETA), &h3, HandoffAction::Approve, None, None)
        .expect("approve");
    assert!(approved.is_some());
    assert_eq!(status(&state(service), &h3), HandoffStatus::Waiting);
    assert!(
        service
            .mail_handoff_human(&slug(BETA), &h3, HandoffAction::Approve, None, None)
            .expect("approve again")
            .is_none(),
        "an approval that stands writes nothing"
    );

    service
        .mail_handoff_human(
            &slug(ALPHA),
            &h2,
            HandoffAction::Stop,
            Some("Enough".into()),
            None,
        )
        .expect("stop");
    let shown = state(service);
    assert_eq!(status(&shown, &h2), HandoffStatus::Stopped);
    assert_eq!(status(&shown, &h3), HandoffStatus::Waiting);
    let closed = service
        .mail_handoff_send_agent(
            &slug(ALPHA),
            &two.alpha,
            &a,
            HandoffSpec {
                in_reply_to: Some(h2.clone()),
                ..HandoffSpec::default()
            },
            "One more".to_owned(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .expect_err("stopped chain");
    assert_eq!(closed.detail(), Some("mail_handoff_chain_closed"));

    let listed = service
        .mail_handoff_list(&slug(ALPHA), Some(&a), false)
        .expect("list");
    assert_eq!(listed["outgoing"].as_array().expect("outgoing").len(), 2);
    assert_eq!(listed["incoming"].as_array().expect("incoming").len(), 1);
}

#[test]
fn active_peer_handoff_holds_source_step_even_after_displaced_work_and_eta() {
    let mut world = World::new();
    let alpha_thread = world.open(HUMAN_A, 10, "Theme studio");
    let beta_thread = world.open(HUMAN_B, 10, "Ark runner");

    let push_node = |world: &mut World,
                     by: By,
                     s: i64,
                     node: &str,
                     kind: &str,
                     attempt: Option<&EventId>,
                     body: Value|
     -> EventId {
        let mut value = world.value(by, s, kind, json!([]), body);
        value["refs"]["node"] = json!(node);
        if let Some(attempt) = attempt {
            value["refs"]["attempt"] = json!(attempt);
        }
        world
            .events
            .push(support::parse_value(&value).expect("node event"));
        EventId::parse(value["id"].as_str().expect("id")).expect("id")
    };

    let bot_agent = |session: &str| json!({"session": session, "harness": "claude_code"});

    push_node(
        &mut world,
        BOT_A,
        20,
        "feature/joint",
        "plan.feature",
        None,
        json!({"agent": bot_agent(SESSION_A), "title": "Joint build", "slice": "ui", "demo_kind": "screenshot"}),
    );
    let _joint_attempt = push_node(
        &mut world,
        BOT_A,
        21,
        "feature/joint",
        "work.progress",
        None,
        json!({"agent": bot_agent(SESSION_A), "status": "started", "eta": {"min_s": 1800, "max_s": 3600}, "evidence": []}),
    );
    let h1 = world.handoff(BOT_A, 25, &alpha_thread, (BETA, &beta_thread), json!({}));
    world.act(HUMAN_A, 30, &h1, "approve", None);
    world.act(BOT_B, 40, &h1, "ack", None);

    push_node(
        &mut world,
        BOT_B,
        60,
        "bench/joint-run",
        "plan.feature",
        None,
        json!({"agent": bot_agent(SESSION_B), "title": "Run joint build", "slice": "core", "demo_kind": "cli_transcript"}),
    );
    let beta_attempt = push_node(
        &mut world,
        BOT_B,
        61,
        "bench/joint-run",
        "work.progress",
        None,
        json!({"agent": bot_agent(SESSION_B), "status": "started", "eta": {"min_s": 7200, "max_s": 10800}, "evidence": []}),
    );

    push_node(
        &mut world,
        BOT_A,
        1200,
        "fix/side",
        "plan.feature",
        None,
        json!({"agent": bot_agent(SESSION_A), "title": "Quick side fix", "slice": "ui", "demo_kind": "screenshot"}),
    );
    let side_attempt = push_node(
        &mut world,
        BOT_A,
        1201,
        "fix/side",
        "work.progress",
        None,
        json!({"agent": bot_agent(SESSION_A), "status": "started", "eta": {"min_s": 300, "max_s": 600}, "evidence": []}),
    );
    let mid = converged(&world.events, at(1300));
    let alpha_mid = &mid.projects[&slug(ALPHA)];
    let side_mid = &alpha_mid.features[&agendar_core::model::NodePath::parse("fix/side").unwrap()];
    assert!(
        side_mid.claim.as_ref().is_some_and(
            |c| c.state == agendar_core::model::Lease::Held && c.waiting_on_handoff.is_none()
        ),
        "a step started after an earlier handoff must move normally"
    );

    push_node(
        &mut world,
        BOT_A,
        1500,
        "fix/side",
        "work.progress",
        Some(&side_attempt),
        json!({"agent": bot_agent(SESSION_A), "status": "done", "evidence": []}),
    );

    push_node(
        &mut world,
        BOT_B,
        7200,
        "bench/joint-run",
        "pulse",
        Some(&beta_attempt),
        json!({"agent": bot_agent(SESSION_B), "message": "Wave 2 running", "boundary": false}),
    );

    let state = converged(&world.events, at(7500));
    let alpha = &state.projects[&slug(ALPHA)];
    let joint = &alpha.features[&agendar_core::model::NodePath::parse("feature/joint").unwrap()];
    let claim = joint.claim.as_ref().expect("claim");
    assert_eq!(claim.state, agendar_core::model::Lease::Held);
    assert_eq!(
        claim.waiting_on_handoff.as_ref().map(|h| (
            &h.handoff_id,
            h.project.as_str(),
            &h.thread_id
        )),
        Some((&h1, BETA, &beta_thread))
    );
    assert!(
        joint.correction.is_none(),
        "must not be corrected as silent/stale"
    );
    assert_eq!(alpha.summary.stale_steps, 0);
    assert_eq!(alpha.summary.stopped_steps, 0);
    assert_eq!(
        alpha.summary.variance,
        agendar_core::model::Variance::Active
    );
    let nudges = agendar_core::reduce::nudges::for_session(
        alpha,
        &SessionId::parse(SESSION_A).expect("session"),
    );
    assert!(
        nudges.is_empty(),
        "expected no eta_overdue nudge during active peer handoff, got {nudges:?}"
    );
}

#[test]
fn silent_peer_or_settled_handoff_releases_hold_and_resumes_clock() {
    let mut world = World::new();
    let alpha_thread = world.open(HUMAN_A, 10, "Theme studio");
    let beta_thread = world.open(HUMAN_B, 10, "Ark runner");

    let push_node = |world: &mut World,
                     by: By,
                     s: i64,
                     node: &str,
                     kind: &str,
                     attempt: Option<&EventId>,
                     body: Value|
     -> EventId {
        let mut value = world.value(by, s, kind, json!([]), body);
        value["refs"]["node"] = json!(node);
        if let Some(attempt) = attempt {
            value["refs"]["attempt"] = json!(attempt);
        }
        world
            .events
            .push(support::parse_value(&value).expect("node event"));
        EventId::parse(value["id"].as_str().expect("id")).expect("id")
    };
    let bot_agent = |session: &str| json!({"session": session, "harness": "claude_code"});

    push_node(
        &mut world,
        BOT_A,
        20,
        "feature/joint",
        "plan.feature",
        None,
        json!({"agent": bot_agent(SESSION_A), "title": "Joint build", "slice": "ui", "demo_kind": "screenshot"}),
    );
    push_node(
        &mut world,
        BOT_A,
        21,
        "feature/joint",
        "work.progress",
        None,
        json!({"agent": bot_agent(SESSION_A), "status": "started", "eta": {"min_s": 1800, "max_s": 3600}, "evidence": []}),
    );
    let h1 = world.handoff(BOT_A, 25, &alpha_thread, (BETA, &beta_thread), json!({}));
    world.act(HUMAN_A, 30, &h1, "approve", None);
    world.act(BOT_B, 40, &h1, "ack", None);

    let dead_peer = converged(&world.events, at(8 * 3600));
    let alpha_dead = &dead_peer.projects[&slug(ALPHA)];
    let joint_dead =
        &alpha_dead.features[&agendar_core::model::NodePath::parse("feature/joint").unwrap()];
    assert_eq!(
        joint_dead.claim.as_ref().map(|c| c.state),
        Some(agendar_core::model::Lease::Free)
    );
    assert!(
        joint_dead
            .claim
            .as_ref()
            .is_some_and(|c| c.waiting_on_handoff.is_none())
    );

    world.act(BOT_B, 5000, &h1, "complete", None);
    let just_after = converged(&world.events, at(5600));
    let joint_after = &just_after.projects[&slug(ALPHA)].features
        [&agendar_core::model::NodePath::parse("feature/joint").unwrap()];
    assert_eq!(
        joint_after
            .claim
            .as_ref()
            .map(|c| (c.state, c.waiting_on_handoff.is_some())),
        Some((agendar_core::model::Lease::Held, false))
    );

    let long_after = converged(&world.events, at(12_200));
    let joint_long = &long_after.projects[&slug(ALPHA)].features
        [&agendar_core::model::NodePath::parse("feature/joint").unwrap()];
    assert_eq!(
        joint_long.claim.as_ref().map(|c| c.state),
        Some(agendar_core::model::Lease::Free)
    );
}
