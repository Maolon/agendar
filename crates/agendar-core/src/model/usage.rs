use serde::{Deserialize, Serialize};

use crate::model::ids::{SessionId, UtcTime};

pub const MAX_USAGE_BUCKETS: usize = 168;
pub const MAX_USAGE_ROWS: usize = 64;
pub const MAX_SESSION_ROWS: usize = 128;
pub const MAX_USAGE_PARTIAL: usize = 16;
pub const MAX_USAGE_COUNT: u64 = 1 << 44;
pub const USAGE_HOUR_MS: i64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageReported {
    pub parser: u32,
    pub through: UtcTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial: Vec<String>,
    pub buckets: Vec<UsageHourBucket>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageHourBucket {
    pub start: UtcTime,
    pub rows: Vec<UsageBucketRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageBucketRow {
    pub harness: String,
    pub model: String,
    pub requests: u64,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageBySession {
    pub parser: u32,
    pub through: UtcTime,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial: Vec<String>,
    pub buckets: Vec<SessionHourBucket>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionHourBucket {
    pub start: UtcTime,
    pub rows: Vec<SessionBucketRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionBucketRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    pub harness: String,
    pub model: String,
    pub requests: u64,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
}

impl SessionBucketRow {
    pub fn usage(&self) -> UsageBucketRow {
        UsageBucketRow {
            harness: self.harness.clone(),
            model: self.model.clone(),
            requests: self.requests,
            input: self.input,
            cache_write: self.cache_write,
            cache_read: self.cache_read,
            output: self.output,
            reasoning: self.reasoning,
        }
    }

    pub fn of(session: Option<SessionId>, row: &UsageBucketRow) -> Self {
        Self {
            session,
            harness: row.harness.clone(),
            model: row.model.clone(),
            requests: row.requests,
            input: row.input,
            cache_write: row.cache_write,
            cache_read: row.cache_read,
            output: row.output,
            reasoning: row.reasoning,
        }
    }
}

pub fn is_usage_harness(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

pub fn is_usage_model(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

pub fn is_usage_reason(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b':' | b'-')
        })
}
