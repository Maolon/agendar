#![forbid(unsafe_code)]

use std::fmt;

use agendar_core::AgendarError;
use agendar_core::error::details;
use agendar_core::service::Service;

mod activity;
mod annotations;
mod card;
mod delivery;
mod demo;
mod detail;
mod detail_types;
mod icon;
mod mail;
mod mail_types;
mod open;
mod owner;
mod peer;
mod peer_types;
mod points;
mod read;
mod review;
mod review_types;
mod search;
mod shared;
mod snooze;
mod types;
mod wake;
mod wake_types;
mod write;

pub use demo::{LINE_MAX_CHARS, TEXT_MAX_BYTES, TEXT_MAX_LINES};
pub use detail::TIMELINE_MAX;
pub use detail_types::*;
pub use icon::{SVG_ICON_MAX_BYTES, SVG_ICON_MAX_PX, SVG_ICON_MIN_PX, render_svg_icon_png};
pub use mail::{HTML_REPORT_MAX_BYTES, REPORT_TEXT_MAX_BYTES};
pub use mail_types::*;
pub use peer_types::*;
pub use review_types::*;
pub use types::*;
pub use wake_types::*;

pub const NOT_IMPLEMENTED: &str = "E_NOT_IMPLEMENTED";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefusalCode {
    NotSynced,
    StaleRevision,
    AlreadyAnswered,
    Withdrawn,
    SurfaceNotAllowed,
    RefreshTimeout,
}

impl RefusalCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotSynced => "not_synced",
            Self::StaleRevision => "stale_revision",
            Self::AlreadyAnswered => "already_answered",
            Self::Withdrawn => "withdrawn",
            Self::SurfaceNotAllowed => "surface_not_allowed",
            Self::RefreshTimeout => "refresh_timeout",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SendBackDetail {
    SendBackRequiresReason,
    TooManyComments,
    BlankString,
    Length,
    ControlCharacter,
    DemoOutOfRange,
    LineOutOfRange,
    RegionOutOfRange,
    NoSuchDemo,
    AnchorKindMismatch,
    LineNotInDiff,
    LineNotInTranscript,
    DemoNotText,
    DemoNotOnDevice,
}

impl SendBackDetail {
    pub const ALL: [Self; 14] = [
        Self::SendBackRequiresReason,
        Self::TooManyComments,
        Self::BlankString,
        Self::Length,
        Self::ControlCharacter,
        Self::DemoOutOfRange,
        Self::LineOutOfRange,
        Self::RegionOutOfRange,
        Self::NoSuchDemo,
        Self::AnchorKindMismatch,
        Self::LineNotInDiff,
        Self::LineNotInTranscript,
        Self::DemoNotText,
        Self::DemoNotOnDevice,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SendBackRequiresReason => "send_back_requires_reason",
            Self::TooManyComments => "too_many_comments",
            Self::BlankString => "blank_string",
            Self::Length => "length",
            Self::ControlCharacter => "control_character",
            Self::DemoOutOfRange => "demo_out_of_range",
            Self::LineOutOfRange => "line_out_of_range",
            Self::RegionOutOfRange => "region_out_of_range",
            Self::NoSuchDemo => "no_such_demo",
            Self::AnchorKindMismatch => "anchor_kind_mismatch",
            Self::LineNotInDiff => "line_not_in_diff",
            Self::LineNotInTranscript => "line_not_in_transcript",
            Self::DemoNotText => "demo_not_text",
            Self::DemoNotOnDevice => "demo_not_on_device",
        }
    }

    pub(crate) fn of(error: &AgendarError) -> Option<Self> {
        let code = error.detail()?;
        Self::ALL.into_iter().find(|detail| detail.as_str() == code)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FfiError {
    Core {
        code: String,
        detail: Option<String>,
        field: Option<String>,
        retryable: bool,
        message: String,
    },
    Refused {
        code: RefusalCode,
        message: String,
    },
    SendBackRefused {
        detail: SendBackDetail,
        comment: Option<u32>,
        message: String,
    },
}

impl FfiError {
    #[allow(dead_code)]
    pub(crate) fn refused(code: RefusalCode, message: impl Into<String>) -> Self {
        Self::Refused {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for FfiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core {
                code,
                detail,
                message,
                ..
            } => match detail {
                Some(detail) => write!(formatter, "{code} ({detail}): {message}"),
                None => write!(formatter, "{code}: {message}"),
            },
            Self::Refused { code, message } => {
                write!(formatter, "refused ({}): {message}", code.as_str())
            }
            Self::SendBackRefused {
                detail, message, ..
            } => write!(
                formatter,
                "send-back refused ({}): {message}",
                detail.as_str()
            ),
        }
    }
}

impl std::error::Error for FfiError {}

impl From<AgendarError> for FfiError {
    fn from(error: AgendarError) -> Self {
        let detail = error.detail().and_then(details::listed);
        let message = match (error.detail(), detail) {
            (Some(unlisted), None) => format!("{} [{unlisted}]", error.message()),
            _ => error.message().to_owned(),
        };
        Self::Core {
            code: error.code().as_str().to_owned(),
            detail: detail.map(str::to_owned),
            field: error.field().map(str::to_owned),
            retryable: error.retryable(),
            message,
        }
    }
}

pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

pub struct Session {
    service: Service,
}

#[cfg(test)]
mod tests {
    use agendar_core::{AgendarError, ErrorCode};

    use super::FfiError;

    #[test]
    fn a_core_error_crosses_field_for_field() {
        let error = AgendarError::validation_at("/until", "snooze_too_long", "Too long.")
            .with_hint("Shorter.")
            .with_retryable(true);
        assert_eq!(
            FfiError::from(error),
            FfiError::Core {
                code: "E_VALIDATION".to_owned(),
                detail: Some("snooze_too_long".to_owned()),
                field: Some("/until".to_owned()),
                retryable: true,
                message: "Too long.".to_owned(),
            }
        );
        let bare = FfiError::from(AgendarError::new(ErrorCode::Io, "No."));
        assert_eq!(
            bare,
            FfiError::Core {
                code: "E_IO".to_owned(),
                detail: None,
                field: None,
                retryable: false,
                message: "No.".to_owned(),
            }
        );
    }

    #[test]
    fn a_detail_the_contract_does_not_list_stays_in_the_message() {
        for unlisted in ["sqlite: disk I/O error", "check_spawn", "Not A Code"] {
            let error = AgendarError::new(ErrorCode::Index, "Cannot read.").with_detail(unlisted);
            let FfiError::Core {
                detail, message, ..
            } = FfiError::from(error)
            else {
                panic!("a core error");
            };
            assert_eq!(detail, None, "{unlisted}");
            assert_eq!(message, format!("Cannot read. [{unlisted}]"));
        }
    }
}
