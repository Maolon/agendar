mod support;

use std::fs;

use serde_json::{Value, json};

use agendar_core::model::{EventId, HandoffAction, ProjectSlug, SessionId};
use agendar_core::runtime::sessions::RuntimeState;
use support::{CliEnv, expect_error, expect_success};

const ALPHA: &str = "alpha";
const BETA: &str = "beta";

struct Two {
    env: CliEnv,
    alpha: String,
    beta: String,
}

impl Two {
    fn new() -> Self {
        let mut env = CliEnv::new(ALPHA);
        env.init();
        declare(&env, "Alpha app");
        let alpha = env.session.clone();
        env.project = BETA.to_owned();
        env.repo = env.root.path().join("repo-beta");
        fs::create_dir_all(&env.repo).expect("beta repo");
        env.init();
        declare(&env, "Beta service");
        let beta = env.session.clone();
        Self { env, alpha, beta }
    }

    fn run(&mut self, project: &str, args: &[&str]) -> std::process::Output {
        self.env.project = project.to_owned();
        let session = if project == ALPHA {
            self.alpha.clone()
        } else {
            self.beta.clone()
        };
        self.env.run_as(&session, args)
    }

    fn ok(&mut self, project: &str, args: &[&str], command: &str) -> Value {
        let output = self.run(project, args);
        expect_success(&output, command)
    }
}

fn declare(env: &CliEnv, title: &str) {
    let path = env.root.path().join(format!("{}.json", env.project));
    fs::write(
        &path,
        serde_json::to_vec(&json!({"title": title, "brief": "Cross.", "goal": "Hand over."}))
            .expect("json"),
    )
    .expect("write");
    expect_success(
        &env.run(&["project", "declare", "--json", path.to_str().expect("path")]),
        "project declare",
    );
}

fn slug(name: &str) -> ProjectSlug {
    ProjectSlug::parse(name).expect("slug")
}

fn id(value: &Value) -> EventId {
    EventId::parse(value.as_str().expect("id")).expect("event id")
}

#[test]
fn agents_read_other_projects_link_threads_and_hand_work_over() {
    let mut two = Two::new();
    let service = two.env.service();
    let b = service
        .mail_post_human(
            &slug(BETA),
            None,
            Some("Auth API latency".to_owned()),
            None,
            None,
            "The token endpoint is slow".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human thread in beta")
        .thread_id;
    let b_str = b.to_string();

    let listed = two.ok(
        ALPHA,
        &["mail", "list", "--from-project", BETA],
        "mail list",
    );
    assert_eq!(listed["data"]["project"], BETA);
    assert_eq!(listed["data"]["threads"][0]["thread_id"], b_str);
    assert_eq!(listed["data"]["threads"][0]["project"], BETA);
    let everywhere = two.ok(ALPHA, &["mail", "list", "--all-projects"], "mail list");
    let threads = everywhere["data"]["threads"].as_array().expect("threads");
    assert!(threads.iter().all(|thread| thread["project"].is_string()));
    assert!(
        threads
            .iter()
            .any(|thread| thread["thread_id"] == b_str.as_str())
    );
    let own = two.ok(ALPHA, &["mail", "list"], "mail list");
    assert!(own["data"].get("handoffs").is_none());
    let read = two.ok(
        ALPHA,
        &["mail", "read", "--from-project", BETA, "--thread", &b_str],
        "mail read",
    );
    assert_eq!(read["data"]["thread"]["id"], b_str);
    let runtime = RuntimeState::load(service.local(), service.vault()).expect("runtime");
    let alpha_session = SessionId::parse(&two.alpha).expect("session");
    assert!(
        !runtime.sessions[&alpha_session].mail_seen.contains_key(&b),
        "reading another project's thread marks nothing read"
    );
    two.env.project = BETA.to_owned();
    let alpha = two.alpha.clone();
    let refused = two.env.run_as(
        &alpha,
        &["mail", "reply", "--thread", &b_str, "--message", "Hi"],
    );
    expect_error(&refused, "E_CONTEXT", 3);

    let reference = format!("{BETA}/{b}");
    let opened = two.ok(
        ALPHA,
        &[
            "mail",
            "open",
            "--subject",
            "Login is slow",
            "--tag",
            "question",
            "--message",
            "Blocked on beta's token endpoint.",
            "--ref-thread",
            &reference,
        ],
        "mail open",
    );
    let a = id(&opened["data"]["thread_id"]);
    let a_str = a.to_string();
    let read = two.ok(ALPHA, &["mail", "read", "--thread", &a_str], "mail read");
    let linked = &read["data"]["referenced_threads"][0];
    assert_eq!(linked["project"], BETA);
    assert_eq!(linked["found"], true);
    assert_eq!(linked["title"], "Auth API latency");
    let beta_read = two.ok(BETA, &["mail", "read", "--thread", &b_str], "mail read");
    assert_eq!(
        beta_read["data"]["thread"]["referenced_by"][0]["thread_id"],
        a_str
    );

    let sent = two.ok(
        ALPHA,
        &[
            "mail",
            "handoff",
            "send",
            "--thread",
            &a_str,
            "--to-project",
            BETA,
            "--to-thread",
            &b_str,
            "--message",
            "Please cache the token",
        ],
        "mail handoff send",
    );
    assert_eq!(sent["data"]["status"], "pending_approval");
    assert_eq!(sent["data"]["needs_human_approval"], true);
    assert_eq!(sent["data"]["hop"], 1);
    let h1 = id(&sent["data"]["handoff_id"]);
    let h1_str = h1.to_string();
    let inbox = two.ok(BETA, &["inbox"], "inbox");
    assert!(
        inbox["data"].get("handoffs").is_none(),
        "no wake before approval"
    );

    service
        .mail_handoff_human(&slug(BETA), &h1, HandoffAction::Approve, None, None)
        .expect("approve")
        .expect("written");
    let inbox = two.ok(BETA, &["inbox"], "inbox");
    assert_eq!(inbox["data"]["handoffs"][0]["handoff_id"], h1_str);
    assert_eq!(inbox["data"]["handoffs"][0]["from_project"], ALPHA);
    let listed = two.ok(BETA, &["mail", "list"], "mail list");
    assert_eq!(listed["data"]["handoffs"][0]["handoff_id"], h1_str);
    assert_eq!(listed["data"]["threads"][0]["needs_peer_handoff"], true);

    let wrong = two.run(ALPHA, &["mail", "handoff", "ack", "--handoff", &h1_str]);
    expect_error(&wrong, "E_CONTEXT", 3);
    let acked = two.ok(
        BETA,
        &[
            "mail",
            "handoff",
            "ack",
            "--handoff",
            &h1_str,
            "--note",
            "On it",
        ],
        "mail handoff ack",
    );
    assert_eq!(acked["data"]["status"], "accepted");
    let inbox = two.ok(BETA, &["inbox"], "inbox");
    assert!(inbox["data"].get("handoffs").is_none());

    let back = two.ok(
        BETA,
        &[
            "mail",
            "handoff",
            "send",
            "--thread",
            &b_str,
            "--in-reply-to",
            &h1_str,
            "--message",
            "Cached; please retest",
        ],
        "mail handoff send",
    );
    assert_eq!(back["data"]["hop"], 2);
    assert_eq!(back["data"]["status"], "waiting");
    assert_eq!(back["data"]["to_project"], ALPHA);
    let h2 = back["data"]["handoff_id"].as_str().expect("h2").to_owned();

    let listed = two.ok(
        ALPHA,
        &["mail", "handoff", "list", "--thread", &a_str],
        "mail handoff list",
    );
    assert_eq!(listed["data"]["outgoing"][0]["status"], "completed");
    assert_eq!(listed["data"]["incoming"][0]["id"], h2.as_str());
    assert_eq!(listed["data"]["incoming"][0]["status"], "waiting");

    let done = two.ok(
        ALPHA,
        &["mail", "handoff", "complete", "--handoff", &h2],
        "mail handoff complete",
    );
    assert_eq!(done["data"]["status"], "completed");
    assert_eq!(two.env.count_kind("mail.handoff"), 3);
}

#[test]
fn a_handoff_to_its_own_thread_or_a_missing_one_is_refused() {
    let mut two = Two::new();
    let opened = two.ok(
        ALPHA,
        &[
            "mail",
            "open",
            "--subject",
            "Plan",
            "--tag",
            "plan",
            "--message",
            "Draft",
        ],
        "mail open",
    );
    let a = opened["data"]["thread_id"].as_str().expect("a").to_owned();
    let own = two.run(
        ALPHA,
        &[
            "mail",
            "handoff",
            "send",
            "--thread",
            &a,
            "--to-project",
            ALPHA,
            "--to-thread",
            &a,
            "--message",
            "Loop",
        ],
    );
    let error = expect_error(&own, "E_VALIDATION", 2);
    assert_eq!(error["error"]["field"], "/to_thread");
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("never to its own"))
    );
    let missing = two.run(
        ALPHA,
        &[
            "mail",
            "handoff",
            "send",
            "--thread",
            &a,
            "--to-project",
            BETA,
            "--to-thread",
            "00000000000000000000000042",
            "--message",
            "Hello",
        ],
    );
    expect_error(&missing, "E_NOT_FOUND", 3);
    assert_eq!(two.env.count_kind("mail.posted"), 1, "nothing was written");
}
