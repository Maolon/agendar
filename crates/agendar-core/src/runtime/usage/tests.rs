use std::io::Write as _;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use rusqlite::Connection;

use super::proto::encode::{bytes, timestamp, uint};
use super::*;
use crate::runtime::local_state::Config;
use crate::runtime::presence::PresenceFile;

const HOUR: i64 = 3_600_000;

fn now_ms() -> i64 {
    system_ms(SystemTime::now()).expect("clock")
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .expect("time")
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn slug(name: &str) -> ProjectSlug {
    ProjectSlug::parse(name).expect("slug")
}

fn attribution(repos: &[(&str, &str)], home: &Path) -> Attribution {
    let mut config = Config::default();
    for (root, project) in repos {
        config.repos.insert((*root).to_owned(), slug(project));
    }
    Attribution::new(&config, None, &PresenceFile::default(), Some(home))
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(path, text).expect("write");
}

fn append(path: &Path, text: &str) {
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open");
    file.write_all(text.as_bytes()).expect("append");
}

fn claude_line(
    ts: i64,
    cwd: &str,
    session: &str,
    id: &str,
    request: Option<&str>,
    input: u64,
    output: u64,
) -> String {
    let request = request.map_or(String::new(), |request| {
        format!(",\"requestId\":\"{request}\"")
    });
    format!(
        "{{\"type\":\"assistant\",\"timestamp\":\"{}\",\"cwd\":\"{cwd}\",\"sessionId\":\"{session}\"{request},\
         \"message\":{{\"id\":\"{id}\",\"model\":\"claude-fable-5-2\",\"content\":[{{\"text\":\"secret prose\"}}],\
         \"usage\":{{\"input_tokens\":{input},\"cache_creation_input_tokens\":100,\
         \"cache_read_input_tokens\":1000,\"output_tokens\":{output}}}}}}}\n",
        iso(ts)
    )
}

fn totals(scanner: &UsageScanner, since: i64) -> TokenUsage {
    scanner.audit(since).host_total
}

#[test]
fn claude_streams_count_once_subagents_are_read_and_dedup_is_host_wide() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    let project = home.path().join(".claude/projects/-work-app");
    write(
        &project.join("s1.jsonl"),
        &format!(
            "{}{}{}{}{{\"type\":\"user\",\"message\":{{\"content\":\"hi\"}}}}\n",
            claude_line(now - HOUR, "/work/app", "s1", "m1", Some("r1"), 10, 1),
            claude_line(now - HOUR, "/work/app", "s1", "m1", Some("r1"), 10, 2),
            claude_line(now - HOUR, "/work/app", "s1", "m1", Some("r1"), 10, 50),
            claude_line(now - 2 * HOUR, "/work/app", "s1", "m2", None, 20, 5),
        ),
    );
    write(
        &project.join("s1/subagents/agent-a.jsonl"),
        &format!(
            "{}{}",
            claude_line(now - HOUR, "/elsewhere", "sub-1", "m3", Some("r3"), 7, 3),
            claude_line(now - HOUR, "/work/app", "s1", "m1", Some("r1"), 10, 50),
        ),
    );
    write(
        &project.join("old.jsonl"),
        &claude_line(now - 48 * HOUR, "/work/app", "s0", "m0", Some("r0"), 999, 1),
    );
    let mut scanner = UsageScanner::default().with_horizon(RETENTION_MS);
    let attribution = attribution(&[("/work/app", "app")], home.path());
    scanner.refresh(&Sources::under(home.path()), &attribution, now);
    let day = totals(&scanner, now - WINDOW_MS);
    assert_eq!(day.input, 10 + 20 + 7);
    assert_eq!(day.cache_write, 300);
    assert_eq!(day.cache_read, 3000);
    assert_eq!(day.output, 50 + 5 + 3);
    assert_eq!(day.requests(), 3);
    assert_eq!(day.total(), day.new_tokens() + day.cache_read);
    let audit = scanner.audit(now - WINDOW_MS);
    assert!(audit.conservation_ok);
    assert_eq!(audit.projects["app"].output, 55);
    assert_eq!(audit.unattributed.output, 3);
    assert_eq!(audit.by_harness[0].harness, "claude_code");
    assert_eq!(totals(&scanner, now - 3 * 24 * HOUR).input, 37 + 999);
}

#[test]
fn claude_reads_incrementally_and_a_partial_line_waits() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    let path = home.path().join(".claude/projects/-w/s.jsonl");
    let first = claude_line(now - HOUR, "/w", "s", "m1", Some("r1"), 1, 1);
    let second = claude_line(now - HOUR, "/w", "s", "m2", Some("r2"), 2, 2);
    write(&path, &format!("{first}{}", &second[..20]));
    let mut scanner = UsageScanner::default();
    let attribution = Attribution::default();
    let sources = Sources::under(home.path());
    scanner.refresh(&sources, &attribution, now);
    assert_eq!(totals(&scanner, 0).requests(), 1);
    append(&path, &second[20..]);
    scanner.refresh(&sources, &attribution, now);
    scanner.refresh(&sources, &attribution, now);
    let usage = totals(&scanner, 0);
    assert_eq!(usage.requests(), 2);
    assert_eq!(usage.input, 3);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn any_read_boundary_gives_the_same_numbers(cuts in proptest::collection::vec(0usize..1000, 0..6)) {
        let home = tempfile::tempdir().expect("home");
        let now = now_ms();
        let path = home.path().join(".claude/projects/-w/s.jsonl");
        let text: String = (0..6)
            .map(|at| claude_line(now - HOUR, "/w", "s", &format!("m{}", at % 4), Some("r"), at, at * 2))
            .collect();
        let mut cuts: Vec<usize> = cuts.into_iter().map(|cut| cut % text.len()).collect();
        cuts.sort_unstable();
        cuts.push(text.len());
        write(&path, "");
        let mut scanner = UsageScanner::default();
        let sources = Sources::under(home.path());
        let mut written = 0;
        for cut in cuts {
            if cut > written {
                append(&path, &text[written..cut]);
                written = cut;
            }
            scanner.refresh(&sources, &Attribution::default(), now);
        }
        let mut once = UsageScanner::default();
        once.refresh(&sources, &Attribution::default(), now);
        prop_assert_eq!(totals(&scanner, 0), totals(&once, 0));
        prop_assert_eq!(totals(&once, 0).requests(), 4);
    }
}

fn codex_meta(ts: i64, id: &str, cwd: &str, fork: Option<&str>) -> String {
    let fork = fork.map_or(String::new(), |parent| {
        format!(",\"forked_from_id\":\"{parent}\"")
    });
    format!(
        "{{\"timestamp\":\"{}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{cwd}\"{fork},\"base_instructions\":{{\"text\":\"secret\"}}}}}}\n\
         {{\"timestamp\":\"{}\",\"type\":\"turn_context\",\"payload\":{{\"cwd\":\"{cwd}\",\"model\":\"gpt-5.5-codex\"}}}}\n",
        iso(ts),
        iso(ts)
    )
}

fn codex_usage(input: u64, cached: u64, output: u64, reasoning: u64) -> String {
    format!(
        "{{\"input_tokens\":{input},\"cached_input_tokens\":{cached},\"cache_write_input_tokens\":0,\
         \"output_tokens\":{output},\"reasoning_output_tokens\":{reasoning},\"total_tokens\":{}}}",
        input + output
    )
}

fn codex_count(ts: i64, last: &str, total: &str) -> String {
    format!(
        "{{\"timestamp\":\"{}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\
         \"info\":{{\"total_token_usage\":{total},\"last_token_usage\":{last}}}}}}}\n",
        iso(ts)
    )
}

fn codex_record(ts: i64, response: &str, usage: &str) -> String {
    format!(
        "{{\"timestamp\":\"{}\",\"type\":\"token_usage_record\",\"payload\":{{\"thread_id\":\"t\",\
         \"response_id\":\"{response}\",\"usage\":{usage}}}}}\n",
        iso(ts)
    )
}

#[test]
fn codex_prefers_the_ledger_and_skips_repeated_totals() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    let t = now - HOUR;
    let day = home.path().join(".codex/sessions/2026/11/27");
    let a = codex_usage(500, 300, 40, 10);
    write(
        &day.join("ledger.jsonl"),
        &format!(
            "{}{}{}{}{}",
            codex_meta(t, "thread-1", "/work/app", None),
            codex_count(t, &a, &a),
            codex_record(t, "resp-1", &a),
            codex_record(t, "resp-1", &a),
            codex_record(t, "resp-2", &codex_usage(100, 0, 5, 0)),
        ),
    );
    let b = codex_usage(1000, 0, 100, 0);
    let b_total = codex_usage(1000, 0, 100, 0);
    let c = codex_usage(10, 0, 1, 0);
    let c_total = codex_usage(1010, 0, 101, 0);
    write(
        &home.path().join(".codex/archived_sessions/legacy.jsonl"),
        &format!(
            "{}{}{}{}",
            codex_meta(t, "thread-2", "/work/app", Some("thread-0")),
            codex_count(t, &b, &b_total),
            codex_count(t, &b, &b_total),
            codex_count(t, &c, &c_total),
        ),
    );
    let mut scanner = UsageScanner::default();
    let attribution = attribution(&[("/work/app", "app")], home.path());
    let sources = Sources::under(home.path());
    scanner.refresh(&sources, &attribution, now);
    let usage = scanner.usage_for(&slug("app"), 0).expect("usage");
    assert_eq!(usage.input, 200 + 100 + 1000 + 10);
    assert_eq!(usage.cache_read, 300);
    assert_eq!(usage.output, 40 + 5 + 100 + 1);
    assert_eq!(usage.reasoning, Some(10));
    assert_eq!(usage.requests(), 4);
    assert_eq!(usage.coverage, UsageCoverage::Partial);
    assert_eq!(usage.partial_reasons, vec!["codex:legacy_fork".to_owned()]);

    append(
        &home.path().join(".codex/archived_sessions/legacy.jsonl"),
        &codex_record(t, "resp-9", &codex_usage(7, 0, 7, 0)),
    );
    scanner.refresh(&sources, &attribution, now);
    let usage = scanner.usage_for(&slug("app"), 0).expect("usage");
    assert_eq!(usage.input, 200 + 100 + 7);
    assert_eq!(usage.requests(), 3);
    assert!(scanner.partial_reasons().is_empty());
}

fn pi_session(ts: i64) -> String {
    format!(
        "{{\"type\":\"session\",\"version\":3,\"id\":\"pi-1\",\"timestamp\":\"{t}\",\"cwd\":\"/work/app\"}}\n\
         {{\"type\":\"message\",\"id\":\"e1\",\"parentId\":null,\"timestamp\":\"{t}\",\"message\":{{\"role\":\"user\",\"content\":\"secret\"}}}}\n\
         {{\"type\":\"message\",\"id\":\"e2\",\"parentId\":\"e1\",\"timestamp\":\"{t}\",\"message\":{{\"role\":\"assistant\",\"model\":\"kimi-k3\",\
         \"usage\":{{\"input\":73,\"output\":93,\"cacheRead\":21184,\"cacheWrite\":5,\"reasoning\":39,\"totalTokens\":21355}}}}}}\n",
        t = iso(ts)
    )
}

#[test]
fn pi_reasoning_is_part_of_output() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    write(
        &home.path().join(".pi/agent/sessions/--work-app--/a.jsonl"),
        &pi_session(now - HOUR),
    );
    let mut scanner = UsageScanner::default();
    scanner.refresh(
        &Sources::under(home.path()),
        &attribution(&[("/work/app", "app")], home.path()),
        now,
    );
    let usage = scanner.usage_for(&slug("app"), 0).expect("usage");
    assert_eq!(
        (
            usage.input,
            usage.cache_write,
            usage.cache_read,
            usage.output
        ),
        (73, 5, 21184, 93)
    );
    assert_eq!(usage.reasoning, Some(39));
    assert_eq!(usage.total(), 21355);
}

fn generation(
    response: Option<&str>,
    uuid: &[u8],
    usage: [u64; 5],
    model: &str,
    own_ts: Option<i64>,
) -> Vec<u8> {
    let [input, total, cache, reasoning, visible] = usage;
    let mut fields = Vec::new();
    uint(2, input, &mut fields);
    uint(3, total, &mut fields);
    uint(5, cache, &mut fields);
    uint(9, reasoning, &mut fields);
    uint(10, visible, &mut fields);
    if let Some(response) = response {
        bytes(11, response.as_bytes(), &mut fields);
    }
    let mut chat = Vec::new();
    bytes(4, &fields, &mut chat);
    if let Some(ts) = own_ts {
        let mut meta = Vec::new();
        bytes(4, &timestamp(ts), &mut meta);
        bytes(9, &meta, &mut chat);
    }
    bytes(19, model.as_bytes(), &mut chat);
    bytes(20, b"secret conversation text", &mut chat);
    let mut root = Vec::new();
    bytes(1, &chat, &mut root);
    bytes(4, uuid, &mut root);
    root
}

fn step_meta(uuid: &[u8], ts: i64) -> Vec<u8> {
    let mut meta = Vec::new();
    bytes(1, &timestamp(ts), &mut meta);
    bytes(12, uuid, &mut meta);
    meta
}

fn agy_db(path: &Path, generations: &[Vec<u8>], steps: &[Vec<u8>]) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    let conn = Connection::open(path).expect("db");
    conn.execute_batch(
        "CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
         CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);",
    )
    .expect("schema");
    for (idx, data) in generations.iter().enumerate() {
        conn.execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
            rusqlite::params![idx as i64, data],
        )
        .expect("gen");
    }
    for (idx, meta) in steps.iter().enumerate() {
        conn.execute(
            "INSERT INTO steps (idx, metadata) VALUES (?1, ?2)",
            rusqlite::params![idx as i64, meta],
        )
        .expect("step");
    }
}

fn summaries_db(path: &Path, rows: &[(&str, &str, Option<&str>)]) {
    let conn = Connection::open(path).expect("db");
    conn.execute_batch(
        "CREATE TABLE conversation_summaries (conversation_id TEXT, workspace_uris TEXT, parent_conversation_id TEXT);",
    )
    .expect("schema");
    for (id, uris, parent) in rows {
        conn.execute(
            "INSERT INTO conversation_summaries VALUES (?1, ?2, ?3)",
            rusqlite::params![id, uris, parent],
        )
        .expect("row");
    }
}

#[test]
fn antigravity_reads_usage_times_steps_and_dedups_across_databases() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    let root = home.path().join(".gemini/antigravity-cli");
    let conversations = root.join("conversations");
    let t = now - HOUR;
    agy_db(
        &conversations.join("conv-a.db"),
        &[
            generation(
                Some("resp-1"),
                b"u1",
                [500, 90, 15_000, 30, 60],
                "gemini-4-neon",
                None,
            ),
            generation(
                Some("resp-2"),
                b"u2",
                [5, 9, 100, 4, 5],
                "bad model name!",
                Some(t),
            ),
            generation(Some("resp-3"), b"u-none", [1, 1, 1, 0, 1], "m", None),
        ],
        &[step_meta(b"u1", t + 5_000), step_meta(b"u1", t)],
    );
    agy_db(
        &conversations.join("conv-b.db"),
        &[
            generation(
                Some("resp-1"),
                b"u1",
                [500, 90, 15_000, 30, 60],
                "gemini-4-neon",
                Some(t),
            ),
            generation(None, b"u4", [1, 2, 3, 1, 1], "gemini-4-neon", Some(t)),
        ],
        &[],
    );
    let folder = home.path().join("work").join("app");
    let ws =
        serde_json::json!([url::Url::from_file_path(&folder).expect("url").as_str()]).to_string();
    summaries_db(
        &root.join("conversation_summaries.db"),
        &[("conv-a", &ws, None), ("conv-b", "[]", Some("conv-a"))],
    );
    let app = format!("{}/work/app", home.path().display());
    let mut scanner = UsageScanner::default();
    let attribution = attribution(&[(&app, "app")], home.path());
    scanner.refresh(&Sources::under(home.path()), &attribution, now);
    let audit = scanner.audit(now - WINDOW_MS);
    assert!(audit.conservation_ok);
    let agy = &audit.host_total;
    assert_eq!(agy.requests(), 3);
    assert_eq!(agy.input, 500 + 5 + 1);
    assert_eq!(agy.cache_read, 15_000 + 100 + 3);
    assert_eq!(agy.output, 90 + 9 + 2);
    assert_eq!(agy.reasoning, Some(30 + 4 + 1));
    assert_eq!(agy.cache_write, 0);
    assert_eq!(audit.projects["app"].requests(), 2);
    assert_eq!(audit.unattributed.requests(), 1);
    let models: Vec<String> = cache::hour_rows(scanner.connection(), "app", 0, i64::MAX)
        .expect("rows")
        .into_iter()
        .flat_map(|(_, rows)| rows.into_iter().map(|row| row.model))
        .collect();
    assert!(models.contains(&"other".to_owned()), "{models:?}");

    scanner.refresh(&Sources::under(home.path()), &attribution, now);
    assert_eq!(scanner.audit(now - WINDOW_MS).host_total, audit.host_total);
}

#[test]
fn antigravity_fails_closed_on_drift_missing_tables_and_a_bare_wal() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    let conversations = home.path().join(".gemini/antigravity-cli/conversations");
    let t = now - HOUR;
    agy_db(
        &conversations.join("drift.db"),
        &[generation(
            Some("d-1"),
            b"u",
            [1, 50, 1, 1, 1],
            "m",
            Some(t),
        )],
        &[],
    );
    let conn = Connection::open(conversations.join("schema.db")).expect("db");
    conn.execute_batch("CREATE TABLE other (x);")
        .expect("schema");
    drop(conn);
    agy_db(
        &conversations.join("busy.db"),
        &[generation(Some("b-1"), b"u", [1, 2, 1, 1, 1], "m", Some(t))],
        &[],
    );
    std::fs::write(conversations.join("busy.db-wal"), b"").expect("wal");
    let mut scanner = UsageScanner::default();
    scanner.refresh(&Sources::under(home.path()), &Attribution::default(), now);
    assert!(totals(&scanner, 0).is_empty());
    assert_eq!(
        scanner.partial_reasons(),
        vec![
            "agy:schema".to_owned(),
            "agy:schema_drift".to_owned(),
            "agy:source_busy".to_owned()
        ]
    );
    assert!(!conversations.join("busy.db-shm").exists());
    assert_eq!(scanner.audit(0).coverage, UsageCoverage::Partial);
}

#[test]
fn the_cache_persists_requests_and_cursors_across_scanners() {
    let home = tempfile::tempdir().expect("home");
    let data = tempfile::tempdir().expect("data");
    let now = now_ms();
    let path = home.path().join(".claude/projects/-w/s.jsonl");
    write(
        &path,
        &claude_line(now - HOUR, "/w", "s", "m1", Some("r1"), 5, 5),
    );
    let sources = Sources::under(home.path());
    let first = {
        let mut scanner = UsageScanner::open(data.path()).expect("open");
        scanner.refresh(&sources, &Attribution::default(), now);
        totals(&scanner, 0)
    };
    assert!(data.path().join(cache::FILE).exists());
    let mut again = UsageScanner::open(data.path()).expect("reopen");
    assert_eq!(totals(&again, 0), first);
    again.refresh(&sources, &Attribution::default(), now);
    assert_eq!(totals(&again, 0), first);
    assert_eq!(first.requests(), 1);
}

#[test]
fn a_frozen_project_survives_a_changed_link() {
    let home = tempfile::tempdir().expect("home");
    let now = now_ms();
    let path = home.path().join(".claude/projects/-w/s.jsonl");
    write(
        &path,
        &claude_line(now - HOUR, "/w/a", "s", "m1", Some("r1"), 5, 5),
    );
    let sources = Sources::under(home.path());
    let mut scanner = UsageScanner::default();
    scanner.refresh(
        &sources,
        &attribution(&[("/w/a", "alpha")], home.path()),
        now,
    );
    append(
        &path,
        &claude_line(now - HOUR, "/w/a", "s", "m1", Some("r1"), 5, 9),
    );
    scanner.refresh(
        &sources,
        &attribution(&[("/w/a", "beta")], home.path()),
        now,
    );
    let by_project = scanner.usage_by_project(0);
    assert_eq!(
        by_project.keys().cloned().collect::<Vec<_>>(),
        vec![slug("alpha")]
    );
    assert_eq!(by_project[&slug("alpha")].output, 9);
}

#[test]
fn usage_round_trips_the_wire_contract() {
    let usage = TokenUsage {
        input: 1,
        cache_write: 2,
        cache_read: 3,
        output: 4,
        reasoning: Some(1),
        coverage: UsageCoverage::Partial,
        partial_reasons: vec!["agy:source_busy".into()],
        through: utc_from_millis(1_764_230_400_000),
        by_harness: vec![HarnessTokenUsage {
            harness: "agy".into(),
            input: 1,
            cache_write: 2,
            cache_read: 3,
            output: 4,
            reasoning: Some(1),
            requests: 1,
        }],
    };
    let value = serde_json::to_value(&usage).expect("json");
    assert_eq!(value["coverage"], "partial");
    assert_eq!(value["through"], "2025-11-27T08:00:00.000Z");
    assert_eq!(
        serde_json::from_value::<TokenUsage>(value).expect("back"),
        usage
    );
    let minimal: TokenUsage = serde_json::from_str("{\"input\":1,\"output\":2}").expect("minimal");
    assert_eq!(minimal.coverage, UsageCoverage::Complete);
    assert_eq!((minimal.new_tokens(), minimal.total()), (3, 3));
    let empty = serde_json::to_value(TokenUsage::default()).expect("json");
    assert!(empty.get("reasoning").is_none() && empty.get("by_harness").is_none());
    let _ = PathBuf::new();
}

fn bound(repos: &[(&str, &str)], home: &Path, sessions: &[(&str, &str, &str)]) -> Attribution {
    let mut config = Config::default();
    for (root, project) in repos {
        config.repos.insert((*root).to_owned(), slug(project));
    }
    let mut runtime = crate::runtime::sessions::RuntimeState::default();
    for (harness_id, session, project) in sessions {
        let local = serde_json::from_value(serde_json::json!({
            "project": project, "harness": "claude_code", "harness_session_id": harness_id,
            "pid": 1, "process_start": 1, "repo_root": "/w",
            "registered_at": "2020-01-01T00:00:00.000Z",
            "started": true, "lost": false, "sealed": false,
        }))
        .expect("session");
        runtime
            .sessions
            .insert(crate::model::SessionId::parse(session).expect("id"), local);
    }
    Attribution::new(
        &config,
        Some(&runtime),
        &PresenceFile::default(),
        Some(home),
    )
}

#[test]
fn an_old_cache_gains_sessions_and_stays_usable_by_an_older_build() {
    let home = tempfile::tempdir().expect("home");
    let data = tempfile::tempdir().expect("data");
    let now = now_ms();
    let hour = now - HOUR - (now - HOUR).rem_euclid(HOUR);
    let sessions = home.path().join(".claude").join("projects").join("-w");
    let first = sessions.join("s1.jsonl");
    let second = sessions.join("s2.jsonl");
    write(
        &first,
        &claude_line(now - HOUR, "/w/a", "s1", "m1", Some("r1"), 5, 5),
    );
    write(
        &second,
        &claude_line(now - HOUR, "/w/a", "s2", "m2", Some("r2"), 7, 7),
    );
    {
        let conn = Connection::open(data.path().join(cache::FILE)).expect("old");
        conn.execute_batch(
            "CREATE TABLE source_cursors (path TEXT PRIMARY KEY, harness TEXT NOT NULL,
               size INTEGER NOT NULL, mtime_ms INTEGER NOT NULL,
               wal_size INTEGER NOT NULL DEFAULT -1, wal_mtime_ms INTEGER NOT NULL DEFAULT -1,
               byte_offset INTEGER NOT NULL DEFAULT 0, max_idx INTEGER NOT NULL DEFAULT -1,
               extra_json TEXT);
             CREATE TABLE seen_requests (harness TEXT NOT NULL, req_key TEXT NOT NULL,
               ts_ms INTEGER NOT NULL, hour_ms INTEGER NOT NULL, project TEXT NOT NULL,
               model TEXT NOT NULL, input INTEGER NOT NULL, cache_write INTEGER NOT NULL,
               cache_read INTEGER NOT NULL, output INTEGER NOT NULL, reasoning INTEGER,
               PRIMARY KEY (harness, req_key));",
        )
        .expect("old schema");
        for (key, output) in [("m:m1:r1", 5), ("m:m2:r2", 7)] {
            conn.execute(
                "INSERT INTO seen_requests VALUES ('claude_code', ?1, ?2, ?3, 'alpha',
                   'claude-fable-5-2', ?4, 100, 1000, ?4, NULL)",
                rusqlite::params![key, now - HOUR, hour, output],
            )
            .expect("old row");
        }
        for path in [&first, &second] {
            let size = i64::try_from(std::fs::metadata(path).expect("meta").len()).expect("size");
            conn.execute(
                "INSERT INTO source_cursors (path, harness, size, mtime_ms, byte_offset)
                 VALUES (?1, 'claude_code', ?2, ?3, ?2)",
                rusqlite::params![
                    path.to_string_lossy(),
                    size,
                    modified_ms(path).expect("mtime")
                ],
            )
            .expect("cursor");
        }
    }
    let mut scanner = UsageScanner::open(data.path()).expect("migrates");
    assert!(
        scanner
            .session_rows(0)
            .iter()
            .all(|row| row.session.is_none())
    );
    let attribution = bound(
        &[("/w/a", "alpha")],
        home.path(),
        &[
            ("s1", "01M9100000000000000000001R", "alpha"),
            ("s2", "01M9100000000000000000001S", "beta"),
        ],
    );
    scanner.refresh(&Sources::under(home.path()), &attribution, now);
    let rows = scanner.session_rows(0);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|row| row.project == "alpha"));
    let by_output = |output: u64| {
        rows.iter()
            .find(|row| row.row.output == output)
            .and_then(|row| row.session.as_ref().map(|id| id.as_str().to_owned()))
    };
    assert_eq!(by_output(5).as_deref(), Some("01M9100000000000000000001R"));
    assert_eq!(by_output(7), None);
    assert_eq!(totals(&scanner, 0).requests(), 2);
    let alpha = slug("alpha");
    let split = scanner.session_hour_rows(&alpha, 0, now + HOUR);
    let plain = scanner.hour_rows(&alpha, 0, now + HOUR);
    assert_eq!(split.len(), plain.len());
    for ((hour, split), (same, plain)) in split.iter().zip(&plain) {
        assert_eq!(hour, same);
        let sum = |rows: Vec<crate::model::UsageBucketRow>| {
            rows.iter()
                .map(|row| (row.requests, row.input + row.output))
                .fold((0, 0), |sum, row| (sum.0 + row.0, sum.1 + row.1))
        };
        assert_eq!(
            sum(split
                .iter()
                .map(crate::model::SessionBucketRow::usage)
                .collect()),
            sum(plain.clone())
        );
    }
    scanner
        .connection()
        .execute(
            "INSERT INTO seen_requests (harness, req_key, ts_ms, hour_ms, project, model,
               input, cache_write, cache_read, output, reasoning)
             VALUES ('pi', 'k', ?1, ?2, '', 'glm-5.4', 1, 0, 0, 1, NULL)",
            rusqlite::params![now - HOUR, hour],
        )
        .expect("older insert");
    assert!(
        scanner
            .session_rows(0)
            .iter()
            .any(|row| row.row.harness == "pi" && row.session.is_none())
    );
    drop(scanner);
    let again = UsageScanner::open(data.path()).expect("reopen");
    assert!(
        cache::cursor(again.connection(), &first).is_some(),
        "cursors survive"
    );
}
