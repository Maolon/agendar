use std::path::Path;

use agendar_core::index::query::usage_reported_events;
use agendar_core::model::{ProjectSlug, SourcePath, UtcTime, parse_event};
use agendar_core::reduce::usage_rollup::{LOOKBACK_MS, project_tokens_24h};
use agendar_core::runtime::Config;
use agendar_core::runtime::presence::PresenceFile;
use agendar_core::runtime::usage::{Attribution, RETENTION_MS, Sources, UsageScanner, publish_due};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000;

fn iso(ms: i64) -> String {
    agendar_core::runtime::usage::utc_from_millis(ms)
        .expect("time")
        .canonical()
}

fn claude(ts: i64, id: &str, input: u64, output: u64) -> String {
    format!(
        "{{\"type\":\"assistant\",\"timestamp\":\"{}\",\"cwd\":\"/work/app\",\"sessionId\":\"s\",\
         \"requestId\":\"r-{id}\",\"message\":{{\"id\":\"{id}\",\"model\":\"claude-fable-5-2\",\
         \"usage\":{{\"input_tokens\":{input},\"cache_creation_input_tokens\":3,\
         \"cache_read_input_tokens\":100,\"output_tokens\":{output}}}}}}}\n",
        iso(ts)
    )
}

fn append(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    let mut old = std::fs::read_to_string(path).unwrap_or_default();
    old.push_str(text);
    std::fs::write(path, old).expect("write");
}

fn age_identity(data: &Path, now: UtcTime) {
    let path = data.join("identity.json");
    let mut identity: Value =
        serde_json::from_slice(&std::fs::read(&path).expect("identity")).expect("json");
    identity["created_at"] = json!(now.add_millis(-3 * 24 * HOUR).canonical());
    std::fs::write(&path, serde_json::to_vec(&identity).expect("json")).expect("write");
}

fn steward_lines(vault: &Path, project: &str) -> usize {
    let projects = vault.join("projects").join(project);
    std::fs::read_dir(&projects)
        .map(|hosts| {
            hosts
                .filter_map(Result::ok)
                .map(|host| host.path().join("steward.jsonl"))
                .filter_map(|path| std::fs::read_to_string(path).ok())
                .map(|text| {
                    text.lines()
                        .filter(|line| line.contains("usage.reported"))
                        .count()
                })
                .sum()
        })
        .unwrap_or(0)
}

#[test]
fn closed_hours_publish_once_and_other_hosts_read_them() {
    let dir = tempfile::tempdir().expect("dir");
    let vault = dir.path().join("vault");
    let data = dir.path().join("data");
    let home = dir.path().join("home");
    Service::init(&vault, &data).expect("init");
    let now = SystemClock.now();
    age_identity(&data, now);
    let service = Service::open(&vault, &data).expect("reopen");
    declare(&vault, service.host().as_str(), now);
    let state_before = canonical(&service, now);

    let log = home.join(".claude/projects/-work-app/s.jsonl");
    let now_ms = now.millis();
    append(&log, &claude(now_ms - 2 * HOUR, "m1", 10, 20));
    append(&log, &claude(now_ms - 26 * HOUR, "m0", 1, 2));
    append(&log, &claude(now_ms, "m-now", 1000, 1000));
    let mut config = Config::default();
    config
        .repos
        .insert("/work/app".into(), ProjectSlug::parse("app").expect("slug"));
    let attribution = Attribution::new(&config, None, &PresenceFile::default(), Some(&home));
    let sources = Sources::under(&home);
    let mut scanner = UsageScanner::open(&data)
        .expect("scanner")
        .with_horizon(RETENTION_MS);
    scanner.refresh(&sources, &attribution, now_ms);

    let first = publish_due(&service, &config, &mut scanner, now).expect("publish");
    assert_eq!((first.events, first.buckets), (2, 4));
    let again = publish_due(&service, &config, &mut scanner, now).expect("again");
    assert_eq!((again.events, again.buckets), (0, 0));
    assert_eq!(steward_lines(&vault, "app"), 1);

    append(&log, &claude(now_ms - 2 * HOUR, "m2", 5, 5));
    scanner.refresh(&sources, &attribution, now_ms);
    let late = publish_due(&service, &config, &mut scanner, now).expect("late");
    assert_eq!((late.events, late.buckets), (2, 2));
    assert_eq!(steward_lines(&vault, "app"), 2);

    let fresh = service.refresh(now, false).expect("refresh");
    let slug = ProjectSlug::parse("app").expect("slug");
    let events =
        usage_reported_events(&fresh.index, &slug, now.add_millis(-LOOKBACK_MS)).expect("events");
    assert_eq!(events.len(), 2);
    let remote = project_tokens_24h(None, None, &events, now).expect("remote");
    assert_eq!((remote.input, remote.output), (15, 25));
    assert_eq!(remote.cache_write, 6);
    assert_eq!(remote.by_harness[0].requests, 2);
    assert!(remote.through.is_some());
    let local = scanner.usage_for(&slug, now_ms - 24 * HOUR);
    let mine = project_tokens_24h(Some(service.host()), local.clone(), &events, now);
    assert_eq!(mine, local);

    assert_eq!(state_before, canonical(&service, now));
    assert!(fresh.state.projects.contains_key(&slug));
}

fn canonical(service: &Service, now: UtcTime) -> Value {
    let mut state = serde_json::to_value(service.export_state(now).expect("state")).expect("json");
    state
        .as_object_mut()
        .expect("object")
        .remove("event_set_digest");
    state
}

fn declare(vault: &Path, host: &str, now: UtcTime) {
    let line = json!({
        "v": 1, "id": "01M8F9ZQK47M1GBXE138247501", "seq": 1,
        "writer": format!("{host}/operator"), "ts": now.add_millis(-10 * HOUR).canonical(),
        "project": "app", "refs": {}, "kind": "project.declared",
        "body": {"title": "App", "brief": "Fixture", "goal": "Tokens"},
    });
    append(
        &vault.join("projects/app").join(host).join("operator.jsonl"),
        &format!("{}\n", serde_json::to_string(&line).expect("json")),
    );
}

fn line(writer: &str, body: Value) -> Vec<u8> {
    let mut text = serde_json::to_string(&json!({
        "v": 1, "id": "01M8F9ZQK47M1GBXE138247500", "seq": 1, "writer": writer,
        "ts": "2026-11-27T09:00:00.000Z", "project": "app", "refs": {},
        "kind": "usage.reported", "body": body,
    }))
    .expect("json");
    text.push('\n');
    text.into_bytes()
}

fn parse(writer: &str, body: Value) -> Result<(), String> {
    let (host, file) = writer.split_once('/').expect("writer");
    let source = SourcePath::from_relative_path(&format!("projects/app/{host}/{file}.jsonl"))
        .expect("source");
    parse_event(&line(writer, body), &source)
        .map(|_| ())
        .map_err(|error| error.detail().unwrap_or("none").to_owned())
}

fn body(row: Value) -> Value {
    json!({"parser": 1, "through": "2026-11-27T09:00:00.000Z", "partial": ["agy:source_busy"],
           "buckets": [{"start": "2026-11-27T08:00:00.000Z", "rows": [row]}]})
}

fn good_row() -> Value {
    json!({"harness": "agy", "model": "gemini-4-neon", "requests": 61, "input": 512340,
           "cache_write": 0, "cache_read": 15820113, "output": 90412, "reasoning": 33870})
}

#[test]
fn a_usage_report_is_numbers_only_from_a_steward() {
    let steward = "h-00000000000000000000000001/steward";
    assert_eq!(parse(steward, body(good_row())), Ok(()));
    assert_eq!(
        parse("h-00000000000000000000000001/operator", body(good_row())),
        Err("writer_role_forbidden".into())
    );
    let with = |key: &str, value: Value| {
        let mut row = good_row();
        row[key] = value;
        body(row)
    };
    assert_eq!(
        parse(steward, with("reasoning", json!(90413))),
        Err("usage_reasoning".into())
    );
    assert_eq!(
        parse(steward, with("model", json!("/home/me/x"))),
        Err("usage_model".into())
    );
    assert_eq!(
        parse(steward, with("harness", json!("Claude Code"))),
        Err("usage_harness".into())
    );
    assert_eq!(
        parse(steward, with("output", json!(1_u64 << 45))),
        Err("usage_count".into())
    );
    let mut unaligned = body(good_row());
    unaligned["buckets"][0]["start"] = json!("2026-11-27T08:30:00.000Z");
    assert_eq!(parse(steward, unaligned), Err("usage_bucket_start".into()));
    let mut empty = body(good_row());
    empty["buckets"] = json!([]);
    assert_eq!(parse(steward, empty), Err("usage_buckets".into()));
    let mut parser = body(good_row());
    parser["parser"] = json!(0);
    assert_eq!(parser.get("parser"), Some(&json!(0)));
    assert_eq!(parse(steward, parser), Err("usage_parser".into()));
    let mut text = body(good_row());
    text["partial"] = json!(["Some prose here"]);
    assert_eq!(parse(steward, text), Err("usage_partial".into()));
    let mut extra = body(good_row());
    extra["buckets"][0]["rows"][0]["session"] = json!("s-1");
    assert!(parse(steward, extra).is_err());
}
