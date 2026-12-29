//! Account-wide priority scheduler for app-owned work that competes for the
//! homeserver.
//!
//! Interactive operations (sends, user-triggered room operations) must never
//! queue behind background history traffic, and background traffic must yield
//! when something more important needs the account. One policy boundary owns
//! that decision so a new caller cannot invent its own gate: callers name a
//! semantic [`AccountWorkKind`], and [`AccountWorkKind::policy`] is the only
//! place priority numbers, concurrency, and batch bounds live.
//!
//! Sync and other SDK-owned essential traffic stay outside this scheduler.
//!
//! One narrow concurrency exception exists (#2323): initial history for the
//! selected, empty main-room timeline ([`AccountWorkKind::InitialRoomHistory`])
//! has its own single foreground slot across accounts, so the room the reader
//! is looking at does not serialize behind an offscreen repair that holds the
//! shared slot. While that foreground demand is queued or running, the next
//! background batch (offscreen repair, crawl, prefetch, maintenance) is
//! deferred; a batch already running finishes and publishes normally.

use crate::executor::Instant;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
use koushi_state::SearchCrawlerSpeed;
use tokio::sync::{Notify, watch};

use crate::executor;

/// Diagnostics source for every scheduler stage.
const DIAGNOSTIC_SOURCE: &str = "core.account_work";

/// Cross-account ceiling on expensive scheduled work in flight.
///
/// History requests and background media fetches share one slot across the
/// account runtimes owned by the desktop manager. `search_crawler.speed` also
/// sets the shared interval between background permits.
const SHARED_WORK_CONCURRENCY: usize = 1;

/// Effective number of media-prefetch fetches this scheduler admits at once:
/// the shared cross-account slot capped by [`AccountWorkKind::MediaPrefetch`]'s
/// own ceiling.
///
/// Published as a QA sizing hook so an in-flight avatar expectation is derived
/// from the documented admission policy instead of a frozen per-account number
/// (#1171). Background media prefetch shares the single shared slot, so at most
/// one avatar fetch reaches the network even though the avatar downloader may
/// hold more tasks active.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub const MEDIA_PREFETCH_INFLIGHT_LIMIT: usize = min_usize(
    SHARED_WORK_CONCURRENCY,
    AccountWorkKind::MediaPrefetch.policy().max_concurrency as usize,
);

#[cfg(any(test, feature = "test-hooks"))]
const fn min_usize(left: usize, right: usize) -> usize {
    if left < right { left } else { right }
}

/// Semantic classification every scheduled or interactive caller submits.
///
/// Call sites name the work, never a number.
///
/// `UserRoomOperation` and `Maintenance` are reserved bands from the #306
/// policy table: they are covered by the policy tests but have no production
/// caller yet, and classifying the remaining heavy app-owned work onto them is
/// tracked as follow-up in the Phase A plan.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccountWorkKind {
    /// Outgoing message/media send, edit, reaction, or redaction.
    MessageSend,
    /// Other user-triggered room operation.
    UserRoomOperation,
    /// Gap repair for a gap intersecting the reported viewport.
    VisibleGapRepair,
    /// Explicit or visible timeline pagination.
    ExplicitPagination,
    /// Initial history for the selected, empty main-room timeline (#2323).
    ///
    /// Admitted through its own foreground slot (at most one across accounts),
    /// not the shared history slot, and defers background admission while it
    /// is queued or running.
    InitialRoomHistory,
    /// Selected-room offscreen or live-edge repair.
    OffscreenGapRepair,
    /// Search history crawling and non-visible history hydration.
    SearchCrawl,
    /// Avatar/media fetches admitted under the shared background-work budget.
    MediaPrefetch,
    /// Housekeeping that may wait for an idle account.
    Maintenance,
}

/// Scheduling class. The three classes match the issue's three scheduling
/// rule sets and decide admission shape, not just ordering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AccountWorkClass {
    /// Never queues; signals worse-priority work to yield.
    Interactive,
    /// User-visible work that may preempt background work and is itself
    /// preemptible, but is never deferred behind an interactive enqueue.
    Foreground,
    /// Bounded account-wide, yields to everything better, and waits for an
    /// active interactive enqueue instead of re-contending immediately.
    Background,
}

/// Policy resolved from a work kind. Priority is only one property: the rest
/// stays explicit so nothing is inferred from the number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AccountWorkPolicy {
    /// Lower is more important.
    pub(crate) priority: u8,
    /// Admission shape.
    pub(crate) class: AccountWorkClass,
    /// Whether better-priority work may ask this work to yield.
    pub(crate) preemptible: bool,
    /// Ceiling on concurrent work of this kind, bounded by
    /// [`SHARED_WORK_CONCURRENCY`].
    pub(crate) max_concurrency: u8,
    /// Events one permit may fetch before yielding and re-entering scheduling.
    pub(crate) batch_limit: u16,
}

impl AccountWorkKind {
    /// The single source of priority bands. Gaps are intentional so later work
    /// kinds can be inserted without renumbering existing ones.
    pub(crate) const fn policy(self) -> AccountWorkPolicy {
        match self {
            Self::MessageSend => AccountWorkPolicy {
                priority: 0,
                class: AccountWorkClass::Interactive,
                preemptible: false,
                max_concurrency: 1,
                batch_limit: 0,
            },
            Self::UserRoomOperation => AccountWorkPolicy {
                priority: 16,
                class: AccountWorkClass::Interactive,
                preemptible: false,
                max_concurrency: 1,
                batch_limit: 0,
            },
            Self::VisibleGapRepair => AccountWorkPolicy {
                priority: 32,
                class: AccountWorkClass::Foreground,
                preemptible: true,
                max_concurrency: 1,
                batch_limit: 64,
            },
            Self::ExplicitPagination => AccountWorkPolicy {
                priority: 40,
                class: AccountWorkClass::Foreground,
                preemptible: true,
                max_concurrency: 1,
                batch_limit: 64,
            },
            Self::InitialRoomHistory => AccountWorkPolicy {
                priority: 36,
                class: AccountWorkClass::Foreground,
                preemptible: false,
                max_concurrency: 1,
                batch_limit: 100,
            },
            Self::OffscreenGapRepair => AccountWorkPolicy {
                priority: 96,
                class: AccountWorkClass::Background,
                preemptible: true,
                max_concurrency: 1,
                batch_limit: 64,
            },
            Self::MediaPrefetch => AccountWorkPolicy {
                priority: 112,
                class: AccountWorkClass::Background,
                preemptible: false,
                max_concurrency: 1,
                batch_limit: 1,
            },
            Self::SearchCrawl => AccountWorkPolicy {
                priority: 128,
                class: AccountWorkClass::Background,
                preemptible: true,
                max_concurrency: 1,
                batch_limit: 64,
            },
            Self::Maintenance => AccountWorkPolicy {
                priority: 192,
                class: AccountWorkClass::Background,
                preemptible: true,
                max_concurrency: 1,
                batch_limit: 32,
            },
        }
    }

    /// Private-data-free diagnostics token.
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::MessageSend => "message_send",
            Self::UserRoomOperation => "user_room_operation",
            Self::VisibleGapRepair => "visible_gap_repair",
            Self::ExplicitPagination => "explicit_pagination",
            Self::InitialRoomHistory => "initial_room_history",
            Self::OffscreenGapRepair => "offscreen_gap_repair",
            Self::SearchCrawl => "search_crawl",
            Self::MediaPrefetch => "media_prefetch",
            Self::Maintenance => "maintenance",
        }
    }

    /// Interactive work is admitted immediately and never queues.
    pub(crate) const fn is_interactive(self) -> bool {
        matches!(self.policy().class, AccountWorkClass::Interactive)
    }

    /// The app-wide search-crawl speed budget covers history indexing and media
    /// prefetch, not unrelated background maintenance or timeline repair.
    const fn uses_shared_background_budget(self) -> bool {
        matches!(self, Self::SearchCrawl | Self::MediaPrefetch)
    }

    /// The selected empty room's initial history owns the foreground slot
    /// instead of the shared history slot (#2323).
    const fn uses_foreground_slot(self) -> bool {
        matches!(self, Self::InitialRoomHistory)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SelectedRoomHistoryClaim {
    room_id: String,
    selection_generation: u64,
}

/// Outcome of waiting for an in-flight gap repair on the same room (#2328).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RoomRepairWaitOutcome {
    /// No gap repair was active for this room.
    NoActiveRepair,
    /// The in-flight gap repair settled while this handle's selection claim
    /// was still current: its rows are committed to the shared event cache.
    Settled,
    /// This room's selection claim was withdrawn before or while waiting,
    /// including after the repair settled but before the waiter observed it.
    Withdrawn,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AccountWorkScheduler {
    inner: Arc<SchedulerInner>,
    account_tab_id: Option<String>,
    /// The manager-wide mention feed directory (#2110); absent for a runtime
    /// started without the account manager.
    mention_registry: Option<Arc<crate::mention_feed::MentionFeedRegistry>>,
    /// Set by the timeline manager on the handle it gives the actor of the
    /// committed room selection (#2323); see [`Self::initial_room_history_kind`].
    selected_room_initial_history: bool,
    /// Selected room + selection generation claim for this handle (#2328).
    /// When set, queued loads and per-round checks withdraw immediately once
    /// the account switches away from this room or generation.
    selected_room_claim: Option<SelectedRoomHistoryClaim>,
    /// Room whose gap repair this handle admits (#2328). Permits acquired
    /// through it are room-tagged and publish a settlement when they drop.
    repair_room_id: Option<String>,
}

#[derive(Debug, Default)]
struct SchedulerInner {
    state: Mutex<SchedulerState>,
    notify: Notify,
    next_id: AtomicU64,
    next_seq: AtomicU64,
    next_selection_generation: AtomicU64,
    /// The account tab on screen, for consumers that must hear of a change
    /// ([`AccountVisibility`]). `None` until a tab was selected.
    shown_account_tab: watch::Sender<Option<String>>,
}

/// Whether one account's tab is the one on screen, and when that changes
/// (#2795). Work that only prepares what a reader would see waits for it.
#[derive(Clone, Debug)]
pub(crate) struct AccountVisibility {
    account_tab_id: Option<String>,
    shown_account_tab: watch::Receiver<Option<String>>,
}

impl AccountVisibility {
    /// A runtime without a tab (the headless QA lane, unit tests) is the only
    /// account there is, so it is always shown.
    pub(crate) fn is_shown(&self) -> bool {
        let Some(account_tab_id) = &self.account_tab_id else {
            return true;
        };
        self.shown_account_tab
            .borrow()
            .as_ref()
            .is_none_or(|shown| shown == account_tab_id)
    }

    /// The next change of the shown tab, which need not concern this account.
    pub(crate) async fn changed(&mut self) {
        if self.shown_account_tab.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Returns once this account is shown.
    pub(crate) async fn shown(mut self) {
        while !self.is_shown() {
            self.changed().await;
        }
    }
}

#[derive(Debug, Default)]
struct SchedulerState {
    active: Vec<ActiveWork>,
    waiting: Vec<WaitingWork>,
    interactive: Vec<InteractiveWork>,
    selected_account_tab_id: Option<String>,
    /// Current committed room selection per account tab (#2328).
    selected_rooms: HashMap<Option<String>, SelectedRoomHistoryClaim>,
    /// Open [`ForegroundDemandGuard`]s: a selected room's initial history
    /// between its bounded rounds (#2323).
    foreground_demand_holds: usize,
    /// Selectors currently parked in
    /// [`AccountWorkScheduler::wait_for_active_room_repair`], keyed by
    /// `(account_tab_id, room_id)` (#2328). Observability only.
    parked_room_repair_waiters: HashMap<(Option<String>, String), usize>,
    search_crawler_speed: SearchCrawlerSpeed,
    last_background_completed: Option<Instant>,
    /// When the last automatic crawl page ended and how long it took (#2645).
    last_crawl_page: Option<(Instant, Duration)>,
}

#[derive(Debug)]
struct ActiveWork {
    id: u64,
    kind: AccountWorkKind,
    account_tab_id: Option<String>,
    room_id: Option<String>,
    priority: u8,
    preemptible: bool,
    cancel: Arc<Notify>,
    /// Set once so a repeatedly re-evaluated queue cannot re-report preemption.
    preempted: bool,
    /// Published when a room gap repair permit drops (#2328), so a concurrent
    /// selection of the same room can wait for settlement and reuse its rows.
    repair_settlement: Option<watch::Sender<bool>>,
}

#[derive(Clone, Debug)]
struct WaitingWork {
    id: u64,
    kind: AccountWorkKind,
    account_tab_id: Option<String>,
    seq: u64,
    /// Requested by the user, so the background budget does not space it.
    manual: bool,
}

#[derive(Debug)]
struct InteractiveWork {
    id: u64,
    kind: AccountWorkKind,
    account_tab_id: Option<String>,
}

/// Held while scheduled work runs. Dropping it releases the slot and wakes
/// waiters, including on panic or timeout.
#[must_use]
pub(crate) struct AccountWorkPermit {
    inner: Arc<SchedulerInner>,
    id: u64,
    kind: AccountWorkKind,
    cancel: Arc<Notify>,
    manual: bool,
    started: Instant,
    repair_settlement: Option<watch::Sender<bool>>,
}

impl AccountWorkPermit {
    /// Resolves when better-priority work needs this slot.
    ///
    /// Cancellation is cooperative and is not a failure: finish the current
    /// bounded batch, keep the checkpoint, release the permit, and re-enter
    /// scheduling later.
    pub(crate) async fn cancelled(&self) {
        self.cancel.notified().await;
    }

    /// Report a cooperative yield before the permit is released.
    pub(crate) fn record_yield(&self, batches: u64, items: u64) {
        record_stage(
            "yielded",
            self.id,
            self.kind,
            None,
            Some(self.started.elapsed().as_millis() as u64),
            Some((batches, items)),
            None,
        );
    }
}

impl Drop for AccountWorkPermit {
    fn drop(&mut self) {
        {
            let mut state = lock_state(&self.inner);
            state.active.retain(|active| active.id != self.id);
            if self.kind.uses_shared_background_budget() {
                state.last_background_completed = Some(Instant::now());
            }
            if self.kind == AccountWorkKind::SearchCrawl && !self.manual {
                state.last_crawl_page = Some((Instant::now(), self.started.elapsed()));
            }
            state.preempt_locked();
        }
        if let Some(settlement) = self.repair_settlement.take() {
            let _ = settlement.send(true);
        }
        self.inner.notify.notify_waiters();
        record_stage(
            "completed",
            self.id,
            self.kind,
            None,
            Some(self.started.elapsed().as_millis() as u64),
            None,
            None,
        );
    }
}

/// Keeps the selected room's initial-history demand registered across its
/// bounded rounds, so the next background batch cannot take the shared slot in
/// the gap between two rounds (#2323). Dropping it wakes deferred work.
#[must_use]
pub(crate) struct ForegroundDemandGuard {
    inner: Arc<SchedulerInner>,
}

impl Drop for ForegroundDemandGuard {
    fn drop(&mut self) {
        {
            let mut state = lock_state(&self.inner);
            state.foreground_demand_holds = state.foreground_demand_holds.saturating_sub(1);
        }
        self.inner.notify.notify_waiters();
    }
}

/// Held across an interactive operation's SDK enqueue.
///
/// Entering asks worse-priority preemptible work to yield; while held, that
/// work is not re-admitted, so a yielding job cannot immediately re-contend.
/// It is intentionally scoped to enqueue, not remote settlement.
#[must_use]
pub(crate) struct InteractiveWorkGuard {
    inner: Arc<SchedulerInner>,
    id: u64,
    kind: AccountWorkKind,
    started: Instant,
}

impl Drop for InteractiveWorkGuard {
    fn drop(&mut self) {
        {
            let mut state = lock_state(&self.inner);
            state.interactive.retain(|entry| entry.id != self.id);
        }
        self.inner.notify.notify_waiters();
        record_stage(
            "completed",
            self.id,
            self.kind,
            None,
            Some(self.started.elapsed().as_millis() as u64),
            None,
            None,
        );
    }
}

impl AccountWorkScheduler {
    pub(crate) fn for_account(&self, account_tab_id: &str) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            account_tab_id: Some(account_tab_id.to_owned()),
            mention_registry: self.mention_registry.clone(),
            selected_room_initial_history: false,
            selected_room_claim: None,
            repair_room_id: None,
        }
    }

    /// The handle a room's gap repair acquires through (#2328): its permits are
    /// tagged with `room_id` so a concurrent selection of the same room can
    /// wait for and reuse the in-flight repair.
    pub(crate) fn for_room_repair(&self, room_id: &str) -> Self {
        Self {
            repair_room_id: Some(room_id.to_owned()),
            ..self.clone()
        }
    }

    /// The handle for the actor of the committed main-room selection: its
    /// empty-timeline hydration admits through the foreground slot (#2323).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn for_selected_room_initial_history(&self) -> Self {
        Self {
            selected_room_initial_history: true,
            selected_room_claim: None,
            ..self.clone()
        }
    }

    /// Record the currently selected room for this account tab and return a
    /// monotonic selection generation (#2328).
    ///
    /// Only a handle bound to the claim this call replaces can be withdrawn by
    /// it: its queued initial-history load or same-room repair wait returns as
    /// withdrawn once woken. `Notify` cannot target those waiters, so replacing
    /// a claim wakes every waiter of the scheduler and each re-checks its own
    /// state under the lock; when this account held no claim there is nothing
    /// to withdraw and nobody is woken.
    pub(crate) fn set_selected_room(&self, room_id: Option<&str>) -> u64 {
        let selection_generation = self
            .inner
            .next_selection_generation
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        let replaced_claim = {
            let mut state = lock_state(&self.inner);
            let replaced = match room_id {
                Some(room_id) => state.selected_rooms.insert(
                    self.account_tab_id.clone(),
                    SelectedRoomHistoryClaim {
                        room_id: room_id.to_owned(),
                        selection_generation,
                    },
                ),
                None => state.selected_rooms.remove(&self.account_tab_id),
            };
            state.preempt_locked();
            replaced.is_some()
        };
        if replaced_claim {
            self.inner.notify.notify_waiters();
        }
        selection_generation
    }

    /// Clear this account's selected-room claim only if it still matches
    /// `(room_id, selection_generation)` so an obsolete build cannot clobber a
    /// newer selection of the same room (#2328).
    pub(crate) fn clear_selected_room_claim(&self, room_id: &str, selection_generation: u64) {
        let changed = {
            let mut state = lock_state(&self.inner);
            if state
                .selected_rooms
                .get(&self.account_tab_id)
                .is_some_and(|claim| {
                    claim.room_id == room_id && claim.selection_generation == selection_generation
                })
            {
                state.selected_rooms.remove(&self.account_tab_id);
                state.preempt_locked();
                true
            } else {
                false
            }
        };
        if changed {
            self.inner.notify.notify_waiters();
        }
    }

    /// Handle bound to one committed main-room selection `(room_id,
    /// selection_generation)` (#2328).
    pub(crate) fn for_selected_room_claim(&self, room_id: &str, selection_generation: u64) -> Self {
        Self {
            selected_room_initial_history: true,
            selected_room_claim: Some(SelectedRoomHistoryClaim {
                room_id: room_id.to_owned(),
                selection_generation,
            }),
            ..self.clone()
        }
    }

    /// Whether this handle's bound room-selection claim is still active.
    /// Unbound handles return `true`.
    pub(crate) fn is_selected_room_claim_current(&self) -> bool {
        let Some(claim) = &self.selected_room_claim else {
            return true;
        };
        lock_state(&self.inner)
            .selected_rooms
            .get(&self.account_tab_id)
            == Some(claim)
    }

    /// Work kind for one bounded initial-history round of an empty room.
    ///
    /// Only a handle the manager flagged for its committed room selection uses
    /// the foreground slot, and only while both its account and its room
    /// selection generation are still current (rechecked before every round);
    /// any other empty room keeps ordinary explicit-pagination admission.
    pub(crate) fn initial_room_history_kind(&self) -> AccountWorkKind {
        if self.selected_room_initial_history
            && self.is_selected_account()
            && self.is_selected_room_claim_current()
        {
            AccountWorkKind::InitialRoomHistory
        } else {
            AccountWorkKind::ExplicitPagination
        }
    }

    pub(crate) fn with_mention_registry(
        mut self,
        registry: Arc<crate::mention_feed::MentionFeedRegistry>,
    ) -> Self {
        self.mention_registry = Some(registry);
        self
    }

    pub(crate) fn mention_registry(&self) -> Option<Arc<crate::mention_feed::MentionFeedRegistry>> {
        self.mention_registry.clone()
    }

    /// Whether this account's tab is the one the app currently shows (#1853).
    ///
    /// This is the scheduler's existing selection, the same one that ranks
    /// background work, not a new signal. A runtime started without the account
    /// manager (the headless QA lane, unit tests) has no tab identity and is the
    /// only account there is, so it counts as selected.
    pub(crate) fn is_selected_account(&self) -> bool {
        let Some(account_tab_id) = self.account_tab_id.as_deref() else {
            return true;
        };
        match lock_state(&self.inner).selected_account_tab_id.as_deref() {
            Some(selected) => selected == account_tab_id,
            None => true,
        }
    }

    pub(crate) fn set_selected_account(&self, account_tab_id: Option<&str>) {
        {
            let mut state = lock_state(&self.inner);
            state.selected_account_tab_id = account_tab_id.map(str::to_owned);
            state.preempt_locked();
        }
        // Shutdown clears the selection; that shows no account.
        if let Some(shown) = account_tab_id {
            self.inner.shown_account_tab.send_if_modified(|current| {
                let changed = current.as_deref() != Some(shown);
                if changed {
                    *current = Some(shown.to_owned());
                }
                changed
            });
        }
        self.inner.notify.notify_waiters();
    }

    pub(crate) fn account_visibility(&self) -> AccountVisibility {
        AccountVisibility {
            account_tab_id: self.account_tab_id.clone(),
            shown_account_tab: self.inner.shown_account_tab.subscribe(),
        }
    }

    /// Apply the app-wide background budget to every account sharing this gate.
    pub(crate) fn set_search_crawler_speed(&self, speed: SearchCrawlerSpeed) {
        let changed = {
            let mut state = lock_state(&self.inner);
            if state.search_crawler_speed == speed {
                false
            } else {
                state.search_crawler_speed = speed;
                true
            }
        };
        if changed {
            self.inner.notify.notify_waiters();
        }
    }

    /// Register foreground initial-history demand for the whole bounded
    /// hydration loop, not only while one round holds its permit (#2323).
    pub(crate) fn hold_foreground_demand(&self) -> ForegroundDemandGuard {
        {
            let mut state = lock_state(&self.inner);
            state.foreground_demand_holds += 1;
            state.preempt_locked();
        }
        ForegroundDemandGuard {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Admit interactive work immediately and ask worse-priority preemptible
    /// work to yield.
    pub(crate) fn begin_interactive(&self, kind: AccountWorkKind) -> InteractiveWorkGuard {
        debug_assert!(
            kind.is_interactive(),
            "begin_interactive requires an interactive work kind"
        );
        let policy = kind.policy();
        let id = self.next_id();
        let (better, worse) = {
            let mut state = lock_state(&self.inner);
            state.interactive.push(InteractiveWork {
                id,
                kind,
                account_tab_id: self.account_tab_id.clone(),
            });
            state.preempt_locked();
            state.active_priority_counts(policy.priority)
        };
        record_stage(
            "started",
            id,
            kind,
            Some(0),
            None,
            None,
            Some((better, worse)),
        );
        InteractiveWorkGuard {
            inner: self.inner.clone(),
            id,
            kind,
            started: Instant::now(),
        }
    }

    /// Wait for a slot for scheduled work.
    ///
    /// Admission requires a free account-wide history slot, room under the
    /// kind's `max_concurrency`, no strictly-better-priority waiter ahead, FIFO
    /// order inside one priority, and no active interactive guard outranking
    /// preemptible work. [`AccountWorkKind::InitialRoomHistory`] instead needs
    /// only the free foreground slot, and background work also waits while
    /// that foreground demand is pending or running (#2323).
    pub(crate) async fn acquire(&self, kind: AccountWorkKind) -> AccountWorkPermit {
        self.acquire_inner(kind, self.repair_room_id.clone(), false, false)
            .await
            .expect("unconditional acquire always returns a permit")
    }

    /// Wait for a slot for one page of a history crawl. Automatic pages are
    /// spaced by the speed setting; one the user asked for is not (#2645).
    pub(crate) async fn acquire_crawl_page(&self, manual: bool) -> AccountWorkPermit {
        self.acquire_inner(AccountWorkKind::SearchCrawl, None, false, manual)
            .await
            .expect("unconditional acquire always returns a permit")
    }

    /// Wait for a slot only while this handle's selected-room claim remains
    /// current (#2328). Returns `None` immediately when the room is deselected
    /// within the same account, removing the waiter and waking deferred work.
    pub(crate) async fn acquire_if_claim_current(
        &self,
        kind: AccountWorkKind,
    ) -> Option<AccountWorkPermit> {
        self.acquire_inner(kind, None, true, false).await
    }

    /// Wait for any in-flight gap repair on `room_id` (within this account) to
    /// drop its scheduler permit so the caller can re-evaluate projected rows
    /// instead of issuing a redundant `/messages` fetch (#2328).
    pub(crate) async fn wait_for_active_room_repair(&self, room_id: &str) -> RoomRepairWaitOutcome {
        let mut settlement_rx = {
            let mut state = lock_state(&self.inner);
            if !self.is_claim_current_locked(&state) {
                return RoomRepairWaitOutcome::Withdrawn;
            }
            let Some(active) = state.active.iter().find(|active| {
                matches!(
                    active.kind,
                    AccountWorkKind::OffscreenGapRepair | AccountWorkKind::VisibleGapRepair
                ) && active.account_tab_id == self.account_tab_id
                    && active.room_id.as_deref() == Some(room_id)
            }) else {
                return RoomRepairWaitOutcome::NoActiveRepair;
            };
            let Some(settlement) = &active.repair_settlement else {
                return RoomRepairWaitOutcome::NoActiveRepair;
            };
            let settlement_rx = settlement.subscribe();
            *state
                .parked_room_repair_waiters
                .entry((self.account_tab_id.clone(), room_id.to_owned()))
                .or_default() += 1;
            settlement_rx
        };
        let _parked = ParkedRoomRepairWaiter {
            inner: Arc::clone(&self.inner),
            key: (self.account_tab_id.clone(), room_id.to_owned()),
        };
        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            // The claim is re-checked before a settlement is reported: the
            // repair can settle and the room be re-selected (claim bumped)
            // before this waiter is polled again, and a stale selection must
            // not proceed as if it still owned the room.
            if !self.is_selected_room_claim_current() {
                return RoomRepairWaitOutcome::Withdrawn;
            }
            if *settlement_rx.borrow_and_update() {
                return RoomRepairWaitOutcome::Settled;
            }
            tokio::select! {
                biased;
                changed = settlement_rx.changed() => {
                    if changed.is_err() {
                        // Every sender is gone, so the repair is over either way.
                        break;
                    }
                }
                _ = notified => {}
            }
        }
        if self.is_selected_room_claim_current() {
            RoomRepairWaitOutcome::Settled
        } else {
            RoomRepairWaitOutcome::Withdrawn
        }
    }

    fn is_claim_current_locked(&self, state: &SchedulerState) -> bool {
        let Some(claim) = &self.selected_room_claim else {
            return true;
        };
        state.selected_rooms.get(&self.account_tab_id) == Some(claim)
    }

    async fn acquire_inner(
        &self,
        kind: AccountWorkKind,
        room_id: Option<String>,
        withdraw_on_stale_claim: bool,
        manual: bool,
    ) -> Option<AccountWorkPermit> {
        debug_assert!(
            !kind.is_interactive(),
            "interactive work must use begin_interactive so it never queues"
        );
        if withdraw_on_stale_claim && !self.is_selected_room_claim_current() {
            return None;
        }
        let policy = kind.policy();
        let id = self.next_id();
        let queued = Instant::now();
        let mut slot = Some(WaitingSlot::enter(
            self.inner.clone(),
            WaitingWork {
                id,
                kind,
                account_tab_id: self.account_tab_id.clone(),
                seq: self.next_seq(),
                manual,
            },
        ));
        record_stage("queued", id, kind, None, None, None, None);

        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let wait_until;
            {
                let mut state = lock_state(&self.inner);
                if withdraw_on_stale_claim && !self.is_claim_current_locked(&state) {
                    drop(state);
                    drop(slot);
                    return None;
                }
                let waiting = slot
                    .as_ref()
                    .map(|slot| &slot.work)
                    .expect("waiting slot is retained until admission");
                let now = Instant::now();
                let rate_limit = state.budget_deadline(waiting);
                if !state.held_by_budget(waiting) && state.can_admit_locked(kind, policy, waiting) {
                    let cancel = Arc::new(Notify::new());
                    let repair_settlement = (room_id.is_some()
                        && matches!(
                            kind,
                            AccountWorkKind::OffscreenGapRepair | AccountWorkKind::VisibleGapRepair
                        ))
                    .then(|| watch::channel(false).0);
                    state.active.push(ActiveWork {
                        id,
                        kind,
                        account_tab_id: self.account_tab_id.clone(),
                        room_id,
                        priority: policy.priority,
                        preemptible: policy.preemptible,
                        cancel: cancel.clone(),
                        preempted: false,
                        repair_settlement: repair_settlement.clone(),
                    });
                    let (better, worse) = state.active_priority_counts(policy.priority);
                    slot.take()
                        .expect("waiting slot is retained until admission")
                        .admit(&mut state);
                    drop(state);
                    record_stage(
                        "started",
                        id,
                        kind,
                        Some(queued.elapsed().as_millis() as u64),
                        None,
                        None,
                        Some((better, worse)),
                    );
                    return Some(AccountWorkPermit {
                        inner: self.inner.clone(),
                        id,
                        kind,
                        cancel,
                        manual,
                        started: Instant::now(),
                        repair_settlement,
                    });
                }
                state.preempt_locked();
                wait_until = rate_limit.filter(|deadline| *deadline > now);
            }
            tokio::select! {
                _ = notified => {}
                _ = async {
                    match wait_until {
                        Some(deadline) => executor::sleep(deadline.saturating_duration_since(Instant::now())).await,
                        None => std::future::pending().await,
                    }
                } => {}
            }
        }
    }

    fn next_id(&self) -> u64 {
        self.inner.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn next_seq(&self) -> u64 {
        self.inner.next_seq.fetch_add(1, Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn active_kinds_for_testing(&self) -> Vec<AccountWorkKind> {
        self.active_kinds()
    }

    #[cfg(test)]
    pub(crate) fn waiting_count_for_testing(&self) -> usize {
        self.waiting_count()
    }

    /// Number of concurrent selectors parked on the in-flight gap repair of
    /// `room_id` in this account (#2328). Test-only ordering barrier: a
    /// replacement actor is at its repair-reuse wait once this reads non-zero.
    #[cfg(test)]
    pub(crate) fn active_room_repair_waiters_for_testing(&self, room_id: &str) -> usize {
        lock_state(&self.inner)
            .parked_room_repair_waiters
            .get(&(self.account_tab_id.clone(), room_id.to_owned()))
            .copied()
            .unwrap_or(0)
    }

    #[cfg(test)]
    fn active_kinds(&self) -> Vec<AccountWorkKind> {
        lock_state(&self.inner)
            .active
            .iter()
            .map(|active| active.kind)
            .collect()
    }

    #[cfg(test)]
    fn waiting_count(&self) -> usize {
        lock_state(&self.inner).waiting.len()
    }
}

impl SchedulerState {
    fn can_admit_locked(
        &self,
        kind: AccountWorkKind,
        policy: AccountWorkPolicy,
        waiting: &WaitingWork,
    ) -> bool {
        if kind.uses_foreground_slot() {
            return self.can_admit_foreground_locked(waiting);
        }
        // #2323: defer the next background batch while the selected room's
        // initial history is pending or running. A batch already admitted
        // keeps its permit until its SDK operation settles.
        if matches!(policy.class, AccountWorkClass::Background) && self.foreground_demand() {
            return false;
        }
        let shared_active = self
            .active
            .iter()
            .filter(|active| !active.kind.uses_foreground_slot())
            .count();
        if shared_active >= SHARED_WORK_CONCURRENCY {
            return false;
        }
        let same_kind = self
            .active
            .iter()
            .filter(|active| active.kind == kind)
            .count();
        if same_kind >= usize::from(policy.max_concurrency) {
            return false;
        }
        let waiting_rank = work_rank(
            self.selected_account_tab_id.as_deref(),
            waiting.kind,
            waiting.account_tab_id.as_deref(),
        );
        let outranked = self.waiting.iter().any(|other| {
            if other.id == waiting.id
                || self.held_by_budget(other)
                || other.kind.uses_foreground_slot()
            {
                return false;
            }
            let other_rank = work_rank(
                self.selected_account_tab_id.as_deref(),
                other.kind,
                other.account_tab_id.as_deref(),
            );
            other_rank < waiting_rank || (other_rank == waiting_rank && other.seq < waiting.seq)
        });
        if outranked {
            return false;
        }
        // An interactive enqueue is short-lived. Background work waits for it
        // instead of re-contending right after yielding; foreground work is
        // user-visible too and is never deferred behind it.
        if matches!(policy.class, AccountWorkClass::Background)
            && self.interactive.iter().any(|entry| {
                work_rank(
                    self.selected_account_tab_id.as_deref(),
                    entry.kind,
                    entry.account_tab_id.as_deref(),
                ) < waiting_rank
            })
        {
            return false;
        }
        true
    }

    /// The foreground slot admits one initial-history load across accounts.
    /// Among waiters, the selected account's newest request wins: an older
    /// request belongs to a selection the reader already left (#2323).
    fn can_admit_foreground_locked(&self, waiting: &WaitingWork) -> bool {
        if self
            .active
            .iter()
            .any(|active| active.kind.uses_foreground_slot())
        {
            return false;
        }
        let key = |work: &WaitingWork| {
            let selected = self.selected_account_tab_id.is_none()
                || work.account_tab_id == self.selected_account_tab_id;
            (selected, work.seq)
        };
        let waiting_key = key(waiting);
        !self.waiting.iter().any(|other| {
            other.id != waiting.id && other.kind.uses_foreground_slot() && key(other) > waiting_key
        })
    }

    /// Whether the selected room's initial history is queued, running, or
    /// between its rounds.
    fn foreground_demand(&self) -> bool {
        self.foreground_demand_holds > 0
            || self
                .waiting
                .iter()
                .any(|waiting| waiting.kind.uses_foreground_slot())
            || self
                .active
                .iter()
                .any(|active| active.kind.uses_foreground_slot())
    }

    /// Ask active preemptible work to yield for the best pending work rank.
    ///
    /// Foreground-slot demand does not compete for the shared slot, so it asks
    /// only active preemptible background work to yield after its current
    /// batch (#2323).
    fn preempt_locked(&mut self) {
        let foreground_demand = self.foreground_demand();
        let Some(best_pending) =
            self.best_pending_rank()
                .or(foreground_demand.then_some((u8::MAX, u8::MAX, u8::MAX)))
        else {
            return;
        };
        let selected_account_tab_id = self.selected_account_tab_id.clone();
        for active in &mut self.active {
            let active_rank = work_rank(
                selected_account_tab_id.as_deref(),
                active.kind,
                active.account_tab_id.as_deref(),
            );
            let yields_to_foreground = foreground_demand
                && matches!(active.kind.policy().class, AccountWorkClass::Background);
            if active.preemptible
                && (active_rank > best_pending || yields_to_foreground)
                && !active.preempted
            {
                active.preempted = true;
                active.cancel.notify_waiters();
                active.cancel.notify_one();
                record_stage(
                    "preempted",
                    active.id,
                    active.kind,
                    None,
                    None,
                    None,
                    Some((1, 0)),
                );
            }
        }
    }

    fn best_pending_rank(&self) -> Option<(u8, u8, u8)> {
        self.waiting
            .iter()
            .filter(|waiting| !self.held_by_budget(waiting) && !waiting.kind.uses_foreground_slot())
            .map(|waiting| {
                work_rank(
                    self.selected_account_tab_id.as_deref(),
                    waiting.kind,
                    waiting.account_tab_id.as_deref(),
                )
            })
            .chain(self.interactive.iter().map(|entry| {
                work_rank(
                    self.selected_account_tab_id.as_deref(),
                    entry.kind,
                    entry.account_tab_id.as_deref(),
                )
            }))
            .min()
    }

    /// A shared-budget waiter that the budget currently refuses to admit,
    /// because it is paused or the pause after the last page has not ended. It
    /// stays queued so resuming wakes it, but it must not rank above work the
    /// budget does not gate: otherwise one held crawler request starves
    /// unrelated maintenance and preempts it on every re-evaluation.
    fn held_by_budget(&self, waiting: &WaitingWork) -> bool {
        waiting.kind.uses_shared_background_budget()
            && (self.search_crawler_speed == SearchCrawlerSpeed::Paused
                || self
                    .budget_deadline(waiting)
                    .is_some_and(|deadline| deadline > Instant::now()))
    }

    /// When the budget admits this waiter, if it has to wait at all.
    fn budget_deadline(&self, waiting: &WaitingWork) -> Option<Instant> {
        if waiting.manual || !waiting.kind.uses_shared_background_budget() {
            return None;
        }
        let interval = self
            .last_background_completed
            .map(|last| last + background_interval(self.search_crawler_speed));
        let pause = self
            .last_crawl_page
            .filter(|_| waiting.kind == AccountWorkKind::SearchCrawl)
            .map(|(ended, took)| ended + crawl_pause(self.search_crawler_speed, took));
        interval.max(pause)
    }

    /// Active counts strictly better and strictly worse than `priority`.
    fn active_priority_counts(&self, priority: u8) -> (u64, u64) {
        let better = self
            .active
            .iter()
            .filter(|active| active.priority < priority)
            .count() as u64;
        let worse = self
            .active
            .iter()
            .filter(|active| active.priority > priority)
            .count() as u64;
        (better, worse)
    }
}

/// Minimum gap after a background permit completes. Paused is handled as a
/// closed gate in `acquire`; its interval is therefore unused.
fn background_interval(speed: SearchCrawlerSpeed) -> Duration {
    match speed {
        SearchCrawlerSpeed::Fast => Duration::ZERO,
        SearchCrawlerSpeed::Standard => Duration::from_millis(100),
        SearchCrawlerSpeed::Slow => Duration::from_millis(500),
        SearchCrawlerSpeed::Paused => Duration::ZERO,
    }
}

/// Longest pause between two crawl pages, so that a page that hung on the
/// network does not stop indexing for minutes.
const MAX_CRAWL_PAUSE: Duration = Duration::from_secs(30);

/// Pause after a crawl page that keeps crawling at a share of the time: a
/// quarter at the standard speed and a tenth when slow (#2645).
fn crawl_pause(speed: SearchCrawlerSpeed, took: Duration) -> Duration {
    let factor = match speed {
        SearchCrawlerSpeed::Fast | SearchCrawlerSpeed::Paused => 0,
        SearchCrawlerSpeed::Standard => 3,
        SearchCrawlerSpeed::Slow => 9,
    };
    took.saturating_mul(factor).min(MAX_CRAWL_PAUSE)
}

fn work_rank(
    selected_account_tab_id: Option<&str>,
    kind: AccountWorkKind,
    account_tab_id: Option<&str>,
) -> (u8, u8, u8) {
    let policy = kind.policy();
    let class = match policy.class {
        AccountWorkClass::Interactive => 0,
        AccountWorkClass::Foreground => 1,
        AccountWorkClass::Background => 2,
    };
    let account_priority = if matches!(policy.class, AccountWorkClass::Background)
        && selected_account_tab_id.is_some()
        && account_tab_id != selected_account_tab_id
    {
        1
    } else {
        0
    };
    (class, account_priority, policy.priority)
}

/// Counts one selector parked in `wait_for_active_room_repair` (#2328).
struct ParkedRoomRepairWaiter {
    inner: Arc<SchedulerInner>,
    key: (Option<String>, String),
}

impl Drop for ParkedRoomRepairWaiter {
    fn drop(&mut self) {
        let mut state = lock_state(&self.inner);
        if let Some(count) = state.parked_room_repair_waiters.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                state.parked_room_repair_waiters.remove(&self.key);
            }
        }
    }
}

/// Keeps a waiter visible to the scheduler until it is admitted, and removes it
/// again if the waiting future is dropped.
struct WaitingSlot {
    inner: Option<Arc<SchedulerInner>>,
    work: WaitingWork,
}

impl WaitingSlot {
    fn enter(inner: Arc<SchedulerInner>, work: WaitingWork) -> Self {
        {
            let mut state = lock_state(&inner);
            state.waiting.push(work.clone());
            state.preempt_locked();
        }
        inner.notify.notify_waiters();
        Self {
            inner: Some(inner),
            work,
        }
    }

    fn admit(mut self, state: &mut SchedulerState) {
        state.waiting.retain(|waiting| waiting.id != self.work.id);
        self.inner = None;
    }
}

impl Drop for WaitingSlot {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        {
            let mut state = lock_state(&inner);
            state.waiting.retain(|waiting| waiting.id != self.work.id);
        }
        inner.notify.notify_waiters();
    }
}

fn lock_state(inner: &SchedulerInner) -> MutexGuard<'_, SchedulerState> {
    inner
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Emit one private-data-free scheduler diagnostic.
fn record_stage(
    stage: &'static str,
    id: u64,
    kind: AccountWorkKind,
    queue_wait_ms: Option<u64>,
    run_ms: Option<u64>,
    batches_and_items: Option<(u64, u64)>,
    better_and_worse: Option<(u64, u64)>,
) {
    let policy = kind.policy();
    let mut event = DiagnosticEvent::new(DiagnosticLevel::Info, DIAGNOSTIC_SOURCE, stage)
        .field(DiagnosticField::count("work_id", id))
        .field(DiagnosticField::token("kind", kind.token()))
        .field(DiagnosticField::count(
            "priority",
            u64::from(policy.priority),
        ))
        .field(DiagnosticField::boolean("preemptible", policy.preemptible));
    if let Some(queue_wait_ms) = queue_wait_ms {
        event = event.field(DiagnosticField::count("queue_wait_ms", queue_wait_ms));
    }
    if let Some(run_ms) = run_ms {
        event = event.field(DiagnosticField::count("run_ms", run_ms));
    }
    if let Some((batches, items)) = batches_and_items {
        event = event
            .field(DiagnosticField::count("batches", batches))
            .field(DiagnosticField::count("items", items));
    }
    if let Some((better, worse)) = better_and_worse {
        event = event
            .field(DiagnosticField::count("active_better", better))
            .field(DiagnosticField::count("active_worse", worse));
    }
    koushi_diagnostics::record(event);
}

#[cfg(test)]
mod tests;
