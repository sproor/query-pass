//! Reading the rights again for an agent. A large server needs longer than an agent waits, so the
//! work goes on without the agent, and the next question finds its result.

use std::{
    collections::HashMap,
    future::poll_fn,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Poll, Waker},
    time::{Duration, SystemTime},
};

use query_pass_domain::{
    ports::{Background, CatalogStore, Clock, ConnectionStore, RightsReader, SecretStore},
    profile::ProfileId,
};

use crate::connections::Connections;

/// One reading of the rights. `Err` holds the reason for the user.
#[derive(Default)]
pub(super) struct Recheck(Mutex<State>);

#[derive(Default)]
struct State {
    ended: Option<Result<(), String>>,
    waiting: Vec<Waker>,
}

impl Recheck {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, result: Result<(), String>) {
        let mut state = self.state();
        if state.ended.is_none() {
            state.ended = Some(result);
        }
        state.waiting.drain(..).for_each(Waker::wake);
    }

    pub(super) async fn wait(&self) -> Result<(), String> {
        poll_fn(|context| {
            let mut state = self.state();
            if let Some(result) = &state.ended {
                return Poll::Ready(result.clone());
            }
            state.waiting.push(context.waker().clone());
            Poll::Pending
        })
        .await
    }
}

/// Ends the reading also when its work panics or is thrown away.
struct Ends(Arc<Recheck>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0
            .end(Err("reading the structure was interrupted".to_owned()));
    }
}

/// The last reading of each connection, with the time of its start.
#[derive(Default)]
pub(super) struct Rechecks(Mutex<HashMap<ProfileId, (SystemTime, Arc<Recheck>)>>);

impl Rechecks {
    pub(super) fn are_running(&self, ids: &[ProfileId]) -> bool {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut last = ids.iter().filter_map(|id| known.get(id));
        last.any(|(_, recheck)| recheck.state().ended.is_none())
    }

    /// Joins a reading that still runs, or one that has failed less than `pause` ago. Otherwise
    /// it starts a new one.
    pub(super) fn start<S, K, R, T>(
        &self,
        connections: &Connections<S, K, R, T>,
        id: &ProfileId,
        clock: &impl Clock,
        background: &impl Background,
        pause: Duration,
    ) -> Arc<Recheck>
    where
        S: ConnectionStore + CatalogStore + Clone + Send + Sync + 'static,
        K: SecretStore + Clone + Send + Sync + 'static,
        R: RightsReader + Clone + Send + Sync + 'static,
        T: Clone + Send + Sync + 'static,
    {
        let now = clock.now();
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((started, last)) = known.get(id) {
            let is_usable = match &last.state().ended {
                None => true,
                Some(Ok(())) => false,
                Some(Err(_)) => {
                    let passed = now.duration_since(*started);
                    passed.is_ok_and(|passed| passed < pause)
                }
            };
            if is_usable {
                return Arc::clone(last);
            }
        }
        let recheck = Arc::new(Recheck::default());
        known.insert(id.clone(), (now, Arc::clone(&recheck)));
        drop(known);

        let ends = Ends(Arc::clone(&recheck));
        let (connections, id) = (connections.clone(), id.clone());
        background.run(async move {
            let result = connections.check(&id).await;
            if let Err(error) = &result {
                // Its text can hold an address.
                let reason = format!("{error:?}");
                let reason = reason.split(['(', ' ']).next();
                tracing::warn!(connection = %id, reason, "rights were not read again");
            }
            ends.0
                .end(result.map(|_| ()).map_err(|error| error.to_string()));
        });
        recheck
    }
}
