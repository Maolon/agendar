use crate::model::event::ObservedState;
use crate::model::ids::UtcTime;
use crate::model::state::{
    FeatureState, Lease, Liveness, NeedsKind, ObservedAgent, Phase, Progress, ProjectState,
    SessionState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stall {
    NeedsYou,
    SentBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion<'a> {
    Moving {
        step: &'a FeatureState,
        since: UtcTime,
    },
    Stalled {
        step: Option<&'a FeatureState>,
        since: UtcTime,
        why: Stall,
    },
    Neither,
}

pub fn is_moving(feature: &FeatureState) -> bool {
    if feature.kind.is_watch() {
        return false;
    }
    if feature.progress != Progress::Doing || feature.phase == Some(Phase::InReview) {
        return false;
    }
    if sent_back_unattended(feature) {
        return false;
    }
    match &feature.claim {
        Some(claim) => {
            claim.state == Lease::Held
                && claim.waiting_on.is_none()
                && claim.waiting_on_handoff.is_none()
        }
        None => feature.liveness == Liveness::Live,
    }
}

pub fn is_watching(feature: &FeatureState) -> bool {
    if !feature.kind.is_watch()
        || feature.progress != Progress::Doing
        || feature.paused
        || feature.dormant
        || feature.phase == Some(Phase::InReview)
    {
        return false;
    }
    match &feature.claim {
        Some(claim) => {
            claim.state == Lease::Held
                && claim.waiting_on.is_none()
                && claim.waiting_on_handoff.is_none()
        }
        None => feature.liveness != Liveness::Lost,
    }
}

pub fn awaits_review(feature: &FeatureState) -> bool {
    feature.progress == Progress::Doing && feature.phase == Some(Phase::InReview)
}

pub fn sent_back_unattended(feature: &FeatureState) -> bool {
    if feature.progress != Progress::Doing || feature.phase != Some(Phase::SentBack) {
        return false;
    }
    match &feature.claim {
        Some(claim) if claim.waiting_on.is_some() || claim.waiting_on_handoff.is_some() => false,
        Some(claim) => claim.state != Lease::Held || feature.liveness != Liveness::Live,
        None => feature.liveness != Liveness::Live,
    }
}

fn sent_back_at(project: &ProjectState, feature: &FeatureState) -> Option<UtcTime> {
    project
        .deliveries
        .values()
        .filter(|delivery| {
            delivery.node == feature.node && Some(&delivery.attempt) == feature.attempt.as_ref()
        })
        .filter_map(|delivery| delivery.sent_back.as_ref())
        .map(|note| note.at)
        .max()
}

fn holds(session: &SessionState, feature: &FeatureState) -> bool {
    feature.session.as_ref() == Some(&session.id)
}

fn at_work_on(session: &SessionState, feature: &FeatureState) -> bool {
    !feature.kind.is_watch()
        && holds(session, feature)
        && feature.progress == Progress::Doing
        && !awaits_review(feature)
        && !sent_back_unattended(feature)
        && feature
            .claim
            .as_ref()
            .is_none_or(|claim| claim.state != Lease::Free)
}

fn moving_since(project: &ProjectState, session: &SessionState, step: &FeatureState) -> UtcTime {
    let sent_back = (step.phase == Some(Phase::SentBack))
        .then(|| sent_back_at(project, step))
        .flatten();
    sent_back
        .or_else(|| step.eta.as_ref().map(|eta| eta.anchor))
        .unwrap_or(session.last_event_ts)
}

pub fn of_session<'a>(project: &'a ProjectState, session: &SessionState) -> Motion<'a> {
    let focus = session
        .current_node
        .as_ref()
        .and_then(|node| project.features.get(node));
    let parked = focus.filter(|feature| awaits_review(feature));
    let waiting_since = project
        .needs_you
        .iter()
        .filter(|need| session.stalled_on.contains(&need.id))
        .filter(|need| {
            !(need.kind == NeedsKind::Review
                && parked.is_some_and(|feature| need.node.as_ref() == Some(&feature.node)))
        })
        .map(|need| need.since)
        .min();
    if let Some(since) = waiting_since {
        return Motion::Stalled {
            step: focus,
            since,
            why: Stall::NeedsYou,
        };
    }
    let working = |feature: &FeatureState| match session.liveness {
        Liveness::Live => at_work_on(session, feature),
        Liveness::Quiet => holds(session, feature) && is_moving(feature),
        Liveness::Lost => false,
    };
    if session.liveness != Liveness::Lost {
        let step = focus.filter(|feature| working(feature)).or_else(|| {
            project
                .features
                .values()
                .filter(|feature| working(feature))
                .max_by_key(|feature| feature.eta.as_ref().map(|eta| eta.anchor))
        });
        if let Some(step) = step {
            return Motion::Moving {
                step,
                since: moving_since(project, session, step),
            };
        }
    }
    let sent_back = project
        .features
        .values()
        .filter(|feature| holds(session, feature) && sent_back_unattended(feature))
        .map(|feature| (sent_back_at(project, feature), feature))
        .max_by_key(|(at, _)| *at);
    match sent_back {
        Some((at, step)) => Motion::Stalled {
            step: Some(step),
            since: at
                .or_else(|| step.correction.as_ref().map(|correction| correction.since))
                .unwrap_or(session.last_event_ts),
            why: Stall::SentBack,
        },
        None => Motion::Neither,
    }
}

pub fn active_observed(project: &ProjectState) -> Vec<&ObservedAgent> {
    project
        .observed_agents
        .iter()
        .filter(|agent| {
            matches!(
                agent.state,
                ObservedState::Working | ObservedState::Permission
            )
        })
        .filter(|agent| {
            agent.session.as_ref().is_none_or(|id| {
                project
                    .sessions
                    .get(id)
                    .is_none_or(|session| of_session(project, session) == Motion::Neither)
            })
        })
        .collect()
}

pub fn counts(project: &ProjectState) -> (u32, u32) {
    let (mut moving, mut stalled) = (0_u32, 0_u32);
    for session in project.sessions.values() {
        match of_session(project, session) {
            Motion::Moving { .. } => moving += 1,
            Motion::Stalled { .. } => stalled += 1,
            Motion::Neither => {}
        }
    }
    let observed = u32::try_from(active_observed(project).len()).unwrap_or(u32::MAX);
    (moving.saturating_add(observed), stalled)
}
