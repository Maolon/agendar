use std::path::Path;

use agendar_core::index::decode::{DECODER_VERSION, OlderReader, simulate_older_reader};
use agendar_core::index::query::{usage_by_session_events, usage_reported_events};
use agendar_core::model::{EventPayload, ProjectSlug, SessionId, SourcePath, UtcTime, parse_event};
use agendar_core::reduce::usage_rollup::{
    LOOKBACK_MS, project_token_analytics, project_tokens_24h,
};
use agendar_core::reduce::usage_sessions::project_session_analytics;
use agendar_core::runtime::presence::PresenceFile;
use agendar_core::runtime::usage::{Attribution, RETENTION_MS, Sources, UsageScanner, publish_due};
use agendar_core::runtime::{Config, RuntimeState};
use agendar_core::service::Service;
use agendar_core::vault::{Clock, SystemClock};
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000;
const SESSION: &str = "01M9100000000000000000001R";

fn iso(ms: i64) -> String {
    agendar_core::runtime::usage::utc_from_millis(ms)
        .expect("time")
        .canonical()
}

fn claude(ts: i64, session: &str, id: &str, input: u64, output: u64) -> String {
    format!(
        "{{\"type\":\"assistant\",\"timestamp\":\"{}\",\"cwd\":\"/work/app\",\"sessionId\":\"{session}\",\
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

fn runtime(now: UtcTime) -> RuntimeState {
    let mut runtime = RuntimeState::default();
    let session = serde_json::from_value(json!({
        "project": "app", "harness": "claude_code", "harness_session_id": "claude-main",
        "pid": 1, "process_start": 1, "repo_root": "/work/app",
        "registered_at": now.add_millis(-5 * HOUR).canonical(),
        "started": true, "lost": false, "sealed": false,
    }))
    .expect("session");
    runtime
        .sessions
        .insert(SessionId::parse(SESSION).expect("id"), session);
    runtime
}

fn sums(rows: impl Iterator<Item = agendar_core::model::UsageBucketRow>) -> [u64; 5] {
    rows.fold([0; 5], |sum, row| {
        [
            sum[0] + row.requests,
            sum[1] + row.input,
            sum[2] + row.cache_write,
            sum[3] + row.cache_read,
            sum[4] + row.output,
        ]
    })
}

#[test]
fn sessions_publish_beside_usage_reported_and_older_readers_keep_their_totals() {
    let dir = tempfile::tempdir().expect("dir");
    let vault = dir.path().join("vault");
    let data = dir.path().join("data");
    let home = dir.path().join("home");
    Service::init(&vault, &data).expect("init");
    let now = SystemClock.now();
    age_identity(&data, now);
    let service = Service::open(&vault, &data).expect("reopen");
    declare(&vault, service.host().as_str(), now);

    let now_ms = now.millis();
    let projects = home.join(".claude/projects/-work-app");
    append(
        &projects.join("claude-main.jsonl"),
        &claude(now_ms - 2 * HOUR, "claude-main", "m1", 10, 20),
    );
    append(
        &projects.join("claude-main/subagents/agent-1.jsonl"),
        &claude(now_ms - 2 * HOUR, "claude-main", "s1", 7, 8),
    );
    append(
        &projects.join("claude-other.jsonl"),
        &claude(now_ms - 2 * HOUR, "claude-other", "o1", 1, 2),
    );
    append(
        &projects.join("claude-other.jsonl"),
        &claude(now_ms - 3 * HOUR, "claude-other", "o2", 4, 4),
    );
    let mut config = Config::default();
    config
        .repos
        .insert("/work/app".into(), ProjectSlug::parse("app").expect("slug"));
    let runtime = runtime(now);
    let attribution = Attribution::new(
        &config,
        Some(&runtime),
        &PresenceFile::default(),
        Some(&home),
    );
    let mut scanner = UsageScanner::open(&data)
        .expect("scanner")
        .with_horizon(RETENTION_MS);
    scanner.refresh(&Sources::under(&home), &attribution, now_ms);

    let first = publish_due(&service, &config, &mut scanner, now).expect("publish");
    assert_eq!((first.events, first.buckets), (2, 4));
    let again = publish_due(&service, &config, &mut scanner, now).expect("again");
    assert_eq!((again.events, again.buckets), (0, 0));

    let local = scanner.session_rows(now_ms - 24 * HOUR);
    let main = local
        .iter()
        .find(|row| row.session.as_ref().map(SessionId::as_str) == Some(SESSION))
        .expect("main");
    assert_eq!((main.row.requests, main.sub_requests), (2, 1));
    assert_eq!((main.row.input, main.row.output), (17, 28));
    let none = local
        .iter()
        .find(|row| row.session.is_none())
        .expect("none");
    assert_eq!((none.row.requests, none.row.output), (2, 6));

    let slug = ProjectSlug::parse("app").expect("slug");
    let fresh = service.refresh(now, false).expect("refresh");
    let since = now.add_millis(-LOOKBACK_MS);
    let reported = usage_reported_events(&fresh.index, &slug, since).expect("reported");
    let split = usage_by_session_events(&fresh.index, &slug, since).expect("split");
    assert_eq!((reported.len(), split.len()), (1, 1));
    let (EventPayload::UsageReported(totals), EventPayload::UsageBySession(by_session)) =
        (&reported[0].payload, &split[0].payload)
    else {
        panic!("kinds");
    };
    assert_eq!(totals.buckets.len(), by_session.buckets.len());
    for (total, bucket) in totals.buckets.iter().zip(&by_session.buckets) {
        assert_eq!(total.start, bucket.start);
        assert_eq!(
            sums(total.rows.iter().cloned()),
            sums(bucket.rows.iter().map(|row| row.usage()))
        );
    }
    let line = serde_json::to_string(&split[0]).expect("json");
    assert!(!line.contains("claude-main") && !line.contains("claude-other"));
    assert!(line.contains(SESSION));
    let source = SourcePath::from_relative_path(&format!(
        "projects/app/{}/steward.jsonl",
        service.host().as_str()
    ))
    .expect("source");
    let decoded = parse_event(format!("{line}\n").as_bytes(), &source).expect("decodes");
    assert_eq!(decoded, split[0]);

    let mut events = reported.clone();
    events.extend(split.clone());
    let analytics = project_token_analytics(None, None, false, &reported, now, None);
    let sessions = project_session_analytics(None, None, &events, now, None);
    let week = analytics.tokens_7d.clone().expect("7d");
    let summed: u64 = sessions.sessions_7d.iter().map(|row| row.total()).sum();
    assert_eq!(summed, week.total());
    let named = sessions
        .sessions_7d
        .iter()
        .find(|row| row.session.is_some())
        .expect("named");
    assert_eq!(named.session.as_ref().map(SessionId::as_str), Some(SESSION));
    assert_eq!(named.requests, 2);
    let remote_24h = project_tokens_24h(None, None, &reported, now).expect("24h");

    let older = {
        let _older = simulate_older_reader(OlderReader {
            version: "0.2.0+w10".to_owned(),
            unknown_kinds: vec!["usage.by_session".to_owned()],
            ..OlderReader::default()
        });
        service.refresh(now, false).expect("older refresh")
    };
    assert!(
        usage_by_session_events(&older.index, &slug, since)
            .expect("none")
            .is_empty()
    );
    let older_reported = usage_reported_events(&older.index, &slug, since).expect("reported");
    assert_eq!(older_reported, reported);
    assert_eq!(
        project_tokens_24h(None, None, &older_reported, now),
        Some(remote_24h)
    );
    assert_eq!(
        project_token_analytics(None, None, false, &older_reported, now, None),
        analytics
    );
    let quarantined: i64 = older
        .index
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM raw_events WHERE kind = 'usage.by_session' AND status = 'quarantined'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(quarantined, 1, "the line is kept for an upgrade");
    assert_eq!(older.state.projects, fresh.state.projects);
    assert_eq!(older.state.diagnostics, fresh.state.diagnostics);

    assert!(
        DECODER_VERSION
            .rsplit_once("+w")
            .and_then(|(_, revision)| revision.parse::<u32>().ok())
            .is_some_and(|revision| revision >= 12)
    );
    let upgraded = service.refresh(now, false).expect("upgraded");
    assert_eq!(
        usage_by_session_events(&upgraded.index, &slug, since).expect("split"),
        split
    );
}

fn parse(body: Value) -> Result<(), String> {
    let mut text = serde_json::to_string(&json!({
        "v": 1, "id": "01M8F9ZQK47M1GBXE138247500", "seq": 1,
        "writer": "h-00000000000000000000000001/steward",
        "ts": "2026-11-27T09:00:00.000Z", "project": "app", "refs": {},
        "kind": "usage.by_session", "body": body,
    }))
    .expect("json");
    text.push('\n');
    let source =
        SourcePath::from_relative_path("projects/app/h-00000000000000000000000001/steward.jsonl")
            .expect("source");
    parse_event(text.as_bytes(), &source)
        .map(|_| ())
        .map_err(|error| error.detail().unwrap_or("none").to_owned())
}

fn body(rows: Vec<Value>) -> Value {
    json!({"parser": 1, "through": "2026-11-27T09:00:00.000Z",
           "buckets": [{"start": "2026-11-27T08:00:00.000Z", "rows": rows}]})
}

fn row(session: Option<&str>, model: &str) -> Value {
    let mut row = json!({"harness": "claude_code", "model": model, "requests": 2, "input": 5,
                         "cache_write": 0, "cache_read": 10, "output": 3});
    if let Some(session) = session {
        row["session"] = json!(session);
    }
    row
}

#[test]
fn a_session_row_names_an_agendar_session_or_none() {
    assert_eq!(
        parse(body(vec![row(Some(SESSION), "m"), row(None, "m")])),
        Ok(())
    );
    assert!(parse(body(vec![row(Some("3f1c9a2e-claude-session"), "m")])).is_err());
    assert_eq!(
        parse(body(vec![row(Some(SESSION), "m"), row(Some(SESSION), "m")])),
        Err("usage_duplicate_row".into())
    );
    let many: Vec<Value> = (0..129).map(|at| row(None, &format!("m{at}"))).collect();
    assert_eq!(parse(body(many)), Err("usage_rows".into()));
    let full: Vec<Value> = (0..128).map(|at| row(None, &format!("m{at}"))).collect();
    assert_eq!(parse(body(full)), Ok(()));
    let mut text = row(None, "m");
    text["prompt"] = json!("hello");
    assert_eq!(parse(body(vec![text])), Err("invalid_body".into()));
}
