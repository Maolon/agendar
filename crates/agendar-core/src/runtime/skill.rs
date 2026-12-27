use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::model::Sha256;
use crate::runtime::install::io_write_error;

use super::install::claude_dir;
use super::local_state::{ensure_dir, write_bytes_atomic};

const NAME: &str = "agendar";
const FILE: &str = "SKILL.md";
const COPY_MARKER: &str = ".agendar-copy";

#[derive(Debug, Clone, Copy)]
pub struct SkillSource<'a> {
    pub bytes: &'a [u8],
    pub version: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyState {
    Missing,
    Current,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryState {
    NoAgent,
    Absent,
    Linked,
    Copy,
    CopyStale,
    OtherInstall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillAction {
    Write,
    Link,
    Replace,
    Skip,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalCopy {
    pub path: String,
    pub state: CopyState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<Sha256>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<SkillAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEntry {
    pub agent: String,
    pub path: String,
    pub state: EntryState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<SkillAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillReport {
    pub version: String,
    pub sha256: Sha256,
    pub local: LocalCopy,
    pub agents: Vec<AgentEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Stamp {
    version: String,
}

pub fn local_skill_dir(data_root: &Path) -> PathBuf {
    data_root.join("skills").join(NAME)
}

fn stamp_path(data_root: &Path) -> PathBuf {
    data_root.join("skills").join(format!("{NAME}.json"))
}

fn backups_dir(data_root: &Path) -> PathBuf {
    data_root.join("skills").join("backups")
}

type AgentDirs = Vec<(&'static str, PathBuf, PathBuf)>;

fn agent_dirs(home: &Path) -> AgentDirs {
    let claude = claude_dir(home);
    let agy = home.join(".gemini").join("config");
    let agents = home.join(".agents");
    vec![
        ("claude", claude.clone(), claude.join("skills")),
        ("agents", agents.clone(), agents.join("skills")),
        ("agy", agy.clone(), agy.join("skills")),
    ]
}

pub fn skill_status(source: SkillSource, data_root: &Path, home: &Path) -> Result<SkillReport> {
    Ok(status_in(source, data_root, agent_dirs(home)))
}

fn status_in(source: SkillSource, data_root: &Path, dirs: AgentDirs) -> SkillReport {
    let local_dir = local_skill_dir(data_root);
    let sha256 = Sha256::from_bytes(source.bytes);
    let local_bytes = fs::read(local_dir.join(FILE)).ok();
    let local = LocalCopy {
        path: local_dir.to_string_lossy().into_owned(),
        state: match &local_bytes {
            None => CopyState::Missing,
            Some(bytes) if bytes == source.bytes => CopyState::Current,
            Some(_) => CopyState::Stale,
        },
        version: fs::read(stamp_path(data_root))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stamp>(&bytes).ok())
            .map(|stamp| stamp.version),
        sha256: local_bytes.as_deref().map(Sha256::from_bytes),
        action: None,
    };
    let agents = dirs
        .into_iter()
        .map(|(agent, root, skills)| {
            let path = skills.join(NAME);
            let state = if root.is_dir() {
                entry_state(&path, &local_dir)
            } else {
                EntryState::NoAgent
            };
            AgentEntry {
                agent: agent.to_owned(),
                path: path.to_string_lossy().into_owned(),
                state,
                action: None,
                backup: None,
                error: None,
            }
        })
        .collect();
    SkillReport {
        version: source.version.to_owned(),
        sha256,
        local,
        agents,
    }
}

fn entry_state(path: &Path, local_dir: &Path) -> EntryState {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return EntryState::Absent;
    };
    if metadata.file_type().is_symlink() {
        return if links_to(path, local_dir) {
            EntryState::Linked
        } else {
            EntryState::OtherInstall
        };
    }
    if metadata.is_dir() && path.join(COPY_MARKER).is_file() {
        let ours = fs::read(path.join(FILE)).ok();
        return if ours.is_some() && ours == fs::read(local_dir.join(FILE)).ok() {
            EntryState::Copy
        } else {
            EntryState::CopyStale
        };
    }
    EntryState::OtherInstall
}

fn links_to(link: &Path, local_dir: &Path) -> bool {
    let Ok(target) = fs::read_link(link) else {
        return false;
    };
    target == local_dir
        || target
            .canonicalize()
            .is_ok_and(|resolved| Some(resolved) == local_dir.canonicalize().ok())
}

pub fn plan_skill_install(
    source: SkillSource,
    data_root: &Path,
    home: &Path,
    replace: bool,
) -> Result<SkillReport> {
    Ok(plan_in(source, data_root, agent_dirs(home), replace))
}

fn plan_in(source: SkillSource, data_root: &Path, dirs: AgentDirs, replace: bool) -> SkillReport {
    let mut report = status_in(source, data_root, dirs);
    if report.local.state != CopyState::Current {
        report.local.action = Some(SkillAction::Write);
    }
    for entry in &mut report.agents {
        entry.action = match entry.state {
            EntryState::NoAgent | EntryState::Linked | EntryState::Copy => None,
            EntryState::Absent => Some(SkillAction::Link),
            EntryState::CopyStale => Some(SkillAction::Link),
            EntryState::OtherInstall if replace => Some(SkillAction::Replace),
            EntryState::OtherInstall => Some(SkillAction::Skip),
        };
    }
    report
}

pub fn install_skill(
    source: SkillSource,
    data_root: &Path,
    home: &Path,
    replace: bool,
) -> Result<SkillReport> {
    install_in(source, data_root, agent_dirs(home), replace)
}

fn install_in(
    source: SkillSource,
    data_root: &Path,
    dirs: AgentDirs,
    replace: bool,
) -> Result<SkillReport> {
    let mut plan = plan_in(source, data_root, dirs, replace);
    let local_dir = local_skill_dir(data_root);
    if plan.local.action.is_some() {
        ensure_dir(&local_dir)?;
        write_bytes_atomic(&local_dir.join(FILE), source.bytes)?;
        let stamp = serde_json::to_vec(&Stamp {
            version: source.version.to_owned(),
        })
        .unwrap_or_default();
        write_bytes_atomic(&stamp_path(data_root), &stamp)?;
    }
    for entry in &mut plan.agents {
        if let Err(err) = apply_install_entry(data_root, &local_dir, entry) {
            entry.error = Some(err.to_string());
        }
    }
    Ok(plan)
}

fn apply_install_entry(data_root: &Path, local_dir: &Path, entry: &mut AgentEntry) -> Result<()> {
    let path = PathBuf::from(&entry.path);
    match entry.action {
        Some(SkillAction::Link) => {
            if entry.state == EntryState::CopyStale {
                fs::remove_dir_all(&path).map_err(|error| io_write_error(&path, error))?;
            }
            link(local_dir, &path)?;
        }
        Some(SkillAction::Replace) => {
            let backup = move_aside(data_root, &entry.agent, &path)?;
            entry.backup = Some(backup.to_string_lossy().into_owned());
            link(local_dir, &path)?;
        }
        _ => {}
    }
    Ok(())
}

fn link(local_dir: &Path, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| io_write_error(parent, error))?;
    }
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(local_dir, path);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_dir(local_dir, path);
    #[cfg(not(any(unix, windows)))]
    let linked: std::io::Result<()> = Err(std::io::ErrorKind::Unsupported.into());
    if linked.is_err() {
        copy_into(local_dir, path)?;
    }
    Ok(())
}

fn copy_into(local_dir: &Path, path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|error| io_write_error(path, error))?;
    let dest = path.join(FILE);
    fs::copy(local_dir.join(FILE), &dest).map_err(|error| io_write_error(&dest, error))?;
    let marker = path.join(COPY_MARKER);
    fs::write(&marker, local_dir.to_string_lossy().as_bytes())
        .map_err(|error| io_write_error(&marker, error))?;
    Ok(())
}

fn move_aside(data_root: &Path, agent: &str, path: &Path) -> Result<PathBuf> {
    let dir = backups_dir(data_root);
    ensure_dir(&dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let backup = dir.join(format!("{agent}-{stamp}"));
    fs::rename(path, &backup).map_err(|error| io_write_error(path, error))?;
    Ok(backup)
}

pub fn uninstall_skill(
    source: SkillSource,
    data_root: &Path,
    home: &Path,
    all: bool,
) -> Result<SkillReport> {
    uninstall_in(source, data_root, agent_dirs(home), all)
}

fn uninstall_in(
    source: SkillSource,
    data_root: &Path,
    dirs: AgentDirs,
    all: bool,
) -> Result<SkillReport> {
    let mut report = status_in(source, data_root, dirs);
    for entry in &mut report.agents {
        if let Err(err) = apply_uninstall_entry(entry) {
            entry.error = Some(err.to_string());
        }
    }
    if all && report.local.state != CopyState::Missing {
        let local_dir = local_skill_dir(data_root);
        fs::remove_dir_all(&local_dir).map_err(|error| io_write_error(&local_dir, error))?;
        let _ = fs::remove_file(stamp_path(data_root));
        report.local.action = Some(SkillAction::Remove);
    }
    Ok(report)
}

fn apply_uninstall_entry(entry: &mut AgentEntry) -> Result<()> {
    let path = PathBuf::from(&entry.path);
    match entry.state {
        EntryState::Linked => {
            entry.action = Some(SkillAction::Remove);
            remove_link(&path)?;
        }
        EntryState::Copy | EntryState::CopyStale => {
            entry.action = Some(SkillAction::Remove);
            fs::remove_dir_all(&path).map_err(|error| io_write_error(&path, error))?;
        }
        _ => {}
    }
    Ok(())
}

fn remove_link(path: &Path) -> Result<()> {
    if fs::remove_file(path).is_err() {
        fs::remove_dir(path).map_err(|error| io_write_error(path, error))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: SkillSource = SkillSource {
        bytes: b"---\nname: agendar\n---\none\n",
        version: "1.0.0",
    };
    const V2: SkillSource = SkillSource {
        bytes: b"---\nname: agendar\n---\ntwo\n",
        version: "1.1.0",
    };

    struct Fixture {
        _root: tempfile::TempDir,
        home: PathBuf,
        data: PathBuf,
    }

    impl Fixture {
        fn dirs(&self) -> AgentDirs {
            let at = |root: &str| self.home.join(root);
            let agy = self.home.join(".gemini").join("config");
            vec![
                ("claude", at(".claude"), at(".claude").join("skills")),
                ("agents", at(".agents"), at(".agents").join("skills")),
                ("agy", agy.clone(), agy.join("skills")),
            ]
        }
        fn status(&self, source: SkillSource) -> SkillReport {
            status_in(source, &self.data, self.dirs())
        }
        fn install(&self, source: SkillSource, replace: bool) -> SkillReport {
            install_in(source, &self.data, self.dirs(), replace).expect("install")
        }
        fn uninstall(&self, all: bool) -> SkillReport {
            uninstall_in(V1, &self.data, self.dirs(), all).expect("uninstall")
        }
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().expect("temp root");
        let base = root.path().canonicalize().expect("canonical");
        let home = base.join("home");
        let data = base.join("data");
        fs::create_dir_all(home.join(".claude")).expect("claude root");
        fs::create_dir_all(home.join(".agents").join("skills")).expect("agents skills");
        Fixture {
            _root: root,
            home,
            data,
        }
    }

    fn state<'a>(report: &'a SkillReport, agent: &str) -> &'a AgentEntry {
        report
            .agents
            .iter()
            .find(|entry| entry.agent == agent)
            .expect("agent row")
    }

    #[test]
    fn the_plan_writes_nothing_and_install_links_every_present_agent() {
        let fx = fixture();
        let plan = plan_in(V1, &fx.data, fx.dirs(), false);
        assert_eq!(plan.local.action, Some(SkillAction::Write));
        assert_eq!(state(&plan, "claude").action, Some(SkillAction::Link));
        assert_eq!(state(&plan, "agy").state, EntryState::NoAgent);
        assert!(!fx.data.exists());
        assert!(!fx.home.join(".claude").join("skills").exists());

        fx.install(V1, false);
        let status = fx.status(V1);
        assert_eq!(status.local.state, CopyState::Current);
        assert_eq!(status.local.version.as_deref(), Some("1.0.0"));
        for agent in ["claude", "agents"] {
            assert_eq!(state(&status, agent).state, EntryState::Linked, "{agent}");
            let through = fs::read(PathBuf::from(&state(&status, agent).path).join(FILE))
                .expect("read through link");
            assert_eq!(through, V1.bytes);
        }
        assert!(
            !fx.home.join(".gemini").exists(),
            "no agent root is created"
        );
    }

    #[test]
    fn a_new_version_is_stale_until_installed_and_links_follow() {
        let fx = fixture();
        fx.install(V1, false);
        let status = fx.status(V2);
        assert_eq!(status.local.state, CopyState::Stale);
        let plan = fx.install(V2, false);
        assert_eq!(state(&plan, "claude").action, None, "links stay");
        let status = fx.status(V2);
        assert_eq!(status.local.state, CopyState::Current);
        let through = fs::read(PathBuf::from(&state(&status, "claude").path).join(FILE))
            .expect("read through link");
        assert_eq!(through, V2.bytes);
    }

    #[test]
    fn another_install_is_left_alone_unless_replaced_with_a_backup() {
        let fx = fixture();
        let other = fx.home.join(".agents").join("skills").join(NAME);
        fs::create_dir_all(&other).expect("other install");
        fs::write(other.join(FILE), b"npx copy").expect("other skill");

        let plan = fx.install(V1, false);
        assert_eq!(state(&plan, "agents").action, Some(SkillAction::Skip));
        assert_eq!(fs::read(other.join(FILE)).expect("kept"), b"npx copy");
        assert_eq!(state(&plan, "claude").action, Some(SkillAction::Link));

        let plan = fx.install(V1, true);
        let entry = state(&plan, "agents");
        assert_eq!(entry.action, Some(SkillAction::Replace));
        let backup = PathBuf::from(entry.backup.as_deref().expect("backup"));
        assert!(backup.starts_with(&fx.data));
        assert_eq!(fs::read(backup.join(FILE)).expect("backup"), b"npx copy");
        let status = fx.status(V1);
        assert_eq!(state(&status, "agents").state, EntryState::Linked);
    }

    #[test]
    fn uninstall_removes_only_our_entries_and_all_removes_the_copy() {
        let fx = fixture();
        fx.install(V1, false);
        let agents = PathBuf::from(&state(&fx.status(V1), "agents").path);
        remove_link(&agents).expect("unlink");
        copy_into(&local_skill_dir(&fx.data), &agents).expect("copy");
        let status = fx.status(V1);
        assert_eq!(state(&status, "agents").state, EntryState::Copy);
        let stale = fx.status(V2);
        assert_eq!(stale.local.state, CopyState::Stale);

        let agy_other = fx
            .home
            .join(".gemini")
            .join("config")
            .join("skills")
            .join(NAME);
        fs::create_dir_all(&agy_other).expect("other");

        let report = fx.uninstall(false);
        assert_eq!(state(&report, "claude").action, Some(SkillAction::Remove));
        assert_eq!(state(&report, "agents").action, Some(SkillAction::Remove));
        assert_eq!(state(&report, "agy").action, None);
        assert!(agy_other.is_dir());
        assert!(local_skill_dir(&fx.data).join(FILE).is_file());

        fx.uninstall(true);
        assert!(!local_skill_dir(&fx.data).exists());
        assert!(agy_other.is_dir());
    }
}
