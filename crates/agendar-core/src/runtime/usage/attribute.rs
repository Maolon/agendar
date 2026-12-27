use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::model::ids::{ProjectSlug, SessionId};
use crate::runtime::local_state::{Config, normalize_lexical_path};
use crate::runtime::presence::PresenceFile;
use crate::runtime::sessions::RuntimeState;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints {
    pub session: Option<String>,
    pub parent: Option<String>,
    pub cwd: Option<PathBuf>,
    pub workspaces: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attributed {
    pub project: Option<ProjectSlug>,
    pub session: Option<SessionId>,
    pub via_parent: bool,
}

type Registration = (i64, ProjectSlug, SessionId);

#[derive(Debug, Clone, Default)]
pub struct Attribution {
    roots: Vec<(PathBuf, ProjectSlug)>,
    sessions: BTreeMap<(String, String), Vec<Registration>>,
    windows: BTreeMap<(String, String), ProjectSlug>,
    folders: BTreeMap<PathBuf, BTreeSet<ProjectSlug>>,
}

impl Attribution {
    pub fn new(
        config: &Config,
        runtime: Option<&RuntimeState>,
        presence: &PresenceFile,
        home: Option<&Path>,
    ) -> Self {
        let home = home.map(normalize_lexical_path);
        let roots = config
            .repos
            .iter()
            .map(|(root, project)| (normalize_lexical_path(Path::new(root)), project.clone()))
            .filter(|(root, _)| {
                root.parent().is_some()
                    && root.components().count() > 1
                    && home.as_ref() != Some(root)
            })
            .collect();
        let mut sessions: BTreeMap<(String, String), Vec<Registration>> = BTreeMap::new();
        for (id, session) in runtime
            .into_iter()
            .flat_map(|runtime| runtime.sessions.iter())
        {
            if session.harness_session_id.is_empty() {
                continue;
            }
            sessions
                .entry((
                    crate::runtime::presence::harness_name(session.harness),
                    session.harness_session_id.clone(),
                ))
                .or_default()
                .push((
                    session.registered_at.millis(),
                    session.project.clone(),
                    id.clone(),
                ));
        }
        for registrations in sessions.values_mut() {
            registrations.sort_by(|left, right| (left.0, &left.2).cmp(&(right.0, &right.2)));
        }
        let mut windows = BTreeMap::new();
        let mut folders: BTreeMap<PathBuf, BTreeSet<ProjectSlug>> = BTreeMap::new();
        for (key, agent) in &presence.agents {
            let Some(project) = &agent.project else {
                continue;
            };
            if let Some((harness, id)) = key.split_once(':') {
                windows.insert((harness.to_owned(), id.to_owned()), project.clone());
            }
            folders
                .entry(normalize_lexical_path(&agent.cwd))
                .or_default()
                .insert(project.clone());
        }
        Self {
            roots,
            sessions,
            windows,
            folders,
        }
    }

    pub fn project_for(&self, harness: &str, hints: &Hints, ts_ms: i64) -> Option<ProjectSlug> {
        self.attribute(harness, hints, ts_ms).project
    }

    pub fn attribute(&self, harness: &str, hints: &Hints, ts_ms: i64) -> Attributed {
        let bound = |session: &Option<String>| {
            session
                .as_ref()
                .and_then(|id| self.binding(harness, id, ts_ms))
        };
        if let Some((project, session)) = bound(&hints.session) {
            return Attributed {
                project: Some(project),
                session: Some(session),
                via_parent: hints.parent.is_some() && hints.parent == hints.session,
            };
        }
        if let Some((project, session)) = bound(&hints.parent) {
            return Attributed {
                project: Some(project),
                session: Some(session),
                via_parent: true,
            };
        }
        Attributed {
            project: self.hooked(harness, hints).or_else(|| self.lexical(hints)),
            session: None,
            via_parent: false,
        }
    }

    fn binding(&self, harness: &str, id: &str, ts_ms: i64) -> Option<(ProjectSlug, SessionId)> {
        let registrations = self.sessions.get(&(harness.to_owned(), id.to_owned()))?;
        registrations
            .iter()
            .rev()
            .find(|(at, _, _)| *at <= ts_ms)
            .or_else(|| registrations.first())
            .map(|(_, project, session)| (project.clone(), session.clone()))
    }

    fn hooked(&self, harness: &str, hints: &Hints) -> Option<ProjectSlug> {
        if let Some(project) = hints
            .session
            .as_ref()
            .and_then(|id| self.windows.get(&(harness.to_owned(), id.clone())))
        {
            return Some(project.clone());
        }
        let cwd = normalize_lexical_path(hints.cwd.as_ref()?);
        let projects = self.folders.get(&cwd)?;
        (projects.len() == 1)
            .then(|| projects.iter().next().cloned())
            .flatten()
    }

    fn deepest(&self, cwd: &Path) -> Option<ProjectSlug> {
        let cwd = normalize_lexical_path(cwd);
        self.roots
            .iter()
            .filter(|(root, _)| cwd.starts_with(root))
            .max_by_key(|(root, _)| root.components().count())
            .map(|(_, project)| project.clone())
    }

    fn lexical(&self, hints: &Hints) -> Option<ProjectSlug> {
        if let Some(cwd) = &hints.cwd {
            return self.deepest(cwd);
        }
        let mut found: Option<ProjectSlug> = None;
        let mut any = false;
        for workspace in hints
            .workspaces
            .iter()
            .filter(|path| !path.as_os_str().is_empty())
        {
            any = true;
            let project = self.deepest(workspace)?;
            match &found {
                Some(known) if *known != project => return None,
                _ => found = Some(project),
            }
        }
        if any { found } else { None }
    }
}

pub fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let url = url::Url::parse(uri).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    url.to_file_path().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ids::UtcTime;
    use crate::runtime::presence::{Presence, PresenceState};

    fn slug(name: &str) -> ProjectSlug {
        ProjectSlug::parse(name).expect("slug")
    }

    fn config(repos: &[(&str, &str)]) -> Config {
        let mut config = Config::default();
        for (root, project) in repos {
            config.repos.insert((*root).to_owned(), slug(project));
        }
        config
    }

    fn at(text: &str) -> UtcTime {
        UtcTime::parse(text).expect("time")
    }

    fn hints(session: Option<&str>, cwd: Option<&str>) -> Hints {
        Hints {
            session: session.map(str::to_owned),
            cwd: cwd.map(PathBuf::from),
            ..Hints::default()
        }
    }

    #[test]
    fn home_and_root_links_never_count_and_containing_folders_do_not_match() {
        let attribution = Attribution::new(
            &config(&[
                ("/home/me", "lantern"),
                ("/", "everything"),
                ("/home/me/work/agendar/agendar", "agendar"),
            ]),
            None,
            &PresenceFile::default(),
            Some(Path::new("/home/me")),
        );
        let project =
            |cwd: &str| attribution.project_for("claude_code", &hints(None, Some(cwd)), 0);
        assert_eq!(project("/home/me"), None);
        assert_eq!(project("/home/me/Desktop"), None);
        assert_eq!(project("/home/me/work/agendar"), None);
        assert_eq!(
            project("/home/me/work/agendar/agendar/.wt/x"),
            Some(slug("agendar"))
        );
    }

    #[test]
    fn a_binding_wins_over_the_folder_and_children_inherit_it() {
        let mut runtime = RuntimeState::default();
        let session = |project: &str, id: &str, registered: &str| {
            serde_json::from_value::<crate::runtime::sessions::LocalSession>(serde_json::json!({
                "project": project, "harness": "agy", "harness_session_id": id,
                "pid": 1, "process_start": 1, "repo_root": "/x",
                "registered_at": registered, "started": false, "lost": false, "sealed": false,
            }))
            .expect("session")
        };
        runtime.sessions.insert(
            crate::model::SessionId::parse("01M8400000000000000000090J").expect("id"),
            session("lantern", "conv-1", "2026-11-27T08:00:00.000Z"),
        );
        runtime.sessions.insert(
            crate::model::SessionId::parse("01M8400000000000000000090K").expect("id"),
            session("ark", "conv-1", "2026-11-27T10:00:00.000Z"),
        );
        let attribution = Attribution::new(
            &config(&[("/w/ark", "ark")]),
            Some(&runtime),
            &PresenceFile::default(),
            None,
        );
        let ts = |text: &str| at(text).millis();
        let request = hints(Some("conv-1"), Some("/w/ark"));
        assert_eq!(
            attribution.project_for("agy", &request, ts("2026-11-27T09:00:00.000Z")),
            Some(slug("lantern"))
        );
        assert_eq!(
            attribution.project_for("agy", &request, ts("2026-11-27T11:00:00.000Z")),
            Some(slug("ark"))
        );
        assert_eq!(
            attribution.project_for("agy", &request, ts("2026-11-27T07:00:00.000Z")),
            Some(slug("lantern"))
        );
        assert_eq!(
            attribution.project_for("codex", &request, ts("2026-11-27T09:00:00.000Z")),
            Some(slug("ark"))
        );
        let child = Hints {
            session: Some("conv-2".into()),
            parent: Some("conv-1".into()),
            ..Hints::default()
        };
        assert_eq!(
            attribution.project_for("agy", &child, ts("2026-11-27T09:00:00.000Z")),
            Some(slug("lantern"))
        );
        let sid = |text: &str| crate::model::SessionId::parse(text).expect("id");
        assert_eq!(
            attribution.attribute("agy", &request, ts("2026-11-27T11:00:00.000Z")),
            Attributed {
                project: Some(slug("ark")),
                session: Some(sid("01M8400000000000000000090K")),
                via_parent: false,
            }
        );
        assert_eq!(
            attribution.attribute("agy", &child, ts("2026-11-27T09:00:00.000Z")),
            Attributed {
                project: Some(slug("lantern")),
                session: Some(sid("01M8400000000000000000090J")),
                via_parent: true,
            }
        );
        let claude_subagent = Hints {
            session: Some("conv-1".into()),
            parent: Some("conv-1".into()),
            ..Hints::default()
        };
        assert!(
            attribution
                .attribute("agy", &claude_subagent, ts("2026-11-27T09:00:00.000Z"))
                .via_parent
        );
        assert_eq!(
            attribution.attribute("codex", &request, ts("2026-11-27T09:00:00.000Z")),
            Attributed {
                project: Some(slug("ark")),
                session: None,
                via_parent: false,
            }
        );
    }

    #[test]
    fn hook_resolved_windows_and_agreeing_workspaces() {
        let mut presence = PresenceFile::default();
        let now = at("2026-11-27T08:00:00.000Z");
        presence.agents.insert(
            "claude_code:s-1".into(),
            Presence {
                harness: "claude_code".into(),
                cwd: PathBuf::from("/elsewhere/agendar--worktrees/bar"),
                state: PresenceState::Working,
                since: now,
                updated_at: now,
                pid: None,
                session: None,
                owner_pid: None,
                reported: None,
                context: None,
                worktree: None,
                project: Some(slug("agendar")),
            },
        );
        let attribution = Attribution::new(
            &config(&[("/w/a", "alpha"), ("/w/b", "beta"), ("/w/b2", "beta")]),
            None,
            &presence,
            None,
        );
        assert_eq!(
            attribution.project_for("claude_code", &hints(Some("s-1"), None), 0),
            Some(slug("agendar"))
        );
        assert_eq!(
            attribution.project_for(
                "claude_code",
                &hints(Some("s-9"), Some("/elsewhere/agendar--worktrees/bar")),
                0
            ),
            Some(slug("agendar"))
        );
        let workspaces = |paths: &[&str]| Hints {
            workspaces: paths.iter().map(PathBuf::from).collect(),
            ..Hints::default()
        };
        assert_eq!(
            attribution.project_for("agy", &workspaces(&["/w/b/x", "/w/b2"]), 0),
            Some(slug("beta"))
        );
        assert_eq!(
            attribution.project_for("agy", &workspaces(&["/w/a", "/w/b"]), 0),
            None
        );
        assert_eq!(
            attribution.project_for("agy", &workspaces(&["/w/a", "/nowhere"]), 0),
            None
        );
        let (uri, path) = if cfg!(windows) {
            ("file:///C:/me/My%20Repo", r"C:\me\My Repo")
        } else {
            ("file:///home/me/My%20Repo", "/home/me/My Repo")
        };
        assert_eq!(file_uri_path(uri), Some(PathBuf::from(path)));
    }
}
