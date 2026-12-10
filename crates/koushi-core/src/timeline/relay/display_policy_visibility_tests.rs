//! #1110/#2041: the display preferences are applied by Rust, not the renderer.
//!
//! A `DisplayPolicyChanged` delivery must recompute the authoritative row
//! visibility over the canonical window and publish the changed rows as
//! ordinary `ItemsUpdated` diffs, reversibly and without changing any other
//! row. Before this, the actor had no redaction input at all: the renderer
//! recomputed `is_hidden` from `hide_redacted` alone and lost every other
//! suppression reason.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{CoreEvent, TimelineEvent, TimelineItem, TimelineItemId},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, AppState, SessionInfo, SessionState, reduce};
use matrix_sdk::{
    Client, Room,
    ruma::{
        RoomId, UserId, event_id,
        events::{
            receipt::{ReceiptThread, ReceiptType},
            room::{
                member::{MembershipState, RoomMemberEventContent},
                message::RedactedRoomMessageEventContent,
            },
        },
        room_id, user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::{TimelineActor, TimelineActorHandle, TimelineActorMessage},
    display_projection::apply_timeline_diffs_to_items,
    manager::TimelineManagerActor,
    test_support::{fake_rid, live_tail_test_manager},
};
use super::koushi_timeline_builder;
use crate::{executor, link_preview::LinkPreviewContext};

const MESSAGE_ID: &str = "$visibility-message:example.invalid";
const REDACTED_ID: &str = "$visibility-redacted:example.invalid";
const PROFILE_ID: &str = "$visibility-profile:example.invalid";
const JOIN_ID: &str = "$visibility-join:example.invalid";
const BAN_ID: &str = "$visibility-ban:example.invalid";
const ENCRYPTION_ID: &str = "$visibility-encryption:example.invalid";
const TOMBSTONE_ID: &str = "$visibility-tombstone:example.invalid";
const MEMBERSHIP_UPDATE_ID: &str = "$visibility-membership-update:example.invalid";

async fn wait_for_actor_events(
    events: &mut broadcast::Receiver<CoreEvent>,
    items: &mut Vec<TimelineItem>,
    predicate: impl Fn(&CoreEvent, &[TimelineItem]) -> bool,
) -> Result<(), tokio::time::error::Elapsed> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = events.recv().await.expect("live actor event stream");
            match &event {
                CoreEvent::Timeline(TimelineEvent::InitialItems { items: initial, .. }) => {
                    *items = initial.clone();
                }
                CoreEvent::Timeline(TimelineEvent::ItemsUpdated { diffs, .. }) => {
                    apply_timeline_diffs_to_items(items, diffs);
                }
                _ => {}
            }
            if predicate(&event, items) {
                break;
            }
        }
    })
    .await
}

fn hidden_state(items: &[TimelineItem], event_id: &str) -> Option<bool> {
    items.iter().find_map(|item| match &item.id {
        TimelineItemId::Event { event_id: id } if id == event_id => Some(item.is_hidden),
        _ => None,
    })
}

#[tokio::test]
async fn redaction_preference_toggle_is_published_as_row_diffs() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!visibility:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_timeline_event(
                    factory
                        .text_msg("Synthetic visible message")
                        .sender(alice)
                        .event_id(event_id!("$visibility-message:example.invalid")),
                )
                .add_timeline_event(
                    factory
                        .redacted(alice, RedactedRoomMessageEventContent::new())
                        .sender(alice)
                        .event_id(event_id!("$visibility-redacted:example.invalid")),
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
        .unwrap(),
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
    let drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(128).0;
    let mut events = manager.event_tx.subscribe();
    let generation = manager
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
        manager.thread_root_order,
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
    let outcome = async {
        wait_for_actor_events(&mut events, &mut items, |event, _| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
            )
        })
        .await?;
        assert_eq!(
            hidden_state(&items, REDACTED_ID),
            Some(false),
            "hide_redacted=false keeps the redacted placeholder row"
        );
        assert_eq!(hidden_state(&items, MESSAGE_ID), Some(false));

        actor
            .send(TimelineActorMessage::DisplayPolicyChanged {
                thread_root_order: manager.thread_root_order,
                hide_redacted: true,
                show_room_and_member_changes: true,
            })
            .await;
        wait_for_actor_events(&mut events, &mut items, |_, items| {
            hidden_state(items, REDACTED_ID) == Some(true)
        })
        .await?;
        assert_eq!(
            hidden_state(&items, MESSAGE_ID),
            Some(false),
            "hiding redacted rows must not touch an ordinary message"
        );

        actor
            .send(TimelineActorMessage::DisplayPolicyChanged {
                thread_root_order: manager.thread_root_order,
                hide_redacted: false,
                show_room_and_member_changes: true,
            })
            .await;
        wait_for_actor_events(&mut events, &mut items, |_, items| {
            hidden_state(items, REDACTED_ID) == Some(false)
        })
        .await?;
        assert_eq!(hidden_state(&items, MESSAGE_ID), Some(false));
        Ok::<(), tokio::time::error::Elapsed>(())
    }
    .await;

    drain.abort();
    outcome.expect("#1110: the redaction preference must be published as row diffs");
}

/// #2041: the "show room and member changes" preference hides profile and
/// membership notices, and never the rows a reader needs for safety.
///
/// The rows it must not hide are checked here as rows rather than as a rule,
/// because the reason they survive is that their projection never sets a notice
/// category at all: encryption and a room upgrade are room state, a ban is a
/// moderation action, and a member event that changes no membership is not a
/// join or a leave. Which changes are hideable at all is
/// `item_projection::membership_notice_category`.
#[tokio::test]
async fn room_and_member_change_preference_hides_only_profile_and_membership_rows() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!notice-visibility:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let state_factory = EventFactory::new().room(room_id).sender(alice);
    let joined = RoomMemberEventContent::new(MembershipState::Join);
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_state_event(factory.member(alice).into_raw_sync_state())
                .add_state_event(factory.member(bob).into_raw_sync_state())
                .add_timeline_event(
                    factory
                        .member(alice)
                        .prev_content(joined.clone())
                        .display_name("Alice Renamed")
                        .event_id(event_id!("$visibility-profile:example.invalid"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    factory
                        .member(bob)
                        .event_id(event_id!("$visibility-join:example.invalid"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    factory
                        .event(RoomMemberEventContent::new(MembershipState::Ban))
                        .sender(alice)
                        .state_key(bob)
                        .prev_content(joined.clone())
                        .event_id(event_id!("$visibility-ban:example.invalid"))
                        .into_raw_sync(),
                )
                // A member event that changes no membership: the SDK reports
                // it with no change at all. It may carry a power level, so it
                // is not a join or a leave and must never be hidden by this
                // preference.
                .add_timeline_event(
                    factory
                        .event(RoomMemberEventContent::new(MembershipState::Join))
                        .sender(alice)
                        .state_key(bob)
                        .prev_content(joined.clone())
                        .event_id(event_id!("$visibility-membership-update:example.invalid"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    state_factory
                        .room_encryption()
                        .event_id(event_id!("$visibility-encryption:example.invalid"))
                        .into_raw_sync(),
                )
                .add_timeline_event(
                    state_factory
                        .room_tombstone("upgraded", room_id!("!next:example.invalid"))
                        .event_id(event_id!("$visibility-tombstone:example.invalid"))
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
        .unwrap(),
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
    let drain = executor::spawn(async move { while action_rx.recv().await.is_some() {} });
    manager.event_tx = broadcast::channel(128).0;
    let mut events = manager.event_tx.subscribe();
    let generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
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
        manager.thread_root_order,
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
    let outcome = async {
        wait_for_actor_events(&mut events, &mut items, |event, _| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
            )
        })
        .await?;
        for event_id in [
            PROFILE_ID,
            JOIN_ID,
            BAN_ID,
            ENCRYPTION_ID,
            TOMBSTONE_ID,
            MEMBERSHIP_UPDATE_ID,
        ] {
            assert_eq!(
                hidden_state(&items, event_id),
                Some(false),
                "{event_id} is visible while the preference is on"
            );
        }

        actor
            .send(TimelineActorMessage::DisplayPolicyChanged {
                thread_root_order: manager.thread_root_order,
                hide_redacted: false,
                show_room_and_member_changes: false,
            })
            .await;
        wait_for_actor_events(&mut events, &mut items, |_, items| {
            hidden_state(items, JOIN_ID) == Some(true)
        })
        .await?;
        assert_eq!(
            hidden_state(&items, PROFILE_ID),
            Some(true),
            "a profile change is hidden with the preference off"
        );
        assert_eq!(
            hidden_state(&items, JOIN_ID),
            Some(true),
            "a membership change is hidden with the preference off"
        );
        for event_id in [BAN_ID, ENCRYPTION_ID, TOMBSTONE_ID, MEMBERSHIP_UPDATE_ID] {
            assert_eq!(
                hidden_state(&items, event_id),
                Some(false),
                "{event_id} stays visible with the preference off"
            );
        }

        actor
            .send(TimelineActorMessage::DisplayPolicyChanged {
                thread_root_order: manager.thread_root_order,
                hide_redacted: false,
                show_room_and_member_changes: true,
            })
            .await;
        wait_for_actor_events(&mut events, &mut items, |_, items| {
            hidden_state(items, PROFILE_ID) == Some(false)
                && hidden_state(items, JOIN_ID) == Some(false)
        })
        .await?;
        Ok::<(), tokio::time::error::Elapsed>(())
    }
    .await;

    drain.abort();
    outcome.expect("#2041: the preference must be published as row diffs, reversibly");
}

/// #2267: hiding the row a reader's read position sits on moves that reader to
/// the nearest earlier row that is still drawn, and turning the preference off
/// again moves it back onto the "Message deleted" placeholder.
///
/// The readers stay attached to the deleted event's endpoint, which is what the
/// leave-both-on case shows; what changes is the row the publication names.
#[tokio::test]
async fn readers_on_a_hidden_row_are_published_on_the_earlier_drawn_row() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!receipt-visibility:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let carol = user_id!("@carol:example.invalid");
    let dave = user_id!("@dave:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let before = event_id!("$visibility-before:example.invalid");
    let deleted = event_id!("$visibility-deleted:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_timeline_event(
                    factory
                        .text_msg("Synthetic earlier message")
                        .sender(alice)
                        .event_id(before)
                        .server_ts(1_000_u64),
                )
                .add_timeline_event(
                    factory
                        .redacted(alice, RedactedRoomMessageEventContent::new())
                        .sender(alice)
                        .event_id(deleted)
                        .server_ts(2_000_u64),
                ),
        )
        .await;
    // Two readers whose read position is the message that is about to go away.
    for reader in [carol, dave] {
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_receipt(
                    factory
                        .read_receipts()
                        .add(
                            deleted,
                            reader,
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                        )
                        .into_event(),
                ),
            )
            .await;
    }

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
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
    let (action_tx, mut action_rx) = mpsc::channel(256);
    manager.action_tx = action_tx;
    // Forward every action so the actor never blocks on a full channel.
    let (actions_tx, mut actions) = mpsc::unbounded_channel::<AppAction>();
    let action_forward = executor::spawn(async move {
        while let Some(batch) = action_rx.recv().await {
            for action in batch {
                let _ = actions_tx.send(action);
            }
        }
    });
    manager.event_tx = broadcast::channel(128).0;
    let mut events = manager.event_tx.subscribe();
    let generation = manager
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
        manager.thread_root_order,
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

    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    };
    let mut items = Vec::new();
    let mut stage = "initial";
    let outcome = async {
        wait_for_actor_events(&mut events, &mut items, |event, _| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
            )
        })
        .await
        .map_err(|error| (stage, error))?;
        // The placeholders and the readers arrive before the preference does.
        reduce_until_rows_settle(&mut actions, &mut state, room_id.as_str(), |state| {
            row_readers(state, room_id.as_str(), deleted.as_str()).len() == 2
        })
        .await;
        assert_eq!(
            row_readers(&state, room_id.as_str(), before.as_str()),
            Vec::<String>::new(),
            "the setting is off here, so the readers sit on the placeholder row"
        );

        // The deleted row becomes hidden even though its own receipts never
        // change, so only the visibility pass can move the readers.
        actor
            .send(TimelineActorMessage::DisplayPolicyChanged {
                thread_root_order: manager.thread_root_order,
                hide_redacted: true,
                show_room_and_member_changes: true,
            })
            .await;
        stage = "hidden";
        wait_for_actor_events(&mut events, &mut items, |_, items| {
            hidden_state(items, deleted.as_str()) == Some(true)
        })
        .await
        .map_err(|error| (stage, error))?;
        reduce_until_rows_settle(&mut actions, &mut state, room_id.as_str(), |state| {
            row_readers(state, room_id.as_str(), before.as_str()).len() == 2
        })
        .await;
        assert!(
            row_readers(&state, room_id.as_str(), deleted.as_str()).is_empty(),
            "#2267: the hidden row must publish no readers of its own"
        );
        assert_eq!(
            row_readers(&state, room_id.as_str(), before.as_str()),
            vec![carol.to_string(), dave.to_string()],
            "#2267: the readers move to the nearest earlier drawn row"
        );

        actor
            .send(TimelineActorMessage::DisplayPolicyChanged {
                thread_root_order: manager.thread_root_order,
                hide_redacted: false,
                show_room_and_member_changes: true,
            })
            .await;
        stage = "drawn again";
        wait_for_actor_events(&mut events, &mut items, |_, items| {
            hidden_state(items, deleted.as_str()) == Some(false)
        })
        .await
        .map_err(|error| (stage, error))?;
        reduce_until_rows_settle(&mut actions, &mut state, room_id.as_str(), |state| {
            row_readers(state, room_id.as_str(), deleted.as_str()).len() == 2
        })
        .await;
        assert!(
            row_readers(&state, room_id.as_str(), before.as_str()).is_empty(),
            "#2267: the placeholder row carries them again, not the row above it"
        );
        Ok::<&str, (&str, tokio::time::error::Elapsed)>(stage)
    }
    .await;
    drop(actor);
    action_forward.abort();
    if let Err((stage, error)) = outcome {
        panic!("#2267: the {stage} pass never completed: {error}");
    }
}

/// A room actor whose row-visibility policy is fixed at spawn, plus the rows it
/// published and every action it emitted, so a test can assert which row a
/// receipt is published under after a live diff batch.
struct LiveReceiptActor {
    actor: TimelineActorHandle,
    events: broadcast::Receiver<CoreEvent>,
    items: Vec<TimelineItem>,
    actions: mpsc::UnboundedReceiver<AppAction>,
    _action_forward: executor::JoinHandle<()>,
    // Kept alive for the actor's lifetime: the manager owns the receivers the
    // actor's cloned senders target.
    _manager: TimelineManagerActor,
}

impl LiveReceiptActor {
    async fn wait_for(
        &mut self,
        predicate: impl Fn(&CoreEvent, &[TimelineItem]) -> bool,
    ) -> Result<(), tokio::time::error::Elapsed> {
        wait_for_actor_events(&mut self.events, &mut self.items, predicate).await
    }
}

async fn spawn_live_receipt_actor(
    room: &Room,
    client: &Client,
    room_id: &RoomId,
    alice: &UserId,
    hide_redacted: bool,
    ignored_user_ids: std::collections::BTreeSet<String>,
) -> LiveReceiptActor {
    let timeline = Arc::new(
        koushi_timeline_builder(
            room,
            TimelineFocus::Live {
                hide_threaded_events: true,
            },
        )
        .build()
        .await
        .unwrap(),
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
    let (action_tx, mut action_rx) = mpsc::channel(256);
    manager.action_tx = action_tx;
    // Forward every action so the actor never blocks on a full channel.
    let (actions_tx, actions) = mpsc::unbounded_channel::<AppAction>();
    let action_forward = executor::spawn(async move {
        while let Some(batch) = action_rx.recv().await {
            for action in batch {
                let _ = actions_tx.send(action);
            }
        }
    });
    manager.event_tx = broadcast::channel(128).0;
    let events = manager.event_tx.subscribe();
    let generation = manager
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
        ignored_user_ids,
        None,
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        manager.thread_root_order,
        hide_redacted,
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
    LiveReceiptActor {
        actor,
        events,
        items: Vec::new(),
        actions,
        _action_forward: action_forward,
        _manager: manager,
    }
}

fn ready_state(alice: &UserId) -> AppState {
    AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        ..AppState::default()
    }
}

/// #2267: a live redaction changes a row's visibility without changing any
/// receipt endpoint, so the endpoint batch alone republishes nothing. The
/// readers of a message that had readers must move to the nearest earlier drawn
/// row, exactly as a display-policy pass moves them, and not stay keyed to the
/// event id the renderer no longer draws.
#[tokio::test]
async fn a_live_redaction_moves_its_readers_to_the_earlier_drawn_row() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!live-redaction:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let carol = user_id!("@carol:example.invalid");
    let dave = user_id!("@dave:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let before = event_id!("$live-before:example.invalid");
    let deleted = event_id!("$live-deleted:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_timeline_event(
                    factory
                        .text_msg("Synthetic earlier message")
                        .sender(alice)
                        .event_id(before)
                        .server_ts(1_000_u64),
                )
                .add_timeline_event(
                    factory
                        .text_msg("Synthetic message that is about to be redacted")
                        .sender(alice)
                        .event_id(deleted)
                        .server_ts(2_000_u64),
                ),
        )
        .await;
    // Two readers whose read position is the message that is about to go away.
    for reader in [carol, dave] {
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_receipt(
                    factory
                        .read_receipts()
                        .add(
                            deleted,
                            reader,
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                        )
                        .into_event(),
                ),
            )
            .await;
    }
    let mut fixture =
        spawn_live_receipt_actor(&room, &client, room_id, alice, true, Default::default()).await;
    let mut state = ready_state(alice);
    fixture
        .wait_for(|event, _| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
            )
        })
        .await
        .expect("initial items");
    assert_eq!(
        hidden_state(&fixture.items, deleted.as_str()),
        Some(false),
        "the message is still drawn before it is redacted"
    );
    reduce_until_rows_settle(
        &mut fixture.actions,
        &mut state,
        room_id.as_str(),
        |state| row_readers(state, room_id.as_str(), deleted.as_str()).len() == 2,
    )
    .await;
    assert_eq!(
        row_readers(&state, room_id.as_str(), before.as_str()),
        Vec::<String>::new(),
        "the drawn message carries its own readers"
    );

    // The redaction is an ordinary live diff: no endpoint's readers change, so
    // only the row the batch hid can move them.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.redaction(deleted).sender(alice)),
        )
        .await;
    fixture
        .wait_for(|_, items| hidden_state(items, deleted.as_str()) == Some(true))
        .await
        .expect("the redacted row is hidden by the live diff");
    reduce_until_rows_settle(
        &mut fixture.actions,
        &mut state,
        room_id.as_str(),
        |state| row_readers(state, room_id.as_str(), before.as_str()).len() == 2,
    )
    .await;
    assert!(
        row_readers(&state, room_id.as_str(), deleted.as_str()).is_empty(),
        "#2267: the hidden row must publish no readers of its own"
    );
    assert_eq!(
        row_readers(&state, room_id.as_str(), before.as_str()),
        vec![carol.to_string(), dave.to_string()],
        "#2267: a live redaction moves the readers to the nearest earlier drawn row"
    );
}

/// #2267: the same transition for a live message from an ignored sender. Its
/// row is hidden from the batch that inserts it, so neither its own insertion
/// nor a later receipt batch may leave its readers keyed to an event id the
/// renderer never draws.
#[tokio::test]
async fn a_live_ignored_sender_message_publishes_its_readers_on_the_earlier_row() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!live-ignored:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let bob = user_id!("@bob:example.invalid");
    let carol = user_id!("@carol:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let before = event_id!("$ignored-before:example.invalid");
    let ignored = event_id!("$ignored-message:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_timeline_event(
                    factory
                        .text_msg("Synthetic earlier message")
                        .sender(alice)
                        .event_id(before)
                        .server_ts(1_000_u64),
                ),
        )
        .await;
    let mut fixture = spawn_live_receipt_actor(
        &room,
        &client,
        room_id,
        alice,
        false,
        std::collections::BTreeSet::from([bob.to_string()]),
    )
    .await;
    let mut state = ready_state(alice);
    fixture
        .wait_for(|event, _| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
            )
        })
        .await
        .expect("initial items");
    assert_eq!(hidden_state(&fixture.items, before.as_str()), Some(false));

    // The message arrives live and its row is hidden by the ignore policy in
    // the same batch: nothing is drawn, and nothing is published for it yet.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("Synthetic message from an ignored sender")
                    .sender(bob)
                    .event_id(ignored)
                    .server_ts(2_000_u64),
            ),
        )
        .await;
    fixture
        .wait_for(|_, items| hidden_state(items, ignored.as_str()) == Some(true))
        .await
        .expect("the ignored sender's row is hidden by the live diff");

    // The sender's own read receipt rides along with the sync that carries the
    // message. #2284: the sender is ignored, so that receipt is never drawn.
    reduce_until_rows_settle(&mut fixture.actions, &mut state, room_id.as_str(), |_| true).await;
    assert!(
        row_readers(&state, room_id.as_str(), ignored.as_str()).is_empty(),
        "#2267: an ignored sender's hidden row publishes no readers of its own"
    );
    assert!(
        row_readers(&state, room_id.as_str(), before.as_str()).is_empty(),
        "#2284: an ignored member's receipt is not published on any row"
    );

    // A reader in another client reads that hidden message. The receipt batch
    // changes no row's visibility, so only a re-keyed publication can move it.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_receipt(
                factory
                    .read_receipts()
                    .add(ignored, carol, ReceiptType::Read, ReceiptThread::Unthreaded)
                    .into_event(),
            ),
        )
        .await;
    reduce_until_rows_settle(
        &mut fixture.actions,
        &mut state,
        room_id.as_str(),
        |state| row_readers(state, room_id.as_str(), before.as_str()).len() == 1,
    )
    .await;
    assert!(
        row_readers(&state, room_id.as_str(), ignored.as_str()).is_empty(),
        "#2267: an ignored sender's hidden row publishes no readers of its own"
    );
    assert_eq!(
        row_readers(&state, room_id.as_str(), before.as_str()),
        vec![carol.to_string()],
        "#2267: the readers of a hidden ignored-sender row belong to the row above it"
    );
}

/// #2284: a change to the viewer's ignore list changes whose receipts are
/// drawn even when it moves no row's visibility. The actor must republish the
/// resident reader summaries from the new ignore set, and un-ignoring must
/// restore the hidden reader without a restart or a new receipt.
#[tokio::test]
async fn an_actor_ignore_list_change_republishes_receipt_summaries() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!live-ignore-list-change:example.invalid");
    let alice = user_id!("@alice:example.invalid");
    let carol = user_id!("@carol:example.invalid");
    let dave = user_id!("@dave:example.invalid");
    let factory = EventFactory::new().room(room_id);
    let read = event_id!("$ignore-list-change-read:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_timeline_event(
                    factory
                        .text_msg("Synthetic message read by two members")
                        .sender(alice)
                        .event_id(read)
                        .server_ts(1_000_u64),
                ),
        )
        .await;
    for reader in [carol, dave] {
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_receipt(
                    factory
                        .read_receipts()
                        .add(read, reader, ReceiptType::Read, ReceiptThread::Unthreaded)
                        .into_event(),
                ),
            )
            .await;
    }
    let mut fixture =
        spawn_live_receipt_actor(&room, &client, room_id, alice, false, Default::default()).await;
    let mut state = ready_state(alice);
    fixture
        .wait_for(|event, _| {
            matches!(
                event,
                CoreEvent::Timeline(TimelineEvent::InitialItems { .. })
            )
        })
        .await
        .expect("initial items");
    reduce_until_rows_settle(
        &mut fixture.actions,
        &mut state,
        room_id.as_str(),
        |state| row_readers(state, room_id.as_str(), read.as_str()).len() == 2,
    )
    .await;
    assert_eq!(
        row_readers(&state, room_id.as_str(), read.as_str()),
        vec![carol.to_string(), dave.to_string()],
        "both members' receipts are drawn before either is ignored"
    );

    // Ignoring Carol moves no row's visibility: neither reader authored the
    // message. Only the ignore list itself changes, so the republish is the
    // sole thing that can remove her from the summary.
    fixture
        .actor
        .send(TimelineActorMessage::IgnoredUsersUpdated(
            std::collections::BTreeSet::from([carol.to_string()]),
        ))
        .await;
    reduce_until_rows_settle(
        &mut fixture.actions,
        &mut state,
        room_id.as_str(),
        |state| row_readers(state, room_id.as_str(), read.as_str()) == vec![dave.to_string()],
    )
    .await;
    assert_eq!(
        row_readers(&state, room_id.as_str(), read.as_str()),
        vec![dave.to_string()],
        "the ignored reader must leave the published summary"
    );
    assert_eq!(
        hidden_state(&fixture.items, read.as_str()),
        Some(false),
        "the message's row visibility did not change"
    );

    // Un-ignoring restores her from the resident endpoint mirror, with no new
    // receipt and no actor restart.
    fixture
        .actor
        .send(TimelineActorMessage::IgnoredUsersUpdated(
            std::collections::BTreeSet::new(),
        ))
        .await;
    reduce_until_rows_settle(
        &mut fixture.actions,
        &mut state,
        room_id.as_str(),
        |state| row_readers(state, room_id.as_str(), read.as_str()).len() == 2,
    )
    .await;
    assert_eq!(
        row_readers(&state, room_id.as_str(), read.as_str()),
        vec![carol.to_string(), dave.to_string()],
        "un-ignoring restores the reader from the resident receipts"
    );
}

/// Readers the renderer draws for `event_id`'s row, sorted for comparison.
fn row_readers(state: &AppState, room_id: &str, event_id: &str) -> Vec<String> {
    let mut readers = state
        .live_signals
        .rooms
        .get(room_id)
        .and_then(|room| room.receipts_by_event.get(event_id))
        .map(|summary| {
            summary
                .readers
                .iter()
                .map(|row| row.user_id.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    readers.sort();
    readers
}

/// Reduces actor actions until `settled` holds for the resulting state, so the
/// assertion tests where a publication lands rather than whether it arrived.
async fn reduce_until_rows_settle(
    actions: &mut mpsc::UnboundedReceiver<AppAction>,
    state: &mut AppState,
    room_id: &str,
    settled: impl Fn(&AppState) -> bool,
) {
    let reached = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let action = actions.recv().await.expect("actor action stream");
            reduce(state, action);
            if settled(state) {
                break;
            }
        }
    })
    .await;
    assert!(
        reached.is_ok(),
        "#2267 precondition: the receipts must reach the scope; rows {:?}",
        state.live_signals.rooms.get(room_id).map(|room| room
            .receipts_by_event
            .iter()
            .map(|(event_id, summary)| (
                event_id.clone(),
                summary
                    .readers
                    .iter()
                    .map(|row| row.user_id.clone())
                    .collect::<Vec<_>>()
            ))
            .collect::<Vec<_>>())
    );
    // Let any follow-up publication for the same window settle.
    while let Ok(Some(action)) =
        tokio::time::timeout(Duration::from_millis(300), actions.recv()).await
    {
        reduce(state, action);
    }
}
