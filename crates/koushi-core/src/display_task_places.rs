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
//!
//! A session end does not forget the ledger's started tasks: the ended
//! ledger's tasks that are still unsettled are carried here as retiring tasks
//! until each reports, so a re-login of the same account shares the counter
//! with them and the unsettled cap holds across a logout and login.
//!
//! The process keeps a counter per account only while something references
//! it (a service, a running external task or a carried task); the last
//! reference removes the account's entry.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

use tokio::sync::{Notify, watch};

use crate::display_demand::{DISPLAY_TASKS_ACTIVE_MAX, DISPLAY_TASKS_UNSETTLED_MAX};

#[derive(Debug, Default)]
struct PlacesState {
    ledger_active: usize,
    ledger_unsettled: usize,
    external: usize,
    /// Started tasks of ended sessions' ledgers, still unsettled. They were
    /// cancelled at the session end, so they count as retiring: against the
    /// unsettled cap only, as they did in their ledger.
    carried: usize,
}

impl PlacesState {
    fn admits(&self, active: usize, unsettled: usize) -> bool {
        active + self.external < DISPLAY_TASKS_ACTIVE_MAX
            && unsettled + self.external + self.carried < DISPLAY_TASKS_UNSETTLED_MAX
    }
}

/// The shared display task counter of one account.
#[derive(Debug)]
pub struct DisplayTaskPlaces {
    /// The account whose process-wide entry this is (`None` when unregistered).
    account: Option<String>,
    state: Mutex<PlacesState>,
    /// Wakes external tasks waiting for a place.
    freed: Notify,
    /// The external task count, watched by the display demand service so its
    /// deferred demand starts when an external task settles.
    external: watch::Sender<usize>,
}

impl Default for DisplayTaskPlaces {
    fn default() -> Self {
        Self::new(None)
    }
}

impl DisplayTaskPlaces {
    fn new(account: Option<String>) -> Self {
        Self {
            account,
            state: Mutex::new(PlacesState::default()),
            freed: Notify::new(),
            external: watch::Sender::new(0),
        }
    }
}

/// The live counter of each account. An entry is weak: the counter lives
/// while something references it, and its drop removes the entry.
static ACCOUNT_PLACES: LazyLock<Mutex<HashMap<String, Weak<DisplayTaskPlaces>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn account_places() -> std::sync::MutexGuard<'static, HashMap<String, Weak<DisplayTaskPlaces>>> {
    ACCOUNT_PLACES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl DisplayTaskPlaces {
    /// The counter of the account `user_id` (one per account per process
    /// while it is referenced).
    pub fn for_account(user_id: &str) -> Arc<Self> {
        let mut accounts = account_places();
        if let Some(places) = accounts.get(user_id).and_then(Weak::upgrade) {
            return places;
        }
        let places = Arc::new(Self::new(Some(user_id.to_owned())));
        accounts.insert(user_id.to_owned(), Arc::downgrade(&places));
        places
    }

    /// Whether the process keeps a counter for `user_id`.
    #[cfg(test)]
    pub(crate) fn account_registered(user_id: &str) -> bool {
        account_places().contains_key(user_id)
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

    /// A session ended with `unsettled` of its ledger's tasks still running
    /// or retiring: the ledger runs nothing here any more, and those tasks
    /// stay counted as retiring until each settles through
    /// [`settle_carried`](Self::settle_carried).
    pub fn carry_ledger_tasks(&self, unsettled: usize) {
        let freed = {
            let mut state = self.lock();
            let freed = state.ledger_active > 0 || state.ledger_unsettled > unsettled;
            state.ledger_active = 0;
            state.ledger_unsettled = 0;
            state.carried += unsettled;
            freed
        };
        if freed {
            self.freed.notify_waiters();
        }
    }

    /// One carried task of an ended session settled.
    pub fn settle_carried(&self) {
        let external = {
            let mut state = self.lock();
            state.carried = state.carried.saturating_sub(1);
            state.external
        };
        // Wake waiting external tasks, and the services watching the count:
        // their deferred demand may now fit.
        self.external.send_replace(external);
        self.freed.notify_waiters();
    }

    /// Running external tasks plus every ledger task, and every unsettled
    /// task (active, retiring and carried), as the caps count them.
    #[cfg(test)]
    pub(crate) fn totals(&self) -> (usize, usize) {
        let state = self.lock();
        (
            state.ledger_active + state.external,
            state.ledger_unsettled + state.external + state.carried,
        )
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

impl Drop for DisplayTaskPlaces {
    fn drop(&mut self) {
        let Some(account) = &self.account else {
            return;
        };
        // The last reference went: remove the account's entry unless a newer
        // counter of the same account replaced it meanwhile.
        let mut accounts = account_places();
        if accounts
            .get(account)
            .is_some_and(|entry| entry.strong_count() == 0)
        {
            accounts.remove(account);
        }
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

    #[test]
    fn carried_tasks_count_against_the_unsettled_cap_until_they_settle() {
        let places = Arc::new(DisplayTaskPlaces::default());
        places.publish_ledger(2, 3);
        // A session ends with three unsettled ledger tasks.
        places.carry_ledger_tasks(3);
        assert_eq!(places.totals(), (0, 3));
        places.publish_ledger(0, DISPLAY_TASKS_UNSETTLED_MAX - 4);
        let place = places.try_acquire().expect("one unsettled place is free");
        assert!(places.try_acquire().is_none());
        drop(place);
        let mut watched = places.watch_external();
        watched.borrow_and_update();
        places.settle_carried();
        assert!(watched.has_changed().expect("sender lives"));
        assert_eq!(places.totals(), (0, DISPLAY_TASKS_UNSETTLED_MAX - 2));
        places.settle_carried();
        places.settle_carried();
        places.settle_carried();
        assert_eq!(places.totals(), (0, DISPLAY_TASKS_UNSETTLED_MAX - 4));
    }

    #[test]
    fn an_accounts_counter_is_dropped_when_nothing_references_it() {
        let account = "@places-drop:example.invalid";
        let places = DisplayTaskPlaces::for_account(account);
        assert!(Arc::ptr_eq(
            &places,
            &DisplayTaskPlaces::for_account(account)
        ));
        let place = places.try_acquire().expect("free");
        drop(places);
        // A running external task keeps the counter.
        assert!(DisplayTaskPlaces::account_registered(account));
        assert_eq!(DisplayTaskPlaces::for_account(account).external_tasks(), 1);
        drop(place);
        assert!(!DisplayTaskPlaces::account_registered(account));
        // A later login gets a fresh counter.
        assert_eq!(DisplayTaskPlaces::for_account(account).external_tasks(), 0);
        assert!(!DisplayTaskPlaces::account_registered(account));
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
