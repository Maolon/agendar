use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::index::ingest::{DecodedLine, read_consumed};
use crate::model::Sha256;

pub const READ_BUDGET: Duration = Duration::from_millis(250);

pub const SF_DATALESS: u32 = 0x4000_0000;
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaceholderBits {
    pub st_flags: u32,
    pub file_attributes: u32,
}

pub fn content_not_local(bits: PlaceholderBits) -> bool {
    bits.st_flags & SF_DATALESS != 0
        || bits.file_attributes
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
}

pub fn placeholder_bits(metadata: &std::fs::Metadata) -> PlaceholderBits {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as _;
        PlaceholderBits {
            st_flags: metadata.st_flags(),
            file_attributes: 0,
        }
    }
    #[cfg(target_os = "ios")]
    {
        use std::os::ios::fs::MetadataExt as _;
        PlaceholderBits {
            st_flags: metadata.st_flags(),
            file_attributes: 0,
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        PlaceholderBits {
            st_flags: 0,
            file_attributes: metadata.file_attributes(),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
    {
        let _ = metadata;
        PlaceholderBits::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRequest {
    pub start_offset: u64,
    pub expected_prefix: Option<Sha256>,
}

#[derive(Debug, Clone)]
pub struct SourceRead {
    pub start_offset: u64,
    pub rewritten: bool,
    pub lines: Vec<DecodedLine>,
    pub next_offset: u64,
    pub prefix_sha256: Sha256,
    pub observed_size: u64,
    pub trailing_partial: bool,
}

pub fn read_source(path: &Path, request: &ReadRequest) -> Result<SourceRead> {
    if request.start_offset > 0 {
        match read_from(path, request.start_offset) {
            Ok((read, prefix_at_start)) => {
                let intact = match &request.expected_prefix {
                    Some(expected) => prefix_at_start.as_ref() == Some(expected),
                    None => true,
                };
                if intact {
                    return Ok(read);
                }
            }
            Err(error) if error.detail() == Some("source_shrunk") => {}
            Err(error) => return Err(error),
        }
        let (mut read, _) = read_from(path, 0)?;
        read.rewritten = true;
        return Ok(read);
    }
    read_from(path, 0).map(|(read, _)| read)
}

fn read_from(path: &Path, start_offset: u64) -> Result<(SourceRead, Option<Sha256>)> {
    let mut offset = start_offset;
    let mut lines = Vec::new();
    let mut first_prefix: Option<Option<Sha256>> = None;
    loop {
        let snapshot = read_consumed(path, offset)?;
        if first_prefix.is_none() {
            first_prefix = Some(snapshot.prefix_at_start.clone());
        }
        lines.extend(snapshot.lines);
        let previous = offset;
        offset = snapshot.next_offset;
        if snapshot.trailing_partial || offset >= snapshot.observed_size || offset == previous {
            return Ok((
                SourceRead {
                    start_offset,
                    rewritten: false,
                    lines,
                    next_offset: offset,
                    prefix_sha256: snapshot.prefix_sha256,
                    observed_size: snapshot.observed_size,
                    trailing_partial: snapshot.trailing_partial,
                },
                first_prefix.flatten(),
            ));
        }
    }
}

pub type SourceReader = dyn Fn(&Path, &ReadRequest) -> Result<SourceRead> + Send + Sync;

#[derive(Debug, Clone)]
pub enum ReadOutcome {
    Ready(Box<SourceRead>),
    Waiting,
    Failed(AgendarError),
}

pub const RACY_WINDOW: Duration = Duration::from_secs(2);

pub const MAX_VERIFIED: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified: Option<SystemTime>,
    #[cfg(unix)]
    pub ino: u64,
    #[cfg(unix)]
    pub ctime_sec: i64,
    #[cfg(unix)]
    pub ctime_nsec: i64,
}

impl FileStamp {
    pub fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(unix)]
            ctime_sec: metadata.ctime(),
            #[cfg(unix)]
            ctime_nsec: metadata.ctime_nsec(),
        }
    }

    pub(crate) fn settled(&self, now: SystemTime) -> bool {
        self.modified.is_some_and(|modified| {
            now.duration_since(modified)
                .is_ok_and(|age| age >= RACY_WINDOW)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probe {
    pub signature: Option<(u64, Option<SystemTime>)>,
    pub stamp: Option<FileStamp>,
    pub placeholder: bool,
    pub trust_unchanged: bool,
}

impl Probe {
    pub fn of(metadata: &std::fs::Metadata) -> Self {
        Self {
            signature: Some((metadata.len(), metadata.modified().ok())),
            stamp: Some(FileStamp::of(metadata)),
            placeholder: content_not_local(placeholder_bits(metadata)),
            trust_unchanged: false,
        }
    }

    #[must_use]
    pub fn trusting_unchanged(mut self, trust: bool) -> Self {
        self.trust_unchanged = trust;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VerifiedEntry {
    stamp: FileStamp,
    offset: u64,
    prefix_sha256: Sha256,
}

struct Slot {
    request: ReadRequest,
    signature: Option<(u64, Option<SystemTime>)>,
    stamp: Option<FileStamp>,
    state: Mutex<SlotState>,
    done: Condvar,
}

#[derive(Default)]
struct SlotState {
    result: Option<Result<SourceRead>>,
    overdue: bool,
}

type Finished = (Result<SourceRead>, Option<FileStamp>);

enum Begin {
    Done(Finished),
    Waiting,
    Pending(Arc<Slot>),
}

pub struct SourceReads {
    reader: Arc<SourceReader>,
    budget: Duration,
    slots: Mutex<HashMap<PathBuf, Arc<Slot>>>,
    cache_unchanged: bool,
    verified_cap: usize,
    verified: Mutex<HashMap<PathBuf, VerifiedEntry>>,
}

impl std::fmt::Debug for SourceReads {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SourceReads")
            .field("budget", &self.budget)
            .field("in_flight", &self.in_flight())
            .field("cache_unchanged", &self.cache_unchanged)
            .field("verified", &self.verified_len())
            .finish()
    }
}

impl SourceReads {
    pub fn new(budget: Duration, reader: Arc<SourceReader>) -> Self {
        Self {
            reader,
            budget,
            slots: Mutex::new(HashMap::new()),
            cache_unchanged: false,
            verified_cap: MAX_VERIFIED,
            verified: Mutex::new(HashMap::new()),
        }
    }

    pub fn new_with_unchanged_cache(budget: Duration, reader: Arc<SourceReader>) -> Self {
        Self {
            cache_unchanged: true,
            ..Self::new(budget, reader)
        }
    }

    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<SourceReads>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(|| {
            Arc::new(SourceReads::new_with_unchanged_cache(
                READ_BUDGET,
                Arc::new(read_source),
            ))
        }))
    }

    pub fn budget(&self) -> Duration {
        self.budget
    }

    pub fn in_flight(&self) -> usize {
        self.slots()
            .values()
            .filter(|slot| slot_state(slot).result.is_none())
            .count()
    }

    pub fn verified_len(&self) -> usize {
        self.verified().len()
    }

    pub fn read_all(&self, requests: &[(PathBuf, ReadRequest, Probe)]) -> Vec<ReadOutcome> {
        let mut outcomes: Vec<Option<ReadOutcome>> = vec![None; requests.len()];
        let mut shared_deadline: Option<Instant> = None;
        let mut deferred: Vec<(usize, Begin)> = Vec::new();
        let now = SystemTime::now();
        for (position, (path, request, probe)) in requests.iter().enumerate() {
            if let Some(read) = self.verified_unchanged(path, request, *probe, now) {
                outcomes[position] = Some(ReadOutcome::Ready(Box::new(read)));
                continue;
            }
            if shared_deadline.is_some() {
                deferred.push((position, self.begin(path, request, *probe)));
                continue;
            }
            let started = self.begin(path, request, *probe);
            let deadline = Instant::now() + self.budget;
            let result = self.finish(path, request, *probe, started, deadline);
            if result.is_none() {
                shared_deadline = Some(Instant::now() + self.budget);
            }
            self.remember(path, *probe, result.as_ref());
            outcomes[position] = Some(outcome(result));
        }
        if let Some(deadline) = shared_deadline {
            for (position, started) in deferred {
                let (path, request, probe) = &requests[position];
                let result = self.finish(path, request, *probe, started, deadline);
                self.remember(path, *probe, result.as_ref());
                outcomes[position] = Some(outcome(result));
            }
        }
        outcomes
            .into_iter()
            .map(|outcome| outcome.unwrap_or(ReadOutcome::Waiting))
            .collect()
    }

    fn verified_unchanged(
        &self,
        path: &Path,
        request: &ReadRequest,
        probe: Probe,
        now: SystemTime,
    ) -> Option<SourceRead> {
        if !self.cache_unchanged || !probe.trust_unchanged || probe.placeholder {
            return None;
        }
        let stamp = probe.stamp?;
        let expected = request.expected_prefix.as_ref()?;
        if request.start_offset == 0 || request.start_offset != stamp.len || !stamp.settled(now) {
            return None;
        }
        let verified = self.verified();
        let entry = verified.get(path)?;
        if entry.stamp != stamp
            || entry.offset != request.start_offset
            || entry.prefix_sha256 != *expected
        {
            return None;
        }
        Some(SourceRead {
            start_offset: request.start_offset,
            rewritten: false,
            lines: Vec::new(),
            next_offset: request.start_offset,
            prefix_sha256: expected.clone(),
            observed_size: stamp.len,
            trailing_partial: false,
        })
    }

    fn remember(&self, path: &Path, probe: Probe, result: Option<&Finished>) {
        if !self.cache_unchanged {
            return;
        }
        let entry = match (result, probe.stamp) {
            (Some((Ok(read), read_stamp)), Some(stamp))
                if !probe.placeholder
                    && *read_stamp == Some(stamp)
                    && !read.rewritten
                    && !read.trailing_partial
                    && read.observed_size > 0
                    && read.next_offset == read.observed_size
                    && stamp.len == read.observed_size =>
            {
                Some(VerifiedEntry {
                    stamp,
                    offset: read.next_offset,
                    prefix_sha256: read.prefix_sha256.clone(),
                })
            }
            _ => None,
        };
        let mut verified = self.verified();
        match entry {
            Some(entry) => {
                if !verified.contains_key(path) && verified.len() >= self.verified_cap {
                    verified.clear();
                }
                verified.insert(path.to_path_buf(), entry);
            }
            None => {
                verified.remove(path);
            }
        }
    }

    fn verified(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, VerifiedEntry>> {
        self.verified
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn finish(
        &self,
        path: &Path,
        request: &ReadRequest,
        probe: Probe,
        mut started: Begin,
        deadline: Instant,
    ) -> Option<Finished> {
        loop {
            match started {
                Begin::Done(finished) => return Some(finished),
                Begin::Waiting => return None,
                Begin::Pending(slot) => {
                    let result = self.wait(path, &slot, deadline)?;
                    if slot.request == *request {
                        return Some((result, slot.stamp));
                    }
                    started = self.begin(path, request, probe);
                }
            }
        }
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Arc<Slot>>> {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn begin(&self, path: &Path, request: &ReadRequest, probe: Probe) -> Begin {
        let mut slots = self.slots();
        if let Some(slot) = slots.get(path).cloned() {
            let state = slot_state(&slot);
            match &state.result {
                Some(result) => {
                    let usable = slot.request == *request
                        && probe.signature.is_some()
                        && slot.signature == probe.signature;
                    let result = result.clone();
                    drop(state);
                    slots.remove(path);
                    if usable {
                        return Begin::Done((result, slot.stamp));
                    }
                }
                None if state.overdue => return Begin::Waiting,
                None => {
                    drop(state);
                    return Begin::Pending(slot);
                }
            }
        }
        let slot = Arc::new(Slot {
            request: request.clone(),
            signature: probe.signature,
            stamp: probe.stamp,
            state: Mutex::new(SlotState {
                result: None,
                overdue: probe.placeholder,
            }),
            done: Condvar::new(),
        });
        let worker = Arc::clone(&slot);
        let reader = Arc::clone(&self.reader);
        let owned = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("agendar-source-read".to_owned())
            .spawn(move || {
                let result = reader(&owned, &worker.request);
                let mut state = slot_state(&worker);
                state.result = Some(result);
                drop(state);
                worker.done.notify_all();
            });
        if let Err(error) = spawned {
            return Begin::Done((Err(error.into()), None));
        }
        slots.insert(path.to_path_buf(), Arc::clone(&slot));
        drop(slots);
        if probe.placeholder {
            return Begin::Waiting;
        }
        Begin::Pending(slot)
    }

    fn wait(&self, path: &Path, slot: &Arc<Slot>, deadline: Instant) -> Option<Result<SourceRead>> {
        let mut state = slot_state(slot);
        loop {
            if let Some(result) = &state.result {
                let result = result.clone();
                drop(state);
                let mut slots = self.slots();
                if slots
                    .get(path)
                    .is_some_and(|current| Arc::ptr_eq(current, slot))
                {
                    slots.remove(path);
                }
                return Some(result);
            }
            let now = Instant::now();
            if now >= deadline {
                state.overdue = true;
                return None;
            }
            state = slot
                .done
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }
}

fn slot_state(slot: &Slot) -> std::sync::MutexGuard<'_, SlotState> {
    slot.state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn outcome(result: Option<Finished>) -> ReadOutcome {
    match result.map(|(result, _)| result) {
        Some(Ok(read)) => ReadOutcome::Ready(Box::new(read)),
        Some(Err(error)) => ReadOutcome::Failed(error),
        None => ReadOutcome::Waiting,
    }
}

pub fn waiting_error(path: &str) -> AgendarError {
    AgendarError::new(
        ErrorCode::Io,
        format!("The sync app has not downloaded {path} yet."),
    )
    .with_detail("source_waiting")
    .with_retryable(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LEN: u64 = 120;

    fn digest(tag: &str) -> Sha256 {
        Sha256::from_bytes(tag.as_bytes())
    }

    fn stamp(len: u64, age: Duration) -> FileStamp {
        FileStamp {
            len,
            modified: Some(SystemTime::now() - age),
            #[cfg(unix)]
            ino: 7,
            #[cfg(unix)]
            ctime_sec: 1_700_000_000,
            #[cfg(unix)]
            ctime_nsec: 5,
        }
    }

    fn probe(stamp: FileStamp) -> Probe {
        Probe {
            signature: Some((stamp.len, stamp.modified)),
            stamp: Some(stamp),
            placeholder: false,
            trust_unchanged: true,
        }
    }

    fn at_end(prefix: &Sha256) -> ReadRequest {
        ReadRequest {
            start_offset: LEN,
            expected_prefix: Some(prefix.clone()),
        }
    }

    #[derive(Clone)]
    enum Answer {
        Clean,
        Partial,
        Rewritten,
        Fail,
    }

    struct Counted {
        calls: Arc<AtomicUsize>,
        answer: Arc<Mutex<Answer>>,
        reads: SourceReads,
    }

    impl Counted {
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn answer(&self, answer: Answer) {
            *self.answer.lock().unwrap() = answer;
        }

        fn read(&self, path: &str, request: &ReadRequest, probe: Probe) -> ReadOutcome {
            let mut outcomes =
                self.reads
                    .read_all(&[(PathBuf::from(path), request.clone(), probe)]);
            outcomes.pop().expect("one outcome")
        }
    }

    fn counted(cache: bool) -> Counted {
        let calls = Arc::new(AtomicUsize::new(0));
        let answer = Arc::new(Mutex::new(Answer::Clean));
        let (seen, chosen) = (Arc::clone(&calls), Arc::clone(&answer));
        let reader: Arc<SourceReader> = Arc::new(move |_path: &Path, request: &ReadRequest| {
            seen.fetch_add(1, Ordering::SeqCst);
            let answer = chosen.lock().unwrap().clone();
            if matches!(answer, Answer::Fail) {
                return Err(AgendarError::new(ErrorCode::Io, "read failed"));
            }
            Ok(SourceRead {
                start_offset: request.start_offset,
                rewritten: matches!(answer, Answer::Rewritten),
                lines: Vec::new(),
                next_offset: if matches!(answer, Answer::Partial) {
                    LEN - 10
                } else {
                    LEN
                },
                prefix_sha256: digest("v1"),
                observed_size: LEN,
                trailing_partial: matches!(answer, Answer::Partial),
            })
        });
        let reads = if cache {
            SourceReads::new_with_unchanged_cache(Duration::from_secs(5), reader)
        } else {
            SourceReads::new(Duration::from_secs(5), reader)
        };
        Counted {
            calls,
            answer,
            reads,
        }
    }

    fn ready(outcome: ReadOutcome) -> SourceRead {
        match outcome {
            ReadOutcome::Ready(read) => *read,
            other => panic!("expected a ready read, got {other:?}"),
        }
    }

    #[test]
    fn a_verified_unchanged_file_is_answered_without_reading_it() {
        let counted = counted(true);
        let settled = stamp(LEN, Duration::from_secs(60));
        let prefix = digest("v1");
        let first = ready(counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled)));
        assert_eq!(counted.calls(), 1);
        assert_eq!(counted.reads.verified_len(), 1);

        let second = ready(counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled)));
        assert_eq!(counted.calls(), 1, "the second request skips the reader");
        assert_eq!(counted.reads.in_flight(), 0);
        assert_eq!(second.start_offset, first.start_offset);
        assert_eq!(second.next_offset, first.next_offset);
        assert_eq!(second.prefix_sha256, first.prefix_sha256);
        assert_eq!(second.observed_size, first.observed_size);
        assert!(!second.rewritten && !second.trailing_partial && second.lines.is_empty());
    }

    #[test]
    fn a_recently_modified_file_is_always_read() {
        let counted = counted(true);
        let prefix = digest("v1");
        for (attempt, age) in [Duration::ZERO, Duration::from_millis(1500)]
            .into_iter()
            .enumerate()
        {
            let racy = stamp(LEN, age);
            counted.read("/v/a.jsonl", &at_end(&prefix), probe(racy));
            counted.read("/v/a.jsonl", &at_end(&prefix), probe(racy));
            assert_eq!(
                counted.calls(),
                2 * (attempt + 1),
                "racily clean: read again"
            );
        }
        let future = FileStamp {
            modified: Some(SystemTime::now() + Duration::from_secs(3600)),
            ..stamp(LEN, Duration::ZERO)
        };
        counted.read("/v/a.jsonl", &at_end(&prefix), probe(future));
        counted.read("/v/a.jsonl", &at_end(&prefix), probe(future));
        assert_eq!(counted.calls(), 6);
        let unknown = FileStamp {
            modified: None,
            ..stamp(LEN, Duration::ZERO)
        };
        counted.read("/v/a.jsonl", &at_end(&prefix), probe(unknown));
        counted.read("/v/a.jsonl", &at_end(&prefix), probe(unknown));
        assert_eq!(counted.calls(), 8);
    }

    #[test]
    fn any_stamp_offset_or_prefix_change_reads_again() {
        let counted = counted(true);
        let settled = stamp(LEN, Duration::from_secs(60));
        let prefix = digest("v1");
        counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
        assert_eq!(counted.calls(), 1);

        let changed = [
            FileStamp {
                modified: settled.modified.map(|time| time - Duration::from_secs(1)),
                ..settled
            },
            FileStamp {
                len: LEN + 1,
                ..settled
            },
            #[cfg(unix)]
            FileStamp { ino: 8, ..settled },
            #[cfg(unix)]
            FileStamp {
                ctime_sec: settled.ctime_sec + 1,
                ..settled
            },
            #[cfg(unix)]
            FileStamp {
                ctime_nsec: settled.ctime_nsec + 1,
                ..settled
            },
        ];
        let mut expected = 1;
        for other in changed {
            let request = ReadRequest {
                start_offset: other.len,
                expected_prefix: Some(prefix.clone()),
            };
            counted.read("/v/a.jsonl", &request, probe(other));
            expected += 1;
            assert_eq!(counted.calls(), expected, "{other:?} must be read");
            counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
            expected += 1;
            assert_eq!(counted.calls(), expected);
        }

        let requests = [
            at_end(&digest("other")),
            ReadRequest {
                start_offset: LEN - 1,
                expected_prefix: Some(prefix.clone()),
            },
            ReadRequest {
                start_offset: LEN,
                expected_prefix: None,
            },
            ReadRequest {
                start_offset: 0,
                expected_prefix: None,
            },
        ];
        for request in requests {
            counted.read("/v/a.jsonl", &request, probe(settled));
            expected += 1;
            assert_eq!(counted.calls(), expected, "{request:?} must be read");
            counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
            assert_eq!(counted.calls(), expected);
        }
        counted.read("/v/b.jsonl", &at_end(&prefix), probe(settled));
        assert_eq!(counted.calls(), expected + 1);
    }

    #[test]
    fn untrusted_placeholder_and_uncached_requests_always_read() {
        let settled = stamp(LEN, Duration::from_secs(60));
        let prefix = digest("v1");

        let plain = counted(false);
        plain.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
        plain.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
        assert_eq!(plain.calls(), 2, "SourceReads::new never remembers");
        assert_eq!(plain.reads.verified_len(), 0);

        let counted = counted(true);
        counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
        let untrusted = probe(settled).trusting_unchanged(false);
        counted.read("/v/a.jsonl", &at_end(&prefix), untrusted);
        assert_eq!(
            counted.calls(),
            2,
            "an unhealthy stored cursor is read again"
        );
        let stampless = Probe {
            stamp: None,
            ..probe(settled)
        };
        counted.read("/v/a.jsonl", &at_end(&prefix), stampless);
        assert_eq!(counted.calls(), 3);
        assert_eq!(
            counted.reads.verified_len(),
            0,
            "a read without a stamp forgets the path"
        );

        counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
        assert_eq!(counted.reads.verified_len(), 1);
        let placeholder = Probe {
            placeholder: true,
            ..probe(settled)
        };
        assert!(matches!(
            counted.read("/v/a.jsonl", &at_end(&prefix), placeholder),
            ReadOutcome::Waiting
        ));
        assert_eq!(
            counted.reads.verified_len(),
            0,
            "a file the sync app evicted is forgotten"
        );
    }

    #[test]
    fn failed_rewritten_and_partial_reads_forget_the_path() {
        let settled = stamp(LEN, Duration::from_secs(60));
        let prefix = digest("v1");
        for answer in [Answer::Fail, Answer::Rewritten, Answer::Partial] {
            let counted = counted(true);
            counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
            assert_eq!(counted.reads.verified_len(), 1);
            counted.answer(answer);
            counted.read(
                "/v/a.jsonl",
                &at_end(&prefix),
                probe(settled).trusting_unchanged(false),
            );
            assert_eq!(counted.reads.verified_len(), 0);
            counted.answer(Answer::Clean);
            counted.read("/v/a.jsonl", &at_end(&prefix), probe(settled));
            assert_eq!(counted.calls(), 3, "nothing remembered: read again");
        }
    }

    #[test]
    fn a_read_of_a_file_that_changed_meanwhile_is_not_remembered() {
        let counted = counted(true);
        let prefix = digest("v1");
        let before = stamp(LEN - 20, Duration::from_secs(60));
        let request = ReadRequest {
            start_offset: LEN - 20,
            expected_prefix: Some(prefix.clone()),
        };
        counted.read("/v/a.jsonl", &request, probe(before));
        assert_eq!(counted.reads.verified_len(), 0);
    }

    #[test]
    fn the_verified_memory_is_bounded() {
        let mut counted = counted(true);
        counted.reads.verified_cap = 8;
        let settled = stamp(LEN, Duration::from_secs(60));
        let prefix = digest("v1");
        let mut largest = 0;
        for file in 0..30 {
            counted.read(
                &format!("/v/{file}.jsonl"),
                &at_end(&prefix),
                probe(settled),
            );
            largest = largest.max(counted.reads.verified_len());
            assert!(counted.reads.verified_len() <= 8);
        }
        assert_eq!(largest, 8);
        let before = counted.reads.verified_len();
        counted.read("/v/29.jsonl", &at_end(&prefix), probe(settled));
        assert_eq!(counted.reads.verified_len(), before);
        assert_eq!(SourceReads::shared().verified_cap, MAX_VERIFIED);
        assert!(SourceReads::shared().cache_unchanged);
    }

    #[test]
    fn the_production_reader_reuses_only_unchanged_files() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("a.jsonl");
        let old = SystemTime::now() - Duration::from_secs(600);
        std::fs::write(&path, b"{\"n\":1}\n{\"n\":2}\n").expect("write");
        set_modified(&path, old);

        let calls = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&calls);
        let reads = SourceReads::new_with_unchanged_cache(
            Duration::from_secs(5),
            Arc::new(move |path: &Path, request: &ReadRequest| {
                seen.fetch_add(1, Ordering::SeqCst);
                read_source(path, request)
            }),
        );
        let read_at = |request: ReadRequest| {
            let metadata = std::fs::symlink_metadata(&path).expect("metadata");
            let probe = Probe::of(&metadata).trusting_unchanged(true);
            ready(reads.read_all(&[(path.clone(), request, probe)]).remove(0))
        };

        let full = read_at(ReadRequest {
            start_offset: 0,
            expected_prefix: None,
        });
        assert_eq!(full.lines.len(), 2);
        let cursor = ReadRequest {
            start_offset: full.next_offset,
            expected_prefix: Some(full.prefix_sha256.clone()),
        };
        let cached = read_at(cursor.clone());
        assert_eq!(calls.load(Ordering::SeqCst), 1, "unchanged: not read");
        let real = read_source(&path, &cursor).expect("real read");
        assert_eq!(cached.next_offset, real.next_offset);
        assert_eq!(cached.prefix_sha256, real.prefix_sha256);
        assert_eq!(cached.observed_size, real.observed_size);

        #[cfg(not(unix))]
        let latest = cursor.clone();
        #[cfg(unix)]
        let latest = {
            std::fs::write(&path, b"{\"n\":3}\n{\"n\":4}\n").expect("rewrite");
            set_modified(&path, old);
            let rewritten = read_at(cursor.clone());
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert!(rewritten.rewritten, "the old prefix no longer matches");
            assert_eq!(rewritten.lines.len(), 2);
            assert_eq!(reads.verified_len(), 0, "a rewrite is not remembered");
            ReadRequest {
                start_offset: rewritten.next_offset,
                expected_prefix: Some(rewritten.prefix_sha256.clone()),
            }
        };

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open");
        std::io::Write::write_all(&mut file, b"{\"n\":5}\n").expect("append");
        drop(file);
        let before = calls.load(Ordering::SeqCst);
        let metadata = std::fs::symlink_metadata(&path).expect("metadata");
        let appended = read_at(latest);
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
        assert!(!appended.rewritten);
        assert_eq!(appended.lines.len(), 1);
        assert_eq!(appended.observed_size, metadata.len());
    }

    fn set_modified(path: &Path, time: SystemTime) {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open")
            .set_modified(time)
            .expect("set modified");
    }

    #[test]
    fn the_flag_decision_reads_only_platform_bits() {
        assert!(!content_not_local(PlaceholderBits::default()));
        assert!(content_not_local(PlaceholderBits {
            st_flags: SF_DATALESS,
            file_attributes: 0,
        }));
        assert!(!content_not_local(PlaceholderBits {
            st_flags: 0x8000 | 0x2,
            file_attributes: 0,
        }));
        for attribute in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert!(content_not_local(PlaceholderBits {
                st_flags: 0,
                file_attributes: attribute | 0x20,
            }));
        }
        assert!(!content_not_local(PlaceholderBits {
            st_flags: 0,
            file_attributes: 0x20 | 0x2 | 0x1 | 0x0008_0000 | 0x0010_0000,
        }));
    }
}
