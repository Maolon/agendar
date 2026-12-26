mod support;

use std::fs;
use std::io::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use agendar_core::model::validate::{grace, limits};

use support::{CliEnv, expect_error, expect_success};

fn write_json(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("serialize")).expect("write json");
    path.to_string_lossy().into_owned()
}

fn declare_project(env: &CliEnv) {
    let project = write_json(
        env,
        "project.json",
        &json!({"title": "Scratch", "brief": "A scratch board.", "goal": "Prove the loop.", "glyph": "radar"}),
    );
    expect_success(
        &env.run(&["project", "declare", "--json", &project]),
        "project declare",
    );
}

fn declare_step(env: &CliEnv, node: &str, depends_on: &[&str]) {
    let mut patch =
        json!({"title": format!("Step {node}"), "slice": node, "demo_kind": "cli_transcript"});
    if !depends_on.is_empty() {
        patch["depends_on"] = json!(depends_on);
    }
    let path = write_json(env, "step.json", &patch);
    expect_success(
        &env.run(&["feature", "declare", "--node", node, "--json", &path]),
        "feature declare",
    );
}

fn start(env: &CliEnv, node: &str) -> String {
    let started = expect_success(
        &env.run(&["progress", "started", "--node", node, "--eta", "30m..1h"]),
        "progress",
    );
    started["data"]["attempt"]
        .as_str()
        .expect("attempt")
        .to_owned()
}

fn ready() -> CliEnv {
    let mut env = CliEnv::new("demo");
    env.init();
    declare_project(&env);
    env
}

fn files_with_ext(dir: &Path, ext: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_with_ext(&path, ext));
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_plain_init_registers_a_generic_session_and_returns_its_prefix() {
    let mut env = CliEnv::new("demo");
    let init = expect_success(&env.run(&["init"]), "init");
    let session = init["data"]["session"]
        .as_str()
        .expect("a session")
        .to_owned();
    let prefix = init["data"]["context_prefix"].as_str().expect("a prefix");
    assert!(prefix.contains(&session), "{prefix}");
    assert!(
        ["--project 'demo'", "--project \"demo\"", "--project demo"]
            .iter()
            .any(|project| prefix.contains(project)),
        "{prefix}"
    );
    let runtime = env.service().runtime().expect("runtime");
    let registered =
        runtime.registered(&agendar_core::model::SessionId::parse(&session).expect("session id"));
    assert_eq!(
        registered.expect("registered").harness,
        agendar_core::model::Harness::Generic
    );
    env.session = session;
    declare_project(&env);

    let bare = CliEnv::new("demo");
    let mut command = bare.command();
    let output = command
        .arg("--vault")
        .arg(&bare.vault)
        .arg("--data-dir")
        .arg(&bare.data)
        .arg("init")
        .output()
        .expect("init");
    let value = expect_success(&output, "init");
    assert!(value["data"].get("session").is_none(), "{value}");
    assert!(
        value["data"]["session_note"]
            .as_str()
            .is_some_and(|note| note.contains("--project")),
        "{value}"
    );
}

#[test]
fn init_help_explains_every_flag() {
    let env = CliEnv::new("demo");
    let output = env
        .command()
        .args(["init", "--help"])
        .output()
        .expect("help");
    let help = String::from_utf8_lossy(&output.stdout);
    for needle in [
        "context_prefix",
        "--harness <HARNESS>",
        "default: generic",
        "--harness-session <ID>",
        "conversation",
        "--pid <PID>",
        "process",
        "--repo <PATH>",
        "linked",
    ] {
        assert!(help.contains(needle), "missing {needle}: {help}");
    }
}

#[test]
fn a_refused_report_leaves_no_blob_in_the_vault() {
    let env = ready();
    let doc = env.root.path().join("audit.html");
    fs::write(&doc, "<h1>Audit</h1>").expect("doc");
    let doc = doc.to_string_lossy().into_owned();
    let before = files_with_ext(&env.vault, "html").len();

    let stranger = ulid::Ulid::generate().to_string();
    let refused = env.run_as(
        &stranger,
        &[
            "report",
            "--kind",
            "finding",
            "--title",
            "Audit",
            "--summary",
            "s",
            "--file",
            &doc,
        ],
    );
    expect_error(&refused, "E_CONTEXT", 3);
    let long = "x".repeat(grace(limits::REPORT_TITLE) + 1);
    expect_error(
        &env.run(&[
            "report",
            "--kind",
            "finding",
            "--title",
            &long,
            "--summary",
            "s",
            "--file",
            &doc,
        ]),
        "E_VALIDATION",
        2,
    );
    expect_error(
        &env.run(&[
            "report",
            "--kind",
            "finding",
            "--title",
            "Audit",
            "--summary",
            "s",
            "--file",
            &doc,
            "--node",
            "no/such",
        ]),
        "E_NOT_FOUND",
        3,
    );
    assert_eq!(
        files_with_ext(&env.vault, "html").len(),
        before,
        "no orphan blob reached the synced Vault"
    );

    expect_error(
        &env.run(&[
            "report",
            "--title",
            "Audit",
            "--summary",
            "s",
            "--file",
            &doc,
        ]),
        "E_USAGE",
        2,
    );
    expect_success(
        &env.run(&[
            "report",
            "--kind",
            "finding",
            "--title",
            "Audit",
            "--summary",
            "s",
            "--file",
            &doc,
        ]),
        "report",
    );
    assert_eq!(files_with_ext(&env.vault, "html").len(), before + 1);
}

#[test]
fn a_gated_start_names_its_upstream_and_settle_never_offers_to_drop_it() {
    let env = ready();
    declare_step(&env, "core/a", &[]);
    declare_step(&env, "core/b", &["core/a"]);

    let refused = expect_error(
        &env.run(&[
            "progress", "started", "--node", "core/b", "--eta", "30m..1h",
        ]),
        "E_POLICY",
        4,
    );
    let message = refused["error"]["message"].as_str().expect("message");
    assert!(message.contains("core/a"), "{message}");
    assert!(message.contains("awaiting_upstream"), "{message}");
    assert!(message.contains("planned"), "{message}");
    assert!(!message.contains("current owner"), "{refused}");

    let settle = expect_success(&env.run(&["settle"]), "settle");
    let candidates: Vec<&str> = settle["data"]["candidates"]
        .as_array()
        .map(|rows| rows.iter().filter_map(|row| row["node"].as_str()).collect())
        .unwrap_or_default();
    assert!(!candidates.contains(&"core/b"), "{settle}");

    let attempt = start(&env, "core/a");
    expect_success(
        &env.run(&[
            "progress",
            "done",
            "--node",
            "core/a",
            "--attempt",
            &attempt,
            "--note",
            "built",
        ]),
        "progress",
    );
    let again = env.run(&[
        "progress", "started", "--node", "core/b", "--eta", "30m..1h",
    ]);
    if again.status.code() != Some(0) {
        let refused = expect_error(&again, "E_POLICY", 4);
        let message = refused["error"]["message"].as_str().expect("message");
        assert!(message.contains("core/a"), "{message}");
        assert!(
            message.contains("review") || message.contains("accept"),
            "{message}"
        );
        assert!(!message.contains("current owner"), "{message}");
    }
}

#[test]
fn settle_lists_an_open_question_on_a_step_its_agent_finished() {
    let env = ready();
    declare_step(&env, "core/a", &[]);
    let attempt = start(&env, "core/a");
    let asked = expect_success(
        &env.run(&[
            "ask",
            "--node",
            "core/a",
            "--question",
            "Which store?",
            "--option",
            "SQLite: one file",
            "--option",
            "JSON lines: diffable",
        ]),
        "ask",
    );
    let ask_id = asked["data"]["ask_id"].as_str().expect("ask").to_owned();
    let done = env.run(&[
        "progress",
        "done",
        "--node",
        "core/a",
        "--attempt",
        &attempt,
        "--note",
        "built",
    ]);
    if done.status.code() != Some(0) {
        return;
    }
    let settle = expect_success(&env.run(&["settle"]), "settle");
    let questions = settle["data"]["questions"]
        .as_array()
        .expect("questions listed");
    assert!(
        questions.iter().any(|row| row["ask"] == ask_id.as_str()),
        "{settle}"
    );
    assert!(
        settle["data"]["open"]
            .as_str()
            .unwrap_or_default()
            .contains("question"),
        "{settle}"
    );
}

#[test]
fn should_wait_counts_only_this_sessions_questions_and_assume_never_waits() {
    let mut env = ready();
    declare_step(&env, "core/a", &[]);
    declare_step(&env, "core/b", &[]);
    let quick = |node: &str, mode: &str| {
        vec![
            "ask".to_owned(),
            "--node".to_owned(),
            node.to_owned(),
            "--mode".to_owned(),
            mode.to_owned(),
            "--question".to_owned(),
            "Which store?".to_owned(),
            "--option".to_owned(),
            "SQLite: one file".to_owned(),
            "--option".to_owned(),
            "JSON lines: diffable".to_owned(),
        ]
    };
    let args = quick("core/a", "ask");
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let theirs = expect_success(&env.run(&refs), "ask");
    let their_ask = theirs["data"]["ask_id"].as_str().expect("ask").to_owned();

    env.init();
    let args = quick("core/b", "ask");
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mine = expect_success(&env.run(&refs), "ask");
    let waiting: Vec<&str> = mine["data"]["waiting_on"]
        .as_array()
        .expect("waiting_on")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(waiting, [mine["data"]["ask_id"].as_str().expect("id")]);
    assert!(!waiting.contains(&their_ask.as_str()), "{mine}");

    declare_step(&env, "core/c", &[]);
    let args = quick("core/c", "assume");
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let assumed = expect_success(&env.run(&refs), "ask");
    if assumed["data"]["effective_mode"] == "assume" {
        assert_eq!(assumed["data"]["should_wait"], false, "{assumed}");
        assert!(assumed["data"]["receipt_id"].is_string(), "{assumed}");
    }
}

#[test]
fn a_replayed_request_says_so() {
    let env = ready();
    declare_step(&env, "core/a", &[]);
    let args = [
        "--request-id",
        "start-a-1",
        "progress",
        "started",
        "--node",
        "core/a",
        "--eta",
        "30m..1h",
    ];
    let first = expect_success(&env.run(&args), "progress");
    assert!(first["data"].get("replayed").is_none(), "{first}");
    let again = expect_success(&env.run(&args), "progress");
    assert_eq!(again["data"]["replayed"], true, "{again}");
    assert_eq!(again["data"]["attempt"], first["data"]["attempt"]);
}

#[test]
fn text_limits_agree_across_help_schema_and_validation() {
    let env = CliEnv::new("demo");
    let help = |args: &[&str]| {
        String::from_utf8_lossy(&env.command().args(args).output().expect("help").stdout)
            .into_owned()
    };
    let ask = help(&["ask", "--help"]);
    for (soft, what) in [
        (limits::CARD_QUESTION, "question"),
        (limits::CARD_WHY_NOW, "why"),
    ] {
        assert!(
            ask.contains(&format!(
                "≤{soft} characters; up to {} accepted",
                grace(soft)
            )),
            "{what}: {ask}"
        );
    }
    assert!(
        ask.contains(&format!("label ≤{}", limits::OPTION_LABEL)),
        "{ask}"
    );
    let declare = help(&["project", "declare", "--help"]);
    assert!(
        declare.contains(&format!("≤{}", limits::PROJECT_TITLE)),
        "{declare}"
    );
    let pulse = help(&["pulse", "--help"]);
    assert!(
        pulse.contains(&format!("≤{}", limits::PULSE_MESSAGE)),
        "{pulse}"
    );

    let card = expect_success(
        &env.command()
            .args(["schema", "card"])
            .output()
            .expect("schema"),
        "schema",
    );
    assert_eq!(card["data"]["limits"]["question"], limits::CARD_QUESTION);
    let project = expect_success(
        &env.command()
            .args(["schema", "project"])
            .output()
            .expect("schema"),
        "schema",
    );
    assert_eq!(project["data"]["limits"]["title"], limits::PROJECT_TITLE);
    let delivery = expect_success(
        &env.command()
            .args(["schema", "delivery"])
            .output()
            .expect("schema"),
        "schema",
    );
    assert!(
        delivery["data"]["example"]["demos"].is_array(),
        "{delivery}"
    );
    assert!(
        delivery["data"]["enums"]["criteria[].status"].is_array(),
        "{delivery}"
    );
}

#[test]
fn json_inputs_report_every_missing_field_by_pointer_and_options_inherit() {
    let env = ready();
    declare_step(&env, "core/a", &[]);
    let card: Value =
        serde_json::from_slice(&fs::read(CliEnv::fixture("ask.json")).expect("fixture"))
            .expect("card");

    let mut broken = card.clone();
    broken.as_object_mut().expect("object").remove("why_now");
    broken["options"][0]
        .as_object_mut()
        .expect("option")
        .remove("label");
    let path = write_json(&env, "broken.json", &broken);
    let refused = expect_error(
        &env.run(&["ask", "--node", "core/a", "--json", &path]),
        "E_VALIDATION",
        2,
    );
    assert_eq!(refused["error"]["field"], "/why_now", "{refused}");
    let message = refused["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("/why_now") && message.contains("/options/0/label"),
        "{message}"
    );

    let mut inherited = card.clone();
    for option in inherited["options"].as_array_mut().expect("options") {
        let option = option.as_object_mut().expect("option");
        option.remove("reversibility");
        option.remove("external");
    }
    let path = write_json(&env, "inherit.json", &inherited);
    expect_success(
        &env.run(&["ask", "--node", "core/a", "--json", &path]),
        "ask",
    );

    let path = write_json(&env, "step.json", &json!({"title": "Only a title"}));
    let refused = expect_error(
        &env.run(&["feature", "declare", "--node", "core/new", "--json", &path]),
        "E_VALIDATION",
        2,
    );
    assert_eq!(refused["error"]["field"], "/slice", "{refused}");
    let message = refused["error"]["message"].as_str().expect("message");
    assert!(
        message.contains("slice") && message.contains("demo_kind"),
        "{message}"
    );
    assert!(!message.contains("missing: title"), "{message}");
}

#[test]
fn documented_rules_are_enforced_in_code() {
    let env = ready();
    let refused = expect_error(
        &env.run(&["project", "declare", "--title", "Another name"]),
        "E_POLICY",
        4,
    );
    assert_eq!(refused["error"]["field"], "/title", "{refused}");
    expect_success(
        &env.run(&[
            "project", "declare", "--title", "Scratch", "--glyph", "server",
        ]),
        "project declare",
    );

    declare_step(&env, "core/a", &[]);
    let attempt = start(&env, "core/a");
    let pulses = env.count_kind("pulse");
    let refused = expect_error(
        &env.run(&[
            "pulse",
            "--node",
            "core/a",
            "--attempt",
            &attempt,
            "--message",
            "progress",
            "--boundary",
            "--evidence-ref",
            "ticket:123",
        ]),
        "E_VALIDATION",
        2,
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("ticket")
    );
    assert_eq!(env.count_kind("pulse"), pulses);

    let opened = expect_success(
        &env.run(&[
            "mail",
            "open",
            "--subject",
            "Plan: split sync",
            "--tag",
            "plan",
            "--message",
            "A draft.",
        ]),
        "mail open",
    );
    let thread = opened["data"]["thread_id"].as_str().expect("thread");
    let refused = expect_error(&env.run(&["mail", "ack", "--thread", thread]), "E_USAGE", 2);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("has not written"),
        "{refused}"
    );

    let refused = expect_error(&env.run(&["pulse", "--bogus"]), "E_USAGE", 2);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("--bogus"),
        "{refused}"
    );

    let help = env
        .command()
        .args(["mail", "--help"])
        .output()
        .expect("help");
    assert!(String::from_utf8_lossy(&help.stdout).contains("opened by either side"));
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        found.push(path.clone());
        if path.is_dir() {
            found.extend(walk(&path));
        }
    }
    found
}

#[test]
fn the_mcp_server_forwards_its_vault_data_dir_and_project_to_every_call() {
    let env = CliEnv::new("isolated");
    let elsewhere = env.root.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("folder");
    let mut command = env.command();
    command
        .current_dir(&elsewhere)
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .arg("--project")
        .arg("isolated")
        .args(["mcp", "--harness", "generic"])
        .env("AGENDAR_HARNESS_SESSION", "generic-isolated-1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("spawn mcp");
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "declare_project", "arguments": {"title": "Isolated", "brief": "A scratch Vault.", "goal": "Stay isolated."}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "board", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "pulse", "arguments": {"node": "core/wake", "attempt": "00000000000000000000000001"}}}),
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "no_such_tool", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "declare_project", "arguments": {"title": "Renamed"}}}),
    ];
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for message in &messages {
            writeln!(stdin, "{message}").expect("write");
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }
    let output = child.wait_with_output().expect("mcp");
    let responses: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    let by_id = |id: i64| {
        responses
            .iter()
            .find(|response| response["id"] == id)
            .unwrap_or_else(|| panic!("no response {id}: {responses:?}"))
            .clone()
    };
    let text = |id: i64| -> Value {
        let text = by_id(id)["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .to_owned();
        serde_json::from_str(&text).unwrap_or(Value::String(text))
    };
    let tools: Vec<String> = by_id(2)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
        .collect();
    for name in ["deliver", "withdraw", "verify", "mail_resolve"] {
        assert!(tools.contains(&name.to_owned()), "{name} listed: {tools:?}");
    }

    assert_eq!(by_id(3)["result"]["isError"], false, "{}", by_id(3));
    assert_eq!(by_id(4)["result"]["isError"], false, "{}", by_id(4));
    assert_eq!(
        text(4)["data"]["project"]["slug"],
        "isolated",
        "{}",
        text(4)
    );
    let state = env
        .service()
        .export_state(agendar_core::vault::Clock::now(
            &agendar_core::vault::SystemClock,
        ))
        .expect("state");
    let slug = agendar_core::model::ProjectSlug::parse("isolated").expect("slug");
    assert_eq!(
        state.projects[&slug].summary.title, "Isolated",
        "declared in the scratch Vault"
    );

    let missing = text(5);
    assert_eq!(missing["error"]["code"], "E_VALIDATION", "{missing}");
    assert_eq!(missing["error"]["field"], "/message", "{missing}");
    assert!(
        missing["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("`message`")
    );
    let unknown = text(6);
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Unknown tool")
    );

    let renamed = text(7);
    assert_eq!(renamed["error"]["code"], "E_POLICY", "{renamed}");
    assert_eq!(renamed["error"]["tool"], "declare_project", "{renamed}");

    let project_events: Vec<_> = walk(&env.vault)
        .into_iter()
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .collect();
    assert!(!project_events.is_empty(), "events in the scratch Vault");
    let leaked: Vec<_> = walk(&env.home)
        .into_iter()
        .filter(|path| path.to_string_lossy().to_lowercase().contains("agendar"))
        .collect();
    assert!(leaked.is_empty(), "nothing written under HOME: {leaked:?}");
    let runtime = env.service().runtime().expect("runtime");
    assert!(
        runtime
            .sessions
            .values()
            .any(|session| session.harness_session_id == "generic-isolated-1"),
        "the server's session is registered in the scratch data dir"
    );
}
