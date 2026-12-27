use crate::error::Result;
use serde::Serialize;

use crate::model::ids::SessionId;
use crate::model::usage::{
    MAX_SESSION_ROWS, MAX_USAGE_BUCKETS, MAX_USAGE_PARTIAL, MAX_USAGE_ROWS, USAGE_HOUR_MS,
};
use crate::model::{
    ProjectSlug, SessionBucketRow, SessionHourBucket, Sha256, UsageBucketRow, UsageBySession,
    UsageHourBucket, UsageReported, UtcTime,
};
use crate::runtime::acquire_lock;
use crate::runtime::identity::HostIdentity;
use crate::runtime::local_state::Config;
use crate::service::Service;

use super::cache::Published;
use super::{UsageScanner, cache};

pub const PUBLISH_CLOSED_HOURS_ONLY: bool = true;
pub const PARSER_VERSION: u32 = 1;
pub const BACKFILL_MS: i64 = 7 * 24 * USAGE_HOUR_MS;
const TARGET_LINE_BYTES: usize = 48 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishReport {
    pub events: u32,
    pub buckets: u32,
}

fn hour_floor(ms: i64) -> i64 {
    ms - ms.rem_euclid(USAGE_HOUR_MS)
}

trait CapRow: Clone + Serialize {
    fn size(&self) -> u64;
    fn group(&self) -> (Option<SessionId>, String);
    fn model(&self) -> &str;
    fn into_other(self) -> Self;
    fn merge(&mut self, row: &Self);
    fn order(&self) -> (Option<&SessionId>, &str, &str);
}

fn size_of(row: &UsageBucketRow) -> u64 {
    row.input
        .saturating_add(row.cache_write)
        .saturating_add(row.cache_read)
        .saturating_add(row.output)
}

impl CapRow for UsageBucketRow {
    fn size(&self) -> u64 {
        size_of(self)
    }
    fn group(&self) -> (Option<SessionId>, String) {
        (None, self.harness.clone())
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn into_other(self) -> Self {
        Self {
            model: "other".to_owned(),
            ..self
        }
    }
    fn merge(&mut self, row: &Self) {
        merge(self, row);
    }
    fn order(&self) -> (Option<&SessionId>, &str, &str) {
        (None, &self.harness, &self.model)
    }
}

impl CapRow for SessionBucketRow {
    fn size(&self) -> u64 {
        size_of(&self.usage())
    }
    fn group(&self) -> (Option<SessionId>, String) {
        (self.session.clone(), self.harness.clone())
    }
    fn model(&self) -> &str {
        &self.model
    }
    fn into_other(self) -> Self {
        Self {
            model: "other".to_owned(),
            ..self
        }
    }
    fn merge(&mut self, row: &Self) {
        let mut sum = self.usage();
        merge(&mut sum, &row.usage());
        *self = SessionBucketRow::of(self.session.clone(), &sum);
    }
    fn order(&self) -> (Option<&SessionId>, &str, &str) {
        (self.session.as_ref(), &self.harness, &self.model)
    }
}

fn cap_rows<R: CapRow>(mut rows: Vec<R>, max: usize) -> Vec<R> {
    if rows.len() <= max {
        return rows;
    }
    rows.sort_by_key(|row| std::cmp::Reverse(row.size()));
    let groups: std::collections::BTreeSet<(Option<SessionId>, String)> =
        rows.iter().map(CapRow::group).collect();
    let keep = max.saturating_sub(groups.len()).max(1);
    let rest = rows.split_off(keep.min(rows.len()));
    for row in rest {
        let other = rows
            .iter()
            .position(|kept| kept.group() == row.group() && kept.model() == "other");
        match other {
            Some(at) => rows[at].merge(&row),
            None if rows.len() < max => rows.push(row.into_other()),
            None => {
                if let Some(last) = rows.last_mut() {
                    last.merge(&row);
                }
            }
        }
    }
    rows.sort_by(|left, right| left.order().cmp(&right.order()));
    rows
}

type SessionGroup = (Option<SessionId>, String);

fn cap_session_rows(rows: Vec<SessionBucketRow>, max: usize) -> Vec<SessionBucketRow> {
    use std::collections::{BTreeMap, BTreeSet};
    if rows.len() <= max {
        return rows;
    }
    let mut named: BTreeMap<SessionGroup, u64> = BTreeMap::new();
    let mut loose_harnesses = BTreeSet::new();
    for row in &rows {
        if row.session.is_some() {
            let size = named
                .entry((row.session.clone(), row.harness.clone()))
                .or_default();
            *size = size.saturating_add(CapRow::size(row));
        } else {
            loose_harnesses.insert(row.harness.clone());
        }
    }
    let mut ranked: Vec<(SessionGroup, u64)> = named.into_iter().collect();
    ranked.sort_by(|(left, left_size), (right, right_size)| {
        right_size.cmp(left_size).then_with(|| left.cmp(right))
    });
    let mut harnesses = loose_harnesses;
    let mut dropped = vec![false; ranked.len()];
    let mut kept = ranked.len();
    while kept > 0 && kept + harnesses.len() > max {
        kept -= 1;
        dropped[kept] = true;
        harnesses.insert(ranked[kept].0.1.clone());
    }
    let dropped: BTreeSet<&SessionGroup> = ranked
        .iter()
        .zip(&dropped)
        .filter(|(_, drop)| **drop)
        .map(|((group, _), _)| group)
        .collect();
    let mut merged: BTreeMap<(Option<SessionId>, String, String), SessionBucketRow> =
        BTreeMap::new();
    for mut row in rows {
        if dropped.contains(&(row.session.clone(), row.harness.clone())) {
            row.session = None;
        }
        let key = (row.session.clone(), row.harness.clone(), row.model.clone());
        match merged.get_mut(&key) {
            Some(into) => CapRow::merge(into, &row),
            None => {
                merged.insert(key, row);
            }
        }
    }
    fold_session_models(merged.into_values().collect(), max)
}

fn fold_session_models(rows: Vec<SessionBucketRow>, max: usize) -> Vec<SessionBucketRow> {
    use std::collections::{BTreeMap, BTreeSet};
    if rows.len() <= max {
        return rows;
    }
    let mut by_size: Vec<usize> = (0..rows.len()).collect();
    by_size.sort_by(|&left, &right| {
        CapRow::size(&rows[right])
            .cmp(&CapRow::size(&rows[left]))
            .then_with(|| rows[left].order().cmp(&rows[right].order()))
    });
    let group = |row: &SessionBucketRow| (row.session.clone(), row.harness.clone());
    let groups: BTreeSet<SessionGroup> = rows.iter().map(group).collect();
    let mut top = vec![false; rows.len()];
    for &at in by_size.iter().take(max.saturating_sub(groups.len())) {
        top[at] = true;
    }
    let mut out: BTreeMap<(Option<SessionId>, String, String), SessionBucketRow> = BTreeMap::new();
    let mut rest: BTreeMap<SessionGroup, Vec<SessionBucketRow>> = BTreeMap::new();
    for (at, row) in rows.into_iter().enumerate() {
        if top[at] {
            out.insert(
                (row.session.clone(), row.harness.clone(), row.model.clone()),
                row,
            );
        } else {
            rest.entry(group(&row)).or_default().push(row);
        }
    }
    for ((session, harness), mut left) in rest {
        let model = if left.len() == 1 {
            left[0].model.clone()
        } else {
            "other".to_owned()
        };
        let Some(mut sum) = left.pop() else {
            continue;
        };
        for row in &left {
            CapRow::merge(&mut sum, row);
        }
        sum.model = model.clone();
        match out.get_mut(&(session.clone(), harness.clone(), model.clone())) {
            Some(into) => CapRow::merge(into, &sum),
            None => {
                out.insert((session, harness, model), sum);
            }
        }
    }
    let mut out: Vec<SessionBucketRow> = out.into_values().collect();
    if out.len() > max {
        out.sort_by(|left, right| {
            CapRow::size(right)
                .cmp(&CapRow::size(left))
                .then_with(|| left.order().cmp(&right.order()))
        });
        let extra = out.split_off(max);
        if let Some(into) = out.iter_mut().rev().find(|row| row.session.is_none()) {
            for row in &extra {
                CapRow::merge(into, row);
            }
        }
        out.sort_by(|left, right| left.order().cmp(&right.order()));
    }
    out
}

fn merge(into: &mut UsageBucketRow, row: &UsageBucketRow) {
    into.requests = into.requests.saturating_add(row.requests);
    into.input = into.input.saturating_add(row.input);
    into.cache_write = into.cache_write.saturating_add(row.cache_write);
    into.cache_read = into.cache_read.saturating_add(row.cache_read);
    into.output = into.output.saturating_add(row.output);
    into.reasoning = super::add_optional(into.reasoning, row.reasoning);
}

fn digest<R: Serialize>(rows: &[R]) -> String {
    let text = serde_json::to_string(rows).unwrap_or_default();
    Sha256::from_bytes(text.as_bytes()).as_str().to_owned()
}

pub fn publish_due(
    service: &Service,
    _config: &Config,
    scanner: &mut UsageScanner,
    now: UtcTime,
) -> Result<PublishReport> {
    let layout = service
        .local()
        .ensure_layout(service.vault().root(), service.vault().id())?;
    let _lease = acquire_lock(&layout.locks.join("steward.lock"))?;
    let created = HostIdentity::load(service.local().data_root())?
        .map_or(now.millis(), |identity| identity.created_at.millis());
    let current = hour_floor(now.millis());
    let to = if PUBLISH_CLOSED_HOURS_ONLY {
        current
    } else {
        current + USAGE_HOUR_MS
    };
    let from = hour_floor(created).max(current - BACKFILL_MS);
    if from >= to {
        return Ok(PublishReport::default());
    }
    let vault = service.vault().id().as_str().to_owned();
    let mut partial = scanner.partial_reasons();
    partial.truncate(MAX_USAGE_PARTIAL);
    let mut report = PublishReport::default();
    for project in scanner.projects_between(from, to) {
        let hours = scanner
            .hour_rows(&project, from, to)
            .into_iter()
            .map(|(hour, rows)| (hour, cap_rows(rows, MAX_USAGE_ROWS)));
        let target = Target {
            service,
            scanner,
            vault: &vault,
            project: &project,
        };
        target.publish::<UsageReported>(hours, &partial, now, &mut report)?;
        let hours = scanner
            .session_hour_rows(&project, from, to)
            .into_iter()
            .map(|(hour, rows)| (hour, cap_session_rows(rows, MAX_SESSION_ROWS)));
        target.publish::<UsageBySession>(hours, &partial, now, &mut report)?;
    }
    Ok(report)
}

trait HourBody {
    type Row: Serialize + Clone;
    const KIND: Published;
    fn new(through: UtcTime, partial: Vec<String>) -> Self;
    fn push(&mut self, start: UtcTime, rows: Vec<Self::Row>);
    fn buckets(&self) -> usize;
    fn bucket_bytes(start: UtcTime, rows: &[Self::Row]) -> usize;
    fn append(self, service: &Service, project: &ProjectSlug) -> Result<()>;
}

impl HourBody for UsageReported {
    type Row = UsageBucketRow;
    const KIND: Published = Published::Reported;
    fn new(through: UtcTime, partial: Vec<String>) -> Self {
        Self {
            parser: PARSER_VERSION,
            through,
            partial,
            buckets: Vec::new(),
        }
    }
    fn push(&mut self, start: UtcTime, rows: Vec<Self::Row>) {
        self.buckets.push(UsageHourBucket { start, rows });
    }
    fn buckets(&self) -> usize {
        self.buckets.len()
    }
    fn bucket_bytes(start: UtcTime, rows: &[Self::Row]) -> usize {
        serde_json::to_string(&UsageHourBucket {
            start,
            rows: rows.to_vec(),
        })
        .map_or(0, |text| text.len())
    }
    fn append(self, service: &Service, project: &ProjectSlug) -> Result<()> {
        service.append_usage_reported(project, self).map(|_| ())
    }
}

impl HourBody for UsageBySession {
    type Row = SessionBucketRow;
    const KIND: Published = Published::BySession;
    fn new(through: UtcTime, partial: Vec<String>) -> Self {
        Self {
            parser: PARSER_VERSION,
            through,
            partial,
            buckets: Vec::new(),
        }
    }
    fn push(&mut self, start: UtcTime, rows: Vec<Self::Row>) {
        self.buckets.push(SessionHourBucket { start, rows });
    }
    fn buckets(&self) -> usize {
        self.buckets.len()
    }
    fn bucket_bytes(start: UtcTime, rows: &[Self::Row]) -> usize {
        serde_json::to_string(&SessionHourBucket {
            start,
            rows: rows.to_vec(),
        })
        .map_or(0, |text| text.len())
    }
    fn append(self, service: &Service, project: &ProjectSlug) -> Result<()> {
        service.append_usage_by_session(project, self).map(|_| ())
    }
}

struct Target<'a> {
    service: &'a Service,
    scanner: &'a UsageScanner,
    vault: &'a str,
    project: &'a ProjectSlug,
}

impl Target<'_> {
    fn publish<B: HourBody>(
        &self,
        hours: impl Iterator<Item = (i64, Vec<B::Row>)>,
        partial: &[String],
        now: UtcTime,
        report: &mut PublishReport,
    ) -> Result<()> {
        let conn = self.scanner.connection();
        let project = self.project.as_str();
        let changed: Vec<(i64, Vec<B::Row>, String)> = hours
            .map(|(hour, rows)| {
                let digest = digest(&rows);
                (hour, rows, digest)
            })
            .filter(|(hour, _, digest)| {
                cache::published(conn, B::KIND, self.vault, project, *hour)
                    != Some((PARSER_VERSION, digest.clone()))
            })
            .collect();
        for (body, hours) in chunks::<B>(changed, partial, now) {
            body.append(self.service, self.project)?;
            for (hour, digest) in &hours {
                cache::set_published(
                    conn,
                    B::KIND,
                    self.vault,
                    project,
                    *hour,
                    PARSER_VERSION,
                    digest,
                )?;
            }
            report.events += 1;
            report.buckets += u32::try_from(hours.len()).unwrap_or(u32::MAX);
        }
        Ok(())
    }
}

type Pending<B> = (B, Vec<(i64, String)>, usize);

fn chunks<B: HourBody>(
    changed: Vec<(i64, Vec<B::Row>, String)>,
    partial: &[String],
    now: UtcTime,
) -> Vec<(B, Vec<(i64, String)>)> {
    let mut out = Vec::new();
    let mut current: Option<Pending<B>> = None;
    for (hour, rows, digest) in changed {
        let Some(start) = super::utc_from_millis(hour) else {
            continue;
        };
        let size = B::bucket_bytes(start, &rows);
        let full = current.as_ref().is_some_and(|(body, _, bytes)| {
            body.buckets() >= MAX_USAGE_BUCKETS || bytes + size > TARGET_LINE_BYTES
        });
        if full && let Some((body, hours, _)) = current.take() {
            out.push((body, hours));
        }
        let (body, hours, bytes) =
            current.get_or_insert_with(|| (B::new(now, partial.to_vec()), Vec::new(), 512));
        body.push(start, rows);
        hours.push((hour, digest));
        *bytes += size;
    }
    if let Some((body, hours, _)) = current {
        out.push((body, hours));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(harness: &str, model: &str, output: u64) -> UsageBucketRow {
        UsageBucketRow {
            harness: harness.into(),
            model: model.into(),
            requests: 1,
            input: 0,
            cache_write: 0,
            cache_read: 0,
            output,
            reasoning: None,
        }
    }

    #[test]
    fn many_models_fold_into_other_and_keep_every_token() {
        let rows: Vec<UsageBucketRow> = (0..100)
            .map(|at| {
                row(
                    if at % 2 == 0 { "agy" } else { "pi" },
                    &format!("m{at}"),
                    at + 1,
                )
            })
            .collect();
        let total: u64 = rows.iter().map(|row| row.output).sum();
        let capped = cap_rows(rows, MAX_USAGE_ROWS);
        assert!(capped.len() <= MAX_USAGE_ROWS);
        assert_eq!(capped.iter().map(|row| row.output).sum::<u64>(), total);
        assert_eq!(capped.iter().map(|row| row.requests).sum::<u64>(), 100);
    }

    #[test]
    fn chunks_stay_under_the_line_and_bucket_limits() {
        let rows: Vec<UsageBucketRow> = (0..64)
            .map(|at| row("agy", &format!("model-{at:02}"), 7))
            .collect();
        let changed: Vec<(i64, Vec<UsageBucketRow>, String)> = (0..200)
            .map(|hour| (hour * USAGE_HOUR_MS, rows.clone(), String::new()))
            .collect();
        let now = super::super::utc_from_millis(300 * USAGE_HOUR_MS).expect("now");
        let chunks = chunks::<UsageReported>(changed, &[], now);
        assert_eq!(
            chunks.iter().map(|(_, hours)| hours.len()).sum::<usize>(),
            200
        );
        for (body, _) in &chunks {
            assert!(body.buckets.len() <= MAX_USAGE_BUCKETS);
            let line = serde_json::to_string(body).expect("body");
            assert!(line.len() < 60 * 1024, "{}", line.len());
        }
    }

    fn session(index: u64) -> SessionId {
        SessionId::parse(&format!("01M91YRHG2ERQRT2K3VBNJ{index:04}")).expect("id")
    }

    fn totals<'a>(rows: impl Iterator<Item = &'a SessionBucketRow>) -> [u64; 5] {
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
    fn sessions_past_the_cap_fold_into_no_session_and_never_into_another() {
        let harnesses = ["claude_code", "codex"];
        let mut rows = Vec::new();
        for index in 0..140_u64 {
            for (at, harness) in harnesses.iter().enumerate() {
                for model in ["model-a", "model-b"] {
                    let size = 1_000 * index + 10 * at as u64 + u64::from(model == "model-b");
                    let mut usage = row(harness, model, size + 1);
                    usage.input = size;
                    rows.push(SessionBucketRow::of(Some(session(index)), &usage));
                }
            }
        }
        for model in ["model-a", "model-z"] {
            rows.push(SessionBucketRow::of(None, &row("claude_code", model, 5)));
        }
        rows.reverse();
        let capped = cap_session_rows(rows.clone(), MAX_SESSION_ROWS);
        assert!(capped.len() <= MAX_SESSION_ROWS);
        assert_eq!(capped, cap_session_rows(rows.clone(), MAX_SESSION_ROWS));
        let mut shuffled = rows.clone();
        shuffled.rotate_left(97);
        assert_eq!(capped, cap_session_rows(shuffled, MAX_SESSION_ROWS));
        assert_eq!(totals(capped.iter()), totals(rows.iter()));
        let keys: std::collections::BTreeSet<_> = capped
            .iter()
            .map(|row| (&row.session, &row.harness, &row.model))
            .collect();
        assert_eq!(keys.len(), capped.len());
        let group_of = |rows: &[SessionBucketRow], id: &SessionId, harness: &str| {
            totals(
                rows.iter()
                    .filter(|row| row.session.as_ref() == Some(id) && row.harness == harness),
            )
        };
        let mut kept = 0;
        let mut dropped = [0_u64; 5];
        for index in 0..140 {
            let id = session(index);
            for harness in harnesses {
                let after = group_of(&capped, &id, harness);
                let before = group_of(&rows, &id, harness);
                if after == [0; 5] {
                    for (sum, value) in dropped.iter_mut().zip(before) {
                        *sum += value;
                    }
                } else {
                    assert_eq!(after, before, "session {index} {harness}");
                    kept += 1;
                }
            }
        }
        assert!(kept > 100, "{kept}");
        assert_ne!(group_of(&capped, &session(139), "codex"), [0; 5]);
        assert_eq!(group_of(&capped, &session(0), "claude_code"), [0; 5]);
        let loose = totals(rows.iter().filter(|row| row.session.is_none()));
        let overflow = totals(capped.iter().filter(|row| row.session.is_none()));
        let expected: Vec<u64> = loose.iter().zip(dropped).map(|(a, b)| a + b).collect();
        assert_eq!(overflow.to_vec(), expected);
        assert!(capped.iter().filter(|row| row.session.is_none()).count() <= 4);
        let now = super::super::utc_from_millis(300 * USAGE_HOUR_MS).expect("now");
        let chunks = chunks::<UsageBySession>(vec![(0, capped, String::new())], &[], now);
        assert_eq!(chunks.len(), 1);
        let body = serde_json::to_value(&chunks[0].0).expect("body");
        let mut line = serde_json::to_string(&serde_json::json!({
            "v": 1, "id": "01M8F9ZQK47M1GBXE138247500", "seq": 1,
            "writer": "h-00000000000000000000000001/steward",
            "ts": "2026-11-27T09:00:00.000Z", "project": "app", "refs": {},
            "kind": "usage.by_session", "body": body,
        }))
        .expect("line");
        assert!(line.len() < 60 * 1024, "{}", line.len());
        line.push('\n');
        let source = crate::model::SourcePath::from_relative_path(
            "projects/app/h-00000000000000000000000001/steward.jsonl",
        )
        .expect("source");
        crate::model::parse_event(line.as_bytes(), &source).expect("validates");
    }

    #[test]
    fn more_no_session_harnesses_than_rows_still_never_touch_a_session() {
        let mut rows: Vec<SessionBucketRow> = (0..10_u64)
            .map(|index| SessionBucketRow::of(Some(session(index)), &row("pi", "m", index + 1)))
            .collect();
        rows.extend(
            (0..6_u64).map(|at| SessionBucketRow::of(None, &row(&format!("h{at}"), "m", 100))),
        );
        let capped = cap_session_rows(rows.clone(), 4);
        assert_eq!(capped.len(), 4);
        assert!(capped.iter().all(|row| row.session.is_none()));
        assert_eq!(totals(capped.iter()), totals(rows.iter()));
    }

    #[test]
    fn session_rows_cap_per_session_and_a_full_bucket_fits_one_line() {
        let session = |index: u64| {
            SessionId::parse(&format!("01M91YRHG2ERQRT2K3VBNJ{index:04}")).expect("id")
        };
        let rows: Vec<SessionBucketRow> = (0..300_u64)
            .map(|at| {
                let mut usage = row("claude_code", &format!("{at:0>64}"), at + 1);
                usage.input = crate::model::usage::MAX_USAGE_COUNT;
                SessionBucketRow::of(Some(session(at % 10)), &usage)
            })
            .collect();
        let per_session = |rows: &[SessionBucketRow], id: &SessionId| {
            rows.iter()
                .filter(|row| row.session.as_ref() == Some(id))
                .map(|row| (row.requests, row.output))
                .fold((0, 0), |sum, row| (sum.0 + row.0, sum.1 + row.1))
        };
        let capped = cap_session_rows(rows.clone(), MAX_SESSION_ROWS);
        assert!(capped.len() <= MAX_SESSION_ROWS);
        for index in 0..10 {
            let id = session(index);
            assert_eq!(per_session(&capped, &id), per_session(&rows, &id));
        }
        let now = super::super::utc_from_millis(300 * USAGE_HOUR_MS).expect("now");
        let changed = vec![
            (0, capped, String::new()),
            (USAGE_HOUR_MS, Vec::new(), String::new()),
        ];
        let chunks = chunks::<UsageBySession>(changed, &[], now);
        for (body, _) in &chunks {
            let line = serde_json::to_string(body).expect("body");
            assert!(line.len() < 60 * 1024, "{}", line.len());
        }
    }
}
