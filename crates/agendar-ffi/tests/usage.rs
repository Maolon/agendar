#![forbid(unsafe_code)]

use std::path::Path;

use agendar_core::model::UtcTime;
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};
use agendar_ffi::{Session, UsageCoverage};
use serde_json::{Value, json};

const MAC: &str = "h-00000000000000000000000001";
const MINI: &str = "h-00000000000000000000000002";
const PROJECT: &str = "mobile";

fn append(vault: &Path, writer: &str, seq: u64, id: u64, ts: UtcTime, kind: &str, body: Value) {
    let line = json!({
        "v": 1, "id": format!("{id:026}"), "seq": seq, "writer": writer,
        "ts": ts.canonical(), "project": PROJECT, "refs": {}, "kind": kind, "body": body,
    });
    let (host, file) = writer.split_once('/').expect("writer");
    let dir = vault.join("projects").join(PROJECT).join(host);
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join(format!("{file}.jsonl"));
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    text.push_str(&serde_json::to_string(&line).expect("json"));
    text.push('\n');
    std::fs::write(&path, text).expect("write");
}

fn hour(now: UtcTime, back: i64) -> String {
    let ms = now.millis() - now.millis().rem_euclid(3_600_000) - back * 3_600_000;
    agendar_core::runtime::usage::utc_from_millis(ms)
        .expect("hour")
        .canonical()
}

fn row(harness: &str, model: &str, input: u64, output: u64, reasoning: Option<u64>) -> Value {
    let mut row = json!({
        "harness": harness, "model": model, "requests": 3, "input": input,
        "cache_write": 7, "cache_read": 1000, "output": output,
    });
    if let Some(reasoning) = reasoning {
        row["reasoning"] = json!(reasoning);
    }
    row
}

#[test]
fn usage_reports_fill_project_stats_tokens() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = dir.path().join("vault");
    Service::init(&vault, &dir.path().join("mac")).expect("init");
    let now = SystemClock.now();
    let ago = |minutes: i64| now.add_millis(-minutes * 60_000);
    append(
        &vault,
        &format!("{MAC}/operator"),
        1,
        1,
        ago(600),
        "project.declared",
        json!({"title": "Mobile", "brief": "Fixture", "goal": "Tokens"}),
    );
    let steward = format!("{MINI}/steward");
    append(
        &vault,
        &steward,
        1,
        2,
        ago(150),
        "usage.reported",
        json!({"parser": 1, "through": ago(150).canonical(), "buckets": [
            {"start": hour(now, 3), "rows": [row("agy", "gemini-4-neon", 999, 999, None)]},
        ]}),
    );
    append(
        &vault,
        &steward,
        2,
        3,
        ago(30),
        "usage.reported",
        json!({"parser": 1, "through": ago(30).canonical(), "partial": ["agy:source_busy"], "buckets": [
            {"start": hour(now, 3), "rows": [row("agy", "gemini-4-neon", 10, 20, Some(5))]},
            {"start": hour(now, 2), "rows": [
                row("agy", "gemini-4-neon", 1, 2, Some(1)),
                row("claude_code", "claude-fable-5-2", 100, 200, None),
            ]},
            {"start": hour(now, 48), "rows": [row("pi", "kimi-k3", 5000, 5000, None)]},
        ]}),
    );
    let phone = Session::open(
        vault.display().to_string(),
        dir.path().join("phone").display().to_string(),
    )
    .expect("open");
    phone.refresh(5_000).expect("refresh");
    let page = phone.project(PROJECT.to_owned()).expect("project");
    let tokens = page.stats.tokens.expect("tokens");
    assert_eq!(tokens.input, 10 + 1 + 100);
    assert_eq!(tokens.cache_write, 21);
    assert_eq!(tokens.cache_read, 3000);
    assert_eq!(tokens.output, 20 + 2 + 200);
    assert_eq!(tokens.reasoning, Some(6));
    assert_eq!(tokens.coverage, UsageCoverage::Partial);
    assert_eq!(tokens.partial_reasons, vec!["agy:source_busy".to_owned()]);
    assert_eq!(tokens.through, Some(ago(30).canonical()));
    let harnesses: Vec<(&str, u64, u64)> = tokens
        .by_harness
        .iter()
        .map(|row| (row.harness.as_str(), row.output, row.requests))
        .collect();
    assert_eq!(harnesses, vec![("agy", 22, 6), ("claude_code", 200, 3)]);

    assert!(page.activity.iter().all(|row| !row.text.contains("usage")));
}

#[test]
fn a_project_without_reports_has_no_tokens() {
    let dir = tempfile::tempdir().expect("tempdir");
    let vault = dir.path().join("vault");
    Service::init(&vault, &dir.path().join("mac")).expect("init");
    append(
        &vault,
        &format!("{MAC}/operator"),
        1,
        1,
        SystemClock.now(),
        "project.declared",
        json!({"title": "Mobile", "brief": "Fixture", "goal": "Tokens"}),
    );
    let phone = Session::open(
        vault.display().to_string(),
        dir.path().join("phone").display().to_string(),
    )
    .expect("open");
    phone.refresh(5_000).expect("refresh");
    assert_eq!(
        phone
            .project(PROJECT.to_owned())
            .expect("project")
            .stats
            .tokens,
        None
    );
}
