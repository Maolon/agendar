use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use agendar_core::model::{HostId, UtcTime};
use serde_json::{Value, json};

#[cfg(target_os = "macos")]
mod icloud;

pub const FIRST_DELAY: Duration = Duration::from_secs(2);
pub const MAX_DELAY: Duration = Duration::from_secs(30);
pub const GIVE_UP: Duration = Duration::from_secs(600);
pub const STUCK_RECHECK: Duration = Duration::from_secs(300);
pub const QUIET_S: i64 = 15;
pub const LATE_AFTER_S: i64 = 120;
pub const LATE_FIRST_S: i64 = 600;
pub const SEED_WINDOW_S: i64 = 600;
pub const SAFETY_LISTING: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadFlag {
    Uploaded,
    Waiting,
    Unknown,
}

pub trait UploadReader: Send + Sync {
    fn supported(&self) -> bool;
    fn read(&self, file: &Path) -> UploadFlag;
}

pub fn platform_reader() -> std::sync::Arc<dyn UploadReader> {
    #[cfg(target_os = "macos")]
    {
        std::sync::Arc::new(icloud::ICloudReader)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::sync::Arc::new(NoReader)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoReader;

impl UploadReader for NoReader {
    fn supported(&self) -> bool {
        false
    }

    fn read(&self, _file: &Path) -> UploadFlag {
        UploadFlag::Unknown
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnFile {
    pub path: PathBuf,
    pub len: u64,
    pub modified: SystemTime,
    pub written: UtcTime,
}

pub trait OwnFiles: Send + Sync {
    fn all(&self, root: &Path, host: &HostId, wall: UtcTime) -> Vec<OwnFile>;
    fn project(&self, root: &Path, project: &str, host: &HostId, wall: UtcTime) -> Vec<OwnFile>;
    fn one(&self, file: &Path, wall: UtcTime) -> Option<OwnFile>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Disk;

impl OwnFiles for Disk {
    fn all(&self, root: &Path, host: &HostId, wall: UtcTime) -> Vec<OwnFile> {
        let mut files = Vec::new();
        let Ok(projects) = std::fs::read_dir(root.join("projects")) else {
            return files;
        };
        for project in projects.flatten() {
            list_folder(&project.path().join(host.as_str()), wall, &mut files);
        }
        files
    }

    fn project(&self, root: &Path, project: &str, host: &HostId, wall: UtcTime) -> Vec<OwnFile> {
        let mut files = Vec::new();
        let folder = root.join("projects").join(project).join(host.as_str());
        list_folder(&folder, wall, &mut files);
        files
    }

    fn one(&self, file: &Path, wall: UtcTime) -> Option<OwnFile> {
        stat(file.to_path_buf(), wall, SystemTime::now())
    }
}

const BLOBS: &str = "blobs";

fn is_writer_name(name: &str) -> bool {
    Path::new(name).extension().and_then(|value| value.to_str()) == Some("jsonl")
}

fn is_blob_name(name: &str) -> bool {
    !name.starts_with('.')
}

fn list_folder(folder: &Path, wall: UtcTime, files: &mut Vec<OwnFile>) {
    let now = SystemTime::now();
    let mut list = |folder: &Path, wanted: fn(&str) -> bool| {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_str().is_some_and(wanted) {
                files.extend(stat(entry.path(), wall, now));
            }
        }
    };
    list(folder, is_writer_name);
    list(&folder.join(BLOBS), is_blob_name);
}

fn stat(path: PathBuf, wall: UtcTime, now: SystemTime) -> Option<OwnFile> {
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let modified = metadata.modified().ok()?;
    let age = now
        .duration_since(modified)
        .map_or(0, |age| i64::try_from(age.as_millis()).unwrap_or(i64::MAX));
    Some(OwnFile {
        path,
        len: metadata.len(),
        modified,
        written: wall.add_millis(age.saturating_neg()),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Concern {
    pub files: BTreeSet<PathBuf>,
    pub projects: BTreeSet<String>,
    pub unclear: bool,
}

impl Concern {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.projects.is_empty()
    }
}

pub fn concern<'a>(
    root: &Path,
    host: &HostId,
    paths: impl IntoIterator<Item = &'a PathBuf>,
) -> Concern {
    let mut concern = Concern::default();
    for path in paths {
        let Ok(relative) = path.strip_prefix(root) else {
            concern.unclear = true;
            continue;
        };
        let Some(parts) = relative
            .components()
            .map(|part| part.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let ["projects", project, owner, rest @ ..] = parts.as_slice() else {
            continue;
        };
        if *owner != host.as_str() {
            continue;
        }
        match rest {
            [] | [BLOBS] => {
                concern.projects.insert((*project).to_owned());
            }
            [name] if is_writer_name(name) => {
                concern.files.insert(path.clone());
            }
            [BLOBS, name] if is_blob_name(name) => {
                concern.files.insert(path.clone());
            }
            _ => {}
        }
    }
    concern
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UploadMark {
    #[default]
    Clear,
    Waiting {
        since: UtcTime,
    },
    Late {
        since: UtcTime,
    },
}

impl UploadMark {
    pub fn view(&self) -> Option<Value> {
        match self {
            Self::Clear => None,
            Self::Waiting { since } => Some(json!({"state": "waiting", "since": since})),
            Self::Late { since } => Some(json!({"state": "late", "since": since})),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    first: UtcTime,
    written: UtcTime,
    noticed: Instant,
    waiting: bool,
}

#[derive(Debug, Default)]
pub struct Tracker {
    known: Option<BTreeMap<PathBuf, (u64, SystemTime)>>,
    pending: BTreeMap<PathBuf, Pending>,
    delay: Duration,
    next: Option<Instant>,
    give_up: Option<Instant>,
    last_read: Option<Instant>,
    stuck: bool,
    mark: UploadMark,
}

impl Tracker {
    pub fn mark(&self) -> &UploadMark {
        &self.mark
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.next
    }

    pub fn changed(&mut self, files: Vec<OwnFile>, now: Instant, wall: UtcTime) {
        let first = self.known.is_none();
        let known = self.known.take().unwrap_or_default();
        let mut seen = BTreeMap::new();
        let mut fresh = false;
        for file in files {
            let stamp = (file.len, file.modified);
            let recent =
                wall.millis().saturating_sub(file.written.millis()) <= SEED_WINDOW_S * 1000;
            if known.get(&file.path) != Some(&stamp) && (!first || recent) {
                self.wait_for(&file, now);
                fresh = true;
            }
            seen.insert(file.path, stamp);
        }
        self.pending.retain(|path, _| seen.contains_key(path));
        self.known = Some(seen);
        if fresh {
            self.schedule(now);
        }
    }

    pub fn touched(&mut self, files: Vec<OwnFile>, gone: &[PathBuf], now: Instant) {
        let mut fresh = false;
        for file in files {
            let stamp = (file.len, file.modified);
            let known = self.known.get_or_insert_with(BTreeMap::new);
            if known.get(&file.path) != Some(&stamp) {
                known.insert(file.path.clone(), stamp);
                self.wait_for(&file, now);
                fresh = true;
            }
        }
        for path in gone {
            if let Some(known) = self.known.as_mut() {
                known.remove(path);
            }
            self.pending.remove(path);
        }
        if fresh {
            self.schedule(now);
        }
    }

    fn wait_for(&mut self, file: &OwnFile, now: Instant) {
        let old = self.pending.get(&file.path);
        let waiting = old.is_some_and(|old| old.waiting);
        let first = old.map_or(file.written, |old| old.first);
        self.pending.insert(
            file.path.clone(),
            Pending {
                first,
                written: file.written,
                noticed: now,
                waiting,
            },
        );
    }

    fn schedule(&mut self, now: Instant) {
        self.give_up = Some(now + GIVE_UP);
        if self.next.is_some() && !self.stuck {
            return;
        }
        self.stuck = false;
        self.delay = FIRST_DELAY;
        self.next = Some(
            self.last_read
                .map_or(now, |last| (last + FIRST_DELAY).max(now)),
        );
    }

    pub fn take_due(&mut self, now: Instant) -> Vec<PathBuf> {
        if self.pending.is_empty() {
            self.next = None;
            self.give_up = None;
            self.stuck = false;
        }
        if self.next.is_none_or(|next| next > now) {
            return Vec::new();
        }
        self.pending.keys().cloned().collect()
    }

    pub fn apply(&mut self, read: &[(PathBuf, UploadFlag)], now: Instant, wall: UtcTime) -> bool {
        self.last_read = Some(now);
        for (path, flag) in read {
            let Some(entry) = self.pending.get_mut(path) else {
                continue;
            };
            match flag {
                UploadFlag::Waiting => entry.waiting = true,
                UploadFlag::Unknown => {
                    self.pending.remove(path);
                }
                UploadFlag::Uploaded => {
                    if now.saturating_duration_since(entry.noticed) >= FIRST_DELAY {
                        self.pending.remove(path);
                    }
                }
            }
        }
        if self.pending.is_empty() {
            self.next = None;
            self.give_up = None;
            self.stuck = false;
        } else if self.stuck || self.give_up.is_some_and(|limit| now >= limit) {
            self.stuck = true;
            self.next = Some(now + STUCK_RECHECK);
        } else {
            self.next = Some(now + self.delay);
            self.delay = (self.delay * 2).min(MAX_DELAY);
        }
        self.remark(wall)
    }

    pub fn remark(&mut self, wall: UtcTime) -> bool {
        let age = |time: UtcTime| wall.millis().saturating_sub(time.millis());
        let waiting = || self.pending.values().filter(|entry| entry.waiting);
        let mark = match waiting().map(|entry| entry.first).min() {
            None => UploadMark::Clear,
            Some(since) => {
                let late = self.stuck
                    || age(since) >= LATE_FIRST_S * 1000
                    || waiting().any(|entry| age(entry.written) >= LATE_AFTER_S * 1000);
                if late {
                    UploadMark::Late { since }
                } else if age(since) >= QUIET_S * 1000 {
                    UploadMark::Waiting { since }
                } else {
                    UploadMark::Clear
                }
            }
        };
        let moved = mark != self.mark;
        self.mark = mark;
        moved
    }

    pub fn next_remark(&self, wall: UtcTime) -> Option<Duration> {
        self.pending
            .values()
            .filter(|entry| entry.waiting)
            .flat_map(|entry| {
                [
                    entry.first.add_seconds(QUIET_S),
                    entry.written.add_seconds(LATE_AFTER_S),
                    entry.first.add_seconds(LATE_FIRST_S),
                ]
            })
            .filter_map(|at| u64::try_from(at.millis().saturating_sub(wall.millis())).ok())
            .filter(|millis| *millis > 0)
            .min()
            .map(Duration::from_millis)
    }
}

#[cfg(test)]
mod tests;
