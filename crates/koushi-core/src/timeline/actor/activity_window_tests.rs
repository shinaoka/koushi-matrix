//! #2795: what a live Room actor sends the runtime for Activity. The window goes
//! out whole when the room loads; after that a batch names only what it changed.

use std::{sync::Arc, time::Duration};

use koushi_protocol::ids::{AccountKey, TimelineKey, TimelineKind};
use koushi_sdk::MatrixClientSession;
use koushi_state::{ActivityRow, AppAction, SessionInfo};
use matrix_sdk::{
    ruma::{event_id, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::mpsc;

use super::super::{
    actor::{TimelineActor, TimelineActorMessage},
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::link_preview::LinkPreviewContext;

async fn next_window_action(action_rx: &mut mpsc::Receiver<Vec<AppAction>>) -> AppAction {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let actions = action_rx.recv().await.expect("action stream");
            if let Some(action) = actions.into_iter().find(|action| {
                matches!(
                    action,
                    AppAction::CanonicalActivityWindowReconciled { .. }
                        | AppAction::CanonicalActivityWindowChanged { .. }
                )
            }) {
                return action;
            }
        }
    })
    .await
    .expect("a canonical Activity action")
}

fn previews(rows: &[ActivityRow]) -> Vec<&str> {
    let mut previews = rows
        .iter()
        .filter_map(|row| row.preview.as_deref())
        .collect::<Vec<_>>();
    previews.sort_unstable();
    previews
}

#[tokio::test]
async fn a_live_batch_sends_activity_only_what_it_changed() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!activity-window:example.invalid");
    let me = user_id!("@me:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let second = event_id!("$second:example.invalid");
    let f = EventFactory::new().room(room_id).sender(bob);
    let room = server.sync_joined_room(&client, room_id).await;
    let first = event_id!("$first:example.invalid");
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(f.text_msg("first").event_id(first))
                .add_timeline_event(f.text_msg("second").event_id(second)),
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
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key,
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
    let AppAction::CanonicalActivityWindowReconciled { rows, .. } =
        next_window_action(&mut action_rx).await
    else {
        panic!("a loaded room publishes its whole window");
    };
    assert_eq!(previews(&rows), ["first", "second"]);

    // A reaction changes a row's metadata, and nothing Activity shows: the next
    // action is the one of the message after it.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(f.reaction(first, "+")),
        )
        .await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                f.text_msg("third")
                    .event_id(event_id!("$third:example.invalid")),
            ),
        )
        .await;
    let AppAction::CanonicalActivityWindowChanged {
        rows,
        removed_event_ids,
        redacted_event_ids,
        ..
    } = next_window_action(&mut action_rx).await
    else {
        panic!("a live batch publishes a change");
    };
    assert_eq!(previews(&rows), ["third"]);
    assert!(removed_event_ids.is_empty() && redacted_event_ids.is_empty());

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(f.redaction(second)),
        )
        .await;
    let AppAction::CanonicalActivityWindowChanged {
        rows,
        removed_event_ids,
        redacted_event_ids,
        ..
    } = next_window_action(&mut action_rx).await
    else {
        panic!("a redaction publishes a change");
    };
    assert!(rows.is_empty());
    assert_eq!(removed_event_ids, [second.to_string()]);
    assert_eq!(redacted_event_ids, [second.to_string()]);

    // A replay may reach a runtime that lost the rows, so it sends them all.
    actor
        .send(TimelineActorMessage::ReplayInitialItems {
            cause_request_id: Some(fake_rid(2)),
        })
        .await;
    let AppAction::CanonicalActivityWindowReconciled {
        rows,
        redacted_event_ids,
        ..
    } = next_window_action(&mut action_rx).await
    else {
        panic!("a replay publishes the whole window");
    };
    assert_eq!(previews(&rows), ["first", "third"]);
    assert_eq!(redacted_event_ids, [second.to_string()]);
}
