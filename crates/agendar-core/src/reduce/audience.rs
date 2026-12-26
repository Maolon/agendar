use serde::{Deserialize, Serialize};

use crate::model::{
    DecisionState, Harness, Liveness, MailArtifact, MailHandoffState, MailMessageState,
    MailThreadState, NodePath, Progress, ProjectState, SessionId, SessionRole, UtcTime,
};

const TURN_MS: i64 = 15 * 60 * 1_000;

const AROUND_MS: i64 = 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Yours,
    Offered,
    Inherited,
    Open,
    Taken,
}

impl Route {
    pub const fn tells(self) -> bool {
        matches!(self, Self::Yours | Self::Offered | Self::Inherited)
    }

    pub const fn holds_turn(self) -> bool {
        matches!(self, Self::Yours | Self::Offered)
    }
}

pub struct Audience {
    agents: Vec<SessionId>,
    each: bool,
}

impl Audience {
    pub fn of_thread(state: &ProjectState, thread: &MailThreadState) -> Self {
        let agents = step_holder(state, thread)
            .into_iter()
            .chain(last_agent(thread))
            .chain(&thread.target_session);
        Self {
            agents: distinct(state, agents),
            each: false,
        }
    }

    pub fn of_handoff(
        state: &ProjectState,
        thread: &MailThreadState,
        handoff: &MailHandoffState,
    ) -> Self {
        match &handoff.target_session {
            Some(named) => Self {
                agents: distinct(state, [named]),
                each: false,
            },
            None => Self::of_thread(state, thread),
        }
    }

    pub fn of_answer(state: &ProjectState, decision: &DecisionState) -> Option<Self> {
        let doing = state
            .features
            .get(&decision.node)
            .filter(|feature| feature.progress == Progress::Doing)
            .and_then(|feature| feature.session.as_ref());
        let applied = distinct(state, &decision.applied_sessions);
        let settled = !applied.is_empty() && !decision.pending_pivot;
        let asker = (!settled).then_some(&decision.asked_by);
        let mut agents = distinct(state, doing.into_iter().chain(asker));
        agents.retain(|session| !applied.contains(session));
        (!agents.is_empty()).then_some(Self { agents, each: true })
    }

    pub fn of_verdict(state: &ProjectState, node: &NodePath) -> Self {
        let holder = state
            .features
            .get(node)
            .and_then(|feature| feature.session.as_ref());
        Self {
            agents: distinct(state, holder),
            each: true,
        }
    }

    pub fn expected(&self) -> Option<&SessionId> {
        self.agents.first()
    }

    pub fn includes(&self, session: &SessionId) -> bool {
        self.agents.contains(session)
    }

    pub fn route(
        &self,
        state: &ProjectState,
        session: Option<&SessionId>,
        since: UtcTime,
        now: UtcTime,
    ) -> Route {
        let waited = now.millis() - since.millis();
        let attends = |agent: &SessionId| match liveness(state, agent) {
            Some(Liveness::Live) => true,
            Some(Liveness::Quiet) => self.each || waited < TURN_MS,
            Some(Liveness::Lost) | None => false,
        };
        if let Some(place) =
            session.and_then(|session| self.agents.iter().position(|agent| agent == session))
        {
            return if self.each || !self.agents[..place].iter().any(attends) {
                Route::Yours
            } else {
                Route::Open
            };
        }
        if self.agents.iter().any(attends) {
            return Route::Taken;
        }
        if self
            .stand_in(state, now)
            .is_some_and(|asked| Some(asked) != session)
        {
            return Route::Open;
        }
        if self.agents.is_empty() {
            Route::Offered
        } else {
            Route::Inherited
        }
    }

    fn stand_in<'a>(&self, state: &'a ProjectState, now: UtcTime) -> Option<&'a SessionId> {
        state
            .sessions
            .iter()
            .filter(|(id, session)| {
                session.liveness != Liveness::Lost
                    && now.millis() - session.last_event_ts.millis() < AROUND_MS
                    && session.harness != Harness::Generic
                    && !self.agents.contains(id)
            })
            .min_by_key(|(id, session)| {
                (
                    session.role == SessionRole::Worker,
                    session.liveness != Liveness::Live,
                    *id,
                )
            })
            .map(|(id, _)| id)
    }
}

pub fn waiting_since(message: &MailMessageState) -> UtcTime {
    message.edited_at.unwrap_or(message.created_at)
}

pub fn answer_route(
    state: &ProjectState,
    decision: &DecisionState,
    session: &SessionId,
    now: UtcTime,
) -> Option<Route> {
    let receipt = state.receipts.get(decision.effective_receipt.as_ref()?)?;
    let applied = distinct(state, &decision.applied_sessions);
    if applied.contains(session) {
        return None;
    }
    Some(Audience::of_answer(state, decision)?.route(state, Some(session), receipt.created_at, now))
}

fn distinct<'a>(
    state: &'a ProjectState,
    sessions: impl IntoIterator<Item = &'a SessionId>,
) -> Vec<SessionId> {
    let mut found: Vec<SessionId> = Vec::new();
    for session in sessions {
        let session = current(state, session);
        if !found.contains(session) {
            found.push(session.clone());
        }
    }
    found
}

fn current<'a>(state: &'a ProjectState, session: &'a SessionId) -> &'a SessionId {
    let mut now = session;
    for _ in 0..state.sessions.len() {
        match state
            .sessions
            .get(now)
            .and_then(|found| found.continued_by.as_ref())
        {
            Some(next) => now = next,
            None => break,
        }
    }
    now
}

fn liveness(state: &ProjectState, session: &SessionId) -> Option<Liveness> {
    state.sessions.get(session).map(|found| found.liveness)
}

fn last_agent(thread: &MailThreadState) -> Option<&SessionId> {
    let messages = thread
        .messages
        .iter()
        .map(|message| (message.created_at, &message.author));
    let reactions = thread
        .messages
        .iter()
        .flat_map(|message| &message.reactions)
        .map(|reaction| (reaction.at, &reaction.actor));
    messages
        .chain(reactions)
        .filter_map(|(at, author)| Some((at, &author.agent()?.session)))
        .max_by_key(|(at, _)| *at)
        .map(|(_, session)| session)
}

fn step_holder<'a>(state: &'a ProjectState, thread: &'a MailThreadState) -> Option<&'a SessionId> {
    let decision_nodes = thread
        .messages
        .iter()
        .rev()
        .flat_map(|message| message.artifacts.iter().rev())
        .filter_map(|artifact| match artifact {
            MailArtifact::Decision { ask_id, .. } => {
                state.decisions.get(ask_id).map(|decision| &decision.node)
            }
            _ => None,
        });
    thread
        .node
        .iter()
        .chain(decision_nodes)
        .filter_map(|node| state.features.get(node)?.session.as_ref())
        .map(|session| current(state, session))
        .find(|session| liveness(state, session).is_some_and(|found| found != Liveness::Lost))
}
