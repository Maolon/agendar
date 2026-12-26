use std::time::SystemTime;

use crate::error::Result;
use crate::index::ingest::discover_all;
use crate::index::source_reads::{FileStamp, PlaceholderBits, placeholder_bits};
use crate::vault::{Vault, contained_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceChangeMarker {
    sources: Vec<SourceChange>,
    strays: Vec<String>,
    settled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceChange {
    stored_path: String,
    present: Option<SourceMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceMetadata {
    stamp: FileStamp,
    placeholder: PlaceholderBits,
}

impl SourceChangeMarker {
    pub fn is_settled(&self) -> bool {
        self.settled
    }
}

pub fn current_source_change_marker(vault: &Vault) -> Result<SourceChangeMarker> {
    let overlay_root = vault.existing_overlay_root()?;
    let (sources, strays) = discover_all(vault, overlay_root)?;
    let now = SystemTime::now();
    let mut settled = true;
    let mut changes = Vec::with_capacity(sources.len());
    for scanned in sources {
        let root = if scanned.is_overlay {
            overlay_root.expect("overlay source implies an overlay root")
        } else {
            vault.root()
        };
        let path = contained_path(root, &scanned.source.relative_path)?;
        let present = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
                let stamp = FileStamp::of(&metadata);
                settled &= stamp.settled(now);
                Some(SourceMetadata {
                    stamp,
                    placeholder: placeholder_bits(&metadata),
                })
            }
            Ok(_) => None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        changes.push(SourceChange {
            stored_path: scanned.stored_path,
            present,
        });
    }
    Ok(SourceChangeMarker {
        sources: changes,
        strays,
        settled,
    })
}
