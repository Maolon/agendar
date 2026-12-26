use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use agendar_core::index::source_reads::{content_not_local, placeholder_bits};
use agendar_core::runtime::LocalPaths;
use agendar_core::vault::paths::{Vault, contained_path, validate_overlay_root};

use crate::Result;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GcReport {
    pub removed_segments: usize,
    pub removed_blobs: usize,
    pub retained_files: usize,
}

pub fn run_overlay_gc(vault: &Vault, peer_cache_dir: &Path) -> Result<GcReport> {
    let validated_cache = validate_overlay_root(vault.root(), peer_cache_dir)?;
    if !validated_cache.exists() {
        return Ok(GcReport::default());
    }
    let projects_dir = validated_cache.join("projects");
    if !projects_dir.is_dir() {
        return Ok(GcReport::default());
    }

    let mut report = GcReport::default();
    walk_and_gc(vault.root(), &projects_dir, "projects", &mut report)?;
    prune_empty_dirs(&projects_dir);
    Ok(report)
}

fn walk_and_gc(
    vault_root: &Path,
    dir: &Path,
    rel_prefix: &str,
    report: &mut GcReport,
) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };

    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = format!("{rel_prefix}/{name}");
        if meta.is_dir() {
            walk_and_gc(vault_root, &path, &rel, report)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }

        let is_blob = rel.contains("/blobs/");
        let is_segment = name.ends_with(".jsonl") && !is_blob;
        if !is_blob && !is_segment {
            continue;
        }

        let Ok(vault_path) = contained_path(vault_root, &rel) else {
            report.retained_files += 1;
            continue;
        };
        if is_blob && vault_blob_evicted(&vault_path) {
            let _ = fs::remove_file(&path);
            report.removed_blobs += 1;
            continue;
        }
        let Ok(vault_meta) = fs::symlink_metadata(&vault_path) else {
            report.retained_files += 1;
            continue;
        };
        if vault_meta.file_type().is_symlink() || !vault_meta.is_file() {
            report.retained_files += 1;
            continue;
        }
        if is_unmaterialized_placeholder(&vault_meta) {
            report.retained_files += 1;
            continue;
        }

        let cache_len = meta.len();
        let vault_len = vault_meta.len();
        if is_segment {
            if vault_len >= cache_len
                && hash_prefix(&path, cache_len)? == hash_prefix(&vault_path, cache_len)?
            {
                let _ = fs::remove_file(&path);
                report.removed_segments += 1;
            } else {
                report.retained_files += 1;
            }
        } else if is_blob {
            if vault_len == cache_len
                && hash_prefix(&path, cache_len)? == hash_prefix(&vault_path, cache_len)?
            {
                let _ = fs::remove_file(&path);
                report.removed_blobs += 1;
            } else {
                report.retained_files += 1;
            }
        }
    }
    Ok(())
}

pub fn purge_peer_cache(local: &LocalPaths) -> Result<usize> {
    local.validate_not_a_vault()?;
    let root = local.data_root().join("peer-cache");
    let vaults = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let mut removed = 0;
    for vault_dir in vaults {
        let vault_dir = vault_dir?.path();
        let Ok(meta) = fs::symlink_metadata(&vault_dir) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&vault_dir)? {
            let path = entry?.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                fs::remove_dir_all(&path)?;
            } else {
                fs::remove_file(&path)?;
            }
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn hash_prefix(path: &Path, len: u64) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut remaining = len;
    let mut buf = [0u8; 32 * 1024];
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "file truncated while hashing prefix",
            )
            .into());
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(hex::encode(hasher.finalize()))
}

fn prune_empty_dirs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            prune_empty_dirs(&path);
            let _ = fs::remove_dir(&path);
        }
    }
}

fn is_unmaterialized_placeholder(meta: &fs::Metadata) -> bool {
    content_not_local(placeholder_bits(meta))
}

fn vault_blob_evicted(vault_path: &Path) -> bool {
    match fs::symlink_metadata(vault_path) {
        Ok(meta) => {
            !meta.file_type().is_symlink() && meta.is_file() && is_unmaterialized_placeholder(&meta)
        }
        Err(_) => {
            let Some(name) = vault_path.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            let stub = vault_path.with_file_name(format!(".{name}.icloud"));
            fs::symlink_metadata(stub).is_ok_and(|meta| meta.is_file())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault_and_cache(root: &Path) -> (Vault, std::path::PathBuf) {
        let vault_root = root.join("vault");
        fs::create_dir_all(&vault_root).expect("vault dir");
        let mut ids = agendar_core::vault::writer::UlidIdSource;
        let vault = Vault::init(
            &vault_root,
            &agendar_core::vault::writer::SystemClock,
            &mut ids,
        )
        .expect("init vault");
        let cache = root.join("data/peer-cache").join(vault.id().as_str());
        fs::create_dir_all(&cache).expect("cache dir");
        (vault, cache)
    }

    #[test]
    fn cached_blob_whose_vault_copy_is_an_icloud_stub_is_evicted() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (vault, cache) = vault_and_cache(temp.path());
        let sha = "ab".repeat(32);
        let rel = format!("projects/demo/h-01j0000000000000000000000c/blobs/{sha}.png");
        let cached = cache.join(&rel);
        fs::create_dir_all(cached.parent().unwrap()).expect("mkdir cache");
        fs::write(&cached, b"png bytes").expect("cached blob");
        let vault_blob = vault.root().join(&rel);
        fs::create_dir_all(vault_blob.parent().unwrap()).expect("mkdir vault");
        fs::write(
            vault_blob.with_file_name(format!(".{sha}.png.icloud")),
            b"stub",
        )
        .expect("stub");

        let report = run_overlay_gc(&vault, &cache).expect("gc");
        assert_eq!(report.removed_blobs, 1);
        assert_eq!(report.retained_files, 0);
        assert!(!cached.exists(), "an evicted Vault blob is not duplicated");
    }

    #[test]
    fn cached_blob_without_any_vault_counterpart_is_retained() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (vault, cache) = vault_and_cache(temp.path());
        let sha = "cd".repeat(32);
        let rel = format!("projects/demo/h-01j0000000000000000000000c/blobs/{sha}.png");
        let cached = cache.join(&rel);
        fs::create_dir_all(cached.parent().unwrap()).expect("mkdir cache");
        fs::write(&cached, b"png bytes").expect("cached blob");

        let report = run_overlay_gc(&vault, &cache).expect("gc");
        assert_eq!(report.removed_blobs, 0);
        assert_eq!(report.retained_files, 1);
        assert!(cached.exists(), "the overlay is the only local copy");
    }

    #[test]
    fn purge_peer_cache_empties_every_vault_overlay_but_keeps_the_dirs() {
        let temp = tempfile::tempdir().expect("tempdir");
        let local = LocalPaths::new(temp.path().join("data")).expect("local");
        let cache = local.data_root().join("peer-cache/v-one");
        let seg = cache.join("projects/demo/h-01j0000000000000000000000c/operator.jsonl");
        fs::create_dir_all(seg.parent().unwrap()).expect("mkdir");
        fs::write(&seg, b"{}\n").expect("segment");
        fs::write(cache.join("stray"), b"x").expect("stray");

        assert_eq!(purge_peer_cache(&local).expect("purge"), 2);
        assert!(cache.is_dir(), "watchers keep the per-Vault directory");
        assert_eq!(fs::read_dir(&cache).expect("read").count(), 0);
        assert_eq!(purge_peer_cache(&local).expect("idempotent"), 0);
    }
}
