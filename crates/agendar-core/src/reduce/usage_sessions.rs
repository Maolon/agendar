use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::event::{Event, EventPayload};
use crate::model::ids::{HostId, SessionId, UtcTime};
use crate::model::usage::{SessionBucketRow, USAGE_HOUR_MS, UsageBucketRow};
use crate::pricing::{Pricer, Tokens, WindowPrice, price};
use crate::reduce::stats::ModelTokenUsage;
use crate::runtime::usage::WINDOW_MS;

pub const MAX_SESSIONS_SHOWN: usize = 48;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SessionTokenUsage {
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub folded_sessions: u32,
    pub harnesses: Vec<String>,
    pub requests: u64,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<WindowPrice>,
    pub models: Vec<ModelTokenUsage>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl SessionTokenUsage {
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
            .saturating_add(self.output)
    }

    fn new_tokens(&self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.output)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionAnalytics {
    pub sessions_24h: Vec<SessionTokenUsage>,
    pub sessions_7d: Vec<SessionTokenUsage>,
    pub sessions_30d: Vec<SessionTokenUsage>,
}

fn sums(rows: impl Iterator<Item = UsageBucketRow>) -> [u64; 5] {
    rows.fold([0; 5], |sum, row| {
        [
            sum[0].saturating_add(row.requests),
            sum[1].saturating_add(row.input),
            sum[2].saturating_add(row.cache_write),
            sum[3].saturating_add(row.cache_read),
            sum[4].saturating_add(row.output),
        ]
    })
}

fn fold_remote(
    events: &[Event],
    local_host: Option<&HostId>,
    now: UtcTime,
) -> BTreeMap<(HostId, i64), Vec<SessionBucketRow>> {
    let mut reported: BTreeMap<(HostId, i64), Vec<UsageBucketRow>> = BTreeMap::new();
    let mut by_session: BTreeMap<(HostId, i64), Vec<SessionBucketRow>> = BTreeMap::new();
    let future = |start: UtcTime| start.millis() > now.millis() + USAGE_HOUR_MS;
    for event in events {
        let host = event.writer.host();
        if Some(host) == local_host {
            continue;
        }
        match &event.payload {
            EventPayload::UsageReported(body) => {
                for bucket in body.buckets.iter().filter(|bucket| !future(bucket.start)) {
                    reported.insert((host.clone(), bucket.start.millis()), bucket.rows.clone());
                }
            }
            EventPayload::UsageBySession(body) => {
                for bucket in body.buckets.iter().filter(|bucket| !future(bucket.start)) {
                    by_session.insert((host.clone(), bucket.start.millis()), bucket.rows.clone());
                }
            }
            _ => {}
        }
    }
    reported
        .into_iter()
        .map(|(key, total)| {
            let rows = match by_session.remove(&key) {
                Some(split)
                    if sums(split.iter().map(SessionBucketRow::usage))
                        == sums(total.iter().cloned()) =>
                {
                    split
                }
                _ => total
                    .iter()
                    .map(|row| SessionBucketRow::of(None, row))
                    .collect(),
            };
            (key, rows)
        })
        .collect()
}

#[derive(Default)]
struct Window {
    sessions: BTreeMap<Option<SessionId>, BTreeMap<(String, String), UsageBucketRow>>,
}

impl Window {
    fn add(&mut self, row: &SessionBucketRow) {
        let entry = self
            .sessions
            .entry(row.session.clone())
            .or_default()
            .entry((row.harness.clone(), row.model.clone()))
            .or_insert_with(|| UsageBucketRow {
                harness: row.harness.clone(),
                model: row.model.clone(),
                requests: 0,
                input: 0,
                cache_write: 0,
                cache_read: 0,
                output: 0,
                reasoning: None,
            });
        entry.requests = entry.requests.saturating_add(row.requests);
        entry.input = entry.input.saturating_add(row.input);
        entry.cache_write = entry.cache_write.saturating_add(row.cache_write);
        entry.cache_read = entry.cache_read.saturating_add(row.cache_read);
        entry.output = entry.output.saturating_add(row.output);
        entry.reasoning = crate::runtime::usage::add_optional(entry.reasoning, row.reasoning);
    }

    fn finish(self, pricer: Option<&Pricer>) -> Vec<SessionTokenUsage> {
        let mut rows: Vec<SessionTokenUsage> = self
            .sessions
            .into_iter()
            .map(|(session, models)| session_row(session, models.into_values(), pricer))
            .collect();
        sort(&mut rows);
        cap(rows, pricer)
    }
}

fn model_row(row: &UsageBucketRow, pricer: Option<&Pricer>) -> ModelTokenUsage {
    let resolved = pricer.and_then(|pricer| pricer.resolve(&row.harness, &row.model));
    ModelTokenUsage {
        harness: row.harness.clone(),
        model: row.model.clone(),
        input: row.input,
        cache_write: row.cache_write,
        cache_read: row.cache_read,
        output: row.output,
        reasoning: row.reasoning,
        requests: row.requests,
        price: resolved.map(|resolved| price(Tokens::from(row), &resolved.rates.base)),
        priced_as: resolved.map(|resolved| resolved.key.to_owned()),
        price_approx: resolved.is_some_and(|resolved| resolved.approx()),
    }
}

fn session_row(
    session: Option<SessionId>,
    models: impl Iterator<Item = UsageBucketRow>,
    pricer: Option<&Pricer>,
) -> SessionTokenUsage {
    let mut out = SessionTokenUsage {
        session,
        price: pricer.map(|_| WindowPrice::default()),
        ..SessionTokenUsage::default()
    };
    let mut harnesses = BTreeSet::new();
    for row in models {
        harnesses.insert(row.harness.clone());
        out.requests = out.requests.saturating_add(row.requests);
        out.input = out.input.saturating_add(row.input);
        out.cache_write = out.cache_write.saturating_add(row.cache_write);
        out.cache_read = out.cache_read.saturating_add(row.cache_read);
        out.output = out.output.saturating_add(row.output);
        out.reasoning = crate::runtime::usage::add_optional(out.reasoning, row.reasoning);
        if let (Some(pricer), Some(window)) = (pricer, out.price.as_mut()) {
            window.add_row(
                Tokens::from(&row),
                pricer.resolve(&row.harness, &row.model).as_ref(),
            );
        }
        out.models.push(model_row(&row, pricer));
    }
    out.harnesses = harnesses.into_iter().collect();
    out.models.sort_by(|left, right| {
        let size = |row: &ModelTokenUsage| {
            row.input
                .saturating_add(row.cache_write)
                .saturating_add(row.cache_read)
                .saturating_add(row.output)
        };
        size(right)
            .cmp(&size(left))
            .then_with(|| (&left.harness, &left.model).cmp(&(&right.harness, &right.model)))
    });
    out
}

fn sort(rows: &mut [SessionTokenUsage]) {
    rows.sort_by(|left, right| {
        right
            .new_tokens()
            .cmp(&left.new_tokens())
            .then_with(|| right.total().cmp(&left.total()))
            .then_with(|| left.session.cmp(&right.session))
    });
}

fn cap(rows: Vec<SessionTokenUsage>, pricer: Option<&Pricer>) -> Vec<SessionTokenUsage> {
    let named = rows.iter().filter(|row| row.session.is_some()).count();
    if named <= MAX_SESSIONS_SHOWN {
        return rows;
    }
    let mut kept = Vec::new();
    let mut rest: BTreeMap<(String, String), UsageBucketRow> = BTreeMap::new();
    let mut folded = 0_u32;
    let mut shown = 0;
    for row in rows {
        if row.session.is_none() || shown < MAX_SESSIONS_SHOWN {
            shown += usize::from(row.session.is_some());
            kept.push(row);
            continue;
        }
        folded += 1;
        for model in &row.models {
            let entry = rest
                .entry((model.harness.clone(), model.model.clone()))
                .or_insert_with(|| UsageBucketRow {
                    harness: model.harness.clone(),
                    model: model.model.clone(),
                    requests: 0,
                    input: 0,
                    cache_write: 0,
                    cache_read: 0,
                    output: 0,
                    reasoning: None,
                });
            entry.requests = entry.requests.saturating_add(model.requests);
            entry.input = entry.input.saturating_add(model.input);
            entry.cache_write = entry.cache_write.saturating_add(model.cache_write);
            entry.cache_read = entry.cache_read.saturating_add(model.cache_read);
            entry.output = entry.output.saturating_add(model.output);
            entry.reasoning = crate::runtime::usage::add_optional(entry.reasoning, model.reasoning);
        }
    }
    let mut fold = session_row(None, rest.into_values(), pricer);
    fold.folded_sessions = folded;
    kept.push(fold);
    kept
}

pub fn project_session_analytics(
    local_host: Option<&HostId>,
    local_hours: Option<&[(i64, Vec<SessionBucketRow>)]>,
    remote_events: &[Event],
    now: UtcTime,
    pricer: Option<&Pricer>,
) -> SessionAnalytics {
    let remote = fold_remote(remote_events, local_host, now);
    let since = [
        now.millis() - WINDOW_MS,
        now.millis() - 7 * WINDOW_MS,
        now.millis() - 30 * WINDOW_MS,
    ];
    let mut windows: [Window; 3] = Default::default();
    let hours = local_hours
        .into_iter()
        .flatten()
        .map(|(start, rows)| (*start, rows))
        .chain(remote.iter().map(|((_, start), rows)| (*start, rows)));
    for (start, rows) in hours {
        if start > now.millis() + USAGE_HOUR_MS {
            continue;
        }
        for (window, since) in windows.iter_mut().zip(since) {
            if start + USAGE_HOUR_MS > since {
                rows.iter().for_each(|row| window.add(row));
            }
        }
    }
    let [day, week, month] = windows;
    SessionAnalytics {
        sessions_24h: day.finish(pricer),
        sessions_7d: week.finish(pricer),
        sessions_30d: month.finish(pricer),
    }
}

#[cfg(test)]
mod tests;
