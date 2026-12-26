use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agendar_core::runtime::{ensure_dir, read_json_file, write_json_atomic};
use serde::{Deserialize, Serialize};

const RECORD_FORMAT: &str = "agendar-plugin-installs/1";
const RECORD_FILE: &str = "plugin-installs.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackSource {
    Theme,
    Standalone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordChange {
    FirstSeen,
    Unchanged,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecord {
    pub source: PackSource,
    pub pack: String,
    pub plugin_id: String,
    pub digest: String,
    pub recorded_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct RecordFile {
    format: String,
    installs: Vec<InstallRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RecordKey {
    source: PackSource,
    pack: String,
    plugin_id: String,
}

#[derive(Debug)]
pub struct InstallRecordStore {
    path: PathBuf,
    records: BTreeMap<RecordKey, InstallRecord>,
    dirty: bool,
}

impl InstallRecordStore {
    pub fn load(data_root: &Path) -> Result<Self, String> {
        let path = data_root.join(RECORD_FILE);
        let file: Option<RecordFile> = read_json_file(&path)
            .map_err(|_| "The plugin install record could not be read.".to_owned())?;
        let mut records = BTreeMap::new();
        if let Some(file) = file {
            if file.format != RECORD_FORMAT {
                return Err("The plugin install record version is not supported.".to_owned());
            }
            for record in file.installs {
                let key = RecordKey {
                    source: record.source,
                    pack: record.pack.clone(),
                    plugin_id: record.plugin_id.clone(),
                };
                if records.insert(key, record).is_some() {
                    return Err("The plugin install record contains a duplicate key.".to_owned());
                }
            }
        }
        Ok(Self {
            path,
            records,
            dirty: false,
        })
    }

    pub fn observe(
        &mut self,
        source: PackSource,
        pack: &str,
        plugin_id: &str,
        digest: &str,
        verified: bool,
    ) -> RecordChange {
        self.observe_at(
            source,
            pack,
            plugin_id,
            digest,
            verified,
            unix_seconds(SystemTime::now()),
        )
    }

    fn observe_at(
        &mut self,
        source: PackSource,
        pack: &str,
        plugin_id: &str,
        digest: &str,
        verified: bool,
        recorded_at: u64,
    ) -> RecordChange {
        let key = RecordKey {
            source,
            pack: pack.to_owned(),
            plugin_id: plugin_id.to_owned(),
        };
        let change = match self.records.get(&key) {
            None => RecordChange::FirstSeen,
            Some(record) if record.digest == digest => RecordChange::Unchanged,
            Some(_) => RecordChange::Changed,
        };
        if verified && change != RecordChange::Unchanged {
            self.records.insert(
                key,
                InstallRecord {
                    source,
                    pack: pack.to_owned(),
                    plugin_id: plugin_id.to_owned(),
                    digest: digest.to_owned(),
                    recorded_at,
                },
            );
            self.dirty = true;
        }
        change
    }

    pub fn remove_standalone_pack(&mut self, pack: &str) {
        let before = self.records.len();
        self.records
            .retain(|key, _| key.source != PackSource::Standalone || key.pack != pack);
        self.dirty |= self.records.len() != before;
    }

    pub fn retain_standalone_packs(
        &mut self,
        present: &std::collections::BTreeSet<String>,
    ) -> Vec<InstallRecord> {
        let before = self.records.len();
        let removed = self
            .records
            .values()
            .filter(|record| {
                record.source == PackSource::Standalone && !present.contains(&record.pack)
            })
            .cloned()
            .collect::<Vec<_>>();
        self.records
            .retain(|key, _| key.source != PackSource::Standalone || present.contains(&key.pack));
        self.dirty |= self.records.len() != before;
        removed
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, source: PackSource, pack: &str, plugin_id: &str) -> bool {
        self.records.contains_key(&RecordKey {
            source,
            pack: pack.to_owned(),
            plugin_id: plugin_id.to_owned(),
        })
    }

    pub fn save(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let parent = self
            .path
            .parent()
            .ok_or_else(|| "The plugin install record has no data directory.".to_owned())?;
        ensure_dir(parent).map_err(|_| "The plugin data directory is not writable.".to_owned())?;
        let file = RecordFile {
            format: RECORD_FORMAT.to_owned(),
            installs: self.records.values().cloned().collect(),
        };
        write_json_atomic(&self.path, &file)
            .map_err(|_| "The plugin install record could not be written.".to_owned())?;
        self.dirty = false;
        Ok(())
    }
}

fn unix_seconds(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests;
