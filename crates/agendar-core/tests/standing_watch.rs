use std::collections::BTreeMap;

use agendar_core::index::decode::{DECODER_VERSION, OlderReader, simulate_older_reader};
use agendar_core::model::{
    Agent, DemoKind, EtaRange, Event, EventId, EventPayload, FeatureKind, Harness, HostId, Lease,
    LostReason, NodePath, PlanFeature, Progress, ProjectDeclared, ProjectSlug, Refs, Seconds,
    SessionId, SessionLost, UtcTime, Variance, WorkProgress, WorkStatus, WriterId, WriterRole,
};
use agendar_core::owed::owed;
use agendar_core::reduce::{ReduceContext, motion, reduce, reduce_with_report, stats};
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};
use serde_json::json;

fn slug() -> ProjectSlug {
    ProjectSlug::parse("watch-demo").expect("slug")
}

fn node(path: &str) -> NodePath {
    NodePath::parse(path).expect("node")
}

fn utc(value: &str) -> UtcTime {
    UtcTime::parse(value).expect("utc")
}

fn eta(min_s: u32, max_s: u32) -> EtaRange {
    EtaRange {
        min_s: Seconds::new(min_s).expect("min"),
        max_s: Seconds::new(max_s).expect("max"),
    }
}

fn id(n: u32) -> EventId {
    EventId::parse(&format!("{n:026}")).expect("event id")
}

fn session(n: u32) -> SessionId {
    SessionId::parse(&format!("{n:026}")).expect("session id")
}

fn host() -> HostId {
    HostId::parse("h-00000000000000000000000001").expect("host")
}

fn agent_writer(sess: &SessionId) -> WriterId {
    WriterId::new(host(), WriterRole::Agent(sess.clone()))
}

fn steward_writer() -> WriterId {
    WriterId::new(host(), WriterRole::Steward)
}

fn event(n: u32, seq: u64, writer: WriterId, ts: &str, refs: Refs, payload: EventPayload) -> Event {
    Event {
        v: 1,
        id: id(n),
        seq,
        writer,
        ts: utc(ts),
        project: slug(),
        refs,
        payload,
    }
}

fn agent(sess: &SessionId) -> Agent {
    Agent {
        session: sess.clone(),
        harness: Harness::ClaudeCode,
    }
}

fn declare_project_event(n: u32, seq: u64, sess: &SessionId, ts: &str) -> Event {
    event(
        n,
        seq,
        agent_writer(sess),
        ts,
        Refs::default(),
        EventPayload::ProjectDeclared(ProjectDeclared {
            agent: Some(agent(sess)),
            title: Some("Watch Demo".to_owned()),
            brief: Some("Testing standing watch tasks".to_owned()),
            goal: Some("Keep long watches quiet and honest".to_owned()),
            glyph: Some("radar".to_owned()),
            archived: None,
            icon: None,
        }),
    )
}

#[test]
fn standing_watch_stays_healthy_quiet_and_never_trips_eta_or_demo_gap() {
    let s1 = session(101);
    let w1 = agent_writer(&s1);
    let watch_node = node("ops/watch-hayri");

    let events = vec![
        declare_project_event(1, 1, &s1, "2026-12-01T10:00:00.000Z"),
        event(
            2,
            2,
            w1.clone(),
            "2026-12-01T10:00:01.000Z",
            Refs {
                node: Some(watch_node.clone()),
                ..Refs::default()
            },
            EventPayload::PlanFeature(PlanFeature {
                agent: Some(agent(&s1)),
                title: Some("Watch VIZ-W27 for Hayri's reply".to_owned()),
                kind: Some(FeatureKind::Watch),
                watch_for: Some("Hayri's reply on VIZ-W27".to_owned()),
                ..PlanFeature::default()
            }),
        ),
        event(
            3,
            3,
            w1.clone(),
            "2026-12-01T10:00:02.000Z",
            Refs {
                node: Some(watch_node.clone()),
                ..Refs::default()
            },
            EventPayload::WorkProgress(WorkProgress {
                agent: agent(&s1),
                status: WorkStatus::Started,
                eta: None,
                evidence: Vec::new(),
                note: Some("armed".to_owned()),
            }),
        ),
        event(
            4,
            4,
            w1.clone(),
            "2026-12-01T10:10:00.000Z",
            Refs {
                node: Some(node("core/fix")),
                ..Refs::default()
            },
            EventPayload::PlanFeature(PlanFeature {
                agent: Some(agent(&s1)),
                title: Some("Small bounded fix".to_owned()),
                slice: Some("core".to_owned()),
                demo_kind: Some(DemoKind::CliTranscript),
                ..PlanFeature::default()
            }),
        ),
        event(
            5,
            5,
            w1.clone(),
            "2026-12-01T10:10:05.000Z",
            Refs {
                node: Some(node("core/fix")),
                ..Refs::default()
            },
            EventPayload::WorkProgress(WorkProgress {
                agent: agent(&s1),
                status: WorkStatus::Started,
                eta: Some(eta(600, 1200)),
                evidence: Vec::new(),
                note: None,
            }),
        ),
        event(
            6,
            6,
            w1.clone(),
            "2026-12-01T10:25:00.000Z",
            Refs {
                node: Some(node("core/fix")),
                attempt: Some(id(5)),
                ..Refs::default()
            },
            EventPayload::WorkProgress(WorkProgress {
                agent: agent(&s1),
                status: WorkStatus::Done,
                eta: None,
                evidence: Vec::new(),
                note: None,
            }),
        ),
    ];

    let later = utc("2026-12-01T22:00:00.000Z");
    let state = reduce(&events, &ReduceContext { as_of: later });
    let project = &state.projects[&slug()];
    let watch = &project.features[&watch_node];

    assert_eq!(watch.kind, FeatureKind::Watch);
    assert!(watch.complete, "watch needs only title to be complete");
    assert_eq!(watch.progress, Progress::Doing);
    assert_eq!(watch.eta, None, "watch never carries a fake ETA");
    assert_eq!(watch.watch_for.as_deref(), Some("Hayri's reply on VIZ-W27"));
    assert_eq!(watch.watching_since, Some(utc("2026-12-01T10:00:02.000Z")));
    assert_eq!(
        watch.claim.as_ref().map(|c| c.state),
        Some(Lease::Held),
        "quiet standing watch stays held even after 12h and session work elsewhere"
    );
    assert!(!watch.dormant);
    assert!(motion::is_watching(watch));
    assert!(!motion::is_moving(watch));

    assert_eq!(project.summary.watching_count, 1);
    assert_eq!(project.summary.stopped_steps, 0);
    assert_eq!(project.summary.variance, Variance::Quiet);
    assert_eq!(
        project.summary.budget.demo_gap_s, 0,
        "watch must never trip the 4h demo-gap budget"
    );
    assert!(!project.summary.budget.blocked);

    let bounded_json = serde_json::to_value(&project.features[&node("core/fix")]).expect("json");
    assert!(bounded_json.get("kind").is_none());
    assert!(bounded_json.get("watch_for").is_none());
    assert!(bounded_json.get("heartbeat_s").is_none());
    assert!(bounded_json.get("watching_since").is_none());

    let owed_state = owed(project, &events, &s1, later, &BTreeMap::new());
    assert!(owed_state.yours.is_empty());
    assert_eq!(owed_state.watching.len(), 1);
    assert_eq!(owed_state.watching[0].node, watch_node);
    assert!(
        owed_state.is_zero(),
        "healthy watch must not create settle debt"
    );
}

#[test]
fn watch_alerts_on_missed_explicit_heartbeat_or_lost_session() {
    let s1 = session(101);
    let w1 = agent_writer(&s1);
    let watch_node = node("ops/watch-poll");

    let base_events = vec![
        declare_project_event(1, 1, &s1, "2026-12-01T10:00:00.000Z"),
        event(
            2,
            2,
            w1.clone(),
            "2026-12-01T10:00:01.000Z",
            Refs {
                node: Some(watch_node.clone()),
                ..Refs::default()
            },
            EventPayload::PlanFeature(PlanFeature {
                agent: Some(agent(&s1)),
                title: Some("Poll CI queue".to_owned()),
                kind: Some(FeatureKind::Watch),
                watch_for: Some("CI build finishes".to_owned()),
                heartbeat_s: Some(1800),
                ..PlanFeature::default()
            }),
        ),
        event(
            3,
            3,
            w1.clone(),
            "2026-12-01T10:00:02.000Z",
            Refs {
                node: Some(watch_node.clone()),
                ..Refs::default()
            },
            EventPayload::WorkProgress(WorkProgress {
                agent: agent(&s1),
                status: WorkStatus::Started,
                eta: None,
                evidence: Vec::new(),
                note: None,
            }),
        ),
    ];

    let at_55m = reduce(
        &base_events,
        &ReduceContext {
            as_of: utc("2026-12-01T10:55:00.000Z"),
        },
    );
    let p55 = &at_55m.projects[&slug()];
    assert_eq!(
        p55.features[&watch_node].claim.as_ref().map(|c| c.state),
        Some(Lease::Held)
    );
    assert_eq!(p55.summary.watching_count, 1);
    assert_eq!(p55.summary.stopped_steps, 0);

    let at_61m = reduce(
        &base_events,
        &ReduceContext {
            as_of: utc("2026-12-01T11:01:00.000Z"),
        },
    );
    let p61 = &at_61m.projects[&slug()];
    assert_eq!(
        p61.features[&watch_node].claim.as_ref().map(|c| c.state),
        Some(Lease::Free)
    );
    assert_eq!(p61.summary.watching_count, 0);
    assert_eq!(p61.summary.stopped_steps, 1);
    assert_eq!(p61.summary.variance, Variance::Stopped);

    let s2 = session(102);
    let mut with_s2 = base_events.clone();
    with_s2.push(event(
        4,
        1,
        agent_writer(&s2),
        "2026-12-01T11:00:30.000Z",
        Refs {
            node: Some(node("ops/other")),
            ..Refs::default()
        },
        EventPayload::PlanFeature(PlanFeature {
            agent: Some(agent(&s2)),
            title: Some("Other".to_owned()),
            slice: Some("ops".to_owned()),
            demo_kind: Some(DemoKind::CliTranscript),
            ..PlanFeature::default()
        }),
    ));
    let at_61m_s2 = reduce(
        &with_s2,
        &ReduceContext {
            as_of: utc("2026-12-01T11:01:00.000Z"),
        },
    );
    let take_owed = owed(
        &at_61m_s2.projects[&slug()],
        &with_s2,
        &s2,
        utc("2026-12-01T11:01:00.000Z"),
        &BTreeMap::new(),
    );
    let watch_take = take_owed
        .take
        .iter()
        .find(|t| t.node == watch_node)
        .expect("freed watch offered in take");
    assert!(
        !watch_take.say.contains("--eta"),
        "adopt command for watch must not ask for --eta: {}",
        watch_take.say
    );

    let mut lost_events = base_events;
    lost_events.push(event(
        5,
        1,
        steward_writer(),
        "2026-12-01T10:05:00.000Z",
        Refs::default(),
        EventPayload::SessionLost(SessionLost {
            session: s1.clone(),
            process_start: 1,
            reason: LostReason::Exited,
            exit_code: Some(1),
        }),
    ));
    let after_loss = reduce(
        &lost_events,
        &ReduceContext {
            as_of: utc("2026-12-01T10:06:00.000Z"),
        },
    );
    let pl = &after_loss.projects[&slug()];
    assert_eq!(
        pl.features[&watch_node].claim.as_ref().map(|c| c.state),
        Some(Lease::Free)
    );
    assert_eq!(pl.summary.watching_count, 0);
    assert_eq!(pl.summary.stopped_steps, 1);
}

#[test]
fn watch_tasks_are_excluded_from_forecast_calibration_and_stats() {
    let s1 = session(201);
    let w1 = agent_writer(&s1);
    let mut events = vec![declare_project_event(1, 1, &s1, "2026-12-01T08:00:00.000Z")];
    let mut eid = 2_u32;
    let mut seq = 2_u64;

    for i in 0..5 {
        let n = node(&format!("core/step-{i}"));
        let h = 8 + i;
        events.push(event(
            eid,
            seq,
            w1.clone(),
            &format!("2026-12-01T{h:02}:00:00.000Z"),
            Refs {
                node: Some(n.clone()),
                ..Refs::default()
            },
            EventPayload::PlanFeature(PlanFeature {
                agent: Some(agent(&s1)),
                title: Some(format!("Step {i}")),
                slice: Some("core".to_owned()),
                demo_kind: Some(DemoKind::CliTranscript),
                ..PlanFeature::default()
            }),
        ));
        eid += 1;
        seq += 1;
        let start_id = id(eid);
        events.push(event(
            eid,
            seq,
            w1.clone(),
            &format!("2026-12-01T{h:02}:00:05.000Z"),
            Refs {
                node: Some(n.clone()),
                ..Refs::default()
            },
            EventPayload::WorkProgress(WorkProgress {
                agent: agent(&s1),
                status: WorkStatus::Started,
                eta: Some(eta(600, 600)),
                evidence: Vec::new(),
                note: None,
            }),
        ));
        eid += 1;
        seq += 1;
        events.push(event(
            eid,
            seq,
            w1.clone(),
            &format!("2026-12-01T{h:02}:10:05.000Z"),
            Refs {
                node: Some(n),
                attempt: Some(start_id),
                ..Refs::default()
            },
            EventPayload::WorkProgress(WorkProgress {
                agent: agent(&s1),
                status: WorkStatus::Done,
                eta: None,
                evidence: Vec::new(),
                note: None,
            }),
        ));
        eid += 1;
        seq += 1;
    }

    let done_watch = node("ops/watch-done");
    events.push(event(
        eid,
        seq,
        w1.clone(),
        "2026-12-01T08:00:10.000Z",
        Refs {
            node: Some(done_watch.clone()),
            ..Refs::default()
        },
        EventPayload::PlanFeature(PlanFeature {
            agent: Some(agent(&s1)),
            title: Some("Completed watch".to_owned()),
            kind: Some(FeatureKind::Watch),
            watch_for: Some("webhook arrives".to_owned()),
            ..PlanFeature::default()
        }),
    ));
    eid += 1;
    seq += 1;
    let done_watch_start = id(eid);
    events.push(event(
        eid,
        seq,
        w1.clone(),
        "2026-12-01T08:00:15.000Z",
        Refs {
            node: Some(done_watch.clone()),
            ..Refs::default()
        },
        EventPayload::WorkProgress(WorkProgress {
            agent: agent(&s1),
            status: WorkStatus::Started,
            eta: None,
            evidence: Vec::new(),
            note: None,
        }),
    ));
    eid += 1;
    seq += 1;
    events.push(event(
        eid,
        seq,
        w1.clone(),
        "2026-12-01T14:00:15.000Z",
        Refs {
            node: Some(done_watch),
            attempt: Some(done_watch_start),
            ..Refs::default()
        },
        EventPayload::WorkProgress(WorkProgress {
            agent: agent(&s1),
            status: WorkStatus::Done,
            eta: None,
            evidence: Vec::new(),
            note: Some("webhook received".to_owned()),
        }),
    ));
    eid += 1;
    seq += 1;

    let open_watch = node("ops/watch-open");
    events.push(event(
        eid,
        seq,
        w1.clone(),
        "2026-12-01T14:05:00.000Z",
        Refs {
            node: Some(open_watch.clone()),
            ..Refs::default()
        },
        EventPayload::PlanFeature(PlanFeature {
            agent: Some(agent(&s1)),
            title: Some("Open standing watch".to_owned()),
            kind: Some(FeatureKind::Watch),
            watch_for: Some("reply on ticket".to_owned()),
            ..PlanFeature::default()
        }),
    ));
    eid += 1;
    seq += 1;
    events.push(event(
        eid,
        seq,
        w1,
        "2026-12-01T14:05:05.000Z",
        Refs {
            node: Some(open_watch),
            ..Refs::default()
        },
        EventPayload::WorkProgress(WorkProgress {
            agent: agent(&s1),
            status: WorkStatus::Started,
            eta: None,
            evidence: Vec::new(),
            note: None,
        }),
    ));

    let now = utc("2026-12-01T18:00:00.000Z");
    let (state, report) = reduce_with_report(&events, &ReduceContext { as_of: now });
    let project = &state.projects[&slug()];
    let cal = &report.calibration[&slug()];

    assert_eq!(cal.finished_features, 5);
    assert_eq!(cal.samples.len(), 5);
    assert_eq!(cal.ratio_for(Harness::ClaudeCode), Some(1000));

    let project_stats = stats::build(project, &events, now);
    assert_eq!(project_stats.timed_steps, 5);
    assert_eq!(project_stats.finished_24h, 5);
    assert_eq!(project_stats.median_step_ms, Some(600_000));
    assert_eq!(project_stats.agents_running, 0);
    assert!(
        project_stats.forecast.is_none(),
        "open standing watch alone must not produce a project-done forecast"
    );
}

#[test]
fn service_enforces_eta_on_bounded_tasks_and_allows_omitting_eta_on_watch_and_redecodes_w10() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let data = temp.path().join("data");
    let (service, _) = Service::init(&vault, &data).expect("init");
    let pid = std::process::id();
    let process_start =
        agendar_core::runtime::sessions::process_identity(pid).expect("process identity");
    let sess = register_session(
        &service,
        SessionRegistration {
            project: slug(),
            harness: Harness::ClaudeCode,
            pid,
            process_start,
            repo_root: temp.path().to_path_buf(),
            harness_session_id: "watch-test-session".to_owned(),
            terminal_id: None,
        },
    )
    .expect("register");
    service
        .declare_project(
            &slug(),
            &sess,
            ProjectDeclared {
                agent: None,
                title: Some("Watch Demo".to_owned()),
                brief: Some("Brief".to_owned()),
                goal: Some("Goal".to_owned()),
                glyph: Some("radar".to_owned()),
                archived: None,
                icon: None,
            },
            None,
        )
        .expect("declare project");

    service
        .declare_feature(
            &slug(),
            &sess,
            node("core/bounded"),
            PlanFeature {
                title: Some("Bounded task".to_owned()),
                slice: Some("core".to_owned()),
                demo_kind: Some(DemoKind::CliTranscript),
                ..PlanFeature::default()
            },
            None,
        )
        .expect("declare bounded");
    let missing_eta = service
        .progress_started(&slug(), &sess, &node("core/bounded"), None, None, None)
        .expect_err("bounded task must reject missing ETA");
    assert_eq!(missing_eta.detail(), Some("started_requires_eta"));

    service
        .declare_feature(
            &slug(),
            &sess,
            node("ops/watch-1"),
            PlanFeature {
                kind: Some(FeatureKind::Watch),
                watch_for: Some("Hayri's reply on VIZ-W27".to_owned()),
                heartbeat_s: Some(1800),
                ..PlanFeature::default()
            },
            None,
        )
        .expect("declare watch");
    service
        .progress_started(
            &slug(),
            &sess,
            &node("ops/watch-1"),
            None,
            Some("armed".to_owned()),
            None,
        )
        .expect("start watch without ETA");

    let state = service.export_state(SystemClock.now()).expect("export");
    let watch = &state.projects[&slug()].features[&node("ops/watch-1")];
    assert_eq!(watch.title, "Hayri's reply on VIZ-W27");
    assert_eq!(watch.kind, FeatureKind::Watch);
    assert_eq!(watch.progress, Progress::Doing);
    assert!(watch.eta.is_none());
    assert!(watch.watching_since.is_some());

    let board = service
        .board(
            &slug(),
            Some(&sess),
            false,
            &agendar_core::board::BoardView::Open,
        )
        .expect("board");
    let watch_entry = board["features"]
        .as_array()
        .expect("features")
        .iter()
        .find(|f| f["node"] == json!("ops/watch-1"))
        .expect("watch on board");
    assert_eq!(watch_entry["kind"], json!("watch"));
    assert_eq!(watch_entry["watch_for"], json!("Hayri's reply on VIZ-W27"));
    assert_eq!(watch_entry["heartbeat_s"], json!(1800));

    assert!(
        DECODER_VERSION
            .rsplit_once("+w")
            .and_then(|(_, revision)| revision.parse::<u32>().ok())
            .is_some_and(|revision| revision >= 10)
    );
    let data2 = temp.path().join("data-upgrade");
    let (upgraded_service, _) = Service::init(&vault, &data2).expect("init 2");
    let now = SystemClock.now();
    {
        let _old = simulate_older_reader(OlderReader {
            version: "0.2.0+w9".to_owned(),
            unknown_kinds: Vec::new(),
            rejected_kinds: Vec::new(),
            unknown_artifact_kinds: Vec::new(),
            unknown_body_fields: vec![
                ("plan.feature".to_owned(), "kind".to_owned()),
                ("plan.feature".to_owned(), "watch_for".to_owned()),
                ("plan.feature".to_owned(), "heartbeat_s".to_owned()),
            ],
        });
        upgraded_service.refresh(now, false).expect("old refresh");
    }
    let after = upgraded_service
        .refresh(now, false)
        .expect("upgraded refresh");
    assert_eq!(
        after.state.projects[&slug()].features[&node("ops/watch-1")].kind,
        FeatureKind::Watch
    );
}
