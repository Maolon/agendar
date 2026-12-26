mod support;

use std::fs;
use std::io::Write;
use std::process::{Output, Stdio};

use serde_json::{Value, json};

use agendar_core::model::{EventId, ProjectSlug};
use support::{CliEnv, expect_error, expect_success};

const HARNESS: &str = "harness-mail-tags";

fn write_json(env: &CliEnv, name: &str, value: &Value) -> String {
    let path = env.root.path().join(name);
    fs::write(&path, serde_json::to_vec(value).expect("json")).expect("write");
    path.to_string_lossy().into_owned()
}

fn declare(env: &CliEnv, session: &str) {
    let project = write_json(
        env,
        "project.json",
        &json!({"title": "Tags", "brief": "Scratch.", "goal": "Tagged threads.", "glyph": "radar"}),
    );
    expect_success(
        &env.run_as(session, &["project", "declare", "--json", &project]),
        "project declare",
    );
}

fn setup(project: &str) -> CliEnv {
    let mut env = CliEnv::new(project);
    env.init();
    let session = env.session.clone();
    declare(&env, &session);
    env
}

fn human_thread(env: &CliEnv, subject: &str, body: &str) -> EventId {
    env.service()
        .mail_post_human(
            &ProjectSlug::parse(&env.project).expect("project"),
            None,
            Some(subject.to_owned()),
            None,
            None,
            body.to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("human post")
        .thread_id
}

fn run_stdin(env: &CliEnv, args: &[&str], stdin: &str) -> Output {
    let mut child = env
        .command()
        .arg("--vault")
        .arg(&env.vault)
        .arg("--data-dir")
        .arg(&env.data)
        .arg("--project")
        .arg(&env.project)
        .arg("--session")
        .arg(&env.session)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agendar");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(stdin.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("agendar output")
}

fn listed(env: &CliEnv, extra: &[&str]) -> Vec<(String, Vec<String>)> {
    let mut args = vec!["mail", "list"];
    args.extend_from_slice(extra);
    let value = expect_success(&env.run(&args), "mail list");
    value["data"]["threads"]
        .as_array()
        .expect("threads")
        .iter()
        .map(|thread| {
            let tags = thread["tags"]
                .as_array()
                .map(|tags| {
                    tags.iter()
                        .map(|tag| tag.as_str().expect("tag").to_owned())
                        .collect()
                })
                .unwrap_or_default();
            (thread["thread_id"].as_str().expect("id").to_owned(), tags)
        })
        .collect()
}

fn ids(list: &[(String, Vec<String>)]) -> Vec<&str> {
    let mut ids: Vec<&str> = list.iter().map(|(id, _)| id.as_str()).collect();
    ids.sort_unstable();
    ids
}

fn sorted(mut ids: Vec<&str>) -> Vec<&str> {
    ids.sort_unstable();
    ids
}

fn tags_of(env: &CliEnv, thread: &EventId) -> Vec<String> {
    listed(env, &["--all"])
        .into_iter()
        .find(|(id, _)| id == thread.as_str())
        .map(|(_, tags)| tags)
        .expect("thread listed")
}

#[test]
fn ack_tags_the_thread_it_picks_up_and_a_refused_tag_writes_nothing() {
    let env = setup("tagack");
    let thread = human_thread(&env, "Header", "The header overlaps the logo");

    let refused = expect_error(
        &env.run(&["mail", "ack", "--thread", thread.as_str(), "--tag", "ui"]),
        "E_USAGE",
        2,
    );
    assert_eq!(refused["error"]["field"], "/tag");
    let hint = refused["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("--new-tag"), "{hint}");
    assert_eq!(env.count_kind("mail.reacted"), 0, "the ack was not written");
    assert_eq!(env.count_kind("mail.tagged"), 0);

    expect_error(
        &env.run(&["mail", "ack", "--thread", thread.as_str(), "--new-tag"]),
        "E_USAGE",
        2,
    );

    let ack = [
        "mail",
        "ack",
        "--thread",
        thread.as_str(),
        "--emoji",
        "👀",
        "--tag",
        "ui",
        "--tag",
        "cold-wake",
        "--new-tag",
        "--request-id",
        "ack-header",
    ];
    let acked = expect_success(&env.run(&ack), "mail ack");
    let data = &acked["data"];
    assert_eq!(data["emoji"], "👀", "the ack fields stay: {data}");
    assert_eq!(data["already"], false);
    assert!(data["event_id"].is_string());
    assert_eq!(data["tagging"]["results"][0]["outcome"], "write");
    assert_eq!(
        data["tagging"]["event_ids"].as_array().expect("ids").len(),
        1
    );
    assert_eq!(tags_of(&env, &thread), ["ui", "cold-wake"]);
    assert_eq!(env.count_kind("mail.reacted"), 1);
    assert_eq!(env.count_kind("mail.tagged"), 1);

    let retried = expect_success(&env.run(&ack), "mail ack");
    assert_eq!(retried["data"]["event_id"], data["event_id"]);
    assert_eq!(
        retried["data"]["tagging"]["event_ids"],
        data["tagging"]["event_ids"]
    );
    assert_eq!(env.count_kind("mail.reacted"), 1);
    assert_eq!(env.count_kind("mail.tagged"), 1);

    let other = human_thread(&env, "Footer", "The footer is cut off");
    let plain = expect_success(
        &env.run(&["mail", "ack", "--thread", other.as_str()]),
        "mail ack",
    );
    assert!(plain["data"].get("tagging").is_none(), "{}", plain["data"]);
    assert_eq!(env.count_kind("mail.tagged"), 1);
}

#[test]
fn reply_tags_reuse_without_new_tag_and_the_proposal_guard_runs_first() {
    let env = setup("tagreply");
    let first = human_thread(&env, "Header", "The header overlaps the logo");
    let second = human_thread(&env, "Footer", "The footer is cut off");
    expect_success(
        &env.run(&[
            "mail",
            "tag",
            "--thread",
            first.as_str(),
            "--tag",
            "ui",
            "--new",
        ]),
        "mail tag",
    );

    let replied = expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            second.as_str(),
            "--message",
            "Fixed the footer padding",
            "--tag",
            "UI",
        ]),
        "mail reply",
    );
    assert!(replied["data"]["message_id"].is_string());
    assert_eq!(replied["data"]["tagging"]["results"][0]["outcome"], "write");
    assert_eq!(tags_of(&env, &second), ["ui"], "normalized and reused");
    let posted = env.count_kind("mail.posted");
    let tagged = env.count_kind("mail.tagged");

    let proposal = expect_error(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            second.as_str(),
            "--message",
            "Should I go with Option A or Option B?",
            "--tag",
            "brand-new",
            "--new-tag",
        ]),
        "E_USAGE",
        2,
    );
    assert_eq!(proposal["error"]["field"], "/message");
    let refused = expect_error(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            second.as_str(),
            "--message",
            "Also aligned the icons",
            "--tag",
            "brand-new",
        ]),
        "E_USAGE",
        2,
    );
    assert!(
        refused["error"]["hint"]
            .as_str()
            .expect("hint")
            .contains("--new-tag")
    );
    let near = expect_error(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            second.as_str(),
            "--message",
            "Also aligned the icons",
            "--tag",
            "uis",
            "--new-tag",
        ]),
        "E_USAGE",
        2,
    );
    assert!(
        near["error"]["hint"]
            .as_str()
            .expect("hint")
            .contains("--force-tag"),
        "{near}"
    );
    assert_eq!(env.count_kind("mail.posted"), posted, "nothing was written");
    assert_eq!(env.count_kind("mail.tagged"), tagged);

    let forced = expect_success(
        &env.run(&[
            "mail",
            "reply",
            "--thread",
            second.as_str(),
            "--message",
            "Also aligned the icons",
            "--tag",
            "ui",
            "--tag",
            "uis",
            "--new-tag",
            "--force-tag",
            "--resolve",
        ]),
        "mail reply",
    );
    assert_eq!(forced["data"]["status"], "resolved");
    assert_eq!(tags_of(&env, &second), ["ui", "uis"]);
}

#[test]
fn mail_tag_sets_clears_and_backfills_a_plan() {
    let env = setup("tagbatch");
    let a = human_thread(&env, "A", "First");
    let b = human_thread(&env, "B", "Second");
    let c = human_thread(&env, "C", "Third");

    let missing = expect_error(
        &env.run(&["mail", "tag", "--thread", a.as_str()]),
        "E_USAGE",
        2,
    );
    assert_eq!(missing["error"]["field"], "/tags");
    expect_error(
        &env.run(&[
            "mail",
            "tag",
            "--thread",
            a.as_str(),
            "--tag",
            "ui",
            "--clear",
        ]),
        "E_USAGE",
        2,
    );
    expect_error(
        &env.run(&["mail", "tag", "--thread", a.as_str(), "--batch", "-"]),
        "E_USAGE",
        2,
    );
    expect_error(&env.run(&["mail", "tag", "--tag", "ui"]), "E_USAGE", 2);

    let set = expect_success(
        &env.run(&[
            "mail",
            "tag",
            "--thread",
            a.as_str(),
            "--tag",
            "ui",
            "--new",
        ]),
        "mail tag",
    );
    assert_eq!(set["data"]["already"], false);
    let again = expect_success(
        &env.run(&["mail", "tag", "--thread", a.as_str(), "--tag", "ui"]),
        "mail tag",
    );
    assert_eq!(again["data"]["already"], true);
    assert_eq!(again["data"]["results"][0]["reason"], "same");
    assert_eq!(again["data"]["event_ids"], json!([]));
    assert_eq!(env.count_kind("mail.tagged"), 1);

    expect_success(
        &env.run(&["mail", "tag", "--thread", a.as_str(), "--clear"]),
        "mail tag",
    );
    assert!(tags_of(&env, &a).is_empty());
    assert!(!ids(&listed(&env, &["--untagged"])).contains(&a.as_str()));

    let plan = json!([
        {"thread_id": a.as_str(), "tags": ["bug"]},
        {"thread_id": b.as_str(), "tags": ["ui", "bug"]},
    ]);
    let file = write_json(&env, "plan.json", &plan);
    let dry = expect_success(
        &env.run(&["mail", "tag", "--batch", &file, "--dry-run"]),
        "mail tag",
    );
    assert_eq!(dry["data"]["dry_run"], true);
    let results = dry["data"]["results"].as_array().expect("results");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["outcome"], "write");
    assert_eq!(results[1]["outcome"], "reject");
    assert_eq!(results[1]["reason"], "new_tag");
    assert_eq!(results[1]["tag"], "ui");
    assert_eq!(results[1]["tags"], json!(["bug", "ui"]));
    assert_eq!(env.count_kind("mail.tagged"), 2, "a dry run writes nothing");
    expect_error(&env.run(&["mail", "tag", "--batch", &file]), "E_USAGE", 2);
    assert_eq!(
        env.count_kind("mail.tagged"),
        2,
        "a refused plan writes nothing"
    );

    let backfill = [
        "mail",
        "tag",
        "--batch",
        &file,
        "--new",
        "--request-id",
        "backfill-1",
    ];
    let written = expect_success(&env.run(&backfill), "mail tag");
    assert_eq!(written["data"]["already"], false);
    assert_eq!(
        written["data"]["event_ids"].as_array().expect("ids").len(),
        1
    );
    assert_eq!(env.count_kind("mail.tagged"), 3);
    let replayed = expect_success(&env.run(&backfill), "mail tag");
    assert_eq!(replayed["data"]["event_ids"], written["data"]["event_ids"]);
    assert_eq!(env.count_kind("mail.tagged"), 3, "a retry replays");
    let rerun = expect_success(&env.run(&["mail", "tag", "--batch", &file]), "mail tag");
    assert_eq!(rerun["data"]["already"], true, "the same plan is a no-op");
    assert_eq!(tags_of(&env, &b), ["bug", "ui"], "the triage tag first");

    let stdin_plan = json!([{"thread_id": c.as_str(), "tags": ["bugs"]}]).to_string();
    let near = expect_error(
        &run_stdin(&env, &["mail", "tag", "--batch", "-", "--new"], &stdin_plan),
        "E_USAGE",
        2,
    );
    assert!(
        near["error"]["hint"]
            .as_str()
            .expect("hint")
            .contains("--force")
    );
    let forced = expect_success(
        &run_stdin(
            &env,
            &["mail", "tag", "--batch", "-", "--new", "--force"],
            &stdin_plan,
        ),
        "mail tag",
    );
    assert_eq!(forced["data"]["results"][0]["outcome"], "write");
    assert_eq!(tags_of(&env, &c), ["bugs"]);

    let malformed = expect_error(
        &run_stdin(&env, &["mail", "tag", "--batch", "-"], "{\"thread_id\": 1}"),
        "E_USAGE",
        2,
    );
    assert_eq!(malformed["error"]["field"], "/batch");
}

#[test]
fn mail_tags_and_list_filter_by_tag_and_untagged() {
    let env = setup("taglist");
    let a = human_thread(&env, "A", "First");
    let b = human_thread(&env, "B", "Second");
    let c = human_thread(&env, "C", "Third");

    let empty = expect_success(&env.run(&["mail", "tags"]), "mail tags");
    assert_eq!(empty["data"]["project_tags"], json!([]));
    assert_eq!(
        empty["data"]["standard_tags"],
        json!(["feature", "bug", "question", "polish", "plan"])
    );
    assert_eq!(empty["data"]["aliases"], json!({}));
    assert_eq!(empty["data"]["untagged_open"], 3);
    assert_eq!(env.count_kind("mail.tagged"), 0, "read-only");

    let plan = json!([
        {"thread_id": a.as_str(), "tags": ["ui", "bug"]},
        {"thread_id": b.as_str(), "tags": ["ui"]},
    ]);
    let file = write_json(&env, "plan.json", &plan);
    expect_success(
        &env.run(&["mail", "tag", "--batch", &file, "--new"]),
        "mail tag",
    );

    let vocab = expect_success(&env.run(&["mail", "tags"]), "mail tags");
    let tags = vocab["data"]["project_tags"].as_array().expect("tags");
    assert_eq!(tags[0]["tag"], "ui", "most used first");
    assert_eq!(tags[0]["threads"], 2);
    assert_eq!(tags[0]["open_threads"], 2);
    assert_eq!(tags[1]["tag"], "bug");
    assert_eq!(vocab["data"]["untagged_open"], 1);
    let cached = expect_success(&env.run(&["--cached", "mail", "tags"]), "mail tags");
    assert_eq!(cached["data"]["untagged_open"], 1);

    assert_eq!(
        ids(&listed(&env, &["--tag", "ui"])),
        sorted(vec![a.as_str(), b.as_str()])
    );
    assert_eq!(
        ids(&listed(&env, &["--tag", "ui", "--tag", "bug"])),
        [a.as_str()],
        "every tag must match"
    );
    assert!(listed(&env, &["--tag", "ios"]).is_empty());
    assert_eq!(ids(&listed(&env, &["--untagged"])), [c.as_str()]);
    assert!(listed(&env, &["--untagged", "--tag", "ui"]).is_empty());
    let read = expect_success(
        &env.run(&["mail", "read", "--thread", c.as_str()]),
        "mail read",
    );
    assert_eq!(read["data"]["project_tags"][0]["tag"], "ui");
    expect_error(
        &env.run(&["mail", "list", "--tag", "Not A Tag!"]),
        "E_VALIDATION",
        2,
    );
}

#[test]
fn tag_merge_folds_tags_and_is_undone() {
    let env = setup("tagmerge");
    let a = human_thread(&env, "A", "First");
    let b = human_thread(&env, "B", "Second");
    let plan = json!([
        {"thread_id": a.as_str(), "tags": ["ui"]},
        {"thread_id": b.as_str(), "tags": ["frontend"]},
    ]);
    let file = write_json(&env, "plan.json", &plan);
    expect_success(
        &env.run(&["mail", "tag", "--batch", &file, "--new"]),
        "mail tag",
    );

    expect_error(&env.run(&["mail", "tag-merge", "--to", "ui"]), "E_USAGE", 2);
    let merge = [
        "mail",
        "tag-merge",
        "--from",
        "frontend",
        "--to",
        "ui",
        "--request-id",
        "merge-frontend",
    ];
    let merged = expect_success(&env.run(&merge), "mail tag-merge");
    assert_eq!(merged["data"]["already"], false);
    assert!(merged["data"]["event_id"].is_string());
    let retried = expect_success(&env.run(&merge), "mail tag-merge");
    assert_eq!(retried["data"]["event_id"], merged["data"]["event_id"]);
    assert_eq!(env.count_kind("mail.tag_merged"), 1);
    let again = expect_success(
        &env.run(&["mail", "tag-merge", "--from", "frontend", "--to", "ui"]),
        "mail tag-merge",
    );
    assert_eq!(again["data"]["already"], true);

    assert_eq!(tags_of(&env, &b), ["ui"]);
    assert_eq!(
        ids(&listed(&env, &["--tag", "ui"])),
        sorted(vec![a.as_str(), b.as_str()])
    );
    assert_eq!(
        ids(&listed(&env, &["--tag", "frontend"])),
        sorted(vec![a.as_str(), b.as_str()]),
        "a filter reads through the alias"
    );
    let vocab = expect_success(&env.run(&["mail", "tags"]), "mail tags");
    assert_eq!(vocab["data"]["aliases"], json!({"frontend": "ui"}));

    expect_error(
        &env.run(&["mail", "tag-merge", "--from", "ui", "--to", "frontend"]),
        "E_USAGE",
        2,
    );

    expect_success(
        &env.run(&[
            "mail",
            "tag-merge",
            "--from",
            "frontend",
            "--to",
            "frontend",
        ]),
        "mail tag-merge",
    );
    assert_eq!(tags_of(&env, &b), ["frontend"]);
    assert_eq!(ids(&listed(&env, &["--tag", "ui"])), [a.as_str()]);
    let vocab = expect_success(&env.run(&["mail", "tags"]), "mail tags");
    assert_eq!(vocab["data"]["aliases"], json!({}));
}

fn hook(env: &CliEnv, action: &str) -> Output {
    let event = match action {
        "session-start" => "SessionStart",
        _ => "PostToolUse",
    };
    let mut input = json!({"session_id": HARNESS, "cwd": env.repo, "hook_event_name": event});
    if action == "session-start" {
        input["source"] = json!("startup");
    } else {
        input["tool_name"] = json!("Bash");
        input["tool_input"] = json!({"command": "ls"});
        input["tool_response"] = json!({"stdout": "ok"});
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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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

fn context(output: &Output) -> String {
    assert_eq!(
        output.status.code(),
        Some(0),
        "hook failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("hook JSON");
    value["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext")
        .to_owned()
}

fn hint_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.starts_with("Tag untagged threads"))
        .collect()
}

#[test]
fn hooks_ask_once_to_tag_untagged_threads_reusing_project_tags() {
    let mut env = CliEnv::new("taghooks");
    env.init();
    let text = context(&hook(&env, "session-start"));
    let marker = "Agendar session ";
    let from = text.find(marker).expect("session marker") + marker.len();
    let session = text[from..].split_once('.').expect("end").0.to_owned();
    declare(&env, &session);

    let first = human_thread(&env, "Header", "The header overlaps the logo");
    let second = human_thread(&env, "Footer", "The footer is cut off");
    let told = context(&hook(&env, "post-tool-use"));
    let hints = hint_lines(&told);
    assert_eq!(hints.len(), 1, "one line for every untagged thread: {told}");
    assert!(!hints[0].contains("reuse:"), "{told}");
    assert!(
        hints[0].contains("mail ack --thread <id> --emoji 👀 --tag <triage> [--tag <scope>]"),
        "{told}"
    );
    assert!(
        hints[0].contains("Put 1 triage tag first: feature, bug, question, polish, plan"),
        "the built-in triage tags lead: {told}"
    );
    assert!(hints[0].contains("no `--new-tag` needed"), "{told}");
    assert!(
        hints[0].contains("--new-tag` only for a new scope tag"),
        "{told}"
    );

    let plan = json!([{"thread_id": first.as_str(), "tags": ["ui", "ios", "bug"]}]);
    let file = write_json(&env, "plan.json", &plan);
    expect_success(
        &env.run_as(&session, &["mail", "tag", "--batch", &file, "--new"]),
        "mail tag",
    );
    let project = ProjectSlug::parse(&env.project).expect("project");
    for thread in [&first, &second] {
        env.service()
            .mail_post_human(
                &project,
                Some(thread),
                None,
                None,
                None,
                "Any news?".to_owned(),
                Vec::new(),
                Vec::new(),
            )
            .expect("follow-up");
    }
    let told = context(&hook(&env, "post-tool-use"));
    let hints = hint_lines(&told);
    assert_eq!(hints.len(), 1, "{told}");
    assert!(
        hints[0].contains("scope tags (reuse: ios, ui)")
            || hints[0].contains("scope tags (reuse: ui, ios)"),
        "{told}"
    );

    expect_success(
        &env.run_as(
            &session,
            &["mail", "tag", "--thread", second.as_str(), "--tag", "ui"],
        ),
        "mail tag",
    );
    env.service()
        .mail_post_human(
            &project,
            Some(&second),
            None,
            None,
            None,
            "Still cut off".to_owned(),
            Vec::new(),
            Vec::new(),
        )
        .expect("follow-up");
    let told = context(&hook(&env, "post-tool-use"));
    assert!(told.contains("Still cut off"), "{told}");
    assert!(hint_lines(&told).is_empty(), "{told}");
}

#[test]
fn standard_triage_tags_need_no_new_tag_and_lead_the_set() {
    let env = setup("tagtriage");
    let thread = human_thread(&env, "Dark mode", "Feature request: a dark mode");

    let acked = expect_success(
        &env.run(&[
            "mail",
            "ack",
            "--thread",
            thread.as_str(),
            "--tag",
            "feature request",
        ]),
        "mail ack",
    );
    assert_eq!(acked["data"]["tagging"]["results"][0]["outcome"], "write");
    assert_eq!(tags_of(&env, &thread), ["feature"]);

    let other = human_thread(&env, "Crash", "Bug report: the app crashes");
    expect_success(
        &env.run(&[
            "mail",
            "tag",
            "--thread",
            other.as_str(),
            "--tag",
            "ios",
            "--tag",
            "bug-report",
            "--new",
        ]),
        "mail tag",
    );
    assert_eq!(tags_of(&env, &other), ["bug", "ios"]);
    for (raw, want) in [
        ("feat", "feature"),
        ("bugfix", "bug"),
        ("Question", "question"),
    ] {
        let fresh = human_thread(&env, raw, "Another one");
        expect_success(
            &env.run(&["mail", "tag", "--thread", fresh.as_str(), "--tag", raw]),
            "mail tag",
        );
        assert_eq!(tags_of(&env, &fresh), [want], "{raw}");
    }

    let near = expect_error(
        &env.run(&[
            "mail",
            "tag",
            "--thread",
            thread.as_str(),
            "--tag",
            "featur",
            "--new",
        ]),
        "E_USAGE",
        2,
    );
    let hint = near["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("`feature`"), "{hint}");

    let vocab = expect_success(&env.run(&["mail", "tags"]), "mail tags");
    assert_eq!(
        vocab["data"]["standard_tags"],
        json!(["feature", "bug", "question", "polish", "plan"])
    );
    let counted: Vec<(String, u64)> = vocab["data"]["project_tags"]
        .as_array()
        .expect("tags")
        .iter()
        .map(|tag| {
            (
                tag["tag"].as_str().expect("tag").to_owned(),
                tag["threads"].as_u64().expect("threads"),
            )
        })
        .collect();
    assert!(counted.contains(&("bug".to_owned(), 2)), "{counted:?}");
    assert!(counted.contains(&("feature".to_owned(), 2)), "{counted:?}");
    assert!(counted.contains(&("ios".to_owned(), 1)), "{counted:?}");
    assert!(
        !counted.iter().any(|(tag, _)| tag == "polish"),
        "counts stay truthful: {counted:?}"
    );
}
