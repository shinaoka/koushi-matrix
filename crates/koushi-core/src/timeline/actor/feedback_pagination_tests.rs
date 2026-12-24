//! #2328: a room's own feedback path must not wait on that room's offscreen
//! gap repair, nor at step boundaries of the account-wide batch lock.
//!
//! Ordering is driven only by scheduler/barrier state; no sleep decides which
//! side runs first.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    command::TimelineCommand,
    event::{CoreEvent, TimelineEvent, TimelineItemId},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, SessionInfo};
use matrix_sdk::{
    linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    ruma::{event_id, room_id, user_id},
    test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate},
};
use matrix_sdk_base::event_cache::Gap;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc, oneshot};

use super::super::{
    actor::{TimelineActor, TimelineActorMessage},
    display_projection::apply_timeline_diffs_to_display_items,
    gap_repair::{TestGapRepairAdmissionPause, TimelineGapRepairTrigger},
    manager::{TimelineManagerControl, TimelineMessage},
    relay::koushi_timeline_builder,
    test_support::{
        fake_rid, live_tail_test_manager, load_gap_without_network, test_timeline_actor_handle,
    },
};
use crate::{account_work::AccountWorkKind, executor, link_preview::LinkPreviewContext};

const REPAIRED_VISIBLE_EVENT_ID: &str = "$repaired-visible:example.invalid";
const ROOM_C_VISIBLE_EVENT_ID: &str = "$room-c-visible:example.invalid";
const LIVE_FIRST_EVENT_ID: &str = "$live-first:example.invalid";
const LIVE_SECOND_EVENT_ID: &str = "$live-second:example.invalid";

fn shown_event_count(items: &[koushi_protocol::event::TimelineItem], event_id: &str) -> usize {
    items
        .iter()
        .filter(|item| {
            !item.is_hidden
                && matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id)
        })
        .count()
}
const TEST_BOUND: Duration = Duration::from_secs(10);

fn session_for(client: matrix_sdk::Client, user_id: &str) -> Arc<MatrixClientSession> {
    Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: user_id.to_owned(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ))
}

/// #2328 item 1: room B's repair is in flight and B is selected while its
/// projected timeline is still empty. The selected actor must reuse that
/// repair: its displayable row is published from the repair's committed cache
/// write, and no second `/messages` page is requested for the initial history.
#[tokio::test]
async fn selected_room_publishes_from_in_flight_same_room_repair_without_second_fetch() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_b = room_id!("!selected-under-repair:example.invalid");
    let factory_b = EventFactory::new().room(room_b).sender(alice);

    // Persist a gap behind room-member notices. The in-flight repair's actor
    // shows membership changes, but the selected actor hides them, so its
    // projection is empty and would otherwise take the redundant
    // initial-history path. Repairing the gap supplies the selected room's
    // first displayable message.
    {
        let store = client
            .event_cache_store()
            .lock()
            .await
            .expect("cache store");
        store
            .as_clean()
            .expect("clean cache store")
            .handle_linked_chunk_updates(
                LinkedChunkId::Room(room_b),
                vec![
                    Update::NewItemsChunk {
                        previous: None,
                        new: ChunkIdentifier::new(0),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(0), 0),
                        items: vec![
                            factory_b
                                .member(alice)
                                .event_id(event_id!("$older-member:example.invalid"))
                                .into_event(),
                        ],
                    },
                    Update::NewGapChunk {
                        previous: Some(ChunkIdentifier::new(0)),
                        new: ChunkIdentifier::new(1),
                        next: None,
                        gap: Gap {
                            token: "room-b-in-flight-repair-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(1)),
                        new: ChunkIdentifier::new(2),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(2), 0),
                        items: vec![
                            factory_b
                                .member(alice)
                                .event_id(event_id!("$newer-member:example.invalid"))
                                .into_event(),
                        ],
                    },
                ],
            )
            .await
            .expect("seed room B gap");
    }
    let room = server.sync_joined_room(&client, room_b).await;
    load_gap_without_network(&client, room_b).await;
    server
        .mock_room_messages()
        .match_from("room-b-in-flight-repair-token")
        .match_limit(64)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_b
                .text_msg("repaired visible message")
                .event_id(event_id!("$repaired-visible:example.invalid")),
        ]))
        .expect(1)
        .named("room-b-in-flight-repair")
        .mount()
        .await;
    // The selected room must not spend a first-history page after reusing the
    // repair. The repair page above uses the 64-event limit, so this mock only
    // observes the 100-event initial-history path.
    server
        .mock_room_messages()
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default())
        .expect(0)
        .named("room-b-redundant-initial-history")
        .mount()
        .await;

    let session = session_for(client.clone(), alice.as_str());
    let account = AccountKey(alice.to_string());
    let room_key = TimelineKey::room(account, room_b.to_string());

    let (action_tx, mut action_rx) = mpsc::channel(256);
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let (event_tx, mut events) = broadcast::channel(1024);
    let (manager_tx, _manager_rx) = mpsc::channel(64);
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session.clone());
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    manager.msg_tx = manager_tx;
    manager.test_session_available = false;
    // The committed selection hides membership notices; the resident repair
    // actor below keeps them so it has a projection and does not hydrate.
    manager.show_room_and_member_changes = false;
    let scheduler = manager.account_work.clone();

    // A second actor for the same room owns the in-flight repair. It stays out
    // of `manager.timelines`, so selecting the room builds its own actor while
    // this repair is still running.
    let repair_timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("repair timeline"),
    );
    let repair_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&room_key)
        .await
        .generation;
    let repair_actor = TimelineActor::spawn_unclaimed(
        room_key.clone(),
        repair_timeline,
        session,
        fake_rid(23_280),
        true,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        repair_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    // Barrier 1: hold the repair after scheduler admission, before its SDK
    // call, so the permit is active and the repair has not supplied rows yet.
    let (admitted_tx, admitted_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (armed_tx, armed_rx) = oneshot::channel();
    repair_actor
        .tx
        .send(TimelineActorMessage::TestArmGapRepairAdmissionPause {
            pause: TestGapRepairAdmissionPause {
                admitted: admitted_tx,
                release: release_rx,
            },
            acknowledged: armed_tx,
        })
        .await
        .expect("repair actor mailbox");
    armed_rx.await.expect("admission pause armed");
    // This harness has no room-list service, so the actor's startup live-edge
    // inspection waits for a checkpoint that never comes. Ending demand clears
    // that pending trigger exactly as a room switch does.
    repair_actor
        .tx
        .send(TimelineActorMessage::EndGapRepairDemand)
        .await
        .expect("repair actor mailbox");
    repair_actor
        .tx
        .send(TimelineActorMessage::BeginGapRepairDemand)
        .await
        .expect("repair actor mailbox");
    repair_actor
        .tx
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: TimelineGapRepairTrigger::Automatic,
        })
        .await
        .expect("repair actor mailbox");
    assert_eq!(
        tokio::time::timeout(TEST_BOUND, admitted_rx)
            .await
            .expect("room B repair must reach scheduler admission")
            .expect("admission pause sender"),
        AccountWorkKind::OffscreenGapRepair
    );
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        vec![AccountWorkKind::OffscreenGapRepair],
        "room B's repair holds its room-tagged permit"
    );
    while events.try_recv().is_ok() {}

    // Barrier 2: select the room under repair. Its fresh actor finds the empty
    // projection, sees the active same-room repair and parks on it.
    let mut selection = Box::pin(manager.handle_committed_room_selection(
        fake_rid(23_281),
        room_key.clone(),
        false,
        true,
    ));
    tokio::select! {
        _ = &mut selection => {
            panic!(
                "#2328: selecting room B must wait for its in-flight repair instead of fetching again"
            );
        }
        _ = async {
            loop {
                if scheduler.active_room_repair_waiters_for_testing(room_b.as_str()) > 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        } => {}
    }

    // Queue a deferred background repair while B is parked on its repair; once
    // B reuses the repair and drops its foreground demand, background progress
    // must resume.
    let (bg_entered_tx, mut bg_entered_rx) = oneshot::channel();
    let deferred_bg = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
            let _ = bg_entered_tx.send(());
        }
    });
    tokio::time::timeout(TEST_BOUND, async {
        while scheduler.waiting_count_for_testing() < 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("deferred background repair queues while B is parked on its repair");
    assert!(
        bg_entered_rx.try_recv().is_err(),
        "deferred background repair must wait while B's repair and foreground demand are active"
    );

    // Barrier 3: release the repair. It commits the repaired rows to the
    // shared event cache; the selected actor then re-evaluates and publishes.
    release_tx.send(()).expect("room B repair still paused");
    tokio::time::timeout(TEST_BOUND, selection)
        .await
        .expect("selecting room B must finish once its repair settles");

    let mut published = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems {
            key: event_key,
            items,
            ..
        }) = event
            && event_key == room_key
        {
            published = Some(items);
        }
    }
    let published = published.expect("selected room B must publish its initial items");
    assert!(
        published.iter().any(|item| {
            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == REPAIRED_VISIBLE_EVENT_ID)
                && !item.is_hidden
        }),
        "#2328: room B's displayable event must come from its in-flight repair \
         (items={:?})",
        published
            .iter()
            .map(|item| (format!("{:?}", item.id), item.is_hidden))
            .collect::<Vec<_>>()
    );
    tokio::time::timeout(TEST_BOUND, bg_entered_rx)
        .await
        .expect("deferred background progress must resume once repair reuse settles")
        .expect("background task alive");
    deferred_bg.await.expect("background task finished");
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        Vec::<AccountWorkKind>::new(),
        "the repair permit is released after settlement"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);

    // Reusing the repair re-subscribes the selected actor's SDK timeline. That
    // subscription must replace the startup one, not run beside it: exactly
    // one diff relay is live. Stop the repair actor (the only other publisher
    // for this key), take a fresh snapshot, then sync two live events and fold
    // every `ItemsUpdated` batch onto it. A second live relay would apply each
    // batch twice and show the first live row twice.
    repair_actor.stop().await;
    while events.try_recv().is_ok() {}
    manager
        .timelines
        .get(&room_key)
        .expect("selected room B actor is installed")
        .send(TimelineActorMessage::ReplayInitialItems {
            cause_request_id: None,
        })
        .await
        .then_some(())
        .expect("selected actor mailbox");
    let mut shown = tokio::time::timeout(TEST_BOUND, async {
        loop {
            if let Ok(CoreEvent::Timeline(TimelineEvent::InitialItems {
                key: event_key,
                items,
                ..
            })) = events.recv().await
                && event_key == room_key
            {
                break items;
            }
        }
    })
    .await
    .expect("the selected actor replays its snapshot");
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_b)
                .add_timeline_event(
                    factory_b
                        .text_msg("first live message")
                        .event_id(event_id!("$live-first:example.invalid"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    factory_b
                        .text_msg("second live message")
                        .event_id(event_id!("$live-second:example.invalid"))
                        .into_raw_sync(),
                ),
        )
        .await;
    tokio::time::timeout(TEST_BOUND, async {
        while shown_event_count(&shown, LIVE_SECOND_EVENT_ID) == 0 {
            match events.recv().await {
                Ok(CoreEvent::Timeline(TimelineEvent::ItemsUpdated {
                    key: event_key,
                    diffs,
                    ..
                })) if event_key == room_key => {
                    apply_timeline_diffs_to_display_items(&mut shown, &diffs);
                }
                Ok(_) => {}
                Err(error) => panic!("timeline event stream: {error:?}"),
            }
        }
    })
    .await
    .expect("the selected actor's relay publishes the live events");
    assert_eq!(
        (
            shown_event_count(&shown, LIVE_FIRST_EVENT_ID),
            shown_event_count(&shown, LIVE_SECOND_EVENT_ID),
            shown_event_count(&shown, REPAIRED_VISIBLE_EVENT_ID),
        ),
        (1, 1, 1),
        "#2328: exactly one diff relay is live after the repair reuse"
    );
}

/// #2328 item 2: a load queued for room B must be withdrawn when the same
/// account selects another room, instead of holding the account-wide batch
/// step until B's turn. Withdrawing it must also free the queue so the next
/// selection can use the slot.
#[tokio::test]
async fn deselected_room_withdraws_queued_initial_load_and_releases_the_account_lock() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_b = room_id!("!queued-b:example.invalid");
    let room_c = room_id!("!selected-c:example.invalid");
    let factory_c = EventFactory::new().room(room_c).sender(alice);

    server.sync_joined_room(&client, room_b).await;
    let room_c_handle = server.sync_joined_room(&client, room_c).await;
    // B's queue entry is withdrawn before it may call `/messages`. The SDK's
    // `/messages` mock cannot be scoped to one room, so B's guard matches B's
    // path directly; mounted first, it cannot absorb C's request below.
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path_regex(
            r"^/_matrix/client/v3/rooms/[^/]*queued-b[^/]*/messages$",
        ))
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "chunk": [], "start": "room-b-start" })),
        )
        .expect(0)
        .named("room-b-withdrawn-initial-history")
        .mount(server.server())
        .await;
    server
        .mock_room_messages()
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_c
                .text_msg("room c visible message")
                .event_id(event_id!("$room-c-visible:example.invalid")),
        ]))
        .expect(1)
        .named("room-c-initial-history")
        .mount()
        .await;

    let session = session_for(client, alice.as_str());
    let account = AccountKey(alice.to_string());
    let key_b = TimelineKey::room(account.clone(), room_b.to_string());
    let key_c = TimelineKey::room(account, room_c.to_string());

    let (action_tx, mut action_rx) = mpsc::channel(256);
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let (event_tx, mut events) = broadcast::channel(1024);
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    manager.test_session_available = false;
    let scheduler = manager.account_work.clone();
    // Keep the manager's own `msg_tx`/`msg_rx` pair: the switch to C below
    // must reach the manager through its production mailbox.
    let control_tx = manager.msg_tx.clone();

    // Barrier 1: another load occupies the account-wide foreground step, so
    // room B's initial history queues instead of touching its SDK lock.
    let holder = scheduler.acquire(AccountWorkKind::InitialRoomHistory).await;

    // Barrier 2: B is selected; its actor is built but its load is queued.
    let mut selection = Box::pin(manager.handle_committed_room_selection(
        fake_rid(23_282),
        key_b.clone(),
        false,
        true,
    ));
    let deselect = async {
        loop {
            if scheduler.waiting_count_for_testing() == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        // Same account, another room: production subscription ingress.
        control_tx
            .send(TimelineMessage::Command(
                TimelineCommand::EnsureSubscribed {
                    request_id: fake_rid(23_283),
                    key: key_c.clone(),
                    replay_existing: false,
                },
            ))
            .await
            .expect("manager mailbox");
    };
    tokio::select! {
        _ = &mut selection => {
            panic!("#2328: room B's queued load must keep the selection pending");
        }
        _ = deselect => {}
    }
    tokio::time::timeout(TEST_BOUND, selection)
        .await
        .expect("selecting another room must withdraw B's queued load instead of waiting for it");

    // The queued load is gone (not merely starved), and the account-wide step
    // holds only the deliberate holder.
    assert_eq!(
        scheduler.waiting_count_for_testing(),
        0,
        "deselecting room B must withdraw its queued load"
    );
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        vec![AccountWorkKind::InitialRoomHistory],
        "only the deliberate account-wide holder is active"
    );
    assert!(
        !manager.timelines.contains_key(&key_b),
        "the superseded room actor is not installed"
    );

    // Barrier 3: release the account-wide step and select C. C's load is
    // admitted straight away and publishes its own first row.
    drop(holder);
    tokio::time::timeout(
        TEST_BOUND,
        manager.handle_committed_room_selection(fake_rid(23_284), key_c.clone(), false, true),
    )
    .await
    .expect("the next selection must not inherit room B's queued step");
    let _ = room_c_handle;

    let mut published = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems {
            key: event_key,
            items,
            ..
        }) = event
            && event_key == key_c
        {
            published = Some(items);
        }
    }
    let published = published.expect("selected room C must publish its initial items");
    assert!(
        published.iter().any(|item| {
            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == ROOM_C_VISIBLE_EVENT_ID)
                && !item.is_hidden
        }),
        "#2328: the room selected after B must publish its own first row"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
    assert!(scheduler.active_kinds_for_testing().is_empty());
}

/// #2328 review: while a committed room spawn is awaited, every control item
/// the manager reads is kept, in arrival order, for the manager loop. Two
/// control items arriving during one spawn must both be kept: the second must
/// neither overwrite the first nor stall behind it.
#[tokio::test]
async fn control_items_read_during_a_cancelled_room_spawn_are_all_kept_in_order() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_b = room_id!("!queued-b-control:example.invalid");
    let room_c = room_id!("!selected-c-control:example.invalid");
    server.sync_joined_room(&client, room_b).await;
    server.sync_joined_room(&client, room_c).await;
    // B's load is withdrawn before it may call `/messages`.
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default())
        .expect(0)
        .named("no-initial-history-while-queued")
        .mount()
        .await;

    let session = session_for(client, alice.as_str());
    let account = AccountKey(alice.to_string());
    let key_b = TimelineKey::room(account.clone(), room_b.to_string());
    let key_c = TimelineKey::room(account, room_c.to_string());

    let (action_tx, mut action_rx) = mpsc::channel(256);
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.action_tx = action_tx;
    manager.test_session_available = false;
    // Production capacity: one control item in flight at a time.
    let (control_tx, control_rx) = mpsc::channel(1);
    manager.control_rx = Some(control_rx);
    let scheduler = manager.account_work.clone();
    let mailbox_tx = manager.msg_tx.clone();

    // Barrier 1: hold the account-wide foreground step so B's load queues.
    let holder = scheduler.acquire(AccountWorkKind::InitialRoomHistory).await;
    let mut selection = Box::pin(manager.handle_committed_room_selection(
        fake_rid(23_285),
        key_b.clone(),
        false,
        true,
    ));
    let (display_ack_tx, _display_ack_rx) = oneshot::channel();
    let (diagnostics_tx, _diagnostics_rx) = oneshot::channel();
    let ingress = async {
        loop {
            if scheduler.waiting_count_for_testing() == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        // Barrier 2: two control items while B's spawn is still awaited. With
        // capacity 1 the second send completes only after the spawn wait read
        // the first one.
        control_tx
            .send(TimelineManagerControl::DisplayPolicyChanged {
                hide_redacted: true,
                show_room_and_member_changes: false,
                acknowledged: display_ack_tx,
            })
            .await
            .expect("manager control channel");
        tokio::time::timeout(
            TEST_BOUND,
            control_tx.send(TimelineManagerControl::ResidencyDiagnostics {
                response: diagnostics_tx,
            }),
        )
        .await
        .expect("#2328: a second control item must not stall behind a deferred one")
        .expect("manager control channel");
        // The same account switches to C, which supersedes B's spawn.
        mailbox_tx
            .send(TimelineMessage::Command(
                TimelineCommand::EnsureSubscribed {
                    request_id: fake_rid(23_286),
                    key: key_c.clone(),
                    replay_existing: false,
                },
            ))
            .await
            .expect("manager mailbox");
    };
    tokio::select! {
        _ = &mut selection => {
            panic!("#2328: room B's queued load must keep the selection pending");
        }
        _ = ingress => {}
    }
    tokio::time::timeout(TEST_BOUND, selection)
        .await
        .expect("selecting another room must withdraw B's queued load");

    let deferred_control = manager
        .deferred_ingress
        .control
        .iter()
        .map(|control| match control {
            TimelineManagerControl::DisplayPolicyChanged { .. } => "display_policy",
            TimelineManagerControl::ResidencyDiagnostics { .. } => "residency_diagnostics",
            TimelineManagerControl::ReadStatePolicyChanged { .. } => "read_state_policy",
            TimelineManagerControl::Shutdown { .. } => "shutdown",
        })
        .collect::<Vec<_>>();
    assert_eq!(
        deferred_control,
        vec!["display_policy", "residency_diagnostics"],
        "#2328: both control items are kept for the manager loop, in arrival order"
    );
    assert_eq!(
        manager.deferred_ingress.messages.len(),
        1,
        "the superseding EnsureSubscribed(C) is kept for replay"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
    drop(holder);
}

/// #2328 review: room B is selected while B's offscreen repair holds its
/// room-tagged permit, so the selected actor parks on that repair. The repair
/// settles and B is selected again (its claim is bumped) before the first
/// selection runs. The superseded selection must install no actor, start no
/// subscription and spend no `/messages` page, and must leave the newer claim
/// in place.
#[tokio::test]
async fn reselection_while_parked_on_same_room_repair_installs_no_superseded_actor() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_b = room_id!("!reselected-under-repair:example.invalid");
    server.sync_joined_room(&client, room_b).await;
    // The superseded selection must not take its empty-room hydration path.
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default())
        .expect(0)
        .named("no-initial-history-for-a-superseded-selection")
        .mount()
        .await;

    let session = session_for(client, alice.as_str());
    let account = AccountKey(alice.to_string());
    let key_b = TimelineKey::room(account, room_b.to_string());

    let (action_tx, mut action_rx) = mpsc::channel(256);
    let (event_tx, mut events) = broadcast::channel(1024);
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    manager.test_session_available = false;
    let scheduler = manager.account_work.clone();

    // Barrier 1: B's offscreen repair is in flight and holds its room-tagged
    // permit, as `TimelineActor::run_gap_repair` acquires it.
    let repair = scheduler
        .for_room_repair(room_b.as_str())
        .acquire(AccountWorkKind::OffscreenGapRepair)
        .await;

    // Barrier 2: B is selected; its empty actor parks on the repair.
    let mut selection = Box::pin(manager.handle_committed_room_selection(
        fake_rid(23_287),
        key_b.clone(),
        false,
        true,
    ));
    tokio::select! {
        _ = &mut selection => {
            panic!("#2328: selecting room B must park on its in-flight repair");
        }
        parked = tokio::time::timeout(TEST_BOUND, async {
            while scheduler.active_room_repair_waiters_for_testing(room_b.as_str()) == 0 {
                tokio::task::yield_now().await;
            }
        }) => parked.expect("the selected actor parks on B's repair"),
    }
    while events.try_recv().is_ok() {}
    while action_rx.try_recv().is_ok() {}

    // Barrier 3: the repair settles, then B is selected again, both before the
    // parked selection is polled again.
    drop(repair);
    let reselection = scheduler.set_selected_room(Some(room_b.as_str()));
    tokio::time::timeout(TEST_BOUND, selection)
        .await
        .expect("the superseded selection must return");

    assert!(
        !manager.timelines.contains_key(&key_b),
        "#2328: the superseded selection must not install its actor"
    );
    assert!(manager.timelines.is_empty());
    assert!(
        !manager.room_is_leased(room_b.as_str()),
        "#2328: the superseded selection must release its actor lease on B"
    );
    let mut published_initial_items = 0;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems { key, .. }) = event
            && key == key_b
        {
            published_initial_items += 1;
        }
    }
    assert_eq!(
        published_initial_items, 0,
        "#2328: the superseded selection must not publish a subscription snapshot"
    );
    let mut subscribed = 0;
    while let Ok(actions) = action_rx.try_recv() {
        subscribed += actions
            .iter()
            .filter(|action| {
                matches!(action, AppAction::TimelineSubscribed { room_id } if room_id == room_b.as_str())
            })
            .count();
    }
    assert_eq!(
        subscribed, 0,
        "#2328: the superseded selection must not confirm a subscription"
    );
    assert!(
        scheduler
            .for_selected_room_claim(room_b.as_str(), reselection)
            .is_selected_room_claim_current(),
        "the superseded selection must not clear the newer claim on B"
    );
    assert_eq!(
        scheduler.active_room_repair_waiters_for_testing(room_b.as_str()),
        0
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
    assert!(scheduler.active_kinds_for_testing().is_empty());
}

/// #2328 review at f3c44898: every stale exit is fenced by
/// `(room_id, selection_generation)`. Room B is selected while B's offscreen
/// repair holds its room-tagged permit, so the first selection parks; B is
/// then selected again. The first selection installs no actor, and the
/// unsubscribe of that superseded instance, and of an older installed actor of
/// B, must not clear the newer claim. Only unsubscribing the actor that owns
/// the current claim clears it.
#[tokio::test]
async fn unsubscribing_a_superseded_selection_of_the_same_room_keeps_the_newer_claim() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_b = room_id!("!unsubscribed-under-reselection:example.invalid");
    server.sync_joined_room(&client, room_b).await;
    server
        .mock_room_messages()
        .ok(RoomMessagesResponseTemplate::default())
        .expect(0)
        .named("no-initial-history-for-a-superseded-selection")
        .mount()
        .await;

    let session = session_for(client, alice.as_str());
    let key_b = TimelineKey::room(AccountKey(alice.to_string()), room_b.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.test_session_available = false;
    let scheduler = manager.account_work.clone();
    let claim_is_current = |generation| {
        scheduler
            .for_selected_room_claim(room_b.as_str(), generation)
            .is_selected_room_claim_current()
    };

    // Barrier 1: B's offscreen repair holds its room-tagged permit.
    let repair = scheduler
        .for_room_repair(room_b.as_str())
        .acquire(AccountWorkKind::OffscreenGapRepair)
        .await;

    // Barrier 2: the first selection of B parks on the repair.
    let mut selection = Box::pin(manager.handle_committed_room_selection(
        fake_rid(23_288),
        key_b.clone(),
        false,
        true,
    ));
    tokio::select! {
        _ = &mut selection => {
            panic!("#2328: selecting room B must park on its in-flight repair");
        }
        parked = tokio::time::timeout(TEST_BOUND, async {
            while scheduler.active_room_repair_waiters_for_testing(room_b.as_str()) == 0 {
                tokio::task::yield_now().await;
            }
        }) => parked.expect("the selected actor parks on B's repair"),
    }

    // Barrier 3: the repair settles and B is selected again before the parked
    // selection is polled again.
    drop(repair);
    let reselection = scheduler.set_selected_room(Some(room_b.as_str()));
    tokio::time::timeout(TEST_BOUND, selection)
        .await
        .expect("the superseded selection must return");
    assert!(
        manager.timelines.is_empty(),
        "#2328: the superseded selection must not install its actor"
    );
    assert!(claim_is_current(reselection));

    // Stale exit 1: the superseded instance of B is unsubscribed (it has no
    // installed actor).
    manager.unsubscribe_timeline(&key_b).await;
    assert!(
        claim_is_current(reselection),
        "#2328: unsubscribing a superseded selection of B must not clear the newer claim"
    );

    // Stale exit 2: an older installed actor of B, owning an older claim, is
    // unsubscribed after the newer selection took the claim.
    let older = scheduler.set_selected_room(Some(room_b.as_str()));
    manager
        .timelines
        .insert(key_b.clone(), test_timeline_actor_handle());
    manager
        .installed_room_selection_claims
        .insert(key_b.clone(), older);
    let newer = scheduler.set_selected_room(Some(room_b.as_str()));
    manager.unsubscribe_timeline(&key_b).await;
    assert!(
        claim_is_current(newer),
        "#2328: unsubscribing an older actor of B must not clear the newer claim"
    );

    // The actor that owns the current claim clears it when unsubscribed.
    manager
        .timelines
        .insert(key_b.clone(), test_timeline_actor_handle());
    manager
        .installed_room_selection_claims
        .insert(key_b.clone(), newer);
    manager.unsubscribe_timeline(&key_b).await;
    assert!(
        !claim_is_current(newer),
        "unsubscribing the actor that owns the current claim clears it"
    );
    assert!(manager.installed_room_selection_claims.is_empty());
    assert_eq!(
        scheduler.active_room_repair_waiters_for_testing(room_b.as_str()),
        0
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
}
