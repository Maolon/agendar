mod support;

use std::fs;
use std::path::{Path, PathBuf};

use agendar_core::model::{
    Agent, BlobRef, CliTranscriptDemo, DecisionCard, DecisionLifecycle, Delivery, Demo, Disclosure,
    EtaRange, Event, EventId, Harness, Mode, NodePath, OptionId, PlanFeature, ProjectDeclared,
    ProjectSlug, ReviewStatus, ReviewVerdict, Seconds, SessionId, Sha256, State, UtcTime,
    canonical_json,
};
use agendar_core::reduce::order::VariantStatus;
use agendar_core::reduce::{ReduceContext, reduce};
use agendar_core::runtime::sessions::process_identity;
use agendar_core::runtime::steward::{SessionRegistration, register_session};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock};

fn project() -> ProjectSlug {
    ProjectSlug::parse("race").expect("project")
}

fn node() -> NodePath {
    NodePath::parse("core/step").expect("node")
}

struct Hosts {
    _temp: tempfile::TempDir,
    root: PathBuf,
    agent: Service,
    phone: Service,
    third: Service,
    session: SessionId,
}

impl Hosts {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().to_path_buf();
        let repo = root.join("repo");
        fs::create_dir_all(&repo).expect("repo");
        let (agent, _) = Service::init(&root.join("vault-b"), &root.join("data-b")).expect("B");
        let pid = std::process::id();
        let session = register_session(
            &agent,
            SessionRegistration {
                project: project(),
                harness: Harness::Generic,
                harness_session_id: "agent-one".to_owned(),
                pid,
                process_start: process_identity(pid).expect("process identity"),
                repo_root: repo,
                terminal_id: None,
            },
        )
        .expect("register");
        let declared: ProjectDeclared = serde_json::from_value(serde_json::json!({
            "title": "Race", "brief": "Races settle.", "goal": "Same state everywhere."
        }))
        .expect("project");
        agent
            .declare_project(&project(), &session, declared, None)
            .expect("declare");
        let feature: PlanFeature = serde_json::from_value(serde_json::json!({
            "title": "Step", "slice": "core", "demo_kind": "cli_transcript"
        }))
        .expect("feature");
        agent
            .declare_feature(&project(), &session, node(), feature, None)
            .expect("feature");
        let copy = |name: &str| {
            let vault = root.join(format!("vault-{name}"));
            fs::create_dir_all(vault.join("projects")).expect("projects");
            fs::copy(root.join("vault-b/vault.json"), vault.join("vault.json")).expect("manifest");
            Service::init(&vault, &root.join(format!("data-{name}")))
                .expect("init")
                .0
        };
        let phone = copy("a");
        let third = copy("c");
        Self {
            _temp: temp,
            root,
            agent,
            phone,
            third,
            session,
        }
    }

    fn vault(&self, name: &str) -> PathBuf {
        self.root.join(format!("vault-{name}"))
    }

    fn start(&self) -> EventId {
        let started = self
            .agent
            .progress_started(
                &project(),
                &self.session,
                &node(),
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

    fn deliver(&self, attempt: &EventId, supersedes: Option<&EventId>) -> EventId {
        let bytes = b"demo transcript\n";
        let body = Delivery {
            agent: Agent {
                session: self.session.clone(),
                harness: Harness::Generic,
            },
            name: "Step".to_owned(),
            demos: vec![Demo::CliTranscript(CliTranscriptDemo {
                blob: BlobRef {
                    host: self.agent.host().clone(),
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
        let delivered = self
            .agent
            .deliver(
                &project(),
                &self.session,
                &node(),
                attempt,
                None,
                supersedes,
                body,
                None,
            )
            .expect("deliver");
        EventId::parse(delivered["event_id"].as_str().expect("event")).expect("delivery id")
    }

    fn exchange(&self) {
        sync(&self.vault("a"), &self.vault("b"), false);
        sync(&self.vault("b"), &self.vault("a"), false);
        sync(&self.vault("b"), &self.vault("c"), true);
    }

    fn settled(&self, as_of: UtcTime) -> Vec<(Vec<Event>, String)> {
        [&self.agent, &self.phone, &self.third]
            .into_iter()
            .map(|service| {
                let fresh = service.refresh(as_of, false).expect("refresh");
                let unsettled: Vec<_> = fresh
                    .resolution
                    .variants
                    .iter()
                    .filter(|(_, variant)| variant.status != VariantStatus::Valid)
                    .collect();
                assert!(unsettled.is_empty(), "{unsettled:?}");
                let events = fresh.resolution.ordered.clone();
                let state = canonical(&reduce(&events, &ReduceContext { as_of }));
                (events, state)
            })
            .collect()
    }
}

fn canonical(state: &State) -> String {
    canonical_json(&serde_json::to_value(state).expect("state serializes"))
}

fn files(root: &Path, current: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(root, &path, out);
        } else if let Ok(relative) = path.strip_prefix(root) {
            out.push(relative.to_path_buf());
        }
    }
}

fn sync(from: &Path, to: &Path, reverse: bool) {
    let mut paths = Vec::new();
    files(from, &from.join("projects"), &mut paths);
    paths.sort();
    if reverse {
        paths.reverse();
    }
    for relative in paths {
        let target = to.join(&relative);
        let source = from.join(&relative);
        let len = |path: &Path| fs::metadata(path).map_or(0, |meta| meta.len());
        if target.exists() && len(&source) <= len(&target) {
            continue;
        }
        fs::create_dir_all(target.parent().expect("parent")).expect("dir");
        fs::copy(&source, &target).expect("copy");
    }
}

fn assert_converged(settled: &[(Vec<Event>, String)], as_of: UtcTime, must_hold: &[&EventId]) {
    let (events, baseline) = &settled[0];
    for (other, state) in &settled[1..] {
        assert_eq!(other.len(), events.len(), "every copy read every event");
        assert_eq!(state, baseline, "two copies disagree");
    }
    for id in must_hold {
        for (host, (events, _)) in settled.iter().enumerate() {
            assert!(
                events.iter().any(|event| &event.id == *id),
                "{} is missing on copy {host} ({} events)",
                id.as_str(),
                events.len()
            );
        }
    }
    let mut reversed = events.clone();
    reversed.reverse();
    let mut rotated = events.clone();
    rotated.rotate_left(events.len() / 2);
    let mut interleaved: Vec<Event> = events.iter().step_by(2).cloned().collect();
    interleaved.extend(events.iter().skip(1).step_by(2).cloned());
    for order in [reversed, rotated, interleaved] {
        assert_eq!(
            &canonical(&reduce(&order, &ReduceContext { as_of })),
            baseline,
            "the state depends on arrival order"
        );
    }
}

#[test]
fn a_review_written_before_the_redelivery_arrived_settles_the_same_everywhere() {
    let hosts = Hosts::new();
    let attempt = hosts.start();
    let first = hosts.deliver(&attempt, None);
    sync(&hosts.vault("b"), &hosts.vault("a"), false);
    let second = hosts.deliver(&attempt, Some(&first));
    let (review, _) = hosts
        .phone
        .review_delivery(
            &project(),
            &node(),
            &first,
            ReviewVerdict::Accept,
            None,
            None,
            Vec::new(),
            Vec::new(),
        )
        .expect("the phone accepts the delivery it read");

    hosts.exchange();
    let as_of = SystemClock.now();
    let settled = hosts.settled(as_of);
    assert_converged(&settled, as_of, &[&first, &second, &review]);

    let state = hosts.agent.export_state(as_of).expect("state");
    let race = &state.projects[&project()];
    assert_eq!(
        race.deliveries[&first].superseded_by.as_ref(),
        Some(&second)
    );
    assert_eq!(race.deliveries[&first].review, ReviewStatus::Pending);
    assert_eq!(race.deliveries[&second].review, ReviewStatus::Pending);
    assert_eq!(race.deliveries[&second].superseded_by, None);
}

#[test]
fn an_answer_written_before_the_withdraw_arrived_settles_the_same_everywhere() {
    let hosts = Hosts::new();
    hosts.start();
    let card: DecisionCard = serde_json::from_value(support::card()).expect("card");
    let ask = hosts
        .agent
        .ask(&project(), &hosts.session, &node(), card, Mode::Ask, None)
        .expect("ask")
        .ask_id;
    sync(&hosts.vault("b"), &hosts.vault("a"), false);
    let withdrawn = hosts
        .agent
        .withdraw(
            &project(),
            &hosts.session,
            &ask,
            "No longer needed.".to_owned(),
            None,
        )
        .expect("withdraw");
    let withdraw =
        EventId::parse(withdrawn["event_id"].as_str().expect("event id")).expect("withdraw id");
    let answer = hosts
        .phone
        .answer_decision(
            &project(),
            &ask,
            &OptionId::parse("a").expect("option"),
            None,
            None,
            None,
        )
        .expect("the phone answers the question it read");

    hosts.exchange();
    let as_of = SystemClock.now();
    let settled = hosts.settled(as_of);
    assert_converged(&settled, as_of, &[&ask, &withdraw, &answer]);

    let state = hosts.agent.export_state(as_of).expect("state");
    let race = &state.projects[&project()];
    assert_eq!(race.decisions[&ask].lifecycle, DecisionLifecycle::Withdrawn);
    assert!(race.receipts.contains_key(&answer), "the answer is kept");
}
