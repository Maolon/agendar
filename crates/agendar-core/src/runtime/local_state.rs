use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::ProjectSlug;

pub const LOCK_WAIT: Duration = Duration::from_secs(5);

static LOCK_WAIT_MS: AtomicU64 = AtomicU64::new(LOCK_WAIT.as_millis() as u64);

pub fn set_lock_wait(wait: Duration) {
    let millis = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
    LOCK_WAIT_MS.store(millis, Ordering::Relaxed);
}

pub fn lock_wait() -> Duration {
    Duration::from_millis(LOCK_WAIT_MS.load(Ordering::Relaxed))
}

pub const MAX_LOCAL_JSON_BYTES: u64 = 1_048_576;

pub fn acquire_lock(path: &Path) -> Result<File> {
    acquire_lock_until(path, None)
}

pub fn acquire_lock_until(path: &Path, until: Option<Instant>) -> Result<File> {
    let file = open_lock_file(path)?;
    let mut deadline = Instant::now() + lock_wait();
    if let Some(until) = until {
        deadline = deadline.min(until);
    }
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(file),
            Err(error) if is_lock_contention(&error) => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(busy_error());
                }
                std::thread::sleep(Duration::from_millis(5).min(deadline - now));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn is_lock_contention(error: &std::io::Error) -> bool {
    is_contention_error(error, fs2::lock_contended_error().raw_os_error())
}

fn is_contention_error(error: &std::io::Error, contended_code: Option<i32>) -> bool {
    if error.kind() == std::io::ErrorKind::WouldBlock {
        return true;
    }
    match contended_code {
        Some(code) => error.raw_os_error() == Some(code),
        None => false,
    }
}

fn open_lock_file(path: &Path) -> Result<File> {
    match OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(path)
    {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let checked = leaf_identity(path)?;
            let file = open_existing_leaf(path)?;
            validate_lock_leaf(checked, &file)?;
            Ok(file)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct LockIdentity {
    serial: u64,
    index: u64,
}

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
struct LockIdentity {
    handle: same_file::Handle,
}

#[cfg(not(any(unix, windows)))]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct LockIdentity;

fn validate_lock_leaf(checked: LockIdentity, file: &File) -> Result<()> {
    if checked != handle_identity(file)? {
        return Err(alias_error());
    }
    Ok(())
}

fn alias_error() -> AgendarError {
    AgendarError::new(
        ErrorCode::Io,
        "Cannot lock local state: the lock file changed while it was opened.",
    )
    .with_detail("local_state_alias")
    .with_hint("Remove the swapped lock file and retry; locks live outside the Vault.")
}

fn symlink_error() -> AgendarError {
    AgendarError::validation_at(
        "/local-state",
        "local_state_symlink",
        "Local locks must not be symbolic links.",
    )
}

fn not_file_error() -> AgendarError {
    AgendarError::validation_at(
        "/local-state",
        "local_state_not_file",
        "Local locks must be regular files.",
    )
}

#[cfg(unix)]
fn leaf_identity(path: &Path) -> Result<LockIdentity> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(symlink_error());
    }
    if !metadata.is_file() {
        return Err(not_file_error());
    }
    Ok(identity_of(&metadata))
}

#[cfg(unix)]
fn open_existing_leaf(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => Ok(file),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => Err(symlink_error()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
fn handle_identity(file: &File) -> Result<LockIdentity> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(not_file_error());
    }
    Ok(identity_of(&metadata))
}

#[cfg(unix)]
fn identity_of(metadata: &fs::Metadata) -> LockIdentity {
    use std::os::unix::fs::MetadataExt as _;
    LockIdentity {
        serial: metadata.dev(),
        index: metadata.ino(),
    }
}

#[cfg(windows)]
fn leaf_identity(path: &Path) -> Result<LockIdentity> {
    let metadata = fs::symlink_metadata(path)?;
    if is_reparse_point(&metadata) {
        return Err(symlink_error());
    }
    if !metadata.is_file() {
        return Err(not_file_error());
    }
    let file = open_existing_leaf(path)?;
    handle_identity(&file)
}

#[cfg(windows)]
fn open_existing_leaf(path: &Path) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}

#[cfg(windows)]
fn handle_identity(file: &File) -> Result<LockIdentity> {
    let metadata = file.metadata()?;
    if is_reparse_point(&metadata) {
        return Err(symlink_error());
    }
    if !metadata.is_file() {
        return Err(not_file_error());
    }
    let handle = same_file::Handle::from_file(file.try_clone()?)?;
    Ok(LockIdentity { handle })
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(any(unix, windows)))]
fn leaf_identity(_path: &Path) -> Result<LockIdentity> {
    Err(unsupported_lock_error())
}

#[cfg(not(any(unix, windows)))]
fn open_existing_leaf(path: &Path) -> Result<File> {
    Ok(OpenOptions::new().read(true).write(true).open(path)?)
}

#[cfg(not(any(unix, windows)))]
fn handle_identity(_file: &File) -> Result<LockIdentity> {
    Err(unsupported_lock_error())
}

#[cfg(not(any(unix, windows)))]
fn unsupported_lock_error() -> AgendarError {
    AgendarError::new(
        ErrorCode::Unsupported,
        "Local locks need a file identity this platform does not expose.",
    )
    .with_detail("local_state_unsupported")
    .with_hint("Run Agendar on macOS, Linux or Windows.")
}

fn busy_error() -> AgendarError {
    AgendarError::new(ErrorCode::Busy, "Writer/index is busy.")
        .with_detail("lock_timeout")
        .with_hint("Retry shortly; another Agendar process holds the local lock.")
        .with_retryable(true)
}

pub fn write_json_atomic<T>(path: &Path, value: &T) -> Result<()>
where
    T: Serialize + ?Sized,
{
    let mut bytes = serde_json::to_vec(value).map_err(|error| {
        AgendarError::new(
            ErrorCode::Io,
            format!("Cannot serialize local state: {error}."),
        )
        .with_detail("local_state_serialize")
    })?;
    bytes.push(b'\n');
    write_bytes_atomic(path, &bytes)
}

pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| {
        AgendarError::new(
            ErrorCode::Io,
            "Cannot write local state without a parent directory.",
        )
        .with_detail("local_state_path")
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            AgendarError::new(ErrorCode::Io, "Local state path has no usable file name.")
                .with_detail("local_state_path")
        })?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", Ulid::generate()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    sync_dir(parent)
}

pub fn read_json_file<T>(path: &Path) -> Result<Option<T>>
where
    T: DeserializeOwned,
{
    let Some(value) = read_json_value(path)? else {
        return Ok(None);
    };
    let typed = serde_json::from_value(value).map_err(|error| {
        AgendarError::validation_at(
            "/local-state",
            "local_state_malformed",
            format!("Local state has an unexpected shape: {error}."),
        )
    })?;
    Ok(Some(typed))
}

pub fn read_json_value(path: &Path) -> Result<Option<serde_json::Value>> {
    read_json_value_bounded(path, MAX_LOCAL_JSON_BYTES)
}

pub(super) fn check_json_size(size: u64, limit: u64) -> Result<()> {
    if size > limit {
        return Err(AgendarError::validation_at(
            "/local-state",
            "local_state_too_large",
            "Local state exceeds the bounded journal size.",
        ));
    }
    Ok(())
}

pub(super) fn read_json_value_bounded(
    path: &Path,
    limit: u64,
) -> Result<Option<serde_json::Value>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        return Err(AgendarError::validation_at(
            "/local-state",
            "local_state_symlink",
            "Local state must not be a symbolic link.",
        ));
    }
    if !metadata.is_file() {
        return Err(AgendarError::validation_at(
            "/local-state",
            "local_state_not_file",
            "Local state must be a regular file.",
        ));
    }
    check_json_size(metadata.len(), limit)?;
    let bytes = fs::read(path)?;
    check_json_size(bytes.len() as u64, limit)?;
    let value = serde_json::from_slice(&bytes).map_err(|error| {
        AgendarError::validation_at(
            "/local-state",
            "local_state_malformed",
            format!("Local state is malformed JSON: {error}."),
        )
    })?;
    Ok(Some(value))
}

#[cfg(unix)]
pub fn sync_dir(path: &Path) -> Result<()> {
    let directory = File::open(path)?;
    match directory.sync_all() {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(unix))]
pub fn sync_dir(_path: &Path) -> Result<()> {
    Ok(())
}

pub fn ensure_dir(path: &Path) -> Result<bool> {
    let mut missing: Vec<&Path> = Vec::new();
    let mut existing = path;
    loop {
        match fs::symlink_metadata(existing) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(AgendarError::validation_at(
                        "/local-state",
                        "local_state_not_directory",
                        "Local state must be created inside ordinary directories.",
                    ));
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(existing);
                match existing.parent() {
                    Some(parent) if !parent.as_os_str().is_empty() => existing = parent,
                    _ => {
                        return Err(AgendarError::validation_at(
                            "/local-state",
                            "local_state_path",
                            "Local state path has no existing ancestor directory.",
                        ));
                    }
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
    if let Some(parent) = existing
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        sync_dir(parent)?;
    }
    for directory in missing.iter().rev() {
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(parent) = directory.parent() {
            sync_dir(parent)?;
        }
    }
    Ok(!missing.is_empty())
}

pub const CONFIG_VERSION: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub v: u8,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectSlug>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repos: BTreeMap<String, ProjectSlug>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex_bin: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            v: CONFIG_VERSION,
            revision: 0,
            vault: None,
            project: None,
            repos: BTreeMap::new(),
            codex_bin: None,
        }
    }
}

impl Config {
    pub fn load(data_root: &Path) -> Result<Option<Self>> {
        let Some(value) = read_json_value(&data_root.join("config.json"))? else {
            return Ok(None);
        };
        let version = value
            .get("v")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                AgendarError::validation_at(
                    "/config",
                    "config_missing_version",
                    "config.json has no version field.",
                )
            })?;
        if version != u64::from(CONFIG_VERSION) {
            return Err(AgendarError::new(
                ErrorCode::Unsupported,
                format!("Local config version {version} is not supported."),
            )
            .with_detail("config_version")
            .with_hint("Use the Agendar version that created this config file."));
        }
        let config: Config = serde_json::from_value(value).map_err(|error| {
            AgendarError::validation_at(
                "/config",
                "config_malformed",
                format!("config.json has an unexpected shape: {error}."),
            )
        })?;
        Ok(Some(config))
    }

    pub fn load_or_default(data_root: &Path) -> Result<Self> {
        Ok(Self::load(data_root)?.unwrap_or_default())
    }

    pub fn update<T>(data_root: &Path, action: impl FnOnce(&mut Config) -> Result<T>) -> Result<T> {
        let lock = acquire_lock(&data_root.join("config.lock"))?;
        let stored = Self::load(data_root)?;
        let mut config = stored.clone().unwrap_or_default();
        let value = action(&mut config)?;
        config.v = CONFIG_VERSION;
        if stored.as_ref() == Some(&config) {
            drop(lock);
            return Ok(value);
        }
        config.revision = config.revision.saturating_add(1);
        write_json_atomic(&data_root.join("config.json"), &config)?;
        drop(lock);
        Ok(value)
    }

    pub fn select(
        data_root: &Path,
        vault: Option<&Path>,
        project: Option<&ProjectSlug>,
    ) -> Result<()> {
        Self::update(data_root, |config| {
            if let Some(vault) = vault {
                config.vault = Some(vault.to_string_lossy().into_owned());
            }
            if let Some(project) = project {
                config.project = Some(project.clone());
            }
            Ok(())
        })
    }

    pub fn map_repo(data_root: &Path, repo: &Path, project: &ProjectSlug) -> Result<()> {
        let canonical = repo.canonicalize().map_err(|_error| {
            AgendarError::new(ErrorCode::Context, "The harness repository was not found.")
                .with_detail("missing_repo")
                .with_hint("Pass an existing local repository path.")
                .with_retryable(false)
        })?;
        if !canonical.is_dir() {
            return Err(AgendarError::validation_at(
                "/repo",
                "not_a_directory",
                "The harness repository must be a directory.",
            ));
        }
        refuse_broad_link(&canonical, home_folder().as_deref())?;
        let key = canonical.to_string_lossy().into_owned();
        Self::update(data_root, |config| {
            config.repos.insert(key, project.clone());
            Ok(())
        })
    }

    pub fn project_for_cwd(&self, cwd: &Path) -> Option<ProjectSlug> {
        let canonical = cwd.canonicalize().ok()?;
        self.project_for_path(&canonical).or_else(|| {
            let (worktree, main) = linked_worktree(&canonical)?;
            let inside = canonical.strip_prefix(&worktree).ok()?;
            self.project_for_path(&main.join(inside))
        })
    }

    pub fn project_for_path_lexical(&self, cwd: &Path) -> Option<ProjectSlug> {
        let cwd = normalize_lexical_path(cwd);
        self.repos
            .iter()
            .filter_map(|(root, project)| {
                let root = normalize_lexical_path(Path::new(root));
                cwd.starts_with(&root)
                    .then_some((root.components().count(), project.clone()))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, project)| project)
    }

    fn project_for_path(&self, path: &Path) -> Option<ProjectSlug> {
        self.repos
            .iter()
            .filter_map(|(root, project)| {
                let root = PathBuf::from(root);
                path.starts_with(&root)
                    .then_some((root.components().count(), project.clone()))
            })
            .max_by_key(|(depth, _)| *depth)
            .map(|(_, project)| project)
    }
}

fn home_folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))?;
    PathBuf::from(home).canonicalize().ok()
}

fn refuse_broad_link(canonical: &Path, home: Option<&Path>) -> Result<()> {
    let is_root = canonical.parent().is_none();
    let is_home = home.is_some_and(|home| home == canonical);
    if !is_root && !is_home {
        return Ok(());
    }
    let what = if is_root {
        "the filesystem root"
    } else {
        "your home folder"
    };
    Err(AgendarError::new(
        ErrorCode::Usage,
        format!("Refusing to link {what} as a repository: every unlinked repository below it would report into this project."),
    )
    .with_detail(if is_root { "repo_is_root" } else { "repo_is_home" })
    .with_hint("Link the repository folder itself (the folder that holds .git).")
    .with_retryable(false))
}

const PRIVATE_ALIASES: &[&str] = &["var", "tmp", "etc"];

#[cfg(windows)]
fn without_verbatim_disk(path: &Path) -> PathBuf {
    path.to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .map_or_else(|| path.to_path_buf(), PathBuf::from)
}

pub fn normalize_lexical_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    let path = &*without_verbatim_disk(path);
    let mut parts: Vec<Component<'_>> = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(component),
            },
            other => parts.push(other),
        }
    }
    if let [
        Component::RootDir,
        Component::Normal(private),
        Component::Normal(alias),
        ..,
    ] = parts.as_slice()
        && *private == "private"
        && PRIVATE_ALIASES.iter().any(|name| alias == name)
    {
        parts.remove(1);
    }
    let normalized: PathBuf = parts.into_iter().map(Component::as_os_str).collect();
    if normalized.as_os_str().is_empty() && !path.as_os_str().is_empty() {
        return PathBuf::from(".");
    }
    normalized
}

fn git_entry(path: &Path) -> Option<(PathBuf, PathBuf)> {
    path.ancestors().find_map(|folder| {
        let entry = folder.join(".git");
        fs::symlink_metadata(&entry)
            .ok()
            .map(|_| (folder.to_path_buf(), entry))
    })
}

fn gitdir_of(folder: &Path, file: &Path) -> Option<PathBuf> {
    let metadata = fs::metadata(file).ok()?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    folder.join(target).canonicalize().ok()
}

fn linked_worktree(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let (worktree, entry) = git_entry(path)?;
    let gitdir = gitdir_of(&worktree, &entry)?;
    let common = fs::read_to_string(gitdir.join("commondir"))
        .ok()
        .and_then(|text| {
            let relative = text.lines().next()?.trim().to_owned();
            gitdir.join(relative).canonicalize().ok()
        })
        .or_else(|| {
            gitdir
                .ancestors()
                .find(|folder| folder.file_name().is_some_and(|name| name == ".git"))
                .map(Path::to_path_buf)
        })?;
    if common.file_name().is_none_or(|name| name != ".git") {
        return None;
    }
    let main = common.parent()?.canonicalize().ok()?;
    (main != worktree).then_some((worktree, main))
}

pub fn worktree_label(cwd: &Path) -> Option<String> {
    let canonical = cwd.canonicalize().ok()?;
    let (root, entry) = git_entry(&canonical)?;
    let gitdir = if fs::metadata(&entry).ok()?.is_dir() {
        entry
    } else {
        gitdir_of(&root, &entry)?
    };
    let branch = fs::read_to_string(gitdir.join("HEAD"))
        .ok()
        .and_then(|head| {
            head.lines()
                .next()?
                .strip_prefix("ref: refs/heads/")
                .map(|branch| branch.trim().to_owned())
        });
    let folder = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    branch
        .into_iter()
        .chain(folder)
        .map(|label| {
            label
                .chars()
                .take(crate::model::MAX_OBSERVED_LABEL_CHARS)
                .collect::<String>()
        })
        .find(|label| crate::model::is_safe_worktree_label(label))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().expect("temporary directory")
    }

    #[cfg(windows)]
    #[test]
    fn a_canonical_folder_equals_the_plain_path_an_agent_reports() {
        assert_eq!(
            normalize_lexical_path(Path::new(r"\\?\C:\work\repo")),
            PathBuf::from(r"C:\work\repo")
        );
        assert_eq!(
            normalize_lexical_path(Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
    }

    #[test]
    fn the_longest_linked_repo_prefix_wins_and_siblings_do_not_match() {
        let root = root();
        let parent = root.path().join("repo");
        let child = parent.join("nested");
        let sibling = root.path().join("repo-other");
        fs::create_dir_all(&child).expect("nested repo");
        fs::create_dir_all(&sibling).expect("sibling repo");
        let parent_project = ProjectSlug::parse("parent").expect("slug");
        let child_project = ProjectSlug::parse("child").expect("slug");
        Config::map_repo(root.path(), &parent, &parent_project).expect("parent link");
        Config::map_repo(root.path(), &child, &child_project).expect("child link");

        let config = Config::load(root.path()).expect("config").expect("present");
        assert_eq!(
            config.project_for_cwd(&child).as_ref(),
            Some(&child_project),
            "the nested link is the longest prefix"
        );
        assert_eq!(
            config.project_for_cwd(&parent).as_ref(),
            Some(&parent_project)
        );
        assert_eq!(
            config.project_for_cwd(&sibling),
            None,
            "a sibling with a shared string prefix is not inside the link"
        );
    }

    #[test]
    fn the_home_folder_and_the_filesystem_root_cannot_be_linked() {
        let root = root();
        let home = root.path().join("home").join("someone");
        let repo = home.join("code").join("repo");
        fs::create_dir_all(&repo).expect("repo");
        let home = home.canonicalize().expect("canonical home");
        let repo = repo.canonicalize().expect("canonical repo");

        let error = refuse_broad_link(&home, Some(&home)).expect_err("home refused");
        assert_eq!(error.code(), ErrorCode::Usage);
        assert_eq!(error.code().as_str(), "E_USAGE");
        let filesystem_root = repo.ancestors().last().expect("root").to_path_buf();
        let error = refuse_broad_link(&filesystem_root, Some(&home)).expect_err("root refused");
        assert_eq!(error.code(), ErrorCode::Usage);
        refuse_broad_link(&repo, Some(&home)).expect("a repository below home is fine");
        refuse_broad_link(&repo, None).expect("no home known");

        let project = ProjectSlug::parse("everything").expect("slug");
        let error = Config::map_repo(root.path(), &filesystem_root, &project)
            .expect_err("root link refused");
        assert_eq!(error.code(), ErrorCode::Usage);
        assert!(
            Config::load(root.path())
                .expect("config")
                .is_none_or(|config| config.repos.is_empty())
        );
    }

    #[test]
    fn lexical_normalization_never_touches_the_filesystem() {
        let cases = [
            ("/work/app/", "/work/app"),
            ("/work//app/./src/..", "/work/app"),
            ("/work/app/../../..", "/"),
            ("/private/var/folders/x/repo", "/var/folders/x/repo"),
            ("/private/tmp/repo/", "/tmp/repo"),
            ("/private/etc", "/etc"),
            ("/private/home/a", "/private/home/a"),
            ("/var/private/var", "/var/private/var"),
            ("work/../../app", "../app"),
            ("./", "."),
        ];
        for (raw, normalized) in cases {
            assert_eq!(
                normalize_lexical_path(Path::new(raw)),
                PathBuf::from(normalized),
                "{raw}"
            );
        }
    }

    #[test]
    fn a_lexical_project_match_needs_no_folder_on_disk() {
        let parent = ProjectSlug::parse("parent").expect("slug");
        let child = ProjectSlug::parse("child").expect("slug");
        let config = Config {
            repos: [
                ("/private/var/folders/q/repo".to_owned(), parent.clone()),
                (
                    "/private/var/folders/q/repo/nested/".to_owned(),
                    child.clone(),
                ),
            ]
            .into_iter()
            .collect(),
            ..Config::default()
        };
        let lookup = |path: &str| config.project_for_path_lexical(Path::new(path));
        assert_eq!(lookup("/var/folders/q/repo/src").as_ref(), Some(&parent));
        assert_eq!(lookup("/var/folders/q/repo/").as_ref(), Some(&parent));
        assert_eq!(
            lookup("/var/folders/q/repo/nested/deep").as_ref(),
            Some(&child),
            "the deepest root wins"
        );
        assert_eq!(
            lookup("/var/folders/q/repo/nested/../src").as_ref(),
            Some(&parent)
        );
        assert_eq!(lookup("/var/folders/q/repo-other"), None, "a sibling");
        assert_eq!(lookup("/var/folders/q"), None, "a parent is not inside");
        assert_eq!(lookup("/"), None);
    }

    fn fake_worktree(main: &Path, worktree: &Path, name: &str, branch: &str) {
        let gitdir = main.join(".git").join("worktrees").join(name);
        fs::create_dir_all(&gitdir).expect("worktree gitdir");
        fs::create_dir_all(main.join("src")).expect("main tree");
        fs::write(main.join(".git").join("HEAD"), "ref: refs/heads/main\n").expect("head");
        fs::create_dir_all(worktree.join("src")).expect("worktree");
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .expect("worktree .git file");
        fs::write(gitdir.join("commondir"), "../..\n").expect("commondir");
        fs::write(gitdir.join("HEAD"), format!("ref: refs/heads/{branch}\n")).expect("head");
    }

    #[test]
    fn a_linked_worktree_inside_the_repo_resolves_to_its_project() {
        let root = root();
        let main = root.path().join("repo");
        let worktree = main.join(".worktrees").join("foo");
        fake_worktree(&main, &worktree, "foo", "feat/foo");
        let project = ProjectSlug::parse("demo").expect("slug");
        Config::map_repo(root.path(), &main, &project).expect("link");
        let config = Config::load(root.path()).expect("config").expect("present");

        assert_eq!(config.project_for_cwd(&worktree.join("src")), Some(project));
        assert_eq!(
            worktree_label(&worktree.join("src")).as_deref(),
            Some("feat/foo")
        );
        assert_eq!(worktree_label(&main).as_deref(), Some("main"));
    }

    #[test]
    fn an_external_sibling_worktree_resolves_to_its_project() {
        let root = root();
        let main = root.path().join("repo");
        let worktree = root.path().join("repo-feature");
        fake_worktree(&main, &worktree, "repo-feature", "feature");
        let other = root.path().join("unrelated");
        fs::create_dir_all(&other).expect("unrelated");
        let project = ProjectSlug::parse("demo").expect("slug");
        Config::map_repo(root.path(), &main, &project).expect("link");
        let config = Config::load(root.path()).expect("config").expect("present");

        assert_eq!(config.project_for_cwd(&worktree.join("src")), Some(project));
        assert_eq!(config.project_for_cwd(&other), None);

        let sub = ProjectSlug::parse("sub").expect("slug");
        let config = Config {
            repos: [(
                main.join("src")
                    .canonicalize()
                    .expect("src")
                    .to_string_lossy()
                    .into_owned(),
                sub.clone(),
            )]
            .into(),
            ..Config::default()
        };
        assert_eq!(config.project_for_cwd(&worktree.join("src")), Some(sub));
        assert_eq!(config.project_for_cwd(&worktree), None);
    }

    #[test]
    fn a_worktree_label_is_never_a_path() {
        let root = root();
        let main = root.path().join("repo");
        let worktree = root.path().join("wt");
        fake_worktree(&main, &worktree, "wt", "feat/x");
        let gitdir = main.join(".git").join("worktrees").join("wt");
        fs::write(gitdir.join("HEAD"), "0123456789abcdef\n").expect("detached");
        assert_eq!(worktree_label(&worktree).as_deref(), Some("wt"));
        fs::write(
            gitdir.join("HEAD"),
            format!("ref: refs/heads/{}\n", "b".repeat(100)),
        )
        .expect("long");
        let label = worktree_label(&worktree).expect("label");
        assert_eq!(
            label.chars().count(),
            crate::model::MAX_OBSERVED_LABEL_CHARS
        );
        assert!(!label.starts_with('/'));
        let plain = root.path().join("plain");
        fs::create_dir_all(&plain).expect("plain");
        if git_entry(&plain.canonicalize().expect("plain")).is_none() {
            assert_eq!(worktree_label(&plain), None);
        }
    }

    #[test]
    fn an_update_that_changes_nothing_keeps_the_revision() {
        let root = root();
        let repo = root.path().join("repo");
        fs::create_dir_all(&repo).expect("repo");
        let vault = root.path().join("vault");
        let project = ProjectSlug::parse("demo").expect("slug");
        Config::select(root.path(), Some(&vault), Some(&project)).expect("select");
        Config::map_repo(root.path(), &repo, &project).expect("link");
        let before = Config::load(root.path()).expect("config").expect("present");

        Config::select(root.path(), Some(&vault), Some(&project)).expect("select again");
        Config::map_repo(root.path(), &repo, &project).expect("link again");
        let after = Config::load(root.path()).expect("config").expect("present");
        assert_eq!(
            after.revision, before.revision,
            "no-op updates write nothing"
        );

        let other = ProjectSlug::parse("other").expect("slug");
        Config::select(root.path(), None, Some(&other)).expect("select another");
        let changed = Config::load(root.path()).expect("config").expect("present");
        assert_eq!(
            changed.revision,
            before.revision + 1,
            "a real change still bumps it"
        );
    }

    #[test]
    fn lock_contention_is_recognised_by_kind_or_platform_code() {
        assert!(is_lock_contention(&std::io::Error::from(
            std::io::ErrorKind::WouldBlock
        )));
        assert!(is_lock_contention(&fs2::lock_contended_error()));

        assert!(!is_lock_contention(&std::io::Error::from(
            std::io::ErrorKind::PermissionDenied
        )));
        assert!(!is_lock_contention(&std::io::Error::from_raw_os_error(2)));

        let uncategorized = std::io::Error::from_raw_os_error(33);
        assert_ne!(uncategorized.kind(), std::io::ErrorKind::WouldBlock);
        assert!(is_contention_error(&uncategorized, Some(33)));

        assert!(!is_contention_error(
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            Some(33)
        ));
        assert!(!is_contention_error(
            &std::io::Error::from_raw_os_error(2),
            Some(33)
        ));
        assert!(!is_contention_error(&uncategorized, None));
    }

    #[test]
    fn reopening_an_unchanged_lock_leaf_is_accepted() {
        let root = root();
        let path = root.path().join("writer.lock");
        let first = open_lock_file(&path).expect("create lock");
        drop(first);

        let checked = leaf_identity(&path).expect("checked leaf");
        let reopened = open_existing_leaf(&path).expect("reopen leaf");
        validate_lock_leaf(checked, &reopened).expect("the same leaf is the same lock");
        drop(reopened);

        open_lock_file(&path).expect("reopen through the lock primitive");
    }

    #[test]
    fn a_leaf_exchanged_for_another_file_is_refused() {
        let root = root();
        let path = root.path().join("writer.lock");
        fs::write(&path, b"").expect("lock leaf");
        let held = File::open(&path).expect("hold the original leaf");
        let checked = leaf_identity(&path).expect("checked leaf");

        let replacement = root.path().join("operator.jsonl");
        fs::write(&replacement, b"{\"v\":1}\n").expect("event file");
        fs::rename(&replacement, &path).expect("exchange the leaf");

        let reopened = open_existing_leaf(&path).expect("the replacement is a regular file");
        let error = validate_lock_leaf(checked, &reopened)
            .expect_err("the exchanged leaf is not the checked lock");
        assert_eq!(error.code(), ErrorCode::Io);
        assert_eq!(error.detail(), Some("local_state_alias"));
        drop(reopened);
        drop(held);
    }

    #[cfg(unix)]
    #[test]
    fn a_leaf_exchanged_for_a_symlink_is_refused_without_following_it() {
        use std::os::unix::fs::symlink;

        let root = root();
        let path = root.path().join("writer.lock");
        fs::write(&path, b"").expect("lock leaf");
        let checked = leaf_identity(&path).expect("checked leaf");

        let target = root.path().join("operator.jsonl");
        fs::write(&target, b"{\"v\":1}\n").expect("event file");
        fs::remove_file(&path).expect("remove the leaf");
        symlink(&target, &path).expect("exchange the leaf for a symlink");

        let error = open_existing_leaf(&path).expect_err("the symlink leaf is refused");
        assert_eq!(error.code(), ErrorCode::Validation);
        assert_eq!(error.detail(), Some("local_state_symlink"));
        let error = leaf_identity(&path).expect_err("a symlink leaf is never a lock");
        assert_eq!(error.detail(), Some("local_state_symlink"));
        let error = open_lock_file(&path).expect_err("the public lock primitive refuses it");
        assert_eq!(error.code(), ErrorCode::Validation);
        let _ = checked;
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_opened_for_syncing_is_an_error() {
        use std::os::unix::fs::PermissionsExt;

        let root = root();
        let directory = root.path().join("unreadable");
        fs::create_dir(&directory).expect("directory");
        let mut permissions = fs::metadata(&directory).expect("metadata").permissions();
        permissions.set_mode(0o333);
        fs::set_permissions(&directory, permissions).expect("withhold read access");

        let result = sync_dir(&directory);

        let mut permissions = fs::metadata(&directory).expect("metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&directory, permissions).expect("restore access");

        let error = result.expect_err("a durability check that cannot run is not a pass");
        assert_eq!(error.code(), ErrorCode::Io);
        sync_dir(&directory).expect("the restored directory syncs");
    }

    #[cfg(unix)]
    #[test]
    fn a_retry_re_syncs_an_already_visible_component_before_accepting_descendants() {
        use std::os::unix::fs::PermissionsExt;

        let root = root();
        let parent = root.path().join("projects");
        fs::create_dir(&parent).expect("parent");
        let mut permissions = fs::metadata(&parent).expect("metadata").permissions();
        permissions.set_mode(0o333);
        fs::set_permissions(&parent, permissions).expect("withhold read access");

        let child = parent.join("visible").join("child");
        let error = ensure_dir(&child).expect_err("the visible entry cannot be synced");
        assert_eq!(error.code(), ErrorCode::Io);
        assert!(parent.join("visible").is_dir());

        let error = ensure_dir(&child).expect_err("the retry re-syncs the visible entry");
        assert_eq!(error.code(), ErrorCode::Io);

        let mut permissions = fs::metadata(&parent).expect("metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&parent, permissions).expect("restore access");

        assert!(ensure_dir(&child).expect("created after restoring access"));
        assert!(child.is_dir());
        assert!(!ensure_dir(&child).expect("already exists"));
    }
}
