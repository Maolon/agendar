mod support;

use agendar_core::index::decode::{OlderReader, simulate_older_reader};
use agendar_core::model::{
    Agent, Event, EventId, EventPayload, Harness, HostId, ProjectSlug, Pulse, Refs, SessionId,
    SessionLinked, SessionRole, UtcTime, WriterId, WriterRole,
};
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::{LinkRequest, Service};
use agendar_core::vault::{Clock, SystemClock};
use serde_json::json;
use support::parse_value;

fn slug() -> ProjectSlug {
    ProjectSlug::parse("links").expect("slug")
}

fn session(n: u32) -> SessionId {
    SessionId::parse(&format!("{n:026}")).expect("session id")
}

fn host() -> HostId {
    HostId::parse("h-00000000000000000000000001").expect("host")
}

fn agent(sess: &SessionId) -> Agent {
    Agent {
        session: sess.clone(),
        harness: Harness::ClaudeCode,
    }
}

struct World {
    events: Vec<Event>,
}

impl World {
    fn new() -> Self {
        Self { events: Vec::new() }
    }

    fn push(&mut self, sess: &SessionId, payload: EventPayload) -> EventId {
        let n = self.events.len() as u32 + 1;
        let id = EventId::parse(&format!("{:026}", 1000 + n)).expect("event id");
        let seq = self
            .events
            .iter()
            .filter(|event| event.writer.session() == Some(sess))
            .count() as u64
            + 1;
        self.events.push(Event {
            v: 1,
            id: id.clone(),
            seq,
            writer: WriterId::new(host(), WriterRole::Agent(sess.clone())),
            ts: UtcTime::parse("2026-12-01T10:00:00.000Z")
                .expect("ts")
                .add_seconds(i64::from(n)),
            project: slug(),
            refs: Refs::default(),
            payload,
        });
        id
    }

    fn start(&mut self, sess: &SessionId) {
        self.push(
            sess,
            EventPayload::Pulse(Pulse {
                agent: agent(sess),
                message: "Session started".to_owned(),
                boundary: true,
                eta: None,
                evidence: Vec::new(),
            }),
        );
    }

    fn link(
        &mut self,
        sess: &SessionId,
        parent: Option<&SessionId>,
        model: Option<&str>,
    ) -> EventId {
        self.push(
            sess,
            EventPayload::SessionLinked(SessionLinked {
                agent: agent(sess),
                parent: parent.cloned(),
                model: model.map(str::to_owned),
                effort: None,
            }),
        )
    }

    fn reduce(&self) -> agendar_core::model::State {
        let as_of = UtcTime::parse("2026-12-01T11:00:00.000Z").expect("as of");
        reduce(&self.events, &ReduceContext { as_of })
    }

    fn state(&self) -> agendar_core::model::ProjectState {
        self.reduce().projects.remove(&slug()).expect("project")
    }
}

#[test]
fn the_role_follows_the_links_at_every_level() {
    let (a, b, c, d, solo) = (session(1), session(2), session(3), session(4), session(5));
    let mut world = World::new();
    for sess in [&a, &b, &c, &d, &solo] {
        world.start(sess);
    }
    world.link(&b, Some(&a), Some("claude-opus-5-5"));
    world.link(&c, Some(&b), None);
    world.link(&d, Some(&a), None);
    world.link(&b, None, Some("claude-sonnet-5-5"));
    let state = world.state();
    let sessions = &state.sessions;

    assert_eq!(sessions[&solo].role, SessionRole::Solo);
    assert!(sessions[&solo].parent.is_none() && sessions[&solo].children.is_empty());
    assert_eq!(sessions[&a].role, SessionRole::Orchestrator);
    assert_eq!(sessions[&a].children, vec![b.clone(), d.clone()]);
    assert_eq!(sessions[&b].role, SessionRole::Orchestrator);
    assert_eq!(sessions[&b].parent.as_ref(), Some(&a));
    assert_eq!(sessions[&b].children, vec![c.clone()]);
    assert_eq!(sessions[&b].model.as_deref(), Some("claude-sonnet-5-5"));
    assert_eq!(sessions[&c].role, SessionRole::Worker);
    assert_eq!(sessions[&c].parent.as_ref(), Some(&b));
    assert_eq!(sessions[&d].role, SessionRole::Worker);

    let json = serde_json::to_value(&sessions[&b]).expect("json");
    assert_eq!(json["role"], "orchestrator");
    assert_eq!(json["parent"], json!(a));
    assert_eq!(json["children"], json!([c]));
    let solo_json = serde_json::to_value(&sessions[&solo]).expect("json");
    for field in ["role", "parent", "children", "model", "effort"] {
        assert!(solo_json.get(field).is_none(), "{field}");
    }
}

#[test]
fn a_cycle_or_an_unknown_parent_is_ignored_when_folded() {
    let (a, b, c, stranger) = (session(1), session(2), session(3), session(99));
    let mut world = World::new();
    for sess in [&a, &b, &c] {
        world.start(sess);
    }
    world.link(&b, Some(&a), None);
    world.link(&c, Some(&b), None);
    let cycle = world.link(&a, Some(&c), None);
    let unknown = world.link(&c, Some(&stranger), Some("gpt-5.5"));
    let reduced = world.reduce();
    let state = &reduced.projects[&slug()];

    assert!(state.sessions[&a].parent.is_none(), "the cycle is refused");
    assert_eq!(state.sessions[&a].role, SessionRole::Orchestrator);
    assert_eq!(
        state.sessions[&c].parent.as_ref(),
        Some(&b),
        "the old parent stays"
    );
    assert_eq!(
        state.sessions[&c].model.as_deref(),
        Some("gpt-5.5"),
        "the rest of a link with a refused parent still applies"
    );
    let ignored: Vec<&EventId> = reduced
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_deref() == Some("session_link_ignored"))
        .filter_map(|diagnostic| diagnostic.event.as_ref())
        .collect();
    assert_eq!(ignored, vec![&cycle, &unknown]);
}

#[test]
fn a_link_must_state_something_and_never_name_itself() {
    let base = json!({
        "v": 1,
        "id": "00000000000000000000001001",
        "seq": 2,
        "writer": "h-00000000000000000000000001/s-00000000000000000000000002",
        "ts": "2026-12-01T10:00:00.000Z",
        "project": "links",
        "refs": {},
        "kind": "session.linked",
    });
    let with_body = |body: serde_json::Value| {
        let mut value = base.clone();
        value["body"] = body;
        parse_value(&value)
    };
    let me = json!({"session": "00000000000000000000000002", "harness": "claude_code"});
    with_body(json!({"agent": me, "parent": "00000000000000000000000001", "effort": "xhigh"}))
        .expect("a parent link");
    for (body, detail) in [
        (json!({"agent": me}), "session_link_empty"),
        (
            json!({"agent": me, "parent": "00000000000000000000000002"}),
            "session_parent_itself",
        ),
        (
            json!({"agent": me, "model": "/Users/x/model"}),
            "session_model",
        ),
        (
            json!({"agent": me, "effort": "Very High"}),
            "session_effort",
        ),
    ] {
        let error = with_body(body).expect_err(detail);
        assert_eq!(error.detail(), Some(detail));
    }
    let mut steward = base.clone();
    steward["writer"] = json!("h-00000000000000000000000001/steward");
    steward["body"] = json!({"agent": me, "model": "m"});
    assert!(parse_value(&steward).is_err());
}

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

fn parent(of: &SessionId) -> LinkRequest {
    LinkRequest {
        parent: Some(of.clone()),
        ..LinkRequest::default()
    }
}

#[test]
fn the_service_refuses_an_unknown_parent_itself_and_a_cycle_and_older_readers_fold_the_rest() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let data = temp.path().join("data");
    let (service, _) = Service::init(&vault, &data).expect("init");
    let other = ProjectSlug::parse("elsewhere").expect("slug");
    let a = register(&service, &slug(), "a", temp.path());
    let b = register(&service, &slug(), "b", temp.path());
    let c = register(&service, &slug(), "c", temp.path());
    let outsider = register(&service, &other, "x", temp.path());

    let now = SystemClock.now();
    let before = service.refresh(now, false).expect("refresh").state.clone();

    service
        .link_session(&slug(), &b, &parent(&a))
        .expect("b works for a");
    let linked = service
        .link_session(
            &slug(),
            &c,
            &LinkRequest {
                parent: Some(b.clone()),
                model: Some("claude-opus-5-5".to_owned()),
                effort: Some("high".to_owned()),
            },
        )
        .expect("c works for b");
    assert!(linked.is_some());
    let again = service
        .link_session(&slug(), &c, &parent(&b))
        .expect("repeat");
    assert!(again.is_none());

    let refused = |sess: &SessionId, request: &LinkRequest| {
        service
            .link_session(&slug(), sess, request)
            .expect_err("refused")
            .detail()
            .map(str::to_owned)
    };
    assert_eq!(
        refused(&a, &parent(&c)).as_deref(),
        Some("session_parent_cycle")
    );
    assert_eq!(
        refused(&a, &parent(&a)).as_deref(),
        Some("session_parent_itself")
    );
    assert_eq!(
        refused(&a, &parent(&session(42))).as_deref(),
        Some("parent_not_found")
    );
    assert_eq!(
        refused(&a, &parent(&outsider)).as_deref(),
        Some("parent_not_found")
    );

    let after = service.export_state(now).expect("state");
    let sessions = &after.projects[&slug()].sessions;
    assert_eq!(sessions[&a].role, SessionRole::Orchestrator);
    assert_eq!(sessions[&b].role, SessionRole::Orchestrator);
    assert_eq!(sessions[&c].role, SessionRole::Worker);
    assert_eq!(sessions[&c].effort.as_deref(), Some("high"));

    let older_data = temp.path().join("data-older");
    let (older, _) = Service::init(&vault, &older_data).expect("older host");
    {
        let _older = simulate_older_reader(OlderReader {
            version: "0.2.0+w10".to_owned(),
            unknown_kinds: vec!["session.linked".to_owned()],
            ..OlderReader::default()
        });
        let seen = older
            .refresh(now, false)
            .expect("older refresh")
            .state
            .clone();
        assert_eq!(seen.projects, before.projects);
    }
    let upgraded = older.refresh(now, false).expect("upgraded refresh");
    let sessions = &upgraded.state.projects[&slug()].sessions;
    assert_eq!(sessions[&c].parent.as_ref(), Some(&b));
    assert_eq!(sessions[&a].children, vec![b.clone()]);
}
