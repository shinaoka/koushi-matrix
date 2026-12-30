//! Headless macOS notification watcher tests using a fake notification center,
//! fake delegate, and GPUI's paused clock.

use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use futures::channel::oneshot;
use gpui_kit::{BackgroundExecutor, TestAppContext};
use koushi_gpui_bridge::{
    accounts::AccountTabId,
    state::{NativeNotificationPayload, NativeNotificationTarget},
};

use super::{
    Banner, MAX_WAITING, Place, READABLE, Waiting, Withdrawal, expire_in,
    platform::{
        MacNotificationOwner, NotificationCenter, OwnedBanner, POLL_INTERVAL, QueryError,
        ResponseAction, WatcherRuntime,
    },
    show_banner_in, withdraw_in,
};

struct TrackedDelivered {
    ids: std::vec::IntoIter<String>,
    enumerated: Arc<AtomicU64>,
}

impl IntoIterator for TrackedDelivered {
    type Item = String;
    type IntoIter = TrackedDeliveredIter;

    fn into_iter(self) -> Self::IntoIter {
        TrackedDeliveredIter {
            ids: self.ids,
            enumerated: self.enumerated,
        }
    }
}

struct TrackedDeliveredIter {
    ids: std::vec::IntoIter<String>,
    enumerated: Arc<AtomicU64>,
}

impl Iterator for TrackedDeliveredIter {
    type Item = String;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.ids.next()?;
        self.enumerated.fetch_add(1, Ordering::Relaxed);
        Some(item)
    }
}

struct PendingQuery {
    respond: oneshot::Sender<Result<Vec<String>, QueryError>>,
}

struct PendingPost {
    id: String,
    respond: oneshot::Sender<bool>,
}

#[derive(Default)]
struct FakeCenterState {
    delivered: Vec<String>,
    posted: Vec<String>,
    removed: Vec<String>,
    hold_queries: bool,
    fail_next_query: bool,
    pending_queries: VecDeque<PendingQuery>,
    hold_posts: bool,
    pending_posts: VecDeque<PendingPost>,
}

#[derive(Clone)]
struct FakeNotificationCenter {
    state: Arc<Mutex<FakeCenterState>>,
    list_requests: Arc<AtomicU64>,
    enumerated_items: Arc<AtomicU64>,
    in_flight_queries: Arc<AtomicUsize>,
    max_in_flight_queries: Arc<AtomicUsize>,
}

impl FakeNotificationCenter {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeCenterState::default())),
            list_requests: Arc::new(AtomicU64::new(0)),
            enumerated_items: Arc::new(AtomicU64::new(0)),
            in_flight_queries: Arc::new(AtomicUsize::new(0)),
            max_in_flight_queries: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn list_requests(&self) -> u64 {
        self.list_requests.load(Ordering::Relaxed)
    }

    fn enumerated_items(&self) -> u64 {
        self.enumerated_items.load(Ordering::Relaxed)
    }

    fn max_in_flight_queries(&self) -> usize {
        self.max_in_flight_queries.load(Ordering::Relaxed)
    }

    fn in_flight_queries(&self) -> usize {
        self.in_flight_queries.load(Ordering::Relaxed)
    }

    fn set_hold_queries(&self, hold: bool) {
        self.state.lock().unwrap().hold_queries = hold;
    }

    fn set_fail_next_query(&self, fail: bool) {
        self.state.lock().unwrap().fail_next_query = fail;
    }

    fn set_hold_posts(&self, hold: bool) {
        self.state.lock().unwrap().hold_posts = hold;
    }

    fn pending_query_count(&self) -> usize {
        self.state.lock().unwrap().pending_queries.len()
    }

    fn resolve_next_query(&self, result: Result<Vec<String>, QueryError>) {
        let pending = self
            .state
            .lock()
            .unwrap()
            .pending_queries
            .pop_front()
            .expect("expected an in-flight delivered-notifications query");
        let _ = pending.respond.send(result);
    }

    fn resolve_next_post(&self, ok: bool) -> String {
        let pending = self
            .state
            .lock()
            .unwrap()
            .pending_posts
            .pop_front()
            .expect("expected an in-flight post");
        if ok {
            let mut state = self.state.lock().unwrap();
            state.posted.push(pending.id.clone());
            state.delivered.push(pending.id.clone());
        }
        let id = pending.id;
        let _ = pending.respond.send(ok);
        id
    }

    fn silently_dismiss(&self, id: &str) {
        self.state
            .lock()
            .unwrap()
            .delivered
            .retain(|existing| existing != id);
    }

    fn add_external_delivered(&self, id: String) {
        self.state.lock().unwrap().delivered.push(id);
    }

    fn posted_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().posted.clone()
    }

    fn removed_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().removed.clone()
    }

    fn delivered_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().delivered.clone()
    }
}

impl NotificationCenter for FakeNotificationCenter {
    type Delivered = TrackedDelivered;

    fn post(
        &self,
        id: String,
        _title: String,
        _body: String,
    ) -> impl Future<Output = bool> + Send + 'static {
        let state = self.state.clone();
        async move {
            let rx = {
                let mut guard = state.lock().unwrap();
                if guard.hold_posts {
                    let (tx, rx) = oneshot::channel();
                    guard
                        .pending_posts
                        .push_back(PendingPost { id, respond: tx });
                    Some(rx)
                } else {
                    guard.posted.push(id.clone());
                    guard.delivered.push(id);
                    None
                }
            };
            match rx {
                Some(rx) => rx.await.unwrap_or(false),
                None => true,
            }
        }
    }

    fn remove(&self, id: String) -> impl Future<Output = ()> + Send + 'static {
        let state = self.state.clone();
        async move {
            let mut guard = state.lock().unwrap();
            guard.removed.push(id.clone());
            guard.delivered.retain(|existing| existing != &id);
        }
    }

    fn delivered_notifications(
        &self,
    ) -> impl Future<Output = Result<Self::Delivered, QueryError>> + Send + 'static {
        self.list_requests.fetch_add(1, Ordering::Relaxed);
        let now_in_flight = self.in_flight_queries.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight_queries
            .fetch_max(now_in_flight, Ordering::SeqCst);

        let state = self.state.clone();
        let enumerated = self.enumerated_items.clone();
        let in_flight = self.in_flight_queries.clone();

        async move {
            struct InFlightGuard(Arc<AtomicUsize>);
            impl Drop for InFlightGuard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                }
            }
            let _guard = InFlightGuard(in_flight);

            let immediate_or_rx = {
                let mut guard = state.lock().unwrap();
                if guard.hold_queries {
                    let (tx, rx) = oneshot::channel();
                    guard
                        .pending_queries
                        .push_back(PendingQuery { respond: tx });
                    Err(rx)
                } else if guard.fail_next_query {
                    guard.fail_next_query = false;
                    Ok(Err(QueryError))
                } else {
                    Ok(Ok(guard.delivered.clone()))
                }
            };

            let ids = match immediate_or_rx {
                Ok(res) => res?,
                Err(rx) => rx.await.map_err(|_| QueryError)??,
            };

            Ok(TrackedDelivered {
                ids: ids.into_iter(),
                enumerated,
            })
        }
    }
}

#[derive(Clone)]
struct TrackedRuntime {
    executor: BackgroundExecutor,
    active_timers: Arc<AtomicUsize>,
    timers_created: Arc<AtomicU64>,
    active_tasks: Arc<AtomicUsize>,
}

impl TrackedRuntime {
    fn new(executor: BackgroundExecutor) -> Self {
        Self {
            executor,
            active_timers: Arc::new(AtomicUsize::new(0)),
            timers_created: Arc::new(AtomicU64::new(0)),
            active_tasks: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn active_timers(&self) -> usize {
        self.active_timers.load(Ordering::SeqCst)
    }

    fn timers_created(&self) -> u64 {
        self.timers_created.load(Ordering::SeqCst)
    }

    fn active_tasks(&self) -> usize {
        self.active_tasks.load(Ordering::SeqCst)
    }
}

struct TrackedTimer {
    inner: gpui_kit::Task<()>,
    active_timers: Arc<AtomicUsize>,
    counted: AtomicBool,
}

impl Future for TrackedTimer {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        Pin::new(&mut self.inner).poll(cx)
    }
}

impl Drop for TrackedTimer {
    fn drop(&mut self) {
        if self.counted.swap(false, Ordering::SeqCst) {
            self.active_timers.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl WatcherRuntime for TrackedRuntime {
    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let active_tasks = self.active_tasks.clone();
        active_tasks.fetch_add(1, Ordering::SeqCst);
        self.executor
            .spawn(async move {
                struct TaskGuard(Arc<AtomicUsize>);
                impl Drop for TaskGuard {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                let _guard = TaskGuard(active_tasks);
                task.await;
            })
            .detach();
    }

    fn timer(&self, duration: Duration) -> impl Future<Output = ()> + Send + 'static {
        self.timers_created.fetch_add(1, Ordering::SeqCst);
        self.active_timers.fetch_add(1, Ordering::SeqCst);
        TrackedTimer {
            inner: self.executor.timer(duration),
            active_timers: self.active_timers.clone(),
            counted: AtomicBool::new(true),
        }
    }
}

type TestOwner = MacNotificationOwner<FakeNotificationCenter, TrackedRuntime>;

#[derive(Clone)]
struct FakeDelegate {
    owner: Arc<TestOwner>,
    center: FakeNotificationCenter,
}

impl FakeDelegate {
    fn click(&self, id: &str) {
        self.center.silently_dismiss(id);
        self.owner.handle_response(id, ResponseAction::DefaultClick);
    }

    fn deliver_action_only(&self, id: &str, action: ResponseAction) {
        self.owner.handle_response(id, action);
    }
}

thread_local! {
    static TEST_OWNER: RefCell<Option<Arc<TestOwner>>> = const { RefCell::new(None) };
}

struct TestBannerId {
    id: String,
    owner: Arc<TestOwner>,
}

struct TestBanner(
    OwnedBanner<FakeNotificationCenter, TrackedRuntime>,
    Arc<TestOwner>,
);

impl Banner for TestBanner {
    type Id = TestBannerId;

    async fn post(title: String, body: String) -> Option<Self> {
        let (_, mut withdrawn) = oneshot::channel();
        let owner = TEST_OWNER.with(|slot| slot.borrow().clone().expect("test owner installed"));
        owner
            .post_at(title, body, &mut withdrawn)
            .await
            .map(|banner| Self(banner, owner))
    }

    async fn post_at(
        _place: &Place,
        payload: NativeNotificationPayload,
        withdrawn: &mut oneshot::Receiver<Withdrawal>,
    ) -> Option<Self> {
        let owner = TEST_OWNER.with(|slot| slot.borrow().clone().expect("test owner installed"));
        owner
            .post_at(payload.title, payload.body, withdrawn)
            .await
            .map(|banner| Self(banner, owner))
    }

    fn id(&self) -> TestBannerId {
        TestBannerId {
            id: self.0.id(),
            owner: self.1.clone(),
        }
    }

    async fn clicked(self) -> bool {
        self.0.clicked().await
    }

    async fn remove(id: &TestBannerId) {
        id.owner.remove(&id.id).await;
    }
}

struct Harness {
    center: FakeNotificationCenter,
    runtime: TrackedRuntime,
    owner: Arc<TestOwner>,
    delegate: FakeDelegate,
    waiting: Arc<Mutex<Vec<Waiting>>>,
}

impl Harness {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let center = FakeNotificationCenter::new();
        let runtime = TrackedRuntime::new(cx.background_executor.clone());
        let owner = MacNotificationOwner::new(center.clone(), runtime.clone());
        let delegate = FakeDelegate {
            owner: owner.clone(),
            center: center.clone(),
        };
        TEST_OWNER.with(|slot| *slot.borrow_mut() = Some(owner.clone()));
        Self {
            center,
            runtime,
            owner,
            delegate,
            waiting: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn show(
        &self,
        cx: &mut TestAppContext,
        tab: &AccountTabId,
        room: &str,
    ) -> Arc<Mutex<Option<bool>>> {
        let result = Arc::new(Mutex::new(None));
        let slot = result.clone();
        let shown =
            show_banner_in::<TestBanner>(&self.waiting, tab.clone(), synthetic_payload(room));
        cx.foreground_executor()
            .spawn(async move {
                let clicked = shown.await;
                *slot.lock().unwrap() = Some(clicked);
            })
            .detach();
        result
    }

    fn show_task(
        &self,
        cx: &mut TestAppContext,
        tab: &AccountTabId,
        room: &str,
    ) -> gpui_kit::Task<bool> {
        let shown =
            show_banner_in::<TestBanner>(&self.waiting, tab.clone(), synthetic_payload(room));
        cx.foreground_executor().spawn(shown)
    }

    fn clear(&self, cx: &mut TestAppContext, tab: &AccountTabId, at_once: bool) {
        let waiting = self.waiting.clone();
        cx.update(|cx| {
            withdraw_in(&waiting, tab, at_once, |rest, token| {
                let waiting = waiting.clone();
                let timer = cx.background_executor().timer(rest);
                cx.background_executor()
                    .spawn(async move {
                        timer.await;
                        expire_in(&waiting, &token);
                    })
                    .detach();
            });
        });
    }

    fn tick(&self, cx: &mut TestAppContext) {
        cx.executor().advance_clock(POLL_INTERVAL);
        cx.run_until_parked();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        TEST_OWNER.with(|slot| *slot.borrow_mut() = None);
    }
}

fn synthetic_payload(room: &str) -> NativeNotificationPayload {
    NativeNotificationPayload {
        title: format!("Synthetic {room}"),
        body: "Synthetic body".into(),
        sender_avatar: None,
        target: NativeNotificationTarget {
            room_id: format!("!{room}:example.invalid"),
            event_id: None,
            thread_root_event_id: None,
        },
    }
}

#[gpui::test]
fn call_count_and_enumeration_work_stay_bounded_across_accounts(cx: &mut TestAppContext) {
    let harness = Harness::new(cx);

    // Zero waiters: no list requests and no timers while empty.
    for _ in 0..3 {
        harness.tick(cx);
    }
    assert_eq!(harness.center.list_requests(), 0);
    assert_eq!(harness.center.enumerated_items(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);

    // Keep D = 64 delivered notifications in the center (combining external + active).
    for i in 0..64 {
        harness
            .center
            .add_external_delivered(format!("external-{i}"));
    }

    let accounts: Vec<AccountTabId> = (0..4)
        .map(|i| AccountTabId::from_string(format!("acct-{i}")))
        .collect();

    for count in [1usize, 8, MAX_WAITING] {
        let mut results = Vec::new();
        for i in 0..count {
            let tab = &accounts[i % accounts.len()];
            results.push(harness.show(cx, tab, &format!("room-{count}-{i}")));
        }
        cx.run_until_parked();

        let delivered_len = harness.center.delivered_ids().len() as u64;
        let req_before = harness.center.list_requests();
        let enum_before = harness.center.enumerated_items();
        let checks_before = harness.owner.reconcile_waiter_checks();

        harness.tick(cx);

        let req_delta = harness.center.list_requests() - req_before;
        let enum_delta = harness.center.enumerated_items() - enum_before;
        let checks_delta = harness.owner.reconcile_waiter_checks() - checks_before;

        assert!(
            req_delta <= 1,
            "with {count} stable waiters across accounts, expected <= 1 list request per tick, got {req_delta}"
        );
        assert_eq!(
            req_delta, 1,
            "with {count} stable waiters, expected 1 shared list request per tick"
        );
        assert_eq!(
            enum_delta, delivered_len,
            "with {count} waiters and D={delivered_len}, expected O(D)={delivered_len} enumerated items per tick, got {enum_delta}"
        );
        assert!(
            checks_delta <= count as u64,
            "with W={count}, expected <= W={count} waiter lookups per tick, got {checks_delta}"
        );
        assert!(
            enum_delta + checks_delta <= delivered_len + count as u64,
            "total work per tick must be bounded by O(D + W)"
        );

        for result in &results {
            assert_eq!(*result.lock().unwrap(), None);
        }

        // Clear all accounts and verify zero residual activity.
        for tab in &accounts {
            harness.clear(cx, tab, true);
        }
        cx.run_until_parked();
        for result in &results {
            assert_eq!(*result.lock().unwrap(), Some(false));
        }
        assert_eq!(harness.owner.active_waiters(), 0);
        assert_eq!(harness.runtime.active_timers(), 0);
        assert_eq!(harness.runtime.active_tasks(), 0);

        let req_after_empty = harness.center.list_requests();
        let timers_after_empty = harness.runtime.timers_created();
        for _ in 0..3 {
            harness.tick(cx);
        }
        assert_eq!(harness.center.list_requests(), req_after_empty);
        assert_eq!(harness.runtime.timers_created(), timers_after_empty);
    }
}

#[gpui::test]
fn delayed_query_prevents_overlap_stale_dismissal_and_lost_clicks(cx: &mut TestAppContext) {
    let harness = Harness::new(cx);
    let tab_a = AccountTabId::from_string("acct-a".into());
    let tab_b = AccountTabId::from_string("acct-b".into());

    let res_a = harness.show(cx, &tab_a, "room-a");
    let res_c = harness.show(cx, &tab_b, "room-c");
    cx.run_until_parked();

    let posted = harness.center.posted_ids();
    let id_a = posted[0].clone();
    let id_c = posted[1].clone();

    // Hold the delivered-notification query across several ticks.
    harness.center.set_hold_queries(true);
    harness.tick(cx);
    assert_eq!(harness.center.list_requests(), 1);
    assert_eq!(harness.center.pending_query_count(), 1);
    assert_eq!(harness.center.max_in_flight_queries(), 1);

    // Advance several more ticks while query #1 is still delayed: no overlap.
    for _ in 0..4 {
        harness.tick(cx);
    }
    assert_eq!(harness.center.list_requests(), 1);
    assert_eq!(harness.center.pending_query_count(), 1);
    assert_eq!(harness.center.max_in_flight_queries(), 1);

    // Post a newer banner B while query #1 is in flight.
    let res_b = harness.show(cx, &tab_b, "room-b");
    cx.run_until_parked();
    let id_b = harness.center.posted_ids()[2].clone();

    // Click A while query #1 is still in flight: click resolves immediately.
    harness.delegate.click(&id_a);
    cx.run_until_parked();
    assert_eq!(*res_a.lock().unwrap(), Some(true));

    // Resolve delayed query #1 with a stale snapshot missing BOTH B (posted later)
    // and C (simulating C disappearing right before a racing click arrives).
    // Only C (not B, whose posted_seq > query_seq) may be evaluated by query #1.
    let checks_before_stale = harness.owner.reconcile_waiter_checks();
    harness.center.set_hold_queries(false);
    harness.center.resolve_next_query(Ok(vec![]));
    cx.run_until_parked();
    assert_eq!(
        harness.owner.reconcile_waiter_checks() - checks_before_stale,
        1,
        "delayed query must only check waiters posted before it started (C, not newer post B)"
    );

    // Neither B (newer post) nor C (single missed poll / racing click) may be dismissed!
    assert_eq!(*res_b.lock().unwrap(), None);
    assert_eq!(*res_c.lock().unwrap(), None);
    assert_eq!(harness.center.in_flight_queries(), 0);

    // Deliver the racing click for C after the query completed: click must not be lost!
    harness
        .delegate
        .deliver_action_only(&id_c, ResponseAction::DefaultClick);
    cx.run_until_parked();
    assert_eq!(*res_c.lock().unwrap(), Some(true));

    // Even if B is absent on the very next query, B had 0 missed polls from the stale
    // snapshot so one missing query after posting does not dismiss it either.
    harness.center.silently_dismiss(&id_b);
    harness.tick(cx);
    assert_eq!(*res_b.lock().unwrap(), None);

    // A failed query after a missed poll must NEVER be treated as an empty list.
    harness.center.set_fail_next_query(true);
    harness.tick(cx);
    assert_eq!(*res_b.lock().unwrap(), None);

    // Even a second failed query must still not dismiss B.
    harness.center.set_fail_next_query(true);
    harness.tick(cx);
    assert_eq!(*res_b.lock().unwrap(), None);

    // Re-appearing resets B's missed poll count, and B remains clickable.
    harness.center.add_external_delivered(id_b.clone());
    harness.tick(cx);
    assert_eq!(*res_b.lock().unwrap(), None);
    harness.delegate.click(&id_b);
    cx.run_until_parked();
    assert_eq!(*res_b.lock().unwrap(), Some(true));

    assert_eq!(harness.owner.active_waiters(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);
    assert_eq!(harness.runtime.active_tasks(), 0);
}

#[gpui::test]
fn mixed_click_silent_dismissal_withdrawal_grace_signout_and_eviction(cx: &mut TestAppContext) {
    let harness = Harness::new(cx);
    let tab_1 = AccountTabId::from_string("acct-1".into());
    let tab_2 = AccountTabId::from_string("acct-2".into());

    // 1. Mixed click + non-default response + silent dismissal.
    let click_res = harness.show(cx, &tab_1, "click");
    let other_res = harness.show(cx, &tab_1, "other");
    let silent_res = harness.show(cx, &tab_2, "silent");
    cx.run_until_parked();
    let ids = harness.center.posted_ids();
    let click_id = ids[0].clone();
    let other_id = ids[1].clone();
    let silent_id = ids[2].clone();

    harness.delegate.click(&click_id);
    // Duplicate response for the same ID is a no-op (each waiter resolves once).
    harness
        .delegate
        .deliver_action_only(&click_id, ResponseAction::Other);
    harness
        .delegate
        .deliver_action_only(&other_id, ResponseAction::Other);
    harness.center.silently_dismiss(&silent_id);
    cx.run_until_parked();

    assert_eq!(*click_res.lock().unwrap(), Some(true));
    assert_eq!(*other_res.lock().unwrap(), Some(false));

    // Silent dismissal completes within 2 ticks.
    harness.tick(cx);
    harness.tick(cx);
    assert_eq!(*silent_res.lock().unwrap(), Some(false));
    assert_eq!(harness.owner.active_waiters(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);

    // 2. Withdrawal during posting.
    harness.center.set_hold_posts(true);
    let during_post = harness.show(cx, &tab_1, "during-post");
    cx.run_until_parked();
    assert_eq!(harness.owner.active_waiters(), 1);
    harness.clear(cx, &tab_1, true);
    cx.run_until_parked();
    let withdrawn_id = harness.center.resolve_next_post(true);
    harness.center.set_hold_posts(false);
    cx.run_until_parked();
    assert_eq!(*during_post.lock().unwrap(), Some(false));
    assert!(harness.center.removed_ids().contains(&withdrawn_id));
    assert_eq!(harness.owner.active_waiters(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);

    // 3. Read grace (one clicked during grace, one expires after grace) + sign-out isolation.
    let grace_clicked = harness.show(cx, &tab_1, "grace-clicked");
    let grace_expired = harness.show(cx, &tab_1, "grace-expired");
    let other_account = harness.show(cx, &tab_2, "other-account");
    cx.run_until_parked();
    let posted_now = harness.center.posted_ids();
    let n = posted_now.len();
    let grace_clicked_id = posted_now[n - 3].clone();
    let grace_expired_id = posted_now[n - 2].clone();
    let other_account_id = posted_now[n - 1].clone();

    harness.clear(cx, &tab_1, false);
    cx.run_until_parked();
    assert_eq!(*grace_clicked.lock().unwrap(), None);
    assert_eq!(*grace_expired.lock().unwrap(), None);

    // Click during grace succeeds.
    harness.delegate.click(&grace_clicked_id);
    cx.run_until_parked();
    assert_eq!(*grace_clicked.lock().unwrap(), Some(true));

    // Grace expires for the unclicked banner on tab_1; tab_2 stays alive.
    cx.executor().advance_clock(READABLE);
    cx.run_until_parked();
    assert_eq!(*grace_expired.lock().unwrap(), Some(false));
    assert!(harness.center.removed_ids().contains(&grace_expired_id));
    assert_eq!(*other_account.lock().unwrap(), None);

    // Sign-out clears tab_2 immediately.
    harness.clear(cx, &tab_2, true);
    cx.run_until_parked();
    assert_eq!(*other_account.lock().unwrap(), Some(false));
    assert!(harness.center.removed_ids().contains(&other_account_id));

    // 4. Cancellation (both mid-wait and during posting) releases registrations cleanly.
    let canceled_task = harness.show_task(cx, &tab_1, "cancel-me");
    cx.run_until_parked();
    assert_eq!(harness.owner.active_waiters(), 1);
    drop(canceled_task);
    cx.run_until_parked();
    assert_eq!(harness.owner.active_waiters(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);

    harness.center.set_hold_posts(true);
    let canceled_during_post = harness.show_task(cx, &tab_1, "cancel-during-post");
    cx.run_until_parked();
    assert_eq!(harness.owner.active_waiters(), 1);
    drop(canceled_during_post);
    let _ = harness.center.resolve_next_post(true);
    harness.center.set_hold_posts(false);
    cx.run_until_parked();
    assert_eq!(harness.owner.active_waiters(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);

    // 5. Eviction at MAX_WAITING (65th evicts oldest).
    let mut all = Vec::new();
    for i in 0..=MAX_WAITING {
        all.push(harness.show(cx, &tab_1, &format!("evict-{i}")));
    }
    cx.run_until_parked();
    assert_eq!(*all[0].lock().unwrap(), Some(false));
    for res in &all[1..] {
        assert_eq!(*res.lock().unwrap(), None);
    }
    assert_eq!(harness.owner.active_waiters(), MAX_WAITING);

    // Clean up all remaining waiters and verify zero residual timer/task activity.
    harness.clear(cx, &tab_1, true);
    cx.run_until_parked();
    for res in &all[1..] {
        assert_eq!(*res.lock().unwrap(), Some(false));
    }
    assert_eq!(harness.owner.active_waiters(), 0);
    assert_eq!(harness.runtime.active_timers(), 0);
    assert_eq!(harness.runtime.active_tasks(), 0);

    let reqs_final = harness.center.list_requests();
    let timers_final = harness.runtime.timers_created();
    for _ in 0..5 {
        harness.tick(cx);
    }
    assert_eq!(harness.center.list_requests(), reqs_final);
    assert_eq!(harness.runtime.timers_created(), timers_final);
}
