#![forbid(unsafe_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Guard {
    Easy,
    Choose,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Risk {
    Easy,
    Costly,
    Irreversible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Surface {
    App,
    Notification,
    Island,
    Watch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeedKind {
    Decide,
    Rescue,
    Confirm,
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RescueAction {
    Handoff,
    Pause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReceiptStep {
    Saved,
    AgentHasIt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AskMode {
    Auto,
    Assume,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    Low,
    Med,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepProgress {
    Planned,
    Doing,
    Done,
    Verified,
    Dropped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactClaim {
    AgentSays,
    Seen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepKind {
    Task,
    Watch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepPhase {
    InReview,
    SentBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepGate {
    Open,
    AwaitingDecision,
    AwaitingUpstream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActivityKind {
    SessionStarted,
    SessionBack,
    SessionEnded,
    ProjectDescribed,
    PlanUpdated,
    Started,
    Finished,
    Dropped,
    Update,
    Asked,
    Answered,
    Applied,
    Withdrawn,
    Report,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewState {
    Pending,
    Accepted,
    SentBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Option { id: String },
    Own { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardStatus {
    Open,
    AnsweredHere {
        label: String,
        answer_id: String,
    },
    AnsweredElsewhere {
        label: String,
        host: String,
        answer_id: String,
    },
    Defaulted {
        label: String,
        at: String,
    },
    Withdrawn,
    Superseded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeWindow {
    pub earliest: String,
    pub latest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EtaWindow {
    pub min_s: u32,
    pub max_s: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSeen {
    pub host: String,
    pub last_event_at: String,
    pub is_self: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
    pub evaluated_at: String,
    pub event_set_digest: Option<String>,
    pub generation: u64,
    pub events: u32,
    pub this_host: String,
    pub hosts: Vec<HostSeen>,
    pub waiting: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedRow {
    pub id: String,
    pub kind: NeedKind,
    pub project: String,
    pub project_title: String,
    pub node: Option<String>,
    pub step_title: Option<String>,
    pub source: String,
    pub question: String,
    pub question_msg_json: Option<String>,
    pub reason: String,
    pub reason_msg_json: Option<String>,
    pub since: String,
    pub waiting_minutes: u64,
    pub stalled_agents: u32,
    pub default_at: Option<String>,
    pub revision: String,
    pub guard: Option<Guard>,
    pub snoozed_until: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StallReason {
    NeedsYou,
    SentBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    pub session: String,
    pub project: String,
    pub node: Option<String>,
    pub step_title: Option<String>,
    pub harness: String,
    pub since: String,
    pub stall: Option<StallReason>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoneRow {
    pub id: String,
    pub text: String,
    pub project: String,
    pub node: Option<String>,
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowBoard {
    pub needs: Vec<NeedRow>,
    pub snoozed: Vec<NeedRow>,
    pub moving: Vec<AgentRow>,
    pub stalled: Vec<AgentRow>,
    pub done_since: Vec<DoneRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub slug: String,
    pub title: String,
    pub glyph: String,
    pub needs: u32,
    pub moving: u32,
    pub stalled: u32,
    pub stopped_steps: u32,
    pub watching: u32,
    pub live_points: u32,
    pub last_event: Option<String>,
    pub icon: Option<super::review_types::Attachment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepRow {
    pub node: String,
    pub title: String,
    pub progress: StepProgress,
    pub milestone: Option<String>,
    pub paused: bool,
    pub dropped_by_owner: bool,
    pub holder: Option<String>,
    pub expected_finish: Option<TimeWindow>,
    pub phase: Option<StepPhase>,
    pub gate: StepGate,
    pub deadline: Option<String>,
    pub priority: u8,
    pub depends_on: Vec<String>,
    pub late_by_s: u64,
    pub kind: StepKind,
    pub watch_for: Option<String>,
    pub heartbeat_s: Option<u32>,
    pub watching_since: Option<String>,
    pub last_word: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectForecast {
    pub open_steps: u32,
    pub in_progress: u32,
    pub abandoned: u32,
    pub not_started: u32,
    pub agents: u32,
    pub work_low_ms: u64,
    pub work_high_ms: u64,
    pub finish: Option<TimeWindow>,
    pub basis_steps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPage {
    pub row: ProjectRow,
    pub goal: String,
    pub brief: String,
    pub steps: Vec<StepRow>,
    pub forecast: Option<ProjectForecast>,
    pub needs: Vec<NeedRow>,
    pub activity: Vec<ActivityRow>,
    pub points: Vec<PointRow>,
    pub stats: ProjectStats,
    pub calibration: Vec<CalibrationRow>,
    pub deliveries: Vec<DeliveryRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    pub at: String,
    pub kind: ActivityKind,
    pub text: String,
    pub msg_json: Option<String>,
    pub detail: Option<String>,
    pub node: Option<String>,
    pub step_title: Option<String>,
    pub actor: String,
    pub harness: Option<String>,
    pub by_owner: bool,
    pub events: u32,
    pub has_report: bool,
    pub attempt: Option<String>,
    pub point_id: Option<String>,
    pub delivery_id: Option<String>,
    pub proof: Vec<ActivityProof>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStats {
    pub agents_running: u32,
    pub agents_idle: u32,
    pub agents_stalled: u32,
    pub finished_24h: u32,
    pub agent_ms_24h: u64,
    pub median_step_ms: Option<u64>,
    pub timed_steps: u32,
    pub instant_excluded: u32,
    pub tokens: Option<TokenUsage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsageCoverage {
    Complete,
    Partial,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessTokenUsage {
    pub harness: String,
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    pub reasoning: Option<u64>,
    pub requests: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub cache_write: u64,
    pub cache_read: u64,
    pub output: u64,
    pub reasoning: Option<u64>,
    pub coverage: UsageCoverage,
    pub partial_reasons: Vec<String>,
    pub through: Option<String>,
    pub by_harness: Vec<HarnessTokenUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalibrationRow {
    pub harness: String,
    pub samples: u32,
    pub ratio_milli: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryRow {
    pub delivery_id: String,
    pub name: String,
    pub node: String,
    pub step_title: String,
    pub review: ReviewState,
    pub need_id: Option<String>,
    pub demos: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardOption {
    pub id: String,
    pub label: String,
    pub consequence: String,
    pub cost: Option<String>,
    pub eta: Option<EtaWindow>,
    pub risk: Risk,
    pub external: bool,
    pub has_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardFact {
    pub text: String,
    pub claim: FactClaim,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoneCriterion {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardMedia {
    pub file: super::Attachment,
    pub poster: Option<super::Attachment>,
    pub caption: Option<String>,
    pub duration_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub ask_id: String,
    pub project: String,
    pub project_title: String,
    pub node: String,
    pub step_title: String,
    pub revision: String,
    pub guard: Guard,
    pub risk: Risk,
    pub external: bool,
    pub risk_words: Vec<String>,
    pub mode: AskMode,
    pub question: String,
    pub why_now: String,
    pub status: CardStatus,
    pub options: Vec<CardOption>,
    pub recommended_option: String,
    pub recommended_confidence: Confidence,
    pub recommended_because: String,
    pub own_max_chars: u32,
    pub facts: Vec<CardFact>,
    pub done_when: Vec<DoneCriterion>,
    pub unblocks: Vec<String>,
    pub stalled_agents: u32,
    pub since: String,
    pub default_at: Option<String>,
    pub default_option: Option<String>,
    pub media: Vec<CardMedia>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub answer_id: String,
    pub ask_id: String,
    pub project: String,
    pub chose_label: String,
    pub own_text: Option<String>,
    pub written_at: String,
    pub writer_file: String,
    pub step: ReceiptStep,
    pub acked_at: Option<String>,
    pub released: Vec<String>,
    pub next_need_id: Option<String>,
    pub agent_still_on: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointAction {
    Pause,
    Resume,
    Abort,
    Revert,
    Discuss,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointOutcome {
    Applied,
    Paused,
    Resumed,
    Aborted,
    Reverted,
    Changed,
    Incomplete,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointMessage {
    pub id: String,
    pub author: Option<String>,
    pub body: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointRow {
    pub id: String,
    pub revision: String,
    pub owner: String,
    pub node: String,
    pub attempt: String,
    pub step_title: String,
    pub agent: String,
    pub at: String,
    pub choice: String,
    pub reason: String,
    pub consequence: String,
    pub next: String,
    pub alternative: Option<String>,
    pub user_visible: bool,
    pub scope_change: bool,
    pub costly: bool,
    pub live: bool,
    pub held: bool,
    pub applied: bool,
    pub pending: Option<PointAction>,
    pub outcome: Option<PointOutcome>,
    pub detail: Option<String>,
    pub affected: Vec<String>,
    pub messages: Vec<PointMessage>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityProof {
    pub label: String,
    pub passed: Option<bool>,
    pub detail: Option<String>,
}
