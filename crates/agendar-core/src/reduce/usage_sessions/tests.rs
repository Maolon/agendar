use super::*;
use crate::model::event::Refs;
use crate::model::ids::{EventId, ProjectSlug, WriterId, WriterRole};
use crate::model::usage::{SessionHourBucket, UsageBySession, UsageHourBucket, UsageReported};
use crate::reduce::usage_rollup::project_token_analytics;

const A: &str = "01M9100000000000000000001R";
const B: &str = "01M9100000000000000000001S";

fn at(text: &str) -> UtcTime {
    UtcTime::parse(text).expect("time")
}

fn host(name: &str) -> HostId {
    HostId::parse(name).expect("host")
}

fn sid(text: &str) -> SessionId {
    SessionId::parse(text).expect("session")
}

fn row(session: Option<&str>, harness: &str, model: &str, output: u64) -> SessionBucketRow {
    SessionBucketRow {
        session: session.map(sid),
        harness: harness.into(),
        model: model.into(),
        requests: 1,
        input: 1_000,
        cache_write: 10,
        cache_read: 100_000,
        output,
        reasoning: None,
    }
}

fn event(writer: &HostId, seq: u64, payload: EventPayload) -> Event {
    Event {
        v: 1,
        id: EventId::parse(&format!("01M8F9ZQK47M1GBXE13824{seq:04}")).expect("id"),
        seq,
        writer: WriterId::new(writer.clone(), WriterRole::Steward),
        ts: at("2026-11-27T12:05:00.000Z"),
        project: ProjectSlug::parse("demo").expect("slug"),
        refs: Refs::default(),
        payload,
    }
}

fn both(writer: &HostId, seq: u64, hours: &[(&str, Vec<SessionBucketRow>)]) -> [Event; 2] {
    let through = at("2026-11-27T12:05:00.000Z");
    let reported = UsageReported {
        parser: 1,
        through,
        partial: Vec::new(),
        buckets: hours
            .iter()
            .map(|(start, rows)| UsageHourBucket {
                start: at(start),
                rows: rows.iter().map(SessionBucketRow::usage).collect(),
            })
            .collect(),
    };
    let split = UsageBySession {
        parser: 1,
        through,
        partial: Vec::new(),
        buckets: hours
            .iter()
            .map(|(start, rows)| SessionHourBucket {
                start: at(start),
                rows: rows.clone(),
            })
            .collect(),
    };
    [
        event(writer, seq, EventPayload::UsageReported(reported)),
        event(writer, seq + 1, EventPayload::UsageBySession(split)),
    ]
}

fn total(rows: &[SessionTokenUsage]) -> u64 {
    rows.iter().map(SessionTokenUsage::total).sum()
}

#[test]
fn sessions_add_up_to_the_project_on_every_window_whatever_each_host_runs() {
    let me = host("h-01h000000000000000000000a1");
    let new_host = host("h-01h000000000000000000000a2");
    let old_host = host("h-01h000000000000000000000a3");
    let now = at("2026-11-27T12:30:00.000Z");
    let local_split = vec![
        (
            at("2026-11-27T11:00:00.000Z").millis(),
            vec![
                row(Some(A), "claude_code", "claude-opus-5-5", 50),
                row(None, "claude_code", "claude-opus-5-5", 5),
            ],
        ),
        (
            at("2026-11-24T11:00:00.000Z").millis(),
            vec![row(Some(A), "claude_code", "claude-opus-5-5", 70)],
        ),
        (
            at("2026-11-07T11:00:00.000Z").millis(),
            vec![row(Some(B), "agy", "gemini-4-neon", 90)],
        ),
    ];
    let local_hours: Vec<(i64, Vec<crate::model::UsageBucketRow>)> = local_split
        .iter()
        .filter(|(start, _)| *start + USAGE_HOUR_MS > now.millis() - 7 * WINDOW_MS)
        .map(|(start, rows)| (*start, rows.iter().map(SessionBucketRow::usage).collect()))
        .collect();
    let mut events = Vec::new();
    events.extend(both(
        &new_host,
        1,
        &[(
            "2026-11-27T10:00:00.000Z",
            vec![row(Some(B), "agy", "gemini-4-neon", 1)],
        )],
    ));
    events.extend(both(
        &new_host,
        3,
        &[(
            "2026-11-27T10:00:00.000Z",
            vec![
                row(Some(B), "agy", "gemini-4-neon", 30),
                row(None, "pi", "glm-5.4", 3),
            ],
        )],
    ));
    let [reported, _] = both(
        &new_host,
        5,
        &[(
            "2026-11-26T09:00:00.000Z",
            vec![row(Some(B), "agy", "gemini-4-neon", 40)],
        )],
    );
    let [_, stale_split] = both(
        &new_host,
        7,
        &[(
            "2026-11-26T09:00:00.000Z",
            vec![row(Some(B), "agy", "gemini-4-neon", 39)],
        )],
    );
    events.extend([stale_split, reported]);
    let [old_report, _] = both(
        &old_host,
        9,
        &[(
            "2026-11-27T09:00:00.000Z",
            vec![row(Some(A), "codex", "gpt-6-luna", 11)],
        )],
    );
    events.push(old_report);
    events.extend(both(
        &me,
        11,
        &[(
            "2026-11-27T11:00:00.000Z",
            vec![row(Some(A), "claude_code", "claude-opus-5-5", 999)],
        )],
    ));
    let reports: Vec<Event> = events
        .iter()
        .filter(|event| matches!(event.payload, EventPayload::UsageReported(_)))
        .cloned()
        .collect();

    let pricer = Pricer::bundled();
    let rollup = project_token_analytics(
        Some(&me),
        Some(&local_hours),
        true,
        &reports,
        now,
        Some(&pricer),
    );
    let sessions =
        project_session_analytics(Some(&me), Some(&local_split), &events, now, Some(&pricer));

    let week = rollup.tokens_7d.expect("7d");
    assert_eq!(total(&sessions.sessions_7d), week.total());
    let day: u64 = rollup
        .models_24h
        .iter()
        .map(|row| row.input + row.cache_write + row.cache_read + row.output)
        .sum();
    assert_eq!(total(&sessions.sessions_24h), day);
    assert_eq!(
        total(&sessions.sessions_30d),
        week.total() + 1_000 + 10 + 100_000 + 90
    );
    let priced = |rows: &[SessionTokenUsage]| {
        rows.iter()
            .map(|row| row.price.as_ref().expect("price").mix.total)
            .sum::<f64>()
    };
    let week_price = rollup.price_7d.expect("price").mix.total;
    assert!((priced(&sessions.sessions_7d) - week_price).abs() < 1e-9);

    let find = |rows: &[SessionTokenUsage], session: Option<&str>| {
        rows.iter()
            .find(|row| row.session.as_ref().map(SessionId::as_str) == session)
            .cloned()
            .unwrap_or_else(|| panic!("{session:?}"))
    };
    let a = find(&sessions.sessions_24h, Some(A));
    assert_eq!(a.output, 50, "the local host's own report is skipped");
    let b = find(&sessions.sessions_24h, Some(B));
    assert_eq!(b.output, 30, "the later restatement wins");
    assert_eq!(b.harnesses, ["agy"]);
    assert_eq!(
        b.models[0].priced_as.as_deref(),
        Some("gemini/gemini-4-neon")
    );
    let none = find(&sessions.sessions_24h, None);
    assert_eq!(none.output, 5 + 3 + 11);
    let none_week = find(&sessions.sessions_7d, None);
    assert_eq!(none_week.output, 5 + 3 + 11 + 40);
    assert_eq!(find(&sessions.sessions_7d, Some(B)).output, 30);
    assert_eq!(find(&sessions.sessions_30d, Some(B)).output, 30 + 90);
    assert_eq!(find(&sessions.sessions_7d, Some(A)).output, 50 + 70);
    assert!(
        sessions
            .sessions_7d
            .windows(2)
            .all(|pair| pair[0].new_tokens() >= pair[1].new_tokens())
    );
}

#[test]
fn past_the_cap_the_smaller_sessions_fold_into_one_row() {
    let now = at("2026-11-27T12:30:00.000Z");
    let start = at("2026-11-27T11:00:00.000Z").millis();
    let mut rows: Vec<SessionBucketRow> = (0..60_u64)
        .map(|index| {
            let id = format!("01M91YRHG2ERQRT2K3VBNJ{index:04}");
            let mut row = row(None, "claude_code", "claude-opus-5-5", 100 + index);
            row.session = Some(sid(&id));
            row
        })
        .collect();
    rows.push(row(None, "pi", "glm-5.4", 1));
    let hours = vec![(start, rows.clone())];
    let analytics = project_session_analytics(None, Some(&hours), &[], now, None);
    let day = &analytics.sessions_24h;
    assert_eq!(
        day.iter().filter(|row| row.session.is_some()).count(),
        MAX_SESSIONS_SHOWN
    );
    let folded = day
        .iter()
        .find(|row| row.folded_sessions > 0)
        .expect("fold row");
    assert_eq!(folded.folded_sessions, 12);
    assert!(folded.session.is_none());
    assert_eq!(folded.output, (100..112).sum::<u64>(), "the 12 smallest");
    assert!(
        day.iter()
            .any(|row| row.session.is_none() && row.folded_sessions == 0)
    );
    let all: u64 = rows
        .iter()
        .map(|row| row.usage())
        .map(|row| row.input + row.cache_write + row.cache_read + row.output)
        .sum();
    assert_eq!(total(day), all);
    let json = serde_json::to_value(folded).expect("json");
    assert_eq!(json["folded_sessions"], 12);
    assert!(json["session"].is_null());
    let first = serde_json::to_value(&day[0]).expect("json");
    assert!(first.get("folded_sessions").is_none());
    assert!(first.get("price").is_none(), "no pricer, no price");
}
