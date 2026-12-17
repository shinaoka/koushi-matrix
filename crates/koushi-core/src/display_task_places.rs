//! #2545 stage 4: the shared display task counter of one account.
//!
//! A display task is any Core fetch, read or rendition job started for row
//! display, whichever path demanded it (state-machine "Display media demand
//! and release", Bounds: Task accounting). Replace demand runs its tasks
//! through the [`DisplayDemandLedger`](crate::display_demand::DisplayDemandLedger);
//! the paths that migrate in stage 5 (the avatar bridge, which carries the
//! row receipt-avatar stack, and link-preview images) take a place here
//! instead. They count only in this task counter: they hold no grant and no
//! pinned bytes.
//!
//! One counter serves an account: a task starts only when the ledger's tasks
//! plus the external tasks are below `DISPLAY_TASKS_ACTIVE_MAX`, and the
//! ledger's unsettled tasks plus the external tasks are below
//! `DISPLAY_TASKS_UNSETTLED_MAX`. The ledger's start is checked and recorded
//! under the same lock as an external start, and its counts drop only when the
//! service publishes them after a step, so the recorded counts never fall
//! below the real ones and the sum never exceeds either cap.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use tokio::sync::{Notify, watch};

use crate::display_demand::{DISPLAY_TASKS_ACTIVE_MAX, DISPLAY_TASKS_UNSETTLED_MAX};

#[derive(Debug, Default)]
struct PlacesState {
    ledger_active: usize,
    ledger_unsettled: usize,
    external: usize,
}

impl PlacesState {
    fn admits(&self, active: usize, unsettled: usize) -> bool {
        active + self.external < DISPLAY_TASKS_ACTIVE_MAX
            && unsettled + self.external < DISPLAY_TASKS_UNSETTLED_MAX
    }
}

/// The shared display task counter of one account.
#[derive(Debug)]
pub struct DisplayTaskPlaces {
    state: Mutex<PlacesState>,
    /// Wakes external tasks waiting for a place.
    freed: Notify,
    /// The external task count, watched by the display demand service so its
    /// deferred demand starts when an external task settles.
    external: watch::Sender<usize>,
}

impl Default for DisplayTaskPlaces {
    fn default() -> Self {
        Self {
            state: Mutex::new(PlacesState::default()),
            freed: Notify::new(),
            external: watch::Sender::new(0),
        }
    }
}

static ACCOUNT_PLACES: LazyLock<Mutex<HashMap<String, Arc<DisplayTaskPlaces>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl DisplayTaskPlaces {
    /// The counter of the account `user_id` (one per account per process).
    pub fn for_account(user_id: &str) -> Arc<Self> {
        let mut accounts = ACCOUNT_PLACES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        accounts
            .entry(user_id.to_owned())
            .or_insert_with(|| Arc::new(Self::default()))
            .clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PlacesState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Running external tasks.
    pub fn external_tasks(&self) -> usize {
        self.lock().external
    }

    /// Watch the external task count.
    pub fn watch_external(&self) -> watch::Receiver<usize> {
        self.external.subscribe()
    }

    /// The ledger asks to start one task while it has `active` running and
    /// `unsettled` started tasks. On success the start is recorded.
    pub fn try_admit_ledger(&self, active: usize, unsettled: usize) -> bool {
        let mut state = self.lock();
        if !state.admits(active, unsettled) {
            return false;
        }
        state.ledger_active = active + 1;
        state.ledger_unsettled = unsettled + 1;
        true
    }

    /// The ledger's counts after a step of the service. A drop frees places
    /// for waiting external tasks.
    pub fn publish_ledger(&self, active: usize, unsettled: usize) {
        let freed = {
            let mut state = self.lock();
            let freed = active < state.ledger_active || unsettled < state.ledger_unsettled;
            state.ledger_active = active;
            state.ledger_unsettled = unsettled;
            freed
        };
        if freed {
            self.freed.notify_waiters();
        }
    }

    /// Start one external task now if a place is free.
    pub fn try_acquire(self: &Arc<Self>) -> Option<DisplayTaskPlace> {
        let mut state = self.lock();
        if !state.admits(state.ledger_active, state.ledger_unsettled) {
            return None;
        }
        state.external += 1;
        let external = state.external;
        drop(state);
        self.external.send_replace(external);
        Some(DisplayTaskPlace {
            places: Arc::clone(self),
        })
    }

    /// Wait for a place and start one external task. The place is released
    /// when the returned guard drops, including when the task is cancelled.
    pub async fn acquire(self: &Arc<Self>) -> DisplayTaskPlace {
        loop {
            let notified = self.freed.notified();
            let mut notified = std::pin::pin!(notified);
            notified.as_mut().enable();
            if let Some(place) = self.try_acquire() {
                return place;
            }
            notified.await;
        }
    }

    fn release_external(&self) {
        let external = {
            let mut state = self.lock();
            state.external = state.external.saturating_sub(1);
            state.external
        };
        self.external.send_replace(external);
        self.freed.notify_waiters();
    }
}

/// One running external display task; dropping it settles the task.
#[derive(Debug)]
pub struct DisplayTaskPlace {
    places: Arc<DisplayTaskPlaces>,
}

impl Drop for DisplayTaskPlace {
    fn drop(&mut self) {
        self.places.release_external();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_and_external_tasks_share_the_active_cap() {
        let places = Arc::new(DisplayTaskPlaces::default());
        for active in 0..DISPLAY_TASKS_ACTIVE_MAX - 2 {
            assert!(places.try_admit_ledger(active, active));
        }
        let first = places.try_acquire().expect("a place is free");
        let second = places.try_acquire().expect("the last place is free");
        assert!(places.try_acquire().is_none());
        assert!(
            !places.try_admit_ledger(DISPLAY_TASKS_ACTIVE_MAX - 2, DISPLAY_TASKS_ACTIVE_MAX - 2)
        );
        drop(first);
        assert_eq!(places.external_tasks(), 1);
        assert!(
            places.try_admit_ledger(DISPLAY_TASKS_ACTIVE_MAX - 2, DISPLAY_TASKS_ACTIVE_MAX - 2)
        );
        assert!(places.try_acquire().is_none());
        drop(second);
        // The ledger's tasks settle: places free for external tasks.
        places.publish_ledger(0, 0);
        let all: Vec<_> = (0..DISPLAY_TASKS_ACTIVE_MAX)
            .map(|_| places.try_acquire().expect("free"))
            .collect();
        assert!(places.try_acquire().is_none());
        assert!(!places.try_admit_ledger(0, 0));
        drop(all);
        assert_eq!(places.external_tasks(), 0);
    }

    #[test]
    fn retiring_ledger_tasks_count_against_the_unsettled_cap() {
        let places = Arc::new(DisplayTaskPlaces::default());
        // Every unsettled place but one is held by retiring ledger tasks.
        places.publish_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 1);
        let place = places.try_acquire().expect("one unsettled place is free");
        assert!(places.try_acquire().is_none());
        assert!(!places.try_admit_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 1));
        drop(place);
        assert!(places.try_admit_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 1));
    }

    #[tokio::test]
    async fn a_waiting_external_task_starts_when_the_ledger_publishes_a_drop() {
        let places = Arc::new(DisplayTaskPlaces::default());
        places.publish_ledger(DISPLAY_TASKS_ACTIVE_MAX, DISPLAY_TASKS_ACTIVE_MAX);
        let waiter = {
            let places = Arc::clone(&places);
            tokio::spawn(async move { places.acquire().await })
        };
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
        places.publish_ledger(DISPLAY_TASKS_ACTIVE_MAX - 1, DISPLAY_TASKS_ACTIVE_MAX - 1);
        let place = waiter.await.expect("the waiter starts");
        assert_eq!(places.external_tasks(), 1);
        let mut watched = places.watch_external();
        drop(place);
        assert_eq!(*watched.borrow_and_update(), 0);
    }
}
