#![cfg(unix)]

mod support;

use std::fs;
use std::path::PathBuf;

use agendar_core::index::query::{Query, QueryResult, query};
use agendar_core::model::{
    Agent, BlobRef, CliTranscriptDemo, DecisionCard, Delivery, Demo, Disclosure, EtaRange, EventId,
    Harness, InboxPacket, Mode, NodePath, OptionId, PacketKind, PlanFeature, ProjectDeclared,
    ProjectSlug, ReviewVerdict, RuleId, RuleSet, Seconds, SessionId, Sha256, UtcTime,
};
use agendar_core::probe::{Work, work};
use agendar_core::runtime::Config;
use agendar_core::runtime::sessions::{RuntimeState, process_identity};
use agendar_core::runtime::steward::{
    SessionRegistration, StewardReport, register_session, steward_tick_at,
};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};

struct Scratch {
    _root: tempfile::TempDir,
    repo: PathBuf,
    codex: PathBuf,
    runs: PathBuf,
    messages: PathBuf,
    service: Service,
    now: UtcTime,
    ticks: std::cell::Cell<i64>,
}

fn project() -> ProjectSlug {
    ProjectSlug::parse("pass").expect("project")
}

fn node(name: &str) -> NodePath {
    NodePath::parse(name).expect("node")
}

fn scratch() -> Scratch {
    let root = tempfile::tempdir().expect("temp root");
    let repo = root.path().join("repo");
    fs::create_dir_all(&repo).expect("repo");
    let (service, _) =
        Service::init(&root.path().join("vault"), &root.path().join("data")).expect("init");
    let codex = root.path().join("codex");
    Config::update(service.local().data_root(), |config| {
        config.codex_bin = Some(codex.to_string_lossy().into_owned());
        Ok(())
    })
    .expect("set local codex path");
    Scratch {
        repo,
        runs: root.path().join("runs.txt"),
        messages: root.path().join("messages.txt"),
        codex,
        _root: root,
        service,
        now: SystemClock.now(),
        ticks: std::cell::Cell::new(0),
    }
}

fn install_codex(scratch: &Scratch, exit: i32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::write(
        &scratch.codex,
        format!(
            "#!/bin/sh\necho \"$3\" >> '{}'\nprintf '%s\\n' \"$5\" >> '{}'\nprintf 'Queued message m-1 for thread %s.\\n' \"$3\"\nexit {exit}\n",
            scratch.runs.display(),
            scratch.messages.display(),
        ),
    )
    .expect("fake codex");
    fs::set_permissions(&scratch.codex, fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn runs(scratch: &Scratch) -> Vec<String> {
    fs::read_to_string(&scratch.runs)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn register(scratch: &Scratch, harness: Harness, id: &str) -> SessionId {
    let pid = std::process::id();
    register_session(
        &scratch.service,
        SessionRegistration {
            project: project(),
            harness,
            harness_session_id: id.to_owned(),
            pid,
            process_start: process_identity(pid).expect("process identity"),
            repo_root: scratch.repo.clone(),
            terminal_id: None,
        },
    )
    .expect("register")
}

fn declare(service: &Service, session: &SessionId, nodes: &[&str]) {
    let patch: ProjectDeclared = serde_json::from_value(serde_json::json!({
        "title": "Pass", "brief": "One read per tick.", "goal": "Queue each packet once."
    }))
    .expect("project");
    service
        .declare_project(&project(), session, patch, None)
        .expect("declare project");
    for name in nodes {
        let patch: PlanFeature = serde_json::from_value(serde_json::json!({
            "title": name, "slice": "core", "demo_kind": "cli_transcript"
        }))
        .expect("feature");
        service
            .declare_feature(&project(), session, node(name), patch, None)
            .expect("declare feature");
    }
}

fn start(service: &Service, session: &SessionId, node: &NodePath) -> EventId {
    let started = service
        .progress_started(
            &project(),
            session,
            node,
            EtaRange {
                min_s: Seconds::new(600).expect("min"),
                max_s: Seconds::new(1_200).expect("max"),
            },
            None,
            None,
        )
        .expect("start");
    EventId::parse(started["attempt"].as_str().expect("attempt")).expect("attempt id")
}

fn deliver(service: &Service, session: &SessionId, harness: Harness, node: &NodePath) -> EventId {
    let attempt = start(service, session, node);
    let bytes = b"demo transcript\n";
    let body = Delivery {
        agent: Agent {
            session: session.clone(),
            harness,
        },
        name: "Pass".to_owned(),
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
        .deliver(&project(), session, node, &attempt, None, None, body, None)
        .expect("deliver");
    EventId::parse(delivered["event_id"].as_str().expect("event")).expect("delivery id")
}

fn send_back(service: &Service, node: &NodePath, delivery: &EventId) {
    service
        .review_delivery(
            &project(),
            node,
            delivery,
            ReviewVerdict::SendBack,
            Some("Stops early".to_owned()),
            None,
            Vec::new(),
            Vec::new(),
        )
        .expect("send back");
}

fn listed_reviews(service: &Service, session: &SessionId) -> Vec<InboxPacket> {
    let (packets, _, _) = service
        .inbox(&project(), session, None, false)
        .expect("inbox");
    packets
        .into_iter()
        .filter(|packet| packet.kind == PacketKind::Review)
        .collect()
}

fn tick(scratch: &Scratch) -> (StewardReport, Work) {
    let at = scratch.now.add_seconds(30 * scratch.ticks.get());
    scratch.ticks.set(scratch.ticks.get() + 1);
    let before = work();
    let report = steward_tick_at(&scratch.service, at).expect("steward tick");
    (report, work().since(before))
}

fn attempts(scratch: &Scratch) -> RuntimeState {
    RuntimeState::load(scratch.service.local(), scratch.service.vault()).expect("runtime")
}

fn ask_and_answer(scratch: &Scratch, session: &SessionId, node: &NodePath) {
    let card: DecisionCard = serde_json::from_value(support::card()).expect("decision card");
    let asked = scratch
        .service
        .ask(&project(), session, node, card, Mode::Ask, None)
        .expect("ask");
    scratch
        .service
        .answer_decision(
            &project(),
            &asked.ask_id,
            &OptionId::parse("a").expect("option"),
            None,
            None,
            None,
        )
        .expect("human answer");
}

#[test]
fn an_answer_is_queued_for_the_asker_and_the_agent_doing_the_step_and_no_other() {
    let scratch = scratch();
    install_codex(&scratch, 0);
    let asker = register(&scratch, Harness::Codex, "thread-asker");
    let doing = register(&scratch, Harness::Codex, "thread-doing");
    register(&scratch, Harness::Codex, "thread-other");
    let service = &scratch.service;
    declare(service, &asker, &["core/a"]);
    start(service, &doing, &node("core/a"));
    ask_and_answer(&scratch, &asker, &node("core/a"));
    let (report, _) = tick(&scratch);
    assert_eq!(report.delivered, 2);
    let mut threads = runs(&scratch);
    threads.sort();
    assert_eq!(threads, ["thread-asker", "thread-doing"]);
    let (again, _) = tick(&scratch);
    assert_eq!(again.delivered, 0);
}

#[test]
fn an_answer_for_an_agent_without_a_queue_is_queued_for_nobody() {
    let scratch = scratch();
    install_codex(&scratch, 0);
    register(&scratch, Harness::Codex, "thread-idle");
    let asker = register(&scratch, Harness::Agy, "asker");
    let service = &scratch.service;
    declare(service, &asker, &["core/a"]);
    ask_and_answer(&scratch, &asker, &node("core/a"));
    assert_eq!(tick(&scratch).0.delivered, 0);
    assert!(agendar_core::runtime::steward::end_exited_session(service, &asker).expect("end"));
    assert_eq!(tick(&scratch).0.delivered, 0);
    assert!(runs(&scratch).is_empty());
}

#[test]
fn each_codex_thread_is_queued_the_verdicts_its_inbox_lists_and_no_other() {
    let scratch = scratch();
    install_codex(&scratch, 0);
    let first = register(&scratch, Harness::Codex, "thread-first");
    let second = register(&scratch, Harness::Codex, "thread-second");
    let idle = register(&scratch, Harness::Codex, "thread-idle");
    let pull = register(&scratch, Harness::Generic, "generic-1");
    let service = &scratch.service;
    declare(service, &first, &["core/a", "core/b", "core/c", "core/d"]);
    let delivered_a = deliver(service, &first, Harness::Codex, &node("core/a"));
    let delivered_b = deliver(service, &second, Harness::Codex, &node("core/b"));
    let delivered_c = deliver(service, &pull, Harness::Generic, &node("core/c"));
    start(service, &idle, &node("core/d"));

    let (quiet, _) = tick(&scratch);
    assert_eq!(quiet.delivered, 0, "nothing to queue before a verdict");
    assert!(runs(&scratch).is_empty());

    send_back(service, &node("core/a"), &delivered_a);
    send_back(service, &node("core/b"), &delivered_b);
    send_back(service, &node("core/c"), &delivered_c);
    let listed_first = listed_reviews(service, &first);
    let listed_second = listed_reviews(service, &second);
    assert_eq!((listed_first.len(), listed_second.len()), (1, 1));
    assert!(listed_reviews(service, &idle).is_empty());
    assert_eq!(
        listed_reviews(service, &pull).len(),
        1,
        "a pull session reads its verdict itself"
    );

    let (report, _) = tick(&scratch);
    assert_eq!(report.delivered, 2);
    let mut queued: Vec<(SessionId, Sha256, String)> = report
        .queued
        .iter()
        .map(|entry| {
            (
                entry.session.clone(),
                entry.packet.clone(),
                entry.thread_id.clone(),
            )
        })
        .collect();
    queued.sort();
    let mut expected = vec![
        (
            first.clone(),
            listed_first[0].id.clone(),
            "thread-first".to_owned(),
        ),
        (
            second.clone(),
            listed_second[0].id.clone(),
            "thread-second".to_owned(),
        ),
    ];
    expected.sort();
    assert_eq!(queued, expected);
    let mut threads = runs(&scratch);
    threads.sort();
    assert_eq!(threads, ["thread-first", "thread-second"]);
    let messages = fs::read_to_string(&scratch.messages).expect("messages");
    assert_eq!(messages.matches("\"kind\":\"review\"").count(), 2);
    assert_eq!(messages.matches("\"verdict\":\"send_back\"").count(), 2);

    let (again, _) = tick(&scratch);
    assert_eq!(again.delivered, 0);
    let (again, idle_work) = tick(&scratch);
    assert_eq!(again.delivered, 0);
    assert_eq!(runs(&scratch).len(), 2);
    assert_eq!(idle_work.vault_reads(), 0, "{idle_work:?}");
    let runtime = attempts(&scratch);
    for (session, packet) in [(&first, &listed_first[0]), (&second, &listed_second[0])] {
        let attempt = runtime
            .delivery_attempts
            .get(&format!("{}:{}", packet.id.as_str(), session.as_str()))
            .expect("persisted queue attempt");
        assert!(attempt.queued.is_some() && attempt.event.is_some());
    }
    assert!(
        runtime
            .delivery_attempts
            .values()
            .all(|attempt| attempt.session != idle && attempt.session != pull),
        "no delivery is claimed for a thread without a verdict or for a pull session"
    );
}

#[test]
fn an_answer_written_after_a_settled_pass_is_queued_on_the_next_tick() {
    let scratch = scratch();
    install_codex(&scratch, 0);
    let session = register(&scratch, Harness::Codex, "thread-answer");
    declare(&scratch.service, &session, &["core/a"]);
    start(&scratch.service, &session, &node("core/a"));
    tick(&scratch);
    let (_, idle) = tick(&scratch);
    assert_eq!(idle.vault_reads(), 0, "the pass is settled: {idle:?}");

    ask_and_answer(&scratch, &session, &node("core/a"));
    let (report, _) = tick(&scratch);
    assert_eq!(report.delivered, 1);
    assert_eq!(runs(&scratch), ["thread-answer"]);
    let (again, _) = tick(&scratch);
    assert_eq!(again.delivered, 0);
    let (_, idle) = tick(&scratch);
    assert_eq!(idle.vault_reads(), 0, "{idle:?}");
    assert_eq!(runs(&scratch).len(), 1, "queued once");
}

#[test]
fn a_codex_that_is_not_there_is_tried_again_on_every_tick() {
    let scratch = scratch();
    let session = register(&scratch, Harness::Codex, "thread-late");
    declare(&scratch.service, &session, &["core/a"]);
    start(&scratch.service, &session, &node("core/a"));
    ask_and_answer(&scratch, &session, &node("core/a"));

    for _ in 0..2 {
        let (report, done) = tick(&scratch);
        assert_eq!(report.delivered, 0);
        assert!(done.reductions >= 1, "the pass ran again: {done:?}");
    }
    assert!(attempts(&scratch).delivery_attempts.is_empty());

    install_codex(&scratch, 0);
    let (report, _) = tick(&scratch);
    assert_eq!(report.delivered, 1);
    assert_eq!(runs(&scratch), ["thread-late"]);
}

#[test]
fn an_unconfirmed_enqueue_is_recorded_and_never_tried_again() {
    let scratch = scratch();
    install_codex(&scratch, 1);
    let session = register(&scratch, Harness::Codex, "thread-unsure");
    declare(&scratch.service, &session, &["core/a"]);
    start(&scratch.service, &session, &node("core/a"));
    ask_and_answer(&scratch, &session, &node("core/a"));

    let (report, _) = tick(&scratch);
    assert_eq!(report.delivered, 0);
    assert_eq!(runs(&scratch).len(), 1);
    let runtime = attempts(&scratch);
    let attempt = runtime
        .delivery_attempts
        .values()
        .find(|attempt| attempt.session == session)
        .expect("the attempt is kept");
    assert_eq!(attempt.outcome, "uncertain");
    assert!(attempt.event.is_none() && attempt.queued.is_none());

    tick(&scratch);
    install_codex(&scratch, 0);
    let (report, _) = tick(&scratch);
    assert_eq!(report.delivered, 0);
    let (_, idle) = tick(&scratch);
    assert_eq!(idle.vault_reads(), 0, "{idle:?}");
    assert_eq!(runs(&scratch).len(), 1, "one request, ever");
}

fn set_rule(service: &Service, id: &str, text: &str, enabled: bool) {
    service
        .set_rule(
            &project(),
            RuleSet {
                rule_id: RuleId::parse(id).expect("rule id"),
                text: text.to_owned(),
                enabled,
            },
            Vec::new(),
        )
        .expect("set rule");
}

#[test]
fn inbox_lists_what_the_typed_queries_list_from_one_read_of_the_history() {
    let scratch = scratch();
    let session = register(&scratch, Harness::Generic, "generic-inbox");
    let service = &scratch.service;
    declare(service, &session, &["core/a", "core/b"]);
    let delivery = deliver(service, &session, Harness::Generic, &node("core/a"));
    send_back(service, &node("core/a"), &delivery);
    start(service, &session, &node("core/b"));
    ask_and_answer(&scratch, &session, &node("core/b"));
    set_rule(service, "zz-last", "Rule zz", true);
    set_rule(service, "aa-first", "Rule aa", true);
    set_rule(service, "mm-off", "Rule mm", false);
    set_rule(service, "aa-first", "Rule aa, revised", true);

    for cached in [false, true] {
        for filter in [None, Some(node("core/a"))] {
            let before = work();
            let (packets, rules, generation) = service
                .inbox(&project(), &session, filter.as_ref(), cached)
                .expect("inbox");
            let done = work().since(before);
            assert!(
                done.index_loads <= 1 && done.reductions <= 1,
                "cached {cached}: {done:?}"
            );

            let now = SystemClock.now();
            let fresh = service.refresh(now, cached).expect("refresh");
            assert_eq!(generation, fresh.generation);
            let inbox = Query::Inbox {
                project: project(),
                session: session.clone(),
                node: filter.clone(),
            };
            let QueryResult::Inbox { packets: queried } =
                query(&fresh.index, inbox, now).expect("inbox query")
            else {
                panic!("an inbox result");
            };
            assert_eq!(packets, queried);
            let mut kinds: Vec<PacketKind> = packets.iter().map(|packet| packet.kind).collect();
            kinds.sort_by_key(|kind| *kind == PacketKind::Review);
            match filter {
                None => assert_eq!(kinds, [PacketKind::Answer, PacketKind::Review]),
                Some(_) => assert_eq!(kinds, [PacketKind::Review]),
            }
            let listed = Query::Rules { project: project() };
            let QueryResult::Rules { rules: queried } =
                query(&fresh.index, listed, now).expect("rules query")
            else {
                panic!("a rules result");
            };
            assert_eq!(rules, queried);
            assert_eq!(rules, service.rules(&project(), cached).expect("rules"));
            let texts: Vec<&str> = rules.iter().map(|rule| rule.rule.text.as_str()).collect();
            assert_eq!(texts, ["Rule aa, revised", "Rule zz"]);
        }
    }

    let unknown = ProjectSlug::parse("nowhere").expect("slug");
    let now = SystemClock.now();
    let fresh = service.refresh(now, false).expect("refresh");
    let queried = query(
        &fresh.index,
        Query::Rules {
            project: unknown.clone(),
        },
        now,
    )
    .expect_err("no such project");
    let listed = service.rules(&unknown, false).expect_err("no such project");
    assert_eq!(
        (listed.code(), listed.to_string(), listed.detail()),
        (queried.code(), queried.to_string(), queried.detail())
    );
}
