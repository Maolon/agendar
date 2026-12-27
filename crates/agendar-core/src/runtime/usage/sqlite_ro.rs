use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};

pub const DEFAULT_BUDGET: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Wal,
    Immutable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    size: u64,
    mtime_ms: i64,
    inode: u64,
}

fn identity(path: &Path) -> Option<Identity> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    Some(Identity {
        size: meta.len(),
        mtime_ms: meta.modified().ok().and_then(super::system_ms)?,
        inode,
    })
}

pub fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

pub struct ReadOnlyDb {
    pub conn: Connection,
    pub mode: Mode,
    path: PathBuf,
    before: Option<Identity>,
    deadline: std::sync::Arc<std::sync::Mutex<Instant>>,
}

pub enum Opened {
    Db(ReadOnlyDb),
    Busy,
    Failed,
}

pub fn uri(path: &Path, query: &str) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(text.len() + 16);
    if !text.starts_with('/') {
        encoded.push('/');
    }
    for ch in text.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            '?' => encoded.push_str("%3f"),
            '#' => encoded.push_str("%23"),
            ' ' => encoded.push_str("%20"),
            _ => encoded.push(ch),
        }
    }
    format!("file:{encoded}?{query}")
}

fn flags() -> OpenFlags {
    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX
}

pub fn open(path: &Path) -> Opened {
    if !path.is_file() {
        return Opened::Failed;
    }
    let wal = sidecar(path, "-wal").exists();
    let shm = sidecar(path, "-shm").exists();
    let (mode, query) = match (wal, shm) {
        (true, true) => (Mode::Wal, "mode=ro&readonly_shm=1"),
        (false, _) => (Mode::Immutable, "mode=ro&immutable=1"),
        (true, false) => return Opened::Busy,
    };
    let before = identity(path);
    let Ok(conn) = Connection::open_with_flags(uri(path, query), flags()) else {
        return Opened::Failed;
    };
    if conn.busy_timeout(Duration::ZERO).is_err() {
        return Opened::Failed;
    }
    let deadline = std::sync::Arc::new(std::sync::Mutex::new(Instant::now() + DEFAULT_BUDGET));
    let watched = deadline.clone();
    let mut conn = conn;
    let _ = conn.progress_handler(
        1000,
        Some(move || {
            watched
                .lock()
                .map_or(true, |deadline| Instant::now() > *deadline)
        }),
    );
    Opened::Db(ReadOnlyDb {
        conn,
        mode,
        path: path.to_path_buf(),
        before,
        deadline,
    })
}

impl ReadOnlyDb {
    pub fn limit(&self, budget: Duration) {
        if let Ok(mut deadline) = self.deadline.lock() {
            *deadline = Instant::now() + budget;
        }
    }

    pub fn stable(&self) -> bool {
        match self.mode {
            Mode::Wal => true,
            Mode::Immutable => {
                !sidecar(&self.path, "-wal").exists()
                    && self.before.is_some()
                    && identity(&self.path) == self.before
            }
        }
    }
}
