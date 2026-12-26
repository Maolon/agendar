use super::{Agent, EventId, SessionId, UtcTime};
use crate::error::{AgendarError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsumptionScope {
    pub attempt: EventId,
    pub amount: u64,
}

pub type Resources = BTreeMap<String, Resource>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    pub change: ResourceChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceChange {
    pub meter: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<EventId>,
    pub reason: String,
    pub action: ResourceAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResourceAction {
    Declare {
        label: String,
        unit: String,
        window: Window,
        access: String,
        capability: String,
    },
    Observe {
        remaining: u64,
        source: String,
        at: UtcTime,
        #[serde(skip_serializing_if = "Option::is_none")]
        reset: Option<UtcTime>,
        confidence: ReadingConfidence,
    },
    Grant {
        mode: Control,
        limit: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
    },
    Allocate {
        planned: u64,
    },
    Release {},
    Consume {
        #[serde(skip_serializing_if = "Option::is_none")]
        scope: Option<ConsumptionScope>,
        total: u64,
        source: String,
        at: UtcTime,
    },
    Receipt {
        status: Adjustment,
    },
    Resolve {
        conflict: EventId,
    },
    Remove {},
}

macro_rules! choices {
    ($name:ident, $($variant:ident),+) => {
        #[derive(Debug, Clone, Copy, PartialOrd, Ord, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all="snake_case")]
        pub enum $name { $($variant),+ }
    };
}
choices!(Window, FiveHours, Week, Lifetime);
choices!(Control, Observe, Propose, Adaptive, Delegated);
choices!(ReadingConfidence, Measured, Estimated, Partial);
choices!(Adjustment, Saved, Received, Applied, Unable);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    pub stale: bool,
    pub overallocated: bool,
    pub revision: EventId,
    pub label: String,
    pub unit: String,
    pub window: Window,
    pub access: String,
    pub capability: String,
    pub session: Option<SessionId>,
    pub mode: Control,
    pub limit: Option<u64>,
    pub planned: Option<u64>,
    pub actual: Option<u64>,
    pub observation: Option<Observation>,
    pub adjustment: Option<Adjustment>,
    pub conflicts: Vec<EventId>,
    pub history: Vec<ChangeRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub remaining: u64,
    pub at: UtcTime,
    pub reset: Option<UtcTime>,
    pub source: String,
    pub confidence: ReadingConfidence,
    pub unassigned_delta: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub id: EventId,
    pub at: UtcTime,
    pub session: Option<SessionId>,
    pub change: ResourceChange,
    pub conflict: bool,
}

pub fn invalid_resource() -> AgendarError {
    AgendarError::validation_at(
        "/resource",
        "invalid_resource",
        "Invalid resource, revision or scope. Refresh status. Ask the owner before expanding authority.",
    )
}

pub(crate) fn refuse(field: &str, detail: &str, message: impl Into<String>) -> AgendarError {
    AgendarError::validation_at(format!("/change/{field}"), detail, message)
}

pub(crate) fn require(
    holds: bool,
    field: &str,
    detail: &str,
    message: impl Into<String>,
) -> Result<()> {
    if holds {
        Ok(())
    } else {
        Err(refuse(field, detail, message))
    }
}

pub const RESOURCE_TEXT: usize = 128;
pub const RESOURCE_UNIT: usize = 16;
pub const RESOURCE_METER: usize = 32;
const RESOURCE_WORD: usize = 32;
const PUNCTUATION: &str = " -_%,().;:+&'?!·，。、；：？！（）「」『』《》“”‘’—…";

fn check_text(field: &str, value: &str, max: usize) -> Result<()> {
    let name = field.rsplit('/').next().unwrap_or(field);
    require(
        !value.trim().is_empty(),
        field,
        "resource_text_empty",
        format!("`{name}` is empty."),
    )?;
    let length = value.chars().count();
    require(
        length <= max,
        field,
        "resource_text_long",
        format!("`{name}` has {length} characters; the limit is {max}."),
    )?;
    if let Some(bad) = value
        .chars()
        .find(|c| !c.is_alphanumeric() && !PUNCTUATION.contains(*c))
    {
        return Err(refuse(
            field,
            "resource_text_character",
            format!(
                "`{name}` cannot contain {bad:?}. Use words and plain punctuation, never a path, URL or command."
            ),
        ));
    }
    let plain = value
        .split(|c: char| !c.is_ascii() || " ,();:?!'&".contains(c))
        .all(|word| word.len() <= RESOURCE_WORD)
        && !value.split([' ', ',', '(', ')']).any(has_key_prefix);
    require(plain, field, "resource_text_secret", secret_message(name))
}

fn has_key_prefix(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    ["sk-", "ghp_", "bearer", "akia", "github_pat_", "xoxb-"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn secret_message(name: &str) -> String {
    format!(
        "`{name}` looks like a credential. Never send one; an unbroken word is at most {RESOURCE_WORD} characters."
    )
}

impl Resource {
    pub fn is_percent(&self) -> bool {
        self.unit == "%" || self.unit.eq_ignore_ascii_case("percent")
    }

    pub fn history_units(&self) -> Vec<&str> {
        let mut at: BTreeMap<&EventId, &str> = BTreeMap::new();
        let mut units: Vec<&str> = Vec::with_capacity(self.history.len());
        for record in &self.history {
            let unit = match &record.change.action {
                ResourceAction::Declare { unit, .. } => unit.as_str(),
                _ => record
                    .change
                    .base
                    .as_ref()
                    .and_then(|base| at.get(base).copied())
                    .unwrap_or(&self.unit),
            };
            at.insert(&record.id, unit);
            units.push(unit);
        }
        units
    }

    pub fn is_hidden(&self) -> bool {
        self.removed && self.conflicts.is_empty()
    }
}

impl ResourceChange {
    pub fn causes(&self) -> Vec<EventId> {
        let mut ids: Vec<_> = self.base.iter().cloned().collect();
        if let ResourceAction::Resolve { conflict } = &self.action {
            ids.push(conflict.clone());
        }
        ids
    }
    pub fn check_new(&self) -> Result<()> {
        use ResourceAction::*;
        let mut texts = vec![("reason", &self.reason)];
        match &self.action {
            Declare {
                label,
                unit,
                access,
                capability,
                ..
            } => texts.extend([
                ("action/label", label),
                ("action/unit", unit),
                ("action/access", access),
                ("action/capability", capability),
            ]),
            Observe { source, .. } | Consume { source, .. } => {
                texts.push(("action/source", source));
            }
            _ => {}
        }
        for (field, value) in texts {
            let name = field.rsplit('/').next().unwrap_or(field);
            require(
                !value
                    .split(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c))
                    .any(has_key_prefix),
                field,
                "resource_text_secret",
                secret_message(name),
            )?;
        }
        Ok(())
    }

    pub fn validate(&self, owner: bool) -> Result<()> {
        use ResourceAction::*;
        let meter = &self.meter;
        require(
            !meter.is_empty()
                && meter.len() <= RESOURCE_METER
                && meter
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "meter",
            "resource_meter",
            format!("`meter` takes 1 to {RESOURCE_METER} lowercase letters, digits or hyphens."),
        )?;
        check_text("meter", meter, RESOURCE_METER)?;
        check_text("reason", &self.reason, RESOURCE_TEXT)?;
        require(
            self.base.is_some() || matches!(self.action, Declare { .. }),
            "base",
            "resource_base",
            "Send `base`: the latest revision of this meter.",
        )?;
        match &self.action {
            Declare {
                label,
                unit,
                access,
                capability,
                ..
            } => {
                check_text("action/label", label, RESOURCE_TEXT)?;
                check_text("action/unit", unit, RESOURCE_UNIT)?;
                check_text("action/access", access, RESOURCE_TEXT)?;
                check_text("action/capability", capability, RESOURCE_TEXT)
            }
            Observe {
                source, at, reset, ..
            } => {
                check_text("action/source", source, RESOURCE_TEXT)?;
                require(
                    reset.is_none_or(|end| end > *at),
                    "action/reset",
                    "resource_reset",
                    "`reset` must be later than `at`.",
                )
            }
            Consume {
                source,
                scope,
                total,
                ..
            } => {
                check_text("action/source", source, RESOURCE_TEXT)?;
                require(
                    scope.as_ref().is_none_or(|s| s.amount <= *total),
                    "action/scope/amount",
                    "resource_scope",
                    "`scope.amount` cannot pass `total`.",
                )
            }
            Grant { .. } | Resolve { .. } => require(
                owner,
                "action/kind",
                "resource_owner_only",
                "Only the owner grants a limit or resolves a conflict. Ask the owner.",
            ),
            Receipt { status } => require(
                !owner && *status != Adjustment::Saved,
                "action/status",
                "resource_receipt",
                "A receipt comes from the agent and is received, applied or unable.",
            ),
            Allocate { .. } | Release {} | Remove {} => Ok(()),
        }
    }
}
