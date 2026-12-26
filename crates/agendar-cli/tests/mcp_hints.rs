#![forbid(unsafe_code)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use agendar_core::model::{EventId, HandoffAction, NodePath, ProjectSlug, ReviewVerdict};
use serde_json::{Value, json};
use support::CliEnv;

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    id: u64,
}

impl Mcp {
    fn start(env: &CliEnv) -> Self {
        let mut child = env
            .command()
            .arg("--vault")
            .arg(&env.vault)
            .arg("--data-dir")
            .arg(&env.data)
            .arg("--project")
            .arg(&env.project)
            .args(["mcp", "--harness", "generic"])
            .env("AGENDAR_HARNESS_SESSION", "generic-hints")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin,
            stdout,
            id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let message = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        writeln!(self.stdin, "{message}").expect("write");
        let mut line = String::new();
        self.stdout.read_line(&mut line).expect("read");
        let reply: Value = serde_json::from_str(&line).expect("reply");
        reply["result"].clone()
    }

    fn call(&mut self, tool: &str, arguments: &Value) -> (bool, Value) {
        let result = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let text = result["content"][0]["text"].as_str().expect("text");
        (
            result["isError"] == false,
            serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
        )
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Probe {
    env: CliEnv,
    mcp: Mcp,
    hints: BTreeMap<String, Value>,
    probed: BTreeSet<String>,
    wrong: Vec<String>,
    wrote: BTreeSet<String>,
}

impl Probe {
    fn hint(&self, tool: &str, name: &str) -> bool {
        self.hints[tool][name].as_bool().expect("boolean hint")
    }

    fn setup(&mut self, tool: &str, arguments: Value) -> Value {
        let (ok, value) = self.mcp.call(tool, &arguments);
        assert!(ok, "{tool}: {value}");
        value["data"].clone()
    }

    fn twice(&mut self, tool: &str, arguments: Value) -> Value {
        let before = self.env.event_lines().len();
        let (ok, value) = self.mcp.call(tool, &arguments);
        let once = self.env.event_lines().len();
        let waited = matches!(tool, "wait" | "mail_wait") && value["error"]["code"] == "E_TIMEOUT";
        assert!(ok || waited, "{tool}: {value}");
        let (_, again) = self.mcp.call(tool, &arguments);
        let repeated = self.env.event_lines().len();
        if repeated > before {
            self.wrote.insert(tool.to_owned());
        }
        if self.hint(tool, "readOnlyHint") && once != before {
            self.wrong.push(format!("{tool} is read-only but wrote"));
        }
        if self.hint(tool, "idempotentHint") != (repeated == once) {
            self.wrong.push(format!(
                "{tool} wrote {} on repeat: {again}",
                repeated - once
            ));
        }
        self.probed.insert(tool.to_owned());
        value["data"].clone()
    }
}

fn step(node: &str) -> Value {
    json!({"node": node, "title": node, "slice": "One slice.", "demo_kind": "cli_transcript"})
}

#[test]
fn every_hint_matches_what_the_tool_does_to_the_vault() {
    let mut env = CliEnv::new("hints");
    env.init();
    let mut mcp = Mcp::start(&env);
    mcp.request("initialize", json!({"protocolVersion": "2025-06-18"}));
    let listed = mcp.request("tools/list", json!({}));
    let hints: BTreeMap<String, Value> = listed["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| {
            let name = tool["name"].as_str().expect("name").to_owned();
            (name, tool["annotations"].clone())
        })
        .collect();
    for (tool, hint) in &hints {
        for name in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(hint[name].is_boolean(), "{tool} has no {name}");
        }
        assert_eq!(hint["openWorldHint"], false, "{tool}");
        assert!(
            hint["readOnlyHint"] == false || hint["destructiveHint"] == false,
            "{tool}"
        );
    }
    let mut probe = Probe {
        env,
        mcp,
        hints,
        probed: BTreeSet::new(),
        wrong: Vec::new(),
        wrote: BTreeSet::new(),
    };
    probe.setup("board", json!({}));

    probe.twice(
        "declare_project",
        json!({"title": "Hints", "brief": "b", "goal": "g"}),
    );
    probe.twice("declare_step", step("a/one"));
    for node in ["a/two", "a/three", "a/four", "a/five"] {
        probe.setup("declare_step", step(node));
    }
    for tool in [
        "board",
        "settle",
        "inbox",
        "mail_list",
        "mail_tags",
        "mail_handoff_list",
    ] {
        probe.twice(tool, json!({}));
    }
    probe.twice("schema", json!({"kind": "card"}));

    probe.twice("start", json!({"node": "a/one", "eta": "10m..20m"}));
    let start = |probe: &mut Probe, node: &str| {
        let data = probe.setup("start", json!({"node": node, "eta": "10m..20m"}));
        data["attempt"].as_str().expect("attempt").to_owned()
    };
    let two = start(&mut probe, "a/two");
    probe.twice(
        "pulse",
        json!({"node": "a/two", "attempt": two, "message": "m", "boundary": true}),
    );
    probe.twice(
        "point",
        json!({"node": "a/two", "attempt": two, "update": {"kind": "report", "report": {
            "choice": "c", "reason": "r", "next": "n", "consequence": "q", "costly": false}}}),
    );
    probe.twice(
        "done",
        json!({"node": "a/two", "attempt": two, "note": "Finished."}),
    );
    probe.twice("drop", json!({"node": "a/three", "note": "Not needed."}));

    let question = json!({"question": "Which?", "options": ["A: x", "B: y"], "recommend": 1});
    let ask = probe.twice("ask", question.clone())["ask_id"].clone();
    probe.twice("wait", json!({"ask_id": ask, "timeout": "1s"}));
    probe.twice("withdraw", json!({"ask_id": ask, "reason": "Moot."}));
    let ask = probe.setup("ask", question)["ask_id"].clone();
    let answer = probe.env.answer(ask.as_str().expect("ask"), "a");
    probe.twice("wait", json!({"ask_id": ask, "timeout": "1s"}));
    probe.twice("inbox", json!({}));
    probe.twice("ack", json!({"answer_id": answer}));

    probe.twice(
        "resource",
        json!({"change": {"meter": "m1", "reason": "r", "action": {"kind": "declare",
            "label": "L", "unit": "CU", "window": "lifetime", "access": "CLI", "capability": "x"}}}),
    );

    let four = start(&mut probe, "a/four");
    let five = start(&mut probe, "a/five");
    let host = probe.env.host.clone();
    probe.twice(
        "verify",
        json!({"node": "a/five", "attempt": five, "evidence": [{"criterion": "works",
            "status": "passed", "claim": "agent_says",
            "evidence": {"host": host, "sha256": "0".repeat(64), "ext": "txt", "bytes": 3}}]}),
    );
    let body = probe.env.repo.join("brief.txt");
    std::fs::write(&body, "It works.").expect("demo");
    let report = probe.env.repo.join("report.md");
    std::fs::write(&report, "# Report").expect("report");
    let delivered = probe.twice(
        "deliver",
        json!({"node": "a/four", "attempt": four, "delivery": {"name": "Four",
            "demos": [{"kind": "cli_transcript", "body": {"file": body, "ext": "txt"}}],
            "criteria": [], "disclosure": {"proven": ["p"], "not_proven_yet": [], "faked_for_now": []}}}),
    );
    let delivered = delivered["event_id"].clone();
    probe
        .env
        .service()
        .review_delivery(
            &ProjectSlug::parse("hints").expect("project"),
            &NodePath::parse("a/four").expect("node"),
            &EventId::parse(delivered.as_str().expect("delivery")).expect("delivery id"),
            ReviewVerdict::Accept,
            None,
            None,
            Vec::new(),
            Vec::new(),
        )
        .expect("review");
    probe.twice("wait", json!({"delivery_id": delivered, "timeout": "1s"}));
    probe.twice(
        "report",
        json!({"title": "T", "summary": "s", "file": report, "kind": "finding", "domain": "code"}),
    );

    let thread = |probe: &mut Probe, subject: &str| {
        let data = probe.setup(
            "mail_open",
            json!({"subject": subject, "tags": ["plan"], "message": "m"}),
        );
        data["thread_id"].as_str().expect("thread").to_owned()
    };
    let one = probe.twice(
        "mail_open",
        json!({"subject": "S", "tags": ["plan"], "message": "m"}),
    )["thread_id"]
        .clone();
    let other = thread(&mut probe, "Other");
    probe.twice("mail_read", json!({"thread_id": one}));
    probe.twice("mail_wait", json!({"timeout": "1s"}));
    probe.twice("mail_reply", json!({"thread_id": one, "message": "more"}));
    probe.twice("mail_tag", json!({"thread_id": one, "tags": ["question"]}));
    probe.twice(
        "mail_tag_merge",
        json!({"from": ["question"], "to": "plan"}),
    );
    let handoff = probe.twice(
        "mail_handoff_send",
        json!({"thread_id": one, "message": "Take this.", "to_project": "hints", "to_thread": other}),
    );
    let handoff = handoff["handoff_id"].clone();
    let project = ProjectSlug::parse("hints").expect("project");
    let handoff_id = EventId::parse(handoff.as_str().expect("handoff")).expect("handoff id");
    probe
        .env
        .service()
        .mail_handoff_human(&project, &handoff_id, HandoffAction::Approve, None, None)
        .expect("approve");
    probe.twice("mail_handoff_ack", json!({"handoff_id": handoff}));
    probe.twice("mail_handoff_complete", json!({"handoff_id": handoff}));
    let human = probe
        .env
        .service()
        .mail_post_human(
            &project,
            None,
            Some("From the owner".to_owned()),
            None,
            None,
            "Look at this.".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human post")
        .thread_id;
    probe.twice(
        "mail_ack",
        json!({"thread_id": human.as_str(), "emoji": "👀"}),
    );
    probe.twice("mail_resolve", json!({"thread_id": one}));

    let quiet: Vec<&String> = probe
        .hints
        .keys()
        .filter(|tool| !probe.wrote.contains(*tool) && !probe.hint(tool, "readOnlyHint"))
        .collect();
    assert_eq!(
        quiet,
        ["board", "mail_read", "mail_wait", "settle"],
        "these write only files on this computer"
    );
    let hinted = |name: &str| -> Vec<&String> {
        let tools = probe.hints.keys();
        tools.filter(|tool| probe.hint(tool, name)).collect()
    };
    assert_eq!(
        hinted("readOnlyHint"),
        ["mail_handoff_list", "mail_list", "mail_tags", "schema"]
    );
    assert_eq!(
        hinted("destructiveHint"),
        [
            "board",
            "drop",
            "mail_tag",
            "mail_tag_merge",
            "resource",
            "withdraw"
        ]
    );
    assert!(probe.wrong.is_empty(), "{:#?}", probe.wrong);
    let unprobed: Vec<&String> = probe
        .hints
        .keys()
        .filter(|tool| !probe.probed.contains(*tool))
        .collect();
    assert!(unprobed.is_empty(), "never measured: {unprobed:?}");
}

#[test]
fn board_is_not_read_only_because_out_replaces_a_file() {
    let mut env = CliEnv::new("hints");
    env.init();
    let kept = env.repo.join("notes.json");
    std::fs::write(&kept, "mine").expect("file");
    let mut mcp = Mcp::start(&env);
    let (ok, value) = mcp.call("board", &json!({"out": kept}));
    assert!(ok, "{value}");
    assert_ne!(std::fs::read_to_string(&kept).expect("file"), "mine");
    let listed = mcp.request("tools/list", json!({}));
    let tools = listed["tools"].as_array().expect("tools");
    let board = tools.iter().find(|tool| tool["name"] == "board");
    let hints = &board.expect("board")["annotations"];
    assert_eq!(hints["readOnlyHint"], false);
    assert_eq!(hints["destructiveHint"], true);
}
