//! #2701: a small diff batch copies the rows it changes, not the history.
//!
//! The test drives the production actor over a live SDK timeline at two history
//! sizes and counts the canonical rows the batch path copies. Everything is
//! local: a mock server, no network.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{CoreEvent, TimelineEvent, TimelineItem, TimelineItemId},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    ruma::{
        EventId, event_id, events::room::message::RoomMessageEventContentWithoutRelation, room_id,
        user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::TimelineActor,
    batch_delta::take_copied_rows,
    display_projection::apply_timeline_diffs_to_items,
    test_support::{fake_rid, live_tail_test_manager},
};
use super::koushi_timeline_builder;
use crate::{executor, link_preview::LinkPreviewContext};

async fn wait_for_row(
    events: &mut broadcast::Receiver<CoreEvent>,
    items: &mut Vec<TimelineItem>,
    wanted: &str,
    body: &str,
) {
    let row_is_shown = |items: &[TimelineItem]| {
        items.iter().any(|item| {
            matches!(&item.id, TimelineItemId::Event { event_id } if event_id == wanted)
                && item.body.as_deref() == Some(body)
        })
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while !row_is_shown(items) {
            match events.recv().await.expect("live actor event stream") {
                CoreEvent::Timeline(TimelineEvent::InitialItems { items: initial, .. }) => {
                    *items = initial;
                }
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. }) => {
                    apply_timeline_diffs_to_items(items, &diffs);
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the row is published");
}

/// Rows copied by a one-message append and by a one-message edit, for a room
/// that already holds `history` messages.
async fn copied_rows(history: usize) -> (usize, usize) {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-2701:example.invalid");
    let viewer = client.user_id().expect("signed in").to_owned();
    let author = user_id!("@author:example.invalid");
    // A new sender: no earlier row loses an implicit read receipt.
    let visitor = user_id!("@visitor:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let room = server.sync_joined_room(&client, room_id).await;
    let row_id = |index: usize| {
        EventId::parse(format!("$issue-2701-{index}:example.invalid")).expect("event id")
    };
    // Known members: the SDK re-sets every row whose sender profile is missing.
    let mut seed = JoinedRoomBuilder::new(room_id);
    for member in [viewer.as_ref(), author, visitor] {
        seed = seed.add_state_event(factory.member(member).into_raw_sync_state());
    }
    for index in 0..history {
        seed = seed.add_timeline_event(
            factory
                .text_msg(format!("message {index}"))
                .sender(author)
                .event_id(&row_id(index))
                .into_raw_sync(),
        );
    }
    server.sync_room(&client, seed).await;

    let focus = TimelineFocus::Live {
        hide_threaded_events: false,
    };
    let timeline = koushi_timeline_builder(&room, focus)
        .build()
        .await
        .expect("live timeline");
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: viewer.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(viewer.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    let drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(256).0;
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
        Arc::new(timeline),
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
        generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let mut items = Vec::new();
    let last = history - 1;
    wait_for_row(
        &mut events,
        &mut items,
        row_id(last).as_str(),
        &format!("message {last}"),
    )
    .await;

    take_copied_rows();
    let appended = event_id!("$issue-2701-appended:example.invalid");
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("appended")
                    .sender(visitor)
                    .event_id(appended)
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_row(&mut events, &mut items, appended.as_str(), "appended").await;
    let append = take_copied_rows();

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("* edited")
                    .sender(visitor)
                    .edit(
                        appended,
                        RoomMessageEventContentWithoutRelation::text_plain("edited"),
                    )
                    .event_id(event_id!("$issue-2701-edit:example.invalid"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_row(&mut events, &mut items, appended.as_str(), "edited").await;
    let edit = take_copied_rows();

    drop(actor);
    drain.abort();
    (append, edit)
}

#[tokio::test]
async fn a_small_batch_copies_only_the_rows_it_changes() {
    // An append replaces no row; an edit replaces exactly one.
    let short_and_long = [copied_rows(10).await, copied_rows(100).await];
    assert_eq!(short_and_long, [(0, 1), (0, 1)]);
}
