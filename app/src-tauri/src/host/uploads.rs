use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use agendar_core::runtime::Changes;
use serde_json::{Value, json};

use super::Host;
use crate::uploads::{
    Disk, OwnFile, OwnFiles, SAFETY_LISTING, Tracker, UploadReader, concern, platform_reader,
};

#[derive(Default)]
struct Hints {
    paths: BTreeSet<PathBuf>,
    refresh: bool,
    own_write: bool,
    wake: bool,
}

#[derive(Default)]
struct State {
    root: Option<PathBuf>,
    tracker: Tracker,
    listed: Option<Instant>,
}

pub(super) struct Uploads {
    reader: Mutex<Arc<dyn UploadReader>>,
    files: Mutex<Arc<dyn OwnFiles>>,
    state: Mutex<State>,
    hints: Mutex<Hints>,
    wake: Condvar,
}

impl Uploads {
    pub(super) fn new() -> Self {
        Self {
            reader: Mutex::new(platform_reader()),
            files: Mutex::new(Arc::new(Disk)),
            state: Mutex::new(State::default()),
            hints: Mutex::new(Hints {
                wake: true,
                ..Hints::default()
            }),
            wake: Condvar::new(),
        }
    }

    fn reader(&self) -> Arc<dyn UploadReader> {
        Arc::clone(
            &self
                .reader
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
        )
    }

    fn files(&self) -> Arc<dyn OwnFiles> {
        Arc::clone(
            &self
                .files
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
        )
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn hints(&self) -> MutexGuard<'_, Hints> {
        self.hints
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

enum Look {
    All(Vec<OwnFile>),
    Named(Vec<OwnFile>, Vec<PathBuf>),
}

impl Host {
    #[doc(hidden)]
    pub fn set_upload_reader(&self, reader: Arc<dyn UploadReader>) {
        *self
            .uploads
            .reader
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = reader;
    }

    #[doc(hidden)]
    pub fn set_upload_files(&self, files: Arc<dyn OwnFiles>) {
        *self
            .uploads
            .files
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = files;
    }

    pub fn uploads_supported(&self) -> bool {
        self.uploads.reader().supported()
    }

    pub(super) fn uploads_committed(&self) {
        if !self.uploads_supported() {
            return;
        }
        let mut hints = self.uploads.hints();
        hints.own_write = true;
        hints.wake = true;
        self.uploads.wake.notify_all();
    }

    pub(super) fn uploads_signal(&self, changes: Option<&Changes>) {
        if !self.uploads_supported() {
            return;
        }
        let mut hints = self.uploads.hints();
        hints.refresh = true;
        if let Some(changes) = changes {
            hints.paths.extend(changes.paths.iter().cloned());
        }
        hints.wake = true;
        self.uploads.wake.notify_all();
    }

    pub fn wait_for_uploads(&self, timeout: Duration) {
        let now = Instant::now();
        let (due, remark) = {
            let state = self.uploads.state();
            (
                state.tracker.next_due(),
                state.tracker.next_remark(self.clock.now()),
            )
        };
        let wait = due
            .map(|due| due.saturating_duration_since(now))
            .into_iter()
            .chain(remark)
            .fold(timeout, Duration::min);
        let hints = self.uploads.hints();
        let _unused = self
            .uploads
            .wake
            .wait_timeout_while(hints, wait, |hints| !hints.wake && !self.is_shutdown());
    }

    pub fn uploads_tick(&self) {
        self.uploads_tick_at(Instant::now());
    }

    #[doc(hidden)]
    pub fn uploads_tick_at(&self, now: Instant) {
        let reader = self.uploads.reader();
        if !reader.supported() || self.is_shutdown() {
            return;
        }
        let hints = std::mem::take(&mut *self.uploads.hints());
        let vault = {
            let inner = self.lock();
            inner
                .service
                .as_ref()
                .map(|service| (service.vault().root().to_path_buf(), service.host().clone()))
        };
        let wall = self.clock.now();
        let Some((root, host)) = vault else {
            *self.uploads.state() = State::default();
            return;
        };
        let list_all = {
            let mut state = self.uploads.state();
            if state.root.as_ref() != Some(&root) {
                *state = State {
                    root: Some(root.clone()),
                    ..State::default()
                };
            }
            let stale = state
                .listed
                .is_none_or(|listed| now.saturating_duration_since(listed) >= SAFETY_LISTING);
            let all = state.listed.is_none() || hints.own_write || (hints.refresh && stale);
            if all {
                state.listed = Some(now);
            }
            all
        };
        let files = self.uploads.files();
        let look = if list_all {
            Some(Look::All(files.all(&root, &host, wall)))
        } else {
            let concern = concern(&root, &host, &hints.paths);
            (!concern.is_empty()).then(|| {
                let mut seen: Vec<_> = concern
                    .projects
                    .iter()
                    .flat_map(|project| files.project(&root, project, &host, wall))
                    .collect();
                let mut gone = Vec::new();
                for path in concern.files {
                    match files.one(&path, wall) {
                        Some(file) => seen.push(file),
                        None => gone.push(path),
                    }
                }
                Look::Named(seen, gone)
            })
        };
        let due = {
            let mut state = self.uploads.state();
            if state.root.as_ref() != Some(&root) {
                return;
            }
            match look {
                Some(Look::All(files)) => state.tracker.changed(files, now, wall),
                Some(Look::Named(files, gone)) => state.tracker.touched(files, &gone, now),
                None => {}
            }
            state.tracker.take_due(now)
        };
        let read: Vec<_> = due
            .into_iter()
            .map(|path| {
                let flag = reader.read(&path);
                (path, flag)
            })
            .collect();
        let view = {
            let mut state = self.uploads.state();
            if state.root.as_ref() != Some(&root) {
                return;
            }
            let moved = if read.is_empty() {
                state.tracker.remark(wall)
            } else {
                state.tracker.apply(&read, now, wall)
            };
            if !moved {
                return;
            }
            state.tracker.mark().view()
        };
        self.ui
            .emit_upload(&json!({"v": 1, "upload": view.unwrap_or(Value::Null)}));
    }

    pub(super) fn upload_view(&self) -> Option<Value> {
        self.uploads.state().tracker.mark().view()
    }
}
