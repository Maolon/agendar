use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::trim::{REPO, trim};
use super::{PriceTable, Pricer, TableSource};
use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::UtcTime;
use crate::runtime::local_state::{ensure_dir, read_json_file, write_json_atomic};
use crate::update::{self, Fetched, Fetcher};

pub const LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
pub const URL_ENV: &str = "AGENDAR_PRICES_URL";
pub const CACHE_FILE: &str = "litellm-prices.json";
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_RESPONSE_BYTES: u64 = 32 * 1024 * 1024;
const CACHE_VERSION: u8 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceCache {
    pub v: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<UtcTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<PriceTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Default for PriceCache {
    fn default() -> Self {
        Self {
            v: CACHE_VERSION,
            checked_at: None,
            etag: None,
            table: None,
            error: None,
        }
    }
}

pub fn cache_path(data_root: &Path) -> PathBuf {
    data_root.join(CACHE_FILE)
}

pub fn load_cache(data_root: &Path) -> PriceCache {
    match read_json_file::<PriceCache>(&cache_path(data_root)) {
        Ok(Some(mut cache)) if cache.v == CACHE_VERSION => {
            if cache
                .table
                .as_ref()
                .is_some_and(|table| table.validate().is_err())
            {
                cache.table = None;
                cache.etag = None;
            }
            cache
        }
        _ => PriceCache::default(),
    }
}

fn store_cache(data_root: &Path, cache: &PriceCache) -> Result<()> {
    ensure_dir(data_root)?;
    write_json_atomic(&cache_path(data_root), cache)
}

pub fn load(data_root: &Path) -> Pricer {
    newest(load_cache(data_root).table)
}

fn newest(cached: Option<PriceTable>) -> Pricer {
    let bundled = super::bundled();
    match cached {
        Some(table) if table.source.date > bundled.source.date => {
            Pricer::new(Arc::new(table), true)
        }
        _ => Pricer::new(bundled, false),
    }
}

pub fn is_due(cache: &PriceCache, now: UtcTime) -> bool {
    let interval = i64::try_from(REFRESH_INTERVAL.as_millis()).unwrap_or(i64::MAX);
    cache
        .checked_at
        .is_none_or(|at| now.millis() - at.millis() >= interval || at.millis() > now.millis())
}

pub fn endpoint() -> Result<String> {
    match std::env::var(URL_ENV) {
        Ok(value) if !value.trim().is_empty() => {
            let value = value.trim();
            let parsed = url::Url::parse(value).ok();
            let allowed = parsed.as_ref().is_some_and(|url| match url.scheme() {
                "https" => true,
                "http" => matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
                _ => false,
            });
            if allowed {
                Ok(value.to_owned())
            } else {
                Err(
                    AgendarError::new(ErrorCode::Usage, format!("Invalid {URL_ENV}."))
                        .with_field(format!("/env/{URL_ENV}"))
                        .with_detail("prices_url")
                        .with_hint("Use an https:// URL, or http:// to a loopback address."),
                )
            }
        }
        _ => Ok(LITELLM_URL.to_owned()),
    }
}

pub fn refresh_if_due(
    data_root: &Path,
    fetcher: &dyn Fetcher,
    url: &str,
    now: UtcTime,
) -> Result<Option<PriceCache>> {
    let mut cache = load_cache(data_root);
    if !is_due(&cache, now) {
        return Ok(None);
    }
    let etag = cache.table.as_ref().and(cache.etag.as_deref());
    let outcome = fetcher.fetch(url, etag).and_then(|fetched| match fetched {
        Fetched::NotModified if cache.table.is_some() => Ok(None),
        Fetched::Body { bytes, etag } => {
            let source = TableSource {
                repo: REPO.to_owned(),
                commit: None,
                date: now,
            };
            Ok(Some((trim(&bytes, source)?, etag)))
        }
        Fetched::NotModified | Fetched::NoRelease => Err(AgendarError::new(
            ErrorCode::Io,
            "The price list was not found.",
        )
        .with_detail("prices_missing")
        .with_retryable(true)),
    });
    cache.checked_at = Some(now);
    let result = match outcome {
        Ok(fresh) => {
            if let Some((table, etag)) = fresh {
                cache.table = Some(table);
                cache.etag = etag;
            }
            cache.error = None;
            Ok(())
        }
        Err(error) => {
            cache.error = Some(error.message().to_owned());
            Err(error)
        }
    };
    store_cache(data_root, &cache)?;
    result.map(|()| Some(cache))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HttpFetcher;

impl Fetcher for HttpFetcher {
    fn fetch(&self, url: &str, etag: Option<&str>) -> Result<Fetched> {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .user_agent(format!("agendar/{}", update::current_version()))
            .build();
        let agent = ureq::Agent::new_with_config(config);
        let mut request = agent.get(url);
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let mut response = request.call().map_err(network_error)?;
        match response.status().as_u16() {
            304 => Ok(Fetched::NotModified),
            404 => Ok(Fetched::NoRelease),
            200 => {
                let etag = response
                    .headers()
                    .get("etag")
                    .and_then(|value| value.to_str().ok())
                    .filter(|value| value.len() <= 200)
                    .map(str::to_owned);
                let bytes = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_RESPONSE_BYTES)
                    .read_to_vec()
                    .map_err(network_error)?;
                Ok(Fetched::Body { bytes, etag })
            }
            status => Err(AgendarError::new(
                ErrorCode::Io,
                format!("The price list server answered HTTP {status}."),
            )
            .with_detail("prices_http_status")
            .with_retryable(true)),
        }
    }
}

fn network_error(error: ureq::Error) -> AgendarError {
    AgendarError::new(
        ErrorCode::Io,
        format!("Cannot reach the price list server: {error}."),
    )
    .with_detail("prices_network")
    .with_retryable(true)
}
