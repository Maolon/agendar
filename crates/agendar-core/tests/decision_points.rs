use agendar_core::model::*;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};
use serde_json::json;
fn register(
    service: &Service,
    project: &ProjectSlug,
    name: &str,
    root: &std::path::Path,
) -> SessionId {
    let pid = std::process::id();
    let process_start =
        agendar_core::runtime::sessions::process_identity(pid).expect("process identity");
    register_session(
        service,
        SessionRegistration {
            project: project.clone(),
            harness: Harness::Generic,
            harness_session_id: name.to_owned(),
            pid,
            process_start,
            repo_root: root.to_path_buf(),
            terminal_id: None,
        },
    )
    .expect("register")
}

#[test]
fn choice_holds_only_its_dependency_branch_and_requires_fresh_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let (svc, _) = Service::init(&root.path().join("vault"), &root.path().join("data")).unwrap();
    let project = ProjectSlug::parse("demo").unwrap();
    let session = register(&svc, &project, "owner", root.path());
    let other = register(&svc, &project, "other", root.path());
    let node = |s: &str| NodePath::parse(s).unwrap();
    for (name, deps) in [
        ("a", vec![]),
        ("child", vec!["a"]),
        ("grandchild", vec!["child"]),
        ("b", vec![]),
    ] {
        svc.declare_feature(
            &project,
            &session,
            node(name),
            serde_json::from_value(
                json!({"title":name,"slice":"test","demo_kind":"cli_transcript","depends_on":deps}),
            )
            .unwrap(),
            None,
        )
        .unwrap();
    }
    let start = |name: &str| {
        svc.progress_started(
            &project,
            &session,
            &node(name),
            EtaRange {
                min_s: Seconds::new(60).unwrap(),
                max_s: Seconds::new(600).unwrap(),
            },
            None,
            None,
        )
    };
    let attempt = EventId::parse(start("a").unwrap()["attempt"].as_str().unwrap()).unwrap();
    let state = || svc.export_state(SystemClock.now()).unwrap().projects[&project].clone();
    let report = |costly| PointUpdate::Report {
        report: ChoiceReport {
            choice: if costly {
                "Change the storage layout"
            } else {
                "Use blue"
            }
            .into(),
            reason: "Consistency".into(),
            consequence: "Visible in search".into(),
            next: "Write tests".into(),
            alternative: None,
            user_visible: true,
            scope_change: false,
            costly,
        },
    };
    let write = |update| svc.report_point(&project, &session, &node("a"), &attempt, update, None);
    let read = |value: serde_json::Value| {
        serde_json::from_value::<PointState>(value["point"].clone()).unwrap()
    };
    let small = read(write(report(false)).unwrap());
    assert!(!small.held);
    assert_eq!(state().features[&node("a")].gate, Gate::Open);
    assert!(
        !state().features[&node("grandchild")]
            .waits_on
            .contains(&GraphNodeId::feature(&node("a")))
    );
    let checkpoint = || {
        svc.report_point(
            &project,
            &session,
            &node("a"),
            &attempt,
            report(true),
            Some("storage"),
        )
    };
    let point = read(checkpoint().unwrap());
    assert_eq!(read(checkpoint().unwrap()), point);
    let id = &point.id;
    assert!(point.held);
    assert!(state().features[&node("a")].eta.as_ref().unwrap().paused);
    assert!(!agendar_core::reduce::motion::is_moving(
        &state().features[&node("a")]
    ));
    assert!(agendar_core::reduce::attention::runnable_for(
        &session,
        &node("b"),
        &state()
    ));
    assert_eq!(state().features[&node("a")].gate, Gate::AwaitingDecision);
    assert!(
        state().features[&node("grandchild")]
            .waits_on
            .contains(&GraphNodeId::feature(&node("a")))
    );
    assert!(start("child").is_err());
    assert!(
        svc.progress_finished(
            &project,
            &session,
            &node("a"),
            Some(&attempt),
            WorkStatus::Done,
            vec![],
            None,
            None
        )
        .is_err()
    );
    let independent = start("b").expect("independent work continues");
    let b = EventId::parse(independent["attempt"].as_str().unwrap()).unwrap();
    svc.progress_finished(
        &project,
        &session,
        &node("b"),
        Some(&b),
        WorkStatus::Done,
        vec![],
        None,
        None,
    )
    .expect("independent step can also finish");
    assert_eq!(state().features[&node("b")].progress, Progress::Done);
    assert_eq!(state().features[&node("a")].gate, Gate::AwaitingDecision);
    assert!(
        svc.decision_points(&project, &other, None)
            .unwrap()
            .is_empty()
    );
    assert!(
        svc.request_point(&project, id, id, &other, PointCommand::Resume)
            .is_err()
    );
    let request = |rev, action| svc.request_point(&project, id, rev, &session, action);
    let rev = request(id, PointCommand::Resume).unwrap();
    assert!(request(id, PointCommand::Resume).is_err());
    assert!(state().points[id].held);
    let result = |revision: &EventId, outcome| PointUpdate::Result {
        id: id.clone(),
        revision: revision.clone(),
        outcome,
        detail: "Safe checkpoint, no unrelated edits.".into(),
    };
    assert!(write(result(id, PointOutcome::Resumed)).is_err());
    assert!(
        svc.report_point(
            &project,
            &other,
            &node("a"),
            &attempt,
            result(&rev, PointOutcome::Resumed),
            None
        )
        .is_err()
    );
    let resumed = read(write(result(&rev, PointOutcome::Resumed)).unwrap());
    assert!(!resumed.held);
    assert!(!state().features[&node("a")].eta.as_ref().unwrap().paused);
    let rev = request(&resumed.revision, PointCommand::Abort).unwrap();
    assert!(write(result(&rev, PointOutcome::Reverted)).is_err());
    let late = read(write(result(&rev, PointOutcome::Changed)).unwrap());
    assert!(late.held && late.applied);
    assert!(request(&late.revision, PointCommand::Abort).is_err());
    let rev = request(&late.revision, PointCommand::Revert).unwrap();
    let restored = read(write(result(&rev, PointOutcome::Reverted)).unwrap());
    assert!(restored.closed() && !restored.held);
    assert_eq!(state().features[&node("a")].gate, Gate::Open);
    assert!(state().needs_you.is_empty());
    assert!(request(&restored.revision, PointCommand::Revert).is_err());
}
