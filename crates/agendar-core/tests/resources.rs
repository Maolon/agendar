use agendar_core::model::*;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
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
fn scoped_grant_replay_and_revision() {
    let root = tempfile::tempdir().unwrap();
    let (svc, _) = Service::init(&root.path().join("vault"), &root.path().join("data")).unwrap();
    let p = ProjectSlug::parse("demo").unwrap();
    let s = register(&svc, &p, "worker", root.path());
    let other = register(&svc, &p, "other", root.path());
    let change = |base: Option<EventId>, action| ResourceChange {
        meter: "gpu-cu".into(),
        base,
        reason: "training".into(),
        action,
    };
    let declare = change(
        None,
        ResourceAction::Declare {
            label: "GPU".into(),
            unit: "CU".into(),
            window: Window::Lifetime,
            access: "CLI".into(),
            capability: "train".into(),
        },
    );
    svc.report_resource(&p, &s, declare.clone(), Some("declare"))
        .unwrap();
    svc.report_resource(&p, &s, declare, Some("declare"))
        .unwrap();
    let rev = || {
        Some(
            svc.resources(&p, &s, false).unwrap()["gpu-cu"]
                .revision
                .clone(),
        )
    };
    let grant = change(
        rev(),
        ResourceAction::Grant {
            mode: Control::Adaptive,
            limit: 40000,
            session: Some(s.clone()),
        },
    );
    assert!(svc.report_resource(&p, &s, grant.clone(), None).is_err());
    svc.adjust_resource(&p, grant).unwrap();
    let plan = |planned| change(rev(), ResourceAction::Allocate { planned });
    svc.adjust_resource(&p, plan(25000)).unwrap();
    let adaptive = plan(35000);
    assert!(
        svc.report_resource(&p, &other, adaptive.clone(), None)
            .is_err()
    );
    svc.report_resource(&p, &s, adaptive.clone(), Some("adjust"))
        .unwrap();
    svc.report_resource(&p, &s, adaptive.clone(), Some("adjust"))
        .unwrap();
    assert!(svc.report_resource(&p, &s, adaptive, None).is_err());
    assert!(svc.report_resource(&p, &s, plan(41000), None).is_err());
    assert!(svc.resources(&p, &other, false).unwrap().is_empty());
    {
        use agendar_core::index::decode::{OlderReader, simulate_older_reader};
        use agendar_core::vault::{Clock, SystemClock};
        let _old = simulate_older_reader(OlderReader {
            version: "0.2.0+w13".into(),
            unknown_kinds: vec!["resource.changed".into()],
            rejected_kinds: vec![],
            unknown_artifact_kinds: vec![],
            unknown_body_fields: vec![],
        });
        svc.refresh(SystemClock.now(), false).unwrap();
    }
    let rows = svc.resources(&p, &s, false).unwrap();
    assert_eq!(rows["gpu-cu"].planned, Some(35000));
    assert_eq!(rows["gpu-cu"].history.len(), 4);
}

#[test]
fn independent_periods_and_concurrent_writers() {
    use agendar_core::reduce::{ReduceContext, reduce};
    use agendar_core::vault::{Clock, IdSource, SystemClock, UlidIdSource};
    let root = tempfile::tempdir().unwrap();
    let (svc, _) = Service::init(&root.path().join("vault"), &root.path().join("data")).unwrap();
    let p = ProjectSlug::parse("demo").unwrap();
    let s = register(&svc, &p, "worker", root.path());
    let now = SystemClock.now();
    for (meter, window, start, end, roll) in [
        ("week", Window::Week, 80000, 77500, false),
        ("short", Window::FiveHours, 2000, 99000, true),
    ] {
        let write = |action| {
            let base = svc
                .resources(&p, &s, false)
                .unwrap()
                .get(meter)
                .map(|r| r.revision.clone());
            svc.report_resource(
                &p,
                &s,
                ResourceChange {
                    meter: meter.into(),
                    base,
                    reason: "report".into(),
                    action,
                },
                None,
            )
        };
        write(ResourceAction::Declare {
            label: "Subscription".into(),
            unit: "%".into(),
            access: "CLI".into(),
            capability: "review".into(),
            window,
        })
        .unwrap();
        let observe = |remaining, offset, reset| ResourceAction::Observe {
            remaining,
            source: "provider".into(),
            confidence: ReadingConfidence::Measured,
            at: now.add_millis(offset),
            reset: Some(now.add_millis(reset)),
        };
        write(observe(start, -2000, if roll { -1000 } else { 60000 })).unwrap();
        assert!(write(observe(100001, -100, 60000)).is_err());
        write(observe(end, -100, 60000)).unwrap();
        let rows = svc.resources(&p, &s, false).unwrap();
        assert_eq!(
            rows[meter].observation.as_ref().unwrap().unassigned_delta,
            (!roll).then_some(2500)
        );
    }
    let mut events = svc.refresh(SystemClock.now(), false).unwrap().events;
    let mut sibling = events
        .iter()
        .filter(|e| matches!(e.payload, EventPayload::Resource(_)))
        .max_by_key(|e| e.seq)
        .unwrap()
        .clone();
    sibling.id = UlidIdSource.next_event_id();
    sibling.writer = WriterId::new(
        HostId::parse("h-00000000000000000000000001").unwrap(),
        WriterRole::Operator,
    );
    sibling.seq = 1;
    if let EventPayload::Resource(ref mut body) = sibling.payload {
        body.agent = None;
    }
    events.push(sibling);
    let ctx = ReduceContext {
        as_of: SystemClock.now(),
    };
    let state = reduce(&events, &ctx);
    events.reverse();
    assert_eq!(
        state.projects[&p].resources,
        reduce(&events, &ctx).projects[&p].resources
    );
    assert_eq!(state.projects[&p].resources["short"].conflicts.len(), 1);
}

fn declare(label: &str, unit: &str, window: Window) -> ResourceAction {
    ResourceAction::Declare {
        label: label.into(),
        unit: unit.into(),
        window,
        access: "CLI".into(),
        capability: "review".into(),
    }
}

fn refused<T: std::fmt::Debug>(
    result: agendar_core::error::Result<T>,
) -> (Option<String>, Option<String>) {
    let error = result.expect_err("refused");
    (
        error.detail().map(str::to_owned),
        error.field().map(str::to_owned),
    )
}

struct Meter {
    _root: tempfile::TempDir,
    svc: Service,
    p: ProjectSlug,
    s: SessionId,
    other: SessionId,
}

impl Meter {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (svc, _) =
            Service::init(&root.path().join("vault"), &root.path().join("data")).unwrap();
        let p = ProjectSlug::parse("demo").unwrap();
        let s = register(&svc, &p, "worker", root.path());
        let other = register(&svc, &p, "other", root.path());
        Self {
            _root: root,
            svc,
            p,
            s,
            other,
        }
    }
    fn row(&self) -> Resource {
        use agendar_core::vault::{Clock, SystemClock};
        self.svc
            .refresh(SystemClock.now(), false)
            .unwrap()
            .state
            .projects[&self.p]
            .resources["m"]
            .clone()
    }
    fn change(
        &self,
        base: Option<EventId>,
        reason: &str,
        action: ResourceAction,
    ) -> ResourceChange {
        ResourceChange {
            meter: "m".into(),
            base,
            reason: reason.into(),
            action,
        }
    }
    fn next(&self, action: ResourceAction) -> ResourceChange {
        self.change(Some(self.row().revision), "修正登记错误，见说明。", action)
    }
    fn agent(&self, change: ResourceChange) -> agendar_core::error::Result<serde_json::Value> {
        self.svc.report_resource(&self.p, &self.s, change, None)
    }
    fn owner(&self, change: ResourceChange) -> agendar_core::error::Result<serde_json::Value> {
        self.svc.adjust_resource(&self.p, change)
    }
}

#[test]
fn an_agent_edits_and_removes_its_meter_until_the_owner_decides() {
    let m = Meter::new();
    m.agent(m.change(
        None,
        "report",
        declare("Claude", "percent", Window::FiveHours),
    ))
    .unwrap();
    let again = m.change(None, "report", declare("Claude", "percent", Window::Week));
    assert_eq!(
        refused(m.agent(again)),
        (Some("resource_base".into()), Some("/change/base".into()))
    );
    m.agent(m.next(declare("Z.ai · Pro", "%", Window::Week)))
        .unwrap();
    let row = m.row();
    assert_eq!(
        (row.label.as_str(), row.unit.as_str(), row.window),
        ("Z.ai · Pro", "%", Window::Week)
    );
    let foreign = m
        .svc
        .report_resource(&m.p, &m.other, m.next(ResourceAction::Remove {}), None);
    assert_eq!(refused(foreign).0.as_deref(), Some("resource_not_assigned"));

    m.agent(m.next(ResourceAction::Remove {})).unwrap();
    assert!(m.row().removed);
    assert_eq!(m.row().history.len(), 3);
    assert!(m.svc.resources(&m.p, &m.s, false).unwrap().is_empty());
    assert_eq!(
        refused(m.agent(m.next(ResourceAction::Release {})))
            .0
            .as_deref(),
        Some("resource_removed")
    );
    m.agent(m.next(declare("Z.ai", "%", Window::Lifetime)))
        .unwrap();
    assert!(!m.row().removed);

    m.owner(m.next(ResourceAction::Grant {
        mode: Control::Delegated,
        limit: 50000,
        session: Some(m.s.clone()),
    }))
    .unwrap();
    for action in [
        ResourceAction::Remove {},
        declare("Mine", "%", Window::Lifetime),
    ] {
        assert_eq!(
            refused(m.agent(m.next(action))).0.as_deref(),
            Some("resource_owner_only")
        );
    }
    m.owner(m.next(declare("Z.ai", "CU", Window::Lifetime)))
        .unwrap();
    let row = m.row();
    assert_eq!((row.limit, row.mode), (None, Control::Observe));
    let units = row.history_units();
    assert_eq!(units[..3], ["percent", "%", "%"]);
    assert_eq!(units.last(), Some(&"CU"));
    assert!(m.agent(m.next(ResourceAction::Remove {})).is_err());
    m.owner(m.next(ResourceAction::Remove {})).unwrap();
    assert!(m.row().removed);
}

#[test]
fn a_change_that_missed_a_removal_is_a_conflict_not_a_return() {
    use agendar_core::reduce::{ReduceContext, reduce};
    use agendar_core::vault::{Clock, IdSource, SystemClock, UlidIdSource};
    let m = Meter::new();
    m.agent(m.change(None, "report", declare("Claude", "%", Window::Week)))
        .unwrap();
    let base = m.row().revision;
    m.agent(m.next(ResourceAction::Remove {})).unwrap();
    let mut events = m.svc.refresh(SystemClock.now(), false).unwrap().events;
    let mut late = events
        .iter()
        .filter(|e| matches!(e.payload, EventPayload::Resource(_)))
        .max_by_key(|e| e.seq)
        .unwrap()
        .clone();
    late.id = UlidIdSource.next_event_id();
    late.writer = WriterId::new(
        HostId::parse("h-00000000000000000000000001").unwrap(),
        WriterRole::Operator,
    );
    late.seq = 1;
    late.ts = late.ts.add_millis(1);
    if let EventPayload::Resource(ref mut body) = late.payload {
        body.agent = None;
        body.change = m.change(
            Some(base),
            "rename",
            declare("Claude Max", "%", Window::Week),
        );
    }
    events.push(late);
    let ctx = ReduceContext {
        as_of: SystemClock.now(),
    };
    let rows = reduce(&events, &ctx).projects[&m.p].resources.clone();
    events.reverse();
    assert_eq!(rows, reduce(&events, &ctx).projects[&m.p].resources);
    assert!(rows["m"].removed);
    assert_eq!(rows["m"].conflicts.len(), 1);
    assert!(!rows["m"].is_hidden());
}

#[test]
fn an_unused_window_has_no_reset_and_percent_stops_at_a_hundred() {
    use agendar_core::vault::{Clock, SystemClock};
    let m = Meter::new();
    let now = SystemClock.now();
    m.agent(m.change(
        None,
        "report",
        declare("Claude", "percent", Window::FiveHours),
    ))
    .unwrap();
    let observe = |remaining, at: i64, reset: Option<i64>| ResourceAction::Observe {
        remaining,
        source: "provider".into(),
        confidence: ReadingConfidence::Measured,
        at: now.add_millis(at),
        reset: reset.map(|ms| now.add_millis(ms)),
    };
    let field = |action| refused(m.agent(m.next(action))).1.unwrap();
    assert_eq!(field(observe(99000, -5000, None)), "/change/action/reset");
    assert_eq!(
        field(observe(100_001, -5000, Some(60_000))),
        "/change/action/remaining"
    );
    m.agent(m.next(observe(100_000, -5000, None))).unwrap();
    let grant = || ResourceAction::Grant {
        mode: Control::Adaptive,
        limit: 1000,
        session: Some(m.s.clone()),
    };
    assert_eq!(
        refused(m.owner(m.next(grant()))).0.as_deref(),
        Some("resource_reading_needed")
    );
    m.agent(m.next(observe(98_000, -4000, Some(60_000))))
        .unwrap();
    assert_eq!(field(observe(100_000, -3000, None)), "/change/action/reset");
    m.owner(m.next(grant())).unwrap();
    assert_eq!(m.row().limit, Some(1000));
}

#[test]
fn a_refused_text_names_its_field_and_limit() {
    let change = |reason: &str, label: &str| ResourceChange {
        meter: "m".into(),
        base: None,
        reason: reason.into(),
        action: declare(label, "%", Window::Week),
    };
    for good in [
        "Z.ai Pro",
        "A · B",
        "登记错误，移除；见说明。",
        &"登".repeat(128),
        "Owner's plan: Pro+",
    ] {
        change(good, good).validate(false).unwrap();
    }
    for (bad, detail) in [
        ("", "resource_text_empty"),
        (&"登".repeat(129), "resource_text_long"),
        ("/tmp/key", "resource_text_character"),
        ("https://example.com", "resource_text_character"),
        ("a\nb", "resource_text_character"),
        ("sk-secret", "resource_text_secret"),
        (&"a".repeat(33), "resource_text_secret"),
    ] {
        assert_eq!(
            refused(change("ok", bad).validate(false)),
            (Some(detail.into()), Some("/change/action/label".into())),
            "{bad}"
        );
        assert_eq!(
            refused(change(bad, "ok").validate(false)).1.as_deref(),
            Some("/change/reason")
        );
    }
}

#[test]
fn stored_events_keep_their_meaning_under_the_stricter_write_rules() {
    use agendar_core::reduce::{ReduceContext, reduce};
    use agendar_core::vault::{Clock, SystemClock};
    for text in ["用sk-learn训练", "key.sk-abc123", "a+sk-abc123"] {
        let m = Meter::new();
        let change = m.change(None, text, declare("Claude", "%", Window::Week));
        change.validate(false).unwrap();
        assert_eq!(
            refused(m.agent(change.clone())),
            (
                Some("resource_text_secret".into()),
                Some("/change/reason".into())
            )
        );
        assert!(m.owner(change).is_err());
    }
    let m = Meter::new();
    m.agent(m.change(None, "report", declare("Old", "CU", Window::Lifetime)))
        .unwrap();
    let consume = |total| ResourceAction::Consume {
        scope: None,
        total,
        source: "meter".into(),
        at: SystemClock.now(),
    };
    m.agent(m.next(consume(150_000))).unwrap();
    m.agent(m.next(consume(180_000))).unwrap();
    let mut events = m.svc.refresh(SystemClock.now(), false).unwrap().events;
    for event in &mut events {
        if let EventPayload::Resource(body) = &mut event.payload
            && let ResourceAction::Declare { unit, .. } = &mut body.change.action
        {
            *unit = "percent".into();
        }
    }
    let ctx = ReduceContext {
        as_of: SystemClock.now(),
    };
    let rows = &reduce(&events, &ctx).projects[&m.p].resources;
    assert_eq!(rows["m"].actual, Some(180_000));
}

#[test]
fn a_conflicting_amount_keeps_the_unit_of_its_base() {
    use agendar_core::reduce::{ReduceContext, reduce};
    use agendar_core::vault::{Clock, IdSource, SystemClock, UlidIdSource};
    let m = Meter::new();
    m.agent(m.change(None, "report", declare("GPU", "CU", Window::Lifetime)))
        .unwrap();
    let base = m.row().revision;
    m.owner(m.next(declare("GPU", "USD", Window::Lifetime)))
        .unwrap();
    let mut events = m.svc.refresh(SystemClock.now(), false).unwrap().events;
    let mut late = events
        .iter()
        .find(|e| e.id == base)
        .expect("declaration")
        .clone();
    late.id = UlidIdSource.next_event_id();
    late.writer = WriterId::new(
        HostId::parse("h-00000000000000000000000001").unwrap(),
        WriterRole::Operator,
    );
    late.seq = 1;
    late.ts = SystemClock.now();
    if let EventPayload::Resource(ref mut body) = late.payload {
        body.agent = None;
        body.change = m.change(
            Some(base),
            "used",
            ResourceAction::Consume {
                scope: None,
                total: 1000,
                source: "meter".into(),
                at: late.ts,
            },
        );
    }
    events.push(late);
    let ctx = ReduceContext {
        as_of: SystemClock.now(),
    };
    let row = reduce(&events, &ctx).projects[&m.p].resources["m"].clone();
    assert_eq!(row.conflicts.len(), 1);
    assert_eq!(row.history_units(), ["CU", "USD", "CU"]);
}
