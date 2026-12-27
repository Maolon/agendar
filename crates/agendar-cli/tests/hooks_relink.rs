mod support;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde_json::{Value, json};

use support::{CliEnv, expect_success};

const ID: &str = "conversation";

fn hook(env: &CliEnv, action: &str, id: &str, cwd: &Path, source: &str) -> Output {
    let mut child = env
        .command()
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .args(["hook", action])
        .env("AGENDAR_HOOK_PID", std::process::id().to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn hook");
    let input = json!({
        "session_id": id,
        "cwd": cwd,
        "source": source,
        "stop_hook_active": false,
        "last_assistant_message": "Done.",
    });
    child
        .stdin
        .take()
        .expect("hook stdin")
        .write_all(&serde_json::to_vec(&input).expect("hook input"))
        .expect("write hook stdin");
    child.wait_with_output().expect("wait hook")
}

fn context(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "hook failed: {stderr}");
    assert_eq!(stderr, "", "a hook that works prints no error");
    if output.stdout.is_empty() {
        return String::new();
    }
    let value: Value = serde_json::from_slice(&output.stdout).expect("hook JSON");
    value["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext")
        .replace('"', "'")
}

fn session_in(context: &str) -> String {
    let marker = "Agendar session ";
    let from = context.find(marker).expect("session marker") + marker.len();
    context[from..].split_once('.').expect("end").0.to_owned()
}

fn link(env: &CliEnv, project: &str, repo: &Path) {
    let output = env
        .command()
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .args(["--project", project, "project", "link", "--repo"])
        .arg(repo)
        .output()
        .expect("project link");
    expect_success(&output, "project link");
}

fn running() -> (CliEnv, String) {
    let mut env = CliEnv::new("demo");
    env.init();
    let start = context(&hook(&env, "session-start", ID, &env.repo, "startup"));
    let session = session_in(&start);
    (env, session)
}

fn other_repo(env: &CliEnv, project: &str) -> PathBuf {
    let repo = env.root.path().join(project);
    fs::create_dir_all(&repo).expect("other repo");
    link(env, project, &repo);
    repo
}

#[test]
fn a_relinked_repository_moves_the_running_session_to_the_new_project() {
    let (env, first) = running();
    link(&env, "next", &env.repo);

    assert_eq!(context(&hook(&env, "stop", ID, &env.repo, "")), "");
    let told = context(&hook(&env, "post-tool-use", ID, &env.repo, ""));
    let second = session_in(&told);
    assert_ne!(second, first, "a session belongs to one project");
    assert!(
        told.contains("--project 'next'") && told.contains(&format!("--session '{second}'")),
        "the new prefix: {told}"
    );
    assert!(
        told.contains("--project 'demo'") && told.contains(&format!("--session '{first}'")),
        "the old prefix, for what is still open there: {told}"
    );

    for action in ["post-tool-use", "user-prompt-submit", "stop"] {
        assert_eq!(context(&hook(&env, action, ID, &env.repo, "")), "");
    }
    let again = context(&hook(&env, "session-start", ID, &env.repo, "compact"));
    assert_eq!(session_in(&again), second);
}

#[test]
fn a_session_start_after_a_relink_is_the_one_that_tells() {
    let (env, first) = running();
    link(&env, "next", &env.repo);
    assert_eq!(context(&hook(&env, "stop", ID, &env.repo, "")), "");
    let start = context(&hook(&env, "session-start", ID, &env.repo, "compact"));
    assert_ne!(session_in(&start), first);
    assert_eq!(context(&hook(&env, "post-tool-use", ID, &env.repo, "")), "");
}

#[test]
fn a_relink_is_followed_from_an_unlinked_folder_too() {
    let (env, first) = running();
    link(&env, "next", &env.repo);
    let umbrella = env.root.path();
    let told = context(&hook(&env, "user-prompt-submit", ID, umbrella, ""));
    assert_ne!(session_in(&told), first);
    assert!(told.contains("--project 'next'"), "{told}");
    assert_eq!(context(&hook(&env, "stop", ID, umbrella, "")), "");
}

#[test]
fn a_repository_linked_back_returns_to_its_first_session() {
    let (env, first) = running();
    link(&env, "next", &env.repo);
    context(&hook(&env, "post-tool-use", ID, &env.repo, ""));
    link(&env, "demo", &env.repo);
    assert_eq!(context(&hook(&env, "stop", ID, &env.repo, "")), "");
    let start = context(&hook(&env, "session-start", ID, &env.repo, "compact"));
    assert_eq!(session_in(&start), first);
}

#[test]
fn moving_into_another_projects_repository_keeps_the_session() {
    let (env, first) = running();
    let other = other_repo(&env, "other");
    for action in ["post-tool-use", "user-prompt-submit", "stop"] {
        assert_eq!(context(&hook(&env, action, ID, &other, "")), "", "{action}");
    }
    let compact = context(&hook(&env, "session-start", ID, &other, "compact"));
    assert_eq!(session_in(&compact), first);
    assert!(compact.contains("--project 'demo'"), "{compact}");

    let clear = context(&hook(&env, "session-start", "cleared", &other, "clear"));
    assert_ne!(session_in(&clear), first);
    assert!(clear.contains("--project 'other'"), "{clear}");
    assert_eq!(context(&hook(&env, "stop", "cleared", &other, "")), "");
}

#[test]
fn a_relink_wins_over_a_session_in_a_third_project() {
    let (env, _) = running();
    let other = other_repo(&env, "other");
    context(&hook(&env, "session-start", ID, &other, "clear"));
    link(&env, "next", &env.repo);
    let told = context(&hook(&env, "post-tool-use", ID, &env.repo, ""));
    assert!(told.contains("--project 'next'"), "{told}");
}
