pub mod refresh;
pub mod resolve;
pub mod trim;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::ids::UtcTime;
use crate::model::usage::UsageBucketRow;

pub use resolve::{Pricer, Resolved, Rule};

const BUNDLED: &str = include_str!("litellm-prices.json");
pub const TABLE_VERSION: u8 = 1;
pub const MIN_MODELS: usize = 50;
const PER_MILLION: f64 = 1_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rates {
    pub input: f64,
    pub cache_write: Option<f64>,
    pub cache_write_1h: Option<f64>,
    pub cache_read: Option<f64>,
    pub output: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LongContext {
    pub above: u64,
    pub input: f64,
    pub cache_write: Option<f64>,
    pub cache_read: Option<f64>,
    pub output: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelRates {
    pub base: Rates,
    pub long: Option<LongContext>,
}

type WireLong = (u64, f64, Option<f64>, Option<f64>, f64);
type WireRow = (
    f64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    f64,
    Option<WireLong>,
);

impl Serialize for ModelRates {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let base = self.base;
        let row: WireRow = (
            base.input,
            base.cache_write,
            base.cache_write_1h,
            base.cache_read,
            base.output,
            self.long.map(|long| {
                (
                    long.above,
                    long.input,
                    long.cache_write,
                    long.cache_read,
                    long.output,
                )
            }),
        );
        row.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ModelRates {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let (input, cache_write, cache_write_1h, cache_read, output, long) =
            WireRow::deserialize(deserializer)?;
        Ok(Self {
            base: Rates {
                input,
                cache_write,
                cache_write_1h,
                cache_read,
                output,
            },
            long: long.map(
                |(above, input, cache_write, cache_read, output)| LongContext {
                    above,
                    input,
                    cache_write,
                    cache_read,
                    output,
                },
            ),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSource {
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub date: UtcTime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceTable {
    pub v: u8,
    pub source: TableSource,
    pub models: BTreeMap<String, ModelRates>,
}

impl PriceTable {
    pub fn parse(text: &str) -> Result<Self> {
        let table: Self = serde_json::from_str(text)
            .map_err(|error| invalid(format!("The price table is not readable: {error}.")))?;
        table.validate()?;
        Ok(table)
    }

    pub fn validate(&self) -> Result<()> {
        if self.v != TABLE_VERSION {
            return Err(invalid(format!("Unknown price table version {}.", self.v)));
        }
        if self.models.len() < MIN_MODELS {
            return Err(invalid(format!(
                "The price table lists only {} models.",
                self.models.len()
            )));
        }
        let ok = |value: f64| value.is_finite() && value >= 0.0;
        let ok_opt = |value: Option<f64>| value.is_none_or(ok);
        let bad = self.models.iter().find(|(_, rates)| {
            let base = rates.base;
            !(ok(base.input)
                && ok(base.output)
                && ok_opt(base.cache_write)
                && ok_opt(base.cache_write_1h)
                && ok_opt(base.cache_read)
                && rates.long.is_none_or(|long| {
                    ok(long.input)
                        && ok(long.output)
                        && ok_opt(long.cache_write)
                        && ok_opt(long.cache_read)
                }))
        });
        match bad {
            Some((model, _)) => Err(invalid(format!(
                "The price of {model} is not a valid number."
            ))),
            None => Ok(()),
        }
    }

    pub fn get(&self, model: &str) -> Option<&ModelRates> {
        self.models.get(model)
    }
}

fn invalid(message: String) -> AgendarError {
    AgendarError::new(ErrorCode::Io, message).with_detail("price_table")
}

pub fn bundled() -> Arc<PriceTable> {
    static TABLE: OnceLock<Arc<PriceTable>> = OnceLock::new();
    Arc::clone(TABLE.get_or_init(|| {
        Arc::new(PriceTable::parse(BUNDLED).expect("the bundled price table is valid"))
    }))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
            .saturating_add(self.output)
    }
}

impl From<&UsageBucketRow> for Tokens {
    fn from(row: &UsageBucketRow) -> Self {
        Self {
            input: row.input,
            cache_write: row.cache_write,
            cache_read: row.cache_read,
            output: row.output,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct PriceMix {
    pub input: f64,
    pub cache_write: f64,
    pub cache_read: f64,
    pub output: f64,
    pub total: f64,
}

impl PriceMix {
    pub fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.cache_write += other.cache_write;
        self.cache_read += other.cache_read;
        self.output += other.output;
        self.total += other.total;
    }
}

pub fn price(tokens: Tokens, rates: &Rates) -> PriceMix {
    let usd = |count: u64, per_million: f64| count as f64 * per_million / PER_MILLION;
    let input = usd(tokens.input, rates.input);
    let cache_write = usd(tokens.cache_write, rates.cache_write.unwrap_or(rates.input));
    let cache_read = usd(tokens.cache_read, rates.cache_read.unwrap_or(rates.input));
    let output = usd(tokens.output, rates.output);
    PriceMix {
        input,
        cache_write,
        cache_read,
        output,
        total: input + cache_write + cache_read + output,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct WindowPrice {
    pub mix: PriceMix,
    pub models_by_alias: u32,
    pub models_no_price: u32,
    pub tokens_no_price: u64,
}

impl WindowPrice {
    pub fn add_row(&mut self, tokens: Tokens, resolved: Option<&Resolved<'_>>) {
        match resolved {
            Some(resolved) => {
                self.mix.add(&price(tokens, &resolved.rates.base));
                if resolved.approx() {
                    self.models_by_alias += 1;
                }
            }
            None => {
                self.models_no_price += 1;
                self.tokens_no_price = self.tokens_no_price.saturating_add(tokens.total());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableInfo {
    pub repo: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub date: UtcTime,
    pub origin: &'static str,
    pub models: usize,
}

#[cfg(test)]
mod tests;
