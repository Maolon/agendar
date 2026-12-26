mod support;

use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

use support::CliEnv;

#[cfg(unix)]
fn cli() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_agendar"))
        .canonicalize()
        .expect("cli")
}

fn command(env: &CliEnv, harnesses: &[&str]) -> Command {
    let bin = env.root.path().join("harness-bin");
    fs::create_dir_all(&bin).expect("bin");
    for name in harnesses {
        fs::write(bin.join(name), b"").expect("fake harness");
    }
    let mut command = env.command();
    command.env("PATH", &bin);
    command
}

fn run(mut command: Command, args: &[&str]) -> (Output, Value) {
    let output = command.args(args).output().expect("run agendar");
    let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    (output, value)
}

fn ok(mut command: Command, args: &[&str]) -> Value {
    let output = command.args(args).output().expect("run agendar");
    assert_eq!(
        output.status.code(),
        Some(0),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("envelope")
}

#[cfg(unix)]
fn link_cli(env: &CliEnv) -> PathBuf {
    let link = env.home.join(".local/bin/agendar");
    fs::create_dir_all(link.parent().expect("dir")).expect("dir");
    std::os::unix::fs::symlink(cli(), &link).expect("link");
    link
}

fn result_of(value: &Value, harness: &str) -> String {
    value["data"]["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|row| row["harness"] == harness)
        .and_then(|row| row["result"].as_str())
        .unwrap_or_default()
        .to_owned()
}

#[cfg(unix)]
fn binding_of(env: &CliEnv, harness: &str) -> Value {
    ok(command(env, &[]), &["bindings"])["data"]["bindings"]
        .as_array()
        .expect("bindings")
        .iter()
        .find(|row| row["harness"] == harness)
        .cloned()
        .expect("binding")
}

#[cfg(unix)]
#[test]
fn hooks_name_the_path_link_when_it_runs_this_cli_and_the_resolved_path_otherwise() {
    let env = CliEnv::new("demo");
    let settings = env.home.join(".claude/settings.json");
    let link = link_cli(&env);

    ok(
        command(&env, &[]),
        &["bind", "--harness", "claude_code", "--yes"],
    );
    let text = fs::read_to_string(&settings).expect("settings");
    assert!(
        text.contains(&format!("'{}' hook stop", link.display())),
        "{text}"
    );
    assert!(!text.contains(&cli().display().to_string()), "{text}");

    fs::remove_file(&link).expect("unlink");
    ok(
        command(&env, &[]),
        &["bind", "--harness", "claude_code", "--yes"],
    );
    let text = fs::read_to_string(&settings).expect("settings");
    assert!(
        text.contains(&format!("'{}' hook stop", cli().display())),
        "{text}"
    );
    assert!(!text.contains(".local/bin"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_config_naming_the_resolved_path_stays_bound_and_offers_the_link() {
    let env = CliEnv::new("demo");
    ok(
        command(&env, &[]),
        &["bind", "--harness", "claude_code", "--yes"],
    );
    ok(
        command(&env, &[]),
        &["bind", "--harness", "cursor", "--yes"],
    );
    assert_eq!(binding_of(&env, "claude_code")["older_path"], Value::Null);

    let link = link_cli(&env);
    for harness in ["claude_code", "cursor"] {
        let binding = binding_of(&env, harness);
        assert_eq!(binding["state"], "bound", "{harness}: {binding}");
        assert_eq!(binding["older_path"], true, "{harness}: {binding}");
    }

    ok(
        command(&env, &[]),
        &["bind", "--harness", "cursor", "--yes"],
    );
    let cursor: Value = serde_json::from_slice(
        &fs::read(env.home.join(".cursor/mcp.json")).expect("cursor config"),
    )
    .expect("json");
    assert_eq!(
        cursor["mcpServers"]["agendar"]["command"],
        json!(link.to_string_lossy())
    );
    let binding = binding_of(&env, "cursor");
    assert_eq!(binding["state"], "bound");
    assert_eq!(binding["older_path"], Value::Null);
}

#[test]
fn bind_all_binds_every_found_harness_once_and_a_dry_run_writes_nothing() {
    let env = CliEnv::new("demo");
    let harnesses = ["claude", "codex", "cursor-agent", "gemini"];
    let files = [
        env.home.join(".claude/settings.json"),
        env.home.join(".codex/hooks.json"),
        env.home.join(".cursor/mcp.json"),
    ];

    let plan = ok(command(&env, &harnesses), &["bind", "--all", "--dry-run"]);
    for harness in ["claude_code", "codex", "cursor"] {
        assert_eq!(result_of(&plan, harness), "would_bind", "{plan}");
    }
    assert!(
        plan["data"]["results"]
            .as_array()
            .expect("rows")
            .iter()
            .all(|row| row["harness"] != "gemini"),
        "gemini is not offered: {plan}"
    );
    let rows = plan["data"]["results"].as_array().expect("rows");
    let claude = rows
        .iter()
        .find(|row| row["harness"] == "claude_code")
        .expect("claude row");
    assert_eq!(claude["plan"]["changes"].as_array().map(Vec::len), Some(5));
    for file in &files {
        assert!(!file.exists(), "dry run wrote {}", file.display());
    }

    let done = ok(command(&env, &harnesses), &["bind", "--all", "--yes"]);
    for harness in ["claude_code", "codex", "cursor"] {
        assert_eq!(result_of(&done, harness), "bound", "{done}");
    }
    assert!(!env.home.join(".gemini/settings.json").exists());
    assert!(
        done["data"]["results"]
            .as_array()
            .expect("rows")
            .iter()
            .find(|row| row["harness"] == "codex")
            .and_then(|row| row["next_step"].as_str())
            .is_some_and(|step| step.contains("trust them again"))
    );
    for file in &files {
        assert!(file.exists(), "{} written", file.display());
    }

    let again = ok(command(&env, &harnesses), &["bind", "--all", "--yes"]);
    for harness in ["claude_code", "codex", "cursor"] {
        assert_eq!(result_of(&again, harness), "already_bound", "{again}");
    }

    let none = CliEnv::new("demo");
    ok(command(&none, &[]), &["bind", "--all", "--yes"]);
}

#[cfg(unix)]
#[test]
fn one_unwritable_config_fails_alone() {
    use std::os::unix::fs::PermissionsExt as _;

    let env = CliEnv::new("demo");
    let codex = env.home.join(".codex");
    fs::create_dir_all(&codex).expect("codex dir");
    fs::write(codex.join("hooks.json"), b"{}").expect("hooks");
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o555)).expect("read-only");

    let (output, value) = run(
        command(&env, &["claude", "codex", "cursor-agent"]),
        &["bind", "--all", "--yes"],
    );
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).expect("restore");
    assert_eq!(output.status.code(), Some(0), "{value}");
    assert_eq!(result_of(&value, "codex"), "failed", "{value}");
    assert_eq!(result_of(&value, "claude_code"), "bound");
    assert_eq!(result_of(&value, "cursor"), "bound");

    let env = CliEnv::new("demo");
    let codex = env.home.join(".codex");
    fs::create_dir_all(&codex).expect("codex dir");
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o555)).expect("read-only");
    let (output, value) = run(command(&env, &["codex"]), &["bind", "--all", "--yes"]);
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).expect("restore");
    assert_ne!(output.status.code(), Some(0), "{value}");
    assert_eq!(result_of(&value, "codex"), "failed", "{value}");
}

#[test]
fn another_agendar_is_left_alone_unless_replace_is_passed() {
    let env = CliEnv::new("demo");
    let cursor = env.home.join(".cursor/mcp.json");
    fs::create_dir_all(cursor.parent().expect("dir")).expect("dir");
    let other = json!({"mcpServers": {"agendar": {
        "command": "/opt/other-build/agendar",
        "args": ["mcp", "--harness", "cursor"],
    }}});
    fs::write(&cursor, serde_json::to_vec(&other).expect("json")).expect("config");

    let (output, left) = run(
        command(&env, &["cursor-agent"]),
        &["bind", "--all", "--yes"],
    );
    assert_ne!(output.status.code(), Some(0));
    assert_eq!(result_of(&left, "cursor"), "other_agendar", "{left}");
    let kept: Value = serde_json::from_slice(&fs::read(&cursor).expect("read")).expect("json");
    assert_eq!(kept, other, "left untouched");

    let replaced = ok(
        command(&env, &["cursor-agent"]),
        &["bind", "--all", "--replace", "--yes"],
    );
    assert_eq!(result_of(&replaced, "cursor"), "bound", "{replaced}");
    let written: Value = serde_json::from_slice(&fs::read(&cursor).expect("read")).expect("json");
    assert_ne!(written, other);
    let backups = fs::read_dir(cursor.parent().expect("dir"))
        .expect("dir")
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("mcp.json.agendar-backup-")
        })
        .count();
    assert_eq!(backups, 1, "the replaced config is backed up");
}

#[test]
fn deprecated_gemini_cli_is_refused_for_bind_and_install_mcp_but_unbinds_old_entries() {
    let env = CliEnv::new("demo");
    for args in [
        &["bind", "--harness", "gemini"][..],
        &["install-mcp", "--harness", "gemini"][..],
    ] {
        let (output, _) = run(command(&env, &[]), args);
        assert_ne!(output.status.code(), Some(0), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("E_USAGE"), "{args:?}: {stderr}");
        assert!(stderr.contains("agy"), "{args:?}: {stderr}");
    }

    let mut detected = command(&env, &[]);
    detected.env("GEMINI_CLI", "1");
    let (output, _) = run(detected, &["bind"]);
    assert_ne!(output.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Could not tell which agent harness this shell runs in.")
    );

    let empty = ok(command(&env, &[]), &["bindings"]);
    assert!(
        empty["data"]["bindings"]
            .as_array()
            .expect("bindings")
            .iter()
            .all(|row| row["harness"] != "gemini")
    );

    let gemini = env.home.join(".gemini/settings.json");
    fs::create_dir_all(gemini.parent().expect("dir")).expect("dir");
    fs::write(
        &gemini,
        serde_json::to_vec(&json!({
            "mcpServers": {
                "agendar": {
                    "command": "/opt/old/agendar",
                    "args": ["mcp", "--harness", "gemini"]
                },
                "other": {"command": "keep"}
            }
        }))
        .expect("json"),
    )
    .expect("write");

    let listed = ok(command(&env, &[]), &["bindings"]);
    let row = listed["data"]["bindings"]
        .as_array()
        .expect("bindings")
        .iter()
        .find(|row| row["harness"] == "gemini")
        .cloned()
        .expect("gemini row shown when bound");
    assert_eq!(row["state"], "stale");

    ok(command(&env, &[]), &["unbind", "--harness", "gemini"]);
    let after: Value = serde_json::from_slice(&fs::read(&gemini).expect("read")).expect("json");
    assert!(after["mcpServers"].get("agendar").is_none());
    assert_eq!(after["mcpServers"]["other"]["command"], "keep");

    let cleared = ok(command(&env, &[]), &["bindings"]);
    assert!(
        cleared["data"]["bindings"]
            .as_array()
            .expect("bindings")
            .iter()
            .all(|row| row["harness"] != "gemini")
    );
}

#[cfg(unix)]
#[test]
fn unwritable_claude_settings_reports_that_file_and_not_the_vault() {
    use std::os::unix::fs::PermissionsExt as _;

    let env = CliEnv::new("demo");
    let claude = env.home.join(".claude");
    fs::create_dir_all(&claude).expect("claude dir");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o555)).expect("read-only dir");

    let (output, stdout_val) = run(
        command(&env, &[]),
        &["bind", "--harness", "claude_code", "--yes"],
    );
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).expect("restore dir");

    assert_ne!(output.status.code(), Some(0), "{stdout_val}");
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    let value: Value = serde_json::from_slice(&output.stderr).unwrap_or(stdout_val);
    assert_eq!(value["error"]["code"], "E_IO", "{stderr_str}");
    let message = value["error"]["message"]
        .as_str()
        .unwrap_or(stderr_str.as_ref());
    assert!(
        message.contains("~/.claude/settings.json"),
        "expected ~/.claude/settings.json in: {message}"
    );
    assert!(
        !message.contains("Vault"),
        "must not mention Vault in: {message}"
    );
}

#[test]
fn bind_agy_installs_and_unbinds_both_mcp_and_lifecycle_hooks() {
    let env = CliEnv::new("demo");
    let hooks_path = env.home.join(".gemini/config/hooks.json");
    fs::create_dir_all(hooks_path.parent().expect("dir")).expect("dir");
    fs::write(
        &hooks_path,
        r#"{"other-hook":{"Stop":[{"type":"command","command":"true"}]}}"#,
    )
    .expect("existing hook");

    let (output, value) = run(command(&env, &[]), &["bind", "--harness", "agy", "--yes"]);
    assert_eq!(output.status.code(), Some(0), "{value}");
    let hooks: Value =
        serde_json::from_slice(&fs::read(&hooks_path).expect("hooks.json")).expect("json");
    assert!(hooks["other-hook"].is_object(), "existing hook kept");
    assert!(
        hooks["agendar"]["SessionStart"][0]["command"]
            .as_str()
            .expect("cmd")
            .contains("hook --harness agy session-start")
    );
    assert!(
        hooks["agendar"]["PreInvocation"][0]["command"]
            .as_str()
            .expect("cmd")
            .contains("hook --harness agy user-prompt-submit")
    );
    assert!(
        hooks["agendar"]["Stop"][0]["command"]
            .as_str()
            .expect("cmd")
            .contains("hook --harness agy stop")
    );

    let (out_un, val_un) = run(command(&env, &[]), &["unbind", "--harness", "agy"]);
    assert_eq!(out_un.status.code(), Some(0), "{val_un}");
    let after: Value =
        serde_json::from_slice(&fs::read(&hooks_path).expect("hooks.json")).expect("json");
    assert!(after.get("agendar").is_none(), "agendar hooks removed");
    assert!(after["other-hook"].is_object(), "other hook still intact");
}

#[test]
fn bind_without_yes_is_a_plan_that_writes_nothing() {
    let env = CliEnv::new("demo");
    let settings = env.home.join(".claude/settings.json");
    let cursor = env.home.join(".cursor/mcp.json");

    for harness in ["claude_code", "cursor"] {
        let plan = ok(command(&env, &[]), &["bind", "--harness", harness]);
        assert_eq!(plan["data"]["dry_run"], true, "{plan}");
        assert_eq!(plan["data"]["installed"], false, "{plan}");
        assert!(plan["data"]["plan"].is_object(), "{plan}");
        assert!(
            plan["data"]["next"]
                .as_str()
                .is_some_and(|next| next.contains(&format!("bind --harness {harness} --yes"))),
            "{plan}"
        );
        ok(
            command(&env, &[]),
            &["bind", "--harness", harness, "--dry-run"],
        );
    }
    assert!(!settings.exists(), "a plan never writes Claude settings");
    assert!(!cursor.exists(), "a plan never writes the MCP config");

    let all = ok(command(&env, &["claude"]), &["bind", "--all"]);
    assert_eq!(all["data"]["dry_run"], true, "{all}");
    assert_eq!(result_of(&all, "claude_code"), "would_bind", "{all}");
    assert!(!settings.exists());

    ok(
        command(&env, &[]),
        &["bind", "--harness", "claude_code", "--yes"],
    );
    assert!(settings.exists(), "--yes writes");
}

#[test]
fn install_mcp_explains_that_hook_harnesses_use_hooks() {
    let env = CliEnv::new("demo");
    for harness in ["claude_code", "codex"] {
        let (output, _) = run(command(&env, &[]), &["install-mcp", "--harness", harness]);
        assert_ne!(output.status.code(), Some(0));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("E_UNSUPPORTED"), "{stderr}");
        assert!(stderr.contains("install-hooks --harness"), "{stderr}");
    }
}
