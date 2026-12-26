mod support;

use std::fs;

use serde_json::{Value, json};

use support::{CliEnv, expect_error, expect_success};

fn declare(env: &CliEnv) {
    let path = env.root.path().join("project.json");
    fs::write(
        &path,
        serde_json::to_vec(
            &json!({"title": "Wake", "brief": "Cold wake.", "goal": "Agents on call."}),
        )
        .expect("json"),
    )
    .expect("write");
    expect_success(
        &env.run(&["project", "declare", "--json", &path.to_string_lossy()]),
        "project declare",
    );
}

fn write_config(env: &CliEnv, executable: &str) {
    let config = json!({
        "v": 1,
        "enabled": true,
        "primary_for_projects": [env.project],
        "profiles": {
            "headless": {
                "label": "Headless test",
                "harness": "claude_code",
                "driver": "cli_headless",
                "executable": executable,
                "projects": [env.project],
            }
        }
    });
    fs::write(
        env.data.join("wake.json"),
        serde_json::to_vec_pretty(&config).expect("json"),
    )
    .expect("write wake.json");
}

#[test]
fn the_sample_is_printed_disabled_and_written_only_with_yes() {
    let env = CliEnv::new("wake");
    let printed = expect_success(&env.run(&["wake", "init-sample"]), "wake init-sample");
    assert_eq!(printed["data"]["written"], false);
    assert_eq!(printed["data"]["sample"]["enabled"], false);
    assert_eq!(printed["data"]["sample"]["v"], 1);
    assert!(!env.data.join("wake.json").exists(), "nothing written");

    let written = expect_success(
        &env.run(&["wake", "init-sample", "--yes"]),
        "wake init-sample",
    );
    assert_eq!(written["data"]["written"], true);
    let stored: Value =
        serde_json::from_slice(&fs::read(env.data.join("wake.json")).expect("read")).expect("json");
    assert_eq!(stored["enabled"], false);
    let again = expect_error(&env.run(&["wake", "init-sample", "--yes"]), "E_CONTEXT", 3);
    assert!(
        again["error"]["message"]
            .as_str()
            .expect("message")
            .contains("already exists")
    );
}

#[test]
fn a_disabled_computer_reports_and_does_nothing() {
    let mut env = CliEnv::new("wake");
    env.init();
    declare(&env);
    let status = expect_success(&env.run(&["wake", "status"]), "wake status");
    assert_eq!(status["data"]["enabled"], false);
    assert_eq!(status["data"]["config"], Value::Null);
    assert_eq!(status["data"]["project_modes"], json!({}));
    assert_eq!(status["data"]["warm_wake_herdr"], false);
    let tick = expect_success(&env.run(&["wake", "tick"]), "wake tick");
    assert_eq!(tick["data"]["enabled"], false);
    assert_eq!(env.count_kind("host.wake_ready"), 0);
    let refused = expect_error(&env.run(&["wake", "request"]), "E_CONTEXT", 3);
    assert!(
        refused["error"]["message"]
            .as_str()
            .expect("message")
            .contains("No computer is armed")
    );
}

#[test]
fn a_request_from_the_cli_is_answered_by_the_next_tick() {
    let mut env = CliEnv::new("wake");
    env.init();
    declare(&env);
    write_config(&env, "/nonexistent/agendar-wake-test-harness");

    let tick = expect_success(&env.run(&["wake", "tick"]), "wake tick");
    assert_eq!(tick["data"]["advertised"], json!([env.project]));
    assert_eq!(env.count_kind("host.wake_ready"), 1);
    let status = expect_success(&env.run(&["wake", "status"]), "wake status");
    assert_eq!(status["data"]["enabled"], true);
    assert_eq!(status["data"]["armed_projects"], json!([env.project]));
    let hosts = &status["data"]["vault"]["wake"]["hosts"];
    assert_eq!(hosts[0]["host"], env.host.as_str());
    assert_eq!(hosts[0]["profiles"][0]["id"], "headless");
    assert_eq!(hosts[0]["primary"], true);

    let requested = expect_success(
        &env.run(&[
            "wake",
            "request",
            "--host",
            &env.host,
            "--profile",
            "headless",
        ]),
        "wake request",
    );
    let request = requested["data"]["request_id"]
        .as_str()
        .expect("id")
        .to_owned();
    let tick = expect_success(&env.run(&["wake", "tick"]), "wake tick");
    let action = &tick["data"]["actions"][0];
    assert_eq!(action["wake"], request.as_str());
    assert_eq!(action["status"], "skipped");
    assert_eq!(action["reason"], "agent_live");
    let status = expect_success(&env.run(&["wake", "status"]), "wake status");
    let entry = &status["data"]["vault"]["wake"]["requests"][&request];
    assert_eq!(entry["status"], "skipped");
    assert_eq!(entry["detail"], "agent_live");

    let lines = env.event_lines().join("\n");
    assert!(!lines.contains("agendar-wake-test-harness"));
    assert!(!lines.contains("cli_headless"));
    assert!(!lines.contains(&env.repo.to_string_lossy().into_owned()));

    let bad = expect_error(
        &env.run(&["wake", "request", "--profile", "../x"]),
        "E_CONTEXT",
        3,
    );
    assert!(
        bad["error"]["message"]
            .as_str()
            .expect("message")
            .contains("offers that wake target")
    );
    let bad = expect_error(
        &env.run(&["wake", "request", "--host", "not-a-host"]),
        "E_VALIDATION",
        2,
    );
    assert_eq!(bad["error"]["field"], "/host");
}

#[test]
fn the_steward_runs_the_wake_tick_only_when_enabled() {
    let mut env = CliEnv::new("wake");
    env.init();
    declare(&env);
    let steward = expect_success(&env.run(&["steward", "--once"]), "steward");
    assert_eq!(steward["data"]["wake"], Value::Null);
    assert_eq!(env.count_kind("host.wake_ready"), 0);
    write_config(&env, "/nonexistent/agendar-wake-test-harness");
    let steward = expect_success(&env.run(&["steward", "--once"]), "steward");
    assert_eq!(steward["data"]["wake"]["enabled"], true);
    assert_eq!(env.count_kind("host.wake_ready"), 1);
    expect_success(&env.run(&["steward", "--once"]), "steward");
    assert_eq!(env.count_kind("host.wake_ready"), 1, "no log spam");
}

#[test]
fn status_tells_the_wake_mode_and_inspect_replays_the_decisions() {
    let mut env = CliEnv::new("wake");
    env.init();
    declare(&env);
    write_config(&env, "/nonexistent/agendar-wake-test-harness");
    expect_success(&env.run(&["wake", "tick"]), "wake tick");
    let status = expect_success(&env.run(&["wake", "status"]), "wake status");
    assert_eq!(status["data"]["armed_projects"], json!([env.project]));
    assert_eq!(status["data"]["project_modes"][&env.project], "manual_only");
    assert_eq!(status["data"]["warm_wake_herdr"], false);

    let requested = expect_success(
        &env.run(&[
            "wake",
            "request",
            "--host",
            &env.host,
            "--profile",
            "headless",
        ]),
        "wake request",
    );
    let request = requested["data"]["request_id"]
        .as_str()
        .expect("id")
        .to_owned();
    expect_success(&env.run(&["wake", "tick"]), "wake tick");
    let report = expect_success(&env.run(&["wake", "inspect"]), "wake inspect");
    let data = &report["data"];
    assert_eq!(data["mode"], "manual_only");
    let newest = &data["recent_decisions"][0];
    assert_eq!(newest["project"], env.project.as_str());
    assert_eq!(newest["kind"], "skipped");
    assert_eq!(newest["reason"], "agent_live");
    assert_eq!(newest["waiting_requests"], 1);
    assert_eq!(newest["detail"], format!("request:{request}"));
    assert!(
        env.data
            .join("wake-logs")
            .read_dir()
            .expect("logs")
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("decisions-"))
    );

    let path = env.data.join("wake.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    config["auto_wake_projects"] = json!([env.project]);
    config["profiles"]["headless"]["auto_wake_threads"] = json!(true);
    config["warm_wake_herdr"] = json!(true);
    fs::write(&path, serde_json::to_vec_pretty(&config).expect("json")).expect("write");
    let status = expect_success(&env.run(&["wake", "status"]), "wake status");
    assert_eq!(
        status["data"]["project_modes"][&env.project],
        "cold_and_warm"
    );
    assert_eq!(status["data"]["warm_wake_herdr"], true);
    assert_eq!(status["data"]["armed_projects"], json!([env.project]));
}
