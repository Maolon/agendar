mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use agendar_core::ErrorCode;
use agendar_core::model::{
    Event, EventId, Harness, MailThreadState, MailThreadStatus, ProjectDeclared, ProjectSlug,
    ProjectState, SessionId, State, UtcTime,
};
use agendar_core::reduce::mail::MAIL_CAUSAL_EPOCH_MS;
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::runtime::wake::waiting_items;
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

use support::{AGENT, OPERATOR, PROJECT, SESSION};

const PHONE: &str = "h-00000000000000000000000002/operator";

fn after_epoch(s: i64) -> UtcTime {
    UtcTime::parse("2026-12-01T00:00:00.000Z")
        .expect("timestamp")
        .add_seconds(s)
}

fn before_epoch(s: i64) -> UtcTime {
    UtcTime::parse("2026-01-01T00:00:00.000Z")
        .expect("timestamp")
        .add_seconds(s)
}

fn uid(value: u64) -> String {
    format!("{value:026}")
}

fn slug() -> ProjectSlug {
    ProjectSlug::parse(PROJECT).expect("slug")
}

fn human() -> Value {
    json!({"role": "human"})
}

fn agent() -> Value {
    json!({"role": "agent", "agent": {"session": SESSION, "harness": "claude_code"}})
}

struct World {
    events: Vec<Event>,
    next: u64,
    seq: BTreeMap<String, u64>,
    at: fn(i64) -> UtcTime,
}

impl World {
    fn new(at: fn(i64) -> UtcTime) -> Self {
        let mut world = Self {
            events: Vec::new(),
            next: 1000,
            seq: BTreeMap::new(),
            at,
        };
        world.push(
            OPERATOR,
            0,
            "project.declared",
            json!([]),
            json!({"title": "Mail", "brief": "b", "goal": "g"}),
        );
        world
    }

    fn push(&mut self, writer: &str, s: i64, kind: &str, causes: Value, body: Value) -> EventId {
        let event = self.next;
        self.next += 1;
        let seq = self.seq.entry(writer.to_owned()).or_insert(0);
        *seq += 1;
        let value = json!({
            "v": 1, "id": uid(event), "seq": *seq, "writer": writer, "ts": (self.at)(s),
            "project": PROJECT, "refs": {"causes": causes}, "kind": kind, "body": body,
        });
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        EventId::parse(&uid(event)).expect("event id")
    }

    fn open(&mut self, s: i64) -> EventId {
        self.push(
            OPERATOR,
            s,
            "mail.posted",
            json!([]),
            json!({"author": human(), "subject": "Header", "body": "Fix the header"}),
        )
    }

    fn human(&mut self, device: &str, s: i64, thread: &EventId) -> EventId {
        self.push(
            device,
            s,
            "mail.posted",
            json!([thread]),
            json!({"thread_id": thread, "author": human(), "body": "and also"}),
        )
    }

    fn ack(&mut self, s: i64, thread: &EventId, message: &EventId, causes: Value) -> EventId {
        self.push(
            AGENT,
            s,
            "mail.reacted",
            causes,
            json!({"thread_id": thread, "message_id": message, "actor": agent(), "emoji": "👍"}),
        )
    }

    fn reply(&mut self, s: i64, thread: &EventId, causes: Value) -> EventId {
        self.push(
            AGENT,
            s,
            "mail.posted",
            causes,
            json!({"thread_id": thread, "author": agent(), "body": "done"}),
        )
    }

    fn resolve(&mut self, writer: &str, s: i64, thread: &EventId, causes: Value) -> EventId {
        let actor = if writer == AGENT { agent() } else { human() };
        self.push(
            writer,
            s,
            "mail.status",
            causes,
            json!({"thread_id": thread, "actor": actor, "status": "resolved"}),
        )
    }

    fn state(&self) -> State {
        reduce(
            &self.events,
            &ReduceContext {
                as_of: (self.at)(10_000),
            },
        )
    }
}

fn project(state: &State) -> &ProjectState {
    &state.projects[&slug()]
}

fn thread<'a>(state: &'a State, id: &EventId) -> &'a MailThreadState {
    &project(state).mail[id]
}

fn converged(events: &[Event], as_of: UtcTime) -> State {
    let context = ReduceContext { as_of };
    let forward = reduce(events, &context);
    let mut reversed = events.to_vec();
    reversed.reverse();
    let mut rotated = events.to_vec();
    rotated.rotate_left(events.len() / 2);
    for other in [reversed, rotated] {
        let state = reduce(&other, &context);
        assert_eq!(project(&state).mail, project(&forward).mail);
        assert_eq!(project(&state).summary, project(&forward).summary);
    }
    forward
}

#[test]
fn the_epoch_is_the_day_the_rule_shipped() {
    assert_eq!(
        UtcTime::parse("2026-11-25T00:00:00.000Z")
            .expect("epoch")
            .millis(),
        MAIL_CAUSAL_EPOCH_MS
    );
}

#[test]
fn an_agent_resolve_that_never_saw_the_follow_up_leaves_it_waiting() {
    for (device, h2_at) in [(OPERATOR, 60), (OPERATOR, 70), (PHONE, 60), (PHONE, 70)] {
        let mut world = World::new(after_epoch);
        let root = world.open(10);
        let h1 = world.human(OPERATOR, 20, &root);
        world.ack(30, &root, &h1, json!([root, h1]));
        let h2 = world.human(device, h2_at, &root);
        world.reply(65, &root, json!([root, h1]));
        world.resolve(AGENT, 66, &root, json!([root, h1]));
        let state = converged(&world.events, after_epoch(10_000));
        let shown = thread(&state, &root);
        assert_eq!(
            shown.status,
            MailThreadStatus::Open,
            "{device} at {h2_at}: the resolve never saw {h2}"
        );
        assert!(shown.needs_agent_ack, "{device} at {h2_at}");
        assert_eq!(project(&state).summary.mail_unacked, 1);
        let waiting = waiting_items(project(&state), after_epoch(10_000));
        assert!(
            waiting
                .iter()
                .any(|item| item.key.starts_with(&format!("thread:{root}:"))),
            "wake sees the thread"
        );

        world.ack(80, &root, &h2, json!([root, h1, h2]));
        world.resolve(AGENT, 81, &root, json!([root, h1, h2]));
        let state = converged(&world.events, after_epoch(10_000));
        let shown = thread(&state, &root);
        assert_eq!(shown.status, MailThreadStatus::Resolved, "{device}");
        assert!(!shown.needs_agent_ack);
    }
}

#[test]
fn agent_writes_before_the_epoch_keep_their_positional_reading() {
    let mut world = World::new(before_epoch);
    let root = world.open(10);
    world.reply(20, &root, json!([root]));
    world.human(OPERATOR, 30, &root);
    world.reply(40, &root, json!([root]));
    world.resolve(AGENT, 41, &root, json!([root]));
    let state = converged(&world.events, before_epoch(10_000));
    let shown = thread(&state, &root);
    assert_eq!(shown.status, MailThreadStatus::Resolved);
    assert!(!shown.needs_agent_ack);

    let mut world = World::new(after_epoch);
    let root = world.open(10);
    world.reply(20, &root, json!([root]));
    world.human(OPERATOR, 30, &root);
    world.reply(40, &root, json!([root]));
    world.resolve(AGENT, 41, &root, json!([root]));
    let shown = thread(&world.state(), &root).clone();
    assert_eq!(shown.status, MailThreadStatus::Open);
    assert!(shown.needs_agent_ack);
}

#[test]
fn one_ack_on_the_last_message_of_a_burst_handles_the_burst() {
    let mut world = World::new(after_epoch);
    let root = world.open(10);
    world.human(OPERATOR, 20, &root);
    world.human(OPERATOR, 21, &root);
    let h3 = world.human(OPERATOR, 22, &root);
    world.ack(30, &root, &h3, json!([root, h3]));
    let shown = thread(&world.state(), &root).clone();
    assert!(!shown.needs_agent_ack, "the burst is handled");
    assert_eq!(shown.acked_by.len(), 1);

    world.reply(40, &root, json!([root, h3]));
    world.resolve(AGENT, 41, &root, json!([root, h3]));
    let state = converged(&world.events, after_epoch(10_000));
    let shown = thread(&state, &root);
    assert_eq!(shown.status, MailThreadStatus::Resolved);
    assert!(!shown.needs_agent_ack && !shown.needs_human_read);
}

#[test]
fn the_humans_resolve_stands_across_devices() {
    let mut world = World::new(after_epoch);
    let root = world.open(10);
    world.reply(20, &root, json!([root]));
    world.human(PHONE, 30, &root);
    world.resolve(OPERATOR, 40, &root, json!([root]));
    let state = converged(&world.events, after_epoch(10_000));
    let shown = thread(&state, &root);
    assert_eq!(shown.status, MailThreadStatus::Resolved);
    assert!(!shown.needs_agent_ack);
}

#[test]
fn concurrent_messages_from_two_devices_need_both_tips() {
    let mut world = World::new(after_epoch);
    let root = world.open(10);
    let h1 = world.human(PHONE, 20, &root);
    let h2 = world.human(OPERATOR, 30, &root);
    world.ack(40, &root, &h2, json!([root, h1, h2]));
    world.reply(41, &root, json!([root, h1, h2]));
    world.resolve(AGENT, 42, &root, json!([root, h1, h2]));
    let state = converged(&world.events, after_epoch(10_000));
    assert_eq!(thread(&state, &root).status, MailThreadStatus::Resolved);
    assert!(!thread(&state, &root).needs_agent_ack);

    let mut world = World::new(after_epoch);
    let root = world.open(10);
    let h2 = world.human(OPERATOR, 30, &root);
    world.ack(40, &root, &h2, json!([root, h2]));
    world.reply(41, &root, json!([root, h2]));
    world.resolve(AGENT, 42, &root, json!([root, h2]));
    assert_eq!(
        thread(&world.state(), &root).status,
        MailThreadStatus::Resolved
    );
    let h1 = world.human(PHONE, 20, &root);
    let state = converged(&world.events, after_epoch(10_000));
    let shown = thread(&state, &root);
    assert_eq!(shown.status, MailThreadStatus::Open);
    assert!(shown.needs_agent_ack);
    let latest = shown.latest_human().expect("a human message");
    assert_eq!(shown.messages[latest].id, h2, "the late one sorts earlier");
    assert!(!shown.acked_by.is_empty(), "the latest is acked");

    world.ack(50, &root, &h1, json!([root, h1, h2]));
    world.resolve(AGENT, 51, &root, json!([root, h1, h2]));
    let state = converged(&world.events, after_epoch(10_000));
    assert_eq!(thread(&state, &root).status, MailThreadStatus::Resolved);
}

#[test]
fn a_removed_ack_hands_the_message_back() {
    let mut world = World::new(after_epoch);
    let root = world.open(10);
    world.human(OPERATOR, 20, &root);
    let h2 = world.human(OPERATOR, 21, &root);
    world.ack(30, &root, &h2, json!([root, h2]));
    assert!(!thread(&world.state(), &root).needs_agent_ack);
    world.push(
        AGENT,
        40,
        "mail.reacted",
        json!([root, h2]),
        json!({"thread_id": root, "message_id": h2, "actor": agent(), "emoji": "👍", "remove": true}),
    );
    assert!(thread(&world.state(), &root).needs_agent_ack);
}

fn open_service() -> (tempfile::TempDir, Service, SessionId) {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let session = register(&service, &repo);
    let patch: ProjectDeclared = serde_json::from_value(json!({
        "title": "Mail", "brief": "Threads with agents.", "goal": "Nothing is missed."
    }))
    .expect("project");
    service
        .declare_project(&slug(), &session, patch, None)
        .expect("declare");
    (temp, service, session)
}

fn register(service: &Service, repo: &Path) -> SessionId {
    let pid = std::process::id();
    register_session(
        service,
        SessionRegistration {
            project: slug(),
            harness: Harness::Generic,
            harness_session_id: "agent-one".to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: repo.to_path_buf(),
            terminal_id: None,
        },
    )
    .expect("register")
}

fn post(service: &Service, thread: Option<&EventId>, body: &str) -> EventId {
    service
        .mail_post_human(
            &slug(),
            thread,
            thread.is_none().then(|| "Header".to_owned()),
            None,
            None,
            body.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human post")
        .message_id
}

fn reply(
    service: &Service,
    session: &SessionId,
    thread: &EventId,
    resolve: bool,
    request_id: Option<&str>,
) -> Value {
    service
        .mail_reply_agent(
            &slug(),
            session,
            thread,
            "Done".to_owned(),
            Vec::new(),
            Vec::new(),
            resolve,
            request_id,
        )
        .expect("reply")
}

fn ack(service: &Service, session: &SessionId, thread: &EventId) -> Value {
    service
        .mail_ack_agent(&slug(), session, thread, None, None, None)
        .expect("ack")
}

fn read(service: &Service, session: &SessionId, thread: &EventId) {
    service
        .mail_read_agent(&slug(), session, thread, false)
        .expect("read");
}

fn shown(service: &Service, thread: &EventId) -> MailThreadState {
    let state = service.export_state(SystemClock.now()).expect("state");
    state.projects[&slug()].mail[thread].clone()
}

fn causes_of(service: &Service, id: &Value) -> Vec<EventId> {
    let id = EventId::parse(id.as_str().expect("event id")).expect("event id");
    service
        .refresh(SystemClock.now(), false)
        .expect("refresh")
        .events
        .into_iter()
        .find(|event| event.id == id)
        .expect("written event")
        .refs
        .causes
}

#[test]
fn a_reply_resolve_racing_the_humans_follow_up_posts_but_does_not_resolve() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "The header overlaps the logo");
    read(&service, &session, &h1);
    let acked = ack(&service, &session, &h1);
    assert_eq!(acked["message_id"], h1.as_str());
    assert!(acked.get("pending_human_messages").is_none());

    let h2 = post(&service, Some(&h1), "Also the footer");
    let replied = reply(&service, &session, &h1, true, Some("reply-1"));
    assert!(replied["message_id"].is_string(), "the reply is written");
    assert_eq!(replied["resolve_skipped"], true);
    assert_eq!(replied["status"], "open");
    assert_eq!(replied["pending_human_messages"], json!([h2]));
    assert!(
        replied["hint"]
            .as_str()
            .expect("hint")
            .contains(&format!("mail read --thread {h1}"))
    );
    assert!(replied.get("status_event_id").is_none());
    assert_eq!(
        causes_of(&service, &replied["message_id"]),
        vec![h1.clone()],
        "the reply cites what it saw, never H2"
    );
    let again = reply(&service, &session, &h1, true, Some("reply-1"));
    assert_eq!(
        again["message_id"], replied["message_id"],
        "a retry replays"
    );

    let thread = shown(&service, &h1);
    assert_eq!(thread.status, MailThreadStatus::Open);
    assert!(thread.needs_agent_ack);
    let waiting = service
        .mail_waiting(&slug(), &session, false)
        .expect("inbox");
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].latest_message_id, h2);
    let state = service.export_state(SystemClock.now()).expect("state");
    let wake = waiting_items(&state.projects[&slug()], SystemClock.now());
    assert!(
        wake.iter()
            .any(|item| item.key == format!("thread:{h1}:{h2}")),
        "warm wake sees H2"
    );

    read(&service, &session, &h1);
    let acked = ack(&service, &session, &h1);
    assert_eq!(acked["message_id"], h2.as_str());
    assert_eq!(
        causes_of(&service, &acked["event_id"]),
        vec![h1.clone(), h2.clone()]
    );
    let replied = reply(&service, &session, &h1, true, None);
    assert_eq!(replied["status"], "resolved");
    assert!(replied["status_event_id"].is_string());
    assert!(replied.get("pending_human_messages").is_none());
    assert_eq!(
        causes_of(&service, &replied["status_event_id"]),
        vec![h1.clone(), h2.clone()]
    );
    let thread = shown(&service, &h1);
    assert_eq!(thread.status, MailThreadStatus::Resolved);
    assert!(!thread.needs_agent_ack);
}

#[test]
fn an_ack_after_a_read_acks_what_was_read_not_the_newcomer() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "The header overlaps the logo");
    read(&service, &session, &h1);
    let h2 = post(&service, Some(&h1), "Also the footer");
    let acked = ack(&service, &session, &h1);
    assert_eq!(acked["message_id"], h1.as_str());
    assert_eq!(acked["pending_human_messages"], json!([h2]));
    assert!(acked["hint"].is_string());
    let thread = shown(&service, &h1);
    assert!(thread.needs_agent_ack, "H2 still waits");
    assert!(thread.messages[1].reactions.is_empty(), "H2 is not acked");

    let acked = ack(&service, &session, &h1);
    assert_eq!(acked["message_id"], h2.as_str());
    assert!(!shown(&service, &h1).needs_agent_ack);
}

#[test]
fn a_resolve_over_an_unseen_human_message_is_refused() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "The header overlaps the logo");
    read(&service, &session, &h1);
    ack(&service, &session, &h1);
    let h2 = post(&service, Some(&h1), "Also the footer");
    let refused = service
        .mail_set_status_agent(
            &slug(),
            &session,
            &h1,
            MailThreadStatus::Resolved,
            None,
            None,
        )
        .expect_err("refused");
    assert_eq!(refused.code(), ErrorCode::Conflict);
    assert_eq!(refused.code().as_str(), "E_CONFLICT");
    assert_eq!(refused.detail(), Some("unseen_human_message"));
    assert_eq!(refused.field(), Some("/thread"));
    assert!(refused.to_string().contains(h2.as_str()));
    let thread = shown(&service, &h1);
    assert_eq!(thread.status, MailThreadStatus::Open);
    assert!(thread.needs_agent_ack);

    read(&service, &session, &h1);
    let resolved = service
        .mail_set_status_agent(
            &slug(),
            &session,
            &h1,
            MailThreadStatus::Resolved,
            None,
            None,
        )
        .expect("resolve");
    assert_eq!(
        causes_of(&service, &resolved["event_id"]),
        vec![h1.clone(), h2]
    );
    assert_eq!(shown(&service, &h1).status, MailThreadStatus::Resolved);
}

#[test]
fn a_burst_is_read_acked_and_resolved_at_once() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "One");
    post(&service, Some(&h1), "Two");
    let h3 = post(&service, Some(&h1), "Three");
    read(&service, &session, &h1);
    let acked = ack(&service, &session, &h1);
    assert_eq!(acked["message_id"], h3.as_str());
    assert_eq!(
        causes_of(&service, &acked["event_id"]),
        vec![h1.clone(), h3]
    );
    let replied = reply(&service, &session, &h1, true, None);
    assert_eq!(replied["status"], "resolved");
    let thread = shown(&service, &h1);
    assert_eq!(thread.status, MailThreadStatus::Resolved);
    assert!(!thread.needs_agent_ack);
}

#[test]
fn a_reply_without_a_read_answers_only_the_root() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "The header overlaps the logo");
    let replied = reply(&service, &session, &h1, true, None);
    assert_eq!(replied["status"], "resolved");

    let h2 = post(&service, Some(&h1), "Also the footer");
    let replied = reply(&service, &session, &h1, true, None);
    assert_eq!(replied["resolve_skipped"], true);
    assert_eq!(replied["pending_human_messages"], json!([h2]));
    assert!(shown(&service, &h1).needs_agent_ack);
}

#[test]
fn the_humans_resolve_cites_the_human_messages() {
    let (_temp, service, _session) = open_service();
    let h1 = post(&service, None, "One");
    let h2 = post(&service, Some(&h1), "Two");
    let event = service
        .mail_set_status_human(&slug(), &h1, MailThreadStatus::Resolved, None)
        .expect("resolve");
    assert_eq!(
        causes_of(&service, &json!(event)),
        vec![h1.clone(), h2.clone()]
    );
    assert_eq!(shown(&service, &h1).status, MailThreadStatus::Resolved);
}

#[test]
fn the_read_mark_is_local_runtime_state() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "One");
    let h2 = post(&service, Some(&h1), "Two");
    let before = service
        .refresh(SystemClock.now(), false)
        .expect("refresh")
        .events
        .len();
    read(&service, &session, &h1);
    let runtime = service.runtime().expect("runtime");
    assert_eq!(runtime.sessions[&session].mail_seen[&h1], vec![h2]);
    let after = service
        .refresh(SystemClock.now(), false)
        .expect("refresh")
        .events
        .len();
    assert_eq!(before, after, "reading writes nothing to the Vault");
}

fn edit(service: &Service, thread: &EventId, message: &EventId, body: &str) -> EventId {
    service
        .mail_edit_human(&slug(), thread, message, body.to_owned(), None, None)
        .expect("edit")
}

#[test]
fn an_edit_after_the_agent_answered_waits_for_an_agent_again() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "Report the thready state");
    read(&service, &session, &h1);
    ack(&service, &session, &h1);
    reply(&service, &session, &h1, false, None);
    assert!(!shown(&service, &h1).needs_agent_ack);

    let edited = edit(&service, &h1, &h1, "Report the index state");
    let thread = shown(&service, &h1);
    assert_eq!(thread.messages[0].edit_id.as_ref(), Some(&edited));
    assert!(thread.needs_agent_ack, "the edit waits for an agent");
    let waiting = service
        .mail_waiting(&slug(), &session, false)
        .expect("inbox");
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].edit_id.as_ref(), Some(&edited));
    let state = service.export_state(SystemClock.now()).expect("state");
    let wake = waiting_items(&state.projects[&slug()], SystemClock.now());
    assert!(
        wake.iter()
            .any(|item| item.key == format!("thread:{h1}:{edited}")),
        "the edit wakes under a new key"
    );

    read(&service, &session, &h1);
    let acked = ack(&service, &session, &h1);
    assert_eq!(acked["already"], false);
    assert!(causes_of(&service, &acked["event_id"]).contains(&edited));
    assert!(
        !shown(&service, &h1).needs_agent_ack,
        "the ack covers the edit"
    );

    let again = ack(&service, &session, &h1);
    assert_eq!(again["already"], true, "a second ack is still a no-op");
    let replied = reply(&service, &session, &h1, true, None);
    assert_eq!(replied["status"], "resolved");
}

#[test]
fn a_resolve_that_never_saw_the_edit_leaves_it_waiting() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "Header");
    let h2 = post(&service, Some(&h1), "Fix the thready list");
    read(&service, &session, &h1);
    ack(&service, &session, &h1);
    let edited = edit(&service, &h1, &h2, "Fix the threads list");
    let replied = reply(&service, &session, &h1, true, None);
    assert_eq!(replied["resolve_skipped"], true);
    assert_eq!(replied["pending_human_messages"], json!([h2]));
    assert!(!causes_of(&service, &replied["message_id"]).contains(&edited));
    assert!(shown(&service, &h1).needs_agent_ack);
}

#[test]
fn archive_hides_and_delete_drops_an_archived_thread() {
    let (_temp, service, session) = open_service();
    let h1 = post(&service, None, "Typo thready");
    assert!(shown(&service, &h1).needs_agent_ack);
    let refused = service
        .mail_delete_human(&slug(), &h1)
        .expect_err("not archived");
    assert_eq!(refused.detail(), Some("mail_not_archived"));

    assert!(
        service
            .mail_archive_human(&slug(), &h1, true)
            .expect("archive")
            .is_some()
    );
    assert!(
        service
            .mail_archive_human(&slug(), &h1, true)
            .expect("again")
            .is_none()
    );
    let thread = shown(&service, &h1);
    assert!(thread.archived);
    assert!(
        !thread.needs_agent_ack,
        "an archived thread waits for no one"
    );
    assert!(
        service
            .mail_waiting(&slug(), &session, false)
            .expect("inbox")
            .is_empty()
    );

    post(&service, Some(&h1), "Actually, still needed");
    let thread = shown(&service, &h1);
    assert!(!thread.archived, "the human writing brings it back");
    assert!(thread.needs_agent_ack);

    service
        .mail_archive_human(&slug(), &h1, true)
        .expect("archive");
    service.mail_delete_human(&slug(), &h1).expect("delete");
    let state = service.export_state(SystemClock.now()).expect("state");
    let project = &state.projects[&slug()];
    assert!(!project.mail.contains_key(&h1));
    assert!(project.mail_deleted.contains(&h1));
    assert!(
        service
            .mail_ack_agent(&slug(), &session, &h1, None, None, None)
            .is_err(),
        "a deleted thread takes no more writes"
    );
}
