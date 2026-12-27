use crate::error::Result;
use crate::model::resource::{refuse, require};
use crate::model::*;

pub fn apply(
    resources: &mut Resources,
    body: &ResourceEvent,
    id: &EventId,
    ts: UtcTime,
    replay: bool,
) -> Result<()> {
    let change = &body.change;
    let session = body.agent.as_ref().map(|a| &a.session);
    change.validate(session.is_none())?;
    let key = &change.meter;
    let record = ChangeRecord {
        id: id.clone(),
        at: ts,
        session: session.cloned(),
        change: change.clone(),
        conflict: false,
    };
    if let Some(row) = resources.get_mut(key) {
        if change.base.as_ref() != Some(&row.revision)
            || (!row.conflicts.is_empty()
                && !matches!(change.action, ResourceAction::Resolve { .. }))
        {
            if !replay {
                return Err(row.out_of_date(session, change));
            }
            if (session.is_some() && session != row.session.as_ref() && change.base.is_some())
                || change
                    .base
                    .as_ref()
                    .is_some_and(|b| !row.history.iter().any(|r| r.id == *b))
            {
                return Err(invalid_resource());
            }
            row.conflicts.push(id.clone());
            row.history.push(ChangeRecord {
                conflict: true,
                ..record
            });
            return Ok(());
        }
        row.update(session, &change.action, ts, replay)?;
        row.revision = id.clone();
        row.history.push(record);
    } else if let ResourceAction::Declare {
        label,
        unit,
        window,
        access,
        capability,
    } = &change.action
        && change.base.is_none()
    {
        resources.insert(
            key.clone(),
            Resource {
                removed: false,
                stale: false,
                overallocated: false,
                revision: id.clone(),
                label: label.clone(),
                unit: unit.clone(),
                window: *window,
                access: access.clone(),
                capability: capability.clone(),
                session: session.cloned(),
                mode: Control::Observe,
                limit: None,
                planned: None,
                actual: None,
                observation: None,
                adjustment: None,
                conflicts: vec![],
                history: vec![record],
            },
        );
    } else {
        return Err(refuse(
            "meter",
            "resource_unknown",
            "This meter is not registered in this project. Declare it without `base`.",
        ));
    }
    Ok(())
}

const FULL: u64 = 100_000;

impl Resource {
    fn out_of_date(
        &self,
        actor: Option<&SessionId>,
        change: &ResourceChange,
    ) -> crate::error::AgendarError {
        if change.base.as_ref() == Some(&self.revision) {
            return refuse(
                "meter",
                "resource_conflict",
                "Conflicting edits of this meter wait for the owner to resolve them.",
            );
        }
        if actor.is_some() && actor != self.session.as_ref() {
            return not_assigned();
        }
        let message = match (&change.base, self.removed) {
            (None, true) => {
                "This meter was removed. Send its latest revision as `base` to restore it."
            }
            (None, false) => {
                "This meter is already registered. Send its latest revision as `base` to edit it."
            }
            (Some(_), _) => {
                "The meter changed since this `base`. Refresh, then use its latest revision."
            }
        };
        refuse("base", "resource_base", message)
    }

    fn editable(&self, owner: bool) -> Result<()> {
        let decided = self.history.iter().any(|record| {
            record.session.is_none()
                && !record.conflict
                && matches!(
                    record.change.action,
                    ResourceAction::Grant { .. } | ResourceAction::Allocate { .. }
                )
        });
        require(
            owner || !decided,
            "action/kind",
            "resource_owner_only",
            "The owner has set a grant or plan here, so only the owner edits or removes it. Ask the owner.",
        )
    }

    fn clear(&mut self) {
        self.observation = None;
        self.end_period();
    }

    fn end_period(&mut self) {
        self.actual = None;
        self.limit = None;
        self.planned = None;
        self.mode = Control::Observe;
        self.adjustment = None;
    }

    fn update(
        &mut self,
        actor: Option<&SessionId>,
        action: &ResourceAction,
        ts: UtcTime,
        replay: bool,
    ) -> Result<()> {
        use ResourceAction::*;
        let owner = actor.is_none();
        if !owner && actor != self.session.as_ref() {
            return Err(not_assigned());
        }
        if self.removed && !matches!(action, Declare { .. } | Resolve { .. }) {
            return Err(refuse(
                "meter",
                "resource_removed",
                "This meter was removed. Declare it again to restore it.",
            ));
        }
        let max = if self.unit == "%" || (self.is_percent() && !replay) {
            FULL
        } else {
            9_007_199_254_740_991
        };
        let within = |amount: u64, field: &str| {
            require(
                amount <= max,
                field,
                "resource_amount",
                format!("The amount is over the limit of {max} thousandths."),
            )
        };
        let past = |at: UtcTime| {
            require(
                at <= ts,
                "action/at",
                "resource_time",
                "`at` is in the future.",
            )
        };
        let lifetime = self.window == Window::Lifetime;
        let reset = self.observation.as_ref().and_then(|o| o.reset);
        let current = || {
            require(
                reset.is_none_or(|end| end > ts),
                "action",
                "resource_expired",
                "This window has reset. Record a new reading first.",
            )
        };
        let started = || {
            require(
                lifetime || reset.is_some(),
                "action",
                "resource_reading_needed",
                "Record a reading with its `reset` first.",
            )
        };
        match action {
            Declare {
                label,
                unit,
                window,
                access,
                capability,
            } => {
                self.editable(owner)?;
                if unit != &self.unit || window != &self.window {
                    self.clear();
                }
                self.label.clone_from(label);
                self.unit.clone_from(unit);
                self.window = *window;
                self.access.clone_from(access);
                self.capability.clone_from(capability);
                self.removed = false;
            }
            Remove {} => {
                self.editable(owner)?;
                self.clear();
                self.removed = true;
            }
            Observe {
                remaining,
                source,
                at,
                reset: next,
                confidence,
            } => {
                within(*remaining, "action/remaining")?;
                past(*at)?;
                if lifetime {
                    require(
                        next.is_none(),
                        "action/reset",
                        "resource_reset",
                        "A lifetime meter takes no `reset`.",
                    )?;
                } else {
                    require(
                        next.is_some() || (self.is_percent() && *remaining == FULL),
                        "action/reset",
                        "resource_reset",
                        "`reset` is required for a five_hours or week meter, except for an unused percentage window at 100000.",
                    )?;
                }
                require(
                    self.observation.as_ref().is_none_or(|o| o.at < *at),
                    "action/at",
                    "resource_time",
                    "A reading at this time or later is already recorded.",
                )?;
                require(
                    reset.is_none_or(|old| match next {
                        Some(next) => old <= *next,
                        None => old <= *at,
                    }),
                    "action/reset",
                    "resource_reset",
                    "The recorded window has not reset yet.",
                )?;
                let same = self.observation.as_ref().filter(|o| o.reset == *next);
                let delta = same
                    .filter(|o| {
                        o.confidence == ReadingConfidence::Measured
                            && *confidence == ReadingConfidence::Measured
                    })
                    .and_then(|o| o.remaining.checked_sub(*remaining));
                if same.is_none() && self.observation.is_some() {
                    self.end_period();
                }
                self.observation = Some(Observation {
                    remaining: *remaining,
                    at: *at,
                    reset: *next,
                    source: source.clone(),
                    confidence: *confidence,
                    unassigned_delta: delta,
                });
            }
            Grant {
                mode,
                limit,
                session,
            } => {
                within(*limit, "action/limit")?;
                current()?;
                started()?;
                require(
                    self.planned.is_none_or(|p| p <= *limit),
                    "action/limit",
                    "resource_amount",
                    "The limit is below the current plan.",
                )?;
                self.mode = *mode;
                self.limit = Some(*limit);
                self.session.clone_from(session);
                self.adjustment = Some(Adjustment::Saved);
            }
            Allocate { .. } | Release {} => {
                require(
                    owner || matches!(self.mode, Control::Adaptive | Control::Delegated),
                    "action/kind",
                    "resource_owner_only",
                    "This mode does not let the agent change the plan. Ask the owner.",
                )?;
                let planned = if let Allocate { planned } = action {
                    *planned
                } else {
                    0
                };
                current()?;
                require(
                    self.limit.is_some_and(|l| planned <= l),
                    "action/planned",
                    "resource_amount",
                    "The plan needs a grant and cannot pass its limit. Ask the owner.",
                )?;
                self.planned = Some(planned);
                if owner {
                    self.adjustment = Some(Adjustment::Saved);
                }
            }
            Consume { total, at, .. } => {
                within(*total, "action/total")?;
                past(*at)?;
                current()?;
                started()?;
                require(
                    self.actual.is_none_or(|v| *total >= v),
                    "action/total",
                    "resource_amount",
                    "`total` is cumulative and cannot go down.",
                )?;
                require(
                    lifetime || self.observation.as_ref().is_some_and(|o| *at >= o.at),
                    "action/at",
                    "resource_time",
                    "`at` is before the latest reading.",
                )?;
                self.actual = Some(*total);
            }
            Receipt { status } => {
                require(
                    matches!(
                        self.adjustment,
                        Some(Adjustment::Saved | Adjustment::Received)
                    ),
                    "action/kind",
                    "resource_receipt",
                    "No owner change waits for a receipt.",
                )?;
                self.adjustment = Some(*status);
            }
            Resolve { conflict } => {
                require(
                    self.conflicts.contains(conflict),
                    "action/conflict",
                    "resource_conflict",
                    "That conflict is not open.",
                )?;
                self.conflicts.retain(|id| id != conflict);
            }
        }
        Ok(())
    }
}

fn not_assigned() -> crate::error::AgendarError {
    refuse(
        "meter",
        "resource_not_assigned",
        "This meter is registered and not assigned to your session. Ask the owner to assign it.",
    )
}

pub(super) fn availability(
    projects: &mut std::collections::BTreeMap<ProjectSlug, ProjectState>,
    now: UtcTime,
) {
    let mut groups = std::collections::BTreeMap::new();
    let key = |meter: &String, r: &Resource| {
        (
            meter.clone(),
            r.unit.clone(),
            r.window,
            r.observation.as_ref().and_then(|o| o.reset),
        )
    };
    for p in projects.values_mut() {
        for (meter, row) in &mut p.resources {
            row.stale = row.observation.as_ref().is_some_and(|o| {
                o.reset.is_some_and(|t| t <= now) || now.millis() - o.at.millis() > 86_400_000
            });
            if row.stale {
                continue;
            }
            let (planned, latest) = groups
                .entry(key(meter, row))
                .or_insert((0u64, None::<(UtcTime, u64)>));
            *planned = planned.saturating_add(
                row.planned
                    .unwrap_or_default()
                    .saturating_sub(row.actual.unwrap_or_default()),
            );
            if let Some(o) = &row.observation
                && o.confidence == ReadingConfidence::Measured
                && latest.is_none_or(|(at, _)| at < o.at)
            {
                *latest = Some((o.at, o.remaining));
            }
        }
    }
    for p in projects.values_mut() {
        for (meter, row) in &mut p.resources {
            row.overallocated = groups.get(&key(meter, row)).is_some_and(|(total, latest)| {
                latest.is_some_and(|(_, remaining)| *total > remaining)
            });
        }
    }
}
