use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use agendar_core::runtime::{ensure_dir, read_json_file, write_json_atomic};
use serde::{Deserialize, Serialize};

use crate::plugins::manifest::{is_known_slot, is_valid_plugin_id};
use crate::themes::is_valid_slug;

const ATTACHMENT_FORMAT: &str = "agendar-plugin-attachments/1";
const ATTACHMENT_FILE: &str = "plugin-attachments.json";
pub const STUDIO_ACTORS_SLOT: &str = "studio.actors";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAttachment {
    pub theme: String,
    pub slot: String,
    pub plugin: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct AttachmentFile {
    format: String,
    attachments: Vec<PluginAttachment>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct AttachmentKey {
    theme: String,
    slot: String,
}

#[derive(Debug)]
pub struct AttachmentStore {
    path: PathBuf,
    attachments: BTreeMap<AttachmentKey, String>,
    dirty: bool,
}

impl AttachmentStore {
    pub fn load(data_root: &Path) -> Result<Self, String> {
        let path = data_root.join(ATTACHMENT_FILE);
        let file: Option<AttachmentFile> = read_json_file(&path)
            .map_err(|_| "The plugin attachments could not be read.".to_owned())?;
        let mut attachments = BTreeMap::new();
        if let Some(file) = file {
            if file.format != ATTACHMENT_FORMAT {
                return Err("The plugin attachment version is not supported.".to_owned());
            }
            for attachment in file.attachments {
                if !is_valid_slug(&attachment.theme)
                    || !is_known_slot(&attachment.slot)
                    || !is_valid_plugin_id(&attachment.plugin)
                {
                    return Err("The plugin attachments contain an invalid entry.".to_owned());
                }
                let key = AttachmentKey {
                    theme: attachment.theme,
                    slot: attachment.slot,
                };
                if attachments.insert(key, attachment.plugin).is_some() {
                    return Err("The plugin attachments contain a duplicate theme slot.".to_owned());
                }
            }
        }
        Ok(Self {
            path,
            attachments,
            dirty: false,
        })
    }

    pub fn empty(data_root: &Path) -> Self {
        Self {
            path: data_root.join(ATTACHMENT_FILE),
            attachments: BTreeMap::new(),
            dirty: false,
        }
    }

    pub fn get(&self, theme: &str, slot: &str) -> Option<&str> {
        self.attachments
            .get(&AttachmentKey {
                theme: theme.to_owned(),
                slot: slot.to_owned(),
            })
            .map(String::as_str)
    }

    pub fn set(&mut self, theme: &str, slot: &str, plugin: Option<&str>) -> Result<(), String> {
        if !is_valid_slug(theme) || !is_known_slot(slot) {
            return Err("The plugin attachment theme or slot is invalid.".to_owned());
        }
        if plugin.is_some_and(|id| !is_valid_plugin_id(id)) {
            return Err("The plugin attachment id is invalid.".to_owned());
        }
        let key = AttachmentKey {
            theme: theme.to_owned(),
            slot: slot.to_owned(),
        };
        let changed = match plugin {
            Some(plugin) => {
                self.attachments.insert(key, plugin.to_owned()).as_deref() != Some(plugin)
            }
            None => self.attachments.remove(&key).is_some(),
        };
        self.dirty |= changed;
        Ok(())
    }

    pub fn retain_themes<'a>(&mut self, themes: impl IntoIterator<Item = &'a String>) {
        let themes: std::collections::BTreeSet<&String> = themes.into_iter().collect();
        let before = self.attachments.len();
        self.attachments
            .retain(|key, _| themes.contains(&key.theme));
        self.dirty |= self.attachments.len() != before;
    }

    pub fn list(&self) -> Vec<PluginAttachment> {
        self.attachments
            .iter()
            .map(|(key, plugin)| PluginAttachment {
                theme: key.theme.clone(),
                slot: key.slot.clone(),
                plugin: plugin.clone(),
            })
            .collect()
    }

    pub fn save(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let parent = self
            .path
            .parent()
            .ok_or_else(|| "The plugin attachments have no data directory.".to_owned())?;
        ensure_dir(parent).map_err(|_| "The plugin data directory is not writable.".to_owned())?;
        let file = AttachmentFile {
            format: ATTACHMENT_FORMAT.to_owned(),
            attachments: self.list(),
        };
        write_json_atomic(&self.path, &file)
            .map_err(|_| "The plugin attachments could not be written.".to_owned())?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
