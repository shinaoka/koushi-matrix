//! Sampled room-change feed and its cursor contract (#1551).

use super::*;
use koushi_mcp::wire::{ErrorCode, WireError};
use koushi_state::RoomSummary;

const A: &str = "account:@member1:example.invalid";
const B: &str = "account:@member2:example.invalid";

fn room_with_unread(room_id: &str, event_id: &str, unread: u64) -> RoomSummary {
    let mut room: RoomSummary = serde_json::from_value(json!({
        "room_id": room_id,
        "display_name": room_id,
        "display_label": room_id,
        "is_dm": false,
        "unread_count": unread,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
        "joined_members": 0
    }))
    .expect("room");
    room.latest_event = Some(
        serde_json::from_value(json!({
            "event_id": event_id,
            "sender_id": "@member3:example.invalid",
            "timestamp_ms": 1
        }))
        .expect("latest"),
    );
    room
}

fn room(room_id: &str, event_id: &str) -> RoomSummary {
    room_with_unread(room_id, event_id, 0)
}

/// Appends exactly `count` records for `account`, in a room this log has not
/// seen yet, so the seeding observation emits nothing.
fn append(log: &EventLog, account: &str, count: usize) {
    let room_id = format!("!r{}:example.invalid", log.head());
    log.observe(account, &[room(&room_id, "$seed")]);
    for index in 0..count {
        log.observe(account, &[room(&room_id, &format!("$e{index}"))]);
    }
}

async fn poll(log: &EventLog, account: &str, cursor: Option<&str>) -> Result<Value, WireError> {
    wait_for_events(log, account, cursor, 0).await
}

fn assert_resync(result: Result<Value, WireError>, reason: &str) {
    let error = result.expect_err("an unusable cursor must not look like a quiet poll");
    assert_eq!(error.code, ErrorCode::ResyncRequired);
    assert_eq!(error.reason.as_deref(), Some(reason));
    assert!(
        error.message.starts_with(reason),
        "{reason}: {}",
        error.message
    );
    assert!(
        error.message.contains("without a cursor"),
        "{}",
        error.message
    );
}

#[test]
fn a_first_observation_is_not_news() {
    let log = EventLog::new();
    log.observe(A, &[room("!r:example.invalid", "$e1")]);
    assert_eq!(log.head(), 0);
}

#[test]
fn a_changed_latest_event_appends_one_record() {
    let log = EventLog::new();
    log.observe(A, &[room("!r:example.invalid", "$e1")]);
    log.observe(A, &[room("!r:example.invalid", "$e2")]);
    assert_eq!(log.head(), 1);
    let records = log.after(A, 0);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].event_id.as_deref(), Some("$e2"));
    assert!(log.after(B, 0).is_empty());
}

#[test]
fn a_burst_between_samples_coalesces_into_one_record() {
    let log = EventLog::new();
    log.observe(A, &[room("!r:example.invalid", "$e1")]);
    // $e2 and $e3 were posted between samples; only $e3 is seen.
    log.observe(A, &[room("!r:example.invalid", "$e3")]);
    log.observe(A, &[room("!r:example.invalid", "$e3")]);
    let records = log.after(A, 0);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].event_id.as_deref(), Some("$e3"));
}

#[tokio::test]
async fn reading_a_room_does_not_erase_its_record() {
    let log = EventLog::new();
    log.observe(A, &[room("!r:example.invalid", "$e1")]);
    log.observe(A, &[room_with_unread("!r:example.invalid", "$e2", 1)]);
    // The user reads the room: the unread count drops, the event is the same.
    log.observe(A, &[room_with_unread("!r:example.invalid", "$e2", 0)]);
    let start = log.cursor_for(A, 0);
    let result = poll(&log, A, Some(&start)).await.expect("poll");
    assert_eq!(result["events"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["events"][0]["unread_count"], 1);
}

#[tokio::test]
async fn an_omitted_cursor_starts_at_the_head_and_a_quiet_poll_is_resumable() {
    let log = EventLog::new();
    append(&log, A, 2);
    let first = poll(&log, A, None).await.expect("poll");
    assert_eq!(first["events"].as_array().map(Vec::len), Some(0));
    assert_eq!(first["coverage"], "sampled_room_changes");
    let cursor = first["cursor"].as_str().expect("cursor").to_owned();
    let again = poll(&log, A, Some(&cursor)).await.expect("same cursor");
    assert_eq!(again["events"].as_array().map(Vec::len), Some(0));
    assert_eq!(again["cursor"], cursor.as_str());

    append(&log, A, 1);
    let next = poll(&log, A, Some(&cursor)).await.expect("next");
    assert_eq!(next["events"].as_array().map(Vec::len), Some(1));
    assert_ne!(next["cursor"], cursor.as_str());
}

#[tokio::test]
async fn a_cursor_from_a_previous_run_requires_a_resync() {
    // The issue's repro: seq 131 retained from one run, four records in a
    // fresh log, polled with timeout 0.
    let previous = EventLog::with_generation("0123456789abcdef");
    let old_cursor = previous.cursor_for(A, 131);
    let log = EventLog::with_generation("fedcba9876543210");
    append(&log, A, 4);
    assert_resync(poll(&log, A, Some(&old_cursor)).await, "previous_run");

    // An old sequence below the new head is still refused.
    let low_cursor = previous.cursor_for(A, 2);
    assert_resync(poll(&log, A, Some(&low_cursor)).await, "previous_run");
}

#[tokio::test]
async fn the_tool_result_types_a_resync_apart_from_a_quiet_poll() {
    let previous = EventLog::with_generation("0123456789abcdef");
    let log = EventLog::with_generation("fedcba9876543210");
    append(&log, A, 4);

    let failed =
        crate::handlers::tool_result(poll(&log, A, Some(&previous.cursor_for(A, 131))).await);
    assert_eq!(failed["isError"], true);
    assert_eq!(
        failed["structuredContent"]["error"]["code"],
        "resync_required"
    );
    assert_eq!(
        failed["structuredContent"]["error"]["reason"],
        "previous_run"
    );
    assert!(
        failed["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("resync_required: previous_run"))
    );

    let quiet = crate::handlers::tool_result(poll(&log, A, None).await);
    assert_eq!(quiet["isError"], false);
    assert_eq!(quiet["structuredContent"]["events"], json!([]));
    assert_eq!(
        quiet["structuredContent"]["coverage"],
        "sampled_room_changes"
    );
}

#[tokio::test]
async fn malformed_and_legacy_cursors_require_a_resync() {
    let log = EventLog::new();
    append(&log, A, 4);
    for cursor in ["seq:131", "131", "garbage", "", "ev1.x.y.z"] {
        assert_resync(poll(&log, A, Some(cursor)).await, "malformed_cursor");
    }
}

#[tokio::test]
async fn another_accounts_cursor_requires_a_resync() {
    let log = EventLog::new();
    append(&log, A, 1);
    append(&log, B, 1);
    let cursor = log.cursor_for(B, 0);
    assert_resync(poll(&log, A, Some(&cursor)).await, "wrong_account");
}

#[tokio::test]
async fn a_future_cursor_requires_a_resync() {
    let log = EventLog::new();
    append(&log, A, 2);
    let cursor = log.cursor_for(A, log.head() + 1);
    assert_resync(poll(&log, A, Some(&cursor)).await, "future_cursor");
}

#[tokio::test]
async fn a_cursor_older_than_the_retained_window_requires_a_resync() {
    let log = EventLog::new();
    append(&log, A, MAX_RECORDS + 3);
    // Seqs 1..=3 were evicted. A cursor at 2 missed seq 3.
    let expired = log.cursor_for(A, 2);
    assert_resync(poll(&log, A, Some(&expired)).await, "expired_cursor");
    // A cursor at 3 saw everything that was evicted: the rest is complete.
    let boundary = log.cursor_for(A, 3);
    let result = poll(&log, A, Some(&boundary)).await.expect("boundary");
    assert_eq!(result["events"].as_array().map(Vec::len), Some(MAX_RECORDS));
}

#[tokio::test]
async fn another_accounts_eviction_does_not_expire_a_cursor() {
    let log = EventLog::new();
    append(&log, A, 1);
    let cursor = log.cursor_for(A, log.head());
    append(&log, B, MAX_RECORDS + 1);
    append(&log, A, 1);
    let result = poll(&log, A, Some(&cursor)).await.expect("still valid");
    assert_eq!(result["events"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn waiting_returns_immediately_when_records_exist() {
    let log = EventLog::new();
    log.observe(A, &[room("!r:example.invalid", "$e1")]);
    log.observe(A, &[room("!r:example.invalid", "$e2")]);
    let start = log.cursor_for(A, 0);
    let result = wait_for_events(&log, A, Some(&start), 5)
        .await
        .expect("wait");
    assert_eq!(result["events"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["cursor"], log.cursor_for(A, 1).as_str());
    assert_eq!(result["events"][0]["cursor"], log.cursor_for(A, 1).as_str());
}

#[tokio::test]
async fn invitations_do_not_enter_the_sampled_room_change_feed() {
    let log = EventLog::new();
    let mut snapshot = koushi_state::AppState {
        rooms: vec![room("!joined:example.invalid", "$seed")].into(),
        ..Default::default()
    };
    log.observe_snapshot(A, &snapshot);
    let cursor = log.cursor_for(A, 0);
    snapshot.invites = vec![
        serde_json::from_value(json!({
            "room_id": "!invited:example.invalid", "display_name": "Synthetic invitation",
            "topic": null, "inviter_display_name": null, "is_dm": false
        }))
        .expect("invite"),
    ];
    log.observe_snapshot(A, &snapshot);
    snapshot.invites[0].is_dm = true;
    snapshot.invites[0].display_name = "Updated invitation".into();
    log.observe_snapshot(A, &snapshot);
    assert_eq!(
        poll(&log, A, Some(&cursor)).await.unwrap()["events"],
        json!([])
    );
    snapshot.rooms = (vec![room("!joined:example.invalid", "$next")]).into();
    log.observe_snapshot(A, &snapshot);
    let result = poll(&log, A, Some(&cursor)).await.unwrap();
    assert_eq!(result["events"].as_array().unwrap().len(), 1);
    assert_eq!(result["events"][0]["room_id"], "!joined:example.invalid");
}

// --- #2863: deterministic poller work counts with synthetic accounts ---

use crate::{BridgeAccount, BridgeAccounts};
use koushi_core::runtime::{CoreRuntime, IsolatedStores};
use koushi_state::{
    AppAction, CurrentDeviceTrustState, SessionAuthenticationMethod, SessionInfo, SessionState,
    TimelineMediaDownloadState,
};
use std::path::PathBuf;
use std::sync::Arc;

struct SyntheticAccount {
    id: String,
    runtime: Arc<CoreRuntime>,
    media_cache_dir: PathBuf,
}

struct SyntheticAccounts {
    accounts: std::sync::Mutex<Vec<SyntheticAccount>>,
}

impl SyntheticAccounts {
    fn new(accounts: Vec<SyntheticAccount>) -> Self {
        Self {
            accounts: std::sync::Mutex::new(accounts),
        }
    }

    fn replace_runtime(&self, index: usize, runtime: Arc<CoreRuntime>) {
        let mut accounts = self.accounts.lock().expect("accounts");
        accounts[index].runtime = runtime;
    }
}

impl BridgeAccounts for SyntheticAccounts {
    fn accounts(&self) -> Vec<BridgeAccount> {
        self.accounts
            .lock()
            .expect("accounts")
            .iter()
            .map(|account| BridgeAccount {
                id: account.id.clone(),
                homeserver: None,
                connection: account.runtime.attach(),
                media_cache_dir: account.media_cache_dir.clone(),
            })
            .collect()
    }
}

/// Time ceiling for a change published on the runtime snapshot watch. The
/// watch wakes immediately when the change lands; the deadline only catches a
/// publication that never arrives.
const STATE_CHANGE_DEADLINE: Duration = Duration::from_secs(10);

async fn signed_in_runtime() -> (Arc<CoreRuntime>, IsolatedStores) {
    let (runtime, stores) = CoreRuntime::start_isolated_with_event_capacity(128);
    let runtime = Arc::new(runtime);
    runtime
        .inject_actions(vec![
            AppAction::RestoreSessionRequested,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://example.invalid".to_owned(),
                user_id: "@member1:example.invalid".to_owned(),
                device_id: "SYNTHETIC".to_owned(),
                authentication_method: SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(CurrentDeviceTrustState::Verified),
        ])
        .await;
    let mut connection = runtime.attach();
    let ready = tokio::time::timeout(STATE_CHANGE_DEADLINE, async {
        loop {
            if connection
                .with_state_snapshot(|state| matches!(&state.session, SessionState::Ready(_)))
            {
                return true;
            }
            if connection.next_versioned_snapshot().await.is_none() {
                return false;
            }
        }
    })
    .await;
    match ready {
        Ok(true) => (runtime, stores),
        Ok(false) => panic!("synthetic runtime snapshot channel closed before becoming ready"),
        Err(_) => {
            panic!("synthetic runtime did not become ready within {STATE_CHANGE_DEADLINE:?}")
        }
    }
}

async fn wait_for_generation(runtime: &CoreRuntime, baseline: u64) {
    let mut connection = runtime.attach();
    let advanced = tokio::time::timeout(STATE_CHANGE_DEADLINE, async {
        loop {
            if connection.state_generation() > baseline {
                return true;
            }
            if connection.next_versioned_snapshot().await.is_none() {
                return false;
            }
        }
    })
    .await;
    match advanced {
        Ok(true) => {}
        Ok(false) => {
            panic!("runtime snapshot channel closed before generation advanced past {baseline}")
        }
        Err(_) => panic!(
            "runtime generation did not advance past {baseline} within {STATE_CHANGE_DEADLINE:?}"
        ),
    }
}

async fn settle_tasks() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

fn synthetic_room(
    room_id: &str,
    display_label: &str,
    event_id: Option<&str>,
    unread: u64,
    highlight: u64,
    recency: Option<u64>,
) -> RoomSummary {
    let mut room: RoomSummary = serde_json::from_value(json!({
        "room_id": room_id,
        "display_name": display_label,
        "display_label": display_label,
        "is_dm": false,
        "unread_count": unread,
        "notification_count": 0,
        "highlight_count": highlight,
        "parent_space_ids": [],
        "joined_members": 0
    }))
    .expect("synthetic room");
    room.recency_stamp = recency;
    room.latest_event = event_id.map(|event_id| {
        serde_json::from_value(json!({
            "event_id": event_id,
            "sender_id": "@sender:example.invalid",
            "sender_label": "Sender",
            "timestamp_ms": recency.unwrap_or(1)
        }))
        .expect("synthetic latest event")
    });
    room
}

fn synthetic_rooms(count: usize) -> Vec<RoomSummary> {
    (0..count)
        .map(|index| {
            synthetic_room(
                &format!("!room-{index}:example.invalid"),
                &format!("Synthetic room {index}"),
                Some(&format!("$seed-{index}:example.invalid")),
                0,
                0,
                Some(index as u64),
            )
        })
        .collect()
}

async fn seed_rooms(runtime: &CoreRuntime, rooms: Vec<RoomSummary>) {
    let baseline = runtime.attach().state_generation();
    runtime
        .inject_actions(vec![AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms,
        }])
        .await;
    wait_for_generation(runtime, baseline).await;
}

#[tokio::test(start_paused = true)]
async fn unchanged_ticks_and_timeline_only_updates_do_no_room_state_work() {
    use koushi_core::room_event_view::counters as core_metrics;

    let (runtime, _stores) = signed_in_runtime().await;
    seed_rooms(&runtime, synthetic_rooms(12)).await;

    let accounts: Arc<dyn BridgeAccounts> =
        Arc::new(SyntheticAccounts::new(vec![SyntheticAccount {
            id: A.to_owned(),
            runtime: Arc::clone(&runtime),
            media_cache_dir: PathBuf::from("."),
        }]));
    let log = Arc::new(EventLog::new());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    spawn_poller(Arc::clone(&accounts), Arc::clone(&log), shutdown_rx);

    for _ in 0..2_000 {
        if log.seen.lock().expect("seen").len() == 12 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(log.seen.lock().expect("seen").len(), 12);
    assert_eq!(log.after(A, 0).len(), 0, "first sample is silent");

    core_metrics::reset();
    log.reset_metrics();
    for _ in 0..3 {
        tokio::time::advance(POLL_INTERVAL).await;
        settle_tasks().await;
    }
    assert_eq!(
        core_metrics::whole_state_snapshot_clones(),
        0,
        "unchanged ticks must not clone whole AppState snapshots"
    );
    assert_eq!(
        core_metrics::room_fact_visits(),
        0,
        "unchanged ticks must not rebuild room facts"
    );
    assert_eq!(
        log.room_visits(),
        0,
        "unchanged ticks must not rescan joined rooms"
    );
    assert_eq!(
        log.baseline_writes(),
        0,
        "unchanged ticks must not rewrite identical baselines"
    );

    core_metrics::reset();
    log.reset_metrics();
    let before_timeline = runtime.attach().state_generation();
    let mut actions = Vec::new();
    for index in 0..64 {
        actions.push(AppAction::ThreadRootProjectionObserved {
            room_id: "!room-0:example.invalid".to_owned(),
            root_event_id: format!("$root-{index}:example.invalid"),
            activity_event_id: format!("$activity-{index}:example.invalid"),
            activity_timestamp_ms: Some(index as u64),
        });
        actions.push(AppAction::MediaDownloadUpdated {
            room_id: "!room-0:example.invalid".to_owned(),
            event_id: format!("$media-{index}:example.invalid"),
            state: TimelineMediaDownloadState::Pending { progress: None },
        });
    }
    runtime.inject_actions(actions).await;
    wait_for_generation(&runtime, before_timeline).await;
    for _ in 0..2 {
        tokio::time::advance(POLL_INTERVAL).await;
        settle_tasks().await;
    }
    assert_eq!(
        core_metrics::whole_state_snapshot_clones(),
        0,
        "timeline-only updates and ticks must not clone whole AppState snapshots"
    );
    assert_eq!(
        core_metrics::room_fact_visits(),
        0,
        "timeline-only updates must not visit room facts"
    );
    assert_eq!(
        log.room_visits(),
        0,
        "timeline-only updates must not rescan joined rooms"
    );
    assert_eq!(
        log.baseline_writes(),
        0,
        "timeline-only updates must not rewrite room baselines"
    );

    let _ = shutdown_tx.send(true);
    settle_tasks().await;
}

async fn spawn_test_poller(
    accounts: Arc<dyn BridgeAccounts>,
) -> (Arc<EventLog>, tokio::sync::watch::Sender<bool>) {
    let log = Arc::new(EventLog::new());
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    spawn_poller(Arc::clone(&accounts), Arc::clone(&log), shutdown_rx);
    (log, shutdown_tx)
}

async fn wait_for_baseline(log: &EventLog, expected: usize) {
    for _ in 0..4_000 {
        if log.seen.lock().expect("seen").len() == expected {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "baseline did not reach {expected} rooms: {}",
        log.seen.lock().expect("seen").len()
    );
}

async fn advance_tick() {
    tokio::time::advance(POLL_INTERVAL).await;
    settle_tasks().await;
}

async fn update_rooms(runtime: &CoreRuntime, rooms: Vec<RoomSummary>) {
    let baseline = runtime.attach().state_generation();
    runtime
        .inject_actions(vec![AppAction::RoomListUpdated {
            spaces: Vec::new(),
            rooms,
        }])
        .await;
    wait_for_generation(runtime, baseline).await;
}

fn replace_room(
    rooms: &mut [RoomSummary],
    index: usize,
    label: &str,
    event_id: Option<&str>,
    unread: u64,
    highlight: u64,
    recency: Option<u64>,
) {
    let room_id = rooms[index].room_id.clone();
    rooms[index] = synthetic_room(&room_id, label, event_id, unread, highlight, recency);
}

fn reference_sample(log: &EventLog, accounts: &dyn BridgeAccounts) {
    for account in accounts.accounts() {
        log.observe_snapshot(&account.id, &account.connection.snapshot());
    }
}

async fn seed_unrelated(
    runtime: &CoreRuntime,
    active_room_id: &str,
    thread_roots: usize,
    timeline_entries: usize,
) {
    if thread_roots == 0 && timeline_entries == 0 {
        return;
    }
    let baseline = runtime.attach().state_generation();
    let mut actions = Vec::with_capacity(thread_roots + timeline_entries + 1);
    // A timeline entry advances the published generation and waits for the
    // whole batch; thread-root projections are snapshot-only state.
    actions.push(AppAction::MediaDownloadUpdated {
        room_id: active_room_id.to_owned(),
        event_id: "$seed-media:example.invalid".to_owned(),
        state: TimelineMediaDownloadState::Pending { progress: None },
    });
    for index in 0..thread_roots {
        actions.push(AppAction::ThreadRootProjectionObserved {
            room_id: active_room_id.to_owned(),
            root_event_id: format!("$seed-root-{index}:example.invalid"),
            activity_event_id: format!("$seed-activity-{index}:example.invalid"),
            activity_timestamp_ms: Some(index as u64),
        });
    }
    for index in 0..timeline_entries {
        actions.push(AppAction::MediaDownloadUpdated {
            room_id: active_room_id.to_owned(),
            event_id: format!("$seed-timeline-{index}:example.invalid"),
            state: TimelineMediaDownloadState::Pending { progress: None },
        });
    }
    // A barrier action that always publishes a delta even if the timeline
    // actions were no-ops for the current selection.
    actions.push(AppAction::RoomListFilterSelected {
        filter: koushi_state::RoomListFilter::People,
    });
    runtime.inject_actions(actions).await;
    wait_for_generation(runtime, baseline).await;
}

fn one_account(id: &str, runtime: &Arc<CoreRuntime>) -> SyntheticAccount {
    SyntheticAccount {
        id: id.to_owned(),
        runtime: Arc::clone(runtime),
        media_cache_dir: PathBuf::from("."),
    }
}

#[tokio::test(start_paused = true)]
async fn one_changed_room_work_counts_do_not_scale_with_unrelated_state() {
    use koushi_core::room_event_view::counters as core_metrics;

    for (room_count, thread_roots, timeline_entries) in [(8, 0, 0), (8, 200, 200), (32, 200, 200)] {
        let (runtime, _stores) = signed_in_runtime().await;
        seed_rooms(&runtime, synthetic_rooms(room_count)).await;
        seed_unrelated(
            &runtime,
            "!room-0:example.invalid",
            thread_roots,
            timeline_entries,
        )
        .await;
        let accounts = Arc::new(SyntheticAccounts::new(vec![one_account(A, &runtime)]));
        let accounts_dyn: Arc<dyn BridgeAccounts> = accounts.clone();
        let (log, shutdown_tx) = spawn_test_poller(Arc::clone(&accounts_dyn)).await;
        wait_for_baseline(&log, room_count).await;
        let reference = EventLog::new();
        reference_sample(&reference, accounts_dyn.as_ref());

        let mut rooms = synthetic_rooms(room_count);
        replace_room(
            &mut rooms,
            3,
            "Changed room",
            Some("$changed:example.invalid"),
            5,
            2,
            Some(999),
        );
        core_metrics::reset();
        log.reset_metrics();
        update_rooms(&runtime, rooms).await;
        assert_eq!(
            core_metrics::room_fact_visits(),
            1,
            "the producer must project only the changed room ({room_count} rooms, {thread_roots} roots, {timeline_entries} timeline entries)"
        );
        advance_tick().await;
        assert_eq!(
            core_metrics::whole_state_snapshot_clones(),
            0,
            "the tick must not clone whole AppState snapshots"
        );
        assert_eq!(
            core_metrics::room_fact_visits(),
            1,
            "one changed room must stay one producer room visit"
        );
        assert_eq!(
            log.room_visits(),
            1,
            "the sampler must visit only the changed room"
        );
        assert_eq!(
            log.baseline_writes(),
            1,
            "only the changed room's baseline may be written"
        );
        let records = log.after(A, 0);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].room_id, "!room-3:example.invalid");
        assert_eq!(records[0].room_name, "Changed room");
        assert_eq!(
            records[0].event_id.as_deref(),
            Some("$changed:example.invalid")
        );
        assert_eq!(records[0].unread_count, 5);
        assert_eq!(records[0].highlight_count, 2);
        assert_eq!(records[0].recency_stamp, Some(999));

        reference_sample(&reference, accounts_dyn.as_ref());
        assert_eq!(
            log.after(A, 0),
            reference.after(A, 0),
            "ordered records must match the current sampler"
        );
        let _ = shutdown_tx.send(true);
        settle_tasks().await;
    }
}

#[tokio::test(start_paused = true)]
async fn account_isolation_changes_only_the_changed_account() {
    use koushi_core::room_event_view::counters as core_metrics;

    let (runtime_a, _stores_a) = signed_in_runtime().await;
    let (runtime_b, _stores_b) = signed_in_runtime().await;
    seed_rooms(&runtime_a, synthetic_rooms(4)).await;
    seed_rooms(&runtime_b, synthetic_rooms(4)).await;
    let accounts = Arc::new(SyntheticAccounts::new(vec![
        one_account(A, &runtime_a),
        one_account(B, &runtime_b),
    ]));
    let accounts_dyn: Arc<dyn BridgeAccounts> = accounts.clone();
    let (log, shutdown_tx) = spawn_test_poller(Arc::clone(&accounts_dyn)).await;
    wait_for_baseline(&log, 8).await;
    let reference = EventLog::new();
    reference_sample(&reference, accounts_dyn.as_ref());

    let mut rooms_b = synthetic_rooms(4);
    replace_room(
        &mut rooms_b,
        1,
        "Account B room 1",
        Some("$b-changed:example.invalid"),
        3,
        1,
        Some(42),
    );
    core_metrics::reset();
    log.reset_metrics();
    update_rooms(&runtime_b, rooms_b).await;
    advance_tick().await;
    assert_eq!(core_metrics::whole_state_snapshot_clones(), 0);
    assert_eq!(core_metrics::room_fact_visits(), 1);
    assert_eq!(log.room_visits(), 1);
    assert_eq!(log.baseline_writes(), 1);
    assert!(log.after(A, 0).is_empty());
    assert_eq!(log.after(B, 0).len(), 1);
    assert_eq!(log.after(B, 0)[0].room_id, "!room-1:example.invalid");

    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    assert_eq!(log.after(B, 0), reference.after(B, 0));
    let _ = shutdown_tx.send(true);
    settle_tasks().await;
}

#[tokio::test(start_paused = true)]
async fn replacement_connection_with_same_generation_reobserves_a_new_view() {
    use koushi_core::room_event_view::counters as core_metrics;

    let (runtime_a, _stores_a) = signed_in_runtime().await;
    seed_rooms(&runtime_a, synthetic_rooms(4)).await;
    let accounts = Arc::new(SyntheticAccounts::new(vec![one_account(A, &runtime_a)]));
    let accounts_dyn: Arc<dyn BridgeAccounts> = accounts.clone();
    let (log, shutdown_tx) = spawn_test_poller(Arc::clone(&accounts_dyn)).await;
    wait_for_baseline(&log, 4).await;
    let reference = EventLog::new();
    reference_sample(&reference, accounts_dyn.as_ref());

    let connection_a = runtime_a.attach();
    let replacement = runtime_a.attach();
    assert_eq!(
        connection_a.state_generation(),
        replacement.state_generation(),
        "replacement connection has the same generation"
    );
    assert!(Arc::ptr_eq(
        &connection_a.room_event_view(),
        &replacement.room_event_view()
    ));

    // A second runtime driven through the same actions lands on the same
    // numeric generation, but its view is a different account lifetime and has
    // one changed room.
    let (runtime_b, _stores_b) = signed_in_runtime().await;
    let mut rooms_b = synthetic_rooms(4);
    replace_room(
        &mut rooms_b,
        2,
        "Replacement room 2",
        Some("$replacement:example.invalid"),
        1,
        0,
        Some(7),
    );
    seed_rooms(&runtime_b, rooms_b).await;
    assert_eq!(
        runtime_b.attach().state_generation(),
        runtime_a.attach().state_generation(),
        "replacement runtime has the same generation"
    );
    core_metrics::reset();
    log.reset_metrics();
    accounts.replace_runtime(0, Arc::clone(&runtime_b));
    advance_tick().await;
    assert_eq!(core_metrics::whole_state_snapshot_clones(), 0);
    assert_eq!(
        log.room_visits(),
        4,
        "a new view_id rechecks every current room"
    );
    assert_eq!(
        log.baseline_writes(),
        1,
        "only the changed event rewrites its baseline"
    );
    assert_eq!(log.after(A, 0).len(), 1);
    assert_eq!(
        log.after(A, 0)[0].event_id.as_deref(),
        Some("$replacement:example.invalid")
    );
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));

    // Replacing the connection to that same runtime changes nothing.
    log.reset_metrics();
    advance_tick().await;
    assert_eq!(log.room_visits(), 0);
    assert_eq!(log.baseline_writes(), 0);
    let _ = shutdown_tx.send(true);
    settle_tasks().await;
}

#[tokio::test(start_paused = true)]
async fn feed_scenarios_match_reference_sampler() {
    use koushi_state::RoomListSource;

    let (runtime, _stores) = signed_in_runtime().await;
    let base_rooms = synthetic_rooms(4);
    seed_rooms(&runtime, base_rooms.clone()).await;
    let accounts = Arc::new(SyntheticAccounts::new(vec![one_account(A, &runtime)]));
    let accounts_dyn: Arc<dyn BridgeAccounts> = accounts.clone();
    let (log, shutdown_tx) = spawn_test_poller(Arc::clone(&accounts_dyn)).await;
    wait_for_baseline(&log, 4).await;
    let reference = EventLog::new();
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));

    // Burst between ticks coalesces to the latest event.
    let mut rooms = base_rooms.clone();
    replace_room(
        &mut rooms,
        0,
        "Synthetic room 0",
        Some("$e2"),
        0,
        0,
        Some(10),
    );
    update_rooms(&runtime, rooms.clone()).await;
    replace_room(
        &mut rooms,
        0,
        "Synthetic room 0",
        Some("$e3"),
        0,
        0,
        Some(11),
    );
    update_rooms(&runtime, rooms.clone()).await;
    advance_tick().await;
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    assert_eq!(log.after(A, 0).len(), 1);
    assert_eq!(log.after(A, 0)[0].event_id.as_deref(), Some("$e3"));

    let mut current = rooms;
    // A burst that returns to the baseline event before the tick emits nothing
    // and rewrites no baseline.
    let mut rooms = current.clone();
    replace_room(
        &mut rooms,
        1,
        "Synthetic room 1",
        Some("$transient"),
        0,
        0,
        Some(12),
    );
    update_rooms(&runtime, rooms.clone()).await;
    update_rooms(&runtime, current.clone()).await;
    log.reset_metrics();
    advance_tick().await;
    assert_eq!(log.room_visits(), 0);
    assert_eq!(log.baseline_writes(), 0);
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    assert_eq!(log.after(A, 0).len(), 1);

    // Latest event becoming absent appends a record with absent sender fields.
    let mut rooms = current.clone();
    replace_room(&mut rooms, 2, "Synthetic room 2", None, 0, 0, None);
    update_rooms(&runtime, rooms.clone()).await;
    current = rooms;
    advance_tick().await;
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    let last = log.after(A, 0).last().cloned().expect("absent record");
    assert_eq!(last.room_id, "!room-2:example.invalid");
    assert_eq!(last.event_id, None);
    assert_eq!(last.sender_id, None);
    assert_eq!(last.sender_label, None);

    // Leave emits nothing; rejoin with the same event keeps the retained
    // baseline silently; rejoin with a different event emits.
    let without_room_3: Vec<RoomSummary> = current
        .iter()
        .filter(|room| room.room_id != "!room-3:example.invalid")
        .cloned()
        .collect();
    update_rooms(&runtime, without_room_3.clone()).await;
    advance_tick().await;
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    let before_rejoin = log.after(A, 0).len();

    let mut rejoined_same = without_room_3.clone();
    rejoined_same.push(base_rooms[3].clone());
    update_rooms(&runtime, rejoined_same.clone()).await;
    log.reset_metrics();
    advance_tick().await;
    assert_eq!(log.baseline_writes(), 0);
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    assert_eq!(log.after(A, 0).len(), before_rejoin);

    update_rooms(&runtime, without_room_3.clone()).await;
    advance_tick().await;
    let mut rejoined_changed = without_room_3;
    rejoined_changed.push(synthetic_room(
        "!room-3:example.invalid",
        "Rejoined room 3",
        Some("$rejoin:example.invalid"),
        0,
        0,
        Some(20),
    ));
    update_rooms(&runtime, rejoined_changed.clone()).await;
    current = rejoined_changed;
    advance_tick().await;
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    assert_eq!(log.after(A, 0).len(), before_rejoin + 1);
    assert_eq!(
        log.after(A, 0)
            .last()
            .and_then(|record| record.event_id.as_deref()),
        Some("$rejoin:example.invalid")
    );

    // A new room seeds a baseline silently on its first sample.
    let mut with_new_room = current.clone();
    with_new_room.push(synthetic_room(
        "!room-new:example.invalid",
        "New room",
        Some("$new-seed:example.invalid"),
        0,
        0,
        Some(30),
    ));
    update_rooms(&runtime, with_new_room.clone()).await;
    log.reset_metrics();
    advance_tick().await;
    assert_eq!(log.baseline_writes(), 1, "only the new room is seeded");
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));
    assert_eq!(
        log.after(A, 0).len(),
        before_rejoin + 1,
        "a new room's first sample is not news"
    );

    // Invites are not sampled and do not update the room view.
    log.reset_metrics();
    let invites = vec![
        serde_json::from_value(json!({
            "room_id": "!invited:example.invalid", "display_name": "Synthetic invitation",
            "topic": null, "inviter_display_name": null, "is_dm": false
        }))
        .expect("invite"),
    ];
    let baseline = runtime.attach().state_generation();
    runtime
        .inject_actions(vec![AppAction::RoomListSnapshotAuthoritative {
            generation: 0,
            source: RoomListSource::Cache,
            spaces: Vec::new(),
            rooms: with_new_room,
            invites,
        }])
        .await;
    wait_for_generation(&runtime, baseline).await;
    advance_tick().await;
    assert_eq!(log.room_visits(), 0);
    assert_eq!(log.baseline_writes(), 0);
    reference_sample(&reference, accounts_dyn.as_ref());
    assert_eq!(log.after(A, 0), reference.after(A, 0));

    let _ = shutdown_tx.send(true);
    settle_tasks().await;
}

#[tokio::test(start_paused = true)]
async fn poller_keeps_cadence_first_sample_silence_waiterless_changes_and_shutdown() {
    let (runtime, _stores) = signed_in_runtime().await;
    seed_rooms(&runtime, synthetic_rooms(2)).await;
    let accounts = Arc::new(SyntheticAccounts::new(vec![one_account(A, &runtime)]));
    let accounts_dyn: Arc<dyn BridgeAccounts> = accounts.clone();
    let (log, shutdown_tx) = spawn_test_poller(Arc::clone(&accounts_dyn)).await;
    wait_for_baseline(&log, 2).await;
    assert_eq!(log.after(A, 0).len(), 0, "first sample is silent");
    let cursor = log.cursor_for(A, 0);

    let mut rooms = synthetic_rooms(2);
    replace_room(
        &mut rooms,
        0,
        "Synthetic room 0",
        Some("$cadence"),
        0,
        0,
        Some(50),
    );
    update_rooms(&runtime, rooms.clone()).await;
    tokio::time::advance(Duration::from_millis(1_999)).await;
    settle_tasks().await;
    assert_eq!(
        log.after(A, 0).len(),
        0,
        "the poller must not sample before the two-second boundary"
    );
    tokio::time::advance(Duration::from_millis(1)).await;
    settle_tasks().await;
    assert_eq!(log.after(A, 0).len(), 1);

    // The change happened while nobody was waiting; the cursor from before it
    // still sees the sampled record.
    let result = wait_for_events(&log, A, Some(&cursor), 0)
        .await
        .expect("waiterless change is retained");
    assert_eq!(result["events"].as_array().map(Vec::len), Some(1));
    assert_eq!(result["events"][0]["event_id"], "$cadence");

    // A burst coalesces into one record.
    replace_room(
        &mut rooms,
        0,
        "Synthetic room 0",
        Some("$burst-1"),
        0,
        0,
        Some(51),
    );
    update_rooms(&runtime, rooms.clone()).await;
    replace_room(
        &mut rooms,
        0,
        "Synthetic room 0",
        Some("$burst-2"),
        0,
        0,
        Some(52),
    );
    update_rooms(&runtime, rooms.clone()).await;
    advance_tick().await;
    assert_eq!(log.after(A, 0).len(), 2);
    assert_eq!(log.after(A, 0)[1].event_id.as_deref(), Some("$burst-2"));

    // Shutdown stops further samples even with another pending change.
    replace_room(
        &mut rooms,
        0,
        "Synthetic room 0",
        Some("$after-stop"),
        0,
        0,
        Some(53),
    );
    update_rooms(&runtime, rooms).await;
    let _ = shutdown_tx.send(true);
    settle_tasks().await;
    advance_tick().await;
    assert_eq!(
        log.after(A, 0).len(),
        2,
        "shutdown must stop the poller before the next sample"
    );
}
