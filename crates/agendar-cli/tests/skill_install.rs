mod support;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use support::{CliEnv, expect_success};

fn skill(env: &CliEnv, args: &[&str]) -> Value {
    let data = env.data.to_string_lossy().into_owned();
    let mut full = vec!["--data-dir", data.as_str(), "skill"];
    full.extend_from_slice(args);
    let output = env.command().args(&full).output().expect("run agendar");
    expect_success(&output, &format!("skill {}", args[0]))
}

fn agent<'a>(value: &'a Value, name: &str) -> &'a Value {
    value["data"]["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .find(|row| row["agent"] == name)
        .expect("agent row")
}

fn tree(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read dir").flatten() {
            let path = entry.path();
            out.push(path.clone());
            if entry.file_type().expect("type").is_dir() {
                stack.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn install_plans_by_default_links_with_yes_and_uninstall_removes_only_ours() {
    let env = CliEnv::new("demo");
    fs::create_dir_all(env.home.join(".claude")).expect("claude");
    let other = env.home.join(".agents/skills/agendar");
    fs::create_dir_all(&other).expect("other install");
    fs::write(other.join("SKILL.md"), b"from npx").expect("other skill");

    let before = tree(env.root.path());
    let plan = skill(&env, &["install"]);
    assert_eq!(plan["data"]["installed"], false);
    assert_eq!(plan["data"]["local"]["action"], "write");
    assert_eq!(agent(&plan, "claude")["action"], "link");
    assert_eq!(agent(&plan, "agents")["state"], "other_install");
    assert_eq!(agent(&plan, "agents")["action"], "skip");
    assert_eq!(agent(&plan, "agy")["state"], "no_agent");
    assert_eq!(tree(env.root.path()), before, "a plan writes nothing");

    let done = skill(&env, &["install", "--yes"]);
    assert_eq!(done["data"]["installed"], true);
    let print = env
        .command()
        .args(["skill", "print"])
        .output()
        .expect("skill print");
    let local = PathBuf::from(done["data"]["local"]["path"].as_str().expect("local path"));
    assert_eq!(
        fs::read(local.join("SKILL.md")).expect("local copy"),
        print.stdout
    );
    let claude = env.home.join(".claude/skills/agendar");
    #[cfg(unix)]
    assert_eq!(fs::read_link(&claude).expect("a link"), local);
    assert_eq!(
        fs::read(claude.join("SKILL.md")).expect("through link"),
        print.stdout
    );
    assert_eq!(fs::read(other.join("SKILL.md")).expect("kept"), b"from npx");
    assert!(!env.home.join(".gemini").exists());

    let status = skill(&env, &["status"]);
    assert_eq!(status["data"]["local"]["state"], "current");
    assert_eq!(
        status["data"]["local"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(status["data"]["local"]["sha256"], status["data"]["sha256"]);
    let ours = agent(&status, "claude")["state"].as_str().expect("state");
    assert!(["linked", "copy"].contains(&ours), "{ours}");
    #[cfg(unix)]
    assert_eq!(ours, "linked");

    fs::write(local.join("SKILL.md"), b"older skill").expect("age the copy");
    assert_eq!(skill(&env, &["status"])["data"]["local"]["state"], "stale");
    skill(&env, &["install", "--yes"]);
    assert_eq!(
        skill(&env, &["status"])["data"]["local"]["state"],
        "current"
    );
    assert_eq!(
        fs::read(claude.join("SKILL.md")).expect("follows"),
        print.stdout
    );

    let replaced = skill(&env, &["install", "--yes", "--replace"]);
    let backup = PathBuf::from(
        agent(&replaced, "agents")["backup"]
            .as_str()
            .expect("backup"),
    );
    assert_eq!(
        fs::read(backup.join("SKILL.md")).expect("backup"),
        b"from npx"
    );
    assert_eq!(
        fs::read(other.join("SKILL.md")).expect("now ours"),
        print.stdout
    );

    let agy = env.home.join(".gemini/config/skills/agendar");
    fs::create_dir_all(&agy).expect("agy other");
    let removed = skill(&env, &["uninstall"]);
    assert_eq!(agent(&removed, "claude")["action"], "remove");
    assert_eq!(agent(&removed, "agents")["action"], "remove");
    assert!(agent(&removed, "agy").get("action").is_none());
    assert!(fs::symlink_metadata(&claude).is_err());
    assert!(agy.is_dir());
    assert!(local.join("SKILL.md").is_file());

    skill(&env, &["uninstall", "--all"]);
    assert!(!local.exists());
    assert!(agy.is_dir());
}

#[test]
fn agy_links_into_gemini_config_skills_and_never_creates_gemini_skills() {
    let env = CliEnv::new("demo");
    fs::create_dir_all(env.home.join(".gemini/config")).expect("agy root");

    let done = skill(&env, &["install", "--yes"]);
    assert_eq!(done["data"]["installed"], true);
    assert_eq!(agent(&done, "agy")["action"], "link");

    let print = env
        .command()
        .args(["skill", "print"])
        .output()
        .expect("skill print");
    let agy_skill = env.home.join(".gemini/config/skills/agendar");
    assert_eq!(
        fs::read(agy_skill.join("SKILL.md")).expect("read through agy link"),
        print.stdout
    );
    assert!(!env.home.join(".gemini/skills").exists());
}

#[cfg(unix)]
#[test]
fn unwritable_agent_dir_does_not_stop_others_and_all_failing_exits_nonzero() {
    use std::os::unix::fs::PermissionsExt;

    let env = CliEnv::new("demo");
    let claude_skills = env.home.join(".claude/skills");
    let agents_skills = env.home.join(".agents/skills");
    fs::create_dir_all(&claude_skills).expect("claude skills");
    fs::create_dir_all(&agents_skills).expect("agents skills");
    fs::set_permissions(&claude_skills, fs::Permissions::from_mode(0o555)).expect("chmod 555");

    let partial = skill(&env, &["install", "--yes"]);
    assert_eq!(agent(&partial, "claude")["action"], "link");
    assert!(
        agent(&partial, "claude")["error"]
            .as_str()
            .is_some_and(|msg| !msg.is_empty()),
        "claude error recorded: {partial}"
    );
    assert_eq!(agent(&partial, "agents")["action"], "link");
    assert!(agent(&partial, "agents").get("error").is_none());
    assert!(agents_skills.join("agendar/SKILL.md").is_file());

    let env_all_fail = CliEnv::new("demo-fail");
    let only_claude = env_all_fail.home.join(".claude/skills");
    fs::create_dir_all(&only_claude).expect("only claude skills");
    fs::set_permissions(&only_claude, fs::Permissions::from_mode(0o555)).expect("chmod 555");
    let data = env_all_fail.data.to_string_lossy().into_owned();
    let output = env_all_fail
        .command()
        .args(["--data-dir", data.as_str(), "skill", "install", "--yes"])
        .output()
        .expect("run agendar");
    fs::set_permissions(&claude_skills, fs::Permissions::from_mode(0o755)).expect("restore");
    fs::set_permissions(&only_claude, fs::Permissions::from_mode(0o755)).expect("restore");
    assert!(
        !output.status.success(),
        "every entry failing exits non-zero"
    );
}

#[test]
fn no_opencode_entry_even_when_opencode_config_exists() {
    let env = CliEnv::new("demo");
    let opencode_skills = env.home.join(".config/opencode/skills");
    fs::create_dir_all(&opencode_skills).expect("opencode skills");

    let status = skill(&env, &["status"]);
    let agents = status["data"]["agents"].as_array().expect("agents");
    assert!(
        !agents.iter().any(|row| row["agent"] == "opencode"),
        "opencode must not appear: {status}"
    );

    skill(&env, &["install", "--yes"]);
    assert!(!opencode_skills.join("agendar").exists());
}
