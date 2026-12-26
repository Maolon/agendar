use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::adapters::{AdapterCapabilities, capabilities_for};
use crate::error::{AgendarError, ErrorCode, Result};
use crate::index::{
    Index,
    ingest::{ingest_prescanned_keeping_until, ingest_with, prescan, stored_sources},
    open_index_read, open_index_until,
    query::{Query, QueryResult, RuleRecord, query},
    rebuild,
    source_reads::SourceReads,
};
use crate::model::{
    Agent, CheckResult, Claim, CriterionResult, DecisionAck, DecisionAsk, DecisionCard,
    DecisionLifecycle, DecisionWithdrawn, Delivered, DeliveredOutcome, Delivery, EventId,
    EventPayload, EvidenceObserved, Gate, Harness, InboxPacket, Mode, NodePath, PacketKind,
    PlanFeature, PolicyEvaluation, PolicySet, Progress, ProjectDeclared, ProjectSlug, ProjectState,
    Refs, ReviewComment, ReviewResult, ReviewVerdict, RuleSet, SessionId, Sha256, State, UtcTime,
    WorkProgress, WorkStatus, WriterId, WriterRole, canonical_json, validate_card_input,
};
use crate::reduce::audience::{Route, answer_route};
use crate::reduce::{
    ReduceContext, Resolution, attention, budget, policy as policy_rules, reduce_resolved,
};
use crate::runtime::Config;
use crate::runtime::paths::display_path;
use crate::runtime::runtime_store::{self, Scope};
use crate::runtime::sessions::{
    DeliveryAttempt, LocalSession, OperationEntry, OperationRecord, OperationStatus,
    ReservedFollower, RuntimeState, WaitLease, new_event_id, update_runtime, update_runtime_until,
};
use crate::runtime::watch::{RECONCILE_INTERVAL, VaultWatch, WaitOutcome};
use crate::runtime::{HostIdentity, LocalPaths};
use crate::vault::{
    AppendResult, Clock, EventDraft as VaultDraft, Following, SystemClock, UlidIdSource, Vault,
    WriterKey, append_event_reserved, append_events_reserved,
};

mod handoff;
mod link;
mod mail;
mod points;
mod resources;
mod snooze;
mod wake;
pub use handoff::{
    HandoffSpec, MailHandoffInboxItem, MailReferencedThread, find_handoff, project_handoffs,
    referenced_threads,
};
pub use link::LinkRequest;
pub use mail::{
    MailArtifactFile, MailImageFile, MailInboxItem, MailListItem, MailRead, MailWrite, preview,
};
pub use snooze::Snoozed;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Freshness {
    pub evaluated_at: UtcTime,
    pub event_set_digest: Sha256,
    pub cached: bool,
}

pub struct Fresh {
    pub index: Index,
    pub state: State,
    pub events: Vec<crate::model::Event>,
    pub resolution: Resolution,
    pub generation: u64,
    pub source_digest: Option<Sha256>,
    pub now: UtcTime,
}

#[derive(Clone)]
struct CommittedRead {
    events: Vec<crate::model::Event>,
    resolution: Resolution,
    generation: u64,
    source_digest: Sha256,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskResult {
    pub ask_id: EventId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<EventId>,
    pub effective_mode: Mode,
    pub waiting_on: Vec<EventId>,
    pub runnable_nodes: Vec<NodePath>,
    pub should_wait: bool,
    pub policy: PolicyEvaluation,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeStepSummary {
    pub node: NodePath,
    pub title: String,
    pub attempt: EventId,
    pub abandoned_for: String,
    pub runnable: bool,
    pub applies: Vec<EventId>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingAnswer {
    pub ask: EventId,
    pub answer: EventId,
    pub needs_ack: bool,
    pub node: NodePath,
    pub label: String,
    pub own_answer: Option<String>,
    pub route: Route,
}

#[derive(Debug, Clone)]
pub struct LoopStatus {
    pub pending_asks: Vec<EventId>,
    pub answers: Vec<WaitingAnswer>,
    pub runnable: Vec<NodePath>,
    pub rules: Vec<RuleRecord>,
    pub packets: Vec<InboxPacket>,
    pub pending_reviews: Vec<EventId>,
    pub mail: Vec<MailInboxItem>,
}

#[derive(Debug, Clone)]
pub struct WaitOptions {
    pub timeout: Option<Duration>,
    pub deadline: Option<Instant>,
    pub reconcile: Duration,
    pub lease_renew: Duration,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for WaitOptions {
    fn default() -> Self {
        Self {
            timeout: None,
            deadline: None,
            reconcile: RECONCILE_INTERVAL,
            lease_renew: Duration::from_secs(30),
            cancel: None,
        }
    }
}

fn wait_timeout() -> AgendarError {
    AgendarError::new(
        ErrorCode::Timeout,
        "No answer became available before the wait timeout.",
    )
    .with_detail("wait_timeout")
    .with_hint("Call wait again; the ask remains open.")
    .with_retryable(true)
}

pub trait WaitObserver {
    fn observed(&mut self, event: WaitEvent);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitEvent {
    Subscribed,
    QueryInitial,
    QueryInvalidation,
    QueryReconciliation,
    QueryDeadline,
    LeaseRenewed,
    AnswerFound,
    Withdrawn,
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopWaitObserver;

impl WaitObserver for NoopWaitObserver {
    fn observed(&mut self, _event: WaitEvent) {}
}

pub struct Service {
    vault: Vault,
    local: LocalPaths,
    host: HostIdentity,
    read_cache: Mutex<Option<CommittedRead>>,
    steward_memo: Mutex<crate::runtime::steward::StewardMemo>,
    cli_path: std::path::PathBuf,
    reads: Arc<SourceReads>,
}

fn reminder_key(nudge: &crate::reduce::nudges::Nudge) -> String {
    if let Some(event) = &nudge.event {
        return format!(
            "{:?}:{}:{}",
            nudge.kind,
            event,
            nudge.node.as_ref().map_or("", |n| n.as_str())
        );
    }
    format!(
        "{:?}:{}:{}:{}",
        nudge.kind,
        nudge.node.as_ref().map_or("", |node| node.as_str()),
        nudge
            .attempt
            .as_ref()
            .map_or("", |attempt| attempt.as_str()),
        nudge.due_at.map(|due| due.canonical()).unwrap_or_default(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitTarget {
    Answer(EventId),
    Verdict(EventId),
}

enum Looked {
    Found(Box<InboxPacket>),
    NotYet,
    Busy,
}

const BUSY_RETRY: Duration = Duration::from_millis(500);

fn replayed(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.insert("replayed".into(), Value::Bool(true));
    }
    value
}

fn known_operation(entry: &OperationEntry) -> Result<&OperationRecord> {
    match entry {
        OperationEntry::Known(record) => Ok(record),
        OperationEntry::Foreign(_) => Err(AgendarError::new(
            ErrorCode::RequestConflict,
            "A newer Agendar on this computer recorded this request id.",
        )
        .with_detail("request_foreign")
        .with_hint("Use a fresh --request-id, or run the newer agendar.")),
    }
}

#[derive(Debug, Clone)]
pub struct ReportDraft {
    pub title: String,
    pub summary: String,
    pub report: crate::model::BlobRef,
    pub kind: Option<crate::model::ReportKind>,
    pub domain: Option<crate::model::Domain>,
    pub assets: Vec<crate::model::ReportAsset>,
}

impl Service {
    pub fn init(vault_root: &Path, data_root: &Path) -> Result<(Self, bool)> {
        let local = LocalPaths::new(data_root)?;
        let clock = SystemClock;
        let mut ids = UlidIdSource;
        let vault = Vault::init(vault_root, &clock, &mut ids)?;
        let created = vault.created();
        local.validate_against_vault_root(vault.root())?;
        local.ensure_layout(vault.root(), vault.id())?;
        let vault = if let Some(overlay) = local.resolve_overlay_root(&vault)? {
            vault.with_overlay_root(overlay)?
        } else {
            vault
        };
        let host = HostIdentity::load_or_create(local.data_root(), clock.now())?;
        Ok((
            Self {
                vault,
                local,
                host,
                read_cache: Mutex::new(None),
                steward_memo: Mutex::default(),
                cli_path: default_cli_path(),
                reads: SourceReads::shared(),
            },
            created,
        ))
    }

    pub fn open(vault_root: &Path, data_root: &Path) -> Result<Self> {
        let local = LocalPaths::new(data_root)?;
        let vault = Vault::open(vault_root)?;
        Self::open_with_local(vault, local)
    }

    fn open_with_local(vault: Vault, local: LocalPaths) -> Result<Self> {
        local.validate_against_vault_root(vault.root())?;
        local.ensure_layout(vault.root(), vault.id())?;
        let vault = if vault.overlay_root().is_some() {
            vault
        } else if let Some(overlay) = local.resolve_overlay_root(&vault)? {
            vault.with_overlay_root(overlay)?
        } else {
            vault
        };
        let host = HostIdentity::load(local.data_root())?.ok_or_else(|| {
            AgendarError::new(ErrorCode::Context, "Missing local host identity.")
                .with_detail("missing_identity")
                .with_hint(format!(
                    "Run `{} init` or supply --vault and --data-dir.",
                    cli_token()
                ))
        })?;
        Ok(Self {
            vault,
            local,
            host,
            read_cache: Mutex::new(None),
            steward_memo: Mutex::default(),
            cli_path: default_cli_path(),
            reads: SourceReads::shared(),
        })
    }

    pub fn set_cli_path(&mut self, path: impl Into<std::path::PathBuf>) {
        self.cli_path = path.into();
    }

    #[doc(hidden)]
    pub fn set_source_reads(&mut self, reads: Arc<SourceReads>) {
        self.reads = reads;
    }

    pub fn cli_path(&self) -> &Path {
        &self.cli_path
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    pub fn overlay_root(&self) -> Option<&Path> {
        self.vault.overlay_root()
    }

    pub fn local(&self) -> &LocalPaths {
        &self.local
    }

    pub(crate) fn steward_memo(&self) -> &Mutex<crate::runtime::steward::StewardMemo> {
        &self.steward_memo
    }

    pub fn host(&self) -> &crate::model::HostId {
        &self.host.host
    }

    pub fn runtime(&self) -> Result<RuntimeState> {
        RuntimeState::load(&self.local, &self.vault)
    }

    pub fn session_runtime(&self, session: &SessionId) -> Result<RuntimeState> {
        RuntimeState::for_session(&self.local, &self.vault, session)
    }

    pub fn process_runtime(&self, pid: u32, start: u64) -> Result<RuntimeState> {
        RuntimeState::for_process(&self.local, &self.vault, pid, start)
    }

    pub fn registration(&self, session: &SessionId) -> Result<Option<LocalSession>> {
        Ok(
            runtime_store::read(&self.local, &self.vault, Scope::Registration(session))?
                .sessions
                .remove(session),
        )
    }

    pub fn waiting_asks(&self, now: UtcTime) -> BTreeSet<EventId> {
        self.runtime()
            .map(|runtime| {
                runtime
                    .wait_leases
                    .values()
                    .filter(|lease| {
                        lease
                            .updated_at
                            .add_seconds(i64::try_from(lease.ttl_s).unwrap_or(i64::MAX))
                            >= now
                    })
                    .map(|lease| lease.ask.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn select_config(&self, project: Option<&ProjectSlug>) -> Result<()> {
        Config::select(self.local.data_root(), Some(self.vault.root()), project)
    }

    pub fn map_repo(&self, repo: &Path, project: &ProjectSlug) -> Result<()> {
        Config::map_repo(self.local.data_root(), repo, project)
    }

    pub fn freshness(fresh: &Fresh, cached: bool) -> Result<Freshness> {
        let digest = crate::index::meta(fresh.index.connection(), "event_set_digest")?
            .map(|text| Sha256::parse(&text))
            .transpose()?
            .unwrap_or_else(|| Sha256::from_bytes(b""));
        Ok(Freshness {
            evaluated_at: fresh.now,
            event_set_digest: digest,
            cached,
        })
    }

    fn committed_read(&self) -> Option<CommittedRead> {
        self.read_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn has_committed_read(&self) -> bool {
        self.read_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    fn unchanged_read(&self, observed: &Sha256, now: UtcTime) -> Option<Fresh> {
        let committed = self.committed_read()?;
        if observed != &committed.source_digest {
            return None;
        }
        let index = open_index_read(&self.local, &self.vault).ok()?;
        let indexed_cursor = crate::index::decode::current_cursor(index.connection())
            .ok()
            .flatten()?;
        if indexed_cursor != committed.source_digest {
            return None;
        }
        let state = reduce_resolved(
            &committed.resolution,
            &committed.events,
            &ReduceContext { as_of: now },
        );
        Some(Fresh {
            index,
            state,
            events: committed.events,
            resolution: committed.resolution,
            generation: committed.generation,
            source_digest: Some(committed.source_digest),
            now,
        })
    }

    fn current_index_read(&self, observed: &Sha256, now: UtcTime) -> Option<Fresh> {
        let index = open_index_read(&self.local, &self.vault).ok()?;
        let fresh = self.read_snapshot(index, now, Some(observed)).ok()??;
        self.remember(&fresh);
        Some(fresh)
    }

    fn read_snapshot(
        &self,
        index: Index,
        now: UtcTime,
        required: Option<&Sha256>,
    ) -> Result<Option<Fresh>> {
        let snapshot = crate::index::query::read_transaction(index.connection(), || {
            let source_digest = crate::index::meta(index.connection(), "source_digest")?
                .map(|value| Sha256::parse(&value))
                .transpose()?;
            if let Some(required) = required
                && (source_digest.as_ref() != Some(required)
                    || crate::index::decode::current_cursor(index.connection())?.as_ref()
                        != Some(required))
            {
                return Ok(None);
            }
            let (events, resolution) = crate::index::load_resolution(&index)?;
            let generation = crate::index::meta(index.connection(), "generation")?
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            Ok(Some((events, resolution, generation, source_digest)))
        })?;
        let Some((events, resolution, generation, source_digest)) = snapshot else {
            return Ok(None);
        };
        let state = reduce_resolved(&resolution, &events, &ReduceContext { as_of: now });
        Ok(Some(Fresh {
            index,
            state,
            events,
            resolution,
            generation,
            source_digest,
            now,
        }))
    }

    pub fn sources_at(&self, cursor: &Sha256) -> bool {
        let Ok(index) = open_index_read(&self.local, &self.vault) else {
            return false;
        };
        let Ok(stored) = stored_sources(&index) else {
            return false;
        };
        prescan(&self.vault, &self.reads, &stored, &[]).is_ok_and(|scan| &scan.cursor() == cursor)
    }

    fn remember(&self, fresh: &Fresh) {
        let Some(source_digest) = fresh.source_digest.clone() else {
            return;
        };
        *self
            .read_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(CommittedRead {
            events: fresh.events.clone(),
            resolution: fresh.resolution.clone(),
            generation: fresh.generation,
            source_digest,
        });
    }

    pub fn refresh(&self, now: UtcTime, cached: bool) -> Result<Fresh> {
        self.refresh_until(now, cached, None)
    }

    pub fn refresh_until(
        &self,
        now: UtcTime,
        cached: bool,
        deadline: Option<Instant>,
    ) -> Result<Fresh> {
        if cached {
            let index = open_index_until(&self.local, &self.vault, deadline)?;
            return self
                .read_snapshot(index, now, None)
                .map(|fresh| fresh.expect("an unconditional snapshot is always read"));
        }
        let stored_index = open_index_read(&self.local, &self.vault).ok();
        let stored = stored_index
            .as_ref()
            .and_then(|index| stored_sources(index).ok())
            .unwrap_or_default();
        let scan = prescan(&self.vault, &self.reads, &stored, &[]).ok();
        let observed = scan.as_ref().map(|scan| scan.cursor());
        if let Some(observed) = &observed {
            if let Some(fresh) = self.unchanged_read(observed, now) {
                return Ok(fresh);
            }
            if let Some(fresh) = self.current_index_read(observed, now) {
                return Ok(fresh);
            }
        }
        let mut index = open_index_until(&self.local, &self.vault, deadline)?;
        let committed = match &scan {
            Some(scan) => ingest_prescanned_keeping_until(
                &self.vault,
                &mut index,
                &self.reads,
                scan,
                now,
                deadline,
            )?
            .map(|(_, committed)| committed),
            None => {
                ingest_with(&self.vault, &mut index, &self.reads, &[], now, deadline)?;
                None
            }
        };
        let fresh = match committed {
            Some(committed) if committed.source_digest.is_some() => Fresh {
                index,
                state: committed.state,
                events: committed.events,
                resolution: committed.resolution,
                generation: committed.generation,
                source_digest: committed.source_digest,
                now,
            },
            _ => self
                .read_snapshot(index, now, None)?
                .expect("an unconditional snapshot is always read"),
        };
        self.remember(&fresh);
        Ok(fresh)
    }

    pub fn project<'a>(&self, fresh: &'a Fresh, project: &ProjectSlug) -> Result<&'a ProjectState> {
        fresh.state.projects.get(project).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Project {project} was not found."),
            )
            .with_detail("project_not_found")
            .with_hint("Declare the project or check the --project value.")
        })
    }

    fn delivery_session(&self, session: &SessionId, project: &ProjectSlug) -> Result<LocalSession> {
        let registration = self.registration(session)?.filter(|record| {
            &record.project == project
                && ((!record.lost && !record.sealed)
                    || (record.harness == Harness::Codex
                        && !record.harness_session_id.trim().is_empty()))
        });
        registration.ok_or_else(|| {
            AgendarError::new(
                ErrorCode::Context,
                format!(
                    "Session {} is not registered on this host.",
                    session.as_str()
                ),
            )
            .with_detail("session_not_registered")
            .with_hint(format!(
                "Run `{} init --harness <harness> --harness-session <id> --pid <pid> --repo <path>`.",
                cli_token()
            ))
        })
    }

    pub fn require_session(
        &self,
        session: &SessionId,
        project: &ProjectSlug,
    ) -> Result<LocalSession> {
        let registration = self.registration(session)?.filter(|s| !s.lost && !s.sealed).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::Context,
                format!(
                    "Session {} is not registered on this host.",
                    session.as_str()
                ),
            )
            .with_detail("session_not_registered")
            .with_hint(format!(
                "Run `{} init --harness <harness> --harness-session <id> --pid <pid> --repo <path>`.",
                cli_token()
            ))
        })?;
        if &registration.project != project {
            return Err(AgendarError::new(
                ErrorCode::Context,
                "The session is registered for a different project.",
            )
            .with_detail("session_project_mismatch"));
        }
        Ok(registration)
    }

    pub fn capabilities_for(&self, harness: Harness) -> AdapterCapabilities {
        let running = self
            .runtime()
            .map(|runtime| {
                runtime
                    .sessions
                    .values()
                    .any(|session| session.harness == harness && !session.lost)
            })
            .unwrap_or(false);
        capabilities_for(harness, running)
    }

    fn steward_key(&self, project: &ProjectSlug) -> WriterKey {
        WriterKey {
            project: project.clone(),
            writer: WriterId::new(self.host.host.clone(), WriterRole::Steward),
        }
    }

    fn operator_key(&self, project: &ProjectSlug) -> WriterKey {
        WriterKey {
            project: project.clone(),
            writer: WriterId::new(self.host.host.clone(), WriterRole::Operator),
        }
    }

    fn append(
        &self,
        key: &WriterKey,
        draft: VaultDraft,
        reserved: Option<EventId>,
    ) -> Result<AppendResult> {
        let clock = SystemClock;
        let mut ids = UlidIdSource;
        append_event_reserved(
            &self.vault,
            &self.local,
            key,
            draft,
            reserved,
            &clock,
            &mut ids,
        )
    }

    fn append_batch(
        &self,
        key: &WriterKey,
        draft: VaultDraft,
        reserved: Option<EventId>,
        following: Following<'_>,
    ) -> Result<Vec<AppendResult>> {
        let clock = SystemClock;
        let mut ids = UlidIdSource;
        append_events_reserved(
            &self.vault,
            &self.local,
            key,
            draft,
            reserved,
            following,
            &clock,
            &mut ids,
        )
    }

    fn digest_input(
        command: &str,
        project: &ProjectSlug,
        session: &SessionId,
        request_id: Option<&str>,
        input: &Value,
    ) -> Result<Sha256> {
        let value = json!({
            "command": command,
            "project": project,
            "session": session,
            "request_id": request_id,
            "input": input,
        });
        Ok(Sha256::from_bytes(canonical_json(&value).as_bytes()))
    }

    #[allow(clippy::too_many_arguments)]
    fn run_operation(
        &self,
        command: &str,
        project: &ProjectSlug,
        session: &SessionId,
        writer: WriterId,
        draft: VaultDraft,
        request_id: Option<&str>,
        input: &Value,
        build: impl FnOnce(&AppendResult) -> Result<Value>,
    ) -> Result<Value> {
        self.run_operation_batch(
            command,
            project,
            session,
            writer,
            draft,
            &|_| Vec::new(),
            request_id,
            input,
            |appended| build(&appended[0]),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_operation_batch(
        &self,
        command: &str,
        project: &ProjectSlug,
        session: &SessionId,
        writer: WriterId,
        draft: VaultDraft,
        following: Following<'_>,
        request_id: Option<&str>,
        input: &Value,
        build: impl FnOnce(&[AppendResult]) -> Result<Value>,
    ) -> Result<Value> {
        let digest = Self::digest_input(command, project, session, request_id, input)?;
        let key = request_id.map(|id| format!("{session}/{id}"));
        if let Some(key) = &key {
            let existing = update_runtime(&self.local, &self.vault, |runtime| {
                if let Some(entry) = runtime.operations.get(key) {
                    let record = known_operation(entry)?;
                    if record.input_digest != digest {
                        return Err(AgendarError::new(
                            ErrorCode::RequestConflict,
                            "Request id was reused with different input.",
                        )
                        .with_detail("request_conflict")
                        .with_hint("Use a fresh --request-id for a different command."));
                    }
                    if record.status == OperationStatus::Committed {
                        return Ok(Some(replayed(record.result.clone().unwrap_or(Value::Null))));
                    }
                    return Ok(Some(Value::Null));
                }
                let reserved = new_event_id()?;
                let followers = following(&reserved)
                    .into_iter()
                    .map(|(draft, reserved)| {
                        Ok(ReservedFollower {
                            reserved_event: match reserved {
                                Some(reserved) => reserved,
                                None => new_event_id()?,
                            },
                            draft,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let reserved = Some(reserved);
                runtime.operations.insert(
                    key.clone(),
                    OperationEntry::Known(Box::new(OperationRecord {
                        command: command.to_owned(),
                        project: project.clone(),
                        session: session.clone(),
                        writer: writer.to_string(),
                        input_digest: digest.clone(),
                        reserved_event: reserved,
                        draft: draft.clone(),
                        following: followers,
                        status: OperationStatus::Reserved,
                        result: None,
                        updated_at: SystemClock.now(),
                    })),
                );
                Ok(None)
            })?;
            if let Some(stored) = existing.0
                && stored != Value::Null
            {
                return Ok(stored);
            }
            let ((status, reserved, stored_draft, stored_following, stored_result), _) =
                update_runtime(&self.local, &self.vault, |runtime| {
                    let entry = runtime.operations.get(key).ok_or_else(|| {
                        AgendarError::new(ErrorCode::Io, "The operation reservation disappeared.")
                            .with_detail("operation_missing")
                    })?;
                    let record = known_operation(entry)?;
                    if record.input_digest != digest {
                        return Err(AgendarError::new(
                            ErrorCode::RequestConflict,
                            "Request id was reused with different input.",
                        )
                        .with_detail("request_conflict"));
                    }
                    Ok((
                        record.status,
                        record.reserved_event.clone(),
                        record.draft.clone(),
                        record.following.clone(),
                        record.result.clone(),
                    ))
                })?;
            if status == OperationStatus::Committed {
                return Ok(replayed(stored_result.unwrap_or(Value::Null)));
            }
            let draft = stored_draft;
            let stored: Vec<(VaultDraft, Option<EventId>)> = stored_following
                .into_iter()
                .map(|follower| (follower.draft, Some(follower.reserved_event)))
                .collect();
            let reserved_following = |_: &EventId| stored.clone();
            let result = self.append_batch(
                &WriterKey {
                    project: project.clone(),
                    writer: writer.clone(),
                },
                draft,
                reserved,
                if stored.is_empty() {
                    following
                } else {
                    &reserved_following
                },
            )?;
            let value = build(&result)?;
            let committed = update_runtime(&self.local, &self.vault, |runtime| {
                let Some(OperationEntry::Known(record)) = runtime.operations.get_mut(key) else {
                    return Ok(value.clone());
                };
                if record.status == OperationStatus::Committed {
                    return Ok(replayed(record.result.clone().unwrap_or(Value::Null)));
                }
                record.status = OperationStatus::Committed;
                record.result = Some(value.clone());
                record.updated_at = SystemClock.now();
                Ok(value.clone())
            })?;
            return Ok(committed.0);
        }

        let key = WriterKey {
            project: project.clone(),
            writer,
        };
        let result = self.append_batch(&key, draft, None, following)?;
        build(&result)
    }

    pub fn declare_project(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        mut patch: ProjectDeclared,
        request_id: Option<&str>,
    ) -> Result<Value> {
        self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        if patch.agent.is_some() {
            return Err(AgendarError::validation_at(
                "/agent",
                "client_agent",
                "The CLI supplies the agent identity; do not send it.",
            ));
        }
        let first = !fresh.resolution.ordered.iter().any(|event| {
            &event.project == project && matches!(event.payload, EventPayload::ProjectDeclared(_))
        });
        if first {
            let missing: Vec<&str> = [
                ("title", patch.title.is_none()),
                ("brief", patch.brief.is_none()),
                ("goal", patch.goal.is_none()),
            ]
            .into_iter()
            .filter_map(|(field, missing)| missing.then_some(field))
            .collect();
            if let Some(first_missing) = missing.first() {
                return Err(AgendarError::validation_at(
                    format!("/{first_missing}"),
                    "first_declaration",
                    format!(
                        "The first project declaration requires title, brief and goal; missing: {}.",
                        missing.join(", ")
                    ),
                ));
            }
        } else if let Some(summary) = fresh
            .state
            .projects
            .get(project)
            .map(|state| &state.summary)
            && let Some(title) = patch.title.as_deref()
            && title.trim() != summary.title.trim()
        {
            return Err(AgendarError::new(
                ErrorCode::Policy,
                "The project is already declared; an agent does not change its title.",
            )
            .with_field("/title")
            .with_detail("project_already_declared")
            .with_hint(
                "Leave title out and patch only what you mean to (icon, glyph, archived). To rename the project, ask the human with an ask card.",
            ));
        }
        let registration = self.require_session(session, project)?;
        patch.agent = Some(Agent {
            session: session.clone(),
            harness: registration.harness,
        });
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(patch.clone()),
        };
        let input = json!({"project": project, "patch": patch});
        self.run_operation(
            "project declare",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "project": project,
                }))
            },
        )
    }

    pub fn declare_feature(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: NodePath,
        mut patch: PlanFeature,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        if patch.agent.is_some() {
            return Err(AgendarError::validation_at(
                "/agent",
                "client_agent",
                "The CLI supplies the agent identity; do not send it.",
            ));
        }
        if patch.paused.is_some() || patch.handoff.is_some() {
            return Err(AgendarError::validation_at(
                "/paused",
                "human_only_field",
                "paused and handoff are human-owned fields.",
            ));
        }
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let first = !state.features.contains_key(&node);
        let is_watch = patch.kind.is_some_and(|kind| kind.is_watch());
        if first && is_watch && patch.title.is_none() && patch.watch_for.is_some() {
            patch.title = patch.watch_for.clone();
        }
        if first {
            let missing: Vec<&str> = if is_watch {
                [("title", patch.title.is_none())]
                    .into_iter()
                    .filter_map(|(field, missing)| missing.then_some(field))
                    .collect()
            } else {
                [
                    ("title", patch.title.is_none()),
                    ("slice", patch.slice.is_none()),
                    ("demo_kind", patch.demo_kind.is_none()),
                ]
                .into_iter()
                .filter_map(|(field, missing)| missing.then_some(field))
                .collect()
            };
            if let Some(first_missing) = missing.first() {
                let message = if is_watch {
                    "The first watch declaration requires title.".to_owned()
                } else {
                    format!(
                        "The first feature declaration requires title, slice and demo_kind; missing: {}.",
                        missing.join(", ")
                    )
                };
                return Err(AgendarError::validation_at(
                    format!("/{first_missing}"),
                    "first_declaration",
                    message,
                )
                .with_hint("See `agendar schema feature` for an example."));
            }
        }
        if let Some(depends_on) = &patch.depends_on {
            self.reject_local_cycle(state, &node, depends_on)?;
        }
        patch.agent = Some(Agent {
            session: session.clone(),
            harness: registration.harness,
        });
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                ..Refs::default()
            },
            payload: EventPayload::PlanFeature(patch.clone()),
        };
        let input = json!({"node": node, "patch": patch});
        self.run_operation(
            "feature declare",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "node": node,
                    "rejected_edges": [],
                }))
            },
        )
    }

    fn reject_local_cycle(
        &self,
        state: &ProjectState,
        node: &NodePath,
        depends_on: &[NodePath],
    ) -> Result<()> {
        if depends_on.iter().any(|upstream| upstream == node) {
            return Err(AgendarError::validation_at(
                "/depends_on",
                "dependency_cycle",
                "A feature cannot depend on itself.",
            ));
        }
        let mut adjacency: BTreeMap<NodePath, BTreeSet<NodePath>> = BTreeMap::new();
        for (feature_node, feature) in &state.features {
            if feature_node == node {
                continue;
            }
            for upstream in &feature.accepted_depends_on {
                adjacency
                    .entry(upstream.clone())
                    .or_default()
                    .insert(feature_node.clone());
            }
        }
        for upstream in depends_on {
            if !state.features.contains_key(upstream) {
                continue;
            }
            if reachable(&adjacency, node, upstream).unwrap_or(false) {
                return Err(AgendarError::validation_at(
                    "/depends_on",
                    "dependency_cycle",
                    format!("Adding {upstream} → {node} would close a dependency cycle."),
                ));
            }
        }
        Ok(())
    }

    pub fn resolve_rescue(
        &self,
        project: &ProjectSlug,
        item_id: &str,
        action: crate::model::RescueAction,
    ) -> Result<Value> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let need = state
            .needs_you
            .iter()
            .find(|need| need.id == item_id)
            .ok_or_else(|| {
                AgendarError::new(ErrorCode::StaleAnswer, "This rescue is no longer current.")
                    .with_detail("stale_rescue")
                    .with_hint("Refresh the board before acting.")
            })?;
        let node = need.node.clone().ok_or_else(|| {
            AgendarError::validation_at(
                "/item_id",
                "rescue_without_node",
                "This rescue has no feature to hand off or pause.",
            )
        })?;
        if need.kind != crate::model::NeedsKind::Rescue {
            return Err(AgendarError::validation_at(
                "/item_id",
                "not_a_rescue",
                "This attention row is not a rescue action.",
            ));
        }
        if !state.features.contains_key(&node) {
            return Err(AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found"));
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                causes: vec![need.source.clone()],
                ..Refs::default()
            },
            payload: EventPayload::PlanFeature(match action {
                crate::model::RescueAction::Handoff => PlanFeature {
                    handoff: Some(true),
                    ..PlanFeature::default()
                },
                crate::model::RescueAction::Pause => PlanFeature {
                    paused: Some(true),
                    ..PlanFeature::default()
                },
            }),
        };
        let appended = self.append(&self.operator_key(project), draft, None)?;
        Ok(json!({
            "event_id": appended.event.id,
            "node": node,
            "action": match action {
                crate::model::RescueAction::Handoff => "handoff",
                crate::model::RescueAction::Pause => "pause",
            },
        }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn validate_delivery_target(
        &self,
        project: &ProjectSlug,
        node: &NodePath,
        attempt: &EventId,
        receipt_id: Option<&EventId>,
        criteria: &[crate::model::CriterionId],
        supersedes: Option<&EventId>,
        replies: &[crate::model::Reply],
    ) -> Result<()> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        points::require_open(state, node)?;
        check_replies(state, supersedes, replies)?;
        let receipt = match receipt_id {
            Some(receipt_id) => {
                let receipt = state.receipts.get(receipt_id).ok_or_else(|| {
                    AgendarError::new(
                        ErrorCode::NotFound,
                        format!("Receipt {} was not found.", receipt_id.as_str()),
                    )
                    .with_detail("receipt_not_found")
                })?;
                if &receipt.node != node {
                    return Err(AgendarError::validation_at(
                        "/receipt",
                        "receipt_node_mismatch",
                        "The receipt belongs to a different feature.",
                    ));
                }
                let decision = state.decisions.get(&receipt.ask).ok_or_else(|| {
                    AgendarError::new(ErrorCode::NotFound, "The receipt's decision was not found.")
                        .with_detail("decision_not_found")
                })?;
                if decision.effective_receipt.as_ref() != Some(receipt_id) {
                    return Err(AgendarError::new(
                        ErrorCode::StaleAnswer,
                        "Answer is no longer current.",
                    )
                    .with_detail("stale_receipt")
                    .with_hint("Read inbox before delivering against this receipt."));
                }
                Some(receipt)
            }
            None => None,
        };
        let feature = state.features.get(node).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
        })?;
        if feature.attempt.as_ref() != Some(attempt) {
            let error = AgendarError::validation_at(
                "/attempt",
                "stale_attempt",
                "A delivery must reference the feature's current attempt.",
            );
            return Err(match taken_over_hint(feature, attempt) {
                Some(hint) => error.with_hint(hint),
                None => error,
            });
        }
        let Some(receipt) = receipt else {
            if !criteria.is_empty() {
                return Err(AgendarError::validation_at(
                    "/criteria",
                    "delivery_criteria_without_receipt",
                    "A delivery without a receipt must list no criteria.",
                ));
            }
            return Ok(());
        };
        let mut expected: Vec<&crate::model::CriterionId> = receipt
            .done_when
            .iter()
            .map(|criterion| &criterion.id)
            .collect();
        expected.sort();
        let mut supplied: Vec<&crate::model::CriterionId> = criteria.iter().collect();
        supplied.sort();
        if expected != supplied {
            return Err(AgendarError::validation_at(
                "/criteria",
                "delivery_criteria_mismatch",
                "The delivery must cover exactly the receipt's done_when criteria.",
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn deliver(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        attempt: &EventId,
        receipt_id: Option<&EventId>,
        supersedes: Option<&EventId>,
        mut body: Delivery,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        self.validate_delivery_target(
            project,
            node,
            attempt,
            receipt_id,
            &body
                .criteria
                .iter()
                .map(|criterion| criterion.criterion.clone())
                .collect::<Vec<_>>(),
            supersedes,
            &body.replies,
        )?;
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        for (index, criterion) in body.criteria.iter().enumerate() {
            if criterion.claim != Claim::AgentSays {
                return Err(AgendarError::validation_at(
                    format!("/criteria/{index}/claim"),
                    "delivery_seen_requires_later_observation",
                    "Delivery criteria must claim agent_says and omit observation.",
                ));
            }
            if criterion.observation.is_some() {
                return Err(AgendarError::validation_at(
                    format!("/criteria/{index}/observation"),
                    "delivery_observation_forbidden",
                    "Delivery criteria must omit observation.",
                ));
            }
        }
        if let Some(previous) = supersedes {
            let previous_delivery = state.deliveries.get(previous).ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Delivery {} was not found.", previous.as_str()),
                )
                .with_detail("delivery_not_found")
            })?;
            if &previous_delivery.node != node {
                return Err(AgendarError::validation_at(
                    "/supersedes",
                    "delivery_node_mismatch",
                    "A delivery can only supersede a delivery on the same feature.",
                ));
            }
        }
        body.agent = Agent {
            session: session.clone(),
            harness: registration.harness,
        };
        let uploaded: Vec<crate::model::BlobRef> = body
            .demos
            .iter()
            .flat_map(demo_blobs)
            .chain(
                body.criteria
                    .iter()
                    .filter_map(|criterion| criterion.evidence.clone()),
            )
            .collect();
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                attempt: Some(attempt.clone()),
                receipt: receipt_id.cloned(),
                supersedes: supersedes.cloned(),
                ..Refs::default()
            },
            payload: EventPayload::Delivery(body.clone()),
        };
        let input = json!({
            "node": node,
            "attempt": attempt,
            "receipt": receipt_id,
            "supersedes": supersedes,
            "body": body,
        });
        self.run_operation(
            "deliver",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "review": "pending",
                    "uploaded": uploaded,
                }))
            },
        )
    }

    pub fn track_window(
        &self,
        project: &ProjectSlug,
        node: &NodePath,
        title: &str,
    ) -> Result<EventId> {
        let title = title.trim();
        if char_len(title) == 0 || char_len(title) > 80 {
            return Err(AgendarError::validation_at(
                "/title",
                "title_length",
                "A step title must be 1..=80 characters.",
            ));
        }
        let fresh = self.refresh(SystemClock.now(), false)?;
        if fresh
            .state
            .projects
            .get(project)
            .is_some_and(|state| state.features.contains_key(node))
        {
            return Err(AgendarError::validation_at(
                "/node",
                "feature_exists",
                format!("Step {} already exists.", node.as_str()),
            )
            .with_hint("Pick another name for the new step."));
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                ..Refs::default()
            },
            payload: EventPayload::PlanFeature(PlanFeature {
                title: Some(title.to_owned()),
                slice: Some(title.to_owned()),
                demo_kind: Some(crate::model::DemoKind::Diff),
                ..PlanFeature::default()
            }),
        };
        Ok(self
            .append(&self.operator_key(project), draft, None)?
            .event
            .id)
    }

    pub fn record_observed(
        &self,
        project: &ProjectSlug,
        sighting: &crate::runtime::presence::Sighting<'_>,
    ) -> Result<()> {
        crate::runtime::presence::record_with(
            self.local.data_root(),
            sighting,
            Some(|body| {
                self.append_session_observed(project, body, sighting.pid)
                    .map(|_| ())
            }),
        )
    }

    pub fn append_session_observed(
        &self,
        project: &ProjectSlug,
        mut body: crate::model::SessionObserved,
        harness_pid: Option<u32>,
    ) -> Result<EventId> {
        if body.session.is_none()
            && let Some(pid) = harness_pid
        {
            body.session = self.runtime().ok().and_then(|runtime| {
                runtime
                    .sessions
                    .iter()
                    .filter(|(_, session)| {
                        session.pid == pid
                            && &session.project == project
                            && !session.lost
                            && !session.sealed
                    })
                    .max_by(|left, right| {
                        (left.1.registered_at.canonical(), left.0.as_str())
                            .cmp(&(right.1.registered_at.canonical(), right.0.as_str()))
                    })
                    .map(|(id, _)| id.clone())
            });
        }
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::SessionObserved(body),
        };
        Ok(self
            .append(&self.steward_key(project), draft, None)?
            .event
            .id)
    }

    pub fn append_usage_reported(
        &self,
        project: &ProjectSlug,
        body: crate::model::UsageReported,
    ) -> Result<EventId> {
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::UsageReported(body),
        };
        Ok(self
            .append(&self.steward_key(project), draft, None)?
            .event
            .id)
    }

    pub fn append_usage_by_session(
        &self,
        project: &ProjectSlug,
        body: crate::model::UsageBySession,
    ) -> Result<EventId> {
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::UsageBySession(body),
        };
        Ok(self
            .append(&self.steward_key(project), draft, None)?
            .event
            .id)
    }

    pub fn end_mcp_session(&self, key: &str, session: &SessionId) -> Result<bool> {
        if crate::runtime::presence::session_served_elsewhere(self.local.data_root(), key, session)
        {
            return Ok(false);
        }
        crate::runtime::steward::end_exited_session(self, session)
    }

    pub fn append_observation(
        &self,
        project: &ProjectSlug,
        node: &NodePath,
        delivery: &EventId,
        body: EvidenceObserved,
        causes: Vec<EventId>,
    ) -> Result<EventId> {
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                delivery: Some(delivery.clone()),
                causes,
                ..Refs::default()
            },
            payload: EventPayload::EvidenceObserved(body),
        };
        let appended = self.append(&self.steward_key(project), draft, None)?;
        Ok(appended.event.id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn review_delivery(
        &self,
        project: &ProjectSlug,
        node: &NodePath,
        delivery: &EventId,
        verdict: ReviewVerdict,
        reason: Option<String>,
        save_rule: Option<RuleSet>,
        comments: Vec<ReviewComment>,
        causes: Vec<EventId>,
    ) -> Result<(EventId, Option<EventId>)> {
        let (review, rule) = self.review_delivery_events(
            project, node, delivery, verdict, reason, save_rule, comments, causes,
        )?;
        Ok((review.id, rule.map(|rule| rule.id)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn review_delivery_events(
        &self,
        project: &ProjectSlug,
        node: &NodePath,
        delivery: &EventId,
        verdict: ReviewVerdict,
        reason: Option<String>,
        save_rule: Option<RuleSet>,
        comments: Vec<ReviewComment>,
        causes: Vec<EventId>,
    ) -> Result<(crate::model::Event, Option<crate::model::Event>)> {
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                delivery: Some(delivery.clone()),
                causes,
                ..Refs::default()
            },
            payload: EventPayload::ReviewResult(ReviewResult {
                verdict,
                reason,
                save_rule: save_rule.clone(),
                comments,
            }),
        };
        let mut appended = self
            .append_batch(&self.operator_key(project), draft, None, &|review| {
                save_rule
                    .iter()
                    .map(|rule| (Self::rule_draft(rule.clone(), vec![review.clone()]), None))
                    .collect()
            })?
            .into_iter();
        let review = appended.next().map(|appended| appended.event);
        let review = review.ok_or_else(|| {
            AgendarError::new(ErrorCode::Io, "The review append returned no event.")
        })?;
        Ok((review, appended.next().map(|appended| appended.event)))
    }

    pub fn set_rule(
        &self,
        project: &ProjectSlug,
        rule: RuleSet,
        causes: Vec<EventId>,
    ) -> Result<EventId> {
        Ok(self.set_rule_event(project, rule, causes)?.id)
    }

    fn set_rule_event(
        &self,
        project: &ProjectSlug,
        rule: RuleSet,
        causes: Vec<EventId>,
    ) -> Result<crate::model::Event> {
        let draft = Self::rule_draft(rule, causes);
        Ok(self.append(&self.operator_key(project), draft, None)?.event)
    }

    fn rule_draft(rule: RuleSet, causes: Vec<EventId>) -> VaultDraft {
        VaultDraft {
            refs: Refs {
                causes,
                ..Refs::default()
            },
            payload: EventPayload::RuleSet(rule),
        }
    }

    pub fn set_policy(
        &self,
        project: &ProjectSlug,
        policy: PolicySet,
        expected_revision: &Sha256,
    ) -> Result<EventId> {
        policy_rules::validate_policy(&policy)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        if &state.policy.revision != expected_revision {
            return Err(stale_token(
                "The policy changed since it was displayed.",
                "stale_policy",
            ));
        }
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::PolicySet(policy),
        };
        let appended = self.append(&self.operator_key(project), draft, None)?;
        Ok(appended.event.id)
    }

    pub fn update_project(
        &self,
        project: &ProjectSlug,
        patch: ProjectDeclared,
        expected_fields: &BTreeMap<String, Sha256>,
    ) -> Result<EventId> {
        if patch.agent.is_some() {
            return Err(AgendarError::validation_at(
                "/agent",
                "client_agent",
                "The host supplies the writer identity; do not send an agent.",
            ));
        }
        validate_project_patch(&patch)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let current = crate::model::state::project_field_revisions(project, &state.summary);
        check_expected(&patched_project_fields(&patch), expected_fields, &current)?;
        let draft = VaultDraft {
            refs: Refs::default(),
            payload: EventPayload::ProjectDeclared(patch),
        };
        let appended = self.append(&self.operator_key(project), draft, None)?;
        Ok(appended.event.id)
    }

    pub fn update_feature(
        &self,
        project: &ProjectSlug,
        node: &NodePath,
        patch: PlanFeature,
        expected_fields: &BTreeMap<String, Sha256>,
        expected_graph_revision: Option<&Sha256>,
    ) -> Result<EventId> {
        if patch.agent.is_some() {
            return Err(AgendarError::validation_at(
                "/agent",
                "client_agent",
                "The host supplies the writer identity; do not send an agent.",
            ));
        }
        validate_feature_patch(&patch)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let feature = state.features.get(node).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
        })?;
        let current = crate::model::state::feature_field_revisions(project, feature);
        check_expected(&patched_feature_fields(&patch), expected_fields, &current)?;
        if let Some(depends_on) = &patch.depends_on {
            let expected_graph = expected_graph_revision.ok_or_else(|| {
                AgendarError::validation_at(
                    "/expected_graph_revision",
                    "expected_graph_revision_required",
                    "A dependency edit must echo the current graph revision.",
                )
            })?;
            let graph_source = feature.field_sources.get("depends_on");
            let current_graph = crate::model::state::graph_revision(project, node, graph_source);
            if &current_graph != expected_graph {
                return Err(stale_token(
                    "The dependency plan changed since it was displayed.",
                    "stale_graph",
                ));
            }
            self.reject_local_cycle(state, node, depends_on)?;
        } else if expected_graph_revision.is_some() {
            return Err(AgendarError::validation_at(
                "/expected_graph_revision",
                "graph_revision_without_dependency",
                "expected_graph_revision only applies to a depends_on patch.",
            ));
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                ..Refs::default()
            },
            payload: EventPayload::PlanFeature(patch),
        };
        let appended = self.append(&self.operator_key(project), draft, None)?;
        Ok(appended.event.id)
    }

    pub fn drop_steps(
        &self,
        project: &ProjectSlug,
        nodes: &[NodePath],
        note: Option<&str>,
    ) -> Result<Vec<EventId>> {
        let note = owner_note(note)?;
        self.owner_steps(
            project,
            nodes,
            "drop",
            &|feature, at| match feature.progress {
                Progress::Planned | Progress::Doing => Ok(()),
                Progress::Dropped => Err(AgendarError::validation_at(
                    at,
                    "already_dropped",
                    format!("{} is already dropped.", feature.node),
                )),
                Progress::Done | Progress::Verified => Err(already_finished(feature, at)),
            },
            &|| {
                EventPayload::PlanDropped(crate::model::PlanDropped {
                    note: note.map(str::to_owned),
                })
            },
        )
    }

    pub fn close_steps(
        &self,
        project: &ProjectSlug,
        nodes: &[NodePath],
        reason: crate::model::CloseReason,
        superseded_by: Option<&NodePath>,
        note: Option<&str>,
    ) -> Result<Vec<EventId>> {
        use crate::model::CloseReason;
        let note = owner_note(note)?;
        if let Some(by) = superseded_by {
            if reason != CloseReason::Superseded {
                return Err(AgendarError::validation_at(
                    "/superseded_by",
                    "superseded_by_needs_superseded",
                    "superseded_by applies only to reason superseded.",
                ));
            }
            if let Some(index) = nodes.iter().position(|node| node == by) {
                return Err(AgendarError::validation_at(
                    format!("/nodes/{index}"),
                    "supersedes_itself",
                    format!("{by} cannot be superseded by itself."),
                ));
            }
            let fresh = self.refresh(SystemClock.now(), false)?;
            if !self.project(&fresh, project)?.features.contains_key(by) {
                return Err(AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Feature {} was not found.", by.as_str()),
                )
                .with_field("/superseded_by")
                .with_detail("feature_not_found"));
            }
        }
        self.owner_steps(
            project,
            nodes,
            "close",
            &|feature, at| match (feature.progress, reason) {
                (Progress::Planned | Progress::Doing, _) => Ok(()),
                (Progress::Dropped, CloseReason::Completed) => Ok(()),
                (Progress::Dropped, CloseReason::Superseded) => Err(AgendarError::validation_at(
                    at,
                    "already_dropped",
                    format!("{} is already dropped.", feature.node),
                )),
                (Progress::Done | Progress::Verified, _) => Err(already_finished(feature, at)),
            },
            &|| {
                EventPayload::PlanClosed(crate::model::PlanClosed {
                    reason,
                    superseded_by: superseded_by.cloned(),
                    note: note.map(str::to_owned),
                })
            },
        )
    }

    pub fn reopen_steps(
        &self,
        project: &ProjectSlug,
        nodes: &[NodePath],
        note: Option<&str>,
    ) -> Result<Vec<EventId>> {
        let note = owner_note(note)?;
        self.owner_steps(
            project,
            nodes,
            "reopen",
            &|feature, at| {
                let abandoned = feature.progress == Progress::Doing
                    && feature
                        .claim
                        .as_ref()
                        .is_some_and(|claim| claim.state != crate::model::state::Lease::Held);
                if feature.progress == Progress::Dropped
                    || feature.owner_close.is_some()
                    || abandoned
                {
                    return Ok(());
                }
                Err(match feature.progress {
                    Progress::Done | Progress::Verified => already_finished(feature, at),
                    Progress::Doing => AgendarError::validation_at(
                        at,
                        "still_held",
                        format!("{} is still held by its agent.", feature.node),
                    ),
                    _ => AgendarError::validation_at(
                        at,
                        "not_closed",
                        format!("{} is already planned.", feature.node),
                    ),
                })
            },
            &|| {
                EventPayload::PlanReopened(crate::model::PlanReopened {
                    note: note.map(str::to_owned),
                })
            },
        )
    }

    fn owner_steps(
        &self,
        project: &ProjectSlug,
        nodes: &[NodePath],
        verb: &str,
        check: &dyn Fn(&crate::model::FeatureState, String) -> Result<()>,
        payload: &dyn Fn() -> EventPayload,
    ) -> Result<Vec<EventId>> {
        if nodes.is_empty() {
            return Err(AgendarError::validation_at(
                "/nodes",
                "nodes_required",
                format!("Name at least one step to {verb}."),
            ));
        }
        let fresh = self.refresh(SystemClock.now(), false)?;
        let state = self.project(&fresh, project)?;
        let mut seen = BTreeSet::new();
        for (index, node) in nodes.iter().enumerate() {
            let at = format!("/nodes/{index}");
            if !seen.insert(node) {
                return Err(AgendarError::validation_at(
                    at,
                    "duplicate_node",
                    format!("{node} is listed twice."),
                ));
            }
            let feature = state.features.get(node).ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Feature {} was not found.", node.as_str()),
                )
                .with_detail("feature_not_found")
            })?;
            check(feature, at)?;
        }
        let key = self.operator_key(project);
        let draft = |node: &NodePath| VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                ..Refs::default()
            },
            payload: payload(),
        };
        let appended = self.append_batch(&key, draft(&nodes[0]), None, &|_| {
            nodes[1..].iter().map(|node| (draft(node), None)).collect()
        })?;
        Ok(appended
            .into_iter()
            .map(|appended| appended.event.id)
            .collect())
    }

    pub fn progress_started(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        eta: impl Into<Option<crate::model::EtaRange>>,
        note: Option<String>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        self.progress_started_applying(project, session, node, eta.into(), note, &[], request_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn progress_started_applying(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        eta: impl Into<Option<crate::model::EtaRange>>,
        note: Option<String>,
        applies: &[EventId],
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        let eta = eta.into();
        if let Some(eta) = &eta {
            eta.validate("/eta")?;
        }
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        points::require_open(state, node)?;
        let feature = state.features.get(node).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
            .with_hint("Declare the feature before starting work.")
        })?;
        if !feature.complete {
            return Err(AgendarError::validation_at(
                "/node",
                "feature_incomplete",
                "The feature is missing its title, slice or demo kind.",
            ));
        }
        if !feature.kind.is_watch() && eta.is_none() {
            return Err(AgendarError::validation_at(
                "/eta",
                "started_requires_eta",
                "work.progress started requires eta.",
            )
            .with_hint(
                "Pass --eta <min..max> for bounded tasks, or declare the step with --watch for standing watch tasks.",
            ));
        }
        let stored_eta = if feature.kind.is_watch() { None } else { eta };
        let terminal = matches!(
            feature.progress,
            Progress::Done | Progress::Verified | Progress::Dropped
        );
        for (index, answer) in applies.iter().enumerate() {
            if !state
                .decisions
                .values()
                .any(|decision| decision.effective_receipt.as_ref() == Some(answer))
            {
                return Err(AgendarError::validation_at(
                    format!("/applies/{index}"),
                    "not_a_current_answer",
                    format!("{answer} is not a current answer in this project."),
                ));
            }
        }
        let unapplied: Vec<EventId> = attention::unapplied_receipts(state, session, node)
            .into_iter()
            .filter(|receipt| !applies.contains(receipt))
            .collect();
        let repair = repair_restart(session, feature);
        let admitted = repair
            || if terminal {
                feature.session.as_ref() == Some(session)
                    && !feature.paused
                    && !feature.handoff_pending
                    && feature.waits_on.is_empty()
                    && feature.gate == Gate::Open
                    && feature.assumptions.is_empty()
                    && feature.taints.is_empty()
            } else {
                attention::runnable_except_receipts(session, node, state) && unapplied.is_empty()
            };
        if !admitted
            && !terminal
            && !unapplied.is_empty()
            && attention::runnable_except_receipts(session, node, state)
        {
            let ids: Vec<&str> = unapplied.iter().map(EventId::as_str).collect();
            return Err(AgendarError::new(
                ErrorCode::Policy,
                "An answer for this step is not applied yet.",
            )
            .with_detail("receipt_unapplied")
            .with_hint(format!(
                "Read it with inbox or wait, then start with --applies {} (or ack it first).",
                ids.join(" --applies ")
            )));
        }
        if !admitted && let Some(error) = held_by_another(state, session, feature, now) {
            return Err(error);
        }
        if !admitted {
            return Err(not_runnable(state, session, feature));
        }
        let previous_attempt = feature.attempt.clone();
        let mut causes: Vec<EventId> = previous_attempt.into_iter().collect();
        for event in &fresh.resolution.ordered {
            if matches!(
                event.payload,
                EventPayload::PlanDropped(_)
                    | EventPayload::PlanClosed(_)
                    | EventPayload::PlanReopened(_)
            ) && &event.project == project
                && event.refs.node.as_ref() == Some(node)
                && !causes.contains(&event.id)
            {
                causes.push(event.id.clone());
            }
        }
        if feature.handoff_pending
            && let Some(handoff) = &feature.handoff_event
        {
            causes.push(handoff.clone());
        }
        if attention::free_for(session, feature)
            && let Some(owner) = &feature.session
        {
            for head in stream_heads(&fresh.resolution.ordered, project, owner) {
                if !causes.contains(&head) {
                    causes.push(head);
                }
            }
        }
        let mut basis = start_basis(state, node);
        basis.extend(applies.iter().cloned());
        if let Some(grant) = attention::granted_to(session, feature) {
            basis.push(grant.answer.clone());
        }
        basis.sort();
        basis.dedup();
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                causes,
                basis: basis.clone(),
                ..Refs::default()
            },
            payload: EventPayload::WorkProgress(WorkProgress {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                status: WorkStatus::Started,
                eta: stored_eta,
                evidence: Vec::new(),
                note: note.clone(),
            }),
        };
        let input = json!({"node": node, "eta": stored_eta, "note": note, "basis": basis});
        self.run_operation(
            "progress started",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "attempt": appended.event.id,
                    "progress": "doing",
                }))
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn progress_finished(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        attempt: Option<&EventId>,
        status: WorkStatus,
        evidence: Vec<CriterionResult>,
        note: Option<String>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        if status == WorkStatus::Started {
            return Err(AgendarError::validation_at(
                "/status",
                "use_started",
                "Use `progress started` to start an attempt.",
            ));
        }
        let registration = self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        points::require_open(state, node)?;
        let feature = state.features.get(node).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
        })?;
        let owns_attempt = feature.session.as_ref() == Some(session);
        let free_reconcile = !owns_attempt && attention::free_for(session, feature);
        let current_attempt = match (attempt, &feature.attempt) {
            (Some(given), Some(current)) if given == current => given.clone(),
            (Some(given), _) => return Err(not_current(feature, given)),
            (None, Some(current)) if free_reconcile => current.clone(),
            (None, Some(current)) => {
                return Err(AgendarError::validation_at(
                    "/attempt",
                    "attempt_required",
                    "Pass --attempt to finish your active attempt.",
                )
                .with_hint(format!("Pass --attempt {current}.")));
            }
            (None, None) => {
                return Err(AgendarError::validation_at(
                    "/attempt",
                    "attempt_required",
                    "This step has no active attempt.",
                ));
            }
        };
        let mut causes = Vec::new();
        if !owns_attempt {
            if !free_reconcile {
                return Err(AgendarError::validation_at(
                    "/node",
                    "attempt_owner",
                    "Only the session that owns the current attempt may report its progress.",
                )
                .with_hint(format!(
                    "If another agent still holds this step, ask via `agendar ask --node {node} --takeover \"<what you read>\"`."
                )));
            }
            if state.decisions.values().any(|decision| {
                &decision.node == node
                    && decision.lifecycle == DecisionLifecycle::Open
                    && decision.mode == Mode::Ask
            }) {
                return Err(AgendarError::new(
                    ErrorCode::Policy,
                    "This abandoned step has an open question for the human.",
                )
                .with_detail("open_decision")
                .with_hint("Wait for the human's answer before reconciling this step."));
            }
            if note.as_deref().map(str::trim).unwrap_or("").is_empty() {
                return Err(AgendarError::validation_at(
                    "/note",
                    "reconcile_requires_note",
                    "Reconciling an abandoned (free) step requires --note citing commit/verification evidence or the superseding step.",
                ));
            }
            if let Some(owner) = &feature.session {
                for head in stream_heads(&fresh.resolution.ordered, project, owner) {
                    if !causes.contains(&head) {
                        causes.push(head);
                    }
                }
            }
        }
        let accepted = crate::reduce::settle::accepted_by_owner(state, &current_attempt);
        if status == WorkStatus::Dropped && accepted {
            return Err(AgendarError::validation_at(
                "/status",
                "accepted_by_owner",
                "Accepted by the owner. They can send it back to reopen it.",
            ));
        }
        let already_accepted = accepted && feature.progress == Progress::Done;
        if status == WorkStatus::Verified
            && !evidence.iter().any(|result| {
                result.status == CheckResult::Passed
                    && (result.evidence.is_some() || result.observation.is_some())
            })
        {
            return Err(AgendarError::validation_at(
                "/evidence",
                "verified_requires_passed_evidence",
                "progress verified requires at least one passed result with a blob or observation.",
            ));
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                attempt: Some(current_attempt.clone()),
                causes,
                ..Refs::default()
            },
            payload: EventPayload::WorkProgress(WorkProgress {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                status,
                eta: None,
                evidence: evidence.clone(),
                note: note.clone(),
            }),
        };
        let input = json!({
            "node": node,
            "attempt": current_attempt,
            "status": status,
            "evidence": evidence,
            "note": note,
            "reconciled": free_reconcile,
        });
        let awaiting_review = state.policy.value.require_human_review;
        self.run_operation(
            "progress finished",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                let after = self.refresh(SystemClock.now(), false)?;
                let actual = after
                    .state
                    .projects
                    .get(project)
                    .and_then(|state| state.features.get(node))
                    .map(|feature| feature.progress);
                let projected = match actual {
                    Some(Progress::Verified) => "verified",
                    Some(Progress::Done) => "done",
                    Some(Progress::Dropped) => "dropped",
                    Some(Progress::Doing) => "doing",
                    Some(Progress::Planned) | None => match status {
                        WorkStatus::Verified if awaiting_review => "done",
                        WorkStatus::Verified => "verified",
                        WorkStatus::Done => "done",
                        WorkStatus::Dropped => "dropped",
                        WorkStatus::Started => "doing",
                    },
                };
                let mut data = json!({
                    "event_id": appended.event.id,
                    "progress": projected,
                });
                if free_reconcile {
                    data["reconciled"] = json!(true);
                    data["attempt"] = json!(current_attempt);
                }
                if status == WorkStatus::Verified {
                    data["awaiting_review"] = json!(awaiting_review && projected == "done");
                }
                if already_accepted {
                    data["already"] = json!("accepted");
                }
                Ok(data)
            },
        )
    }

    pub fn drop_unstarted(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        note: Option<String>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let feature = state.features.get(node).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
        })?;
        if let Some(attempt) = &feature.attempt {
            if attention::free_for(session, feature) {
                return self.progress_finished(
                    project,
                    session,
                    node,
                    Some(attempt),
                    WorkStatus::Dropped,
                    Vec::new(),
                    note,
                    request_id,
                );
            }
            return Err(AgendarError::validation_at(
                "/attempt",
                "attempt_required",
                "This step was started; drop its attempt instead.",
            )
            .with_hint(format!("Pass --attempt {attempt}.")));
        }
        if feature.progress == Progress::Dropped {
            return Err(AgendarError::validation_at(
                "/node",
                "already_dropped",
                "This step is already dropped.",
            ));
        }
        if state
            .decisions
            .values()
            .any(|decision| &decision.node == node && decision.lifecycle == DecisionLifecycle::Open)
        {
            return Err(
                AgendarError::new(ErrorCode::Policy, "This step has an open question.")
                    .with_detail("open_decision")
                    .with_hint("Withdraw the question first, then drop the step."),
            );
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                ..Refs::default()
            },
            payload: EventPayload::WorkProgress(WorkProgress {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                status: WorkStatus::Dropped,
                eta: None,
                evidence: Vec::new(),
                note: note.clone(),
            }),
        };
        let input = json!({"node": node, "status": "dropped", "note": note});
        self.run_operation(
            "progress dropped",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "progress": "dropped",
                }))
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pulse(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        attempt: &EventId,
        message: String,
        boundary: bool,
        eta: Option<crate::model::EtaRange>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        self.pulse_with_evidence(
            project,
            session,
            node,
            attempt,
            message,
            boundary,
            eta,
            Vec::new(),
            request_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pulse_with_evidence(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        attempt: &EventId,
        message: String,
        boundary: bool,
        eta: Option<crate::model::EtaRange>,
        evidence: Vec<crate::model::PulseEvidence>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        crate::model::validate::validate_pulse_evidence(&evidence)?;
        crate::model::validate::check_evidence_input(&evidence)?;
        for item in &evidence {
            if let crate::model::PulseEvidence::Image { blob, .. } = item {
                crate::vault::blobs::read_blob(&self.vault, project, blob)?;
            }
        }
        let registration = self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let feature = state.features.get(node).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
        })?;
        if feature.attempt.as_ref() != Some(attempt) {
            return Err(not_current(feature, attempt));
        }
        if feature.session.as_ref() != Some(session) {
            return Err(AgendarError::validation_at(
                "/node",
                "attempt_owner",
                "Only the session that owns the current attempt may pulse it.",
            ));
        }
        if !boundary {
            let last = fresh
                .resolution
                .ordered
                .iter()
                .filter(|event| &event.project == project)
                .filter_map(|event| match &event.payload {
                    EventPayload::Pulse(body)
                        if !body.boundary && &body.agent.session == session =>
                    {
                        Some(event.ts)
                    }
                    _ => None,
                })
                .next_back();
            if let Some(last) = last {
                let elapsed = now.millis().saturating_sub(last.millis());
                if elapsed < 600_000 {
                    let retry_after_s = ((600_000 - elapsed) as u64).div_ceil(1000);
                    return Ok(json!({
                        "event_id": Value::Null,
                        "rate_limited": true,
                        "retry_after_s": retry_after_s,
                    }));
                }
            }
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                attempt: Some(attempt.clone()),
                ..Refs::default()
            },
            payload: EventPayload::Pulse(crate::model::Pulse {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                message: message.clone(),
                boundary,
                eta,
                evidence: evidence.clone(),
            }),
        };
        let mut input = json!({
            "node": node,
            "attempt": attempt,
            "message": message,
            "boundary": boundary,
            "eta": eta,
        });
        if !evidence.is_empty() {
            input["evidence"] = json!(evidence);
        }
        self.run_operation(
            "pulse",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "rate_limited": false,
                }))
            },
        )
    }

    pub fn ask(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: &NodePath,
        card: DecisionCard,
        requested: Mode,
        request_id: Option<&str>,
    ) -> Result<AskResult> {
        validate_card_input(&card)?;
        let registration = self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let Some(feature) = state.features.get(node) else {
            return Err(AgendarError::new(
                ErrorCode::NotFound,
                format!("Feature {} was not found.", node.as_str()),
            )
            .with_detail("feature_not_found")
            .with_hint("Declare the feature before asking a decision."));
        };
        if !feature.complete {
            return Err(AgendarError::validation_at(
                "/node",
                "feature_incomplete",
                "The feature is missing its title, slice or demo kind.",
            ));
        }
        for (index, fact) in card.already_checked.iter().enumerate() {
            if fact.claim == Claim::Seen {
                if fact.observation.is_none() {
                    return Err(AgendarError::validation_at(
                        format!("/card/already_checked/{index}/observation"),
                        "seen_requires_observation",
                        "A Seen fact needs a real observation; label the fact Agent says.",
                    ));
                }
                return Err(AgendarError::validation_at(
                    format!("/card/already_checked/{index}/observation"),
                    "seen_observation_unavailable",
                    "Sync the observation or label the fact Agent says.",
                ));
            }
        }
        let policy_event =
            fresh
                .resolution
                .ordered
                .iter()
                .rev()
                .find_map(|event| match &event.payload {
                    EventPayload::PolicySet(_) if &event.project == project => {
                        Some(event.id.clone())
                    }
                    _ => None,
                });
        let evaluation = policy_rules::evaluate_with_policy(
            &card,
            requested,
            &state.policy.value,
            policy_event.clone(),
        );
        let evaluation = PolicyEvaluation {
            budget: crate::model::event::BudgetUsage {
                demo_gap_node: None,
                ..state.summary.budget.clone()
            },
            ..evaluation
        };
        let requires_hold = evaluation.reversibility == crate::model::Reversibility::Irreversible
            || evaluation.external
            || !state.policy.value.allow_timeouts;
        if requires_hold && !matches!(card.on_timeout, crate::model::OnTimeout::Hold) {
            return Err(AgendarError::new(
                ErrorCode::Policy,
                "This decision requires ask with on_timeout=hold.",
            )
            .with_field("/on_timeout")
            .with_detail("hold_required")
            .with_hint("Change on_timeout to {\"kind\":\"hold\"} or edit the card risk facts."));
        }
        if evaluation.effective != Mode::Ask {
            let activity = budget::Activity {
                speculative_features: state.summary.budget.speculative_features,
                pending_slices: state.summary.budget.pending_slices,
                demo_gap_s: state.summary.budget.demo_gap_s,
                demo_step: budget::DemoStep::of(
                    state.summary.budget.demo_gap_node.as_ref(),
                    &state.features,
                ),
            };
            budget::admit_speculation(
                &state.policy.value.budget,
                activity,
                node,
                &budget::speculative_nodes(&state.features, &state.decisions, &state.receipts),
            )?;
        }
        let choice_attempt = state.features.get(node).and_then(|feature| {
            (feature.session.as_ref() == Some(session) && feature.progress == Progress::Doing)
                .then(|| feature.attempt.clone())
                .flatten()
        });
        let mut causes = Vec::new();
        if let Some(policy_event) = &policy_event {
            causes.push(policy_event.clone());
        }
        let takeover = card
            .options
            .iter()
            .any(|option| option.id.as_str() == crate::model::cards::TAKEOVER_OPTION);
        let others = feature.progress == Progress::Doing
            && feature
                .session
                .as_ref()
                .is_some_and(|owner| owner != session);
        if takeover && others {
            let held = if feature.phase == Some(crate::model::state::Phase::InReview) {
                Some((
                    "takeover_in_review",
                    "is in review: its agent delivered it and the owner is deciding. \
                     Nobody takes it over until they accept it or send it back.",
                ))
            } else if feature.paused {
                Some((
                    "takeover_paused",
                    "is paused by the owner. Nobody takes it over until they resume it.",
                ))
            } else {
                None
            };
            if let Some((detail, why)) = held {
                return Err(AgendarError::validation_at(
                    "/node",
                    detail,
                    format!("{node} {why}"),
                ));
            }
        }
        if takeover && !others {
            return Err(AgendarError::validation_at(
                "/card/options",
                "takeover_not_needed",
                "Option id `takeover` is for a step another agent holds; nobody else holds this one.",
            )
            .with_hint("Start it with progress started, or use another option id."));
        }
        if takeover && evaluation.effective != Mode::Ask {
            return Err(AgendarError::validation_at(
                "/mode",
                "takeover_needs_the_owner",
                "Only the owner can let you continue another agent's step: ask with --mode ask.",
            ));
        }
        if others {
            causes.extend(feature.attempt.clone());
            if let Some(owner) = &feature.session {
                for head in stream_heads(&fresh.resolution.ordered, project, owner) {
                    if !causes.contains(&head) {
                        causes.push(head);
                    }
                }
            }
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(node.clone()),
                causes,
                ..Refs::default()
            },
            payload: EventPayload::DecisionAsk(DecisionAsk {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                card: card.clone(),
                policy: evaluation.clone(),
            }),
        };
        let input = json!({
            "node": node,
            "mode": requested,
            "card": card,
        });
        let choice = |ask: &EventId| {
            if evaluation.effective == Mode::Ask {
                return Vec::new();
            }
            let choice = crate::model::DecisionChoice {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                option: card.recommended.option.clone(),
                reason: crate::model::ChoiceReason::Policy,
                policy: evaluation.clone(),
            };
            let payload = match evaluation.effective {
                Mode::Assume => EventPayload::DecisionAssumed(choice),
                _ => EventPayload::DecisionAuto(choice),
            };
            let draft = VaultDraft {
                refs: Refs {
                    node: Some(node.clone()),
                    ask: Some(ask.clone()),
                    attempt: choice_attempt.clone(),
                    ..Refs::default()
                },
                payload,
            };
            vec![(draft, None)]
        };
        let value = self.run_operation_batch(
            "ask",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            &choice,
            request_id,
            &input,
            |written| {
                let appended = &written[0];
                let receipt_id = written.get(1).map(|chosen| chosen.event.id.clone());
                let after = self.refresh(now, false)?;
                let after_state = self.project(&after, project)?;
                let runnable = attention::runnable_nodes(session, after_state);
                let own: BTreeSet<&EventId> = after
                    .resolution
                    .ordered
                    .iter()
                    .filter(|event| &event.project == project)
                    .filter(|event| {
                        matches!(&event.payload, EventPayload::DecisionAsk(body)
                            if &body.agent.session == session)
                    })
                    .map(|event| &event.id)
                    .collect();
                let mut waiting_on: Vec<EventId> = after_state
                    .decisions
                    .values()
                    .filter(|decision| decision.lifecycle == DecisionLifecycle::Open)
                    .filter(|decision| own.contains(&decision.id))
                    .map(|decision| decision.id.clone())
                    .collect();
                waiting_on.sort();
                let should_wait = evaluation.effective == Mode::Ask && runnable.is_empty();
                let result = AskResult {
                    ask_id: appended.event.id.clone(),
                    receipt_id,
                    effective_mode: evaluation.effective,
                    waiting_on,
                    should_wait,
                    runnable_nodes: runnable,
                    policy: evaluation.clone(),
                    replayed: false,
                };
                serde_json::to_value(result).map_err(|error| {
                    AgendarError::new(
                        ErrorCode::Io,
                        format!("Cannot serialize the ask result: {error}."),
                    )
                    .with_detail("result_serialize")
                })
            },
        )?;
        serde_json::from_value(value).map_err(|error| {
            AgendarError::new(
                ErrorCode::Io,
                format!("Cannot decode the stored ask result: {error}."),
            )
            .with_detail("result_decode")
        })
    }

    pub fn inbox(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: Option<&NodePath>,
        cached: bool,
    ) -> Result<(Vec<InboxPacket>, Vec<RuleRecord>, u64)> {
        self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        let state = queried_project(&fresh, project)?;
        let packets = crate::index::query::inbox_from_state(
            state,
            &fresh.events,
            &fresh.resolution.order_index,
            project,
            session,
            node,
            now,
        );
        let rules = enabled_rules(state, &fresh.resolution.ordered, project)?;
        Ok((packets, rules, fresh.generation))
    }

    pub fn rules(&self, project: &ProjectSlug, cached: bool) -> Result<Vec<RuleRecord>> {
        let fresh = self.refresh(SystemClock.now(), cached)?;
        enabled_rules(
            queried_project(&fresh, project)?,
            &fresh.resolution.ordered,
            project,
        )
    }

    pub fn board(
        &self,
        project: &ProjectSlug,
        session: Option<&SessionId>,
        cached: bool,
        view: &crate::board::BoardView,
    ) -> Result<Value> {
        use crate::board::{BoardView, finished};
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        let state = fresh.state.projects.get(project);
        if let BoardView::Milestone(milestone) = view {
            let milestone = milestone.as_deref();
            let (state, steps) = crate::board::milestone_steps(state, milestone)?;
            let features: Vec<Value> = steps
                .into_iter()
                .map(|feature| {
                    if finished(feature.progress) {
                        crate::board::short_step(feature)
                    } else {
                        board_step(state, session, feature)
                    }
                })
                .collect();
            return Ok(serde_json::json!({
                "project": board_project(state),
                "milestone": milestone,
                "features": features,
                "pages": crate::board::pages(state),
            }));
        }
        let all = *view == BoardView::All;
        let Some(state) = state else {
            let mut empty = serde_json::json!({
                "project": {"slug": project, "declared": false, "has_icon": false},
                "features": [],
                "yours": [],
                "others": [],
                "runnable": [],
                "nudges": [],
                "reconcile": [],
            });
            if let (false, Some(object)) = (all, empty.as_object_mut()) {
                object.insert("pages".into(), json!([]));
            }
            return Ok(empty);
        };
        let features: Vec<Value> = state
            .features
            .values()
            .filter(|feature| all || !finished(feature.progress))
            .map(|feature| board_step(state, session, feature))
            .collect();
        let yours: Vec<&NodePath> = state
            .features
            .values()
            .filter(|feature| session.is_some() && feature.session.as_ref() == session)
            .map(|feature| &feature.node)
            .collect();
        let others: Vec<Value> = state
            .sessions
            .values()
            .filter(|other| {
                Some(&other.id) != session && other.liveness == crate::model::state::Liveness::Live
            })
            .map(|other| {
                with_links(
                    serde_json::json!({
                        "session": other.id,
                        "harness": other.harness,
                        "current_node": other.current_node,
                    }),
                    other,
                )
            })
            .collect();
        let mut runnable = session
            .map(|id| crate::reduce::attention::runnable_nodes(id, state))
            .unwrap_or_default();
        let applying = session
            .map(|id| crate::reduce::attention::runnable_applying(id, state))
            .unwrap_or_default();
        runnable.extend(applying.iter().map(|(node, _)| node.clone()));
        runnable.sort();
        let applies: serde_json::Map<String, Value> = applying
            .into_iter()
            .map(|(node, answers)| (node.as_str().to_owned(), json!(answers)))
            .collect();
        let free: Vec<Value> = state
            .features
            .values()
            .filter(|feature| {
                session.is_some_and(|id| crate::reduce::attention::free_for(id, feature))
            })
            .map(|feature| {
                free_step(
                    &fresh.resolution.ordered,
                    feature,
                    now,
                    runnable.contains(&feature.node),
                    applies.get(feature.node.as_str()),
                )
            })
            .collect();
        let untouched_planned = state
            .features
            .values()
            .filter(|feature| feature.progress == Progress::Planned && feature.untouched)
            .count();
        let mut reconcile: Vec<(bool, Value)> = state
            .features
            .values()
            .filter(|feature| matches!(feature.progress, Progress::Planned | Progress::Doing))
            .filter_map(|feature| {
                let holder = match feature.session.as_ref() {
                    None => "nobody",
                    Some(id) if Some(id) == session => "you",
                    Some(_) if runnable.contains(&feature.node) => {
                        if feature.handoff_pending {
                            "handed_off"
                        } else if session
                            .is_some_and(|id| attention::granted_to(id, feature).is_some())
                        {
                            "granted"
                        } else {
                            "free"
                        }
                    }
                    Some(_) => return None,
                };
                let step = if all {
                    serde_json::json!({
                        "node": feature.node,
                        "title": feature.title,
                        "progress": feature.progress,
                        "gate": feature.gate,
                        "owner": holder,
                    })
                } else {
                    serde_json::json!({"node": feature.node, "owner": holder})
                };
                Some((feature.progress == Progress::Doing, step))
            })
            .collect();
        reconcile.sort_by_key(|(doing, _)| !doing);
        let reconcile: Vec<Value> = reconcile.into_iter().map(|(_, step)| step).collect();
        let nudges = session
            .map(|id| crate::reduce::nudges::for_session(state, id))
            .unwrap_or_default();
        let mut board = serde_json::json!({
            "project": board_project(state),
            "you": session.and_then(|id| state.sessions.get(id)).map(|me| with_links(
                serde_json::json!({
                    "session": me.id,
                    "current_node": me.current_node,
                }),
                me,
            )),
            "features": features,
            "yours": yours,
            "others": others,
            "runnable": runnable,
            "nudges": nudges,
            "reconcile": reconcile,
        });
        if let (false, Some(object)) = (free.is_empty(), board.as_object_mut()) {
            object.insert("free".into(), Value::from(free));
        }
        if let (true, Some(object)) = (untouched_planned > 0, board.as_object_mut()) {
            object.insert("untouched_planned".into(), Value::from(untouched_planned));
        }
        if let (false, Some(object)) = (applies.is_empty(), board.as_object_mut()) {
            object.insert("applies".into(), Value::Object(applies));
        }
        if let (false, Some(object)) = (all, board.as_object_mut()) {
            object.insert("pages".into(), Value::from(crate::board::pages(state)));
            object.insert("hint".into(), Value::from(crate::board::HINT));
        }
        if let Some(session) = session
            && !state.resources.is_empty()
        {
            self.require_session(session, project)?;
            let rows = resources::assigned(state, session);
            if !rows.is_empty() {
                board["resources"] = json!(rows);
            }
        }
        Ok(board)
    }

    pub fn free_steps_summary(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<(Vec<FreeStepSummary>, usize)> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        Ok(Self::free_steps_from(&fresh, project, session))
    }

    pub fn free_steps_from(
        fresh: &Fresh,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> (Vec<FreeStepSummary>, usize) {
        let now = fresh.now;
        let Some(state) = fresh.state.projects.get(project) else {
            return (Vec::new(), 0);
        };
        let mut runnable = crate::reduce::attention::runnable_nodes(session, state);
        let applying: BTreeMap<NodePath, Vec<EventId>> =
            crate::reduce::attention::runnable_applying(session, state)
                .into_iter()
                .collect();
        runnable.extend(applying.keys().cloned());
        let mut items = Vec::new();
        let mut untouched = 0usize;
        for feature in state.features.values() {
            if feature.progress == Progress::Planned && feature.untouched {
                untouched += 1;
                continue;
            }
            if !crate::reduce::attention::free_for(session, feature) {
                continue;
            }
            let Some(attempt) = feature.attempt.clone() else {
                continue;
            };
            let abandoned_for = feature
                .claim
                .as_ref()
                .map(|claim| {
                    let secs = u64::try_from((now.millis() - claim.since.millis()).max(0) / 1000)
                        .unwrap_or(0);
                    crate::reduce::nudges::short_duration(secs)
                })
                .unwrap_or_else(|| "0s".to_owned());
            items.push(FreeStepSummary {
                node: feature.node.clone(),
                title: feature.title.clone(),
                attempt,
                abandoned_for,
                runnable: runnable.contains(&feature.node),
                applies: applying.get(&feature.node).cloned().unwrap_or_default(),
                note: last_free_note(&fresh.resolution.ordered, feature),
            });
        }
        (items, untouched)
    }

    pub fn plan_nudges(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<(Vec<crate::reduce::nudges::Nudge>, Option<EventId>)> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        Ok(Self::plan_nudges_from(
            &fresh,
            &self.runtime()?,
            project,
            session,
        ))
    }

    fn plan_nudges_from(
        fresh: &Fresh,
        runtime: &RuntimeState,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> (Vec<crate::reduce::nudges::Nudge>, Option<EventId>) {
        let Some(local) = runtime.sessions.get(session) else {
            return (Vec::new(), None);
        };
        let nudges = crate::reduce::nudges::plan_changes(
            &fresh.resolution.ordered,
            project,
            local.agenda_seen.as_ref(),
            local.registered_at,
        );
        let newest = nudges.last().and_then(|nudge| nudge.event.clone());
        (nudges, newest)
    }

    pub fn mark_plan_seen(&self, session: &SessionId, event: &EventId) -> Result<()> {
        runtime_store::update(
            &self.local,
            &self.vault,
            None,
            Scope::Registration(session),
            |runtime| {
                if let Some(local) = runtime.sessions.get_mut(session) {
                    local.agenda_seen = Some(event.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn fresh_reminders(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Result<(
        Vec<crate::reduce::nudges::Nudge>,
        Option<EventId>,
        Vec<String>,
    )> {
        let fresh = self.refresh(SystemClock.now(), false)?;
        self.reminders_from(&fresh, project, session)
    }

    pub fn reminders_from(
        &self,
        fresh: &Fresh,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Result<(
        Vec<crate::reduce::nudges::Nudge>,
        Option<EventId>,
        Vec<String>,
    )> {
        let runtime = runtime_store::read(&self.local, &self.vault, Scope::Registration(session))?;
        let (mut reminders, plan_cursor) =
            Self::plan_nudges_from(fresh, &runtime, project, session);
        let seen = runtime
            .sessions
            .get(session)
            .map(|local| local.reminded.clone())
            .unwrap_or_default();
        let mut keys = Vec::new();
        for nudge in Self::nudges_from(fresh, project, session) {
            let key = reminder_key(&nudge);
            if !seen.contains(&key) {
                keys.push(key);
                reminders.push(nudge);
            }
        }
        Ok((reminders, plan_cursor, keys))
    }

    pub fn stale_steps(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Result<Vec<(NodePath, String, String)>> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let Some(state) = fresh.state.projects.get(project) else {
            return Ok(Vec::new());
        };
        Ok(state
            .features
            .values()
            .filter(|feature| {
                feature.progress == crate::model::Progress::Doing
                    && feature.session.as_ref() == Some(session)
                    && !feature.paused
            })
            .filter_map(|feature| {
                let claim = feature.claim.as_ref()?;
                if claim.waiting_on.is_some()
                    || claim.waiting_on_handoff.is_some()
                    || feature.eta.as_ref().is_some_and(|eta| eta.paused)
                {
                    return None;
                }
                let bound = feature.eta.as_ref().map(|eta| {
                    eta.likely_finish
                        .as_ref()
                        .map_or(eta.agent_finish.latest, |range| range.latest)
                });
                let late = bound
                    .map(|bound| (now.millis() - bound.millis()).max(0) / 1000)
                    .unwrap_or(0);
                let free = claim.state == crate::model::state::Lease::Free;
                let key = format!(
                    "stop:step:{}:{}:{}:{}",
                    feature.node,
                    feature.attempt.as_ref().map_or("", |id| id.as_str()),
                    if free { "free" } else { "late" },
                    bound.map_or(0, |bound| bound.millis()),
                );
                let why = if free {
                    format!("{} was freed: no word from you", feature.node)
                } else if late > 0 {
                    format!(
                        "{} is {} past its estimate",
                        feature.node,
                        crate::reduce::nudges::short_duration(u64::try_from(late).unwrap_or(0))
                    )
                } else {
                    return None;
                };
                Some((feature.node.clone(), why, key))
            })
            .collect())
    }

    pub fn mark_reminded(
        &self,
        session: &SessionId,
        keys: &[String],
        plan_cursor: Option<&EventId>,
    ) -> Result<()> {
        if keys.is_empty() && plan_cursor.is_none() {
            return Ok(());
        }
        runtime_store::update(
            &self.local,
            &self.vault,
            None,
            Scope::Registration(session),
            |runtime| {
                if let Some(local) = runtime.sessions.get_mut(session) {
                    for key in keys {
                        if !local.reminded.contains(key) {
                            local.reminded.push(key.clone());
                        }
                    }
                    let excess = local
                        .reminded
                        .len()
                        .saturating_sub(crate::runtime::sessions::MAX_REMINDED);
                    local.reminded.drain(..excess);
                    if let Some(event) = plan_cursor {
                        local.agenda_seen = Some(event.clone());
                    }
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn nudges(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<Vec<crate::reduce::nudges::Nudge>> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        Ok(Self::nudges_from(&fresh, project, session))
    }

    fn nudges_from(
        fresh: &Fresh,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Vec<crate::reduce::nudges::Nudge> {
        fresh
            .state
            .projects
            .get(project)
            .map(|state| crate::reduce::nudges::for_session(state, session))
            .unwrap_or_default()
    }

    pub fn owed(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<crate::owed::Owed> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        self.owed_from(&fresh, project, session)
    }

    pub fn owed_from(
        &self,
        fresh: &Fresh,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Result<crate::owed::Owed> {
        let now = fresh.now;
        let Some(state) = fresh.state.projects.get(project) else {
            return Ok(crate::owed::Owed::default());
        };
        let shown = crate::runtime::shown::shown(&self.local, self.vault.id(), project);
        let mut owed = crate::owed::owed(state, &fresh.resolution.ordered, session, now, &shown);
        owed.candidates.retain(|candidate| {
            state
                .features
                .get(&candidate.node)
                .is_none_or(|feature| feature.gate != Gate::AwaitingUpstream)
        });
        let listed: BTreeSet<EventId> = owed
            .questions
            .iter()
            .map(|question| question.ask.clone())
            .collect();
        for event in &fresh.resolution.ordered {
            let EventPayload::DecisionAsk(body) = &event.payload else {
                continue;
            };
            if &event.project != project || &body.agent.session != session {
                continue;
            }
            if listed.contains(&event.id) {
                continue;
            }
            let Some(decision) = state.decisions.get(&event.id) else {
                continue;
            };
            if decision.lifecycle != DecisionLifecycle::Open || decision.mode != Mode::Ask {
                continue;
            }
            let Some(feature) = state.features.get(&decision.node) else {
                continue;
            };
            if !feature.progress.is_terminal() {
                continue;
            }
            let ask = &event.id;
            let node = &decision.node;
            owed.questions.push(crate::owed::Moot {
                ask: ask.clone(),
                node: node.clone(),
                say: format!(
                    "your question {ask} on {node} is still open though the step is {}: wait {ask} for the answer, or withdraw {ask} --reason <why>",
                    feature.progress.as_str()
                ),
            });
        }
        Ok(owed)
    }

    pub fn debt_line(&self, project: &ProjectSlug, session: &SessionId) -> Option<String> {
        self.owed(project, session, false).ok()?.line()
    }

    pub fn settle(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        cached: bool,
    ) -> Result<(Value, Vec<NodePath>)> {
        self.require_session(session, project)?;
        let owed = self.owed(project, session, cached)?;
        let mut data = serde_json::Map::new();
        data.insert("open".into(), Value::from(owed.summary()));
        if !owed.yours.is_empty() {
            data.insert("yours".into(), json!(owed.yours));
        }
        if !owed.watching.is_empty() {
            data.insert("watching".into(), json!(owed.watching));
        }
        if owed.in_review > 0 {
            data.insert(
                "in_review".into(),
                json!({"n": owed.in_review, "say": "nothing to do: the owner holds it"}),
            );
        }
        if !owed.take.is_empty() {
            let shown: Vec<_> = owed.take.iter().take(crate::owed::TAKE_LINES).collect();
            data.insert("take".into(), json!(shown));
            if owed.take.len() > shown.len() {
                data.insert(
                    "take_more".into(),
                    Value::from(owed.take.len() - shown.len()),
                );
            }
        }
        if !owed.questions.is_empty() {
            data.insert("questions".into(), json!(owed.questions));
        }
        if !owed.dropped.is_empty() {
            data.insert("dropped_by_owner".into(), json!(owed.dropped));
        }
        data.insert("planned".into(), Value::from(owed.planned));
        let candidates: Vec<_> = owed
            .candidates
            .iter()
            .take(crate::owed::CANDIDATES)
            .collect();
        if !candidates.is_empty() {
            data.insert("candidates".into(), json!(candidates));
        }
        let shown = candidates
            .iter()
            .map(|candidate| candidate.node.clone())
            .collect();
        Ok((Value::Object(data), shown))
    }

    pub fn mark_settle_shown(&self, project: &ProjectSlug, nodes: &[NodePath]) -> Result<()> {
        crate::runtime::shown::mark_shown(
            &self.local,
            &self.vault,
            project,
            nodes,
            SystemClock.now(),
            crate::owed::SHOWN_FOR_S,
        )
    }

    pub fn status(&self, cached: bool) -> Result<Value> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, cached)?;
        match query(&fresh.index, Query::Health, now)? {
            QueryResult::Health {
                files,
                pending,
                invalid,
                generation,
                event_set_digest,
                diagnostics,
            } => Ok(json!({
                "files": files,
                "diagnostics": diagnostics,
                "pending": pending,
                "invalid": invalid,
                "generation": generation,
                "event_set_digest": event_set_digest,
            })),
            _ => Ok(Value::Null),
        }
    }

    pub fn storage_usage(
        &self,
        fresh: &Fresh,
        project: Option<&ProjectSlug>,
    ) -> Result<crate::reduce::usage::StorageUsage> {
        if let Some(project) = project {
            self.project(fresh, project)?;
        }
        let files = crate::vault::listing::list_files(&self.vault)?;
        Ok(crate::reduce::usage::storage_usage(
            &fresh.events,
            &fresh.state,
            &files,
            fresh.now,
            project,
        ))
    }

    pub fn rebuild_index(&self) -> Result<Value> {
        let now = SystemClock.now();
        let index = rebuild(&self.vault, &self.local, now)?;
        let events: i64 = index
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM raw_events WHERE status = 'valid'",
                [],
                |row| row.get(0),
            )
            .map_err(crate::index::index_error)?;
        let pending: i64 = index
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM raw_events WHERE status = 'pending'",
                [],
                |row| row.get(0),
            )
            .map_err(crate::index::index_error)?;
        let diagnostics: i64 = index
            .connection()
            .query_row("SELECT COUNT(*) FROM diagnostics", [], |row| row.get(0))
            .map_err(crate::index::index_error)?;
        let generation = crate::index::meta(index.connection(), "generation")?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        Ok(json!({
            "events": events,
            "pending": pending,
            "diagnostics": diagnostics,
            "generation": generation,
        }))
    }

    pub fn export_state(&self, as_of: UtcTime) -> Result<State> {
        Ok(self.refresh(as_of, false)?.state)
    }

    pub fn mark_delivered(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        packets: &[InboxPacket],
        outcome: DeliveredOutcome,
    ) -> Result<Vec<EventId>> {
        self.mark_delivered_with(project, session, packets, outcome, None)
    }

    pub fn mark_delivered_via(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        packets: &[InboxPacket],
        outcome: DeliveredOutcome,
        via: &str,
    ) -> Result<Vec<EventId>> {
        self.record_delivered(project, session, packets, outcome, None, Some(via))
    }

    pub fn mark_delivered_with(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        packets: &[InboxPacket],
        outcome: DeliveredOutcome,
        queued: Option<&crate::adapters::QueuedOutcome>,
    ) -> Result<Vec<EventId>> {
        self.record_delivered(project, session, packets, outcome, queued, None)
    }

    fn record_delivered(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        packets: &[InboxPacket],
        outcome: DeliveredOutcome,
        queued: Option<&crate::adapters::QueuedOutcome>,
        via: Option<&str>,
    ) -> Result<Vec<EventId>> {
        let registration = self.delivery_session(session, project)?;
        let now = SystemClock.now();
        let reviewed = if packets
            .iter()
            .any(|packet| packet.kind == PacketKind::Review)
        {
            let fresh = self.refresh(now, true)?;
            self.project(&fresh, project)?
                .deliveries
                .values()
                .filter_map(|delivery| Some((delivery.review_event.clone()?, delivery.id.clone())))
                .collect::<BTreeMap<EventId, EventId>>()
        } else {
            BTreeMap::new()
        };
        let mut records: Vec<(String, VaultDraft, EventId)> = Vec::new();
        for packet in packets {
            let refs = match packet.kind {
                PacketKind::Answer | PacketKind::Pivot => {
                    let (Some(ask), Some(answer)) = (packet.ask.clone(), packet.answer.clone())
                    else {
                        continue;
                    };
                    Refs {
                        node: Some(packet.node.clone()),
                        ask: Some(ask),
                        answer: Some(answer),
                        ..Refs::default()
                    }
                }
                PacketKind::Review => {
                    let Some(delivery) = reviewed.get(&packet.source) else {
                        continue;
                    };
                    Refs {
                        node: Some(packet.node.clone()),
                        delivery: Some(delivery.clone()),
                        causes: vec![packet.source.clone()],
                        ..Refs::default()
                    }
                }
                PacketKind::TimeoutDue => continue,
            };
            let key = format!("{}:{}", packet.id.as_str(), session.as_str());
            if records.iter().any(|(recorded, _, _)| recorded == &key) {
                continue;
            }
            let reserved = runtime_store::update(
                &self.local,
                &self.vault,
                None,
                Scope::Attempt(&key),
                |runtime| {
                    if let Some(attempt) = runtime.delivery_attempts.get(&key)
                        && attempt.event.is_some()
                    {
                        return Ok(None);
                    }
                    if let Some(attempt) = runtime.delivery_attempts.get(&key)
                        && attempt.reserved.is_some()
                    {
                        return Ok(attempt.reserved.clone());
                    }
                    let reserved = new_event_id()?;
                    runtime.delivery_attempts.insert(
                        key.clone(),
                        DeliveryAttempt {
                            packet: packet.id.clone(),
                            session: session.clone(),
                            outcome: outcome_str(outcome).to_owned(),
                            delivered_at: now,
                            event: None,
                            reserved: Some(reserved.clone()),
                            queued: queued.cloned(),
                            via: via.map(str::to_owned),
                        },
                    );
                    Ok(Some(reserved))
                },
            )?;
            let Some(reserved) = reserved.0 else {
                continue;
            };
            let draft = VaultDraft {
                refs,
                payload: EventPayload::Delivered(Delivered {
                    session: session.clone(),
                    packet_id: packet.id.clone(),
                    transport: registration.harness,
                    outcome,
                }),
            };
            records.push((key, draft, reserved));
        }
        let mut drafts = records
            .iter()
            .map(|(_, draft, reserved)| (draft.clone(), Some(reserved.clone())));
        let Some((first, reserved)) = drafts.next() else {
            return Ok(Vec::new());
        };
        let rest: Vec<_> = drafts.collect();
        let appended = self.append_batch(&self.steward_key(project), first, reserved, &|_| {
            rest.clone()
        })?;
        let mut events = Vec::new();
        for ((key, _, _), appended) in records.iter().zip(appended) {
            runtime_store::update(
                &self.local,
                &self.vault,
                None,
                Scope::Attempt(key),
                |runtime| {
                    if let Some(attempt) = runtime.delivery_attempts.get_mut(key) {
                        attempt.event = Some(appended.event.id.clone());
                        attempt.outcome = outcome_str(outcome).to_owned();
                    }
                    Ok(())
                },
            )?;
            events.push(appended.event.id);
        }
        Ok(events)
    }

    pub fn decision_packet(
        &self,
        fresh: &Fresh,
        project: &ProjectSlug,
        ask_id: &EventId,
    ) -> Result<Option<InboxPacket>> {
        let state = self.project(fresh, project)?;
        let Some(decision) = state.decisions.get(ask_id) else {
            return Err(AgendarError::new(
                ErrorCode::NotFound,
                format!("Decision {} was not found.", ask_id.as_str()),
            )
            .with_detail("decision_not_found")
            .with_hint("Check the ask ID and that its event is visible."));
        };
        if decision.lifecycle == DecisionLifecycle::Withdrawn || decision.superseded_by.is_some() {
            return Err(AgendarError::new(
                ErrorCode::Withdrawn,
                "Decision was withdrawn or superseded.",
            )
            .with_detail("decision_withdrawn")
            .with_hint("Read inbox before acting."));
        }
        let Some(effective) = &decision.effective_receipt else {
            return Ok(None);
        };
        let Some(receipt) = state.receipts.get(effective) else {
            return Ok(None);
        };
        let redo = crate::reduce::assumptions::pivot_redo(state, &decision.id);
        let kind = if decision.pending_pivot
            || (crate::reduce::assumptions::is_override(state, &decision.id, &state.receipts)
                && !redo.is_empty())
        {
            PacketKind::Pivot
        } else {
            PacketKind::Answer
        };
        Ok(Some(InboxPacket {
            id: InboxPacket::compute_id(kind, project, &decision.node, effective, &redo),
            project: project.clone(),
            node: decision.node.clone(),
            kind,
            ask: Some(decision.id.clone()),
            answer: Some(effective.clone()),
            receipt: Some(receipt.clone()),
            review: None,
            delivery: None,
            source: effective.clone(),
            redo,
            created_at: receipt.created_at,
        }))
    }

    pub fn wait_for_answer(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        ask_id: &EventId,
        options: &WaitOptions,
        observer: &mut dyn WaitObserver,
    ) -> Result<InboxPacket> {
        self.wait_for(
            project,
            session,
            &WaitTarget::Answer(ask_id.clone()),
            options,
            observer,
        )
    }

    pub fn wait_for_verdict(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        delivery: &EventId,
        options: &WaitOptions,
        observer: &mut dyn WaitObserver,
    ) -> Result<InboxPacket> {
        self.wait_for(
            project,
            session,
            &WaitTarget::Verdict(delivery.clone()),
            options,
            observer,
        )
    }

    pub fn wait_for(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        target: &WaitTarget,
        options: &WaitOptions,
        observer: &mut dyn WaitObserver,
    ) -> Result<InboxPacket> {
        let result = self.wait_target(project, session, target, options, observer);
        match (result, target) {
            (Err(error), WaitTarget::Verdict(_)) if error.code() == ErrorCode::Timeout => {
                Err(AgendarError::new(
                    ErrorCode::Timeout,
                    "No verdict on the delivery before the wait timeout.",
                )
                .with_detail("wait_timeout")
                .with_hint("Call wait again; the delivery is still in review.")
                .with_retryable(true))
            }
            (result, _) => result,
        }
    }

    fn wait_target(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        target: &WaitTarget,
        options: &WaitOptions,
        observer: &mut dyn WaitObserver,
    ) -> Result<InboxPacket> {
        self.require_session(session, project)?;
        if let WaitTarget::Verdict(delivery) = target {
            let mut fresh = self.refresh(SystemClock.now(), true)?;
            let known = self.project(&fresh, project).is_ok_and(|state| {
                crate::verdict::review_packet(state, &fresh.resolution.ordered, project, delivery)
                    .is_ok()
            });
            if !known {
                fresh = self.refresh(SystemClock.now(), false)?;
            }
            let state = self.project(&fresh, project)?;
            crate::verdict::review_packet(state, &fresh.resolution.ordered, project, delivery)?;
            if !crate::verdict::made_by(&fresh.resolution.ordered, delivery, session)
                && !crate::verdict::owns_step(state, delivery, session)
            {
                return Err(AgendarError::new(
                    ErrorCode::Context,
                    "This session did not make that delivery.",
                )
                .with_detail("delivery_not_yours")
                .with_hint("Wait for a delivery your own session made."));
            }
        }
        let ask_id = match target {
            WaitTarget::Answer(ask) => Some(ask),
            WaitTarget::Verdict(_) => None,
        };
        if options
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(wait_timeout());
        }
        let watch = VaultWatch::start(&self.vault).ok();
        observer.observed(WaitEvent::Subscribed);
        let relative_deadline = options.timeout.map(|timeout| Instant::now() + timeout);
        let deadline = match (relative_deadline, options.deadline) {
            (Some(relative), Some(absolute)) => Some(relative.min(absolute)),
            (relative, absolute) => relative.or(absolute),
        };
        while let Some(ask_id) = ask_id {
            match self.extend_lease_until(session, ask_id, deadline) {
                Ok(()) => break,
                Err(error)
                    if error.code() == ErrorCode::Busy
                        && deadline.is_some_and(|deadline| Instant::now() >= deadline) =>
                {
                    observer.observed(WaitEvent::TimedOut);
                    return Err(wait_timeout());
                }
                Err(error) if error.code() == ErrorCode::Busy && options.deadline.is_none() => {
                    if options
                        .cancel
                        .as_ref()
                        .is_some_and(|flag| flag.load(Ordering::SeqCst))
                    {
                        observer.observed(WaitEvent::Cancelled);
                        return Err(cancelled_error());
                    }
                    std::thread::sleep(BUSY_RETRY);
                }
                Err(error) => return Err(error),
            }
        }
        let result = self.wait_loop(project, session, target, options, deadline, watch, observer);
        if let Some(ask_id) = ask_id
            && options
                .deadline
                .is_none_or(|deadline| Instant::now() < deadline)
        {
            let _ = self.release_lease_until(ask_id, options.deadline);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn wait_loop(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        target: &WaitTarget,
        options: &WaitOptions,
        deadline: Option<Instant>,
        mut watch: Option<VaultWatch>,
        observer: &mut dyn WaitObserver,
    ) -> Result<InboxPacket> {
        let mut reconcile_due = Instant::now() + options.reconcile;
        let mut lease_due = Instant::now() + options.lease_renew;
        let ride_busy = options.deadline.is_none();
        let initial = self.query_wait(
            project,
            target,
            WaitEvent::QueryInitial,
            observer,
            deadline,
            ride_busy,
        )?;
        match initial {
            Looked::Found(packet) => {
                observer.observed(WaitEvent::AnswerFound);
                return Ok(*packet);
            }
            Looked::Busy => reconcile_due = Instant::now() + BUSY_RETRY,
            Looked::NotYet => {}
        }
        loop {
            if options
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::SeqCst))
            {
                observer.observed(WaitEvent::Cancelled);
                return Err(cancelled_error());
            }
            let now = Instant::now();
            if deadline.is_some_and(|deadline| now >= deadline) {
                let final_check = self.query_wait(
                    project,
                    target,
                    WaitEvent::QueryDeadline,
                    observer,
                    deadline,
                    ride_busy,
                )?;
                if let Looked::Found(packet) = final_check {
                    observer.observed(WaitEvent::AnswerFound);
                    return Ok(*packet);
                }
                observer.observed(WaitEvent::TimedOut);
                return Err(wait_timeout());
            }
            let mut until = deadline
                .unwrap_or(now + options.reconcile)
                .min(reconcile_due)
                .min(lease_due);
            if until <= now {
                until = now + Duration::from_millis(1);
            }
            let bounded = until
                .saturating_duration_since(now)
                .min(Duration::from_millis(250));
            let outcome = match &watch {
                Some(watch) => watch.wait(bounded),
                None => {
                    std::thread::sleep(bounded);
                    WaitOutcome::TimedOut
                }
            };
            if options
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::SeqCst))
            {
                observer.observed(WaitEvent::Cancelled);
                return Err(cancelled_error());
            }
            match outcome {
                WaitOutcome::Changed => {
                    match self.query_wait(
                        project,
                        target,
                        WaitEvent::QueryInvalidation,
                        observer,
                        deadline,
                        ride_busy,
                    )? {
                        Looked::Found(packet) => {
                            observer.observed(WaitEvent::AnswerFound);
                            return Ok(*packet);
                        }
                        Looked::Busy => reconcile_due = Instant::now() + BUSY_RETRY,
                        Looked::NotYet => {}
                    }
                }
                WaitOutcome::TimedOut => {}
                WaitOutcome::Closed => {
                    watch = None;
                }
            }
            let after = Instant::now();
            if after >= reconcile_due {
                let looked = self.query_wait(
                    project,
                    target,
                    WaitEvent::QueryReconciliation,
                    observer,
                    deadline,
                    ride_busy,
                )?;
                reconcile_due = after + options.reconcile;
                match looked {
                    Looked::Found(packet) => {
                        observer.observed(WaitEvent::AnswerFound);
                        return Ok(*packet);
                    }
                    Looked::Busy => reconcile_due = Instant::now() + BUSY_RETRY,
                    Looked::NotYet => {}
                }
            }
            if after >= lease_due
                && let WaitTarget::Answer(ask_id) = target
            {
                match self.extend_lease_until(session, ask_id, deadline) {
                    Ok(()) => {
                        lease_due = after + options.lease_renew;
                        observer.observed(WaitEvent::LeaseRenewed);
                    }
                    Err(error) if error.code() == ErrorCode::Busy && ride_busy => {
                        lease_due = Instant::now() + Duration::from_secs(1);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }

    fn query_wait(
        &self,
        project: &ProjectSlug,
        target: &WaitTarget,
        reason: WaitEvent,
        observer: &mut dyn WaitObserver,
        deadline: Option<Instant>,
        ride_busy: bool,
    ) -> Result<Looked> {
        observer.observed(reason);
        let now = SystemClock.now();
        let fresh = match self.refresh_until(now, false, deadline) {
            Ok(fresh) => fresh,
            Err(error) if ride_busy && error.code() == ErrorCode::Busy => {
                return Ok(Looked::Busy);
            }
            Err(error) => return Err(error),
        };
        let looked = match target {
            WaitTarget::Answer(ask_id) => self.decision_packet(&fresh, project, ask_id),
            WaitTarget::Verdict(delivery) => crate::verdict::review_packet(
                self.project(&fresh, project)?,
                &fresh.resolution.ordered,
                project,
                delivery,
            ),
        };
        match looked {
            Ok(Some(packet)) => Ok(Looked::Found(Box::new(packet))),
            Ok(None) => Ok(Looked::NotYet),
            Err(error) if error.code() == ErrorCode::Withdrawn => {
                observer.observed(WaitEvent::Withdrawn);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    fn extend_lease_until(
        &self,
        session: &SessionId,
        ask_id: &EventId,
        deadline: Option<Instant>,
    ) -> Result<()> {
        let now = SystemClock.now();
        update_runtime_until(&self.local, &self.vault, deadline, |runtime| {
            runtime.wait_leases.insert(
                ask_id.as_str().to_owned(),
                WaitLease {
                    session: session.clone(),
                    ask: ask_id.clone(),
                    updated_at: now,
                    ttl_s: crate::runtime::sessions::WAIT_LEASE_TTL_S,
                },
            );
            Ok(())
        })?;
        Ok(())
    }

    fn release_lease_until(&self, ask_id: &EventId, deadline: Option<Instant>) -> Result<()> {
        update_runtime_until(&self.local, &self.vault, deadline, |runtime| {
            runtime.wait_leases.remove(ask_id.as_str());
            Ok(())
        })?;
        Ok(())
    }

    pub fn ack(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        answer_id: &EventId,
        restarted: Vec<NodePath>,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let decision = state
            .decisions
            .values()
            .find(|decision| decision.answer_history.contains(answer_id))
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Answer {} was not found.", answer_id.as_str()),
                )
                .with_detail("answer_not_found")
                .with_hint("Read inbox and acknowledge the current answer id.")
            })?;
        if decision.lifecycle == DecisionLifecycle::Withdrawn || decision.superseded_by.is_some() {
            return Err(AgendarError::new(
                ErrorCode::Withdrawn,
                "Decision was withdrawn or superseded.",
            )
            .with_detail("decision_withdrawn")
            .with_hint("Read inbox before acting."));
        }
        if decision.effective_receipt.as_ref() != Some(answer_id) {
            return Err(
                AgendarError::new(ErrorCode::StaleAnswer, "Answer is no longer current.")
                    .with_detail("stale_answer")
                    .with_hint("Read inbox before acting."),
            );
        }
        let receipt = state.receipts.get(answer_id).ok_or_else(|| {
            AgendarError::new(ErrorCode::NotFound, "Answer receipt was not found.")
                .with_detail("receipt_not_found")
        })?;
        if receipt.source == crate::model::ReceiptSource::Assumed {
            return Err(AgendarError::validation_at(
                "/answer",
                "assumption_not_ackable",
                "An assumed receipt is applied without an ack; wait for the human answer.",
            ));
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(decision.node.clone()),
                ask: Some(decision.id.clone()),
                answer: Some(answer_id.clone()),
                ..Refs::default()
            },
            payload: EventPayload::DecisionAck(DecisionAck {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                applied_option: receipt.chose.id.clone(),
                restarted: restarted.clone(),
            }),
        };
        let input = json!({"answer": answer_id, "restarted": restarted});
        self.run_operation(
            "ack",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                let after = self.refresh(SystemClock.now(), false)?;
                let lifecycle = after
                    .state
                    .projects
                    .get(project)
                    .and_then(|state| state.decisions.get(&decision.id))
                    .map(|state| state.lifecycle.as_str())
                    .unwrap_or("acked");
                Ok(json!({
                    "event_id": appended.event.id,
                    "ask_id": decision.id,
                    "answer_id": answer_id,
                    "lifecycle": lifecycle,
                }))
            },
        )
    }

    pub fn answer_decision(
        &self,
        project: &ProjectSlug,
        ask_id: &EventId,
        option: &crate::model::OptionId,
        done_when: Option<Vec<crate::model::Criterion>>,
        expected_eta: Option<crate::model::EtaRange>,
        note: Option<String>,
    ) -> Result<EventId> {
        self.answer_decision_with(project, ask_id, option, done_when, expected_eta, note, None)
            .map(|event| event.id)
    }

    pub fn answer_decision_event(
        &self,
        project: &ProjectSlug,
        ask_id: &EventId,
        option: &crate::model::OptionId,
        done_when: Option<Vec<crate::model::Criterion>>,
        expected_eta: Option<crate::model::EtaRange>,
        own_answer: Option<String>,
    ) -> Result<crate::model::Event> {
        match own_answer {
            Some(text) => {
                let own = crate::model::OptionId::parse(crate::model::cards::OWN_OPTION)?;
                self.answer_decision_with(
                    project,
                    ask_id,
                    &own,
                    done_when,
                    expected_eta,
                    None,
                    Some(text),
                )
            }
            None => self.answer_decision_with(
                project,
                ask_id,
                option,
                done_when,
                expected_eta,
                None,
                None,
            ),
        }
    }

    pub fn answer_own(
        &self,
        project: &ProjectSlug,
        ask_id: &EventId,
        text: String,
        done_when: Option<Vec<crate::model::Criterion>>,
        expected_eta: Option<crate::model::EtaRange>,
    ) -> Result<EventId> {
        let own = crate::model::OptionId::parse(crate::model::cards::OWN_OPTION)?;
        self.answer_decision_with(
            project,
            ask_id,
            &own,
            done_when,
            expected_eta,
            None,
            Some(text),
        )
        .map(|event| event.id)
    }

    #[allow(clippy::too_many_arguments)]
    fn answer_decision_with(
        &self,
        project: &ProjectSlug,
        ask_id: &EventId,
        option: &crate::model::OptionId,
        done_when: Option<Vec<crate::model::Criterion>>,
        expected_eta: Option<crate::model::EtaRange>,
        note: Option<String>,
        own_answer: Option<String>,
    ) -> Result<crate::model::Event> {
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let decision = state.decisions.get(ask_id).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Decision {} was not found.", ask_id.as_str()),
            )
            .with_detail("decision_not_found")
        })?;
        if decision.lifecycle == DecisionLifecycle::Withdrawn || decision.superseded_by.is_some() {
            return Err(AgendarError::new(
                ErrorCode::Withdrawn,
                "Decision was withdrawn or superseded.",
            )
            .with_detail("decision_withdrawn"));
        }
        let own_text = own_answer
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let chosen = if option.as_str() == crate::model::cards::OWN_OPTION {
            let text = own_text.ok_or_else(|| {
                AgendarError::validation_at(
                    "/own_answer",
                    "own_answer_missing",
                    "An answer in your own words needs its text.",
                )
            })?;
            decision.card.own_option(text)
        } else {
            decision
                .card
                .options
                .iter()
                .find(|candidate| &candidate.id == option)
                .cloned()
                .ok_or_else(|| {
                    AgendarError::validation_at(
                        "/option",
                        "unknown_option",
                        "The chosen option does not belong to this decision.",
                    )
                })?
        };
        let done_when = done_when.unwrap_or_else(|| decision.card.done_when.clone());
        if done_when.is_empty() || done_when.len() > 3 {
            return Err(AgendarError::validation_at(
                "/done_when",
                "done_when_count",
                "done_when must contain 1..=3 criteria.",
            ));
        }
        let expected_eta = expected_eta.or(chosen.eta);
        let mut causes = Vec::new();
        if let Some(ack) = decision.ack_history.last() {
            causes.push(ack.clone());
        }
        if let Some(receipt) = &decision.effective_receipt {
            causes.push(receipt.clone());
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(decision.node.clone()),
                ask: Some(ask_id.clone()),
                causes,
                ..Refs::default()
            },
            payload: EventPayload::DecisionAnswer(crate::model::DecisionAnswer {
                option: option.clone(),
                done_when,
                expected_eta,
                note,
                own_answer: (option.as_str() == crate::model::cards::OWN_OPTION)
                    .then(|| own_text.map(str::to_owned))
                    .flatten(),
            }),
        };
        Ok(self.append(&self.operator_key(project), draft, None)?.event)
    }

    pub fn withdraw(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        ask_id: &EventId,
        reason: String,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let registration = self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh(now, false)?;
        let state = self.project(&fresh, project)?;
        let decision = state.decisions.get(ask_id).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::NotFound,
                format!("Decision {} was not found.", ask_id.as_str()),
            )
            .with_detail("decision_not_found")
        })?;
        let ask_event = fresh
            .resolution
            .ordered
            .iter()
            .find(|event| &event.id == ask_id)
            .ok_or_else(|| {
                AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Decision {} was not found.", ask_id.as_str()),
                )
                .with_detail("decision_not_found")
            })?;
        let EventPayload::DecisionAsk(body) = &ask_event.payload else {
            return Err(AgendarError::validation_at(
                "/ask",
                "not_an_ask",
                "The event is not a decision ask.",
            ));
        };
        if &body.agent.session != session {
            return Err(AgendarError::validation_at(
                "/ask",
                "withdraw_owner_only",
                "Only the asking agent session may withdraw this decision.",
            ));
        }
        if decision.lifecycle == DecisionLifecycle::Acked {
            return Err(AgendarError::new(
                ErrorCode::Withdrawn,
                "Decision was already acknowledged and cannot be withdrawn.",
            )
            .with_detail("already_acked")
            .with_hint("A later human answer amends an acked decision instead."));
        }
        if decision.lifecycle == DecisionLifecycle::Withdrawn || decision.superseded_by.is_some() {
            return Err(AgendarError::new(
                ErrorCode::Withdrawn,
                "Decision was withdrawn or superseded.",
            )
            .with_detail("decision_withdrawn"));
        }
        let draft = VaultDraft {
            refs: Refs {
                node: Some(decision.node.clone()),
                ask: Some(ask_id.clone()),
                ..Refs::default()
            },
            payload: EventPayload::DecisionWithdrawn(DecisionWithdrawn {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                reason: reason.clone(),
            }),
        };
        let input = json!({"ask": ask_id, "reason": reason});
        self.run_operation(
            "withdraw",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "ask_id": ask_id,
                    "lifecycle": "withdrawn",
                }))
            },
        )
    }

    pub fn check_report_target(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: Option<&NodePath>,
        title: &str,
        summary: &str,
    ) -> Result<LocalSession> {
        let registration = self.require_session(session, project)?;
        crate::model::validate::validate_report_text(title, summary)?;
        if let Some(node) = node {
            let now = SystemClock.now();
            let fresh = self.refresh(now, false)?;
            let state = self.project(&fresh, project)?;
            if !state.features.contains_key(node) {
                return Err(AgendarError::new(
                    ErrorCode::NotFound,
                    format!("Feature {} was not found.", node.as_str()),
                )
                .with_detail("feature_not_found"));
            }
        }
        Ok(registration)
    }

    pub fn publish_report(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        node: Option<&NodePath>,
        draft: ReportDraft,
        request_id: Option<&str>,
    ) -> Result<Value> {
        let ReportDraft {
            title,
            summary,
            report,
            kind,
            domain,
            assets,
        } = draft;
        let registration = self.check_report_target(project, session, node, &title, &summary)?;
        let draft = VaultDraft {
            refs: Refs {
                node: node.cloned(),
                ..Refs::default()
            },
            payload: EventPayload::ReportPublished(crate::model::event::ReportPublished {
                agent: Agent {
                    session: session.clone(),
                    harness: registration.harness,
                },
                title: title.clone(),
                summary: summary.clone(),
                report: report.clone(),
                kind,
                domain,
                assets: assets.clone(),
            }),
        };
        let mut input = json!({"node": node, "title": title, "summary": summary, "report": report});
        if let Some(kind) = kind {
            input["kind"] = json!(kind);
        }
        if let Some(domain) = domain {
            input["domain"] = json!(domain);
        }
        if !assets.is_empty() {
            input["assets"] = json!(assets);
        }
        self.run_operation(
            "report",
            project,
            session,
            WriterId::new(self.host.host.clone(), WriterRole::Agent(session.clone())),
            draft,
            request_id,
            &input,
            |appended| {
                Ok(json!({
                    "event_id": appended.event.id,
                    "report": report,
                }))
            },
        )
    }

    pub fn unseen_packets(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
    ) -> Result<Vec<InboxPacket>> {
        let (packets, _, _) = self.inbox(project, session, None, false)?;
        let runtime = self.runtime()?;
        Ok(packets
            .into_iter()
            .filter(|packet| {
                !runtime.delivery_attempts.contains_key(&format!(
                    "{}:{}",
                    packet.id.as_str(),
                    session.as_str()
                ))
            })
            .collect())
    }

    pub fn loop_status(&self, project: &ProjectSlug, session: &SessionId) -> Result<LoopStatus> {
        self.loop_status_until(project, session, None)
    }

    pub fn loop_status_until(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        deadline: Option<Instant>,
    ) -> Result<LoopStatus> {
        self.loop_snapshot_until(project, session, deadline)
            .map(|(_, status)| status)
    }

    pub fn loop_snapshot_until(
        &self,
        project: &ProjectSlug,
        session: &SessionId,
        deadline: Option<Instant>,
    ) -> Result<(Fresh, LoopStatus)> {
        self.require_session(session, project)?;
        let now = SystemClock.now();
        let fresh = self.refresh_until(now, false, deadline)?;
        let state = self.project(&fresh, project)?;
        let mut pending_asks = Vec::new();
        let mut answers = Vec::new();
        for decision in state.decisions.values() {
            let own_ask = &decision.asked_by == session;
            let Some(answer) = &decision.effective_receipt else {
                if own_ask && decision.lifecycle == DecisionLifecycle::Open {
                    pending_asks.push(decision.id.clone());
                }
                continue;
            };
            let Some(route) =
                answer_route(state, decision, session, now).filter(|route| route.tells())
            else {
                continue;
            };
            let receipt = state.receipts.get(answer);
            let needs_ack = receipt
                .is_some_and(|receipt| receipt.source != crate::model::ReceiptSource::Assumed);
            if !own_ask && (decision.pending_pivot || !needs_ack) {
                continue;
            }
            answers.push(WaitingAnswer {
                ask: decision.id.clone(),
                answer: answer.clone(),
                needs_ack,
                node: decision.node.clone(),
                label: receipt
                    .map(|receipt| receipt.chose.label.clone())
                    .unwrap_or_default(),
                own_answer: receipt.and_then(|receipt| receipt.own_answer.clone()),
                route,
            });
        }
        pending_asks.sort();
        answers.sort_by(|left, right| (&left.ask, &left.answer).cmp(&(&right.ask, &right.answer)));
        let runnable = attention::runnable_nodes(session, state);
        let pending_reviews = crate::verdict::pending_reviews(state, session);
        let mut rules = Vec::new();
        for rule in state.rules.iter().filter(|rule| rule.value.enabled) {
            rules.push(RuleRecord {
                rule: rule.value.clone(),
                event_id: crate::index::query::rule_source_in(
                    &fresh.resolution.ordered,
                    project,
                    rule.value.rule_id.as_str(),
                )?,
            });
        }
        rules.sort_by(|a, b| a.rule.rule_id.cmp(&b.rule.rule_id));
        let packets = crate::index::query::inbox_from_state(
            state,
            &fresh.events,
            &fresh.resolution.order_index,
            project,
            session,
            None,
            now,
        );
        let mail = self.mail_inbox(project, state, Some(session));
        let status = LoopStatus {
            pending_asks,
            answers,
            runnable,
            rules,
            packets,
            pending_reviews,
            mail,
        };
        Ok((fresh, status))
    }

    pub fn project_for_cwd(&self, cwd: &Path) -> Result<ProjectSlug> {
        let config = Config::load_or_default(self.local.data_root())?;
        config.project_for_cwd(cwd).ok_or_else(|| {
            AgendarError::new(
                ErrorCode::Context,
                "Missing project for this harness repository.",
            )
            .with_detail("unlinked_repository")
            .with_hint(format!(
                "Run `{} project link --repo <path> --project <slug>` from the repository, or pass --project.",
                shell_quote(&display_path(&self.cli_path))
            ))
        })
    }

    pub fn command_prefix(&self, project: &ProjectSlug, session: &SessionId) -> String {
        format!(
            "{} --vault {} --data-dir {} --project {} --session {}",
            shell_quote(&display_path(&self.cli_path)),
            shell_quote(&display_path(self.vault.root())),
            shell_quote(&display_path(self.local.data_root())),
            shell_quote(project.as_str()),
            shell_quote(session.as_str()),
        )
    }

    pub fn codex_binary(&self) -> Result<std::path::PathBuf> {
        let config = Config::load_or_default(self.local.data_root())?;
        if let Some(path) = config.codex_bin {
            return Ok(std::path::PathBuf::from(path));
        }
        if let Some(value) = std::env::var_os("AGENDAR_CODEX_BIN") {
            return Ok(std::path::PathBuf::from(value));
        }
        Ok(std::path::PathBuf::from("codex"))
    }
}

fn queried_project<'a>(fresh: &'a Fresh, project: &ProjectSlug) -> Result<&'a ProjectState> {
    fresh.state.projects.get(project).ok_or_else(|| {
        AgendarError::new(
            ErrorCode::NotFound,
            format!("Project {project} was not found."),
        )
    })
}

fn enabled_rules(
    state: &ProjectState,
    ordered: &[crate::model::Event],
    project: &ProjectSlug,
) -> Result<Vec<RuleRecord>> {
    let mut rules = Vec::new();
    for rule in state.rules.iter().filter(|rule| rule.value.enabled) {
        rules.push(RuleRecord {
            rule: rule.value.clone(),
            event_id: crate::index::query::rule_source_in(
                ordered,
                project,
                rule.value.rule_id.as_str(),
            )?,
        });
    }
    rules.sort_by(|left, right| left.rule.rule_id.cmp(&right.rule.rule_id));
    Ok(rules)
}

fn check_replies(
    state: &ProjectState,
    supersedes: Option<&EventId>,
    replies: &[crate::model::Reply],
) -> Result<()> {
    if replies.is_empty() {
        return Ok(());
    }
    let Some(previous) = supersedes else {
        return Err(AgendarError::validation_at(
            "/replies",
            "delivery_replies_without_supersedes",
            "replies are only allowed on a delivery that supersedes another.",
        )
        .with_hint("Pass --supersedes <the sent-back delivery id>, or drop replies."));
    };
    let previous_delivery = state.deliveries.get(previous).ok_or_else(|| {
        AgendarError::new(
            ErrorCode::NotFound,
            format!("Delivery {} was not found.", previous.as_str()),
        )
        .with_detail("delivery_not_found")
    })?;
    let Some(note) = &previous_delivery.sent_back else {
        return Err(AgendarError::validation_at(
            "/replies",
            "replies_without_send_back",
            "The superseded delivery was never sent back, so there is nothing to reply to.",
        )
        .with_hint("Drop replies, or supersede the delivery that was sent back."));
    };
    let count = note.comments.len();
    for (index, reply) in replies.iter().enumerate() {
        if let Some(number) = reply.comment
            && usize::from(number) > count
        {
            return Err(AgendarError::validation_at(
                format!("/replies/{index}/comment"),
                "reply_comment_out_of_range",
                format!("The send-back has {count} comment(s); comment {number} does not exist."),
            )
            .with_hint(if count == 0 {
                "That send-back has no comments: reply to its reason by omitting comment."
                    .to_owned()
            } else {
                format!("Number comments 1 to {count}, in the order the send-back lists them.")
            }));
        }
    }
    Ok(())
}

fn demo_blobs(demo: &crate::model::Demo) -> Vec<crate::model::BlobRef> {
    demo.blobs()
}

fn owner_note(note: Option<&str>) -> Result<Option<&str>> {
    let note = note.map(str::trim).filter(|note| !note.is_empty());
    if let Some(note) = note {
        crate::model::validate::validate_note(note)?;
    }
    Ok(note)
}

fn already_finished(feature: &crate::model::FeatureState, at: String) -> AgendarError {
    AgendarError::validation_at(
        at,
        "already_finished",
        format!("{} is already finished.", feature.node),
    )
}

fn outcome_str(outcome: DeliveredOutcome) -> &'static str {
    match outcome {
        DeliveredOutcome::Accepted => "accepted",
        DeliveredOutcome::InboxRead => "inbox_read",
    }
}

fn repair_restart(session: &SessionId, feature: &crate::model::FeatureState) -> bool {
    feature.basis == crate::model::Basis::Tainted
        && !feature.paused
        && !feature.handoff_pending
        && feature.gate == Gate::Open
        && feature.waits_on.is_empty()
        && (feature.session.is_none()
            || feature.session.as_ref() == Some(session)
            || feature.progress.is_terminal())
}

fn upstream_reason(state: &ProjectState, upstream: &NodePath) -> String {
    let Some(step) = state.features.get(upstream) else {
        return format!("{upstream} is not declared");
    };
    if step.basis == crate::model::Basis::Tainted {
        return format!("{upstream} rests on an answer that changed and needs rework");
    }
    match step.progress {
        Progress::Planned => format!("{upstream} is planned, not started"),
        Progress::Doing if step.phase == Some(crate::model::state::Phase::InReview) => {
            format!("{upstream} is delivered and waits for the owner's review (accept)")
        }
        Progress::Doing => format!("{upstream} is still in progress"),
        Progress::Done => format!(
            "{upstream} is done and waits for the owner's review (accept its delivery, or verify it)"
        ),
        Progress::Verified => format!("{upstream} is verified but not yet accepted"),
        Progress::Dropped => {
            format!("{upstream} was dropped: patch depends_on (feature declare) or ask the owner")
        }
    }
}

fn not_runnable(
    state: &ProjectState,
    session: &SessionId,
    feature: &crate::model::FeatureState,
) -> AgendarError {
    let node = &feature.node;
    let error = |message: String, detail: &str, hint: String| {
        AgendarError::new(ErrorCode::Policy, message)
            .with_detail(detail)
            .with_hint(hint)
    };
    if feature.paused {
        return error(
            format!("{node} is paused by the owner."),
            "paused",
            "Nothing starts it until the owner resumes it; start another step from board's runnable list.".to_owned(),
        );
    }
    let upstreams: Vec<NodePath> = feature
        .waits_on
        .iter()
        .filter_map(|id| id.as_str().strip_prefix("feature:"))
        .filter_map(|path| NodePath::parse(path).ok())
        .collect();
    let questions: Vec<&str> = feature
        .waits_on
        .iter()
        .filter_map(|id| id.as_str().strip_prefix("decision:"))
        .collect();
    if feature.gate == Gate::AwaitingUpstream || (!upstreams.is_empty() && questions.is_empty()) {
        let reasons: Vec<String> = upstreams
            .iter()
            .map(|upstream| upstream_reason(state, upstream))
            .collect();
        let names: Vec<&str> = upstreams.iter().map(NodePath::as_str).collect();
        return error(
            format!(
                "{node} waits on its upstream step{} {} (gate awaiting_upstream): {}.",
                if names.len() == 1 { "" } else { "s" },
                names.join(", "),
                if reasons.is_empty() {
                    "an upstream step is not finished".to_owned()
                } else {
                    reasons.join("; ")
                }
            ),
            "awaiting_upstream",
            "It starts once every upstream step is accepted by the owner (or verified). \
             Start another step from board's runnable list meanwhile; nothing for this \
             step is owed."
                .to_owned(),
        );
    }
    if !questions.is_empty() {
        return error(
            format!(
                "{node} waits on the owner's answer to {} (gate awaiting_decision).",
                questions.join(", ")
            ),
            "awaiting_decision",
            format!(
                "Wait for it ({} wait {}), then start with --applies <answer_id>; or start another step from board's runnable list.",
                cli_token(),
                questions[0]
            ),
        );
    }
    if feature.handoff_pending {
        return error(
            format!("{node} is being handed off by the owner."),
            "handoff_pending",
            "Only the agent the hand-off names may start it; start another step from board's runnable list.".to_owned(),
        );
    }
    if feature.progress.is_terminal() {
        return error(
            format!(
                "{node} is {}; only the agent whose attempt it was may restart it.",
                feature.progress.as_str()
            ),
            "not_runnable",
            "Start another step from board's runnable list, or declare a new step for new work."
                .to_owned(),
        );
    }
    match feature.session.as_ref().filter(|owner| *owner != session) {
        Some(owner) if feature.progress == Progress::Doing => error(
            format!("{node} is held by another agent (session {owner})."),
            "not_runnable",
            "Wait for that agent to finish, or ask the owner to let you continue it (ask --node <step> --takeover).".to_owned(),
        ),
        _ => error(
            format!("{node} is not runnable for this session (gate {}).", feature.gate.as_str()),
            "not_runnable",
            "Read board for the step's gate and waits_on, then start another runnable step.".to_owned(),
        ),
    }
}

fn held_by_another(
    state: &ProjectState,
    session: &SessionId,
    feature: &crate::model::FeatureState,
    now: UtcTime,
) -> Option<AgendarError> {
    let holder = feature.session.as_ref().filter(|owner| *owner != session)?;
    if feature.progress == Progress::Doing
        && feature.phase == Some(crate::model::state::Phase::InReview)
    {
        return Some(
            AgendarError::new(
                ErrorCode::Policy,
                format!(
                    "{} is in review: its agent (session {holder}) delivered it and the owner is deciding.",
                    feature.node
                ),
            )
            .with_detail("in_review")
            .with_hint(
                "Nobody takes it over until the owner accepts it or sends it back. \
                 Start another step from board's runnable list.",
            ),
        );
    }
    if feature.progress != Progress::Doing
        || feature.paused
        || feature.handoff_pending
        || feature.phase == Some(crate::model::state::Phase::InReview)
        || attention::free_for(session, feature)
        || attention::granted_to(session, feature).is_some()
    {
        return None;
    }
    let node = &feature.node;
    let error = AgendarError::new(
        ErrorCode::Policy,
        format!("{node} is held by another agent (session {holder}); it is not free yet."),
    )
    .with_detail("held_by_another_agent");
    let open = state.decisions.values().find(|decision| {
        &decision.node == node
            && decision.lifecycle == DecisionLifecycle::Open
            && decision
                .card
                .options
                .iter()
                .any(|option| option.id.as_str() == crate::model::cards::TAKEOVER_OPTION)
    });
    if let Some(open) = open {
        return Some(error.with_hint(format!(
            "A question to the owner about taking it over is open: agendar wait {}. \
             If they let you continue, start with --applies <answer_id>.",
            open.id
        )));
    }
    let free = match feature.claim.as_ref() {
        Some(claim) if claim.state == crate::model::Lease::Stalled => {
            let left = (claim.since.max(claim.last_word).millis()
                + crate::model::CLAIM_EXPIRY_S * 1000
                - now.millis())
            .max(0)
                / 1000;
            format!(
                " Without an answer it is free to any agent in about {}.",
                crate::reduce::nudges::short_duration(left.unsigned_abs())
            )
        }
        _ => String::new(),
    };
    Some(error.with_hint(format!(
        "Its own conversation continues it by itself. To continue it yourself, ask the owner \
         on this step and say what you read of its work: \
         agendar ask --node {node} --takeover \"<what you read>\". \
         When they choose to let you, start with: \
         agendar progress started --node {node} --eta <range> --applies <answer_id>.{free}"
    )))
}

fn not_current(feature: &crate::model::FeatureState, attempt: &EventId) -> AgendarError {
    let error = AgendarError::validation_at(
        "/attempt",
        "attempt_not_current",
        "The attempt does not match the feature's current attempt.",
    );
    match taken_over_hint(feature, attempt) {
        Some(hint) => error.with_hint(hint),
        None => error,
    }
}

fn taken_over_hint(feature: &crate::model::FeatureState, attempt: &EventId) -> Option<String> {
    let from = feature.taken_from.as_ref()?;
    if &from.attempt != attempt {
        return None;
    }
    let holder = feature.session.as_ref()?;
    let why = if from.granted_by.is_some() {
        "by the owner's answer"
    } else {
        "after your claim ended"
    };
    Some(format!(
        "{} was taken over by session {} {why}; do not go on with it. \
         `agendar board` (its nudges) says why; start another step from its runnable list.",
        feature.node,
        holder.as_str()
    ))
}

fn stream_heads(
    ordered: &[crate::model::event::Event],
    project: &ProjectSlug,
    session: &SessionId,
) -> Vec<EventId> {
    let mut heads: BTreeMap<String, (u64, EventId)> = BTreeMap::new();
    for event in ordered {
        if &event.project != project || event.writer.session() != Some(session) {
            continue;
        }
        let head = heads
            .entry(event.writer.to_string())
            .or_insert((event.seq, event.id.clone()));
        if event.seq >= head.0 {
            *head = (event.seq, event.id.clone());
        }
    }
    heads.into_values().map(|(_, id)| id).collect()
}

fn start_basis(state: &ProjectState, node: &NodePath) -> Vec<EventId> {
    let adjacency = attention::adjacency(state);
    let mut relevant: BTreeSet<NodePath> = crate::reduce::graph::ancestors(&adjacency, node)
        .into_iter()
        .collect();
    relevant.insert(node.clone());
    let mut basis: BTreeSet<EventId> = BTreeSet::new();
    for candidate in relevant {
        let Some(feature) = state.features.get(&candidate) else {
            continue;
        };
        basis.extend(feature.assumptions.iter().cloned());
        for taint in &feature.taints {
            if let Some(effective) = state
                .decisions
                .get(taint)
                .and_then(|decision| decision.effective_receipt.clone())
            {
                basis.insert(effective);
            }
        }
    }
    basis.into_iter().collect()
}

fn cancelled_error() -> AgendarError {
    AgendarError::new(ErrorCode::Cancelled, "Cancelled; no agent was stopped.")
        .with_detail("cancelled")
        .with_hint("The pending decision is unaffected.")
}

fn default_cli_path() -> std::path::PathBuf {
    if let Some(value) = std::env::var_os("AGENDAR_CLI_PATH") {
        return std::path::PathBuf::from(value);
    }
    std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("agendar"))
}

fn stale_token(message: &str, detail: &str) -> AgendarError {
    AgendarError::new(ErrorCode::StaleAnswer, message.to_owned())
        .with_detail(detail)
        .with_hint("Refresh the board and retry the change.")
}

fn char_len(value: &str) -> usize {
    value.chars().count()
}

fn validate_project_patch(patch: &ProjectDeclared) -> Result<()> {
    if patched_project_fields(patch).is_empty() {
        return Err(AgendarError::validation_at(
            "/patch",
            "empty_patch",
            "The patch must contain at least one editable field.",
        ));
    }
    let limit = crate::model::validate::grace;
    use crate::model::validate::limits;
    if let Some(title) = &patch.title
        && (char_len(title) == 0 || char_len(title) > limit(limits::PROJECT_TITLE))
    {
        return Err(AgendarError::validation_at(
            "/patch/title",
            "title_length",
            format!(
                "A project title must be 1..={} characters.",
                limit(limits::PROJECT_TITLE)
            ),
        ));
    }
    for (field, value, max) in [
        ("brief", &patch.brief, limit(limits::PROJECT_BRIEF)),
        ("goal", &patch.goal, limit(limits::PROJECT_GOAL)),
    ] {
        if let Some(value) = value
            && (char_len(value) == 0 || char_len(value) > max)
        {
            return Err(AgendarError::validation_at(
                format!("/patch/{field}"),
                format!("{field}_length"),
                format!("{field} must be 1..={max} characters."),
            ));
        }
    }
    if let Some(glyph) = &patch.glyph
        && (char_len(glyph) == 0 || char_len(glyph) > 24)
    {
        return Err(AgendarError::validation_at(
            "/patch/glyph",
            "glyph_length",
            "glyph must be 1..=24 characters.",
        ));
    }
    Ok(())
}

fn validate_feature_patch(patch: &PlanFeature) -> Result<()> {
    if patched_feature_fields(patch).is_empty() {
        return Err(AgendarError::validation_at(
            "/patch",
            "empty_patch",
            "The patch must contain at least one editable field.",
        ));
    }
    let title_max = crate::model::validate::grace(crate::model::validate::limits::FEATURE_TITLE);
    if let Some(title) = &patch.title
        && (char_len(title) == 0 || char_len(title) > title_max)
    {
        return Err(AgendarError::validation_at(
            "/patch/title",
            "title_length",
            format!("A feature title must be 1..={title_max} characters."),
        ));
    }
    if let Some(watch_for) = &patch.watch_for {
        let watch_for_max =
            crate::model::validate::grace(crate::model::validate::limits::FEATURE_WATCH_FOR);
        if char_len(watch_for) == 0 || char_len(watch_for) > watch_for_max {
            return Err(AgendarError::validation_at(
                "/patch/watch_for",
                "watch_for_length",
                format!("watch_for must be 1..={watch_for_max} characters."),
            ));
        }
    }
    if let Some(heartbeat_s) = patch.heartbeat_s
        && (heartbeat_s == 0 || heartbeat_s > crate::model::ids::MAX_SECONDS)
    {
        return Err(AgendarError::validation_at(
            "/patch/heartbeat_s",
            "heartbeat_range",
            format!(
                "heartbeat_s must be 1..={}.",
                crate::model::ids::MAX_SECONDS
            ),
        ));
    }
    if let Some(priority) = patch.priority
        && priority > 3
    {
        return Err(AgendarError::validation_at(
            "/patch/priority",
            "priority_range",
            "priority must be 0..=3.",
        ));
    }
    if let Some(depends_on) = &patch.depends_on {
        if depends_on.len() > 64 {
            return Err(AgendarError::validation_at(
                "/patch/depends_on",
                "depends_on_limit",
                "depends_on must contain at most 64 node paths.",
            ));
        }
        let mut seen = BTreeSet::new();
        for (index, node) in depends_on.iter().enumerate() {
            if !seen.insert(node.as_str()) {
                return Err(AgendarError::validation_at(
                    format!("/patch/depends_on/{index}"),
                    "duplicate_node",
                    "depends_on must not contain duplicate node paths.",
                ));
            }
        }
    }
    Ok(())
}

fn patched_project_fields(patch: &ProjectDeclared) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if patch.title.is_some() {
        fields.push("title");
    }
    if patch.brief.is_some() {
        fields.push("brief");
    }
    if patch.goal.is_some() {
        fields.push("goal");
    }
    if patch.glyph.is_some() {
        fields.push("glyph");
    }
    if patch.archived.is_some() {
        fields.push("archived");
    }
    fields
}

fn patched_feature_fields(patch: &PlanFeature) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if patch.title.is_some() {
        fields.push("title");
    }
    if patch.slice.is_some() {
        fields.push("slice");
    }
    if patch.demo_kind.is_some() {
        fields.push("demo_kind");
    }
    if patch.milestone.is_some() {
        fields.push("milestone");
    }
    if patch.deadline.is_some() {
        fields.push("deadline");
    }
    if patch.priority.is_some() {
        fields.push("priority");
    }
    if patch.paused.is_some() {
        fields.push("paused");
    }
    if patch.handoff.is_some() {
        fields.push("handoff");
    }
    if patch.kind.is_some() {
        fields.push("kind");
    }
    if patch.watch_for.is_some() {
        fields.push("watch_for");
    }
    if patch.heartbeat_s.is_some() {
        fields.push("heartbeat_s");
    }
    if patch.depends_on.is_some() {
        fields.push("depends_on");
    }
    fields
}

fn check_expected(
    patched: &[&str],
    expected: &BTreeMap<String, Sha256>,
    current: &BTreeMap<String, Sha256>,
) -> Result<()> {
    if expected.len() != patched.len()
        || patched
            .iter()
            .any(|field| !expected.contains_key(*field) || !current.contains_key(*field))
    {
        return Err(AgendarError::validation_at(
            "/expected_fields",
            "expected_fields_mismatch",
            "expected_fields must contain exactly the patched fields.",
        ));
    }
    for field in patched {
        if expected.get(*field) != current.get(*field) {
            return Err(stale_token(
                "An agenda field changed since it was displayed.",
                "stale_field",
            ));
        }
    }
    Ok(())
}

fn board_project(state: &crate::model::state::ProjectState) -> Value {
    json!({
        "slug": state.summary.slug,
        "declared": !state.summary.goal.is_empty(),
        "title": state.summary.title,
        "goal": state.summary.goal,
        "glyph": state.summary.glyph,
        "has_icon": state.summary.icon.is_some(),
    })
}

const FREE_NOTE_CHARS: usize = 160;

fn last_free_note(
    ordered: &[crate::model::event::Event],
    feature: &crate::model::state::FeatureState,
) -> Option<String> {
    let note = feature.attempt.as_ref().and_then(|attempt| {
        ordered.iter().rev().find_map(|event| match &event.payload {
            EventPayload::Pulse(body)
                if event.refs.attempt.as_ref() == Some(attempt)
                    && !body.message.trim().is_empty() =>
            {
                Some(body.message.trim().to_owned())
            }
            EventPayload::WorkProgress(body) if &event.id == attempt => {
                body.note.clone().filter(|note| !note.trim().is_empty())
            }
            _ => None,
        })
    });
    note.map(|note: String| {
        if note.chars().count() > FREE_NOTE_CHARS {
            let cut: String = note.chars().take(FREE_NOTE_CHARS - 1).collect();
            format!("{cut}…")
        } else {
            note
        }
    })
}

fn free_step(
    ordered: &[crate::model::event::Event],
    feature: &crate::model::state::FeatureState,
    as_of: UtcTime,
    runnable: bool,
    applies: Option<&Value>,
) -> Value {
    let note = last_free_note(ordered, feature);
    let abandoned_for = feature.claim.as_ref().map(|claim| {
        let secs =
            u64::try_from((as_of.millis() - claim.since.millis()).max(0) / 1000).unwrap_or(0);
        crate::reduce::nudges::short_duration(secs)
    });
    let mut step = json!({
        "node": feature.node,
        "title": feature.title,
        "attempt": feature.attempt,
        "from": feature.session,
        "last_word": feature.claim.as_ref().map(|claim| claim.last_word),
        "abandoned_for": abandoned_for,
        "runnable": runnable,
    });
    if let (Some(applies), Some(object)) = (applies, step.as_object_mut()) {
        object.insert("applies".into(), applies.clone());
    }
    if let (Some(note), Some(object)) = (note, step.as_object_mut()) {
        object.insert("note".into(), Value::from(note));
    }
    step
}

fn with_links(mut row: Value, session: &crate::model::state::SessionState) -> Value {
    let Some(object) = row.as_object_mut() else {
        return row;
    };
    if session.role != crate::model::state::SessionRole::Solo {
        object.insert("role".into(), json!(session.role));
    }
    if let Some(parent) = &session.parent {
        object.insert("parent".into(), json!(parent));
    }
    if !session.children.is_empty() {
        object.insert("children".into(), json!(session.children));
    }
    if let Some(model) = &session.model {
        object.insert("model".into(), json!(model));
    }
    if let Some(effort) = &session.effort {
        object.insert("effort".into(), json!(effort));
    }
    row
}

fn board_step(
    state: &crate::model::state::ProjectState,
    session: Option<&SessionId>,
    feature: &crate::model::state::FeatureState,
) -> Value {
    let owner = feature
        .session
        .as_ref()
        .and_then(|id| state.sessions.get(id))
        .map(|owner| {
            json!({
                "session": owner.id,
                "harness": owner.harness,
                "live": owner.liveness == crate::model::state::Liveness::Live,
                "you": session == Some(&owner.id),
            })
        });
    let mut step = json!({
        "node": feature.node,
        "title": feature.title,
        "progress": feature.progress,
        "milestone": feature.milestone,
        "gate": feature.gate,
        "depends_on": feature.depends_on,
        "owner": owner,
    });
    if let Some(object) = step.as_object_mut() {
        if feature.untouched {
            object.insert("untouched".into(), Value::Bool(true));
        }
        if feature.kind.is_watch() {
            object.insert("kind".into(), Value::from(feature.kind.as_str()));
            if let Some(watch_for) = &feature.watch_for {
                object.insert("watch_for".into(), Value::from(watch_for.clone()));
            }
            if let Some(heartbeat_s) = feature.heartbeat_s {
                object.insert("heartbeat_s".into(), Value::from(heartbeat_s));
            }
            if let Some(watching_since) = feature.watching_since {
                object.insert("watching_since".into(), json!(watching_since));
            }
        }
    }
    crate::board::dropped_by(feature, &mut step);
    step
}

static CLI_CONTEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn set_cli_context(vault: Option<&Path>, data_dir: Option<&Path>, project: Option<&str>) {
    let mut context = String::new();
    for (flag, value) in [
        (
            "--vault",
            vault.map(|path| path.to_string_lossy().into_owned()),
        ),
        (
            "--data-dir",
            data_dir.map(|path| path.to_string_lossy().into_owned()),
        ),
        ("--project", project.map(str::to_owned)),
    ] {
        if let Some(value) = value {
            context.push_str(&format!(" {flag} {}", shell_quote(&value)));
        }
    }
    let _ = CLI_CONTEXT.set(context);
}

pub fn cli_base_token() -> String {
    shell_quote(&default_cli_path().to_string_lossy())
}

pub fn cli_token() -> String {
    format!(
        "{}{}",
        cli_base_token(),
        CLI_CONTEXT.get().map(String::as_str).unwrap_or_default()
    )
}

#[cfg(windows)]
pub fn shell_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\\\""))
}

#[cfg(not(windows))]
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn reachable(
    adjacency: &BTreeMap<NodePath, BTreeSet<NodePath>>,
    from: &NodePath,
    to: &NodePath,
) -> Option<bool> {
    let mut seen = BTreeSet::new();
    let mut queue = std::collections::VecDeque::from([from.clone()]);
    while let Some(node) = queue.pop_front() {
        if &node == to {
            return Some(true);
        }
        if !seen.insert(node.clone()) {
            continue;
        }
        if let Some(next) = adjacency.get(&node) {
            queue.extend(next.iter().cloned());
        }
    }
    Some(false)
}
