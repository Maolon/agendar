mod support;

use std::fs;
use std::io::Write as _;

use serde_json::{Value, json};

use agendar_core::model::{EventId, MAX_UNREAD_AGENT_THREADS, ProjectSlug};
use support::{CliEnv, expect_error, expect_success};

fn declare(env: &CliEnv) {
    let path = env.root.path().join("project.json");
    fs::write(
        &path,
        serde_json::to_vec(
            &json!({"title": "Open", "brief": "Scratch.", "goal": "Plans.", "glyph": "radar"}),
        )
        .expect("json"),
    )
    .expect("write");
    expect_success(
        &env.run(&["project", "declare", "--json", path.to_str().expect("path")]),
        "project declare",
    );
}

fn setup(name: &str) -> CliEnv {
    let mut env = CliEnv::new(name);
    env.init();
    declare(&env);
    env
}

fn open(env: &CliEnv, subject: &str, message: &str, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["mail", "open", "--subject", subject, "--message", message];
    args.extend_from_slice(extra);
    env.run(&args)
}

fn settle(env: &CliEnv) -> Value {
    let settled = expect_success(&env.run(&["settle"]), "settle");
    settled["data"].clone()
}

#[test]
fn universal_attachments_round_trip_binary_and_route_text_to_preview() {
    let env = setup("filemail");
    let file = env.root.path().join("数据 1.xlsx");
    let text = env.root.path().join("notes.MD");
    fs::write(&file, [0, 255]).unwrap();
    fs::write(&text, "# Notes").unwrap();
    let opened = expect_success(
        &open(
            &env,
            "Files",
            "",
            &[
                "--tag",
                "plan",
                "--file",
                file.to_str().unwrap(),
                "--file",
                text.to_str().unwrap(),
            ],
        ),
        "mail open",
    );
    let id = opened["data"]["thread_id"].as_str().unwrap();
    let read = expect_success(&env.run(&["mail", "read", "--thread", id]), "mail read");
    let items = &read["data"]["thread"]["messages"][0]["artifacts"];
    assert_eq!(items[0]["kind"], "file");
    assert_eq!(items[0]["name"], "数据 1.xlsx");
    assert_eq!(items[0]["blob"]["ext"], "bin");
    assert_eq!(items[1]["kind"], "report");
    assert_eq!(items[1]["blob"]["ext"], "md");
    assert_eq!(
        fs::read(read["data"]["artifact_files"][0]["path"].as_str().unwrap()).unwrap(),
        [0, 255]
    );
}

#[test]
fn an_agent_opens_a_plan_thread_with_a_report_and_owes_nothing() {
    let env = setup("mailopen");
    let before = settle(&env);
    let draft = env.root.path().join("sync-plan.md");
    fs::write(&draft, "# Sync plan\n\n1. Split the engine.\n").expect("md");

    let opened = expect_success(
        &open(
            &env,
            "Plan: split the sync engine",
            "",
            &[
                "--report",
                draft.to_str().expect("path"),
                "--tag",
                "plan",
                "--request-id",
                "open-plan-1",
            ],
        ),
        "mail open",
    );
    let data = &opened["data"];
    assert_eq!(data["subject"], "Plan: split the sync engine");
    assert_eq!(data["tags"], json!(["plan"]));
    assert_eq!(data["status"], "open");
    assert_eq!(data["target_session"], env.session.as_str());
    let thread = data["thread_id"].as_str().expect("thread").to_owned();

    let again = expect_success(
        &open(
            &env,
            "Plan: split the sync engine",
            "",
            &[
                "--report",
                draft.to_str().expect("path"),
                "--tag",
                "plan",
                "--request-id",
                "open-plan-1",
            ],
        ),
        "mail open",
    );
    assert_eq!(unreplayed(again["data"].clone()), opened["data"]);
    assert_eq!(env.count_kind("mail.posted"), 1);
    assert_eq!(env.count_kind("mail.tagged"), 1);
    assert_eq!(env.count_kind("decision.asked"), 0, "no decision");

    let read = expect_success(
        &env.run(&["mail", "read", "--thread", &thread]),
        "mail read",
    );
    let root = &read["data"]["thread"]["messages"][0];
    assert_eq!(root["body"], "");
    assert_eq!(root["author"]["role"], "agent");
    assert_eq!(root["artifacts"][0]["kind"], "report");
    assert_eq!(root["artifacts"][0]["title"], "sync-plan");
    assert_eq!(read["data"]["thread"]["needs_agent_ack"], false);
    assert_eq!(read["data"]["thread"]["needs_human_read"], true);

    let inbox = expect_success(&env.run(&["inbox"]), "inbox");
    assert_eq!(inbox["data"]["mail"], json!([]));
    assert_eq!(settle(&env), before);
    assert!(opened.get("debt").is_none(), "{opened}");

    let service = env.service();
    let project = ProjectSlug::parse(&env.project).expect("project");
    service
        .mail_post_human(
            &project,
            Some(&EventId::parse(&thread).expect("id")),
            None,
            None,
            None,
            "Go with the split, but keep one writer.".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human reply");
    let inbox = expect_success(&env.run(&["inbox"]), "inbox");
    assert_eq!(inbox["data"]["mail"][0]["thread_id"], thread.as_str());
}

#[test]
fn a_choice_needs_an_ask_card_and_force_is_the_escape_hatch() {
    let env = setup("mailopenguard");
    for message in [
        "Should I go with Option A or Option B?",
        "如需优化（例如：① 卡片补显；② 降级静音），直接回复方案偏好即可。",
    ] {
        let refused = expect_error(
            &open(&env, "Choice", message, &["--tag", "question"]),
            "E_USAGE",
            2,
        );
        assert_eq!(refused["error"]["field"], "/message");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap_or_default()
                .contains("without a decision card"),
            "{refused}"
        );
        let hint = refused["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("agendar ask --node"), "{hint}");
        assert!(hint.contains("--ask <ASK_ID>"), "{hint}");
        assert!(hint.contains("non-blocking"), "{hint}");
        assert!(hint.contains("--force"), "{hint}");
    }
    assert_eq!(env.count_kind("mail.posted"), 0, "nothing was written");

    expect_success(
        &open(
            &env,
            "Choice",
            "Should I go with Option A or Option B?",
            &["--tag", "question", "--force"],
        ),
        "mail open",
    );
    expect_success(
        &open(
            &env,
            "Findings",
            "Audit done: 1. cache is cold 2. index rebuilt.",
            &["--tag", "bug"],
        ),
        "mail open",
    );
    assert_eq!(env.count_kind("mail.posted"), 2);
}

#[test]
fn flags_and_the_unread_cap_fail_cleanly() {
    let env = setup("mailopencap");
    let missing = env.run(&["mail", "open", "--subject", "Plan", "--message", "x"]);
    assert_eq!(missing.status.code(), Some(2), "clap usage error");
    let blank = expect_error(
        &open(&env, "  ", "x", &["--tag", "plan"]),
        "E_VALIDATION",
        2,
    );
    assert_eq!(blank["error"]["field"], "/subject");
    let new_tag = expect_error(
        &open(&env, "Plan", "x", &["--tag", "plan", "--tag", "sync"]),
        "E_USAGE",
        2,
    );
    assert_eq!(new_tag["error"]["field"], "/tag");
    assert!(
        new_tag["error"]["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("--new-tag")
    );
    let empty = expect_error(
        &open(&env, "Plan", "", &["--tag", "plan"]),
        "E_VALIDATION",
        2,
    );
    assert_eq!(empty["error"]["field"], "/body");
    assert_eq!(env.count_kind("mail.posted"), 0);

    for n in 0..MAX_UNREAD_AGENT_THREADS {
        expect_success(
            &open(
                &env,
                &format!("Finding {n}"),
                "Side note.",
                &["--tag", "bug", "--tag", "sync", "--new-tag"],
            ),
            "mail open",
        );
    }
    let capped = expect_error(
        &open(&env, "One more", "x", &["--tag", "bug"]),
        "E_BUDGET",
        4,
    );
    assert!(
        capped["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("still unread by the human"),
        "{capped}"
    );
    assert!(
        capped["error"]["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("mail reply --thread")
    );
    expect_success(
        &open(&env, "Urgent", "x", &["--tag", "bug", "--force"]),
        "mail open",
    );
    assert_eq!(env.count_kind("mail.posted"), MAX_UNREAD_AGENT_THREADS + 1);
}

#[test]
fn the_mcp_mail_open_tool_opens_a_thread() {
    let env = setup("mcpopen");
    let mut command = env.command();
    command
        .args(["mcp", "--harness", "pi"])
        .env("AGENDAR_VAULT", &env.vault)
        .env("AGENDAR_DATA_DIR", &env.data)
        .env("AGENDAR_HARNESS_SESSION", "pi-open-1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("spawn mcp");
    let open = |id: i64, arguments: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": "mail_open", "arguments": arguments}});
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "pi", "version": "1.5.0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        open(
            3,
            json!({"subject": "RFC: wake modes", "message": "A draft to discuss.", "tags": ["plan"], "request_id": "rfc-1"}),
        ),
        open(
            4,
            json!({"subject": "RFC: wake modes", "message": "A draft to discuss.", "tags": ["plan"], "request_id": "rfc-1"}),
        ),
        open(
            5,
            json!({"subject": "Pick", "message": "Should I go with Option A or Option B?", "tags": ["question"]}),
        ),
        open(6, json!({"subject": "No tags", "message": "x", "tags": []})),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "inbox", "arguments": {}}}),
    ];
    let mut responses: Vec<Value> = Vec::new();
    {
        use std::io::{BufRead, BufReader};
        let mut stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let mut reader = BufReader::new(stdout);
        for message in &messages {
            writeln!(stdin, "{message}").expect("write");
            stdin.flush().expect("flush");
            if message.get("id").is_some() {
                let mut line = String::new();
                reader.read_line(&mut line).expect("read response");
                responses.push(serde_json::from_str(line.trim()).expect("json line"));
            }
        }
    }
    let status = child.wait().expect("mcp");
    assert!(status.success(), "mcp exited with {status}");
    let by_id = |id: i64| {
        responses
            .iter()
            .find(|response| response["id"] == id)
            .unwrap_or_else(|| panic!("no response {id}: {responses:?}"))
            .clone()
    };
    let instructions = by_id(1)["result"]["instructions"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(instructions.contains("`mail_open`"), "{instructions}");
    let tools = by_id(2)["result"]["tools"].clone();
    let tool = tools
        .as_array()
        .expect("tools")
        .iter()
        .find(|tool| tool["name"] == "mail_open")
        .expect("mail_open listed")
        .clone();
    assert_eq!(tool["inputSchema"]["required"], json!(["subject", "tags"]));

    let envelope = |id: i64| -> Value {
        let response = by_id(id);
        assert_eq!(response["result"]["isError"], false, "{response}");
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("text");
        serde_json::from_str(text).expect("cli envelope")
    };
    let first = envelope(3);
    assert_eq!(first["data"]["tags"], json!(["plan"]));
    assert_eq!(
        unreplayed(envelope(4)["data"].clone()),
        first["data"],
        "request_id replays"
    );
    assert_eq!(by_id(5)["result"]["isError"], true, "a choice needs asks");
    assert!(
        by_id(5)["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("without a decision card")
    );
    assert_eq!(by_id(6)["result"]["isError"], true, "tags are required");
    assert_eq!(envelope(7)["data"]["mail"], json!([]), "no inbox debt");
    assert_eq!(env.count_kind("mail.posted"), 1);
}

fn unreplayed(mut value: serde_json::Value) -> serde_json::Value {
    assert_eq!(value["replayed"], true, "a replay says so: {value}");
    value.as_object_mut().expect("object").remove("replayed");
    value
}
