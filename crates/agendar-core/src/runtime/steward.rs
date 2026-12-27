use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::adapters::{
    Adapter, AdapterCapabilities, CodexAdapter, TransportResult, capabilities_for,
};
use crate::error::{AgendarError, ErrorCode, Result};
use crate::index::query::owned_review_packets;
use crate::model::{
    Agent, DeliveredOutcome, EventPayload, Harness, InboxPacket, LostReason, PacketKind,
    ProjectSlug, Pulse, Refs, SessionContinued, SessionId, SessionLost, UtcTime, WriterId,
    WriterRole,
};
use crate::reduce::audience::Audience;
use crate::runtime::acquire_lock;
use crate::runtime::runtime_store::{self, Scope};
use crate::runtime::sessions::{
    DeliveryAttempt, LocalSession, ProcessTable, RuntimeState, new_event_id, new_session_id,
    process_identity, sanitize_terminal_id, update_runtime,
};
use crate::service::{Fresh, Service};
use crate::vault::{
    Clock, EventDraft, SealReason, SystemClock, UlidIdSource, WriterKey, append_event_reserved,
    seal_writer,
};

pub const CLAUDE_RESUME_GRACE_S: i64 = 15 * 60;

pub const DELIVERY_RECHECK_S: i64 = 5 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRegistration {
    pub project: ProjectSlug,
    pub harness: Harness,
    pub harness_session_id: String,
    pub pid: u32,
    pub process_start: u64,
    pub repo_root: PathBuf,
    pub terminal_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedReport {
    pub session: SessionId,
    pub packet: crate::model::Sha256,
    pub thread_id: String,
    pub message_id: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StewardReport {
    pub processed: u32,
    pub delivered: u32,
    pub lost: u32,
    pub resumable: u32,
    pub capabilities: Vec<AdapterCapabilities>,
    pub queued: Vec<QueuedReport>,
    pub wake: Option<crate::runtime::wake::WakeTickReport>,
}

#[derive(Default)]
pub(crate) struct StewardMemo {
    settled: Option<SettledPass>,
}

struct SettledPass {
    cursor: crate::model::Sha256,
    at: UtcTime,
    sessions: BTreeMap<SessionId, LocalSession>,
    delivery_attempts: BTreeMap<String, DeliveryAttempt>,
}

impl SettledPass {
    fn stands(&self, service: &Service, runtime: &RuntimeState, now: UtcTime) -> bool {
        (0..DELIVERY_RECHECK_S * 1_000).contains(&(now.millis() - self.at.millis()))
            && self.sessions == runtime.sessions
            && self.delivery_attempts == runtime.delivery_attempts
            && service.sources_at(&self.cursor)
    }
}

struct TickRead<'a> {
    service: &'a Service,
    now: UtcTime,
    fresh: OnceCell<Option<Fresh>>,
}

impl<'a> TickRead<'a> {
    fn new(service: &'a Service, now: UtcTime) -> Self {
        Self {
            service,
            now,
            fresh: OnceCell::new(),
        }
    }

    fn fresh(&self) -> Option<&Fresh> {
        self.fresh
            .get_or_init(|| self.service.refresh(self.now, false).ok())
            .as_ref()
    }

    fn forget(&mut self) {
        self.fresh = OnceCell::new();
    }
}

#[derive(Default)]
struct Pass {
    delivered: u32,
    queued: Vec<QueuedReport>,
    transports: u32,
}

pub fn register_session(service: &Service, registration: SessionRegistration) -> Result<SessionId> {
    let repo_root = registration.repo_root.canonicalize().map_err(|_| {
        AgendarError::new(ErrorCode::Context, "The harness repository was not found.")
            .with_detail("missing_repo")
            .with_hint("Pass an existing local repository path with --repo.")
    })?;
    if !repo_root.is_dir() {
        return Err(AgendarError::validation_at(
            "/repo",
            "not_a_directory",
            "The harness repository must be a directory.",
        ));
    }
    let observed = process_identity(registration.pid).ok_or_else(|| {
        AgendarError::new(
            ErrorCode::Context,
            "The harness process was not found; no session was registered.",
        )
        .with_detail("missing_harness_process")
        .with_hint("The harness process must be running on this machine.")
    })?;
    if observed != registration.process_start {
        return Err(AgendarError::new(
            ErrorCode::Context,
            "The harness process start identity changed while registering.",
        )
        .with_detail("process_identity_changed")
        .with_hint("Retry from the running harness session."));
    }

    let terminal_id = registration
        .terminal_id
        .as_deref()
        .and_then(sanitize_terminal_id);
    let (session_id, needs_pulse) = update_runtime(service.local(), service.vault(), |runtime| {
        if let Some(id) = runtime.live_session(
            &registration.project,
            registration.harness,
            &registration.harness_session_id,
            registration.pid,
            registration.process_start,
        ) {
            let record = runtime.sessions.get_mut(&id).expect("found above");
            if terminal_id.is_some() && record.terminal_id != terminal_id {
                record.terminal_id.clone_from(&terminal_id);
            }
            return Ok((id, !record.started));
        }
        let reusable_thread = runtime
            .sessions
            .iter()
            .filter(|(_, session)| {
                registration.harness == Harness::Codex
                    && session.harness == Harness::Codex
                    && session.project == registration.project
                    && session.harness_session_id == registration.harness_session_id
                    && !session.lost
                    && !session.sealed
            })
            .max_by(|left, right| {
                (left.1.registered_at.canonical(), left.0.as_str())
                    .cmp(&(right.1.registered_at.canonical(), right.0.as_str()))
            })
            .map(|(id, _)| id.clone());
        let resumed_conversation = (registration.harness == Harness::ClaudeCode)
            .then(|| {
                runtime
                    .sessions
                    .iter()
                    .filter(|(_, session)| {
                        session.harness == Harness::ClaudeCode
                            && session.project == registration.project
                            && session.harness_session_id == registration.harness_session_id
                            && !session.lost
                            && !session.sealed
                            && process_identity(session.pid) != Some(session.process_start)
                    })
                    .max_by(|left, right| {
                        (left.1.registered_at.canonical(), left.0.as_str())
                            .cmp(&(right.1.registered_at.canonical(), right.0.as_str()))
                    })
                    .map(|(id, _)| id.clone())
            })
            .flatten();
        if let Some(id) = reusable_thread.or(resumed_conversation) {
            let record = runtime.sessions.get_mut(&id).expect("found above");
            record.pid = registration.pid;
            record.process_start = registration.process_start;
            record.resumable = false;
            if terminal_id.is_some() && record.terminal_id != terminal_id {
                record.terminal_id.clone_from(&terminal_id);
            }
            return Ok((id, !record.started));
        }
        let id = new_session_id()?;
        let reserved = new_event_id()?;
        runtime.sessions.insert(
            id.clone(),
            LocalSession {
                project: registration.project.clone(),
                harness: registration.harness,
                harness_session_id: registration.harness_session_id.clone(),
                pid: registration.pid,
                process_start: registration.process_start,
                repo_root: repo_root.to_string_lossy().into_owned(),
                registered_at: SystemClock.now(),
                started: false,
                start_event: None,
                start_reserved: Some(reserved),
                lost: false,
                sealed: false,
                resumable: false,
                lost_event: None,
                lost_reserved: None,
                agenda_seen: None,
                reminded: Vec::new(),
                mail_seen: BTreeMap::new(),
                terminal_id: terminal_id.clone(),
            },
        );
        Ok((id, true))
    })?
    .0;

    if needs_pulse {
        let ((reserved, already_started), _) =
            update_runtime(service.local(), service.vault(), |runtime| {
                let session = runtime.sessions.get(&session_id).ok_or_else(|| {
                    AgendarError::new(ErrorCode::Context, "The registered session disappeared.")
                        .with_detail("session_registration_lost")
                })?;
                Ok((session.start_reserved.clone(), session.started))
            })?;
        if already_started {
            continue_lost_predecessor(service, &registration, &session_id)?;
            return Ok(session_id);
        }
        let Some(reserved) = reserved else {
            return Err(AgendarError::new(
                ErrorCode::Io,
                "Cannot register the session: its start reservation is missing.",
            )
            .with_detail("session_start_reserved"));
        };
        let draft = EventDraft {
            refs: Refs::default(),
            payload: EventPayload::Pulse(Pulse {
                agent: Agent {
                    session: session_id.clone(),
                    harness: registration.harness,
                },
                message: "Session started".to_owned(),
                boundary: true,
                eta: None,
                evidence: Vec::new(),
            }),
        };
        let key = WriterKey {
            project: registration.project.clone(),
            writer: WriterId::new(
                service.host().clone(),
                WriterRole::Agent(session_id.clone()),
            ),
        };
        let mut clock = SystemClock;
        let mut ids = UlidIdSource;
        let appended = append_event_reserved(
            service.vault(),
            service.local(),
            &key,
            draft,
            Some(reserved),
            &clock,
            &mut ids,
        )?;
        let _ = &mut clock;
        update_runtime(service.local(), service.vault(), |runtime| {
            if let Some(session) = runtime.sessions.get_mut(&session_id) {
                session.started = true;
                session.start_event = Some(appended.event.id.clone());
            }
            Ok(())
        })?;
    }
    continue_lost_predecessor(service, &registration, &session_id)?;
    Ok(session_id)
}

pub fn record_session_terminal(
    service: &Service,
    session_id: &SessionId,
    terminal_id: &str,
) -> Result<bool> {
    let Some(terminal) = sanitize_terminal_id(terminal_id) else {
        return Ok(false);
    };
    let unchanged = |runtime: &RuntimeState| {
        runtime.sessions.get(session_id).is_none_or(|session| {
            session.lost || session.sealed || session.terminal_id.as_deref() == Some(&terminal)
        })
    };
    if unchanged(&runtime_store::read(
        service.local(),
        service.vault(),
        Scope::Registration(session_id),
    )?) {
        return Ok(false);
    }
    let (changed, _) = runtime_store::update(
        service.local(),
        service.vault(),
        None,
        Scope::Registration(session_id),
        |runtime| {
            if unchanged(runtime) {
                return Ok(false);
            }
            let record = runtime.sessions.get_mut(session_id).expect("checked above");
            record.terminal_id = Some(terminal.clone());
            Ok(true)
        },
    )?;
    Ok(changed)
}

pub fn continue_process_session(
    service: &Service,
    project: &ProjectSlug,
    harness_session_id: &str,
    pid: u32,
    process_start: u64,
) -> Result<Option<SessionId>> {
    if process_identity(pid) != Some(process_start) {
        return Ok(None);
    }
    let (found, _) = runtime_store::update(
        service.local(),
        service.vault(),
        None,
        Scope::Process(pid, process_start),
        |runtime| {
            let found = runtime
                .process_sessions(Harness::ClaudeCode, pid, process_start)
                .into_iter()
                .rfind(|id| &runtime.sessions[id].project == project);
            if let Some(id) = &found {
                let record = runtime.sessions.get_mut(id).expect("found above");
                record.harness_session_id = harness_session_id.to_owned();
                record.registered_at = SystemClock.now();
                record.resumable = false;
            }
            Ok(found)
        },
    )?;
    Ok(found)
}

pub fn bind_session(
    service: &Service,
    session: &SessionId,
    registration: &SessionRegistration,
) -> Result<std::result::Result<(), &'static str>> {
    if process_identity(registration.pid) != Some(registration.process_start) {
        return Ok(Err("the harness process was not found"));
    }
    let (outcome, _) = update_runtime(service.local(), service.vault(), |runtime| {
        let Some(record) = runtime.sessions.get_mut(session) else {
            return Ok(Err("it is not registered on this computer"));
        };
        if record.lost || record.sealed {
            return Ok(Err("it has ended"));
        }
        if record.project != registration.project {
            return Ok(Err("it belongs to another project"));
        }
        if record.harness != registration.harness {
            return Ok(Err("it belongs to another harness"));
        }
        let same_process =
            record.pid == registration.pid && record.process_start == registration.process_start;
        if !same_process && process_identity(record.pid) == Some(record.process_start) {
            return Ok(Err("another running process holds it"));
        }
        record.harness_session_id = registration.harness_session_id.clone();
        record.pid = registration.pid;
        record.process_start = registration.process_start;
        record.registered_at = SystemClock.now();
        record.resumable = false;
        if let Some(terminal) = registration
            .terminal_id
            .as_deref()
            .and_then(sanitize_terminal_id)
        {
            record.terminal_id = Some(terminal);
        }
        Ok(Ok(()))
    })?;
    Ok(outcome)
}

fn continue_lost_predecessor(
    service: &Service,
    registration: &SessionRegistration,
    session_id: &SessionId,
) -> Result<()> {
    if !matches!(registration.harness, Harness::ClaudeCode | Harness::Codex) {
        return Ok(());
    }
    let runtime = RuntimeState::load(service.local(), service.vault())?;
    let Some(start_event) = runtime
        .sessions
        .get(session_id)
        .and_then(|session| session.start_event.clone())
    else {
        return Ok(());
    };
    let predecessor = runtime
        .sessions
        .iter()
        .filter(|(id, session)| {
            *id != session_id
                && session.lost
                && session.project == registration.project
                && session.harness == registration.harness
                && session.harness_session_id == registration.harness_session_id
                && session.lost_event.is_some()
        })
        .max_by(|left, right| {
            (left.1.registered_at.canonical(), left.0.as_str())
                .cmp(&(right.1.registered_at.canonical(), right.0.as_str()))
        })
        .map(|(id, session)| (id.clone(), session.lost_event.clone()));
    let Some((previous, Some(lost_event))) = predecessor else {
        return Ok(());
    };
    let fresh = service.refresh(SystemClock.now(), false)?;
    let open = fresh
        .state
        .projects
        .get(&registration.project)
        .and_then(|project| project.sessions.get(&previous))
        .is_some_and(|session| session.continued_by.is_none());
    if !open {
        return Ok(());
    }
    let draft = EventDraft {
        refs: Refs {
            causes: vec![lost_event, start_event],
            ..Refs::default()
        },
        payload: EventPayload::SessionContinued(SessionContinued {
            session: session_id.clone(),
            previous,
        }),
    };
    let key = WriterKey {
        project: registration.project.clone(),
        writer: WriterId::new(service.host().clone(), WriterRole::Steward),
    };
    let clock = SystemClock;
    let mut ids = UlidIdSource;
    append_event_reserved(
        service.vault(),
        service.local(),
        &key,
        draft,
        None,
        &clock,
        &mut ids,
    )?;
    Ok(())
}

pub fn steward_tick(service: &Service) -> Result<StewardReport> {
    steward_tick_at(service, SystemClock.now())
}

pub fn steward_tick_at(service: &Service, now: UtcTime) -> Result<StewardReport> {
    let layout = service
        .local()
        .ensure_layout(service.vault().root(), service.vault().id())?;
    let _lease = acquire_lock(&layout.locks.join("steward.lock"))?;
    let mut runtime = RuntimeState::load(service.local(), service.vault())?;
    let candidates: Vec<(SessionId, LocalSession)> = runtime
        .sessions
        .iter()
        .filter(|(_, session)| !session.lost && !session.sealed)
        .map(|(id, session)| (id.clone(), session.clone()))
        .collect();
    let processed = candidates.len() as u32;
    let mut lost = 0_u32;
    let mut resumable = 0_u32;
    let mut recorded = false;
    let mut read = TickRead::new(service, now);
    let mut processes: Option<ProcessTable> = None;
    let mut last_reports: Option<BTreeMap<SessionId, UtcTime>> = None;

    for (session_id, session) in candidates {
        let observed = processes
            .get_or_insert_with(ProcessTable::scan)
            .identity(session.pid);
        let reason = match observed {
            Some(observed) if observed == session.process_start => continue,
            Some(_) => LostReason::PidReused,
            None => LostReason::Exited,
        };
        if session.harness == Harness::ClaudeCode {
            let reports = match &last_reports {
                Some(reports) => reports,
                None => last_reports.insert(last_reports_by_session(&read)),
            };
            let last = reports
                .get(&session_id)
                .copied()
                .unwrap_or(session.registered_at)
                .max(session.registered_at);
            if now.millis() - last.millis() < CLAUDE_RESUME_GRACE_S * 1_000 {
                if mark_resumable(service, &session_id, &session)? {
                    resumable = resumable.saturating_add(1);
                    recorded = true;
                }
                continue;
            }
        }
        if session.harness == Harness::Codex {
            if mark_resumable(service, &session_id, &session)? {
                resumable = resumable.saturating_add(1);
                recorded = true;
            }
            continue;
        }
        recorded = true;
        if record_lost(service, &session_id, &session, reason)? {
            lost = lost.saturating_add(1);
        }
    }
    if lost > 0 {
        read.forget();
    }
    if recorded {
        runtime = RuntimeState::load(service.local(), service.vault())?;
    }

    let harnesses: BTreeSet<Harness> = runtime
        .sessions
        .values()
        .map(|session| session.harness)
        .collect();
    let capabilities: Vec<AdapterCapabilities> = harnesses
        .into_iter()
        .map(|harness| {
            let running = runtime
                .sessions
                .values()
                .any(|session| session.harness == harness && !session.lost);
            capabilities_for(harness, running)
        })
        .collect();

    let Pass {
        delivered, queued, ..
    } = deliver_pending(service, &runtime, &read, now)?;
    drop(read);

    let wake = if crate::runtime::wake::wake_due(service.local().data_root()) {
        crate::runtime::wake::wake_tick(
            service,
            &crate::runtime::wake::ProcessWakeLauncher::new(service.local().data_root()),
            now,
        )
        .ok()
    } else {
        None
    };

    Ok(StewardReport {
        processed,
        delivered,
        lost,
        resumable,
        capabilities,
        queued,
        wake,
    })
}

fn record_lost(
    service: &Service,
    session_id: &SessionId,
    session: &LocalSession,
    reason: LostReason,
) -> Result<bool> {
    let ((reserved, already_lost), _) =
        update_runtime(service.local(), service.vault(), |runtime| {
            let Some(record) = runtime.sessions.get_mut(session_id) else {
                return Err(AgendarError::new(
                    ErrorCode::Context,
                    "The registered session disappeared during the steward tick.",
                )
                .with_detail("session_registration_lost"));
            };
            if record.lost {
                return Ok((None, true));
            }
            let reserved = match record.lost_reserved.clone() {
                Some(reserved) => reserved,
                None => {
                    let reserved = new_event_id()?;
                    record.lost_reserved = Some(reserved.clone());
                    reserved
                }
            };
            Ok((Some(reserved), false))
        })?;
    if already_lost {
        return Ok(false);
    }
    let Some(reserved) = reserved else {
        return Ok(false);
    };

    let draft = EventDraft {
        refs: Refs::default(),
        payload: EventPayload::SessionLost(SessionLost {
            session: session_id.clone(),
            process_start: session.process_start,
            reason,
            exit_code: None,
        }),
    };
    let steward_writer = WriterId::new(service.host().clone(), WriterRole::Steward);
    let key = WriterKey {
        project: session.project.clone(),
        writer: steward_writer,
    };
    let mut clock = SystemClock;
    let mut ids = UlidIdSource;
    let appended = append_event_reserved(
        service.vault(),
        service.local(),
        &key,
        draft,
        Some(reserved),
        &clock,
        &mut ids,
    )?;
    let _ = &mut clock;

    let agent_key = WriterKey {
        project: session.project.clone(),
        writer: WriterId::new(
            service.host().clone(),
            WriterRole::Agent(session_id.clone()),
        ),
    };
    seal_writer(
        service.vault(),
        service.local(),
        &agent_key,
        SealReason::SessionEnded,
    )?;
    update_runtime(service.local(), service.vault(), |runtime| {
        if let Some(record) = runtime.sessions.get_mut(session_id) {
            record.lost = true;
            record.sealed = true;
            record.resumable = false;
            record.lost_event = Some(appended.event.id.clone());
        }
        Ok(())
    })?;
    Ok(true)
}

pub fn end_exited_session(service: &Service, session_id: &SessionId) -> Result<bool> {
    let layout = service
        .local()
        .ensure_layout(service.vault().root(), service.vault().id())?;
    let _lease = acquire_lock(&layout.locks.join("steward.lock"))?;
    let runtime = RuntimeState::load(service.local(), service.vault())?;
    let Some(session) = runtime.sessions.get(session_id).cloned() else {
        return Ok(false);
    };
    if session.lost
        || session.sealed
        || matches!(session.harness, Harness::ClaudeCode | Harness::Codex)
    {
        return Ok(false);
    }
    record_lost(service, session_id, &session, LostReason::Exited)
}

fn mark_resumable(
    service: &Service,
    session_id: &SessionId,
    session: &LocalSession,
) -> Result<bool> {
    if session.resumable {
        return Ok(false);
    }
    let mut marked = false;
    update_runtime(service.local(), service.vault(), |runtime| {
        if let Some(record) = runtime.sessions.get_mut(session_id)
            && record.pid == session.pid
            && record.process_start == session.process_start
            && !record.resumable
            && !record.lost
        {
            record.resumable = true;
            marked = true;
        }
        Ok(())
    })?;
    Ok(marked)
}

fn last_reports_by_session(read: &TickRead<'_>) -> BTreeMap<SessionId, UtcTime> {
    read.fresh()
        .map(|fresh| {
            fresh
                .state
                .projects
                .values()
                .flat_map(|project| project.sessions.iter())
                .map(|(id, session)| (id.clone(), session.last_event_ts))
                .collect()
        })
        .unwrap_or_default()
}

fn deliver_pending(
    service: &Service,
    runtime: &RuntimeState,
    read: &TickRead<'_>,
    tick: UtcTime,
) -> Result<Pass> {
    let settled = std::mem::take(
        &mut *service
            .steward_memo()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
    .settled;
    let settle = |settled: SettledPass| {
        service
            .steward_memo()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .settled = Some(settled);
    };
    if let Some(settled) = settled
        && settled.stands(service, runtime, tick)
    {
        settle(settled);
        return Ok(Pass::default());
    }
    let mut pass = Pass::default();
    let Some(fresh) = read.fresh() else {
        return Ok(pass);
    };
    let mut projects: BTreeSet<ProjectSlug> = BTreeSet::new();
    for session in runtime.sessions.values() {
        projects.insert(session.project.clone());
    }
    let now = SystemClock.now();
    for project in projects {
        let Ok(project_state) = service.project(fresh, &project) else {
            continue;
        };
        for decision in project_state.decisions.values() {
            let Ok(Some(packet)) = service.decision_packet(fresh, &project, &decision.id) else {
                continue;
            };
            if !matches!(packet.kind, PacketKind::Answer | PacketKind::Pivot) {
                continue;
            }
            let affected = if packet.kind == PacketKind::Pivot {
                crate::reduce::assumptions::pivot_recipients(project_state, &decision.id)
            } else {
                Vec::new()
            };
            let targets: Vec<(SessionId, LocalSession)> = if affected.is_empty() {
                Audience::of_answer(project_state, decision)
                    .map(|audience| recipients(runtime, &audience, &packet))
                    .unwrap_or_default()
            } else {
                affected
                    .into_iter()
                    .filter_map(|id| {
                        let record = runtime.sessions.get(&id)?;
                        addressable(record).then(|| (id, record.clone()))
                    })
                    .collect()
            };
            for (session_id, session) in targets {
                deliver_one(
                    service,
                    runtime,
                    &project,
                    &packet,
                    &decision.applied_sessions,
                    &session_id,
                    &session,
                    now,
                    &mut pass,
                )?;
            }
        }
        let serves = |session: &LocalSession| {
            session.project == project
                && session.harness == Harness::Codex
                && !session.lost
                && !session.sealed
        };
        if !runtime.sessions.values().any(serves) {
            continue;
        }
        let mut reviews: Vec<(SessionId, InboxPacket)> = owned_review_packets(
            project_state,
            &fresh.events,
            &fresh.resolution.order_index,
            &project,
            None,
            None,
        );
        reviews.sort_by(|(left_owner, left), (right_owner, right)| {
            (left_owner, left.created_at.canonical(), left.id.as_str()).cmp(&(
                right_owner,
                right.created_at.canonical(),
                right.id.as_str(),
            ))
        });
        for (session_id, packet) in &reviews {
            let Some(session) = runtime.sessions.get(session_id).filter(|s| serves(s)) else {
                continue;
            };
            deliver_one(
                service,
                runtime,
                &project,
                packet,
                &[],
                session_id,
                session,
                now,
                &mut pass,
            )?;
        }
    }
    if pass.transports == 0
        && let Some(cursor) = fresh.source_digest.clone()
    {
        settle(SettledPass {
            cursor,
            at: tick,
            sessions: runtime.sessions.clone(),
            delivery_attempts: runtime.delivery_attempts.clone(),
        });
    }
    Ok(pass)
}

#[allow(clippy::too_many_arguments)]
fn deliver_one(
    service: &Service,
    runtime: &RuntimeState,
    project: &ProjectSlug,
    packet: &InboxPacket,
    applied: &[SessionId],
    session_id: &SessionId,
    session: &LocalSession,
    now: crate::model::UtcTime,
    pass: &mut Pass,
) -> Result<()> {
    if session.harness != Harness::Codex {
        return Ok(());
    }
    let key = format!("{}:{}", packet.id.as_str(), session_id.as_str());
    if runtime.delivery_attempts.contains_key(&key) {
        return Ok(());
    }
    if applied.contains(session_id) {
        return Ok(());
    }
    let already_queued = runtime.delivery_attempts.values().any(|attempt| {
        attempt.packet == packet.id
            && attempt
                .queued
                .as_ref()
                .is_some_and(|queued| queued.thread_id == session.harness_session_id)
    });
    if already_queued {
        return Ok(());
    }
    let adapter = CodexAdapter::new(
        service.codex_binary()?,
        session.harness_session_id.clone(),
        service.command_prefix(project, session_id),
    );
    pass.transports = pass.transports.saturating_add(1);
    match adapter.deliver(packet) {
        Ok(TransportResult::Queued(outcome)) => {
            service.mark_delivered_with(
                project,
                session_id,
                std::slice::from_ref(packet),
                DeliveredOutcome::Accepted,
                Some(&outcome),
            )?;
            pass.delivered = pass.delivered.saturating_add(1);
            pass.queued.push(QueuedReport {
                session: session_id.clone(),
                packet: packet.id.clone(),
                thread_id: outcome.thread_id.clone(),
                message_id: outcome.message_id.clone(),
                status: match outcome.resume_status {
                    crate::adapters::ResumeStatus::WarningWaitingForResume => {
                        "queued_waiting_for_resume".to_owned()
                    }
                    crate::adapters::ResumeStatus::RequestedUnconfirmed => "queued".to_owned(),
                },
                detail: match outcome.resume_status {
                    crate::adapters::ResumeStatus::WarningWaitingForResume => {
                        "queued, applies when the session resumes".to_owned()
                    }
                    crate::adapters::ResumeStatus::RequestedUnconfirmed => {
                        "queued; continuation unconfirmed".to_owned()
                    }
                },
            });
        }
        Ok(TransportResult::Uncertain(_)) => {
            persist_uncertain(service, project, session_id, packet, now)?;
        }
        Ok(_) => {}
        Err(_) => {}
    }
    Ok(())
}

fn recipients(
    runtime: &RuntimeState,
    audience: &Audience,
    packet: &InboxPacket,
) -> Vec<(SessionId, LocalSession)> {
    runtime
        .sessions
        .iter()
        .filter(|(id, session)| {
            session.project == packet.project && addressable(session) && audience.includes(id)
        })
        .map(|(id, session)| (id.clone(), session.clone()))
        .collect()
}

fn addressable(session: &LocalSession) -> bool {
    if !session.lost && !session.sealed {
        return true;
    }
    session.harness == Harness::Codex && !session.harness_session_id.trim().is_empty()
}

fn persist_uncertain(
    service: &Service,
    _project: &ProjectSlug,
    session: &SessionId,
    packet: &InboxPacket,
    now: crate::model::UtcTime,
) -> Result<()> {
    let key = format!("{}:{}", packet.id.as_str(), session.as_str());
    update_runtime(service.local(), service.vault(), |runtime| {
        runtime.delivery_attempts.insert(
            key.clone(),
            DeliveryAttempt {
                packet: packet.id.clone(),
                session: session.clone(),
                outcome: "uncertain".to_owned(),
                delivered_at: now,
                event: None,
                reserved: None,
                queued: None,
                via: None,
            },
        );
        Ok(())
    })?;
    Ok(())
}
