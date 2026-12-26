use std::collections::BTreeMap;

use crate::guard::need_revision;
use crate::model::event::{Event, EventPayload, NeedSnoozed};
use crate::model::ids::{ProjectSlug, UtcTime};
use crate::model::state::{
    DecisionLifecycle, DecisionState, NeedsKind, NeedsYouItem, ProjectState,
};

pub const BEFORE_DEFAULT_S: i64 = 15 * 60;

pub fn limit(
    need: &NeedsYouItem,
    decision: Option<&DecisionState>,
    allow_timeouts: bool,
) -> Option<UtcTime> {
    decision
        .filter(|decision| {
            need.kind == NeedsKind::Decide
                && allow_timeouts
                && decision.lifecycle == DecisionLifecycle::Open
        })
        .and_then(|decision| decision.default_at)
        .map(|default_at| default_at.add_seconds(-BEFORE_DEFAULT_S))
}

pub fn limit_in(project: &ProjectState, need: &NeedsYouItem) -> Option<UtcTime> {
    limit(
        need,
        project.decisions.get(&need.source),
        project.policy.value.allow_timeouts,
    )
}

pub fn effective(until: UtcTime, limit: Option<UtcTime>) -> UtcTime {
    limit.map_or(until, |limit| until.min(limit))
}

pub type Snoozes<'a> = BTreeMap<&'a ProjectSlug, BTreeMap<&'a str, &'a NeedSnoozed>>;

pub const fn is_snooze(event: &Event) -> bool {
    matches!(event.payload, EventPayload::NeedSnoozed(_))
}

pub fn latest(ordered: &[Event]) -> Snoozes<'_> {
    let mut snoozes: Snoozes<'_> = BTreeMap::new();
    for event in ordered {
        if let EventPayload::NeedSnoozed(body) = &event.payload {
            snoozes
                .entry(&event.project)
                .or_default()
                .insert(body.need.as_str(), body);
        }
    }
    snoozes
}

pub fn apply(project: &mut ProjectState, snoozes: &Snoozes<'_>, as_of: UtcTime) {
    let Some(snoozes) = snoozes.get(&project.summary.slug) else {
        return;
    };
    let ProjectState {
        needs_you,
        decisions,
        policy,
        ..
    } = project;
    for need in needs_you {
        let Some(snooze) = snoozes.get(need.id.as_str()) else {
            continue;
        };
        let decision = decisions.get(&need.source);
        let until = effective(
            snooze.until,
            limit(need, decision, policy.value.allow_timeouts),
        );
        if until > as_of && snooze.revision == need_revision(need, decision, &policy.revision) {
            need.snoozed_until = Some(until);
        }
    }
}
