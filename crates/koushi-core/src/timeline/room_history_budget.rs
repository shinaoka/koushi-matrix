//! #2614: the app-wide budget of inactive room history kept in memory.
//!
//! Policy lives here; the bytes live in the SDK event cache. Every signed-in
//! account shares one [`RoomHistoryBudget`] whose entries are account-scoped
//! [`TimelineKey`]s, so overlapping room IDs of different accounts never mix.
//!
//! - Only a committed, user-initiated foreground room open admits a room or
//!   refreshes its recency ([`RoomHistoryBudget::admit_foreground`]). Sync,
//!   room-list observation, startup restore, crawls, previews and pagination
//!   never call it.
//! - The displayed room is the foreground and is not counted against the
//!   capacity; the previous foreground becomes the most recent inactive room.
//! - At most `capacity` inactive rooms are retained. A room leaving that set
//!   is evicted: its account's timeline manager releases it in the SDK, which
//!   unloads its resident history (last chunk included) once no subscriber or
//!   pagination still uses it. Work that holds a subscriber or a pagination
//!   pins the payload in the SDK until it ends; it never pins the budget.
//! - Raising the capacity never reloads anything: evicted rooms stay evicted
//!   until the user opens them again.
//!
//! The budget is in-memory only: a restart starts with an empty set.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use koushi_protocol::ids::{AccountKey, TimelineKey, TimelineKind};
use koushi_state::RoomHistorySettings;
use tokio::sync::{mpsc, watch};

use crate::executor;

/// Content-free counters of the budget (no identifiers).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RoomHistoryBudgetDiagnostics {
    /// Configured inactive-room capacity.
    pub capacity: u64,
    /// Inactive rooms currently retained, across every account.
    pub inactive_retained: u64,
    /// Whether a foreground (displayed) room is recorded.
    pub foreground: bool,
    /// Committed user opens admitted.
    pub admissions: u64,
    /// Admissions of a room that was still retained as inactive.
    pub hits: u64,
    /// Admissions of a room that was not retained (never opened, evicted or
    /// opened after a restart).
    pub misses: u64,
    /// Rooms that left the retained set because of capacity.
    pub evictions: u64,
}

#[derive(Debug)]
struct BudgetState {
    capacity: usize,
    foreground: Option<TimelineKey>,
    /// Inactive rooms, most recently departed first; `len() <= capacity`.
    inactive: VecDeque<TimelineKey>,
    admissions: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
    /// The binding generation that currently owns each account's entries. A
    /// replaced session's manager may drop after its successor bound the same
    /// account; its teardown must not wipe the successor's entries.
    owners: HashMap<AccountKey, u64>,
    next_owner: u64,
}

impl BudgetState {
    fn trim(&mut self) {
        while self.inactive.len() > self.capacity {
            self.inactive.pop_back();
            self.evictions += 1;
        }
    }
}

/// Shared, cheaply clonable handle on the app-wide budget.
#[derive(Clone, Debug)]
pub struct RoomHistoryBudget {
    state: Arc<Mutex<BudgetState>>,
    revision: Arc<watch::Sender<u64>>,
}

impl Default for RoomHistoryBudget {
    fn default() -> Self {
        Self::new(RoomHistorySettings::DEFAULT_INACTIVE_ROOM_CAPACITY)
    }
}

fn is_room(key: &TimelineKey) -> bool {
    matches!(key.kind, TimelineKind::Room { .. })
}

impl RoomHistoryBudget {
    pub fn new(capacity: u32) -> Self {
        let capacity = RoomHistorySettings {
            inactive_room_capacity: capacity,
        }
        .canonicalized()
        .inactive_room_capacity as usize;
        Self {
            state: Arc::new(Mutex::new(BudgetState {
                capacity,
                foreground: None,
                inactive: VecDeque::new(),
                admissions: 0,
                hits: 0,
                misses: 0,
                evictions: 0,
                owners: HashMap::new(),
                next_owner: 0,
            })),
            revision: Arc::new(watch::channel(0).0),
        }
    }

    /// The process-wide budget every account runtime shares.
    pub fn global() -> &'static RoomHistoryBudget {
        static GLOBAL: OnceLock<RoomHistoryBudget> = OnceLock::new();
        GLOBAL.get_or_init(RoomHistoryBudget::default)
    }

    fn update<R>(&self, change: impl FnOnce(&mut BudgetState) -> (R, bool)) -> R {
        let (result, changed) = {
            let mut state = self.state.lock().expect("room history budget lock");
            change(&mut state)
        };
        if changed {
            self.revision.send_modify(|revision| *revision += 1);
        }
        result
    }

    /// Apply the setting. A reduction evicts the least recent inactive rooms
    /// now; an increase keeps evicted rooms evicted.
    pub fn set_capacity(&self, capacity: u32) {
        let capacity = RoomHistorySettings {
            inactive_room_capacity: capacity,
        }
        .canonicalized()
        .inactive_room_capacity as usize;
        self.update(|state| {
            if state.capacity == capacity {
                return ((), false);
            }
            state.capacity = capacity;
            state.trim();
            ((), true)
        });
    }

    pub fn capacity(&self) -> u32 {
        self.state
            .lock()
            .expect("room history budget lock")
            .capacity as u32
    }

    /// A committed, user-initiated open of `key` is displayed. Returns whether
    /// it was still retained as inactive (a hit). Re-admitting the current
    /// foreground coalesces and counts nothing.
    pub fn admit_foreground(&self, key: &TimelineKey) -> bool {
        if !is_room(key) {
            return false;
        }
        self.update(|state| Self::admit_locked(state, key))
    }

    /// [`Self::admit_foreground`] from the binding `owner`: refused (`None`)
    /// unless that binding still owns `key`'s account, checked under the same
    /// lock as the admission so a replaced binding's late selection cannot
    /// touch its successor's entries.
    pub(crate) fn admit_foreground_owned(&self, key: &TimelineKey, owner: u64) -> Option<bool> {
        if !is_room(key) {
            return Some(false);
        }
        self.update(|state| {
            if state.owners.get(&key.account_key) != Some(&owner) {
                return (None, false);
            }
            let (hit, changed) = Self::admit_locked(state, key);
            (Some(hit), changed)
        })
    }

    fn admit_locked(state: &mut BudgetState, key: &TimelineKey) -> (bool, bool) {
        if state.foreground.as_ref() == Some(key) {
            return (false, false);
        }
        let position = state.inactive.iter().position(|entry| entry == key);
        let hit = position.is_some();
        if let Some(position) = position {
            state.inactive.remove(position);
        }
        state.admissions += 1;
        if hit {
            state.hits += 1;
        } else {
            state.misses += 1;
        }
        if let Some(previous) = state.foreground.replace(key.clone()) {
            state.inactive.push_front(previous);
        }
        state.trim();
        (hit, true)
    }

    /// The displayed room of `account` was closed without a new room open (no
    /// room displayed, account signed out of the foreground). Its room becomes
    /// the most recent inactive room.
    pub fn clear_foreground(&self, account: &AccountKey) {
        self.update(|state| ((), Self::clear_foreground_locked(state, account)));
    }

    /// [`Self::clear_foreground`] from the binding `owner`; returns `false`
    /// without touching anything unless that binding still owns `account`.
    pub(crate) fn clear_foreground_owned(&self, account: &AccountKey, owner: u64) -> bool {
        self.update(|state| {
            if state.owners.get(account) != Some(&owner) {
                return (false, false);
            }
            (true, Self::clear_foreground_locked(state, account))
        })
    }

    fn clear_foreground_locked(state: &mut BudgetState, account: &AccountKey) -> bool {
        if state
            .foreground
            .as_ref()
            .is_none_or(|key| &key.account_key != account)
        {
            return false;
        }
        if let Some(previous) = state.foreground.take() {
            state.inactive.push_front(previous);
        }
        state.trim();
        true
    }

    /// Room left, invite declined or room otherwise gone for this account.
    pub fn forget_room(&self, key: &TimelineKey) {
        self.update(|state| ((), Self::forget_room_locked(state, key)));
    }

    /// [`Self::forget_room`] from the binding `owner`; returns `false`
    /// without touching anything unless that binding still owns `key`'s
    /// account.
    pub(crate) fn forget_room_owned(&self, key: &TimelineKey, owner: u64) -> bool {
        self.update(|state| {
            if state.owners.get(&key.account_key) != Some(&owner) {
                return (false, false);
            }
            (true, Self::forget_room_locked(state, key))
        })
    }

    fn forget_room_locked(state: &mut BudgetState, key: &TimelineKey) -> bool {
        let before = state.inactive.len();
        state.inactive.retain(|entry| entry != key);
        let mut changed = before != state.inactive.len();
        if state.foreground.as_ref() == Some(key) {
            state.foreground = None;
            changed = true;
        }
        changed
    }

    /// A new account binding (session start or replacement) takes ownership
    /// of `account`'s entries. Returns its generation for
    /// [`Self::forget_account_owned`].
    pub(crate) fn claim_account(&self, account: &AccountKey) -> u64 {
        let mut state = self.state.lock().expect("room history budget lock");
        state.next_owner += 1;
        let owner = state.next_owner;
        state.owners.insert(account.clone(), owner);
        owner
    }

    /// Teardown of the binding `owner`: forget `account` only while that
    /// binding still owns it, so a replaced session's late teardown leaves its
    /// successor's entries alone. Returns whether it forgot the account.
    pub(crate) fn forget_account_owned(&self, account: &AccountKey, owner: u64) -> bool {
        self.update(|state| {
            if state.owners.get(account) != Some(&owner) {
                return (false, false);
            }
            state.owners.remove(account);
            (true, Self::forget_account_entries(state, account))
        })
    }

    /// Logout, account removal or session replacement.
    pub fn forget_account(&self, account: &AccountKey) {
        self.update(|state| {
            state.owners.remove(account);
            ((), Self::forget_account_entries(state, account))
        });
    }

    fn forget_account_entries(state: &mut BudgetState, account: &AccountKey) -> bool {
        let before = state.inactive.len();
        state.inactive.retain(|entry| &entry.account_key != account);
        let mut changed = before != state.inactive.len();
        if state
            .foreground
            .as_ref()
            .is_some_and(|key| &key.account_key == account)
        {
            state.foreground = None;
            changed = true;
        }
        changed
    }

    /// Room IDs of `account` whose history the SDK must keep: its foreground
    /// room, if any, and its retained inactive rooms.
    pub fn retained_rooms(&self, account: &AccountKey) -> BTreeSet<String> {
        let state = self.state.lock().expect("room history budget lock");
        state
            .foreground
            .iter()
            .chain(state.inactive.iter())
            .filter(|key| &key.account_key == account)
            .map(|key| key.room_id().to_owned())
            .collect()
    }

    /// Whether `key` is the displayed room the budget holds outside the
    /// inactive LRU (test and diagnostics only).
    pub fn is_foreground(&self, key: &TimelineKey) -> bool {
        let state = self.state.lock().expect("room history budget lock");
        state.foreground.as_ref() == Some(key)
    }

    /// Retained inactive keys, most recent first (test and diagnostics only).
    pub fn inactive_keys(&self) -> Vec<TimelineKey> {
        let state = self.state.lock().expect("room history budget lock");
        state.inactive.iter().cloned().collect()
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }

    pub fn diagnostics(&self) -> RoomHistoryBudgetDiagnostics {
        let state = self.state.lock().expect("room history budget lock");
        RoomHistoryBudgetDiagnostics {
            capacity: state.capacity as u64,
            inactive_retained: state.inactive.len() as u64,
            foreground: state.foreground.is_some(),
            admissions: state.admissions,
            hits: state.hits,
            misses: state.misses,
            evictions: state.evictions,
        }
    }
}

/// One `(room, retained)` change for the SDK.
type RetentionChange = (matrix_sdk::ruma::OwnedRoomId, bool);

/// Per-account bridge from the shared budget to one client's event cache.
///
/// Owned by the account's timeline manager. SDK calls run on one serial
/// worker task, so the manager loop never awaits store I/O and successive
/// reconciliations apply in order.
pub(crate) struct AccountRoomHistory {
    budget: RoomHistoryBudget,
    revision: watch::Receiver<u64>,
    /// The bound account and the budget generation that owns it.
    account: Option<(AccountKey, u64)>,
    applied: BTreeSet<String>,
    worker: Option<(
        mpsc::UnboundedSender<RetentionChange>,
        executor::JoinHandle<()>,
    )>,
}

impl Drop for AccountRoomHistory {
    fn drop(&mut self) {
        if let Some((_, task)) = self.worker.take() {
            task.abort();
        }
    }
}

impl AccountRoomHistory {
    pub(crate) fn new(budget: RoomHistoryBudget) -> Self {
        let revision = budget.subscribe();
        Self {
            budget,
            revision,
            account: None,
            applied: BTreeSet::new(),
            worker: None,
        }
    }

    pub(crate) fn budget(&self) -> &RoomHistoryBudget {
        &self.budget
    }

    /// Bind the account's client: enable the SDK unload policy (which unloads
    /// every idle unretained room now) and start the serial worker.
    ///
    /// The manager binds once, at spawn. A rebind first releases every flag
    /// the previous binding applied and lets its worker drain them before it
    /// exits, so a previous client keeps no stale retain flag.
    pub(crate) fn bind(&mut self, account: AccountKey, client: matrix_sdk::Client) {
        if let Some((tx, _previous)) = self.worker.take() {
            for room in std::mem::take(&mut self.applied) {
                if let Ok(room_id) = room.parse() {
                    let _ = tx.send((room_id, false));
                }
            }
            // Dropping the sender ends the previous worker after it drained
            // the releases; it is not aborted.
        }
        let owner = self.budget.claim_account(&account);
        self.account = Some((account, owner));
        self.applied.clear();
        let (tx, mut rx) = mpsc::unbounded_channel::<RetentionChange>();
        let task = executor::spawn(async move {
            let Some(event_cache) = client.event_cache() else {
                return;
            };
            let _ = event_cache.set_unload_unretained_room_history(true).await;
            while let Some((room_id, retained)) = rx.recv().await {
                let _ = event_cache
                    .set_room_history_retained(&room_id, retained)
                    .await;
            }
        });
        self.worker = Some((tx, task));
        self.reconcile();
    }

    /// Wait for a budget change (pending forever when the budget is gone).
    pub(crate) async fn changed(&mut self) {
        if self.revision.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Bring the SDK's retained flags of this account in line with the budget.
    /// Retains are sent before releases, so a room moving between accounts'
    /// views never loses a resident window it is about to need.
    pub(crate) fn reconcile(&mut self) {
        self.revision.borrow_and_update();
        let (Some(account), Some((tx, _))) = (&self.account, &self.worker) else {
            return;
        };
        let desired = self.budget.retained_rooms(&account.0);
        let mut changes = Vec::new();
        for room in desired.difference(&self.applied) {
            if let Ok(room_id) = room.parse() {
                changes.push((room_id, true));
            }
        }
        for room in self.applied.difference(&desired) {
            if let Ok(room_id) = room.parse() {
                changes.push((room_id, false));
            }
        }
        for change in changes {
            let _ = tx.send(change);
        }
        self.applied = desired;
    }

    /// The SDK may have created this room's cache after its retain flag was
    /// sent (a fresh open); re-send it once the room's timeline exists.
    pub(crate) fn refresh_room(&mut self, room_id: &str) {
        let (Some((tx, _)), true) = (&self.worker, self.applied.contains(room_id)) else {
            return;
        };
        if let Ok(room_id) = room_id.parse() {
            let _ = tx.send((room_id, true));
        }
    }

    /// A committed, user-initiated open of `key` by this binding. Refused
    /// (`None`) when `key` is not of the bound account or a newer binding
    /// (a replacement session) owns that account now.
    pub(crate) fn admit_foreground(&self, key: &TimelineKey) -> Option<bool> {
        let (account, owner) = self.account.as_ref()?;
        if &key.account_key != account {
            return None;
        }
        self.budget.admit_foreground_owned(key, *owner)
    }

    /// No room of this account is displayed any more. Refused when a newer
    /// binding owns the account.
    pub(crate) fn clear_foreground(&self) -> bool {
        self.account
            .as_ref()
            .is_some_and(|(account, owner)| self.budget.clear_foreground_owned(account, *owner))
    }

    /// This account left or declined `room_id`: it leaves the budget now.
    /// Refused when a newer binding owns the account.
    pub(crate) fn forget_room(&self, room_id: &str) -> bool {
        self.account.as_ref().is_some_and(|(account, owner)| {
            self.budget
                .forget_room_owned(&TimelineKey::room(account.clone(), room_id), *owner)
        })
    }

    /// Test-only: own `account` in the budget without a client (no SDK
    /// worker; the budget wiring is observable through [`Self::budget`]).
    #[cfg(test)]
    pub(crate) fn bind_account_for_testing(&mut self, account: AccountKey) {
        let owner = self.budget.claim_account(&account);
        self.account = Some((account, owner));
    }

    /// Forget this account in the shared budget (session teardown), unless a
    /// newer binding of the same account (a replacement session) owns it now.
    pub(crate) fn forget_account(&mut self) {
        if let Some((account, owner)) = self.account.take() {
            self.budget.forget_account_owned(&account, owner);
        }
        self.applied.clear();
    }
}

/// Map of account-scoped keys to their recency, exposed for tests.
#[cfg(test)]
pub(crate) fn recency(budget: &RoomHistoryBudget) -> std::collections::HashMap<TimelineKey, usize> {
    budget
        .inactive_keys()
        .into_iter()
        .enumerate()
        .map(|(index, key)| (key, index))
        .collect()
}

#[cfg(test)]
#[path = "room_history_budget/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "room_history_budget/sync_update_reads_tests.rs"]
mod sync_update_reads_tests;
