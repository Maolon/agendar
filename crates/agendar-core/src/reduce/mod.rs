use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::model::event::{BudgetUsage, Event, EventPayload, PolicySet, RuleSet, WorkStatus};
use crate::model::ids::{EventId, HostId, NodePath, ProjectSlug, SessionId, UtcTime};
use crate::model::state::{
    Basis, Calibration, DecisionState, Diagnostic, FeatureState, Liveness, NeedsYouItem, Progress,
    ProjectState, ProjectSummary, Receipt, RuleState, SessionState, State, UNTOUCHED_AFTER_S,
    Variance, policy_revision, rule_revision,
};
use crate::model::state::{Lease, Phase};

pub mod activity;
pub mod assumptions;
pub mod attention;
pub mod audience;
pub mod brief;
pub mod budget;
pub mod calibration;
pub mod claim;
pub mod decisions;
mod delivery_usage;
pub mod eta;
pub mod evidence;
pub mod forecast;
pub mod graph;
pub mod links;
pub mod mail;
pub mod mail_links;
pub mod moot;
pub mod motion;
pub mod nudges;
pub mod observed;
pub mod order;
pub mod ordering;
pub mod plan;
pub mod points;
pub mod policy;
pub mod resources;
pub mod settle;
pub mod snooze;
pub mod stats;
pub mod usage;
pub mod usage_rollup;
pub mod usage_sessions;
pub mod waits;
pub mod wake;

pub use decisions::{AckFold, AskFold};
pub use order::{
    CausalIndex, Resolution, VariantState, VariantStatus, resolve, resolve_with_quarantine,
};

#[derive(Debug, Clone)]
pub enum FoldNote {
    Invalid(String),
    History(String),
}

impl FoldNote {
    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::Invalid(detail.into())
    }

    pub fn history(detail: impl Into<String>) -> Self {
        Self::History(detail.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReduceContext {
    pub as_of: UtcTime,
}

pub struct CausalView<'a> {
    pub order_index: &'a BTreeMap<EventId, usize>,
    pub ancestors: &'a CausalIndex,
}

impl CausalView<'_> {
    pub fn order_of(&self, id: &EventId) -> usize {
        self.order_index.get(id).copied().unwrap_or(usize::MAX)
    }

    pub fn before(&self, earlier: &EventId, later: &EventId) -> bool {
        self.ancestors.before(earlier, later)
    }
}

#[derive(Debug)]
pub struct ProjectFold {
    pub slug: ProjectSlug,
    pub declaration: plan::Declaration,
    pub features: BTreeMap<NodePath, plan::FeatureFold>,
    pub asks: BTreeMap<EventId, AskFold>,
    pub receipts: BTreeMap<EventId, Receipt>,
    pub acks: BTreeMap<EventId, decisions::AckFold>,
    pub sessions: BTreeMap<SessionId, plan::SessionFold>,
    pub rules: BTreeMap<crate::model::ids::RuleId, (RuleSet, EventId)>,
    pub policy: Option<(PolicySet, EventId)>,
    pub evidence: evidence::EvidenceFold,
    pub diagnostics: Vec<Diagnostic>,
    pub last_event_ts: Option<UtcTime>,
    pub host_as_of: BTreeMap<HostId, UtcTime>,
    pub declaration_event: Option<EventId>,
    pub assumed_by_attempt: BTreeMap<EventId, BTreeSet<EventId>>,
    pub reports: Vec<crate::model::state::ReportState>,
    pub touches: BTreeMap<NodePath, plan::Touch>,
    pub marks: Vec<claim::WorkMark>,
    pub last_evidence_pulse: Option<UtcTime>,
    pub observed: observed::ObservedFold,
    pub resources: crate::model::Resources,
    pub points: BTreeMap<EventId, crate::model::PointState>,
    point_waits: BTreeMap<EventId, Vec<eta::WaitAsk>>,
    pub mail: mail::MailFold,
    pub wake: wake::WakeFold,
    pub links: links::LinkFold,
}

impl ProjectFold {
    fn new(slug: ProjectSlug) -> Self {
        Self {
            slug,
            declaration: plan::Declaration::default(),
            features: BTreeMap::new(),
            asks: BTreeMap::new(),
            receipts: BTreeMap::new(),
            acks: BTreeMap::new(),
            sessions: BTreeMap::new(),
            rules: BTreeMap::new(),
            policy: None,
            evidence: evidence::EvidenceFold::default(),
            diagnostics: Vec::new(),
            last_event_ts: None,
            host_as_of: BTreeMap::new(),
            declaration_event: None,
            assumed_by_attempt: BTreeMap::new(),
            reports: Vec::new(),
            touches: BTreeMap::new(),
            marks: Vec::new(),
            last_evidence_pulse: None,
            observed: observed::ObservedFold::default(),
            resources: BTreeMap::new(),
            points: BTreeMap::new(),
            point_waits: BTreeMap::new(),
            mail: mail::MailFold::default(),
            wake: wake::WakeFold::default(),
            links: links::LinkFold::default(),
        }
    }

    fn policy_value(&self) -> PolicySet {
        self.policy
            .as_ref()
            .map(|(value, _)| value.clone())
            .unwrap_or_else(policy::default_policy)
    }

    fn policy_source(&self) -> Option<EventId> {
        self.policy.as_ref().map(|(_, source)| source.clone())
    }

    fn feature(&mut self, node: &NodePath) -> &mut plan::FeatureFold {
        self.features
            .entry(node.clone())
            .or_insert_with(|| plan::FeatureFold::new(node.clone()))
    }

    fn diagnostic(&mut self, event: &Event, code: &str, message: String) {
        self.diagnostics.push(Diagnostic::new(
            format!("{code}:{}", event.id.as_str()),
            code,
            Some(self.slug.clone()),
            Some(event.id.clone()),
            message,
        ));
    }

    fn note(
        &mut self,
        event: &Event,
        note: Option<FoldNote>,
        rejected: &mut BTreeMap<EventId, String>,
    ) {
        match note {
            None => {}
            Some(FoldNote::Invalid(detail)) => {
                rejected.insert(event.id.clone(), detail.clone());
                self.diagnostic(event, "semantic_invalid", detail);
            }
            Some(FoldNote::History(detail)) => {
                self.diagnostic(event, "semantic_history", detail);
            }
        }
    }
}

pub fn reduce(events: &[Event], ctx: &ReduceContext) -> State {
    reduce_with_resolution(events, ctx, None).state
}

#[derive(Debug, Clone)]
pub struct ReduceOutput {
    pub state: State,
    pub resolution: Resolution,
}

#[derive(Debug, Clone, Default)]
pub struct ReduceReport {
    pub calibration: BTreeMap<ProjectSlug, calibration::Report>,
}

pub fn reduce_with_resolution(
    events: &[Event],
    ctx: &ReduceContext,
    initial: Option<&Resolution>,
) -> ReduceOutput {
    let (state, resolution, _) = reduce_impl(events, ctx, initial);
    ReduceOutput {
        state,
        resolution: resolution.into_owned(),
    }
}

#[derive(Debug, Clone)]
pub struct ReduceKept {
    pub state: State,
    pub resolved: Resolution,
    pub quarantined: Option<Resolution>,
}

impl ReduceKept {
    pub fn last(&self) -> &Resolution {
        self.quarantined.as_ref().unwrap_or(&self.resolved)
    }
}

pub fn reduce_keeping_resolution(events: &[Event], ctx: &ReduceContext) -> ReduceKept {
    let resolved = resolve(events);
    let (state, last, _) = reduce_impl(events, ctx, Some(&resolved));
    let quarantined = match last {
        Cow::Borrowed(_) => None,
        Cow::Owned(resolution) => Some(resolution),
    };
    ReduceKept {
        state,
        resolved,
        quarantined,
    }
}

pub fn reduce_with_report(events: &[Event], ctx: &ReduceContext) -> (State, ReduceReport) {
    let (state, _, report) = reduce_impl(events, ctx, None);
    (state, report)
}

fn reduce_impl<'a>(
    events: &[Event],
    ctx: &ReduceContext,
    initial: Option<&'a Resolution>,
) -> (State, Cow<'a, Resolution>, ReduceReport) {
    crate::probe::reduction();
    let mut quarantine: BTreeMap<EventId, String> = BTreeMap::new();
    let mut resolution = match initial {
        Some(resolution) => Cow::Borrowed(resolution),
        None => Cow::Owned(resolve(events)),
    };
    for _ in 0..=events.len() {
        let (state, rejected, report) = fold(&resolution, events, ctx);
        let mut changed = false;
        for (id, reason) in rejected {
            if let std::collections::btree_map::Entry::Vacant(entry) = quarantine.entry(id) {
                entry.insert(reason);
                changed = true;
            }
        }
        if !changed {
            return (state, resolution, report);
        }
        resolution = Cow::Owned(resolve_with_quarantine(events, &quarantine));
    }
    let (state, _, report) = fold(&resolution, events, ctx);
    (state, resolution, report)
}

pub fn reduce_resolved(
    resolution: &Resolution,
    all_events: &[Event],
    ctx: &ReduceContext,
) -> State {
    reduce_impl(all_events, ctx, Some(resolution)).0
}

fn fold(
    resolution: &Resolution,
    all_events: &[Event],
    ctx: &ReduceContext,
) -> (State, BTreeMap<EventId, String>, ReduceReport) {
    let mut by_id: BTreeMap<EventId, Event> = BTreeMap::new();
    for event in &resolution.ordered {
        by_id.insert(event.id.clone(), event.clone());
    }
    let mut rejected: BTreeMap<EventId, String> = BTreeMap::new();
    let mut event_ts: BTreeMap<EventId, UtcTime> = BTreeMap::new();
    for event in &resolution.ordered {
        event_ts.insert(event.id.clone(), event.ts);
    }
    let causal = CausalView {
        order_index: &resolution.order_index,
        ancestors: &resolution.ancestors,
    };

    let mut folds: BTreeMap<ProjectSlug, ProjectFold> = BTreeMap::new();
    let mut handoff_actions: Vec<mail_links::HandoffRecord> = Vec::new();
    let snoozes = snooze::latest(&resolution.ordered);
    for event in all_events.iter().filter(|event| {
        !snooze::is_snooze(event)
            && !observed::is_observation(event)
            && !usage_rollup::is_usage(event)
            && !wake::is_wake(event)
    }) {
        folds
            .entry(event.project.clone())
            .or_insert_with(|| ProjectFold::new(event.project.clone()));
    }

    for event in &resolution.ordered {
        let owner_act = matches!(
            event.payload,
            EventPayload::PlanDropped(_)
                | EventPayload::PlanClosed(_)
                | EventPayload::PlanReopened(_)
        );
        if let (true, Some(node)) = (owner_act, &event.refs.node) {
            folds
                .entry(event.project.clone())
                .or_insert_with(|| ProjectFold::new(event.project.clone()))
                .feature(node)
                .record_owner_act(event);
        }
    }

    for (order, event) in resolution.ordered.iter().enumerate() {
        if snooze::is_snooze(event) {
            continue;
        }
        if observed::is_observation(event) {
            if let Some(fold) = folds.get_mut(&event.project) {
                fold.observed.apply(event);
            }
            continue;
        }
        if usage_rollup::is_usage(event) {
            continue;
        }
        if wake::is_wake(event) {
            if let Some(fold) = folds.get_mut(&event.project) {
                let note = fold.wake.apply(event);
                fold.note(event, note, &mut rejected);
            }
            continue;
        }
        let fold = folds
            .entry(event.project.clone())
            .or_insert_with(|| ProjectFold::new(event.project.clone()));
        fold.last_event_ts = Some(match fold.last_event_ts {
            Some(current) => current.max(event.ts),
            None => event.ts,
        });
        let host_entry = fold
            .host_as_of
            .entry(event.writer.host().clone())
            .or_insert(event.ts);
        *host_entry = (*host_entry).max(event.ts);
        plan::touch_session(&mut fold.sessions, event, order);
        plan::Touch::record(&mut fold.touches, event);

        match &event.payload {
            EventPayload::ProjectDeclared(_) => {
                if fold.declaration_event.is_none() {
                    fold.declaration_event = Some(event.id.clone());
                }
                fold.declaration.apply(event, order);
            }
            EventPayload::PlanFeature(_) => {
                let node = event.refs.node.clone();
                if let Some(node) = node {
                    fold.feature(&node).apply(event, order);
                }
            }
            EventPayload::PlanDropped(_)
            | EventPayload::PlanClosed(_)
            | EventPayload::PlanReopened(_) => {}
            EventPayload::NeedSnoozed(_) => {}
            EventPayload::WorkProgress(body) => {
                let node = event.refs.node.clone();
                if let Some(node) = node {
                    let is_reconcile = event
                        .refs
                        .attempt
                        .as_ref()
                        .and_then(|id| fold.features.get(&node)?.attempts.get(id))
                        .is_some_and(|attempt| !attempt.sessions.contains(&body.agent.session));
                    let is_watch = fold
                        .features
                        .get(&node)
                        .is_some_and(plan::FeatureFold::is_watch);
                    if body.status != WorkStatus::Dropped && !is_reconcile && !is_watch {
                        fold.marks.push(claim::WorkMark {
                            session: event.writer.session().cloned(),
                            node: node.clone(),
                            ts: event.ts,
                            status: body.status,
                        });
                    }
                    let note = fold.feature(&node).apply_progress(event, order, &causal);
                    fold.note(event, note, &mut rejected);
                }
            }
            EventPayload::Resource(body) => {
                let _ = resources::apply(&mut fold.resources, body, &event.id, event.ts, true);
            }
            EventPayload::Point(body) => points::apply(fold, event, &body.update),
            EventPayload::Pulse(body) => {
                if !body.evidence.is_empty() {
                    fold.last_evidence_pulse = Some(
                        fold.last_evidence_pulse
                            .map_or(event.ts, |current| current.max(event.ts)),
                    );
                }
                let node = event.refs.node.clone();
                if let Some(node) = node {
                    fold.feature(&node).apply_pulse(event, order);
                }
            }
            EventPayload::DecisionAsk(body) => {
                if let Some(feature) = event
                    .refs
                    .node
                    .as_ref()
                    .and_then(|node| fold.features.get_mut(node))
                {
                    feature.heard(event);
                }
                let declared = declared_policy(&by_id, body.policy.policy_event.as_ref());
                let note = match declared {
                    Ok((value, source)) => {
                        let evaluated = policy::evaluate_with_policy(
                            &body.card,
                            body.policy.requested,
                            &value,
                            source,
                        );
                        decisions::apply_ask(&mut fold.asks, event, order, &evaluated, &value)
                    }
                    Err(detail) => Some(FoldNote::invalid(detail)),
                };
                fold.note(event, note, &mut rejected);
            }
            EventPayload::DecisionAnswer(_) => {
                let note =
                    decisions::apply_answer(&mut fold.asks, &mut fold.receipts, event, order);
                fold.note(event, note, &mut rejected);
            }
            EventPayload::DecisionAssumed(body) | EventPayload::DecisionAuto(body) => {
                let declared = declared_policy(&by_id, body.policy.policy_event.as_ref());
                let note = match declared {
                    Ok((value, source)) => {
                        let current_policy = fold.policy_value();
                        decisions::apply_choice(
                            &mut fold.asks,
                            &mut fold.receipts,
                            &mut fold.features,
                            &mut fold.assumed_by_attempt,
                            event,
                            order,
                            &value,
                            source,
                            &current_policy,
                            &causal,
                        )
                    }
                    Err(detail) => Some(FoldNote::invalid(detail)),
                };
                fold.note(event, note, &mut rejected);
            }
            EventPayload::DecisionWithdrawn(_) => {
                let note = decisions::apply_withdrawn(&mut fold.asks, event, order, &causal);
                fold.note(event, note, &mut rejected);
            }
            EventPayload::ReportPublished(body) => {
                fold.reports.push(crate::model::state::ReportState {
                    id: event.id.clone(),
                    node: event.refs.node.clone(),
                    title: body.title.clone(),
                    summary: body.summary.clone(),
                    report: body.report.clone(),
                    kind: body.kind,
                    domain: body.domain,
                    assets: body.assets.clone(),
                    ts: event.ts,
                    session: body.agent.session.clone(),
                    harness: body.agent.harness,
                });
            }
            EventPayload::DecisionAck(_) => {
                let note = decisions::apply_ack(
                    &mut fold.asks,
                    &mut fold.acks,
                    &fold.receipts,
                    event,
                    order,
                );
                fold.note(event, note, &mut rejected);
            }
            EventPayload::RuleSet(body) => {
                fold.rules
                    .insert(body.rule_id.clone(), (body.clone(), event.id.clone()));
            }
            EventPayload::PolicySet(body) => match policy::validate_policy(body) {
                Ok(()) => {
                    fold.policy = Some((body.clone(), event.id.clone()));
                }
                Err(error) => {
                    fold.note(
                        event,
                        Some(FoldNote::invalid(error.to_string())),
                        &mut rejected,
                    );
                }
            },
            EventPayload::SessionLost(_) => {
                plan::apply_session_lost(&mut fold.sessions, event, order);
            }
            EventPayload::SessionContinued(_) => {
                plan::apply_session_continued(&mut fold.sessions, &mut fold.features, event);
            }
            EventPayload::SessionLinked(_) => fold.links.apply(event),
            EventPayload::SessionObserved(_)
            | EventPayload::UsageReported(_)
            | EventPayload::UsageBySession(_)
            | EventPayload::HostWakeReady(_)
            | EventPayload::WakeRequested(_)
            | EventPayload::WakeLifecycle(_) => {}
            EventPayload::Delivery(_) => {
                if let Some(feature) = event
                    .refs
                    .node
                    .as_ref()
                    .and_then(|node| fold.features.get_mut(node))
                {
                    feature.heard(event);
                }
                fold.evidence.apply(event);
            }
            EventPayload::EvidenceObserved(_) | EventPayload::ReviewResult(_) => {
                fold.evidence.apply(event)
            }
            EventPayload::Delivered(_) => {}
            EventPayload::MailPosted(_)
            | EventPayload::MailEdited(_)
            | EventPayload::MailReacted(_)
            | EventPayload::MailStatusChanged(_)
            | EventPayload::MailRead(_)
            | EventPayload::MailArchived(_)
            | EventPayload::MailDeleted(_)
            | EventPayload::MailTagged(_)
            | EventPayload::MailTagMerged(_) => {
                let note = fold.mail.apply(event);
                fold.note(event, note, &mut rejected);
            }
            EventPayload::MailHandoff(body) => {
                handoff_actions.push(mail_links::HandoffRecord {
                    ts: event.ts,
                    id: event.id.clone(),
                    project: event.project.clone(),
                    body: body.clone(),
                });
            }
        }
    }

    for fold in folds.values_mut() {
        for feature in fold.features.values_mut() {
            feature.settle_owner_drops(&causal);
        }
    }

    let mut projects: BTreeMap<ProjectSlug, ProjectState> = BTreeMap::new();
    let mut diagnostics = resolution.diagnostics.clone();
    let mut project_diagnostics: BTreeMap<ProjectSlug, Vec<Diagnostic>> = BTreeMap::new();
    let mut report = ReduceReport::default();
    let no_peer_holds = claim::PeerHandoffHolds::default();
    for (slug, fold) in &mut folds {
        let (mut project, per_project, calibration) = finalize_project(
            fold,
            ctx.as_of,
            &event_ts,
            &resolution.order_index,
            &causal,
            &no_peer_holds,
        );
        snooze::apply(&mut project, &snoozes, ctx.as_of);
        project_diagnostics.insert(slug.clone(), per_project);
        projects.insert(slug.clone(), project);
        report.calibration.insert(slug.clone(), calibration);
    }
    mail_links::project_cross_thread(&mut projects, &handoff_actions);

    let mut applied_holds: BTreeMap<ProjectSlug, claim::PeerHandoffHolds> = BTreeMap::new();
    for _ in 0..=usize::from(crate::model::handoff::MAX_HANDOFF_MAX_HOPS) {
        let to_update: Vec<(ProjectSlug, claim::PeerHandoffHolds)> = projects
            .keys()
            .filter_map(|slug| {
                let holds = claim::PeerHandoffHolds::build(slug, &projects, ctx.as_of);
                if holds.is_empty() && !applied_holds.contains_key(slug) {
                    return None;
                }
                if applied_holds.get(slug) == Some(&holds) {
                    return None;
                }
                Some((slug.clone(), holds))
            })
            .collect();
        if to_update.is_empty() {
            break;
        }
        for (slug, holds) in to_update {
            if let Some(fold) = folds.get_mut(&slug) {
                let (mut project, per_project, calibration) = finalize_project(
                    fold,
                    ctx.as_of,
                    &event_ts,
                    &resolution.order_index,
                    &causal,
                    &holds,
                );
                snooze::apply(&mut project, &snoozes, ctx.as_of);
                project_diagnostics.insert(slug.clone(), per_project);
                projects.insert(slug.clone(), project);
                report.calibration.insert(slug.clone(), calibration);
            }
            applied_holds.insert(slug, holds);
        }
        mail_links::project_cross_thread(&mut projects, &handoff_actions);
    }

    resources::availability(&mut projects, ctx.as_of);
    for per_project in project_diagnostics.into_values() {
        diagnostics.extend(per_project);
    }
    diagnostics.sort_by(|left, right| left.id.cmp(&right.id));
    diagnostics.dedup_by(|left, right| left.id == right.id);

    (
        State {
            projects,
            diagnostics,
            event_set_digest: resolution.event_set_digest.clone(),
            evaluated_at: ctx.as_of,
        },
        rejected,
        report,
    )
}

fn declared_policy(
    eligible: &BTreeMap<EventId, Event>,
    source: Option<&EventId>,
) -> std::result::Result<(PolicySet, Option<EventId>), String> {
    match source {
        None => Ok((policy::default_policy(), None)),
        Some(id) => {
            let Some(event) = eligible.get(id) else {
                return Err("the declared policy source is not in the causal view".to_owned());
            };
            let EventPayload::PolicySet(value) = &event.payload else {
                return Err("the declared policy source is not a `policy.set`".to_owned());
            };
            policy::validate_policy(value).map_err(|error| error.to_string())?;
            Ok((value.clone(), Some(id.clone())))
        }
    }
}

fn finalize_project(
    fold: &mut ProjectFold,
    as_of: UtcTime,
    event_ts: &BTreeMap<EventId, UtcTime>,
    order_index: &BTreeMap<EventId, usize>,
    causal: &CausalView<'_>,
    peer_holds: &claim::PeerHandoffHolds,
) -> (ProjectState, Vec<Diagnostic>, calibration::Report) {
    let mut diagnostics = fold.diagnostics.clone();
    let policy_value = fold.policy_value();
    let policy_source = fold.policy_source();
    let policy_state = crate::model::state::PolicyState {
        value: policy_value.clone(),
        revision: policy_revision(&fold.slug, policy_source.as_ref()),
    };

    let mut field_views: BTreeMap<NodePath, plan::FeatureFields> = BTreeMap::new();
    let mut declared_deps: Vec<graph::DeclaredDeps> = Vec::new();
    for (node, feature) in &fold.features {
        let fields = plan::fields(feature);
        if !fields.complete {
            diagnostics.push(Diagnostic::new(
                format!("feature_incomplete:{}", node.as_str()),
                "feature_incomplete",
                Some(fold.slug.clone()),
                None,
                format!(
                    "Feature {} has no complete first declaration (title, slice and demo kind are required).",
                    node.as_str()
                ),
            ));
        }
        if let (Some(source), true) = (
            fields.field_sources.get("depends_on").cloned(),
            !fields.depends_on.is_empty(),
        ) {
            declared_deps.push(graph::DeclaredDeps {
                node: node.clone(),
                depends_on: fields.depends_on.clone(),
                source,
            });
        }
        field_views.insert(node.clone(), fields);
    }
    let known: BTreeSet<NodePath> = fold.features.keys().cloned().collect();
    let plan_edges = graph::plan_edges(&declared_deps, &known, order_index);
    for edge in &plan_edges.missing {
        diagnostics.push(Diagnostic::new(
            format!(
                "missing_upstream:{}:{}",
                edge.downstream.as_str(),
                edge.upstream.as_str()
            ),
            "missing_upstream",
            Some(fold.slug.clone()),
            Some(edge.source_event.clone()),
            format!(
                "Feature {} depends on undeclared feature {}; dependent work stays blocked.",
                edge.downstream.as_str(),
                edge.upstream.as_str()
            ),
        ));
    }

    let mut decision_states: BTreeMap<EventId, DecisionState> =
        decisions::finalize(&mut fold.asks, &fold.acks, &fold.receipts, causal);
    applied_sessions(fold, &mut decision_states);

    let effective_by_ask: BTreeMap<EventId, Option<EventId>> = decision_states
        .iter()
        .map(|(ask, state)| (ask.clone(), state.effective_receipt.clone()))
        .collect();
    let mut consumption_by_node: BTreeMap<NodePath, assumptions::Consumption> = BTreeMap::new();
    for (node, feature) in &fold.features {
        consumption_by_node.insert(
            node.clone(),
            assumptions::feature_consumption(
                feature,
                &fold.assumed_by_attempt,
                &fold.asks,
                &effective_by_ask,
                &fold.receipts,
            ),
        );
    }
    let mut built_on = assumptions::built_on_by_ask(&consumption_by_node, &fold.receipts);
    for (ask, state) in &mut decision_states {
        state.built_on = built_on.remove(ask).unwrap_or_default();
    }

    let delivery_states = evidence::finalize(
        &fold.evidence,
        &decision_states,
        &fold.receipts,
        causal,
        order_index,
    );
    let (mut review_pending, mut review_accepted) = evidence::review_gates(&delivery_states);
    for (node, feature) in &fold.features {
        if feature
            .owner_close()
            .is_some_and(|close| close.kind == plan::OwnerActKind::Complete)
        {
            review_pending.remove(node);
            review_accepted.insert(node.clone());
        }
    }

    for (node, dropped) in
        settle::apply(&mut fold.features, &delivery_states, order_index, event_ts)
    {
        diagnostics.push(Diagnostic::new(
            format!("semantic_history:{}", dropped.as_str()),
            "semantic_history",
            Some(fold.slug.clone()),
            Some(dropped.clone()),
            format!(
                "The owner accepted {} before this drop; the drop is history only.",
                node.as_str()
            ),
        ));
    }

    let mut session_states: BTreeMap<SessionId, SessionState> = BTreeMap::new();
    for (session, session_fold) in &fold.sessions {
        let last_event_ts = fold
            .observed
            .working_at(session, &session_fold.host)
            .map_or(session_fold.last_event_ts, |seen| {
                seen.max(session_fold.last_event_ts)
            });
        let liveness =
            plan::session_liveness(session_fold.lost_event.is_some(), last_event_ts, as_of);
        session_states.insert(
            session.clone(),
            SessionState {
                id: session.clone(),
                host: session_fold.host.clone(),
                harness: session_fold.harness,
                last_event: session_fold.last_event.clone(),
                last_event_ts,
                current_node: session_fold.current_node.clone(),
                liveness,
                lost_event: session_fold.lost_event.clone(),
                continued_by: session_fold.continued_by.clone(),
                stalled_on: Vec::new(),
                parent: None,
                children: Vec::new(),
                role: crate::model::state::SessionRole::Solo,
                model: None,
                effort: None,
            },
        );
    }
    diagnostics.extend(fold.links.resolve(&mut session_states));

    let waits_by_attempt = waits_by_attempt(fold, &mut diagnostics);
    let calibration_report = calibration::report(&fold.features, &waits_by_attempt, as_of);
    let mut open_by_node: BTreeMap<NodePath, Vec<EventId>> = BTreeMap::new();
    for (ask, decision) in &decision_states {
        if decision.lifecycle == crate::model::state::DecisionLifecycle::Open
            && decision.mode == crate::model::ids::Mode::Ask
        {
            open_by_node
                .entry(decision.node.clone())
                .or_default()
                .push(ask.clone());
        }
    }
    let closed_steps = moot::closed_steps(&fold.features, event_ts);
    let folded = moot::folded(&decision_states, &closed_steps, as_of);
    let holds = claim::SessionHolds::build(&fold.asks, &decision_states, &folded);
    let fallback_step_s = median_step_s(fold).unwrap_or(claim::DEFAULT_STEP_S);
    let mut upstream_adjacency: BTreeMap<NodePath, BTreeSet<NodePath>> = BTreeMap::new();
    for edge in &plan_edges.accepted {
        upstream_adjacency
            .entry(edge.upstream.clone())
            .or_default()
            .insert(edge.downstream.clone());
    }
    let mut point_blocks = BTreeMap::new();
    for point in fold
        .points
        .values()
        .filter(|point| point.held && points::active(fold, point))
    {
        point_blocks.insert(point.node.clone(), point.id.clone());
        for child in graph::descendants(&upstream_adjacency, &point.node) {
            point_blocks
                .entry(child)
                .or_insert_with(|| point.id.clone());
        }
    }
    let reviewing: BTreeSet<&EventId> = delivery_states
        .values()
        .filter(|delivery| {
            delivery.superseded_by.is_none()
                && delivery.review == crate::model::state::ReviewStatus::Pending
        })
        .map(|delivery| &delivery.attempt)
        .collect();
    let mut etas: BTreeMap<NodePath, crate::model::state::EtaState> = BTreeMap::new();
    let mut shown_map: BTreeMap<NodePath, plan::Shown> = BTreeMap::new();
    let mut grace_by_node: BTreeMap<NodePath, i64> = BTreeMap::new();
    for (node, feature) in &fold.features {
        let fields = &field_views[node];
        let eta = if fields.kind.is_watch() {
            None
        } else {
            feature
                .current()
                .filter(|attempt| attempt.status != WorkStatus::Dropped)
                .filter(|_| feature.owner_ruling.is_none())
                .and_then(|attempt| {
                    let pauses = waits_by_attempt
                        .get(&attempt.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let ratio = calibration_report.ratio_for(attempt.harness);
                    plan::attempt_eta(attempt, pauses, as_of, ratio)
                })
        };
        let outcome = feature
            .current()
            .filter(|attempt| attempt.status == WorkStatus::Started)
            .filter(|attempt| attempt.accepted_at().is_none())
            .filter(|attempt| attempt.settle.phase != Some(settle::SettlePhase::InReview))
            .filter(|attempt| !reviewing.contains(&attempt.id))
            .filter(|_| !fields.paused && !fields.handoff_pending)
            .map(|attempt| {
                let lost = session_states
                    .get(&attempt.session)
                    .and_then(|session| session.lost_event.as_ref())
                    .map(|lost| (lost, event_ts.get(lost).copied().unwrap_or(as_of)));
                let decision = open_by_node
                    .get(node)
                    .and_then(|asks| asks.first().cloned())
                    .or_else(|| point_blocks.get(node).cloned())
                    .or_else(|| {
                        eta.as_ref().filter(|eta| eta.paused)?;
                        graph::ancestors(&upstream_adjacency, node)
                            .iter()
                            .find_map(|upstream| {
                                open_by_node
                                    .get(upstream)?
                                    .iter()
                                    .find(|ask| !folded.contains(*ask))
                                    .cloned()
                            })
                    });
                let host = session_states.get(&attempt.session).and_then(|session| {
                    let own = *fold.host_as_of.get(&session.host)?;
                    let others = fold
                        .host_as_of
                        .iter()
                        .filter(|(host, _)| *host != &session.host)
                        .map(|(_, at)| *at)
                        .max();
                    Some(claim::HostSync { own, others })
                });
                claim::claim(
                    attempt,
                    &claim::ClaimInputs {
                        lost,
                        eta: eta.as_ref(),
                        decision,
                        holds: &holds,
                        peer_holds,
                        as_of,
                        node,
                        marks: &fold.marks,
                        fallback_step_s,
                        host,
                        kind: fields.kind,
                        heartbeat_s: fields.heartbeat_s,
                    },
                )
            });
        if let Some(outcome) = &outcome {
            grace_by_node.insert(node.clone(), outcome.grace_s);
        }
        shown_map.insert(
            node.clone(),
            plan::shown(feature, policy_value.require_human_review, outcome),
        );
        if let Some(eta) = eta {
            etas.insert(node.clone(), eta);
        }
    }
    let progress_map: BTreeMap<NodePath, Progress> = shown_map
        .iter()
        .map(|(node, shown)| (node.clone(), shown.progress))
        .collect();
    let mut dependency_view = plan::DependencyView::default();
    for edge in &plan_edges.accepted {
        dependency_view
            .accepted_upstreams
            .entry(edge.downstream.clone())
            .or_default()
            .push(edge.upstream.clone());
    }
    for edge in &plan_edges.rejected {
        dependency_view
            .rejected_upstreams
            .entry(edge.downstream.clone())
            .or_default()
            .insert(edge.upstream.clone());
    }
    for edge in &plan_edges.missing {
        dependency_view
            .missing_upstreams
            .entry(edge.downstream.clone())
            .or_default()
            .insert(edge.upstream.clone());
    }
    let mut unblocks_by_node = graph::all_descendants(&known, &plan_edges.accepted);
    let mut accepted_by_downstream: BTreeMap<NodePath, Vec<NodePath>> = BTreeMap::new();
    for edge in &plan_edges.accepted {
        accepted_by_downstream
            .entry(edge.downstream.clone())
            .or_default()
            .push(edge.upstream.clone());
    }
    let human_decided = plan::human_decided(fold.receipts.values());
    let takeover_answers = plan::takeover_answers(&fold.asks, &fold.receipts, &decision_states);
    let mut feature_states: BTreeMap<NodePath, FeatureState> = BTreeMap::new();
    for (node, feature) in &fold.features {
        let fields = field_views
            .get(node)
            .cloned()
            .expect("every folded feature has resolved fields");
        let shown = shown_map
            .remove(node)
            .expect("every folded feature has a shown state");
        let progress = shown.progress;
        let pending_decisions = open_by_node.remove(node).unwrap_or_default();
        let mut context = plan::FeatureContext::default();
        for upstream in &fields.depends_on {
            if let Some(value) = progress_map.get(upstream) {
                context.upstream_progress.insert(upstream.clone(), *value);
            }
            if review_pending.contains(upstream) {
                context.upstream_pending_review.insert(upstream.clone());
            }
            if review_accepted.contains(upstream) {
                context.upstream_review_accepted.insert(upstream.clone());
            }
            if consumption_by_node
                .get(upstream)
                .is_some_and(|consumption| !consumption.tainted.is_empty())
            {
                context.upstream_tainted.insert(upstream.clone());
            }
        }
        let (gate, waits_on) = plan::gate_and_waits(
            node,
            &fields,
            progress,
            &dependency_view,
            &context,
            &pending_decisions,
            policy_value.require_human_review,
        );
        let liveness = feature
            .current()
            .and_then(|attempt| session_states.get(&attempt.session))
            .map(|session| session.liveness)
            .unwrap_or(Liveness::Quiet);
        let accepted_depends_on = accepted_by_downstream.remove(node).unwrap_or_default();
        let unblocks = unblocks_by_node.remove(node).unwrap_or_default();
        let eta = etas.remove(node);
        let consumption = consumption_by_node.get(node).cloned().unwrap_or_default();
        let assumptions = consumption.unconfirmed.clone();
        let taints = consumption.tainted.clone();
        let untouched = progress == Progress::Planned
            && pending_decisions.is_empty()
            && !human_decided.contains(node)
            && fold.touches.get(node).is_some_and(|touch| {
                !touch.owner
                    && (touch.last.add_seconds(UNTOUCHED_AFTER_S) <= as_of
                        || (touch.last.add_seconds(UNTOUCHED_PASSED_S) <= as_of
                            && claim::advances(&fold.marks, node, touch.last, as_of, |mark| {
                                matches!(mark.status, WorkStatus::Done | WorkStatus::Verified)
                            }) >= UNTOUCHED_PASSED_BY))
            });
        let state = plan::build_feature(
            feature,
            fields,
            accepted_depends_on,
            shown,
            gate,
            waits_on,
            unblocks,
            liveness,
            eta,
            assumptions,
            taints,
            policy_value.require_human_review,
            untouched,
        );
        let mut state = state;
        state.dormant = dormant(&state, grace_by_node.get(node).copied(), &fold.marks, as_of);
        if let Some(answers) = takeover_answers.get(node)
            && let Some(current) = feature.current()
        {
            if let Some(from) = state.taken_from.as_mut()
                && let Some(replaced) = feature.attempts.get(&from.attempt)
            {
                from.granted_by = answers
                    .iter()
                    .find(|answer| answer.lets(current, replaced, causal))
                    .map(|answer| answer.answer.clone());
            }
            if current.status == WorkStatus::Started
                && state.progress == Progress::Doing
                && state.gate != crate::model::state::Gate::AwaitingDecision
                && state.phase != Some(crate::model::state::Phase::InReview)
            {
                state.takeover_grants = answers
                    .iter()
                    .filter(|answer| answer.covers(current, causal))
                    .map(|answer| crate::model::state::TakeoverGrant {
                        session: answer.session.clone(),
                        ask: answer.ask.clone(),
                        answer: answer.answer.clone(),
                    })
                    .collect();
            }
        }
        feature_states.insert(node.clone(), state);
    }

    points::gate(&fold.points, &mut feature_states);

    let mut rules: Vec<RuleState> = fold
        .rules
        .iter()
        .map(|(rule_id, (value, source))| RuleState {
            value: value.clone(),
            revision: rule_revision(&fold.slug, rule_id, Some(source)),
        })
        .collect();
    rules.sort_by(|left, right| left.value.rule_id.cmp(&right.value.rule_id));

    let speculative_features =
        budget::speculative_features(&feature_states, &decision_states, &fold.receipts);
    let pending_slices = budget::pending_slices(&delivery_states, &feature_states);
    let (demo_active, earliest_active_start, demo_gap_node) =
        demo_activity(fold, &feature_states, &delivery_states);
    let last_demo = fold
        .evidence
        .deliveries
        .values()
        .map(|event| event.ts)
        .max();
    let last_checkpoint = last_demo.max(fold.last_evidence_pulse);
    let demo_gap_s = budget::demo_gap(as_of, last_checkpoint, earliest_active_start, demo_active);
    let activity = budget::Activity {
        speculative_features,
        pending_slices,
        demo_gap_s,
        demo_step: budget::DemoStep::of(demo_gap_node, &feature_states),
    };
    let budget_usage = budget::usage(&policy_value.budget, activity);

    let undeclared = fold.declaration.title.is_none();
    if undeclared {
        diagnostics.push(Diagnostic::new(
            format!("project_undeclared:{}", fold.slug.as_str()),
            "project_undeclared",
            Some(fold.slug.clone()),
            None,
            "Project has not been declared.".to_owned(),
        ));
    }
    let summary_inputs = SummaryInputs {
        budget: &budget_usage,
        calibration: &calibration_report.calibration,
        demo_active,
        demo_limit_s: policy_value.budget.max_demo_gap_s,
    };
    let summary = build_summary(
        fold,
        as_of,
        &feature_states,
        &session_states,
        &[],
        &decision_states,
        &delivery_states,
        &summary_inputs,
    );
    let mut provisional = ProjectState {
        resources: fold.resources.clone(),
        points: fold.points.clone(),
        summary,
        features: feature_states,
        decisions: decision_states,
        receipts: fold.receipts.clone(),
        deliveries: delivery_states,
        rules,
        policy: policy_state,
        sessions: session_states,
        needs_you: Vec::new(),
        reports: fold
            .reports
            .iter()
            .rev()
            .take(crate::model::state::MAX_REPORTS)
            .cloned()
            .collect(),
        observed_agents: Vec::new(),
        mail: fold.mail.finish(causal.ancestors),
        mail_deleted: fold.mail.deleted(),
        mail_tags: Vec::new(),
        mail_tag_aliases: fold.mail.aliases(),
        wake: fold.wake.finish(&fold.slug),
    };
    provisional.mail_tags = mail::tag_counts(&provisional.mail);

    let start_conflicts = start_conflicts(fold, causal, &provisional.decisions);
    let lost_sessions: Vec<attention::LostSession> = provisional
        .sessions
        .values()
        .filter_map(|session| {
            session
                .lost_event
                .as_ref()
                .map(|lost| attention::LostSession {
                    session: session.id.clone(),
                    lost_event: lost.clone(),
                    node: session.current_node.clone(),
                    since: event_ts.get(lost).copied().unwrap_or(as_of),
                })
        })
        .collect();
    let dropped_attempts: BTreeSet<EventId> = fold
        .features
        .values()
        .flat_map(|feature| feature.attempts.values())
        .filter(|attempt| attempt.status == WorkStatus::Dropped)
        .map(|attempt| attempt.id.clone())
        .collect();
    let needs = {
        let inputs = attention::RescueInputs {
            rejected: &plan_edges.rejected,
            start_conflicts: &start_conflicts,
            lost_sessions: &lost_sessions,
            event_ts,
            dropped_attempts: &dropped_attempts,
            closed_steps: &closed_steps,
            as_of,
        };
        attention::build_needs(&provisional, &inputs)
    };
    let stalled = attention::stalled_by_row(&needs, &provisional);
    for session in provisional.sessions.values_mut() {
        let mut rows: Vec<String> = Vec::new();
        for (source, sessions) in &stalled {
            if sessions.contains(&session.id) {
                rows.push(
                    needs
                        .iter()
                        .find(|row| &row.source == source)
                        .map(|row| row.id.clone())
                        .unwrap_or_default(),
                );
            }
        }
        rows.sort();
        rows.dedup();
        session.stalled_on = rows;
    }
    let mail_counts = mail::counts(&provisional.mail);
    provisional.summary = build_summary(
        fold,
        as_of,
        &provisional.features,
        &provisional.sessions,
        &needs,
        &provisional.decisions,
        &provisional.deliveries,
        &summary_inputs,
    );
    (
        provisional.summary.mail_open,
        provisional.summary.mail_unacked,
        provisional.summary.mail_unread_replies,
    ) = mail_counts;
    provisional.needs_you = needs;
    provisional.observed_agents = fold.observed.shown(&provisional.features, as_of);

    diagnostics.sort_by(|left, right| left.id.cmp(&right.id));
    diagnostics.dedup_by(|left, right| left.id == right.id);
    (provisional, diagnostics, calibration_report)
}

fn applied_sessions(fold: &ProjectFold, decisions: &mut BTreeMap<EventId, DecisionState>) {
    let mut by_ack: BTreeMap<(&EventId, &EventId), BTreeSet<&SessionId>> = BTreeMap::new();
    for ack in fold.acks.values() {
        by_ack
            .entry((&ack.ask, &ack.answer))
            .or_default()
            .insert(&ack.session);
    }
    let mut by_receipt: BTreeMap<&EventId, BTreeSet<&SessionId>> = BTreeMap::new();
    for feature in fold.features.values() {
        for attempt in feature.attempts.values() {
            for receipt in &attempt.applied {
                by_receipt
                    .entry(receipt)
                    .or_default()
                    .insert(&attempt.session);
            }
        }
    }
    for (ask, state) in decisions.iter_mut() {
        let Some(effective) = &state.effective_receipt else {
            state.applied_sessions = Vec::new();
            continue;
        };
        let mut sessions: BTreeSet<&SessionId> = BTreeSet::new();
        if let Some(acked) = by_ack.get(&(ask, effective)) {
            sessions.extend(acked);
        }
        if let Some(carried) = by_receipt.get(effective) {
            sessions.extend(carried);
        }
        state.applied_sessions = sessions.into_iter().cloned().collect();
    }
}

fn start_conflicts(
    fold: &ProjectFold,
    causal: &CausalView<'_>,
    decisions: &BTreeMap<EventId, DecisionState>,
) -> Vec<(NodePath, EventId, UtcTime)> {
    let mut conflicts = Vec::new();
    let takeover_answers = plan::takeover_answers(&fold.asks, &fold.receipts, decisions);
    for (node, feature) in &fold.features {
        let before = conflicts.len();
        if feature.owner_ruling.is_some() || feature.reopened.is_some() {
            continue;
        }
        let owners = |id: &EventId| {
            feature
                .attempts
                .get(id)
                .is_some_and(|attempt| feature.dropped_by_owner(attempt))
        };
        for attempt_id in &feature.start_conflicts {
            if owners(attempt_id) {
                continue;
            }
            if let Some(attempt) = feature.attempts.get(attempt_id) {
                conflicts.push((node.clone(), attempt_id.clone(), attempt.started_at));
            }
        }
        if conflicts.len() > before {
            continue;
        }
        let answers = takeover_answers.get(node).map_or(&[][..], Vec::as_slice);
        let mut contested = plan::contested_takeovers(feature, causal, answers);
        contested.retain(|(replaced, start)| !owners(replaced) && !owners(start));
        contested.sort_by_key(|(_, start)| causal.order_of(start));
        if let Some((replaced, start)) = contested.first()
            && let Some(start) = feature.attempts.get(start)
        {
            conflicts.push((node.clone(), replaced.clone(), start.started_at));
        }
    }
    conflicts.sort_by(|left, right| {
        (left.0.as_str(), left.1.as_str()).cmp(&(right.0.as_str(), right.1.as_str()))
    });
    conflicts
}

fn waits_by_attempt(
    fold: &ProjectFold,
    diagnostics: &mut Vec<Diagnostic>,
) -> BTreeMap<EventId, Vec<(UtcTime, Option<UtcTime>)>> {
    let mut asks: Vec<eta::WaitAsk> = Vec::new();
    for ask in fold.asks.values() {
        let Some((start, end)) = ask.human_wait() else {
            continue;
        };
        let end = match end {
            Some(end) if end.millis() < start.millis() => {
                diagnostics.push(Diagnostic::new(
                    format!("clock_skew:{}", ask.id.as_str()),
                    "clock_skew",
                    Some(fold.slug.clone()),
                    Some(ask.id.clone()),
                    "A human-wait interval ended before it began; the negative interval is clamped to zero."
                        .to_owned(),
                ));
                Some(start)
            }
            other => other,
        };
        asks.push(eta::WaitAsk {
            node: ask.node.clone(),
            source: ask.id.clone(),
            start,
            end,
        });
    }
    asks.extend(points::waits(fold));
    let by_node = waits::by_node(&fold.features, &asks);
    let mut waits: BTreeMap<EventId, Vec<(UtcTime, Option<UtcTime>)>> = BTreeMap::new();
    for (node, feature) in &fold.features {
        let intervals = &by_node[node];
        for attempt in feature.attempts.values() {
            let mut own = intervals.clone();
            own.extend(attempt.settle.waits.iter().copied());
            waits.insert(attempt.id.clone(), own);
        }
    }
    waits
}

fn demo_activity<'a>(
    fold: &ProjectFold,
    features: &'a BTreeMap<NodePath, FeatureState>,
    deliveries: &BTreeMap<EventId, crate::model::state::DeliveryState>,
) -> (bool, Option<UtcTime>, Option<&'a NodePath>) {
    let review_pending = budget::review_pending_nodes(deliveries);
    let mut active = false;
    let mut earliest: Option<UtcTime> = None;
    let mut undelivered: Option<(UtcTime, &NodePath)> = None;
    for (node, feature_state) in features {
        if !budget::in_flight(feature_state, &review_pending) {
            continue;
        }
        active = true;
        if let Some(attempt) = fold.features.get(node).and_then(plan::FeatureFold::current) {
            earliest = Some(match earliest {
                Some(current) => current.min(attempt.started_at),
                None => attempt.started_at,
            });
            let doing = feature_state.progress == Progress::Doing;
            if doing && undelivered.is_none_or(|(start, _)| attempt.started_at < start) {
                undelivered = Some((attempt.started_at, node));
            }
        }
    }
    (active, earliest, undelivered.map(|(_, node)| node))
}

const UNTOUCHED_PASSED_BY: usize = 3;
const UNTOUCHED_PASSED_S: i64 = 24 * 60 * 60;

fn median_step_s(fold: &ProjectFold) -> Option<i64> {
    let mut durations: Vec<i64> = fold
        .features
        .values()
        .filter(|feature| !feature.is_watch())
        .flat_map(|feature| feature.attempts.values())
        .filter(|attempt| attempt.status != WorkStatus::Dropped)
        .filter_map(|attempt| {
            let (_, done) = attempt.completion()?;
            let elapsed = done.millis() - attempt.started_at.millis();
            (u64::try_from(elapsed).is_ok_and(|ms| ms >= calibration::MIN_SAMPLE_MS))
                .then_some(elapsed / 1000)
        })
        .collect();
    if durations.len() < claim::MIN_MEDIAN_STEPS {
        return None;
    }
    durations.sort_unstable();
    let n = durations.len();
    Some(if n % 2 == 1 {
        durations[n / 2]
    } else {
        (durations[n / 2 - 1] + durations[n / 2]) / 2
    })
}

fn dormant(
    feature: &FeatureState,
    grace_s: Option<i64>,
    marks: &[claim::WorkMark],
    as_of: UtcTime,
) -> bool {
    let Some(claim) = feature.claim.as_ref() else {
        return false;
    };
    if feature.progress.is_terminal()
        || claim.state != Lease::Free
        || feature.paused
        || feature.gate == crate::model::state::Gate::AwaitingDecision
        || feature.phase == Some(Phase::InReview)
    {
        return false;
    }
    let grace_s = grace_s.unwrap_or(claim::LOST_GRACE_S);
    let after = claim::DORMANT_AFTER_S.min(2 * grace_s);
    claim.since.add_seconds(after) <= as_of
        || claim::wavefront(marks, &feature.node, claim.since, as_of) >= claim::DORMANT_WAVEFRONT
}

struct SummaryInputs<'a> {
    budget: &'a BudgetUsage,
    calibration: &'a [Calibration],
    demo_active: bool,
    demo_limit_s: u32,
}

#[allow(clippy::too_many_arguments)]
fn build_summary(
    fold: &ProjectFold,
    as_of: UtcTime,
    features: &BTreeMap<NodePath, FeatureState>,
    sessions: &BTreeMap<SessionId, SessionState>,
    needs: &[NeedsYouItem],
    decisions: &BTreeMap<EventId, DecisionState>,
    deliveries: &BTreeMap<EventId, crate::model::state::DeliveryState>,
    inputs: &SummaryInputs<'_>,
) -> ProjectSummary {
    let mut feature_counts: BTreeMap<Progress, u32> = BTreeMap::new();
    for feature in features.values() {
        *feature_counts.entry(feature.progress).or_insert(0) += 1;
    }
    let mut active_agents = 0_u32;
    for session in sessions.values() {
        if session.liveness == Liveness::Live {
            active_agents += 1;
        }
    }
    let mut stalled: BTreeSet<SessionId> = BTreeSet::new();
    for row in needs {
        for session in sessions.values() {
            if session.stalled_on.contains(&row.id) {
                stalled.insert(session.id.clone());
            }
        }
    }
    let mut variance = Variance::Quiet;
    if features
        .values()
        .any(|feature| feature.basis == Basis::Tainted)
        || decisions.values().any(|decision| decision.pending_pivot)
    {
        variance = Variance::Rework;
    }
    let unattended = |feature: &FeatureState| {
        !feature.progress.is_terminal()
            && !feature.paused
            && (feature.liveness == Liveness::Lost
                || feature
                    .claim
                    .as_ref()
                    .is_some_and(|claim| claim.state == Lease::Free))
    };
    let stopped_steps = features
        .values()
        .filter(|feature| unattended(feature) && !feature.dormant)
        .count() as u32;
    let stale_steps = features
        .values()
        .filter(|feature| {
            feature.phase != Some(Phase::InReview)
                && (unattended(feature)
                    || (feature.dormant && !feature.progress.is_terminal() && !feature.paused))
        })
        .count() as u32;
    let watching_count = features
        .values()
        .filter(|feature| motion::is_watching(feature))
        .count() as u32;
    let live_work = active_agents > 0 || features.values().any(motion::is_moving);
    if stopped_steps > 0 && !live_work {
        variance = Variance::Stopped;
    }
    if variance == Variance::Quiet
        && (live_work
            || features.values().any(|feature| {
                feature.progress == Progress::Doing && !feature.dormant && !feature.kind.is_watch()
            }))
    {
        variance = Variance::Active;
    }
    if matches!(variance, Variance::Quiet | Variance::Active)
        && !live_work
        && inputs.demo_active
        && inputs.budget.demo_gap_s >= u64::from(inputs.demo_limit_s)
    {
        variance = Variance::NoDemo;
    }
    let mut host_as_of = fold.host_as_of.clone();
    for value in host_as_of.values_mut() {
        if *value > as_of {
            *value = as_of;
        }
    }
    ProjectSummary {
        slug: fold.slug.clone(),
        title: fold
            .declaration
            .title
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_else(|| fold.slug.as_str().to_owned()),
        brief: fold
            .declaration
            .brief
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_default(),
        goal: fold
            .declaration
            .goal
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_default(),
        glyph: fold
            .declaration
            .glyph
            .as_ref()
            .map(|patch| patch.value.clone())
            .unwrap_or_else(|| "radar".to_owned()),
        archived: fold
            .declaration
            .archived
            .as_ref()
            .is_some_and(|patch| patch.value),
        icon: fold
            .declaration
            .icon
            .as_ref()
            .map(|patch| patch.value.clone()),
        variance,
        active_agents,
        stalled_agents: stalled.len() as u32,
        stopped_steps,
        stale_steps,
        watching_count,
        needs_count: needs
            .iter()
            .filter(|need| attention::is_active_need(need))
            .count() as u32,
        feature_counts,
        last_demo: deliveries
            .values()
            .filter(|delivery| delivery.superseded_by.is_none())
            .filter_map(|delivery| fold.evidence.deliveries.get(&delivery.id))
            .map(|event| event.ts)
            .max(),
        last_event: fold.last_event_ts,
        host_as_of,
        budget: inputs.budget.clone(),
        calibration: inputs.calibration.to_vec(),
        mail_open: 0,
        mail_unacked: 0,
        mail_unread_replies: 0,
    }
}
