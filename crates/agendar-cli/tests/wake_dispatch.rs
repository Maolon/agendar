mod support;

use std::io::Write;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use agendar_core::model::ProjectSlug;
use agendar_core::runtime::sessions::RuntimeState;

use support::{CliEnv, expect_success};

fn hook(env: &CliEnv, harness: &str, action: &str, extra_env: &[(&str, &str)]) -> Command {
    let mut command = env.command();
    command
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .args(["hook", "--harness", harness, action])
        .env("AGENDAR_HOOK_PID", std::process::id().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command
}

fn feed(mut command: Command, event: &str, harness_session: &str, env: &CliEnv) -> Child {
    let mut child = command.spawn().expect("spawn hook");
    let input = json!({
        "session_id": harness_session,
        "cwd": env.repo,
        "hook_event_name": event,
        "stop_hook_active": true,
    });
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(serde_json::to_vec(&input).expect("input").as_slice())
        .expect("write stdin");
    child
}

fn run_hook(
    env: &CliEnv,
    harness: &str,
    action: &str,
    event: &str,
    harness_session: &str,
    extra_env: &[(&str, &str)],
) -> Output {
    feed(
        hook(env, harness, action, extra_env),
        event,
        harness_session,
        env,
    )
    .wait_with_output()
    .expect("hook")
}

fn runtime(env: &CliEnv) -> RuntimeState {
    let service = env.service();
    RuntimeState::load(service.local(), service.vault()).expect("runtime")
}

#[test]
fn a_dispatchers_hooks_stay_silent_and_register_nothing() {
    let mut env = CliEnv::new("dispatch");
    env.init();
    let before = runtime(&env).sessions.len();
    let lines = env.event_lines().len();
    let dispatcher = [
        ("AGENDAR_WAKE_ROLE", "dispatcher"),
        ("HC_TERMINAL_ID", "t77"),
    ];
    for (action, event) in [
        ("session-start", "SessionStart"),
        ("user-prompt-submit", "UserPromptSubmit"),
        ("post-tool-use", "PostToolUse"),
        ("stop", "Stop"),
        ("rewake", "Stop"),
    ] {
        let output = run_hook(&env, "claude_code", action, event, "disp-1", &dispatcher);
        assert_eq!(output.status.code(), Some(0), "{action}");
        assert!(output.stdout.is_empty(), "{action}: silent");
        assert!(output.stderr.is_empty(), "{action}: silent");
    }
    let output = run_hook(&env, "agy", "stop", "Stop", "disp-2", &dispatcher);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "{}");
    let output = env
        .command()
        .arg("--data-dir")
        .arg(&env.data)
        .args(["hook", "observe", "--state", "working", "--id", "disp-3"])
        .env("AGENDAR_WAKE_ROLE", "dispatcher")
        .output()
        .expect("observe");
    assert_eq!(output.status.code(), Some(0));
    assert!(!env.data.join("presence.json").exists());

    assert_eq!(
        runtime(&env).sessions.len(),
        before,
        "no session registered"
    );
    assert_eq!(env.event_lines().len(), lines, "no Vault line");

    let output = run_hook(
        &env,
        "claude_code",
        "session-start",
        "SessionStart",
        "conv-1",
        &[("HC_TERMINAL_ID", "t77")],
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let state = runtime(&env);
    let (_, session) = state
        .session_for_harness(
            &ProjectSlug::parse(&env.project).expect("slug"),
            agendar_core::model::Harness::ClaudeCode,
            "conv-1",
        )
        .expect("registered");
    assert_eq!(session.terminal_id.as_deref(), Some("t77"));
    assert!(!env.event_lines().join("\n").contains("t77"));

    let output = run_hook(
        &env,
        "claude_code",
        "session-start",
        "SessionStart",
        "conv-2",
        &[],
    );
    assert_eq!(output.status.code(), Some(0));
    let output = run_hook(
        &env,
        "claude_code",
        "post-tool-use",
        "PostToolUse",
        "conv-2",
        &[("HC_TERMINAL_ID", "t78")],
    );
    assert_eq!(output.status.code(), Some(0));
    let state = runtime(&env);
    let (_, session) = state
        .session_for_harness(
            &ProjectSlug::parse(&env.project).expect("slug"),
            agendar_core::model::Harness::ClaudeCode,
            "conv-2",
        )
        .expect("registered");
    assert_eq!(session.terminal_id.as_deref(), Some("t78"));
}

#[test]
fn every_harness_turn_records_its_local_presence() {
    let mut env = CliEnv::new("dispatch");
    env.init();
    for (harness, conversation, terminal) in [
        ("agy", "agy-1", "t5"),
        ("codex", "codex-1", "t6"),
        ("claude_code", "claude-1", "t7"),
    ] {
        let tag = [("HC_TERMINAL_ID", terminal)];
        let output = run_hook(
            &env,
            harness,
            "session-start",
            "SessionStart",
            conversation,
            &tag,
        );
        assert_eq!(
            output.status.code(),
            Some(0),
            "{harness}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let lines = env.event_lines().len();
        let key = format!("{harness}:{conversation}");
        let entry = |env: &CliEnv| -> Value {
            let presence: Value = serde_json::from_slice(
                &std::fs::read(env.data.join("presence.json")).expect("presence"),
            )
            .expect("json");
            presence["agents"][&key].clone()
        };
        run_hook(
            &env,
            harness,
            "user-prompt-submit",
            "UserPromptSubmit",
            conversation,
            &tag,
        );
        let working = entry(&env);
        assert_eq!(working["state"], "working", "{harness}: {working}");
        assert_eq!(working["context"], terminal, "{harness}");
        assert!(working["session"].is_string(), "{harness}: {working}");
        assert!(
            working.get("owner_pid").is_none(),
            "a hook entry: {working}"
        );
        run_hook(&env, harness, "stop", "Stop", conversation, &tag);
        let waiting = entry(&env);
        assert_eq!(waiting["state"], "waiting", "{harness}: {waiting}");
        assert_eq!(waiting["context"], terminal, "{harness}");
        assert!(
            waiting.get("owner_pid").is_none(),
            "a hook entry: {waiting}"
        );
        let observed = env
            .event_lines()
            .iter()
            .skip(lines)
            .filter(|line| line.contains("session.observed"))
            .count();
        assert_eq!(observed, 0, "{harness}: presence stays local");
    }
}

#[test]
fn an_idle_claude_session_is_rewoken_by_a_thread_opened_later() {
    let mut env = CliEnv::new("dispatch");
    env.init();
    let output = run_hook(
        &env,
        "claude_code",
        "session-start",
        "SessionStart",
        "conv-1",
        &[],
    );
    assert_eq!(output.status.code(), Some(0));
    let mut command = hook(&env, "claude_code", "rewake", &[]);
    command.env("AGENDAR_REWAKE_MS", "20000");
    let child = feed(command, "Stop", "conv-1", &env);
    std::thread::sleep(Duration::from_millis(1_500));
    let thread = env
        .service()
        .mail_post_human(
            &ProjectSlug::parse(&env.project).expect("slug"),
            None,
            Some("New".to_owned()),
            None,
            None,
            "Please check the release notes.".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post")
        .thread_id;
    let output = child.wait_with_output().expect("rewake");
    assert_eq!(
        output.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("wrote in Threads"), "{stderr}");
    assert!(stderr.contains(&thread.to_string()), "{stderr}");
}

#[test]
fn wake_inspect_lists_waiting_threads_and_local_sessions() {
    let mut env = CliEnv::new("dispatch");
    env.init();
    let path = env.root.path().join("project.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({"title": "Dispatch", "brief": "b", "goal": "g"})).expect("json"),
    )
    .expect("write");
    expect_success(
        &env.run(&["project", "declare", "--json", &path.to_string_lossy()]),
        "project declare",
    );
    run_hook(
        &env,
        "claude_code",
        "session-start",
        "SessionStart",
        "conv-1",
        &[("HC_TERMINAL_ID", "t42")],
    );
    let thread = env
        .service()
        .mail_post_human(
            &ProjectSlug::parse(&env.project).expect("slug"),
            None,
            Some("Subject words".to_owned()),
            None,
            None,
            "Body words".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("post")
        .thread_id;
    let lines = env.event_lines().len();
    let report = expect_success(&env.run(&["wake", "inspect"]), "wake inspect");
    assert_eq!(env.event_lines().len(), lines, "read-only");
    let data = &report["data"];
    assert_eq!(data["project"], env.project.as_str());
    assert_eq!(
        data["waiting"]["threads"][0]["thread_id"],
        thread.to_string()
    );
    let sessions = data["sessions"].as_array().expect("sessions");
    let claude = sessions
        .iter()
        .find(|session| session["harness_session_id"] == "conv-1")
        .expect("listed");
    assert_eq!(claude["terminal_id"], "t42");
    assert_eq!(claude["alive"], true);
    assert_eq!(
        claude["resume_command"],
        json!(["claude", "--resume", "conv-1"])
    );
    let text = report.to_string();
    assert!(!text.contains("Body words") && !text.contains("Subject words"));
}
