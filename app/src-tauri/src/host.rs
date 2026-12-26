use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use agendar_core::error::{AgendarError, ErrorCode};
use agendar_core::guard::{
    AnswerDenial, AnswerRequest, AnswerStage, Choice, Refusal, ReviewDenial, Surface, answer_guard,
    answer_stage, check_answer, check_review, current_receipt, find_decision, same_as_effective,
};
use agendar_core::index::Index;
use agendar_core::index::query::recent_project_events;
use agendar_core::model::{
    BlobExt, BlobRef, CheckResult, Confidence, CriterionId, DecisionState, Event, EventId,
    EventPayload, EvidenceObserved, Harness, HostId, NeedsKind, ObservationMethod, OptionId,
    PlanFeature, PolicySet, ProjectDeclared, ProjectSlug, ProjectState, ReceiptSource,
    RescueAction, Reversibility, ReviewVerdict, RuleSet, Sha256, State, UtcTime,
};
use agendar_core::reduce::activity;
use agendar_core::reduce::stats as project_stats;
use agendar_core::runtime::checks::{self as check_runtime, CheckProfile};
use agendar_core::runtime::install::{
    HookSet, home_dir, install_claude_hook_set, install_claude_hooks, install_path_link,
    plan_claude_hook_set, plan_claude_hooks, plan_path_link,
};
use agendar_core::runtime::local_state::normalize_lexical_path;
use agendar_core::runtime::{Config, LocalPaths, VaultWatch};
use agendar_core::service::{Fresh, Service};
use agendar_core::vault::blobs::{put_blob, read_blob};
use agendar_core::vault::{Clock as _, Vault};

use crate::error::{ApiResult, AppError};
use crate::guard::{
    self, Guard, PreparedToken, TokenStore, effective_risk, new_notice_id, new_request_id,
    new_token, receipt_preview,
};
use crate::notifications::{self, Availability, NoticeSink, NoticeSpec};
use crate::preferences::Preferences;
use crate::projection;
use crate::ui::Ui;

pub mod icloud;
mod mail;
mod mail_file;
mod report_open;
mod updates;
mod uploads;
mod wake;

#[cfg(test)]
mod lock_tests;

pub trait WallClock: Send + Sync {
    fn now(&self) -> UtcTime;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemWallClock;

impl WallClock for SystemWallClock {
    fn now(&self) -> UtcTime {
        agendar_core::vault::SystemClock.now()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeAction {
    Open,
    Choose(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Live,
    Late,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeOutcome {
    Focused { item_id: String, sequence: u64 },
    Answered { duplicate: bool },
    Routed { item_id: String, status: String },
    Unknown,
}

#[derive(Debug, Clone)]
struct JournalEntry {
    command: String,
    digest: Sha256,
    data: Value,
}

#[derive(Debug, Clone)]
struct RequestEntry {
    command: &'static str,
    digest: Sha256,
    data: Value,
}

#[derive(Debug, Clone)]
struct NoticeChoice {
    token: String,
    request_id: String,
    label: String,
}

#[derive(Debug, Clone)]
struct NoticeBinding {
    item_id: String,
    project: ProjectSlug,
    choices: Vec<NoticeChoice>,
    answered: bool,
    withdrawn: bool,
}

#[derive(Debug, Clone)]
struct MediaToken {
    project: ProjectSlug,
    blob: BlobRef,
    mime: String,
    expires_at: UtcTime,
}

#[derive(Debug, Default)]
struct Navigation {
    epoch: String,
    next_sequence: u64,
    focus: Option<Value>,
}

struct Inner {
    config: Config,
    preferences: Preferences,
    service: Option<std::sync::Arc<Service>>,
    open_error: Option<AgendarError>,
    tokens: TokenStore,
    journal: BTreeMap<String, JournalEntry>,
    notices: BTreeMap<String, NoticeBinding>,
    notice_dedupe: BTreeSet<String>,
    progress_marks: Option<BTreeMap<ProjectSlug, notifications::ProgressMark>>,
    navigation: Navigation,
    media_tokens: BTreeMap<String, MediaToken>,
    requests: BTreeMap<String, RequestEntry>,
    epoch: String,
    seen_events: BTreeSet<EventId>,
    previous_state: Option<State>,
    unblocked: BTreeSet<String>,
    releases: BTreeMap<EventId, Vec<String>>,
    hydrated: bool,
}

pub struct Host {
    exports: Mutex<Vec<tempfile::TempDir>>,
    data_root: PathBuf,
    clock: std::sync::Arc<dyn WallClock>,
    ui: std::sync::Arc<dyn Ui>,
    sink: std::sync::Arc<dyn NoticeSink>,
    inner: Mutex<Inner>,
    service_slot: Mutex<Option<std::sync::Arc<Service>>>,
    shutdown: AtomicBool,
    usage: Mutex<agendar_core::runtime::usage::UsageScanner>,
    usage_view: Mutex<LocalUsageSnapshot>,
    prices: Mutex<Option<std::sync::Arc<agendar_core::pricing::Pricer>>>,
    update_checking: AtomicBool,
    update_error: Mutex<Option<String>>,
    uploads: uploads::Uploads,
    after_append: Mutex<Option<AppendHook>>,
    before_tick: Mutex<Option<TickHook>>,
    before_publish: Mutex<Option<TickHook>>,
    publish_due: Mutex<bool>,
    publish_wake: Condvar,
    tick_gate: Mutex<()>,
    peer_dirty: Mutex<Option<std::sync::Arc<AtomicU64>>>,
}

const PUBLISH_LOCK_WAIT: Duration = Duration::from_secs(1);

pub type AppendHook = std::sync::Arc<dyn Fn() + Send + Sync>;

pub type TickHook = std::sync::Arc<dyn Fn() + Send + Sync>;

fn recover_index(service: &Service) {
    let _ = agendar_core::index::open_index_recovering(service.local(), service.vault());
}

impl Host {
    pub fn new(
        data_root: impl AsRef<Path>,
        clock: std::sync::Arc<dyn WallClock>,
        ui: std::sync::Arc<dyn Ui>,
        sink: std::sync::Arc<dyn NoticeSink>,
    ) -> ApiResult<Self> {
        let local = LocalPaths::new(data_root).map_err(AppError::from)?;
        let data_root = local.data_root().to_path_buf();
        let config = Config::load_or_default(&data_root).map_err(AppError::from)?;
        let preferences = Preferences::load(&data_root).unwrap_or_default();
        crate::preferences::set_active_lang(crate::preferences::Lang::resolve(
            &preferences.language,
        ));
        let mut service = None;
        let mut open_error = None;
        if let Some(vault) = &config.vault {
            match Service::open(Path::new(vault), &data_root) {
                Ok(mut opened) => {
                    apply_bundled_cli(&mut opened);
                    recover_index(&opened);
                    service = Some(std::sync::Arc::new(opened));
                }
                Err(error) => open_error = Some(error),
            }
        }
        let usage =
            agendar_core::runtime::usage::UsageScanner::open(&data_root).unwrap_or_default();
        let host = Self {
            exports: Mutex::default(),
            data_root,
            clock,
            ui,
            sink,
            service_slot: Mutex::new(service.clone()),
            inner: Mutex::new(Inner {
                config,
                preferences,
                service,
                open_error,
                tokens: TokenStore::default(),
                journal: BTreeMap::new(),
                notices: BTreeMap::new(),
                notice_dedupe: BTreeSet::new(),
                progress_marks: None,
                navigation: Navigation {
                    epoch: ulid::Ulid::generate().to_string(),
                    next_sequence: 0,
                    focus: None,
                },
                media_tokens: BTreeMap::new(),
                requests: BTreeMap::new(),
                epoch: ulid::Ulid::generate().to_string(),
                seen_events: BTreeSet::new(),
                previous_state: None,
                unblocked: BTreeSet::new(),
                releases: BTreeMap::new(),
                hydrated: false,
            }),
            shutdown: AtomicBool::new(false),
            usage: Mutex::new(usage),
            usage_view: Mutex::new(LocalUsageSnapshot::default()),
            prices: Mutex::new(None),
            update_checking: AtomicBool::new(false),
            update_error: Mutex::new(None),
            uploads: uploads::Uploads::new(),
            after_append: Mutex::new(None),
            before_tick: Mutex::new(None),
            before_publish: Mutex::new(None),
            publish_due: Mutex::new(false),
            publish_wake: Condvar::new(),
            tick_gate: Mutex::new(()),
            peer_dirty: Mutex::new(None),
        };
        if host.notifications_consented() {
            host.sink.start();
        }
        Ok(host)
    }

    #[doc(hidden)]
    pub fn set_after_append(&self, hook: Option<AppendHook>) {
        *self
            .after_append
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
    }

    #[doc(hidden)]
    pub fn set_before_tick(&self, hook: Option<TickHook>) {
        *self
            .before_tick
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
    }

    #[doc(hidden)]
    pub fn set_before_publish(&self, hook: Option<TickHook>) {
        *self
            .before_publish
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
    }

    pub fn set_peer_dirty(&self, handle: Option<std::sync::Arc<AtomicU64>>) {
        *self
            .peer_dirty
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = handle;
    }

    fn signal_peer_dirty(&self) {
        if let Some(handle) = self
            .peer_dirty
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
        {
            handle.fetch_add(1, Ordering::Release);
        }
    }

    fn appended(&self) {
        self.signal_peer_dirty();
        let hook = self
            .after_append
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn request_publish(&self) {
        *self.due() = true;
        self.publish_wake.notify_all();
        self.uploads_committed();
    }

    fn due(&self) -> std::sync::MutexGuard<'_, bool> {
        self.publish_due
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn wait_for_publish(&self, timeout: Duration) -> bool {
        let due = self.due();
        let (due, _) = self
            .publish_wake
            .wait_timeout_while(due, timeout, |due| !*due && !self.is_shutdown())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *due && !self.is_shutdown()
    }

    pub fn publish_pending(&self) -> bool {
        if self.is_shutdown() || !*self.due() {
            return true;
        }
        let hook = self
            .before_publish
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook();
        }
        self.tick("local", Some(Instant::now() + PUBLISH_LOCK_WAIT))
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn service_cloned(&self) -> Option<std::sync::Arc<Service>> {
        self.service_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_service(&self, inner: &mut Inner, service: std::sync::Arc<Service>) {
        *self
            .service_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(service.clone());
        inner.service = Some(service);
    }

    fn reload_config(&self, inner: &mut Inner) {
        if let Ok(config) = Config::load_or_default(&self.data_root) {
            inner.config = config;
        }
    }

    fn publish(
        &self,
        inner: &mut Inner,
        state: &State,
        events: &[Event],
        generation: u64,
        now: UtcTime,
        hint: &str,
    ) -> Value {
        let unblocks = unblock_events(inner, state);
        let changed = changed_event(inner, state, events, generation, now, hint);
        remember(inner, state, events, false);
        self.ui.emit_changed(&changed);
        self.report_attention(inner, state);
        for unblock in unblocks {
            self.ui.emit_unblock(&unblock);
        }
        changed
    }

    fn hydrate(&self, inner: &mut Inner, state: &State, events: &[Event]) {
        for project in state.projects.values() {
            for id in project.points.keys() {
                inner.notice_dedupe.insert(format!("point:{id}:new"));
            }
        }
        remember(inner, state, events, true);
        self.report_attention(inner, state);
    }

    fn report_attention(&self, inner: &Inner, state: &State) {
        let now = self.clock.now();
        let extra_local = self.local_unvaulted_working_count(inner, state, now);
        self.ui.attention(
            needs_count(state, &inner.preferences),
            working_count(state) + extra_local,
            project_count(state),
        );
    }

    fn local_unvaulted_working_count(&self, inner: &Inner, state: &State, now: UtcTime) -> usize {
        use agendar_core::runtime::presence;
        let in_vault: BTreeSet<&str> = state
            .projects
            .values()
            .filter(|project| !project.summary.archived)
            .flat_map(|project| project.observed_agents.iter())
            .map(|agent| agent.observer_key.as_str())
            .collect();
        presence::untracked(&presence::load(&self.data_root), &local_runtime(inner), now)
            .into_iter()
            .filter(|(_, agent)| agent.state == presence::PresenceState::Working)
            .filter(|(key, _)| !in_vault.contains(presence::observer_key(key).as_str()))
            .count()
    }

    pub fn cancel(&self) {
        self.shutdown.store(true, Ordering::Release);
        let mut inner = self.lock();
        inner.tokens.clear();
        inner.media_tokens.clear();
        self.sink.shutdown();
        drop(inner);
        let _due = self.due();
        self.publish_wake.notify_all();
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    pub fn notifications_consented(&self) -> bool {
        self.lock().preferences.notifications
    }

    fn fresh_state(&self, inner: &Inner, now: UtcTime) -> ApiResult<(State, u64)> {
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(inner))?;
        let fresh = service.refresh(now, false).map_err(AppError::from)?;
        Ok((fresh.state, fresh.generation))
    }

    fn fresh_read(&self, inner: &Inner, now: UtcTime) -> ApiResult<Fresh> {
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(inner))?;
        service.refresh(now, false).map_err(AppError::from)
    }

    fn fresh_state_with_events(
        &self,
        inner: &mut Inner,
        now: UtcTime,
    ) -> ApiResult<(State, Vec<agendar_core::model::Event>, u64)> {
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(inner))?
            .clone();
        let deadline = service.has_committed_read().then(Instant::now);
        let fresh = service
            .refresh_until(now, false, deadline)
            .map_err(AppError::from)?;
        Ok((fresh.state, fresh.events, fresh.generation))
    }

    fn local_proposals(&self, inner: &Inner) -> BTreeMap<String, Vec<Value>> {
        inner
            .service
            .as_ref()
            .and_then(|service| check_runtime::proposals(service.local(), service.vault()).ok())
            .unwrap_or_default()
    }

    pub fn get_snapshot(&self) -> ApiResult<Value> {
        let mut inner = self.lock();
        self.reload_config(&mut inner);
        let now = self.clock.now();
        let Fresh {
            index,
            state,
            events,
            generation,
            ..
        } = self.fresh_read(&inner, now)?;
        let waiting = inner
            .service
            .as_ref()
            .map(|service| service.waiting_asks(now))
            .unwrap_or_default();
        let usage_snap = self.usage_snapshot();
        let local_host = inner.service.as_ref().map(|service| service.host().clone());
        let activity = project_extras_all(
            &index,
            &state,
            now,
            &waiting,
            &usage_snap,
            local_host.as_ref(),
        );
        let source_notes =
            agendar_core::index::query::source_diagnostics(&index).unwrap_or_default();
        drop(index);
        inner.open_error = None;
        if !inner.hydrated {
            self.hydrate(&mut inner, &state, &events);
            inner.hydrated = true;
        }
        self.reconcile_notifications(&mut inner, &state, now);
        let needs = projection::all_needs(&state);
        let brief = projection::brief(&state, &events, inner.preferences.last_looked_at, now);
        let mut state_value = projection::state_value(&state)?;
        projection::attach_check_proposals(&mut state_value, &self.local_proposals(&inner));
        projection::attach_activity(&mut state_value, &activity);
        let mut local = self.local_status(&inner, now);
        if !source_notes.is_empty()
            && let Value::Object(object) = &mut local
        {
            object.insert("health".to_owned(), json!("degraded"));
            object.insert("diagnostics".to_owned(), json!(source_notes));
        }
        let presence = self.presence_rows(&inner, &state, now);
        let preferences = inner.preferences.view();
        let update = self.update_view(inner.preferences.update_check);
        let navigation_epoch = inner.navigation.epoch.clone();
        let epoch = inner.epoch.clone();
        let notification_focus = inner.navigation.focus.clone();
        let mut snapshot = json!({
            "v": 1,
            "epoch": epoch,
            "navigation_epoch": navigation_epoch,
            "generation": generation,
            "state": state_value,
            "needs": needs,
            "brief": brief,
            "local": local,
            "presence": presence,
            "preferences": preferences,
            "update": update,
        });
        if let Some(focus) = notification_focus
            && let Value::Object(object) = &mut snapshot
        {
            object.insert("notification_focus".to_owned(), focus);
        }
        Ok(snapshot)
    }

    pub fn get_project(&self, request: &Value) -> ApiResult<Value> {
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let service = {
            let inner = self.lock();
            inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?
                .clone()
        };
        let now = self.clock.now();
        let fresh = service.refresh(now, false).map_err(AppError::from)?;
        let project_state = fresh.state.projects.get(&project).ok_or_else(|| {
            AppError::new(ErrorCode::NotFound.as_str(), "Project was not found.")
                .with_hint("Check the project slug.")
        })?;
        let mut project_value = projection::project_value(project_state)?;
        projection::attach_project_check_proposals(
            &mut project_value,
            &check_runtime::proposals(service.local(), service.vault()).unwrap_or_default(),
        );
        let waiting = service.waiting_asks(now);
        let usage_snap = self.usage_snapshot();
        let extras = project_extras(
            &fresh.index,
            project_state,
            now,
            &waiting,
            &usage_snap,
            Some(service.host()),
        );
        projection::attach_project_activity(&mut project_value, &extras);
        Ok(json!({
            "project": project_value,
            "graph": projection::graph(project_state),
        }))
    }

    pub fn search(&self, request: &Value) -> ApiResult<Value> {
        let text = request
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let inner = self.lock();
        let now = self.clock.now();
        let (state, _) = self.fresh_state(&inner, now)?;
        let mut needs = Vec::new();
        for (slug, project) in &state.projects {
            let policy = project.policy.revision.clone();
            for need in &project.needs_you {
                if projection::matches(
                    text,
                    &[
                        need.question.as_str(),
                        slug.as_str(),
                        need.node.as_ref().map_or("", |node| node.as_str()),
                    ],
                ) {
                    let decision = project.decisions.get(&need.source);
                    let mut value = serde_json::to_value(need).unwrap_or(Value::Null);
                    if let Value::Object(object) = &mut value {
                        object.insert(
                            "revision".to_owned(),
                            json!(projection::need_revision(need, decision, &policy)),
                        );
                    }
                    needs.push(value);
                }
            }
        }
        needs.sort_by(|left, right| {
            right
                .get("score_x2")
                .and_then(Value::as_u64)
                .cmp(&left.get("score_x2").and_then(Value::as_u64))
        });
        let projects: Vec<Value> = state
            .projects
            .values()
            .filter(|project| {
                projection::matches(
                    text,
                    &[
                        project.summary.slug.as_str(),
                        project.summary.title.as_str(),
                        project.summary.brief.as_str(),
                    ],
                )
            })
            .filter_map(|project| serde_json::to_value(&project.summary).ok())
            .collect();
        Ok(json!({"needs": needs, "projects": projects}))
    }

    fn local_status(&self, inner: &Inner, now: UtcTime) -> Value {
        let host = inner
            .service
            .as_ref()
            .map(|service| service.host().as_str().to_owned())
            .unwrap_or_default();
        let vault_id = inner
            .service
            .as_ref()
            .map(|service| service.vault().id().as_str().to_owned())
            .unwrap_or_default();
        let mut capabilities = Vec::new();
        if let Some(service) = inner.service.as_ref() {
            for harness in [Harness::ClaudeCode, Harness::Generic] {
                let capability = service.capabilities_for(harness);
                capabilities.push(json!({
                    "harness": harness,
                    "running": capability.running,
                    "ended_turn": capability.ended_turn,
                    "new_session": capability.new_session,
                    "queue_supported": capability.queue_supported,
                    "automatic_wake": capability.automatic_wake,
                    "detail": capability.detail,
                }));
            }
        }
        let consented = inner.preferences.notifications;
        let capability = if consented {
            self.sink.capability()
        } else {
            Availability::Unknown
        };
        let notifications = if !consented {
            "unknown"
        } else {
            match capability {
                Availability::Available => "granted",
                Availability::Unavailable => {
                    if self
                        .sink
                        .reason()
                        .is_some_and(|reason| reason.contains("denied"))
                    {
                        "denied"
                    } else {
                        "unknown"
                    }
                }
                Availability::Unknown => "unknown",
            }
        };
        let mut actions = json!({"availability": capability.as_str()});
        if let Some(reason) = self.sink.reason()
            && let Value::Object(object) = &mut actions
        {
            object.insert("reason".to_owned(), json!(reason));
        }
        let mut status = json!({
            "vault_id": vault_id,
            "host": host,
            "received_at": now,
            "health": "healthy",
            "diagnostics": [],
            "capabilities": capabilities,
            "notifications": notifications,
            "notification_actions": actions,
        });
        if let Some(error) = self.sink.last_error()
            && let Value::Object(object) = &mut status
        {
            object.insert("notification_error".to_owned(), json!(error));
        }
        if let Some(upload) = self.upload_view()
            && let Value::Object(object) = &mut status
        {
            object.insert("upload".to_owned(), upload);
        }
        status
    }

    pub fn bindings(&self) -> ApiResult<Value> {
        let (cli, home) = config_cli_path()?;
        let seen = self.last_seen_by_harness();
        let mut bindings =
            serde_json::to_value(agendar_core::runtime::install::bindings(&cli, &home))
                .map_err(|error| AppError::new(ErrorCode::Io.as_str(), error.to_string()))?;
        if let Value::Array(rows) = &mut bindings {
            for row in rows {
                let harness = row
                    .get("harness")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let (Some(harness), Value::Object(object)) = (harness, row)
                    && let Some(ts) = seen.get(&harness)
                {
                    object.insert("last_seen".to_owned(), json!(ts));
                }
            }
        }
        Ok(json!({
            "bindings": bindings,
            "cli_path": cli.to_string_lossy(),
        }))
    }

    pub fn last_seen_by_harness(&self) -> BTreeMap<String, UtcTime> {
        let inner = self.lock();
        let Some(service) = inner.service.as_ref() else {
            return BTreeMap::new();
        };
        let Ok(fresh) = service.refresh(self.clock.now(), true) else {
            return BTreeMap::new();
        };
        let host = service.host().clone();
        let mut seen: BTreeMap<String, UtcTime> = BTreeMap::new();
        for session in fresh
            .state
            .projects
            .values()
            .flat_map(|project| project.sessions.values())
            .filter(|session| session.host == host)
        {
            let Some(harness) = serde_json::to_value(session.harness)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
            else {
                continue;
            };
            let newer = seen
                .get(&harness)
                .is_none_or(|known| session.last_event_ts > *known);
            if newer {
                seen.insert(harness, session.last_event_ts);
            }
        }
        seen
    }

    pub fn set_binding(&self, request: &Value) -> ApiResult<Value> {
        let action = required_str(request, "action")?;
        let (cli, home) = config_cli_path()?;
        if action == "bind_all" {
            let results = agendar_core::runtime::install::bind_all(&cli, &home, false, false);
            let mut data = self.bindings()?;
            data["results"] = serde_json::to_value(results)
                .map_err(|error| AppError::new(ErrorCode::Io.as_str(), error.to_string()))?;
            return Ok(data);
        }
        let harness: agendar_core::model::Harness = serde_json::from_value(
            request
                .get("harness")
                .cloned()
                .ok_or_else(|| AppError::validation("/harness", "harness is required."))?,
        )
        .map_err(|error| AppError::validation("/harness", format!("Unknown harness: {error}.")))?;
        let binding = match action {
            "bind" => agendar_core::runtime::install::bind(harness, &cli, &home),
            "unbind" => agendar_core::runtime::install::unbind(harness, &cli, &home),
            _ => {
                return Err(AppError::validation(
                    "/action",
                    "action must be bind, unbind or bind_all.",
                ));
            }
        }
        .map_err(AppError::from)?;
        Ok(json!({"binding": binding}))
    }

    pub fn skill(&self, request: &Value) -> ApiResult<Value> {
        use agendar_core::runtime::skill;
        let install = match required_str(request, "action")? {
            "status" => false,
            "install" => true,
            _ => {
                return Err(AppError::validation(
                    "/action",
                    "action must be status or install.",
                ));
            }
        };
        let cli = bundled_cli_path()?;
        let printed = std::process::Command::new(&cli)
            .args(["skill", "print"])
            .output()
            .map_err(|error| AppError::new(ErrorCode::Io.as_str(), error.to_string()))?;
        if !printed.status.success() || printed.stdout.is_empty() {
            return Err(AppError::new(
                ErrorCode::Io.as_str(),
                "The bundled agendar CLI did not print its skill.",
            ));
        }
        let source = skill::SkillSource {
            bytes: &printed.stdout,
            version: env!("CARGO_PKG_VERSION"),
        };
        let local =
            agendar_core::runtime::LocalPaths::new(self.data_root()).map_err(AppError::from)?;
        let home = agendar_core::runtime::install::home_dir().map_err(AppError::from)?;
        let report = if install {
            skill::install_skill(source, local.data_root(), &home, false)
        } else {
            skill::skill_status(source, local.data_root(), &home)
        }
        .map_err(AppError::from)?;
        Ok(json!({"skill": report}))
    }

    pub fn test_notice(&self) -> ApiResult<Value> {
        self.sink.refresh();
        let sound = self.lock().preferences.notification_sound;
        let spec = NoticeSpec {
            id: new_notice_id(),
            title: "Agendar".to_owned(),
            body: "Test notification: if you can see this, notifications work.".to_owned(),
            choices: Vec::new(),
            project: String::new(),
            item_id: "test".to_owned(),
            sound,
        };
        Ok(match self.sink.show(&spec) {
            Ok(()) => json!({"sent": true}),
            Err(error) => json!({"sent": false, "error": error}),
        })
    }

    pub fn prepare_answer(&self, surface: &str, request: &Value) -> ApiResult<Value> {
        let ask_id = EventId::parse(required_str(request, "ask_id")?).map_err(AppError::from)?;
        let option_id =
            OptionId::parse(required_str(request, "option_id")?).map_err(AppError::from)?;
        let expected_revision = Sha256::parse(required_str(request, "expected_decision_revision")?)
            .map_err(AppError::from)?;
        let expected_receipt = optional_str(request, "expected_receipt")
            .map(EventId::parse)
            .transpose()
            .map_err(AppError::from)?;

        let mut inner = self.lock();
        let now = self.clock.now();
        let (state, _) = self.fresh_state(&inner, now)?;
        let (project, decision) = find_decision(&state, &ask_id).ok_or_else(|| {
            AppError::new(ErrorCode::NotFound.as_str(), "Decision was not found.")
                .with_hint("Refresh the board.")
        })?;
        let project_state = &state.projects[project];
        let stage = answer_stage(
            project_state,
            decision,
            if surface == "main" {
                Surface::App
            } else {
                Surface::Notification
            },
        )
        .map_err(|_| {
            AppError::new(
                ErrorCode::StaleAnswer.as_str(),
                "This decision was already answered or closed.",
            )
            .with_hint("Refresh the current card.")
        })?;
        let revision = projection::decision_revision(
            project,
            decision,
            &state.projects[project].policy.revision,
        );
        if revision != expected_revision {
            return Err(stale_answer());
        }
        if decision.effective_receipt != expected_receipt {
            return Err(stale_answer());
        }
        let own_answer = if option_id.as_str() == agendar_core::model::OWN_OPTION {
            if surface != "main" {
                return Err(AppError::forbidden(
                    "An answer in your own words is written in the main window.",
                ));
            }
            let text = optional_str(request, "own_answer")
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| AppError::validation("/own_answer", "Write your answer first."))?;
            if text.chars().count() > agendar_core::model::OWN_ANSWER_MAX {
                return Err(AppError::validation(
                    "/own_answer",
                    format!(
                        "Keep your answer within {} characters.",
                        agendar_core::model::OWN_ANSWER_MAX
                    ),
                ));
            }
            Some(text.to_owned())
        } else {
            None
        };
        let chosen = match &own_answer {
            Some(text) => decision.card.own_option(text),
            None => decision
                .card
                .options
                .iter()
                .find(|option| option.id == option_id)
                .cloned()
                .ok_or_else(|| {
                    AppError::validation(
                        "/option_id",
                        "The option does not belong to this decision.",
                    )
                })?,
        };
        let changing = matches!(stage, AnswerStage::Change { .. });
        if changing
            && same_as_effective(
                project_state,
                decision,
                match &own_answer {
                    Some(text) => Choice::Own(text),
                    None => Choice::Option(&chosen.id),
                },
            )
        {
            return Err(AppError::new(
                ErrorCode::StaleAnswer.as_str(),
                "This is already the answer.",
            )
            .with_hint("Choose a different option to change it."));
        }
        let risk = effective_risk(&decision.card);
        let guard = answer_guard(project_state, decision);
        if surface == "popover"
            && (guard != Guard::Easy
                || chosen.id != decision.card.recommended.option
                || !matches!(
                    decision.card.recommended.confidence,
                    Confidence::Med | Confidence::High
                ))
        {
            return Err(AppError::forbidden(
                "The popover may only prepare the current easy med/high recommendation.",
            ));
        }
        let recommended = chosen.id == decision.card.recommended.option
            && matches!(
                decision.card.recommended.confidence,
                Confidence::Med | Confidence::High
            );
        let explicit_choice = (guard == Guard::Easy && !recommended) || own_answer.is_some();
        let receipt = receipt_preview(decision, &chosen);
        let token = new_token();
        let expires_at = now.add_millis(guard::TOKEN_TTL_S * 1_000);
        inner.tokens.insert(
            token.clone(),
            PreparedToken {
                surface: surface.to_owned(),
                ask: ask_id,
                option: chosen.id.clone(),
                revision,
                receipt: decision.effective_receipt.clone(),
                label: chosen.label.clone(),
                risk,
                guard,
                explicit_choice,
                expires_at,
                used: false,
                notice_id: None,
                request_id: None,
                own_answer,
            },
        );
        Ok(guard::prepare_data(
            token,
            expires_at,
            risk,
            chosen.label,
            receipt,
            guard,
        ))
    }

    pub fn answer_decision(&self, surface: &str, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?;
        EventId::parse(request_id).map_err(AppError::from)?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let token = required_str(request, "token")?.to_owned();
        let echo = required_str(request, "echo_label")?.to_owned();
        let done_when = parse_done_when(request.get("done_when"))?;
        let expected_eta = parse_eta_field(request.get("expected_eta"))?;

        let mut inner = self.lock();
        if let Some(entry) = inner.journal.get(request_id) {
            if entry.command == "answer_decision" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let data =
            self.commit_answer(&mut inner, surface, &token, &echo, done_when, expected_eta)?;
        inner.journal.insert(
            request_id.to_owned(),
            JournalEntry {
                command: "answer_decision".to_owned(),
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    fn commit_answer(
        &self,
        inner: &mut Inner,
        surface: &str,
        token_id: &str,
        echo: &str,
        done_when: Option<Vec<agendar_core::model::Criterion>>,
        expected_eta: Option<agendar_core::model::EtaRange>,
    ) -> ApiResult<Value> {
        let now = self.clock.now();
        let token = inner
            .tokens
            .get(token_id)
            .cloned()
            .ok_or_else(stale_answer)?;
        if token.used || token.surface != surface || token.is_expired(now) {
            return Err(stale_answer());
        }
        let (state, before_events, _) = self.fresh_state_with_events(inner, now)?;
        let (_, decision) = find_decision(&state, &token.ask).ok_or_else(stale_answer)?;
        let project_state = state
            .projects
            .values()
            .find(|project| project.decisions.contains_key(&token.ask))
            .ok_or_else(stale_answer)?;
        if decide_receipt(decision) != token.receipt
            || answer_guard(project_state, decision) != token.guard
            || effective_risk(&decision.card) != token.risk
        {
            return Err(stale_answer());
        }
        let checked = check_answer(
            &state,
            &AnswerRequest {
                ask: &token.ask,
                choice: match &token.own_answer {
                    Some(text) => Choice::Own(text),
                    None => Choice::Option(&token.option),
                },
                expected_revision: &token.revision,
                surface: Surface::App,
                echo_label: Some(echo),
            },
        )
        .map_err(answer_denied)?;
        if matches!(checked.stage, AnswerStage::Change { .. }) && token.surface != "main" {
            return Err(stale_answer());
        }
        let project = checked.project;
        if checked.guard == Guard::Easy
            && !token.explicit_choice
            && (checked.chosen.id != decision.card.recommended.option
                || !matches!(
                    decision.card.recommended.confidence,
                    Confidence::Med | Confidence::High
                ))
        {
            return Err(AppError::new(
                ErrorCode::Validation.as_str(),
                "This decision needs an explicit choice; the recommendation is not eligible for one-key approval.",
            )
            .with_hint("Open Agendar and choose an option."));
        }
        let before = state.projects[&project].clone();
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(inner))?;
        let answer = service
            .answer_decision_event(
                &project,
                &token.ask,
                &token.option,
                done_when,
                expected_eta,
                token.own_answer.clone(),
            )
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let event_id = answer.id.clone();
        if let Some(stored) = inner.tokens.get_mut(token_id) {
            stored.used = true;
        }
        for binding in inner.notices.values_mut() {
            if binding
                .choices
                .iter()
                .any(|choice| choice.token == token_id)
            {
                binding.answered = true;
            }
        }
        let after_state = fold_appended(&before_events, &[answer], self.clock.now());
        let after = after_state
            .projects
            .get(&project)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound.as_str(), "Project was not found."))?;
        let receipt = after
            .decisions
            .get(&token.ask)
            .and_then(|decision| decision.effective_receipt.clone())
            .and_then(|receipt| after.receipts.get(&receipt).cloned())
            .ok_or_else(|| {
                AppError::new(
                    ErrorCode::Io.as_str(),
                    "The answer was committed but its receipt is not in the current projection.",
                )
                .retryable(true)
            })?;
        let released = released_nodes(&before, after, &decision.node);
        Ok(json!({
            "event_id": event_id,
            "receipt": receipt,
            "awaiting_ack": true,
            "released": released,
        }))
    }

    pub fn review_delivery(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let delivery_id =
            EventId::parse(required_str(request, "delivery_id")?).map_err(AppError::from)?;
        let expected = Sha256::parse(required_str(request, "expected_delivery_revision")?)
            .map_err(AppError::from)?;
        let verdict = match required_str(request, "verdict")? {
            "accept" => ReviewVerdict::Accept,
            "send_back" => ReviewVerdict::SendBack,
            other => {
                return Err(AppError::validation(
                    "/verdict",
                    format!("Unknown review verdict `{other}`; use accept or send_back."),
                ));
            }
        };
        let reason = optional_str(request, "reason")
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
            .map(str::to_owned);
        let mut comments = crate::anchors::parse_comments(request.get("comments"))?;
        if !comments.is_empty() && verdict != ReviewVerdict::SendBack {
            return Err(AppError::validation(
                "/comments",
                "Comments are only allowed when sending a delivery back.",
            ));
        }
        if verdict == ReviewVerdict::SendBack && reason.is_none() && comments.is_empty() {
            return Err(AppError::validation(
                "/reason",
                "Sending a delivery back requires a reason or a comment.",
            ));
        }
        let save_rule = parse_save_rule(request.get("save_rule"))?;
        if save_rule.is_some() && verdict != ReviewVerdict::SendBack {
            return Err(AppError::validation(
                "/save_rule",
                "save_rule is only allowed when sending a delivery back.",
            ));
        }
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "review_delivery" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let now = self.clock.now();
        let (state, before_events, _) = self.fresh_state_with_events(&mut inner, now)?;
        let checked = check_review(&state, &delivery_id, &expected).map_err(|denial| {
            let stale = |message: &str, hint: &str| {
                AppError::new(ErrorCode::StaleAnswer.as_str(), message).with_hint(hint)
            };
            match denial {
                ReviewDenial::NotFound => {
                    AppError::new(ErrorCode::NotFound.as_str(), "Delivery was not found.")
                        .with_hint("Refresh the project board.")
                }
                ReviewDenial::Changed => stale(
                    "The delivery changed after it was displayed.",
                    "Review the refreshed observation and review frontier.",
                ),
                ReviewDenial::Superseded => stale(
                    "This delivery was superseded by a newer one.",
                    "Review the current delivery.",
                ),
                ReviewDenial::ReceiptNotCurrent => stale(
                    "This delivery's receipt is no longer current.",
                    "Review the delivery against the current receipt.",
                ),
            }
        })?;
        let (project, delivery, causes) = (checked.project, checked.delivery, checked.causes);
        let slug = checked.slug.clone();
        let node = delivery.node.clone();
        let before = project.clone();
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        agendar_core::anchors::resolve_comments(
            service.vault(),
            &slug,
            &delivery.demos,
            &mut comments,
        )
        .map_err(crate::anchors::anchor_error)?;
        let (review, rule_event) = service
            .review_delivery_events(
                &slug,
                &node,
                &delivery_id,
                verdict,
                reason,
                save_rule,
                comments,
                causes,
            )
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let event_id = review.id.clone();
        let rule_id = rule_event.as_ref().map(|rule| rule.id.clone());
        let mut appended = vec![review];
        appended.extend(rule_event);
        let after_state = fold_appended(&before_events, &appended, self.clock.now());
        let released = after_state
            .projects
            .get(&slug)
            .map(|after| released_nodes(&before, after, &node))
            .unwrap_or_default();
        let mut data = json!({
            "event_id": event_id,
            "released": released,
        });
        if let Some(rule_id) = rule_id
            && let Value::Object(object) = &mut data
        {
            object.insert("rule_event".to_owned(), json!(rule_id));
        }
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "review_delivery",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn set_rule(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let expected =
            Sha256::parse(required_str(request, "expected_revision")?).map_err(AppError::from)?;
        let rule = parse_rule(request.get("rule"))?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "set_rule" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let now = self.clock.now();
        let (state, _) = self.fresh_state(&inner, now)?;
        let project_state = state.projects.get(&project).ok_or_else(|| {
            AppError::new(ErrorCode::NotFound.as_str(), "Project was not found.")
                .with_hint("Check the project slug.")
        })?;
        let current = project_state
            .rules
            .iter()
            .find(|state| state.value.rule_id == rule.rule_id)
            .map(|state| state.revision.clone())
            .unwrap_or_else(|| agendar_core::model::rule_revision(&project, &rule.rule_id, None));
        if current != expected {
            return Err(stale_answer());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let event_id = service
            .set_rule(&project, rule, Vec::new())
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({"event_id": event_id});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "set_rule",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn set_policy(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let expected =
            Sha256::parse(required_str(request, "expected_revision")?).map_err(AppError::from)?;
        let policy: PolicySet = serde_json::from_value(
            request
                .get("policy")
                .cloned()
                .ok_or_else(|| AppError::validation("/policy", "policy is required."))?,
        )
        .map_err(|error| AppError::validation("/policy", format!("Invalid policy: {error}.")))?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "set_policy" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let event_id = service
            .set_policy(&project, policy, &expected)
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({"event_id": event_id});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "set_policy",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn update_project(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let expected = parse_expected_fields(request.get("expected_fields"))?;
        let patch: ProjectDeclared = serde_json::from_value(
            request
                .get("patch")
                .cloned()
                .ok_or_else(|| AppError::validation("/patch", "patch is required."))?,
        )
        .map_err(|error| AppError::validation("/patch", format!("Invalid patch: {error}.")))?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "update_project" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let event_id = service
            .update_project(&project, patch, &expected)
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({"event_id": event_id});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "update_project",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn update_feature(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let node = agendar_core::model::NodePath::parse(required_str(request, "node")?)
            .map_err(AppError::from)?;
        let expected = parse_expected_fields(request.get("expected_fields"))?;
        let expected_graph = optional_str(request, "expected_graph_revision")
            .map(Sha256::parse)
            .transpose()
            .map_err(AppError::from)?;
        let patch: PlanFeature = serde_json::from_value(
            request
                .get("patch")
                .cloned()
                .ok_or_else(|| AppError::validation("/patch", "patch is required."))?,
        )
        .map_err(|error| AppError::validation("/patch", format!("Invalid patch: {error}.")))?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "update_feature" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let event_id = service
            .update_feature(&project, &node, patch, &expected, expected_graph.as_ref())
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({"event_id": event_id});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "update_feature",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn drop_steps(&self, request: &Value) -> ApiResult<Value> {
        let note = optional_str(request, "note");
        self.owner_steps(request, "drop_steps", |service, project, nodes| {
            service.drop_steps(project, nodes, note)
        })
    }

    pub fn close_steps(&self, request: &Value) -> ApiResult<Value> {
        let reason: agendar_core::model::CloseReason = serde_json::from_value(
            request
                .get("reason")
                .cloned()
                .ok_or_else(|| AppError::validation("/reason", "reason is required."))?,
        )
        .map_err(|_| AppError::validation("/reason", "reason is completed or superseded."))?;
        let superseded_by = optional_str(request, "superseded_by")
            .map(agendar_core::model::NodePath::parse)
            .transpose()
            .map_err(AppError::from)?;
        let note = optional_str(request, "note");
        self.owner_steps(request, "close_steps", |service, project, nodes| {
            service.close_steps(project, nodes, reason, superseded_by.as_ref(), note)
        })
    }

    pub fn reopen_steps(&self, request: &Value) -> ApiResult<Value> {
        let note = optional_str(request, "note");
        self.owner_steps(request, "reopen_steps", |service, project, nodes| {
            service.reopen_steps(project, nodes, note)
        })
    }

    pub fn track_window(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let node = agendar_core::model::NodePath::parse(required_str(request, "node")?)
            .map_err(AppError::from)?;
        let title = required_str(request, "title")?.to_owned();
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "track_window" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let event_id = service
            .track_window(&project, &node, &title)
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({"event_id": event_id});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "track_window",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    fn owner_steps(
        &self,
        request: &Value,
        command: &'static str,
        run: impl FnOnce(
            &Service,
            &ProjectSlug,
            &[agendar_core::model::NodePath],
        ) -> agendar_core::error::Result<Vec<EventId>>,
    ) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let nodes = request
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| AppError::validation("/nodes", "nodes is required."))?
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let node = node.as_str().ok_or_else(|| {
                    AppError::validation(format!("/nodes/{index}"), "A node must be a string.")
                })?;
                agendar_core::model::NodePath::parse(node).map_err(AppError::from)
            })
            .collect::<ApiResult<Vec<_>>>()?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == command && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let event_ids = run(service, &project, &nodes).map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({"event_ids": event_ids});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command,
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn read_report(&self, request: &Value) -> ApiResult<Value> {
        self.read_report_for(request, false)
    }

    pub fn read_report_for(&self, request: &Value, popover_only: bool) -> ApiResult<Value> {
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let blob: BlobRef = serde_json::from_value(
            request
                .get("blob")
                .cloned()
                .ok_or_else(|| AppError::validation("/blob", "blob is required."))?,
        )
        .map_err(|error| AppError::validation("/blob", format!("Invalid blob: {error}.")))?;
        blob.validate("/blob").map_err(AppError::from)?;
        let service = {
            let inner = self.lock();
            inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?
                .clone()
        };
        let now = self.clock.now();
        let fresh = service.refresh(now, false).map_err(AppError::from)?;
        if !fresh.state.projects.contains_key(&project) {
            return Err(AppError::new(
                ErrorCode::NotFound.as_str(),
                "Project was not found.",
            ));
        }
        if popover_only {
            let active_icon = fresh
                .state
                .projects
                .get(&project)
                .and_then(|state| state.summary.icon.as_ref());
            if !agendar_core::model::validate::ICON_EXTS.contains(&blob.ext)
                || active_icon != Some(&blob)
            {
                return Err(AppError::forbidden(
                    "The popover may only read project icons.",
                ));
            }
        }
        if !agendar_core::reduce::evidence::blob_referenced(&fresh.events, &project, &blob, true) {
            return Err(AppError::new(
                ErrorCode::NotFound.as_str(),
                "This blob is not referenced by the project.",
            )
            .with_hint("Open the decision or delivery that published it."));
        }
        let media_referenced =
            agendar_core::reduce::evidence::blob_referenced(&fresh.events, &project, &blob, false);
        let bytes = read_blob(service.vault(), &project, &blob).map_err(AppError::from)?;
        let mime = mime_for(blob.ext).ok_or_else(|| {
            AppError::new(
                ErrorCode::Unsupported.as_str(),
                "This report type is not supported in this version.",
            )
            .with_hint("Text, Markdown, HTML and image reports are supported.")
        })?;
        if is_text(blob.ext) {
            let text = String::from_utf8(bytes)
                .map_err(|_| AppError::validation("/blob", "A text report must be valid UTF-8."))?;
            if blob.ext != BlobExt::Html {
                return Ok(json!({
                    "mime": mime,
                    "text": text,
                    "sha256": blob.sha256,
                }));
            }
            let sha256 = blob.sha256.clone();
            let token = self.issue_media_token(&service, project, blob, mime, now)?;
            return Ok(json!({
                "mime": mime,
                "text": text,
                "media_token": token,
                "sha256": sha256,
            }));
        }
        let svg_icon = blob.ext == BlobExt::Svg
            && agendar_core::reduce::evidence::project_icon_referenced(
                &fresh.events,
                &project,
                &blob,
            );
        if is_media(blob.ext) || svg_icon {
            if !media_referenced {
                return Err(AppError::new(
                    ErrorCode::Unsupported.as_str(),
                    "Media is only served for evidence and decision option images.",
                )
                .with_hint("Open the report as source text instead of media."));
            }
            let sha256 = blob.sha256.clone();
            let token = self.issue_media_token(&service, project, blob, mime, now)?;
            return Ok(json!({
                "mime": mime,
                "media_token": token,
                "sha256": sha256,
            }));
        }
        Err(AppError::new(
            ErrorCode::Unsupported.as_str(),
            "This report type is not supported in this version.",
        ))
    }

    fn issue_media_token(
        &self,
        service: &std::sync::Arc<Service>,
        project: ProjectSlug,
        blob: BlobRef,
        mime: &str,
        now: UtcTime,
    ) -> ApiResult<String> {
        let token = guard::new_token();
        let ttl = if blob.ext.is_video() {
            VIDEO_TOKEN_TTL_S
        } else {
            MEDIA_TOKEN_TTL_S
        };
        let expires_at = now.add_millis(ttl * 1_000);
        let mut inner = self.lock();
        if !inner
            .service
            .as_ref()
            .is_some_and(|current| std::sync::Arc::ptr_eq(current, service))
        {
            return Err(not_configured(&inner));
        }
        inner.media_tokens.insert(
            token.clone(),
            MediaToken {
                project,
                blob,
                mime: mime.to_owned(),
                expires_at,
            },
        );
        Ok(token)
    }

    pub fn approve_check(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let expected = Sha256::parse(required_str(request, "expected_approval_revision")?)
            .map_err(AppError::from)?;
        if request.get("consent").and_then(Value::as_bool) != Some(true) {
            return Err(AppError::new(
                ErrorCode::Consent.as_str(),
                "Explicit consent is required before approving a check.",
            )
            .with_hint("Show the exact argv, working directory and timeout first."));
        }
        let profile: CheckProfile = serde_json::from_value(
            request
                .get("profile")
                .cloned()
                .ok_or_else(|| AppError::validation("/profile", "profile is required."))?,
        )
        .map_err(|error| AppError::validation("/profile", format!("Invalid profile: {error}.")))?;
        let normalized = profile.normalize().map_err(AppError::from)?;
        let absent = check_runtime::absent_revision(&normalized);
        let digest = check_runtime::profile_digest(&normalized);
        if expected != absent && expected != digest {
            return Err(stale_answer());
        }
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let payload_digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "approve_check" && entry.digest == payload_digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?;
        let config = Config::load_or_default(&self.data_root).map_err(AppError::from)?;
        let approval = check_runtime::approve(
            service.local(),
            service.vault(),
            &config,
            &profile,
            self.clock.now(),
        )
        .map_err(AppError::from)?;
        let data = json!({"approval_id": approval.id.as_str()});
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "approve_check",
                digest: payload_digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn run_check(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let delivery_id =
            EventId::parse(required_str(request, "delivery_id")?).map_err(AppError::from)?;
        let criterion_id =
            CriterionId::parse(required_str(request, "criterion")?).map_err(AppError::from)?;
        let approval_id = required_str(request, "approval_id")?.to_owned();
        let expected_delivery = Sha256::parse(required_str(request, "expected_delivery_revision")?)
            .map_err(AppError::from)?;
        let expected_approval = Sha256::parse(required_str(request, "expected_approval_revision")?)
            .map_err(AppError::from)?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let (service, approval, node, frontier) = {
            let inner = self.lock();
            if let Some(entry) = inner.requests.get(&request_id) {
                if entry.command == "run_check" && entry.digest == digest {
                    return Ok(entry.data.clone());
                }
                return Err(request_conflict());
            }
            let now = self.clock.now();
            let (state, _) = self.fresh_state(&inner, now)?;
            let project_state = state.projects.get(&project).ok_or_else(|| {
                AppError::new(ErrorCode::NotFound.as_str(), "Project was not found.")
            })?;
            let delivery = project_state.deliveries.get(&delivery_id).ok_or_else(|| {
                AppError::new(ErrorCode::NotFound.as_str(), "Delivery was not found.")
            })?;
            let current_receipt = current_receipt(project_state, delivery);
            if projection::delivery_revision(&project, delivery, current_receipt)
                != expected_delivery
            {
                return Err(stale_answer());
            }
            let criterion = delivery
                .criteria
                .iter()
                .find(|criterion| criterion.criterion.id == criterion_id)
                .ok_or_else(|| {
                    AppError::validation(
                        "/criterion",
                        "The criterion does not belong to this delivery.",
                    )
                })?;
            let service = inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?;
            let local = LocalPaths::new(&self.data_root).map_err(AppError::from)?;
            let approval = check_runtime::load(&local, service.vault(), &approval_id)
                .map_err(AppError::from)?
                .ok_or_else(|| {
                    AppError::new(
                        ErrorCode::NotFound.as_str(),
                        "The check approval was not found on this host.",
                    )
                    .with_hint("Approve the exact profile again.")
                })?;
            if expected_approval != approval.revision && expected_approval != approval.id {
                return Err(stale_answer());
            }
            if approval
                .profile
                .delivery_id
                .as_ref()
                .is_some_and(|id| id != &delivery_id)
                || approval
                    .profile
                    .criterion
                    .as_ref()
                    .is_some_and(|id| id != &criterion_id)
            {
                return Err(AppError::validation(
                    "/approval_id",
                    "This approval belongs to a different delivery or criterion.",
                ));
            }
            let config = Config::load_or_default(&self.data_root).map_err(AppError::from)?;
            check_runtime::validate_cwd(&approval.profile.cwd, &config, Some(project.as_str()))
                .map_err(AppError::from)?;
            (
                std::sync::Arc::clone(service),
                approval,
                delivery.node.clone(),
                criterion.observation_frontier.clone(),
            )
        };
        let local = LocalPaths::new(&self.data_root).map_err(AppError::from)?;
        let run = check_runtime::run(&local, service.vault(), &approval).map_err(AppError::from)?;
        let output = if run.output.is_empty() {
            format!(
                "check produced no output (timed_out={}:{})\n",
                run.timed_out,
                check_result_str(run.result)
            )
            .into_bytes()
        } else {
            run.output.clone()
        };
        let mut reader = output.as_slice();
        let output_blob = put_blob(
            service.vault(),
            service.local(),
            &project,
            service.host(),
            BlobExt::Txt,
            &mut reader,
        )
        .map_err(AppError::from)?;
        let mut inner = self.lock();
        let now = self.clock.now();
        let (state, _) = self.fresh_state(&inner, now)?;
        let project_state = state
            .projects
            .get(&project)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound.as_str(), "Project was not found."))?;
        let delivery = project_state.deliveries.get(&delivery_id).ok_or_else(|| {
            AppError::new(ErrorCode::NotFound.as_str(), "Delivery was not found.")
        })?;
        let current_receipt = current_receipt(project_state, delivery);
        if projection::delivery_revision(&project, delivery, current_receipt) != expected_delivery {
            return Err(AppError::new(
                ErrorCode::StaleAnswer.as_str(),
                "The delivery changed while the check was running; its result was not published.",
            )
            .with_hint("Review the current delivery and run an approved check again."));
        }
        let causes = if frontier.is_empty() {
            Vec::new()
        } else {
            frontier
        };
        let body = EvidenceObserved {
            criterion: criterion_id.clone(),
            method: ObservationMethod::Command {
                check_id: approval.id.as_str().to_owned(),
                argv_digest: approval.revision.clone(),
            },
            started_at: run.started_at,
            finished_at: run.finished_at,
            result: run.result,
            digest: output_blob.sha256.clone(),
            output: output_blob,
            approval_id: approval.id.as_str().to_owned(),
        };
        let observation_id = service
            .append_observation(&project, &node, &delivery_id, body, causes)
            .map_err(AppError::from)?;
        self.appended();
        self.request_publish();
        let data = json!({
            "observation_id": observation_id,
            "result": run.result,
        });
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "run_check",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn media_response(&self, path: &str) -> ApiResult<(String, Vec<u8>)> {
        let Some(token) = path.strip_prefix('/') else {
            return Err(media_not_found());
        };
        if token.is_empty()
            || token.contains('/')
            || token.contains('\\')
            || token.contains('?')
            || token.contains('#')
            || token.contains('%')
            || token.contains("..")
        {
            return Err(media_not_found());
        }
        let now = self.clock.now();
        let (binding, service) = {
            let mut inner = self.lock();
            inner
                .media_tokens
                .retain(|_, binding| binding.expires_at > now);
            let Some(binding) = inner.media_tokens.get(token).cloned() else {
                return Err(media_not_found());
            };
            let service = inner.service.clone().ok_or_else(media_not_found)?;
            (binding, service)
        };
        let fresh = service.refresh(now, false).map_err(|_| media_not_found())?;
        let html = binding.blob.ext == BlobExt::Html;
        if !agendar_core::reduce::evidence::blob_referenced(
            &fresh.events,
            &binding.project,
            &binding.blob,
            html,
        ) {
            return Err(media_not_found());
        }
        let bytes = read_blob(service.vault(), &binding.project, &binding.blob)
            .map_err(|_| media_not_found())?;
        if bytes.len() as u64 != binding.blob.bytes {
            return Err(media_not_found());
        }
        if html {
            return Ok((
                "text/html; charset=utf-8".to_owned(),
                report_open::sandboxed_html(&bytes),
            ));
        }
        Ok((binding.mime, bytes))
    }

    fn reconcile_notifications(&self, inner: &mut Inner, state: &State, now: UtcTime) {
        self.report_attention(inner, state);
        let progress = self.progress_notices(inner, state, now);
        let mut choices = Vec::new();
        for (slug, project) in &state.projects {
            for point in project.points.values() {
                let report = &point.report;
                if !(report.user_visible || report.scope_change || report.costly)
                    || !agendar_core::reduce::points::current(point, &project.features)
                    || point.closed()
                    || point.applied
                {
                    continue;
                }
                let item_id = format!("point:{}", point.id);
                if !inner.notice_dedupe.insert(format!("{item_id}:new"))
                    || inner.previous_state.is_none()
                    || project.summary.archived
                    || !inner.preferences.notifications
                {
                    continue;
                }
                choices.push((
                    NoticeSpec {
                        id: new_notice_id(),
                        title: format!("{} · {}", project.summary.title, report.choice),
                        body: format!("{} {}", report.consequence, report.next),
                        choices: Vec::new(),
                        project: slug.to_string(),
                        item_id,
                        sound: inner.preferences.notification_sound,
                    },
                    None,
                ));
            }
        }
        self.withdraw_settled_notices(inner, state, &progress);
        if !inner.preferences.notifications {
            return;
        }
        let mut to_show: Vec<(NoticeSpec, Option<NoticeBinding>)> = progress;
        to_show.extend(choices);
        for (slug, project) in &state.projects {
            for need in &project.needs_you {
                if !notifications::notice_eligible(need) {
                    continue;
                }
                if need.snoozed_until.is_some() || inner.preferences.dismissed.contains(&need.id) {
                    continue;
                }
                let decision = project.decisions.get(&need.source);
                let revision = projection::need_revision(need, decision, &project.policy.revision);
                let key = format!("{}:{}", need.id, revision);
                if inner.notice_dedupe.contains(&key) {
                    continue;
                }
                let id = new_notice_id();
                let title = project.summary.title.clone();
                let lang = crate::preferences::Lang::resolve(&inner.preferences.language);
                let spec = notifications::notice_for(
                    id.clone(),
                    &title,
                    need,
                    decision,
                    lang,
                    inner.preferences.notification_sound,
                );
                let choices: Vec<NoticeChoice> = decision
                    .map(|decision| {
                        notifications::choice_options(need, Some(decision))
                            .into_iter()
                            .map(|(option_id, label)| {
                                let token = new_token();
                                let request_id = new_request_id();
                                inner.tokens.insert(
                                    token.clone(),
                                    PreparedToken {
                                        surface: "notification".to_owned(),
                                        ask: decision.id.clone(),
                                        option: option_id,
                                        revision: projection::decision_revision(
                                            slug,
                                            decision,
                                            &project.policy.revision,
                                        ),
                                        receipt: decision.effective_receipt.clone(),
                                        label: label.clone(),
                                        risk: Reversibility::Easy,
                                        guard: guard::guard_for(&decision.card),
                                        explicit_choice: true,
                                        expires_at: now.add_millis(guard::TOKEN_TTL_S * 1_000),
                                        used: false,
                                        notice_id: Some(id.clone()),
                                        request_id: Some(request_id.clone()),
                                        own_answer: None,
                                    },
                                );
                                NoticeChoice {
                                    token,
                                    request_id,
                                    label,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let binding = Some(NoticeBinding {
                    item_id: need.id.clone(),
                    project: slug.clone(),
                    choices,
                    answered: false,
                    withdrawn: false,
                });
                to_show.push((spec, binding));
                inner.notice_dedupe.insert(key);
            }
        }
        for (spec, binding) in to_show {
            match self.sink.show(&spec) {
                Ok(()) => {
                    if let Some(binding) = binding {
                        inner.notices.insert(spec.id.clone(), binding);
                    } else {
                        inner.notices.insert(
                            spec.id.clone(),
                            NoticeBinding {
                                item_id: spec.item_id.clone(),
                                project: ProjectSlug::parse(&spec.project).unwrap_or_else(|_| {
                                    ProjectSlug::parse("unknown").expect("slug")
                                }),
                                choices: Vec::new(),
                                answered: false,
                                withdrawn: false,
                            },
                        );
                    }
                }
                Err(_) => {
                    inner
                        .notice_dedupe
                        .retain(|key| !key.starts_with(&format!("{}:", spec.item_id)));
                }
            }
        }
    }

    fn withdraw_settled_notices(
        &self,
        inner: &mut Inner,
        state: &State,
        replacing: &[(NoticeSpec, Option<NoticeBinding>)],
    ) {
        let current: BTreeSet<&str> = state
            .projects
            .values()
            .flat_map(|project| project.needs_you.iter().map(|need| need.id.as_str()))
            .collect();
        let replaced: BTreeSet<&str> = replacing
            .iter()
            .map(|(spec, _)| spec.item_id.as_str())
            .collect();
        let stale: Vec<String> = inner
            .notices
            .iter()
            .filter(|(_, binding)| !binding.withdrawn)
            .filter(|(_, binding)| {
                if let Some(id) = binding.item_id.strip_prefix("point:") {
                    !state.projects.get(&binding.project).is_some_and(|project| {
                        project.points.values().any(|p| {
                            p.id.as_str() == id
                                && !p.closed()
                                && !p.applied
                                && agendar_core::reduce::points::current(p, &project.features)
                        })
                    })
                } else if binding.item_id.starts_with("project:") {
                    replaced.contains(binding.item_id.as_str())
                } else {
                    !current.contains(binding.item_id.as_str())
                }
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            let _ = self.sink.withdraw(&id);
            if let Some(binding) = inner.notices.get_mut(&id) {
                binding.withdrawn = true;
            }
        }
    }

    fn progress_notices(
        &self,
        inner: &mut Inner,
        state: &State,
        now: UtcTime,
    ) -> Vec<(NoticeSpec, Option<NoticeBinding>)> {
        let lang = crate::preferences::Lang::resolve(&inner.preferences.language);
        let sound = inner.preferences.notification_sound;
        let marks = inner.progress_marks.get_or_insert_with(BTreeMap::new);
        marks.retain(|slug, _| state.projects.contains_key(slug));
        let mut notices = Vec::new();
        for (slug, project) in &state.projects {
            if project.summary.archived {
                continue;
            }
            let facts = notifications::ProgressFacts::of(project);
            let Some(mark) = marks.get_mut(slug) else {
                marks.insert(slug.clone(), notifications::ProgressMark::seed(&facts));
                continue;
            };
            if let Some((title, body)) =
                notifications::progress_notice(&project.summary.title, mark, &facts, now, lang)
            {
                notices.push((
                    NoticeSpec {
                        id: new_notice_id(),
                        title,
                        body,
                        choices: Vec::new(),
                        project: slug.as_str().to_owned(),
                        item_id: format!("project:{slug}"),
                        sound,
                    },
                    None,
                ));
            }
        }
        notices
    }

    pub fn resolve_rescue(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let item_id = required_str(request, "item_id")?.to_owned();
        let action = match required_str(request, "action")? {
            "handoff" => RescueAction::Handoff,
            "pause" => RescueAction::Pause,
            other => {
                return Err(AppError::validation(
                    "/action",
                    format!("Unknown rescue action `{other}`; use handoff or pause."),
                ));
            }
        };
        let expected = request
            .get("expected_rescue_revision")
            .and_then(Value::as_str)
            .map(Sha256::parse)
            .transpose()
            .map_err(AppError::from)?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "resolve_rescue" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let data = {
            let service = inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?;
            let now = self.clock.now();
            let fresh = service.refresh(now, false).map_err(AppError::from)?;
            let mut found = None;
            for (slug, project) in &fresh.state.projects {
                if let Some(need) = project.needs_you.iter().find(|need| need.id == item_id) {
                    found = Some((
                        slug.clone(),
                        need.clone(),
                        project.policy.revision.clone(),
                        project.decisions.get(&need.source),
                    ));
                    break;
                }
            }
            let Some((slug, need, policy, decision)) = found else {
                return Err(AppError::new(
                    ErrorCode::StaleAnswer.as_str(),
                    "This rescue is no longer current.",
                )
                .with_hint("Refresh the board before acting."));
            };
            if let Some(expected) = expected
                && projection::need_revision(&need, decision, &policy) != expected
            {
                return Err(stale_answer());
            }
            let resolved = service
                .resolve_rescue(&slug, &item_id, action)
                .map_err(AppError::from)?;
            self.appended();
            self.request_publish();
            json!({"event_id": resolved["event_id"].clone()})
        };
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "resolve_rescue",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn notification_capability(&self) -> (Availability, Option<String>) {
        let inner = self.lock();
        if !inner.preferences.notifications {
            return (
                Availability::Unknown,
                Some("notification consent has not been granted".to_owned()),
            );
        }
        (self.sink.capability(), self.sink.reason())
    }

    pub fn handle_notice(
        &self,
        notice_id: &str,
        action: NoticeAction,
        origin: Origin,
    ) -> NoticeOutcome {
        let binding = {
            let inner = self.lock();
            inner.notices.get(notice_id).cloned()
        };
        let Some(binding) = binding else {
            return NoticeOutcome::Unknown;
        };
        let chosen = match action {
            NoticeAction::Open => None,
            NoticeAction::Choose(index) => binding.choices.get(index).cloned(),
        };
        let Some(choice) = chosen.filter(|_| origin == Origin::Live) else {
            let status = if action == NoticeAction::Open {
                "open"
            } else {
                "review_current"
            };
            return self.route(&binding, status);
        };
        if binding.answered {
            return NoticeOutcome::Answered { duplicate: true };
        }
        let mut inner = self.lock();
        if binding
            .choices
            .iter()
            .any(|known| inner.journal.contains_key(&known.request_id))
        {
            drop(inner);
            return NoticeOutcome::Answered { duplicate: true };
        }
        let digest =
            guard::payload_digest(&json!(["notification", notice_id, "choose", choice.label]));
        match self.commit_answer(
            &mut inner,
            "notification",
            &choice.token,
            &choice.label,
            None,
            None,
        ) {
            Ok(data) => {
                inner.journal.insert(
                    choice.request_id,
                    JournalEntry {
                        command: "notification_choose".to_owned(),
                        digest,
                        data,
                    },
                );
                NoticeOutcome::Answered { duplicate: false }
            }
            Err(error) => {
                drop(inner);
                if error.code.as_str() == ErrorCode::StaleAnswer.as_str()
                    || error.code.as_str() == ErrorCode::Validation.as_str()
                    || error.code.as_str() == ErrorCode::Withdrawn.as_str()
                {
                    return self.route(&binding, "review_current");
                }
                NoticeOutcome::Routed {
                    item_id: binding.item_id.clone(),
                    status: "review_current".to_owned(),
                }
            }
        }
    }

    fn route(&self, binding: &NoticeBinding, status: &str) -> NoticeOutcome {
        let focus = {
            let mut inner = self.lock();
            let vault_id = inner
                .service
                .as_ref()
                .map(|service| service.vault().id().as_str().to_owned())
                .unwrap_or_default();
            let sequence = inner.navigation.next_sequence.saturating_add(1);
            inner.navigation.next_sequence = sequence;
            let focus = json!({
                "navigation_epoch": inner.navigation.epoch,
                "sequence": sequence,
                "vault_id": vault_id,
                "project": binding.project.as_str(),
                "item_id": binding.item_id,
                "status": status,
            });
            inner.navigation.focus = Some(focus.clone());
            focus
        };
        self.ui.focus(&focus);
        let sequence = focus
            .get("sequence")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        match status {
            "open" => NoticeOutcome::Focused {
                item_id: binding.item_id.clone(),
                sequence,
            },
            _ => NoticeOutcome::Routed {
                item_id: binding.item_id.clone(),
                status: status.to_owned(),
            },
        }
    }

    pub fn show_main(&self) {
        self.ui.show_main();
    }

    pub fn show_main_on(&self, project: &ProjectSlug, item_id: &str) {
        let binding = NoticeBinding {
            item_id: item_id.to_owned(),
            project: project.clone(),
            choices: Vec::new(),
            answered: false,
            withdrawn: false,
        };
        let _ = self.route(&binding, "open");
        self.ui.show_main();
    }

    pub fn hide_popover(&self) {
        self.ui.hide_popover();
    }

    pub fn show_about(&self) {
        self.ui.open_settings("about");
    }

    pub fn show_inbox(&self) {
        self.ui.open_inbox();
    }

    pub fn set_preferences(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?;
        EventId::parse(request_id).map_err(AppError::from)?;
        let expected =
            Sha256::parse(required_str(request, "expected_revision")?).map_err(AppError::from)?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(request_id) {
            if entry.command == "set_preferences" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        if inner.preferences.wire_revision() != expected {
            return Err(stale_answer());
        }
        let mut next = inner.preferences.clone();
        if let Some(theme) = optional_str(request, "theme") {
            if !matches!(theme, "system" | "light" | "dark") {
                return Err(AppError::validation(
                    "/theme",
                    "theme must be system, light or dark.",
                ));
            }
            next.theme = theme.to_owned();
        }
        if let Some(language) = optional_str(request, "language") {
            if !crate::preferences::LANGUAGES.contains(&language) {
                return Err(AppError::validation(
                    "/language",
                    "language must be auto, en, zh-Hans or zh-Hant.",
                ));
            }
            next.language = language.to_owned();
        }
        if let Some(motion) = request.get("motion").and_then(Value::as_bool) {
            next.motion = motion;
        }
        if let Some(notifications) = request.get("notifications").and_then(Value::as_bool) {
            next.notifications = notifications;
        }
        if let Some(update_check) = request.get("update_check").and_then(Value::as_bool) {
            next.update_check = update_check;
        }
        if let Some(sound) = request.get("notification_sound").and_then(Value::as_bool) {
            next.notification_sound = sound;
        }
        if let Some(skin) = request.get("skin") {
            let skin = skin
                .as_str()
                .filter(|skin| crate::preferences::is_valid_skin(skin))
                .ok_or_else(|| {
                    AppError::validation(
                        "/skin",
                        "skin must be calm, cozy-studio, warm-paper or pack:<slug>.",
                    )
                })?;
            next.skin = skin.to_owned();
        }
        if let Some(mode) = request.get("studio_mode") {
            let mode = mode
                .as_str()
                .filter(|mode| crate::preferences::is_valid_studio_mode(mode))
                .ok_or_else(|| {
                    AppError::validation("/studio_mode", "studio_mode must be off, strip or room.")
                })?;
            next.studio_mode = mode.to_owned();
        }
        if let Some(layout) = request.get("layout") {
            let layout = layout
                .as_str()
                .filter(|layout| crate::preferences::is_valid_layout(layout))
                .ok_or_else(|| {
                    AppError::validation("/layout", "layout must be standard or studio.")
                })?;
            next.layout = layout.to_owned();
        }
        if let Some(pack) = request.get("studio_pack") {
            let pack = pack
                .as_str()
                .filter(|pack| crate::preferences::is_valid_studio_pack(pack))
                .ok_or_else(|| {
                    AppError::validation(
                        "/studio_pack",
                        "studio_pack must be auto, builtin:salon or pack:<slug>.",
                    )
                })?;
            next.studio_pack = pack.to_owned();
        }
        if request.get("mark_looked").and_then(Value::as_bool) == Some(true) {
            next.last_looked_at = Some(self.clock.now());
            if let Some(service) = inner.service.as_ref()
                && let Ok(fresh) = service.refresh(self.clock.now(), true)
            {
                next.last_looked_ids = fresh
                    .state
                    .projects
                    .values()
                    .flat_map(|project| project.needs_you.iter())
                    .map(|need| need.source.as_str().to_owned())
                    .take(128)
                    .collect();
            }
        }
        next.revision = next.revision.saturating_add(1);
        next.write(&self.data_root).map_err(AppError::from)?;
        inner.preferences = next.clone();
        crate::preferences::set_active_lang(crate::preferences::Lang::resolve(&next.language));
        let data = json!({"preferences": next.view()});
        if next.notifications {
            self.ui.start_notifications();
        }
        inner.requests.insert(
            request_id.to_owned(),
            RequestEntry {
                command: "set_preferences",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn snooze_need(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?;
        EventId::parse(request_id).map_err(AppError::from)?;
        let item_id = required_str(request, "item_id")?.to_owned();
        let until = UtcTime::parse(required_str(request, "until")?).map_err(AppError::from)?;
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(request_id) {
            if entry.command == "snooze_need" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let data = {
            let service = inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?;
            let fresh = service
                .refresh(self.clock.now(), false)
                .map_err(AppError::from)?;
            let snoozed = service
                .snooze_need(&fresh, &item_id, until)
                .map_err(AppError::from)?;
            self.appended();
            self.request_publish();
            json!({"event_id": snoozed.event, "snoozed_until": snoozed.until})
        };
        inner.requests.insert(
            request_id.to_owned(),
            RequestEntry {
                command: "snooze_need",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn dismiss_need(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?;
        EventId::parse(request_id).map_err(AppError::from)?;
        let item_id = required_str(request, "item_id")?.to_owned();
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(request_id) {
            if entry.command == "dismiss_need" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let now = self.clock.now();
        let waiting: BTreeSet<String> = inner
            .service
            .as_ref()
            .and_then(|service| service.refresh(now, true).ok())
            .map(|fresh| {
                fresh
                    .state
                    .projects
                    .values()
                    .flat_map(|project| project.needs_you.iter())
                    .filter(|need| need.kind == NeedsKind::Rescue)
                    .map(|need| need.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if !waiting.contains(&item_id) {
            return Err(AppError::new(
                ErrorCode::NotFound.as_str(),
                "Only a rescue row that is waiting now can be closed.",
            ));
        }
        let mut next = inner.preferences.clone();
        next.dismissed.retain(|id| waiting.contains(id));
        next.dismissed.insert(item_id);
        next.revision = next.revision.saturating_add(1);
        next.write(&self.data_root).map_err(AppError::from)?;
        inner.preferences = next.clone();
        self.request_publish();
        let data = json!({"preferences": next.view()});
        inner.requests.insert(
            request_id.to_owned(),
            RequestEntry {
                command: "dismiss_need",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn link_repo(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let repo = required_str(request, "repo")?.trim().to_owned();
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        if repo.is_empty() {
            return Err(AppError::validation("/repo", "Choose a repository path."));
        }
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "link_repo" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        Config::map_repo(&self.data_root, Path::new(&repo), &project).map_err(AppError::from)?;
        let config = Config::load_or_default(&self.data_root).map_err(AppError::from)?;
        let canonical = Path::new(&repo)
            .canonicalize()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| repo.clone());
        let data = json!({
            "repo": canonical,
            "project": project,
            "expected_config_revision": config_revision(&config),
        });
        inner.config = config;
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "link_repo",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn unlink_repo(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?.to_owned();
        EventId::parse(&request_id).map_err(AppError::from)?;
        let repo = required_str(request, "repo")?.to_owned();
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(&request_id) {
            if entry.command == "unlink_repo" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let expected = optional_str(request, "expected_project")
            .map(ProjectSlug::parse)
            .transpose()
            .map_err(AppError::from)?;
        let unlinked = Config::update(&self.data_root, |config| match config.repos.get(&repo) {
            Some(current)
                if expected
                    .as_ref()
                    .is_some_and(|expected| expected != current) =>
            {
                Err(stale_config_error())
            }
            _ => Ok(config.repos.remove(&repo)),
        })
        .map_err(AppError::from)?;
        let config = Config::load_or_default(&self.data_root).map_err(AppError::from)?;
        let project = unlinked.clone().or(expected);
        let project_still_linked = project
            .as_ref()
            .is_some_and(|project| config.repos.values().any(|linked| linked == project));
        let data = json!({
            "repo": repo,
            "removed": unlinked.is_some(),
            "project": project,
            "project_still_linked": project_still_linked,
            "expected_config_revision": config_revision(&config),
        });
        inner.config = config;
        inner.requests.insert(
            request_id,
            RequestEntry {
                command: "unlink_repo",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn get_local_config(&self) -> ApiResult<Value> {
        let config = Config::load_or_default(&self.data_root).map_err(AppError::from)?;
        Ok(json!({
            "vault": config.vault,
            "data_dir": self.data_root.to_string_lossy(),
            "config_revision": config_revision(&config),
            "repos": config.repos,
            "codex_bin": config.codex_bin,
            "cli_path": bundled_cli_path().ok().map(|path| path.to_string_lossy().into_owned()),
            "app_version": env!("CARGO_PKG_VERSION"),
        }))
    }

    pub fn get_storage_usage(&self) -> ApiResult<Value> {
        let service = {
            let inner = self.lock();
            inner
                .service
                .as_ref()
                .ok_or_else(|| not_configured(&inner))?
                .clone()
        };
        let fresh = service
            .refresh(self.clock.now(), false)
            .map_err(AppError::from)?;
        let usage = service
            .storage_usage(&fresh, None)
            .map_err(AppError::from)?;
        let mut data = json!(usage);
        for project in data["projects"].as_array_mut().into_iter().flatten() {
            if let Value::Object(fields) = project {
                fields.remove("blobs");
            }
        }
        Ok(data)
    }

    pub fn list_theme_packs(&self) -> ApiResult<Value> {
        let scan = crate::themes::scan_theme_packs(&self.data_root);
        let mut data = json!({ "packs": scan.packs, "warnings": scan.warnings });
        if !scan.retired_digests.is_empty() {
            data["retired_digests"] = json!(scan.retired_digests);
        }
        Ok(data)
    }

    pub fn list_standalone_plugins(&self) -> ApiResult<Value> {
        Ok(self.standalone_plugins_value())
    }

    pub fn set_plugin_attachment(&self, request: &Value) -> ApiResult<Value> {
        let theme = required_str(request, "theme")?;
        let slot = required_str(request, "slot")?;
        let plugin = optional_str(request, "plugin");
        let mut attachments = crate::plugins::attachments::AttachmentStore::load(&self.data_root)
            .map_err(AppError::io)?;
        attachments
            .set(theme, slot, plugin)
            .map_err(|message| AppError::validation("/plugin", message))?;
        attachments.save().map_err(AppError::io)?;
        Ok(self.standalone_plugins_value())
    }

    pub fn remove_standalone_plugin(&self, request: &Value) -> ApiResult<Value> {
        let slug = required_str(request, "slug")?;
        crate::plugins::standalone::remove_standalone_pack(&self.data_root, slug)
            .map_err(AppError::io)?;
        Ok(self.standalone_plugins_value())
    }

    fn standalone_plugins_value(&self) -> Value {
        let catalog = crate::plugins::standalone::scan_plugin_catalog(&self.data_root);
        json!({
            "packs": catalog.standalone.packs,
            "warnings": catalog.standalone.warnings,
            "retired_digests": catalog.standalone.retired_digests,
            "attachments": catalog.attachments,
        })
    }

    pub fn get_setup_locations(&self) -> ApiResult<Value> {
        let locations = crate::setup_locations::current().ok_or_else(|| {
            AppError::new(
                ErrorCode::Context.as_str(),
                "Cannot find this computer's home folder for Setup suggestions.",
            )
        })?;
        Ok(json!({ "locations": locations }))
    }

    pub fn configure_vault(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?;
        EventId::parse(request_id).map_err(AppError::from)?;
        let consent = request.get("consent").and_then(Value::as_bool) == Some(true);
        if !consent {
            return Err(AppError::new(
                ErrorCode::Consent.as_str(),
                "Explicit consent is required before opening or creating a Vault.",
            )
            .with_hint("Tick the confirmation box and retry."));
        }
        let path = required_str(request, "path")?.trim().to_owned();
        if path.is_empty() {
            return Err(AppError::validation("/path", "Choose a Vault folder."));
        }
        let create = request.get("create").and_then(Value::as_bool) == Some(true);
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(request_id) {
            if entry.command == "configure_vault" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let expected = Sha256::parse(required_str(request, "expected_config_revision")?)
            .map_err(AppError::from)?;
        self.reload_config(&mut inner);
        if config_revision(&inner.config) != expected {
            return Err(AppError::from(stale_config_error()));
        }
        let path_buf = PathBuf::from(&path);
        if create {
            std::fs::create_dir_all(&path_buf).map_err(|error| {
                AppError::io(format!("Cannot create the Vault folder: {error}"))
            })?;
        } else if !path_buf.is_dir() {
            return Err(AppError::validation(
                "/path",
                "The Vault folder does not exist; enable Create to create it.",
            ));
        }
        let path_buf = path_buf.canonicalize().map_err(|error| {
            AppError::validation("/path", format!("Cannot resolve the Vault folder: {error}"))
        })?;
        let (mut service, _created) =
            Service::init(&path_buf, &self.data_root).map_err(AppError::from)?;
        apply_bundled_cli(&mut service);
        recover_index(&service);
        Config::select(&self.data_root, Some(&path_buf), None).map_err(AppError::from)?;
        let config = Config::load_or_default(&self.data_root).map_err(AppError::from)?;
        let data = json!({
            "vault_id": service.vault().id().as_str(),
            "host": service.host().as_str(),
        });
        let vault_id = service.vault().id().as_str().to_owned();
        let host = service.host().as_str().to_owned();
        self.set_service(&mut inner, std::sync::Arc::new(service));
        inner.config = config;
        inner.open_error = None;
        inner.notice_dedupe.clear();
        inner.notices.clear();
        inner.progress_marks = None;
        inner.tokens.clear();
        inner.media_tokens.clear();
        inner.navigation.focus = None;
        inner.seen_events.clear();
        inner.previous_state = None;
        inner.unblocked.clear();
        inner.releases.clear();
        inner.hydrated = false;
        inner.requests.insert(
            request_id.to_owned(),
            RequestEntry {
                command: "configure_vault",
                digest,
                data: data.clone(),
            },
        );
        let consented = inner.preferences.notifications;
        drop(inner);
        if consented {
            self.ui.start_notifications();
        }
        Ok(json!({"vault_id": vault_id, "host": host}))
    }

    pub fn install_local(&self, request: &Value) -> ApiResult<Value> {
        let request_id = required_str(request, "request_id")?;
        EventId::parse(request_id).map_err(AppError::from)?;
        let kind = required_str(request, "kind")?;
        let dry_run = request.get("dry_run").and_then(Value::as_bool) == Some(true);
        let consent = request.get("consent").and_then(Value::as_bool) == Some(true);
        let expected = optional_str(request, "expected_plan_digest")
            .map(Sha256::parse)
            .transpose()
            .map_err(AppError::from)?;
        let destination = optional_str(request, "destination").map(PathBuf::from);
        let harness = optional_str(request, "harness");
        let mut digest_value = request.clone();
        if let Value::Object(object) = &mut digest_value {
            object.remove("request_id");
        }
        let digest = guard::payload_digest(&digest_value);
        let mut inner = self.lock();
        if let Some(entry) = inner.requests.get(request_id) {
            if entry.command == "install_local" && entry.digest == digest {
                return Ok(entry.data.clone());
            }
            return Err(request_conflict());
        }
        let home = home_dir().map_err(AppError::from)?;
        let (plan, installed) = match kind {
            "path_link" => {
                let cli = bundled_cli_path()?;
                let plan =
                    plan_path_link(&cli, destination.as_deref(), &home).map_err(AppError::from)?;
                if dry_run {
                    (plan, false)
                } else {
                    if !consent {
                        return Err(AppError::new(
                            ErrorCode::Consent.as_str(),
                            "Explicit consent is required before writing the PATH link.",
                        ));
                    }
                    let expected = expected.clone().ok_or_else(|| {
                        AppError::validation(
                            "/expected_plan_digest",
                            "A non-dry-run install must echo the plan digest.",
                        )
                    })?;
                    let done = install_path_link(&cli, destination.as_deref(), &home, &expected)
                        .map_err(AppError::from)?;
                    (done, true)
                }
            }
            "hooks" => {
                let cli =
                    agendar_core::runtime::install::stable_cli_path(&bundled_cli_path()?, &home);
                if harness != Some("claude_code") {
                    return Err(AppError::new(
                        ErrorCode::Unsupported.as_str(),
                        "This harness has no supported hook installer yet.",
                    )
                    .with_hint("Only claude_code is implemented."));
                }
                let plan = plan_claude_hooks(&cli, destination.as_deref(), &home)
                    .map_err(AppError::from)?;
                if dry_run {
                    (plan, false)
                } else {
                    if !consent {
                        return Err(AppError::new(
                            ErrorCode::Consent.as_str(),
                            "Explicit consent is required before writing the hook settings.",
                        ));
                    }
                    let expected = expected.ok_or_else(|| {
                        AppError::validation(
                            "/expected_plan_digest",
                            "A non-dry-run install must echo the plan digest.",
                        )
                    })?;
                    let done = install_claude_hooks(&cli, destination.as_deref(), &home, &expected)
                        .map_err(AppError::from)?;
                    (done, true)
                }
            }
            "observe_hooks" => {
                let cli =
                    agendar_core::runtime::install::stable_cli_path(&bundled_cli_path()?, &home);
                if harness != Some("claude_code") {
                    return Err(AppError::new(
                        ErrorCode::Unsupported.as_str(),
                        "This harness has no supported hook installer yet.",
                    )
                    .with_hint("Only claude_code is implemented."));
                }
                let plan =
                    plan_claude_hook_set(HookSet::Observe, &cli, destination.as_deref(), &home)
                        .map_err(AppError::from)?;
                if dry_run {
                    (plan, false)
                } else {
                    if !consent {
                        return Err(AppError::new(
                            ErrorCode::Consent.as_str(),
                            "Explicit consent is required before writing the hook settings.",
                        ));
                    }
                    let expected = expected.ok_or_else(|| {
                        AppError::validation(
                            "/expected_plan_digest",
                            "A non-dry-run install must echo the plan digest.",
                        )
                    })?;
                    let done = install_claude_hook_set(
                        HookSet::Observe,
                        &cli,
                        destination.as_deref(),
                        &home,
                        &expected,
                    )
                    .map_err(AppError::from)?;
                    (done, true)
                }
            }
            other => {
                return Err(AppError::validation(
                    "/kind",
                    format!("Unknown install kind {other}."),
                ));
            }
        };
        let data = json!({"plan": plan, "installed": installed});
        inner.requests.insert(
            request_id.to_owned(),
            RequestEntry {
                command: "install_local",
                digest,
                data: data.clone(),
            },
        );
        Ok(data)
    }

    pub fn current_vault_root(&self) -> Option<PathBuf> {
        self.service_cloned()
            .map(|service| service.vault().root().to_path_buf())
    }

    pub fn start_watch(&self, root: &Path) -> Option<VaultWatch> {
        let service = self.service_cloned()?;
        if service.vault().root() != root {
            return None;
        }
        VaultWatch::start(service.vault()).ok()
    }

    pub fn watch_tick(&self, batch: &str) {
        if self.is_shutdown() {
            return;
        }
        if batch == "time" {
            self.refresh_usage();
        }
        self.uploads_signal(None);
        self.tick(batch, None);
    }

    pub fn watch_changed(&self, changes: &agendar_core::runtime::Changes) {
        if self.is_shutdown() {
            return;
        }
        self.signal_peer_dirty();
        self.uploads_signal(Some(changes));
        self.tick("sync", None);
    }

    fn tick(&self, batch: &str, deadline: Option<Instant>) -> bool {
        let _gate = self
            .tick_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let hook = self
            .before_tick
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook();
        }
        if batch == "local" && !*self.due() {
            return true;
        }
        let due = std::mem::take(&mut *self.due());
        let service = self.service_cloned();
        let now = self.clock.now();
        let converged = service.as_ref().map(|service| {
            service
                .refresh_until(now, false, deadline)
                .map(|fresh| (fresh.state, fresh.events, fresh.generation))
        });
        let (state, events, generation) = match converged {
            Some(Ok(converged)) => converged,
            Some(Err(_)) => {
                if due {
                    *self.due() = true;
                }
                return false;
            }
            None => {
                if self.lock().config.vault.is_none() {
                    self.ui.attention(0, 0, 0);
                }
                return true;
            }
        };
        let mut inner = self.lock();
        let same_vault = match (&service, &inner.service) {
            (Some(read), Some(current)) => std::sync::Arc::ptr_eq(read, current),
            _ => false,
        };
        if !same_vault {
            if due {
                *self.due() = true;
            }
            return false;
        }
        if !inner.hydrated {
            self.hydrate(&mut inner, &state, &events);
            inner.hydrated = true;
            return true;
        }
        self.publish(&mut inner, &state, &events, generation, now, batch);
        if batch == "time" {
            self.sink.refresh();
        }
        self.reconcile_notifications(&mut inner, &state, now);
        true
    }

    pub fn steward_tick(&self) {
        if self.is_shutdown() {
            return;
        }
        let service = self.service_cloned();
        if let Some(service) = service {
            let _ = agendar_core::runtime::steward::steward_tick(&service);
            let config = Config::load_or_default(&self.data_root).unwrap_or_default();
            if let Ok(mut usage) = self.usage.try_lock() {
                let _ = agendar_core::runtime::usage::publish_due(
                    &service,
                    &config,
                    &mut usage,
                    self.clock.now(),
                );
            }
        }
    }

    pub fn service_snapshot(&self) -> Option<std::sync::Arc<agendar_core::service::Service>> {
        self.service_cloned()
    }

    pub fn event_lines(&self) -> Vec<String> {
        let inner = self.lock();
        let Some(service) = inner.service.as_ref() else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        collect_lines(service.vault(), &mut lines);
        lines
    }

    fn usage_snapshot(&self) -> LocalUsageSnapshot {
        let mut snapshot = self
            .usage_view
            .lock()
            .map(|view| view.clone())
            .unwrap_or_default();
        snapshot.prices = Some(self.pricer());
        snapshot
    }

    pub fn pricer(&self) -> std::sync::Arc<agendar_core::pricing::Pricer> {
        let Ok(mut slot) = self.prices.lock() else {
            return std::sync::Arc::new(agendar_core::pricing::Pricer::bundled());
        };
        std::sync::Arc::clone(slot.get_or_insert_with(|| {
            std::sync::Arc::new(agendar_core::pricing::refresh::load(&self.data_root))
        }))
    }

    pub(crate) fn reload_prices(&self) {
        if let Ok(mut slot) = self.prices.lock() {
            *slot = None;
        }
    }

    fn presence_rows(
        &self,
        inner: &Inner,
        state: &agendar_core::model::State,
        now: UtcTime,
    ) -> Value {
        use agendar_core::runtime::presence;
        let mut rows: Vec<Value> = Vec::new();
        let mut in_vault: BTreeSet<&str> = BTreeSet::new();
        for (slug, project) in &state.projects {
            if project.summary.archived {
                continue;
            }
            for agent in &project.observed_agents {
                in_vault.insert(agent.observer_key.as_str());
                rows.push(json!({
                    "key": format!("{}:{}", agent.host.as_str(), agent.observer_key),
                    "harness": agent.harness,
                    "state": agent.state,
                    "since": agent.since,
                    "folder": agent.worktree.clone().unwrap_or_default(),
                    "project": slug,
                    "host": agent.host,
                    "worktree": agent.worktree,
                    "context": agent.context,
                    "observer_key": agent.observer_key,
                }));
            }
        }
        let file = presence::load(&self.data_root);
        let host = inner
            .service
            .as_ref()
            .map(|service| service.host().as_str().to_owned());
        for (key, agent) in presence::untracked(&file, &local_runtime(inner), now) {
            let observer_key = presence::observer_key(key);
            if in_vault.contains(observer_key.as_str()) {
                continue;
            }
            let cwd = normalize_lexical_path(&agent.cwd);
            let deep_enough = cwd.components().count() > 3;
            let project = inner.config.project_for_path_lexical(&cwd).or_else(|| {
                deep_enough
                    .then(|| {
                        inner.config.repos.iter().find(|(path, _)| {
                            normalize_lexical_path(Path::new(path.as_str())).starts_with(&cwd)
                        })
                    })
                    .flatten()
                    .map(|(_, slug)| slug.clone())
            });
            let worktree = agent.worktree.clone().or_else(|| {
                agent
                    .cwd
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .filter(|name| !name.is_empty())
            });
            rows.push(json!({
                "key": key,
                "harness": agent.harness,
                "state": agent.state,
                "since": agent.since,
                "folder": agent
                    .cwd
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                "project": project,
                "host": host,
                "worktree": worktree,
                "observer_key": observer_key,
            }));
        }
        json!(rows)
    }

    pub fn refresh_usage(&self) {
        use agendar_core::runtime::usage::{Attribution, Sources, WINDOW_MS};
        let Ok(home) = agendar_core::runtime::install::home_dir() else {
            return;
        };
        let now = self.clock.now().millis();
        let config = Config::load_or_default(&self.data_root).unwrap_or_default();
        let runtime = self
            .service_cloned()
            .and_then(|service| service.runtime().ok());
        let presence = agendar_core::runtime::presence::load(&self.data_root);
        let attribution = Attribution::new(&config, runtime.as_ref(), &presence, Some(&home));
        if let Ok(mut usage) = self.usage.lock() {
            usage.refresh(&Sources::for_home(&home), &attribution, now);
            let hour = agendar_core::model::usage::USAGE_HOUR_MS;
            let totals_24h = usage.usage_by_project(now - WINDOW_MS);
            let hours_30d = usage.hourly_by_project(now - 30 * WINDOW_MS - hour, now + hour);
            let session_hours_30d =
                usage.session_hours_by_project(now - 30 * WINDOW_MS - hour, now + hour);
            let unattributed = |days: i64| -> Vec<agendar_core::model::UsageBucketRow> {
                usage
                    .model_rows(now - days * WINDOW_MS)
                    .into_iter()
                    .filter(|(project, _)| project.is_empty())
                    .map(|(_, row)| row)
                    .collect()
            };
            let unattributed = [unattributed(1), unattributed(7), unattributed(30)];
            if let Ok(mut slot) = self.usage_view.lock() {
                *slot = LocalUsageSnapshot {
                    totals_24h,
                    hours_30d,
                    session_hours_30d,
                    unattributed,
                    prices: None,
                };
            }
        }
    }

    pub fn open_report(&self, request: &Value) -> ApiResult<Value> {
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let blob: BlobRef = serde_json::from_value(
            request
                .get("blob")
                .cloned()
                .ok_or_else(|| AppError::validation("/blob", "blob is required."))?,
        )
        .map_err(|error| AppError::validation("/blob", format!("Invalid blob: {error}.")))?;
        let inner = self.lock();
        let service = inner
            .service
            .as_ref()
            .ok_or_else(|| not_configured(&inner))?
            .clone();
        drop(inner);
        let fresh = service
            .refresh(self.clock.now(), false)
            .map_err(AppError::from)?;
        if !agendar_core::reduce::evidence::blob_referenced(&fresh.events, &project, &blob, true) {
            return Err(AppError::new(
                ErrorCode::NotFound.as_str(),
                "That report is not part of this project.",
            ));
        }
        let verified =
            agendar_core::vault::blobs::verified_blob_path(service.vault(), &project, &blob)
                .map_err(AppError::from)?;
        let path = match blob.ext {
            BlobExt::Html | BlobExt::Svg => report_open::write_sandboxed_copy(
                &verified,
                blob.ext,
                &service
                    .local()
                    .tmp_dir(service.vault().id())
                    .join("reports"),
                blob.sha256.as_str(),
            )
            .map_err(|error| {
                AppError::new(
                    ErrorCode::Io.as_str(),
                    format!("Cannot prepare the report for viewing: {error}."),
                )
            })?,
            _ => verified,
        };
        open_with_system(&path).map_err(|error| {
            AppError::new(
                ErrorCode::Io.as_str(),
                format!("Cannot open the report: {error}."),
            )
        })?;
        Ok(json!({"opened": true}))
    }

    pub fn motion(&self) -> bool {
        self.lock().preferences.motion
    }

    pub fn live_notice_count(&self) -> usize {
        self.lock().notices.len()
    }
}

const MEDIA_TOKEN_TTL_S: i64 = 60;
const VIDEO_TOKEN_TTL_S: i64 = 600;

fn mime_for(ext: BlobExt) -> Option<&'static str> {
    match ext {
        BlobExt::Bin => None,
        BlobExt::Txt => Some("text/plain"),
        BlobExt::Md => Some("text/markdown"),
        BlobExt::Html => Some("text/html"),
        BlobExt::Png => Some("image/png"),
        BlobExt::Jpg => Some("image/jpeg"),
        BlobExt::Webp => Some("image/webp"),
        BlobExt::Gif => Some("image/gif"),
        BlobExt::Mp4 => Some("video/mp4"),
        BlobExt::Webm => Some("video/webm"),
        BlobExt::Svg => Some("image/svg+xml"),
    }
}

fn is_text(ext: BlobExt) -> bool {
    matches!(ext, BlobExt::Txt | BlobExt::Md | BlobExt::Html)
}

fn is_media(ext: BlobExt) -> bool {
    matches!(
        ext,
        BlobExt::Png | BlobExt::Jpg | BlobExt::Webp | BlobExt::Gif | BlobExt::Mp4 | BlobExt::Webm
    )
}

fn check_result_str(result: CheckResult) -> &'static str {
    match result {
        CheckResult::Passed => "passed",
        CheckResult::Failed => "failed",
        CheckResult::NotProven => "not_proven",
    }
}

fn media_not_found() -> AppError {
    AppError::new(ErrorCode::NotFound.as_str(), "Media is not available.")
        .with_hint("The media link may have expired; reopen the report or delivery.")
}

fn parse_expected_fields(value: Option<&Value>) -> ApiResult<BTreeMap<String, Sha256>> {
    let Some(Value::Object(map)) = value else {
        return Err(AppError::validation(
            "/expected_fields",
            "expected_fields is required.",
        ));
    };
    let mut fields = BTreeMap::new();
    for (field, token) in map {
        if field.trim().is_empty() || field.chars().count() > 40 {
            return Err(AppError::validation(
                "/expected_fields",
                "expected_fields contains an invalid field name.",
            ));
        }
        let token = token.as_str().ok_or_else(|| {
            AppError::validation(
                "/expected_fields",
                "expected_fields values must be revision strings.",
            )
        })?;
        fields.insert(field.clone(), Sha256::parse(token).map_err(AppError::from)?);
    }
    Ok(fields)
}

fn parse_rule(value: Option<&Value>) -> ApiResult<RuleSet> {
    let value = value.ok_or_else(|| AppError::validation("/rule", "rule is required."))?;
    let rule_id = agendar_core::model::RuleId::parse(
        value
            .get("rule_id")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::validation("/rule/rule_id", "rule_id is required."))?,
    )
    .map_err(AppError::from)?;
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::validation("/rule/text", "text is required."))?
        .trim()
        .to_owned();
    if text.trim().is_empty() || text.trim().chars().count() > 500 {
        return Err(AppError::validation(
            "/rule/text",
            "A house rule must be 1..=500 characters.",
        ));
    }
    let enabled = value
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    Ok(RuleSet {
        rule_id,
        text,
        enabled,
    })
}

fn parse_save_rule(value: Option<&Value>) -> ApiResult<Option<RuleSet>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let rule_id = agendar_core::model::RuleId::parse(
                value
                    .get("rule_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppError::validation("/save_rule/rule_id", "rule_id is required.")
                    })?,
            )
            .map_err(AppError::from)?;
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::validation("/save_rule/text", "text is required."))?
                .trim()
                .to_owned();
            if text.trim().is_empty() || text.trim().chars().count() > 500 {
                return Err(AppError::validation(
                    "/save_rule/text",
                    "A house rule must be 1..=500 characters.",
                ));
            }
            Ok(Some(RuleSet {
                rule_id,
                text,
                enabled: true,
            }))
        }
    }
}

fn collect_lines(vault: &Vault, lines: &mut Vec<String>) {
    collect_jsonl(&vault.root().join("projects"), lines);
}

fn collect_jsonl(directory: &std::path::Path, lines: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl(&path, lines);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            lines.extend(
                text.lines()
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned),
            );
        }
    }
}

fn local_runtime(inner: &Inner) -> agendar_core::runtime::RuntimeState {
    inner
        .service
        .as_ref()
        .and_then(|service| service.runtime().ok())
        .unwrap_or_default()
}

fn working_count(state: &State) -> usize {
    let mut total = 0usize;
    for project in state.projects.values() {
        if project.summary.archived {
            continue;
        }
        let mut sessions = BTreeSet::new();
        let mut moving_steps = 0usize;
        for feature in project.features.values() {
            if !feature.paused && agendar_core::reduce::motion::is_moving(feature) {
                moving_steps += 1;
                if let Some(session) = &feature.session {
                    sessions.insert(session.clone());
                }
            }
        }
        let observed_working = project
            .observed_agents
            .iter()
            .filter(|agent| agent.state == agendar_core::model::ObservedState::Working)
            .count();
        total += (sessions.len() + observed_working).max(moving_steps);
    }
    total
}

fn project_count(state: &State) -> usize {
    state
        .projects
        .values()
        .filter(|project| !project.summary.archived)
        .count()
}

fn needs_count(state: &State, preferences: &crate::preferences::Preferences) -> usize {
    state
        .projects
        .values()
        .flat_map(|project| project.needs_you.iter())
        .filter(|need| agendar_core::reduce::attention::is_active_need(need))
        .filter(|need| need.snoozed_until.is_none() && !preferences.dismissed.contains(&need.id))
        .count()
}

fn changed_event(
    inner: &Inner,
    state: &State,
    events: &[Event],
    generation: u64,
    now: UtcTime,
    hint: &str,
) -> Value {
    let mut projects: Vec<&str> = state.projects.keys().map(ProjectSlug::as_str).collect();
    projects.sort_unstable();
    let host = inner.service.as_ref().map(|service| service.host().clone());
    let mut new_events: Vec<&Event> = events
        .iter()
        .filter(|event| !inner.seen_events.contains(&event.id))
        .collect();
    new_events.sort_by(|left, right| {
        (left.ts.canonical(), left.id.as_str()).cmp(&(right.ts.canonical(), right.id.as_str()))
    });
    let mut pulses: Vec<Value> = Vec::new();
    for event in &new_events {
        if !matches!(
            event.payload,
            EventPayload::Pulse(_) | EventPayload::WorkProgress(_)
        ) {
            continue;
        }
        let Some(node) = &event.refs.node else {
            continue;
        };
        pulses.push(json!({
            "id": event.id,
            "project": event.project,
            "node": node,
            "host": event.writer.host(),
            "event_ts": event.ts,
        }));
    }
    let batch = if new_events.is_empty() {
        if hint == "time" { "time" } else { hint }
    } else if host
        .as_ref()
        .is_some_and(|host| new_events.iter().any(|event| event.writer.host() != host))
    {
        "sync"
    } else {
        "local"
    };
    json!({
        "v": 1,
        "epoch": inner.epoch,
        "generation": generation,
        "event_set_digest": state.event_set_digest,
        "as_of": now,
        "projects": projects,
        "pulses": pulses,
        "batch": batch,
    })
}

fn remember(inner: &mut Inner, state: &State, events: &[Event], seed_unblocks: bool) {
    for event in events {
        inner.seen_events.insert(event.id.clone());
    }
    if seed_unblocks {
        for project in state.projects.values() {
            for decision in project.decisions.values() {
                if let Some(receipt) = &decision.effective_receipt
                    && project
                        .receipts
                        .get(receipt)
                        .is_some_and(|receipt| receipt.source == ReceiptSource::Human)
                {
                    inner
                        .unblocked
                        .insert(format!("answered:{}", receipt.as_str()));
                }
                if !decision.ack_history.is_empty()
                    && let Some(answer) = &decision.applied_answer
                {
                    inner.unblocked.insert(format!("acked:{}", answer.as_str()));
                }
            }
        }
    }
    inner.previous_state = Some(state.clone());
}

fn unblock_events(inner: &mut Inner, state: &State) -> Vec<Value> {
    let mut events: Vec<Value> = Vec::new();
    let previous = inner.previous_state.clone();
    for (slug, project) in &state.projects {
        let empty = agendar_core::model::ProjectState {
            resources: BTreeMap::new(),
            points: BTreeMap::new(),
            summary: project.summary.clone(),
            features: BTreeMap::new(),
            decisions: BTreeMap::new(),
            receipts: BTreeMap::new(),
            deliveries: BTreeMap::new(),
            rules: Vec::new(),
            policy: project.policy.clone(),
            sessions: BTreeMap::new(),
            needs_you: Vec::new(),
            reports: Vec::new(),
            observed_agents: Vec::new(),
            mail: BTreeMap::new(),
            mail_deleted: Default::default(),
            mail_tags: Vec::new(),
            mail_tag_aliases: BTreeMap::new(),
            wake: agendar_core::model::ProjectWakeState::default(),
        };
        let before = previous
            .as_ref()
            .and_then(|previous| previous.projects.get(slug))
            .unwrap_or(&empty);
        for decision in project.decisions.values() {
            let released = released_nodes(before, project, &decision.node);
            if let Some(receipt) = &decision.effective_receipt
                && project
                    .receipts
                    .get(receipt)
                    .is_some_and(|receipt| receipt.source == ReceiptSource::Human)
            {
                let key = format!("answered:{}", receipt.as_str());
                if inner.unblocked.insert(key) {
                    inner.releases.insert(receipt.clone(), released.clone());
                    events.push(unblock_value(
                        receipt,
                        slug,
                        &decision.id,
                        &released,
                        "answered",
                    ));
                }
            }
            if decision.ack_history.is_empty() {
                continue;
            }
            let Some(answer) = decision.applied_answer.clone() else {
                continue;
            };
            let key = format!("acked:{}", answer.as_str());
            if !inner.unblocked.insert(key) {
                continue;
            }
            let released = inner.releases.get(&answer).cloned().unwrap_or_default();
            events.push(unblock_value(
                &answer,
                slug,
                &decision.id,
                &released,
                "acked",
            ));
        }
    }
    events
}

fn unblock_value(
    answer_id: &EventId,
    project: &ProjectSlug,
    ask: &EventId,
    released: &[String],
    phase: &str,
) -> Value {
    json!({
        "v": 1,
        "answer_id": answer_id,
        "project": project.as_str(),
        "from": format!("decision:{}", ask.as_str()),
        "released": released,
        "phase": phase,
    })
}

fn fold_appended(before: &[Event], appended: &[Event], now: UtcTime) -> State {
    let mut events = Vec::with_capacity(before.len() + appended.len());
    events.extend_from_slice(before);
    events.extend_from_slice(appended);
    agendar_core::reduce::reduce(&events, &agendar_core::reduce::ReduceContext { as_of: now })
}

fn released_nodes(
    before: &agendar_core::model::ProjectState,
    after: &agendar_core::model::ProjectState,
    node: &agendar_core::model::NodePath,
) -> Vec<String> {
    let affected = affected_nodes(after, node);
    let mut released = Vec::new();
    for (path, feature) in &after.features {
        if !affected.contains(path) {
            continue;
        }
        let was_open = before
            .features
            .get(path)
            .is_some_and(|previous| previous.gate == agendar_core::model::Gate::Open);
        if was_open {
            continue;
        }
        if feature.gate == agendar_core::model::Gate::Open && feature.waits_on.is_empty() {
            released.push(path.as_str().to_owned());
        }
    }
    released.sort();
    released
}

fn affected_nodes(
    project: &agendar_core::model::ProjectState,
    node: &agendar_core::model::NodePath,
) -> BTreeSet<agendar_core::model::NodePath> {
    let mut adjacency: BTreeMap<
        agendar_core::model::NodePath,
        BTreeSet<agendar_core::model::NodePath>,
    > = BTreeMap::new();
    for (path, feature) in &project.features {
        for upstream in &feature.accepted_depends_on {
            adjacency
                .entry(upstream.clone())
                .or_default()
                .insert(path.clone());
        }
    }
    let mut affected: BTreeSet<agendar_core::model::NodePath> =
        agendar_core::reduce::graph::descendants(&adjacency, node)
            .into_iter()
            .collect();
    affected.insert(node.clone());
    affected
}

fn decide_receipt(decision: &DecisionState) -> Option<EventId> {
    decision.effective_receipt.clone()
}

pub fn config_revision(config: &Config) -> Sha256 {
    projection::revision(json!(["config", config.revision, config.vault]))
}

fn apply_bundled_cli(service: &mut Service) {
    if let Ok(path) = bundled_cli_path() {
        service.set_cli_path(path);
    }
}

#[derive(Debug, Clone, Default)]
struct LocalUsageSnapshot {
    totals_24h: BTreeMap<ProjectSlug, agendar_core::runtime::usage::TokenUsage>,
    hours_30d: BTreeMap<ProjectSlug, Vec<(i64, Vec<agendar_core::model::UsageBucketRow>)>>,
    session_hours_30d:
        BTreeMap<ProjectSlug, Vec<(i64, Vec<agendar_core::model::SessionBucketRow>)>>,
    unattributed: [Vec<agendar_core::model::UsageBucketRow>; 3],
    prices: Option<std::sync::Arc<agendar_core::pricing::Pricer>>,
}

fn project_extras(
    index: &Index,
    project: &ProjectState,
    now: UtcTime,
    waiting: &BTreeSet<EventId>,
    usage_snap: &LocalUsageSnapshot,
    local_host: Option<&HostId>,
) -> projection::ProjectExtras {
    let events = recent_project_events(
        index,
        &project.summary.slug,
        project_stats::STATS_EVENT_WINDOW,
    )
    .unwrap_or_default();
    let mut stats = project_stats::build(project, &events, now);
    let reports = agendar_core::index::query::usage_reported_events(
        index,
        &project.summary.slug,
        now.add_millis(-agendar_core::reduce::usage_rollup::LOOKBACK_MS),
    )
    .unwrap_or_default();
    let local_24h = usage_snap.totals_24h.get(&project.summary.slug).cloned();
    let local_has_logs = local_24h.as_ref().is_some_and(|u| !u.is_empty());
    stats.tokens = agendar_core::reduce::usage_rollup::project_tokens_24h(
        local_host, local_24h, &reports, now,
    );
    if let Some(analytics) = stats.analytics.as_mut() {
        let local_hours = usage_snap
            .hours_30d
            .get(&project.summary.slug)
            .map(Vec::as_slice);
        let token_analytics = agendar_core::reduce::usage_rollup::project_token_analytics(
            local_host,
            local_hours,
            local_has_logs,
            &reports,
            now,
            usage_snap.prices.as_deref(),
        );
        analytics.token_hours_24h = token_analytics.hours_24h;
        analytics.token_models_24h = token_analytics.models_24h;
        analytics.token_models_7d = token_analytics.models_7d;
        analytics.token_models_30d = token_analytics.models_30d;
        analytics.token_slots = token_analytics.slots;
        analytics.token_hosts = token_analytics.hosts;
        analytics.tokens_7d = token_analytics.tokens_7d;
        analytics.tokens_30d = token_analytics.tokens_30d;
        analytics.price_24h = token_analytics.price_24h;
        analytics.price_7d = token_analytics.price_7d;
        analytics.price_30d = token_analytics.price_30d;
        analytics.price_table = token_analytics.price_table;
        let [day, week, month] = &usage_snap.unattributed;
        let pricer = usage_snap.prices.as_deref();
        analytics.unattributed_24h = agendar_core::reduce::usage_rollup::priced_usage(day, pricer);
        analytics.unattributed_7d = agendar_core::reduce::usage_rollup::priced_usage(week, pricer);
        analytics.unattributed_30d =
            agendar_core::reduce::usage_rollup::priced_usage(month, pricer);
        let mut reports = reports;
        reports.extend(
            agendar_core::index::query::usage_by_session_events(
                index,
                &project.summary.slug,
                now.add_millis(-agendar_core::reduce::usage_rollup::LOOKBACK_MS),
            )
            .unwrap_or_default(),
        );
        let sessions = agendar_core::reduce::usage_sessions::project_session_analytics(
            local_host,
            usage_snap
                .session_hours_30d
                .get(&project.summary.slug)
                .map(Vec::as_slice),
            &reports,
            now,
            usage_snap.prices.as_deref(),
        );
        analytics.token_sessions_24h = sessions.sessions_24h;
        analytics.token_sessions_7d = sessions.sessions_7d;
        analytics.token_sessions_30d = sessions.sessions_30d;
    }
    let activity_slice = &events[events.len().saturating_sub(activity::ACTIVITY_EVENT_WINDOW)..];
    projection::ProjectExtras {
        activity: activity::build(project, activity_slice),
        stats,
        listening: agendar_core::reduce::attention::listening(project, waiting),
    }
}

pub const MAX_EXTERNAL_URL_BYTES: usize = 2048;

pub fn validate_external_url(raw: &str) -> ApiResult<String> {
    if raw.is_empty()
        || raw.len() > MAX_EXTERNAL_URL_BYTES
        || raw.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(AppError::validation(
            "/url",
            "Only a well-formed https URL may be opened.",
        ));
    }
    let parsed = tauri::Url::parse(raw)
        .map_err(|_| AppError::validation("/url", "Only a well-formed https URL may be opened."))?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none_or(str::is_empty)
    {
        return Err(AppError::validation(
            "/url",
            "Only https URLs without embedded credentials may be opened.",
        ));
    }
    Ok(parsed.as_str().to_owned())
}

fn open_url_with_system(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg("--").arg(url);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

fn open_with_system(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

fn project_extras_all(
    index: &Index,
    state: &State,
    now: UtcTime,
    waiting: &BTreeSet<EventId>,
    usage_snap: &LocalUsageSnapshot,
    local_host: Option<&HostId>,
) -> BTreeMap<String, projection::ProjectExtras> {
    state
        .projects
        .iter()
        .map(|(slug, project)| {
            (
                slug.as_str().to_owned(),
                project_extras(index, project, now, waiting, usage_snap, local_host),
            )
        })
        .collect()
}

fn not_configured(inner: &Inner) -> AppError {
    if let Some(open_error) = &inner.open_error {
        return AppError::new(
            ErrorCode::Context.as_str(),
            format!(
                "The configured Vault cannot be opened: {}.",
                open_error.message()
            ),
        )
        .with_hint("Choose a valid Vault folder in setup.")
        .with_detail(
            "expected_config_revision",
            config_revision(&inner.config).as_str(),
        )
        .with_detail(
            "expected_preferences_revision",
            inner.preferences.wire_revision().as_str(),
        );
    }
    AppError::new(
        ErrorCode::Context.as_str(),
        "Agendar is not configured for a Vault yet.",
    )
    .with_hint("Choose a Vault folder in setup.")
    .with_detail(
        "expected_config_revision",
        config_revision(&inner.config).as_str(),
    )
    .with_detail(
        "expected_preferences_revision",
        inner.preferences.wire_revision().as_str(),
    )
}

fn answer_denied(denial: AnswerDenial) -> AppError {
    match denial {
        AnswerDenial::Refused {
            refusal: Refusal::AlreadyAnswered | Refusal::Withdrawn,
            revision_current: true,
        } => AppError::new(
            ErrorCode::StaleAnswer.as_str(),
            "This decision is no longer open.",
        )
        .with_hint("Refresh the current card."),
        AnswerDenial::Refused {
            refusal: Refusal::SurfaceNotAllowed,
            ..
        } => AppError::forbidden("This surface may not answer this decision."),
        AnswerDenial::Refused { .. } | AnswerDenial::UnknownOption => stale_answer(),
        AnswerDenial::OwnAnswerMissing => {
            AppError::validation("/own_answer", "Write your answer first.")
        }
        AnswerDenial::OwnAnswerTooLong => AppError::validation(
            "/own_answer",
            format!(
                "Keep your answer within {} characters.",
                agendar_core::model::OWN_ANSWER_MAX
            ),
        ),
        AnswerDenial::EchoMismatch => AppError::validation(
            "/echo_label",
            "The echoed label does not match the current chosen option.",
        )
        .with_hint("Review the refreshed card and choose again."),
        AnswerDenial::EchoMissing => AppError::validation(
            "/echo_label",
            "Echo the chosen option label before answering.",
        ),
    }
}

fn stale_answer() -> AppError {
    AppError::new(
        ErrorCode::StaleAnswer.as_str(),
        "The decision changed after it was prepared.",
    )
    .with_hint("Review the refreshed card and prepare the answer again.")
}

fn stale_config_error() -> AgendarError {
    AgendarError::new(
        ErrorCode::StaleAnswer,
        "Settings on this computer changed after this page read them.",
    )
    .with_hint("Review the refreshed values and try again.")
}

fn request_conflict() -> AppError {
    AppError::new(
        ErrorCode::RequestConflict.as_str(),
        "This request id was already used with different input.",
    )
    .with_hint("Use a new request id for a different action.")
}

fn required_str<'a>(request: &'a Value, name: &str) -> ApiResult<&'a str> {
    request
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::validation(format!("/{name}"), format!("{name} is required.")))
}

fn optional_str<'a>(request: &'a Value, name: &str) -> Option<&'a str> {
    request.get(name).and_then(Value::as_str)
}

fn parse_done_when(
    value: Option<&Value>,
) -> ApiResult<Option<Vec<agendar_core::model::Criterion>>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|error| {
                AppError::validation("/done_when", format!("Invalid criteria: {error}."))
            }),
    }
}

fn parse_eta_field(value: Option<&Value>) -> ApiResult<Option<agendar_core::model::EtaRange>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|error| {
                AppError::validation("/expected_eta", format!("Invalid ETA: {error}."))
            }),
    }
}

fn config_cli_path() -> ApiResult<(PathBuf, PathBuf)> {
    let cli = bundled_cli_path()?;
    let home = home_dir().map_err(AppError::from)?;
    Ok((
        agendar_core::runtime::install::stable_cli_path(&cli, &home),
        home,
    ))
}

pub fn bundled_cli_path() -> ApiResult<PathBuf> {
    if let Some(value) = std::env::var_os("AGENDAR_CLI_PATH") {
        let path = PathBuf::from(value);
        return path.canonicalize().map_err(|error| {
            AppError::new(
                ErrorCode::Context.as_str(),
                format!("AGENDAR_CLI_PATH does not resolve: {error}."),
            )
            .with_detail("cli_path", "AGENDAR_CLI_PATH")
        });
    }
    let name = if cfg!(windows) {
        "agendar.exe"
    } else {
        "agendar"
    };
    let exe = std::env::current_exe().map_err(|error| {
        AppError::new(
            ErrorCode::Io.as_str(),
            format!("Cannot resolve the app executable: {error}."),
        )
    })?;
    let candidate = exe
        .parent()
        .map(|parent| parent.join(name))
        .unwrap_or_else(|| PathBuf::from(name));
    candidate.canonicalize().map_err(|error| {
        AppError::new(
            ErrorCode::Context.as_str(),
            format!("The bundled agendar CLI was not found next to the app: {error}."),
        )
        .with_hint(
            "Rebuild with `pnpm -C app run bundle:cli`, or set AGENDAR_CLI_PATH for development.",
        )
        .with_detail("cli_path", candidate.to_string_lossy())
    })
}
