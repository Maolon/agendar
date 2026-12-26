mod support;

use std::fs;

use serde_json::{Value, json};

use support::{CliEnv, expect_error, expect_success};

fn write_json(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("serialize")).expect("write json");
    path.to_string_lossy().into_owned()
}

fn prepare_ask(env: &mut CliEnv) -> String {
    env.init();
    let project = json!({
        "title": "Sync status project",
        "brief": "Verify iCloud sync health wiring.",
        "goal": "Surface sync diagnostics cleanly.",
        "glyph": "radar"
    });
    let project = write_json(env, "project.json", &project);
    expect_success(
        &env.run(&["project", "declare", "--json", &project]),
        "project declare",
    );
    let feature = json!({
        "title": "Sync status check",
        "slice": "sync/status",
        "demo_kind": "cli_transcript"
    });
    let feature = write_json(env, "feature.json", &feature);
    expect_success(
        &env.run(&[
            "feature",
            "declare",
            "--node",
            "sync/status",
            "--json",
            &feature,
        ]),
        "feature declare",
    );
    let card: Value =
        serde_json::from_slice(&fs::read(CliEnv::fixture("ask.json")).expect("ask fixture"))
            .expect("ask json");
    let path = write_json(env, "ask.json", &card);
    let value = expect_success(
        &env.run(&[
            "ask",
            "--node",
            "sync/status",
            "--mode",
            "ask",
            "--json",
            &path,
        ]),
        "ask",
    );
    value["data"]["ask_id"].as_str().unwrap().to_owned()
}

fn icloud_env(project: &str) -> CliEnv {
    let mut env = CliEnv::new(project);
    env.vault = env
        .root
        .path()
        .join("Library")
        .join("Mobile Documents")
        .join("com~apple~CloudDocs")
        .join("AgendarVault");
    env
}

#[test]
fn status_omits_sync_health_for_non_icloud_vault() {
    let mut env = CliEnv::new("demo");
    env.init();
    let status = expect_success(&env.run(&["status"]), "status");
    assert!(status["data"]["files"].is_array());
    assert!(status["data"].get("update").is_some());
    assert!(
        status["data"].get("sync_health").is_none(),
        "non-iCloud Vault must omit sync_health: {status}"
    );
}

#[test]
fn status_reports_sync_health_for_simulated_icloud_vault() {
    let mut env = icloud_env("demo");
    env.init();

    let healthy = expect_success(&env.run(&["status"]), "status");
    if cfg!(target_os = "macos") {
        let sync_health = &healthy["data"]["sync_health"];
        assert_eq!(sync_health["provider"], "icloud_drive");
        assert_eq!(sync_health["state"], "healthy");
        assert_eq!(sync_health["pending_up"], 0);
        assert_eq!(sync_health["pending_down"], 0);
        assert_eq!(sync_health["truncated"], false);
    } else {
        assert!(healthy["data"].get("sync_health").is_none());
    }

    let remote_dir = env.vault.join("projects/demo/remote-host");
    fs::create_dir_all(&remote_dir).expect("create remote host dir");
    fs::write(remote_dir.join(".0001.jsonl.icloud"), b"stub").expect("write icloud stub");

    let downloading = expect_success(&env.run(&["status"]), "status");
    if cfg!(target_os = "macos") {
        let sync_health = &downloading["data"]["sync_health"];
        assert_eq!(sync_health["provider"], "icloud_drive");
        assert_eq!(sync_health["state"], "downloading");
        assert_eq!(sync_health["pending_up"], 0);
        assert_eq!(sync_health["pending_down"], 1);
    } else {
        assert!(downloading["data"].get("sync_health").is_none());
    }
}

#[test]
fn wait_timeout_surfaces_icloud_hint_without_breaking_json_envelope() {
    let mut env = icloud_env("demo");
    let ask_id = prepare_ask(&mut env);

    let remote_dir = env.vault.join("projects/demo/remote-host");
    fs::create_dir_all(&remote_dir).expect("create remote host dir");
    fs::write(remote_dir.join(".0001.jsonl.icloud"), b"stub").expect("write icloud stub");

    let output = env.run(&["wait", &ask_id, "--timeout", "1s"]);
    let error = expect_error(&output, "E_TIMEOUT", 7);
    let hint = error["error"]["hint"].as_str().unwrap_or_default();
    if cfg!(target_os = "macos") {
        assert!(
            hint.contains("icloud_drive") && hint.contains("downloading"),
            "expected sync health hint in timeout error envelope; got: {hint}"
        );
    }
}

#[test]
fn wait_verbose_logs_sync_health_diagnostic_to_stderr() {
    let mut env = icloud_env("demo");
    let ask_id = prepare_ask(&mut env);

    let remote_dir = env.vault.join("projects/demo/remote-host");
    fs::create_dir_all(&remote_dir).expect("create remote host dir");
    fs::write(remote_dir.join(".0001.jsonl.icloud"), b"stub").expect("write icloud stub");

    let output = env.run(&["--verbose", "wait", &ask_id, "--timeout", "1s"]);
    assert_eq!(output.status.code(), Some(7));
    assert!(
        output.stdout.is_empty(),
        "timed out wait must not write stdout"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    if cfg!(target_os = "macos") {
        assert!(
            stderr.contains("sync provider icloud_drive is downloading"),
            "expected verbose sync diagnostic on stderr; got: {stderr}"
        );
    }
    let last_line = stderr.lines().last().unwrap_or_default();
    let envelope: Value =
        serde_json::from_str(last_line).expect("final stderr line remains valid JSON");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "E_TIMEOUT");
}

fn write_blob_stubs(env: &CliEnv, count: usize) {
    let blobs = env.vault.join("projects/demo/remote-host/blobs");
    fs::create_dir_all(&blobs).expect("create blobs dir");
    for i in 0..count {
        fs::write(blobs.join(format!(".{i:064x}.png.icloud")), b"stub").expect("write blob stub");
    }
}

#[test]
fn status_keeps_healthy_when_only_historical_blobs_are_unmaterialized() {
    let mut env = icloud_env("demo");
    env.init();
    write_blob_stubs(&env, 12);

    let status = expect_success(&env.run(&["status"]), "status");
    if cfg!(target_os = "macos") {
        let sync_health = &status["data"]["sync_health"];
        assert_eq!(sync_health["state"], "healthy");
        assert_eq!(sync_health["pending_down"], 12);
        assert_eq!(sync_health["pending_events_down"], 0);
        assert_eq!(sync_health["pending_blobs_down"], 12);
        assert_eq!(sync_health["pending_events_up"], 0);
        assert_eq!(sync_health["pending_blobs_up"], 0);
        let note = sync_health["note"].as_str().unwrap_or_default();
        assert!(
            note.contains("0 pending .jsonl") && note.contains("12 historical blob(s)"),
            "note separates event streams from blobs: {note}"
        );
    } else {
        assert!(status["data"].get("sync_health").is_none());
    }

    let remote_dir = env.vault.join("projects/demo/remote-host");
    fs::write(remote_dir.join(".operator.jsonl.icloud"), b"stub").expect("write event stub");
    let status = expect_success(&env.run(&["status"]), "status");
    if cfg!(target_os = "macos") {
        let sync_health = &status["data"]["sync_health"];
        assert_eq!(sync_health["state"], "downloading");
        assert_eq!(sync_health["pending_down"], 13);
        assert_eq!(sync_health["pending_events_down"], 1);
        assert_eq!(sync_health["pending_blobs_down"], 12);
    }
}

#[test]
fn wait_timeout_has_no_sync_hint_when_only_blobs_are_unmaterialized() {
    let mut env = icloud_env("demo");
    let ask_id = prepare_ask(&mut env);
    write_blob_stubs(&env, 20);

    let output = env.run(&["wait", &ask_id, "--timeout", "1s"]);
    let error = expect_error(&output, "E_TIMEOUT", 7);
    let hint = error["error"]["hint"].as_str().unwrap_or_default();
    assert!(
        !hint.contains("icloud_drive"),
        "historical blobs must not raise a degraded sync hint; got: {hint}"
    );
}
