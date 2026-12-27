use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;

use super::{ModelRates, PriceTable, TableInfo};

const EFFORT_SUFFIXES: [&str; 9] = [
    "-tiered-xhigh",
    "-tiered-high",
    "-tiered-medium",
    "-tiered-low",
    "-xhigh",
    "-high",
    "-medium",
    "-low",
    "-minimal",
];

pub fn default_prefix(harness: &str, model: &str) -> Option<&'static str> {
    match harness {
        "agy" if model.starts_with("gemini-") => Some("gemini/"),
        "agy" if model.starts_with("claude-") => Some("anthropic/"),
        "claude_code" => Some("anthropic/"),
        "codex" => Some("openai/"),
        _ => None,
    }
}

pub fn strip_effort(model: &str) -> Option<&str> {
    EFFORT_SUFFIXES
        .iter()
        .find_map(|suffix| model.strip_suffix(suffix))
        .filter(|base| !base.is_empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Override,
    Exact,
    Prefix,
    Alias,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resolved<'a> {
    pub key: &'a str,
    pub rates: &'a ModelRates,
    pub rule: Rule,
}

impl Resolved<'_> {
    pub fn approx(&self) -> bool {
        self.rule == Rule::Alias
    }
}

#[derive(Debug, Clone)]
pub struct Pricer {
    table: Arc<PriceTable>,
    fetched: bool,
    overrides: BTreeMap<String, ModelRates>,
}

impl Pricer {
    pub fn new(table: Arc<PriceTable>, fetched: bool) -> Self {
        Self {
            table,
            fetched,
            overrides: BTreeMap::new(),
        }
    }

    pub fn bundled() -> Self {
        Self::new(super::bundled(), false)
    }

    pub fn with_overrides(mut self, overrides: BTreeMap<String, ModelRates>) -> Self {
        self.overrides = overrides;
        self
    }

    pub fn table(&self) -> &PriceTable {
        &self.table
    }

    pub fn info(&self) -> TableInfo {
        TableInfo {
            repo: self.table.source.repo.clone(),
            commit: self.table.source.commit.clone(),
            date: self.table.source.date,
            origin: if self.fetched { "fetched" } else { "bundled" },
            models: self.table.models.len(),
        }
    }

    pub fn resolve(&self, harness: &str, model: &str) -> Option<Resolved<'_>> {
        if let Some((key, rates)) = self.overrides.get_key_value(model) {
            return Some(Resolved {
                key,
                rates,
                rule: Rule::Override,
            });
        }
        if let Some(found) = self.lookup(harness, model, false) {
            return Some(found);
        }
        self.lookup(harness, strip_effort(model)?, true)
    }

    fn lookup(&self, harness: &str, model: &str, alias: bool) -> Option<Resolved<'_>> {
        if let Some((key, rates)) = self.table.models.get_key_value(model) {
            return Some(Resolved {
                key,
                rates,
                rule: if alias { Rule::Alias } else { Rule::Exact },
            });
        }
        let prefix = default_prefix(harness, model)?;
        let (key, rates) = self
            .table
            .models
            .get_key_value(&format!("{prefix}{model}"))?;
        Some(Resolved {
            key,
            rates,
            rule: if alias { Rule::Alias } else { Rule::Prefix },
        })
    }
}
