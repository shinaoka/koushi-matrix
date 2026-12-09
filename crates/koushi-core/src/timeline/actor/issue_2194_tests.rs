//! #2194: a homeserver refusal is the send's answer, and the refused item stays
//! in the room as a "Not sent" row the user can resend or delete.
//!
//! The coordinator settles the caller's wait with the typed kind (the MCP reply
//! is `not_permitted` / `homeserver_refused`); it drops only the manager-owned
//! pending projection, not the SDK's local echo. This test reads the rows the
//! actor actually publishes (`InitialItems` / `ItemsUpdated`), so the row the
//! user sees is what is asserted — not the coordinator's internal bookkeeping.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{
        CoreEvent, TimelineEvent, TimelineItem, TimelineItemId, TimelineSendFailureReason,
        TimelineSendState,
    },
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::SessionInfo;
use matrix_sdk::{
    ruma::{events::room::message::RoomMessageEventContent, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::TimelineActor,
    display_projection::apply_timeline_diffs_to_display_items,
    item_projection::{validate_cancel_send, validate_retry_send},
    relay::koushi_timeline_builder,
    test_support::{fake_rid, live_tail_test_manager},
};
use crate::{executor, link_preview::LinkPreviewContext};

/// The rows as the renderer holds them: the actor's published `InitialItems`,
/// then every `ItemsUpdated` diff applied on top.
struct RenderedRows {
    key: TimelineKey,
    items: Vec<TimelineItem>,
}

impl RenderedRows {
    fn new(key: TimelineKey) -> Self {
        Self {
            key,
            items: Vec::new(),
        }
    }

    fn absorb(&mut self, event: &CoreEvent) {
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems { key, items, .. })
                if key == &self.key =>
            {
                self.items = items.clone();
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. })
                if key == &self.key =>
            {
                apply_timeline_diffs_to_display_items(&mut self.items, diffs);
            }
            _ => {}
        }
    }

    fn row(&self, transaction_id: &str) -> Option<&TimelineItem> {
        self.items.iter().find(|item| {
            matches!(
                &item.id,
                TimelineItemId::Transaction { transaction_id: shown } if shown == transaction_id
            )
        })
    }
}

#[tokio::test]
async fn a_terminal_refusal_leaves_a_resendable_not_sent_row() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-2194:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    server.mock_room_state_encryption().plain().mount().await;
    let room = server.sync_joined_room(&client, room_id).await;
    // The homeserver refuses the event the way the issue reports it: a Matrix
    // 403 the SDK treats as a terminal (non-recoverable) send error.
    server
        .mock_room_send()
        .respond_with_code_and_json(
            403,
            serde_json::json!({
                "errcode": "M_FORBIDDEN",
                "error": "You are not allowed to post in this room",
            }),
        )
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

    // The empty room's initial projection: the renderer starts with no row.
    let mut rendered = RenderedRows::new(key.clone());
    let mut initial_seen = false;
    while let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(30), events.recv()).await {
        rendered.absorb(&event);
        if matches!(
            &event,
            CoreEvent::Timeline(TimelineEvent::InitialItems { key: event_key, .. })
                if event_key == &key
        ) {
            initial_seen = true;
            break;
        }
    }
    assert!(initial_seen, "the actor publishes its initial projection");
    assert!(
        rendered.items.is_empty(),
        "the refused row does not exist before the send"
    );

    // The refused send itself, through the SDK's send queue.
    let handle = timeline
        .send(RoomMessageEventContent::text_plain("refused text").into())
        .await
        .expect("the request is queued before the homeserver answers");
    let transaction_id = handle.transaction_id().to_string();

    // The actor's own events are what the renderer consumes: the local echo
    // arrives, then the terminal failure rewrites its send state.
    let row = loop {
        let event = tokio::time::timeout(Duration::from_secs(30), events.recv())
            .await
            .expect("the refusal reaches the actor")
            .expect("the actor event stream stays open");
        rendered.absorb(&event);
        if let Some(row) = rendered.row(&transaction_id)
            && matches!(
                row.send_state,
                Some(TimelineSendState::NotSent {
                    reason: TimelineSendFailureReason::Unrecoverable,
                })
            )
        {
            break row.clone();
        }
    };

    // #2194: the refused item is *not* removed. It stays a "Not sent" row; a
    // truthfully rendered row is what this test protects (the old assertion
    // checked the coordinator's pending projection, which is a different thing
    // and passes even when no row was ever published).
    assert!(
        matches!(
            row.send_state,
            Some(TimelineSendState::NotSent {
                reason: TimelineSendFailureReason::Unrecoverable,
            })
        ),
        "the refused item stays in the room as Not sent: {:?}",
        row.send_state
    );
    // The row's affordances: "Resend" and "Delete" are exactly these two gates,
    // which `RetrySend` and `CancelSend` consult on the same row the renderer
    // shows. Both must accept it — a Not sent row the user cannot act on would
    // leave the item stuck.
    assert_eq!(
        validate_retry_send(row.send_state.as_ref()),
        Ok(()),
        "the Not sent row offers Resend"
    );
    assert_eq!(
        validate_cancel_send(row.send_state.as_ref()),
        Ok(()),
        "the Not sent row offers Delete"
    );
    // Both commands need the row's transaction identity to name their target.
    assert!(matches!(
        &row.id,
        TimelineItemId::Transaction { transaction_id: shown } if shown == &transaction_id
    ));

    drop(actor);
    // No other route answered: exactly one send was refused, so the state above
    // is the SDK's classification of the 403 and not a stray transport answer.
    server.verify_and_reset().await;
}
