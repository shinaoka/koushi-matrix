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
        manager.thread_root_order,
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
