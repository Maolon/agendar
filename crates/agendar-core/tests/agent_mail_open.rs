use std::fs;
use std::path::Path;

use agendar_core::ErrorCode;
use agendar_core::model::{
    EventId, Harness, Liveness, MAX_UNREAD_AGENT_THREADS, MAX_UNREAD_AGENT_THREADS_FORCE,
    MailAuthor, MailThreadState, MailThreadStatus, NodePath, ProjectDeclared, ProjectSlug,
    SessionId, UtcTime,
};
use agendar_core::reduce::audience::Route;
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::runtime::wake::waiting_items;
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};
use serde_json::{Value, json};

const PROJECT: &str = "mail-open";

fn slug() -> ProjectSlug {
    ProjectSlug::parse(PROJECT).expect("slug")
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

struct Fixture {
    _temp: tempfile::TempDir,
    service: Service,
    origin: SessionId,
    other: SessionId,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&temp.path().join("vault"), &temp.path().join("data")).expect("init");
    let origin = register(&service, &repo, "agent-one");
    let other = register(&service, &repo, "agent-two");
    let patch: ProjectDeclared = serde_json::from_value(json!({
        "title": "Open", "brief": "Agents start threads.", "goal": "Plans are discussed."
    }))
    .expect("project");
    service
        .declare_project(&slug(), &origin, patch, None)
        .expect("declare");
    Fixture {
        _temp: temp,
        service,
        origin,
        other,
    }
}

fn open(
    fixture: &Fixture,
    subject: &str,
    body: &str,
    tags: &[&str],
    force: bool,
    request_id: Option<&str>,
) -> agendar_core::Result<Value> {
    fixture.service.mail_open_agent(
        &slug(),
        &fixture.origin,
        subject.to_owned(),
        None,
        body.to_owned(),
        Vec::new(),
        Vec::new(),
        tags.iter().map(|tag| (*tag).to_owned()).collect(),
        false,
        force,
        request_id,
    )
}

fn thread_id(value: &Value) -> EventId {
    EventId::parse(value["thread_id"].as_str().expect("thread id")).expect("event id")
}

fn now() -> UtcTime {
    SystemClock.now()
}

fn thread(service: &Service, id: &EventId) -> MailThreadState {
    let state = service.export_state(now()).expect("state");
    state.projects[&slug()].mail[id].clone()
}

fn mail_lines(service: &Service) -> Vec<String> {
    let mut lines = service
        .refresh(now(), false)
        .expect("refresh")
        .events
        .iter()
        .map(|event| event.kind().to_owned())
        .filter(|kind| kind.starts_with("mail.") || kind.starts_with("decision"))
        .collect::<Vec<_>>();
    lines.sort();
    lines
}

#[test]
fn an_agent_opened_thread_waits_for_the_human_and_never_for_an_agent() {
    let fixture = fixture();
    let service = &fixture.service;
    let settle_before = service
        .settle(&slug(), &fixture.origin, false)
        .expect("settle");
    let debt_before = service.debt_line(&slug(), &fixture.origin);

    let opened = service
        .mail_open_agent(
            &slug(),
            &fixture.origin,
            "  Plan: split the sync engine  ".to_owned(),
            None,
            "A draft to discuss before I lock anything.".to_owned(),
            Vec::new(),
            Vec::new(),
            vec!["sync".to_owned(), "plan".to_owned()],
            true,
            false,
            None,
        )
        .expect("open");
    assert_eq!(opened["subject"], "Plan: split the sync engine");
    assert_eq!(opened["tags"], json!(["plan", "sync"]), "triage tag first");
    assert_eq!(opened["status"], "open");
    assert_eq!(opened["target_session"], json!(fixture.origin));
    assert_eq!(opened["thread_id"], opened["message_id"]);
    assert!(opened["tag_event_id"].is_string());

    let id = thread_id(&opened);
    let shown = thread(service, &id);
    assert_eq!(
        shown.subject.as_deref(),
        Some("Plan: split the sync engine")
    );
    assert_eq!(shown.status, MailThreadStatus::Open);
    assert!(!shown.needs_agent_ack, "no agent owes this thread anything");
    assert!(shown.needs_human_read, "the human has not read it yet");
    assert_eq!(shown.first_unread_message_id.as_ref(), Some(&id));
    assert_eq!(shown.target_session.as_ref(), Some(&fixture.origin));
    assert_eq!(shown.tags, ["plan", "sync"]);
    assert!(matches!(shown.messages[0].author, MailAuthor::Agent { .. }));

    assert_eq!(mail_lines(service), ["mail.posted", "mail.tagged"]);

    let state = service.export_state(now()).expect("state");
    let project = &state.projects[&slug()];
    for session in [&fixture.origin, &fixture.other] {
        assert!(
            service
                .mail_inbox(&slug(), project, Some(session))
                .is_empty()
        );
        assert!(
            service
                .loop_status(&slug(), session)
                .expect("status")
                .mail
                .is_empty()
        );
    }
    assert!(service.mail_inbox(&slug(), project, None).is_empty());
    assert!(
        waiting_items(project, now()).is_empty(),
        "nothing to wake for"
    );
    assert_eq!(
        service
            .settle(&slug(), &fixture.origin, false)
            .expect("settle"),
        settle_before
    );
    assert_eq!(service.debt_line(&slug(), &fixture.origin), debt_before);
}

#[test]
fn the_humans_reply_comes_back_to_the_originator_then_to_anyone_live() {
    let fixture = fixture();
    let service = &fixture.service;
    let id = thread_id(
        &open(
            &fixture,
            "Walkthrough",
            "Milestone 2 is in.",
            &["question"],
            false,
            None,
        )
        .expect("open"),
    );
    service
        .mail_post_human(
            &slug(),
            Some(&id),
            None,
            None,
            None,
            "Why the second cache?".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("reply");
    let shown = thread(service, &id);
    assert!(
        shown.needs_agent_ack,
        "the human's reply waits for an agent"
    );
    assert!(!shown.needs_human_read);

    let state = service.export_state(now()).expect("state");
    let project = &state.projects[&slug()];
    let mine = service.mail_inbox(&slug(), project, Some(&fixture.origin));
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].thread_id, id);
    assert!(
        service
            .mail_inbox(&slug(), project, Some(&fixture.other))
            .is_empty(),
        "left to the live originator"
    );
    assert_eq!(waiting_items(project, now()).len(), 1);

    let mut silent = project.clone();
    silent
        .sessions
        .get_mut(&fixture.origin)
        .expect("origin")
        .liveness = Liveness::Quiet;
    assert!(
        service
            .mail_inbox(&slug(), &silent, Some(&fixture.other))
            .is_empty(),
        "the message is new"
    );
    let reply = silent
        .mail
        .get_mut(&id)
        .expect("thread")
        .messages
        .last_mut()
        .expect("reply");
    reply.created_at = reply.created_at.add_millis(-16 * 60 * 1_000);
    let theirs = service.mail_inbox(&slug(), &silent, Some(&fixture.other));
    assert_eq!(theirs.len(), 1, "nobody took it for 16 minutes");
    assert_eq!(theirs[0].route, Route::Inherited);

    for liveness in [Some(Liveness::Lost), None] {
        let mut gone = project.clone();
        match liveness {
            Some(liveness) => {
                gone.sessions
                    .get_mut(&fixture.origin)
                    .expect("origin")
                    .liveness = liveness;
            }
            None => {
                gone.sessions.remove(&fixture.origin);
            }
        }
        let theirs = service.mail_inbox(&slug(), &gone, Some(&fixture.other));
        assert_eq!(theirs.len(), 1, "{liveness:?}");
        assert_eq!(theirs[0].thread_id, id);
        assert_eq!(theirs[0].route, Route::Inherited);
    }
}

#[test]
fn unread_agent_threads_are_capped_until_the_human_catches_up() {
    let fixture = fixture();
    let service = &fixture.service;
    let ids: Vec<EventId> = (0..MAX_UNREAD_AGENT_THREADS)
        .map(|n| {
            thread_id(
                &open(
                    &fixture,
                    &format!("Finding {n}"),
                    "Side note.",
                    &["bug"],
                    false,
                    None,
                )
                .expect("open"),
            )
        })
        .collect();
    let refused =
        open(&fixture, "One more", "Another note.", &["bug"], false, None).expect_err("capped");
    assert_eq!(refused.code(), ErrorCode::Budget);
    assert_eq!(refused.detail(), Some("agent_thread_cap"));
    for id in &ids {
        assert!(refused.message().contains(&id.to_string()), "names {id}");
    }
    assert!(refused.hint().unwrap_or_default().contains("--force"));
    assert_eq!(
        mail_lines(service).len(),
        2 * MAX_UNREAD_AGENT_THREADS,
        "the refusal wrote nothing"
    );

    service
        .mail_mark_read_human(&slug(), &ids[0], None)
        .expect("read");
    let fourth = thread_id(
        &open(&fixture, "One more", "Another note.", &["bug"], false, None).expect("freed"),
    );
    assert_eq!(
        open(&fixture, "Fifth", "x", &["bug"], false, None)
            .expect_err("capped again")
            .detail(),
        Some("agent_thread_cap")
    );

    service
        .mail_post_human(
            &slug(),
            Some(&ids[1]),
            None,
            None,
            None,
            "Noted.".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("reply");
    open(&fixture, "Fifth", "x", &["bug"], false, None).expect("freed by a reply");
    service
        .mail_set_status_human(&slug(), &ids[2], MailThreadStatus::Resolved, None)
        .expect("resolve");
    open(&fixture, "Sixth", "x", &["bug"], false, None).expect("freed by resolving");

    assert_eq!(
        open(&fixture, "Seventh", "x", &["bug"], false, None)
            .expect_err("capped")
            .detail(),
        Some("agent_thread_cap")
    );
    open(&fixture, "Urgent", "x", &["bug"], true, None).expect("forced");
    assert!(thread(service, &fourth).needs_human_read);
}

#[test]
fn a_retried_request_writes_once_and_replays_its_result() {
    let fixture = fixture();
    let service = &fixture.service;
    for n in 0..MAX_UNREAD_AGENT_THREADS - 1 {
        open(
            &fixture,
            &format!("Earlier {n}"),
            "x",
            &["plan"],
            false,
            None,
        )
        .expect("open");
    }
    let first = open(
        &fixture,
        "RFC",
        "Draft one.",
        &["plan"],
        false,
        Some("open-1"),
    )
    .expect("open");
    let lines = mail_lines(service).len();
    let again = open(
        &fixture,
        "RFC",
        "Draft one.",
        &["plan"],
        false,
        Some("open-1"),
    )
    .expect("replayed");
    assert_eq!(again["replayed"], true, "a replay says so");
    let mut replay = again.clone();
    replay.as_object_mut().expect("object").remove("replayed");
    assert_eq!(replay, first);
    assert!(
        first.get("replayed").is_none(),
        "a fresh write is not a replay"
    );
    assert_eq!(mail_lines(service).len(), lines, "nothing new was written");

    let conflict = open(
        &fixture,
        "RFC",
        "Draft two.",
        &["plan"],
        false,
        Some("open-1"),
    )
    .expect_err("other input");
    assert_eq!(conflict.code(), ErrorCode::RequestConflict);
}

#[test]
fn bad_input_fails_cleanly_and_writes_nothing() {
    let fixture = fixture();
    let service = &fixture.service;
    let blank = open(&fixture, "   ", "x", &["plan"], false, None).expect_err("blank");
    assert_eq!(blank.code(), ErrorCode::Validation);
    assert_eq!(blank.field(), Some("/subject"));
    assert_eq!(blank.detail(), Some("blank_string"));

    let long = open(&fixture, &"s".repeat(121), "x", &["plan"], false, None).expect_err("long");
    assert_eq!(long.field(), Some("/subject"));

    let untagged = open(&fixture, "Plan", "x", &[], false, None).expect_err("tags");
    assert_eq!(untagged.field(), Some("/tags"));
    assert_eq!(untagged.detail(), Some("mail_tag_missing"));

    let new_tag = open(&fixture, "Plan", "x", &["plan", "sync"], false, None).expect_err("new");
    assert_eq!(new_tag.code(), ErrorCode::Usage);
    assert_eq!(new_tag.detail(), Some("mail_tag_new"));
    assert_eq!(new_tag.field(), Some("/tags"));

    let near = open(&fixture, "Plan", "x", &["plans"], false, None).expect_err("near");
    assert_eq!(near.detail(), Some("mail_tag_near_duplicate"));

    let empty = open(&fixture, "Plan", "", &["plan"], false, None).expect_err("empty");
    assert_eq!(empty.field(), Some("/body"));
    assert_eq!(empty.detail(), Some("mail_empty"));

    let unknown = fixture
        .service
        .mail_open_agent(
            &slug(),
            &fixture.origin,
            "Plan".to_owned(),
            Some(NodePath::parse("nowhere").expect("node")),
            "x".to_owned(),
            Vec::new(),
            Vec::new(),
            vec!["plan".to_owned()],
            false,
            false,
            None,
        )
        .expect_err("unknown node");
    assert_eq!(unknown.code(), ErrorCode::NotFound);
    assert_eq!(unknown.detail(), Some("feature_not_found"));

    assert!(mail_lines(service).is_empty());

    let opened = fixture
        .service
        .mail_open_agent(
            &slug(),
            &fixture.origin,
            "Plan".to_owned(),
            None,
            "x".to_owned(),
            Vec::new(),
            Vec::new(),
            vec!["sync".to_owned(), "plan".to_owned()],
            true,
            false,
            None,
        )
        .expect("new tag");
    assert_eq!(opened["tags"], json!(["plan", "sync"]));
}

fn open_as(
    fixture: &Fixture,
    session: &SessionId,
    subject: &str,
    force: bool,
) -> agendar_core::Result<Value> {
    fixture.service.mail_open_agent(
        &slug(),
        session,
        subject.to_owned(),
        None,
        "Side note.".to_owned(),
        Vec::new(),
        Vec::new(),
        vec!["bug".to_owned()],
        false,
        force,
        None,
    )
}

#[test]
fn the_unread_thread_cap_is_per_session_and_force_has_a_ceiling() {
    let fixture = fixture();
    let mine: Vec<EventId> = (0..MAX_UNREAD_AGENT_THREADS)
        .map(|n| {
            thread_id(
                &open_as(&fixture, &fixture.origin, &format!("Mine {n}"), false).expect("open"),
            )
        })
        .collect();
    open_as(&fixture, &fixture.origin, "One more", false).expect_err("capped");

    let theirs: Vec<EventId> = (0..MAX_UNREAD_AGENT_THREADS)
        .map(|n| {
            thread_id(
                &open_as(&fixture, &fixture.other, &format!("Theirs {n}"), false)
                    .expect("their own budget"),
            )
        })
        .collect();
    let refused = open_as(&fixture, &fixture.other, "Theirs again", false).expect_err("their cap");
    assert_eq!(refused.detail(), Some("agent_thread_cap"));
    for id in &theirs {
        assert!(
            refused.message().contains(&id.to_string()),
            "names its own {id}"
        );
    }
    for id in &mine {
        assert!(
            !refused.message().contains(&id.to_string()),
            "never names {id}"
        );
    }

    for n in MAX_UNREAD_AGENT_THREADS..MAX_UNREAD_AGENT_THREADS_FORCE {
        open_as(&fixture, &fixture.origin, &format!("Urgent {n}"), true).expect("forced");
    }
    let ceiling =
        open_as(&fixture, &fixture.origin, "Past the ceiling", true).expect_err("ceiling");
    assert_eq!(ceiling.code(), ErrorCode::Budget);
    assert_eq!(ceiling.detail(), Some("agent_thread_cap"));
    assert!(
        ceiling
            .hint()
            .unwrap_or_default()
            .contains("even with --force")
    );
}
