use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{AgendarError, ErrorCode, Result};
use crate::model::VaultId;
use crate::vault::paths::{Vault, validate_overlay_root};

use super::local_state::ensure_dir;

pub const OVERLAY_DIR_ENV: &str = "AGENDAR_OVERLAY_DIR";

pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return rest.to_owned();
    }
    text.into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPaths {
    data_root: PathBuf,
}

impl LocalPaths {
    pub fn new(data_root: impl AsRef<Path>) -> Result<Self> {
        let resolved =
            resolve_directory(data_root.as_ref(), "/data-dir", "The local data directory")?;
        Ok(Self {
            data_root: resolved,
        })
    }

    pub fn default_data_root() -> Result<PathBuf> {
        let base = directories::BaseDirs::new().ok_or_else(|| {
            AgendarError::new(
                ErrorCode::Context,
                "No OS application data directory is available.",
            )
            .with_hint("Set AGENDAR_DATA_DIR to a writable directory.")
        })?;
        Ok(base.data_dir().join("dev.agendar.app"))
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub fn identity_path(&self) -> PathBuf {
        self.data_root.join("identity.json")
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_root.join("config.json")
    }

    pub fn preferences_path(&self) -> PathBuf {
        self.data_root.join("preferences.json")
    }

    pub fn vault_local_dir(&self, vault: &VaultId) -> PathBuf {
        self.data_root.join("vaults").join(vault.as_str())
    }

    pub fn locks_dir(&self, vault: &VaultId) -> PathBuf {
        self.vault_local_dir(vault).join("locks")
    }

    pub fn pending_dir(&self, vault: &VaultId) -> PathBuf {
        self.vault_local_dir(vault).join("pending")
    }

    pub fn tmp_dir(&self, vault: &VaultId) -> PathBuf {
        self.vault_local_dir(vault).join("tmp")
    }

    pub fn runtime_path(&self, vault: &VaultId) -> PathBuf {
        self.vault_local_dir(vault).join("runtime.sqlite")
    }

    pub fn index_path(&self, vault: &VaultId) -> PathBuf {
        self.vault_local_dir(vault).join("index.sqlite")
    }

    pub fn peer_cache_dir(&self, vault: &VaultId) -> PathBuf {
        self.data_root.join("peer-cache").join(vault.as_str())
    }

    pub fn resolve_overlay_root(&self, vault: &Vault) -> Result<Option<PathBuf>> {
        if let Some(env_path) = std::env::var_os(OVERLAY_DIR_ENV)
            && !env_path.is_empty()
        {
            return Ok(Some(validate_overlay_root(
                vault.root(),
                Path::new(&env_path),
            )?));
        }
        let default_dir = self.peer_cache_dir(vault.id());
        Ok(Some(validate_overlay_root(vault.root(), &default_dir)?))
    }

    pub fn validate_against_vault_root(&self, vault_root: &Path) -> Result<()> {
        let vault = canonical_existing_directory(vault_root, "Vault")?;
        self.check_separation(&vault)
    }

    pub fn validate_against_vault_selection(&self, vault_root: &Path) -> Result<()> {
        let vault = resolve_directory(vault_root, "/vault", "The Vault")?;
        self.check_separation(&vault)
    }

    pub fn validate_not_a_vault(&self) -> Result<()> {
        if crate::vault::contains_vault_manifest(&self.data_root) {
            return Err(separation_error(
                "The local data directory must not be a Vault.",
            ));
        }
        Ok(())
    }

    fn check_separation(&self, vault: &Path) -> Result<()> {
        if self.data_root == vault {
            return Err(separation_error(
                "The Vault and the local data directory must be different directories.",
            ));
        }
        if self.data_root.starts_with(vault) {
            return Err(separation_error(
                "The local data directory must not be inside the Vault.",
            ));
        }
        if vault.starts_with(&self.data_root) {
            return Err(separation_error(
                "The Vault must not be inside the local data directory.",
            ));
        }
        Ok(())
    }

    pub fn ensure_layout(&self, vault_root: &Path, vault_id: &VaultId) -> Result<LocalLayout> {
        self.validate_against_vault_root(vault_root)?;
        let vault_path = canonical_existing_directory(vault_root, "Vault")?;
        ensure_dir(&self.data_root)?;
        if self.data_root.canonicalize()? != self.data_root {
            return Err(AgendarError::validation_at(
                "/data-dir",
                "local_state_outside_data_root",
                "The local data directory changed while it was being created.",
            ));
        }
        let layout = LocalLayout {
            vault_local: self.vault_local_dir(vault_id),
            locks: self.locks_dir(vault_id),
            pending: self.pending_dir(vault_id),
            tmp: self.tmp_dir(vault_id),
        };
        for directory in [
            &layout.vault_local,
            &layout.locks,
            &layout.pending,
            &layout.tmp,
        ] {
            create_dir_checked(directory, &self.data_root, &vault_path)?;
        }
        Ok(layout)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalLayout {
    pub vault_local: PathBuf,
    pub locks: PathBuf,
    pub pending: PathBuf,
    pub tmp: PathBuf,
}

fn separation_error(message: &str) -> AgendarError {
    AgendarError::validation_at("/data-dir", "vault_data_separation", message)
        .with_hint("Choose disjoint Vault and data-directory paths, then retry.")
}

fn canonical_existing_directory(path: &Path, what: &str) -> Result<PathBuf> {
    let metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AgendarError::new(ErrorCode::NotFound, format!("{what} was not found."))
                .with_detail("missing_directory")
                .with_hint(format!(
                    "Run `{} init` or supply an existing path.",
                    crate::service::cli_token()
                ))
        } else {
            AgendarError::from(error)
        }
    })?;
    if !metadata.is_dir() {
        return Err(AgendarError::validation_at(
            "/data-dir",
            "not_a_directory",
            format!("{what} must be a directory."),
        ));
    }
    Ok(path.canonicalize()?)
}

fn resolve_directory(path: &Path, field: &str, what: &str) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(AgendarError::validation_at(
            field,
            "empty_path",
            format!("{what} must not be empty."),
        ));
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };

    let mut prefix = absolute.clone();
    let mut missing: Vec<OsString> = Vec::new();
    loop {
        match fs::symlink_metadata(&prefix) {
            Ok(_) => {
                let canonical = prefix.canonicalize()?;
                if !canonical.is_dir() {
                    return Err(AgendarError::validation_at(
                        field,
                        "not_a_directory",
                        format!("{what} must be a directory."),
                    ));
                }
                let mut resolved = canonical;
                for component in missing.iter().rev() {
                    let text = component.to_string_lossy();
                    if text.is_empty() || text == "." || text == ".." {
                        return Err(AgendarError::validation_at(
                            field,
                            "invalid_path",
                            format!("{what} must not contain `.` or `..` components."),
                        ));
                    }
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = prefix.file_name() else {
                    return Err(AgendarError::validation_at(
                        field,
                        "invalid_path",
                        format!("{what} has no existing ancestor."),
                    ));
                };
                missing.push(name.to_os_string());
                if !prefix.pop() {
                    return Err(AgendarError::validation_at(
                        field,
                        "invalid_path",
                        format!("{what} has no existing ancestor."),
                    ));
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn create_dir_checked(directory: &Path, data_root: &Path, vault: &Path) -> Result<()> {
    let existing = nearest_existing(directory)?;
    let canonical_existing = existing.canonicalize()?;
    if !canonical_existing.is_dir() {
        return Err(AgendarError::validation_at(
            "/data-dir",
            "not_a_directory",
            "A local data path component is not a directory.",
        ));
    }
    if !canonical_existing.starts_with(data_root) {
        return Err(AgendarError::validation_at(
            "/data-dir",
            "local_state_outside_data_root",
            "Local state must stay inside the selected data directory.",
        ));
    }
    if canonical_existing == vault || canonical_existing.starts_with(vault) {
        return Err(separation_error(
            "The local data directory resolves inside the Vault.",
        ));
    }

    ensure_dir(directory)?;
    let canonical = directory.canonicalize()?;
    if !canonical.starts_with(data_root) {
        return Err(AgendarError::validation_at(
            "/data-dir",
            "local_state_outside_data_root",
            "Local state must stay inside the selected data directory.",
        ));
    }
    if canonical == vault || canonical.starts_with(vault) {
        return Err(separation_error(
            "The local data directory resolves inside the Vault.",
        ));
    }
    Ok(())
}

fn nearest_existing(path: &Path) -> Result<PathBuf> {
    let mut current = path.to_path_buf();
    loop {
        match fs::symlink_metadata(&current) {
            Ok(_) => return Ok(current),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !current.pop() {
                    return Err(AgendarError::validation_at(
                        "/data-dir",
                        "invalid_path",
                        "The local data path has no existing ancestor.",
                    ));
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod display_tests {
    use std::path::Path;

    use super::display_path;

    #[test]
    fn verbatim_windows_paths_read_as_plain_paths() {
        assert_eq!(
            display_path(Path::new(r"\\?\C:\Users\a\vault")),
            r"C:\Users\a\vault"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\host\share\vault")),
            r"\\host\share\vault"
        );
        assert_eq!(
            display_path(Path::new(r"\\?\GLOBALROOT\x")),
            r"\\?\GLOBALROOT\x"
        );
        assert_eq!(display_path(Path::new("/Users/a/vault")), "/Users/a/vault");
    }
}
