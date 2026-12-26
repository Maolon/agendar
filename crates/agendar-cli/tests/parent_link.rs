mod support;

use serde_json::Value;

use support::{CliEnv, expect_error, expect_success};

fn register(env: &CliEnv, extra: &[&str], vars: &[(&str, &str)]) -> std::process::Output {
    let harness_session = format!("harness-{}", ulid::Ulid::generate());
    let pid = std::process::id().to_string();
    let repo = env.repo.to_string_lossy().into_owned();
    let mut args = vec![
        "init",
        "--harness",
        "generic",
        "--harness-session",
        &harness_session,
        "--pid",
        &pid,
        "--repo",
        &repo,
    ];
    args.extend_from_slice(extra);
    env.run_with_env(&args, vars)
}

fn session_of(value: &Value) -> String {
    value["data"]["session"]
        .as_str()
        .expect("registered session")
        .to_owned()
}

fn sessions(env: &CliEnv) -> Value {
    let output = env.run(&["state", "export", "--as-of", "2099-01-01T00:00:00.000Z"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let value: Value = serde_json::from_slice(&output.stdout).expect("state");
    value["projects"][env.project.as_str()]["sessions"].clone()
}

#[test]
fn a_worker_started_with_the_parent_env_is_its_orchestrators_child() {
    let mut env = CliEnv::new("demo");
    env.init();
    let orchestrator = env.session.clone();
    env.session.clear();

    let output = register(
        &env,
        &[],
        &[
            ("AGENDAR_PARENT_SESSION", &orchestrator),
            ("AGENDAR_MODEL", "claude-opus-5-5"),
            ("AGENDAR_EFFORT", "High"),
        ],
    );
    let value = expect_success(&output, "init");
    let worker = session_of(&value);
    assert_eq!(value["data"]["linked"]["parent"], orchestrator.as_str());
    assert_eq!(value["data"]["linked"]["model"], "claude-opus-5-5");
    assert_eq!(value["data"]["linked"]["effort"], "high");
    assert!(value["data"].get("link_notes").is_none(), "{value}");

    let output = register(
        &env,
        &["--parent", &worker, "--model", "gpt-5.5"],
        &[("AGENDAR_PARENT_SESSION", &orchestrator)],
    );
    let value = expect_success(&output, "init");
    let grandchild = session_of(&value);
    assert_eq!(value["data"]["linked"]["parent"], worker.as_str());

    let sessions = sessions(&env);
    assert_eq!(sessions[&orchestrator]["role"], "orchestrator");
    assert_eq!(sessions[&orchestrator]["children"][0], worker.as_str());
    assert!(sessions[&orchestrator].get("parent").is_none());
    assert_eq!(sessions[&worker]["role"], "orchestrator");
    assert_eq!(sessions[&worker]["parent"], orchestrator.as_str());
    assert_eq!(sessions[&worker]["model"], "claude-opus-5-5");
    assert_eq!(sessions[&worker]["effort"], "high");
    assert_eq!(sessions[&grandchild]["role"], "worker");
    assert_eq!(sessions[&grandchild]["parent"], worker.as_str());
    assert_eq!(sessions[&grandchild]["model"], "gpt-5.5");

    env.session = orchestrator.clone();
    let board = expect_success(&env.run(&["board"]), "board");
    assert_eq!(board["data"]["you"]["role"], "orchestrator");
    assert_eq!(board["data"]["you"]["children"][0], worker.as_str());
}

#[test]
fn a_bad_flag_fails_before_registering_and_a_bad_env_value_is_only_noted() {
    let mut env = CliEnv::new("demo");
    env.init();
    let orchestrator = env.session.clone();
    env.session.clear();

    let unknown = "01J00000000000000000000000";
    let output = register(&env, &["--parent", unknown], &[]);
    let value = expect_error(&output, "E_NOT_FOUND", 3);
    let message = value["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("is not a session of project"), "{value}");
    let output = register(&env, &["--parent", "not-a-ulid"], &[]);
    expect_error(&output, "E_VALIDATION", 2);
    let output = register(&env, &["--model", "a model with spaces"], &[]);
    expect_error(&output, "E_VALIDATION", 2);
    assert_eq!(sessions(&env).as_object().expect("sessions").len(), 1);

    let output = register(
        &env,
        &[],
        &[
            ("AGENDAR_PARENT_SESSION", unknown),
            ("AGENDAR_MODEL", "a model with spaces"),
            ("AGENDAR_EFFORT", "medium"),
        ],
    );
    let value = expect_success(&output, "init");
    let solo = session_of(&value);
    let notes = value["data"]["link_notes"].to_string();
    assert!(notes.contains("AGENDAR_MODEL"), "{notes}");
    assert!(notes.contains("parent link was not recorded"), "{notes}");
    assert!(value["data"]["linked"]["parent"].is_null(), "{value}");
    assert_eq!(value["data"]["linked"]["effort"], "medium");
    let sessions = sessions(&env);
    assert!(sessions[&solo].get("role").is_none(), "solo is omitted");
    assert_eq!(sessions[&solo]["effort"], "medium");
    assert!(sessions[&orchestrator].get("role").is_none());
}
