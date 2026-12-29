//! #1634/#1636: the thread chip dot when the first thread-cache read races the
//! thread receipt.
//!
//! The SDK learns a thread's receipts after the room summary already shows the
//! reply, so the actor's first read can store `unread = 0`; the summary signature
//! then blocks any re-read and the dot never appears. These tests drive the real
//! actor over a live Room timeline whose thread root has a reply from another
//! user and observe the `ThreadUnreadObserved` actions it emits.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{CoreEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId},
    ids::{AccountKey, TimelineKey, TimelineKind},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, SessionInfo};
use matrix_sdk::{
    ruma::{event_id, room_id, user_id},
    test_utils::mocks::{MatrixMockServer, RoomRelationsResponseTemplate},
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::{TimelineActor, TimelineActorMessage},
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::link_preview::LinkPreviewContext;

#[tokio::test]
async fn a_thread_receipt_learned_after_the_first_read_still_raises_the_chip_dot() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-1634:example.invalid");
    let me = user_id!("@me:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let root = event_id!("$root:example.invalid");
    let reply = event_id!("$reply:example.invalid");
    let f = EventFactory::new().room(room_id);
    let room = server.sync_joined_room(&client, room_id).await;
    let reply_event = || {
        f.text_msg("reply")
            .sender(bob)
            .event_id(reply)
            .in_thread(root, root)
    };
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                f.text_msg("root")
                    .sender(bob)
                    .event_id(root)
                    .with_bundled_thread_summary(reply_event().into_raw(), 1, false)
                    .into_raw_sync(),
            ),
        )
        .await;
    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .expect("live timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: me.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey {
        account_key: AccountKey(me.to_string()),
        kind: TimelineKind::Room {
            room_id: room_id.to_string(),
        },
    };
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(1024).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        timeline.clone(),
        session.clone(),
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
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) =
                events.recv().await.expect("actor event stream")
                && items.iter().any(|item| {
                    matches!(&item.id, TimelineItemId::Event { event_id } if event_id == root.as_str())
                })
            {
                break;
            }
        }
    })
    .await
    .expect("the projection holds the thread root");

    // The first read races the receipt: the reply is in the room summary (bundled
    // thread summary) but not yet in the SDK thread cache, so it reads 0.
    actor.send(TimelineActorMessage::RefreshThreadUnread).await;
    let first = next_thread_unread(&mut action_rx, Duration::from_secs(10)).await;
    assert_eq!(first, Some((0, 0)), "the raced first read stores 0");
    for _ in 0..3 {
        actor
            .send(TimelineActorMessage::RefreshThreadUnreadRoot {
                root_event_id: root.to_string(),
            })
            .await;
    }
    assert_eq!(
        next_thread_unread(&mut action_rx, Duration::from_millis(500)).await,
        None,
        "identical reads must not publish another action"
    );

    // The thread cache then learns the reply; the room summary signature is unchanged.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(reply_event().into_raw_sync()),
        )
        .await;

    let mut last = (0, 0);
    let _ = tokio::time::timeout(Duration::from_secs(6), async {
        while let Some(observed) = next_thread_unread(&mut action_rx, Duration::from_secs(6)).await
        {
            last = observed;
            if observed.0 > 0 {
                break;
            }
        }
    })
    .await;
    assert_eq!(
        last.0, 1,
        "the thread chip dot must rise once the thread receipt is learned after the raced first read; last observed unread = {}",
        last.0
    );
    // Fence the old actor and observe the same SDK state from a new owner.
    drop(actor);
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let replacement = TimelineActor::spawn_unclaimed(
        key,
        timeline,
        session,
        fake_rid(2),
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
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;
    replacement
        .send(TimelineActorMessage::RefreshThreadUnreadRoot {
            root_event_id: root.to_string(),
        })
        .await;
    assert_eq!(
        next_thread_unread(&mut action_rx, Duration::from_secs(10)).await,
        Some(last),
        "the replacement actor must replay unchanged SDK attention"
    );
    drop((server, client));
}

/// A root outside the room window must not replace a newly received reply.
#[tokio::test]
async fn a_live_reply_to_an_off_window_root_is_displayed_on_arrival() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-1634-off:example.invalid");
    let me = user_id!("@me:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let root = event_id!("$root:example.invalid");
    let reply = event_id!("$reply:example.invalid");
    let f = EventFactory::new().room(room_id);
    let room = server.sync_joined_room(&client, room_id).await;
    let reply_event = || {
        f.text_msg("reply")
            .sender(bob)
            .event_id(reply)
            .in_thread(root, root)
    };
    // The root is never in the synced window; the reply arrives live later.
    server
        .mock_room_event()
        .ok(f.text_msg("root").sender(bob).event_id(root).into())
        .mount()
        .await;
    server
        .mock_room_relations()
        .ok(RoomRelationsResponseTemplate::default().events(vec![reply_event()]))
        .mount()
        .await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(f.text_msg("filler").sender(bob).into_raw_sync()),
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
        .expect("live timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: me.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey {
        account_key: AccountKey(me.to_string()),
        kind: TimelineKind::Room {
            room_id: room_id.to_string(),
        },
    };
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, _action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(1024).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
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

    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            events.recv().await.expect("event stream"),
            CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
        ) {}
    })
    .await
    .expect("initial items");
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(reply_event().into_raw_sync()),
        )
        .await;

    // A late reply is immediately visible even when the root is outside the window.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = events.recv().await.expect("event stream");
            let items: Vec<TimelineItem> = match ev {
                CoreEvent::Timeline(TimelineEvent::InitialItems { items, .. }) => items,
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. }) => diffs
                    .into_iter().flat_map(|diff| match diff {
                        TimelineDiff::PushFront { item } | TimelineDiff::PushBack { item }
                        | TimelineDiff::Insert { item, .. } | TimelineDiff::Set { item, .. } => vec![item],
                        TimelineDiff::Reset { items } => items,
                        _ => Vec::new(),
                    }).collect(),
                _ => continue,
            };
            assert!(!items.iter().any(|item| matches!(&item.id, koushi_protocol::event::TimelineItemId::Event {event_id} if event_id == root.as_str())));
            if items.iter().any(|item| item.thread_root.as_deref() == Some(root.as_str()) && !item.is_hidden) {
                return;
            }
        }
    }).await.expect("visible canonical reply");
    drop((actor, server, client));
}

/// The next `ThreadUnreadObserved` (unread, highlight) within `limit`.
async fn next_thread_unread(
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
    limit: Duration,
) -> Option<(u32, u32)> {
    tokio::time::timeout(limit, async {
        loop {
            for action in action_rx.recv().await? {
                if let AppAction::ThreadUnreadObserved {
                    unread, highlight, ..
                } = action
                {
                    return Some((unread, highlight));
                }
            }
        }
    })
    .await
    .ok()
    .flatten()
}
