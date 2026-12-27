#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use agendar_core::model::UtcTime;
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};
use agendar_ffi::{
    AgentRole, AgentWork, ClaimHold, FfiError, MailThreadStatus, RefusalCode, SearchKind, Session,
    StepCommand, StepEndKind, StepProgress, Surface,
};
use serde_json::{Value, json};

const MAC: &str = "h-00000000000000000000000001";
const LEAD: &str = "00000000000000000000000101";
const WORKER: &str = "00000000000000000000000102";
const PROJECT: &str = "mobile";

struct World {
    dir: tempfile::TempDir,
    next_id: u64,
    seqs: BTreeMap<String, u64>,
    now: UtcTime,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        Service::init(&dir.path().join("vault"), &dir.path().join("mac")).expect("init");
        let mut world = Self {
            dir,
            next_id: 0,
            seqs: BTreeMap::new(),
            now: SystemClock.now(),
        };
        world.owner(
            9_000,
            "project.declared",
            json!({}),
            json!({"brief": "Fixture", "goal": "Drill down", "title": "Mobile"}),
        );
        for (node, title, after) in [
            ("core/read", "Read the ledger", vec![]),
            ("ui/page", "Draw the page", vec!["core/read"]),
            ("ui/old", "Old page", vec![]),
        ] {
            world.owner(
                8_900,
                "plan.feature",
                json!({"node": node}),
                json!({"demo_kind": "screenshot", "depends_on": after, "slice": "s0", "title": title}),
            );
        }
        world
    }

    fn line(&mut self, age_s: i64, file: &str, kind: &str, refs: Value, body: Value) -> String {
        self.next_id += 1;
        let id = format!("{:026}", self.next_id);
        let seq = self.seqs.entry(file.to_owned()).or_insert(0);
        *seq += 1;
        let line = json!({
            "v": 1, "id": id, "seq": *seq, "writer": format!("{MAC}/{file}"),
            "ts": self.now.add_seconds(-age_s).canonical(),
            "project": PROJECT, "refs": refs, "kind": kind, "body": body,
        });
        let dir = self
            .dir
            .path()
            .join("vault/projects")
            .join(PROJECT)
            .join(MAC);
        std::fs::create_dir_all(&dir).expect("host dir");
        let path = dir.join(format!("{file}.jsonl"));
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&line.to_string());
        text.push('\n');
        std::fs::write(path, text).expect("write line");
        id
    }

    fn owner(&mut self, age_s: i64, kind: &str, refs: Value, body: Value) -> String {
        self.line(age_s, "operator", kind, refs, body)
    }

    fn agent(
        &mut self,
        session: &str,
        age_s: i64,
        kind: &str,
        refs: Value,
        mut body: Value,
    ) -> String {
        body["agent"] = json!({"harness": "codex", "session": session});
        self.line(age_s, &format!("s-{session}"), kind, refs, body)
    }

    fn start(&mut self, session: &str, age_s: i64, node: &str) -> String {
        self.agent(
            session,
            age_s,
            "work.progress",
            json!({"node": node}),
            json!({"eta": {"min_s": 3_600, "max_s": 7_200}, "evidence": [], "status": "started"}),
        )
    }

    fn open(&self) -> Session {
        let session = Session::open(
            self.dir.path().join("vault").display().to_string(),
            self.dir.path().join("phone").display().to_string(),
        )
        .expect("open");
        session.refresh(5_000).expect("refresh");
        session
    }
}

fn detail(error: FfiError) -> String {
    match error {
        FfiError::Core {
            detail, message, ..
        } => detail.unwrap_or(message),
        other => panic!("{other}"),
    }
}

#[test]
fn a_step_shows_every_pulse_and_its_links_both_ways() {
    let mut world = World::new();
    let attempt = world.start(LEAD, 900, "core/read");
    let refs = json!({"node": "core/read", "attempt": attempt});
    for (age, message) in [
        (600, "first word"),
        (590, "second word"),
        (580, "third word"),
    ] {
        world.agent(
            LEAD,
            age,
            "pulse",
            refs.clone(),
            json!({"boundary": false, "message": message}),
        );
    }
    let phone = world.open();

    let step = phone
        .step_detail(PROJECT.to_owned(), "core/read".to_owned())
        .expect("step");
    assert_eq!(step.row.title, "Read the ledger");
    assert_eq!(step.hold, Some(ClaimHold::Held));
    assert_eq!(step.unblocks.len(), 1);
    assert_eq!(step.unblocks[0].node, "ui/page");
    let bodies: Vec<_> = step
        .timeline
        .iter()
        .filter_map(|line| line.body.as_deref())
        .collect();
    assert_eq!(bodies, ["third word", "second word", "first word"]);
    assert!(
        step.timeline
            .iter()
            .filter(|line| line.body.is_some())
            .all(|line| line.current)
    );
    assert_eq!(step.timeline_total as usize, step.timeline.len());
    let eta = step.eta.expect("eta");
    assert_eq!((eta.claimed.min_s, eta.claimed.max_s), (3_600, 7_200));
    assert_eq!(step.agent.expect("agent").session, LEAD);

    let page = phone
        .step_detail(PROJECT.to_owned(), "ui/page".to_owned())
        .expect("step");
    assert_eq!(page.depends_on[0].node, "core/read");
    assert!(page.can_drop && page.can_complete && !page.can_reopen);

    let missing = phone
        .step_detail(PROJECT.to_owned(), "ui/none".to_owned())
        .expect_err("no such step");
    assert_eq!(detail(missing), "not_found");
}

#[test]
fn an_agent_knows_its_workers_and_only_its_own_lines() {
    let mut world = World::new();
    world.start(LEAD, 900, "core/read");
    world.start(WORKER, 800, "ui/old");
    world.agent(
        WORKER,
        790,
        "session.linked",
        json!({}),
        json!({"parent": LEAD, "model": "gpt-6", "effort": "high"}),
    );
    let phone = world.open();

    let lead = phone
        .agent_detail(PROJECT.to_owned(), LEAD.to_owned())
        .expect("agent");
    assert_eq!(lead.card.role, AgentRole::Orchestrator);
    assert_eq!(lead.children.len(), 1);
    assert_eq!(lead.children[0].model.as_deref(), Some("gpt-6"));
    assert_eq!(lead.steps.len(), 1);
    assert!(
        lead.timeline
            .iter()
            .all(|line| line.row.node.as_deref() != Some("ui/old"))
    );

    let project = phone.project_detail(PROJECT.to_owned()).expect("project");
    assert_eq!(project.agents.len(), 2);
    assert!(
        project
            .agents
            .iter()
            .all(|agent| agent.work == AgentWork::Moving)
    );
    assert_eq!(project.daily_finished.len(), 7);
    assert!(project.week.is_none(), "no host reported tokens");
}

#[test]
fn search_needs_every_word_and_puts_titles_first() {
    let mut world = World::new();
    world.start(LEAD, 900, "core/read");
    world.agent(
        LEAD,
        500,
        "report.published",
        json!({"node": "core/read"}),
        json!({
            "title": "Findings", "summary": "The page draws slowly on old phones.",
            "report": {"host": MAC, "sha256": "a".repeat(64), "bytes": 10, "ext": "md"},
        }),
    );
    let phone = world.open();
    let hits = phone.search("PAGE".to_owned(), 50).expect("search");
    let kinds: Vec<_> = hits.iter().map(|hit| (hit.kind, hit.id.as_str())).collect();
    assert_eq!(hits[0].kind, SearchKind::Step, "{kinds:?}");
    let report = hits
        .iter()
        .find(|hit| hit.kind == SearchKind::Report)
        .expect("report");
    assert!(
        report
            .excerpt
            .as_deref()
            .is_some_and(|text| text.contains("page draws"))
    );
    assert!(
        phone
            .search("page zebra".to_owned(), 50)
            .expect("search")
            .is_empty()
    );
    assert!(
        phone
            .search("   ".to_owned(), 50)
            .expect("search")
            .is_empty()
    );
    assert_eq!(phone.search("page".to_owned(), 1).expect("search").len(), 1);
}

#[test]
fn the_owner_closes_drops_and_reopens_a_step_in_the_app_only() {
    let world = World::new();
    let phone = world.open();
    let run = |command, note: Option<&str>, surface| {
        phone.step_command(
            PROJECT.to_owned(),
            "ui/old".to_owned(),
            command,
            (command == StepCommand::Supersede).then(|| "ui/page".to_owned()),
            note.map(str::to_owned),
            surface,
        )
    };
    let read = || {
        phone.refresh(5_000).expect("refresh");
        phone
            .step_detail(PROJECT.to_owned(), "ui/old".to_owned())
            .expect("step")
    };
    match run(StepCommand::Drop, None, Surface::Watch).expect_err("watch") {
        FfiError::Refused { code, .. } => assert_eq!(code, RefusalCode::SurfaceNotAllowed),
        other => panic!("{other}"),
    }
    run(StepCommand::Supersede, Some("merged"), Surface::App).expect("supersede");
    let step = read();
    let end = step.end.expect("end");
    assert_eq!(end.kind, StepEndKind::Superseded);
    assert_eq!(end.superseded_title.as_deref(), Some("Draw the page"));
    assert_eq!(end.note.as_deref(), Some("merged"));
    assert!(step.can_reopen && !step.can_drop);
    assert_eq!(step.timeline[0].body.as_deref(), Some("merged"));

    run(StepCommand::Reopen, None, Surface::App).expect("reopen");
    assert_eq!(read().row.progress, StepProgress::Planned);
    run(StepCommand::Complete, None, Surface::App).expect("complete");
    assert_eq!(read().row.progress, StepProgress::Done);
    run(StepCommand::Drop, None, Surface::App).expect_err("finished");
}

#[test]
fn a_thread_is_archived_before_it_is_deleted() {
    let world = World::new();
    let phone = world.open();
    let thread = phone
        .mail_post(
            PROJECT.to_owned(),
            None,
            Some("ui/page".to_owned()),
            "Is the page ready?".to_owned(),
            vec![],
            vec![],
            vec![],
        )
        .expect("post")
        .thread_id;
    let list = || {
        phone.refresh(5_000).expect("refresh");
        phone.mail_threads(None, true).expect("threads")
    };
    assert_eq!(list().len(), 1);
    let linked = phone
        .step_detail(PROJECT.to_owned(), "ui/page".to_owned())
        .expect("step")
        .threads;
    assert_eq!(linked[0].title, "Is the page ready?");

    let refused = phone
        .thread_delete(PROJECT.to_owned(), thread.clone())
        .expect_err("not archived");
    assert!(detail(refused).ends_with("[mail_not_archived]"));
    let archive = |on| {
        phone
            .thread_archive(PROJECT.to_owned(), thread.clone(), on)
            .expect("archive")
    };
    assert!(archive(true).is_some());
    assert!(archive(true).is_none(), "already archived");
    assert!(list()[0].archived);
    assert_eq!(list()[0].status, MailThreadStatus::Open);
    phone
        .thread_delete(PROJECT.to_owned(), thread.clone())
        .expect("delete");
    assert!(list().is_empty());
}

#[test]
fn resources_carry_the_grant_the_reading_and_the_history() {
    let mut world = World::new();
    let declared = world.owner(
        700,
        "resource.changed",
        json!({}),
        json!({"change": {"meter": "codex-credits", "reason": "Track it", "action": {
            "kind": "declare", "label": "Codex credits", "unit": "percent", "window": "lifetime",
            "access": "subscription", "capability": "coding"}}}),
    );
    world.owner(
        600,
        "resource.changed",
        json!({"causes": [declared]}),
        json!({"change": {"meter": "codex-credits", "base": declared, "reason": "Cap it", "action": {
            "kind": "grant", "mode": "adaptive", "limit": 40_000}}}),
    );
    let phone = world.open();
    let rows = phone.resources(None).expect("resources");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].limit, rows[0].mode.as_str()),
        (Some(40_000), "adaptive")
    );
    assert_eq!(rows[0].history[0].kind, "grant");
    assert!(rows[0].history.iter().all(|change| change.by_owner));
    assert!(phone.resources(Some("nope".to_owned())).is_err());
}
