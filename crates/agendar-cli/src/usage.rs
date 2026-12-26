use serde_json::{Value, json};

use std::collections::BTreeMap;

use agendar_core::error::Result;
use agendar_core::model::UsageBucketRow;
use agendar_core::pricing::{self, Pricer, Tokens, WindowPrice};
use agendar_core::runtime::usage::{
    Attribution, DEFAULT_HORIZON_MS, PublishReport, SessionRow, Sources, TokenUsage, UsageScanner,
    publish_due,
};
use agendar_core::runtime::{Config, LocalPaths, RuntimeState, presence};
use agendar_core::service::Service;
use agendar_core::vault::{Clock as _, SystemClock, Vault};

use crate::args::{Context, UsageCommand};
use crate::output;

const HOUR_MS: i64 = 60 * 60 * 1000;

pub(crate) fn run(context: &Context, action: UsageCommand) -> i32 {
    match action {
        UsageCommand::Audit { window } => match audit(context, &window) {
            Ok(data) => output::success("usage audit", data, None),
            Err(error) => output::error(&error),
        },
    }
}

fn window_ms(window: &str) -> i64 {
    match window {
        "7d" => 7 * 24 * HOUR_MS,
        "30d" => 30 * 24 * HOUR_MS,
        _ => 24 * HOUR_MS,
    }
}

fn numbers(usage: &TokenUsage) -> Value {
    let mut value = json!(usage);
    if let Value::Object(object) = &mut value {
        object.insert("new_tokens".into(), json!(usage.new_tokens()));
        object.insert("total".into(), json!(usage.total()));
        object.insert("requests".into(), json!(usage.requests()));
    }
    value
}

fn attribution(context: &Context, vault: Option<&Vault>, home: &std::path::Path) -> Attribution {
    let config = if context.data_dir.exists() {
        Config::load_or_default(&context.data_dir).unwrap_or_default()
    } else {
        Config::default()
    };
    let runtime = vault.and_then(|vault| {
        LocalPaths::new(&context.data_dir)
            .ok()
            .and_then(|local| RuntimeState::load(&local, vault).ok())
    });
    let presence = presence::load(&context.data_dir);
    Attribution::new(&config, runtime.as_ref(), &presence, Some(home))
}

fn audit(context: &Context, window: &str) -> Result<Value> {
    let window = window_ms(window);
    let home = agendar_core::runtime::home_dir()?;
    let vault = Vault::open(&context.vault).ok();
    let attribution = attribution(context, vault.as_ref(), &home);
    let now = SystemClock.now();
    let mut scanner = UsageScanner::open(&context.data_dir)?.with_horizon(window + 2 * HOUR_MS);
    scanner.refresh_fully(&Sources::for_home(&home), &attribution, now.millis(), 256);
    let since = now.millis() - window;
    let report = scanner.audit(since);
    let pricer = pricing::refresh::load(&context.data_dir);
    let rows = scanner.model_rows(since);
    let mut by_project: BTreeMap<&str, Vec<&UsageBucketRow>> = BTreeMap::new();
    for (project, row) in &rows {
        by_project.entry(project.as_str()).or_default().push(row);
    }
    let host_models = merge_models(rows.iter().map(|(_, row)| row));
    let host_price = window_price(&pricer, host_models.values());
    let project_price =
        |slug: &str| window_price(&pricer, by_project.get(slug).into_iter().flatten().copied());
    let projects: serde_json::Map<String, Value> = report
        .projects
        .iter()
        .map(|(slug, usage)| {
            let mut value = numbers(usage);
            value["price"] = json!(project_price(slug));
            (slug.clone(), value)
        })
        .collect();
    let mut unattributed = numbers(&report.unattributed);
    unattributed["price"] = json!(project_price(""));
    let mut host_total = numbers(&report.host_total);
    host_total["price"] = json!(host_price);
    let models: Vec<Value> = host_models
        .values()
        .map(|row| model_value(&pricer, row))
        .collect();
    let no_price: Vec<Value> = host_models
        .values()
        .filter(|row| pricer.resolve(&row.harness, &row.model).is_none())
        .map(|row| json!({"harness": row.harness, "model": row.model, "tokens": Tokens::from(row).total()}))
        .collect();
    let mut price_table = json!(pricer.info());
    price_table["models_by_alias"] = json!(host_price.models_by_alias);
    price_table["models_no_price"] = json!(host_price.models_no_price);
    let sum: u64 =
        report.projects.values().map(TokenUsage::total).sum::<u64>() + report.unattributed.total();
    let session_rows = scanner.session_rows(since);
    let sessions = sessions(&pricer, &session_rows);
    let sessions_conservation_ok = session_conservation(&session_rows, &report);
    Ok(json!({
        "window_ms": window,
        "since": agendar_core::runtime::usage::utc_from_millis(since),
        "now": now,
        "host_total": host_total,
        "projects": projects,
        "unattributed": unattributed,
        "projects_plus_unattributed": sum,
        "conservation_ok": report.conservation_ok && sum == report.host_total.total(),
        "by_harness": report.by_harness,
        "coverage": report.coverage,
        "partial_reasons": report.partial_reasons,
        "price_mix": host_price.mix,
        "models": models,
        "no_price_models": no_price,
        "price_table": price_table,
        "sessions": sessions,
        "sessions_conservation_ok": sessions_conservation_ok,
    }))
}

fn sessions(pricer: &Pricer, rows: &[SessionRow]) -> Vec<Value> {
    let mut grouped: BTreeMap<(&str, Option<&str>), Vec<&SessionRow>> = BTreeMap::new();
    for row in rows {
        grouped
            .entry((
                row.project.as_str(),
                row.session.as_ref().map(|session| session.as_str()),
            ))
            .or_default()
            .push(row);
    }
    let mut out: Vec<(f64, u64, Value)> = grouped
        .into_iter()
        .map(|((project, session), rows)| {
            let models = merge_models(rows.iter().map(|row| &row.row));
            let mut usage = TokenUsage::default();
            for row in models.values() {
                usage.add_harness(&agendar_core::runtime::usage::HarnessTokenUsage {
                    harness: row.harness.clone(),
                    input: row.input,
                    cache_write: row.cache_write,
                    cache_read: row.cache_read,
                    output: row.output,
                    reasoning: row.reasoning,
                    requests: row.requests,
                });
            }
            let price = window_price(pricer, models.values());
            let mut mix: Vec<Value> = models
                .values()
                .map(|row| model_value(pricer, row))
                .collect();
            mix.sort_by_key(|row| std::cmp::Reverse(row_total(row)));
            let harnesses: Vec<&str> = usage
                .by_harness
                .iter()
                .map(|row| row.harness.as_str())
                .collect();
            let value = json!({
                "project": project,
                "session": session,
                "harnesses": harnesses,
                "requests": usage.requests(),
                "sub_requests": rows.iter().map(|row| row.sub_requests).sum::<u64>(),
                "input": usage.input,
                "cache_write": usage.cache_write,
                "cache_read": usage.cache_read,
                "output": usage.output,
                "reasoning": usage.reasoning,
                "total": usage.total(),
                "price": price,
                "models": mix,
            });
            (price.mix.total, usage.total(), value)
        })
        .collect();
    out.sort_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then_with(|| right.1.cmp(&left.1))
    });
    out.into_iter().map(|(_, _, value)| value).collect()
}

fn row_total(row: &Value) -> u64 {
    ["input", "cache_write", "cache_read", "output"]
        .iter()
        .map(|key| row[*key].as_u64().unwrap_or(0))
        .sum()
}

fn session_conservation(
    rows: &[SessionRow],
    report: &agendar_core::runtime::usage::UsageAuditReport,
) -> bool {
    let mut by_project: BTreeMap<&str, TokenUsage> = BTreeMap::new();
    for row in rows {
        by_project
            .entry(row.project.as_str())
            .or_default()
            .add_harness(&agendar_core::runtime::usage::HarnessTokenUsage {
                harness: row.row.harness.clone(),
                input: row.row.input,
                cache_write: row.row.cache_write,
                cache_read: row.row.cache_read,
                output: row.row.output,
                reasoning: row.row.reasoning,
                requests: row.row.requests,
            });
    }
    let same = |left: Option<&TokenUsage>, right: &TokenUsage| {
        left.map_or(right.is_empty(), |left| {
            left.by_harness == right.by_harness && left.total() == right.total()
        })
    };
    same(by_project.get(""), &report.unattributed)
        && report
            .projects
            .iter()
            .all(|(slug, usage)| same(by_project.get(slug.as_str()), usage))
        && by_project
            .keys()
            .all(|slug| slug.is_empty() || report.projects.contains_key(*slug))
}

fn merge_models<'a>(
    rows: impl Iterator<Item = &'a UsageBucketRow>,
) -> BTreeMap<(String, String), UsageBucketRow> {
    let mut merged: BTreeMap<(String, String), UsageBucketRow> = BTreeMap::new();
    for row in rows {
        let entry = merged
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
        entry.reasoning = match (entry.reasoning, row.reasoning) {
            (Some(left), Some(right)) => Some(left.saturating_add(right)),
            (left, right) => left.or(right),
        };
    }
    merged
}

fn window_price<'a>(
    pricer: &Pricer,
    rows: impl Iterator<Item = &'a UsageBucketRow>,
) -> WindowPrice {
    let mut window = WindowPrice::default();
    for row in rows {
        window.add_row(
            Tokens::from(row),
            pricer.resolve(&row.harness, &row.model).as_ref(),
        );
    }
    window
}

fn model_value(pricer: &Pricer, row: &UsageBucketRow) -> Value {
    let resolved = pricer.resolve(&row.harness, &row.model);
    let mut value = json!(row);
    value["price"] =
        json!(resolved.map(|resolved| pricing::price(Tokens::from(row), &resolved.rates.base)));
    value["priced_as"] = json!(resolved.map(|resolved| resolved.key));
    value["price_approx"] = json!(resolved.is_some_and(|resolved| resolved.approx()));
    value
}

pub(crate) fn publish_after_tick(
    service: &Service,
    data_dir: &std::path::Path,
    scanner: &mut Option<UsageScanner>,
) -> Result<PublishReport> {
    if scanner.is_none() {
        *scanner = Some(UsageScanner::open(data_dir)?.with_horizon(DEFAULT_HORIZON_MS));
    }
    let Some(scanner) = scanner.as_mut() else {
        return Ok(PublishReport::default());
    };
    let home = agendar_core::runtime::home_dir()?;
    let config = Config::load_or_default(data_dir).unwrap_or_default();
    let runtime = service.runtime().ok();
    let presence = presence::load(data_dir);
    let attribution = Attribution::new(&config, runtime.as_ref(), &presence, Some(&home));
    let now = SystemClock.now();
    scanner.refresh(&Sources::for_home(&home), &attribution, now.millis());
    publish_due(service, &config, scanner, now)
}
