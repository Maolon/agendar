use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::{ProjectSlug, UtcTime};
use crate::runtime::local_state::{ensure_dir, read_json_value, write_json_atomic};

pub const WAKE_LOG_DIR: &str = "wake-logs";
pub const DECISION_LOG_KEEP: usize = 7;
pub const DECISION_LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
const DECISION_PREFIX: &str = "decisions-";
const DECISION_SUFFIX: &str = ".jsonl";
const MARKS_FILE: &str = "decision-marks.json";
const MARKS_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeDecisionKind {
    WarmFired,
    ColdFired,
    Skipped,
    WaitingChanged,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeDecisionEntry {
    pub ts: String,
    pub project: ProjectSlug,
    pub kind: WakeDecisionKind,
    pub reason: String,
    pub waiting_threads: usize,
    pub waiting_asks: usize,
    pub waiting_requests: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WaitingCounts {
    pub threads: usize,
    pub asks: usize,
    pub requests: usize,
}

impl WaitingCounts {
    pub fn is_empty(&self) -> bool {
        self.threads == 0 && self.asks == 0 && self.requests == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Decision {
    pub kind: WakeDecisionKind,
    pub reason: String,
    pub terminal_id: Option<String>,
    pub profile: Option<String>,
    pub detail: Option<String>,
    pub always: bool,
}

impl Decision {
    pub fn action(kind: WakeDecisionKind, reason: &str) -> Self {
        Self {
            kind,
            reason: reason.to_owned(),
            terminal_id: None,
            profile: None,
            detail: None,
            always: true,
        }
    }

    pub fn hold(reason: &str) -> Self {
        Self {
            always: false,
            ..Self::action(WakeDecisionKind::Skipped, reason)
        }
    }

    pub fn terminal(mut self, terminal: Option<String>) -> Self {
        self.terminal_id = terminal;
        self
    }

    pub fn profile(mut self, profile: Option<String>) -> Self {
        self.profile = profile;
        self
    }

    pub fn detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    threads: usize,
    asks: usize,
    requests: usize,
    kind: WakeDecisionKind,
    reason: String,
}

impl Mark {
    fn of(counts: WaitingCounts, decision: &Decision) -> Self {
        Self {
            threads: counts.threads,
            asks: counts.asks,
            requests: counts.requests,
            kind: decision.kind,
            reason: decision.reason.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Marks {
    #[serde(default)]
    v: u8,
    #[serde(default)]
    projects: BTreeMap<ProjectSlug, Mark>,
}

pub(crate) struct DecisionLog {
    dir: PathBuf,
    now: UtcTime,
    marks: Option<Marks>,
    marks_changed: bool,
    pending: Vec<WakeDecisionEntry>,
}

impl DecisionLog {
    pub fn new(data_root: &Path, now: UtcTime) -> Self {
        Self {
            dir: data_root.join(WAKE_LOG_DIR),
            now,
            marks: None,
            marks_changed: false,
            pending: Vec::new(),
        }
    }

    fn marks(&mut self) -> &mut Marks {
        let dir = &self.dir;
        self.marks.get_or_insert_with(|| {
            read_json_value(&dir.join(MARKS_FILE))
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default()
        })
    }

    fn entry(
        &self,
        project: &ProjectSlug,
        counts: WaitingCounts,
        decision: Decision,
    ) -> WakeDecisionEntry {
        WakeDecisionEntry {
            ts: self.now.canonical(),
            project: project.clone(),
            kind: decision.kind,
            reason: decision.reason,
            waiting_threads: counts.threads,
            waiting_asks: counts.asks,
            waiting_requests: counts.requests,
            terminal_id: decision.terminal_id,
            profile: decision.profile,
            detail: decision.detail,
        }
    }

    pub fn observe(
        &mut self,
        project: &ProjectSlug,
        counts: WaitingCounts,
        decisions: Vec<Decision>,
    ) {
        let before = self.marks().projects.get(project).cloned();
        let mut last = before.clone();
        let mut acted = false;
        let mut hold: Option<Decision> = None;
        for decision in decisions {
            if decision.always {
                acted = true;
                last = Some(Mark::of(counts, &decision));
                let entry = self.entry(project, counts, decision);
                self.pending.push(entry);
            } else {
                hold = Some(decision);
            }
        }
        let state = if counts.is_empty() {
            None
        } else if let Some(hold) = hold {
            Some(hold)
        } else if acted {
            None
        } else {
            Some(Decision {
                always: false,
                ..Decision::action(WakeDecisionKind::WaitingChanged, "waiting")
            })
        };
        match state {
            Some(decision) => {
                let mark = Mark::of(counts, &decision);
                if last.as_ref() != Some(&mark) {
                    let entry = self.entry(project, counts, decision);
                    self.pending.push(entry);
                    last = Some(mark);
                }
            }
            None if counts.is_empty() && !acted && last.is_some() => {
                let decision =
                    Decision::action(WakeDecisionKind::WaitingChanged, "waiting_cleared");
                let entry = self.entry(project, counts, decision);
                self.pending.push(entry);
                last = None;
            }
            None => {}
        }
        if last != before {
            let marks = self.marks();
            match last {
                Some(mark) => marks.projects.insert(project.clone(), mark),
                None => marks.projects.remove(project),
            };
            self.marks_changed = true;
        }
    }

    pub fn flush(mut self) {
        if !self.pending.is_empty() {
            let day = self.now.as_datetime().format("%Y-%m-%d").to_string();
            let _ = append_lines(&self.dir, &day, &self.pending);
        }
        if self.marks_changed {
            let marks = self.marks();
            marks.v = MARKS_VERSION;
            let marks = marks.clone();
            if ensure_dir(&self.dir).is_ok() {
                let _ = write_json_atomic(&self.dir.join(MARKS_FILE), &marks);
            }
        }
    }
}

pub fn decision_log_path(data_root: &Path, day: &str) -> PathBuf {
    data_root
        .join(WAKE_LOG_DIR)
        .join(format!("{DECISION_PREFIX}{day}{DECISION_SUFFIX}"))
}

fn append_lines(dir: &Path, day: &str, entries: &[WakeDecisionEntry]) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    for entry in entries {
        serde_json::to_writer(&mut bytes, entry)?;
        bytes.push(b'\n');
    }
    ensure_dir(dir).map_err(|error| std::io::Error::other(error.message().to_owned()))?;
    let path = dir.join(format!("{DECISION_PREFIX}{day}{DECISION_SUFFIX}"));
    let started = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Ok(());
            }
            if metadata.len().saturating_add(bytes.len() as u64) > DECISION_LOG_MAX_BYTES {
                return Ok(());
            }
            false
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => return Err(error),
    };
    if bytes.len() as u64 > DECISION_LOG_MAX_BYTES {
        return Ok(());
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.write_all(&bytes)?;
    if started {
        prune(dir);
    }
    Ok(())
}

fn decision_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let day = name
                .strip_prefix(DECISION_PREFIX)?
                .strip_suffix(DECISION_SUFFIX)?;
            is_day(day).then(|| (name.clone(), entry.path()))
        })
        .collect();
    files.sort_by(|left, right| right.0.cmp(&left.0));
    files.into_iter().map(|(_, path)| path).collect()
}

fn is_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

fn prune(dir: &Path) {
    for old in decision_files(dir).into_iter().skip(DECISION_LOG_KEEP) {
        let _ = std::fs::remove_file(old);
    }
}

pub fn recent_wake_decisions(
    data_root: &Path,
    project: Option<&ProjectSlug>,
    limit: usize,
) -> Vec<WakeDecisionEntry> {
    let mut found = Vec::new();
    if limit == 0 {
        return found;
    }
    for path in decision_files(&data_root.join(WAKE_LOG_DIR)) {
        let too_large = std::fs::metadata(&path)
            .map_or(true, |metadata| metadata.len() > DECISION_LOG_MAX_BYTES * 2);
        if too_large {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines().rev() {
            let Ok(entry) = serde_json::from_str::<WakeDecisionEntry>(line) else {
                continue;
            };
            if project.is_some_and(|wanted| &entry.project != wanted) {
                continue;
            }
            found.push(entry);
            if found.len() >= limit {
                return found;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> UtcTime {
        UtcTime::parse(text).expect("time")
    }

    fn slug(name: &str) -> ProjectSlug {
        ProjectSlug::parse(name).expect("slug")
    }

    fn counts(threads: usize, asks: usize, requests: usize) -> WaitingCounts {
        WaitingCounts {
            threads,
            asks,
            requests,
        }
    }

    fn tick(
        root: &Path,
        now: &str,
        project: &str,
        waiting: WaitingCounts,
        decisions: Vec<Decision>,
    ) {
        let mut log = DecisionLog::new(root, at(now));
        log.observe(&slug(project), waiting, decisions);
        log.flush();
    }

    fn lines(root: &Path, day: &str) -> Vec<WakeDecisionEntry> {
        std::fs::read_to_string(decision_log_path(root, day))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("entry"))
            .collect()
    }

    #[test]
    fn an_idle_runner_writes_nothing_at_all() {
        let temp = tempfile::tempdir().expect("temp");
        for _ in 0..5 {
            tick(
                temp.path(),
                "2026-11-25T10:00:00.000Z",
                "alpha",
                counts(0, 0, 0),
                Vec::new(),
            );
        }
        assert!(
            !temp.path().join(WAKE_LOG_DIR).exists(),
            "not even the folder"
        );
    }

    #[test]
    fn a_repeated_hold_is_logged_once_and_a_change_or_clearing_again() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path();
        let day = "2026-11-25";
        let now = "2026-11-25T10:00:00.000Z";
        for _ in 0..3 {
            tick(
                root,
                now,
                "alpha",
                counts(1, 0, 0),
                vec![Decision::hold("debounce")],
            );
        }
        assert_eq!(lines(root, day).len(), 1);

        tick(
            root,
            now,
            "alpha",
            counts(2, 0, 0),
            vec![Decision::hold("debounce")],
        );
        for _ in 0..3 {
            tick(
                root,
                now,
                "alpha",
                counts(2, 0, 0),
                vec![
                    Decision::hold("no_live_terminal").detail(Some("cold_not_enabled".to_owned())),
                ],
            );
        }
        for _ in 0..2 {
            tick(root, now, "alpha", counts(2, 1, 0), Vec::new());
        }
        for _ in 0..3 {
            tick(root, now, "alpha", counts(0, 0, 0), Vec::new());
        }
        let logged = lines(root, day);
        let reasons: Vec<(&str, WakeDecisionKind)> = logged
            .iter()
            .map(|entry| (entry.reason.as_str(), entry.kind))
            .collect();
        assert_eq!(
            reasons,
            vec![
                ("debounce", WakeDecisionKind::Skipped),
                ("debounce", WakeDecisionKind::Skipped),
                ("no_live_terminal", WakeDecisionKind::Skipped),
                ("waiting", WakeDecisionKind::WaitingChanged),
                ("waiting_cleared", WakeDecisionKind::WaitingChanged),
            ]
        );
        assert_eq!(logged[1].waiting_threads, 2);
        assert_eq!(logged[2].detail.as_deref(), Some("cold_not_enabled"));
        assert_eq!(logged[3].waiting_asks, 1);
        assert_eq!(logged[4].waiting_threads, 0);

        let size = std::fs::metadata(decision_log_path(root, day))
            .expect("log")
            .len();
        let marks_text =
            std::fs::read_to_string(root.join(WAKE_LOG_DIR).join(MARKS_FILE)).expect("marks");
        for _ in 0..5 {
            tick(root, now, "alpha", counts(0, 0, 0), Vec::new());
        }
        assert_eq!(
            std::fs::metadata(decision_log_path(root, day))
                .expect("log")
                .len(),
            size
        );
        assert_eq!(
            std::fs::read_to_string(root.join(WAKE_LOG_DIR).join(MARKS_FILE)).expect("marks"),
            marks_text
        );
        assert!(!marks_text.contains("alpha"), "an idle project has no mark");
    }

    #[test]
    fn actions_are_always_logged_and_projects_are_tracked_apart() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path();
        let now = "2026-11-25T10:00:00.000Z";
        let fired = || {
            Decision::action(WakeDecisionKind::WarmFired, "warm_herdr_sent")
                .terminal(Some("t9x".to_owned()))
                .profile(Some("warm-herdr".to_owned()))
        };
        tick(root, now, "alpha", counts(1, 0, 0), vec![fired()]);
        tick(root, now, "alpha", counts(1, 0, 0), vec![fired()]);
        tick(
            root,
            now,
            "beta",
            counts(0, 1, 0),
            vec![Decision::hold("cooldown")],
        );
        tick(root, now, "alpha", counts(0, 0, 0), Vec::new());
        tick(
            root,
            now,
            "beta",
            counts(0, 1, 0),
            vec![Decision::hold("cooldown")],
        );
        let logged = lines(root, "2026-11-25");
        let summary: Vec<(&str, &str)> = logged
            .iter()
            .map(|entry| (entry.project.as_str(), entry.reason.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("alpha", "warm_herdr_sent"),
                ("alpha", "warm_herdr_sent"),
                ("beta", "cooldown"),
                ("alpha", "waiting_cleared"),
            ]
        );
        assert_eq!(logged[0].terminal_id.as_deref(), Some("t9x"));
        assert_eq!(logged[0].ts, "2026-11-25T10:00:00.000Z");
        let text = std::fs::read_to_string(decision_log_path(root, "2026-11-25")).expect("log");
        let beta = text.lines().nth(2).expect("beta");
        assert!(
            !beta.contains("terminal_id") && !beta.contains("profile") && !beta.contains("detail")
        );
        assert!(beta.contains("\"kind\":\"skipped\""));
    }

    #[test]
    fn a_new_day_keeps_the_newest_seven_files_and_never_the_childrens_logs() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path();
        let dir = root.join(WAKE_LOG_DIR);
        std::fs::create_dir_all(&dir).expect("dir");
        for day in 1..=9 {
            std::fs::write(dir.join(format!("decisions-2026-11-{day:02}.jsonl")), "").expect("old");
        }
        let child = dir.join("alpha-claude-1764000000000.log");
        std::fs::write(&child, "child output").expect("child");
        let other = dir.join("decisions-notes.jsonl");
        std::fs::write(&other, "").expect("other");

        tick(
            root,
            "2026-11-20T00:00:01.000Z",
            "alpha",
            counts(1, 0, 0),
            vec![Decision::hold("debounce")],
        );
        let mut kept: Vec<String> = decision_files(&dir)
            .iter()
            .map(|path| {
                path.file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        kept.sort();
        assert_eq!(
            kept,
            vec![
                "decisions-2026-11-04.jsonl",
                "decisions-2026-11-05.jsonl",
                "decisions-2026-11-06.jsonl",
                "decisions-2026-11-07.jsonl",
                "decisions-2026-11-08.jsonl",
                "decisions-2026-11-09.jsonl",
                "decisions-2026-11-20.jsonl",
            ]
        );
        assert!(
            child.exists() && other.exists(),
            "only daily decision files are pruned"
        );
    }

    #[test]
    fn a_full_day_stops_growing() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path();
        let path = decision_log_path(root, "2026-11-25");
        std::fs::create_dir_all(path.parent().expect("dir")).expect("dir");
        let filler = vec![b'\n'; usize::try_from(DECISION_LOG_MAX_BYTES).expect("size") - 10];
        std::fs::write(&path, &filler).expect("fill");
        tick(
            root,
            "2026-11-25T10:00:00.000Z",
            "alpha",
            counts(1, 0, 0),
            vec![Decision::hold("debounce")],
        );
        assert_eq!(
            std::fs::metadata(&path).expect("log").len(),
            DECISION_LOG_MAX_BYTES - 10
        );
        let marks =
            std::fs::read_to_string(root.join(WAKE_LOG_DIR).join(MARKS_FILE)).expect("marks");
        assert!(marks.contains("debounce"));
    }

    #[test]
    fn the_reader_returns_the_newest_first_across_days_and_skips_bad_lines() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path();
        tick(
            root,
            "2026-11-24T23:59:00.000Z",
            "alpha",
            counts(1, 0, 0),
            vec![Decision::hold("debounce")],
        );
        tick(
            root,
            "2026-11-24T23:59:30.000Z",
            "beta",
            counts(1, 0, 0),
            vec![Decision::hold("cooldown")],
        );
        tick(
            root,
            "2026-11-25T00:00:10.000Z",
            "alpha",
            counts(1, 0, 0),
            vec![Decision::action(
                WakeDecisionKind::ColdFired,
                "cold_spawned",
            )],
        );
        let today = decision_log_path(root, "2026-11-25");
        let mut text = std::fs::read(&today).expect("today");
        text.extend_from_slice(b"not json\n{\"ts\":\"2026-11-25T00:00:11.000Z\",\"proj");
        std::fs::write(&today, text).expect("torn");

        let all = recent_wake_decisions(root, None, 10);
        let order: Vec<&str> = all.iter().map(|entry| entry.reason.as_str()).collect();
        assert_eq!(order, vec!["cold_spawned", "cooldown", "debounce"]);
        let alpha = recent_wake_decisions(root, Some(&slug("alpha")), 10);
        assert_eq!(alpha.len(), 2);
        assert_eq!(alpha[0].ts, "2026-11-25T00:00:10.000Z", "newest first");
        assert_eq!(
            recent_wake_decisions(root, Some(&slug("alpha")), 1).len(),
            1
        );
        assert!(recent_wake_decisions(root, None, 0).is_empty());
        assert!(recent_wake_decisions(&root.join("nowhere"), None, 5).is_empty());
    }
}
