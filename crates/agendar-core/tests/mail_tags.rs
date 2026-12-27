mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use agendar_core::ErrorCode;
use agendar_core::index::decode::{DECODER_VERSION, OlderReader, simulate_older_reader};
use agendar_core::index::open_index;
use agendar_core::model::{
    Event, EventId, EventPayload, Harness, MAX_MAIL_TAG_CHARS, MailTagActor, MailTagAssignment,
    MailTagSource, MailThreadState, MailThreadStatus, ProjectDeclared, ProjectSlug, ProjectState,
    STANDARD_TRIAGE_TAGS, SessionId, State, UtcTime, canonical_triage_alias,
    is_standard_triage_tag, near_duplicate_mail_tag, normalize_mail_tag, normalize_mail_tag_slug,
    normalize_mail_tags, order_mail_tags,
};
use agendar_core::reduce::activity;
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::HostIdentity;
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

use support::{AGENT, AGENT2, OPERATOR, PROJECT, SESSION};

const SESSION2: &str = "00000000000000000000000102";
const OPERATOR2: &str = "h-00000000000000000000000002/operator";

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

fn decode(kind: &str, writer: &str, refs: Value, body: Value) -> agendar_core::Result<Event> {
    support::parse_value(&support::event(kind, body, refs, writer))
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

    fn post(&mut self, s: i64, body: &str) -> EventId {
        self.push(
            OPERATOR,
            s,
            "mail.posted",
            json!({}),
            json!({"author": human(), "body": body}),
        )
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

    fn react(&mut self, writer: &str, s: i64, thread: &EventId, message: &EventId, actor: Value) {
        let causes = if thread == message {
            json!([thread])
        } else {
            json!([thread, message])
        };
        self.push(
            writer,
            s,
            "mail.reacted",
            json!({"causes": causes}),
            json!({"thread_id": thread, "message_id": message, "actor": actor, "emoji": "👍"}),
        );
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

    fn read(&mut self, s: i64, thread: &EventId, up_to: &EventId) {
        self.push(
            OPERATOR,
            s,
            "mail.read",
            json!({"causes": [thread, up_to]}),
            json!({"thread_id": thread, "read_up_to": up_to}),
        );
    }

    fn tag(&mut self, writer: &str, s: i64, actor: Value, sets: &[(&EventId, &[&str])]) -> EventId {
        let causes: Vec<&EventId> = sets.iter().map(|(thread, _)| *thread).collect();
        let assignments: Vec<Value> = sets
            .iter()
            .map(|(thread, tags)| json!({"thread_id": thread, "tags": tags}))
            .collect();
        self.push(
            writer,
            s,
            "mail.tagged",
            json!({"causes": causes}),
            json!({"actor": actor, "assignments": assignments}),
        )
    }

    fn merge(&mut self, s: i64, from: &[&str], to: &str) -> EventId {
        self.push(
            OPERATOR,
            s,
            "mail.tag_merged",
            json!({}),
            json!({"actor": human(), "from": from, "to": to}),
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

fn history_notes(state: &State) -> Vec<String> {
    state
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_deref() == Some("semantic_history"))
        .map(|diagnostic| diagnostic.message.clone())
        .collect()
}

fn untagged(thread: &MailThreadState) -> MailThreadState {
    MailThreadState {
        tags: Vec::new(),
        tags_by: None,
        tagged_at: None,
        ..thread.clone()
    }
}

fn three_threads(world: &mut World) -> (EventId, EventId, EventId) {
    let waiting = world.post(10, "Fix the footer");
    let unread = world.post(11, "Why is CI red?");
    world.react(AGENT, 12, &unread, &unread, agent(SESSION));
    world.reply(AGENT, 13, &unread, agent(SESSION));
    let read = world.post(14, "Bump the version");
    let answer = world.reply(AGENT, 15, &read, agent(SESSION));
    world.read(16, &read, &answer);
    (waiting, unread, read)
}

#[test]
fn tagging_never_moves_updated_at() {
    let mut world = World::new();
    let older = world.post(10, "Older thread");
    let newer = world.post(20, "Newer thread");
    world.reply(AGENT, 30, &newer, agent(SESSION));
    let before = world.state(40);
    let feed = |state: &State| -> Vec<EventId> {
        let mut threads: Vec<&MailThreadState> = project(state).mail.values().collect();
        threads
            .sort_by(|left, right| (right.updated_at, &right.id).cmp(&(left.updated_at, &left.id)));
        threads.iter().map(|thread| thread.id.clone()).collect()
    };

    world.tag(AGENT, 100, agent(SESSION), &[(&older, &["ui"])]);
    world.tag(
        OPERATOR,
        200,
        human(),
        &[(&older, &["ui", "bug"]), (&newer, &["ci"])],
    );
    let after = world.state(300);
    assert_eq!(thread(&after, &older).updated_at, at(10));
    assert_eq!(thread(&after, &newer).updated_at, at(30));
    assert_eq!(thread(&after, &older).tagged_at, Some(at(200)));
    assert_eq!(thread(&after, &older).tags, ["ui", "bug"]);
    assert_eq!(feed(&before), feed(&after), "tagging does not reorder");
}

#[test]
fn tagging_keeps_read_and_ack_flags() {
    let mut world = World::new();
    let (waiting, unread, read) = three_threads(&mut world);
    let before = world.state(50);
    assert!(thread(&before, &waiting).needs_agent_ack);
    assert!(thread(&before, &unread).needs_human_read);
    assert!(!thread(&before, &read).needs_human_read);

    world.tag(
        AGENT,
        60,
        agent(SESSION),
        &[
            (&waiting, &["ui"]),
            (&unread, &["ci"]),
            (&read, &["release"]),
        ],
    );
    world.tag(OPERATOR, 70, human(), &[(&unread, &["ci", "flaky"])]);
    let after = world.state(80);
    for id in [&waiting, &unread, &read] {
        let (before, after) = (thread(&before, id), thread(&after, id));
        assert_eq!(after.needs_human_read, before.needs_human_read);
        assert_eq!(
            after.first_unread_message_id,
            before.first_unread_message_id
        );
        assert_eq!(after.needs_agent_ack, before.needs_agent_ack);
        assert_eq!(after.acked_by, before.acked_by);
        assert_eq!(untagged(after), untagged(before), "nothing else moved");
    }
    assert_eq!(counts(&after), counts(&before));
    assert_eq!(project(&after).summary.mail_unacked, 1);
    assert_eq!(project(&after).summary.mail_unread_replies, 1);
}

#[test]
fn tagging_a_resolved_thread_keeps_it_resolved() {
    let mut world = World::new();
    let root = world.post(10, "Ship it");
    world.reply(AGENT, 20, &root, agent(SESSION));
    world.status(AGENT, 21, &root, agent(SESSION), "resolved");
    let before = world.state(30);
    assert_eq!(thread(&before, &root).status, MailThreadStatus::Resolved);

    world.tag(OPERATOR, 40, human(), &[(&root, &["release"])]);
    world.tag(AGENT, 50, agent(SESSION), &[(&root, &["deploy"])]);
    let after = world.state(60);
    let shown = thread(&after, &root);
    assert_eq!(shown.status, MailThreadStatus::Resolved);
    assert!(!shown.needs_agent_ack && !shown.needs_human_read);
    assert_eq!(shown.tags, ["release"]);
    assert_eq!(counts(&after), counts(&before));
    assert_eq!(counts(&after).0, 0, "no open thread");
}

#[test]
fn tagging_does_not_enter_inbox() {
    let (_temp, service, session) = open_service();
    let acked = post(&service, "Picked up already");
    service
        .mail_ack_agent(&slug(), &session, &acked, None, None, None)
        .expect("ack");
    let waiting = post(&service, "Still waiting");
    let inbox = |service: &Service| -> Vec<EventId> {
        service
            .mail_waiting(&slug(), &session, false)
            .expect("waiting")
            .into_iter()
            .map(|item| item.thread_id)
            .collect()
    };
    assert_eq!(inbox(&service), std::slice::from_ref(&waiting));
    let before = service.export_state(SystemClock.now()).expect("state");

    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&acked, &["ui"]), assign(&waiting, &["ci"])],
            true,
            false,
            false,
            None,
        )
        .expect("agent tags");
    service
        .mail_tag_human(&slug(), &acked, vec!["release".to_owned()])
        .expect("human tags");
    assert_eq!(
        inbox(&service),
        std::slice::from_ref(&waiting),
        "the acked thread stays out"
    );
    let after = service.export_state(SystemClock.now()).expect("state");
    assert_eq!(counts(&after), counts(&before));
    let items = service
        .mail_waiting(&slug(), &session, false)
        .expect("waiting");
    assert_eq!(items[0].tags, ["ci"], "the inbox shows the tags");
}

#[test]
fn tagging_is_not_step_history() {
    let mut world = World::new();
    let (waiting, unread, _) = three_threads(&mut world);
    let state = world.state(50);
    let before = activity::build(project(&state), &world.events);

    world.tag(
        AGENT,
        60,
        agent(SESSION),
        &[(&waiting, &["ui"]), (&unread, &["ci"])],
    );
    world.merge(70, &["ci"], "build");
    let state = world.state(80);
    let after = activity::build(project(&state), &world.events);
    assert_eq!(after, before);
}

#[test]
fn older_reader_keeps_mail_tagged_as_placeholder() {
    let temp = tempfile::tempdir().expect("temp");
    let vault = temp.path().join("vault");
    let (writer, _) = Service::init(&vault, &temp.path().join("writer")).expect("init");
    declare(&writer, &temp.path().join("repo"));
    let root = post(&writer, "Tag me");
    writer
        .mail_tag_human(&slug(), &root, vec!["ui".to_owned(), "bug".to_owned()])
        .expect("tag");
    writer
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            vec!["bug".to_owned()],
            "defect".to_owned(),
            None,
        )
        .expect("merge");

    let now = SystemClock.now();
    let data = temp.path().join("device");
    HostIdentity::load_or_create(&data, now).expect("host identity");
    let device = Service::open(&vault, &data).expect("open device");
    let placeholders = |service: &Service| -> i64 {
        open_index(service.local(), service.vault())
            .expect("index")
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM raw_events WHERE reason = 'undecodable'",
                [],
                |row| row.get(0),
            )
            .expect("count")
    };
    let old = {
        let _older = simulate_older_reader(OlderReader {
            version: "0.2.0+w3".to_owned(),
            unknown_kinds: vec!["mail.tagged".to_owned(), "mail.tag_merged".to_owned()],
            unknown_body_fields: Vec::new(),
            rejected_kinds: Vec::new(),
            unknown_artifact_kinds: Vec::new(),
        });
        let read = device.refresh(now, false).expect("older refresh");
        assert_eq!(placeholders(&device), 2, "both tag lines are kept");
        read
    };
    let shown = &old.state.projects[&slug()].mail[&root];
    assert!(shown.tags.is_empty() && shown.tags_by.is_none());
    assert_eq!(shown.messages.len(), 1, "the thread itself is read");

    assert!(
        DECODER_VERSION
            .rsplit_once("+w")
            .and_then(|(_, revision)| revision.parse::<u32>().ok())
            .is_some_and(|revision| revision >= 10)
    );
    let upgraded = device.refresh(now, false).expect("upgraded refresh");
    assert_eq!(placeholders(&device), 0, "the upgrade decodes them again");
    let project = &upgraded.state.projects[&slug()];
    assert_eq!(project.mail[&root].tags, ["defect", "ui"]);
    assert_eq!(project.mail[&root].tags_by, Some(MailTagSource::Human));
    assert_eq!(project.mail_tag_aliases["bug"], "defect");
}

fn tagged(writer: &str, actor: Value, assignments: Value) -> agendar_core::Result<Event> {
    let causes: Vec<Value> = assignments
        .as_array()
        .map(|items| items.iter().map(|item| item["thread_id"].clone()).collect())
        .unwrap_or_default();
    let mut unique = causes.clone();
    unique.dedup();
    decode(
        "mail.tagged",
        writer,
        json!({"causes": unique}),
        json!({"actor": actor, "assignments": assignments}),
    )
}

fn one(tags: Value) -> Value {
    json!([{"thread_id": support::REF_ID, "tags": tags}])
}

#[test]
fn mail_tagged_is_canonical_and_bounded_on_the_wire() {
    tagged(OPERATOR, human(), one(json!(["ui", "cold-wake"]))).expect("the human tags");
    tagged(AGENT, agent(SESSION), one(json!(["ui"]))).expect("an agent tags as itself");
    tagged(OPERATOR, human(), one(json!([]))).expect("an empty set clears");
    let refused = |result: agendar_core::Result<Event>| {
        result
            .expect_err("refused")
            .detail()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    assert_eq!(
        refused(tagged(OPERATOR, human(), one(json!(["UI"])))),
        "mail_tag_format",
        "the wire never normalizes"
    );
    assert_eq!(
        refused(tagged(OPERATOR, human(), one(json!(["#ui"])))),
        "mail_tag_format"
    );
    assert_eq!(
        refused(tagged(OPERATOR, human(), one(json!(["a".repeat(25)])))),
        "mail_tag_format"
    );
    assert_eq!(
        refused(tagged(OPERATOR, human(), one(json!(["open"])))),
        "mail_tag_reserved"
    );
    assert_eq!(
        refused(tagged(
            OPERATOR,
            human(),
            one(json!(["a", "b", "c", "d", "e"]))
        )),
        "mail_tag_count"
    );
    assert_eq!(
        refused(tagged(OPERATOR, human(), one(json!(["ui", "ui"])))),
        "mail_tag_duplicate"
    );
    let twice = json!([
        {"thread_id": support::REF_ID, "tags": ["ui"]},
        {"thread_id": support::REF_ID, "tags": ["bug"]},
    ]);
    assert_eq!(
        refused(tagged(OPERATOR, human(), twice)),
        "mail_tag_duplicate"
    );
    assert_eq!(
        refused(tagged(OPERATOR, human(), json!([]))),
        "mail_tag_batch"
    );
    let fifty_one: Vec<Value> = (0..51)
        .map(|n| json!({"thread_id": uid(5000 + n), "tags": ["ui"]}))
        .collect();
    assert_eq!(
        refused(tagged(OPERATOR, human(), json!(fifty_one))),
        "mail_tag_batch"
    );
    let fifty: Vec<Value> = (0..50)
        .map(|n| json!({"thread_id": uid(5000 + n), "tags": ["ui"]}))
        .collect();
    tagged(OPERATOR, human(), json!(fifty)).expect("fifty threads in one event");

    let body = json!({"actor": human(), "assignments": one(json!(["ui"]))});
    let missing = decode("mail.tagged", OPERATOR, json!({}), body.clone()).expect_err("causes");
    assert_eq!(missing.detail(), Some("body_reference_missing_from_causes"));
    let node = decode(
        "mail.tagged",
        OPERATOR,
        json!({"causes": [support::REF_ID], "node": "core/wake"}),
        body.clone(),
    )
    .expect_err("no refs.node");
    assert_eq!(node.detail(), Some("forbidden_ref"));
    let steward = decode(
        "mail.tagged",
        support::STEWARD,
        json!({"causes": [support::REF_ID]}),
        body.clone(),
    )
    .expect_err("never the steward");
    assert_eq!(steward.detail(), Some("writer_role_forbidden"));
    let posing = decode(
        "mail.tagged",
        AGENT,
        json!({"causes": [support::REF_ID]}),
        body,
    )
    .expect_err("an agent is not the human");
    assert_eq!(posing.detail(), Some("agent_required"));
    let other = tagged(AGENT2, agent(SESSION), one(json!(["ui"]))).expect_err("own session");
    assert_eq!(other.detail(), Some("agent_session_mismatch"));
    let unknown = decode(
        "mail.tagged",
        OPERATOR,
        json!({"causes": [support::REF_ID]}),
        json!({"actor": human(), "assignments": one(json!(["ui"])), "color": "red"}),
    )
    .expect_err("unknown field");
    assert_eq!(unknown.detail(), Some("invalid_body"));
}

#[test]
fn mail_tag_merged_folds_canonical_tags_and_undoes_with_itself() {
    let merge = |from: Value, to: &str| {
        decode(
            "mail.tag_merged",
            OPERATOR,
            json!({}),
            json!({"actor": human(), "from": from, "to": to}),
        )
    };
    merge(json!(["ui-bug", "frontend"]), "ui").expect("a merge");
    merge(json!(["ui"]), "ui").expect("undo");
    let detail = |result: agendar_core::Result<Event>| {
        result
            .expect_err("refused")
            .detail()
            .map(str::to_owned)
            .unwrap_or_default()
    };
    assert_eq!(
        detail(merge(json!(["ui", "bug"]), "ui")),
        "mail_tag_duplicate"
    );
    assert_eq!(detail(merge(json!([]), "ui")), "mail_tag_count");
    let nine: Vec<String> = (0..9).map(|n| format!("t{n}")).collect();
    assert_eq!(detail(merge(json!(nine), "ui")), "mail_tag_count");
    assert_eq!(detail(merge(json!(["Bug"]), "ui")), "mail_tag_format");
    assert_eq!(detail(merge(json!(["bug"]), "all")), "mail_tag_reserved");
    assert_eq!(
        detail(merge(json!(["bug", "bug"]), "ui")),
        "mail_tag_duplicate"
    );
    decode(
        "mail.tag_merged",
        AGENT,
        json!({}),
        json!({"actor": agent(SESSION), "from": ["bug"], "to": "defect"}),
    )
    .expect("an agent merges as itself");
}

#[test]
fn tags_normalize_to_one_ascii_slug() {
    let ok = [
        ("ui", "ui"),
        ("UI", "ui"),
        ("  Ui  ", "ui"),
        ("#ui", "ui"),
        ("tag:ui", "ui"),
        ("Tag:UI", "ui"),
        ("#tag:ui", "ui"),
        ("cold wake", "cold-wake"),
        ("cold_wake", "cold-wake"),
        ("cold.wake", "cold-wake"),
        ("ios/threads", "ios-threads"),
        ("Cold \t Wake", "cold-wake"),
        ("--a--b--", "a-b"),
        ("a__b..c", "a-b-c"),
        ("ＵＩ", "ui"),
        ("v2", "v2"),
        ("2026", "2026"),
    ];
    for (raw, want) in ok {
        assert_eq!(normalize_mail_tag(raw).expect(raw), want, "{raw:?}");
    }
    let longest = "a".repeat(MAX_MAIL_TAG_CHARS);
    assert_eq!(normalize_mail_tag(&longest).expect("24"), longest);

    let format = [
        "",
        "   ",
        "#",
        "tag:",
        "---",
        "界面",
        "ui界面",
        "café",
        "ui!",
        "c++",
        "emoji🙂",
    ];
    for raw in format {
        let error = normalize_mail_tag(raw).expect_err(raw);
        assert_eq!(error.detail(), Some("mail_tag_format"), "{raw:?}");
    }
    let error = normalize_mail_tag(&"a".repeat(MAX_MAIL_TAG_CHARS + 1)).expect_err("25");
    assert_eq!(error.detail(), Some("mail_tag_format"));
    for raw in ["open", "Waiting", "#resolved", "ALL", "tag:untagged", "tag"] {
        let error = normalize_mail_tag(raw).expect_err(raw);
        assert_eq!(error.detail(), Some("mail_tag_reserved"), "{raw:?}");
    }
}

#[test]
fn standard_triage_aliases_normalize_and_lead_the_set() {
    assert_eq!(
        STANDARD_TRIAGE_TAGS,
        ["feature", "bug", "question", "polish", "plan"]
    );
    for tag in STANDARD_TRIAGE_TAGS {
        assert!(is_standard_triage_tag(tag));
        assert_eq!(normalize_mail_tag(tag).expect(tag), tag);
    }
    assert!(!is_standard_triage_tag("ui"));
    for (raw, want) in [
        ("feature request", "feature"),
        ("Feature-Requests", "feature"),
        ("#feat", "feature"),
        ("bug report", "bug"),
        ("bug_reports", "bug"),
        ("BugFix", "bug"),
        ("Bug", "bug"),
        ("featured", "featured"),
        ("bugs", "bugs"),
    ] {
        assert_eq!(normalize_mail_tag(raw).expect(raw), want, "{raw:?}");
    }
    assert_eq!(canonical_triage_alias("feat"), "feature");
    assert_eq!(canonical_triage_alias("ui"), "ui");
    assert_eq!(
        normalize_mail_tag_slug("feature request").expect("slug"),
        "feature-request",
        "the slug form keeps the old name for merges"
    );

    assert_eq!(
        normalize_mail_tags(&strings(&["ui", "ios", "feature"])).expect("order"),
        ["feature", "ui", "ios"]
    );
    assert_eq!(
        normalize_mail_tags(&strings(&["polish", "cli", "Bug Report", "bug"])).expect("dedupe"),
        ["bug", "polish", "cli"]
    );
    assert_eq!(
        order_mail_tags(strings(&["watch", "question", "ui", "feature"])),
        ["feature", "question", "watch", "ui"]
    );
}

#[test]
fn near_duplicates_are_one_edit_or_a_plural_apart() {
    for (candidate, existing) in [
        ("bugs", "bug"),
        ("bug", "bugs"),
        ("uis", "ui"),
        ("wakes", "wake"),
        ("cold-wak", "cold-wake"),
        ("deploy", "deplay"),
        ("release", "relase"),
    ] {
        assert!(
            near_duplicate_mail_tag(candidate, existing),
            "{candidate} ~ {existing}"
        );
    }
    for (candidate, existing) in [
        ("ui", "ui"),
        ("ui", "ux"),
        ("ios", "ias"),
        ("deploy", "release"),
        ("bug", "bugs-x"),
    ] {
        assert!(
            !near_duplicate_mail_tag(candidate, existing),
            "{candidate} !~ {existing}"
        );
    }
}

#[test]
fn the_last_write_wins_and_converges_in_any_order() {
    let mut world = World::new();
    let root = world.post(10, "Two devices");
    world.tag(OPERATOR, 20, human(), &[(&root, &["ui"])]);
    world.tag(OPERATOR2, 21, human(), &[(&root, &["bug", "ios"])]);
    let state = world.state(30);
    assert_eq!(thread(&state, &root).tags, ["bug", "ios"]);
    assert_eq!(thread(&state, &root).tagged_at, Some(at(21)));

    let mut reversed = world.events.clone();
    reversed.reverse();
    let other = reduce(&reversed, &ReduceContext { as_of: at(30) });
    assert_eq!(project(&other).mail, project(&state).mail);
    assert_eq!(project(&other).mail_tags, project(&state).mail_tags);
}

#[test]
fn the_humans_tags_stand_against_later_agent_tags() {
    let mut world = World::new();
    let root = world.post(10, "Who decides");
    world.tag(AGENT, 20, agent(SESSION), &[(&root, &["ui"])]);
    let state = world.state(25);
    assert_eq!(thread(&state, &root).tags_by, Some(MailTagSource::Agent));
    world.tag(AGENT2, 26, agent(SESSION2), &[(&root, &["frontend"])]);
    assert_eq!(
        thread(&world.state(27), &root).tags,
        ["frontend"],
        "agents replace agents"
    );

    world.tag(OPERATOR, 30, human(), &[(&root, &["design"])]);
    world.tag(AGENT, 40, agent(SESSION), &[(&root, &["ui", "bug"])]);
    let state = world.state(50);
    let shown = thread(&state, &root);
    assert_eq!(shown.tags, ["design"]);
    assert_eq!(shown.tags_by, Some(MailTagSource::Human));
    assert_eq!(shown.tagged_at, Some(at(30)));
    assert!(
        history_notes(&state)
            .iter()
            .any(|note| note.contains("the human's tags stand")),
        "the agent's set is history"
    );

    world.tag(OPERATOR, 60, human(), &[(&root, &[])]);
    world.tag(AGENT, 70, agent(SESSION), &[(&root, &["ui"])]);
    let state = world.state(80);
    let shown = thread(&state, &root);
    assert!(shown.tags.is_empty());
    assert_eq!(shown.tags_by, Some(MailTagSource::Human));
    assert!(project(&state).mail_tags.is_empty());
}

#[test]
fn aliases_resolve_transitively_refuse_cycles_and_undo() {
    let mut world = World::new();
    let first = world.post(10, "One");
    let second = world.post(11, "Two");
    let third = world.post(12, "Three");
    world.tag(
        AGENT,
        20,
        agent(SESSION),
        &[
            (&first, &["ui-bug", "frontend", "ui"]),
            (&second, &["frontend"]),
            (&third, &["ios"]),
        ],
    );
    world.merge(30, &["ui-bug"], "frontend");
    world.merge(31, &["frontend"], "ui");
    let state = world.state(40);
    assert_eq!(
        thread(&state, &first).tags,
        ["ui"],
        "resolved and deduplicated"
    );
    assert_eq!(thread(&state, &second).tags, ["ui"]);
    let aliases = &project(&state).mail_tag_aliases;
    assert_eq!(aliases.len(), 2);
    assert_eq!(aliases["ui-bug"], "ui", "aliases resolve transitively");
    assert_eq!(aliases["frontend"], "ui");
    let vocab: Vec<(&str, u32)> = project(&state)
        .mail_tags
        .iter()
        .map(|tag| (tag.tag.as_str(), tag.threads))
        .collect();
    assert_eq!(vocab, [("ui", 2), ("ios", 1)]);
    assert!(
        thread(&state, &first).updated_at == at(10),
        "merging is not activity"
    );

    world.merge(50, &["ui"], "ui-bug");
    let state = world.state(60);
    assert_eq!(
        project(&state).mail_tag_aliases.len(),
        2,
        "aliases unchanged"
    );
    assert_eq!(thread(&state, &first).tags, ["ui"]);
    assert!(
        history_notes(&state)
            .iter()
            .any(|note| note.contains("cycle"))
    );

    world.merge(70, &["frontend"], "frontend");
    let state = world.state(80);
    let aliases = &project(&state).mail_tag_aliases;
    assert_eq!(aliases.len(), 1);
    assert_eq!(aliases["ui-bug"], "frontend");
    assert_eq!(thread(&state, &first).tags, ["frontend", "ui"]);
    assert_eq!(thread(&state, &second).tags, ["frontend"]);
}

#[test]
fn a_batch_applies_around_a_missing_thread() {
    let mut world = World::new();
    let first = world.post(10, "One");
    let second = world.post(11, "Two");
    let not_a_thread = id(1000);
    world.tag(
        AGENT,
        20,
        agent(SESSION),
        &[
            (&first, &["ui"]),
            (&not_a_thread, &["ui"]),
            (&second, &["bug", "ui"]),
        ],
    );
    let state = world.state(30);
    assert_eq!(thread(&state, &first).tags, ["ui"]);
    assert_eq!(thread(&state, &second).tags, ["bug", "ui"]);
    let notes = history_notes(&state);
    assert!(
        notes
            .iter()
            .any(|note| note.contains("1 of 3") && note.contains(not_a_thread.as_str())),
        "{notes:?}"
    );
    let vocab: Vec<(&str, u32, u32)> = project(&state)
        .mail_tags
        .iter()
        .map(|tag| (tag.tag.as_str(), tag.threads, tag.open_threads))
        .collect();
    assert_eq!(vocab, [("ui", 2, 2), ("bug", 1, 1)], "most used first");
    assert_eq!(project(&state).mail_tags[0].last_used_at, at(20));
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

fn declare(service: &Service, repo: &Path) -> SessionId {
    fs::create_dir_all(repo).expect("repo");
    let session = register(service, repo, "agent-one");
    let patch: ProjectDeclared = serde_json::from_value(json!({
        "title": "Mail", "brief": "Threads with agents.", "goal": "Nothing is missed."
    }))
    .expect("project");
    service
        .declare_project(&slug(), &session, patch, None)
        .expect("declare");
    session
}

fn open_service() -> (tempfile::TempDir, Service, SessionId) {
    let temp = tempfile::tempdir().expect("temp");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let session = declare(&service, &temp.path().join("repo"));
    (temp, service, session)
}

fn post(service: &Service, body: &str) -> EventId {
    service
        .mail_post_human(
            &slug(),
            None,
            None,
            None,
            None,
            body.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post")
        .thread_id
}

fn assign(thread: &EventId, tags: &[&str]) -> MailTagAssignment {
    MailTagAssignment {
        thread_id: thread.clone(),
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
    }
}

fn tag_lines(service: &Service) -> usize {
    service
        .refresh(SystemClock.now(), false)
        .expect("refresh")
        .events
        .iter()
        .filter(|event| event.kind() == "mail.tagged")
        .count()
}

fn shown(service: &Service, id: &EventId) -> MailThreadState {
    service.mail_read(&slug(), id, false).expect("read").thread
}

fn strings(tags: &[&str]) -> Vec<String> {
    tags.iter().map(|tag| (*tag).to_owned()).collect()
}

#[test]
fn the_human_sets_normalized_tags_once() {
    let (_temp, service, _session) = open_service();
    let root = post(&service, "Footer");
    let written = service
        .mail_tag_human(&slug(), &root, strings(&["#UI", "Cold Wake", "ui"]))
        .expect("tag");
    assert!(written.is_some());
    let thread = shown(&service, &root);
    assert_eq!(thread.tags, ["ui", "cold-wake"]);
    assert_eq!(thread.tags_by, Some(MailTagSource::Human));
    assert_eq!(tag_lines(&service), 1);

    let again = service
        .mail_tag_human(&slug(), &root, strings(&["tag:ui", "cold_wake"]))
        .expect("same set");
    assert_eq!(again, None, "the same set writes nothing");
    assert_eq!(tag_lines(&service), 1);

    let refused = service
        .mail_tag_human(&slug(), &root, strings(&["a", "b", "c", "d", "e"]))
        .expect_err("five");
    assert_eq!(refused.detail(), Some("mail_tag_count"));
    let refused = service
        .mail_tag_human(&slug(), &root, strings(&["界面"]))
        .expect_err("ascii only");
    assert_eq!(refused.detail(), Some("mail_tag_format"));
    let missing = service
        .mail_tag_human(&slug(), &id(42), strings(&["ui"]))
        .expect_err("no thread");
    assert_eq!(missing.code(), ErrorCode::NotFound);

    service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["cold-wake"]),
            "wake".to_owned(),
            None,
        )
        .expect("merge");
    service
        .mail_tag_human(&slug(), &root, strings(&["cold-wake", "ios"]))
        .expect("retag");
    let fresh = service.refresh(SystemClock.now(), false).expect("refresh");
    let last = fresh
        .events
        .iter()
        .rev()
        .find(|event| event.kind() == "mail.tagged")
        .expect("tag line");
    let EventPayload::MailTagged(body) = &last.payload else {
        panic!("a mail.tagged line");
    };
    assert_eq!(body.assignments[0].tags, ["wake", "ios"]);
}

#[test]
fn an_agent_tags_with_guards_dry_runs_and_skips() {
    let (temp, service, session) = open_service();
    let first = post(&service, "One");
    let second = post(&service, "Two");
    let human_owned = post(&service, "Mine");
    service
        .mail_tag_human(&slug(), &human_owned, strings(&["design"]))
        .expect("human");

    let refused = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&first, &["ui"])],
            false,
            false,
            false,
            None,
        )
        .expect_err("new tag");
    assert_eq!(refused.code(), ErrorCode::Usage);
    assert_eq!(refused.detail(), Some("mail_tag_new"));
    assert!(refused.hint().unwrap_or_default().contains("design"));
    assert_eq!(tag_lines(&service), 1, "a refused plan writes nothing");

    let dry = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![
                assign(&first, &["UI", "Bug"]),
                assign(&human_owned, &["ui"]),
                assign(&id(42), &["ui"]),
                assign(&second, &["uis"]),
            ],
            true,
            false,
            true,
            None,
        )
        .expect("dry run");
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["event_ids"], json!([]));
    let outcomes: Vec<(String, String)> = dry["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|row| {
            (
                row["outcome"].as_str().unwrap_or_default().to_owned(),
                row["reason"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            ("write".to_owned(), String::new()),
            ("skip".to_owned(), "human_tags".to_owned()),
            ("skip".to_owned(), "not_found".to_owned()),
            ("reject".to_owned(), "near_duplicate".to_owned()),
        ]
    );
    assert_eq!(dry["results"][0]["tags"], json!(["bug", "ui"]));
    assert_eq!(dry["results"][3]["suggest"], json!(["ui"]));
    assert_eq!(tag_lines(&service), 1);

    let plan = vec![
        assign(&first, &["UI", "Bug"]),
        assign(&human_owned, &["ui"]),
        assign(&id(42), &["ui"]),
    ];
    let written = service
        .mail_tag_agent(
            &slug(),
            &session,
            plan.clone(),
            true,
            false,
            false,
            Some("tag-1"),
        )
        .expect("write");
    assert_eq!(written["already"], false);
    assert_eq!(written["event_ids"].as_array().map(Vec::len), Some(1));
    assert_eq!(shown(&service, &first).tags, ["bug", "ui"]);
    assert_eq!(
        shown(&service, &human_owned).tags,
        ["design"],
        "the human's stand"
    );
    let replay = service
        .mail_tag_agent(
            &slug(),
            &session,
            plan.clone(),
            true,
            false,
            false,
            Some("tag-1"),
        )
        .expect("replay");
    assert_eq!(unreplayed(replay), written, "a retried request id replays");
    let same = service
        .mail_tag_agent(&slug(), &session, plan, true, false, false, None)
        .expect("same");
    assert_eq!(same["already"], true);
    assert_eq!(same["event_ids"], json!([]));
    assert_eq!(same["results"][0]["reason"], "same");
    assert_eq!(tag_lines(&service), 2, "one human line and one agent line");

    let refused = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&second, &["bugs"])],
            true,
            false,
            false,
            None,
        )
        .expect_err("near duplicate");
    assert_eq!(refused.detail(), Some("mail_tag_near_duplicate"));
    assert!(refused.hint().unwrap_or_default().contains("`bug`"));
    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&second, &["bugs"])],
            true,
            true,
            false,
            None,
        )
        .expect("forced");
    assert_eq!(shown(&service, &second).tags, ["bugs"]);

    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&second, &["bug", "ui"])],
            false,
            false,
            false,
            None,
        )
        .expect("reuse");
    let read = service.mail_read(&slug(), &second, false).expect("read");
    let vocab: Vec<(&str, u32)> = read
        .project_tags
        .iter()
        .map(|tag| (tag.tag.as_str(), tag.threads))
        .collect();
    assert_eq!(vocab, [("bug", 2), ("ui", 2), ("design", 1)]);
    let list = service
        .mail_list(
            &slug(),
            None,
            false,
            false,
            &strings(&["UI", "#bug"]),
            false,
        )
        .expect("list");
    let ids: Vec<&EventId> = list.iter().map(|item| &item.thread_id).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&&first) && ids.contains(&&second));
    assert_eq!(list[0].tags.len(), 2);
    let list = service
        .mail_list(
            &slug(),
            None,
            false,
            false,
            &strings(&["ui", "design"]),
            false,
        )
        .expect("and");
    assert!(list.is_empty(), "several tags are AND");
    let untagged = post(&service, "Never tagged");
    let list = service
        .mail_list(&slug(), None, true, false, &[], true)
        .expect("untagged");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].thread_id, untagged);
    let vocab = service.mail_tags(&slug(), false).expect("vocab");
    assert_eq!(vocab.untagged_open, 1);
    assert_eq!(vocab.tags.len(), 3);
    drop(temp);
}

#[test]
fn the_vocabulary_cap_needs_force() {
    let (_temp, service, session) = open_service();
    let words = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
        "juliet", "kilo", "lima", "mike", "november", "oscar", "papa", "quebec", "romeo", "sierra",
        "tango", "uniform", "victor", "whiskey", "xray",
    ];
    let threads: Vec<EventId> = (0..7).map(|n| post(&service, &format!("t{n}"))).collect();
    let plan: Vec<MailTagAssignment> = words
        .chunks(4)
        .zip(&threads)
        .map(|(tags, thread)| assign(thread, tags))
        .collect();
    service
        .mail_tag_agent(&slug(), &session, plan, true, false, false, None)
        .expect("24 tags");
    assert_eq!(
        service.mail_tags(&slug(), false).expect("vocab").tags.len(),
        24
    );
    let refused = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&threads[6], &["zulu"])],
            true,
            false,
            false,
            None,
        )
        .expect_err("cap");
    assert_eq!(refused.detail(), Some("mail_tag_vocab_cap"));
    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&threads[6], &["zulu", "alpha"])],
            true,
            true,
            false,
            None,
        )
        .expect("forced");
    assert_eq!(
        service.mail_tags(&slug(), false).expect("vocab").tags.len(),
        25
    );
}

#[test]
fn standard_triage_tags_are_always_known_and_never_count_toward_the_cap() {
    let (_temp, service, session) = open_service();
    let first = post(&service, "Dark mode please");
    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&first, &["feature request"])],
            false,
            false,
            false,
            None,
        )
        .expect("built in");
    assert_eq!(shown(&service, &first).tags, ["feature"]);

    let refused = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&first, &["questions"])],
            true,
            false,
            false,
            None,
        )
        .expect_err("near the triage tag");
    assert_eq!(refused.detail(), Some("mail_tag_near_duplicate"));
    assert!(refused.hint().unwrap_or_default().contains("`question`"));
    let refused = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&first, &["pollish-x"])],
            false,
            false,
            false,
            None,
        )
        .expect_err("new tag");
    assert_eq!(refused.detail(), Some("mail_tag_new"));
    assert!(refused.hint().unwrap_or_default().contains("polish"));

    let words = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
        "juliet", "kilo", "lima", "mike", "november", "oscar", "papa", "quebec", "romeo", "sierra",
        "tango", "uniform", "victor", "whiskey", "xray",
    ];
    let threads: Vec<EventId> = (0..8).map(|n| post(&service, &format!("t{n}"))).collect();
    let plan: Vec<MailTagAssignment> = words
        .chunks(3)
        .zip(&threads)
        .map(|(tags, thread)| {
            let mut set = vec!["bug"];
            set.extend_from_slice(tags);
            assign(thread, &set)
        })
        .collect();
    service
        .mail_tag_agent(&slug(), &session, plan, true, false, false, None)
        .expect("24 custom tags beside the triage ones");
    assert_eq!(
        shown(&service, &threads[0]).tags,
        ["bug", "alpha", "bravo", "charlie"]
    );
    let vocab = service.mail_tags(&slug(), false).expect("vocab");
    assert_eq!(vocab.tags.len(), 26, "feature + bug + 24 custom");
    let bug = vocab.tags.iter().find(|tag| tag.tag == "bug").expect("bug");
    assert_eq!(bug.threads, 8, "counts stay truthful");

    let extra = post(&service, "Copy tweak");
    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&extra, &["polish", "question"])],
            false,
            false,
            false,
            None,
        )
        .expect("triage past the cap");
    assert_eq!(shown(&service, &extra).tags, ["question", "polish"]);
    let refused = service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&extra, &["zulu"])],
            true,
            false,
            false,
            None,
        )
        .expect_err("cap");
    assert_eq!(refused.detail(), Some("mail_tag_vocab_cap"));
}

#[test]
fn a_merge_folds_an_old_spelling_into_the_triage_tag() {
    let (_temp, service, session) = open_service();
    let root = post(&service, "Old tags");
    service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["feature request"]),
            "Feature Request".to_owned(),
            None,
        )
        .expect("undo of a missing alias is a no-op");
    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&root, &["ui"])],
            true,
            false,
            false,
            None,
        )
        .expect("tag");
    let merged = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["feature-request"]),
            "feat".to_owned(),
            None,
        )
        .expect("merge");
    assert_eq!(merged["from"], json!(["feature-request"]));
    assert_eq!(merged["to"], "feature");
    let vocab = service.mail_tags(&slug(), false).expect("vocab");
    assert_eq!(
        vocab.aliases.get("feature-request").map(String::as_str),
        Some("feature")
    );
}

#[test]
fn a_backfill_splits_into_events_of_fifty() {
    let (_temp, service, session) = open_service();
    let threads: Vec<EventId> = (0..51).map(|n| post(&service, &format!("t{n}"))).collect();
    let plan: Vec<MailTagAssignment> = threads
        .iter()
        .map(|thread| assign(thread, &["backlog"]))
        .collect();
    let before = service.export_state(SystemClock.now()).expect("state");
    let written = service
        .mail_tag_agent(
            &slug(),
            &session,
            plan.clone(),
            true,
            false,
            false,
            Some("bf-1"),
        )
        .expect("backfill");
    assert_eq!(written["event_ids"].as_array().map(Vec::len), Some(2));
    assert_eq!(tag_lines(&service), 2);
    let after = service.export_state(SystemClock.now()).expect("state");
    for thread in &threads {
        let (was, now) = (
            &before.projects[&slug()].mail[thread],
            &after.projects[&slug()].mail[thread],
        );
        assert_eq!(now.tags, ["backlog"]);
        assert_eq!(untagged(now), untagged(was));
    }
    assert_eq!(
        service
            .mail_tags(&slug(), false)
            .expect("vocab")
            .untagged_open,
        0
    );
    let rerun = service
        .mail_tag_agent(&slug(), &session, plan, true, false, false, None)
        .expect("rerun");
    assert_eq!(rerun["already"], true, "a rerun is a no-op");
    assert_eq!(tag_lines(&service), 2);
}

#[test]
fn merges_are_idempotent_and_refuse_cycles() {
    let (_temp, service, session) = open_service();
    let root = post(&service, "Merge me");
    service
        .mail_tag_agent(
            &slug(),
            &session,
            vec![assign(&root, &["frontend", "ios"])],
            true,
            false,
            false,
            None,
        )
        .expect("tag");
    let merged = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Agent(session.clone()),
            strings(&["Frontend"]),
            "UI".to_owned(),
            Some("merge-1"),
        )
        .expect("merge");
    assert_eq!(merged["already"], false);
    assert_eq!(merged["to"], "ui");
    assert_eq!(shown(&service, &root).tags, ["ui", "ios"]);
    let replay = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Agent(session.clone()),
            strings(&["frontend"]),
            "ui".to_owned(),
            Some("merge-1"),
        )
        .expect("replay");
    assert_eq!(unreplayed(replay), merged);
    let again = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["frontend"]),
            "ui".to_owned(),
            None,
        )
        .expect("again");
    assert_eq!(again["already"], true);

    let cycle = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["ui"]),
            "frontend".to_owned(),
            None,
        )
        .expect_err("cycle");
    assert_eq!(cycle.detail(), Some("mail_tag_cycle"));
    let into_itself = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["ui", "ios"]),
            "ui".to_owned(),
            None,
        )
        .expect_err("into itself");
    assert_eq!(into_itself.detail(), Some("mail_tag_duplicate"));

    let undone = service
        .mail_tag_merge(
            &slug(),
            MailTagActor::Human,
            strings(&["frontend"]),
            "frontend".to_owned(),
            None,
        )
        .expect("undo");
    assert_eq!(undone["already"], false);
    assert_eq!(shown(&service, &root).tags, ["frontend", "ios"]);
    let vocab = service.mail_tags(&slug(), false).expect("vocab");
    assert!(vocab.aliases.is_empty());
}

fn unreplayed(mut value: serde_json::Value) -> serde_json::Value {
    assert_eq!(value["replayed"], true, "a replay says so: {value}");
    value.as_object_mut().expect("object").remove("replayed");
    value
}
