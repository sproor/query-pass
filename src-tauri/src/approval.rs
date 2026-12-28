//! Questions about agents' statements that wait for the user.
//!
//! What happens to a question is decided here, without any window, so it can be tested. The
//! window only shows the cards.

use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use query_pass_domain::{
    activity::{AgentId, EntryId},
    ports::{ApprovalDesk, ApprovalQuestion},
    profile::ProfileId,
    statement::{Approval, Moment, Permit, Permits},
};
use tokio::{sync::oneshot, time::timeout};

pub const ANSWER_LIMIT: Duration = Duration::from_secs(120);
/// One agent in a loop must neither fill the window nor keep the others out.
pub const WAITING_PER_AGENT: usize = 3;
pub const WAITING: usize = 10;
/// Answered cards keep their places while others wait. Without a limit an agent that asks and
/// cancels again and again would fill the window with them.
const CARDS: usize = 30;
/// A click that was meant for another window must not approve anything.
pub const APPROVE_LOCK: Duration = Duration::from_secs(1);

/// The window with the questions. All calls come without a lock held.
pub trait Screen: Send + Sync {
    /// Called only when there is no window. Returns `false` if it cannot be opened.
    fn open(&self) -> bool;

    /// Tells the user about a new question.
    fn notify(&self, id: EntryId);

    /// This question needs no answer any more.
    fn settled(&self, id: EntryId);

    /// No question is left.
    fn close(&self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardState {
    Waiting,
    Approved,
    /// Approved, and the agent may read on for an hour.
    Allowed,
    /// It waited when its agent was allowed to read on.
    Covered,
    Refused,
    Expired,
    /// The agent has given up.
    Cancelled,
    /// There was no window to show it.
    NotAsked,
}

/// A question as the window shows it. It keeps its place when it is answered, so no other button
/// moves under the mouse.
#[derive(Debug, Clone)]
pub struct Card {
    pub id: EntryId,
    pub question: ApprovalQuestion,
    pub state: CardState,
    /// The connection was changed or deleted since. The query will not run, and what the user
    /// says about the old connection must not last.
    is_outdated: bool,
    asked: Instant,
    /// Goes on while the computer sleeps.
    asked_at: SystemTime,
}

impl Card {
    /// How long the user can still answer.
    pub fn left(&self) -> Duration {
        let slept = SystemTime::now().duration_since(self.asked_at);
        let passed = self.asked.elapsed().max(slept.unwrap_or_default());
        ANSWER_LIMIT.saturating_sub(passed)
    }
}

fn now() -> Moment {
    Moment {
        wall: SystemTime::now(),
        steady: Instant::now(),
    }
}

#[derive(Default)]
struct Cards {
    /// From the moment somebody starts to open it until it is really gone. Several questions can
    /// come at once, and only one of them may open the window.
    has_window: bool,
    /// Agents that the user does not want to be asked about for a while.
    permits: Permits,
    cards: Vec<Card>,
    answers: Vec<(EntryId, oneshot::Sender<Approval>)>,
}

impl Cards {
    fn has_place_for(&self, agent: AgentId) -> bool {
        let waiting = || {
            let cards = self.cards.iter();
            cards.filter(|card| card.state == CardState::Waiting)
        };
        let own = waiting().filter(|card| card.question.agent_id == agent);
        own.count() < WAITING_PER_AGENT && waiting().count() < WAITING && self.cards.len() < CARDS
    }
}

#[derive(Clone, Default)]
pub struct Desk {
    cards: Arc<Mutex<Cards>>,
    screen: Arc<OnceLock<Box<dyn Screen>>>,
}

impl Desk {
    /// The windows exist only after the app has started.
    pub fn use_screen(&self, screen: impl Screen + 'static) {
        // A second one would mean two apps in one process.
        let _ = self.screen.set(Box::new(screen));
    }

    fn lock(&self) -> MutexGuard<'_, Cards> {
        self.cards.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn cards(&self) -> Vec<Card> {
        self.lock().cards.clone()
    }

    pub fn is_waiting(&self) -> bool {
        let is_waiting = |card: &Card| card.state == CardState::Waiting;
        self.lock().cards.iter().any(is_waiting)
    }

    /// The user's answer. Returns `false` if it does not count: the question is not open any
    /// more, or it was approved faster than anybody can read.
    pub fn answer(&self, id: EntryId, approve: bool) -> bool {
        let state = if approve {
            CardState::Approved
        } else {
            CardState::Refused
        };
        self.can_be_answered(id, approve) && self.settle(id, state)
    }

    /// Approves the question, and for an hour everything else that this agent asks on the same
    /// connection, also what waits already. Returns `false` if the answer does not count. Then
    /// there is no permit either.
    pub fn allow(&self, id: EntryId) -> bool {
        if !self.can_be_answered(id, true) || !self.settle(id, CardState::Allowed) {
            return false;
        }
        let covered: Vec<_> = {
            let cards = self.lock();
            let Cards { permits, cards, .. } = &*cards;
            let waiting = cards.iter().filter(|card| {
                let question = &card.question;
                card.state == CardState::Waiting
                    && permits.cover(question.agent_id, &question.request, now())
            });
            waiting.map(|card| card.id).collect()
        };
        for id in covered {
            self.settle(id, CardState::Covered);
        }
        true
    }

    fn can_be_answered(&self, id: EntryId, approve: bool) -> bool {
        let cards = self.lock();
        let card = cards.cards.iter().find(|card| card.id == id);
        card.is_some_and(|card| {
            let is_too_fast = approve && card.asked.elapsed() < APPROVE_LOCK;
            !card.left().is_zero() && !is_too_fast
        })
    }

    /// Permits to read without a question, with the time that each of them still lasts.
    pub fn permits(&self) -> Vec<(Permit, Duration)> {
        let now = now();
        let mut cards = self.lock();
        let valid = cards.permits.valid(now).iter();
        let valid = valid.filter_map(|permit| Some((permit.clone(), permit.left(now)?)));
        valid.collect()
    }

    /// From now on every agent has to ask again.
    pub fn withdraw_permits(&self) {
        self.lock().permits.withdraw_all();
        tracing::info!("every agent has to ask again");
    }

    /// The agent has disconnected. Returns whether it had a permit.
    pub fn forget_agent(&self, agent: AgentId) -> bool {
        self.lock().permits.forget_agent(agent)
    }

    /// The connection was changed or deleted. Returns whether there was a permit for it.
    pub fn forget_connection(&self, id: &ProfileId) -> bool {
        let mut cards = self.lock();
        for card in &mut cards.cards {
            card.is_outdated |= card.question.request.connection().id() == id;
        }
        cards.permits.forget_connection(id)
    }

    /// The user has closed the window, or the app ends.
    pub fn refuse_all(&self) {
        self.settle_all(CardState::Refused);
    }

    fn settle_all(&self, state: CardState) {
        let waiting: Vec<_> = {
            let cards = self.lock();
            let waiting = cards.cards.iter();
            waiting
                .filter(|card| card.state == CardState::Waiting)
                .map(|card| card.id)
                .collect()
        };
        for id in waiting {
            self.settle(id, state);
        }
    }

    /// The window is gone. A question that came while it was closing needs a new one.
    pub fn window_gone(&self) {
        let is_waiting = {
            let mut cards = self.lock();
            cards.has_window = false;
            cards.cards.retain(|card| card.state == CardState::Waiting);
            !cards.cards.is_empty()
        };
        if is_waiting {
            self.open_window();
        }
    }

    /// Opens the window if there is none. Without one no question can be answered.
    fn open_window(&self) {
        let had_window = std::mem::replace(&mut self.lock().has_window, true);
        if had_window || self.screen.get().is_some_and(|screen| screen.open()) {
            return;
        }
        self.lock().has_window = false;
        self.settle_all(CardState::NotAsked);
    }

    /// Ends a waiting question. Returns `false` if it was not waiting.
    fn settle(&self, id: EntryId, state: CardState) -> bool {
        let is_last = {
            let mut cards = self.lock();
            let cards = &mut *cards;
            let card = cards.cards.iter_mut().find(|card| card.id == id);
            let Some(card) = card.filter(|card| card.state == CardState::Waiting) else {
                return false;
            };
            card.state = state;
            if state == CardState::Allowed && !card.is_outdated {
                // Before the agent hears of it: afterwards it can be gone at any time, and then
                // nobody would take the permit back.
                let ApprovalQuestion {
                    agent_id,
                    agent,
                    request,
                    ..
                } = &card.question;
                cards.permits.give(*agent_id, agent, request, now());
                tracing::info!(
                    entry = id.0,
                    agent = agent_id.0,
                    "agent may read without a question"
                );
            }
            let place = cards.answers.iter().position(|(known, _)| *known == id);
            if let Some((_, answer)) = place.map(|place| cards.answers.swap_remove(place)) {
                let approval = match state {
                    CardState::Approved | CardState::Allowed => Approval::Approved,
                    CardState::Covered => Approval::AllowedBefore,
                    CardState::Expired => Approval::Expired,
                    CardState::NotAsked => Approval::NotAsked,
                    _ => Approval::Refused,
                };
                // The agent may have given up in this moment.
                let _ = answer.send(approval);
            }
            let is_waiting = |card: &Card| card.state == CardState::Waiting;
            let is_last = !cards.cards.iter().any(is_waiting);
            if is_last {
                cards.cards.clear();
            }
            is_last
        };
        tracing::info!(entry = id.0, ?state, "question of an agent settled");
        if let Some(screen) = self.screen.get() {
            screen.settled(id);
            if is_last {
                screen.close();
            }
        }
        true
    }
}

/// Takes the question back when nobody waits for the answer any more.
struct Asked<'a> {
    desk: &'a Desk,
    id: EntryId,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        self.desk.settle(self.id, CardState::Cancelled);
    }
}

impl ApprovalDesk for Desk {
    async fn ask(&self, id: EntryId, question: &ApprovalQuestion) -> Approval {
        let (answer, answered) = oneshot::channel();
        {
            let mut cards = self.lock();
            if (cards.permits).allow(question.agent_id, &question.request, now()) {
                return Approval::AllowedBefore;
            }
            if !cards.has_place_for(question.agent_id) {
                tracing::warn!(entry = id.0, "too many questions of agents are waiting");
                return Approval::TooMany;
            }
            cards.cards.push(Card {
                id,
                question: question.clone(),
                state: CardState::Waiting,
                is_outdated: false,
                asked: Instant::now(),
                asked_at: SystemTime::now(),
            });
            cards.answers.push((id, answer));
        }
        let _asked = Asked { desk: self, id };
        self.open_window();
        if let Some(screen) = self.screen.get() {
            screen.notify(id);
            // It can be over already, for example because the user has closed the window.
            let is_over = {
                let cards = self.lock();
                let card = cards.cards.iter().find(|card| card.id == id);
                card.is_none_or(|card| card.state != CardState::Waiting)
            };
            if is_over {
                screen.settled(id);
            }
        }

        match timeout(ANSWER_LIMIT, answered).await {
            Ok(Ok(approval)) => approval,
            Ok(Err(_)) => Approval::Refused,
            Err(_) => {
                self.settle(id, CardState::Expired);
                Approval::Expired
            }
        }
    }
}

#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;
