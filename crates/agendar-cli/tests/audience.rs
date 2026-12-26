mod support;

use std::fs;
use std::io::Write;
use std::process::{Child, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use agendar_core::model::{EventId, NodePath, ProjectSlug, ReviewVerdict};
use agendar_core::vault::{Clock as _, SystemClock};
use support::{CliEnv, expect_success};

const REPLY: &str = "MARK-REPLY yes, update the database and deploy";
const NEW_THREAD: &str = "MARK-NEW the header overlaps";
const ANSWER: &str = "MARK-ANSWER";
const VERDICT: &str = "MARK-VERDICT stops early";

fn spawn(env: &CliEnv, name: &str, action: &str) -> Child {
    let event = match action {
        "session-start" => "SessionStart",
        "post-tool-use" => "PostToolUse",
        "user-prompt-submit" => "UserPromptSubmit",
        _ => "Stop",
    };
    let input = json!({
        "session_id": name, "cwd": env.repo, "hook_event_name": event,
        "source": "startup", "prompt": "go on", "stop_hook_active": false,
        "last_assistant_message": "Done for now.", "tool_name": "Bash",
        "tool_input": {"command": "ls"}, "tool_response": {"stdout": "ok"},
    });
    let mut child = env
        .command()
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .args(["hook", action])
        .env("AGENDAR_HOOK_PID", std::process::id().to_string())
        .env("AGENDAR_HOOK_BUDGET_MS", "4000")
        .env("AGENDAR_REWAKE_MS", "12000")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&serde_json::to_vec(&input).expect("input"))
        .expect("write stdin");
    child
}

fn said(child: Child) -> String {
    let output = child.wait_with_output().expect("hook output");
    assert!(matches!(output.status.code(), Some(0 | 2)), "{output:?}");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn hook(env: &CliEnv, name: &str, action: &str) -> String {
    said(spawn(env, name, action))
}

fn start(env: &CliEnv, name: &str) -> String {
    let text = hook(env, name, "session-start");
    let marker = "Agendar session ";
    let from = text.find(marker).expect("session marker") + marker.len();
    text[from..].split_once('.').expect("end").0.to_owned()
}

fn file(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("json")).expect("write");
    path.to_string_lossy().into_owned()
}

fn human_says(env: &CliEnv, thread: Option<&EventId>, body: &str) -> EventId {
    env.service()
        .mail_post_human(
            &ProjectSlug::parse(&env.project).expect("project"),
            thread,
            None,
            None,
            None,
            body.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human post")
        .thread_id
}

fn step(env: &CliEnv, lead: &str, node: &str) -> String {
    let feature = file(
        env,
        "feature.json",
        &json!({"title": node, "slice": "core", "demo_kind": "cli_transcript"}),
    );
    let run = |args: &[&str], command| expect_success(&env.run_as(lead, args), command);
    run(
        &["feature", "declare", "--node", node, "--json", &feature],
        "feature declare",
    );
    let started = run(
        &["progress", "started", "--node", node, "--eta", "10m..20m"],
        "progress",
    );
    started["data"]["attempt"]
        .as_str()
        .expect("attempt")
        .to_owned()
}

fn write_all(env: &CliEnv, lead: &str) {
    let project = ProjectSlug::parse(&env.project).expect("project");

    let thread = human_says(env, None, "Can we change the comments?");
    expect_success(
        &env.run_as(lead, &["mail", "ack", "--thread", thread.as_str()]),
        "mail ack",
    );
    human_says(env, Some(&thread), REPLY);

    human_says(env, None, NEW_THREAD);

    step(env, lead, "core/ask");
    let asked = expect_success(
        &env.run_as(
            lead,
            &[
                "ask",
                "--node",
                "core/ask",
                "--question",
                "Which one?",
                "--option",
                &format!("{ANSWER}: as it is"),
                "--option",
                "Drop: remove it",
            ],
        ),
        "ask",
    );
    let ask = asked["data"]["ask_id"].as_str().expect("ask id");
    let service = env.service();
    let state = service.export_state(SystemClock.now()).expect("state");
    let option = state.projects[&project].decisions[&EventId::parse(ask).expect("ask")]
        .card
        .options[0]
        .id
        .to_string();
    env.answer(ask, &option);

    let attempt = step(env, lead, "core/ship");
    let demo = env.repo.join("demo.txt");
    fs::write(&demo, b"$ run\nok\n").expect("demo");
    let delivery = file(
        env,
        "delivery.json",
        &json!({
            "name": "Ship",
            "demos": [{"kind": "cli_transcript", "body": {"file": demo, "ext": "txt"}}],
            "disclosure": {"proven": ["Ran it"], "not_proven": [], "faked": []}
        }),
    );
    let delivered = expect_success(
        &env.run_as(
            lead,
            &[
                "deliver",
                "--node",
                "core/ship",
                "--attempt",
                &attempt,
                "--json",
                &delivery,
            ],
        ),
        "deliver",
    );
    env.service()
        .review_delivery(
            &project,
            &NodePath::parse("core/ship").expect("node"),
            &EventId::parse(delivered["data"]["event_id"].as_str().expect("id")).expect("delivery"),
            ReviewVerdict::SendBack,
            Some(VERDICT.to_owned()),
            None,
            Vec::new(),
            Vec::new(),
        )
        .expect("review");
}

#[test]
fn a_notice_reaches_the_agent_it_is_for_and_no_other() {
    let mut env = CliEnv::new("audience");
    env.init();
    let lead = start(&env, "lead");
    let worker = start(&env, "worker");
    let project = file(
        &env,
        "project.json",
        &json!({"title": "Audience", "brief": "b", "goal": "g", "glyph": "radar"}),
    );
    expect_success(
        &env.run_as(&lead, &["project", "declare", "--json", &project]),
        "project declare",
    );
    let rewake = spawn(&env, "worker", "rewake");
    std::thread::sleep(Duration::from_millis(1_000));
    write_all(&env, &lead);
    let text = said(rewake);
    assert!(text.is_empty(), "the rewake woke the worker: {text}");

    for action in [
        "post-tool-use",
        "user-prompt-submit",
        "stop",
        "session-start",
    ] {
        let text = hook(&env, "worker", action);
        assert!(!text.contains("MARK-"), "{action} told the worker: {text}");
        assert!(
            !text.contains("\"block\""),
            "{action} held the worker: {text}"
        );
    }
    let inbox = expect_success(&env.run_as(&worker, &["inbox"]), "inbox");
    let listed = inbox["data"].to_string();
    for own in [REPLY, ANSWER, VERDICT] {
        assert!(!listed.contains(own), "{own}: {listed}");
    }
    assert_eq!(inbox["data"]["mail"].as_array().expect("mail").len(), 1);
    assert_eq!(inbox["data"]["mail"][0]["route"], "open");
    let threads = expect_success(&env.run_as(&worker, &["mail", "list"]), "mail list");
    for row in threads["data"]["threads"].as_array().expect("threads") {
        let expected = if row["preview"] == NEW_THREAD {
            "open"
        } else {
            "taken"
        };
        assert_eq!(row["route"], expected, "{row}");
    }

    let told = hook(&env, "lead", "post-tool-use");
    for own in [REPLY, NEW_THREAD, ANSWER, VERDICT] {
        assert!(told.contains(own), "{own} never reached the lead: {told}");
    }
    assert!(hook(&env, "lead", "stop").contains("\"block\""));
}
