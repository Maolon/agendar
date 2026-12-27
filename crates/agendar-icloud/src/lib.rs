#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;
use std::path::{Component, Path};
use std::time::Duration;
#[cfg(any(target_os = "macos", test))]
use std::time::Instant;

use serde::{Deserialize, Serialize};

mod nudge;

pub use nudge::{DEFAULT_NUDGE_FILES, NudgeReport, nudge_remote_events};

pub const PROVIDER_ICLOUD_DRIVE: &str = "icloud_drive";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncProviderState {
    Healthy,
    Uploading,
    Downloading,
    Behind,
    Unknown,
}

impl SyncProviderState {
    #[must_use]
    pub const fn is_degraded(self) -> bool {
        matches!(self, Self::Uploading | Self::Downloading | Self::Behind)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Uploading => "uploading",
            Self::Downloading => "downloading",
            Self::Behind => "behind",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncProviderHealth {
    pub provider: String,
    pub state: SyncProviderState,
    pub pending_up: u64,
    pub pending_down: u64,
    pub scanned_entries: u64,
    pub truncated: bool,
    pub note: String,
    pub pending_events_up: u64,
    pub pending_events_down: u64,
    pub pending_blobs_up: u64,
    pub pending_blobs_down: u64,
}

impl SyncProviderHealth {
    #[must_use]
    pub fn wait_hint(&self) -> Option<String> {
        if !self.state.is_degraded() {
            return None;
        }
        Some(format!(
            "Sync provider '{}' is {}: {}",
            self.provider,
            self.state.as_str(),
            self.note
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InspectOptions {
    pub budget: Duration,
    pub max_entries: usize,
}

impl Default for InspectOptions {
    fn default() -> Self {
        Self {
            budget: Duration::from_millis(250),
            max_entries: 4_096,
        }
    }
}

#[must_use]
pub fn is_icloud_drive_path(path: &Path) -> bool {
    if has_clouddocs_components(path) {
        return true;
    }
    fs::canonicalize(path)
        .ok()
        .is_some_and(|canonical| has_clouddocs_components(&canonical))
}

#[must_use]
pub fn inspect(vault_root: &Path) -> Option<SyncProviderHealth> {
    inspect_with_options(vault_root, &InspectOptions::default())
}

#[must_use]
pub fn inspect_with_options(
    vault_root: &Path,
    options: &InspectOptions,
) -> Option<SyncProviderHealth> {
    #[cfg(target_os = "macos")]
    {
        if !is_icloud_drive_path(vault_root) {
            return None;
        }
        Some(scan_icloud_tree(vault_root, options))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (vault_root, options);
        None
    }
}

fn has_clouddocs_components(path: &Path) -> bool {
    let normals: Vec<&OsStr> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    normals.windows(3).any(|window| {
        window[0] == OsStr::new("Library")
            && window[1] == OsStr::new("Mobile Documents")
            && window[2] == OsStr::new("com~apple~CloudDocs")
    })
}

#[cfg(any(target_os = "macos", test))]
fn is_icloud_stub_name(file_name: &OsStr) -> bool {
    let Some(name) = file_name.to_str() else {
        return false;
    };
    name.starts_with('.') && name.ends_with(".icloud") && name.len() > ".icloud".len() + 1
}

#[cfg(target_os = "macos")]
fn is_dataless_metadata(metadata: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    (metadata.st_flags() & SF_DATALESS) != 0
}

#[cfg(all(not(target_os = "macos"), test))]
fn is_dataless_metadata(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn is_pending_upload(path: &Path) -> bool {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSArray, NSNumber, NSString, NSURL};

    const IS_UBIQUITOUS: &str = "NSURLIsUbiquitousItemKey";
    const IS_UPLOADED: &str = "NSURLUbiquitousItemIsUploadedKey";

    let Some(path_str) = path.to_str() else {
        return false;
    };
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
        let ubiquitous = NSString::from_str(IS_UBIQUITOUS);
        let uploaded = NSString::from_str(IS_UPLOADED);
        let keys = NSArray::from_slice(&[&*ubiquitous, &*uploaded]);
        let Ok(values) = url.resourceValuesForKeys_error(&keys) else {
            return false;
        };
        let flag = |key: &NSString| {
            values
                .objectForKey(key)
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .map(|number| number.boolValue())
        };
        matches!(
            (flag(&ubiquitous), flag(&uploaded)),
            (Some(true), Some(false))
        )
    })
}

#[cfg(all(not(target_os = "macos"), test))]
fn is_pending_upload(_path: &Path) -> bool {
    false
}

#[cfg(any(target_os = "macos", test))]
fn scan_icloud_tree(vault_root: &Path, options: &InspectOptions) -> SyncProviderHealth {
    scan_icloud_tree_with_upload_probe(vault_root, options, is_pending_upload)
}

#[cfg(any(target_os = "macos", test))]
const BLOBS_DIR: &str = "blobs";

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ScanTally {
    events_up: u64,
    events_down: u64,
    blobs_up: u64,
    blobs_down: u64,
    scanned_entries: u64,
    events_truncated: bool,
    blobs_truncated: bool,
}

#[cfg(any(target_os = "macos", test))]
fn unreadable(note: &str) -> SyncProviderHealth {
    SyncProviderHealth {
        provider: PROVIDER_ICLOUD_DRIVE.to_owned(),
        state: SyncProviderState::Unknown,
        pending_up: 0,
        pending_down: 0,
        scanned_entries: 0,
        truncated: false,
        note: note.to_owned(),
        pending_events_up: 0,
        pending_events_down: 0,
        pending_blobs_up: 0,
        pending_blobs_down: 0,
    }
}

#[cfg(any(target_os = "macos", test))]
fn scan_icloud_tree_with_upload_probe<F>(
    vault_root: &Path,
    options: &InspectOptions,
    mut is_pending_up: F,
) -> SyncProviderHealth
where
    F: FnMut(&Path) -> bool,
{
    let started = Instant::now();
    let Ok(root_meta) = fs::symlink_metadata(vault_root) else {
        return unreadable("Vault directory could not be read for iCloud Drive status.");
    };
    if !root_meta.is_dir() {
        return unreadable("Vault path is not a directory.");
    }

    let mut event_dirs: Vec<PathBuf> = vec![vault_root.to_path_buf()];
    let mut blob_dirs: Vec<PathBuf> = Vec::new();
    let mut tally = ScanTally::default();
    let out_of_budget = |tally: &ScanTally| {
        started.elapsed() >= options.budget || tally.scanned_entries >= options.max_entries as u64
    };

    'walk: loop {
        let (dir, in_blobs) = match event_dirs.pop() {
            Some(dir) => (dir, false),
            None => match blob_dirs.pop() {
                Some(dir) => (dir, true),
                None => break,
            },
        };
        if started.elapsed() >= options.budget {
            mark_truncated(&mut tally, in_blobs);
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            if out_of_budget(&tally) {
                mark_truncated(&mut tally, in_blobs);
                break 'walk;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            tally.scanned_entries += 1;
            let file_type = meta.file_type();
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            if file_type.is_dir() {
                if in_blobs || name == OsStr::new(BLOBS_DIR) {
                    blob_dirs.push(path);
                } else if name != OsStr::new(".git") {
                    event_dirs.push(path);
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if is_icloud_stub_name(&name) || is_dataless_metadata(&meta) {
                if in_blobs {
                    tally.blobs_down += 1;
                } else {
                    tally.events_down += 1;
                }
            } else if is_pending_up(&path) {
                if in_blobs {
                    tally.blobs_up += 1;
                } else {
                    tally.events_up += 1;
                }
            }
        }
    }

    classify_tally(&tally)
}

#[cfg(any(target_os = "macos", test))]
fn mark_truncated(tally: &mut ScanTally, in_blobs: bool) {
    if in_blobs {
        tally.blobs_truncated = true;
    } else {
        tally.events_truncated = true;
    }
}

#[cfg(test)]
fn classify(
    pending_up: u64,
    pending_down: u64,
    scanned_entries: u64,
    truncated: bool,
) -> SyncProviderHealth {
    classify_tally(&ScanTally {
        events_up: pending_up,
        events_down: pending_down,
        scanned_entries,
        events_truncated: truncated,
        ..ScanTally::default()
    })
}

#[cfg(any(target_os = "macos", test))]
fn classify_tally(tally: &ScanTally) -> SyncProviderHealth {
    let ScanTally {
        events_up,
        events_down,
        blobs_up,
        blobs_down,
        scanned_entries,
        events_truncated,
        blobs_truncated,
    } = *tally;
    let blobs = blob_suffix(blobs_up, blobs_down, blobs_truncated);
    let (state, note) = match (events_up > 0, events_down > 0, events_truncated) {
        (true, true, _) => (
            SyncProviderState::Behind,
            format!(
                "iCloud Drive event streams have {events_up} file(s) pending upload and {events_down} unmaterialized file(s) pending download (.jsonl or manifest){blobs}."
            ),
        ),
        (false, true, _) => (
            SyncProviderState::Downloading,
            format!(
                "iCloud Drive event streams have {events_down} unmaterialized file(s) pending download (.icloud or dataless .jsonl or manifest); remote updates may be delayed{blobs}."
            ),
        ),
        (true, false, _) => (
            SyncProviderState::Uploading,
            format!(
                "iCloud Drive event streams have {events_up} file(s) pending upload; other devices may be behind{blobs}."
            ),
        ),
        (false, false, true) => (
            SyncProviderState::Unknown,
            format!(
                "iCloud Drive event scan hit its bound after {scanned_entries} entries; sync health is unknown."
            ),
        ),
        (false, false, false) if blobs.is_empty() => (
            SyncProviderState::Healthy,
            format!(
                "iCloud Drive Vault looks materialized locally ({scanned_entries} entries scanned; no .icloud stubs or dataless files)."
            ),
        ),
        (false, false, false) => (
            SyncProviderState::Healthy,
            format!(
                "iCloud Drive event streams are materialized locally (0 pending .jsonl{blobs}; {scanned_entries} entries scanned)."
            ),
        ),
    };

    SyncProviderHealth {
        provider: PROVIDER_ICLOUD_DRIVE.to_owned(),
        state,
        pending_up: events_up + blobs_up,
        pending_down: events_down + blobs_down,
        scanned_entries,
        truncated: events_truncated || blobs_truncated,
        note,
        pending_events_up: events_up,
        pending_events_down: events_down,
        pending_blobs_up: blobs_up,
        pending_blobs_down: blobs_down,
    }
}

#[cfg(any(target_os = "macos", test))]
fn blob_suffix(blobs_up: u64, blobs_down: u64, blobs_truncated: bool) -> String {
    let mut parts = Vec::new();
    if blobs_down > 0 {
        parts.push(format!("{blobs_down} historical blob(s) unmaterialized"));
    }
    if blobs_up > 0 {
        parts.push(format!("{blobs_up} blob(s) pending upload"));
    }
    if blobs_truncated {
        parts.push("blob scan stopped at its bound".to_owned());
    }
    parts.iter().map(|part| format!("; {part}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulated_clouddocs_vault(root: &Path) -> PathBuf {
        let vault = root
            .join("Library")
            .join("Mobile Documents")
            .join("com~apple~CloudDocs")
            .join("AgendarVault");
        fs::create_dir_all(&vault).expect("create simulated icloud vault");
        vault
    }

    #[test]
    fn non_icloud_path_returns_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = dir.path().join("AgendarVault");
        fs::create_dir_all(&vault).expect("create vault");
        assert!(!is_icloud_drive_path(&vault));
        assert_eq!(inspect(&vault), None);
    }

    #[test]
    fn detects_clouddocs_path_components() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        assert!(is_icloud_drive_path(&vault));
        assert!(!is_icloud_drive_path(
            &dir.path()
                .join("Library/Mobile Documents/other/AgendarVault")
        ));
    }

    #[test]
    fn stub_name_detection_requires_dot_prefix_and_icloud_suffix() {
        assert!(is_icloud_stub_name(OsStr::new(".host-a.jsonl.icloud")));
        assert!(is_icloud_stub_name(OsStr::new(".a.icloud")));
        assert!(!is_icloud_stub_name(OsStr::new("host-a.jsonl")));
        assert!(!is_icloud_stub_name(OsStr::new("host-a.jsonl.icloud")));
        assert!(!is_icloud_stub_name(OsStr::new(".icloud")));
    }

    #[test]
    fn healthy_tree_has_no_pending_transfers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let host_dir = vault.join("projects/demo/host-a");
        fs::create_dir_all(&host_dir).expect("host dir");
        fs::write(host_dir.join("0001.jsonl"), "{}\n").expect("write segment");

        let health = scan_icloud_tree(&vault, &InspectOptions::default());
        assert_eq!(health.provider, PROVIDER_ICLOUD_DRIVE);
        assert_eq!(health.state, SyncProviderState::Healthy);
        assert_eq!(health.pending_up, 0);
        assert_eq!(health.pending_down, 0);
        assert!(!health.truncated);
        assert!(health.scanned_entries >= 4);
        assert_eq!(health.wait_hint(), None);

        if cfg!(target_os = "macos") {
            assert_eq!(inspect(&vault), Some(health));
        } else {
            assert_eq!(inspect(&vault), None);
        }
    }

    #[test]
    fn simulated_icloud_stub_reports_downloading_and_wait_hint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let host_dir = vault.join("projects/demo/host-b");
        fs::create_dir_all(&host_dir).expect("host dir");
        fs::write(host_dir.join(".0001.jsonl.icloud"), b"stub").expect("write stub");
        fs::write(host_dir.join("0002.jsonl"), "{}\n").expect("write materialized");

        let health = scan_icloud_tree(&vault, &InspectOptions::default());
        assert_eq!(health.state, SyncProviderState::Downloading);
        assert_eq!(health.pending_down, 1);
        assert_eq!(health.pending_up, 0);
        assert!(health.state.is_degraded());
        let hint = health.wait_hint().expect("wait hint");
        assert!(hint.contains("icloud_drive"));
        assert!(hint.contains("downloading"));
        assert!(hint.contains("1 unmaterialized"));

        if cfg!(target_os = "macos") {
            assert_eq!(inspect(&vault), Some(health));
        } else {
            assert_eq!(inspect(&vault), None);
        }
    }

    #[test]
    fn entry_bound_truncates_and_marks_unknown_when_no_stubs_seen() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        for i in 0..10 {
            fs::write(vault.join(format!("file-{i}.jsonl")), "{}\n").expect("write file");
        }
        let health = scan_icloud_tree(
            &vault,
            &InspectOptions {
                budget: Duration::from_secs(5),
                max_entries: 3,
            },
        );
        assert!(health.truncated);
        assert_eq!(health.scanned_entries, 3);
        assert_eq!(health.state, SyncProviderState::Unknown);
        assert!(!health.state.is_degraded());
    }

    #[test]
    fn zero_budget_returns_promptly_as_unknown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        fs::write(vault.join("a.jsonl"), "{}\n").expect("write file");
        let health = scan_icloud_tree(
            &vault,
            &InspectOptions {
                budget: Duration::ZERO,
                max_entries: 100,
            },
        );
        assert!(health.truncated);
        assert_eq!(health.state, SyncProviderState::Unknown);
    }

    #[test]
    fn classify_covers_all_states_and_serializes_snake_case() {
        let behind = classify(2, 3, 10, false);
        assert_eq!(behind.state, SyncProviderState::Behind);
        assert!(behind.state.is_degraded());

        let uploading = classify(1, 0, 10, false);
        assert_eq!(uploading.state, SyncProviderState::Uploading);
        assert!(uploading.state.is_degraded());

        let json = serde_json::to_value(&behind).expect("serialize");
        assert_eq!(json["provider"], "icloud_drive");
        assert_eq!(json["state"], "behind");
        assert_eq!(json["pending_up"], 2);
        assert_eq!(json["pending_down"], 3);
    }

    #[test]
    fn tree_scan_reports_uploading_when_upload_probe_sees_pending_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let host_dir = vault.join("projects/demo/host-a");
        fs::create_dir_all(&host_dir).expect("host dir");
        let pending = host_dir.join("0001.jsonl");
        let synced = host_dir.join("0002.jsonl");
        fs::write(&pending, "{}\n").expect("write pending");
        fs::write(&synced, "{}\n").expect("write synced");

        let health = scan_icloud_tree_with_upload_probe(&vault, &InspectOptions::default(), |p| {
            p == pending
        });
        assert_eq!(health.state, SyncProviderState::Uploading);
        assert_eq!(health.pending_up, 1);
        assert_eq!(health.pending_down, 0);
        assert!(health.state.is_degraded());
        let hint = health.wait_hint().expect("wait hint");
        assert!(hint.contains("icloud_drive"));
        assert!(hint.contains("uploading"));
        assert!(hint.contains("1 file(s) pending upload"));
    }

    #[test]
    fn tree_scan_reports_behind_and_skips_upload_probe_for_stubs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let host_a = vault.join("projects/demo/host-a");
        let host_b = vault.join("projects/demo/host-b");
        fs::create_dir_all(&host_a).expect("host a");
        fs::create_dir_all(&host_b).expect("host b");
        let pending = host_a.join("0001.jsonl");
        let stub = host_b.join(".0001.jsonl.icloud");
        fs::write(&pending, "{}\n").expect("write pending");
        fs::write(&stub, b"stub").expect("write stub");

        let mut probed_paths = Vec::new();
        let health = scan_icloud_tree_with_upload_probe(&vault, &InspectOptions::default(), |p| {
            probed_paths.push(p.to_path_buf());
            p == pending
        });
        assert_eq!(health.state, SyncProviderState::Behind);
        assert_eq!(health.pending_up, 1);
        assert_eq!(health.pending_down, 1);
        assert!(health.state.is_degraded());
        assert!(
            !probed_paths.contains(&stub),
            "upload probe must never be called on .icloud stubs: {probed_paths:?}"
        );
        let hint = health.wait_hint().expect("wait hint");
        assert!(hint.contains("behind"));
        assert!(hint.contains("1 file(s) pending upload"));
        assert!(hint.contains("1 unmaterialized file(s) pending download"));
    }

    fn write_blob_stubs(blobs: &Path, count: usize) {
        fs::create_dir_all(blobs).expect("blobs dir");
        for i in 0..count {
            fs::write(blobs.join(format!(".{i:064x}.png.icloud")), b"stub").expect("blob stub");
        }
    }

    #[test]
    fn unmaterialized_blobs_alone_keep_the_vault_healthy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        fs::write(vault.join("vault.json"), "{}").expect("manifest");
        let host_b = vault.join("projects/demo/host-b");
        fs::create_dir_all(&host_b).expect("host dir");
        fs::write(host_b.join("operator.jsonl"), "{}\n").expect("events");
        write_blob_stubs(&host_b.join("blobs"), 10);

        let health = scan_icloud_tree(&vault, &InspectOptions::default());
        assert_eq!(health.state, SyncProviderState::Healthy);
        assert_eq!(health.pending_events_down, 0);
        assert_eq!(health.pending_events_up, 0);
        assert_eq!(health.pending_blobs_down, 10);
        assert_eq!(health.pending_blobs_up, 0);
        assert_eq!(health.pending_down, 10);
        assert_eq!(health.pending_up, 0);
        assert!(!health.truncated);
        assert_eq!(health.wait_hint(), None);
        assert!(
            health
                .note
                .contains("event streams are materialized locally")
                && health.note.contains("0 pending .jsonl")
                && health.note.contains("10 historical blob(s) unmaterialized"),
            "note names healthy streams and the blob count: {}",
            health.note
        );

        if cfg!(target_os = "macos") {
            assert_eq!(inspect(&vault), Some(health));
        }
    }

    #[test]
    fn event_stub_is_found_before_blobs_exhaust_a_small_entry_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let host_b = vault.join("projects/demo/host-b");
        fs::create_dir_all(&host_b).expect("host dir");
        write_blob_stubs(&host_b.join("blobs"), 50);
        fs::write(host_b.join(".operator.jsonl.icloud"), b"stub").expect("event stub");

        let health = scan_icloud_tree(
            &vault,
            &InspectOptions {
                budget: Duration::from_secs(5),
                max_entries: 8,
            },
        );
        assert_eq!(health.state, SyncProviderState::Downloading);
        assert_eq!(health.pending_events_down, 1);
        assert_eq!(health.scanned_entries, 8);
        assert_eq!(health.pending_blobs_down, 3);
        assert_eq!(health.pending_down, 4);
        assert!(health.truncated);
        let hint = health.wait_hint().expect("wait hint");
        assert!(hint.contains("downloading"));
        assert!(hint.contains("1 unmaterialized"));
        assert!(hint.contains("3 historical blob(s) unmaterialized"));
    }

    #[test]
    fn blob_phase_truncation_after_a_clean_event_scan_stays_healthy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        for host in ["host-a", "host-b"] {
            let host_dir = vault.join("projects/demo").join(host);
            fs::create_dir_all(&host_dir).expect("host dir");
            fs::write(host_dir.join("operator.jsonl"), "{}\n").expect("events");
            write_blob_stubs(&host_dir.join("blobs"), 50);
        }

        let health = scan_icloud_tree(
            &vault,
            &InspectOptions {
                budget: Duration::from_secs(5),
                max_entries: 20,
            },
        );
        assert!(health.truncated);
        assert_eq!(health.scanned_entries, 20);
        assert_eq!(health.state, SyncProviderState::Healthy);
        assert_eq!(health.pending_events_down, 0);
        assert_eq!(health.pending_blobs_down, 12);
        assert_eq!(health.wait_hint(), None);
        assert!(
            health.note.contains("blob scan stopped at its bound"),
            "note: {}",
            health.note
        );
    }

    #[test]
    fn nested_blob_directories_count_as_blobs_and_git_stays_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let blobs = vault.join("projects/demo/host-b/blobs");
        write_blob_stubs(&blobs.join("nested/deeper"), 2);
        let git = vault.join(".git");
        fs::create_dir_all(&git).expect("git dir");
        fs::write(git.join(".HEAD.icloud"), b"stub").expect("git stub");

        let health = scan_icloud_tree(&vault, &InspectOptions::default());
        assert_eq!(health.state, SyncProviderState::Healthy);
        assert_eq!(health.pending_blobs_down, 2);
        assert_eq!(health.pending_events_down, 0);
    }

    #[test]
    fn upload_probe_splits_event_and_blob_uploads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault = simulated_clouddocs_vault(dir.path());
        let host_a = vault.join("projects/demo/host-a");
        let blobs = host_a.join("blobs");
        fs::create_dir_all(&blobs).expect("blobs");
        let blob = blobs.join("abc.png");
        fs::write(&blob, b"png").expect("blob");
        fs::write(host_a.join("operator.jsonl"), "{}\n").expect("events");

        let health =
            scan_icloud_tree_with_upload_probe(&vault, &InspectOptions::default(), |p| p == blob);
        assert_eq!(health.state, SyncProviderState::Healthy);
        assert_eq!(health.pending_blobs_up, 1);
        assert_eq!(health.pending_events_up, 0);
        assert_eq!(health.pending_up, 1);
        assert!(health.note.contains("1 blob(s) pending upload"));

        let health =
            scan_icloud_tree_with_upload_probe(&vault, &InspectOptions::default(), |_| true);
        assert_eq!(health.state, SyncProviderState::Uploading);
        assert_eq!(health.pending_events_up, 1);
        assert_eq!(health.pending_blobs_up, 1);
        assert_eq!(health.pending_up, 2);
    }

    #[test]
    fn split_counts_always_sum_to_the_totals() {
        let tally = ScanTally {
            events_up: 2,
            events_down: 3,
            blobs_up: 5,
            blobs_down: 7,
            scanned_entries: 40,
            events_truncated: false,
            blobs_truncated: true,
        };
        let health = classify_tally(&tally);
        assert_eq!(health.state, SyncProviderState::Behind);
        assert_eq!(health.pending_up, 7);
        assert_eq!(health.pending_down, 10);
        assert!(health.truncated);
        let hint = health.wait_hint().expect("hint");
        assert!(hint.contains("2 file(s) pending upload"));
        assert!(hint.contains("3 unmaterialized file(s) pending download"));
        assert!(hint.contains("7 historical blob(s) unmaterialized"));

        let unknown = classify_tally(&ScanTally {
            blobs_down: 9,
            events_truncated: true,
            ..ScanTally::default()
        });
        assert_eq!(unknown.state, SyncProviderState::Unknown);
        assert_eq!(unknown.pending_down, 9);
    }

    #[test]
    fn json_carries_split_fields() {
        let health = classify_tally(&ScanTally {
            events_down: 1,
            blobs_down: 4,
            scanned_entries: 9,
            ..ScanTally::default()
        });
        let json = serde_json::to_value(&health).expect("serialize");
        assert_eq!(json["state"], "downloading");
        assert_eq!(json["pending_down"], 5);
        assert_eq!(json["pending_events_down"], 1);
        assert_eq!(json["pending_blobs_down"], 4);
        assert_eq!(json["pending_events_up"], 0);
        assert_eq!(json["pending_blobs_up"], 0);
    }

    #[test]
    fn local_and_missing_files_are_not_pending_upload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("segment.jsonl");
        fs::write(&file, "{}\n").expect("write");
        assert!(!is_pending_upload(&file));
        assert!(!is_pending_upload(&dir.path().join("missing.jsonl")));
    }
}
