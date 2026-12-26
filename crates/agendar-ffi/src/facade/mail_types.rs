#![forbid(unsafe_code)]

use super::{Attachment, DemoText};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MailThreadStatus {
    Open,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailReaction {
    pub emoji: String,
    pub by_owner: bool,
    pub actor_label: String,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailImage {
    pub file: Attachment,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportAsset {
    pub name: String,
    pub file: Attachment,
    pub poster: Option<Attachment>,
    pub caption: Option<String>,
    pub duration_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailArtifact {
    File {
        name: String,
        file: Attachment,
    },
    Report {
        report_id: Option<String>,
        title: String,
        summary: Option<String>,
        report_kind: Option<String>,
        domain: Option<String>,
        file: Attachment,
        assets: Vec<ReportAsset>,
    },
    Video {
        file: Attachment,
        poster: Option<Attachment>,
        caption: Option<String>,
        duration_ms: Option<u32>,
    },
    Diff {
        title: String,
        file: Attachment,
        files: Option<u32>,
        added: Option<u32>,
        removed: Option<u32>,
    },
    Check {
        label: String,
        passed: bool,
        summary: Option<String>,
    },
    Ref {
        ref_kind: String,
        value: String,
        label: Option<String>,
    },
    Snippet {
        title: Option<String>,
        text: String,
    },
    EvidenceImage {
        file: Attachment,
        alt: String,
    },
    Decision {
        ask_id: String,
        question: String,
        is_open: bool,
        need_id: Option<String>,
        chose_label: Option<String>,
    },
    Annotations {
        doc: Attachment,
        report_id: Option<String>,
        items: Vec<ReportAnnotation>,
    },
    AnnotationReplies {
        to: String,
        items: Vec<AnnotationReplyItem>,
    },
    ThreadRef {
        project: String,
        thread_id: String,
        title: Option<String>,
    },
    Handoff {
        handoff_id: String,
        chain_id: String,
        to_project: String,
        to_project_title: String,
        to_thread: String,
        to_thread_title: String,
        hop: u8,
        max_hops: u8,
        status: HandoffStatus,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandoffStatus {
    PendingApproval,
    Waiting,
    Accepted,
    Completed,
    Declined,
    Stopped,
    BudgetExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandoffHumanAction {
    Approve,
    Decline,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailThreadBacklink {
    pub project: String,
    pub project_title: String,
    pub thread_id: String,
    pub message_id: String,
    pub title: String,
    pub status: MailThreadStatus,
    pub created_at: String,
    pub by_owner: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailHandoff {
    pub id: String,
    pub chain_id: String,
    pub hop: u8,
    pub max_hops: u8,
    pub from_project: String,
    pub from_project_title: String,
    pub from_thread: String,
    pub from_thread_title: String,
    pub to_project: String,
    pub to_project_title: String,
    pub to_thread: String,
    pub to_thread_title: String,
    pub in_reply_to: Option<String>,
    pub from_owner: bool,
    pub author_label: String,
    pub from_session: Option<String>,
    pub target_session: Option<String>,
    pub summary: String,
    pub created_at: String,
    pub status: HandoffStatus,
    pub acked_by: Option<MailAck>,
    pub updated_at: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewThreadRef {
    pub project: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHandoff {
    pub to_project: String,
    pub to_thread: String,
    pub max_hops: Option<u8>,
    pub in_reply_to: Option<String>,
    pub target_session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextQuoteAnchor {
    pub block: String,
    pub line: u32,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    pub section: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportAnnotation {
    pub anchor: TextQuoteAnchor,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnnotationState {
    Addressed,
    Declined,
    Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnnotationStatus {
    Open,
    Addressed,
    Declined,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationReplyItem {
    pub n: u8,
    pub state: AnnotationState,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationReplyView {
    pub message_id: String,
    pub state: AnnotationState,
    pub text: String,
    pub created_at: String,
    pub agent_label: String,
    pub harness: Option<String>,
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationItemView {
    pub n: u8,
    pub anchor: TextQuoteAnchor,
    pub text: String,
    pub status: AnnotationStatus,
    pub reply: Option<AnnotationReplyView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationBatchView {
    pub message_id: String,
    pub thread_id: String,
    pub created_at: String,
    pub author_role: String,
    pub report_id: Option<String>,
    pub doc: Attachment,
    pub items: Vec<AnnotationItemView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportAnnotationsView {
    pub doc_sha256: String,
    pub open_count: u32,
    pub batches: Vec<AnnotationBatchView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailMessage {
    pub id: String,
    pub by_owner: bool,
    pub author_label: String,
    pub harness: Option<String>,
    pub body: String,
    pub attachments: Vec<MailImage>,
    pub artifacts: Vec<MailArtifact>,
    pub created_at: String,
    pub edited_at: Option<String>,
    pub reactions: Vec<MailReaction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailAck {
    pub emoji: String,
    pub agent_label: String,
    pub session: String,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailThread {
    pub id: String,
    pub project: String,
    pub project_title: String,
    pub subject: Option<String>,
    pub node: Option<String>,
    pub step_title: Option<String>,
    pub status: MailThreadStatus,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
    pub messages: Vec<MailMessage>,
    pub needs_agent_ack: bool,
    pub needs_human_read: bool,
    pub human_read_up_to: Option<String>,
    pub first_unread_message_id: Option<String>,
    pub acked_by: Vec<MailAck>,
    pub tags: Vec<String>,
    pub tags_by: Option<String>,
    pub referenced_by: Vec<MailThreadBacklink>,
    pub incoming_handoffs: Vec<MailHandoff>,
    pub outgoing_handoffs: Vec<MailHandoff>,
    pub needs_peer_handoff: bool,
    pub has_pending_handoff_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailTagCount {
    pub tag: String,
    pub threads: u32,
    pub open_threads: u32,
    pub last_used_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailReportOption {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub kind: Option<String>,
    pub domain: Option<String>,
    pub assets: Vec<ReportAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailImageUpload {
    pub data: Vec<u8>,
    pub ext: String,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailWriteResult {
    pub thread_id: String,
    pub message_id: String,
    pub writer_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailTextBlob {
    pub state: DemoText,
    pub text: String,
}
