use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{LongContext, ModelRates, PriceTable, Rates, TABLE_VERSION, TableSource, invalid};
use crate::error::Result;

pub const REPO: &str = "BerriAI/litellm";
const KEPT_MODES: [&str; 2] = ["chat", "responses"];

pub fn trim(litellm_json: &[u8], source: TableSource) -> Result<PriceTable> {
    let raw: Map<String, Value> = serde_json::from_slice(litellm_json)
        .map_err(|error| invalid(format!("The LiteLLM price list is not readable: {error}.")))?;
    let models: BTreeMap<String, ModelRates> = raw
        .iter()
        .filter_map(|(name, entry)| Some((name.clone(), entry_rates(entry.as_object()?)?)))
        .collect();
    let table = PriceTable {
        v: TABLE_VERSION,
        source,
        models,
    };
    table.validate()?;
    Ok(table)
}

fn per_million(value: &Value) -> Option<f64> {
    let per_token = value.as_f64()?;
    (per_token.is_finite() && per_token >= 0.0).then(|| (per_token * 1e12).round() / 1e6)
}

fn entry_rates(entry: &Map<String, Value>) -> Option<ModelRates> {
    let mode = entry.get("mode").and_then(Value::as_str)?;
    if !KEPT_MODES.contains(&mode) {
        return None;
    }
    let field = |key: &str| entry.get(key).and_then(per_million);
    let base = Rates {
        input: field("input_cost_per_token")?,
        cache_write: field("cache_creation_input_token_cost"),
        cache_write_1h: field("cache_creation_input_token_cost_above_1hr"),
        cache_read: field("cache_read_input_token_cost"),
        output: field("output_cost_per_token")?,
    };
    Some(ModelRates {
        base,
        long: long_context(entry),
    })
}

fn long_context(entry: &Map<String, Value>) -> Option<LongContext> {
    let field = |key: String| entry.get(&key).and_then(per_million);
    entry
        .keys()
        .filter_map(|key| {
            key.strip_prefix("input_cost_per_token_above_")?
                .strip_suffix("k_tokens")?
                .parse::<u64>()
                .ok()
        })
        .filter(|thousands| *thousands > 0)
        .min()
        .and_then(|thousands| {
            let tier = format!("above_{thousands}k_tokens");
            Some(LongContext {
                above: thousands * 1000,
                input: field(format!("input_cost_per_token_{tier}"))?,
                cache_write: field(format!("cache_creation_input_token_cost_{tier}")),
                cache_read: field(format!("cache_read_input_token_cost_{tier}")),
                output: field(format!("output_cost_per_token_{tier}"))?,
            })
        })
}

pub fn to_file_text(table: &PriceTable) -> Result<String> {
    let mut text = String::from("{\n");
    text.push_str(&format!("\"v\": {},\n", table.v));
    text.push_str(&format!("\"source\": {},\n", json(&table.source)?));
    text.push_str("\"models\": {\n");
    let count = table.models.len();
    for (index, (name, rates)) in table.models.iter().enumerate() {
        let comma = if index + 1 < count { "," } else { "" };
        text.push_str(&format!("{}: {}{comma}\n", json(name)?, json(rates)?));
    }
    text.push_str("}\n}\n");
    Ok(text)
}

fn json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|error| invalid(format!("Cannot write the price table: {error}.")))
}
