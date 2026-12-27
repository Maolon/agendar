#![forbid(unsafe_code)]

use super::ReviewState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DemoText {
    Loaded,
    NotOnDevice,
    TooLarge,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Add,
    Del,
    Context,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provenance {
    Seen,
    AgentSays,
    NotProvenYet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckResult {
    Passed,
    Failed,
    NotProven,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    SendBack {
        reason: Option<String>,
        comments: Vec<NewComment>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewComment {
    pub place: CommentPlace,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentPlace {
    DiffLine {
        demo: u8,
        file: String,
        old_side: bool,
        line: u32,
        quote: String,
    },
    TranscriptLine {
        demo: u8,
        line: u32,
        quote: String,
    },
    Region {
        demo: u8,
        x: u16,
        y: u16,
        w: u16,
        h: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Demo {
    Screenshot {
        file: Attachment,
        alt: String,
    },
    CliTranscript {
        transcript: Transcript,
    },
    PreviewUrl {
        url: String,
    },
    Recording {
        file: Attachment,
        poster: Attachment,
    },
    Diff {
        diff: DiffDemo,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    pub ext: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub file: Attachment,
    pub state: DemoText,
    pub text: String,
    pub lines_total: u32,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub path: String,
    pub hunk: u32,
    pub why: String,
    pub header: Option<String>,
    pub lines: Vec<DiffLine>,
    pub lines_total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffDemo {
    pub file: Attachment,
    pub state: DemoText,
    pub commit: String,
    pub files_total: u32,
    pub hunks_total: u32,
    pub added_total: u32,
    pub removed_total: u32,
    pub hunks: Vec<DiffHunk>,
    pub omitted: Vec<DiffFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryCriterion {
    pub id: String,
    pub text: String,
    pub provenance: Provenance,
    pub agent_result: CheckResult,
    pub seen_result: Option<CheckResult>,
    pub conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disclosure {
    pub proven: Vec<String>,
    pub not_proven_yet: Vec<String>,
    pub faked_for_now: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundComment {
    pub n: u32,
    pub place: CommentPlace,
    pub text: String,
    pub reply: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRound {
    pub delivery_id: String,
    pub name: String,
    pub sent_back_at: String,
    pub reason: Option<String>,
    pub reply: Option<String>,
    pub comments: Vec<RoundComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub delivery_id: String,
    pub project: String,
    pub project_title: String,
    pub node: String,
    pub step_title: String,
    pub name: String,
    pub revision: String,
    pub review: ReviewState,
    pub superseded: bool,
    pub need_id: Option<String>,
    pub since: Option<String>,
    pub asked: Option<String>,
    pub demos: Vec<Demo>,
    pub criteria: Vec<DeliveryCriterion>,
    pub disclosure: Disclosure,
    pub unblocks: Vec<String>,
    pub answers: Option<ReviewRound>,
    pub sent_back: Option<ReviewRound>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReceipt {
    pub review_id: String,
    pub delivery_id: String,
    pub project: String,
    pub review: ReviewState,
    pub written_at: String,
    pub writer_file: String,
    pub next_need_id: Option<String>,
}
