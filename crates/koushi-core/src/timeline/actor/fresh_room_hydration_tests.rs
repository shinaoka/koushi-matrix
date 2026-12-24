//! #1125: a fresh room subscription must reach a visible message that sits
//! behind more hidden state events than the initial hydration window.
//!
//! The shipped `hidden_state_acl` scenario re-subscribes the live actor, so the
//! Core-held replay keeps the message and the scenario stays green. This test
//! builds the fresh-subscription case instead: the initial window is one bounded
//! hydration pass, so a window that is entirely hidden state events would leave
//! the reader with no displayed row unless the hydration keeps taking guarded
//! passes while the projection is still empty.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{CoreEvent, TimelineEvent, TimelineItemId},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    ruma::{OwnedEventId, event_id, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::TimelineActor,
    navigation::ROOM_REPLAY_INITIAL_ITEMS_MAX,
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::{executor, link_preview::LinkPreviewContext};

const VISIBLE_EVENT_ID: &str = "$visible:example.invalid";

/// More hidden updates than the live-edge window (120 rows), so a fresh
/// subscription's window holds no displayed row at all.
const HIDDEN_UPDATE_COUNT: usize = ROOM_REPLAY_INITIAL_ITEMS_MAX + 5;

#[tokio::test]
async fn fresh_room_subscription_reaches_a_message_behind_hidden_state_events() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!fresh-hydration:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let room = server.sync_joined_room(&client, room_id).await;

    let mut sync = JoinedRoomBuilder::new(room_id).add_timeline_event(
        factory
            .text_msg("Synthetic visible message")
            .sender(alice)
            .event_id(event_id!("$visible:example.invalid"))
            .into_raw_sync(),
    );
    for index in 0..HIDDEN_UPDATE_COUNT {
        let event_id = OwnedEventId::try_from(format!("$acl-{index}:example.invalid"))
            .expect("synthetic ACL event id");
        sync = sync.add_timeline_event(
            factory
                .server_acl(
                    false,
                    vec!["*".to_owned()],
                    vec![format!("blocked-{index}.example.invalid")],
                )
                .sender(alice)
                .state_key("")
                .event_id(&event_id)
                .into_raw_sync(),
        );
    }
    server.sync_room(&client, sync).await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("fresh room timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(alice.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    let _action_drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(256).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let _actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline,
        session,
        fake_rid(1),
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
        actor_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let initial = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::InitialItems {
                key: event_key,
                items,
                ..
            }) = events
                .recv()
                .await
                .expect("fresh subscription event stream")
                && event_key == key
            {
                return items;
            }
        }
    })
    .await
    .expect("fresh subscription must publish its initial items");

    let hidden = initial.iter().filter(|item| item.is_hidden).count();
    let visible = initial.iter().any(|item| {
        matches!(&item.id, TimelineItemId::Event { event_id } if event_id == VISIBLE_EVENT_ID)
            && !item.is_hidden
    });
    assert!(
        visible,
        "#1125: the fresh subscription must reach the visible message \
         (items={}, hidden={hidden}, window={ROOM_REPLAY_INITIAL_ITEMS_MAX})",
        initial.len()
    );
}

/// #2323: the selected empty main room must publish its first displayable
/// event while another room's offscreen gap repair still holds the shared
/// history slot.
///
/// Ordering is driven only by barriers: room A's repair is paused right after
/// scheduler admission (it owns the permit and has not called the SDK), then
/// room B is selected through the production selection path. B's initial
/// window is all hidden state events, so B must take its bounded hydration
/// pass to reach the visible message. Only after B has published is A
/// released, and A's repair must then settle and free every permit.
#[tokio::test]
async fn selected_empty_room_publishes_while_offscreen_repair_is_held() {
    use koushi_state::AppAction;
    use matrix_sdk::{
        linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
        test_utils::mocks::RoomMessagesResponseTemplate,
    };
    use matrix_sdk_base::event_cache::Gap;
    use tokio::sync::oneshot;

    use super::super::{actor::TimelineActorMessage, gap_repair::TestGapRepairAdmissionPause};
    use crate::account_work::AccountWorkKind;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");

    // Room A: a persisted gap between two visible messages, repaired offscreen.
    let room_a = room_id!("!repair-a:example.invalid");
    let older_a = event_id!("$a-older:example.invalid");
    let newer_a = event_id!("$a-newer:example.invalid");
    let missing_a = event_id!("$a-missing:example.invalid");
    let factory_a = EventFactory::new().room(room_a).sender(alice);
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
                LinkedChunkId::Room(room_a),
                vec![
                    Update::NewItemsChunk {
                        previous: None,
                        new: ChunkIdentifier::new(0),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(0), 0),
                        items: vec![factory_a.text_msg("older").event_id(older_a).into_event()],
                    },
                    Update::NewGapChunk {
                        previous: Some(ChunkIdentifier::new(0)),
                        new: ChunkIdentifier::new(1),
                        next: None,
                        gap: Gap {
                            token: "repair-a-gap-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(1)),
                        new: ChunkIdentifier::new(2),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(2), 0),
                        items: vec![factory_a.text_msg("newer").event_id(newer_a).into_event()],
                    },
                ],
            )
            .await
            .expect("seed room A gap");
    }
    server.sync_joined_room(&client, room_a).await;
    server
        .mock_room_messages()
        .match_from("repair-a-gap-token")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_a.text_msg("missing").event_id(missing_a),
            factory_a.text_msg("older").event_id(older_a),
        ]))
        .named("room-a-offscreen-repair")
        .mount()
        .await;

    // Room B: joined with an empty synced timeline (the issue's zero-item
    // subscription). Its one displayable message is history the first
    // backward request returns, so B's first row needs initial hydration.
    let room_b = room_id!("!selected-b:example.invalid");
    let factory_b = EventFactory::new().room(room_b);
    server.sync_joined_room(&client, room_b).await;
    server
        .mock_room_messages()
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_b
                .text_msg("Synthetic visible message")
                .sender(alice)
                .event_id(event_id!("$visible:example.invalid")),
        ]))
        .expect(1)
        .named("room-b-initial-history")
        .mount()
        .await;

    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let account = AccountKey(alice.to_string());
    let key_a = TimelineKey::room(account.clone(), room_a.to_string());
    let key_b = TimelineKey::room(account, room_b.to_string());
    let (action_tx, mut action_rx) = mpsc::channel(256);
    let (event_tx, mut events) = broadcast::channel(1024);
    let (manager_tx, _manager_rx) = mpsc::channel(16);
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    manager.msg_tx = manager_tx;
    manager.test_session_available = false;
    let scheduler = manager.account_work.clone();

    // Room A is a resident offscreen subscription, not the selection.
    manager
        .handle_subscribe(
            fake_rid(23_230),
            key_a.clone(),
            false,
            true,
            koushi_protocol::command::InitialBackfillPolicy::Disabled,
        )
        .await;
    let handle_a_tx = manager
        .timelines
        .get(&key_a)
        .expect("room A actor")
        .tx
        .clone();

    // Barrier 1: arm A's admission pause, start its repair, wait until it owns
    // the scheduler permit.
    let (admitted_tx, admitted_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (armed_tx, armed_rx) = oneshot::channel();
    handle_a_tx
        .send(TimelineActorMessage::TestArmGapRepairAdmissionPause {
            pause: TestGapRepairAdmissionPause {
                admitted: admitted_tx,
                release: release_rx,
            },
            acknowledged: armed_tx,
        })
        .await
        .expect("room A actor mailbox");
    armed_rx.await.expect("admission pause armed");
    // A was the reader's previous room: it has foreground gap demand, so the
    // automatic inspection repairs its unprojected gap as offscreen work.
    // Selecting B below ends that demand through the production path, but the
    // already-admitted batch keeps its permit until it settles.
    // This harness has no room-list service, so A's startup live-edge
    // inspection waits for a subscription checkpoint that never comes; ending
    // demand clears that pending trigger exactly as a room switch does.
    handle_a_tx
        .send(TimelineActorMessage::EndGapRepairDemand)
        .await
        .expect("room A actor mailbox");
    handle_a_tx
        .send(TimelineActorMessage::BeginGapRepairDemand)
        .await
        .expect("room A actor mailbox");
    handle_a_tx
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: super::super::gap_repair::TimelineGapRepairTrigger::Automatic,
        })
        .await
        .expect("room A actor mailbox");
    let admitted_kind = tokio::time::timeout(Duration::from_secs(10), admitted_rx)
        .await
        .expect("room A repair must reach scheduler admission")
        .expect("admission pause sender");
    assert_eq!(admitted_kind, AccountWorkKind::OffscreenGapRepair);
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        vec![AccountWorkKind::OffscreenGapRepair],
        "room A's offscreen repair holds the shared slot"
    );
    while events.try_recv().is_ok() {}

    // Barrier 2: select B through Core while A is still held.
    let selection = tokio::time::timeout(
        Duration::from_secs(10),
        manager.handle_committed_room_selection(fake_rid(23_231), key_b.clone(), false, true),
    )
    .await;
    assert!(
        selection.is_ok(),
        "#2323: selecting empty room B must not wait for room A's offscreen repair \
         (active={:?})",
        scheduler.active_kinds_for_testing()
    );
    let mut published = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems {
            key: event_key,
            items,
            ..
        }) = event
            && event_key == key_b
        {
            published = Some(items);
        }
    }
    let published = published.expect("room B must publish its initial items");
    assert!(
        published.iter().any(|item| {
            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == VISIBLE_EVENT_ID)
                && !item.is_hidden
        }),
        "#2323: room B must publish its displayable event while A is blocked \
         (items={:?})",
        published
            .iter()
            .map(|item| (format!("{:?}", item.id), item.is_hidden))
            .collect::<Vec<_>>()
    );
    assert!(
        published.iter().all(|item| match &item.id {
            TimelineItemId::Event { event_id } => !event_id.starts_with("$a-"),
            _ => true,
        }),
        "room B's published rows are its own"
    );
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        vec![AccountWorkKind::OffscreenGapRepair],
        "room A is still blocked when B publishes"
    );

    // Barrier 3: release A; its repair settles and every permit is free.
    release_tx.send(()).expect("room A repair still paused");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let actions = action_rx.recv().await.expect("action stream");
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::TimelineGapRepairProgressed { room_id, .. }
                        | AppAction::TimelineGapRepairFailed { room_id, .. }
                        if room_id == room_a.as_str()
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("room A repair must settle after release");
    assert!(
        scheduler.active_kinds_for_testing().is_empty(),
        "every permit is released after A settles"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
}

struct HeldOffscreenRepair {
    room_a: matrix_sdk::ruma::OwnedRoomId,
    release_tx: tokio::sync::oneshot::Sender<()>,
}

async fn setup_held_room_a_offscreen_repair(
    server: &MatrixMockServer,
    client: &matrix_sdk::Client,
    alice: &matrix_sdk::ruma::UserId,
    room_a: &matrix_sdk::ruma::RoomId,
    manager: &mut super::super::manager::TimelineManagerActor,
) -> HeldOffscreenRepair {
    use matrix_sdk::{
        linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
        test_utils::mocks::RoomMessagesResponseTemplate,
    };
    use matrix_sdk_base::event_cache::Gap;
    use tokio::sync::oneshot;

    use super::super::{actor::TimelineActorMessage, gap_repair::TestGapRepairAdmissionPause};
    use crate::account_work::AccountWorkKind;

    let older_a = event_id!("$a-older:example.invalid");
    let newer_a = event_id!("$a-newer:example.invalid");
    let missing_a = event_id!("$a-missing:example.invalid");
    let factory_a = EventFactory::new().room(room_a).sender(alice);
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
                LinkedChunkId::Room(room_a),
                vec![
                    Update::NewItemsChunk {
                        previous: None,
                        new: ChunkIdentifier::new(0),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(0), 0),
                        items: vec![factory_a.text_msg("older").event_id(older_a).into_event()],
                    },
                    Update::NewGapChunk {
                        previous: Some(ChunkIdentifier::new(0)),
                        new: ChunkIdentifier::new(1),
                        next: None,
                        gap: Gap {
                            token: "repair-a-gap-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(1)),
                        new: ChunkIdentifier::new(2),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(2), 0),
                        items: vec![factory_a.text_msg("newer").event_id(newer_a).into_event()],
                    },
                ],
            )
            .await
            .expect("seed room A gap");
    }
    server.sync_joined_room(client, room_a).await;
    server
        .mock_room_messages()
        .match_from("repair-a-gap-token")
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_a.text_msg("missing").event_id(missing_a),
            factory_a.text_msg("older").event_id(older_a),
        ]))
        .named("room-a-offscreen-repair")
        .mount()
        .await;

    let key_a = TimelineKey::room(AccountKey(alice.to_string()), room_a.to_string());
    manager
        .handle_subscribe(
            fake_rid(23_230),
            key_a.clone(),
            false,
            true,
            koushi_protocol::command::InitialBackfillPolicy::Disabled,
        )
        .await;
    let handle_a_tx = manager
        .timelines
        .get(&key_a)
        .expect("room A actor")
        .tx
        .clone();

    let (admitted_tx, admitted_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (armed_tx, armed_rx) = oneshot::channel();
    handle_a_tx
        .send(TimelineActorMessage::TestArmGapRepairAdmissionPause {
            pause: TestGapRepairAdmissionPause {
                admitted: admitted_tx,
                release: release_rx,
            },
            acknowledged: armed_tx,
        })
        .await
        .expect("room A actor mailbox");
    armed_rx.await.expect("admission pause armed");
    handle_a_tx
        .send(TimelineActorMessage::EndGapRepairDemand)
        .await
        .expect("room A actor mailbox");
    handle_a_tx
        .send(TimelineActorMessage::BeginGapRepairDemand)
        .await
        .expect("room A actor mailbox");
    handle_a_tx
        .send(TimelineActorMessage::InspectTimelineGaps {
            trigger: super::super::gap_repair::TimelineGapRepairTrigger::Automatic,
        })
        .await
        .expect("room A actor mailbox");
    let admitted_kind = tokio::time::timeout(Duration::from_secs(10), admitted_rx)
        .await
        .expect("room A repair must reach scheduler admission")
        .expect("admission pause sender");
    assert_eq!(admitted_kind, AccountWorkKind::OffscreenGapRepair);
    assert_eq!(
        manager.account_work.active_kinds_for_testing(),
        vec![AccountWorkKind::OffscreenGapRepair],
        "room A's offscreen repair holds the shared slot"
    );

    HeldOffscreenRepair {
        room_a: room_a.to_owned(),
        release_tx,
    }
}

/// #2323 item 3(a): when a selected empty room's first `/messages` page carries
/// only hidden technical events, bounded hydration rounds still reach a
/// displayable row while room A's offscreen repair is held, every permit is
/// released afterward, and deferred background work resumes.
#[tokio::test]
async fn selected_room_with_hidden_only_first_page_reaches_visible_row_and_resumes_background() {
    use koushi_state::AppAction;
    use matrix_sdk::test_utils::mocks::RoomMessagesResponseTemplate;
    use tokio::sync::oneshot;

    use crate::account_work::AccountWorkKind;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_a = room_id!("!repair-a-hidden-page:example.invalid");
    let room_b = room_id!("!selected-b-hidden-page:example.invalid");
    let factory_b = EventFactory::new().room(room_b).sender(alice);

    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let account = AccountKey(alice.to_string());
    let key_b = TimelineKey::room(account, room_b.to_string());
    let (action_tx, mut action_rx) = mpsc::channel(256);
    let (event_tx, mut events) = broadcast::channel(1024);
    let (manager_tx, _manager_rx) = mpsc::channel(16);
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    manager.msg_tx = manager_tx;
    manager.test_session_available = false;
    manager.show_room_and_member_changes = false;
    let scheduler = manager.account_work.clone();

    // Barrier 1: hold room A's offscreen repair after scheduler admission.
    let held =
        setup_held_room_a_offscreen_repair(&server, &client, alice, room_a, &mut manager).await;

    // Queue a second background repair that must stay deferred until both A's
    // repair and B's bounded hydration finish.
    let (bg_entered_tx, mut bg_entered_rx) = oneshot::channel();
    let deferred_bg = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
            let _ = bg_entered_tx.send(());
        }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while scheduler.waiting_count_for_testing() < 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("deferred background repair queues behind room A");

    // Room B: empty synced timeline. Page 1 carries only hidden technical
    // events plus a pagination cursor; page 2 carries the first visible message.
    server.sync_joined_room(&client, room_b).await;
    server
        .mock_room_messages()
        .match_from("room-b-hidden-page-2")
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_b
                .text_msg("Visible message on page 2")
                .event_id(event_id!("$b-page2-visible:example.invalid")),
        ]))
        .expect(1)
        .named("room-b-page-2-visible")
        .mount()
        .await;
    server
        .mock_room_messages()
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default()
            .events(vec![
                factory_b
                    .server_acl(false, vec!["*".to_owned()], vec!["blocked.invalid".into()])
                    .state_key("")
                    .event_id(event_id!("$b-page1-acl:example.invalid"))
                    .into_raw_timeline(),
                factory_b
                    .member(alice)
                    .event_id(event_id!("$b-page1-member:example.invalid"))
                    .into_raw_timeline(),
            ])
            .end_token("room-b-hidden-page-2"))
        .expect(1)
        .named("room-b-page-1-hidden-only")
        .mount()
        .await;
    while events.try_recv().is_ok() {}

    // Barrier 2: select room B while room A is still held.
    tokio::time::timeout(
        Duration::from_secs(10),
        manager.handle_committed_room_selection(fake_rid(23_232), key_b.clone(), false, true),
    )
    .await
    .expect("#2323: room B with hidden-only page 1 must finish while A is blocked");

    let mut published = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems {
            key: event_key,
            items,
            ..
        }) = event
            && event_key == key_b
        {
            published = Some(items);
        }
    }
    let published = published.expect("room B must publish its initial items");
    assert!(
        published.iter().any(|item| {
            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == "$b-page2-visible:example.invalid")
                && !item.is_hidden
        }),
        "#2323: bounded hydration rounds must reach page 2's displayable row (items={:?})",
        published
            .iter()
            .map(|item| (format!("{:?}", item.id), item.is_hidden))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        vec![AccountWorkKind::OffscreenGapRepair],
        "room A is still blocked when B publishes"
    );
    assert!(
        bg_entered_rx.try_recv().is_err(),
        "deferred background repair stays queued while room A is held"
    );

    // Barrier 3: release room A; it settles and deferred background work resumes.
    held.release_tx
        .send(())
        .expect("room A repair still paused");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let actions = action_rx.recv().await.expect("action stream");
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::TimelineGapRepairProgressed { room_id, .. }
                        | AppAction::TimelineGapRepairFailed { room_id, .. }
                        if room_id == held.room_a.as_str()
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("room A repair must settle after release");
    tokio::time::timeout(Duration::from_secs(10), bg_entered_rx)
        .await
        .expect("deferred background progress must resume after hydration and repair settle")
        .expect("background task alive");
    deferred_bg.await.expect("background task finished");
    assert!(
        scheduler.active_kinds_for_testing().is_empty(),
        "every permit is released after A and deferred background work finish"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
}

/// #2323 item 3(b): selecting an empty room already at history start stops
/// after one round, publishes an empty snapshot while room A's repair is held,
/// releases every permit, and lets deferred background progress resume.
#[tokio::test]
async fn selected_empty_room_at_history_start_releases_permits_and_resumes_background() {
    use koushi_state::AppAction;
    use matrix_sdk::test_utils::mocks::RoomMessagesResponseTemplate;
    use tokio::sync::oneshot;

    use crate::account_work::AccountWorkKind;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_a = room_id!("!repair-a-empty-room:example.invalid");
    let room_b = room_id!("!selected-b-empty-start:example.invalid");

    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let account = AccountKey(alice.to_string());
    let key_b = TimelineKey::room(account, room_b.to_string());
    let (action_tx, mut action_rx) = mpsc::channel(256);
    let (event_tx, mut events) = broadcast::channel(1024);
    let (manager_tx, _manager_rx) = mpsc::channel(16);
    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(session);
    manager.action_tx = action_tx;
    manager.event_tx = event_tx;
    manager.msg_tx = manager_tx;
    manager.test_session_available = false;
    let scheduler = manager.account_work.clone();

    // Barrier 1: hold room A's offscreen repair after scheduler admission.
    let held =
        setup_held_room_a_offscreen_repair(&server, &client, alice, room_a, &mut manager).await;

    let (bg_entered_tx, mut bg_entered_rx) = oneshot::channel();
    let deferred_bg = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
            let _ = bg_entered_tx.send(());
        }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while scheduler.waiting_count_for_testing() < 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("deferred background repair queues behind room A");

    // Room B: empty room at history start (empty chunk, no end token ->
    // reached_start == true). `expect(1)` pins that hydration stops after one
    // round instead of exhausting all rounds.
    server.sync_joined_room(&client, room_b).await;
    server
        .mock_room_messages()
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default())
        .expect(1)
        .named("room-b-empty-history-start")
        .mount()
        .await;
    while events.try_recv().is_ok() {}

    // Barrier 2: select room B while room A is still held.
    tokio::time::timeout(
        Duration::from_secs(10),
        manager.handle_committed_room_selection(fake_rid(23_233), key_b.clone(), false, true),
    )
    .await
    .expect("#2323: empty room at history start must finish while A is blocked");

    let mut published = None;
    while let Ok(event) = events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::InitialItems {
            key: event_key,
            items,
            ..
        }) = event
            && event_key == key_b
        {
            published = Some(items);
        }
    }
    let published = published.expect("empty room B must publish its initial items");
    assert!(
        published
            .iter()
            .all(|item| item.is_hidden || matches!(item.id, TimelineItemId::Synthetic { .. })),
        "#2323: empty room at history start publishes no displayable content rows (items={:?})",
        published
            .iter()
            .map(|item| (format!("{:?}", item.id), item.is_hidden))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        scheduler.active_kinds_for_testing(),
        vec![AccountWorkKind::OffscreenGapRepair],
        "room A is still blocked when empty room B finishes"
    );
    assert!(
        bg_entered_rx.try_recv().is_err(),
        "deferred background repair stays queued while room A is held"
    );

    // Barrier 3: release room A; it settles and deferred background work resumes.
    held.release_tx
        .send(())
        .expect("room A repair still paused");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let actions = action_rx.recv().await.expect("action stream");
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::TimelineGapRepairProgressed { room_id, .. }
                        | AppAction::TimelineGapRepairFailed { room_id, .. }
                        if room_id == held.room_a.as_str()
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("room A repair must settle after release");
    tokio::time::timeout(Duration::from_secs(10), bg_entered_rx)
        .await
        .expect("deferred background progress must resume after empty room settles")
        .expect("background task alive");
    deferred_bg.await.expect("background task finished");
    assert!(
        scheduler.active_kinds_for_testing().is_empty(),
        "every permit is released after A and deferred background work finish"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
}

/// #2323 item 1 & 3(c): when the room under offscreen repair is selected and
/// that repair settles without producing any displayable row, the selected
/// actor must not issue a duplicate fetch while the repair runs, must
/// re-evaluate projected rows once the repair settles, and only then fetch its
/// initial history page; every permit is released and background work resumes.
#[tokio::test]
async fn selected_room_under_repair_fetches_only_after_empty_repair_settles_and_resumes_background()
{
    use matrix_sdk::{
        linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
        test_utils::mocks::RoomMessagesResponseTemplate,
    };
    use matrix_sdk_base::event_cache::Gap;
    use tokio::sync::oneshot;

    use super::super::{
        actor::TimelineActorMessage,
        gap_repair::{TestGapRepairAdmissionPause, TimelineGapRepairTrigger},
    };
    use crate::account_work::AccountWorkKind;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let alice = user_id!("@alice:example.invalid");
    let room_b = room_id!("!selected-under-empty-repair:example.invalid");
    let factory_b = EventFactory::new().room(room_b).sender(alice);

    // Seed an older leading gap behind hidden membership notices and an
    // interior gap that the in-flight repair will join without supplying any
    // displayable row.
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
                    Update::NewGapChunk {
                        previous: None,
                        new: ChunkIdentifier::new(0),
                        next: None,
                        gap: Gap {
                            token: "room-b-older-history-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(0)),
                        new: ChunkIdentifier::new(1),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(1), 0),
                        items: vec![
                            factory_b
                                .member(alice)
                                .event_id(event_id!("$b-older-member:example.invalid"))
                                .into_event(),
                        ],
                    },
                    Update::NewGapChunk {
                        previous: Some(ChunkIdentifier::new(1)),
                        new: ChunkIdentifier::new(2),
                        next: None,
                        gap: Gap {
                            token: "room-b-empty-repair-token".to_owned(),
                        },
                    },
                    Update::NewItemsChunk {
                        previous: Some(ChunkIdentifier::new(2)),
                        new: ChunkIdentifier::new(3),
                        next: None,
                    },
                    Update::PushItems {
                        at: Position::new(ChunkIdentifier::new(3), 0),
                        items: vec![
                            factory_b
                                .member(alice)
                                .event_id(event_id!("$b-newer-member:example.invalid"))
                                .into_event(),
                        ],
                    },
                ],
            )
            .await
            .expect("seed room B gaps");
    }
    let room = server.sync_joined_room(&client, room_b).await;
    // Automatic repair works on loaded gaps only (#2701). A scroll-back whose
    // request fails (no endpoint is mounted yet) leaves the interior gap loaded.
    {
        let (cache, _drop_handles) = client
            .event_cache()
            .expect("event cache")
            .room(room_b)
            .await
            .expect("room event cache");
        assert!(cache.pagination().run_backwards_once(1).await.is_err());
    }
    let messages_requests = || async {
        server
            .server()
            .received_requests()
            .await
            .expect("wiremock request log")
            .into_iter()
            .filter(|request| request.url.path().ends_with("/messages"))
            .count()
    };
    let requests_before_repair = messages_requests().await;
    // The in-flight repair joins boundaries with only hidden events (no
    // displayable row for the selected actor).
    server
        .mock_room_messages()
        .match_from("room-b-empty-repair-token")
        .match_limit(64)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_b
                .member(alice)
                .event_id(event_id!("$b-repaired-hidden:example.invalid")),
            factory_b
                .member(alice)
                .event_id(event_id!("$b-older-member:example.invalid")),
        ]))
        .expect(1)
        .named("room-b-empty-repair")
        .mount()
        .await;
    // Only after the repair settles with no displayable row may initial history
    // fetch from the older gap.
    server
        .mock_room_messages()
        .match_from("room-b-older-history-token")
        .match_limit(100)
        .ok(RoomMessagesResponseTemplate::default().events(vec![
            factory_b
                .text_msg("Visible message after empty repair")
                .event_id(event_id!("$b-after-empty-repair-visible:example.invalid")),
        ]))
        .expect(1)
        .named("room-b-fallback-initial-history")
        .mount()
        .await;

    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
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
    manager.show_room_and_member_changes = false;
    let scheduler = manager.account_work.clone();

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
        fake_rid(23_234),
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

    // Barrier 1: hold room B's offscreen repair right after scheduler admission.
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
        tokio::time::timeout(Duration::from_secs(10), admitted_rx)
            .await
            .expect("room B repair must reach scheduler admission")
            .expect("admission pause sender"),
        AccountWorkKind::OffscreenGapRepair
    );
    while events.try_recv().is_ok() {}

    // Barrier 2: select room B while its repair is active; it must park on the
    // repair without issuing a duplicate `/messages` fetch.
    let mut selection = Box::pin(manager.handle_committed_room_selection(
        fake_rid(23_235),
        room_key.clone(),
        false,
        true,
    ));
    tokio::select! {
        _ = &mut selection => {
            panic!("#2323: selecting room B must wait for its in-flight repair before fetching");
        }
        parked = tokio::time::timeout(Duration::from_secs(10), async {
            while scheduler.active_room_repair_waiters_for_testing(room_b.as_str()) == 0 {
                tokio::task::yield_now().await;
            }
        }) => parked.expect("selected actor parks on B's active repair"),
    }
    assert_eq!(
        messages_requests().await,
        requests_before_repair,
        "#2323: no /messages fetch may start while same-room repair is still held"
    );

    // Queue a deferred background repair; it must stay deferred across both
    // the repair wait and the fallback initial-history fetch, then resume.
    let (bg_entered_tx, mut bg_entered_rx) = oneshot::channel();
    let deferred_bg = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            let _permit = scheduler.acquire(AccountWorkKind::OffscreenGapRepair).await;
            let _ = bg_entered_tx.send(());
        }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while scheduler.waiting_count_for_testing() < 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("deferred background repair queues");
    assert!(
        bg_entered_rx.try_recv().is_err(),
        "deferred background repair stays queued while B's repair and foreground demand are active"
    );

    // Barrier 3: release the repair. It settles with no displayable row, so B
    // falls back to its initial-history fetch, publishes the visible row,
    // releases every permit, and lets deferred background work resume.
    release_tx.send(()).expect("room B repair still paused");
    tokio::time::timeout(Duration::from_secs(10), selection)
        .await
        .expect("room B selection finishes after empty repair settles and fallback fetches");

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
    let published = published.expect("room B must publish its initial items");
    assert!(
        published.iter().any(|item| {
            matches!(
                &item.id,
                TimelineItemId::Event { event_id }
                    if event_id == "$b-after-empty-repair-visible:example.invalid"
            ) && !item.is_hidden
        }),
        "#2323: room B must fetch and publish its displayable row after an empty repair \
         (items={:?})",
        published
            .iter()
            .map(|item| (format!("{:?}", item.id), item.is_hidden))
            .collect::<Vec<_>>()
    );
    tokio::time::timeout(Duration::from_secs(10), bg_entered_rx)
        .await
        .expect("deferred background progress must resume after fallback fetch finishes")
        .expect("background task alive");
    deferred_bg.await.expect("background task finished");
    repair_actor.stop().await;
    assert!(
        scheduler.active_kinds_for_testing().is_empty(),
        "every permit is released after fallback fetch and background work finish"
    );
    assert_eq!(scheduler.waiting_count_for_testing(), 0);
}
