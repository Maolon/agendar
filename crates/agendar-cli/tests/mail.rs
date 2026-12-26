mod support;

use std::fs;
use std::io::Write;
use std::process::Output;

use serde_json::{Value, json};

use agendar_core::model::{BlobExt, EventId, MailAttachment, ProjectSlug};
use agendar_core::vault::blobs::put_blob;
use support::{CliEnv, expect_error, expect_success};

const HARNESS: &str = "harness-mail";

fn write_json(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("json")).expect("write");
    path.to_string_lossy().into_owned()
}

fn declare(env: &CliEnv, session: &str) {
    let project = write_json(
        env,
        "project.json",
        &json!({"title": "Mail", "brief": "Scratch.", "goal": "Threads.", "glyph": "radar"}),
    );
    expect_success(
        &env.run_as(session, &["project", "declare", "--json", &project]),
        "project declare",
    );
}

fn human_thread(env: &CliEnv, body: &str) -> EventId {
    let service = env.service();
    let project = ProjectSlug::parse(&env.project).expect("project");
    let bytes = b"\x89PNG\r\n\x1a\nscreenshot";
    let blob = put_blob(
        service.vault(),
        service.local(),
        &project,
        service.host(),
        BlobExt::Png,
        &mut &bytes[..],
    )
    .expect("blob");
    service
        .mail_post_human(
            &project,
            None,
            Some("Header".to_owned()),
            None,
            None,
            body.to_owned(),
            vec![MailAttachment {
                blob,
                caption: Some("circled".to_owned()),
            }],
            Vec::new(),
        )
        .expect("human post")
        .thread_id
}

#[test]
fn an_agent_reads_acks_and_answers_human_mail() {
    let mut env = CliEnv::new("mail");
    env.init();
    let session = env.session.clone();
    declare(&env, &session);
    let thread = human_thread(&env, "The header overlaps the logo");

    let inbox = expect_success(&env.run(&["inbox"]), "inbox");
    let mail = inbox["data"]["mail"].as_array().expect("mail list");
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0]["thread_id"], thread.as_str());
    assert_eq!(mail[0]["subject"], "Header");
    assert_eq!(mail[0]["preview"], "The header overlaps the logo");
    assert!(
        mail[0]["read"]
            .as_str()
            .expect("read hint")
            .ends_with(&format!("mail read --thread {thread}"))
    );
    assert!(
        inbox["data"]["packets"].is_array(),
        "packets stay as they were"
    );

    let listed = expect_success(&env.run(&["mail", "list"]), "mail list");
    assert_eq!(listed["data"]["threads"][0]["needs_agent_ack"], true);

    let read = expect_success(
        &env.run(&["mail", "read", "--thread", thread.as_str()]),
        "mail read",
    );
    let image = &read["data"]["images"][0];
    assert_eq!(image["caption"], "circled");
    let path = image["path"].as_str().expect("image path");
    assert!(std::path::Path::new(path).is_file(), "{path}");

    let acked = expect_success(
        &env.run(&[
            "mail",
            "ack",
            "--thread",
            thread.as_str(),
            "--request-id",
            "ack-header",
        ]),
        "mail ack",
    );
    assert_eq!(acked["data"]["emoji"], "👍");
    let inbox = expect_success(&env.run(&["inbox"]), "inbox");
    assert_eq!(inbox["data"]["mail"], json!([]), "an acked thread is taken");

    let shot = env.root.path().join("fix.png");
    fs::write(&shot, b"\x89PNG\r\n\x1a\nfixed").expect("png");
    let replied = expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread.as_str(),
            "--message",
            "Moved the logo down 8px",
            "--image",
            shot.to_str().expect("path"),
            "--resolve",
            "--request-id",
            "reply-header",
        ]),
        "mail reply",
    );
    assert_eq!(replied["data"]["status"], "resolved");
    assert_eq!(env.count_kind("mail.posted"), 2);
    assert_eq!(env.count_kind("mail.status"), 1);
    expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread.as_str(),
            "--message",
            "Moved the logo down 8px",
            "--image",
            shot.to_str().expect("path"),
            "--resolve",
            "--request-id",
            "reply-header",
        ]),
        "mail reply",
    );
    assert_eq!(env.count_kind("mail.posted"), 2);

    let open = expect_success(&env.run(&["mail", "list"]), "mail list");
    assert_eq!(open["data"]["threads"], json!([]));
    let all = expect_success(&env.run(&["mail", "list", "--all"]), "mail list");
    assert_eq!(all["data"]["threads"][0]["status"], "resolved");
    let read = expect_success(
        &env.run(&["mail", "read", "--thread", thread.as_str()]),
        "mail read",
    );
    assert_eq!(read["data"]["images"].as_array().expect("images").len(), 2);

    let reopened = expect_success(
        &env.run(&["mail", "reopen", "--thread", thread.as_str()]),
        "mail reopen",
    );
    assert_eq!(reopened["data"]["status"], "open");
    let output = env.run(&["mail", "read", "--thread", "not-an-id"]);
    assert_ne!(output.status.code(), Some(0));
    let output = env.run(&[
        "mail",
        "reply",
        "--thread",
        thread.as_str(),
        "--message",
        "x",
        "--image",
        "notes.txt",
    ]);
    assert_ne!(output.status.code(), Some(0), "only png, jpg or webp");
}

#[test]
fn a_follow_up_racing_the_reply_keeps_the_thread_open() {
    let mut env = CliEnv::new("mail-race");
    env.init();
    let session = env.session.clone();
    declare(&env, &session);
    let thread = human_thread(&env, "The header overlaps the logo");
    let project = ProjectSlug::parse(&env.project).expect("project");

    expect_success(
        &env.run(&["mail", "read", "--thread", thread.as_str()]),
        "mail read",
    );
    expect_success(
        &env.run(&["mail", "ack", "--thread", thread.as_str()]),
        "mail ack",
    );
    let follow_up = env
        .service()
        .mail_post_human(
            &project,
            Some(&thread),
            None,
            None,
            None,
            "Also the footer".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("follow-up")
        .message_id;

    let replied = expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread.as_str(),
            "--message",
            "Moved the logo down 8px",
            "--resolve",
        ]),
        "mail reply",
    );
    assert!(replied["data"]["message_id"].is_string());
    assert_eq!(replied["data"]["resolve_skipped"], true);
    assert_eq!(replied["data"]["status"], "open");
    assert_eq!(
        replied["data"]["pending_human_messages"],
        json!([follow_up.as_str()])
    );
    assert_eq!(env.count_kind("mail.posted"), 3, "the reply is written");
    assert_eq!(env.count_kind("mail.status"), 0, "the resolve is not");

    let inbox = expect_success(&env.run(&["inbox"]), "inbox");
    assert_eq!(inbox["data"]["mail"][0]["thread_id"], thread.as_str());
    assert_eq!(
        inbox["data"]["mail"][0]["latest_message_id"],
        follow_up.as_str()
    );

    let refused = expect_error(
        &env.run(&["mail", "resolve", "--thread", thread.as_str()]),
        "E_CONFLICT",
        6,
    );
    assert_eq!(refused["error"]["field"], "/thread");
    assert!(
        refused["error"]["message"]
            .as_str()
            .expect("message")
            .contains(follow_up.as_str())
    );
    assert!(
        refused["error"]["hint"]
            .as_str()
            .expect("hint")
            .contains(&format!("mail read --thread {thread}"))
    );
    assert_eq!(env.count_kind("mail.status"), 0);

    expect_success(
        &env.run(&["mail", "read", "--thread", thread.as_str()]),
        "mail read",
    );
    let acked = expect_success(
        &env.run(&["mail", "ack", "--thread", thread.as_str()]),
        "mail ack",
    );
    assert_eq!(acked["data"]["message_id"], follow_up.as_str());
    let resolved = expect_success(
        &env.run(&["mail", "resolve", "--thread", thread.as_str()]),
        "mail resolve",
    );
    assert_eq!(resolved["data"]["status"], "resolved");
    let inbox = expect_success(&env.run(&["inbox"]), "inbox");
    assert_eq!(inbox["data"]["mail"], json!([]));
}

fn hook(env: &CliEnv, action: &str) -> Output {
    let event = match action {
        "session-start" => "SessionStart",
        "post-tool-use" => "PostToolUse",
        _ => "Stop",
    };
    let mut input = json!({"session_id": HARNESS, "cwd": env.repo, "hook_event_name": event});
    match action {
        "session-start" => input["source"] = json!("startup"),
        "post-tool-use" => {
            input["tool_name"] = json!("Bash");
            input["tool_input"] = json!({"command": "ls"});
            input["tool_response"] = json!({"stdout": "ok"});
        }
        _ => {
            input["stop_hook_active"] = json!(false);
            input["last_assistant_message"] = json!("Done for now.");
        }
    }
    let mut child = env
        .command()
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .args(["hook", action])
        .env("AGENDAR_HOOK_PID", std::process::id().to_string())
        .env("AGENDAR_HOOK_BUDGET_MS", "4000")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&serde_json::to_vec(&input).expect("input"))
        .expect("write stdin");
    child.wait_with_output().expect("hook output")
}

fn stdout(output: &Output) -> String {
    assert_eq!(
        output.status.code(),
        Some(0),
        "hook failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn context(output: &Output) -> String {
    let value: Value = serde_json::from_str(&stdout(output)).expect("hook JSON");
    value["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext")
        .to_owned()
}

#[test]
fn hooks_name_new_human_mail_once_and_stop_holds_once() {
    let mut env = CliEnv::new("mailhooks");
    env.init();
    let text = context(&hook(&env, "session-start"));
    let marker = "Agendar session ";
    let from = text.find(marker).expect("session marker") + marker.len();
    let session = text[from..].split_once('.').expect("end").0.to_owned();
    assert!(!text.contains("Agendar mail"), "no mail yet");
    declare(&env, &session);

    let thread = human_thread(&env, "Please check the header");
    let told = context(&hook(&env, "post-tool-use"));
    assert!(told.contains("Agendar mail"), "{told}");
    assert!(told.contains("Header — Please check the header"), "{told}");
    assert!(
        told.contains(&format!("mail read --thread {thread}")),
        "{told}"
    );
    assert!(
        told.contains(&format!("mail ack --thread {thread}")),
        "{told}"
    );
    assert!(told.contains("ask --node <step>"), "{told}");
    assert!(told.contains("--ask <ASK_ID>"), "{told}");
    assert!(told.contains("NEVER put the options"), "{told}");
    assert_eq!(stdout(&hook(&env, "post-tool-use")), "", "named once");

    let stop: Value = serde_json::from_str(&stdout(&hook(&env, "stop"))).expect("Stop JSON");
    assert_eq!(stop["decision"], "block");
    assert!(
        stop["reason"]
            .as_str()
            .expect("reason")
            .contains(&format!("mail read --thread {thread}"))
    );
    assert_eq!(stdout(&hook(&env, "stop")), "", "held once");

    env.service()
        .mail_post_human(
            &ProjectSlug::parse(&env.project).expect("project"),
            Some(&thread),
            None,
            None,
            None,
            "Also the footer".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("follow-up");
    let told = context(&hook(&env, "post-tool-use"));
    assert!(told.contains("Also the footer"), "{told}");

    expect_success(
        &env.run_as(&session, &["mail", "ack", "--thread", thread.as_str()]),
        "mail ack",
    );
    let restarted = context(&hook(&env, "session-start"));
    assert!(!restarted.contains("Agendar mail"), "{restarted}");
}

#[test]
fn mail_reply_attaches_report_diff_and_evidence_artifacts() {
    let mut env = CliEnv::new("mailart");
    env.init();
    let session = env.session.clone();
    declare(&env, &session);
    let thread = human_thread(&env, "Please attach the report and diff");

    let doc = env.root.path().join("summary.md");
    fs::write(&doc, "# Summary\n\nAll good.\n").expect("md");
    let reported = expect_success(
        &env.run(&[
            "report",
            "--title",
            "UX Audit",
            "--summary",
            "Verified layout",
            "--file",
            doc.to_str().expect("path"),
            "--kind",
            "finding",
            "--domain",
            "ux",
        ]),
        "report",
    );
    let report_id = reported["data"]["event_id"].as_str().expect("report id");

    let step = write_json(
        &env,
        "step.json",
        &json!({"title": "Unread badge", "slice": "vertical", "demo_kind": "screenshot"}),
    );
    expect_success(
        &env.run(&["feature", "declare", "--node", "ux/unread", "--json", &step]),
        "feature declare",
    );
    let asked = expect_success(
        &env.run(&[
            "ask",
            "--node",
            "ux/unread",
            "--question",
            "Pick unread thread style?",
            "--option",
            "Slack: dot + hairline",
            "--option",
            "Asana: dot + pill",
            "--recommend",
            "1",
        ]),
        "ask",
    );
    let ask_id = asked["data"]["ask_id"].as_str().expect("ask id");

    let diff_file = env.root.path().join("patch.diff");
    fs::write(
        &diff_file,
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2 @@\n-old\n+new\n+more\n",
    )
    .expect("diff");

    expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            thread.as_str(),
            "--message",
            "Attached everything.",
            "--report",
            report_id,
            "--ask",
            ask_id,
            "--diff",
            diff_file.to_str().expect("diff path"),
            "--diff-title",
            "Layout fix",
            "--evidence-check",
            "vitest:pass:610/610",
            "--evidence-ref",
            "commit:abc123456:agendar",
        ]),
        "mail reply",
    );

    let read = expect_success(
        &env.run(&["mail", "read", "--thread", thread.as_str()]),
        "mail read",
    );
    let artifacts = read["data"]["thread"]["messages"][1]["artifacts"]
        .as_array()
        .expect("artifacts");
    assert_eq!(artifacts.len(), 5);
    assert_eq!(artifacts[0]["kind"], "report");
    assert_eq!(artifacts[0]["report_id"], report_id);
    assert_eq!(artifacts[0]["title"], "UX Audit");
    assert_eq!(artifacts[1]["kind"], "decision");
    assert_eq!(artifacts[1]["ask_id"], ask_id);
    assert_eq!(artifacts[1]["question"], "Pick unread thread style?");
    assert_eq!(artifacts[2]["kind"], "diff");
    assert_eq!(artifacts[2]["title"], "Layout fix");
    assert_eq!(artifacts[2]["files"], 1);
    assert_eq!(artifacts[2]["added"], 2);
    assert_eq!(artifacts[2]["removed"], 1);
    assert_eq!(artifacts[3]["kind"], "evidence");
    assert_eq!(artifacts[3]["item"]["kind"], "check");
    assert_eq!(artifacts[4]["kind"], "evidence");
    assert_eq!(artifacts[4]["item"]["kind"], "ref");

    let files = read["data"]["artifact_files"]
        .as_array()
        .expect("artifact_files");
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["kind"], "report");
    assert_eq!(files[1]["kind"], "diff");
}

#[test]
fn a_reply_that_proposes_options_needs_a_decision_card() {
    let mut env = CliEnv::new("mailguard");
    env.init();
    let session = env.session.clone();
    declare(&env, &session);
    let thread = human_thread(&env, "The radar card flickers");
    let proposal = "如需优化（例如：① 卡片补显 t1g0；② 降级静音；③ 缩短 TTL），直接回复方案偏好即可立刻派发修改。";
    let reply = |message: &str, extra: &[&str]| {
        let mut args = vec![
            "mail",
            "reply",
            "--thread",
            thread.as_str(),
            "--message",
            message,
        ];
        args.extend_from_slice(extra);
        env.run(&args)
    };

    for extra in [&[][..], &["--resolve"][..]] {
        let rejected = expect_error(&reply(proposal, extra), "E_USAGE", 2);
        assert_eq!(rejected["error"]["field"], "/message");
        let hint = rejected["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("agendar ask --node"), "{hint}");
        assert!(hint.contains("--ask <ASK_ID>"), "{hint}");
        assert!(hint.contains("--force"), "{hint}");
    }
    let english = expect_error(
        &reply("Should I go with Option A or Option B?", &[]),
        "E_USAGE",
        2,
    );
    assert_eq!(english["error"]["field"], "/message");
    assert_eq!(env.count_kind("mail.posted"), 1, "nothing was written");
    assert_eq!(env.count_kind("mail.status"), 0, "nothing was resolved");

    let step = write_json(
        &env,
        "step.json",
        &json!({"title": "Card flicker", "slice": "vertical", "demo_kind": "screenshot"}),
    );
    expect_success(
        &env.run(&[
            "feature",
            "declare",
            "--node",
            "ux/flicker",
            "--json",
            &step,
        ]),
        "feature declare",
    );
    let asked = expect_success(
        &env.run(&[
            "ask",
            "--node",
            "ux/flicker",
            "--question",
            "How should the card stop flickering?",
            "--option",
            "Show t1g0 on the card",
            "--option",
            "Mute it",
        ]),
        "ask",
    );
    let ask_id = asked["data"]["ask_id"].as_str().expect("ask id");
    expect_success(&reply(proposal, &["--ask", ask_id]), "mail reply");
    assert_eq!(env.count_kind("mail.posted"), 2);

    expect_success(&reply(proposal, &["--force"]), "mail reply");
    assert_eq!(env.count_kind("mail.posted"), 3);

    expect_success(
        &reply("已完成并合入 commit abc123，1. 修复 A 2. 修复 B。", &[]),
        "mail reply",
    );
    assert_eq!(env.count_kind("mail.posted"), 4);
}
