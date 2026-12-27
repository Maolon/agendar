use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::model::event::Event;
use crate::model::ids::{EventId, Mode, NodePath, SessionId, UtcTime};
use crate::model::state::{
    CLAIM_EXPIRY_S, DecisionLifecycle, FeatureState, Lease, MOOT_FOLD_S, NeedsKind, Phase,
    Progress, ProjectState,
};
use crate::reduce::attention::{free_for, runnable_applying, runnable_nodes};
use crate::reduce::nudges::short_duration;
use crate::reduce::plan::{Touch, human_decided};

pub const CANDIDATES: usize = 5;
pub const TAKE_LINES: usize = 5;
pub const SHOWN_FOR_S: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone, Serialize)]
pub struct Yours {
    pub node: NodePath,
    pub attempt: EventId,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub past_eta: bool,
    pub say: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Take {
    pub node: NodePath,
    pub why: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub applies: Vec<EventId>,
    pub say: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Moot {
    pub ask: EventId,
    pub node: NodePath,
    pub say: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Dropped {
    pub node: NodePath,
    pub say: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub node: NodePath,
    pub title: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub owners: bool,
    pub say: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Watching {
    pub node: NodePath,
    pub attempt: EventId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch_for: Option<String>,
    pub say: String,
}

#[derive(Debug, Clone, Default)]
pub struct Owed {
    pub yours: Vec<Yours>,
    pub watching: Vec<Watching>,
    pub in_review: usize,
    pub take: Vec<Take>,
    pub questions: Vec<Moot>,
    pub dropped: Vec<Dropped>,
    pub planned: usize,
    pub candidates: Vec<Candidate>,
}

impl Owed {
    pub fn is_zero(&self) -> bool {
        self.yours.is_empty()
            && self.take.is_empty()
            && self.questions.is_empty()
            && self.candidates.is_empty()
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.yours.is_empty() {
            let late = self.yours.iter().filter(|step| step.past_eta).count();
            parts.push(if late > 0 {
                format!("{} yours ({late} past ETA)", self.yours.len())
            } else {
                format!("{} yours", self.yours.len())
            });
        }
        if !self.take.is_empty() {
            let free = self.take.iter().all(|step| step.why == "free");
            parts.push(format!(
                "{} {}to take",
                self.take.len(),
                if free { "free " } else { "" }
            ));
        }
        if !self.questions.is_empty() {
            let n = self.questions.len();
            parts.push(format!(
                "{n} question{} on a closed step",
                if n == 1 { "" } else { "s" }
            ));
        }
        if self.planned > 0 {
            parts.push(format!("{} planned", self.planned));
        }
        if parts.is_empty() {
            "open: nothing".to_owned()
        } else {
            format!("open: {}", parts.join(", "))
        }
    }

    pub fn line(&self) -> Option<String> {
        (!self.is_zero()).then(|| format!("{} · agendar settle", self.summary()))
    }
}

fn eta_bound(feature: &FeatureState) -> Option<UtcTime> {
    feature.eta.as_ref().map(|eta| {
        eta.likely_finish
            .as_ref()
            .map_or(eta.agent_finish.latest, |range| range.latest)
    })
}

fn secs_between(from: UtcTime, to: UtcTime) -> u64 {
    u64::try_from((to.millis() - from.millis()).max(0) / 1000).unwrap_or(0)
}

fn watching_step(feature: &FeatureState, session: &SessionId, as_of: UtcTime) -> Option<Watching> {
    if !feature.kind.is_watch()
        || feature.session.as_ref() != Some(session)
        || feature.progress != Progress::Doing
        || feature.phase == Some(Phase::SentBack)
    {
        return None;
    }
    let claim = feature.claim.as_ref()?;
    if claim.state != Lease::Held {
        return None;
    }
    let attempt = feature.attempt.clone()?;
    let node = feature.node.as_str();
    let since = feature.watching_since.unwrap_or(claim.last_word);
    let age = short_duration(secs_between(since, as_of));
    let cond = feature
        .watch_for
        .as_deref()
        .map(|text| format!(" ({text})"))
        .unwrap_or_default();
    let say = format!("{node}: watching {age}{cond}; nothing owed");
    Some(Watching {
        node: feature.node.clone(),
        attempt,
        watch_for: feature.watch_for.clone(),
        say,
    })
}

fn yours(feature: &FeatureState, session: &SessionId, as_of: UtcTime) -> Option<Yours> {
    if feature.session.as_ref() != Some(session) || feature.progress != Progress::Doing {
        return None;
    }
    if watching_step(feature, session, as_of).is_some() {
        return None;
    }
    let claim = feature.claim.as_ref()?;
    let attempt = feature.attempt.clone()?;
    let node = feature.node.as_str();
    let paused = feature.eta.as_ref().is_some_and(|eta| eta.paused);
    let bound = eta_bound(feature);
    let past = bound.filter(|bound| *bound <= as_of);
    let past_eta = claim.waiting_on.is_none()
        && claim.waiting_on_handoff.is_none()
        && !paused
        && past.is_some();
    let ids = format!("--node {node} --attempt {attempt}");
    let sent_back = if feature.phase == Some(Phase::SentBack) {
        "sent back; "
    } else {
        ""
    };
    let say = if let Some(ask) = &claim.waiting_on {
        format!("{node}: {sent_back}held while the owner answers {ask}")
    } else if let Some(handoff) = &claim.waiting_on_handoff {
        format!(
            "{node}: {sent_back}held while #{} works on handoff {}",
            handoff.project, handoff.handoff_id
        )
    } else if paused {
        format!("{node}: {sent_back}held, its ETA is paused")
    } else if claim.state == Lease::Free {
        format!(
            "{node}: {sent_back}freed {} ago (no word); open to any agent. Keep it: pulse {ids} --eta <range>; or progress done|dropped {ids}",
            short_duration(secs_between(claim.since, as_of))
        )
    } else {
        let expiry = bound
            .unwrap_or(claim.last_word)
            .max(claim.last_word)
            .add_seconds(CLAIM_EXPIRY_S);
        let freed = format!(
            "freed in {} if no word",
            short_duration(secs_between(as_of, expiry))
        );
        match past {
            Some(bound) => format!(
                "{node}: {sent_back}{} past ETA, {freed}: pulse {ids} --eta <range>, deliver, or progress done|dropped {ids}",
                short_duration(secs_between(bound, as_of))
            ),
            None => format!(
                "{node}: {sent_back}ETA in {}, then {freed}",
                short_duration(bound.map_or(0, |bound| secs_between(as_of, bound)))
            ),
        }
    };
    Some(Yours {
        node: feature.node.clone(),
        attempt,
        past_eta,
        say,
    })
}

fn writers(ordered: &[Event]) -> BTreeMap<&EventId, &Event> {
    ordered.iter().map(|event| (&event.id, event)).collect()
}

pub fn owed(
    project: &ProjectState,
    ordered: &[Event],
    session: &SessionId,
    as_of: UtcTime,
    shown: &BTreeMap<NodePath, UtcTime>,
) -> Owed {
    let mut owed = Owed::default();
    for feature in project.features.values() {
        if let Some(watch) = watching_step(feature, session, as_of) {
            owed.watching.push(watch);
        } else if let Some(step) = yours(feature, session, as_of) {
            owed.yours.push(step);
        } else if feature.session.as_ref() == Some(session)
            && feature.progress == Progress::Doing
            && feature.phase == Some(Phase::InReview)
        {
            owed.in_review += 1;
        }
    }

    for feature in project.features.values() {
        let Some(drop) = &feature.owner_drop else {
            continue;
        };
        if feature.session.as_ref() != Some(session) || drop.at.add_seconds(MOOT_FOLD_S) <= as_of {
            continue;
        }
        let note = drop
            .note
            .as_deref()
            .map(|note| format!(" ({note})"))
            .unwrap_or_default();
        owed.dropped.push(Dropped {
            node: feature.node.clone(),
            say: format!(
                "{}: dropped by the owner {} ago{note}. Stop work on it; nothing to report",
                feature.node,
                short_duration(secs_between(drop.at, as_of))
            ),
        });
    }

    let mut startable: BTreeMap<NodePath, Vec<EventId>> = runnable_nodes(session, project)
        .into_iter()
        .map(|node| (node, Vec::new()))
        .collect();
    startable.extend(runnable_applying(session, project));
    for (node, applies) in startable {
        let Some(feature) = project.features.get(&node) else {
            continue;
        };
        let theirs = feature
            .session
            .as_ref()
            .is_some_and(|owner| owner != session);
        let why = if feature.handoff_pending && (theirs || feature.session.is_none()) {
            "handed_off"
        } else if crate::reduce::attention::granted_to(session, feature).is_some() {
            "granted"
        } else if free_for(session, feature) {
            "free"
        } else {
            continue;
        };
        let mut command = if feature.kind.is_watch() {
            format!("progress started --node {node}")
        } else {
            format!("progress started --node {node} --eta <range>")
        };
        for answer in &applies {
            command.push_str(&format!(" --applies {answer}"));
        }
        let since = if why == "free" {
            feature
                .claim
                .as_ref()
                .map(|claim| {
                    format!(
                        "abandoned {} ago",
                        short_duration(secs_between(claim.since, as_of))
                    )
                })
                .unwrap_or_else(|| "abandoned".to_owned())
        } else if why == "granted" {
            "the owner let you continue it".to_owned()
        } else {
            "handed off by the owner".to_owned()
        };
        let say = if why == "free" {
            let suffix = if applies.is_empty() {
                format!(
                    "adopt: {command}; already merged (verify git): progress done --node {node} --note \"<commit/proof>\"; superseded: progress dropped --node {node} --note \"<reason>\""
                )
            } else {
                format!(
                    "apply its answer: {command}; already merged (verify git): progress done --node {node} --note \"<commit/proof>\"; superseded: progress dropped --node {node} --note \"<reason>\""
                )
            };
            format!("free step {node} ({since}) — {suffix}")
        } else if applies.is_empty() {
            format!("you may take {node} ({since}): {command}")
        } else {
            format!("you may continue {node} ({since}); apply its answer: {command}")
        };
        owed.take.push(Take {
            node,
            why,
            applies,
            say,
        });
    }

    let by_id = writers(ordered);
    for row in &project.needs_you {
        let Some(closed) = row.closed_step.as_ref().filter(|closed| !closed.folded) else {
            continue;
        };
        if row.kind != NeedsKind::Decide {
            continue;
        }
        let asker = by_id
            .get(&row.source)
            .and_then(|event| event.writer.session());
        if asker != Some(session) {
            continue;
        }
        let Some(node) = row.node.clone() else {
            continue;
        };
        let folds_in = secs_between(as_of, closed.since.add_seconds(MOOT_FOLD_S));
        owed.questions.push(Moot {
            ask: row.source.clone(),
            say: format!(
                "your question {} on {node} is on a closed step: withdraw {} --reason <why>, or it folds in {}",
                row.source,
                row.source,
                short_duration(folds_in)
            ),
            node,
        });
    }

    let mut touches: BTreeMap<NodePath, Touch> = BTreeMap::new();
    let mut touched: BTreeSet<&NodePath> = BTreeSet::new();
    for event in ordered {
        if event.project != project.summary.slug {
            continue;
        }
        Touch::record(&mut touches, event);
        if let Some(node) = event.refs.node.as_ref()
            && event.writer.session() == Some(session)
        {
            touched.insert(node);
        }
    }
    let decided = human_decided(project.receipts.values());
    let asked: BTreeSet<&NodePath> = project
        .decisions
        .values()
        .filter(|decision| {
            decision.lifecycle == DecisionLifecycle::Open && decision.mode == Mode::Ask
        })
        .map(|decision| &decision.node)
        .collect();
    let planned: Vec<&FeatureState> = project
        .features
        .values()
        .filter(|feature| feature.progress == Progress::Planned)
        .collect();
    owed.planned = planned.len();
    let finished = |node: &NodePath| {
        project
            .features
            .get(node)
            .is_some_and(|feature| matches!(feature.progress, Progress::Done | Progress::Verified))
    };
    let mut candidates: Vec<([bool; 3], UtcTime, &FeatureState)> = planned
        .into_iter()
        .filter(|feature| !asked.contains(&feature.node))
        .filter(|feature| {
            shown
                .get(&feature.node)
                .is_none_or(|at| at.add_seconds(SHOWN_FOR_S) <= as_of)
        })
        .map(|feature| {
            let mut dependents = project
                .features
                .values()
                .filter(|other| other.accepted_depends_on.contains(&feature.node))
                .peekable();
            let dependents_done =
                dependents.peek().is_some() && dependents.all(|other| finished(&other.node));
            let mut siblings = project
                .features
                .values()
                .filter(|other| other.node != feature.node)
                .filter(|other| feature.milestone.is_some() && other.milestone == feature.milestone)
                .peekable();
            let milestone_done = siblings.peek().is_some()
                && siblings
                    .all(|other| finished(&other.node) || other.progress == Progress::Dropped);
            let owners = touches.get(&feature.node).is_some_and(|touch| touch.owner)
                || decided.contains(&feature.node);
            let touch = touches.get(&feature.node).map_or(as_of, |touch| touch.last);
            ([!dependents_done, !milestone_done, owners], touch, feature)
        })
        .collect();
    candidates.sort_by(|left, right| {
        (left.0, left.1, &left.2.node).cmp(&(right.0, right.1, &right.2.node))
    });
    owed.candidates = candidates
        .into_iter()
        .map(|(signals, touch, feature)| {
            let node = &feature.node;
            let owners = signals[2];
            let age = short_duration(secs_between(touch, as_of));
            let say = if owners {
                format!(
                    "{node} (untouched {age}): leave, or patch it; owner's step: ask via a card to drop it"
                )
            } else {
                format!(
                    "{node} (untouched {age}): drop if obsolete/done elsewhere (progress dropped --node {node} --note <reason>), patch, or start if active"
                )
            };
            Candidate {
                node: node.clone(),
                title: feature.title.clone(),
                owners,
                say,
            }
        })
        .collect();
    owed
}
