use std::collections::{BTreeMap, BTreeSet};

use crate::model::event::{
    CloseReason, DeadlineUpdate, Event, EventPayload, FeatureKind, PlanFeature, ProjectDeclared,
    WorkProgress, WorkStatus,
};
use crate::model::ids::{EtaRange, EventId, Harness, HostId, NodePath, SessionId, UtcTime};
use crate::model::state::{
    ClaimState, Correction, CorrectionRule, EtaState, FeatureState, Gate, GraphNodeId, Lease,
    Liveness, Phase, Progress, TakenFrom,
};
use crate::reduce::{CausalView, FoldNote};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touch {
    pub last: UtcTime,
    pub owner: bool,
}

impl Touch {
    pub fn record(touches: &mut BTreeMap<NodePath, Touch>, event: &Event) {
        let Some(node) = event.refs.node.as_ref() else {
            return;
        };
        let owner = event.writer.is_operator();
        touches
            .entry(node.clone())
            .and_modify(|touch| {
                touch.last = touch.last.max(event.ts);
                touch.owner |= owner;
            })
            .or_insert(Touch {
                last: event.ts,
                owner,
            });
    }
}

pub fn human_decided<'a>(
    receipts: impl Iterator<Item = &'a crate::model::state::Receipt>,
) -> BTreeSet<NodePath> {
    receipts
        .filter(|receipt| receipt.source == crate::model::state::ReceiptSource::Human)
        .map(|receipt| receipt.node.clone())
        .collect()
}

#[derive(Debug, Clone)]
pub struct Patch<T> {
    pub value: T,
    pub source: EventId,
    pub order: usize,
    pub writer: String,
    pub seq: u64,
    pub human: bool,
}

impl<T> Patch<T> {
    pub fn outranks(&self, other: &Self) -> bool {
        match (self.human, other.human) {
            (true, false) => true,
            (false, true) => false,
            _ if self.writer == other.writer => self.seq > other.seq,
            _ => self.order > other.order,
        }
    }
}

fn offer<T>(slot: &mut Option<Patch<T>>, incoming: Patch<T>) {
    if slot
        .as_ref()
        .is_none_or(|current| incoming.outranks(current))
    {
        *slot = Some(incoming);
    }
}

fn patch<T>(value: T, event: &Event, order: usize) -> Patch<T> {
    Patch {
        value,
        source: event.id.clone(),
        order,
        writer: event.writer.to_string(),
        seq: event.seq,
        human: event.writer.is_operator(),
    }
}

#[derive(Debug, Default)]
pub struct Declaration {
    pub title: Option<Patch<String>>,
    pub brief: Option<Patch<String>>,
    pub goal: Option<Patch<String>>,
    pub glyph: Option<Patch<String>>,
    pub archived: Option<Patch<bool>>,
    pub icon: Option<Patch<crate::model::BlobRef>>,
}

impl Declaration {
    pub fn apply(&mut self, event: &Event, order: usize) {
        let EventPayload::ProjectDeclared(ProjectDeclared {
            title,
            brief,
            goal,
            glyph,
            archived,
            icon,
            ..
        }) = &event.payload
        else {
            return;
        };
        if let Some(value) = title {
            offer(&mut self.title, patch(value.clone(), event, order));
        }
        if let Some(value) = brief {
            offer(&mut self.brief, patch(value.clone(), event, order));
        }
        if let Some(value) = goal {
            offer(&mut self.goal, patch(value.clone(), event, order));
        }
        if let Some(value) = glyph {
            offer(&mut self.glyph, patch(value.clone(), event, order));
        }
        if let Some(value) = archived {
            offer(&mut self.archived, patch(*value, event, order));
        }
        if let Some(value) = icon {
            offer(&mut self.icon, patch(value.clone(), event, order));
        }
    }
}

#[derive(Debug, Clone)]
pub struct AttemptFold {
    pub id: EventId,
    pub session: SessionId,
    pub started_by: SessionId,
    pub sessions: BTreeSet<SessionId>,
    pub deliveries: Vec<EventId>,
    pub harness: Harness,
    pub started_at: UtcTime,
    pub order: usize,
    pub start_eta: Option<EtaRange>,
    pub eta: Option<EtaRange>,
    pub eta_ts: UtcTime,
    pub eta_order: usize,
    pub status: WorkStatus,
    pub status_event: Option<EventId>,
    pub status_ts: Option<UtcTime>,
    pub first_completion: Option<(usize, UtcTime)>,
    pub causes: BTreeSet<EventId>,
    pub applied: BTreeSet<EventId>,
    pub start_basis: BTreeSet<EventId>,
    pub eta_signals: Vec<(usize, UtcTime)>,
    pub before_drop: Option<DropUndo>,
    pub settle: crate::reduce::settle::Settle,
    pub last_word: (UtcTime, EventId),
    pub words: Vec<EventId>,
    pub reconciled_by: Option<SessionId>,
}

#[derive(Debug, Clone)]
pub struct DropUndo {
    pub order: usize,
    pub event: EventId,
    pub status: WorkStatus,
    pub status_event: Option<EventId>,
    pub status_ts: Option<UtcTime>,
}

impl AttemptFold {
    pub fn heard(&mut self, event: &Event) {
        if event.ts >= self.last_word.0 {
            self.last_word = (event.ts, event.id.clone());
        }
        if event.id != self.id && event.writer.session() == Some(&self.session) {
            self.words.push(event.id.clone());
        }
        if matches!(event.payload, EventPayload::Delivery(_)) {
            self.deliveries.push(event.id.clone());
        }
    }

    pub fn accepted_at(&self) -> Option<(usize, UtcTime)> {
        if self.status == WorkStatus::Dropped {
            return None;
        }
        (self.settle.phase == Some(crate::reduce::settle::SettlePhase::Accepted))
            .then_some(self.settle.delivered)
            .flatten()
    }

    pub fn completion(&self) -> Option<(usize, UtcTime)> {
        match (self.first_completion, self.accepted_at()) {
            (Some(done), Some(accepted)) => Some(if accepted.1.millis() < done.1.millis() {
                accepted
            } else {
                done
            }),
            (done, accepted) => done.or(accepted),
        }
    }
}

fn close_by_owner(attempt: &mut AttemptFold, act: &OwnerActFold, seen_finish: bool) {
    let status = match act.kind {
        OwnerActKind::Drop | OwnerActKind::Supersede => WorkStatus::Dropped,
        OwnerActKind::Reopen if attempt.status == WorkStatus::Started => WorkStatus::Dropped,
        OwnerActKind::Reopen => return,
        OwnerActKind::Complete => match attempt.status {
            WorkStatus::Done | WorkStatus::Verified if seen_finish => return,
            _ => WorkStatus::Done,
        },
    };
    attempt.status = status;
    attempt.status_event = Some(act.event.clone());
    attempt.status_ts = Some(act.ts);
    attempt.before_drop = None;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyChange {
    pub order: usize,
    pub ts: UtcTime,
    pub depends_on: Vec<NodePath>,
}

#[derive(Debug)]
pub struct FeatureFold {
    pub node: NodePath,
    pub title: Option<Patch<String>>,
    pub slice: Option<Patch<String>>,
    pub demo_kind: Option<Patch<crate::model::cards::DemoKind>>,
    pub milestone: Option<Patch<String>>,
    pub deadline: Option<Patch<Option<UtcTime>>>,
    pub priority: Option<Patch<u8>>,
    pub paused: Option<Patch<bool>>,
    pub handoff: Option<Patch<bool>>,
    pub kind: Option<Patch<FeatureKind>>,
    pub watch_for: Option<Patch<String>>,
    pub heartbeat_s: Option<Patch<u32>>,
    pub depends_on: Option<Patch<Vec<NodePath>>>,
    pub depends_on_history: Vec<DependencyChange>,
    pub attempts: BTreeMap<EventId, AttemptFold>,
    pub current_attempt: Option<EventId>,
    pub start_conflicts: Vec<EventId>,
    pub handoff_events: BTreeSet<EventId>,
    pub last_pulse: Option<(usize, EventId)>,
    pub unstarted_drop: Option<EventId>,
    pub owner_acts: Vec<OwnerActFold>,
    pub owner_ruling: Option<OwnerActFold>,
    pub reopened: Option<EventId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerActKind {
    Drop,
    Complete,
    Supersede,
    Reopen,
}

#[derive(Debug, Clone)]
pub struct OwnerActFold {
    pub event: EventId,
    pub ts: UtcTime,
    pub kind: OwnerActKind,
    pub note: Option<String>,
    pub superseded_by: Option<NodePath>,
}

impl Default for FeatureFold {
    fn default() -> Self {
        Self {
            node: NodePath::parse("unset").expect("fixed placeholder node"),
            title: None,
            slice: None,
            demo_kind: None,
            milestone: None,
            deadline: None,
            priority: None,
            paused: None,
            handoff: None,
            kind: None,
            watch_for: None,
            heartbeat_s: None,
            depends_on: None,
            depends_on_history: Vec::new(),
            attempts: BTreeMap::new(),
            current_attempt: None,
            start_conflicts: Vec::new(),
            handoff_events: BTreeSet::new(),
            last_pulse: None,
            unstarted_drop: None,
            owner_acts: Vec::new(),
            owner_ruling: None,
            reopened: None,
        }
    }
}

impl FeatureFold {
    pub fn new(node: NodePath) -> Self {
        Self {
            node,
            ..Self::default()
        }
    }

    pub fn is_watch(&self) -> bool {
        self.kind
            .as_ref()
            .is_some_and(|patch| patch.value.is_watch())
    }

    pub fn apply(&mut self, event: &Event, order: usize) {
        let EventPayload::PlanFeature(body) = &event.payload else {
            return;
        };
        let PlanFeature {
            title,
            depends_on,
            slice,
            demo_kind,
            milestone,
            deadline,
            priority,
            paused,
            handoff,
            kind,
            watch_for,
            heartbeat_s,
            ..
        } = body;
        if let Some(value) = title {
            offer(&mut self.title, patch(value.clone(), event, order));
        }
        if let Some(value) = slice {
            offer(&mut self.slice, patch(value.clone(), event, order));
        }
        if let Some(value) = demo_kind {
            offer(&mut self.demo_kind, patch(*value, event, order));
        }
        if let Some(value) = milestone {
            offer(&mut self.milestone, patch(value.clone(), event, order));
        }
        if let Some(value) = deadline {
            let value = match value {
                DeadlineUpdate::Set { value } => Some(*value),
                DeadlineUpdate::Clear => None,
            };
            offer(&mut self.deadline, patch(value, event, order));
        }
        if let Some(value) = priority {
            offer(&mut self.priority, patch(*value, event, order));
        }
        if let Some(value) = paused {
            offer(&mut self.paused, patch(*value, event, order));
        }
        if let Some(value) = handoff {
            if *value {
                self.handoff_events.insert(event.id.clone());
            }
            offer(&mut self.handoff, patch(*value, event, order));
        }
        if let Some(value) = kind {
            offer(&mut self.kind, patch(*value, event, order));
        }
        if let Some(value) = watch_for {
            offer(&mut self.watch_for, patch(value.clone(), event, order));
        }
        if let Some(value) = heartbeat_s {
            offer(&mut self.heartbeat_s, patch(*value, event, order));
        }
        if let Some(value) = depends_on {
            let incoming = patch(value.clone(), event, order);
            let wins = self
                .depends_on
                .as_ref()
                .is_none_or(|current| incoming.outranks(current));
            offer(&mut self.depends_on, incoming);
            if wins {
                self.depends_on_history.push(DependencyChange {
                    order,
                    ts: event.ts,
                    depends_on: value.clone(),
                });
            }
        }
    }

    pub fn apply_progress(
        &mut self,
        event: &Event,
        order: usize,
        causal: &CausalView<'_>,
    ) -> Option<FoldNote> {
        let EventPayload::WorkProgress(body) = &event.payload else {
            return None;
        };
        let WorkProgress {
            agent, status, eta, ..
        } = body;
        match status {
            WorkStatus::Started => {
                if eta.is_none() && !self.is_watch() {
                    return Some(FoldNote::invalid("a started attempt requires an ETA range"));
                }
                if let Some(current) = self.current_attempt.clone()
                    && causal.before(&current, &event.id)
                    && !event.refs.causes.contains(&current)
                    && self.closed_by(&current, causal).is_none()
                {
                    return Some(FoldNote::invalid(
                        "a restart must cite the current attempt in refs.causes",
                    ));
                }
                let start_eta = if self.is_watch() { None } else { *eta };
                let attempt = AttemptFold {
                    id: event.id.clone(),
                    session: agent.session.clone(),
                    started_by: agent.session.clone(),
                    sessions: BTreeSet::from([agent.session.clone()]),
                    deliveries: Vec::new(),
                    harness: agent.harness,
                    started_at: event.ts,
                    order,
                    start_eta,
                    eta: start_eta,
                    eta_ts: event.ts,
                    eta_order: order,
                    status: WorkStatus::Started,
                    status_event: None,
                    status_ts: None,
                    first_completion: None,
                    causes: event.refs.causes.iter().cloned().collect(),
                    applied: event
                        .refs
                        .causes
                        .iter()
                        .chain(event.refs.basis.iter())
                        .cloned()
                        .collect(),
                    start_basis: event.refs.basis.iter().cloned().collect(),
                    eta_signals: Vec::new(),
                    before_drop: None,
                    settle: crate::reduce::settle::Settle::default(),
                    last_word: (event.ts, event.id.clone()),
                    words: Vec::new(),
                    reconciled_by: None,
                };
                let closed = self.closed_by(&event.id, causal).is_some();
                if let Some(current) = self.current_attempt.clone()
                    && !closed
                    && !self.reopened_between(&current, &event.id, causal)
                    && !attempt.causes.contains(&current)
                    && !self.start_conflicts.contains(&current)
                {
                    self.start_conflicts.push(current);
                }
                self.attempts.insert(event.id.clone(), attempt);
                self.current_attempt = Some(event.id.clone());
                None
            }
            WorkStatus::Dropped if event.refs.attempt.is_none() => {
                if !self.attempts.is_empty() {
                    return Some(FoldNote::invalid(
                        "this step has an attempt; drop it by attempt reference",
                    ));
                }
                if self.unstarted_drop.is_some() {
                    return Some(FoldNote::history("the step was already dropped"));
                }
                self.unstarted_drop = Some(event.id.clone());
                None
            }
            WorkStatus::Done | WorkStatus::Verified | WorkStatus::Dropped => {
                let Some(attempt_id) = event.refs.attempt.clone() else {
                    return Some(FoldNote::invalid(
                        "a non-started progress event requires an attempt reference",
                    ));
                };
                let Some(attempt) = self.attempts.get_mut(&attempt_id) else {
                    return Some(FoldNote::invalid("the referenced attempt is unknown"));
                };
                if attempt.status == WorkStatus::Dropped {
                    return Some(FoldNote::history(
                        "dropped is terminal until a new start; the status is history only",
                    ));
                }
                attempt.heard(event);
                attempt.applied.extend(
                    event
                        .refs
                        .causes
                        .iter()
                        .chain(event.refs.basis.iter())
                        .cloned(),
                );
                if *status == WorkStatus::Dropped {
                    attempt.before_drop = Some(DropUndo {
                        order,
                        event: event.id.clone(),
                        status: attempt.status,
                        status_event: attempt.status_event.clone(),
                        status_ts: attempt.status_ts,
                    });
                }
                if matches!(status, WorkStatus::Done | WorkStatus::Verified)
                    && attempt.first_completion.is_none()
                {
                    attempt.first_completion = Some((order, event.ts));
                }
                attempt.status = *status;
                attempt.status_event = Some(event.id.clone());
                attempt.status_ts = Some(event.ts);
                if !attempt.sessions.contains(&agent.session) {
                    attempt.reconciled_by = Some(agent.session.clone());
                }
                None
            }
        }
    }

    pub fn record_owner_act(&mut self, event: &Event) {
        let (kind, note, superseded_by) = match &event.payload {
            EventPayload::PlanDropped(body) => (OwnerActKind::Drop, body.note.clone(), None),
            EventPayload::PlanClosed(body) => match body.reason {
                CloseReason::Completed => (OwnerActKind::Complete, body.note.clone(), None),
                CloseReason::Superseded => (
                    OwnerActKind::Supersede,
                    body.note.clone(),
                    body.superseded_by.clone(),
                ),
            },
            EventPayload::PlanReopened(body) => (OwnerActKind::Reopen, body.note.clone(), None),
            _ => return,
        };
        self.owner_acts.push(OwnerActFold {
            event: event.id.clone(),
            ts: event.ts,
            kind,
            note,
            superseded_by,
        });
    }

    fn ruling(&self, start: Option<&EventId>, causal: &CausalView<'_>) -> Option<&OwnerActFold> {
        let mut ruling: Option<&OwnerActFold> = None;
        for act in &self.owner_acts {
            if start.is_some_and(|start| causal.before(&act.event, start)) {
                continue;
            }
            if ruling.is_none_or(|current| current.kind != act.kind) {
                ruling = Some(act);
            }
        }
        ruling
    }

    pub fn closed_by(&self, start: &EventId, causal: &CausalView<'_>) -> Option<&OwnerActFold> {
        self.ruling(Some(start), causal)
    }

    fn reopened_between(
        &self,
        current: &EventId,
        start: &EventId,
        causal: &CausalView<'_>,
    ) -> bool {
        self.owner_acts.iter().any(|act| {
            act.kind == OwnerActKind::Reopen
                && !causal.before(&act.event, current)
                && causal.before(&act.event, start)
        })
    }

    pub fn settle_owner_drops(&mut self, causal: &CausalView<'_>) {
        if self.owner_acts.is_empty() {
            return;
        }
        if self.attempts.is_empty() {
            let Some(ruling) = self.ruling(None, causal).cloned() else {
                return;
            };
            match ruling.kind {
                OwnerActKind::Drop | OwnerActKind::Supersede => {
                    self.unstarted_drop = Some(ruling.event.clone());
                    self.owner_ruling = Some(ruling);
                }
                OwnerActKind::Complete => {
                    self.unstarted_drop = None;
                    self.owner_ruling = Some(ruling);
                }
                OwnerActKind::Reopen => {
                    self.unstarted_drop = None;
                    self.reopened = Some(ruling.event);
                }
            }
            return;
        }
        let replaced: BTreeSet<EventId> = self
            .attempts
            .values()
            .flat_map(|attempt| attempt.causes.iter().cloned())
            .filter(|cause| self.attempts.contains_key(cause))
            .collect();
        let closing: BTreeMap<EventId, OwnerActFold> = self
            .attempts
            .keys()
            .filter_map(|id| Some((id.clone(), self.closed_by(id, causal)?.clone())))
            .collect();
        let history: BTreeSet<EventId> = closing
            .iter()
            .filter(|(id, act)| {
                self.attempts.values().any(|later| {
                    later.causes.contains(*id) && !causal.before(&act.event, &later.id)
                })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for attempt in self.attempts.values_mut() {
            if let Some(act) = closing.get(&attempt.id)
                && (attempt.status == WorkStatus::Started || !history.contains(&attempt.id))
            {
                let seen_finish = attempt
                    .status_event
                    .as_ref()
                    .is_some_and(|finish| causal.before(finish, &act.event));
                close_by_owner(attempt, act, seen_finish);
            }
        }
        let open = |id: &EventId| !closing.contains_key(id);
        if self.current_attempt.as_ref().is_some_and(open) {
            return;
        }
        let shown = self
            .attempts
            .values()
            .filter(|attempt| open(&attempt.id))
            .max_by_key(|attempt| attempt.order)
            .or_else(|| {
                self.attempts
                    .values()
                    .filter(|attempt| !replaced.contains(&attempt.id))
                    .min_by_key(|attempt| attempt.order)
            })
            .map(|attempt| attempt.id.clone());
        if shown.is_some() {
            self.current_attempt = shown;
        }
        let Some(current) = self.current() else {
            return;
        };
        let Some(act) = closing.get(&current.id) else {
            return;
        };
        if act.kind == OwnerActKind::Reopen {
            if current.status == WorkStatus::Dropped {
                self.reopened = Some(act.event.clone());
                self.current_attempt = None;
            }
        } else if current.status_event.as_ref() == Some(&act.event) {
            self.owner_ruling = Some(act.clone());
        }
    }

    pub fn dropped_by_owner(&self, attempt: &AttemptFold) -> bool {
        attempt.status != WorkStatus::Started
            && attempt
                .status_event
                .as_ref()
                .is_some_and(|id| self.owner_acts.iter().any(|act| &act.event == id))
    }

    pub fn completed_by_owner(&self, attempt: &AttemptFold) -> bool {
        attempt.status == WorkStatus::Done
            && attempt.status_event.as_ref().is_some_and(|id| {
                self.owner_acts
                    .iter()
                    .any(|act| &act.event == id && act.kind == OwnerActKind::Complete)
            })
    }

    pub fn owner_drop(&self) -> Option<&OwnerActFold> {
        self.owner_ruling
            .as_ref()
            .filter(|act| act.kind == OwnerActKind::Drop)
    }

    pub fn owner_close(&self) -> Option<&OwnerActFold> {
        self.owner_ruling
            .as_ref()
            .filter(|act| matches!(act.kind, OwnerActKind::Complete | OwnerActKind::Supersede))
    }

    pub fn apply_pulse(&mut self, event: &Event, order: usize) {
        let EventPayload::Pulse(body) = &event.payload else {
            return;
        };
        if event.refs.node.as_ref() != Some(&self.node) {
            return;
        }
        self.heard(event);
        if !self.is_watch()
            && body.eta.is_some()
            && let Some(attempt_id) = event.refs.attempt.clone()
            && let Some(attempt) = self.attempts.get_mut(&attempt_id)
            && attempt.status == WorkStatus::Started
            && let Some(eta) = body.eta
        {
            attempt.eta = Some(eta);
            attempt.eta_ts = event.ts;
            attempt.eta_order = order;
            attempt.eta_signals.push((order, event.ts));
        }
        if self
            .last_pulse
            .as_ref()
            .is_none_or(|(previous, _)| order > *previous)
        {
            self.last_pulse = Some((order, event.id.clone()));
        }
    }

    pub fn heard(&mut self, event: &Event) {
        if event.writer.is_operator() {
            return;
        }
        let named = event
            .refs
            .attempt
            .clone()
            .filter(|attempt| self.attempts.contains_key(attempt));
        let target = named.or_else(|| {
            let current = self.current()?;
            (event.writer.session() == Some(&current.session)).then(|| current.id.clone())
        });
        if let Some(attempt) = target.and_then(|id| self.attempts.get_mut(&id)) {
            attempt.heard(event);
        }
    }

    pub fn current(&self) -> Option<&AttemptFold> {
        self.current_attempt
            .as_ref()
            .and_then(|id| self.attempts.get(id))
    }
}

#[derive(Debug, Clone)]
pub struct FeatureFields {
    pub title: String,
    pub slice: String,
    pub demo_kind: crate::model::cards::DemoKind,
    pub milestone: Option<String>,
    pub deadline: Option<UtcTime>,
    pub priority: u8,
    pub paused: bool,
    pub handoff: bool,
    pub kind: FeatureKind,
    pub watch_for: Option<String>,
    pub heartbeat_s: Option<u32>,
    pub depends_on: Vec<NodePath>,
    pub field_sources: BTreeMap<String, EventId>,
    pub complete: bool,
    pub handoff_event: Option<EventId>,
    pub handoff_consumed_by: Option<EventId>,
    pub handoff_pending: bool,
}

pub fn fields(fold: &FeatureFold) -> FeatureFields {
    let mut field_sources = BTreeMap::new();
    if let Some(patch) = &fold.title {
        field_sources.insert("title".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.slice {
        field_sources.insert("slice".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.demo_kind {
        field_sources.insert("demo_kind".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.milestone {
        field_sources.insert("milestone".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.deadline {
        field_sources.insert("deadline".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.priority {
        field_sources.insert("priority".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.paused {
        field_sources.insert("paused".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.handoff {
        field_sources.insert("handoff".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.kind {
        field_sources.insert("kind".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.watch_for {
        field_sources.insert("watch_for".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.heartbeat_s {
        field_sources.insert("heartbeat_s".to_owned(), patch.source.clone());
    }
    if let Some(patch) = &fold.depends_on {
        field_sources.insert("depends_on".to_owned(), patch.source.clone());
    }

    let (handoff_event, handoff_consumed_by, handoff_pending) = match &fold.handoff {
        Some(patch) if patch.value => {
            let owner_attempt = fold
                .attempts
                .values()
                .filter(|attempt| attempt.order < patch.order)
                .max_by_key(|attempt| attempt.order);
            let owner = owner_attempt.map(|attempt| attempt.session.clone());
            let owner_id = owner_attempt.map(|attempt| attempt.id.clone());
            let consumer = fold
                .attempts
                .values()
                .filter(|attempt| attempt.order > patch.order)
                .filter(|attempt| attempt.causes.contains(&patch.source))
                .filter(|attempt| owner.as_ref().is_none_or(|owner| owner != &attempt.session))
                .filter(|attempt| {
                    owner_id
                        .as_ref()
                        .is_none_or(|previous| attempt.causes.contains(previous))
                })
                .max_by_key(|attempt| attempt.order)
                .map(|attempt| attempt.id.clone());
            (
                Some(patch.source.clone()),
                consumer.clone(),
                consumer.is_none(),
            )
        }
        Some(_) => (None, None, false),
        None => (None, None, false),
    };

    let kind = fold
        .kind
        .as_ref()
        .map(|patch| patch.value)
        .unwrap_or(FeatureKind::Task);
    FeatureFields {
        title: fold
            .title
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_default(),
        slice: fold
            .slice
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_default(),
        demo_kind: fold
            .demo_kind
            .as_ref()
            .map(|patch| patch.value)
            .unwrap_or(crate::model::cards::DemoKind::CliTranscript),
        milestone: fold.milestone.as_ref().map(|patch| patch.value.clone()),
        deadline: fold.deadline.as_ref().and_then(|patch| patch.value),
        priority: fold.priority.as_ref().map(|patch| patch.value).unwrap_or(1),
        paused: fold.paused.as_ref().is_some_and(|patch| patch.value),
        handoff: fold.handoff.as_ref().is_some_and(|patch| patch.value),
        kind,
        watch_for: fold.watch_for.as_ref().map(|patch| patch.value.clone()),
        heartbeat_s: fold.heartbeat_s.as_ref().map(|patch| patch.value),
        depends_on: fold
            .depends_on
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_default(),
        field_sources,
        complete: fold.title.is_some()
            && (kind.is_watch() || (fold.slice.is_some() && fold.demo_kind.is_some())),
        handoff_event,
        handoff_consumed_by,
        handoff_pending,
    }
}

pub fn progress(fold: &FeatureFold, require_human_review: bool) -> Progress {
    let Some(current) = fold.current() else {
        return if fold.unstarted_drop.is_some() {
            Progress::Dropped
        } else if fold.owner_close().is_some() {
            Progress::Done
        } else {
            Progress::Planned
        };
    };
    match current.status {
        WorkStatus::Started if current.accepted_at().is_some() => Progress::Done,
        WorkStatus::Started => Progress::Doing,
        WorkStatus::Done => Progress::Done,
        WorkStatus::Verified => {
            if require_human_review {
                Progress::Done
            } else {
                Progress::Verified
            }
        }
        WorkStatus::Dropped => Progress::Dropped,
    }
}

#[derive(Debug, Clone)]
pub struct Shown {
    pub progress: Progress,
    pub phase: Option<Phase>,
    pub claim: Option<ClaimState>,
    pub correction: Option<Correction>,
}

pub fn shown(
    fold: &FeatureFold,
    require_human_review: bool,
    claim: Option<crate::reduce::claim::Outcome>,
) -> Shown {
    let progress = progress(fold, require_human_review);
    let current = fold.current();
    let started = current.filter(|attempt| attempt.status == WorkStatus::Started);
    let phase = started
        .and_then(|attempt| attempt.settle.phase)
        .and_then(crate::reduce::settle::SettlePhase::open_phase);
    let settled = current.and_then(|attempt| attempt.settle.correction.clone());
    if let (Some(attempt), Some(outcome), Progress::Doing) = (started, &claim, progress)
        && outcome.claim.state == Lease::Free
        && let Some(verdict) = &attempt.settle.accepted
    {
        return Shown {
            progress: Progress::Done,
            phase: None,
            claim: None,
            correction: Some(Correction {
                rule: CorrectionRule::ClosedAfterAccept,
                since: outcome.claim.since,
                evidence: vec![verdict.review.clone(), attempt.last_word.1.clone()],
            }),
        };
    }
    let (claim, claimed) = match claim {
        Some(outcome) => (Some(outcome.claim), outcome.correction),
        None => (None, None),
    };
    Shown {
        progress,
        phase,
        claim,
        correction: settled.or(claimed),
    }
}

#[derive(Debug, Default)]
pub struct DependencyView {
    pub accepted_upstreams: BTreeMap<NodePath, Vec<NodePath>>,
    pub rejected_upstreams: BTreeMap<NodePath, BTreeSet<NodePath>>,
    pub missing_upstreams: BTreeMap<NodePath, BTreeSet<NodePath>>,
}

#[derive(Debug, Clone, Default)]
pub struct FeatureContext {
    pub decisions: BTreeMap<NodePath, Vec<EventId>>,
    pub upstream_progress: BTreeMap<NodePath, Progress>,
    pub upstream_pending_review: BTreeSet<NodePath>,
    pub upstream_review_accepted: BTreeSet<NodePath>,
    pub upstream_tainted: BTreeSet<NodePath>,
    pub sessions: BTreeMap<SessionId, Liveness>,
}

pub fn gate_and_waits(
    node: &NodePath,
    fields: &FeatureFields,
    progress: Progress,
    deps: &DependencyView,
    context: &FeatureContext,
    pending_decisions: &[EventId],
    require_human_review: bool,
) -> (Gate, Vec<GraphNodeId>) {
    let mut waits: Vec<GraphNodeId> = Vec::new();
    let mut upstream_blocked = false;

    if let Some(missing) = deps.missing_upstreams.get(node) {
        for upstream in missing {
            waits.push(GraphNodeId::feature(upstream));
            upstream_blocked = true;
        }
    }
    if let Some(rejected) = deps.rejected_upstreams.get(node) {
        for upstream in rejected {
            waits.push(GraphNodeId::feature(upstream));
            upstream_blocked = true;
        }
    }
    if let Some(accepted) = deps.accepted_upstreams.get(node) {
        for upstream in accepted {
            let upstream_state = context
                .upstream_progress
                .get(upstream)
                .copied()
                .unwrap_or(Progress::Planned);
            let pending_review = context.upstream_pending_review.contains(upstream);
            let accepted_review = context.upstream_review_accepted.contains(upstream);
            let satisfied = !pending_review
                && match upstream_state {
                    Progress::Verified => true,
                    Progress::Done => !require_human_review || accepted_review,
                    Progress::Planned | Progress::Doing | Progress::Dropped => false,
                }
                && !context.upstream_tainted.contains(upstream);
            if !satisfied {
                waits.push(GraphNodeId::feature(upstream));
                upstream_blocked = true;
            }
        }
    }
    for ask in pending_decisions {
        waits.push(GraphNodeId::decision(ask));
    }
    waits.sort();
    waits.dedup();

    let gate = if fields.paused || fields.handoff_pending || !pending_decisions.is_empty() {
        Gate::AwaitingDecision
    } else if upstream_blocked {
        Gate::AwaitingUpstream
    } else {
        Gate::Open
    };
    let _ = progress;
    (gate, waits)
}

#[derive(Debug, Clone)]
pub struct SessionFold {
    pub id: SessionId,
    pub host: HostId,
    pub harness: Harness,
    pub last_event: EventId,
    pub last_event_ts: UtcTime,
    pub last_order: usize,
    pub current_node: Option<NodePath>,
    pub lost_event: Option<EventId>,
    pub continued_by: Option<SessionId>,
}

pub fn touch_session(sessions: &mut BTreeMap<SessionId, SessionFold>, event: &Event, order: usize) {
    let Some(session) = event.writer.session() else {
        return;
    };
    let harness = event
        .payload
        .agent()
        .map(|agent| agent.harness)
        .or_else(|| sessions.get(session).map(|fold| fold.harness))
        .unwrap_or(Harness::Generic);
    let focused = event.refs.node.clone().filter(|_| match &event.payload {
        EventPayload::WorkProgress(body) => body.status == WorkStatus::Started,
        EventPayload::Pulse(_) => true,
        EventPayload::DecisionAsk(_) => true,
        _ => false,
    });
    let node = focused.or_else(|| {
        sessions
            .get(session)
            .and_then(|fold| fold.current_node.clone())
    });
    let entry = sessions.entry(session.clone()).or_insert(SessionFold {
        id: session.clone(),
        host: event.writer.host().clone(),
        harness,
        last_event: event.id.clone(),
        last_event_ts: event.ts,
        last_order: order,
        current_node: node.clone(),
        lost_event: None,
        continued_by: None,
    });
    if order >= entry.last_order {
        entry.last_order = order;
        entry.last_event = event.id.clone();
        entry.last_event_ts = event.ts;
        entry.current_node = node;
        entry.harness = harness;
    }
}

pub fn apply_session_lost(
    sessions: &mut BTreeMap<SessionId, SessionFold>,
    event: &Event,
    order: usize,
) {
    let EventPayload::SessionLost(body) = &event.payload else {
        return;
    };
    if let Some(fold) = sessions.get_mut(&body.session) {
        fold.lost_event = Some(event.id.clone());
        if order >= fold.last_order {
            fold.last_order = order;
            fold.last_event = event.id.clone();
            fold.last_event_ts = event.ts;
        }
    }
}

pub fn apply_session_continued(
    sessions: &mut BTreeMap<SessionId, SessionFold>,
    features: &mut BTreeMap<NodePath, FeatureFold>,
    event: &Event,
) {
    let EventPayload::SessionContinued(body) = &event.payload else {
        return;
    };
    let Some(previous) = sessions
        .get_mut(&body.previous)
        .filter(|fold| fold.lost_event.is_some())
    else {
        return;
    };
    previous.continued_by = Some(body.session.clone());
    for feature in features.values_mut() {
        for attempt in feature.attempts.values_mut() {
            if attempt.session == body.previous && attempt.status == WorkStatus::Started {
                attempt.session = body.session.clone();
                attempt.sessions.insert(body.session.clone());
                attempt.heard(event);
            }
        }
    }
}

pub fn session_liveness(lost: bool, last_event_ts: UtcTime, as_of: UtcTime) -> Liveness {
    if lost {
        return Liveness::Lost;
    }
    let elapsed_ms = as_of.millis() - last_event_ts.millis();
    if elapsed_ms <= 15 * 60 * 1000 {
        Liveness::Live
    } else {
        Liveness::Quiet
    }
}

pub fn attempt_eta(
    attempt: &AttemptFold,
    pauses: &[(UtcTime, Option<UtcTime>)],
    as_of: UtcTime,
    ratio: Option<u32>,
) -> Option<EtaState> {
    crate::reduce::eta::compute(attempt, pauses, as_of, ratio)
}

#[derive(Debug, Clone)]
pub struct TakeoverAnswer {
    pub ask: EventId,
    pub session: SessionId,
    pub answer: EventId,
}

impl TakeoverAnswer {
    pub fn covers(&self, held: &AttemptFold, causal: &CausalView<'_>) -> bool {
        !held.sessions.contains(&self.session) && causal.before(&held.id, &self.ask)
    }

    pub fn lets(&self, start: &AttemptFold, held: &AttemptFold, causal: &CausalView<'_>) -> bool {
        self.session == start.started_by
            && (start.causes.contains(&self.answer) || start.start_basis.contains(&self.answer))
            && causal.before(&self.answer, &start.id)
            && self.covers(held, causal)
            && held
                .deliveries
                .iter()
                .all(|delivery| causal.before(delivery, &start.id))
    }
}

pub fn takeover_answers(
    asks: &BTreeMap<EventId, crate::reduce::decisions::AskFold>,
    receipts: &BTreeMap<EventId, crate::model::state::Receipt>,
    decisions: &BTreeMap<EventId, crate::model::state::DecisionState>,
) -> BTreeMap<NodePath, Vec<TakeoverAnswer>> {
    let mut answers: BTreeMap<NodePath, Vec<TakeoverAnswer>> = BTreeMap::new();
    for decision in decisions.values() {
        if decision.withdrawn_by.is_some() || decision.superseded_by.is_some() {
            continue;
        }
        let Some(receipt) = decision
            .effective_receipt
            .as_ref()
            .and_then(|id| receipts.get(id))
        else {
            continue;
        };
        if receipt.source != crate::model::state::ReceiptSource::Human
            || receipt.chose.id.as_str() != crate::model::cards::TAKEOVER_OPTION
        {
            continue;
        }
        let Some(ask) = asks.get(&decision.id) else {
            continue;
        };
        answers
            .entry(ask.node.clone())
            .or_default()
            .push(TakeoverAnswer {
                ask: ask.id.clone(),
                session: ask.session.clone(),
                answer: receipt.id.clone(),
            });
    }
    answers
}

pub fn contested_takeovers(
    fold: &FeatureFold,
    causal: &CausalView<'_>,
    answers: &[TakeoverAnswer],
) -> Vec<(EventId, EventId)> {
    let mut contested = Vec::new();
    for start in fold.attempts.values() {
        if start
            .causes
            .iter()
            .any(|cause| fold.handoff_events.contains(cause))
        {
            continue;
        }
        for replaced in fold
            .attempts
            .values()
            .filter(|previous| start.causes.contains(&previous.id))
            .filter(|previous| previous.session != start.session)
        {
            if answers
                .iter()
                .any(|answer| answer.lets(start, replaced, causal))
            {
                continue;
            }
            if replaced
                .words
                .iter()
                .any(|word| !causal.before(word, &start.id))
            {
                contested.push((replaced.id.clone(), start.id.clone()));
            }
        }
    }
    contested
}

pub fn taken_from(fold: &FeatureFold) -> Option<TakenFrom> {
    let current = fold.current()?;
    fold.attempts
        .values()
        .filter(|previous| current.causes.contains(&previous.id))
        .filter(|previous| previous.session != current.session)
        .filter(|previous| previous.status == WorkStatus::Started)
        .max_by_key(|previous| previous.order)
        .map(|previous| TakenFrom {
            attempt: previous.id.clone(),
            session: previous.session.clone(),
            at: current.started_at,
            granted_by: None,
        })
}

#[allow(clippy::too_many_arguments)]
pub fn build_feature(
    fold: &FeatureFold,
    fields: FeatureFields,
    accepted_depends_on: Vec<NodePath>,
    shown: Shown,
    gate: Gate,
    waits_on: Vec<GraphNodeId>,
    unblocks: Vec<NodePath>,
    liveness: Liveness,
    eta: Option<EtaState>,
    assumptions: Vec<EventId>,
    taints: Vec<EventId>,
    require_human_review: bool,
    untouched: bool,
) -> FeatureState {
    let current = fold.current();
    let _ = require_human_review;
    let basis = if !taints.is_empty() {
        crate::model::state::Basis::Tainted
    } else if !assumptions.is_empty() {
        crate::model::state::Basis::Assumed
    } else {
        crate::model::state::Basis::Firm
    };
    FeatureState {
        node: fold.node.clone(),
        title: fields.title,
        slice: fields.slice,
        demo_kind: fields.demo_kind,
        milestone: fields.milestone,
        deadline: fields.deadline,
        priority: fields.priority,
        paused: fields.paused,
        handoff: fields.handoff,
        depends_on: fields.depends_on,
        accepted_depends_on,
        complete: fields.complete,
        field_sources: fields.field_sources,
        progress: shown.progress,
        phase: shown.phase,
        claim: shown.claim,
        correction: shown.correction,
        taken_from: taken_from(fold),
        takeover_grants: Vec::new(),
        gate,
        basis,
        liveness,
        attempt: current.map(|attempt| attempt.id.clone()),
        session: current.map(|attempt| attempt.session.clone()),
        assumptions,
        taints,
        waits_on,
        unblocks,
        eta,
        last_pulse: fold.last_pulse.as_ref().map(|(_, id)| id.clone()),
        handoff_event: fields.handoff_event,
        handoff_consumed_by: fields.handoff_consumed_by,
        handoff_pending: fields.handoff_pending,
        untouched,
        dormant: false,
        owner_drop: fold
            .owner_drop()
            .filter(|_| shown.progress == Progress::Dropped)
            .map(|drop| crate::model::state::OwnerDrop {
                event: drop.event.clone(),
                at: drop.ts,
                note: drop.note.clone(),
            }),
        owner_close: fold
            .owner_close()
            .filter(|close| match close.kind {
                OwnerActKind::Complete => shown.progress == Progress::Done,
                _ => shown.progress == Progress::Dropped,
            })
            .map(|close| crate::model::state::OwnerClose {
                event: close.event.clone(),
                at: close.ts,
                reason: if close.kind == OwnerActKind::Complete {
                    CloseReason::Completed
                } else {
                    CloseReason::Superseded
                },
                superseded_by: close.superseded_by.clone(),
                note: close.note.clone(),
            }),
        watching_since: fields
            .kind
            .is_watch()
            .then(|| {
                current
                    .filter(|attempt| attempt.status != WorkStatus::Dropped)
                    .filter(|_| fold.owner_ruling.is_none())
                    .map(|attempt| attempt.started_at)
            })
            .flatten(),
        kind: fields.kind,
        watch_for: fields.watch_for,
        heartbeat_s: fields.heartbeat_s,
    }
}
