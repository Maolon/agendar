use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use agendar_core::error::{AgendarError, ErrorCode, Result};
use agendar_core::model::{Sha256, UtcTime, canonical_json};
use agendar_core::runtime::{LocalPaths, read_json_value, write_json_atomic};

pub const PREFERENCES_VERSION: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub v: u8,
    pub revision: u64,
    pub theme: String,
    pub motion: bool,
    pub snoozed: BTreeMap<String, UtcTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_looked_at: Option<UtcTime>,
    pub last_looked_ids: Vec<String>,
    pub notifications: bool,
    #[serde(default = "auto_language")]
    pub language: String,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub dismissed: BTreeSet<String>,
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    pub update_check: bool,
    #[serde(default = "enabled", skip_serializing_if = "is_enabled")]
    pub notification_sound: bool,
    #[serde(default = "calm_skin", skip_serializing_if = "is_calm_skin")]
    pub skin: String,
    #[serde(default = "studio_off", skip_serializing_if = "is_studio_off")]
    pub studio_mode: String,
    #[serde(
        default = "standard_layout",
        skip_serializing_if = "is_standard_layout"
    )]
    pub layout: String,
    #[serde(
        default = "auto_studio_pack",
        skip_serializing_if = "is_auto_studio_pack"
    )]
    pub studio_pack: String,
}

fn calm_skin() -> String {
    "calm".to_owned()
}

fn is_calm_skin(value: &String) -> bool {
    value == "calm"
}

fn studio_off() -> String {
    "off".to_owned()
}

fn is_studio_off(value: &String) -> bool {
    value == "off"
}

fn standard_layout() -> String {
    "standard".to_owned()
}

fn is_standard_layout(value: &String) -> bool {
    value == "standard"
}

fn auto_studio_pack() -> String {
    "auto".to_owned()
}

fn is_auto_studio_pack(value: &String) -> bool {
    value == "auto"
}

pub const SKINS: [&str; 3] = ["calm", "cozy-studio", "warm-paper"];

pub const STUDIO_MODES: [&str; 3] = ["off", "strip", "room"];

pub const LAYOUTS: [&str; 2] = ["standard", "studio"];

pub const STUDIO_PACKS: [&str; 2] = ["auto", "builtin:salon"];

pub fn is_valid_skin(skin: &str) -> bool {
    SKINS.contains(&skin)
        || skin
            .strip_prefix("pack:")
            .is_some_and(crate::themes::is_valid_slug)
}

pub fn is_valid_studio_mode(mode: &str) -> bool {
    STUDIO_MODES.contains(&mode)
}

pub fn is_valid_layout(layout: &str) -> bool {
    LAYOUTS.contains(&layout)
}

pub fn is_valid_studio_pack(pack: &str) -> bool {
    STUDIO_PACKS.contains(&pack)
        || pack
            .strip_prefix("pack:")
            .is_some_and(crate::themes::is_valid_slug)
}

const fn enabled() -> bool {
    true
}

const fn is_enabled(value: &bool) -> bool {
    *value
}

pub const MAX_DISMISSED: usize = 256;

fn auto_language() -> String {
    "auto".to_owned()
}

pub const LANGUAGES: [&str; 4] = ["auto", "en", "zh-Hans", "zh-Hant"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    ZhHans,
    ZhHant,
}

impl Lang {
    pub fn resolve(preference: &str) -> Self {
        match preference {
            "en" => Self::En,
            "zh-Hans" => Self::ZhHans,
            "zh-Hant" => Self::ZhHant,
            _ => system_lang(),
        }
    }

    pub fn of_tag(tag: &str) -> Option<Self> {
        let tag = tag
            .split('.')
            .next()
            .unwrap_or_default()
            .trim()
            .replace('_', "-")
            .to_ascii_lowercase();
        let mut parts = tag.split('-');
        match parts.next()? {
            "en" => Some(Self::En),
            "zh" => {
                let rest: Vec<&str> = parts.collect();
                let traditional = rest
                    .iter()
                    .any(|part| matches!(*part, "hant" | "tw" | "hk" | "mo"));
                let simplified = rest.contains(&"hans");
                Some(if traditional && !simplified {
                    Self::ZhHant
                } else {
                    Self::ZhHans
                })
            }
            _ => None,
        }
    }

    pub const fn pick(
        self,
        en: &'static str,
        hans: &'static str,
        hant: &'static str,
    ) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhHans => hans,
            Self::ZhHant => hant,
        }
    }

    const fn code(self) -> u8 {
        match self {
            Self::En => 0,
            Self::ZhHans => 1,
            Self::ZhHant => 2,
        }
    }

    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::ZhHans,
            2 => Self::ZhHant,
            _ => Self::En,
        }
    }
}

static ACTIVE_LANG: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_active_lang(lang: Lang) {
    ACTIVE_LANG.store(lang.code(), std::sync::atomic::Ordering::Relaxed);
}

pub fn active_lang() -> Lang {
    Lang::from_code(ACTIVE_LANG.load(std::sync::atomic::Ordering::Relaxed))
}

pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut text = template.to_owned();
    for (name, value) in values {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

fn system_lang() -> Lang {
    static CACHE: std::sync::OnceLock<Lang> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        #[cfg(target_os = "macos")]
        if let Ok(output) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            && let Some(lang) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(|line| {
                    line.trim()
                        .trim_matches(|c| c == '"' || c == ',' || c == ' ')
                })
                .filter(|line| !line.is_empty() && *line != "(" && *line != ")")
                .find_map(Lang::of_tag)
        {
            return lang;
        }
        ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .flat_map(|value| value.split(':').map(str::to_owned).collect::<Vec<_>>())
            .find_map(|tag| Lang::of_tag(&tag))
            .unwrap_or(Lang::En)
    })
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            v: PREFERENCES_VERSION,
            revision: 0,
            theme: "system".to_owned(),
            motion: true,
            snoozed: BTreeMap::new(),
            last_looked_at: None,
            last_looked_ids: Vec::new(),
            notifications: false,
            language: auto_language(),
            dismissed: BTreeSet::new(),
            update_check: true,
            notification_sound: true,
            skin: calm_skin(),
            studio_mode: studio_off(),
            layout: standard_layout(),
            studio_pack: auto_studio_pack(),
        }
    }
}

impl Preferences {
    pub fn load(data_root: &Path) -> Result<Self> {
        let path = LocalPaths::new(data_root)?.preferences_path();
        let Some(value) = read_json_value(&path)? else {
            return Ok(Self::default());
        };
        let version = value.get("v").and_then(Value::as_u64).ok_or_else(|| {
            AgendarError::validation_at(
                "/preferences",
                "preferences_missing_version",
                "preferences.json has no version field.",
            )
        })?;
        if version != u64::from(PREFERENCES_VERSION) {
            return Err(AgendarError::new(
                ErrorCode::Unsupported,
                format!("Local preferences version {version} is not supported."),
            )
            .with_detail("preferences_version"));
        }
        let mut preferences: Self = serde_json::from_value(value).map_err(|error| {
            AgendarError::validation_at(
                "/preferences",
                "preferences_malformed",
                format!("preferences.json has an unexpected shape: {error}."),
            )
        })?;
        preferences.validate()?;
        preferences.snoozed.clear();
        Ok(preferences)
    }

    fn validate(&self) -> Result<()> {
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            return Err(AgendarError::validation_at(
                "/preferences/theme",
                "preferences_theme",
                "theme must be system, light or dark.",
            ));
        }
        if !LANGUAGES.contains(&self.language.as_str()) {
            return Err(AgendarError::validation_at(
                "/preferences/language",
                "preferences_language",
                "language must be auto, en, zh-Hans or zh-Hant.",
            ));
        }
        if !is_valid_skin(&self.skin) {
            return Err(AgendarError::validation_at(
                "/preferences/skin",
                "preferences_skin",
                "skin must be calm, cozy-studio, warm-paper or pack:<slug>.",
            ));
        }
        if !is_valid_studio_mode(&self.studio_mode) {
            return Err(AgendarError::validation_at(
                "/preferences/studio_mode",
                "preferences_studio_mode",
                "studio_mode must be off, strip or room.",
            ));
        }
        if !is_valid_layout(&self.layout) {
            return Err(AgendarError::validation_at(
                "/preferences/layout",
                "preferences_layout",
                "layout must be standard or studio.",
            ));
        }
        if !is_valid_studio_pack(&self.studio_pack) {
            return Err(AgendarError::validation_at(
                "/preferences/studio_pack",
                "preferences_studio_pack",
                "studio_pack must be auto, builtin:salon or pack:<slug>.",
            ));
        }
        if self.dismissed.len() > MAX_DISMISSED {
            return Err(AgendarError::validation_at(
                "/preferences/dismissed",
                "preferences_dismissed",
                "dismissed must contain at most 256 ids.",
            ));
        }
        if self.last_looked_ids.len() > 128 {
            return Err(AgendarError::validation_at(
                "/preferences/last_looked_ids",
                "preferences_ids",
                "last_looked_ids must contain at most 128 ids.",
            ));
        }
        Ok(())
    }

    pub fn wire_revision(&self) -> Sha256 {
        let mut value = json!([
            "preferences",
            self.revision,
            self.theme,
            self.motion,
            self.snoozed,
            self.last_looked_at,
            self.last_looked_ids,
            self.notifications,
        ]);
        if self.language != "auto"
            && let Value::Array(items) = &mut value
        {
            items.push(json!(self.language));
        }
        if !self.dismissed.is_empty()
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["dismissed", self.dismissed]));
        }
        if !self.update_check
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["update_check", false]));
        }
        if !self.notification_sound
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["notification_sound", false]));
        }
        if self.skin != "calm"
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["skin", self.skin]));
        }
        if self.studio_mode != "off"
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["studio_mode", self.studio_mode]));
        }
        if self.layout != "standard"
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["layout", self.layout]));
        }
        if self.studio_pack != "auto"
            && let Value::Array(items) = &mut value
        {
            items.push(json!(["studio_pack", self.studio_pack]));
        }
        Sha256::from_bytes(canonical_json(&value).as_bytes())
    }

    pub fn view(&self) -> Value {
        json!({
            "theme": self.theme,
            "motion": self.motion,
            "last_looked_at": self.last_looked_at,
            "last_looked_ids": self.last_looked_ids,
            "revision": self.wire_revision(),
            "notifications": self.notifications,
            "language": self.language,
            "dismissed": self.dismissed,
            "update_check": self.update_check,
            "notification_sound": self.notification_sound,
            "skin": self.skin,
            "studio_mode": self.studio_mode,
            "layout": self.layout,
            "studio_pack": self.studio_pack,
        })
    }

    pub fn write(&mut self, data_root: &Path) -> Result<()> {
        self.validate()?;
        let path = LocalPaths::new(data_root)?.preferences_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_json_atomic(&path, self)?;
        Ok(())
    }
}

#[cfg(test)]
mod lang_tests {
    use super::*;

    #[test]
    fn language_tags_map_like_the_app() {
        assert_eq!(Lang::of_tag("zh-Hans-CN"), Some(Lang::ZhHans));
        assert_eq!(Lang::of_tag("zh-SG"), Some(Lang::ZhHans));
        assert_eq!(Lang::of_tag("zh_TW.UTF-8"), Some(Lang::ZhHant));
        assert_eq!(Lang::of_tag("zh-Hant-HK"), Some(Lang::ZhHant));
        assert_eq!(Lang::of_tag("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::of_tag("fr-FR"), None);
        assert_eq!(Lang::of_tag("C"), None);
        assert_eq!(Lang::resolve("zh-Hant"), Lang::ZhHant);
        assert_eq!(fill("{a} and {b}", &[("a", "1"), ("b", "2")]), "1 and 2");
    }
}

#[cfg(test)]
mod sound_tests {
    use super::*;

    #[test]
    fn notification_sound_defaults_on_and_joins_the_revision_only_when_off() {
        let default = Preferences::default();
        assert!(default.notification_sound);
        assert_eq!(default.view()["notification_sound"], true);

        let older: Preferences = serde_json::from_value(json!({
            "v": 1,
            "revision": 0,
            "theme": "system",
            "motion": true,
            "snoozed": {},
            "last_looked_ids": [],
            "notifications": false,
        }))
        .expect("older file");
        assert!(older.notification_sound);
        let legacy = json!(["preferences", 0, "system", true, {}, null, [], false,]);
        assert_eq!(
            older.wire_revision(),
            Sha256::from_bytes(canonical_json(&legacy).as_bytes())
        );
        let written = serde_json::to_value(&older).expect("serialize");
        assert!(written.get("notification_sound").is_none());

        let silent = Preferences {
            notification_sound: false,
            ..Preferences::default()
        };
        assert_ne!(silent.wire_revision(), default.wire_revision());
        let written = serde_json::to_value(&silent).expect("serialize");
        assert_eq!(written["notification_sound"], false);
        let back: Preferences = serde_json::from_value(written).expect("round trip");
        assert!(!back.notification_sound);
    }
}

#[cfg(test)]
mod skin_tests {
    use super::*;

    fn legacy_file() -> Value {
        json!({
            "v": 1,
            "revision": 0,
            "theme": "system",
            "motion": true,
            "snoozed": {},
            "last_looked_ids": [],
            "notifications": false,
        })
    }

    #[test]
    fn skin_and_studio_mode_default_calm_and_off_and_are_not_written() {
        let default = Preferences::default();
        assert_eq!(default.skin, "calm");
        assert_eq!(default.studio_mode, "off");
        assert_eq!(default.view()["skin"], "calm");
        assert_eq!(default.view()["studio_mode"], "off");
        let written = serde_json::to_value(&default).expect("serialize");
        assert!(written.get("skin").is_none());
        assert!(written.get("studio_mode").is_none());
    }

    #[test]
    fn a_legacy_file_loads_with_a_byte_identical_revision() {
        let older: Preferences = serde_json::from_value(legacy_file()).expect("older file");
        assert_eq!(older.skin, "calm");
        assert_eq!(older.studio_mode, "off");
        older.validate().expect("valid");
        let legacy = json!(["preferences", 0, "system", true, {}, null, [], false]);
        assert_eq!(
            older.wire_revision(),
            Sha256::from_bytes(canonical_json(&legacy).as_bytes())
        );
        assert_eq!(
            older.wire_revision(),
            Preferences::default().wire_revision()
        );

        let root = tempfile::tempdir().expect("root");
        let path = LocalPaths::new(root.path())
            .expect("paths")
            .preferences_path();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, legacy_file().to_string()).expect("write");
        let loaded = Preferences::load(root.path()).expect("load");
        assert_eq!(loaded.wire_revision(), older.wire_revision());
    }

    #[test]
    fn non_default_skin_or_studio_mode_changes_the_revision_and_round_trips() {
        let default = Preferences::default();
        let cozy = Preferences {
            skin: "cozy-studio".to_owned(),
            ..Preferences::default()
        };
        let room = Preferences {
            studio_mode: "room".to_owned(),
            ..Preferences::default()
        };
        let pack = Preferences {
            skin: "pack:night-owl_2".to_owned(),
            studio_mode: "strip".to_owned(),
            layout: "studio".to_owned(),
            studio_pack: "pack:ai-chan-studio".to_owned(),
            ..Preferences::default()
        };
        let builtin = Preferences {
            studio_pack: "builtin:salon".to_owned(),
            ..Preferences::default()
        };
        for changed in [&cozy, &room, &pack, &builtin] {
            changed.validate().expect("valid");
            assert_ne!(changed.wire_revision(), default.wire_revision());
            let written = serde_json::to_value(changed).expect("serialize");
            let back: Preferences = serde_json::from_value(written).expect("round trip");
            assert_eq!(&back, changed);
        }
        assert_ne!(cozy.wire_revision(), room.wire_revision());
        let written = serde_json::to_value(&pack).expect("serialize");
        assert_eq!(written["skin"], "pack:night-owl_2");
        assert_eq!(written["studio_mode"], "strip");
        assert_eq!(written["layout"], "studio");
        assert_eq!(written["studio_pack"], "pack:ai-chan-studio");
        assert!(
            serde_json::to_value(&default)
                .expect("default")
                .get("layout")
                .is_none()
        );
        assert!(
            serde_json::to_value(&default)
                .expect("default")
                .get("studio_pack")
                .is_none()
        );
        assert_eq!(default.view()["studio_pack"], "auto");
    }

    #[test]
    fn invalid_skin_or_studio_mode_is_rejected() {
        for sp in ["", "builtin:other", "pack:", "pack:../x", "pack:UPPER"] {
            let preferences = Preferences {
                studio_pack: sp.to_owned(),
                ..Preferences::default()
            };
            assert!(preferences.validate().is_err(), "studio_pack {sp:?}");
        }
        for skin in [
            "",
            "dark",
            "Calm",
            "pack:",
            "pack:../x",
            "pack:a/b",
            "pack:.hidden",
            "pack:UPPER",
            "pack:-lead",
            "pack:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            let preferences = Preferences {
                skin: skin.to_owned(),
                ..Preferences::default()
            };
            assert!(preferences.validate().is_err(), "skin {skin:?}");
        }
        for mode in ["", "on", "Room", "strip "] {
            let preferences = Preferences {
                studio_mode: mode.to_owned(),
                ..Preferences::default()
            };
            assert!(preferences.validate().is_err(), "studio_mode {mode:?}");
        }
        let mut file = legacy_file();
        file["skin"] = json!("pack:../../etc");
        let root = tempfile::tempdir().expect("root");
        let path = LocalPaths::new(root.path())
            .expect("paths")
            .preferences_path();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, file.to_string()).expect("write");
        assert!(Preferences::load(root.path()).is_err());
    }
}
