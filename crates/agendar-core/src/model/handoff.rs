use serde::{Deserialize, Serialize};

use crate::model::ids::{EventId, ProjectSlug, SessionId, UtcTime};
use crate::model::mail::{MailAckSummary, MailAuthor, MailThreadStatus};

pub const DEFAULT_HANDOFF_MAX_HOPS: u8 = 4;
pub const MAX_HANDOFF_MAX_HOPS: u8 = 8;
pub const MAX_HANDOFF_NOTE: usize = 300;
pub const MAX_HANDOFF_SUMMARY: usize = 240;
pub const HANDOFF_APPROVAL_EXTENSION: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffAction {
    Approve,
    Decline,
    Ack,
    Complete,
    Stop,
}

impl HandoffAction {
    pub const fn human_only(self) -> bool {
        matches!(self, Self::Approve | Self::Decline | Self::Stop)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Decline => "decline",
            Self::Ack => "ack",
            Self::Complete => "complete",
            Self::Stop => "stop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailHandoffEvent {
    pub handoff_id: EventId,
    pub chain_id: EventId,
    pub actor: MailAuthor,
    pub action: HandoffAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hops: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffStatus {
    PendingApproval,
    Waiting,
    Accepted,
    Completed,
    Declined,
    Stopped,
    BudgetExhausted,
}

impl HandoffStatus {
    pub const fn needs_human(self) -> bool {
        matches!(self, Self::PendingApproval | Self::BudgetExhausted)
    }

    pub const fn is_final(self) -> bool {
        matches!(self, Self::Completed | Self::Declined | Self::Stopped)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Waiting => "waiting",
            Self::Accepted => "accepted",
            Self::Completed => "completed",
            Self::Declined => "declined",
            Self::Stopped => "stopped",
            Self::BudgetExhausted => "budget_exhausted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailHandoffState {
    pub id: EventId,
    pub chain_id: EventId,
    pub hop: u8,
    pub max_hops: u8,
    pub from_project: ProjectSlug,
    pub from_project_title: String,
    pub from_thread: EventId,
    pub from_thread_title: String,
    pub to_project: ProjectSlug,
    pub to_project_title: String,
    pub to_thread: EventId,
    pub to_thread_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<EventId>,
    pub from_human: bool,
    pub author_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session: Option<SessionId>,
    pub summary: String,
    pub created_at: UtcTime,
    pub status: HandoffStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acked_by: Option<MailAckSummary>,
    pub updated_at: UtcTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailThreadBacklink {
    pub project: ProjectSlug,
    pub project_title: String,
    pub thread_id: EventId,
    pub message_id: EventId,
    pub title: String,
    pub status: MailThreadStatus,
    pub created_at: UtcTime,
    pub by_human: bool,
}
