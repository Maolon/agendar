mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use agendar_core::model::{
    BlobExt, BlobRef, Domain, Event, EventId, Harness, MailArtifact, MailAttachment,
    MailThreadState, MailThreadStatus, ProjectDeclared, ProjectSlug, ProjectState, PulseEvidence,
    ReportKind, SessionId, State, UtcTime,
};
use agendar_core::reduce::evidence::blob_referenced;
use agendar_core::reduce::usage::{BlobUse, visit_event_blobs};
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::blobs::put_blob;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

use support::{AGENT, AGENT2, DIGEST, HOST, OPERATOR, PROJECT, SESSION};

const SESSION2: &str = "00000000000000000000000102";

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

fn slug() -> ProjectSlug {
    ProjectSlug::parse(PROJECT).expect("slug")
}

fn human() -> Value {
    json!({"role": "human"})
}

fn agent(session: &str) -> Value {
    json!({"role": "agent", "agent": {"session": session, "harness": "claude_code"}})
}

fn image() -> Value {
    json!({"blob": {"host": HOST, "sha256": DIGEST, "ext": "png", "bytes": 10}, "caption": "circled"})
}

fn decode(kind: &str, writer: &str, refs: Value, body: Value) -> agendar_core::Result<Event> {
    support::parse_value(&support::event(kind, body, refs, writer))
}

#[test]
fn the_author_is_the_writer_of_its_stream() {
    let thread = json!({"author": human(), "subject": "Logo", "body": "Make it bigger"});
    decode("mail.posted", OPERATOR, json!({}), thread.clone())
        .expect("the human writes as the operator");
    let refused = decode("mail.posted", AGENT, json!({}), thread).expect_err("not as an agent");
    assert_eq!(refused.detail(), Some("agent_required"));

    let reply = json!({"author": agent(SESSION), "body": "On it"});
    let refused =
        decode("mail.posted", OPERATOR, json!({}), reply.clone()).expect_err("no agent author");
    assert_eq!(refused.detail(), Some("agent_forbidden"));
    let refused = decode("mail.posted", AGENT2, json!({}), reply.clone()).expect_err("own session");
    assert_eq!(refused.detail(), Some("agent_session_mismatch"));
    decode("mail.posted", AGENT, json!({}), reply).expect("an agent writes as its session");
    let refused = decode(
        "mail.status",
        support::STEWARD,
        json!({"causes": [support::REF_ID]}),
        json!({"thread_id": support::REF_ID, "actor": human(), "status": "resolved"}),
    )
    .expect_err("never the steward");
    assert_eq!(refused.detail(), Some("writer_role_forbidden"));
}

#[test]
fn a_reply_names_its_thread_in_causes_and_carries_no_thread_fields() {
    let thread = support::REF_ID;
    let reply = json!({"thread_id": thread, "author": human(), "body": "And the icon"});
    let refused = decode("mail.posted", OPERATOR, json!({}), reply.clone()).expect_err("causes");
    assert_eq!(refused.detail(), Some("body_reference_missing_from_causes"));
    decode("mail.posted", OPERATOR, json!({"causes": [thread]}), reply).expect("reply");
    let refused = decode(
        "mail.posted",
        OPERATOR,
        json!({"causes": [thread]}),
        json!({"thread_id": thread, "author": human(), "subject": "Again", "body": "x"}),
    )
    .expect_err("a reply has no subject");
    assert_eq!(refused.detail(), Some("mail_reply_field"));
    let refused = decode(
        "mail.posted",
        OPERATOR,
        json!({"node": "core/wake"}),
        json!({"author": human(), "body": "x"}),
    )
    .expect_err("the step is in the body");
    assert_eq!(refused.detail(), Some("forbidden_ref"));
    decode(
        "mail.reacted",
        OPERATOR,
        json!({"causes": [thread]}),
        json!({"thread_id": thread, "message_id": thread, "actor": human(), "emoji": "👍"}),
    )
    .expect("a root is its thread and its message");
}

#[test]
fn bodies_images_and_reactions_are_bounded() {
    let post = |body: Value| decode("mail.posted", OPERATOR, json!({}), body);
    let refused = post(json!({"author": human(), "body": ""})).expect_err("empty");
    assert_eq!(refused.detail(), Some("mail_empty"));
    post(json!({"author": human(), "body": "", "attachments": [image()]}))
        .expect("an image alone is a message");
    let refused = post(json!({"author": human(), "body": "x".repeat(4001)})).expect_err("too long");
    assert_eq!(refused.detail(), Some("length"));
    post(json!({"author": human(), "body": "line one\n\nline two"})).expect("multiline");
    let seven: Vec<Value> = (0..7).map(|_| image()).collect();
    let refused =
        post(json!({"author": human(), "body": "x", "attachments": seven})).expect_err("seven");
    assert_eq!(refused.detail(), Some("mail_attachment_count"));
    let svg = json!({"blob": {"host": HOST, "sha256": DIGEST, "ext": "svg", "bytes": 10}});
    post(json!({"author": human(), "body": "x", "attachments": [svg]})).expect_err("not svg");
    let refused = post(json!({"author": human(), "subject": "s".repeat(121), "body": "x"}))
        .expect_err("long subject");
    assert_eq!(refused.field(), Some("/subject"));

    let react = |emoji: &str| {
        decode(
            "mail.reacted",
            OPERATOR,
            json!({"causes": [support::REF_ID]}),
            json!({"thread_id": support::REF_ID, "message_id": support::REF_ID,
                   "actor": human(), "emoji": emoji}),
        )
    };
    react("✅").expect("one emoji");
    assert_eq!(
        react("👍 👍").expect_err("space").detail(),
        Some("mail_emoji")
    );
    assert_eq!(react("").expect_err("empty").detail(), Some("mail_emoji"));
    assert_eq!(
        react(&"👍".repeat(5)).expect_err("too long").detail(),
        Some("mail_emoji")
    );
}

struct World {
    events: Vec<Event>,
    next: u64,
    seq: BTreeMap<String, u64>,
}

impl World {
    fn new() -> Self {
        let mut world = Self {
            events: Vec::new(),
            next: 1000,
            seq: BTreeMap::new(),
        };
        world.push(
            OPERATOR,
            0,
            "project.declared",
            json!({}),
            json!({"title": "Mail", "brief": "b", "goal": "g"}),
        );
        world
    }

    fn push(&mut self, writer: &str, s: i64, kind: &str, refs: Value, body: Value) -> EventId {
        let event = self.next;
        self.next += 1;
        let seq = self.seq.entry(writer.to_owned()).or_insert(0);
        *seq += 1;
        let value = json!({
            "v": 1, "id": uid(event), "seq": *seq, "writer": writer, "ts": at(s),
            "project": PROJECT, "refs": refs, "kind": kind, "body": body,
        });
        self.events
            .push(support::parse_value(&value).expect("test event decodes"));
        id(event)
    }

    fn post(&mut self, s: i64, body: Value) -> EventId {
        self.push(OPERATOR, s, "mail.posted", json!({}), body)
    }

    fn reply(&mut self, writer: &str, s: i64, thread: &EventId, author: Value) -> EventId {
        self.push(
            writer,
            s,
            "mail.posted",
            json!({"causes": [thread]}),
            json!({"thread_id": thread, "author": author, "body": "reply"}),
        )
    }

    fn react(
        &mut self,
        writer: &str,
        s: i64,
        thread: &EventId,
        message: &EventId,
        actor: Value,
        remove: bool,
    ) -> EventId {
        let causes = if thread == message {
            json!([thread])
        } else {
            json!([thread, message])
        };
        let mut body =
            json!({"thread_id": thread, "message_id": message, "actor": actor, "emoji": "👍"});
        if remove {
            body["remove"] = json!(true);
        }
        self.push(writer, s, "mail.reacted", json!({"causes": causes}), body)
    }

    fn status(&mut self, writer: &str, s: i64, thread: &EventId, actor: Value, status: &str) {
        self.push(
            writer,
            s,
            "mail.status",
            json!({"causes": [thread]}),
            json!({"thread_id": thread, "actor": actor, "status": status}),
        );
    }

    fn edit(&mut self, writer: &str, s: i64, thread: &EventId, message: &EventId, author: Value) {
        self.push(
            writer,
            s,
            "mail.edited",
            json!({"causes": [thread, message]}),
            json!({"thread_id": thread, "message_id": message, "author": author, "body": "edited"}),
        );
    }

    fn read(&mut self, writer: &str, s: i64, thread: &EventId, up_to: &EventId) -> EventId {
        let causes = if thread == up_to {
            json!([thread])
        } else {
            json!([thread, up_to])
        };
        self.push(
            writer,
            s,
            "mail.read",
            json!({"causes": causes}),
            json!({"thread_id": thread, "read_up_to": up_to}),
        )
    }

    fn state(&self, s: i64) -> State {
        reduce(&self.events, &ReduceContext { as_of: at(s) })
    }
}

fn project(state: &State) -> &ProjectState {
    &state.projects[&slug()]
}

fn thread<'a>(state: &'a State, id: &EventId) -> &'a MailThreadState {
    &project(state).mail[id]
}

fn counts(state: &State) -> (usize, usize, usize) {
    let summary = &project(state).summary;
    (
        summary.mail_open,
        summary.mail_unacked,
        summary.mail_unread_replies,
    )
}

#[test]
fn a_thread_waits_for_an_agent_then_for_the_human() {
    let mut world = World::new();
    let root = world.post(
        10,
        json!({"author": human(), "subject": "Logo", "node": "brand/logo",
               "body": "Bigger, see the circle", "attachments": [image()]}),
    );
    let state = world.state(20);
    let shown = thread(&state, &root);
    assert_eq!(shown.subject.as_deref(), Some("Logo"));
    assert_eq!(
        shown.node.as_ref().map(|node| node.as_str()),
        Some("brand/logo")
    );
    assert_eq!(shown.messages.len(), 1);
    assert_eq!(shown.messages[0].attachments.len(), 1);
    assert!(shown.needs_agent_ack && !shown.needs_human_read);
    assert_eq!(counts(&state), (1, 1, 0));
    assert!(
        project(&state).sessions.is_empty(),
        "human mail is no agent's liveness"
    );

    world.react(AGENT, 30, &root, &root, agent(SESSION), false);
    let state = world.state(40);
    let shown = thread(&state, &root);
    assert!(!shown.needs_agent_ack);
    assert_eq!(shown.acked_by.len(), 1);
    assert_eq!(shown.acked_by[0].emoji, "👍");
    assert_eq!(shown.acked_by[0].agent_label, "Claude Code");
    assert_eq!(shown.acked_by[0].session.as_str(), SESSION);
    assert_eq!(counts(&state), (1, 0, 0));
    let session = SessionId::parse(SESSION).expect("session");
    assert_eq!(
        project(&state).sessions[&session].harness,
        Harness::ClaudeCode,
        "an agent's mail refreshes its session"
    );

    let answer = world.reply(AGENT, 50, &root, agent(SESSION));
    let state = world.state(60);
    let shown = thread(&state, &root);
    assert!(shown.needs_human_read);
    assert_eq!(shown.updated_at, at(50));
    assert_eq!(counts(&state), (1, 0, 1));

    world.react(OPERATOR, 70, &root, &answer, human(), false);
    let state = world.state(80);
    assert!(!thread(&state, &root).needs_human_read);
    assert_eq!(counts(&state), (1, 0, 0));

    world.reply(OPERATOR, 90, &root, human());
    let state = world.state(100);
    let shown = thread(&state, &root);
    assert!(shown.needs_agent_ack);
    assert!(
        shown.acked_by.is_empty(),
        "acks are on the latest human message"
    );
}

#[test]
fn resolve_and_the_humans_follow_up_reopens() {
    let mut world = World::new();
    let root = world.post(10, json!({"author": human(), "body": "Fix the footer"}));
    world.reply(AGENT, 20, &root, agent(SESSION));
    world.status(AGENT, 30, &root, agent(SESSION), "resolved");
    let state = world.state(40);
    let shown = thread(&state, &root);
    assert_eq!(shown.status, MailThreadStatus::Resolved);
    assert!(!shown.needs_agent_ack && !shown.needs_human_read);
    assert_eq!(counts(&state), (0, 0, 0));

    world.reply(AGENT2, 50, &root, agent(SESSION2));
    assert_eq!(
        thread(&world.state(60), &root).status,
        MailThreadStatus::Resolved
    );
    world.reply(OPERATOR, 70, &root, human());
    let state = world.state(80);
    assert_eq!(thread(&state, &root).status, MailThreadStatus::Open);
    assert_eq!(counts(&state), (1, 1, 0));
    world.status(OPERATOR, 90, &root, human(), "resolved");
    assert_eq!(counts(&world.state(100)), (0, 0, 0));
}

#[test]
fn edits_belong_to_their_writer_and_reactions_toggle() {
    let mut world = World::new();
    let root = world.post(
        10,
        json!({"author": human(), "body": "Old", "attachments": [image()]}),
    );
    let answer = world.reply(AGENT, 20, &root, agent(SESSION));
    world.push(
        AGENT,
        30,
        "mail.edited",
        json!({"causes": [root]}),
        json!({"thread_id": root, "message_id": root, "author": agent(SESSION), "body": "Hijacked"}),
    );
    world.push(
        OPERATOR,
        40,
        "mail.edited",
        json!({"causes": [root, answer]}),
        json!({"thread_id": root, "message_id": answer, "author": human(), "body": "Hijacked"}),
    );
    let state = world.state(50);
    let shown = thread(&state, &root);
    assert_eq!(shown.messages[0].body, "Old");
    assert_eq!(shown.messages[1].body, "reply");
    assert!(
        state
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_deref() == Some("semantic_history"))
    );

    world.push(
        OPERATOR,
        60,
        "mail.edited",
        json!({"causes": [root]}),
        json!({"thread_id": root, "message_id": root, "author": human(), "body": ""}),
    );
    let state = world.state(70);
    let message = &thread(&state, &root).messages[0];
    assert_eq!(message.body, "");
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.edited_at, Some(at(60)));
    world.push(
        OPERATOR,
        80,
        "mail.edited",
        json!({"causes": [root]}),
        json!({"thread_id": root, "message_id": root, "author": human(), "body": "New", "attachments": []}),
    );
    let message = thread(&world.state(90), &root).messages[0].clone();
    assert_eq!(message.body, "New");
    assert!(message.attachments.is_empty());

    world.react(OPERATOR, 100, &root, &answer, human(), false);
    world.react(OPERATOR, 110, &root, &answer, human(), false);
    let state = world.state(120);
    assert_eq!(
        thread(&state, &root).messages[1].reactions.len(),
        1,
        "the same reaction twice is one"
    );
    world.react(OPERATOR, 130, &root, &answer, human(), true);
    let state = world.state(140);
    assert!(thread(&state, &root).messages[1].reactions.is_empty());
    assert!(thread(&state, &root).needs_human_read);
}

#[test]
fn mail_folds_identically_in_any_input_order() {
    let mut world = World::new();
    let root = world.post(10, json!({"author": human(), "body": "One"}));
    let answer = world.reply(AGENT, 20, &root, agent(SESSION));
    world.react(OPERATOR, 30, &root, &answer, human(), false);
    world.reply(OPERATOR, 40, &root, human());
    world.react(AGENT2, 50, &root, &root, agent(SESSION2), false);
    let forward = world.state(60);
    let mut reversed = world.events.clone();
    reversed.reverse();
    let backward = reduce(&reversed, &ReduceContext { as_of: at(60) });
    assert_eq!(project(&forward).mail, project(&backward).mail);
    assert_eq!(project(&forward).summary, project(&backward).summary);
}

const PHONE: &str = "h-00000000000000000000000002/operator";

#[test]
fn mail_read_is_written_only_by_the_operator_and_names_both_ids_in_causes() {
    let thread = support::REF_ID;
    let body = json!({"thread_id": thread, "read_up_to": thread});
    decode(
        "mail.read",
        OPERATOR,
        json!({"causes": [thread]}),
        body.clone(),
    )
    .expect("the human marks read");
    decode(
        "mail.read",
        PHONE,
        json!({"causes": [thread]}),
        body.clone(),
    )
    .expect("from any of the owner's devices");
    for writer in [AGENT, support::STEWARD] {
        let refused = decode(
            "mail.read",
            writer,
            json!({"causes": [thread]}),
            body.clone(),
        )
        .expect_err("only the human reads");
        assert_eq!(refused.detail(), Some("writer_role_forbidden"), "{writer}");
    }
    let refused =
        decode("mail.read", OPERATOR, json!({}), body.clone()).expect_err("causes name the ids");
    assert_eq!(refused.detail(), Some("body_reference_missing_from_causes"));
    let message = &uid(77);
    let refused = decode(
        "mail.read",
        OPERATOR,
        json!({"causes": [thread]}),
        json!({"thread_id": thread, "read_up_to": message}),
    )
    .expect_err("the message too");
    assert_eq!(refused.detail(), Some("body_reference_missing_from_causes"));
    decode(
        "mail.read",
        OPERATOR,
        json!({"causes": [thread, message]}),
        json!({"thread_id": thread, "read_up_to": message}),
    )
    .expect("thread and message");
    let mut extra = body;
    extra["at"] = json!("2026-01-01T00:00:00.000Z");
    decode("mail.read", OPERATOR, json!({"causes": [thread]}), extra)
        .expect_err("no unknown fields");
}

#[test]
fn reading_clears_unread_without_resolving_or_reordering() {
    let mut world = World::new();
    let root = world.post(10, json!({"author": human(), "body": "Why is CI red?"}));
    let answer = world.reply(AGENT, 20, &root, agent(SESSION));
    let state = world.state(30);
    let shown = thread(&state, &root);
    assert!(shown.needs_human_read);
    assert_eq!(shown.first_unread_message_id.as_ref(), Some(&answer));
    assert_eq!(shown.human_read_up_to, None);
    assert_eq!(counts(&state), (1, 0, 1));

    world.read(OPERATOR, 40, &root, &answer);
    let state = world.state(50);
    let shown = thread(&state, &root);
    assert!(!shown.needs_human_read);
    assert_eq!(shown.first_unread_message_id, None);
    assert_eq!(shown.human_read_up_to.as_ref(), Some(&answer));
    assert_eq!(shown.human_read_at, Some(at(40)));
    assert_eq!(shown.status, MailThreadStatus::Open, "read is not resolved");
    assert_eq!(
        shown.updated_at,
        at(20),
        "reading does not reorder the feed"
    );
    assert_eq!(counts(&state), (1, 0, 0));
}

#[test]
fn a_new_agent_reply_or_edit_after_the_read_is_unread_again() {
    let mut world = World::new();
    let root = world.post(10, json!({"author": human(), "body": "Status?"}));
    let first = world.reply(AGENT, 20, &root, agent(SESSION));
    world.read(OPERATOR, 30, &root, &first);

    world.edit(AGENT, 40, &root, &first, agent(SESSION));
    let state = world.state(50);
    let shown = thread(&state, &root);
    assert!(shown.needs_human_read, "an edit after the read is news");
    assert_eq!(shown.first_unread_message_id.as_ref(), Some(&first));

    let second = world.reply(AGENT, 60, &root, agent(SESSION));
    let state = world.state(70);
    assert_eq!(
        thread(&state, &root).first_unread_message_id.as_ref(),
        Some(&first),
        "the first unread is the earliest"
    );

    world.read(OPERATOR, 80, &root, &first);
    let state = world.state(90);
    let shown = thread(&state, &root);
    assert_eq!(shown.first_unread_message_id.as_ref(), Some(&second));
    assert_eq!(shown.human_read_at, Some(at(80)));

    world.read(OPERATOR, 100, &root, &second);
    let state = world.state(110);
    assert!(!thread(&state, &root).needs_human_read);

    let third = world.reply(AGENT, 120, &root, agent(SESSION));
    let state = world.state(130);
    assert_eq!(
        thread(&state, &root).first_unread_message_id.as_ref(),
        Some(&third)
    );
    world.status(AGENT, 140, &root, agent(SESSION), "resolved");
    let state = world.state(150);
    let shown = thread(&state, &root);
    assert!(!shown.needs_human_read);
    assert_eq!(shown.first_unread_message_id, None);
}

#[test]
fn reads_from_two_devices_converge_on_the_furthest_mark() {
    let mut world = World::new();
    let root = world.post(10, json!({"author": human(), "body": "Plan?"}));
    let first = world.reply(AGENT, 20, &root, agent(SESSION));
    let second = world.reply(AGENT, 30, &root, agent(SESSION));
    world.read(PHONE, 40, &root, &second);
    world.read(OPERATOR, 50, &root, &first);
    let state = world.state(60);
    let shown = thread(&state, &root);
    assert_eq!(shown.human_read_up_to.as_ref(), Some(&second));
    assert_eq!(shown.human_read_at, Some(at(40)));
    assert!(!shown.needs_human_read, "an older mark never unreads");

    world.read(OPERATOR, 35, &root, &second);
    let state = world.state(60);
    assert_eq!(thread(&state, &root).human_read_at, Some(at(40)));

    let forward = world.state(60);
    for order in [world.events.iter().rev().cloned().collect::<Vec<_>>(), {
        let mut rotated = world.events.clone();
        rotated.rotate_left(3);
        rotated
    }] {
        let other = reduce(&order, &ReduceContext { as_of: at(60) });
        assert_eq!(project(&forward).mail, project(&other).mail);
        assert_eq!(project(&forward).summary, project(&other).summary);
    }
}

#[test]
fn reading_leaves_the_agent_ack_alone() {
    let mut world = World::new();
    let root = world.post(10, json!({"author": human(), "body": "Please look"}));
    world.read(OPERATOR, 20, &root, &root);
    let state = world.state(30);
    let shown = thread(&state, &root);
    assert!(shown.needs_agent_ack, "the human reading is no agent's ack");
    assert_eq!(counts(&state), (1, 1, 0));

    let answer = world.reply(AGENT, 40, &root, agent(SESSION));
    world.reply(OPERATOR, 50, &root, human());
    world.read(OPERATOR, 60, &root, &answer);
    let state = world.state(70);
    let shown = thread(&state, &root);
    assert!(shown.needs_agent_ack && !shown.needs_human_read);
    assert_eq!(counts(&state), (1, 1, 0));
}

#[test]
fn mail_images_are_referenced_blobs() {
    let mut world = World::new();
    let root = world.post(
        10,
        json!({"author": human(), "body": "x", "attachments": [image()]}),
    );
    let blob: BlobRef = serde_json::from_value(image()["blob"].clone()).expect("blob");
    let mut uses = Vec::new();
    for event in &world.events {
        visit_event_blobs(event, &mut |usage, item| {
            if item == &blob {
                uses.push(usage);
            }
        });
    }
    assert_eq!(uses, [BlobUse::MailAttachment]);
    assert!(blob_referenced(&world.events, &slug(), &blob, false));
    let other =
        json!({"blob": {"host": HOST, "sha256": "ab".repeat(32), "ext": "jpg", "bytes": 7}});
    world.push(
        OPERATOR,
        20,
        "mail.edited",
        json!({"causes": [root]}),
        json!({"thread_id": root, "message_id": root, "author": human(), "body": "x", "attachments": [other]}),
    );
    let edited: BlobRef = serde_json::from_value(other["blob"].clone()).expect("blob");
    assert!(blob_referenced(&world.events, &slug(), &edited, false));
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

fn open_service() -> (tempfile::TempDir, Service, SessionId) {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let session = register(&service, &repo, "agent-one");
    let patch: ProjectDeclared = serde_json::from_value(json!({
        "title": "Mail", "brief": "Threads with agents.", "goal": "Nothing is missed."
    }))
    .expect("project");
    service
        .declare_project(&slug(), &session, patch, None)
        .expect("declare");
    (temp, service, session)
}

fn screenshot(service: &Service) -> MailAttachment {
    let bytes = b"\x89PNG\r\n\x1a\nnot really an image";
    let blob = put_blob(
        service.vault(),
        service.local(),
        &slug(),
        service.host(),
        BlobExt::Png,
        &mut &bytes[..],
    )
    .expect("blob");
    MailAttachment {
        blob,
        caption: Some("the circled button".to_owned()),
    }
}

#[test]
fn the_human_writes_and_an_agent_picks_up_acks_and_replies() {
    let (_temp, service, session) = open_service();
    let image = screenshot(&service);
    let write = service
        .mail_post_human(
            &slug(),
            None,
            Some("Button".to_owned()),
            None,
            None,
            "This button is off by 2px".to_owned(),
            vec![image.clone()],
            Vec::new(),
        )
        .expect("post");
    assert_eq!(write.thread_id, write.message_id);

    let waiting = service.loop_status(&slug(), &session).expect("status").mail;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].thread_id, write.thread_id);
    assert_eq!(waiting[0].preview, "This button is off by 2px");
    assert_eq!(waiting[0].attachment_paths.len(), 1);
    assert!(Path::new(&waiting[0].attachment_paths[0]).is_file());
    assert!(
        waiting[0]
            .ack
            .ends_with(&format!("mail ack --thread {}", write.thread_id))
    );

    let read = service
        .mail_read(&slug(), &write.thread_id, false)
        .expect("read");
    assert_eq!(read.images.len(), 1);
    assert_eq!(
        read.images[0].caption.as_deref(),
        Some("the circled button")
    );
    assert!(read.images[0].path.is_some());

    let acked = service
        .mail_ack_agent(
            &slug(),
            &session,
            &write.thread_id,
            None,
            None,
            Some("ack-1"),
        )
        .expect("ack");
    assert_eq!(acked["emoji"], "👍");
    assert_eq!(acked["already"], false);
    let again = service
        .mail_ack_agent(
            &slug(),
            &session,
            &write.thread_id,
            None,
            None,
            Some("ack-1"),
        )
        .expect("replayed");
    assert_eq!(unreplayed(again), acked, "a retried request id replays");
    let twice = service
        .mail_ack_agent(&slug(), &session, &write.thread_id, None, None, None)
        .expect("already");
    assert_eq!(twice["already"], true);
    assert!(
        service
            .mail_waiting(&slug(), &session, false)
            .expect("waiting")
            .is_empty()
    );

    let replied = service
        .mail_reply_agent(
            &slug(),
            &session,
            &write.thread_id,
            "Fixed in the stylesheet".to_owned(),
            Vec::new(),
            Vec::new(),
            true,
            Some("reply-1"),
        )
        .expect("reply");
    assert!(replied["status_event_id"].is_string());
    let list = service
        .mail_list(&slug(), None, false, false, &[], false)
        .expect("list");
    assert!(
        list.is_empty(),
        "resolved threads are not listed by default"
    );
    let list = service
        .mail_list(&slug(), None, true, false, &[], false)
        .expect("list all");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].status, MailThreadStatus::Resolved);
    assert_eq!(list[0].latest_from, "agent");
    assert_eq!(list[0].messages, 2);

    service
        .mail_post_human(
            &slug(),
            Some(&write.thread_id),
            None,
            None,
            None,
            "Also the hover color".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("follow-up");
    let state = service.export_state(SystemClock.now()).expect("state");
    let summary = &state.projects[&slug()].summary;
    assert_eq!((summary.mail_open, summary.mail_unacked), (1, 1));
}

fn read_lines(service: &Service) -> usize {
    service
        .refresh(SystemClock.now(), false)
        .expect("refresh")
        .events
        .iter()
        .filter(|event| event.kind() == "mail.read")
        .count()
}

fn shown(service: &Service, id: &EventId) -> (MailThreadState, (usize, usize, usize)) {
    let state = service.export_state(SystemClock.now()).expect("state");
    (thread(&state, id).clone(), counts(&state))
}

#[test]
fn the_human_marks_a_thread_read_once_on_any_device() {
    let (_temp, service, session) = open_service();
    let write = service
        .mail_post_human(
            &slug(),
            None,
            Some("CI".to_owned()),
            None,
            None,
            "Why is CI red?".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post");
    let root = write.thread_id;
    let reply = |text: &str| {
        let replied = service
            .mail_reply_agent(
                &slug(),
                &session,
                &root,
                text.to_owned(),
                Vec::new(),
                Vec::new(),
                false,
                None,
            )
            .expect("reply");
        EventId::parse(replied["message_id"].as_str().expect("message id")).expect("id")
    };
    let answer = reply("A flaky test; rerunning");

    let (before, summary) = shown(&service, &root);
    assert!(before.needs_human_read);
    assert_eq!(before.first_unread_message_id.as_ref(), Some(&answer));
    assert_eq!(summary, (1, 0, 1));

    let marked = service
        .mail_mark_read_human(&slug(), &root, None)
        .expect("mark read")
        .expect("a mail.read line");
    let (after, summary) = shown(&service, &root);
    assert!(!after.needs_human_read);
    assert_eq!(after.first_unread_message_id, None);
    assert_eq!(after.human_read_up_to.as_ref(), Some(&answer));
    assert_eq!(after.status, MailThreadStatus::Open);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.needs_agent_ack, before.needs_agent_ack);
    assert_eq!(summary, (1, 0, 0));
    assert_eq!(read_lines(&service), 1);
    let fresh = service.refresh(SystemClock.now(), false).expect("refresh");
    let line = fresh
        .events
        .iter()
        .find(|event| event.id == marked)
        .expect("the line");
    assert_eq!(line.refs.causes, vec![root.clone(), answer.clone()]);

    assert_eq!(
        service
            .mail_mark_read_human(&slug(), &root, None)
            .expect("again"),
        None
    );
    assert_eq!(
        service
            .mail_mark_read_human(&slug(), &root, Some(&root))
            .expect("an earlier message"),
        None
    );
    assert_eq!(read_lines(&service), 1, "no write storm");

    let next = reply("Rerun is green");
    let (revived, summary) = shown(&service, &root);
    assert!(revived.needs_human_read);
    assert_eq!(revived.first_unread_message_id.as_ref(), Some(&next));
    assert_eq!(summary, (1, 0, 1));
    assert_eq!(
        service
            .mail_mark_read_human(&slug(), &root, Some(&answer))
            .expect("already read that far"),
        None
    );
    assert!(
        service
            .mail_mark_read_human(&slug(), &root, Some(&next))
            .expect("read the new one")
            .is_some()
    );
    assert!(!shown(&service, &root).0.needs_human_read);
    assert_eq!(read_lines(&service), 2);

    let missing = service
        .mail_mark_read_human(&slug(), &id(424_242), None)
        .expect_err("no such thread");
    assert_eq!(missing.detail(), Some("mail_thread_not_found"));
    let missing = service
        .mail_mark_read_human(&slug(), &root, Some(&id(424_242)))
        .expect_err("no such message");
    assert_eq!(missing.detail(), Some("mail_message_not_found"));
}

#[test]
fn the_service_refuses_what_is_not_the_writers() {
    let (_temp, service, session) = open_service();
    let write = service
        .mail_post_human(
            &slug(),
            None,
            None,
            None,
            None,
            "Hello".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post");
    let reply = service
        .mail_reply_agent(
            &slug(),
            &session,
            &write.thread_id,
            "Hi".to_owned(),
            Vec::new(),
            Vec::new(),
            false,
            None,
        )
        .expect("reply");
    let answer = EventId::parse(reply["message_id"].as_str().expect("id")).expect("id");
    let refused = service
        .mail_edit_human(
            &slug(),
            &write.thread_id,
            &answer,
            "Mine now".to_owned(),
            None,
            None,
        )
        .expect_err("not the human's");
    assert_eq!(refused.detail(), Some("mail_not_own"));
    let missing = id(77);
    let refused = service
        .mail_post_human(
            &slug(),
            Some(&missing),
            None,
            None,
            None,
            "x".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect_err("no thread");
    assert_eq!(refused.detail(), Some("mail_thread_not_found"));
    let refused = service
        .mail_post_human(
            &slug(),
            None,
            None,
            Some(agendar_core::model::NodePath::parse("no/such").expect("node")),
            None,
            "x".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect_err("no step");
    assert_eq!(refused.detail(), Some("feature_not_found"));

    service
        .mail_edit_human(
            &slug(),
            &write.thread_id,
            &write.message_id,
            "Hello again".to_owned(),
            None,
            None,
        )
        .expect("own edit");
    service
        .mail_react_human(&slug(), &write.thread_id, &answer, "✅".to_owned(), false)
        .expect("react");
    service
        .mail_set_status_human(
            &slug(),
            &write.thread_id,
            MailThreadStatus::Resolved,
            Some("Thanks".to_owned()),
        )
        .expect("resolve");
    let read = service
        .mail_read(&slug(), &write.thread_id, false)
        .expect("read");
    assert_eq!(read.thread.messages[0].body, "Hello again");
    assert!(read.thread.messages[0].edited_at.is_some());
    assert_eq!(read.thread.messages[1].reactions[0].emoji, "✅");
    assert_eq!(read.thread.status, MailThreadStatus::Resolved);
    let reopened = service
        .mail_set_status_agent(
            &slug(),
            &session,
            &write.thread_id,
            MailThreadStatus::Open,
            None,
            None,
        )
        .expect("reopen");
    assert_eq!(reopened["status"], "open");
}

#[test]
fn wait_for_mail_wakes_when_human_posts_a_reply() {
    let (temp, service, session) = open_service();
    let write = service
        .mail_post_human(
            &slug(),
            None,
            Some("Check".to_owned()),
            None,
            None,
            "First".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human post");
    service
        .mail_ack_agent(&slug(), &session, &write.thread_id, None, None, None)
        .expect("ack");

    let vault_dir = temp.path().join("vault");
    let data_dir = temp.path().join("data");
    let thread_id = write.thread_id.clone();
    let poster = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(180));
        let writer = Service::open(&vault_dir, &data_dir).expect("open writer");
        writer
            .mail_post_human(
                &slug(),
                Some(&thread_id),
                None,
                None,
                None,
                "Second reply".to_owned(),
                Vec::new(),
                Vec::new(),
            )
            .expect("second human reply");
    });

    let read = service
        .wait_for_mail(
            &slug(),
            &session,
            Some(&write.thread_id),
            Some(std::time::Duration::from_secs(5)),
        )
        .expect("wait_for_mail woke");
    poster.join().expect("poster");
    assert_eq!(read.thread.messages.len(), 2);
    assert_eq!(read.thread.messages[1].body, "Second reply");
}

#[test]
fn mail_artifacts_round_trip_resolve_reports_upload_diffs_and_track_blobs() {
    let (_temp, service, session) = open_service();
    let report_bytes = b"# Audit\n\nEverything is green.\n";
    let report_blob = put_blob(
        service.vault(),
        service.local(),
        &slug(),
        service.host(),
        BlobExt::Md,
        &mut &report_bytes[..],
    )
    .expect("report blob");
    let published = service
        .publish_report(
            &slug(),
            &session,
            None,
            agendar_core::service::ReportDraft {
                title: "Release Audit".to_owned(),
                summary: "All checks passed".to_owned(),
                report: report_blob.clone(),
                kind: Some(ReportKind::Finding),
                domain: Some(Domain::Code),
                assets: Vec::new(),
            },
            None,
        )
        .expect("publish report");
    let report_id =
        EventId::parse(published["event_id"].as_str().expect("report event id")).expect("id");

    let report_art = service
        .resolve_report_artifact(&slug(), &report_id)
        .expect("resolve report");
    let write = service
        .mail_post_human(
            &slug(),
            None,
            Some("Audit review".to_owned()),
            None,
            None,
            String::new(),
            Vec::new(),
            vec![report_art.clone()],
        )
        .expect("post with report");

    let list = service
        .mail_list(&slug(), None, false, false, &[], false)
        .expect("list");
    assert_eq!(list[0].preview, "Report: Release Audit");

    let diff_text = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
-let old = 1;
+let new = 2;
+let extra = 3;
";
    let diff_art = service
        .upload_diff_artifact(&slug(), "Core patch".to_owned(), diff_text)
        .expect("upload diff");
    let MailArtifact::Diff {
        files,
        added,
        removed,
        ref blob,
        ..
    } = diff_art
    else {
        panic!("expected diff artifact");
    };
    let diff_blob = blob.clone();
    assert_eq!((files, added, removed), (Some(1), Some(2), Some(1)));

    let check_art = MailArtifact::Evidence {
        item: PulseEvidence::Check {
            label: "cargo test".to_owned(),
            passed: true,
            summary: Some("77/77".to_owned()),
        },
    };
    let ref_art = MailArtifact::Evidence {
        item: PulseEvidence::Ref {
            ref_kind: "commit".to_owned(),
            value: "6ba800c".to_owned(),
            label: Some("agendar".to_owned()),
        },
    };
    service
        .mail_reply_agent(
            &slug(),
            &session,
            &write.thread_id,
            "Patched and verified.".to_owned(),
            Vec::new(),
            vec![diff_art.clone(), check_art.clone(), ref_art.clone()],
            false,
            Some("reply-art-1"),
        )
        .expect("reply with artifacts");

    let read = service
        .mail_read(&slug(), &write.thread_id, false)
        .expect("read");
    assert_eq!(read.thread.messages.len(), 2);
    assert_eq!(read.thread.messages[0].artifacts, vec![report_art]);
    assert_eq!(
        read.thread.messages[1].artifacts,
        vec![diff_art, check_art, ref_art]
    );
    assert_eq!(read.artifact_files.len(), 2);
    assert_eq!(read.artifact_files[0].kind, "report");
    assert_eq!(read.artifact_files[1].kind, "diff");
    assert!(
        read.artifact_files
            .iter()
            .all(|file| file.path.as_deref().is_some_and(|p| Path::new(p).is_file()))
    );

    let fresh = service.refresh(SystemClock.now(), false).expect("refresh");
    let mut uses: Vec<(BlobUse, BlobRef)> = Vec::new();
    for event in &fresh.events {
        if matches!(
            event.payload,
            agendar_core::model::EventPayload::MailPosted(_)
        ) {
            visit_event_blobs(event, &mut |u, b| uses.push((u, b.clone())));
        }
    }
    assert!(uses.contains(&(BlobUse::Report, report_blob)));
    assert!(uses.contains(&(BlobUse::MailAttachment, diff_blob.clone())));
    assert!(blob_referenced(&fresh.events, &slug(), &diff_blob, false));
}

fn unreplayed(mut value: serde_json::Value) -> serde_json::Value {
    assert_eq!(value["replayed"], true, "a replay says so: {value}");
    value.as_object_mut().expect("object").remove("replayed");
    value
}
