import type { Msg } from "../i18n/msg";

export type Ulid = string;
export type EventId = Ulid;
export type SessionId = Ulid;
export type VaultId = Ulid;
export type HostId = string;
export type ProjectSlug = string;
export type NodePath = string;
export type Sha256 = string;
export type UtcTime = string;
export type OptionId = string;
export type CriterionId = string;
export type RuleId = string;

export type Harness =
  | "claude_code"
  | "codex"
  | "generic"
  | "pi"
  | "herdr"
  | "opencode"
  | "cursor"
  | "dsh"
  | "agy"
  | "gemini";
export type Reversibility = "easy" | "costly" | "irreversible";
export type Reach = "local" | "wide";
export type Domain = "ux" | "arch" | "code";
export type Mode = "auto" | "assume" | "ask";
export type Confidence = "low" | "med" | "high";
export type Claim = "agent_says" | "seen";
export type CheckResult = "passed" | "failed" | "not_proven";
export type DemoKind = "screenshot" | "cli_transcript" | "preview_url" | "recording" | "diff";
export type Progress = "planned" | "doing" | "done" | "verified" | "dropped";
export type Phase = "in_review" | "sent_back";
export type Gate = "open" | "awaiting_decision" | "awaiting_upstream";
export type Basis = "firm" | "assumed" | "tainted";
export type Liveness = "live" | "quiet" | "lost";
export type DecisionLifecycle = "open" | "answered" | "acked" | "withdrawn" | "defaulted" | "amended";
export type ReceiptSource = "human" | "assumed" | "auto";
export type ReviewState = "pending" | "accepted" | "sent_back";
export type Provenance = "seen" | "agent_says" | "not_proven_yet";
export type NeedKind = "decide" | "rescue" | "confirm" | "review";
export type Variance = "rework" | "stopped" | "no_demo" | "active" | "quiet";
export type Health = "healthy" | "degraded" | "offline";
export type NotificationPermission = "unknown" | "granted" | "denied";
export type ActionAvailability = "unknown" | "available" | "unavailable";
export type Theme = "system" | "light" | "dark";
export type BriefSection =
  | "delivered"
  | "coming_up"
  | "needs_you"
  | "if_you_wait"
  | "by_default"
  | "at_risk";
export type Preset = "balanced" | "strict" | "autopilot" | "custom";
export type Guard = "easy" | "choose" | "confirm";

export interface EtaRange {
  min_s: number;
  max_s: number;
}

export interface TimeRange {
  earliest: UtcTime;
  latest: UtcTime;
}

export interface BlobRef {
  host: HostId;
  sha256: Sha256;
  ext: string;
  bytes: number;
}

export interface Agent {
  session: SessionId;
  harness: Harness;
}

export interface Criterion {
  id: CriterionId;
  text: string;
}

export interface Disclosure {
  proven: string[];
  not_proven_yet: string[];
  faked_for_now: string[];
}

export interface DemoCheck {
  criterion: CriterionId;
  argv: string[];
  cwd: string;
  timeout_s: number;
}

export interface DemoBody {
  check?: DemoCheck;
  [member: string]: unknown;
}

export interface Demo {
  kind: DemoKind;
  body: DemoBody;
}

export interface DiffShown {
  path: string;
  hunk: number;
  why: string;
}

export interface DiffFile {
  path: string;
  added: number;
  removed: number;
}

export interface DiffDemoBody {
  blob: BlobRef;
  commit: string;
  files_total: number;
  hunks_total: number;
  added_total: number;
  removed_total: number;
  shown: DiffShown[];
  omitted: DiffFile[];
}

export interface DecisionOption {
  id: OptionId;
  label: string;
  consequence: string;
  reversibility: Reversibility;
  external: boolean;
  cost?: string;
  eta?: EtaRange;
  icon?: string;
  image?: BlobRef;
}

export interface Recommendation {
  option: OptionId;
  confidence: Confidence;
  because: string;
}

export interface Fact {
  text: string;
  claim: Claim;
  observation?: EventId;
}

export type CardEvidence =
  | { kind: "bullets"; items: string[] }
  | { kind: "table"; rows: string[][] };

export type OnTimeout =
  | { kind: "hold" }
  | { kind: "proceed_as_assumption"; after_s: number };

export interface CardMedia {
  blob: BlobRef;
  poster?: BlobRef;
  caption?: string;
  duration_ms?: number;
}

export interface DecisionCard {
  why_now: string;
  question: string;
  reversibility: Reversibility;
  reach: Reach;
  external: boolean;
  domain: Domain;
  options: DecisionOption[];
  recommended: Recommendation;
  already_checked: Fact[];
  done_when: Criterion[];
  evidence?: CardEvidence;
  on_timeout: OnTimeout;
  report?: BlobRef;
  media?: CardMedia[];
}

export interface Diagnostic {
  id: string;
  code: string;
  project?: ProjectSlug;
  event?: EventId;
  message: string;
}

export interface State {
  projects: Record<ProjectSlug, ProjectState>;
  diagnostics: Diagnostic[];
  event_set_digest: Sha256;
  evaluated_at: UtcTime;
}

export interface PolicyCells {
  easy_local: Mode;
  easy_wide: Mode;
  costly_local: Mode;
  costly_wide: Mode;
  irreversible_local: Mode;
  irreversible_wide: Mode;
}

export interface Budget {
  max_speculative_features: number;
  max_pending_slices: number;
  max_demo_gap_s: number;
}

export interface BudgetUsage {
  speculative_features: number;
  pending_slices: number;
  demo_gap_s: number;
  demo_gap_node?: string;
  blocked: boolean;
  reasons: string[];
}

export interface PolicySet {
  preset: Preset;
  cells: PolicyCells;
  domain_floor: Partial<Record<Domain, Mode>>;
  budget: Budget;
  require_human_review: boolean;
  allow_timeouts: boolean;
}

export interface PolicyState {
  value: PolicySet;
  revision: Sha256;
}

export interface RuleSet {
  rule_id: RuleId;
  text: string;
  enabled: boolean;
}

export interface RuleState {
  value: RuleSet;
  revision: Sha256;
}

export interface EtaState {
  agent_range: EtaRange;
  anchor: UtcTime;
  paused_s: number;
  agent_finish: TimeRange;
  likely_finish?: TimeRange;
  ratio_milli?: number;
  late_by_s: number;
  paused: boolean;
}

export interface Calibration {
  harness: Harness;
  samples: number;
  ratio_milli: number;
}

export type Lease = "held" | "stalled" | "free";

export interface PeerHandoffHold {
  handoff_id: EventId;
  project: ProjectSlug;
  thread_id: EventId;
}

export interface ClaimState {
  state: Lease;
  since: UtcTime;
  last_word: UtcTime;
  waiting_on?: EventId;
  waiting_on_handoff?: PeerHandoffHold;
  sync_lag?: boolean;
}

export type CorrectionRule = "accepted" | "sent_back" | "lost" | "silent" | "closed_after_accept";

export interface Correction {
  rule: CorrectionRule;
  since: UtcTime;
  evidence: EventId[];
}

export interface TakenFrom {
  attempt: EventId;
  session: SessionId;
  at: UtcTime;
  granted_by?: EventId;
}

export interface TakeoverGrant {
  session: SessionId;
  ask: EventId;
  answer: EventId;
}

export type FeatureKind = "task" | "watch";

export interface FeatureState {
  node: NodePath;
  title: string;
  slice: string;
  demo_kind: DemoKind;
  milestone?: string;
  deadline?: UtcTime;
  priority: number;
  paused: boolean;
  handoff: boolean;
  depends_on: NodePath[];
  field_sources: Record<string, EventId>;
  progress: Progress;
  phase?: Phase;
  claim?: ClaimState;
  correction?: Correction;
  taken_from?: TakenFrom;
  takeover_grants?: TakeoverGrant[];
  gate: Gate;
  basis: Basis;
  liveness: Liveness;
  attempt?: EventId;
  session?: SessionId;
  assumptions: EventId[];
  taints: EventId[];
  waits_on: string[];
  unblocks: NodePath[];
  eta?: EtaState;
  last_pulse?: EventId;
  handoff_event?: EventId;
  handoff_consumed_by?: EventId;
  handoff_pending?: boolean;
  untouched?: boolean;
  owner_drop?: OwnerDrop;
  dormant?: boolean;
  owner_close?: OwnerClose;
  kind?: FeatureKind;
  watch_for?: string;
  heartbeat_s?: number;
  watching_since?: UtcTime;
  field_revisions: Record<string, Sha256>;
  graph_revision: Sha256;
}

export interface OwnerDrop {
  event: EventId;
  at: UtcTime;
  note?: string;
}

export type CloseReason = "completed" | "superseded";

export interface OwnerClose {
  event: EventId;
  at: UtcTime;
  reason: CloseReason;
  superseded_by?: NodePath;
  note?: string;
}

export type PulseEvidence =
  | { kind: "check"; label: string; passed: boolean; summary?: string }
  | {
      kind: "ref";
      ref_kind: string;
      value: string;
      label?: string;
    }
  | { kind: "snippet"; title?: string; text: string }
  | { kind: "image"; blob: BlobRef; alt: string };

export interface DecisionState {
  id: EventId;
  node: NodePath;
  card: DecisionCard;
  mode: Mode;
  lifecycle: DecisionLifecycle;
  effective_receipt?: EventId;
  applied_answer?: EventId;
  answer_history: EventId[];
  ack_history: EventId[];
  default_at?: UtcTime;
  assumed_at?: UtcTime;
  built_on: NodePath[];
  pending_pivot: boolean;
  superseded_by?: EventId;
  withdrawn_by?: EventId;
  revision: Sha256;
  risk?: Reversibility;
  guard?: Guard;
  change?: { acked: boolean } | null;
}

export interface Receipt {
  id: EventId;
  ask: EventId;
  node: NodePath;
  source: ReceiptSource;
  chose: DecisionOption;
  ruled_out: DecisionOption[];
  done_when: Criterion[];
  expected_eta?: EtaRange;
  created_at: UtcTime;
  expected_finish?: TimeRange;
}

export interface ProjectedCriterion {
  criterion: Criterion;
  agent_result: CheckResult;
  seen_result?: CheckResult;
  observation?: EventId;
  provenance: Provenance;
  conflict: boolean;
  observation_history: EventId[];
  observation_frontier: EventId[];
}

export interface DeliveryState {
  id: EventId;
  node: NodePath;
  attempt: EventId;
  receipt?: EventId;
  name: string;
  demos: Demo[];
  criteria: ProjectedCriterion[];
  disclosure: Disclosure;
  review: ReviewState;
  review_event?: EventId;
  superseded_by?: EventId;
  review_history: EventId[];
  review_frontier: EventId[];
  review_conflict: boolean;
  supersedes?: EventId;
  replies?: Reply[];
  sent_back?: SentBackNote;
  check_proposals?: DemoCheck[];
  revision: Sha256;
}

export interface SessionState {
  id: SessionId;
  host: HostId;
  harness: Harness;
  last_event: EventId;
  last_event_ts: UtcTime;
  current_node?: NodePath;
  liveness: Liveness;
  lost_event?: EventId;
  stalled_on: EventId[];
  parent?: SessionId;
  children?: SessionId[];
  role?: SessionRole;
  model?: string;
  effort?: string;
}

export type SessionRole = "orchestrator" | "worker" | "solo";

export interface NeedsYouItem {
  id: string;
  kind: NeedKind;
  project: ProjectSlug;
  node?: NodePath;
  source: EventId;
  question: string;
  since: UtcTime;
  stalled_agents: number;
  waiting_minutes: number;
  weight_x2: number;
  score_x2: number;
  reason: string;
  reason_msg?: Msg;
  question_msg?: Msg;
  unblocks: NodePath[];
  closed_step?: { since: UtcTime; folded?: boolean };
  snoozed_until?: UtcTime;
  snooze_limit?: UtcTime;
  revision: Sha256;
}

export interface ProjectSummary {
  slug: ProjectSlug;
  title: string;
  brief: string;
  goal: string;
  glyph: string;
  archived: boolean;
  icon?: BlobRef;
  variance: Variance;
  active_agents: number;
  stalled_agents: number;
  stopped_steps?: number;
  stale_steps?: number;
  watching_count?: number;
  needs_count: number;
  feature_counts: Partial<Record<Progress, number>>;
  last_demo?: UtcTime;
  last_event?: UtcTime;
  host_as_of: Record<HostId, UtcTime>;
  budget: BudgetUsage;
  calibration: Calibration[];
  mail_open?: number;
  mail_unacked?: number;
  mail_unread_replies?: number;
}

export type PointAction = "pause" | "resume" | "abort" | "revert";
export interface PointRequest {
  project: ProjectSlug;
  id: EventId;
  revision: EventId;
  owner: SessionId;
  action: PointAction;
  request_id: Ulid;
}

export interface DecisionPoint {
  id: EventId;
  node: NodePath;
  attempt: EventId;
  agent: Agent;
  revision: EventId;
  ts: UtcTime;
  report: {
    choice: string;
    reason: string;
    consequence: string;
    next: string;
    alternative?: string | null;
    user_visible: boolean;
    scope_change: boolean;
    costly: boolean;
  };
  pending: PointAction | null;
  outcome: "applied" | "paused" | "resumed" | "aborted" | "reverted" | "changed" | "incomplete" | null;
  detail: string | null;
  applied: boolean;
  held: boolean;
}

export interface ProjectState {
  resources?: Record<string, import("./resources").Resource>;
  points?: Record<EventId, DecisionPoint>;
  summary: ProjectSummary;
  features: Record<NodePath, FeatureState>;
  decisions: Record<EventId, DecisionState>;
  receipts: Record<EventId, Receipt>;
  deliveries: Record<EventId, DeliveryState>;
  rules: RuleState[];
  policy: PolicyState;
  sessions: Record<SessionId, SessionState>;
  needs_you: NeedsYouItem[];
  reports?: ReportState[];
  observed_agents?: ObservedAgent[];
  mail?: Record<EventId, MailThreadState>;
  mail_tags?: ProjectMailTag[];
  mail_tag_aliases?: Record<string, string>;
  wake?: ProjectWakeState;
  field_revisions: Record<string, Sha256>;
  activity?: ActivityItem[];
  stats?: ProjectStats;
  listening?: Record<EventId, Listening>;
}

export interface StepRun {
  node: NodePath;
  title: string;
  session: SessionId;
  harness: Harness;
  host: HostId;
  started_at: UtcTime;
  finished_at?: UtcTime;
  duration_ms: number;
  note?: string;
  usage?: StepUsage;
}

export interface StepUsage {
  requests: number;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  price?: PriceMix;
  price_approx?: boolean;
}

export interface HumanWait {
  id: EventId;
  kind: "decision" | "handoff" | string;
  label: string;
  host: HostId;
  asked_at: UtcTime;
  answered_at: UtcTime;
  wait_ms: number;
  node?: NodePath;
  thread_id?: EventId;
}

export interface DailyFinished {
  day: UtcTime;
  count: number;
}

export interface HarnessStepSummary {
  harness: Harness;
  sessions: number;
  timed_steps: number;
  median_step_ms?: number;
  last_finished_at?: UtcTime;
}

export interface ReviewSummary {
  accepted: number;
  sent_back: number;
  corrected: number;
  instant_excluded: number;
}

export interface TokenHour {
  start: UtcTime;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
}

export interface ModelTokenUsage {
  harness: string;
  model: string;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  requests: number;
  price?: PriceMix;
  priced_as?: string;
  price_approx?: boolean;
}

export interface PriceMix {
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  total: number;
}

export interface WindowPrice {
  mix: PriceMix;
  models_by_alias: number;
  models_no_price: number;
  tokens_no_price: number;
}

export interface PriceTableInfo {
  repo: string;
  commit?: string;
  date: UtcTime;
  origin: "bundled" | "fetched";
  models: number;
}

export interface TokenSlot {
  start: UtcTime;
  harness: string;
  new_tokens: number;
  cache_read: number;
  requests: number;
  price?: number;
  tokens_no_price?: number;
}

export interface PricedUsage {
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  requests: number;
  price?: WindowPrice;
  models: ModelTokenUsage[];
}

export interface SessionModelUsage {
  session?: SessionId;
  harness: string;
  model: string;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  requests: number;
  price?: PriceMix;
  price_approx?: boolean;
}

export interface SessionTokenUsage {
  session?: SessionId;
  folded_sessions?: number;
  harnesses: string[];
  requests: number;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  price?: WindowPrice;
  models: ModelTokenUsage[];
}

export interface TokenHostSource {
  host: HostId;
  is_local: boolean;
  has_logs: boolean;
  through?: UtcTime;
}

export interface ProjectAnalytics {
  steps: StepRun[];
  waits: HumanWait[];
  daily_finished: DailyFinished[];
  by_harness: HarnessStepSummary[];
  reviews: ReviewSummary;
  token_hours_24h?: TokenHour[];
  token_models_24h?: ModelTokenUsage[];
  token_models_7d?: ModelTokenUsage[];
  token_models_30d?: ModelTokenUsage[];
  token_slots?: TokenSlot[];
  token_hosts?: TokenHostSource[];
  tokens_7d?: TokenUsage;
  tokens_30d?: TokenUsage;
  price_24h?: WindowPrice;
  price_7d?: WindowPrice;
  price_30d?: WindowPrice;
  unattributed_24h?: PricedUsage;
  unattributed_7d?: PricedUsage;
  unattributed_30d?: PricedUsage;
  price_table?: PriceTableInfo;
  token_sessions_24h?: SessionTokenUsage[];
  token_sessions_7d?: SessionTokenUsage[];
  token_sessions_30d?: SessionTokenUsage[];
}

export interface ProjectStats {
  running_elapsed_ms?: number;
  delivery_usage?: Record<string,{first_ms:number;accepted_ms:number|null;actual:Record<string,number>;units?:Record<string,string>}>;
  agents_running: number;
  agents_idle: number;
  agents_stalled: number;
  finished_24h: number;
  agent_ms_24h: number;
  median_step_ms?: number;
  timed_steps: number;
  instant_excluded: number;
  tokens?: TokenUsage;
  forecast?: ProjectForecast;
  analytics?: ProjectAnalytics;
}

export type UsageCoverage = "complete" | "partial" | "unavailable";

export interface HarnessTokenUsage {
  harness: string;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  requests: number;
}

export interface TokenUsage {
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  coverage?: UsageCoverage;
  partial_reasons?: string[];
  through?: string;
  by_harness?: HarnessTokenUsage[];
}

export interface ProjectForecast {
  open_steps: number;
  in_progress?: number;
  abandoned?: number;
  not_started?: number;
  untouched?: number;
  agents: number;
  work_ms: [number, number];
  finish?: TimeRange;
  step_ms: [number, number];
  basis_steps: number;
}

export interface ActivityItem {
  point?: EventId;
  ts: UtcTime;
  actor: string;
  actor_kind: "agent" | "human" | "system";
  icon: string;
  text: string;
  msg?: Msg;
  detail?: string | null;
  node?: NodePath | null;
  count: number;
  report?: BlobRef;
  evidence?: PulseEvidence[];
  attempt?: EventId;
  delivery?: EventId;
  review_verdict?: "accept" | "send_back";
}

export type ReportKind = "proposal" | "finding";

export interface ReportAsset {
  name: string;
  blob: BlobRef;
  poster?: BlobRef;
  caption?: string;
  duration_ms?: number;
}

export interface ReportState {
  id: EventId;
  node?: NodePath;
  title: string;
  summary: string;
  report: BlobRef;
  kind?: ReportKind;
  domain?: Domain;
  assets?: ReportAsset[];
  ts: UtcTime;
  session: SessionId;
  harness: Harness;
}

export interface Binding {
  harness: Harness;
  kind: "hooks" | "mcp" | "manual";
  state: "bound" | "not_bound" | "stale" | "unreadable" | "manual";
  found: boolean;
  path?: string;
  detail: string;
  older_path?: boolean;
  last_seen?: UtcTime;
}

export interface GetBindingsData {
  bindings: Binding[];
  cli_path: string;
}

export interface SetBindingRequest {
  harness: Harness;
  action: "bind" | "unbind";
}

export interface SetBindingData {
  binding: Binding;
}

export interface SkillEntry {
  agent: "claude" | "agents" | "agy";
  path: string;
  state: "no_agent" | "absent" | "linked" | "copy" | "copy_stale" | "other_install";
  action?: "link" | "replace" | "skip" | "remove";
  backup?: string;
  error?: string;
}

export interface SkillReport {
  version: string;
  sha256: string;
  local: { path: string; state: "missing" | "current" | "stale"; version?: string; sha256?: string };
  agents: SkillEntry[];
}

export interface SkillRequest {
  action: "status" | "install";
}

export interface SkillData {
  skill: SkillReport;
}

export interface BindAllRequest {
  action: "bind_all";
}

export interface BindOutcome {
  harness: Harness;
  result: "bound" | "would_bind" | "already_bound" | "other_agendar" | "manual" | "failed" | "not_found";
  path?: string;
  next_step?: string;
}

export interface BindAllData extends GetBindingsData {
  results: BindOutcome[];
}

export interface OpenReportRequest {
  project: ProjectSlug;
  blob: BlobRef;
}

export interface OpenReportData {
  opened: boolean;
}

export interface GraphNode {
  id: string;
  kind: "feature" | "decision" | "review";
  label: string;
  feature?: NodePath;
  need_id?: string;
  state: string;
  assumed: boolean;
}

export interface GraphEdge {
  from: string;
  to: string;
  source_event: EventId;
}

export interface Graph {
  nodes: GraphNode[];
  edges: GraphEdge[];
}

export interface BriefRow {
  id: string;
  text: string;
  msg?: Msg;
  detail?: string;
  detail_msg?: Msg;
  target: { kind: "need" | "project"; id: string };
  source_ids: EventId[];
}

export type BriefData = Record<BriefSection, BriefRow[]>;

export interface LocalDiagnostic {
  code: string;
  message: string;
  path?: string;
  retryable: boolean;
}

export type AutomaticWake = "unsupported" | "prerequisite_missing" | "unknown" | "available";

export interface AdapterCapabilities {
  harness: Harness;
  running: boolean;
  ended_turn: boolean;
  new_session: boolean;
  queue_supported: boolean;
  automatic_wake: AutomaticWake;
  detail: string;
}

export interface LocalStatus {
  vault_id: VaultId;
  host: HostId;
  received_at: UtcTime;
  health: Health;
  diagnostics: LocalDiagnostic[];
  capabilities: AdapterCapabilities[];
  notifications: NotificationPermission;
  notification_actions: { availability: ActionAvailability; reason?: string };
  notification_error?: string;
  upload?: UploadStatus;
}

export interface UploadStatus {
  state: "waiting" | "late";
  since: UtcTime;
}

export interface UploadEvent {
  v: 1;
  upload: UploadStatus | null;
}

export interface TestNoticeData {
  sent: boolean;
  error?: string;
}

export interface Preferences {
  theme: Theme;
  motion: boolean;
  dismissed?: string[];
  last_looked_at?: UtcTime;
  last_looked_ids: EventId[];
  revision: Sha256;
  notifications?: boolean;
  language?: "auto" | "en" | "zh-Hans" | "zh-Hant";
  update_check?: boolean;
  notification_sound?: boolean;
  skin?: SkinId;
  studio_mode?: StudioMode;
  layout?: LayoutMode;
  studio_pack?: StudioPackId;
}

export type SkinId = "calm" | "cozy-studio" | "warm-paper" | `pack:${string}`;

export type StudioMode = "off" | "strip" | "room";

export type LayoutMode = "standard" | "studio";

export type StudioPackId = "auto" | "builtin:salon" | `pack:${string}`;

export interface SpriteLayout {
  format: "studio-chibi-v1" | "studio-chibi-v2" | "codex-pet-v1" | "codex-pet-v2";
  cols: number;
  rows: number;
  cell_w: number;
  cell_h: number;
  foot_pad?: number;
  frames?: number[];
}

export type FurnitureMount = "floor" | "wall" | "fixture";
export type SlotKind = "sit" | "stand";
export type CardinalFacing = "up" | "down" | "left" | "right";
export type SlotAction = "work" | "wait" | "idle" | "tea" | "browse" | "gaze" | "chat";
export type SlotPose =
  | "idle"
  | "sit_work"
  | "sit_front"
  | "tea_sip"
  | "browse"
  | "gaze"
  | "alert"
  | "wave"
  | "cheer";
export type SlotFallback = "seat_sink" | "stand";

export interface LayoutGrid {
  cols: number;
  rows: number;
  spawn: [number, number];
}

export interface FurniturePart {
  prop: string;
  origin: [number, number];
  sort_z: number;
  screen?: [number, number, number, number];
}

export interface FurnitureSlot {
  id: string;
  kind: SlotKind;
  at: [number, number];
  facing: CardinalFacing;
  entry_facing?: Partial<Record<CardinalFacing, CardinalFacing>>;
  pose: SlotPose;
  fallback?: SlotFallback;
  actions: SlotAction[];
  approach: [number, number];
  seat_z?: number;
  seat_drop?: number;
  dwell?: [number, number];
}

export interface FurnitureDef {
  mount: FurnitureMount;
  cells: string[];
  parts?: FurniturePart[];
  slots?: FurnitureSlot[];
}

export type PlacementBinding =
  | { kind: "workstation"; order: number }
  | { kind: "project"; slug: string };

export interface PlacementUnlock {
  seats_needed?: number;
  milestones_done?: number;
  active_projects?: number;
}

export interface FurniturePlacement {
  id: string;
  type: string;
  at: [number, number];
  mirror?: boolean;
  binding?: PlacementBinding;
  unlock?: PlacementUnlock;
}

export interface StudioLayout {
  version: 1;
  grid: LayoutGrid;
  furniture: Record<string, FurnitureDef>;
  placements: FurniturePlacement[];
}

export type RoomPropLayer = "floor" | "sorted" | "wall";

export interface RoomProp {
  image: string;
  w: number;
  h: number;
  foot_y: number;
  layer: RoomPropLayer;
}

export interface ThemePackRoomOverride {
  palette?: Record<string, string>;
  anchors?: Record<string, { x: number; y: number }>;
  background?: string;
  background_light?: string;
  foreground?: string;
  modular?: boolean;
  props?: Record<string, RoomProp>;
}

export type ThemePluginErrorCode =
  | "invalid_manifest"
  | "invalid_id"
  | "invalid_version"
  | "unsupported_api"
  | "invalid_slots"
  | "no_usable_slot"
  | "invalid_entry"
  | "invalid_files"
  | "too_many_files"
  | "file_too_large"
  | "plugin_too_large"
  | "invalid_path"
  | "unsupported_file_type"
  | "invalid_hash"
  | "file_unreadable"
  | "hash_mismatch"
  | "invalid_image"
  | "unknown_capability"
  | "invalid_metadata"
  | "too_many_plugins"
  | "duplicate_plugin_id"
  | "slot_conflict"
  | "too_many_attachments"
  | "invalid_attachment"
  | "install_record"
  | "candidate_skipped";

export interface ThemePluginError {
  code: ThemePluginErrorCode;
  message: string;
  plugin_id?: string;
}

export interface ThemePlugin {
  id: string;
  version: string;
  slots: Record<string, number>;
  digest: string;
  runnable: boolean;
  changed: boolean;
}

export type PluginSelectionSource = "user_attachment" | "embedded" | "theme_attachment" | "fallback";

export interface ThemePluginSelection {
  slot: "studio.actors" | string;
  source: PluginSelectionSource;
  plugin?: ThemePlugin;
  pack_slug?: string;
}

export interface ThemePack {
  id: `pack:${string}`;
  slug: string;
  name: string;
  description?: string;
  tokens: Record<string, string>;
  room?: ThemePackRoomOverride;
  sprites?: Record<string, string>;
  sprite_layouts?: Record<string, SpriteLayout>;
  layout?: StudioLayout;
  layout_errors?: string[];
  preview_cast?: boolean;
  plugins: ThemePlugin[];
  plugin_errors: ThemePluginError[];
  resolved_plugins?: ThemePluginSelection[];
}

export interface ListThemePacksData {
  packs: ThemePack[];
  warnings: string[];
  retired_digests?: string[];
}

export interface StandalonePlugin extends ThemePlugin {
  api: number;
  name?: string;
  built_by?: string;
}

export interface StandalonePluginPack {
  slug: string;
  plugin?: StandalonePlugin;
  plugin_errors: ThemePluginError[];
}

export interface PluginAttachment {
  theme: string;
  slot: string;
  plugin: string;
}

export interface ListStandalonePluginsData {
  packs: StandalonePluginPack[];
  warnings: string[];
  attachments: PluginAttachment[];
  retired_digests?: string[];
}

export interface SetPluginAttachmentRequest {
  theme: string;
  slot: "studio.actors";
  plugin: string | null;
}

export interface RemoveStandalonePluginRequest {
  slug: string;
}

export interface NotificationFocus {
  navigation_epoch: Ulid;
  sequence: number;
  vault_id: VaultId;
  project: ProjectSlug;
  item_id: string;
  status: string;
}

export interface Snapshot {
  v: 1;
  epoch: Ulid;
  navigation_epoch: Ulid;
  generation: number;
  state: State;
  needs: NeedsYouItem[];
  brief: BriefData;
  local: LocalStatus;
  preferences: Preferences;
  notification_focus?: NotificationFocus;
  presence?: PresenceRow[];
  update?: UpdateStatus;
}

export interface UpdateStatus {
  current: string;
  channel: "release" | "dev";
  latest: string | null;
  available: boolean;
  url: string | null;
  published_at: string | null;
  checked_at: UtcTime | null;
  name?: string;
  enabled: boolean;
  checking?: boolean;
  error?: string;
}

export interface UpdateEvent {
  v: 1;
  phase: "started" | "finished";
  update: UpdateStatus;
}

export interface CheckUpdatesData {
  update: UpdateStatus;
}

export interface OpenReleaseData {
  opened: boolean;
}

export interface OpenUrlRequest {
  url: string;
}

export interface OpenUrlData {
  opened: boolean;
}

export interface PresenceRow {
  key: string;
  harness: string;
  state: "working" | "waiting" | "permission";
  since: UtcTime;
  folder: string;
  project?: ProjectSlug | null;
  host?: HostId | null;
  worktree?: string | null;
  context?: string | null;
  observer_key?: string;
}

export interface ObservedAgent {
  host: HostId;
  observer_key: string;
  harness: Harness;
  state: "working" | "waiting" | "permission";
  since: UtcTime;
  updated_at: UtcTime;
  session?: SessionId;
  worktree?: string;
  context?: string;
}

export interface TrackWindowRequest {
  request_id: Ulid;
  project: ProjectSlug;
  node: NodePath;
  title: string;
}

export interface ApiErrorPayload {
  code: string;
  message: string;
  field?: string;
  details?: { field: string; message: string }[];
  hint: string;
  retryable: boolean;
}

export type ApiEnvelope<T> =
  | { v: 1; ok: true; data: T }
  | { v: 1; ok: false; error: ApiErrorPayload };

export interface GetSnapshotRequest {}

export interface GetProjectRequest {
  project: ProjectSlug;
}

export interface GetProjectData {
  project: ProjectState;
  graph: Graph;
}

export interface SearchRequest {
  text: string;
}

export interface SearchData {
  needs: NeedsYouItem[];
  projects: ProjectSummary[];
}

export interface PrepareAnswerRequest {
  ask_id: EventId;
  option_id: OptionId;
  own_answer?: string;
  expected_receipt?: EventId;
  expected_decision_revision: Sha256;
}

export interface ReceiptPreview {
  preview: true;
  ask: EventId;
  node: NodePath;
  source: ReceiptSource;
  chose: DecisionOption;
  ruled_out: DecisionOption[];
  done_when: Criterion[];
  expected_eta?: EtaRange;
}

export interface PrepareAnswerData {
  token: string;
  expires_at: UtcTime;
  risk: Reversibility;
  label: string;
  receipt: ReceiptPreview;
  guard: Guard;
}

export interface AnswerDecisionRequest {
  request_id: Ulid;
  token: string;
  echo_label: string;
  done_when?: Criterion[];
  expected_eta?: EtaRange;
}

export type Listening = "waiting" | "connected" | "away";

export interface AnswerDecisionData {
  event_id: EventId;
  receipt: Receipt;
  awaiting_ack: true;
  released: NodePath[];
}

export type ReviewAnchor =
  | { kind: "diff_line"; demo: number; file: string; side: "old" | "new"; line: number; quote: string }
  | { kind: "transcript_line"; demo: number; line: number; quote: string }
  | { kind: "region"; demo: number; x: number; y: number; w: number; h: number };

export interface ReviewComment {
  anchor: ReviewAnchor;
  text: string;
}

export interface Reply {
  comment?: number;
  text: string;
}

export interface SentBackNote {
  review: EventId;
  at: UtcTime;
  reason?: string;
  comments?: ReviewComment[];
}

export interface ReviewDeliveryRequest {
  request_id: Ulid;
  delivery_id: EventId;
  expected_delivery_revision: Sha256;
  verdict: "accept" | "send_back";
  reason?: string;
  save_rule?: { rule_id: RuleId; text: string };
  comments?: ReviewComment[];
}

export interface ReviewDeliveryData {
  event_id: EventId;
  rule_event?: EventId;
  released: NodePath[];
}

export interface ResolveRescueRequest {
  request_id: Ulid;
  item_id: string;
  expected_rescue_revision: Sha256;
  action: "handoff" | "pause";
}

export interface ResolveRescueData {
  event_id: EventId;
}

export interface UpdateProjectRequest {
  request_id: Ulid;
  project: ProjectSlug;
  expected_fields: Record<string, Sha256>;
  patch: Record<string, unknown>;
}

export interface UpdateFeatureRequest {
  request_id: Ulid;
  project: ProjectSlug;
  node: NodePath;
  expected_fields: Record<string, Sha256>;
  expected_graph_revision?: Sha256;
  patch: Record<string, unknown>;
}

export interface EventResultData {
  event_id: EventId;
}

export type MailThreadStatus = "open" | "resolved";
export type MailAuthor = { role: "human" } | { role: "agent"; agent: Agent };
export type MailImageExt = "png" | "jpg" | "webp";

export interface MailAttachment {
  blob: BlobRef;
  caption?: string;
}

export type MailArtifact =
  | { kind: "file"; name: string; blob: BlobRef }
  | {
      kind: "report";
      report_id?: EventId;
      title: string;
      summary?: string;
      report_kind?: ReportKind;
      domain?: Domain;
      blob: BlobRef;
      assets?: ReportAsset[];
    }
  | {
      kind: "video";
      blob: BlobRef;
      poster?: BlobRef;
      caption?: string;
      duration_ms?: number;
    }
  | {
      kind: "diff";
      title: string;
      blob: BlobRef;
      files?: number;
      added?: number;
      removed?: number;
    }
  | {
      kind: "evidence";
      item: PulseEvidence;
    }
  | {
      kind: "decision";
      ask_id: EventId;
      question: string;
    }
  | {
      kind: "annotations";
      doc: BlobRef;
      report_id?: EventId;
      items: ReportAnnotation[];
    }
  | {
      kind: "annotation_replies";
      to: EventId;
      items: AnnotationReplyItem[];
    }
  | {
      kind: "thread_ref";
      project: ProjectSlug;
      thread_id: EventId;
      title?: string;
    }
  | {
      kind: "handoff";
      to_project: ProjectSlug;
      to_thread: EventId;
      chain_id?: EventId;
      in_reply_to?: EventId;
      max_hops?: number;
      target_session?: SessionId;
    };

export interface TextQuoteAnchor {
  block: string;
  line: number;
  quote: string;
  prefix?: string;
  suffix?: string;
  section?: string[];
}

export interface ReportAnnotation {
  anchor: TextQuoteAnchor;
  text: string;
}

export type AnnotationState = "addressed" | "declined" | "question";
export type AnnotationStatus = "open" | AnnotationState;

export interface AnnotationReplyItem {
  n: number;
  state: AnnotationState;
  text: string;
}

export interface AnnotationReplyView {
  message_id: EventId;
  state: AnnotationState;
  text: string;
  created_at: UtcTime;
  agent: Agent;
}

export interface AnnotationItemView {
  n: number;
  anchor: TextQuoteAnchor;
  text: string;
  status: AnnotationStatus;
  reply?: AnnotationReplyView;
  history?: AnnotationReplyView[];
}

export interface AnnotationBatchView {
  message_id: EventId;
  thread_id: EventId;
  created_at: UtcTime;
  author_role: string;
  report_id?: EventId;
  doc: BlobRef;
  items: AnnotationItemView[];
}

export interface ReportAnnotationsView {
  doc_sha256: Sha256;
  batches: AnnotationBatchView[];
}

export interface ReportAnnotationsRequest {
  project: ProjectSlug;
  doc_sha256: Sha256;
}

export interface MailPostAnnotations {
  doc: BlobRef;
  report_id?: EventId;
  items: ReportAnnotation[];
}

export interface MailReactionState {
  emoji: string;
  actor: MailAuthor;
  at: UtcTime;
}

export interface MailMessageState {
  id: EventId;
  author: MailAuthor;
  body: string;
  attachments?: MailAttachment[];
  artifacts?: MailArtifact[];
  created_at: UtcTime;
  edited_at?: UtcTime;
  edit_id?: EventId;
  reactions?: MailReactionState[];
}

export interface MailAckSummary {
  emoji: string;
  agent_label: string;
  session: SessionId;
  at: UtcTime;
}

export interface MailThreadState {
  id: EventId;
  subject?: string;
  node?: NodePath;
  target_session?: SessionId;
  status: MailThreadStatus;
  archived?: boolean;
  created_at: UtcTime;
  updated_at: UtcTime;
  messages: MailMessageState[];
  needs_agent_ack: boolean;
  needs_human_read: boolean;
  acked_by?: MailAckSummary[];
  human_read_up_to?: EventId;
  human_read_at?: UtcTime;
  first_unread_message_id?: EventId;
  tags?: string[];
  tags_by?: MailTagSource;
  tagged_at?: UtcTime;
  referenced_by?: MailThreadBacklink[];
  incoming_handoffs?: MailHandoffState[];
  outgoing_handoffs?: MailHandoffState[];
  needs_peer_handoff?: boolean;
  has_pending_handoff_approval?: boolean;
}

export interface MailThreadBacklink {
  project: ProjectSlug;
  project_title: string;
  thread_id: EventId;
  message_id: EventId;
  title: string;
  status: MailThreadStatus;
  created_at: UtcTime;
  by_human: boolean;
}

export type HandoffStatus =
  | "pending_approval"
  | "waiting"
  | "accepted"
  | "completed"
  | "declined"
  | "stopped"
  | "budget_exhausted";

export interface MailHandoffState {
  id: EventId;
  chain_id: EventId;
  hop: number;
  max_hops: number;
  from_project: ProjectSlug;
  from_project_title: string;
  from_thread: EventId;
  from_thread_title: string;
  to_project: ProjectSlug;
  to_project_title: string;
  to_thread: EventId;
  to_thread_title: string;
  in_reply_to?: EventId;
  from_human: boolean;
  author_label: string;
  from_session?: SessionId;
  target_session?: SessionId;
  summary: string;
  created_at: UtcTime;
  status: HandoffStatus;
  acked_by?: MailAckSummary;
  updated_at: UtcTime;
  note?: string;
}

export type MailTagSource = "human" | "agent";

export interface ProjectMailTag {
  tag: string;
  threads: number;
  open_threads: number;
  last_used_at: UtcTime;
}

export interface MailImageUpload {
  data_base64: string;
  ext: MailImageExt;
  caption?: string;
}

export interface MailPostRequest {
  files?: { name: string; data_base64: string }[];
  project: ProjectSlug;
  thread_id?: EventId;
  subject?: string;
  node?: NodePath;
  target_session?: SessionId;
  body: string;
  images?: MailImageUpload[];
  report_ids?: EventId[];
  ask_ids?: EventId[];
  annotations?: MailPostAnnotations;
  thread_refs?: MailPostThreadRef[];
  handoff?: MailPostHandoff;
  request_id?: Ulid;
}

export interface MailPostThreadRef {
  project: ProjectSlug;
  thread_id: EventId;
}

export interface MailPostHandoff {
  to_project: ProjectSlug;
  to_thread: EventId;
  max_hops?: number;
  in_reply_to?: EventId;
  target_session?: SessionId;
}

export interface MailPostData {
  thread_id: EventId;
  message_id: EventId;
  attachments: MailAttachment[];
  artifacts?: MailArtifact[];
}

export interface MailEditRequest {
  project: ProjectSlug;
  thread_id: EventId;
  message_id: EventId;
  body: string;
  keep_attachments?: BlobRef[];
  new_images?: MailImageUpload[];
  replace_attachments?: boolean;
  report_ids?: EventId[];
  ask_ids?: EventId[];
  replace_artifacts?: boolean;
  request_id?: Ulid;
}

export interface MailEditData {
  event_id: EventId;
  attachments?: MailAttachment[];
  artifacts?: MailArtifact[];
}

export interface MailReactRequest {
  project: ProjectSlug;
  thread_id: EventId;
  message_id: EventId;
  emoji: string;
  remove?: boolean;
  request_id?: Ulid;
}

export interface MailSetStatusRequest {
  project: ProjectSlug;
  thread_id: EventId;
  status: MailThreadStatus;
  note?: string;
  request_id?: Ulid;
}

export interface MailMarkReadRequest {
  project: ProjectSlug;
  thread_id: EventId;
  read_up_to?: EventId;
  request_id?: Ulid;
}

export interface MailMarkReadData {
  event_id: EventId | null;
  already: boolean;
}

export interface MailArchiveRequest {
  project: ProjectSlug;
  thread_id: EventId;
  archived: boolean;
  request_id?: Ulid;
}

export interface MailArchiveData {
  event_id: EventId | null;
  archived: boolean;
}

export interface MailDeleteRequest {
  project: ProjectSlug;
  thread_id: EventId;
  request_id?: Ulid;
}

export interface MailDeleteData {
  event_id: EventId;
}

export interface MailSetStatusData {
  event_id: EventId;
  status: MailThreadStatus;
}

export interface MailSetTagsRequest {
  project: ProjectSlug;
  thread_id: EventId;
  tags: string[];
  request_id?: Ulid;
}

export interface MailSetTagsData {
  event_id: EventId | null;
  already: boolean;
}

export interface MailMergeTagsRequest {
  project: ProjectSlug;
  from: string[];
  to: string;
  request_id?: Ulid;
}

export interface MailMergeTagsData {
  from: string[];
  to: string;
  event_id: EventId | null;
  already: boolean;
}

export type HandoffHumanAction = "approve" | "decline" | "stop";

export interface MailHandoffActionRequest {
  project: ProjectSlug;
  handoff_id: EventId;
  action: HandoffHumanAction;
  note?: string;
  max_hops?: number;
  request_id?: Ulid;
}

export interface MailHandoffActionData {
  already: boolean;
  event_id: EventId | null;
  handoff_id: EventId;
  action: string;
}

export interface WakeProfileSummary {
  id: string;
  label: string;
  harness: Harness;
  auto_wake_threads?: boolean;
}

export interface ProjectWakeHost {
  host: HostId;
  profiles: WakeProfileSummary[];
  primary?: boolean;
  updated_at: UtcTime;
}

export type WakeStatus = "requested" | "claimed" | "started" | "skipped" | "failed";

export type WakeTrigger = { type: "manual" } | { type: "thread"; thread_id: EventId };

export interface WakeRequestState {
  id: EventId;
  trigger: WakeTrigger;
  target_host?: HostId;
  profile?: string;
  status: WakeStatus;
  host?: HostId;
  session?: SessionId;
  detail?: string;
  automatic?: boolean;
  requested_at: UtcTime;
  updated_at: UtcTime;
}

export interface ProjectWakeState {
  hosts?: ProjectWakeHost[];
  latest?: WakeRequestState;
  requests?: Record<EventId, WakeRequestState>;
}

export interface RequestWakeRequest {
  project: ProjectSlug;
  thread_id?: EventId;
  target_host?: HostId;
  profile?: string;
}

export interface RequestWakeData {
  project: ProjectSlug;
  request_id: EventId;
}

export type WakeDriver = "herdr" | "cli_headless" | "acpx";

export interface WakeLimits {
  debounce_s: number;
  cooldown_s: number;
  max_concurrent_per_project: number;
  max_wakes_per_hour: number;
}

export interface WakeProfileConfig {
  label: string;
  harness: Harness;
  driver: WakeDriver;
  cwd?: string;
  executable?: string;
  extra_args?: string[];
  projects?: ProjectSlug[];
  auto_wake_threads?: boolean;
}

export interface WakeConfig {
  v: number;
  enabled: boolean;
  primary_for_projects?: ProjectSlug[];
  auto_wake_projects?: ProjectSlug[];
  limits: WakeLimits;
  profiles?: Record<string, WakeProfileConfig>;
  warm_wake_herdr?: boolean;
  dispatcher_profile?: string;
}

export interface WakeChild {
  project: ProjectSlug;
  profile: string;
  wake: EventId;
  pid: number;
  process_start: number;
  started_at: UtcTime;
}

export type ProjectWakeMode = "cold_and_warm" | "cold_only" | "warm_only" | "manual_only" | "disabled";

export interface WakeConfigResponse {
  path: string;
  exists: boolean;
  config: WakeConfig;
  armed_projects: ProjectSlug[];
  project_modes?: Partial<Record<ProjectSlug, ProjectWakeMode>>;
  children: WakeChild[];
}

export interface SetWakeConfigRequest {
  config: WakeConfig;
}

export interface DropStepsRequest {
  request_id: Ulid;
  project: ProjectSlug;
  nodes: NodePath[];
  note?: string;
}

export interface DropStepsData {
  event_ids: EventId[];
}

export interface CloseStepsRequest {
  request_id: Ulid;
  project: ProjectSlug;
  nodes: NodePath[];
  reason: CloseReason;
  superseded_by?: NodePath;
  note?: string;
}

export interface ReopenStepsRequest {
  request_id: Ulid;
  project: ProjectSlug;
  nodes: NodePath[];
  note?: string;
}

export interface SetPolicyRequest {
  request_id: Ulid;
  project: ProjectSlug;
  expected_revision: Sha256;
  policy: PolicySet;
}

export interface SetRuleRequest {
  request_id: Ulid;
  project: ProjectSlug;
  expected_revision: Sha256;
  rule: RuleSet;
}

export interface ReadReportRequest {
  project: ProjectSlug;
  blob: BlobRef;
}

export interface ReadReportData {
  mime: string;
  text?: string;
  media_token?: string;
  sha256: Sha256;
}

export interface ApproveCheckRequest {
  request_id: Ulid;
  expected_approval_revision: Sha256;
  profile: Record<string, unknown>;
  consent: true;
}

export interface ApproveCheckData {
  approval_id: string;
}

export interface RunCheckRequest {
  request_id: Ulid;
  project: ProjectSlug;
  delivery_id: EventId;
  criterion: CriterionId;
  approval_id: string;
  expected_delivery_revision: Sha256;
  expected_approval_revision: Sha256;
}

export interface RunCheckData {
  observation_id: EventId;
  result: CheckResult;
}

export interface SetPreferencesRequest {
  request_id: Ulid;
  expected_revision: Sha256;
  theme?: Theme;
  motion?: boolean;
  mark_looked?: boolean;
  notifications?: boolean;
  language?: "auto" | "en" | "zh-Hans" | "zh-Hant";
  update_check?: boolean;
  notification_sound?: boolean;
  skin?: SkinId;
  studio_mode?: StudioMode;
  layout?: LayoutMode;
  studio_pack?: StudioPackId;
}

export interface DismissNeedRequest {
  request_id: Ulid;
  item_id: string;
}

export interface SnoozeNeedRequest {
  request_id: Ulid;
  item_id: string;
  until: UtcTime;
}

export interface SnoozeNeedData {
  event_id: EventId;
  snoozed_until: UtcTime;
}

export interface SetPreferencesData {
  preferences: Preferences;
}

export type SetupLocationKind = "icloud_drive" | "onedrive" | "local";

export interface SetupLocation {
  id: string;
  kind: SetupLocationKind;
  label: string;
  path: string;
  folder_name: string;
}

export interface LocalConfig {
  vault?: string | null;
  data_dir: string;
  config_revision: Sha256;
  repos: Record<string, ProjectSlug>;
  codex_bin?: string | null;
  cli_path?: string | null;
  app_version: string;
}

export interface UsageTally {
  count: number;
  bytes: number;
  local_bytes: number;
}

export type BlobCategory = "delivery" | "evidence" | "decision_image" | "report" | "icon" | "unreferenced";

export interface UsageNumbers {
  total_bytes: number;
  total_local_bytes: number;
  event_bytes: number;
  event_local_bytes: number;
  attachments: UsageTally;
  categories: Partial<Record<BlobCategory, UsageTally>>;
  reclaimable: UsageTally;
  superseded: UsageTally;
  unreferenced: UsageTally;
}

export interface ProjectUsage extends UsageNumbers {
  project: ProjectSlug;
  title?: string;
  archived: boolean;
}

export interface StorageUsage {
  evaluated_at: UtcTime;
  superseded_after_days: number;
  total: UsageNumbers;
  projects: ProjectUsage[];
}

export interface GetSetupLocationsData {
  locations: SetupLocation[];
}

export interface ConfigureVaultRequest {
  request_id: Ulid;
  expected_config_revision: Sha256;
  path: string;
  create: boolean;
  consent: true;
}

export interface ConfigureVaultData {
  vault_id: VaultId;
  host: HostId;
}

export interface InstallLocalRequest {
  request_id: Ulid;
  expected_plan_digest?: Sha256;
  kind: "path_link" | "hooks" | "observe_hooks";
  destination?: string;
  harness?: Harness;
  dry_run: boolean;
  consent: boolean;
}

export interface LinkRepoRequest {
  request_id: Ulid;
  repo: string;
  project: ProjectSlug;
}

export interface LinkRepoData {
  repo: string;
  project: ProjectSlug;
  expected_config_revision: Sha256;
}

export interface UnlinkRepoRequest {
  request_id: Ulid;
  repo: string;
  expected_project?: ProjectSlug;
}

export interface UnlinkRepoData {
  repo: string;
  removed: boolean;
  project: ProjectSlug | null;
  project_still_linked: boolean;
  expected_config_revision: Sha256;
}

export interface InstallPlan {
  harness?: Harness;
  settings_path?: string;
  changes: { event: string; command: string; timeout_s: number }[];
  requires_consent: true;
  plan_digest?: Sha256;
  already_installed?: boolean;
  destination?: string;
  command?: string;
  cli_path?: string;
}

export interface InstallLocalData {
  plan: InstallPlan;
  installed: boolean;
}

export interface EmptyRequest {}

export interface WindowChrome {
  overlay_titlebar: boolean;
  material: "glass" | "solid";
}

export interface GlassTint {
  r: number;
  g: number;
  b: number;
  a: number;
}

export interface GlassRegion {
  x: number;
  y: number;
  width: number;
  height: number;
  radius: number;
  anchor: "fill" | "top_left" | "top_center" | "top_right";
}

export interface OpenPreviewRequest {
  request_id: Ulid;
  project: ProjectSlug;
  delivery_id: EventId;
  expected_delivery_revision: Sha256;
  demo_index: number;
  consent: true;
}

export interface OpenPreviewData {
  opened: boolean;
}

export interface ChangedEvent {
  v: 1;
  epoch: Ulid;
  generation: number;
  event_set_digest: Sha256;
  as_of: UtcTime;
  projects: ProjectSlug[];
  pulses: {
    id: string;
    project: ProjectSlug;
    node: NodePath;
    host: HostId;
    event_ts: UtcTime;
  }[];
  batch: "local" | "sync" | "time" | "rebuild";
}

export interface HealthEvent {
  v: 1;
  health: Health;
  diagnostics: LocalDiagnostic[];
}

export interface UnblockEvent {
  v: 1;
  answer_id: EventId;
  project: ProjectSlug;
  from: string;
  released: NodePath[];
  phase: "answered" | "acked";
}

export type NavigateEvent = { view: "settings"; tab: "about" } | { view: "inbox" };

export type EventMap = {
  "agendar://changed": ChangedEvent;
  "agendar://health": HealthEvent;
  "agendar://unblock": UnblockEvent;
  "agendar://notification-focus": NotificationFocus;
  "agendar://update": UpdateEvent;
  "agendar://upload": UploadEvent;
  "agendar://navigate": NavigateEvent;
};
