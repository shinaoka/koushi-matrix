use std::collections::{BTreeSet, HashMap};

use std::sync::{Arc, Mutex};

use std::time::Duration;

use koushi_sdk::{MatrixClientSession, MatrixLiveTailRefreshOutcome};

use koushi_state::AppAction;

use matrix_sdk_ui::timeline::{GapRepairProjectionId, TimelineFocus};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::account_work::{AccountWorkKind, AccountWorkScheduler};
#[cfg(test)]
use crate::causal_projection::{CAUSAL_PROJECTION_DOMAIN_BIT, CAUSAL_PROJECTION_SERIAL_MAX};
use crate::causal_projection::{
    CausalProjectionDomain, CausalProjectionId, CausalProjectionOperationId,
    next_causal_projection_serial,
};
use crate::executor;
use crate::link_preview::LinkPreviewContext;
use koushi_protocol::command::TimelineCommand;
use koushi_protocol::event::{
    CoreEvent, PaginationDirection, PaginationState, ThreadSummaryDto, TimelineBottomArrival,
    TimelineEvent, TimelineFormattedBody, TimelineItemId, TimelineReadStateSync,
    TimelineUnreadPosition, TimelineViewportObservation,
};
use koushi_protocol::failure::{CoreFailure, TimelineFailureKind};
#[cfg(any(test, feature = "test-hooks"))]
use koushi_protocol::ids::AccountKey;
use koushi_protocol::ids::{
    RequestId, TimelineBatchId, TimelineGeneration, TimelineKey, TimelineKind,
};

use crate::live_tail_freshness::{
    FOREGROUND_LIVE_TAIL_LIMIT, LiveTailRefreshCoordinator, LiveTailSchedulerAction,
};

use crate::threads_list::ThreadRootProjectionService;
use koushi_sdk::MatrixLiveTailRefreshOutcome as LiveTailRefreshOutcome;

use koushi_diagnostics::DiagnosticValue;
use koushi_state::{SessionInfo, SessionState};

use crate::runtime::CoreRuntime;
use koushi_protocol::command::CoreCommand;

use super::super::actor::{
    TimelineActor, TimelineActorCleanupIngress, TimelineActorCleanupState, TimelineActorControl,
    TimelineActorHandle, TimelineActorMessage,
};
use super::super::display_projection::apply_timeline_diffs_to_items;
use super::super::gap_repair::{
    CausalProjectionObservation, TimelineGapProjectionCompletion, TimelineGapProjectionCorrelation,
    live_tail_causal_projection_operation, observe_causal_projection,
};
use super::super::item_projection::{
    sdk_item_to_timeline_item, sdk_vector_diffs_to_timeline_diffs, timeline_item_event_id,
};
use super::super::manager::{TimelineManagerActor, TimelineManagerControl, TimelineMessage};
use super::super::outbound_send::{
    SharedSendCompletionCoordinator, TimelineSendEnqueueContext, TimelineSendTerminalIngress,
};
use super::super::read_state::ReadActorApplyKind;
use super::super::relay::koushi_timeline_builder;
use super::super::test_support::{
    fake_rid, focused_key, gap_demand_test_actor_handle, live_tail_test_manager, room_key,
    test_timeline_actor_handle, thread_key, timeline_item,
};
use super::super::thread_projection::ThreadAttentionTracker;
use super::{
    InitialItemsRequestIdentity, NavigationProjectionCleanup, NavigationProjectionIngress,
    NavigationProjectionIntent, PaginationAttempt, ROOM_REPLAY_INITIAL_ITEMS_MAX,
    TimelineActorGenerationGate, acquire_pagination_permit_and_emit_paginating,
    activity_row_from_timeline_item, align_first_unread_display_to_display_rows,
    align_read_marker_display_to_display_rows, backward_pagination_changed_oldest_edge,
    bounded_paginate_with, derive_timeline_navigation_snapshot,
    derive_timeline_navigation_snapshot_with_read_state, emit_initial_items_for_generation,
    receive_navigation_projection, replay_initial_items_window, settled_pagination_state,
    should_hydrate_empty_initial_room_timeline, timeline_unread_consistency_diagnostic_event,
};

#[tokio::test]
async fn focused_projection_commit_does_not_require_a_core_event_consumer() {
    let key = focused_key();
    let request_id = fake_rid(73);
    let (focused_projection_tx, mut focused_projection_rx) = mpsc::unbounded_channel();
    let generations = Arc::new(
        TimelineActorGenerationGate::with_focused_projection_commits(Some(focused_projection_tx)),
    );
    let actor_generation = generations.activate_after_quiescence(&key).await.generation;
    let (event_tx, event_rx) = broadcast::channel(1);
    drop(event_rx);
    let target_event_id = match &key.kind {
        TimelineKind::Focused { event_id, .. } => event_id.clone(),
        _ => unreachable!("focused test key"),
    };

    assert!(
        emit_initial_items_for_generation(
            &event_tx,
            &generations,
            &key,
            actor_generation,
            InitialItemsRequestIdentity::fresh(request_id),
            TimelineGeneration(0),
            vec![timeline_item(
                &target_event_id,
                Some("target"),
                "@alice:test",
                false
            )],
            Vec::new(),
        )
        .accepted
    );
    let committed = focused_projection_rx
        .recv()
        .await
        .expect("focused projection commit must use the private actor lane");
    assert_eq!(committed.projection_request_id, request_id);
    assert_eq!(committed.key, key);
    assert_eq!(committed.actor_generation, actor_generation);
    assert_eq!(committed.timeline_generation, TimelineGeneration(0));
    assert_eq!(committed.item_count, 1);
    assert!(committed.target_present);
}

/// #1796: a replay answers the subscribe that caused it. That identity is what
/// a completed navigation correlates with, so a repeat navigation settles on
/// its own replay; the renderer-facing event keeps the actor-owned projection
/// identity a remounted consumer acknowledges.
#[tokio::test]
async fn replay_projection_commit_answers_the_subscribing_cause() {
    let key = focused_key();
    let actor_projection_request_id = fake_rid(80);
    let cause_request_id = fake_rid(81);
    let (focused_projection_tx, mut focused_projection_rx) = mpsc::unbounded_channel();
    let generations = Arc::new(
        TimelineActorGenerationGate::with_focused_projection_commits(Some(focused_projection_tx)),
    );
    let actor_generation = generations.activate_after_quiescence(&key).await.generation;
    let (event_tx, mut event_rx) = broadcast::channel(4);
    let target_event_id = match &key.kind {
        TimelineKind::Focused { event_id, .. } => event_id.clone(),
        _ => unreachable!("focused test key"),
    };

    assert!(
        emit_initial_items_for_generation(
            &event_tx,
            &generations,
            &key,
            actor_generation,
            InitialItemsRequestIdentity::replay(
                actor_projection_request_id,
                Some(cause_request_id),
            ),
            TimelineGeneration(0),
            vec![timeline_item(
                &target_event_id,
                Some("target"),
                "@alice:test",
                false
            )],
            Vec::new(),
        )
        .accepted
    );
    let committed = focused_projection_rx
        .recv()
        .await
        .expect("a replay must publish a focused projection commit");
    assert_eq!(committed.projection_request_id, cause_request_id);
    let CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id,
        cause_request_id: event_cause_request_id,
        ..
    }) = event_rx.recv().await.expect("replayed initial items")
    else {
        panic!("replay must emit InitialItems");
    };
    assert_eq!(request_id, Some(actor_projection_request_id));
    assert_eq!(event_cause_request_id, Some(cause_request_id));
}

#[test]
fn eligibility_skips_redacted_and_own_rows_for_first_unread_and_newer_count() {
    let marker = timeline_item("$marker:test", Some("marker"), "@alice:test", false);
    let mut redacted = timeline_item("$redacted:test", Some("redacted"), "@alice:test", false);
    redacted.is_redacted = true;
    let valid = timeline_item("$valid:test", Some("valid"), "@bob:test", false);
    let own = timeline_item("$own:test", Some("own"), "@me:test", false);
    let items = vec![marker, redacted, valid, own];
    let observation = TimelineViewportObservation {
        first_visible_event_id: Some("$marker:test".to_owned()),
        last_visible_event_id: Some("$marker:test".to_owned()),
        bottom_arrival: TimelineBottomArrival::User,
        at_bottom: false,
        ..TimelineViewportObservation::default()
    };

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$marker:test"),
        &observation,
        Some("@me:test"),
    );

    assert_eq!(
        snapshot.first_unread_event_id.as_deref(),
        Some("$valid:test")
    );
    assert_eq!(snapshot.unread_event_count, 1);
    assert_eq!(snapshot.newer_event_count, 1);
}

/// #2151: the Jump bar says "new messages", so a join, leave, kick or ban below
/// the viewport (rows that carry a body and `TimelineMessageKind::Notice`) must
/// not be counted. A real `m.notice` message, a thread reply, an edited row and a
/// redacted row keep behaving as before.
#[test]
fn newer_message_count_excludes_membership_and_state_notices() {
    use koushi_protocol::event::TimelineMessageKind;
    let state_notice = |id: &str, body: &str| {
        let mut item = timeline_item(id, Some(body), "@bob:test", false);
        item.message_kind = TimelineMessageKind::Notice;
        item
    };
    let marker = timeline_item("$marker:test", Some("marker"), "@alice:test", false);
    let message = timeline_item("$m1:test", Some("hello"), "@bob:test", false);
    let join = state_notice("$join:test", "Bob joined the room");
    let leave = state_notice("$leave:test", "Carol left the room");
    let kick = state_notice("$kick:test", "Dave was kicked");
    let ban = state_notice("$ban:test", "Eve was banned");
    let mut bot_notice = timeline_item("$bot:test", Some("deploy done"), "@bot:test", false);
    bot_notice.message_kind = TimelineMessageKind::Notice;
    // A real message-like event is pinnable; a state notice is not.
    bot_notice.actions.can_pin = true;
    let mut edited = timeline_item("$edit:test", Some("fixed"), "@bob:test", false);
    edited.is_edited = true;
    let mut redacted = timeline_item("$red:test", Some("gone"), "@bob:test", false);
    redacted.is_redacted = true;
    let mut thread_reply = timeline_item("$thr:test", Some("reply"), "@bob:test", false);
    thread_reply.thread_root = Some("$m1:test".to_owned());
    let items = vec![
        marker,
        join,
        message,
        leave,
        kick,
        ban,
        bot_notice,
        edited,
        redacted,
        thread_reply,
    ];
    let observation = TimelineViewportObservation {
        first_visible_event_id: Some("$marker:test".to_owned()),
        last_visible_event_id: Some("$marker:test".to_owned()),
        bottom_arrival: TimelineBottomArrival::User,
        at_bottom: false,
        ..TimelineViewportObservation::default()
    };

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$marker:test"),
        &observation,
        Some("@me:test"),
    );

    // message + bot m.notice + edited message; not join/leave/kick/ban, not the
    // redacted row, not the thread reply.
    assert_eq!(snapshot.newer_event_count, 3);
    assert_eq!(snapshot.unread_event_count, 3);
    assert!(snapshot.can_jump_to_bottom);
}

#[test]
fn formatted_only_activity_rows_remain_eligible() {
    let mut item = timeline_item("$formatted:test", None, "@alice:test", false);
    item.formatted = Some(TimelineFormattedBody {
        html: "<b>formatted</b>".to_owned(),
        plain_text: "formatted".to_owned(),
        code_blocks: Vec::new(),
    });

    assert!(activity_row_from_timeline_item("!room:test", &item).is_some());
}

#[test]
fn backward_pagination_detects_only_a_changed_oldest_edge_as_prepend() {
    assert!(!backward_pagination_changed_oldest_edge(None, None));
    assert!(backward_pagination_changed_oldest_edge(None, Some("older")));
    assert!(!backward_pagination_changed_oldest_edge(
        Some("current"),
        Some("current")
    ));
    assert!(backward_pagination_changed_oldest_edge(
        Some("current"),
        Some("older")
    ));
}

/// #2611: backward pagination at the oldest loaded boundary broadcasts
/// `Paginating` immediately before waiting on `ExplicitPagination` admission so
/// scheduler contention never produces a silent wait at the edge, while still
/// cancelling background work and holding SDK admission until the permit frees.
#[tokio::test]
async fn backward_pagination_publishes_paginating_before_scheduler_admission() {
    let scheduler = AccountWorkScheduler::default();
    let background = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
    let key = room_key();
    let generations = Arc::new(TimelineActorGenerationGate::default());
    let actor_generation = generations.activate_after_quiescence(&key).await.generation;
    let (event_tx, mut event_rx) = broadcast::channel(8);

    let admission = tokio::spawn(acquire_pagination_permit_and_emit_paginating(
        fake_rid(91),
        key.clone(),
        event_tx.clone(),
        Arc::clone(&generations),
        actor_generation,
        scheduler,
        PaginationDirection::Backward,
    ));

    tokio::time::timeout(Duration::from_secs(1), background.cancelled())
        .await
        .expect("queued pagination must ask background work to yield");
    let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
        .await
        .expect("backward Paginating must publish before scheduler admission completes")
        .expect("timeline event sender must remain open");
    assert!(matches!(
        event,
        CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
            request_id: Some(request_id),
            key: event_key,
            direction: PaginationDirection::Backward,
            state: PaginationState::Paginating,
            ..
        }) if request_id == fake_rid(91) && event_key == key
    ));
    assert!(
        !admission.is_finished(),
        "scheduler permit must stay withheld until background work releases the slot"
    );

    drop(background);
    let permit = tokio::time::timeout(Duration::from_secs(1), admission)
        .await
        .expect("pagination admission must finish after the slot is released")
        .expect("pagination admission task must not panic")
        .expect("the active actor generation must receive a permit");
    assert!(
        matches!(
            event_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ),
        "Paginating must not be published a second time after scheduler admission"
    );
    drop(permit);
}

#[tokio::test]
async fn backward_pagination_rejects_stale_generation_before_and_during_permit_wait() {
    let scheduler = AccountWorkScheduler::default();
    let key = room_key();
    let generations = Arc::new(TimelineActorGenerationGate::default());
    let stale_generation = generations.activate_after_quiescence(&key).await.generation;
    let current_generation = generations.activate_after_quiescence(&key).await.generation;
    let (event_tx, mut event_rx) = broadcast::channel(8);

    // Already stale before queuing: neither broadcast Paginating nor return a permit.
    let stale_result = acquire_pagination_permit_and_emit_paginating(
        fake_rid(92),
        key.clone(),
        event_tx.clone(),
        Arc::clone(&generations),
        stale_generation,
        scheduler.clone(),
        PaginationDirection::Backward,
    )
    .await;
    assert!(stale_result.is_none());
    assert!(matches!(
        event_rx.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    // Replaced while waiting for the permit: Paginating published under the
    // then-active generation, replacement completes without deadlock (no lease
    // held across `.await`), and admission returns None so no stale SDK call runs.
    let background = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
    let admission = tokio::spawn(acquire_pagination_permit_and_emit_paginating(
        fake_rid(93),
        key.clone(),
        event_tx,
        Arc::clone(&generations),
        current_generation,
        scheduler,
        PaginationDirection::Backward,
    ));

    tokio::time::timeout(Duration::from_secs(1), background.cancelled())
        .await
        .expect("queued pagination must ask background work to yield");
    let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
        .await
        .expect("active generation must publish Paginating before waiting")
        .expect("timeline event sender must remain open");
    assert!(matches!(
        event,
        CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
            request_id: Some(request_id),
            direction: PaginationDirection::Backward,
            state: PaginationState::Paginating,
            ..
        }) if request_id == fake_rid(93)
    ));

    let _replacement = tokio::time::timeout(
        Duration::from_secs(1),
        generations.activate_after_quiescence(&key),
    )
    .await
    .expect("actor replacement must not block while backward pagination awaits permit");

    drop(background);
    let permit = tokio::time::timeout(Duration::from_secs(1), admission)
        .await
        .expect("admission task must settle once the permit is released")
        .expect("admission task must not panic");
    assert!(
        permit.is_none(),
        "a generation replaced while waiting for admission must not receive a permit"
    );
}

#[tokio::test]
async fn forward_pagination_waits_for_permit_before_publishing_paginating() {
    let scheduler = AccountWorkScheduler::default();
    let background = scheduler.acquire(AccountWorkKind::SearchCrawl).await;
    let key = room_key();
    let generations = Arc::new(TimelineActorGenerationGate::default());
    let actor_generation = generations.activate_after_quiescence(&key).await.generation;
    let (event_tx, mut event_rx) = broadcast::channel(8);

    let admission = tokio::spawn(acquire_pagination_permit_and_emit_paginating(
        fake_rid(94),
        key.clone(),
        event_tx,
        Arc::clone(&generations),
        actor_generation,
        scheduler,
        PaginationDirection::Forward,
    ));

    tokio::time::timeout(Duration::from_secs(1), background.cancelled())
        .await
        .expect("queued forward pagination must ask background work to yield");
    assert!(
        matches!(
            event_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ),
        "forward Paginating remains unpublished while scheduler admission is pending"
    );

    drop(background);
    let permit = tokio::time::timeout(Duration::from_secs(1), admission)
        .await
        .expect("forward pagination admission must finish after the slot is released")
        .expect("forward pagination admission task must not panic")
        .expect("the active actor generation must receive a permit");
    let event = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
        .await
        .expect("forward Paginating must publish after scheduler admission")
        .expect("timeline event sender must remain open");
    assert!(matches!(
        event,
        CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
            request_id: Some(request_id),
            key: event_key,
            direction: PaginationDirection::Forward,
            state: PaginationState::Paginating,
            ..
        }) if request_id == fake_rid(94) && event_key == key
    ));
    drop(permit);
}

/// #2611: end-to-end actor backward page at the oldest loaded boundary emits
/// `Paginating` before `ExplicitPagination` admission while keeping the SDK
/// `/messages` call behind the scheduler permit.
#[tokio::test]
async fn backward_actor_pagination_broadcasts_paginating_before_permit_and_preserves_sdk_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!issue-2611-early-paginating:example.org");
    let loaded = matrix_sdk::ruma::event_id!("$loaded:example.org");
    let older = matrix_sdk::ruma::event_id!("$older:example.org");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Bob);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_limited()
                .set_timeline_prev_batch("before-loaded")
                .add_timeline_event(factory.text_msg("loaded").event_id(loaded).into_raw_sync()),
        )
        .await;
    server.mock_get_members().ok(vec![]).mount().await;

    let messages_hits = Arc::new(AtomicUsize::new(0));
    let hits_for_mock = Arc::clone(&messages_hits);
    let older_event = factory
        .text_msg("older")
        .event_id(older)
        .into_raw_timeline();
    server
        .mock_room_messages()
        .match_from("before-loaded")
        .respond_with(move |_req: &wiremock::Request| {
            hits_for_mock.fetch_add(1, Ordering::SeqCst);
            wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "start": "before-loaded",
                "chunk": [older_event],
            }))
        })
        .expect(1)
        .mount()
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("room timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".into(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(16);
    manager.action_tx = action_tx;
    let _drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(2610),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    // Wait for initial projection to settle at the oldest loaded boundary.
    executor::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::InitialItems { key: event_key, .. }) =
                events.recv().await.expect("timeline event")
                && event_key == key
            {
                break;
            }
        }
    })
    .await
    .expect("initial items must publish");

    // Hold the account work scheduler with background crawl work before requesting
    // a backward page at the oldest loaded boundary.
    let background = manager
        .account_work
        .acquire(AccountWorkKind::SearchCrawl)
        .await;
    actor
        .send(TimelineActorMessage::Paginate {
            request_id: fake_rid(2611),
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;

    // Paginating must arrive BEFORE the background permit is released, and
    // background work must be asked to yield, while `/messages` stays gated.
    executor::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                direction: PaginationDirection::Backward,
                state: PaginationState::Paginating,
                ..
            }) = events.recv().await.expect("timeline event")
                && rid == fake_rid(2611)
                && event_key == key
            {
                break;
            }
        }
    })
    .await
    .expect("Paginating must broadcast before ExplicitPagination permit is granted");
    executor::timeout(Duration::from_secs(2), background.cancelled())
        .await
        .expect("queued backward pagination must signal background work to yield");
    assert_eq!(
        messages_hits.load(Ordering::SeqCst),
        0,
        "SDK /messages call must wait until ExplicitPagination permit is granted"
    );

    // Release the scheduler slot: SDK /messages runs and pagination settles.
    drop(background);
    let terminal_state = executor::timeout(Duration::from_secs(5), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                direction: PaginationDirection::Backward,
                state,
                ..
            }) = events.recv().await.expect("timeline event")
                && rid == fake_rid(2611)
                && event_key == key
                && state != PaginationState::Paginating
            {
                break state;
            }
        }
    })
    .await
    .expect("backward pagination must settle after permit release");
    assert!(matches!(
        terminal_state,
        PaginationState::Idle | PaginationState::EndReached
    ));
    assert_eq!(
        messages_hits.load(Ordering::SeqCst),
        1,
        "SDK /messages must execute once after permit release"
    );
}

struct RoomPaginationHarness {
    actor: TimelineActorHandle,
    events: broadcast::Receiver<CoreEvent>,
    account_work: AccountWorkScheduler,
    key: TimelineKey,
    timeline: Arc<matrix_sdk_ui::timeline::Timeline>,
    _server: matrix_sdk::test_utils::mocks::MatrixMockServer,
}

async fn spawn_room_pagination_harness(
    room_id: &matrix_sdk::ruma::RoomId,
    event_count: usize,
    limited_prev_batch: Option<&str>,
    expected_messages: u64,
) -> RoomPaginationHarness {
    use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Bob);
    let mut sync = JoinedRoomBuilder::new(room_id);
    if let Some(prev_batch) = limited_prev_batch {
        sync = sync
            .set_timeline_limited()
            .set_timeline_prev_batch(prev_batch);
    }
    let mut ts = 1_000_u64;
    for index in 0..event_count {
        ts += 1_000;
        let event_id = matrix_sdk::ruma::OwnedEventId::try_from(format!(
            "$pagination-event-{index}:example.org"
        ))
        .expect("synthetic event id");
        sync = sync.add_timeline_event(
            factory
                .text_msg(format!("message {index}"))
                .event_id(event_id)
                .server_ts(ts)
                .into_raw_sync(),
        );
    }
    server.sync_room(&client, sync).await;
    server.mock_get_members().ok(vec![]).mount().await;
    let messages_mock = server.mock_room_messages();
    let messages_mock = if let Some(prev_batch) = limited_prev_batch {
        messages_mock.match_from(prev_batch)
    } else {
        messages_mock
    };
    messages_mock
        .ok(RoomMessagesResponseTemplate::default())
        .expect(expected_messages)
        .mount()
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("room timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".into(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(16);
    manager.action_tx = action_tx;
    let _drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(1024).0;
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        Arc::clone(&timeline),
        session,
        fake_rid(2600),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    executor::timeout(Duration::from_secs(5), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::InitialItems { key: event_key, .. }) =
                events.recv().await.expect("timeline event")
                && event_key == key
            {
                break;
            }
        }
    })
    .await
    .expect("initial items must publish");

    RoomPaginationHarness {
        actor,
        events,
        account_work: manager.account_work.clone(),
        key,
        timeline,
        _server: server,
    }
}

async fn wait_for_pagination_paginating(
    events: &mut broadcast::Receiver<CoreEvent>,
    key: &TimelineKey,
    request_id: RequestId,
) {
    executor::timeout(Duration::from_secs(5), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                state: PaginationState::Paginating,
                ..
            }) = events.recv().await.expect("timeline event")
                && rid == request_id
                && event_key == *key
            {
                break;
            }
        }
    })
    .await
    .expect("pagination must publish Paginating");
}

/// A pagination request that arrives while another page is in flight is
/// queued, not dropped without a terminal event. The QA waiter waits for the
/// request's own `Paginating`/terminal pair; dropping it left it in
/// `awaiting_acceptance` until the lane deadline.
#[tokio::test]
async fn paginate_queued_behind_an_in_flight_page_settles_after_it() {
    let room_id = matrix_sdk::ruma::room_id!("!queued-pagination:example.org");
    let RoomPaginationHarness {
        actor,
        mut events,
        account_work,
        key,
        _server,
        ..
    } = spawn_room_pagination_harness(room_id, 1, Some("before-loaded"), 1).await;

    // Hold the scheduler slot so the first pagination stays in flight after it
    // publishes `Paginating`.
    let background = account_work.acquire(AccountWorkKind::SearchCrawl).await;
    let active_id = fake_rid(2613);
    actor
        .send(TimelineActorMessage::Paginate {
            request_id: active_id,
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;
    wait_for_pagination_paginating(&mut events, &key, active_id).await;

    // Queue a second request while the first page is still in flight.
    let queued_id = fake_rid(2614);
    actor
        .send(TimelineActorMessage::Paginate {
            request_id: queued_id,
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;
    let (barrier_tx, barrier_rx) = oneshot::channel();
    actor.send(TimelineActorMessage::Barrier(barrier_tx)).await;
    barrier_rx.await.expect("actor processed queued pagination");

    drop(background);
    let mut saw_paginating = [true, false];
    let mut saw_terminal = [false, false];
    executor::timeout(Duration::from_secs(5), async {
        while !(saw_terminal[0] && saw_terminal[1]) {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                direction: PaginationDirection::Backward,
                state,
                ..
            }) = events.recv().await.expect("timeline event")
                && event_key == key
            {
                let slot = if rid == active_id {
                    Some(0)
                } else if rid == queued_id {
                    Some(1)
                } else {
                    None
                };
                if let Some(slot) = slot {
                    match state {
                        PaginationState::Paginating => {
                            assert!(
                                !saw_paginating[slot],
                                "request {slot} published Paginating twice"
                            );
                            if slot == 1 {
                                assert!(
                                    saw_terminal[0],
                                    "queued request started before the active page settled"
                                );
                            }
                            saw_paginating[slot] = true;
                        }
                        PaginationState::Idle | PaginationState::EndReached => {
                            assert!(saw_paginating[slot], "request {slot} skipped Paginating");
                            assert!(
                                !saw_terminal[slot],
                                "request {slot} published a terminal state twice"
                            );
                            if slot == 1 {
                                assert!(
                                    saw_terminal[0],
                                    "queued request settled before the active page settled"
                                );
                            }
                            saw_terminal[slot] = true;
                        }
                        PaginationState::Failed { .. } => panic!("request {slot} failed"),
                    }
                }
            }
        }
    })
    .await
    .expect("both queued paginations must settle");
}

/// A window-only backward slide settles synchronously with `Paginating`
/// followed by `Idle` and never reaches the SDK.
#[tokio::test]
async fn window_only_backward_pagination_publishes_paginating_then_idle() {
    let room_id = matrix_sdk::ruma::room_id!("!window-only-pagination:example.org");
    let RoomPaginationHarness {
        actor,
        mut events,
        key,
        _server,
        ..
    } = spawn_room_pagination_harness(room_id, ROOM_REPLAY_INITIAL_ITEMS_MAX + 20, None, 0).await;

    let request_id = fake_rid(2621);
    actor
        .send(TimelineActorMessage::Paginate {
            request_id,
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;

    let mut states = Vec::new();
    executor::timeout(Duration::from_secs(5), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                direction: PaginationDirection::Backward,
                state,
                ..
            }) = events.recv().await.expect("timeline event")
                && rid == request_id
                && event_key == key
            {
                states.push(state);
                if state == PaginationState::Idle {
                    break;
                }
            }
        }
    })
    .await
    .expect("window-only backward page must settle");
    assert_eq!(
        states,
        vec![PaginationState::Paginating, PaginationState::Idle]
    );
}

/// Two queued requests that both settle synchronously (window-only slides) are
/// drained in FIFO order in one settlement pass instead of only the first one.
#[tokio::test]
async fn queued_window_only_paginations_are_drained_in_order() {
    let room_id = matrix_sdk::ruma::room_id!("!sync-drain-pagination:example.org");
    let RoomPaginationHarness {
        actor,
        mut events,
        account_work,
        key,
        timeline,
        _server,
    } = spawn_room_pagination_harness(room_id, ROOM_REPLAY_INITIAL_ITEMS_MAX + 140, None, 0).await;

    // Slide the bounded window back to canonical 0 so the next backward page is
    // a real SDK pagination instead of another window-only slide.
    for slide in 0..3 {
        let window_only_id = fake_rid(2624 + slide);
        actor
            .send(TimelineActorMessage::Paginate {
                request_id: window_only_id,
                direction: PaginationDirection::Backward,
                event_count: 20,
            })
            .await;
        executor::timeout(Duration::from_secs(5), async {
            loop {
                if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                    request_id: Some(rid),
                    key: event_key,
                    state: PaginationState::Idle,
                    ..
                }) = events.recv().await.expect("timeline event")
                    && rid == window_only_id
                    && event_key == key
                {
                    break;
                }
            }
        })
        .await
        .expect("window-only slide must settle");
    }

    let background = account_work.acquire(AccountWorkKind::SearchCrawl).await;
    let active_id = fake_rid(2631);
    actor
        .send(TimelineActorMessage::Paginate {
            request_id: active_id,
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;
    wait_for_pagination_paginating(&mut events, &key, active_id).await;

    // Put the display window back on the bounded live-edge suffix while the
    // active SDK page is still in flight. The queued requests then take the
    // synchronous window-only path when they are drained.
    let values = timeline.items().await;
    let (acknowledged, acknowledged_rx) = oneshot::channel();
    actor
        .send(TimelineActorMessage::TestInjectDiff {
            diffs: vec![
                // Empty the display slots first so the replacement cannot reuse
                // the previous positions and re-selects the bounded live edge.
                eyeball_im::VectorDiff::Reset {
                    values: eyeball_im::Vector::new(),
                },
                eyeball_im::VectorDiff::Reset { values },
            ],
            projections: BTreeSet::new(),
            acknowledged,
        })
        .await;
    acknowledged_rx.await.expect("diff batch acknowledged");

    let queued_ids = [fake_rid(2632), fake_rid(2633)];
    for request_id in queued_ids {
        actor
            .send(TimelineActorMessage::Paginate {
                request_id,
                direction: PaginationDirection::Backward,
                event_count: 20,
            })
            .await;
    }
    let (barrier_tx, barrier_rx) = oneshot::channel();
    actor.send(TimelineActorMessage::Barrier(barrier_tx)).await;
    barrier_rx
        .await
        .expect("actor processed queued paginations");

    drop(background);
    let mut active_terminal = false;
    let mut saw_paginating = [false, false];
    let mut saw_terminal = [false, false];
    executor::timeout(Duration::from_secs(5), async {
        while !(saw_terminal[0] && saw_terminal[1]) {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                direction: PaginationDirection::Backward,
                state,
                ..
            }) = events.recv().await.expect("timeline event")
                && event_key == key
            {
                if rid == active_id {
                    if state != PaginationState::Paginating {
                        active_terminal = true;
                    }
                    continue;
                }
                let slot = if rid == queued_ids[0] {
                    Some(0)
                } else if rid == queued_ids[1] {
                    Some(1)
                } else {
                    None
                };
                if let Some(slot) = slot {
                    match state {
                        PaginationState::Paginating => {
                            assert!(
                                !saw_paginating[slot],
                                "queued request {slot} published Paginating twice"
                            );
                            assert!(
                                active_terminal,
                                "queued request {slot} started before the active page settled"
                            );
                            if slot == 1 {
                                assert!(
                                    saw_terminal[0],
                                    "queued request 1 started before request 0 settled"
                                );
                            }
                            saw_paginating[slot] = true;
                        }
                        PaginationState::Idle => {
                            assert!(
                                saw_paginating[slot],
                                "queued request {slot} skipped Paginating"
                            );
                            assert!(
                                !saw_terminal[slot],
                                "queued request {slot} published Idle twice"
                            );
                            assert!(active_terminal);
                            if slot == 1 {
                                assert!(
                                    saw_terminal[0],
                                    "queued request 1 settled before request 0 settled"
                                );
                            }
                            saw_terminal[slot] = true;
                        }
                        PaginationState::EndReached | PaginationState::Failed { .. } => {
                            panic!(
                                "queued window-only request {slot} settled unexpectedly: {state:?}"
                            )
                        }
                    }
                }
            }
        }
    })
    .await
    .expect("both queued window-only paginations must settle");
}

/// Cancelling an in-flight pagination also settles queued requests and clears
/// them so a later unrelated page cannot replay stale requests.
#[tokio::test]
async fn cancel_pagination_settles_and_clears_queued_requests() {
    let room_id = matrix_sdk::ruma::room_id!("!cancel-pagination:example.org");
    let RoomPaginationHarness {
        actor,
        mut events,
        account_work,
        key,
        _server,
        ..
    } = spawn_room_pagination_harness(room_id, 1, Some("before-loaded"), 1).await;

    let background = account_work.acquire(AccountWorkKind::SearchCrawl).await;
    let active_id = fake_rid(2641);
    actor
        .send(TimelineActorMessage::Paginate {
            request_id: active_id,
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;
    wait_for_pagination_paginating(&mut events, &key, active_id).await;

    let queued_ids = [fake_rid(2642), fake_rid(2643)];
    for request_id in queued_ids {
        actor
            .send(TimelineActorMessage::Paginate {
                request_id,
                direction: PaginationDirection::Backward,
                event_count: 20,
            })
            .await;
    }
    let (barrier_tx, barrier_rx) = oneshot::channel();
    actor.send(TimelineActorMessage::Barrier(barrier_tx)).await;
    barrier_rx
        .await
        .expect("actor processed queued paginations");

    let cancel_id = fake_rid(2644);
    actor
        .send(TimelineActorMessage::CancelPagination {
            request_id: cancel_id,
        })
        .await;

    let expected_idle_ids = [cancel_id, queued_ids[0], queued_ids[1]];
    let mut idle_seen = [false, false, false];
    let mut queued_paginating = [false, false];
    executor::timeout(Duration::from_secs(5), async {
        while !idle_seen.iter().all(|seen| *seen) {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                direction: PaginationDirection::Backward,
                state,
                ..
            }) = events.recv().await.expect("timeline event")
                && event_key == key
            {
                match state {
                    PaginationState::Paginating => {
                        for (index, queued_id) in queued_ids.iter().enumerate() {
                            if rid == *queued_id {
                                queued_paginating[index] = true;
                            }
                        }
                    }
                    PaginationState::Idle => {
                        for (index, expected_id) in expected_idle_ids.iter().enumerate() {
                            if rid == *expected_id {
                                idle_seen[index] = true;
                            }
                        }
                    }
                    PaginationState::EndReached | PaginationState::Failed { .. } => {}
                }
            }
        }
    })
    .await
    .expect("cancel must settle the active and queued paginations");
    assert_eq!(
        queued_paginating,
        [false, false],
        "cancelled queued requests must not start"
    );

    drop(background);

    // A later unrelated page must not replay the cancelled queued requests.
    let next_id = fake_rid(2645);
    actor
        .send(TimelineActorMessage::Paginate {
            request_id: next_id,
            direction: PaginationDirection::Backward,
            event_count: 20,
        })
        .await;
    executor::timeout(Duration::from_secs(5), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                request_id: Some(rid),
                key: event_key,
                state,
                ..
            }) = events.recv().await.expect("timeline event")
                && rid == next_id
                && event_key == key
                && state != PaginationState::Paginating
            {
                break;
            }
        }
    })
    .await
    .expect("the next page must settle");

    let (barrier_tx, barrier_rx) = oneshot::channel();
    actor.send(TimelineActorMessage::Barrier(barrier_tx)).await;
    barrier_rx.await.expect("actor settled after the next page");
    let mut stale_events = Vec::new();
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(200), events.recv()).await
    {
        if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
            request_id: Some(rid),
            key: event_key,
            ..
        }) = event
            && event_key == key
            && queued_ids.contains(&rid)
        {
            stale_events.push(format!("{rid:?}"));
        }
    }
    assert!(
        stale_events.is_empty(),
        "cancelled queued requests replayed after a later page: {stale_events:?}"
    );
}

#[test]
fn resubscribe_replay_keeps_scrolled_room_context_complete() {
    let key = room_key();
    let items = (0..(ROOM_REPLAY_INITIAL_ITEMS_MAX + 25))
        .map(|index| {
            timeline_item(
                &format!("$event-{index}:test"),
                Some("body"),
                "@bob:test",
                false,
            )
        })
        .collect::<Vec<_>>();

    let replay = replay_initial_items_window(
        &key.kind,
        &items,
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: false,
            first_visible_event_id: Some("$event-10:test".to_owned()),
            last_visible_event_id: Some("$event-20:test".to_owned()),
            visible_gap_ids: Vec::new(),
        },
    );

    assert_eq!(replay.len(), ROOM_REPLAY_INITIAL_ITEMS_MAX + 25);
    assert_eq!(
        replay.first().and_then(timeline_item_event_id),
        Some("$event-0:test")
    );
}

#[test]
fn resubscribe_replay_keeps_focused_timeline_context_complete() {
    let key = TimelineKey {
        account_key: AccountKey("@a:test".to_owned()),
        kind: TimelineKind::Focused {
            room_id: "!r:test".to_owned(),
            event_id: "$anchor:test".to_owned(),
        },
    };
    let items = (0..(ROOM_REPLAY_INITIAL_ITEMS_MAX + 25))
        .map(|index| {
            timeline_item(
                &format!("$event-{index}:test"),
                Some("body"),
                "@bob:test",
                false,
            )
        })
        .collect::<Vec<_>>();

    let replay = replay_initial_items_window(
        &key.kind,
        &items,
        &TimelineViewportObservation {
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: true,
            ..TimelineViewportObservation::default()
        },
    );

    assert_eq!(replay.len(), ROOM_REPLAY_INITIAL_ITEMS_MAX + 25);
    assert_eq!(
        replay.first().and_then(timeline_item_event_id),
        Some("$event-0:test")
    );
}

#[test]
fn empty_room_initial_snapshot_needs_initial_backfill() {
    let key = room_key();

    assert!(should_hydrate_empty_initial_room_timeline(&key.kind, &[]));
    assert!(!should_hydrate_empty_initial_room_timeline(
        &key.kind,
        &[timeline_item(
            "$visible:example.test",
            Some("visible"),
            "@alice:example.test",
            false,
        )],
    ));
}

/// A hidden-only first page still renders a synthetic date divider; that marker
/// is not a content row, so the room still needs its guarded backfill (#2328).
#[test]
fn date_divider_only_room_initial_snapshot_needs_initial_backfill() {
    let key = room_key();
    let mut divider = timeline_item("$unused:example.test", None, "@alice:example.test", false);
    divider.id = TimelineItemId::Synthetic {
        synthetic_id: "date-divider-1".to_owned(),
    };
    let hidden = timeline_item(
        "$hidden:example.test",
        Some("hidden"),
        "@alice:example.test",
        true,
    );

    assert!(should_hydrate_empty_initial_room_timeline(
        &key.kind,
        &[divider, hidden],
    ));
}

/// #1110: a snapshot whose items are all suppressed technical updates is still
/// empty for the reader, so it must take the same guarded backfill instead of
/// leaving the conversation blank with no path to real history.
#[test]
fn technical_only_room_initial_snapshot_needs_initial_backfill() {
    let key = room_key();
    let hidden_technical_updates: Vec<_> = (0..8)
        .map(|index| {
            timeline_item(
                &format!("$acl-{index}:example.test"),
                None,
                "@moderator:example.test",
                true,
            )
        })
        .collect();

    assert!(should_hydrate_empty_initial_room_timeline(
        &key.kind,
        &hidden_technical_updates,
    ));
}

#[test]
fn non_room_empty_initial_snapshots_do_not_use_room_live_backfill() {
    let thread = TimelineKind::Thread {
        room_id: "!r:test".to_owned(),
        root_event_id: "$root:test".to_owned(),
    };
    let focused = TimelineKind::Focused {
        room_id: "!r:test".to_owned(),
        event_id: "$event:test".to_owned(),
    };

    assert!(!should_hydrate_empty_initial_room_timeline(&thread, &[]));
    assert!(!should_hydrate_empty_initial_room_timeline(&focused, &[]));
}

fn cleanup_probe_timeline_actor_handle() -> (
    TimelineActorHandle,
    watch::Receiver<TimelineActorCleanupState>,
) {
    let mut handle = test_timeline_actor_handle();
    let (cleanup, receiver) = TimelineActorCleanupIngress::channel();
    handle.enqueue_context = Some(TimelineSendEnqueueContext::CleanupProbe { cleanup });
    (handle, receiver)
}

fn live_tail_test_actor_handle(
    label: &'static str,
    log: Arc<Mutex<Vec<String>>>,
) -> TimelineActorHandle {
    let (tx, mut rx) = mpsc::channel(8);
    let task = executor::spawn(async move {
        let mut operation_epochs = HashMap::new();
        while let Some(message) = rx.recv().await {
            match message {
                TimelineActorMessage::StartLiveTailRefresh {
                    epoch,
                    operation_generation,
                    limit,
                } => {
                    operation_epochs.insert(operation_generation, epoch);
                    log.lock()
                        .expect("live-tail log lock")
                        .push(format!("start:{label}:epoch={epoch}:limit={limit}"));
                }
                TimelineActorMessage::CancelLiveTailNetwork {
                    operation_generation,
                    acknowledged,
                } => {
                    let epoch = operation_epochs
                        .get(&operation_generation)
                        .copied()
                        .expect("cancelled operation was started");
                    log.lock()
                        .expect("live-tail log lock")
                        .push(format!("cancel-network:{label}:epoch={epoch}"));
                    let _ = acknowledged.send(());
                }
                _ => {}
            }
        }
    });
    TimelineActorHandle {
        tx,
        control_tx: None,
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: Some(task),
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    }
}

fn stalled_live_tail_cancel_actor_handle(
    label: &'static str,
    log: Arc<Mutex<Vec<String>>>,
) -> TimelineActorHandle {
    let (tx, mut rx) = mpsc::channel(8);
    let task = executor::spawn(async move {
        let mut held_acknowledgements = Vec::new();
        while let Some(message) = rx.recv().await {
            match message {
                TimelineActorMessage::StartLiveTailRefresh {
                    epoch,
                    operation_generation: _,
                    limit,
                } => log
                    .lock()
                    .expect("stalled live-tail log lock")
                    .push(format!("start:{label}:epoch={epoch}:limit={limit}")),
                TimelineActorMessage::CancelLiveTailNetwork {
                    operation_generation: _,
                    acknowledged,
                } => {
                    log.lock()
                        .expect("stalled live-tail log lock")
                        .push(format!("cancel-network:{label}"));
                    held_acknowledgements.push(acknowledged);
                }
                _ => {}
            }
        }
    });
    TimelineActorHandle {
        tx,
        control_tx: None,
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: Some(task),
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    }
}

fn live_tail_replacement_test_actor_handle(
    key: TimelineKey,
    labels: Arc<Mutex<HashMap<TimelineKey, &'static str>>>,
    log: Arc<Mutex<Vec<String>>>,
) -> TimelineActorHandle {
    let (tx, mut rx) = mpsc::channel(8);
    let task = executor::spawn(async move {
        while let Some(message) = rx.recv().await {
            let label = labels
                .lock()
                .expect("live-tail replacement labels lock")
                .get(&key)
                .copied()
                .expect("replacement actor label");
            match message {
                TimelineActorMessage::StartLiveTailRefresh {
                    epoch,
                    operation_generation,
                    limit,
                } => log
                    .lock()
                    .expect("live-tail replacement log lock")
                    .push(format!(
                        "start:{label}:epoch={epoch}:operation={operation_generation}:limit={limit}"
                    )),
                TimelineActorMessage::CancelLiveTailNetwork {
                    operation_generation,
                    acknowledged,
                } => {
                    log.lock()
                        .expect("live-tail replacement log lock")
                        .push(format!(
                            "cancel-network:{label}:operation={operation_generation}"
                        ));
                    let _ = acknowledged.send(());
                }
                _ => {}
            }
        }
    });
    TimelineActorHandle {
        tx,
        control_tx: None,
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: Some(task),
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    }
}

#[tokio::test]
async fn idempotent_subscribe_replay_carries_exact_command_cause() {
    let key = room_key();
    let first_subscribe_request_id = fake_rid(28_500);
    let second_subscribe_request_id = fake_rid(28_501);
    let (actor_tx, mut actor_rx) = mpsc::channel(2);
    let actor_handle = TimelineActorHandle {
        tx: actor_tx,
        control_tx: None,
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    };
    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), actor_handle)]));

    manager
        .handle_subscribe(
            first_subscribe_request_id,
            key.clone(),
            true,
            true,
            koushi_protocol::command::InitialBackfillPolicy::Disabled,
        )
        .await;
    manager
        .handle_subscribe(
            second_subscribe_request_id,
            key,
            true,
            true,
            koushi_protocol::command::InitialBackfillPolicy::Disabled,
        )
        .await;

    assert!(matches!(
        actor_rx.recv().await,
        Some(TimelineActorMessage::ReplayInitialItems {
            cause_request_id: Some(cause_request_id),
        }) if cause_request_id == first_subscribe_request_id
    ));
    assert!(matches!(
        actor_rx.recv().await,
        Some(TimelineActorMessage::ReplayInitialItems {
            cause_request_id: Some(cause_request_id),
        }) if cause_request_id == second_subscribe_request_id
    ));
}

#[tokio::test]
async fn cached_room_replay_uses_control_lane_when_ordinary_mailbox_is_full() {
    let key = room_key();
    let request_id = fake_rid(28_509);
    let (actor_tx, mut actor_rx) = mpsc::channel(1);
    actor_tx
        .try_send(TimelineActorMessage::OwnReadReceiptChanged)
        .expect("ordinary actor mailbox prefill");
    let (control_tx, mut control_rx) = mpsc::channel(1);
    let actor_handle = TimelineActorHandle {
        tx: actor_tx,
        control_tx: Some(control_tx),
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    };
    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), actor_handle)]));

    executor::timeout(
        Duration::from_millis(250),
        manager.handle_subscribe(
            request_id,
            key,
            true,
            true,
            koushi_protocol::command::InitialBackfillPolicy::Disabled,
        ),
    )
    .await
    .expect("cached replay must not wait for the ordinary actor mailbox");
    assert!(matches!(
        control_rx.recv().await,
        Some(TimelineActorControl::ReplayInitialItems { cause_request_id })
            if cause_request_id == request_id
    ));
    assert!(matches!(
        actor_rx.recv().await,
        Some(TimelineActorMessage::OwnReadReceiptChanged)
    ));
}

#[tokio::test]
async fn ordinary_completion_burst_does_not_run_before_committed_room_selection() {
    let key = room_key();
    let request_id = fake_rid(28_510);
    let (actor_tx, mut actor_rx) = mpsc::channel(2);
    let actor_handle = TimelineActorHandle {
        tx: actor_tx,
        control_tx: None,
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    };
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), actor_handle)]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    for operation_generation in 1..=4 {
        manager
            .msg_tx
            .try_send(TimelineMessage::LiveTailRefreshCompleted {
                key: key.clone(),
                actor_generation: u64::MAX,
                epoch: 1,
                operation_generation,
                outcome: MatrixLiveTailRefreshOutcome::Failed,
                requested_limit: FOREGROUND_LIVE_TAIL_LIMIT,
                returned_events: 0,
                duration_ms: 0,
            })
            .expect("ordinary completion should fit the test mailbox");
    }
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: key.clone(),
            cause_request_id: request_id,
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None
    ));
    let (state_tx, state_rx) = oneshot::channel();
    manager
        .msg_tx
        .try_send(TimelineMessage::TestLiveTailDispatchState {
            key,
            epoch: 1,
            response: state_tx,
        })
        .expect("state probe should fit the test mailbox");

    let manager_task = executor::spawn(manager.run());
    let replay = executor::timeout(Duration::from_secs(1), actor_rx.recv())
        .await
        .expect("cached actor replay should be bounded")
        .expect("cached actor should receive replay");
    assert!(matches!(
        replay,
        TimelineActorMessage::ReplayInitialItems {
            cause_request_id: Some(cause),
        } if cause == request_id
    ));
    let (_, _, ordinary_completions_before_navigation_projection) =
        executor::timeout(Duration::from_secs(1), state_rx)
            .await
            .expect("manager probe should be bounded")
            .expect("manager should answer the probe");
    manager_task.abort();

    assert_eq!(
        ordinary_completions_before_navigation_projection,
        Some(0),
        "a committed cached-room selection must overtake queued ordinary completions"
    );
}

#[tokio::test]
async fn manager_shutdown_control_quiesces_before_retained_navigation() {
    let key = room_key();
    let (actor_tx, mut actor_rx) = mpsc::channel(1);
    let actor_handle = TimelineActorHandle {
        tx: actor_tx,
        control_tx: None,
        thread_summary_projection: crate::timeline::actor::ThreadSummaryProjectionIngress::channel(
        )
        .0,
        position_rx: None,
        task: None,
        auxiliary_tasks: Vec::new(),
        subscription_generation: None,
        enqueue_context: None,
    };
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), actor_handle)]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key,
            cause_request_id: fake_rid(28_514),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None
    ));
    let (control_tx, control_rx) = mpsc::channel(1);
    manager.control_rx = Some(control_rx);
    let (acknowledged, acknowledgement) = oneshot::channel();
    control_tx
        .send(TimelineManagerControl::Shutdown { acknowledged })
        .await
        .expect("admit high-priority shutdown");

    let manager_task = executor::spawn(manager.run());
    executor::timeout(Duration::from_secs(1), acknowledgement)
        .await
        .expect("shutdown acknowledgement must be bounded")
        .expect("manager must acknowledge quiescence");
    assert!(
        !matches!(
            executor::timeout(Duration::from_millis(20), actor_rx.recv()).await,
            Ok(Some(_))
        ),
        "the old sessionless manager must not consume retained navigation"
    );
    manager_task
        .await
        .expect("manager exits after acknowledged shutdown");
}

#[tokio::test]
async fn navigation_projection_retains_latest_value_across_manager_replacement() {
    let (ingress, initial_receiver) = NavigationProjectionIngress::channel();
    drop(initial_receiver);
    let newest_key = room_key();
    let newest_cause = fake_rid(28_511);

    assert!(ingress.admit(
        NavigationProjectionIntent {
            generation: 7,
            key: newest_key.clone(),
            cause_request_id: newest_cause,
            replay_existing: false,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None
    ));
    assert!(ingress.admit(
        NavigationProjectionIntent {
            generation: 6,
            key: TimelineKey::room(AccountKey("@a:test".to_owned()), "!stale:test"),
            cause_request_id: fake_rid(28_512),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None
    ));
    assert!(ingress.admit(
        NavigationProjectionIntent {
            generation: 7,
            key: newest_key.clone(),
            cause_request_id: fake_rid(28_513),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None
    ));

    let mut replacement_receiver = Some(ingress.subscribe());
    let retained = executor::timeout(
        Duration::from_secs(1),
        receive_navigation_projection(&mut replacement_receiver),
    )
    .await
    .expect("replacement manager wake should be bounded")
    .expect("latest desired projection should remain retained")
    .room
    .expect("the room projection remains retained");

    assert_eq!(retained.generation, 7);
    assert_eq!(retained.key, newest_key);
    assert_eq!(
        retained.cause_request_id, newest_cause,
        "equal-generation replay strengthens the retained intent without replacing its cause"
    );
    assert!(retained.replay_existing);
}

#[tokio::test]
async fn coalesced_navigation_projection_cleans_the_actual_manager_foreground() {
    let account = AccountKey("@coalesced-cleanup:test".to_owned());
    let room_a = TimelineKey::room(account.clone(), "!cleanup-a:test");
    let room_b = TimelineKey::room(account.clone(), "!cleanup-b:test");
    let room_c = TimelineKey::room(account, "!cleanup-c:test");
    let (actor_a, mut cleanup_a) = cleanup_probe_timeline_actor_handle();
    let (actor_b, mut cleanup_b) = cleanup_probe_timeline_actor_handle();
    let (actor_c, _cleanup_c) = cleanup_probe_timeline_actor_handle();
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([
        (room_a.clone(), actor_a),
        (room_b.clone(), actor_b),
        (room_c.clone(), actor_c),
    ]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    manager
        .handle_committed_room_selection(fake_rid(28_515), room_a.clone(), false, false)
        .await;
    assert_eq!(manager.live_tail_refreshes.active_key(), Some(&room_a));

    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: room_b.clone(),
            cause_request_id: fake_rid(28_516),
            replay_existing: false,
            cleanup: NavigationProjectionCleanup {
                cancel_pagination: Some(room_a.clone()),
                cancel_link_previews: Some(room_a.clone()),
            },
        },
        None
    ));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 2,
            key: room_c.clone(),
            cause_request_id: fake_rid(28_517),
            replay_existing: false,
            cleanup: NavigationProjectionCleanup {
                cancel_pagination: Some(room_b.clone()),
                cancel_link_previews: Some(room_b),
            },
        },
        None
    ));

    let projection = receive_navigation_projection(&mut manager.navigation_projection_rx)
        .await
        .expect("latest navigation projection");
    assert_eq!(
        projection.room.as_ref().map(|room| room.key.clone()),
        Some(room_c.clone())
    );
    manager.handle_navigation_projection(projection).await;

    assert_eq!(
        manager.live_tail_refreshes.active_key(),
        Some(&room_c),
        "the latest retained room must become foreground"
    );
    cleanup_a
        .changed()
        .await
        .expect("actual previous foreground cleanup");
    let cleanup_a = *cleanup_a.borrow_and_update();
    assert!(
        cleanup_a.cancel_pagination_serial > 0,
        "A pagination cleanup must survive B being replaced by C"
    );
    assert!(
        cleanup_a.cancel_link_previews_serial > 0,
        "A link-preview cleanup must survive B being replaced by C"
    );
    cleanup_b.changed().await.expect("latest intent cleanup");
    let cleanup_b = *cleanup_b.borrow_and_update();
    assert!(cleanup_b.cancel_pagination_serial > 0);
    assert!(cleanup_b.cancel_link_previews_serial > 0);
}

#[tokio::test]
async fn live_tail_preemption_cancels_network_before_new_active_room_starts() {
    let account = AccountKey("@a:test".to_owned());
    let room_a = TimelineKey::room(account.clone(), "!a:test");
    let room_b = TimelineKey::room(account, "!b:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut manager = live_tail_test_manager(HashMap::from([
        (
            room_a.clone(),
            live_tail_test_actor_handle("A", log.clone()),
        ),
        (
            room_b.clone(),
            live_tail_test_actor_handle("B", log.clone()),
        ),
    ]));

    manager.room_subscription_service_epoch = 7;
    manager
        .handle_committed_room_selection(fake_rid(1), room_a, false, false)
        .await;
    manager.room_subscription_service_epoch = 9;
    manager
        .handle_committed_room_selection(fake_rid(2), room_b, false, false)
        .await;

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if log.lock().expect("live-tail log lock").len() == 3 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("preemption log completed");
    assert_eq!(
        *log.lock().expect("live-tail log lock"),
        [
            "start:A:epoch=7:limit=128",
            "cancel-network:A:epoch=7",
            "start:B:epoch=9:limit=128",
        ]
    );
}

#[tokio::test]
async fn post_commit_cleanup_never_waits_for_a_missing_cancel_ack() {
    let account = AccountKey("@stalled-cancel:test".to_owned());
    let room_a = TimelineKey::room(account.clone(), "!stalled-a:test");
    let room_b = TimelineKey::room(account, "!stalled-b:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut manager = live_tail_test_manager(HashMap::from([
        (
            room_a.clone(),
            stalled_live_tail_cancel_actor_handle("A", log.clone()),
        ),
        (
            room_b.clone(),
            live_tail_test_actor_handle("B", log.clone()),
        ),
    ]));

    manager.room_subscription_service_epoch = 7;
    manager
        .handle_committed_room_selection(fake_rid(1), room_a, false, false)
        .await;
    manager.room_subscription_service_epoch = 9;
    executor::timeout(
        Duration::from_millis(25),
        manager.handle_committed_room_selection(fake_rid(2), room_b, false, false),
    )
    .await
    .expect("post-commit cleanup must not consume the cancellation deadline");

    tokio::task::yield_now().await;
    assert_eq!(
        *log.lock().expect("stalled live-tail log lock"),
        [
            "start:A:epoch=7:limit=128",
            "cancel-network:A",
            "start:B:epoch=9:limit=128",
        ]
    );
}

#[tokio::test]
async fn committed_navigation_projection_failure_does_not_emit_a_second_terminal() {
    let mut manager = live_tail_test_manager(HashMap::new());
    manager.test_session_available = false;
    let (event_tx, mut event_rx) = broadcast::channel(8);
    manager.event_tx = event_tx;
    let request_id = fake_rid(29_604);

    manager
        .handle_navigation_projection(crate::timeline::NavigationProjectionDemand {
            room_revision: 1,
            room: Some(NavigationProjectionIntent {
                generation: 1,
                key: room_key(),
                cause_request_id: request_id,
                replay_existing: true,
                cleanup: NavigationProjectionCleanup::default(),
            }),
            focused: None,
            focused_owner: None,
            gap_repair_hold: None,
            last_gap_repair_hold: None,
        })
        .await;

    assert!(
        executor::timeout(Duration::from_millis(10), event_rx.recv())
            .await
            .is_err(),
        "AppActor already emitted Committed; projection cleanup must not emit OperationFailed"
    );
}

#[tokio::test]
async fn foreground_gap_demand_moves_to_the_newly_selected_room() {
    let account = AccountKey("@gap-owner:test".to_owned());
    let room_a = TimelineKey::room(account.clone(), "!gap-a:test");
    let room_b = TimelineKey::room(account, "!gap-b:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut manager = live_tail_test_manager(HashMap::from([
        (
            room_a.clone(),
            gap_demand_test_actor_handle("A", log.clone()),
        ),
        (
            room_b.clone(),
            gap_demand_test_actor_handle("B", log.clone()),
        ),
    ]));

    manager
        .handle_committed_room_selection(fake_rid(1), room_a, false, false)
        .await;
    manager
        .handle_committed_room_selection(fake_rid(2), room_b, false, false)
        .await;
    tokio::task::yield_now().await;

    assert_eq!(
        *log.lock().expect("gap demand log lock"),
        ["begin:A", "end:A", "begin:B"],
    );
}

fn gap_demand_log(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    log.lock().expect("gap demand log lock").clone()
}

async fn apply_retained_navigation_projection(manager: &mut TimelineManagerActor) {
    let projection = receive_navigation_projection(&mut manager.navigation_projection_rx)
        .await
        .expect("retained navigation projection");
    manager.handle_navigation_projection(projection).await;
    tokio::task::yield_now().await;
}

/// #1634 (anchored backward premise): `NavigateToEvent` selects the target
/// room before the focused view is built. Foreground gap repair of that
/// room's live timeline back-filled the very cache gap the focused build seeds
/// from, so the anchored view opened on a gap-free run that already held the
/// history its first backward page must fetch. While the navigation is still
/// opening, the selection must not begin foreground gap repair of that room;
/// the demand begins once the navigation settles, and a sync replacement in
/// between does not bypass the hold.
#[tokio::test(start_paused = true)]
async fn event_navigation_holds_live_room_gap_repair_until_the_focused_view_settles() {
    let account = AccountKey("@anchored-premise:test".to_owned());
    let away = TimelineKey::room(account.clone(), "!away:test");
    let target = TimelineKey::room(account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([
        (
            away.clone(),
            gap_demand_test_actor_handle("away", log.clone()),
        ),
        (
            target.clone(),
            gap_demand_test_actor_handle("target", log.clone()),
        ),
    ]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);
    manager
        .handle_committed_room_selection(fake_rid(16_341), away.clone(), false, false)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["begin:away"]);

    // The event navigation is opening `target`: its internal room selection
    // is admitted while the hold names that room.
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: target.clone(),
            cause_request_id: fake_rid(16_342),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(manager.live_tail_refreshes.active_key(), Some(&target));
    assert_eq!(
        gap_demand_log(&log),
        ["begin:away", "end:away"],
        "a room an event navigation is still opening must not begin foreground gap repair"
    );

    // A sync replacement restoring the foreground demand honours the hold.
    manager.timelines.insert(
        target.clone(),
        gap_demand_test_actor_handle("target-replacement", log.clone()),
    );
    manager.restore_foreground_gap_demand(&target).await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["begin:away", "end:away"]);

    // The navigation settled (focused projection committed): the live room's
    // repair demand begins exactly once.
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(
        gap_demand_log(&log),
        ["begin:away", "end:away", "resume:target-replacement"],
    );
}

/// #1634: the hold is scoped to the room being opened. A user selection of
/// another room while it is held begins that room's demand at once, and
/// releasing the stale hold afterwards does not revive the abandoned room.
#[tokio::test(start_paused = true)]
async fn gap_repair_hold_is_scoped_to_the_room_the_event_navigation_opens() {
    let account = AccountKey("@anchored-premise-scope:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let other = TimelineKey::room(account, "!other:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([
        (
            target.clone(),
            gap_demand_test_actor_handle("target", log.clone()),
        ),
        (
            other.clone(),
            gap_demand_test_actor_handle("other", log.clone()),
        ),
    ]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: target.clone(),
            cause_request_id: fake_rid(16_343),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    apply_retained_navigation_projection(&mut manager).await;
    assert!(gap_demand_log(&log).is_empty());

    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 2,
            key: other.clone(),
            cause_request_id: fake_rid(16_344),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(gap_demand_log(&log), ["end:target", "begin:other"]);

    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(gap_demand_log(&log), ["end:target", "begin:other"]);
}

/// #1634 (review of #2404): a reply-quote jump into the room that is already
/// the live foreground selects nothing new, so no selection ends the live
/// room's running foreground gap repair, which would keep back-filling the
/// room event cache under the focused build. The hold must end the running
/// demand, not only gate a new begin, and begin it again once it releases.
#[tokio::test(start_paused = true)]
async fn event_navigation_into_the_open_room_ends_its_running_gap_repair() {
    let account = AccountKey("@anchored-open-room:test".to_owned());
    let target = TimelineKey::room(account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);
    manager
        .handle_committed_room_selection(fake_rid(16_345), target.clone(), false, false)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["begin:target"]);

    // The jump targets the open room: only the hold is published.
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(
        gap_demand_log(&log),
        ["begin:target", "end:target"],
        "the hold must end the live room's running repair before the focused build"
    );

    // Settled without an anchored view (in place / live fallback / failed).
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(
        gap_demand_log(&log),
        ["begin:target", "end:target", "resume:target"]
    );
}

fn anchored_test_key(account: &AccountKey, room_id: &str) -> TimelineKey {
    TimelineKey {
        account_key: account.clone(),
        kind: TimelineKind::Focused {
            room_id: room_id.to_owned(),
            event_id: "$anchor:test".to_owned(),
        },
    }
}

/// Opens `target` held by an event navigation, commits the anchored view
/// `focused` and settles the navigation (the AppActor hold clears).
async fn settle_event_navigation_on_anchored_view(
    manager: &mut TimelineManagerActor,
    navigation_projection: &NavigationProjectionIngress,
    target: &TimelineKey,
    focused: &TimelineKey,
) {
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: target.clone(),
            cause_request_id: fake_rid(16_346),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    apply_retained_navigation_projection(manager).await;
    navigation_projection.admit_focused(Some(focused.clone()));
    apply_retained_navigation_projection(manager).await;
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(manager).await;
}

/// #1634 (review of #2404): the anchored premise is judged at the anchored
/// view's first backward page, which reads the same room event cache the
/// live room's repair back-fills. Settling the navigation (focused projection
/// committed) therefore must not yet begin that repair; the first settled
/// backward page of that anchored view does.
#[tokio::test(start_paused = true)]
async fn anchored_view_holds_live_room_gap_repair_until_its_first_backward_page_settles() {
    let account = AccountKey("@anchored-first-page:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let focused = anchored_test_key(&account, "!anchored:test");
    let other_focused = anchored_test_key(&account, "!other:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    settle_event_navigation_on_anchored_view(
        &mut manager,
        &navigation_projection,
        &target,
        &focused,
    )
    .await;
    assert_eq!(manager.live_tail_refreshes.active_key(), Some(&target));
    assert!(
        gap_demand_log(&log).is_empty(),
        "the live room's repair must wait for the anchored view's first backward page"
    );

    // Another view's page does not release it.
    manager
        .handle_anchored_backward_page_settled(&other_focused)
        .await;
    tokio::task::yield_now().await;
    assert!(gap_demand_log(&log).is_empty());

    manager
        .handle_anchored_backward_page_settled(&focused)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["resume:target"]);

    // Later pages change nothing.
    manager
        .handle_anchored_backward_page_settled(&focused)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["resume:target"]);
}

/// #1634: the anchored-page extension cannot stick. It ends at the event
/// navigation deadline when no backward page settles, and at once when the
/// anchored view closes.
#[tokio::test(start_paused = true)]
async fn anchored_page_hold_is_bounded_by_the_navigation_deadline_and_the_view() {
    let account = AccountKey("@anchored-first-page-bound:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let focused = anchored_test_key(&account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    settle_event_navigation_on_anchored_view(
        &mut manager,
        &navigation_projection,
        &target,
        &focused,
    )
    .await;
    assert!(gap_demand_log(&log).is_empty());

    tokio::time::advance(super::EVENT_NAVIGATION_TIMEOUT - Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert!(manager.msg_rx.try_recv().is_err());
    tokio::time::advance(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    let Ok(TimelineMessage::AnchoredPageHoldExpired { key, hold_id }) = manager.msg_rx.try_recv()
    else {
        panic!("the anchored-page hold must expire at the navigation deadline");
    };
    manager
        .handle_anchored_page_hold_expired(&key, hold_id)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["resume:target"]);

    // A second navigation onto the anchored view; closing the view releases.
    let log_len = gap_demand_log(&log).len();
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    apply_retained_navigation_projection(&mut manager).await;
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(gap_demand_log(&log)[log_len..], ["end:target"]);
    navigation_projection.admit_focused(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(
        gap_demand_log(&log)[log_len..],
        ["end:target", "resume:target"]
    );
}

/// #1634 (second review of #2404, finding 1): the hold is latest-wins. A
/// manager busy for the whole navigation (a long room-subscribe await) polls
/// only after AppActor already cleared it, and sees `hold: None` with the
/// anchored view focused. The navigation's end must be derived from the
/// retained demand, so the live room's repair still waits for the anchored
/// view's first backward page instead of beginning right after the build.
#[tokio::test(start_paused = true)]
async fn anchored_view_holds_live_room_gap_repair_when_the_manager_polls_after_the_navigation() {
    let account = AccountKey("@anchored-late-poll:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let focused = anchored_test_key(&account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    // The whole navigation happens before the manager polls once.
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: target.clone(),
            cause_request_id: fake_rid(16_347),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    navigation_projection.admit_focused(Some(focused.clone()));
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(manager.live_tail_refreshes.active_key(), Some(&target));
    assert!(
        gap_demand_log(&log).is_empty(),
        "a navigation the manager saw only settled must still hold the live room's repair"
    );

    manager
        .handle_anchored_backward_page_settled(&focused)
        .await;
    tokio::task::yield_now().await;
    assert_eq!(gap_demand_log(&log), ["resume:target"]);
}

/// #1634 (second review of #2404, finding 2): the anchored view's first
/// backward page can settle, and its report reach the manager, before the
/// manager applies the demand in which the navigation settled. That page is
/// remembered, so no extension starts after it and the repair resumes at the
/// release instead of degrading to the full navigation deadline.
#[tokio::test(start_paused = true)]
async fn anchored_page_settled_before_the_release_resumes_live_room_gap_repair_at_once() {
    let account = AccountKey("@anchored-early-page:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let focused = anchored_test_key(&account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: target.clone(),
            cause_request_id: fake_rid(16_348),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        Some(focused.clone()),
    ));
    apply_retained_navigation_projection(&mut manager).await;
    assert!(gap_demand_log(&log).is_empty());

    // The first backward page's report overtakes the release.
    manager
        .handle_anchored_backward_page_settled(&focused)
        .await;
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    assert_eq!(
        gap_demand_log(&log),
        ["resume:target"],
        "a first page that already settled must not start a 45 s extension"
    );
}

/// #1634 (second review of #2404, finding 3): an extension is identified by
/// a monotonic id, not by its deadline. Two extensions started at the same
/// (paused) instant have equal deadlines; the first one's expiry must not end
/// the second.
#[tokio::test(start_paused = true)]
async fn stale_anchored_page_expiry_does_not_end_a_newer_extension() {
    let account = AccountKey("@anchored-expiry-id:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let focused = anchored_test_key(&account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    settle_event_navigation_on_anchored_view(
        &mut manager,
        &navigation_projection,
        &target,
        &focused,
    )
    .await;
    let first = manager
        .anchored_page_hold
        .current
        .as_ref()
        .expect("first extension")
        .hold_id;
    // Close and reopen the anchored view at the same instant.
    navigation_projection.admit_focused(None);
    apply_retained_navigation_projection(&mut manager).await;
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    navigation_projection.admit_focused(Some(focused.clone()));
    apply_retained_navigation_projection(&mut manager).await;
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    let second = manager
        .anchored_page_hold
        .current
        .as_ref()
        .expect("second extension")
        .hold_id;
    assert_ne!(first, second);
    tokio::task::yield_now().await;
    let log_len = gap_demand_log(&log).len();

    manager
        .handle_anchored_page_hold_expired(&focused, first)
        .await;
    tokio::task::yield_now().await;
    assert!(manager.gap_repair_held(target.room_id()));
    assert_eq!(gap_demand_log(&log).len(), log_len);
    manager
        .handle_anchored_page_hold_expired(&focused, second)
        .await;
    tokio::task::yield_now().await;
    assert!(!manager.gap_repair_held(target.room_id()));
    assert_eq!(gap_demand_log(&log)[log_len..], ["resume:target"]);
}

/// #1634 (review of #2404, finding 1): the `settled_page` latch is bound to
/// the hold generation it settled for. A page settled for an earlier
/// navigation N1 of anchored key F must not suppress the extension of a later
/// navigation N2 to F whose hold opened and closed while the manager was busy.
#[tokio::test(start_paused = true)]
async fn stale_settled_page_from_earlier_navigation_does_not_skip_reopening_extension() {
    let account = AccountKey("@anchored-stale-settled-page:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let focused = anchored_test_key(&account, "!anchored:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        target.clone(),
        gap_demand_test_actor_handle("target", log.clone()),
    )]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    // Navigation N1 opens and settles on `focused`, then its first backward
    // page settles and latches `settled_page` for N1's hold generation.
    settle_event_navigation_on_anchored_view(
        &mut manager,
        &navigation_projection,
        &target,
        &focused,
    )
    .await;
    manager
        .handle_anchored_backward_page_settled(&focused)
        .await;
    tokio::task::yield_now().await;
    assert!(!manager.gap_repair_held(target.room_id()));
    assert_eq!(gap_demand_log(&log), ["resume:target"]);

    // Navigation N2 to the same anchored view begins and settles between two
    // manager polls while `focused` stays unchanged.
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 2,
            key: target.clone(),
            cause_request_id: fake_rid(16_351),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        Some(focused.clone()),
    ));
    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;

    assert!(
        manager.gap_repair_held(target.room_id()),
        "a settled page from N1 must not skip the anchored-page extension of N2"
    );
    assert_eq!(
        gap_demand_log(&log),
        ["resume:target", "end:target"],
        "N2 must park live-room gap repair until N2's own backward page settles"
    );

    manager
        .handle_anchored_backward_page_settled(&focused)
        .await;
    tokio::task::yield_now().await;
    assert!(!manager.gap_repair_held(target.room_id()));
    assert_eq!(
        gap_demand_log(&log),
        ["resume:target", "end:target", "resume:target"]
    );
}

/// #1634 (review of #2404, finding 4): when one poll both releases a hold on
/// the current foreground room and moves the foreground to another room, the
/// manager must not send a spurious `ResumeGapRepairDemand` to the departed
/// room before `handle_committed_room_selection` ends it.
#[tokio::test(start_paused = true)]
async fn releasing_hold_while_moving_foreground_in_one_poll_does_not_resume_departed_room() {
    let account = AccountKey("@anchored-move-and-release:test".to_owned());
    let target = TimelineKey::room(account.clone(), "!anchored:test");
    let other = TimelineKey::room(account, "!other:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([
        (
            target.clone(),
            gap_demand_test_actor_handle("target", log.clone()),
        ),
        (
            other.clone(),
            gap_demand_test_actor_handle("other", log.clone()),
        ),
    ]));
    manager.navigation_projection_rx = Some(navigation_projection_rx);

    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 1,
            key: target.clone(),
            cause_request_id: fake_rid(16_352),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    apply_retained_navigation_projection(&mut manager).await;
    assert!(gap_demand_log(&log).is_empty());

    // Release the hold and switch foreground to `other` before the next poll.
    navigation_projection.set_gap_repair_hold(None);
    assert!(navigation_projection.admit(
        NavigationProjectionIntent {
            generation: 2,
            key: other.clone(),
            cause_request_id: fake_rid(16_353),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        None,
    ));
    apply_retained_navigation_projection(&mut manager).await;

    assert_eq!(manager.live_tail_refreshes.active_key(), Some(&other));
    assert_eq!(
        gap_demand_log(&log),
        ["end:target", "begin:other"],
        "releasing a hold in the same poll that switches rooms must not resume the departed room"
    );
}

/// #1634 (review of #2404, finding 2): a `Focused` actor's backward
/// `PaginationFinished` posts `AnchoredBackwardPageSettled` for its key;
/// forward pagination and `Room`/`Thread` backward pages do not.
#[tokio::test]
async fn focused_backward_pagination_posts_anchored_page_settled_only_for_focused_timelines() {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!anchored-page-settled:example.org");
    let anchor_event_id = matrix_sdk::ruma::event_id!("$anchor:example.org");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("anchor")
                    .event_id(anchor_event_id)
                    .into_raw_sync(),
            ),
        )
        .await;
    server.mock_get_members().ok(vec![]).mount().await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("live timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".to_owned(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let account = AccountKey(User::Alice.to_string());
    let focused_key = TimelineKey {
        account_key: account.clone(),
        kind: TimelineKind::Focused {
            room_id: room_id.to_string(),
            event_id: anchor_event_id.to_string(),
        },
    };
    let room_key = TimelineKey::room(account.clone(), room_id.to_string());
    let thread_key = TimelineKey {
        account_key: account,
        kind: TimelineKind::Thread {
            room_id: room_id.to_string(),
            root_event_id: anchor_event_id.to_string(),
        },
    };

    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let (manager_tx, mut manager_rx) = mpsc::channel(32);
    manager.msg_tx = manager_tx;
    let (event_tx, _) = broadcast::channel(256);
    manager.event_tx = event_tx;
    let mut events = manager.event_tx.subscribe();

    let spawn_actor = |manager: &TimelineManagerActor, key: TimelineKey, rid: u64| {
        let timeline = Arc::clone(&timeline);
        let session = Arc::clone(&session);
        let action_tx = manager.action_tx.clone();
        let event_tx = manager.event_tx.clone();
        let account_work = manager.account_work.clone();
        let thread_roots = Arc::clone(&manager.thread_root_projection_service);
        let generations = Arc::clone(&manager.timeline_actor_generations);
        let terminal_ingress = manager.terminal_ingress.clone();
        let manager_tx = manager.msg_tx.clone();
        async move {
            let generation = generations.activate_after_quiescence(&key).await.generation;
            TimelineActor::spawn_unclaimed(
                key,
                timeline,
                session,
                fake_rid(rid),
                true,
                action_tx,
                event_tx,
                None,
                Default::default(),
                None,
                LinkPreviewContext::default(),
                account_work,
                thread_roots,
                false,
                true,
                generations,
                generation,
                None,
                Default::default(),
                terminal_ingress,
                manager_tx,
                None,
                Default::default(),
            )
            .await
        }
    };

    let focused_actor = spawn_actor(&manager, focused_key.clone(), 16_360).await;
    let room_actor = spawn_actor(&manager, room_key.clone(), 16_361).await;
    let thread_actor = spawn_actor(&manager, thread_key.clone(), 16_362).await;

    async fn paginate_and_settle(
        actor: &TimelineActorHandle,
        key: &TimelineKey,
        direction: PaginationDirection,
        rid: u64,
        events: &mut broadcast::Receiver<CoreEvent>,
    ) {
        actor
            .tx
            .send(TimelineActorMessage::Paginate {
                request_id: fake_rid(rid),
                direction,
                event_count: 10,
            })
            .await
            .expect("paginate send");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                    key: event_key,
                    direction: event_dir,
                    state,
                    ..
                }) = events.recv().await.expect("timeline event")
                    && event_key == *key
                    && event_dir == direction
                    && state != PaginationState::Paginating
                {
                    break;
                }
            }
        })
        .await
        .expect("pagination must settle");
        let (barrier_tx, barrier_rx) = oneshot::channel();
        actor
            .tx
            .send(TimelineActorMessage::Barrier(barrier_tx))
            .await
            .expect("actor barrier send");
        barrier_rx.await.expect("actor barrier");
    }

    // Focused backward page posts AnchoredBackwardPageSettled for that key.
    paginate_and_settle(
        &focused_actor,
        &focused_key,
        PaginationDirection::Backward,
        16_363,
        &mut events,
    )
    .await;
    let settled_key = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let TimelineMessage::AnchoredBackwardPageSettled { key } =
                manager_rx.recv().await.expect("manager mailbox")
            {
                break key;
            }
        }
    })
    .await
    .expect("Focused backward PaginationFinished must post AnchoredBackwardPageSettled");
    assert_eq!(settled_key, focused_key);

    // Focused forward pagination, Room backward pagination, and Thread
    // backward pagination must NOT post AnchoredBackwardPageSettled.
    paginate_and_settle(
        &focused_actor,
        &focused_key,
        PaginationDirection::Forward,
        16_364,
        &mut events,
    )
    .await;
    paginate_and_settle(
        &room_actor,
        &room_key,
        PaginationDirection::Backward,
        16_365,
        &mut events,
    )
    .await;
    paginate_and_settle(
        &thread_actor,
        &thread_key,
        PaginationDirection::Backward,
        16_366,
        &mut events,
    )
    .await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    let mut unexpected = Vec::new();
    while let Ok(msg) = manager_rx.try_recv() {
        if let TimelineMessage::AnchoredBackwardPageSettled { key } = msg {
            unexpected.push(key);
        }
    }
    assert!(
        unexpected.is_empty(),
        "only Focused backward pagination may post AnchoredBackwardPageSettled, got {unexpected:?}"
    );
}

/// #1634 (second review of #2404, finding 5): a selection's begin inspects
/// only visible gaps (its live-tail snapshot inspects the rest), but
/// the snapshot of a held room settled while its demand was off and queued
/// nothing, so a resume must inspect on its own.
#[tokio::test]
async fn resumed_gap_demand_inspects_without_visible_gaps() {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!resumed-gap-demand:example.org");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_state_event(
                    factory
                        .member(User::Alice)
                        .membership(matrix_sdk::ruma::events::room::member::MembershipState::Join),
                )
                .add_timeline_event(
                    factory
                        .text_msg("latest")
                        .event_id(matrix_sdk::ruma::event_id!("$latest:example.org"))
                        .into_raw_sync(),
                ),
        )
        .await;
    server
        .mock_get_members()
        .ok(vec![
            factory
                .member(User::Alice)
                .membership(matrix_sdk::ruma::events::room::member::MembershipState::Join)
                .into_raw(),
        ])
        .expect(1)
        .mount()
        .await;
    // Pre-sync members and seed Alice's Join profile before building the
    // timeline so the actor's auxiliary `timeline.fetch_members()` task sees
    // Ready sender profiles and already-synced members instead of racing a
    // background profile-update diff (and extra Automatic `cache_gap`
    // inspection) against the startup/hold-release assertions below.
    room.sync_members().await.expect("sync room members");

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("room timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".to_owned(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let target = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let (navigation_projection, navigation_projection_rx) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::new());
    manager.navigation_projection_rx = Some(navigation_projection_rx);
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;

    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&target)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        target.clone(),
        timeline,
        session,
        fake_rid(16_349),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;
    let actor_tx = actor.tx.clone();
    manager.timelines.insert(target.clone(), actor);

    let sync_actor = |tx: &mpsc::Sender<TimelineActorMessage>| {
        let tx = tx.clone();
        async move {
            let (barrier_tx, barrier_rx) = oneshot::channel();
            tx.send(TimelineActorMessage::Barrier(barrier_tx))
                .await
                .expect("actor mailbox");
            barrier_rx.await.expect("actor barrier");
        }
    };
    let take_inspection_started = |rx: &mut mpsc::Receiver<Vec<AppAction>>| {
        let mut started = 0usize;
        while let Ok(actions) = rx.try_recv() {
            started += actions
                .iter()
                .filter(|action| {
                    matches!(
                        action,
                        AppAction::TimelineContinuityInspectionStarted {
                            room_id: started_room_id,
                            ..
                        } if started_room_id == room_id.as_str()
                    )
                })
                .count();
        }
        started
    };

    sync_actor(&actor_tx).await;
    // Pause time after mock-server HTTP sync completes so manager/actor hold
    // transitions run under paused Tokio time without timing out reqwest.
    tokio::time::pause();
    assert_eq!(
        take_inspection_started(&mut action_rx),
        0,
        "pre-synced startup must not start an unsolicited gap inspection"
    );
    let diagnostic_start = koushi_diagnostics::test_support::detail_cursor();

    // Plain selection with no visible gaps begins demand without inspecting.
    manager
        .handle_committed_room_selection(fake_rid(16_350), target.clone(), false, false)
        .await;
    sync_actor(&actor_tx).await;
    assert_eq!(
        take_inspection_started(&mut action_rx),
        0,
        "a plain room selection with no visible gaps must not start a gap inspection"
    );

    // Park foreground gap demand under a hold, then release the hold.
    navigation_projection.set_gap_repair_hold(Some(target.room_id().to_owned()));
    apply_retained_navigation_projection(&mut manager).await;
    sync_actor(&actor_tx).await;

    navigation_projection.set_gap_repair_hold(None);
    apply_retained_navigation_projection(&mut manager).await;
    sync_actor(&actor_tx).await;

    let demand_log: Vec<(&'static str, u64, bool)> =
        koushi_diagnostics::test_support::detail_records_since(diagnostic_start)
            .into_iter()
            .filter(|record| {
                record.event.source == "core.timeline_gap_demand"
                    && record.event.stage == "activate"
            })
            .map(|record| {
                let reason = record
                    .event
                    .fields
                    .iter()
                    .find_map(|field| match (field.key, &field.value) {
                        ("reason", DiagnosticValue::Token(token)) => Some(*token),
                        _ => None,
                    })
                    .expect("gap demand reason");
                let visible_gap_count = record
                    .event
                    .fields
                    .iter()
                    .find_map(|field| match (field.key, &field.value) {
                        ("visible_gap_count", DiagnosticValue::Count(count)) => Some(*count),
                        _ => None,
                    })
                    .expect("gap demand visible_gap_count");
                let inspection_requested = record
                    .event
                    .fields
                    .iter()
                    .find_map(|field| match (field.key, &field.value) {
                        ("inspection_requested", DiagnosticValue::Boolean(flag)) => Some(*flag),
                        _ => None,
                    })
                    .expect("gap demand inspection_requested");
                (reason, visible_gap_count, inspection_requested)
            })
            .collect();
    assert_eq!(
        demand_log,
        vec![("room_selected", 0, false), ("hold_released", 0, true)],
        "releasing a gap-repair hold must resume foreground demand with an inspection even when no gaps are visible"
    );
    assert_eq!(
        take_inspection_started(&mut action_rx),
        1,
        "resuming a held gap demand with no visible gaps must start a continuity inspection"
    );
}

#[tokio::test]
async fn sync_replacement_restores_foreground_gap_demand_to_the_new_actor() {
    let room = TimelineKey::room(AccountKey("@gap-owner:test".to_owned()), "!gap:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut manager = live_tail_test_manager(HashMap::from([(
        room.clone(),
        gap_demand_test_actor_handle("old", log.clone()),
    )]));
    manager
        .handle_committed_room_selection(fake_rid(1), room.clone(), false, false)
        .await;
    manager.timelines.insert(
        room.clone(),
        gap_demand_test_actor_handle("replacement", log.clone()),
    );

    manager.restore_foreground_gap_demand(&room).await;
    tokio::task::yield_now().await;

    assert_eq!(
        *log.lock().expect("gap demand log lock"),
        ["begin:replacement"],
    );
}

#[tokio::test]
async fn live_tail_epoch_replacement_folds_stale_pending_starts_before_dispatch() {
    let account = AccountKey("@replacement:test".to_owned());
    let candidates = ["!one:test", "!two:test", "!three:test"]
        .map(|room_id| TimelineKey::room(account.clone(), room_id));
    let labels = Arc::new(Mutex::new(HashMap::new()));
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut manager = live_tail_test_manager(
        candidates
            .iter()
            .cloned()
            .map(|key| {
                (
                    key.clone(),
                    live_tail_replacement_test_actor_handle(key, labels.clone(), log.clone()),
                )
            })
            .collect(),
    );
    let ordered = manager.timelines.keys().cloned().collect::<Vec<_>>();
    let [room_b, room_c, room_a] = ordered.as_slice() else {
        panic!("three replacement rooms");
    };
    let (room_b, room_c, room_a) = (room_b.clone(), room_c.clone(), room_a.clone());
    labels
        .lock()
        .expect("live-tail replacement labels lock")
        .extend([
            (room_b.clone(), "B"),
            (room_c.clone(), "C"),
            (room_a.clone(), "A"),
        ]);

    let prepare = || {
        let mut coordinator = LiveTailRefreshCoordinator::new();
        assert_eq!(
            coordinator.activate(room_a.clone(), 7),
            vec![LiveTailSchedulerAction::Start {
                key: room_a.clone(),
                epoch: 7,
                operation_generation: 1,
                limit: 128,
            }]
        );
        assert!(coordinator.mark_unproven(room_b.clone(), 7).is_empty());
        assert!(coordinator.mark_unproven(room_c.clone(), 7).is_empty());
        let start_b = coordinator.finish(room_a.clone(), 7, 1, LiveTailRefreshOutcome::Unchanged);
        (coordinator, start_b)
    };

    let (mut evidence, _) = prepare();
    let logical_actions = [room_b.clone(), room_c.clone(), room_a.clone()]
        .into_iter()
        .flat_map(|key| evidence.invalidate_epoch(key, 8))
        .collect::<Vec<_>>();
    assert_eq!(
        logical_actions,
        vec![
            LiveTailSchedulerAction::CancelNetwork {
                key: room_b.clone(),
                operation_generation: 2,
            },
            LiveTailSchedulerAction::Start {
                key: room_c.clone(),
                epoch: 7,
                operation_generation: 3,
                limit: 128,
            },
            LiveTailSchedulerAction::CancelNetwork {
                key: room_c.clone(),
                operation_generation: 3,
            },
            LiveTailSchedulerAction::Start {
                key: room_b.clone(),
                epoch: 8,
                operation_generation: 4,
                limit: 128,
            },
            LiveTailSchedulerAction::CancelNetwork {
                key: room_b.clone(),
                operation_generation: 4,
            },
            LiveTailSchedulerAction::Start {
                key: room_a.clone(),
                epoch: 8,
                operation_generation: 5,
                limit: 128,
            },
        ],
        "the coordinator cancellation stream must remain causal",
    );

    let (coordinator, start_b) = prepare();
    manager.live_tail_refreshes = coordinator;
    manager.apply_live_tail_scheduler_actions(start_b).await;
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if !log
                .lock()
                .expect("live-tail replacement log lock")
                .is_empty()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("initial delayed B start");
    log.lock().expect("live-tail replacement log lock").clear();

    let starts = manager
        .invalidate_live_tail_epoch_for_existing_rooms(8)
        .await;
    manager.apply_live_tail_scheduler_actions(starts).await;
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if log
                .lock()
                .expect("live-tail replacement log lock")
                .iter()
                .any(|entry| entry.starts_with("start:A:epoch=8:"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("final replacement start");
    tokio::task::yield_now().await;
    assert_eq!(
        *log.lock().expect("live-tail replacement log lock"),
        [
            "cancel-network:B:operation=2",
            "start:A:epoch=8:operation=5:limit=128",
        ],
        "only the already-dispatched network and final coordinator start reach actors",
    );
}

#[test]
fn causal_projection_domains_route_equal_raw_serial_without_collision() {
    let actor_generation = 4;
    let raw_serial = 1;
    let projection_batch = 1;
    let published_batch_id = TimelineBatchId(21);
    let historical_operation =
        CausalProjectionOperationId::new(CausalProjectionDomain::HistoricalGap, raw_serial)
            .expect("historical serial fits the transport envelope");
    let live_tail_operation =
        CausalProjectionOperationId::new(CausalProjectionDomain::LiveTail, raw_serial)
            .expect("live-tail serial fits the transport envelope");

    assert_eq!(historical_operation.encode_transport(), raw_serial);
    assert_eq!(
        live_tail_operation.encode_transport(),
        CAUSAL_PROJECTION_DOMAIN_BIT | raw_serial,
    );
    assert!(
        CausalProjectionOperationId::new(
            CausalProjectionDomain::HistoricalGap,
            CAUSAL_PROJECTION_DOMAIN_BIT,
        )
        .is_none(),
        "raw serials must never consume the operation-domain bit",
    );
    assert_eq!(
        next_causal_projection_serial(CAUSAL_PROJECTION_SERIAL_MAX),
        None,
        "exhaustion is terminal while the same domain owns a pending identity",
    );
    assert_eq!(
        next_causal_projection_serial(CAUSAL_PROJECTION_SERIAL_MAX),
        None,
        "one actor generation never wraps even when no operation is pending",
    );

    let mut historical = TimelineGapProjectionCorrelation::default();
    historical.begin(actor_generation, historical_operation);
    assert_eq!(
        historical.complete(
            actor_generation,
            historical_operation,
            Some(projection_batch),
        ),
        TimelineGapProjectionCompletion::Pending,
    );
    let mut live_tail = TimelineGapProjectionCorrelation::default();
    live_tail.begin(actor_generation, live_tail_operation);
    assert_eq!(
        live_tail.complete(
            actor_generation,
            live_tail_operation,
            Some(projection_batch),
        ),
        TimelineGapProjectionCompletion::Pending,
    );

    let historical_projection = CausalProjectionId::decode_transport(GapRepairProjectionId {
        actor_generation,
        repair_generation: historical_operation.encode_transport(),
        projection_batch,
    });
    let historical_observation = observe_causal_projection(
        &mut historical,
        &mut live_tail,
        historical_projection,
        published_batch_id,
    );
    assert_eq!(
        historical_observation.historical_gap_batch_id,
        Some(published_batch_id),
    );
    assert_eq!(historical_observation.live_tail_batch_id, None);
    assert!(
        live_tail.is_pending(),
        "historical tag cannot prove live-tail freshness"
    );

    // Re-arm the historical correlation to prove the reverse isolation on
    // the same actor/raw serial/batch collision.
    historical.begin(actor_generation, historical_operation);
    assert_eq!(
        historical.complete(
            actor_generation,
            historical_operation,
            Some(projection_batch),
        ),
        TimelineGapProjectionCompletion::Pending,
    );
    let live_tail_projection = CausalProjectionId::decode_transport(GapRepairProjectionId {
        actor_generation,
        repair_generation: live_tail_operation.encode_transport(),
        projection_batch,
    });
    let live_tail_observation = observe_causal_projection(
        &mut historical,
        &mut live_tail,
        live_tail_projection,
        TimelineBatchId(22),
    );
    assert_eq!(live_tail_observation.historical_gap_batch_id, None);
    assert_eq!(
        live_tail_observation.live_tail_batch_id,
        Some(TimelineBatchId(22)),
    );
    assert!(
        historical.is_pending(),
        "live-tail tag cannot release historical repair"
    );

    assert_eq!(
        observe_causal_projection(
            &mut historical,
            &mut live_tail,
            live_tail_projection,
            TimelineBatchId(23),
        ),
        CausalProjectionObservation::default(),
        "one live-tail projection can complete only once",
    );
}

#[tokio::test]
async fn room_actor_hydrates_a_historical_sender_without_a_live_event() {
    use matrix_sdk::ruma::events::room::member::MembershipState;
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let sdk_room_id = matrix_sdk::ruma::room_id!("!historical-profile:example.org");
    let event_id = matrix_sdk::ruma::event_id!("$historical-profile:example.org");
    let room = server.sync_joined_room(&client, sdk_room_id).await;
    let factory = EventFactory::new().room(sdk_room_id);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(sdk_room_id).add_timeline_event(
                factory
                    .text_msg("historical")
                    .sender(User::Carol)
                    .event_id(event_id)
                    .into_raw_sync(),
            ),
        )
        .await;
    server
        .mock_get_members()
        .ok(vec![
            factory
                .member(User::Alice)
                .membership(MembershipState::Join)
                .into_raw(),
            factory
                .member(User::Carol)
                .display_name("Carol")
                .membership(MembershipState::Join)
                .into_raw(),
        ])
        .expect(1)
        .named("historical-profile-members")
        .mount()
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("room timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".to_owned(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), sdk_room_id.to_string());
    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(8);
    manager.action_tx = action_tx;
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let mut event_rx = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let _actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(68),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        actor_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let hydrated = executor::timeout(Duration::from_secs(2), async {
        let mut saw_unavailable_initial = false;
        loop {
            match event_rx.recv().await.expect("timeline event") {
                CoreEvent::Timeline(TimelineEvent::InitialItems {
                    key: event_key,
                    items,
                    ..
                }) if event_key == key => {
                    let item = items
                        .iter()
                        .find(|item| timeline_item_event_id(item) == Some(event_id.as_str()))
                        .expect("historical initial item");
                    assert_eq!(item.sender_label, None);
                    saw_unavailable_initial = true;
                }
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: event_key,
                    diffs,
                    ..
                }) if event_key == key && saw_unavailable_initial => {
                    if let Some(item) = diffs.iter().find_map(|diff| match diff {
                        koushi_protocol::event::TimelineDiff::Set { item, .. }
                            if timeline_item_event_id(item) == Some(event_id.as_str()) =>
                        {
                            Some(item)
                        }
                        _ => None,
                    }) && item.sender_label.as_deref() == Some("Carol")
                    {
                        break true;
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("member hydration must settle through an ordinary timeline diff");
    assert!(hydrated);
}

#[tokio::test]
async fn timeline_actor_spawn_returns_before_authoritative_publish_waits_for_manager_capacity() {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!startup-capacity:example.org");
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("synthetic")
                    .event_id(matrix_sdk::ruma::event_id!("$startup:example.org"))
                    .into_raw_sync(),
            ),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("room timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".to_owned(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey("@startup:test".to_owned()), room_id.to_string());
    let generations = Arc::new(TimelineActorGenerationGate::default());
    let actor_generation = generations.activate_after_quiescence(&key).await.generation;
    let (manager_tx, mut manager_rx) = mpsc::channel(1);
    manager_tx
        .send(TimelineMessage::IgnoredUsersUpdated {
            user_ids: BTreeSet::new(),
        })
        .await
        .expect("saturate manager mailbox");
    let (action_tx, _action_rx) = mpsc::channel(8);
    let (event_tx, _) = broadcast::channel(8);
    let (terminal_ingress, _terminal_rx) = TimelineSendTerminalIngress::channel();

    let handle = executor::timeout(
        Duration::from_millis(100),
        TimelineActor::spawn_unclaimed(
            key.clone(),
            timeline,
            session,
            fake_rid(38_001),
            true,
            action_tx,
            event_tx,
            None,
            BTreeSet::new(),
            None,
            LinkPreviewContext::default(),
            AccountWorkScheduler::default(),
            Arc::new(Mutex::new(ThreadRootProjectionService::default())),
            false,
            true,
            generations,
            actor_generation,
            None,
            SharedSendCompletionCoordinator::default(),
            terminal_ingress,
            manager_tx,
            None,
            Default::default(),
        ),
    )
    .await
    .expect("actor construction must not await manager capacity");

    assert!(matches!(
        manager_rx.recv().await,
        Some(TimelineMessage::IgnoredUsersUpdated { .. })
    ));
    assert!(matches!(
        // Liveness bound: a publish that never resumes leaves this pending.
        executor::timeout(Duration::from_secs(60), manager_rx.recv())
            .await
            .expect("authoritative startup publish must resume after capacity opens"),
        Some(TimelineMessage::AuthoritativeReadStateObserved {
            key: observed,
            actor_generation: observed_generation,
            ..
        }) if observed == key && observed_generation == actor_generation
    ));
    handle.stop().await;
}

#[tokio::test]
async fn live_tail_replacement_ignores_old_epoch_actor_and_projection_completion() {
    let room = TimelineKey::room(AccountKey("@a:test".to_owned()), "!a:test");
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut manager = live_tail_test_manager(HashMap::from([(
        room.clone(),
        live_tail_test_actor_handle("A", log.clone()),
    )]));
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&room)
        .await
        .generation;

    manager.room_subscription_service_epoch = 7;
    manager
        .handle_committed_room_selection(fake_rid(1), room.clone(), false, false)
        .await;
    let replacement_starts = manager
        .invalidate_live_tail_epoch_for_existing_rooms(8)
        .await;
    manager
        .apply_live_tail_scheduler_actions(replacement_starts)
        .await;

    assert_eq!(
        manager.live_tail_refreshes.freshness(&room),
        Some(
            crate::live_tail_freshness::LiveTailFreshnessState::Refreshing {
                epoch: 8,
                operation_generation: 2,
            }
        ),
        "the replacement sync run must fence epoch 7 before an old completion can arrive",
    );
    manager
        .handle_live_tail_refresh_completed(
            room.clone(),
            actor_generation,
            7,
            1,
            MatrixLiveTailRefreshOutcome::Advanced { events: 1 },
            128,
            1,
            1,
        )
        .await;
    manager
        .handle_live_tail_refresh_completed(
            room.clone(),
            actor_generation.saturating_sub(1),
            8,
            2,
            MatrixLiveTailRefreshOutcome::Advanced { events: 1 },
            128,
            1,
            1,
        )
        .await;
    assert_eq!(
        manager.live_tail_refreshes.freshness(&room),
        Some(
            crate::live_tail_freshness::LiveTailFreshnessState::Refreshing {
                epoch: 8,
                operation_generation: 2,
            }
        ),
    );

    let mut projection = TimelineGapProjectionCorrelation::default();
    let operation = live_tail_causal_projection_operation(2);
    projection.begin(actor_generation, operation);
    assert_eq!(
        projection.complete(actor_generation, operation, Some(2)),
        TimelineGapProjectionCompletion::Pending
    );
    for stale in [
        CausalProjectionId {
            actor_generation: actor_generation.saturating_sub(1),
            operation,
            projection_batch: 2,
        },
        CausalProjectionId {
            actor_generation,
            operation: live_tail_causal_projection_operation(1),
            projection_batch: 2,
        },
        CausalProjectionId {
            actor_generation,
            operation,
            projection_batch: 1,
        },
    ] {
        assert_eq!(projection.observe(stale, TimelineBatchId(9)), None);
        assert!(projection.is_pending());
    }
    assert_eq!(
        projection.observe(
            CausalProjectionId {
                actor_generation,
                operation,
                projection_batch: 2,
            },
            TimelineBatchId(10),
        ),
        Some(TimelineBatchId(10))
    );

    manager
        .handle_live_tail_refresh_completed(
            room.clone(),
            actor_generation,
            8,
            2,
            MatrixLiveTailRefreshOutcome::Advanced { events: 1 },
            128,
            1,
            1,
        )
        .await;
    assert_eq!(
        manager.live_tail_refreshes.freshness(&room),
        Some(crate::live_tail_freshness::LiveTailFreshnessState::Fresh { epoch: 8 }),
    );

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if log.lock().expect("live-tail log lock").len() == 3 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("replacement epoch log completed");
    assert_eq!(
        *log.lock().expect("live-tail log lock"),
        [
            "start:A:epoch=7:limit=128",
            "cancel-network:A:epoch=7",
            "start:A:epoch=8:limit=128",
        ]
    );
}

#[test]
fn activity_row_from_timeline_item_preserves_thread_root_event_id() {
    let mut item = timeline_item(
        "$thread-reply:test",
        Some("reply body"),
        "@sender:test",
        false,
    );
    item.thread_root = Some("$thread-root:test".to_owned());

    let row = activity_row_from_timeline_item("!room:test", &item)
        .expect("event timeline item should project to an activity row");
    let value = serde_json::to_value(&row).expect("activity row should serialize");

    assert_eq!(value["event_id"], serde_json::json!("$thread-reply:test"));
    assert_eq!(
        value["thread_root_event_id"],
        serde_json::json!("$thread-root:test")
    );
}

#[test]
fn timeline_navigation_marks_first_unread_inside_viewport() {
    let items = vec![
        timeline_item("$read:test", Some("read"), "@alice:test", false),
        timeline_item("$unread:test", Some("unread"), "@alice:test", false),
        timeline_item("$newer:test", Some("newer"), "@alice:test", false),
    ];

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$read:test"),
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            first_visible_event_id: Some("$unread:test".to_owned()),
            last_visible_event_id: Some("$newer:test".to_owned()),
            visible_gap_ids: Vec::new(),
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: true,
        },
        Some("@me:test"),
    );

    assert_eq!(snapshot.read_marker_event_id.as_deref(), Some("$read:test"));
    assert_eq!(
        snapshot.first_unread_event_id.as_deref(),
        Some("$unread:test")
    );
    assert_eq!(snapshot.unread_event_count, 2);
    assert_eq!(
        snapshot.unread_position,
        TimelineUnreadPosition::InsideViewport
    );
    assert_eq!(snapshot.newer_event_count, 0);
}

#[test]
fn timeline_navigation_separates_local_viewed_and_server_confirmed_boundaries() {
    let items = vec![
        timeline_item("$server:test", Some("server"), "@alice:test", false),
        timeline_item("$local:test", Some("local"), "@alice:test", false),
    ];
    let snapshot = derive_timeline_navigation_snapshot_with_read_state(
        &room_key().kind,
        &items,
        Some("$server:test"),
        Some("$server:test"),
        None,
        Some("$local:test"),
        TimelineReadStateSync::Pending,
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            first_visible_event_id: Some("$local:test".to_owned()),
            last_visible_event_id: Some("$local:test".to_owned()),
            visible_gap_ids: Vec::new(),
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: true,
        },
        Some("@me:test"),
    );

    assert_eq!(
        snapshot.local_viewed_event_id.as_deref(),
        Some("$local:test")
    );
    assert_eq!(
        snapshot.server_confirmed_read_event_id.as_deref(),
        Some("$server:test")
    );
    assert_eq!(
        snapshot.read_marker_event_id.as_deref(),
        Some("$server:test")
    );
    assert_eq!(
        snapshot.read_marker_display_event_id.as_deref(),
        Some("$local:test")
    );
    assert_eq!(snapshot.read_state_sync, TimelineReadStateSync::Pending);
}

#[test]
fn timeline_navigation_reports_unread_below_viewport_and_newer_count() {
    let items = vec![
        timeline_item("$read:test", Some("read"), "@alice:test", false),
        timeline_item("$visible:test", Some("visible"), "@alice:test", false),
        timeline_item("$unread:test", Some("unread"), "@alice:test", false),
        timeline_item("$newer:test", Some("newer"), "@alice:test", false),
    ];

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$visible:test"),
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            first_visible_event_id: Some("$read:test".to_owned()),
            last_visible_event_id: Some("$visible:test".to_owned()),
            visible_gap_ids: Vec::new(),
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: false,
        },
        Some("@me:test"),
    );

    assert_eq!(
        snapshot.first_unread_event_id.as_deref(),
        Some("$unread:test")
    );
    assert_eq!(snapshot.unread_event_count, 2);
    assert_eq!(
        snapshot.unread_position,
        TimelineUnreadPosition::BelowViewport
    );
    assert_eq!(snapshot.newer_event_count, 2);
}

#[test]
fn timeline_navigation_does_not_count_read_history_below_viewport_as_newer() {
    let items = vec![
        timeline_item("$visible:test", Some("visible"), "@alice:test", false),
        timeline_item("$read-a:test", Some("read a"), "@alice:test", false),
        timeline_item("$read-b:test", Some("read b"), "@alice:test", false),
        timeline_item(
            "$read-marker:test",
            Some("read marker"),
            "@alice:test",
            false,
        ),
    ];

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$read-marker:test"),
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            first_visible_event_id: Some("$visible:test".to_owned()),
            last_visible_event_id: Some("$visible:test".to_owned()),
            visible_gap_ids: Vec::new(),
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: false,
        },
        Some("@me:test"),
    );

    assert_eq!(snapshot.first_unread_event_id, None);
    assert_eq!(snapshot.unread_event_count, 0);
    assert_eq!(snapshot.newer_event_count, 0);
    assert!(!snapshot.can_jump_to_bottom);
}

#[test]
fn timeline_navigation_does_not_count_newer_events_without_read_marker() {
    let items = vec![
        timeline_item("$visible:test", Some("visible"), "@alice:test", false),
        timeline_item("$loaded:test", Some("loaded"), "@alice:test", false),
    ];

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        None,
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            first_visible_event_id: Some("$visible:test".to_owned()),
            last_visible_event_id: Some("$visible:test".to_owned()),
            visible_gap_ids: Vec::new(),
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: false,
        },
        Some("@me:test"),
    );

    assert_eq!(snapshot.read_marker_event_id, None);
    assert_eq!(snapshot.unread_event_count, 0);
    assert_eq!(snapshot.newer_event_count, 0);
    assert!(!snapshot.can_jump_to_bottom);
}

#[test]
fn timeline_navigation_ignores_own_local_and_synthetic_items_for_unread_counts() {
    let mut own = timeline_item("$own:test", Some("own"), "@me:test", false);
    own.id = TimelineItemId::Event {
        event_id: "$own:test".to_owned(),
    };
    let mut local = timeline_item("$local:test", Some("local"), "@me:test", false);
    local.id = TimelineItemId::Transaction {
        transaction_id: "txn-local".to_owned(),
    };
    let mut synthetic = timeline_item("$synthetic:test", Some("divider"), "@me:test", false);
    synthetic.id = TimelineItemId::Synthetic {
        synthetic_id: "date-divider".to_owned(),
    };
    let items = vec![
        timeline_item("$read:test", Some("read"), "@alice:test", false),
        own,
        local,
        synthetic,
        timeline_item("$remote:test", Some("remote"), "@alice:test", false),
    ];

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$read:test"),
        &TimelineViewportObservation {
            settled_thread_reply_event_ids: Vec::new(),
            settled_thread_reply_generation: None,
            settled_thread_reply_actor_generation: None,
            display_window_revision: None,
            first_visible_event_id: Some("$read:test".to_owned()),
            last_visible_event_id: Some("$remote:test".to_owned()),
            visible_gap_ids: Vec::new(),
            bottom_arrival: TimelineBottomArrival::User,
            at_bottom: true,
        },
        Some("@me:test"),
    );

    assert_eq!(
        snapshot.first_unread_event_id.as_deref(),
        Some("$remote:test")
    );
    assert_eq!(snapshot.unread_event_count, 1);
    assert_eq!(snapshot.newer_event_count, 0);
}

#[test]
fn unread_consistency_diagnostic_correlates_thread_receipt_with_latest_reply_projection() {
    let key = thread_key();
    let mut root = timeline_item("$root:test", Some("root"), "@me:test", false);
    root.thread_summary = Some(ThreadSummaryDto {
        latest_preview_formulas: Vec::new(),
        reply_count: 1,
        unread_count: 0,
        latest_event_id: Some("$reply:test".to_owned()),
        latest_sender: Some("@alice:test".to_owned()),
        latest_sender_label: Some("Alice".to_owned()),
        latest_body_preview: Some("reply".to_owned()),
        latest_timestamp_ms: Some(2),
    });
    let mut reply = timeline_item("$reply:test", Some("reply"), "@alice:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    let canonical_items = vec![root.clone(), reply];
    let snapshot = derive_timeline_navigation_snapshot(
        &thread_key().kind,
        &canonical_items,
        Some("$root:test"),
        &TimelineViewportObservation::default(),
        Some("@me:test"),
    );
    let thread_attention = ThreadAttentionTracker {
        receipt_event_id: Some("$reply:test".to_owned()),
        ..ThreadAttentionTracker::default()
    };

    let event = timeline_unread_consistency_diagnostic_event(
        "test",
        &key,
        &canonical_items,
        &[root],
        None,
        &snapshot,
        &thread_attention,
    );
    let has_field = |key, expected| {
        event
            .fields
            .iter()
            .any(|field| field.key == key && field.value == expected)
    };

    assert_eq!(event.source, "core.timeline_unread_consistency");
    assert!(has_field("timeline", DiagnosticValue::Token("thread")));
    assert!(has_field(
        "first_unread_has_thread_root",
        DiagnosticValue::Boolean(true)
    ));
    assert!(has_field(
        "thread_receipt_in_canonical",
        DiagnosticValue::Boolean(true)
    ));
    assert!(has_field(
        "thread_receipt_matches_timeline_root",
        DiagnosticValue::Boolean(true)
    ));
    assert!(has_field(
        "latest_reply_activity_matches_first_unread",
        DiagnosticValue::Boolean(true)
    ));
    assert!(has_field(
        "thread_attention_count",
        DiagnosticValue::Count(0)
    ));
    assert!(has_field("unread_event_count", DiagnosticValue::Count(1)));
}

#[tokio::test]
async fn forward_pagination_on_room_key_fails_invalid_direction() {
    let (runtime, _stores) = CoreRuntime::start_isolated();
    let mut conn = runtime.attach();

    // Inject a Ready session so commands are not gated.
    runtime
        .inject_actions(vec![
            AppAction::RestoreSessionRequested,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://test.test".to_owned(),
                user_id: "@a:test".to_owned(),
                device_id: "DEV".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
        ])
        .await;

    // Wait for Ready.
    loop {
        if matches!(conn.snapshot().session, SessionState::Ready(_)) {
            break;
        }
        crate::executor::sleep(Duration::from_millis(5)).await;
    }

    let rid = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Subscribe {
        request_id: rid,
        key: room_key(),
        initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
    }))
    .await
    .expect("submit");

    // Subscribe will fail (no real session) — we don't care. Send forward paginate.
    let paginate_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id: paginate_id,
        key: room_key(),
        direction: PaginationDirection::Forward,
        event_count: 20,
    }))
    .await
    .expect("submit");

    // Drain until we find a failure for paginate_id.
    loop {
        let timeout = tokio::time::timeout(Duration::from_secs(5), conn.recv_event()).await;
        let event = timeout.expect("no timeout").expect("no lag");
        match event {
            CoreEvent::OperationFailed {
                request_id,
                failure,
            } if request_id == paginate_id => {
                // Subscribe failed, so the key is not subscribed — we get NotSubscribed.
                // OR we get InvalidDirection if subscribe somehow succeeded.
                // Either way, it MUST NOT succeed.
                assert!(
                    matches!(
                        failure,
                        CoreFailure::TimelineOperationFailed {
                            kind: TimelineFailureKind::InvalidDirection
                                | TimelineFailureKind::NotSubscribed
                                | TimelineFailureKind::Sdk,
                        }
                    ),
                    "expected timeline failure, got: {failure:?}"
                );
                return;
            }
            _ => continue,
        }
    }
}

#[tokio::test]
async fn forward_pagination_on_thread_key_not_subscribed() {
    let (runtime, _stores) = CoreRuntime::start_isolated();
    let mut conn = runtime.attach();

    runtime
        .inject_actions(vec![
            AppAction::RestoreSessionRequested,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://test.test".to_owned(),
                user_id: "@a:test".to_owned(),
                device_id: "DEV".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
        ])
        .await;
    loop {
        if matches!(conn.snapshot().session, SessionState::Ready(_)) {
            break;
        }
        crate::executor::sleep(Duration::from_millis(5)).await;
    }

    // Do NOT subscribe; paginate forward on thread key → NotSubscribed.
    let paginate_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id: paginate_id,
        key: thread_key(),
        direction: PaginationDirection::Forward,
        event_count: 10,
    }))
    .await
    .expect("submit");

    loop {
        let timeout = tokio::time::timeout(Duration::from_secs(5), conn.recv_event()).await;
        let event = timeout.expect("no timeout").expect("no lag");
        match event {
            CoreEvent::OperationFailed {
                request_id,
                failure,
            } if request_id == paginate_id => {
                assert!(
                    matches!(
                        failure,
                        CoreFailure::TimelineOperationFailed {
                            kind: TimelineFailureKind::InvalidDirection
                                | TimelineFailureKind::NotSubscribed,
                        }
                    ),
                    "got: {failure:?}"
                );
                return;
            }
            _ => continue,
        }
    }
}

#[test]
fn focused_allows_forward_direction_in_paginate_logic() {
    // Test the direction check logic directly: forward IS allowed on Focused.
    let key = focused_key();
    let is_focused = matches!(key.kind, TimelineKind::Focused { .. });
    assert!(is_focused, "focused key must match Focused");

    // Forward + Focused: should NOT trigger InvalidDirection.
    let direction = PaginationDirection::Forward;
    let is_invalid = direction == PaginationDirection::Forward
        && !matches!(key.kind, TimelineKind::Focused { .. });
    assert!(
        !is_invalid,
        "forward on Focused must not be invalid direction"
    );
}

#[test]
fn backward_direction_never_invalid_for_any_kind() {
    for key in [room_key(), focused_key(), thread_key()] {
        let direction = PaginationDirection::Backward;
        let is_invalid = direction == PaginationDirection::Forward
            && !matches!(key.kind, TimelineKind::Focused { .. });
        assert!(
            !is_invalid,
            "backward pagination should never be InvalidDirection for key: {key:?}"
        );
    }
}

#[tokio::test]
async fn paginate_on_unsubscribed_key_returns_not_subscribed() {
    let (runtime, _stores) = CoreRuntime::start_isolated();
    let mut conn = runtime.attach();

    runtime
        .inject_actions(vec![
            AppAction::RestoreSessionRequested,
            AppAction::RestoreSessionSucceeded(SessionInfo {
                homeserver: "https://test.test".to_owned(),
                user_id: "@a:test".to_owned(),
                device_id: "DEV".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            }),
            AppAction::CurrentDeviceTrustChanged(koushi_state::CurrentDeviceTrustState::Verified),
        ])
        .await;
    loop {
        if matches!(conn.snapshot().session, SessionState::Ready(_)) {
            break;
        }
        crate::executor::sleep(Duration::from_millis(5)).await;
    }

    let rid = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Paginate {
        request_id: rid,
        key: room_key(),
        direction: PaginationDirection::Backward,
        event_count: 20,
    }))
    .await
    .expect("submit");

    loop {
        let timeout = tokio::time::timeout(Duration::from_secs(5), conn.recv_event()).await;
        let event = timeout.expect("no timeout").expect("no lag");
        match event {
            CoreEvent::OperationFailed {
                request_id,
                failure,
            } if request_id == rid => {
                assert_eq!(
                    failure,
                    CoreFailure::TimelineOperationFailed {
                        kind: TimelineFailureKind::NotSubscribed
                    }
                );
                return;
            }
            _ => continue,
        }
    }
}

#[tokio::test]
async fn sdk_vector_diff_batch_preserves_prefix_for_append_and_pop_variants() {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!sdk-diff-shapes:example.org");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(
                    factory
                        .text_msg("prefix-a")
                        .event_id(matrix_sdk::ruma::event_id!("$prefix-a:example.org"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    factory
                        .text_msg("prefix-b")
                        .event_id(matrix_sdk::ruma::event_id!("$prefix-b:example.org"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    factory
                        .text_msg("append-a")
                        .event_id(matrix_sdk::ruma::event_id!("$append-a:example.org"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    factory
                        .text_msg("append-b")
                        .event_id(matrix_sdk::ruma::event_id!("$append-b:example.org"))
                        .into_raw_sync(),
                ),
        )
        .await;
    let timeline = koushi_timeline_builder(
        &room,
        TimelineFocus::Live {
            hide_threaded_events: false,
        },
    )
    .build()
    .await
    .expect("room timeline");
    let (sdk_items, _stream) = timeline.subscribe().await;
    let event = |event_id: &str| {
        sdk_items
            .iter()
            .find(|item| {
                item.as_event()
                    .and_then(|event| event.event_id())
                    .is_some_and(|candidate| candidate.as_str() == event_id)
            })
            .cloned()
            .expect("fixture SDK event")
    };
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut canonical = vec![
        sdk_item_to_timeline_item(
            &key,
            &event("$prefix-a:example.org"),
            Some(User::Alice.into()),
        ),
        sdk_item_to_timeline_item(
            &key,
            &event("$prefix-b:example.org"),
            Some(User::Alice.into()),
        ),
    ];
    let diffs = sdk_vector_diffs_to_timeline_diffs(
        &[
            eyeball_im::VectorDiff::Append {
                values: eyeball_im::Vector::from(vec![
                    event("$append-a:example.org"),
                    event("$append-b:example.org"),
                ]),
            },
            eyeball_im::VectorDiff::PopBack,
            eyeball_im::VectorDiff::PopFront,
        ],
        canonical.len(),
        &key,
        Some(User::Alice.into()),
        None,
        None,
    );
    apply_timeline_diffs_to_items(&mut canonical, &diffs);

    assert_eq!(
        canonical
            .iter()
            .filter_map(|item| match &item.id {
                TimelineItemId::Event { event_id } => Some(event_id.as_str()),
                TimelineItemId::Transaction { .. } | TimelineItemId::Synthetic { .. } => None,
            })
            .collect::<Vec<_>>(),
        vec!["$prefix-b:example.org", "$append-a:example.org"],
        "Append must retain the existing prefix and PopBack must remove only the live edge"
    );
}

#[test]
fn navigation_display_anchor_advances_past_own_messages_after_marker() {
    let other = timeline_item("$other", Some("hello"), "@bob", false);
    let own1 = timeline_item("$own1", Some("own1"), "@alice", false);
    let own2 = timeline_item("$own2", Some("own2"), "@alice", false);
    let items = vec![other, own1, own2];
    let observation = TimelineViewportObservation::default();

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$other"),
        &observation,
        Some("@alice"),
    );

    assert_eq!(snapshot.read_marker_event_id, Some("$other".to_owned()));
    assert_eq!(snapshot.first_unread_event_id, None);
    assert_eq!(
        snapshot.read_marker_display_event_id,
        Some("$own2".to_owned())
    );
}

#[test]
fn navigation_display_anchor_stays_at_marker_when_no_own_messages_after() {
    let other = timeline_item("$other", Some("hello"), "@bob", false);
    let remote = timeline_item("$remote", Some("remote"), "@bob", false);
    let items = vec![other, remote];
    let observation = TimelineViewportObservation::default();

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$other"),
        &observation,
        Some("@alice"),
    );

    assert_eq!(snapshot.first_unread_event_id, Some("$remote".to_owned()));
    assert_eq!(
        snapshot.read_marker_display_event_id.as_deref(),
        Some("$other")
    );
}

#[test]
fn navigation_display_anchor_advances_from_own_marker_to_later_own_message() {
    let own1 = timeline_item("$own1", Some("own1"), "@alice", false);
    let own2 = timeline_item("$own2", Some("own2"), "@alice", false);
    let items = vec![own1, own2];
    let observation = TimelineViewportObservation::default();

    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$own1"),
        &observation,
        Some("@alice"),
    );

    assert_eq!(snapshot.read_marker_event_id, Some("$own1".to_owned()));
    assert_eq!(snapshot.first_unread_event_id, None);
    assert_eq!(
        snapshot.read_marker_display_event_id,
        Some("$own2".to_owned())
    );
}

#[test]
fn room_navigation_does_not_recount_hidden_thread_replies() {
    let marker = timeline_item("$read:test", Some("read"), "@other:test", false);
    let mut items = vec![marker];
    for index in 0..5 {
        let mut reply = timeline_item(
            &format!("$reply-{index}:test"),
            Some("reply"),
            "@other:test",
            false,
        );
        reply.thread_root = Some("$root:test".to_owned());
        items.push(reply);
    }
    let observation = TimelineViewportObservation {
        first_visible_event_id: Some("$read:test".to_owned()),
        last_visible_event_id: Some("$read:test".to_owned()),
        at_bottom: false,
        ..Default::default()
    };
    let snapshot = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$read:test"),
        &observation,
        Some("@me:test"),
    );
    assert_eq!(snapshot.unread_event_count, 0);
    assert_eq!(snapshot.newer_event_count, 0);
    assert_eq!(snapshot.first_unread_event_id, None);
}

#[test]
fn room_navigation_preserves_hidden_receipt_position_and_thread_scope() {
    let first = timeline_item("$first:test", Some("first"), "@other:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@other:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    let later = timeline_item("$later:test", Some("later"), "@other:test", false);
    let mut own_reply = timeline_item("$own:test", Some("own reply"), "@me:test", false);
    own_reply.thread_root = Some("$root:test".to_owned());
    let items = vec![first, reply, later, own_reply];
    let observation = TimelineViewportObservation {
        first_visible_event_id: Some("$first:test".to_owned()),
        last_visible_event_id: Some("$first:test".to_owned()),
        at_bottom: false,
        ..Default::default()
    };
    let room = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$reply:test"),
        &observation,
        Some("@me:test"),
    );
    assert_eq!(room.unread_event_count, 1);
    assert_eq!(room.newer_event_count, 1);
    assert_eq!(room.first_unread_event_id.as_deref(), Some("$later:test"));
    let read_room = derive_timeline_navigation_snapshot(
        &room_key().kind,
        &items,
        Some("$later:test"),
        &observation,
        Some("@me:test"),
    );
    assert_eq!(
        read_room.read_marker_display_event_id.as_deref(),
        Some("$later:test"),
        "an own hidden reply must not move the room divider"
    );
    let thread = derive_timeline_navigation_snapshot(
        &thread_key().kind,
        &items[..2],
        Some("$first:test"),
        &observation,
        Some("@me:test"),
    );
    assert_eq!(thread.unread_event_count, 1);
    assert_eq!(thread.newer_event_count, 1);
}

#[test]
fn confirmed_thread_receipt_cannot_display_before_an_older_local_boundary() {
    let mut own = timeline_item("$own:test", Some("edited own reply"), "@me:test", false);
    let mut latest = timeline_item("$latest:test", Some("latest reply"), "@other:test", false);
    own.thread_root = Some("$root:test".into());
    latest.thread_root = Some("$root:test".into());
    let kind = koushi_protocol::TimelineKind::Thread {
        room_id: "!room:test".into(),
        root_event_id: "$root:test".into(),
    };
    for (server, local, expected) in [
        ("$latest:test", "$own:test", "$latest:test"),
        ("$own:test", "$latest:test", "$latest:test"),
        ("$latest:test", "$latest:test", "$latest:test"),
        ("$latest:test", "$missing:test", "$latest:test"),
        ("$missing:test", "$own:test", "$own:test"),
    ] {
        let snapshot = derive_timeline_navigation_snapshot_with_read_state(
            &kind,
            &[own.clone(), latest.clone()],
            Some(server),
            Some(server),
            None,
            Some(local),
            TimelineReadStateSync::Synced,
            &TimelineViewportObservation::default(),
            Some("@me:test"),
        );
        assert_eq!(
            snapshot
                .read_marker_display_event_id
                .as_deref()
                .or(snapshot.read_marker_event_id.as_deref()),
            Some(expected),
            "the divider must use the newest proven boundary, whether local or confirmed"
        );
    }
}

#[test]
fn confirmed_hidden_thread_boundary_uses_a_visible_divider() {
    let mut own = timeline_item("$own:test", Some("own"), "@me:test", false);
    let mut edit = timeline_item("$edit:test", Some("edit"), "@me:test", false);
    own.thread_root = Some("$root:test".into());
    edit.thread_root = Some("$root:test".into());
    edit.is_hidden = true;
    let kind = koushi_protocol::TimelineKind::Thread {
        room_id: "!room:test".into(),
        root_event_id: "$root:test".into(),
    };
    let snapshot = derive_timeline_navigation_snapshot_with_read_state(
        &kind,
        &[own, edit],
        Some("$edit:test"),
        Some("$edit:test"),
        None,
        Some("$own:test"),
        TimelineReadStateSync::Synced,
        &TimelineViewportObservation::default(),
        Some("@me:test"),
    );
    assert_eq!(snapshot.read_marker_event_id.as_deref(), Some("$edit:test"));
    assert_eq!(
        snapshot.read_marker_display_event_id.as_deref(),
        Some("$own:test")
    );
}

#[test]
fn main_read_divider_uses_the_last_visible_main_row_within_the_read_boundary() {
    let visible = timeline_item("$visible:test", Some("main"), "@other:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@other:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    let hidden = timeline_item("$hidden:test", Some("hidden"), "@other:test", true);
    let boundary = timeline_item("$boundary:test", Some("read"), "@other:test", false);
    let canonical = vec![visible, reply, hidden, boundary];
    let kind = room_key().kind;
    let mut snapshot = derive_timeline_navigation_snapshot(
        &kind,
        &canonical,
        Some("$boundary:test"),
        &TimelineViewportObservation::default(),
        None,
    );
    align_read_marker_display_to_display_rows(&kind, &canonical, &canonical[..3], &mut snapshot);
    assert_eq!(
        snapshot.read_marker_display_event_id.as_deref(),
        Some("$visible:test")
    );
    assert_eq!(
        snapshot.read_marker_event_id.as_deref(),
        Some("$boundary:test")
    );
}

#[test]
fn first_unread_main_row_in_the_window_is_the_display_anchor() {
    let boundary = timeline_item("$boundary:test", Some("read"), "@me:test", false);
    let old = timeline_item("$old:test", Some("unread"), "@other:test", false);
    let mut reply = timeline_item("$reply:test", Some("reply"), "@other:test", false);
    reply.thread_root = Some("$root:test".to_owned());
    let hidden = timeline_item("$hidden:test", Some("hidden"), "@other:test", true);
    let own = timeline_item("$own:test", Some("own"), "@me:test", false);
    let visible = timeline_item("$visible:test", Some("unread here"), "@other:test", false);
    let canonical = vec![boundary, old, reply, hidden, own, visible];
    let kind = room_key().kind;
    let mut snapshot = derive_timeline_navigation_snapshot(
        &kind,
        &canonical,
        Some("$boundary:test"),
        &TimelineViewportObservation::default(),
        Some("@me:test"),
    );
    align_first_unread_display_to_display_rows(
        &kind,
        &canonical,
        &canonical[2..],
        Some("@me:test"),
        &mut snapshot,
    );
    assert_eq!(
        snapshot.first_unread_display_event_id.as_deref(),
        Some("$visible:test")
    );
    assert_eq!(snapshot.first_unread_event_id.as_deref(), Some("$old:test"));
}

#[test]
fn unread_divider_without_display_rows_keeps_the_canonical_row() {
    let before = timeline_item("$before:test", Some("before"), "@other:test", false);
    let after = timeline_item("$after:test", Some("after"), "@other:test", false);
    let canonical = vec![before, after];
    let mut snapshot = derive_timeline_navigation_snapshot_with_read_state(
        &room_key().kind,
        &canonical,
        Some("$before:test"),
        Some("$before:test"),
        None,
        Some("$before:test"),
        TimelineReadStateSync::Synced,
        &TimelineViewportObservation::default(),
        Some("@me:test"),
    );
    align_first_unread_display_to_display_rows(
        &room_key().kind,
        &canonical,
        &[],
        Some("@me:test"),
        &mut snapshot,
    );
    assert_eq!(
        snapshot.first_unread_display_event_id.as_deref(),
        Some("$after:test")
    );
}

#[tokio::test]
async fn replay_initial_items_republishes_unchanged_read_navigation() {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!read-replay:example.org");
    let latest = matrix_sdk::ruma::event_id!("$latest:example.org");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.text_msg("latest").event_id(latest).into_raw_sync()),
        )
        .await;
    server.mock_get_members().ok(vec![]).mount().await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".into(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(8);
    manager.action_tx = action_tx;
    let _drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(80),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;
    assert!(
        actor
            .send_control(TimelineActorControl::ReadStateProjection {
                local_viewed_event_id: Some(latest.to_string()),
                server_confirmed_read_event_id: Some(latest.to_string()),
                sync: TimelineReadStateSync::Synced,
            })
            .await
    );
    let expected = executor::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::NavigationUpdated { snapshot, .. }) =
                events.recv().await.unwrap()
                && snapshot.local_viewed_event_id.as_deref() == Some(latest.as_str())
            {
                break snapshot;
            }
        }
    })
    .await
    .expect("initial read projection");
    // A new subscriber did not receive the old NavigationUpdated. Replaying
    // just messages forces it to fall back to a different room read marker.
    let mut reopened = manager.event_tx.subscribe();
    assert!(
        actor
            .send_control(TimelineActorControl::ReplayInitialItems {
                cause_request_id: fake_rid(81),
            })
            .await
    );
    let replayed = executor::timeout(Duration::from_secs(2), async {
        let mut initial_seen = false;
        loop {
            match reopened.recv().await.unwrap() {
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. }) => initial_seen = true,
                CoreEvent::Timeline(TimelineEvent::NavigationUpdated { snapshot, .. })
                    if initial_seen =>
                {
                    break snapshot;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("replayed items must include unchanged read navigation for a new subscriber");
    let mut expected = expected;
    if let (Some(actual), Some(previous)) = (&replayed.display_window, &mut expected.display_window)
    {
        assert!(actual.revision >= previous.revision);
        previous.revision = actual.revision;
    }
    assert_eq!(replayed, expected);
}

/// #2030: the actor opens with the SDK's stored marker, which is normally outside
/// the resident window for a room that received more events than the window
/// holds. The read the user's own action just completed must still replace it;
/// only an observation is held back there.
#[tokio::test]
async fn an_acknowledged_read_advances_a_boundary_the_window_cannot_place() {
    use matrix_sdk::ruma::{events::AnyRoomAccountDataEvent, serde::Raw};
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!read-freeze:example.org");
    let evicted = matrix_sdk::ruma::event_id!("$evicted:example.org");
    let newer = matrix_sdk::ruma::event_id!("$newer:example.org");
    let marker: Raw<AnyRoomAccountDataEvent> = serde_json::from_value(serde_json::json!({
        "type": "m.fully_read",
        "content": { "event_id": evicted },
    }))
    .expect("fully read account data");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Bob);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_account_data(marker)
                .add_timeline_event(factory.text_msg("newer").event_id(newer).into_raw_sync()),
        )
        .await;
    server.mock_get_members().ok(vec![]).mount().await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".into(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(8);
    manager.action_tx = action_tx;
    let _drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(84),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    // The stored marker is not one of the resident rows, so the index cannot
    // place it: an observation of $newer would be held back here.
    assert!(
        actor
            .send_control(TimelineActorControl::ReadStateProjection {
                local_viewed_event_id: None,
                server_confirmed_read_event_id: Some(newer.to_string()),
                sync: TimelineReadStateSync::Synced,
            })
            .await
    );
    let (acknowledged, ack_rx) = oneshot::channel();
    assert!(
        actor
            .send_control(TimelineActorControl::ApplyReadSuccess {
                kind: ReadActorApplyKind::FullyRead,
                event_id: newer.to_string(),
                acknowledged,
            })
            .await
    );
    assert!(
        executor::timeout(Duration::from_secs(2), ack_rx)
            .await
            .expect("the actor acknowledges the read")
            .expect("acknowledgement sender alive")
    );
    let confirmed = executor::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::NavigationUpdated { snapshot, .. }) =
                events.recv().await.unwrap()
                && snapshot.server_confirmed_read_event_id.as_deref() == Some(newer.as_str())
            {
                break snapshot;
            }
        }
    })
    .await
    .expect("the acknowledged read advances the unobservable boundary");
    assert_eq!(
        confirmed.read_marker_event_id.as_deref(),
        Some(newer.as_str())
    );
    assert_eq!(confirmed.unread_event_count, 0);
}

#[tokio::test]
async fn a_queued_read_projection_cannot_roll_back_a_confirmed_boundary() {
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::room_id!("!read-ordering:example.org");
    let older = matrix_sdk::ruma::event_id!("$older:example.org");
    let newer = matrix_sdk::ruma::event_id!("$newer:example.org");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Bob);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.text_msg("older").event_id(older).into_raw_sync())
                .add_timeline_event(factory.text_msg("newer").event_id(newer).into_raw_sync()),
        )
        .await;
    server.mock_get_members().ok(vec![]).mount().await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .unwrap(),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "http://example.invalid".into(),
            user_id: User::Alice.to_string(),
            device_id: "DEVICE".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(HashMap::new());
    let (action_tx, mut action_rx) = mpsc::channel(8);
    manager.action_tx = action_tx;
    let _drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(82),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        Arc::clone(&manager.thread_root_projection_service),
        false,
        true,
        Arc::clone(&manager.timeline_actor_generations),
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    // The automatic read of the live edge succeeded at $newer: the write path
    // that acknowledges the read, not a projection of it.
    let (acknowledged, ack_rx) = oneshot::channel();
    assert!(
        actor
            .send_control(TimelineActorControl::ApplyReadSuccess {
                kind: ReadActorApplyKind::FullyRead,
                event_id: newer.to_string(),
                acknowledged,
            })
            .await
    );
    assert!(
        executor::timeout(Duration::from_secs(2), ack_rx)
            .await
            .expect("the actor acknowledges the read")
            .expect("acknowledgement sender alive")
    );
    let confirmed = executor::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::NavigationUpdated { snapshot, .. }) =
                events.recv().await.unwrap()
                && snapshot.server_confirmed_read_event_id.as_deref() == Some(newer.as_str())
            {
                break snapshot;
            }
        }
    })
    .await
    .expect("the confirmed read projects into navigation");
    assert_eq!(confirmed.unread_event_count, 0);
    assert_eq!(
        confirmed.read_marker_event_id.as_deref(),
        Some(newer.as_str())
    );

    // A delayed observation of the earlier position is queued behind it.
    assert!(
        actor
            .send_control(TimelineActorControl::ReadStateProjection {
                local_viewed_event_id: None,
                server_confirmed_read_event_id: Some(older.to_string()),
                sync: TimelineReadStateSync::Synced,
            })
            .await
    );
    let mut replayed_events = manager.event_tx.subscribe();
    assert!(
        actor
            .send_control(TimelineActorControl::ReplayInitialItems {
                cause_request_id: fake_rid(83),
            })
            .await
    );
    let replayed = executor::timeout(Duration::from_secs(2), async {
        let mut initial_seen = false;
        loop {
            match replayed_events.recv().await.unwrap() {
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. }) => initial_seen = true,
                CoreEvent::Timeline(TimelineEvent::NavigationUpdated { snapshot, .. })
                    if initial_seen =>
                {
                    break snapshot;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the replay reports the state the actor kept");
    // The confirmed position and the unread it covered never regress.
    assert_eq!(
        replayed.server_confirmed_read_event_id.as_deref(),
        Some(newer.as_str()),
        "an older queued projection must not roll the confirmed boundary back"
    );
    assert_eq!(
        replayed.read_marker_event_id.as_deref(),
        Some(newer.as_str())
    );
    assert_eq!(replayed.unread_event_count, 0);
    assert_eq!(replayed.first_unread_event_id, None);
}

fn other_focused_key() -> TimelineKey {
    TimelineKey {
        account_key: AccountKey("@a:test".to_owned()),
        kind: TimelineKind::Focused {
            room_id: "!r:test".to_owned(),
            event_id: "$other:test".to_owned(),
        },
    }
}

#[tokio::test]
async fn navigation_demand_retires_only_undesired_focused_timelines() {
    // #1060: the retained desired foreground retires obsolete focused actors
    // with the full unsubscribe bookkeeping; cached room actors survive.
    let mut manager = live_tail_test_manager(HashMap::from([
        (room_key(), test_timeline_actor_handle()),
        (thread_key(), test_timeline_actor_handle()),
        (focused_key(), test_timeline_actor_handle()),
        (other_focused_key(), test_timeline_actor_handle()),
    ]));

    manager
        .handle_navigation_projection(crate::timeline::NavigationProjectionDemand {
            room_revision: 1,
            room: None,
            focused: Some(focused_key()),
            focused_owner: None,
            gap_repair_hold: None,
            last_gap_repair_hold: None,
        })
        .await;
    assert!(manager.timelines.contains_key(&focused_key()));
    assert!(!manager.timelines.contains_key(&other_focused_key()));
    assert!(manager.timelines.contains_key(&room_key()));
    assert!(manager.timelines.contains_key(&thread_key()));

    manager
        .handle_navigation_projection(crate::timeline::NavigationProjectionDemand {
            room_revision: 1,
            room: None,
            focused: None,
            focused_owner: None,
            gap_repair_hold: None,
            last_gap_repair_hold: None,
        })
        .await;
    assert!(!manager.timelines.contains_key(&focused_key()));
    assert!(manager.timelines.contains_key(&room_key()));
    assert!(manager.timelines.contains_key(&thread_key()));
}

#[tokio::test]
async fn coalesced_focused_release_and_reopen_keeps_the_new_owner() {
    // Focused A -> None -> same Focused A coalesces to the latest value, so
    // the old release can never retire the reopened owner of the same key.
    let (ingress, receiver) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::from([(
        focused_key(),
        test_timeline_actor_handle(),
    )]));
    manager.navigation_projection_rx = Some(receiver);

    ingress.admit_focused(Some(focused_key()));
    ingress.admit_focused(None);
    ingress.admit_focused(Some(focused_key()));
    let demand = receive_navigation_projection(&mut manager.navigation_projection_rx)
        .await
        .expect("latest desired foreground");
    manager.handle_navigation_projection(demand).await;
    assert!(manager.timelines.contains_key(&focused_key()));
}

#[tokio::test]
async fn focused_only_update_does_not_replay_the_retained_room_projection() {
    let (ingress, receiver) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::new());
    manager.test_session_available = false;
    manager.navigation_projection_rx = Some(receiver);
    assert!(ingress.admit(
        NavigationProjectionIntent {
            generation: 3,
            key: room_key(),
            cause_request_id: fake_rid(1_060),
            replay_existing: true,
            cleanup: NavigationProjectionCleanup::default(),
        },
        Some(focused_key()),
    ));
    let demand = receive_navigation_projection(&mut manager.navigation_projection_rx)
        .await
        .expect("room demand");
    manager.handle_navigation_projection(demand).await;
    let applied = manager.applied_room_projection;
    assert!(applied.is_some());

    ingress.admit_focused(None);
    let demand = receive_navigation_projection(&mut manager.navigation_projection_rx)
        .await
        .expect("focused-only demand");
    assert_eq!(
        demand.room.as_ref().map(|room| room.generation),
        Some(3),
        "a focused-only update carries the retained room part forward"
    );
    manager.handle_navigation_projection(demand).await;
    assert_eq!(manager.applied_room_projection, applied);
}

#[tokio::test]
async fn same_generation_room_readmission_reprojects_the_room() {
    // Same (generation, key) re-admission happens when `active_room_id` is
    // unchanged but `timeline.room_id` differed; it must re-run the committed
    // room selection even when the earlier admission already asked for replay.
    let (ingress, receiver) = NavigationProjectionIngress::channel();
    let mut manager = live_tail_test_manager(HashMap::new());
    manager.test_session_available = false;
    manager.navigation_projection_rx = Some(receiver);
    let intent = || NavigationProjectionIntent {
        generation: 4,
        key: room_key(),
        cause_request_id: fake_rid(1_061),
        replay_existing: true,
        cleanup: NavigationProjectionCleanup::default(),
    };
    for expected in [1, 2] {
        assert!(ingress.admit(intent(), None));
        let demand = receive_navigation_projection(&mut manager.navigation_projection_rx)
            .await
            .expect("room demand");
        manager.handle_navigation_projection(demand).await;
        assert_eq!(manager.applied_room_projection, Some(expected));
    }
    // A stale room admission is not a re-admission.
    assert!(ingress.admit(
        NavigationProjectionIntent {
            generation: 3,
            ..intent()
        },
        None,
    ));
    let demand = receive_navigation_projection(&mut manager.navigation_projection_rx)
        .await
        .expect("stale demand wake");
    manager.handle_navigation_projection(demand).await;
    assert_eq!(manager.applied_room_projection, Some(2));
}

/// #1239: a pagination whose SDK await never returns must settle as a retryable
/// timeout instead of leaving the pane in `Paginating`.
#[tokio::test(start_paused = true)]
async fn bounded_pagination_times_out_to_a_retryable_failure() {
    assert_eq!(
        PaginationAttempt::Failed(TimelineFailureKind::Timeout).trace_token(),
        "timeout"
    );

    let timed_out = bounded_paginate_with(
        Duration::from_secs(30),
        std::future::pending::<Result<bool, matrix_sdk_ui::timeline::Error>>(),
    )
    .await;
    assert!(matches!(
        timed_out,
        PaginationAttempt::Failed(TimelineFailureKind::Timeout)
    ));
    assert_eq!(
        timed_out.into_state(),
        PaginationState::Failed {
            kind: TimelineFailureKind::Timeout
        },
        "the timeout must surface through the normal retryable pagination state"
    );

    assert!(matches!(
        bounded_paginate_with(Duration::from_secs(30), async {
            Ok::<bool, matrix_sdk_ui::timeline::Error>(true)
        })
        .await,
        PaginationAttempt::ReachedEnd
    ));
    assert!(matches!(
        bounded_paginate_with(Duration::from_secs(30), async {
            Ok::<bool, matrix_sdk_ui::timeline::Error>(false)
        })
        .await,
        PaginationAttempt::Idle
    ));
}

/// #2278: exhausting the SDK's event-focused cache is not the end of the
/// anchored view; the end is only claimed once the final page's newest row is
/// in the projection. Unconfirmed, the page stays retryable so the batch that
/// projects that row can still arrive.
#[test]
fn focused_forward_end_requires_the_projected_final_row() {
    // The regression: an unconfirmed forward end used to report `EndReached`,
    // which ended the view one row short of live with no diff to carry it.
    assert_eq!(
        settled_pagination_state(
            PaginationState::EndReached,
            PaginationDirection::Forward,
            true,
            false,
        ),
        PaginationState::Idle,
    );
    // Confirmed by the projection: the end is the end.
    assert_eq!(
        settled_pagination_state(
            PaginationState::EndReached,
            PaginationDirection::Forward,
            true,
            true,
        ),
        PaginationState::EndReached,
    );
    // The live key has no event-focused cache, so its forward end needs no row.
    assert_eq!(
        settled_pagination_state(
            PaginationState::EndReached,
            PaginationDirection::Forward,
            false,
            false,
        ),
        PaginationState::EndReached,
    );
    // Backward pages prove themselves by the row they add, not by the end.
    assert_eq!(
        settled_pagination_state(
            PaginationState::EndReached,
            PaginationDirection::Backward,
            true,
            false,
        ),
        PaginationState::EndReached,
    );
    // Everything else keeps its own state.
    for state in [
        PaginationState::Idle,
        PaginationState::Paginating,
        PaginationState::Failed {
            kind: TimelineFailureKind::Timeout,
        },
    ] {
        assert_eq!(
            settled_pagination_state(state, PaginationDirection::Forward, true, false),
            state,
        );
    }
}

/// #2614 manager wiring: only a committed, user-initiated selection of an
/// installed timeline admits a room to the history budget; an internal
/// (startup restore, account switch, recovery) selection never does. Closing
/// the displayed room moves it to the inactive set, leaving a room forgets it
/// and the manager's teardown forgets the account.
#[tokio::test]
async fn room_history_budget_admits_only_user_selections_and_follows_manager_lifecycle() {
    use crate::timeline::RoomHistoryBudget;
    use crate::timeline::room_history_budget::AccountRoomHistory;

    let account = AccountKey("@history-wiring:test".to_owned());
    let room_a = TimelineKey::room(account.clone(), "!history-a:test");
    let room_b = TimelineKey::room(account.clone(), "!history-b:test");
    let room_c = TimelineKey::room(account.clone(), "!history-c:test");
    let mut manager = live_tail_test_manager(HashMap::from([
        (room_a.clone(), test_timeline_actor_handle()),
        (room_b.clone(), test_timeline_actor_handle()),
        (room_c.clone(), test_timeline_actor_handle()),
    ]));
    let budget = RoomHistoryBudget::new(20);
    manager.room_history = AccountRoomHistory::new(budget.clone());
    manager
        .room_history
        .bind_account_for_testing(account.clone());

    let internal = super::super::manager::internal_timeline_request_id();
    let mut revision = 0;
    let mut select = async |manager: &mut TimelineManagerActor,
                            key: Option<&TimelineKey>,
                            cause: koushi_protocol::ids::RequestId| {
        revision += 1;
        manager
            .handle_navigation_projection(crate::timeline::NavigationProjectionDemand {
                room_revision: revision,
                room: key.map(|key| NavigationProjectionIntent {
                    generation: revision,
                    key: key.clone(),
                    cause_request_id: cause,
                    replay_existing: false,
                    cleanup: NavigationProjectionCleanup::default(),
                }),
                focused: None,
                focused_owner: None,
                gap_repair_hold: None,
                last_gap_repair_hold: None,
            })
            .await;
    };

    // Startup restore / account switch: internal cause, never admitted.
    select(&mut manager, Some(&room_a), internal).await;
    assert_eq!(budget.diagnostics().admissions, 0);
    assert!(!budget.is_foreground(&room_a));

    // User opens A then B: B displayed, A the most recent inactive room.
    select(&mut manager, Some(&room_a), fake_rid(26_141)).await;
    select(&mut manager, Some(&room_b), fake_rid(26_142)).await;
    assert!(budget.is_foreground(&room_b));
    assert_eq!(budget.inactive_keys(), std::slice::from_ref(&room_a));

    // An internal reselection of C does not displace the user's B.
    select(&mut manager, Some(&room_c), internal).await;
    assert!(budget.is_foreground(&room_b));
    assert_eq!(budget.diagnostics().admissions, 2);

    // No room displayed: B becomes the most recent inactive room.
    select(&mut manager, None, fake_rid(26_143)).await;
    assert!(!budget.is_foreground(&room_b));
    assert_eq!(budget.inactive_keys(), [room_b.clone(), room_a.clone()]);

    // Leaving A forgets it.
    manager
        .handle_room_left(
            "!history-a:test".try_into().unwrap(),
            super::super::residency::RoomRemovalCause::DirectLeave,
        )
        .await;
    assert_eq!(budget.inactive_keys(), std::slice::from_ref(&room_b));

    // Manager teardown forgets the account.
    drop(manager);
    assert!(budget.inactive_keys().is_empty());
    assert_eq!(budget.retained_rooms(&account), BTreeSet::new());
}
