#[cfg(any(target_os = "macos", test))]
use std::ffi::OsStr;
#[cfg(any(target_os = "macos", test))]
use std::fs;
use std::path::Path;
#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;
use std::time::Duration;
#[cfg(any(target_os = "macos", test))]
use std::time::{Instant, SystemTime};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NudgeReport {
    pub candidates: usize,
    pub nudged: usize,
    pub changed: usize,
    pub timed_out: bool,
}

pub const DEFAULT_NUDGE_FILES: usize = 16;

#[cfg(any(target_os = "macos", test))]
const MAX_COLLECT_ENTRIES: u64 = 4_096;

#[cfg(target_os = "macos")]
const SETTLE_POLL: Duration = Duration::from_millis(250);

#[must_use]
pub fn nudge_remote_events(
    vault_root: &Path,
    local_host: &str,
    max_files: usize,
    timeout: Duration,
) -> NudgeReport {
    #[cfg(target_os = "macos")]
    {
        if !crate::is_icloud_drive_path(vault_root) {
            return NudgeReport::default();
        }
        let deadline = deadline_after(Instant::now(), timeout);
        let (candidates, collect_timed_out) = {
            let mut history = NUDGE_HISTORY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            collect_until(vault_root, local_host, max_files, deadline, &mut history)
        };
        let mut report = run_nudge(&candidates, deadline, &mut CloudDocs, SETTLE_POLL);
        report.timed_out |= collect_timed_out;
        report
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (vault_root, local_host, max_files, timeout);
        NudgeReport::default()
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) target: PathBuf,
    pub(crate) stub: Option<PathBuf>,
    pub(crate) operator: bool,
    pub(crate) unmaterialized: bool,
    pub(crate) modified: Option<SystemTime>,
}

#[cfg(any(target_os = "macos", test))]
impl Candidate {
    fn tier(&self) -> u8 {
        if self.operator {
            0
        } else if self.unmaterialized {
            1
        } else {
            2
        }
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Default)]
pub(crate) struct NudgeHistory {
    pass: u64,
    last: std::collections::BTreeMap<PathBuf, u64>,
}

#[cfg(any(target_os = "macos", test))]
impl NudgeHistory {
    pub(crate) const fn new() -> Self {
        Self {
            pass: 0,
            last: std::collections::BTreeMap::new(),
        }
    }

    fn last_pass(&self, target: &Path) -> Option<u64> {
        self.last.get(target).copied()
    }

    fn record(&mut self, vault_root: &Path, seen: &[Candidate], selected: &[Candidate]) {
        self.pass += 1;
        let seen: std::collections::HashSet<&Path> =
            seen.iter().map(|c| c.target.as_path()).collect();
        self.last
            .retain(|path, _| !path.starts_with(vault_root) || seen.contains(path.as_path()));
        for candidate in selected {
            self.last.insert(candidate.target.clone(), self.pass);
        }
    }
}

#[cfg(target_os = "macos")]
static NUDGE_HISTORY: std::sync::Mutex<NudgeHistory> = std::sync::Mutex::new(NudgeHistory::new());

#[cfg(any(target_os = "macos", test))]
fn deadline_after(started: Instant, timeout: Duration) -> Instant {
    started + timeout.min(Duration::from_secs(24 * 60 * 60))
}

#[cfg(test)]
pub(crate) fn collect_remote_event_candidates(
    vault_root: &Path,
    local_host: &str,
    max_files: usize,
) -> Vec<Candidate> {
    collect_rotating(vault_root, local_host, max_files, &mut NudgeHistory::new())
}

#[cfg(test)]
pub(crate) fn collect_rotating(
    vault_root: &Path,
    local_host: &str,
    max_files: usize,
    history: &mut NudgeHistory,
) -> Vec<Candidate> {
    let deadline = deadline_after(Instant::now(), Duration::from_secs(60));
    collect_until(vault_root, local_host, max_files, deadline, history).0
}

#[cfg(any(target_os = "macos", test))]
fn collect_until(
    vault_root: &Path,
    local_host: &str,
    max_files: usize,
    deadline: Instant,
    history: &mut NudgeHistory,
) -> (Vec<Candidate>, bool) {
    let mut walk = Walk {
        seen: 0,
        deadline,
        stopped: false,
    };
    let mut found = Vec::new();
    if max_files == 0 {
        return (found, false);
    }
    for project in walk.plain_dirs(&vault_root.join("projects")) {
        for (name, host_dir) in walk.plain_dirs(&project.1) {
            if name == OsStr::new(local_host) || name == OsStr::new(crate::BLOBS_DIR) {
                continue;
            }
            for (file_name, path, meta) in walk.plain_files(&host_dir) {
                if let Some(candidate) = candidate_of(&host_dir, &file_name, path, &meta) {
                    found.push(candidate);
                }
            }
        }
    }
    found.sort_by(|a, b| {
        a.tier()
            .cmp(&b.tier())
            .then_with(|| b.modified.cmp(&a.modified))
            .then_with(|| a.target.cmp(&b.target))
    });
    let mut targets = std::collections::HashSet::new();
    found.retain(|candidate| targets.insert(candidate.target.clone()));
    let selected = select_rotating(&found, max_files, history);
    history.record(vault_root, &found, &selected);
    (selected, walk.stopped)
}

#[cfg(any(target_os = "macos", test))]
fn select_rotating(
    found: &[Candidate],
    max_files: usize,
    history: &NudgeHistory,
) -> Vec<Candidate> {
    let waited = |c: &Candidate| history.last_pass(&c.target);
    let mut ordered: Vec<&Candidate> = found.iter().collect();
    ordered.sort_by(|a, b| {
        a.tier()
            .cmp(&b.tier())
            .then_with(|| waited(a).cmp(&waited(b)))
            .then_with(|| b.modified.cmp(&a.modified))
            .then_with(|| a.target.cmp(&b.target))
    });
    if ordered.len() <= max_files {
        return ordered.into_iter().cloned().collect();
    }
    let fair_slots = (max_files / 4).max(1).min(max_files);
    let mut selected: Vec<Candidate> = ordered[..max_files - fair_slots]
        .iter()
        .map(|c| (*c).clone())
        .collect();
    let mut rest: Vec<&Candidate> = ordered[max_files - fair_slots..].to_vec();
    rest.sort_by(|a, b| {
        waited(a)
            .cmp(&waited(b))
            .then_with(|| a.tier().cmp(&b.tier()))
            .then_with(|| b.modified.cmp(&a.modified))
            .then_with(|| a.target.cmp(&b.target))
    });
    selected.extend(rest.into_iter().take(fair_slots).cloned());
    selected
}

#[cfg(any(target_os = "macos", test))]
fn candidate_of(
    host_dir: &Path,
    file_name: &OsStr,
    path: PathBuf,
    meta: &fs::Metadata,
) -> Option<Candidate> {
    let name = file_name.to_str()?;
    let modified = meta.modified().ok();
    if crate::is_icloud_stub_name(file_name) {
        let logical = name.strip_prefix('.')?.strip_suffix(".icloud")?;
        if !is_event_file_name(logical) {
            return None;
        }
        return Some(Candidate {
            target: host_dir.join(logical),
            stub: Some(path),
            operator: is_operator_stream(logical),
            unmaterialized: true,
            modified,
        });
    }
    if name.starts_with('.') || !is_event_file_name(name) {
        return None;
    }
    Some(Candidate {
        target: path,
        stub: None,
        operator: is_operator_stream(name),
        unmaterialized: crate::is_dataless_metadata(meta),
        modified,
    })
}

#[cfg(any(target_os = "macos", test))]
fn is_event_file_name(name: &str) -> bool {
    name.len() > ".jsonl".len() && name.ends_with(".jsonl")
}

#[cfg(any(target_os = "macos", test))]
fn is_operator_stream(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    match stem.strip_prefix("operator") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('.').is_some_and(|segment| {
            !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit())
        }),
        None => false,
    }
}

#[cfg(any(target_os = "macos", test))]
struct Walk {
    seen: u64,
    deadline: Instant,
    stopped: bool,
}

#[cfg(any(target_os = "macos", test))]
impl Walk {
    fn entries(&mut self, dir: &Path) -> Vec<(std::ffi::OsString, PathBuf, fs::Metadata)> {
        let mut out = Vec::new();
        if self.stopped {
            return out;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return out;
        };
        for entry in entries.flatten() {
            if self.seen >= MAX_COLLECT_ENTRIES || Instant::now() >= self.deadline {
                self.stopped = true;
                break;
            }
            self.seen += 1;
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            out.push((entry.file_name(), path, meta));
        }
        out
    }

    fn plain_dirs(&mut self, dir: &Path) -> Vec<(std::ffi::OsString, PathBuf)> {
        self.entries(dir)
            .into_iter()
            .filter(|(_, _, meta)| meta.is_dir())
            .map(|(name, path, _)| (name, path))
            .collect()
    }

    fn plain_files(&mut self, dir: &Path) -> Vec<(std::ffi::OsString, PathBuf, fs::Metadata)> {
        self.entries(dir)
            .into_iter()
            .filter(|(_, _, meta)| meta.is_file())
            .collect()
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Nudged {
    pub(crate) accepted: bool,
    pub(crate) pending: bool,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) trait Nudger {
    fn nudge(&mut self, candidate: &Candidate) -> Nudged;
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    target: Option<(u64, Option<SystemTime>, bool)>,
    stub_present: bool,
}

#[cfg(any(target_os = "macos", test))]
fn fingerprint(candidate: &Candidate) -> Fingerprint {
    let target = fs::symlink_metadata(&candidate.target)
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|meta| {
            (
                meta.len(),
                meta.modified().ok(),
                crate::is_dataless_metadata(&meta),
            )
        });
    let stub_present = candidate
        .stub
        .as_ref()
        .is_some_and(|stub| fs::symlink_metadata(stub).is_ok());
    Fingerprint {
        target,
        stub_present,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn run_nudge<N: Nudger>(
    candidates: &[Candidate],
    deadline: Instant,
    nudger: &mut N,
    poll: Duration,
) -> NudgeReport {
    let mut report = NudgeReport {
        candidates: candidates.len(),
        ..NudgeReport::default()
    };
    let mut watching: Vec<(&Candidate, Fingerprint)> = Vec::new();
    for candidate in candidates {
        if Instant::now() >= deadline {
            report.timed_out = true;
            return report;
        }
        let before = fingerprint(candidate);
        let outcome = nudger.nudge(candidate);
        if outcome.accepted {
            report.nudged += 1;
        }
        if fingerprint(candidate) != before {
            report.changed += 1;
        } else if outcome.accepted && (outcome.pending || candidate.unmaterialized) {
            watching.push((candidate, before));
        }
    }
    while !watching.is_empty() {
        let now = Instant::now();
        if now >= deadline {
            report.timed_out = true;
            break;
        }
        std::thread::sleep(poll.min(deadline - now));
        watching.retain(|(candidate, before)| {
            let moved = fingerprint(candidate) != *before;
            if moved {
                report.changed += 1;
            }
            !moved
        });
    }
    report
}

#[cfg(target_os = "macos")]
struct CloudDocs;

#[cfg(target_os = "macos")]
impl Nudger for CloudDocs {
    fn nudge(&mut self, candidate: &Candidate) -> Nudged {
        use objc2::rc::autoreleasepool;
        use objc2_foundation::NSFileManager;

        autoreleasepool(|_| {
            let manager = NSFileManager::defaultManager();
            let accepted = start_download(&manager, &candidate.target)
                || candidate
                    .stub
                    .as_deref()
                    .is_some_and(|stub| start_download(&manager, stub));
            let pending = accepted && download_pending(&candidate.target);
            Nudged { accepted, pending }
        })
    }
}

#[cfg(target_os = "macos")]
fn file_url(path: &Path) -> Option<objc2::rc::Retained<objc2_foundation::NSURL>> {
    use objc2_foundation::{NSString, NSURL};
    path.to_str()
        .map(|path| NSURL::fileURLWithPath(&NSString::from_str(path)))
}

#[cfg(target_os = "macos")]
fn start_download(manager: &objc2_foundation::NSFileManager, path: &Path) -> bool {
    file_url(path).is_some_and(|url| {
        manager
            .startDownloadingUbiquitousItemAtURL_error(&url)
            .is_ok()
    })
}

#[cfg(target_os = "macos")]
fn download_pending(path: &Path) -> bool {
    use objc2_foundation::{NSArray, NSNumber, NSString};

    const STATUS: &str = "NSURLUbiquitousItemDownloadingStatusKey";
    const IS_DOWNLOADING: &str = "NSURLUbiquitousItemIsDownloadingKey";
    const CURRENT: &str = "NSURLUbiquitousItemDownloadingStatusCurrent";

    let Some(url) = file_url(path) else {
        return false;
    };
    let status = NSString::from_str(STATUS);
    let downloading = NSString::from_str(IS_DOWNLOADING);
    let keys = NSArray::from_slice(&[&*status, &*downloading]);
    let Ok(values) = url.resourceValuesForKeys_error(&keys) else {
        return false;
    };
    let not_current = values
        .objectForKey(&status)
        .and_then(|value| value.downcast::<NSString>().ok())
        .is_some_and(|value| value.to_string() != CURRENT);
    let running = values
        .objectForKey(&downloading)
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .is_some_and(|number| number.boolValue());
    not_current || running
}

#[cfg(test)]
#[path = "nudge_tests.rs"]
mod tests;
