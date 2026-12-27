use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::event::{Event, EventPayload};
use crate::model::ids::{HostId, UtcTime};
use crate::model::usage::{USAGE_HOUR_MS, UsageBucketRow};
use crate::pricing::{Pricer, TableInfo, Tokens, WindowPrice, price};
use crate::reduce::stats::{ModelTokenUsage, TokenSlot};
use crate::runtime::usage::{HarnessTokenUsage, TokenUsage, WINDOW_MS};

pub const LOOKBACK_MS: i64 = 31 * 24 * USAGE_HOUR_MS;

pub const fn is_usage(event: &Event) -> bool {
    matches!(
        event.payload,
        EventPayload::UsageReported(_) | EventPayload::UsageBySession(_)
    )
}

#[derive(Debug, Default)]
struct Remote {
    buckets: BTreeMap<(HostId, i64), Vec<UsageBucketRow>>,
    through: BTreeMap<HostId, UtcTime>,
    partial: BTreeMap<HostId, Vec<String>>,
}

fn fold(events: &[Event], local_host: Option<&HostId>, now: UtcTime) -> Remote {
    let mut remote = Remote::default();
    for event in events {
        let EventPayload::UsageReported(body) = &event.payload else {
            continue;
        };
        let host = event.writer.host();
        if Some(host) == local_host {
            continue;
        }
        for bucket in &body.buckets {
            if bucket.start.millis() > now.millis() + USAGE_HOUR_MS {
                continue;
            }
            remote
                .buckets
                .insert((host.clone(), bucket.start.millis()), bucket.rows.clone());
        }
        let through = remote.through.entry(host.clone()).or_insert(body.through);
        *through = (*through).max(body.through);
        remote.partial.insert(host.clone(), body.partial.clone());
    }
    remote
}

pub fn project_tokens(
    local: Option<TokenUsage>,
    events: &[Event],
    local_host: Option<&HostId>,
    since_ms: i64,
    now: UtcTime,
) -> Option<TokenUsage> {
    let remote = fold(events, local_host, now);
    let mut usage = local.clone().unwrap_or_default();
    let mut contributing: BTreeSet<&HostId> = BTreeSet::new();
    for ((host, start), rows) in &remote.buckets {
        if start + USAGE_HOUR_MS <= since_ms {
            continue;
        }
        for row in rows {
            usage.add_harness(&HarnessTokenUsage {
                harness: row.harness.clone(),
                input: row.input,
                cache_write: row.cache_write,
                cache_read: row.cache_read,
                output: row.output,
                reasoning: row.reasoning,
                requests: row.requests,
            });
        }
        contributing.insert(host);
    }
    if local.is_none() && contributing.is_empty() {
        return None;
    }
    for host in &contributing {
        if let Some(partial) = remote.partial.get(*host) {
            usage.mark_partial(partial.iter().cloned());
        }
        if let Some(through) = remote.through.get(*host) {
            usage.through = Some(usage.through.map_or(*through, |known| known.max(*through)));
        }
    }
    Some(usage)
}

pub fn project_tokens_24h(
    local_host: Option<&HostId>,
    local_usage: Option<TokenUsage>,
    remote_events: &[Event],
    now: UtcTime,
) -> Option<TokenUsage> {
    project_tokens(
        local_usage,
        remote_events,
        local_host,
        now.millis() - WINDOW_MS,
        now,
    )
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TokenAnalytics {
    pub tokens_7d: Option<TokenUsage>,
    pub tokens_30d: Option<TokenUsage>,
    pub hours_24h: Vec<crate::reduce::stats::TokenHour>,
    pub models_24h: Vec<ModelTokenUsage>,
    pub models_7d: Vec<ModelTokenUsage>,
    pub models_30d: Vec<ModelTokenUsage>,
    pub slots: Vec<TokenSlot>,
    pub hosts: Vec<crate::reduce::stats::TokenHostSource>,
    pub price_24h: Option<WindowPrice>,
    pub price_7d: Option<WindowPrice>,
    pub price_30d: Option<WindowPrice>,
    pub price_table: Option<TableInfo>,
}

const WEEK_MS: i64 = 7 * WINDOW_MS;
const MONTH_MS: i64 = 30 * WINDOW_MS;
const MAX_MODEL_ROWS: usize = 16;

fn add_opt(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

const fn tokens_of(row: &UsageBucketRow) -> Tokens {
    Tokens {
        input: row.input,
        cache_write: row.cache_write,
        cache_read: row.cache_read,
        output: row.output,
    }
}

fn harness_usage(row: &UsageBucketRow) -> HarnessTokenUsage {
    HarnessTokenUsage {
        harness: row.harness.clone(),
        input: row.input,
        cache_write: row.cache_write,
        cache_read: row.cache_read,
        output: row.output,
        reasoning: row.reasoning,
        requests: row.requests,
    }
}

type ModelMap = BTreeMap<(String, String), ModelTokenUsage>;

fn add_model_row(map: &mut ModelMap, row: &UsageBucketRow) {
    let entry = map
        .entry((row.harness.clone(), row.model.clone()))
        .or_insert_with(|| ModelTokenUsage {
            harness: row.harness.clone(),
            model: row.model.clone(),
            input: 0,
            cache_write: 0,
            cache_read: 0,
            output: 0,
            reasoning: None,
            requests: 0,
            price: None,
            priced_as: None,
            price_approx: false,
        });
    entry.input = entry.input.saturating_add(row.input);
    entry.cache_write = entry.cache_write.saturating_add(row.cache_write);
    entry.cache_read = entry.cache_read.saturating_add(row.cache_read);
    entry.output = entry.output.saturating_add(row.output);
    entry.reasoning = add_opt(entry.reasoning, row.reasoning);
    entry.requests = entry.requests.saturating_add(row.requests);
}

fn price_models(map: &mut ModelMap, pricer: &Pricer) -> Option<WindowPrice> {
    if map.is_empty() {
        return None;
    }
    let mut window = WindowPrice::default();
    for row in map.values_mut() {
        let tokens = Tokens {
            input: row.input,
            cache_write: row.cache_write,
            cache_read: row.cache_read,
            output: row.output,
        };
        let resolved = pricer.resolve(&row.harness, &row.model);
        window.add_row(tokens, resolved.as_ref());
        row.price = resolved.map(|resolved| price(tokens, &resolved.rates.base));
        row.priced_as = resolved.map(|resolved| resolved.key.to_owned());
        row.price_approx = resolved.is_some_and(|resolved| resolved.approx());
    }
    Some(window)
}

fn sort_and_cap_models(map: ModelMap) -> Vec<ModelTokenUsage> {
    let mut rows: Vec<_> = map.into_values().collect();
    rows.sort_by(|left, right| {
        let l_new = left
            .input
            .saturating_add(left.cache_write)
            .saturating_add(left.output);
        let r_new = right
            .input
            .saturating_add(right.cache_write)
            .saturating_add(right.output);
        let l_tot = l_new.saturating_add(left.cache_read);
        let r_tot = r_new.saturating_add(right.cache_read);
        r_new
            .cmp(&l_new)
            .then_with(|| r_tot.cmp(&l_tot))
            .then_with(|| left.harness.cmp(&right.harness))
            .then_with(|| left.model.cmp(&right.model))
    });
    rows.truncate(MAX_MODEL_ROWS);
    rows
}

#[derive(Default)]
struct WindowSums {
    since_ms: i64,
    usage: TokenUsage,
    models: ModelMap,
    any: bool,
}

impl WindowSums {
    fn new(since_ms: i64) -> Self {
        Self {
            since_ms,
            ..Self::default()
        }
    }

    fn add(&mut self, start_ms: i64, row: &UsageBucketRow) {
        if start_ms + USAGE_HOUR_MS <= self.since_ms {
            return;
        }
        self.any = true;
        self.usage.add_harness(&harness_usage(row));
        add_model_row(&mut self.models, row);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PricedUsage {
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    pub requests: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<WindowPrice>,
    pub models: Vec<ModelTokenUsage>,
}

pub fn priced_usage(rows: &[UsageBucketRow], pricer: Option<&Pricer>) -> Option<PricedUsage> {
    if rows.is_empty() {
        return None;
    }
    let mut out = PricedUsage::default();
    let mut map = ModelMap::new();
    for row in rows {
        out.input = out.input.saturating_add(row.input);
        out.cache_write = out.cache_write.saturating_add(row.cache_write);
        out.cache_read = out.cache_read.saturating_add(row.cache_read);
        out.output = out.output.saturating_add(row.output);
        out.reasoning = add_opt(out.reasoning, row.reasoning);
        out.requests = out.requests.saturating_add(row.requests);
        add_model_row(&mut map, row);
    }
    out.price = pricer.and_then(|pricer| price_models(&mut map, pricer));
    out.models = sort_and_cap_models(map);
    Some(out)
}

pub fn project_token_analytics(
    local_host: Option<&HostId>,
    local_hours: Option<&[(i64, Vec<UsageBucketRow>)]>,
    local_has_24h_logs: bool,
    remote_events: &[Event],
    now: UtcTime,
    pricer: Option<&Pricer>,
) -> TokenAnalytics {
    let remote = fold(remote_events, local_host, now);
    let mut day = WindowSums::new(now.millis() - WINDOW_MS);
    let mut week = WindowSums::new(now.millis() - WEEK_MS);
    let since_30d = now.millis() - MONTH_MS;
    let mut month = WindowSums::new(since_30d);

    let mut hours_24h_map: BTreeMap<i64, crate::reduce::stats::TokenHour> = BTreeMap::new();
    let mut slot_map: BTreeMap<(i64, String), TokenSlot> = BTreeMap::new();

    let mut ingest_rows = |start_ms: i64, rows: &[UsageBucketRow]| {
        if start_ms + USAGE_HOUR_MS <= since_30d || start_ms > now.millis() + USAGE_HOUR_MS {
            return;
        }
        for row in rows {
            month.add(start_ms, row);
            week.add(start_ms, row);
            day.add(start_ms, row);
            if let Some(start_utc) = crate::runtime::usage::utc_from_millis(start_ms) {
                let slot = slot_map
                    .entry((start_ms, row.harness.clone()))
                    .or_insert_with(|| TokenSlot {
                        start: start_utc,
                        harness: row.harness.clone(),
                        new_tokens: 0,
                        cache_read: 0,
                        requests: 0,
                        price: None,
                        tokens_no_price: 0,
                    });
                slot.new_tokens = slot.new_tokens.saturating_add(
                    row.input
                        .saturating_add(row.cache_write)
                        .saturating_add(row.output),
                );
                slot.cache_read = slot.cache_read.saturating_add(row.cache_read);
                slot.requests = slot.requests.saturating_add(row.requests);
                match pricer.and_then(|pricer| pricer.resolve(&row.harness, &row.model)) {
                    Some(resolved) => {
                        let cost = price(tokens_of(row), &resolved.rates.base).total;
                        slot.price = Some(slot.price.unwrap_or(0.0) + cost);
                    }
                    None => {
                        slot.tokens_no_price =
                            slot.tokens_no_price.saturating_add(tokens_of(row).total());
                    }
                }
                if start_ms + USAGE_HOUR_MS > day.since_ms {
                    let bucket = hours_24h_map.entry(start_ms).or_insert_with(|| {
                        crate::reduce::stats::TokenHour {
                            start: start_utc,
                            input: 0,
                            cache_write: 0,
                            cache_read: 0,
                            output: 0,
                            reasoning: None,
                        }
                    });
                    bucket.input = bucket.input.saturating_add(row.input);
                    bucket.cache_write = bucket.cache_write.saturating_add(row.cache_write);
                    bucket.cache_read = bucket.cache_read.saturating_add(row.cache_read);
                    bucket.output = bucket.output.saturating_add(row.output);
                    bucket.reasoning = add_opt(bucket.reasoning, row.reasoning);
                }
            }
        }
    };

    if let Some(hours) = local_hours {
        for (start_ms, rows) in hours {
            ingest_rows(*start_ms, rows);
        }
    }

    let mut contributing_remote: BTreeSet<&HostId> = BTreeSet::new();
    for ((host, start_ms), rows) in &remote.buckets {
        if start_ms + USAGE_HOUR_MS <= since_30d {
            continue;
        }
        ingest_rows(*start_ms, rows);
        contributing_remote.insert(host);
    }

    for host in &contributing_remote {
        for usage in [&mut week.usage, &mut month.usage] {
            if let Some(partial) = remote.partial.get(*host) {
                usage.mark_partial(partial.iter().cloned());
            }
            if let Some(through) = remote.through.get(*host) {
                usage.through = Some(usage.through.map_or(*through, |known| known.max(*through)));
            }
        }
    }

    let mut hosts: Vec<crate::reduce::stats::TokenHostSource> = Vec::new();
    if let Some(local) = local_host {
        hosts.push(crate::reduce::stats::TokenHostSource {
            host: local.clone(),
            is_local: true,
            has_logs: local_has_24h_logs
                || local_hours.is_some_and(|h| h.iter().any(|(_, rows)| !rows.is_empty())),
            through: Some(now),
        });
    }
    for host in &contributing_remote {
        hosts.push(crate::reduce::stats::TokenHostSource {
            host: (*host).clone(),
            is_local: false,
            has_logs: true,
            through: remote.through.get(*host).copied(),
        });
    }

    let (price_24h, price_7d, price_30d) = match pricer {
        Some(pricer) => (
            price_models(&mut day.models, pricer),
            price_models(&mut week.models, pricer),
            price_models(&mut month.models, pricer),
        ),
        None => (None, None, None),
    };
    TokenAnalytics {
        tokens_7d: week.any.then_some(week.usage),
        tokens_30d: month.any.then_some(month.usage),
        hours_24h: hours_24h_map.into_values().collect(),
        models_24h: sort_and_cap_models(day.models),
        models_7d: sort_and_cap_models(week.models),
        models_30d: sort_and_cap_models(month.models),
        slots: slot_map.into_values().collect(),
        hosts,
        price_24h,
        price_7d,
        price_30d,
        price_table: pricer.map(Pricer::info),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::event::Refs;
    use crate::model::ids::{EventId, ProjectSlug, WriterId, WriterRole};
    use crate::model::usage::{UsageHourBucket, UsageReported};
    use crate::runtime::usage::UsageCoverage;

    fn at(text: &str) -> UtcTime {
        UtcTime::parse(text).expect("time")
    }

    fn host(name: &str) -> HostId {
        HostId::parse(name).expect("host")
    }

    fn report(
        writer: &HostId,
        seq: u64,
        through: &str,
        buckets: &[(&str, u64)],
        partial: &[&str],
    ) -> Event {
        Event {
            v: 1,
            id: EventId::parse(&format!("01M8F9ZQK47M1GBXE13824{seq:04}")).expect("id"),
            seq,
            writer: WriterId::new(writer.clone(), WriterRole::Steward),
            ts: at(through),
            project: ProjectSlug::parse("demo").expect("slug"),
            refs: Refs::default(),
            payload: EventPayload::UsageReported(UsageReported {
                parser: 1,
                through: at(through),
                partial: partial.iter().map(|reason| (*reason).to_owned()).collect(),
                buckets: buckets
                    .iter()
                    .map(|(start, output)| UsageHourBucket {
                        start: at(start),
                        rows: vec![UsageBucketRow {
                            harness: "agy".into(),
                            model: "gemini-4-neon".into(),
                            requests: 2,
                            input: 10,
                            cache_write: 0,
                            cache_read: 100,
                            output: *output,
                            reasoning: Some(1),
                        }],
                    })
                    .collect(),
            }),
        }
    }

    #[test]
    fn last_restatement_wins_and_the_local_host_never_counts_twice() {
        let mini = host("h-01h000000000000000000000a1");
        let me = host("h-01h000000000000000000000a2");
        let now = at("2026-11-27T12:30:00.000Z");
        let events = vec![
            report(
                &mini,
                1,
                "2026-11-27T10:05:00.000Z",
                &[("2026-11-27T09:00:00.000Z", 5)],
                &[],
            ),
            report(
                &mini,
                2,
                "2026-11-27T12:05:00.000Z",
                &[
                    ("2026-11-27T09:00:00.000Z", 7),
                    ("2026-11-27T11:00:00.000Z", 3),
                    ("2026-11-25T09:00:00.000Z", 1000),
                    ("2026-11-27T15:00:00.000Z", 1000),
                ],
                &["agy:source_busy"],
            ),
            report(
                &me,
                3,
                "2026-11-27T12:06:00.000Z",
                &[("2026-11-27T11:00:00.000Z", 999)],
                &[],
            ),
        ];
        let local = TokenUsage {
            output: 4,
            by_harness: vec![HarnessTokenUsage {
                harness: "claude_code".into(),
                output: 4,
                requests: 1,
                ..HarnessTokenUsage::default()
            }],
            ..TokenUsage::default()
        };
        let usage = project_tokens_24h(Some(&me), Some(local), &events, now).expect("usage");
        assert_eq!(usage.output, 7 + 3 + 4);
        assert_eq!(usage.input, 20);
        assert_eq!(usage.cache_read, 200);
        assert_eq!(usage.reasoning, Some(2));
        assert_eq!(usage.coverage, UsageCoverage::Partial);
        assert_eq!(usage.partial_reasons, vec!["agy:source_busy".to_owned()]);
        assert_eq!(usage.through, Some(at("2026-11-27T12:05:00.000Z")));
        assert_eq!(usage.by_harness.len(), 2);
        assert_eq!(usage.by_harness[0].harness, "agy");
        assert_eq!(usage.by_harness[0].requests, 4);
        assert_eq!(
            project_tokens_24h(Some(&mini), None, &events[..2], now).map(|usage| usage.output),
            None
        );
        assert_eq!(project_tokens_24h(None, None, &[], now), None);
    }

    #[test]
    fn token_analytics_merges_local_hours_and_remote_reports_without_double_counting() {
        let mini = host("h-01h000000000000000000000a1");
        let mbp = host("h-01h000000000000000000000a2");
        let now = at("2026-11-27T12:30:00.000Z");
        let h11 = at("2026-11-27T11:00:00.000Z");
        let local_hours = vec![(
            h11.millis(),
            vec![UsageBucketRow {
                harness: "claude_code".into(),
                model: "claude-opus-5-5".into(),
                requests: 3,
                input: 100,
                cache_write: 50,
                cache_read: 1_000,
                output: 40,
                reasoning: None,
            }],
        )];
        let remote_events = vec![
            report(
                &mini,
                1,
                "2026-11-27T11:05:00.000Z",
                &[("2026-11-27T10:00:00.000Z", 99)],
                &[],
            ),
            report(
                &mbp,
                2,
                "2026-11-27T12:05:00.000Z",
                &[("2026-11-27T11:00:00.000Z", 20)],
                &[],
            ),
            report(
                &mbp,
                3,
                "2026-11-24T12:05:00.000Z",
                &[("2026-11-24T11:00:00.000Z", 30)],
                &[],
            ),
        ];
        let analytics = project_token_analytics(
            Some(&mini),
            Some(&local_hours),
            true,
            &remote_events,
            now,
            None,
        );
        assert_eq!(analytics.hours_24h.len(), 1);
        assert_eq!(analytics.hours_24h[0].input, 110);
        assert_eq!(analytics.hours_24h[0].output, 60);
        assert_eq!(analytics.models_24h.len(), 2);
        assert_eq!(analytics.models_24h[0].model, "claude-opus-5-5");
        let t7 = analytics.tokens_7d.expect("7d tokens");
        assert_eq!(t7.output, 90);
        assert_eq!(analytics.hosts.len(), 2);
        assert!(analytics.hosts[0].is_local && analytics.hosts[0].has_logs);
        assert!(!analytics.hosts[1].is_local && analytics.hosts[1].has_logs);
        assert_eq!(analytics.price_7d, None, "no pricer, no price");
        assert!(analytics.models_7d.iter().all(|row| row.price.is_none()));
    }

    #[test]
    fn token_analytics_prices_every_row_and_counts_the_unpriced() {
        let now = at("2026-11-27T12:30:00.000Z");
        let h11 = at("2026-11-27T11:00:00.000Z").millis();
        let row = |harness: &str, model: &str| UsageBucketRow {
            harness: harness.into(),
            model: model.into(),
            requests: 1,
            input: 1_000_000,
            cache_write: 0,
            cache_read: 10_000_000,
            output: 100_000,
            reasoning: Some(50_000),
        };
        let mut rows = vec![
            row("claude_code", "claude-opus-5-5"),
            row("agy", "gemini-4-neon"),
            row("agy", "gemini-4-hydrogen-tiered-high"),
            row("pi", "glm-5.4"),
        ];
        rows.extend((0..20).map(|index| row("zz", &format!("claude-opus-5-5-x{index}"))));
        let local_hours = vec![(h11, rows)];
        let pricer = crate::pricing::Pricer::bundled();
        let analytics = project_token_analytics(
            Some(&host("h-01h000000000000000000000a1")),
            Some(&local_hours),
            true,
            &[],
            now,
            Some(&pricer),
        );
        let by_model = |model: &str| {
            analytics
                .models_7d
                .iter()
                .find(|row| row.model == model)
                .unwrap_or_else(|| panic!("{model}"))
        };
        let opus = by_model("claude-opus-5-5");
        let rates = pricer.table().get("claude-opus-5-5").expect("opus").base;
        let expected = rates.input + 10.0 * rates.cache_read.expect("read") + 0.1 * rates.output;
        assert!(
            (opus.price.expect("price").total - expected).abs() < 1e-9,
            "reasoning not added again"
        );
        assert_eq!(opus.priced_as.as_deref(), Some("claude-opus-5-5"));
        assert!(!opus.price_approx);
        let neon = by_model("gemini-4-neon");
        assert_eq!(neon.priced_as.as_deref(), Some("gemini/gemini-4-neon"));
        let hydrogen = by_model("gemini-4-hydrogen-tiered-high");
        assert!(hydrogen.price_approx);
        assert_eq!(
            hydrogen.priced_as.as_deref(),
            Some("gemini/gemini-4-hydrogen")
        );
        assert_eq!(by_model("glm-5.4").price, None);

        let week = analytics.price_7d.expect("7d price");
        assert_eq!(analytics.models_7d.len(), MAX_MODEL_ROWS);
        assert_eq!(week.models_no_price, 21, "glm and 20 unknown names");
        assert_eq!(week.models_by_alias, 1);
        assert_eq!(week.tokens_no_price, 21 * 11_100_000);
        let priced: f64 = [
            "claude-opus-5-5",
            "gemini-4-neon",
            "gemini-4-hydrogen-tiered-high",
        ]
        .iter()
        .map(|model| by_model(model).price.expect("price").total)
        .sum();
        assert!((week.mix.total - priced).abs() < 1e-9);
        let parts = week.mix.input + week.mix.cache_write + week.mix.cache_read + week.mix.output;
        assert!((week.mix.total - parts).abs() < 1e-9);
        assert_eq!(analytics.price_24h.expect("24h").mix, week.mix);
        assert_eq!(analytics.price_table.expect("info").origin, "bundled");
    }

    #[test]
    fn token_analytics_reads_thirty_days_and_prices_hour_slots_by_harness() {
        let now = at("2026-11-27T12:30:00.000Z");
        let row = |harness: &str, model: &str, output: u64| UsageBucketRow {
            harness: harness.into(),
            model: model.into(),
            requests: 1,
            input: 100,
            cache_write: 0,
            cache_read: 1_000,
            output,
            reasoning: None,
        };
        let local_hours = vec![
            (
                at("2026-11-07T09:00:00.000Z").millis(),
                vec![row("claude_code", "claude-opus-5-5", 10)],
            ),
            (
                at("2026-11-24T09:00:00.000Z").millis(),
                vec![row("claude_code", "claude-opus-5-5", 20)],
            ),
            (
                at("2026-11-27T11:00:00.000Z").millis(),
                vec![
                    row("agy", "gemini-4-neon", 30),
                    row("agy", "glm-5.4", 40),
                    row("claude_code", "claude-opus-5-5", 50),
                ],
            ),
            (
                at("2026-10-18T09:00:00.000Z").millis(),
                vec![row("claude_code", "claude-opus-5-5", 9_999)],
            ),
        ];
        let pricer = crate::pricing::Pricer::bundled();
        let analytics = project_token_analytics(
            Some(&host("h-01h000000000000000000000a1")),
            Some(&local_hours),
            true,
            &[],
            now,
            Some(&pricer),
        );
        assert_eq!(analytics.tokens_30d.as_ref().expect("30d").output, 150);
        assert_eq!(analytics.tokens_7d.as_ref().expect("7d").output, 140);
        assert_eq!(analytics.models_30d.len(), 3);
        assert_eq!(
            analytics.slots.len(),
            4,
            "hour × harness, 40-day-old hour left out"
        );
        let last = &analytics.slots[analytics.slots.len() - 2..];
        assert_eq!(last[0].harness, "agy");
        assert_eq!(last[0].new_tokens, 100 + 30 + 100 + 40);
        assert_eq!(
            last[0].tokens_no_price,
            100 + 1_000 + 40,
            "glm has no price"
        );
        assert!(last[0].price.is_some_and(|value| value > 0.0));
        assert_eq!(last[1].harness, "claude_code");
        let slot_sum: f64 = analytics.slots.iter().filter_map(|slot| slot.price).sum();
        let month = analytics.price_30d.expect("30d price");
        assert!((slot_sum - month.mix.total).abs() < 1e-9);
        assert_eq!(month.models_no_price, 1);
        let day: f64 = analytics
            .slots
            .iter()
            .filter(|slot| slot.start.millis() >= now.millis() - WINDOW_MS)
            .filter_map(|slot| slot.price)
            .sum();
        assert!((day - analytics.price_24h.expect("24h").mix.total).abs() < 1e-9);
    }

    #[test]
    fn priced_usage_sums_every_row_and_prices_what_it_can() {
        assert_eq!(priced_usage(&[], None), None);
        let row = |model: &str| UsageBucketRow {
            harness: "claude_code".into(),
            model: model.into(),
            requests: 2,
            input: 1_000_000,
            cache_write: 0,
            cache_read: 0,
            output: 0,
            reasoning: Some(5),
        };
        let rows = vec![
            row("claude-opus-5-5"),
            row("claude-opus-5-5"),
            row("nobody-1"),
        ];
        let pricer = crate::pricing::Pricer::bundled();
        let usage = priced_usage(&rows, Some(&pricer)).expect("usage");
        assert_eq!(usage.input, 3_000_000);
        assert_eq!(usage.requests, 6);
        assert_eq!(usage.reasoning, Some(15));
        assert_eq!(
            usage.models.len(),
            2,
            "duplicates merge by (harness, model)"
        );
        let price = usage.price.expect("price");
        assert_eq!(price.models_no_price, 1);
        let rate = pricer
            .table()
            .get("claude-opus-5-5")
            .expect("opus")
            .base
            .input;
        assert!((price.mix.total - 2.0 * rate).abs() < 1e-9);
        assert_eq!(priced_usage(&rows, None).expect("unpriced").price, None);
    }
}
