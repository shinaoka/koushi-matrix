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
    event::{
        CoreEvent, TimelineDiff, TimelineDisplayKind, TimelineEvent, TimelineItem, TimelineItemId,
    },
    ids::{AccountKey, TimelineKey, TimelineKind},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, SessionInfo};
use matrix_sdk::{
    ruma::{event_id, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::{ThreadSummaryProjectionWake, TimelineActor, TimelineActorMessage},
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
    let actor = TimelineActor::spawn(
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
        koushi_state::TimelineThreadRootOrder::RootEvent,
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
    drop((server, client));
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

/// The unread count of the `ThreadRoot` display row for `root`, if the diff carries one.
fn display_root_unread(item: &TimelineItem, root: &str) -> Option<u32> {
    let is_root_row = item
        .display_metadata
        .as_ref()
        .is_some_and(|meta| meta.kind == TimelineDisplayKind::ThreadRoot)
        && matches!(&item.id, TimelineItemId::Event { event_id } if event_id == root);
    is_root_row
        .then(|| {
            item.thread_summary
                .as_ref()
                .map(|summary| summary.unread_count)
        })
        .flatten()
}

fn diff_root_unread(diff: &TimelineDiff, root: &str) -> Option<u32> {
    match diff {
        TimelineDiff::PushFront { item }
        | TimelineDiff::PushBack { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => display_root_unread(item, root),
        TimelineDiff::Reset { items } => items
            .iter()
            .filter_map(|item| display_root_unread(item, root))
            .next_back(),
        _ => None,
    }
}

/// #1634/#1636: a root hydrated out of band (the room window holds only the reply)
/// is outside `navigation_items`, so its unread must still be read after the
/// hydration and repainted through a `ThreadRoot` display diff.
#[tokio::test]
async fn an_off_window_hydrated_thread_root_raises_its_unread() {
    use matrix_sdk_base::ThreadingSupport;
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|b| {
            b.with_threading_support(ThreadingSupport::Enabled {
                with_subscriptions: true,
            })
        })
        .build()
        .await;
    let room_id = room_id!("!issue-1634-offwindow:example.invalid");
    let me = user_id!("@me:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let root = event_id!("$offroot:example.invalid");
    let reply = event_id!("$offreply:example.invalid");
    let f = EventFactory::new().room(room_id);
    let room = server.sync_joined_room(&client, room_id).await;
    // The root is not in the loaded window; it is fetched by id.
    server
        .mock_room_event()
        .ok(f.text_msg("root").sender(bob).event_id(root).into())
        .mount()
        .await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                f.text_msg("reply")
                    .sender(bob)
                    .event_id(reply)
                    .in_thread(root, root)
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
    let actor = TimelineActor::spawn(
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
        koushi_state::TimelineThreadRootOrder::RootEvent,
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

    // Observe the ThreadRoot display row's unread, in order, until `want` shows up.
    let mut await_root_unread = async |want: u32, limit: Duration| -> Option<u32> {
        let mut last = None;
        let _ = tokio::time::timeout(limit, async {
            loop {
                let CoreEvent::Timeline(event) = events.recv().await.expect("actor event stream")
                else {
                    continue;
                };
                let seen = match event {
                    TimelineEvent::InitialItems { items, .. } => items
                        .iter()
                        .filter_map(|item| display_root_unread(item, root.as_str()))
                        .next_back(),
                    TimelineEvent::ItemsUpdated { diffs, .. } => diffs
                        .iter()
                        .filter_map(|diff| diff_root_unread(diff, root.as_str()))
                        .next_back(),
                    _ => None,
                };
                if seen.is_some() {
                    last = seen;
                }
                if seen == Some(want) {
                    break;
                }
            }
        })
        .await;
        last
    };
    // The test manager runs no fetch workers: complete the out-of-band hydration the
    // way the manager does (`mark_ready` + a projection wake).
    let activity = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let found = manager
                .thread_root_projection_service
                .lock()
                .unwrap()
                .active_activities(room_id.as_str())
                .remove(root.as_str());
            if let Some(activity) = found {
                break activity;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the reply tracks its off-window root");
    let (item, edit) = super::super::thread_projection::hydrate_off_window_root_for_test(
        &room,
        &key,
        Some(me),
        &activity,
    )
    .await;
    let record = manager
        .thread_root_projection_service
        .lock()
        .unwrap()
        .mark_ready(&activity, item, edit)
        .expect("the tracked root is marked ready");
    actor
        .thread_summary_projection()
        .publish(ThreadSummaryProjectionWake::Updated {
            root_event_id: root.to_string(),
            activity_revision: record.activity_revision,
            summary_revision: record.summary_revision,
        });
    assert_eq!(
        await_root_unread(1, Duration::from_secs(15)).await,
        Some(1),
        "the hydrated off-window root's ThreadRoot row must carry unread_count = 1"
    );
    let _ = &mut action_rx;
    drop((server, client));
}
