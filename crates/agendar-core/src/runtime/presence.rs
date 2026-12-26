use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::model::event::{ObservedState, SessionObserved};
use crate::model::ids::{Harness, ProjectSlug, SessionId, Sha256, UtcTime};
use crate::model::state::OBSERVED_IDLE_WAITING_TTL_MS;
use crate::runtime::local_state::{acquire_lock_until, worktree_label, write_json_atomic};
use crate::runtime::sessions::{ProcessTable, RuntimeState};

pub const PRESENCE_TTL_MS: i64 = 12 * 60 * 60 * 1000;

pub const OBSERVED_KEEPALIVE_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceState {
    Working,
    Waiting,
    Permission,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub harness: String,
    pub cwd: PathBuf,
    pub state: PresenceState,
    pub since: UtcTime,
    pub updated_at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<Reported>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSlug>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reported {
    pub state: ObservedState,
    pub at: UtcTime,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceFile {
    pub agents: BTreeMap<String, Presence>,
}

fn path(data_root: &Path) -> PathBuf {
    data_root.join("presence.json")
}

pub fn load(data_root: &Path) -> PresenceFile {
    std::fs::read(path(data_root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    State(PresenceState),
    Ended,
}

impl Observation {
    pub const fn observed_state(&self) -> ObservedState {
        match self {
            Self::State(PresenceState::Working) => ObservedState::Working,
            Self::State(PresenceState::Waiting) => ObservedState::Waiting,
            Self::State(PresenceState::Permission) => ObservedState::Permission,
            Self::Ended => ObservedState::Ended,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Sighting<'a> {
    pub key: &'a str,
    pub harness: Harness,
    pub cwd: &'a Path,
    pub pid: Option<u32>,
    pub observation: Observation,
    pub session: Option<SessionId>,
    pub owner_pid: Option<u32>,
    pub context: Option<String>,
    pub now: UtcTime,
}

pub fn observer_key(key: &str) -> String {
    Sha256::from_bytes(key.as_bytes()).as_str()[..16].to_owned()
}

fn safe_context(context: &str) -> bool {
    !context.is_empty()
        && context == context.trim()
        && context.chars().count() <= crate::model::MAX_OBSERVED_LABEL_CHARS
        && !context.chars().any(char::is_control)
}

impl Sighting<'_> {
    pub fn observer_key(&self) -> String {
        observer_key(self.key)
    }

    pub fn safe_context(&self) -> Option<String> {
        self.context.clone().filter(|context| safe_context(context))
    }

    pub fn observed(&self, session: Option<SessionId>) -> SessionObserved {
        self.observed_labelled(session, worktree_label(self.cwd))
    }

    fn observed_labelled(
        &self,
        session: Option<SessionId>,
        worktree: Option<String>,
    ) -> SessionObserved {
        SessionObserved {
            observer_key: self.observer_key(),
            harness: self.harness,
            state: self.observation.observed_state(),
            session,
            worktree,
            context: self.safe_context(),
        }
    }
}

pub fn report_due(
    reported: Option<Reported>,
    state: ObservedState,
    bound: bool,
    now: UtcTime,
) -> bool {
    match reported {
        None => state != ObservedState::Ended,
        Some(last) if last.state != state => true,
        Some(_) if state == ObservedState::Waiting && !bound => false,
        Some(last) => now.millis() - last.at.millis() >= OBSERVED_KEEPALIVE_MS,
    }
}

pub fn presence_fresh(agent: &Presence, now: UtcTime) -> bool {
    let ttl = if agent.state == PresenceState::Waiting && agent.session.is_none() {
        OBSERVED_IDLE_WAITING_TTL_MS
    } else {
        PRESENCE_TTL_MS
    };
    now.millis() - agent.updated_at.millis() <= ttl
}

pub fn untracked<'a>(
    file: &'a PresenceFile,
    runtime: &RuntimeState,
    now: UtcTime,
) -> Vec<(&'a str, &'a Presence)> {
    let candidates: Vec<(&str, &Presence)> = file
        .agents
        .iter()
        .filter(|(_, agent)| agent.session.is_none() && presence_fresh(agent, now))
        .map(|(key, agent)| (key.as_str(), agent))
        .collect();
    let pids: Vec<u32> = candidates
        .iter()
        .filter_map(|(_, agent)| agent.pid)
        .collect();
    let processes = ProcessTable::of(&pids);
    let reporting: BTreeSet<(u32, u64)> = runtime
        .sessions
        .values()
        .filter(|session| !session.lost && !session.sealed)
        .map(|session| (session.pid, session.process_start))
        .collect();
    let still_open = |agent: &Presence, pid: u32| {
        processes
            .started_at(pid)
            .and_then(|started| i64::try_from(started).ok())
            .is_some_and(|started| started <= agent.updated_at.millis() / 1000 + 1)
    };
    let reports = |pid: u32| {
        processes
            .identity(pid)
            .is_some_and(|identity| reporting.contains(&(pid, identity)))
    };
    candidates
        .into_iter()
        .filter(|(_, agent)| {
            agent
                .pid
                .is_none_or(|pid| still_open(agent, pid) && !reports(pid))
        })
        .collect()
}

pub fn record(
    data_root: &Path,
    key: &str,
    harness: &str,
    cwd: &Path,
    pid: Option<u32>,
    observation: Observation,
    now: UtcTime,
) -> Result<()> {
    let harness = serde_json::from_value(serde_json::Value::String(harness.to_owned()))
        .unwrap_or(Harness::Generic);
    record_with(
        data_root,
        &Sighting {
            key,
            harness,
            cwd,
            pid,
            observation,
            session: None,
            owner_pid: None,
            context: None,
            now,
        },
        None::<fn(SessionObserved) -> Result<()>>,
    )
}

pub fn record_with<F>(data_root: &Path, sighting: &Sighting<'_>, report: Option<F>) -> Result<()>
where
    F: FnOnce(SessionObserved) -> Result<()>,
{
    std::fs::create_dir_all(data_root).map_err(|error| {
        crate::error::AgendarError::new(
            crate::error::ErrorCode::Io,
            format!("Cannot create the data folder: {error}."),
        )
    })?;
    let _lock = acquire_lock_until(
        &data_root.join("presence.lock"),
        Some(Instant::now() + Duration::from_secs(2)),
    )?;
    let now = sighting.now;
    let key = sighting.key;
    let mut file = load(data_root);
    file.agents
        .retain(|_, agent| now.millis() - agent.updated_at.millis() <= PRESENCE_TTL_MS);
    let known = file.agents.get(key).cloned();
    let session = sighting
        .session
        .clone()
        .or_else(|| known.as_ref().and_then(|known| known.session.clone()));
    let state = sighting.observation.observed_state();
    let label = worktree_label(sighting.cwd);
    let project = crate::runtime::local_state::Config::load_or_default(data_root)
        .ok()
        .and_then(|config| config.project_for_cwd(sighting.cwd));
    let mut reported = known.as_ref().and_then(|known| known.reported);
    let mut failure = None;
    if let Some(report) = report
        && report_due(reported, state, session.is_some(), now)
    {
        match report(sighting.observed_labelled(session.clone(), label.clone())) {
            Ok(()) => reported = Some(Reported { state, at: now }),
            Err(error) => failure = Some(error),
        }
    }
    match &sighting.observation {
        Observation::Ended => {
            file.agents.remove(key);
        }
        Observation::State(state) => {
            let since = known
                .as_ref()
                .filter(|known| known.state == *state)
                .map_or(now, |known| known.since);
            file.agents.insert(
                key.to_owned(),
                Presence {
                    harness: harness_name(sighting.harness),
                    cwd: sighting.cwd.to_path_buf(),
                    state: *state,
                    since,
                    updated_at: now,
                    pid: sighting
                        .pid
                        .or_else(|| known.as_ref().and_then(|known| known.pid)),
                    session,
                    owner_pid: sighting
                        .owner_pid
                        .or_else(|| known.as_ref().and_then(|known| known.owner_pid)),
                    reported,
                    context: sighting
                        .safe_context()
                        .or_else(|| known.as_ref().and_then(|known| known.context.clone())),
                    worktree: label.or_else(|| {
                        known
                            .as_ref()
                            .filter(|known| known.cwd == sighting.cwd)
                            .and_then(|known| known.worktree.clone())
                    }),
                    project: project.or_else(|| {
                        known
                            .as_ref()
                            .filter(|known| known.cwd == sighting.cwd)
                            .and_then(|known| known.project.clone())
                    }),
                },
            );
        }
    }
    write_json_atomic(&path(data_root), &file)?;
    failure.map_or(Ok(()), Err)
}

pub fn session_served_elsewhere(data_root: &Path, key: &str, session: &SessionId) -> bool {
    load(data_root).agents.iter().any(|(other, agent)| {
        other != key
            && agent.session.as_ref() == Some(session)
            && agent
                .owner_pid
                .is_some_and(|pid| crate::runtime::sessions::process_identity(pid).is_some())
    })
}

pub fn harness_name(harness: Harness) -> String {
    serde_json::to_value(harness)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "generic".to_owned())
}

pub fn claude_observation(event: &str, notification: Option<&str>) -> Option<Observation> {
    match event {
        "UserPromptSubmit" | "PreToolUse" => Some(Observation::State(PresenceState::Working)),
        "Stop" => Some(Observation::State(PresenceState::Waiting)),
        "Notification" => Some(Observation::State(
            if notification == Some("permission_prompt") {
                PresenceState::Permission
            } else {
                PresenceState::Waiting
            },
        )),
        "SessionEnd" => Some(Observation::Ended),
        _ => None,
    }
}

pub const OSC7501_REFRESH_MS: i64 = 60 * 1000;

pub fn harness_for_app(app: &str) -> Option<Harness> {
    Some(match app.to_ascii_lowercase().as_str() {
        "claude-code" | "claude_code" | "claude" => Harness::ClaudeCode,
        "codex" => Harness::Codex,
        "pi" => Harness::Pi,
        "opencode" => Harness::OpenCode,
        "agy" | "antigravity" => Harness::Agy,
        "gemini" => Harness::Gemini,
        "cursor" => Harness::Cursor,
        "dsh" => Harness::Dsh,
        "herdr" => Harness::Herdr,
        _ => return None,
    })
}

#[derive(Debug, Clone)]
pub struct Osc7501Source {
    pub id: String,
    pub harness: Option<Harness>,
    pub cwd: PathBuf,
    pub pid: Option<u32>,
    pub context: Option<String>,
    pub session: Option<SessionId>,
    records: crate::runtime::osc7501::Osc7501Records,
}

impl Osc7501Source {
    pub fn new(id: impl Into<String>, harness: Option<Harness>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            id: id.into(),
            harness,
            cwd: cwd.into(),
            pid: None,
            context: None,
            session: None,
            records: crate::runtime::osc7501::Osc7501Records::new(),
        }
    }

    pub fn harness(&self) -> Harness {
        self.harness.unwrap_or(Harness::Generic)
    }

    pub fn key(&self) -> String {
        format!("{}:{}", harness_name(self.harness()), self.id)
    }

    pub fn observation(&self) -> Observation {
        self.records.observation()
    }

    pub fn observe(
        &mut self,
        event: &crate::runtime::osc7501::Osc7501Event,
    ) -> Option<Observation> {
        let crate::runtime::osc7501::Osc7501Event::Status(status) = event else {
            return None;
        };
        if self.harness.is_none() {
            self.harness = Some(
                status
                    .app
                    .as_deref()
                    .and_then(harness_for_app)
                    .unwrap_or(Harness::Generic),
            );
        }
        self.records.apply(status);
        Some(self.records.observation())
    }
}

fn osc7501_due(
    known: Option<&Presence>,
    observation: &Observation,
    bound: bool,
    reporting: bool,
    now: UtcTime,
) -> bool {
    let Some(known) = known else {
        return *observation != Observation::Ended;
    };
    let Observation::State(state) = observation else {
        return true;
    };
    known.state != *state
        || now.millis() - known.updated_at.millis() >= OSC7501_REFRESH_MS
        || (reporting
            && report_due(
                known.reported,
                observation.observed_state(),
                bound || known.session.is_some(),
                now,
            ))
}

pub fn record_osc7501<F>(
    data_root: &Path,
    source: &mut Osc7501Source,
    event: &crate::runtime::osc7501::Osc7501Event,
    now: UtcTime,
    report: Option<F>,
) -> Result<bool>
where
    F: FnOnce(SessionObserved) -> Result<()>,
{
    let crate::runtime::osc7501::Osc7501Event::Status(status) = event else {
        return Ok(false);
    };
    if source.harness.is_none() && status.app.is_none() {
        let suffix = format!(":{}", source.id);
        source.harness = load(data_root)
            .agents
            .iter()
            .find(|(key, _)| key.ends_with(&suffix))
            .and_then(|(_, agent)| {
                serde_json::from_value(serde_json::Value::String(agent.harness.clone())).ok()
            });
    }
    let Some(observation) = source.observe(event) else {
        return Ok(false);
    };
    let key = source.key();
    let known = load(data_root).agents.get(&key).cloned();
    if !osc7501_due(
        known.as_ref(),
        &observation,
        source.session.is_some(),
        report.is_some(),
        now,
    ) {
        return Ok(false);
    }
    record_with(
        data_root,
        &Sighting {
            key: &key,
            harness: source.harness(),
            cwd: &source.cwd,
            pid: source.pid,
            observation,
            session: source.session.clone(),
            owner_pid: None,
            context: source.context.clone(),
            now,
        },
        report,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minute: i64) -> UtcTime {
        UtcTime::parse("2026-11-06T10:00:00.000Z")
            .expect("time")
            .add_millis(minute * 60_000)
    }

    #[test]
    fn observations_keep_their_start_and_end_sessions() {
        let dir = tempfile::tempdir().expect("dir");
        let cwd = Path::new("/work/app");
        let working = Observation::State(PresenceState::Working);
        let waiting = Observation::State(PresenceState::Waiting);
        record(
            dir.path(),
            "claude:a",
            "claude_code",
            cwd,
            Some(7),
            working.clone(),
            at(0),
        )
        .expect("record");
        record(
            dir.path(),
            "claude:a",
            "claude_code",
            cwd,
            Some(7),
            working,
            at(5),
        )
        .expect("record");
        let file = load(dir.path());
        assert_eq!(
            file.agents["claude:a"].since,
            at(0),
            "the same state keeps its start"
        );
        record(
            dir.path(),
            "claude:a",
            "claude_code",
            cwd,
            Some(7),
            waiting,
            at(9),
        )
        .expect("record");
        let file = load(dir.path());
        assert_eq!(file.agents["claude:a"].state, PresenceState::Waiting);
        assert_eq!(file.agents["claude:a"].since, at(9));
        record(
            dir.path(),
            "claude:a",
            "claude_code",
            cwd,
            None,
            Observation::Ended,
            at(10),
        )
        .expect("end");
        assert!(load(dir.path()).agents.is_empty());
        assert_eq!(
            claude_observation("Notification", Some("permission_prompt")),
            Some(Observation::State(PresenceState::Permission))
        );
        assert_eq!(claude_observation("PostToolUse", None), None);
    }

    fn fake_repo(root: &Path, branch: &str) {
        std::fs::create_dir_all(root.join(".git")).expect("git dir");
        std::fs::write(
            root.join(".git").join("HEAD"),
            format!("ref: refs/heads/{branch}\n"),
        )
        .expect("HEAD");
    }

    #[test]
    fn a_window_keeps_its_worktree_label_for_readers_that_never_open_its_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let repo = dir.path().join("repo");
        fake_repo(&repo, "feat/wake");
        let sighting = |cwd: &Path, minute: i64| {
            record(
                dir.path(),
                "claude:w",
                "claude_code",
                cwd,
                None,
                Observation::State(PresenceState::Working),
                at(minute),
            )
            .expect("record");
            load(dir.path()).agents["claude:w"].worktree.clone()
        };
        assert_eq!(sighting(&repo, 0).as_deref(), Some("feat/wake"));
        std::fs::remove_dir_all(repo.join(".git")).expect("remove");
        assert_eq!(sighting(&repo, 1).as_deref(), Some("feat/wake"));
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("elsewhere");
        assert_eq!(sighting(&elsewhere, 2), None);
        fake_repo(&repo, "main");
        assert_eq!(sighting(&repo, 3).as_deref(), Some("main"));
        let text = std::fs::read_to_string(dir.path().join("presence.json")).expect("file");
        assert!(text.contains("\"worktree\":\"main\""), "{text}");
    }

    #[test]
    fn a_presence_file_without_worktrees_still_loads() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(
            dir.path().join("presence.json"),
            r#"{"agents":{"codex:a":{"harness":"codex","cwd":"/work/app","state":"waiting","since":"2026-11-06T10:00:00.000Z","updated_at":"2026-11-06T10:00:00.000Z","pid":7}}}"#,
        )
        .expect("write");
        let file = load(dir.path());
        let agent = &file.agents["codex:a"];
        assert_eq!(agent.worktree, None);
        assert_eq!(agent.state, PresenceState::Waiting);
        let text = serde_json::to_string(agent).expect("json");
        assert!(!text.contains("worktree"), "absent stays absent: {text}");
    }

    #[test]
    fn a_window_keeps_its_safe_context_until_a_new_one_is_seen() {
        let dir = tempfile::tempdir().expect("dir");
        let cwd = Path::new("/work/app");
        let sighting = |context: Option<&str>, minute: i64| Sighting {
            key: "agy:conv",
            harness: Harness::Agy,
            cwd,
            pid: None,
            observation: Observation::State(PresenceState::Working),
            session: None,
            owner_pid: None,
            context: context.map(str::to_owned),
            now: at(minute),
        };
        let none = None::<fn(SessionObserved) -> Result<()>>;
        record_with(dir.path(), &sighting(Some("t1f4"), 0), none).expect("record");
        assert_eq!(
            load(dir.path()).agents["agy:conv"].context.as_deref(),
            Some("t1f4")
        );
        record_with(dir.path(), &sighting(None, 1), none).expect("record");
        assert_eq!(
            load(dir.path()).agents["agy:conv"].context.as_deref(),
            Some("t1f4"),
            "kept when the sighting has none"
        );
        record_with(dir.path(), &sighting(Some("bad\nline"), 2), none).expect("record");
        assert_eq!(
            load(dir.path()).agents["agy:conv"].context.as_deref(),
            Some("t1f4"),
            "an unsafe tag is dropped"
        );
        record_with(dir.path(), &sighting(Some("t9"), 3), none).expect("record");
        assert_eq!(
            load(dir.path()).agents["agy:conv"].context.as_deref(),
            Some("t9")
        );
    }

    fn osc(payload: &str) -> crate::runtime::osc7501::Osc7501Event {
        crate::runtime::osc7501::parse_osc7501_payload(payload).expect(payload)
    }

    fn at_ms(ms: i64) -> UtcTime {
        at(0).add_millis(ms)
    }

    #[test]
    fn osc7501_records_transitions_and_drops_repeats() {
        let dir = tempfile::tempdir().expect("dir");
        let reports = std::cell::RefCell::new(Vec::new());
        let mut source = Osc7501Source::new("t1f4", None, "/work/app");
        source.context = Some("t1f4".to_owned());
        let mut feed = |payload: &str, now: UtcTime| {
            record_osc7501(
                dir.path(),
                &mut source,
                &osc(payload),
                now,
                Some(|body: SessionObserved| {
                    reports.borrow_mut().push(body.state);
                    Ok(())
                }),
            )
            .expect("record")
        };
        assert!(feed("state=working:app=codex", at_ms(0)));
        let file = load(dir.path());
        let agent = &file.agents["codex:t1f4"];
        assert_eq!(agent.state, PresenceState::Working);
        assert_eq!(agent.harness, "codex");
        assert_eq!(agent.context.as_deref(), Some("t1f4"));
        let before = std::fs::read(dir.path().join("presence.json")).expect("file");
        for ms in [10, 500, 30_000, OSC7501_REFRESH_MS - 1] {
            assert!(!feed("state=working:app=codex", at_ms(ms)), "{ms}");
        }
        assert!(!feed("state=working:app=codex:progress=40", at_ms(1_000)));
        assert_eq!(
            std::fs::read(dir.path().join("presence.json")).expect("file"),
            before,
            "presence.json untouched by repeats"
        );
        assert!(feed("state=working:app=codex", at_ms(OSC7501_REFRESH_MS)));
        assert!(feed(
            "state=blocked:app=codex:kind=question",
            at_ms(OSC7501_REFRESH_MS + 1)
        ));
        assert_eq!(
            load(dir.path()).agents["codex:t1f4"].state,
            PresenceState::Permission
        );
        assert!(feed("state=done:app=codex", at_ms(OSC7501_REFRESH_MS + 2)));
        assert_eq!(
            load(dir.path()).agents["codex:t1f4"].state,
            PresenceState::Waiting
        );
        assert!(!feed("?", at_ms(OSC7501_REFRESH_MS + 3)));
        assert_eq!(
            *reports.borrow(),
            vec![
                ObservedState::Working,
                ObservedState::Permission,
                ObservedState::Waiting
            ]
        );
    }

    #[test]
    fn osc7501_keepalive_reaches_the_vault_only_after_its_window() {
        let dir = tempfile::tempdir().expect("dir");
        let reports = std::cell::Cell::new(0);
        let mut source = Osc7501Source::new("w", Some(Harness::Pi), "/work/app");
        let mut feed = |payload: &str, now: UtcTime| {
            record_osc7501(
                dir.path(),
                &mut source,
                &osc(payload),
                now,
                Some(|_: SessionObserved| {
                    reports.set(reports.get() + 1);
                    Ok(())
                }),
            )
            .expect("record")
        };
        feed("state=working:app=pi", at_ms(0));
        for minute in 1..10 {
            feed("state=working:app=pi", at(minute));
        }
        assert_eq!(reports.get(), 1, "throttled inside the keepalive window");
        assert!(feed("state=working:app=pi", at_ms(OBSERVED_KEEPALIVE_MS)));
        assert_eq!(reports.get(), 2, "one keepalive");
        assert_eq!(load(dir.path()).agents["pi:w"].harness, "pi");
    }

    #[test]
    fn osc7501_children_reduce_and_a_bare_clear_ends_the_known_window() {
        let dir = tempfile::tempdir().expect("dir");
        let none = None::<fn(SessionObserved) -> Result<()>>;
        let mut source = Osc7501Source::new("pane", None, "/work/app");
        record_osc7501(
            dir.path(),
            &mut source,
            &osc("state=idle:app=claude-code"),
            at(0),
            none,
        )
        .expect("record");
        record_osc7501(
            dir.path(),
            &mut source,
            &osc("id=bg-2:app=claude-code:state=blocked:kind=permission"),
            at(1),
            none,
        )
        .expect("record");
        assert_eq!(
            load(dir.path()).agents["claude_code:pane"].state,
            PresenceState::Permission
        );
        record_osc7501(
            dir.path(),
            &mut source,
            &osc("state=clear:id=bg-2"),
            at(2),
            none,
        )
        .expect("record");
        assert_eq!(
            load(dir.path()).agents["claude_code:pane"].state,
            PresenceState::Waiting
        );
        let mut later = Osc7501Source::new("pane", None, "/work/app");
        assert!(
            record_osc7501(dir.path(), &mut later, &osc("state=clear"), at(3), none)
                .expect("record")
        );
        assert_eq!(later.harness, Some(Harness::ClaudeCode));
        assert!(load(dir.path()).agents.is_empty());
        let mut unknown = Osc7501Source::new("nobody", None, "/work/app");
        assert!(
            !record_osc7501(dir.path(), &mut unknown, &osc("state=clear"), at(4), none)
                .expect("record")
        );
        assert_eq!(harness_for_app("grok"), None);
    }
}
