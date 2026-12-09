//! #2286: a member's rename has to reach the reader list and the row tooltip.
//!
//! The timeline publishes the "changed their display name" notice from the live
//! diff, but the room profile rows a receipt reader label resolves against were
//! only refreshed when a receipt was observed. A reader whose read position did
//! not move therefore kept the old name in the reader list and in the row
//! tooltip until the next message, a room switch, or a restart.
//!
//! A live batch now republishes the members whose member content changed. The
//! test drives the production actor over a live SDK timeline, reduces the
//! published actions into `AppState`, and reads the resulting tooltip summary
//! and a freshly resolved reader window. Everything is local: a mock server, no
//! network.

use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    event::{CoreEvent, TimelineEvent, TimelineItem, TimelineItemId, TimelineNoticeCategory},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, AppState, LiveReadReceipt, SessionInfo, SessionState, reduce};
use matrix_sdk::{
    ruma::{
        event_id,
        events::{
            receipt::{ReceiptThread, ReceiptType},
            room::member::{MembershipState, RoomMemberEventContent},
        },
        room_id, user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::timeline::TimelineFocus;
use tokio::sync::{broadcast, mpsc};

use super::super::{
    actor::TimelineActor,
    display_projection::apply_timeline_diffs_to_items,
    test_support::{fake_rid, live_tail_test_manager},
};
use super::koushi_timeline_builder;
use crate::{executor, link_preview::LinkPreviewContext};

const MESSAGE_ID: &str = "$issue-2286-message:example.invalid";
const PROFILE_ID: &str = "$issue-2286-profile:example.invalid";
const OLD_NAME: &str = "Bob Sender";
const NEW_NAME: &str = "Bob Martinez";

/// The label the row tooltip renders for the single reader.
fn reader_display_name(state: &AppState, room_id: &str) -> Option<String> {
    state
        .live_signals
        .rooms
        .get(room_id)?
        .receipts_by_event
        .get(MESSAGE_ID)?
        .readers
        .first()?
        .display_name
        .clone()
}

/// Keeps the profile and receipt actions of a batch, which are the ones that
/// publish the state this test reads, and drops the rest.
fn observable_actions(actions: Vec<AppAction>) -> Vec<AppAction> {
    actions
        .into_iter()
        .filter(|action| {
            matches!(
                action,
                AppAction::LiveRoomProfilesObserved { .. }
                    | AppAction::UserProfilesUpdated { .. }
                    | AppAction::LiveRoomReceiptSummariesUpdated { .. }
                    | AppAction::LiveRoomReceiptsWindowReconciled { .. }
            )
        })
        .collect()
}

fn mentions_message(actions: &[AppAction]) -> bool {
    actions.iter().any(|action| match action {
        AppAction::LiveRoomReceiptSummariesUpdated {
            receipts_by_event, ..
        } => receipts_by_event
            .iter()
            .any(|entry| entry.event_id == MESSAGE_ID),
        AppAction::LiveRoomReceiptsWindowReconciled {
            receipts_by_event, ..
        } => receipts_by_event
            .iter()
            .any(|entry| entry.event_id == MESSAGE_ID),
        _ => false,
    })
}

/// Absorbs actor events into the local row mirror until `predicate` holds.
async fn wait_for_actor_events(
    events: &mut broadcast::Receiver<CoreEvent>,
    items: &mut Vec<TimelineItem>,
    predicate: impl Fn(&[TimelineItem]) -> bool,
) -> Result<(), tokio::time::error::Elapsed> {
    tokio::time::timeout(Duration::from_secs(10), async {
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
            if predicate(items) {
                return;
            }
        }
    })
    .await
}

/// Reduces the forwarded batches until `predicate` holds for the state they
/// produce, returning the batch that satisfied it.
async fn wait_for_state(
    actions_rx: &mut mpsc::Receiver<Vec<AppAction>>,
    state: &mut AppState,
    predicate: impl Fn(&AppState) -> bool,
) -> Result<Vec<AppAction>, tokio::time::error::Elapsed> {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(actions) = actions_rx.recv().await {
            for action in &actions {
                reduce(state, action.clone());
            }
            if predicate(state) {
                return actions;
            }
        }
        panic!("the actor's publication channel closed");
    })
    .await
}

fn has_row(items: &[TimelineItem], event_id: &str) -> bool {
    items
        .iter()
        .any(|item| matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id))
}

#[tokio::test]
async fn a_member_rename_reaches_the_reader_list_and_the_row_tooltip() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!issue-2286:example.invalid");
    let viewer = client
        .user_id()
        .expect("the mock client is signed in")
        .to_owned();
    let bob = user_id!("@bob:example.invalid");
    // Member state events carry the factory sender; the renamed member is the
    // event's state key, which is what the profile change names.
    let factory = EventFactory::new().room(room_id);
    let joined = RoomMemberEventContent::new(MembershipState::Join);
    let room = server.sync_joined_room(&client, room_id).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_prev_batch("synthetic-before")
                .add_state_event(factory.member(&viewer).into_raw_sync_state())
                .add_state_event(
                    factory
                        .member(bob)
                        .display_name(OLD_NAME)
                        .into_raw_sync_state(),
                )
                .add_timeline_event(
                    factory
                        .text_msg("read by the renamed member")
                        .sender(&viewer)
                        .event_id(event_id!("$issue-2286-message:example.invalid"))
                        .into_raw_sync(),
                )
                // The member's read position is the message, and it does not
                // move when they rename themselves.
                .add_receipt(
                    factory
                        .read_receipts()
                        .add(
                            event_id!("$issue-2286-message:example.invalid"),
                            bob,
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                        )
                        .into_event(),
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
            user_id: viewer.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(viewer.to_string()), room_id.to_string());
    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, mut action_rx) = mpsc::channel(64);
    manager.action_tx = action_tx;
    // Forward the observable batches while keeping the actor's mailbox drained.
    let (published_tx, mut published_rx) = mpsc::channel(8);
    let drain = executor::spawn(async move {
        while let Some(actions) = action_rx.recv().await {
            let observable = observable_actions(actions);
            if !observable.is_empty() {
                let _ = published_tx.try_send(observable);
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

    let room_id_string = room_id.to_string();
    let mut items = Vec::new();
    let mut state = AppState {
        session: SessionState::Ready(session.info.clone()),
        ..AppState::default()
    };
    let outcome = async {
        wait_for_actor_events(&mut events, &mut items, |items| has_row(items, MESSAGE_ID)).await?;

        // The reader observation that published the message the member read.
        // The state it reduces is the reader list and the row tooltip read from.
        wait_for_state(&mut published_rx, &mut state, |state| {
            reader_display_name(state, &room_id_string).is_some()
        })
        .await?;
        assert_eq!(
            reader_display_name(&state, &room_id_string).as_deref(),
            Some(OLD_NAME),
            "precondition: the tooltip holds the name the receipt was observed with"
        );

        // Bob renames himself and reads nothing new. The homeserver reports the
        // member event as room state and as a timeline copy.
        server
            .mock_sync()
            .ok_and_run_with_response(&client, |builder| {
                builder.add_joined_room(
                    JoinedRoomBuilder::new(room_id)
                        .add_state_event(
                            factory
                                .member(bob)
                                .display_name(NEW_NAME)
                                .into_raw_sync_state(),
                        )
                        .add_timeline_event(
                            factory
                                .member(bob)
                                .prev_content(joined)
                                .display_name(NEW_NAME)
                                .event_id(event_id!("$issue-2286-profile:example.invalid"))
                                .into_raw_sync(),
                        ),
                );
            })
            .await;

        // The timeline shows the notice row, as it did in the report.
        wait_for_actor_events(&mut events, &mut items, |items| has_row(items, PROFILE_ID)).await?;
        let notice = items
            .iter()
            .find(|item| {
                matches!(&item.id, TimelineItemId::Event { event_id } if event_id == PROFILE_ID)
            })
            .expect("the rename notice row");
        assert_eq!(
            notice.notice_category,
            Some(TimelineNoticeCategory::Profile),
            "the published row is the profile notice the report shows"
        );

        // No receipt endpoint changed, so nothing but the republication can
        // carry the new name to the row readers.
        let published = wait_for_state(&mut published_rx, &mut state, |state| {
            state.profile.room_users[&room_id_string][bob.as_str()]
                .display_name
                .as_deref()
                == Some(NEW_NAME)
        })
        .await
        .expect("the rename republishes the member without a receipt move");
        assert!(
            !mentions_message(&published),
            "the rename reported no new receipt for the row under test"
        );
        assert_eq!(
            reader_display_name(&state, &room_id_string).as_deref(),
            Some(NEW_NAME),
            "the row tooltip follows the rename"
        );

        // A reader window opened now resolves the same member state.
        let mut window = crate::timeline::RawReceiptWindow {
            total_count: 1,
            start: 0,
            profiles: Vec::new(),
            owner: None,
            epoch: std::sync::Weak::new(),
            receipts: vec![LiveReadReceipt {
                user_id: bob.to_string(),
                display_name: None,
                original_display_label: String::new(),
                avatar: None,
                timestamp_ms: Some(1_000),
            }],
        };
        window.resolve_profiles(&state.profile, room_id.as_str(), None);
        assert_eq!(
            window.receipts[0].display_name.as_deref(),
            Some(NEW_NAME),
            "the reader list shows the current name"
        );

        // The local store was already current: the stale label was the app's
        // cached row, which is what the republication replaces.
        let stored = session
            .room_member_profiles_no_sync(room_id.as_str(), &[bob.to_string()])
            .await
            .expect("local member lookup");
        assert_eq!(stored[0].display_name.as_deref(), Some(NEW_NAME));
        Ok::<(), tokio::time::error::Elapsed>(())
    }
    .await;

    drop(actor);
    drain.abort();
    outcome.expect("a rename must reach the reader list without a new receipt");
}
