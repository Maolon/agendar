mod support;

use std::fs;

use serde_json::{Value, json};

use support::{CliEnv, expect_error, expect_success};

fn write_json(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("serialize")).expect("write json");
    path.to_string_lossy().into_owned()
}

fn ready() -> CliEnv {
    let mut env = CliEnv::new("demo");
    env.init();
    let project = write_json(
        &env,
        "project.json",
        &json!({
            "title": "Scratch",
            "brief": "A scratch board.",
            "goal": "Prove standing watches.",
            "glyph": "radar"
        }),
    );
    expect_success(
        &env.run(&["project", "declare", "--json", &project]),
        "project declare",
    );
    env
}

#[test]
fn standing_watch_cli_flow_declares_arms_without_eta_and_settles_cleanly() {
    let env = ready();

    expect_success(
        &env.run(&[
            "feature",
            "declare",
            "--node",
            "ops/deploy-watch",
            "--watch",
            "--watch-for",
            "Wait for canary webhook",
            "--heartbeat",
            "30m",
        ]),
        "feature declare",
    );

    let started = expect_success(
        &env.run(&["progress", "started", "--node", "ops/deploy-watch"]),
        "progress",
    );
    let attempt = started["data"]["attempt"]
        .as_str()
        .expect("attempt id")
        .to_owned();

    let board = expect_success(&env.run(&["board"]), "board");
    let steps = board["data"]["features"].as_array().expect("features");
    let watch = steps
        .iter()
        .find(|s| s["node"] == "ops/deploy-watch")
        .expect("watch step on board");
    assert_eq!(watch["kind"], "watch");
    assert_eq!(watch["title"], "Wait for canary webhook");
    assert_eq!(watch["watch_for"], "Wait for canary webhook");
    assert_eq!(watch["heartbeat_s"], 1800);
    assert!(watch["watching_since"].is_string());

    let settle = expect_success(&env.run(&["settle"]), "settle");
    assert_eq!(settle["data"]["open"], "open: nothing");
    assert!(settle["data"].get("yours").is_none());
    let watching = settle["data"]["watching"]
        .as_array()
        .expect("watching list");
    assert_eq!(watching.len(), 1);
    assert_eq!(watching[0]["node"], "ops/deploy-watch");
    assert_eq!(watching[0]["attempt"], attempt);

    expect_success(
        &env.run(&[
            "feature",
            "declare",
            "--node",
            "work/bounded",
            "--title",
            "Bounded task",
            "--slice",
            "s1",
            "--demo-kind",
            "cli_transcript",
        ]),
        "feature declare",
    );
    let err = expect_error(
        &env.run(&["progress", "started", "--node", "work/bounded"]),
        "E_VALIDATION",
        2,
    );
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("eta"),
        "unexpected error payload: {err}"
    );
}
