use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::refresh::{self, PriceCache};
use super::resolve::{Rule, strip_effort};
use super::trim::{REPO, to_file_text, trim};
use super::*;
use crate::update::{Fetched, Fetcher};

fn at(text: &str) -> UtcTime {
    UtcTime::parse(text).expect("time")
}

fn source(date: &str) -> TableSource {
    TableSource {
        repo: REPO.to_owned(),
        commit: Some("abc".to_owned()),
        date: at(date),
    }
}

fn litellm(entries: Value) -> Vec<u8> {
    let mut all = entries.as_object().expect("object").clone();
    all.insert("sample_spec".into(), json!({"mode": "chat or embedding"}));
    for index in 0..MIN_MODELS {
        all.insert(
            format!("filler-{index}"),
            json!({"mode": "chat", "input_cost_per_token": 1e-6, "output_cost_per_token": 2e-6}),
        );
    }
    serde_json::to_vec(&all).expect("json")
}

fn table(entries: Value) -> PriceTable {
    trim(&litellm(entries), source("2026-12-01T00:00:00.000Z")).expect("trim")
}

fn sample() -> PriceTable {
    table(json!({
        "claude-opus-5-5": {
            "mode": "chat",
            "input_cost_per_token": 4e-6,
            "output_cost_per_token": 2e-5,
            "cache_creation_input_token_cost": 5e-6,
            "cache_creation_input_token_cost_above_1hr": 8e-6,
            "cache_read_input_token_cost": 2e-7,
            "input_cost_per_token_batches": 2e-6
        },
        "anthropic/claude-only-prefixed": {
            "mode": "chat", "input_cost_per_token": 1e-6, "output_cost_per_token": 1e-6
        },
        "gemini/gemini-4-neon": {
            "mode": "chat",
            "input_cost_per_token": 3e-6,
            "output_cost_per_token": 1.5e-5,
            "cache_read_input_token_cost": 1.5e-7
        },
        "gpt-6-luna": {
            "mode": "chat",
            "input_cost_per_token": 1e-7,
            "output_cost_per_token": 5e-7,
            "input_cost_per_token_above_272k_tokens": 2e-7,
            "output_cost_per_token_above_272k_tokens": 7.5e-7,
            "cache_read_input_token_cost_above_272k_tokens": 2e-8,
            "input_cost_per_token_above_1000k_tokens": 9e-7,
            "output_cost_per_token_above_1000k_tokens": 9e-7,
            "input_cost_per_token_above_272k_tokens_priority": 4e-7
        },
        "gpt-codex-x": {
            "mode": "responses", "input_cost_per_token": 1e-6, "output_cost_per_token": 8e-6
        },
        "text-embedding-z": {
            "mode": "embedding", "input_cost_per_token": 1e-8, "output_cost_per_token": 0.0
        },
        "no-output-price": {"mode": "chat", "input_cost_per_token": 1e-6},
        "negative": {"mode": "chat", "input_cost_per_token": -1.0, "output_cost_per_token": 1e-6}
    }))
}

#[test]
fn the_bundled_table_is_valid_and_pinned() {
    let table = bundled();
    assert_eq!(table.v, TABLE_VERSION);
    assert_eq!(table.source.repo, REPO);
    assert_eq!(
        table.source.commit.as_deref().map(str::len),
        Some(40),
        "pinned commit"
    );
    assert!(table.models.len() > 1000);
    let opus = table.get("claude-opus-5-5").expect("opus");
    assert!(opus.base.input > 0.0 && opus.base.output > opus.base.input);
    assert!(BUNDLED.len() < 600 * 1024, "a few hundred KB at most");
}

#[test]
fn trimming_keeps_chat_and_responses_prices_only() {
    let table = sample();
    let opus = table.get("claude-opus-5-5").expect("opus").base;
    assert_eq!(opus.input, 4.0, "per million tokens");
    assert_eq!(opus.cache_write, Some(5.0));
    assert_eq!(opus.cache_write_1h, Some(8.0));
    assert_eq!(opus.cache_read, Some(0.2));
    assert_eq!(opus.output, 20.0);
    assert!(table.get("gpt-codex-x").is_some(), "responses mode is kept");
    for dropped in [
        "text-embedding-z",
        "no-output-price",
        "negative",
        "sample_spec",
    ] {
        assert!(table.get(dropped).is_none(), "{dropped}");
    }
    let luna = table.get("gpt-6-luna").expect("luna");
    let long = luna.long.expect("long context");
    assert_eq!(long.above, 272_000, "the lowest tier");
    assert_eq!(
        (long.input, long.output, long.cache_read),
        (0.2, 0.75, Some(0.02))
    );
    assert!(table.get("claude-opus-5-5").expect("opus").long.is_none());
}

#[test]
fn the_file_form_round_trips_and_short_lists_are_refused() {
    let table = sample();
    let text = to_file_text(&table).expect("text");
    assert_eq!(PriceTable::parse(&text).expect("parse"), table);
    assert!(text.contains("\n\"claude-opus-5-5\": [4.0,5.0,8.0,0.2,20.0,null],\n"));

    let short =
        json!({"a": {"mode": "chat", "input_cost_per_token": 1e-6, "output_cost_per_token": 1e-6}});
    let bytes = serde_json::to_vec(&short).expect("json");
    assert!(trim(&bytes, source("2026-12-01T00:00:00.000Z")).is_err());
    assert!(trim(b"<html>", source("2026-12-01T00:00:00.000Z")).is_err());
    assert!(PriceTable::parse("{}").is_err());
}

#[test]
fn resolution_follows_the_fixed_rules_in_order() {
    let pricer = Pricer::new(Arc::new(sample()), false);
    let rule = |harness: &str, model: &str| {
        pricer
            .resolve(harness, model)
            .map(|r| (r.key.to_owned(), r.rule))
    };

    assert_eq!(
        rule("claude_code", "claude-opus-5-5"),
        Some(("claude-opus-5-5".into(), Rule::Exact))
    );
    assert_eq!(
        rule("agy", "gemini-4-neon"),
        Some(("gemini/gemini-4-neon".into(), Rule::Prefix)),
        "the harness default provider"
    );
    assert_eq!(
        rule("pi", "gemini-4-neon"),
        None,
        "pi has no default provider"
    );
    assert_eq!(
        rule("claude_code", "claude-only-prefixed"),
        Some(("anthropic/claude-only-prefixed".into(), Rule::Prefix))
    );
    assert_eq!(
        rule("agy", "gemini-4-neon-tiered-high"),
        Some(("gemini/gemini-4-neon".into(), Rule::Alias)),
        "suffix removed, then prefixed"
    );
    assert_eq!(
        rule("claude_code", "claude-opus-5-5-high"),
        Some(("claude-opus-5-5".into(), Rule::Alias))
    );
    assert!(
        pricer
            .resolve("claude_code", "claude-opus-5-5-high")
            .expect("alias")
            .approx()
    );
    for unknown in [
        "claude-opus",
        "claude-opus-5",
        "glm-5.4",
        "other",
        "CLAUDE-OPUS-5-5",
        "",
    ] {
        assert_eq!(rule("claude_code", unknown), None, "{unknown}");
    }

    let custom = ModelRates {
        base: Rates {
            input: 1.0,
            cache_write: None,
            cache_write_1h: None,
            cache_read: None,
            output: 2.0,
        },
        long: None,
    };
    let with = pricer.clone().with_overrides(BTreeMap::from([
        ("glm-5.4".to_owned(), custom),
        ("claude-opus-5-5".to_owned(), custom),
    ]));
    assert_eq!(
        with.resolve("pi", "glm-5.4").map(|r| r.rule),
        Some(Rule::Override)
    );
    assert_eq!(
        with.resolve("claude_code", "claude-opus-5-5")
            .map(|r| r.rates.base.input),
        Some(1.0),
        "an override wins over the table"
    );
}

#[test]
fn effort_suffixes_are_removed_once() {
    assert_eq!(
        strip_effort("gemini-4-hydrogen-tiered-high"),
        Some("gemini-4-hydrogen")
    );
    assert_eq!(
        strip_effort("claude-opus-5-5-high"),
        Some("claude-opus-5-5")
    );
    assert_eq!(strip_effort("gpt-6-xhigh"), Some("gpt-6"));
    assert_eq!(strip_effort("model-high-high"), Some("model-high"));
    assert_eq!(strip_effort("gpt-6-luna"), None);
    assert_eq!(strip_effort("-high"), None);
}

#[test]
fn price_math_counts_each_token_kind_once() {
    let opus = sample().get("claude-opus-5-5").expect("opus").base;
    let mix = price(
        Tokens {
            input: 1_000_000,
            cache_write: 1_000_000,
            cache_read: 10_000_000,
            output: 100_000,
        },
        &opus,
    );
    assert_eq!(mix.input, 4.0);
    assert_eq!(mix.cache_write, 5.0, "the 5-minute tier, a lower bound");
    assert!((mix.cache_read - 2.0).abs() < 1e-9);
    assert!(
        (mix.output - 2.0).abs() < 1e-9,
        "reasoning is inside output"
    );
    assert!((mix.total - 13.0).abs() < 1e-9);

    let neon = sample().get("gemini/gemini-4-neon").expect("neon").base;
    let mix = price(
        Tokens {
            cache_write: 1_000_000,
            ..Tokens::default()
        },
        &neon,
    );
    assert_eq!(mix.cache_write, 3.0);
    assert_eq!(price(Tokens::default(), &neon), PriceMix::default());
}

#[test]
fn a_window_price_excludes_and_counts_what_has_no_price() {
    let pricer = Pricer::new(Arc::new(sample()), false);
    let tokens = Tokens {
        input: 1_000_000,
        cache_write: 0,
        cache_read: 0,
        output: 0,
    };
    let mut window = WindowPrice::default();
    window.add_row(
        tokens,
        pricer.resolve("claude_code", "claude-opus-5-5").as_ref(),
    );
    window.add_row(
        tokens,
        pricer
            .resolve("claude_code", "claude-opus-5-5-high")
            .as_ref(),
    );
    window.add_row(tokens, pricer.resolve("pi", "glm-5.4").as_ref());
    assert_eq!(window.mix.total, 8.0);
    assert_eq!(window.models_by_alias, 1);
    assert_eq!(window.models_no_price, 1);
    assert_eq!(window.tokens_no_price, 1_000_000);
}

struct Scripted {
    answers: RefCell<Vec<crate::error::Result<Fetched>>>,
    seen: RefCell<Vec<Option<String>>>,
}

impl Scripted {
    fn new(answers: Vec<crate::error::Result<Fetched>>) -> Self {
        Self {
            answers: RefCell::new(answers),
            seen: RefCell::new(Vec::new()),
        }
    }
}

impl Fetcher for Scripted {
    fn fetch(&self, _url: &str, etag: Option<&str>) -> crate::error::Result<Fetched> {
        self.seen.borrow_mut().push(etag.map(str::to_owned));
        self.answers.borrow_mut().remove(0)
    }
}

fn body(etag: &str) -> crate::error::Result<Fetched> {
    Ok(Fetched::Body {
        bytes: litellm(json!({})),
        etag: Some(etag.to_owned()),
    })
}

#[test]
fn the_daily_refresh_asks_at_most_once_a_day_and_keeps_the_last_good_table() {
    let root = tempfile::tempdir().expect("temp");
    let data = root.path().join("data");
    let url = refresh::LITELLM_URL;
    let day0 = bundled().source.date.add_seconds(3600);
    assert_eq!(
        refresh::load(&data).info().origin,
        "bundled",
        "nothing cached"
    );

    let fetcher = Scripted::new(vec![
        body("e1"),
        Ok(Fetched::NotModified),
        Ok(Fetched::Body {
            bytes: b"<html>".to_vec(),
            etag: Some("bad".into()),
        }),
        Err(crate::error::AgendarError::new(
            crate::error::ErrorCode::Io,
            "offline",
        )),
    ]);
    let first = refresh::refresh_if_due(&data, &fetcher, url, day0)
        .expect("first")
        .expect("due");
    let table = first.table.clone().expect("table");
    assert_eq!(table.source.commit, None);
    assert_eq!(table.source.date, day0);
    assert_eq!(first.etag.as_deref(), Some("e1"));
    let loaded = refresh::load(&data);
    assert_eq!(
        loaded.info().origin,
        "fetched",
        "newer than the bundled snapshot"
    );
    assert_eq!(loaded.table(), &table);

    assert_eq!(
        refresh::refresh_if_due(&data, &fetcher, url, day0.add_seconds(23 * 3600))
            .expect("not due"),
        None
    );
    assert_eq!(fetcher.seen.borrow().len(), 1);

    let day1 = day0.add_seconds(24 * 3600);
    let second = refresh::refresh_if_due(&data, &fetcher, url, day1)
        .expect("304")
        .expect("due");
    assert_eq!(second.table.as_ref(), Some(&table), "304 keeps the table");
    assert_eq!(second.checked_at, Some(day1));

    let day2 = day1.add_seconds(24 * 3600);
    assert!(
        refresh::refresh_if_due(&data, &fetcher, url, day2).is_err(),
        "a bad body"
    );
    let cache = refresh::load_cache(&data);
    assert_eq!(
        cache.table.as_ref(),
        Some(&table),
        "a bad download keeps the table"
    );
    assert_eq!(
        cache.checked_at,
        Some(day2),
        "and still counts as today's attempt"
    );
    assert!(cache.error.is_some());
    assert_eq!(
        refresh::refresh_if_due(&data, &fetcher, url, day2.add_seconds(60)).expect("not due"),
        None
    );

    let day3 = day2.add_seconds(24 * 3600);
    assert!(
        refresh::refresh_if_due(&data, &fetcher, url, day3).is_err(),
        "offline"
    );
    assert_eq!(refresh::load(&data).table(), &table);
    assert_eq!(
        *fetcher.seen.borrow(),
        vec![
            None,
            Some("e1".into()),
            Some("e1".into()),
            Some("e1".into())
        ],
        "the cached ETag is sent back"
    );
}

#[test]
fn an_older_or_broken_cache_falls_back_to_the_bundled_table() {
    let root = tempfile::tempdir().expect("temp");
    let data = root.path();
    let old = trim(&litellm(json!({})), source("2020-01-01T00:00:00.000Z")).expect("trim");
    let cache = PriceCache {
        table: Some(old),
        ..PriceCache::default()
    };
    std::fs::write(
        refresh::cache_path(data),
        serde_json::to_vec(&cache).expect("json"),
    )
    .expect("write");
    assert_eq!(
        refresh::load(data).info().origin,
        "bundled",
        "the bundled snapshot is newer"
    );

    std::fs::write(refresh::cache_path(data), b"{\"v\":1,\"table\":{\"v\":1}}").expect("write");
    assert_eq!(refresh::load(data).info().origin, "bundled");
    assert!(refresh::is_due(
        &refresh::load_cache(data),
        at("2026-12-04T00:00:00.000Z")
    ));
}
