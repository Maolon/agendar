pub mod agy;
pub mod attribute;
mod cache;
mod claude;
mod codex;
mod pi;
pub mod proto;
pub mod publish;
pub mod sqlite_ro;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::model::ids::{ProjectSlug, UtcTime};

pub use attribute::{Attributed, Attribution, Hints};
pub use cache::SessionRow;
pub use publish::{PARSER_VERSION, PUBLISH_CLOSED_HOURS_ONLY, PublishReport, publish_due};

pub const WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
pub const RETENTION_MS: i64 = 32 * 24 * 60 * 60 * 1000;
pub const DEFAULT_HORIZON_MS: i64 = WINDOW_MS + 2 * 60 * 60 * 1000;
const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageCoverage {
    #[default]
    Complete,
    Partial,
    Unavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessTokenUsage {
    pub harness: String,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    #[serde(default)]
    pub requests: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default)]
    pub cache_read: u64,
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    #[serde(default)]
    pub coverage: UsageCoverage,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partial_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<UtcTime>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_harness: Vec<HarnessTokenUsage>,
}

impl TokenUsage {
    pub fn new_tokens(&self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.output)
    }

    pub fn total(&self) -> u64 {
        self.new_tokens().saturating_add(self.cache_read)
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    pub fn requests(&self) -> u64 {
        self.by_harness
            .iter()
            .fold(0, |sum, row| sum.saturating_add(row.requests))
    }

    pub fn add_harness(&mut self, row: &HarnessTokenUsage) {
        self.input = self.input.saturating_add(row.input);
        self.cache_write = self.cache_write.saturating_add(row.cache_write);
        self.cache_read = self.cache_read.saturating_add(row.cache_read);
        self.output = self.output.saturating_add(row.output);
        self.reasoning = add_optional(self.reasoning, row.reasoning);
        match self
            .by_harness
            .iter_mut()
            .find(|known| known.harness == row.harness)
        {
            Some(known) => {
                known.input = known.input.saturating_add(row.input);
                known.cache_write = known.cache_write.saturating_add(row.cache_write);
                known.cache_read = known.cache_read.saturating_add(row.cache_read);
                known.output = known.output.saturating_add(row.output);
                known.reasoning = add_optional(known.reasoning, row.reasoning);
                known.requests = known.requests.saturating_add(row.requests);
            }
            None => {
                self.by_harness.push(row.clone());
                self.by_harness
                    .sort_by(|left, right| left.harness.cmp(&right.harness));
            }
        }
    }

    pub fn mark_partial<I: IntoIterator<Item = String>>(&mut self, reasons: I) {
        let mut all: BTreeSet<String> = self.partial_reasons.drain(..).collect();
        all.extend(reasons);
        self.partial_reasons = all.into_iter().collect();
        if !self.partial_reasons.is_empty() && self.coverage == UsageCoverage::Complete {
            self.coverage = UsageCoverage::Partial;
        }
    }
}

pub(crate) fn add_optional(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (None, None) => None,
        (left, right) => Some(left.unwrap_or(0).saturating_add(right.unwrap_or(0))),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    pub reasoning: Option<u64>,
}

impl Counts {
    fn is_zero(&self) -> bool {
        self.input == 0 && self.cache_write == 0 && self.cache_read == 0 && self.output == 0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub harness: &'static str,
    pub key: String,
    pub ts_ms: i64,
    pub model: String,
    pub counts: Counts,
    pub hints: Hints,
}

pub(crate) fn sanitize_model(raw: Option<&str>) -> String {
    match raw {
        Some(model) if crate::model::usage::is_usage_model(model) => model.to_owned(),
        _ => "other".to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sources {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub agy: Vec<PathBuf>,
    pub pi: Vec<PathBuf>,
}

impl Sources {
    pub fn for_home(home: &Path) -> Self {
        let env = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let mut pi = Vec::new();
        if let Some(dir) = env("PI_CODING_AGENT_SESSION_DIR") {
            pi.push(dir);
        }
        match env("PI_CODING_AGENT_DIR") {
            Some(dir) => pi.push(dir.join("sessions")),
            None => pi.push(home.join(".pi/agent/sessions")),
        }
        pi.dedup();
        Self {
            claude: crate::runtime::install::claude_dir(home),
            codex: crate::runtime::install::codex_dir(home),
            agy: vec![
                home.join(".gemini/antigravity-cli"),
                home.join(".gemini/antigravity"),
            ],
            pi,
        }
    }

    pub fn under(home: &Path) -> Self {
        Self {
            claude: home.join(".claude"),
            codex: home.join(".codex"),
            agy: vec![
                home.join(".gemini/antigravity-cli"),
                home.join(".gemini/antigravity"),
            ],
            pi: vec![home.join(".pi/agent/sessions")],
        }
    }
}

pub(crate) struct Sink<'a> {
    pub conn: &'a rusqlite::Connection,
    pub attribution: &'a Attribution,
    pub now_ms: i64,
    pub horizon_ms: i64,
    pub partial: &'a mut BTreeSet<String>,
}

impl Sink<'_> {
    pub fn record(&mut self, record: &Record) {
        if record.counts.is_zero() || self.now_ms - record.ts_ms > RETENTION_MS {
            return;
        }
        let attributed = self
            .attribution
            .attribute(record.harness, &record.hints, record.ts_ms);
        if cache::upsert(self.conn, record, &attributed).is_err() {
            self.partial.insert(format!("{}:cache", record.harness));
        }
    }

    pub fn partial(&mut self, harness: &str, reason: &str) {
        self.partial.insert(format!("{harness}:{reason}"));
    }

    pub fn fresh(&self, modified_ms: i64) -> bool {
        (self.now_ms - modified_ms).abs() <= self.horizon_ms
    }
}

pub struct UsageScanner {
    conn: rusqlite::Connection,
    horizon_ms: i64,
    partial: BTreeSet<String>,
    summaries: agy::Summaries,
}

impl Default for UsageScanner {
    fn default() -> Self {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory SQLite opens");
        cache::init(&conn).expect("in-memory usage cache schema");
        Self::with_connection(conn)
    }
}

impl std::fmt::Debug for UsageScanner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UsageScanner")
            .field("horizon_ms", &self.horizon_ms)
            .field("partial", &self.partial)
            .finish_non_exhaustive()
    }
}

impl UsageScanner {
    fn with_connection(conn: rusqlite::Connection) -> Self {
        Self {
            conn,
            horizon_ms: DEFAULT_HORIZON_MS,
            partial: BTreeSet::new(),
            summaries: agy::Summaries::default(),
        }
    }

    pub fn open(data_root: &Path) -> Result<Self> {
        crate::runtime::local_state::ensure_dir(data_root)?;
        let conn = cache::open(&data_root.join(cache::FILE))?;
        Ok(Self::with_connection(conn))
    }

    #[must_use]
    pub fn with_horizon(mut self, horizon_ms: i64) -> Self {
        self.horizon_ms = horizon_ms.clamp(0, RETENTION_MS);
        self
    }

    pub fn refresh(&mut self, sources: &Sources, attribution: &Attribution, now_ms: i64) {
        let mut partial = BTreeSet::new();
        let Ok(tx) = self.conn.unchecked_transaction() else {
            self.partial = BTreeSet::from(["usage:cache".to_owned()]);
            return;
        };
        {
            let mut sink = Sink {
                conn: &tx,
                attribution,
                now_ms,
                horizon_ms: self.horizon_ms,
                partial: &mut partial,
            };
            claude::scan(&sources.claude, &mut sink);
            codex::scan(&sources.codex, &mut sink);
            for root in &sources.agy {
                agy::scan(root, &mut self.summaries, &mut sink);
            }
            for dir in &sources.pi {
                pi::scan(dir, &mut sink);
            }
            let _ = cache::prune(&tx, now_ms - RETENTION_MS);
        }
        if tx.commit().is_err() {
            partial.insert("usage:cache".to_owned());
        }
        self.partial = partial;
    }

    pub fn refresh_fully(
        &mut self,
        sources: &Sources,
        attribution: &Attribution,
        now_ms: i64,
        rounds: usize,
    ) {
        for _ in 0..rounds.max(1) {
            self.refresh(sources, attribution, now_ms);
            if !self
                .partial
                .iter()
                .any(|reason| reason.ends_with(":budget"))
            {
                break;
            }
        }
    }

    pub fn partial_reasons(&self) -> Vec<String> {
        self.partial.iter().cloned().collect()
    }

    fn with_partial(&self, mut usage: TokenUsage) -> TokenUsage {
        usage.mark_partial(self.partial.iter().cloned());
        usage
    }

    pub fn usage_for(&self, project: &ProjectSlug, since_ms: i64) -> Option<TokenUsage> {
        self.usage_by_project(since_ms).remove(project)
    }

    pub fn usage_by_project(&self, since_ms: i64) -> BTreeMap<ProjectSlug, TokenUsage> {
        let rows = cache::harness_rows(&self.conn, since_ms).unwrap_or_default();
        let mut projects: BTreeMap<ProjectSlug, TokenUsage> = BTreeMap::new();
        for (project, row) in rows {
            let Ok(slug) = ProjectSlug::parse(&project) else {
                continue;
            };
            projects.entry(slug).or_default().add_harness(&row);
        }
        projects
            .into_iter()
            .map(|(slug, usage)| (slug, self.with_partial(usage)))
            .collect()
    }

    pub fn audit(&self, since_ms: i64) -> UsageAuditReport {
        let mut host_total = TokenUsage::default();
        for row in cache::host_rows(&self.conn, since_ms).unwrap_or_default() {
            host_total.add_harness(&row);
        }
        let mut unattributed = TokenUsage::default();
        let mut projects: BTreeMap<String, TokenUsage> = BTreeMap::new();
        for (project, row) in cache::harness_rows(&self.conn, since_ms).unwrap_or_default() {
            if project.is_empty() {
                unattributed.add_harness(&row);
            } else {
                projects.entry(project).or_default().add_harness(&row);
            }
        }
        let mut summed = unattributed.clone();
        for usage in projects.values() {
            for row in &usage.by_harness {
                summed.add_harness(row);
            }
        }
        let conservation_ok = summed.by_harness == host_total.by_harness
            && summed.total() == host_total.total()
            && summed.reasoning == host_total.reasoning;
        let partial_reasons = self.partial_reasons();
        let coverage = if partial_reasons.is_empty() {
            UsageCoverage::Complete
        } else {
            UsageCoverage::Partial
        };
        UsageAuditReport {
            by_harness: host_total.by_harness.clone(),
            host_total: self.with_partial(host_total),
            projects: projects
                .into_iter()
                .map(|(slug, usage)| (slug, self.with_partial(usage)))
                .collect(),
            unattributed: self.with_partial(unattributed),
            conservation_ok,
            coverage,
            partial_reasons,
        }
    }

    pub fn model_rows(&self, since_ms: i64) -> Vec<(String, crate::model::UsageBucketRow)> {
        cache::model_rows(&self.conn, since_ms).unwrap_or_default()
    }

    pub(crate) fn hour_rows(
        &self,
        project: &ProjectSlug,
        from_ms: i64,
        to_ms: i64,
    ) -> Vec<(i64, Vec<crate::model::UsageBucketRow>)> {
        cache::hour_rows(&self.conn, project.as_str(), from_ms, to_ms).unwrap_or_default()
    }

    pub fn session_hour_rows(
        &self,
        project: &ProjectSlug,
        from_ms: i64,
        to_ms: i64,
    ) -> Vec<(i64, Vec<crate::model::SessionBucketRow>)> {
        cache::session_hour_rows(&self.conn, project.as_str(), from_ms, to_ms).unwrap_or_default()
    }

    pub fn session_hours_by_project(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> BTreeMap<ProjectSlug, Vec<(i64, Vec<crate::model::SessionBucketRow>)>> {
        self.projects_between(from_ms, to_ms)
            .into_iter()
            .map(|slug| {
                let rows = self.session_hour_rows(&slug, from_ms, to_ms);
                (slug, rows)
            })
            .collect()
    }

    pub fn session_rows(&self, since_ms: i64) -> Vec<SessionRow> {
        cache::session_rows(&self.conn, since_ms).unwrap_or_default()
    }

    pub(crate) fn projects_between(&self, from_ms: i64, to_ms: i64) -> Vec<ProjectSlug> {
        cache::projects_between(&self.conn, from_ms, to_ms)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|slug| ProjectSlug::parse(&slug).ok())
            .collect()
    }

    pub fn hourly_by_project(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> BTreeMap<ProjectSlug, Vec<(i64, Vec<crate::model::UsageBucketRow>)>> {
        self.projects_between(from_ms, to_ms)
            .into_iter()
            .map(|slug| {
                let rows = self.hour_rows(&slug, from_ms, to_ms);
                (slug, rows)
            })
            .collect()
    }

    pub(crate) fn connection(&self) -> &rusqlite::Connection {
        &self.conn
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageAuditReport {
    pub host_total: TokenUsage,
    pub projects: BTreeMap<String, TokenUsage>,
    pub unattributed: TokenUsage,
    pub conservation_ok: bool,
    pub by_harness: Vec<HarnessTokenUsage>,
    pub coverage: UsageCoverage,
    pub partial_reasons: Vec<String>,
}

pub(crate) fn modified_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    system_ms(modified)
}

pub(crate) fn system_ms(at: SystemTime) -> Option<i64> {
    let since = at.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

pub(crate) fn files_with(dir: &Path, extension: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.extension().is_some_and(|ext| ext == extension))
                .filter(|path| path.is_file())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn subdirs(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn rfc3339_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.timestamp_millis())
}

pub(crate) fn path_key(path: &Path) -> String {
    crate::model::Sha256::from_bytes(path.to_string_lossy().as_bytes()).as_str()[..16].to_owned()
}

pub fn utc_from_millis(millis: i64) -> Option<UtcTime> {
    chrono::DateTime::from_timestamp_millis(millis).and_then(|at| UtcTime::from_datetime(at).ok())
}

pub(crate) struct JsonlChunk {
    pub bytes: Vec<u8>,
    pub start: u64,
    pub end: u64,
    pub more: bool,
}

impl JsonlChunk {
    pub fn read(path: &Path, offset: u64) -> Option<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let start = if len < offset { 0 } else { offset };
        if len == start {
            return Some(Self {
                bytes: Vec::new(),
                start,
                end: start,
                more: false,
            });
        }
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = Vec::new();
        file.take((len - start).min(MAX_READ_BYTES))
            .read_to_end(&mut bytes)
            .ok()?;
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        bytes.truncate(complete);
        let end = start + u64::try_from(complete).unwrap_or(0);
        Some(Self {
            more: len - start > MAX_READ_BYTES,
            bytes,
            start,
            end,
        })
    }

    pub fn lines(&self) -> impl Iterator<Item = (u64, &str)> {
        let mut offset = self.start;
        self.bytes
            .split_inclusive(|byte| *byte == b'\n')
            .filter_map(move |line| {
                let at = offset;
                offset += line.len() as u64;
                let text = std::str::from_utf8(line).ok()?;
                Some((at, text.trim_end_matches(['\n', '\r'])))
            })
    }
}

#[cfg(test)]
mod tests;
