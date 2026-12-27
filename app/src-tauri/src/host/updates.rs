use std::path::Path;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use agendar_core::error::ErrorCode;
use agendar_core::pricing::refresh as prices;
use agendar_core::update::{self, Fetcher};

use super::{Host, open_url_with_system, open_with_system, required_str, validate_external_url};
use crate::error::{ApiResult, AppError};

impl Host {
    pub fn update_checks_enabled(&self) -> bool {
        self.lock().preferences.update_check
    }

    pub(super) fn update_view(&self, enabled: bool) -> Value {
        let mut view = json!(update::cached_status(&self.data_root, false));
        if let Value::Object(object) = &mut view {
            object.insert("enabled".to_owned(), json!(enabled));
            object.insert(
                "checking".to_owned(),
                json!(self.update_checking.load(Ordering::Acquire)),
            );
            if let Some(error) = self
                .update_error
                .lock()
                .ok()
                .and_then(|error| error.clone())
            {
                object.insert("error".to_owned(), json!(error));
            }
        }
        view
    }

    pub fn check_updates(&self) -> ApiResult<Value> {
        let url = update::endpoint().map_err(AppError::from)?;
        self.check_updates_with(&update::HttpFetcher, &url)
    }

    pub fn check_updates_with(&self, fetcher: &dyn Fetcher, url: &str) -> ApiResult<Value> {
        if !self.update_checks_enabled() {
            return Err(AppError::new(
                ErrorCode::Policy.as_str(),
                "Update checks are turned off.",
            ));
        }
        if self.update_checking.swap(true, Ordering::AcqRel) {
            return Err(AppError::new(
                ErrorCode::Busy.as_str(),
                "An update check is already running.",
            )
            .retryable(true));
        }
        self.emit_update_phase("started");
        let result = update::check(&self.data_root, fetcher, url, self.clock.now());
        self.update_checking.store(false, Ordering::Release);
        let failure = result
            .as_ref()
            .err()
            .map(|error| error.message().to_owned());
        if let Ok(mut slot) = self.update_error.lock() {
            *slot = failure;
        }
        self.emit_update_phase("finished");
        result.map_err(AppError::from)?;
        Ok(json!({ "update": self.update_view(true) }))
    }

    fn emit_update_phase(&self, phase: &str) {
        let enabled = self.update_checks_enabled();
        self.ui.emit_update(&json!({
            "v": 1,
            "phase": phase,
            "update": self.update_view(enabled),
        }));
    }

    pub fn background_update_check(&self) {
        if self.update_checks_enabled() {
            let _ = self.check_updates();
        }
    }

    pub fn background_price_refresh(&self) {
        if let Ok(url) = prices::endpoint() {
            self.refresh_prices_with(&prices::HttpFetcher, &url);
        }
    }

    pub fn refresh_prices_with(&self, fetcher: &dyn Fetcher, url: &str) -> bool {
        if !self.update_checks_enabled() {
            return false;
        }
        match prices::refresh_if_due(&self.data_root, fetcher, url, self.clock.now()) {
            Ok(Some(_)) => {
                self.reload_prices();
                true
            }
            Ok(None) | Err(_) => false,
        }
    }

    pub fn open_release(&self) -> ApiResult<Value> {
        let url = update::load_cache(&self.data_root)
            .latest
            .map(|release| release.url)
            .filter(|url| update::is_release_page(url))
            .unwrap_or_else(|| update::RELEASES_PAGE.to_owned());
        open_with_system(Path::new(&url)).map_err(|error| {
            AppError::new(
                ErrorCode::Io.as_str(),
                format!("Cannot open the release page: {error}."),
            )
        })?;
        Ok(json!({ "opened": true }))
    }

    pub fn open_url(&self, request: &Value) -> ApiResult<Value> {
        let raw = required_str(request, "url")?;
        let url = validate_external_url(raw)?;
        open_url_with_system(&url).map_err(|error| {
            AppError::new(
                ErrorCode::Io.as_str(),
                format!("Cannot open the link in your browser: {error}."),
            )
        })?;
        Ok(json!({ "opened": true }))
    }
}
