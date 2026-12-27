use std::collections::{BTreeMap, BTreeSet};

use crate::model::event::{FeatureKind, WorkStatus};
use crate::model::handoff::{HandoffStatus, MailHandoffState};
use crate::model::ids::Mode;
use crate::model::ids::{EventId, NodePath, ProjectSlug, SessionId, UtcTime};
use crate::model::state::{
    CLAIM_EXPIRY_S, CLAIM_GRACE_FLOOR_S, CLAIM_GRACE_MIN_S, ClaimState, Correction, CorrectionRule,
    DecisionLifecycle, DecisionState, EtaState, Lease, PeerHandoffHold, Progress, ProjectState,
};
use crate::reduce::decisions::AskFold;
use crate::reduce::plan::AttemptFold;

pub const LIVE_WINDOW_MS: i64 = 15 * 60 * 1000;

pub const DEFAULT_STEP_S: i64 = 2 * 60 * 60;

pub const MIN_MEDIAN_STEPS: usize = 3;

pub const SYNC_LAG_MS: i64 = 2 * 60 * 60 * 1000;

pub const DISPLACED_AFTER_MS: i64 = 60 * 60 * 1000;

pub const LOST_GRACE_S: i64 = CLAIM_EXPIRY_S;

pub const DORMANT_AFTER_S: i64 = 12 * 60 * 60;

pub const DORMANT_WAVEFRONT: usize = 3;

#[derive(Debug, Clone)]
pub struct WorkMark {
    pub session: Option<SessionId>,
    pub node: NodePath,
    pub ts: UtcTime,
    pub status: WorkStatus,
}

pub fn advances(
    marks: &[WorkMark],
    node: &NodePath,
    after: UtcTime,
    as_of: UtcTime,
    counts: impl Fn(&WorkMark) -> bool,
) -> usize {
    marks
        .iter()
        .filter(|mark| &mark.node != node && mark.ts > after && mark.ts <= as_of)
        .filter(|mark| counts(mark))
        .map(|mark| &mark.node)
        .collect::<BTreeSet<_>>()
        .len()
}

pub fn wavefront(marks: &[WorkMark], node: &NodePath, after: UtcTime, as_of: UtcTime) -> usize {
    advances(marks, node, after, as_of, |mark| {
        matches!(
            mark.status,
            WorkStatus::Started | WorkStatus::Done | WorkStatus::Verified
        )
    })
}

#[derive(Debug, Clone, Copy)]
pub struct HostSync {
    pub own: UtcTime,
    pub others: Option<UtcTime>,
}

fn expected_s(eta: Option<&EtaState>, fallback_s: i64) -> i64 {
    eta.map_or(fallback_s, |eta| {
        let latest = eta
            .likely_finish
            .as_ref()
            .map_or(eta.agent_finish.latest, |range| range.latest);
        (latest.millis() - eta.anchor.millis()).max(0) / 1000
    })
}

pub fn base_grace_s(eta: Option<&EtaState>, fallback_s: i64) -> i64 {
    expected_s(eta, fallback_s).clamp(CLAIM_GRACE_MIN_S, CLAIM_EXPIRY_S)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Displacement {
    None,
    Session,
    Wavefront(usize),
}

pub fn grace(base_s: i64, displacement: Displacement) -> i64 {
    let scaled = match displacement {
        Displacement::None => base_s,
        Displacement::Session => (base_s + 2) / 4,
        Displacement::Wavefront(w) => {
            let w = i64::try_from(w).unwrap_or(i64::MAX / 4);
            let den = w + 1;
            (2 * base_s + den / 2) / den
        }
    };
    scaled.max(CLAIM_GRACE_FLOOR_S)
}
pub fn holds_session(ask: &AskFold, decision: &DecisionState, folded: bool) -> bool {
    !folded
        && ask.human_wait().is_some_and(|(_, end)| end.is_none())
        && decision.lifecycle == DecisionLifecycle::Open
        && decision.mode == Mode::Ask
}

#[derive(Debug, Default)]
pub struct SessionHolds {
    pub open: BTreeMap<SessionId, EventId>,
    pub ended: BTreeMap<SessionId, UtcTime>,
}

impl SessionHolds {
    pub fn build(
        asks: &BTreeMap<EventId, AskFold>,
        decisions: &BTreeMap<EventId, DecisionState>,
        folded: &BTreeSet<EventId>,
    ) -> Self {
        let mut holds = Self::default();
        let mut by_order: Vec<&AskFold> = asks.values().collect();
        by_order.sort_by_key(|ask| ask.order);
        for ask in by_order {
            let Some((_, end)) = ask.human_wait() else {
                continue;
            };
            let Some(decision) = decisions.get(&ask.id) else {
                continue;
            };
            let folded = folded.contains(&ask.id);
            if holds_session(ask, decision, folded) {
                holds
                    .open
                    .entry(ask.session.clone())
                    .or_insert_with(|| ask.id.clone());
            } else if !folded
                && let Some(end) = end
                && decision.mode == Mode::Ask
            {
                let entry = holds.ended.entry(ask.session.clone()).or_insert(end);
                *entry = (*entry).max(end);
            }
        }
        holds
    }
}

const HANDOFF_MATCH_SKEW_S: i64 = 60;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PeerHandoffHolds {
    pub open_by_node: BTreeMap<NodePath, PeerHandoffHold>,
    pub open_by_session: BTreeMap<SessionId, Vec<(UtcTime, PeerHandoffHold)>>,
    pub ended_by_node: BTreeMap<NodePath, UtcTime>,
    pub ended_by_session: BTreeMap<SessionId, Vec<(UtcTime, UtcTime)>>,
}

impl PeerHandoffHolds {
    pub fn is_empty(&self) -> bool {
        self.open_by_node.is_empty()
            && self.open_by_session.is_empty()
            && self.ended_by_node.is_empty()
            && self.ended_by_session.is_empty()
    }

    pub fn build(
        slug: &ProjectSlug,
        projects: &BTreeMap<ProjectSlug, ProjectState>,
        as_of: UtcTime,
    ) -> Self {
        let mut holds = Self::default();
        let Some(project) = projects.get(slug) else {
            return holds;
        };
        let mut outgoing: Vec<(Option<&NodePath>, &MailHandoffState)> = Vec::new();
        for thread in project.mail.values() {
            for handoff in &thread.outgoing_handoffs {
                if &handoff.to_project != slug {
                    outgoing.push((thread.node.as_ref(), handoff));
                }
            }
        }
        outgoing.sort_by(|left, right| {
            (left.1.created_at, &left.1.id).cmp(&(right.1.created_at, &right.1.id))
        });
        for (node, handoff) in outgoing {
            let target = projects.get(&handoff.to_project);
            match classify_peer_handoff(handoff, target, as_of) {
                PeerHandoffEffect::Hold => {
                    let hold = PeerHandoffHold {
                        handoff_id: handoff.id.clone(),
                        project: handoff.to_project.clone(),
                        thread_id: handoff.to_thread.clone(),
                    };
                    if let Some(node) = node {
                        holds.open_by_node.entry(node.clone()).or_insert(hold);
                    } else if let Some(session) = &handoff.from_session {
                        holds
                            .open_by_session
                            .entry(session.clone())
                            .or_default()
                            .push((handoff.created_at, hold));
                    }
                }
                PeerHandoffEffect::Ended(at) => {
                    if let Some(node) = node {
                        let entry = holds.ended_by_node.entry(node.clone()).or_insert(at);
                        *entry = (*entry).max(at);
                    } else if let Some(session) = &handoff.from_session {
                        holds
                            .ended_by_session
                            .entry(session.clone())
                            .or_default()
                            .push((handoff.created_at, at));
                    }
                }
            }
        }
        holds
    }

    pub fn open_for(&self, node: &NodePath, attempt: &AttemptFold) -> Option<&PeerHandoffHold> {
        if let Some(hold) = self.open_by_node.get(node) {
            return Some(hold);
        }
        for session in &attempt.sessions {
            if let Some(entries) = self.open_by_session.get(session)
                && let Some((_, hold)) = entries.iter().find(|(created_at, _)| {
                    attempt.started_at <= created_at.add_seconds(HANDOFF_MATCH_SKEW_S)
                })
            {
                return Some(hold);
            }
        }
        None
    }

    pub fn ended_for(&self, node: &NodePath, attempt: &AttemptFold) -> Option<UtcTime> {
        let mut latest = self.ended_by_node.get(node).copied();
        for session in &attempt.sessions {
            if let Some(entries) = self.ended_by_session.get(session) {
                for (created_at, ended_at) in entries {
                    if attempt.started_at <= created_at.add_seconds(HANDOFF_MATCH_SKEW_S) {
                        latest = Some(latest.map_or(*ended_at, |cur| cur.max(*ended_at)));
                    }
                }
            }
        }
        latest
    }
}

enum PeerHandoffEffect {
    Hold,
    Ended(UtcTime),
}

fn peer_project_live(target: &ProjectState) -> bool {
    target.summary.active_agents > 0
        || target
            .features
            .values()
            .any(crate::reduce::motion::is_moving)
        || !crate::reduce::motion::active_observed(target).is_empty()
        || target.features.values().any(|feature| {
            feature.progress == Progress::Doing
                && feature
                    .claim
                    .as_ref()
                    .is_some_and(|claim| claim.waiting_on_handoff.is_some())
        })
}

fn peer_last_word(handoff: &MailHandoffState, target: Option<&ProjectState>) -> UtcTime {
    let mut last = handoff.created_at.max(handoff.updated_at);
    if let Some(ack) = &handoff.acked_by {
        last = last.max(ack.at);
    }
    if let Some(target) = target {
        if let Some(thread) = target.mail.get(&handoff.to_thread)
            && thread.updated_at >= handoff.created_at
        {
            last = last.max(thread.updated_at);
        }
        if let Some(ts) = target.summary.last_event
            && ts >= handoff.created_at
        {
            last = last.max(ts);
        }
        for feature in target.features.values() {
            if feature.progress == Progress::Doing
                && let Some(claim) = &feature.claim
                && claim.last_word >= handoff.created_at
            {
                last = last.max(claim.last_word);
            }
        }
    }
    last
}

fn classify_peer_handoff(
    handoff: &MailHandoffState,
    target: Option<&ProjectState>,
    as_of: UtcTime,
) -> PeerHandoffEffect {
    match handoff.status {
        HandoffStatus::PendingApproval | HandoffStatus::BudgetExhausted => PeerHandoffEffect::Hold,
        HandoffStatus::Waiting => {
            let deadline = handoff.created_at.add_seconds(CLAIM_EXPIRY_S);
            if as_of <= deadline || target.is_some_and(peer_project_live) {
                PeerHandoffEffect::Hold
            } else {
                PeerHandoffEffect::Ended(deadline)
            }
        }
        HandoffStatus::Accepted => {
            let last = peer_last_word(handoff, target);
            if target.is_some_and(peer_project_live) || as_of <= last.add_seconds(CLAIM_GRACE_MIN_S)
            {
                PeerHandoffEffect::Hold
            } else {
                PeerHandoffEffect::Ended(last)
            }
        }
        HandoffStatus::Completed | HandoffStatus::Declined | HandoffStatus::Stopped => {
            PeerHandoffEffect::Ended(handoff.updated_at)
        }
    }
}

pub struct ClaimInputs<'a> {
    pub lost: Option<(&'a EventId, UtcTime)>,
    pub eta: Option<&'a EtaState>,
    pub decision: Option<EventId>,
    pub holds: &'a SessionHolds,
    pub peer_holds: &'a PeerHandoffHolds,
    pub as_of: UtcTime,
    pub node: &'a NodePath,
    pub marks: &'a [WorkMark],
    pub fallback_step_s: i64,
    pub host: Option<HostSync>,
    pub kind: FeatureKind,
    pub heartbeat_s: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub claim: ClaimState,
    pub correction: Option<Correction>,
    pub grace_s: i64,
}

pub fn claim(attempt: &AttemptFold, inputs: &ClaimInputs<'_>) -> Outcome {
    let (last_word, last_word_event) = attempt.last_word.clone();
    let base_s = base_grace_s(inputs.eta, inputs.fallback_step_s);
    let held = |since: UtcTime,
                waiting_on: Option<EventId>,
                waiting_on_handoff: Option<PeerHandoffHold>| Outcome {
        claim: ClaimState {
            state: Lease::Held,
            since,
            last_word,
            waiting_on,
            waiting_on_handoff,
            sync_lag: false,
        },
        correction: None,
        grace_s: base_s,
    };
    if let Some((lost_event, lost_at)) = inputs.lost {
        return Outcome {
            claim: ClaimState {
                state: Lease::Free,
                since: lost_at,
                last_word,
                waiting_on: None,
                waiting_on_handoff: None,
                sync_lag: false,
            },
            correction: Some(Correction {
                rule: CorrectionRule::Lost,
                since: lost_at,
                evidence: vec![lost_event.clone()],
            }),
            grace_s: LOST_GRACE_S,
        };
    }
    if let Some(ask) = &inputs.decision {
        return held(last_word, Some(ask.clone()), None);
    }
    if let Some(ask) = inputs.holds.open.get(&attempt.session) {
        return held(last_word, Some(ask.clone()), None);
    }
    if let Some(peer) = inputs.peer_holds.open_for(inputs.node, attempt) {
        return held(last_word, None, Some(peer.clone()));
    }
    if inputs.eta.is_some_and(|eta| eta.paused) {
        return held(last_word, None, None);
    }
    let mut word = inputs
        .holds
        .ended
        .get(&attempt.session)
        .map_or(last_word, |ended| last_word.max(*ended));
    if let Some(ended) = inputs.peer_holds.ended_for(inputs.node, attempt) {
        word = word.max(ended);
    }
    let as_of = inputs.as_of.millis();
    if inputs.kind.is_watch() {
        if let Some(hb) = inputs.heartbeat_s {
            let window_s = 2_i64.saturating_mul(i64::from(hb));
            let expiry = word.add_seconds(window_s);
            if as_of > expiry.millis() {
                let sync_lag = inputs.host.is_some_and(|host| {
                    let own = host.own.min(inputs.as_of);
                    host.others
                        .is_some_and(|others| own < others.min(inputs.as_of))
                        && as_of - own.millis() > SYNC_LAG_MS
                        && own <= word
                });
                return Outcome {
                    claim: ClaimState {
                        state: Lease::Free,
                        since: expiry,
                        last_word,
                        waiting_on: None,
                        waiting_on_handoff: None,
                        sync_lag,
                    },
                    correction: Some(Correction {
                        rule: CorrectionRule::Silent,
                        since: expiry,
                        evidence: vec![last_word_event],
                    }),
                    grace_s: window_s,
                };
            }
        }
        return held(word, None, None);
    }
    let eta_bound = inputs
        .eta
        .map(|eta| {
            eta.likely_finish
                .as_ref()
                .map_or(eta.agent_finish.latest, |range| range.latest)
        })
        .unwrap_or(word);
    let bound = eta_bound.max(word);
    let live = as_of - word.millis() <= LIVE_WINDOW_MS;
    if as_of <= bound.millis() || live {
        return held(word, None, None);
    }
    let sync_lag = inputs.host.is_some_and(|host| {
        let own = host.own.min(inputs.as_of);
        host.others
            .is_some_and(|others| own < others.min(inputs.as_of))
            && as_of - own.millis() > SYNC_LAG_MS
            && own <= word
    });
    let displacement = if sync_lag {
        Displacement::None
    } else if displaced_session(attempt, inputs, word, bound) {
        Displacement::Session
    } else {
        match wavefront(inputs.marks, inputs.node, bound, inputs.as_of) {
            w if w >= 2 => Displacement::Wavefront(w),
            _ => Displacement::None,
        }
    };
    let grace_s = grace(base_s, displacement);
    let expiry = bound.add_seconds(grace_s);
    if as_of >= expiry.millis() {
        return Outcome {
            claim: ClaimState {
                state: Lease::Free,
                since: expiry,
                last_word,
                waiting_on: None,
                waiting_on_handoff: None,
                sync_lag,
            },
            correction: Some(Correction {
                rule: CorrectionRule::Silent,
                since: expiry,
                evidence: vec![last_word_event],
            }),
            grace_s,
        };
    }
    Outcome {
        claim: ClaimState {
            state: Lease::Stalled,
            since: eta_bound,
            last_word,
            waiting_on: None,
            waiting_on_handoff: None,
            sync_lag,
        },
        correction: None,
        grace_s,
    }
}

fn displaced_session(
    attempt: &AttemptFold,
    inputs: &ClaimInputs<'_>,
    word: UtcTime,
    bound: UtcTime,
) -> bool {
    let as_of = inputs.as_of.millis();
    let window_over = as_of > bound.millis() || as_of - word.millis() >= DISPLACED_AFTER_MS;
    window_over
        && advances(inputs.marks, inputs.node, word, inputs.as_of, |mark| {
            mark.session.as_ref() == Some(&attempt.session)
                && matches!(mark.status, WorkStatus::Started | WorkStatus::Done)
        }) > 0
}
