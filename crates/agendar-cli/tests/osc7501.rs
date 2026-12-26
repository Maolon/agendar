mod support;

use std::fs;
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde_json::Value;

use support::{CliEnv, expect_error, expect_success};

fn osc(env: &CliEnv) -> Command {
    let mut command = env.command();
    for key in ["RUNNER_SESSION_ID", "TMUX_PANE"] {
        command.env_remove(key);
    }
    command
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .arg("hook")
        .arg("osc7501");
    command
}

fn payload(env: &CliEnv, args: &[&str]) -> Output {
    osc(env)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run osc7501")
}

fn presence(env: &CliEnv) -> Value {
    serde_json::from_slice(&fs::read(env.data.join("presence.json")).expect("presence"))
        .expect("presence json")
}

fn observed_states(env: &CliEnv) -> Vec<String> {
    env.event_lines()
        .into_iter()
        .filter(|line| line.contains("\"kind\":\"session.observed\""))
        .map(|line| {
            let event: Value = serde_json::from_str(&line).expect("json");
            event["body"]["state"].as_str().expect("state").to_owned()
        })
        .collect()
}

#[test]
fn one_payload_records_presence_and_a_throttled_observation() {
    let mut env = CliEnv::new("demo");
    env.init();
    let repo = env.repo.to_string_lossy().into_owned();
    let base = ["--key", "t1f4", "--cwd", repo.as_str(), "--context", "t1f4"];
    let report = |params: &str| {
        let mut args = base.to_vec();
        args.extend(["--payload", params]);
        payload(&env, &args)
    };

    let output = report("\x1b]7501;state=working:app=codex\x1b\\");
    let value = expect_success(&output, "hook osc7501");
    assert_eq!(value["data"]["state"], "working");
    assert_eq!(value["data"]["observed"], "working");
    assert_eq!(value["data"]["harness"], "codex");
    assert_eq!(value["data"]["recorded"], true);
    assert_eq!(presence(&env)["agents"]["codex:t1f4"]["state"], "working");

    let value = expect_success(&report("7501;state=working:app=codex"), "hook osc7501");
    assert_eq!(value["data"]["recorded"], false);
    assert_eq!(observed_states(&env), vec!["working"]);

    let secret = "c2VjcmV0IHByb21wdA";
    let output = report(&format!(
        "state=blocked:kind=question:app=codex:msg={secret}"
    ));
    let value = expect_success(&output, "hook osc7501");
    assert_eq!(value["data"]["kind"], "question");
    assert_eq!(value["data"]["observed"], "permission");
    assert_eq!(
        presence(&env)["agents"]["codex:t1f4"]["state"],
        "permission"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("secret") && !stdout.contains(secret));

    let mut args = base.to_vec();
    args.extend(["--harness", "codex", "--state", "done"]);
    expect_success(&payload(&env, &args), "hook osc7501");
    assert_eq!(presence(&env)["agents"]["codex:t1f4"]["state"], "waiting");
    assert_eq!(
        observed_states(&env),
        vec!["working", "permission", "waiting"]
    );
    let line = env
        .event_lines()
        .into_iter()
        .find(|line| line.contains("session.observed"))
        .expect("observation");
    let event: Value = serde_json::from_str(&line).expect("json");
    assert_eq!(event["body"]["harness"], "codex");
    assert_eq!(event["body"]["context"], "t1f4");
    assert!(!line.contains(&repo), "never a path");
    let vault_text = env.event_lines().join("\n");
    let presence_text = fs::read_to_string(env.data.join("presence.json")).expect("presence");
    for text in [&vault_text, &presence_text] {
        assert!(!text.contains("secret") && !text.contains(secret));
    }

    let output = report("state=clear");
    assert_eq!(
        expect_success(&output, "hook osc7501")["data"]["observed"],
        "ended"
    );
    assert_eq!(presence(&env)["agents"], serde_json::json!({}));
    assert_eq!(
        observed_states(&env),
        vec!["working", "permission", "waiting", "ended"]
    );
}

#[test]
fn bad_payloads_fail_loudly_unless_quiet() {
    let env = CliEnv::new("demo");
    let output = payload(&env, &["--key", "k", "--payload", "state=unknown"]);
    expect_error(&output, "E_VALIDATION", 2);
    let quiet = payload(
        &env,
        &["--key", "k", "--quiet", "--payload", "state=unknown"],
    );
    assert_eq!(quiet.status.code(), Some(0));
    assert!(quiet.stdout.is_empty() && quiet.stderr.is_empty());
    let quiet = payload(&env, &["--key", "k", "--quiet", "--state", "working"]);
    assert_eq!(quiet.status.code(), Some(0));
    assert!(quiet.stdout.is_empty());
    assert_eq!(presence(&env)["agents"]["generic:k"]["state"], "working");
    let probe = payload(&env, &["--key", "p", "--payload", "\x1b]7501;?\x07"]);
    let value = expect_success(&probe, "hook osc7501");
    assert_eq!(value["data"]["event"], "query");
    assert_eq!(value["data"]["recorded"], false);
    let neither = payload(&env, &["--key", "k"]);
    assert_eq!(neither.status.code(), Some(2));
    let both = payload(&env, &["--key", "k", "--stream", "--state", "idle"]);
    assert_eq!(both.status.code(), Some(2));
}

#[test]
fn a_stream_passes_through_verbatim_and_records_each_change() {
    let mut env = CliEnv::new("demo");
    env.init();
    let repo = env.repo.to_string_lossy().into_owned();
    let mut child = osc(&env)
        .args([
            "--key",
            "pane-1",
            "--cwd",
            &repo,
            "--stream",
            "--passthrough",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stream");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut sent = Vec::new();
    let mut send = |bytes: &[u8]| {
        stdin.write_all(bytes).expect("write");
        stdin.flush().expect("flush");
        sent.extend_from_slice(bytes);
        std::thread::sleep(Duration::from_millis(30));
    };
    send(b"\x1b[1mBuilding\x1b[0m \x1b]7501;state=wor");
    send(b"king:app=claude-code\x1b");
    send(b"\\ step 1\r\n");
    for _ in 0..5 {
        send(b"\x1b]0;title\x07\x1b]7501;state=working:app=claude-code\x1b\\");
    }
    for byte in b"\x1b]7501;state=blocked:kind=permission:app=claude-code:msg=UnVuIGJhc2g\x07" {
        send(std::slice::from_ref(byte));
    }
    send(&["non-ASCII \u{2026} output ".as_bytes(), &[0xff, b'\n']].concat());
    send(b"\x1b]7501;state=idle:app=claude-code\x1b\\done\n");
    drop(stdin);
    let output = child.wait_with_output().expect("wait stream");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout, sent, "stdout mirrors stdin byte for byte");
    assert_eq!(presence(&env)["agents"], serde_json::json!({}));
    assert_eq!(
        observed_states(&env),
        vec!["working", "permission", "waiting", "ended"]
    );
    let text = env.event_lines().join("\n");
    assert!(!text.contains("UnVuIGJhc2g") && !text.contains("Run bash"));
}

#[test]
fn a_stream_without_passthrough_prints_one_summary() {
    let env = CliEnv::new("demo");
    let mut child = osc(&env)
        .args(["--key", "pane-2", "--harness", "pi", "--stream"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn stream");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin
        .write_all(
            b"text \x1b]7501;state=working:app=pi\x1b\\ more \x1b]7501;state=working:app=pi\x07",
        )
        .expect("write");
    stdin
        .write_all(b"\x1b]7501;state=blocked:kind=auth")
        .expect("write");
    drop(stdin);
    let output = child.wait_with_output().expect("wait");
    let value = expect_success(&output, "hook osc7501");
    assert_eq!(value["data"]["reports"], 2);
    assert_eq!(value["data"]["recorded"], 2, "working once, then the end");
    assert_eq!(value["data"]["observed"], "ended");
    assert_eq!(value["data"]["harness"], "pi");
}
