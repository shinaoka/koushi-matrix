use super::{
    LiveRoomListReconciliation, RoomListTraceLedgers, observe_room_updates,
    project_live_entries_and_ack_if_reconciled,
};
use crate::direct_message_classification::{DirectAccountDataSource, DirectClassificationState};
use crate::room::actor::RoomListReconcileAck;
use koushi_sdk::{
    MatrixClientSession, RoomListFact, RoomListProjectionInvalidation, RoomListProjectionState,
};
use koushi_state::{AppAction, RoomListSource, SessionInfo};
use matrix_sdk::{
    deserialized_responses::TimelineEvent,
    ruma::{
        events::{
            AnyRoomAccountDataEvent, AnySyncEphemeralRoomEvent, AnySyncStateEvent,
            AnySyncTimelineEvent,
        },
        room_id,
        serde::Raw,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::sync::{JoinedRoomUpdate, RoomUpdates};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use std::{
    collections::BTreeSet,
    sync::{Arc, RwLock, atomic::AtomicBool},
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, oneshot};

fn raw_state(
    event_type: &str,
    state_key: &str,
    content: serde_json::Value,
) -> Raw<AnySyncStateEvent> {
    serde_json::from_value(serde_json::json!({
        "type": event_type,
        "state_key": state_key,
        "sender": "@sender:example.invalid",
        "event_id": "$state:example.invalid",
        "origin_server_ts": 1,
        "content": content,
    }))
    .expect("raw state event")
}

fn raw_account_data(event_type: &str, content: serde_json::Value) -> Raw<AnyRoomAccountDataEvent> {
    serde_json::from_value(serde_json::json!({
        "type": event_type,
        "content": content,
    }))
    .expect("raw account data")
}

fn raw_ephemeral(event_type: &str, content: serde_json::Value) -> Raw<AnySyncEphemeralRoomEvent> {
    serde_json::from_value(serde_json::json!({
        "type": event_type,
        "content": content,
    }))
    .expect("raw ephemeral event")
}

fn timeline_event(event_type: &str, content: serde_json::Value) -> TimelineEvent {
    let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
        "type": event_type,
        "sender": "@sender:example.invalid",
        "event_id": "$timeline:example.invalid",
        "origin_server_ts": 2,
        "content": content,
    }))
    .expect("raw timeline event");
    TimelineEvent::from_plaintext(raw)
}

fn joined_update_for(room_id: &str) -> (matrix_sdk::ruma::OwnedRoomId, JoinedRoomUpdate) {
    (
        matrix_sdk::ruma::OwnedRoomId::try_from(room_id).expect("room id"),
        JoinedRoomUpdate::default(),
    )
}

#[test]
fn room_updates_name_each_projection_fact_explicitly() {
    let room = "!facts:example.invalid";

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.room.member",
        "@alice:example.invalid",
        serde_json::json!({"membership": "join"}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    let facts = invalidation.room_facts.get(room).expect("room facts");
    assert!(facts.contains(&RoomListFact::Membership));
    assert!(facts.contains(&RoomListFact::Profiles));
    assert!(!facts.contains(&RoomListFact::Receipts));

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.space.child",
        "!child:example.invalid",
        serde_json::json!({"via": ["example.invalid"]}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(
        invalidation
            .room_facts
            .get(room)
            .is_some_and(|facts| facts == &BTreeSet::from([RoomListFact::SpaceRelations]))
    );

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.room.join_rules",
        "",
        serde_json::json!({"join_rule": "public"}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(
        invalidation
            .room_facts
            .get(room)
            .is_some_and(|facts| facts == &BTreeSet::from([RoomListFact::Access]))
    );

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.account_data = vec![
        raw_account_data(
            "m.fully_read",
            serde_json::json!({"event_id": "$e:example.invalid"}),
        ),
        raw_account_data("m.space_order", serde_json::json!({"order": "a"})),
    ];
    update.ephemeral = vec![raw_ephemeral("m.receipt", serde_json::json!({}))];
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    let facts = invalidation.room_facts.get(room).expect("room facts");
    assert!(facts.contains(&RoomListFact::Receipts));
    assert!(facts.contains(&RoomListFact::SpaceOrder));

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.timeline.events = vec![timeline_event(
        "m.room.message",
        serde_json::json!({"msgtype": "m.text", "body": "hello"}),
    )];
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    let facts = invalidation.room_facts.get(room).expect("room facts");
    assert!(facts.contains(&RoomListFact::LatestEvents));
    assert!(facts.contains(&RoomListFact::Receipts));

    let mut updates = RoomUpdates::default();
    let (id, _) = joined_update_for(room);
    updates
        .invited
        .insert(id, matrix_sdk_base::sync::InvitedRoomUpdate::default());
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    let facts = invalidation.room_facts.get(room).expect("room facts");
    assert!(facts.contains(&RoomListFact::Membership));
    assert!(facts.contains(&RoomListFact::LatestEvents));

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.room.create",
        "",
        serde_json::json!({"creator": "@sender:example.invalid", "room_version": "10"}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(invalidation.global_facts.contains(&RoomListFact::Access));
}

#[allow(clippy::too_many_arguments)]
async fn project_and_ack(
    reconciliation: &mut LiveRoomListReconciliation,
    session: &MatrixClientSession,
    current: &eyeball_im::Vector<matrix_sdk_ui::room_list_service::RoomListItem>,
    direct_state: &DirectClassificationState,
    projection_state: &mut RoomListProjectionState,
    invalidation: &RoomListProjectionInvalidation,
    traced: &mut RoomListTraceLedgers,
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    event_tx: &broadcast::Sender<koushi_protocol::event::CoreEvent>,
    room_tx: &mpsc::Sender<crate::room::actor::RoomMessage>,
    known_room_ids: &Arc<RwLock<BTreeSet<String>>>,
    known_dm_rooms: &Arc<RwLock<Vec<koushi_state::RoomSummary>>>,
    authoritative: &Arc<AtomicBool>,
    diagnostics: &crate::SlidingSyncDiagnostics,
    sequence: u64,
) -> (Vec<AppAction>, RoomListReconcileAck) {
    reconciliation.report_maximum(Some(current.len() as u32));
    reconciliation.report_range_fully_loaded(true);
    let (ack_tx, ack_rx) = oneshot::channel();
    reconciliation.begin(7, sequence, ack_tx);
    project_live_entries_and_ack_if_reconciled(
        reconciliation,
        session,
        current,
        direct_state,
        known_room_ids,
        known_dm_rooms,
        room_tx,
        action_tx,
        event_tx,
        1,
        RoomListSource::Live,
        authoritative,
        diagnostics,
        None,
        projection_state,
        invalidation,
        traced,
    )
    .await;
    let actions = tokio::time::timeout(Duration::from_secs(1), action_rx.recv())
        .await
        .expect("projection action")
        .expect("action channel");
    let ack = tokio::time::timeout(Duration::from_secs(1), ack_rx)
        .await
        .expect("reconcile ack")
        .expect("ack channel");
    (actions, ack)
}

#[tokio::test]
async fn localized_projection_matches_full_recomputation_and_acknowledges() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let changed = room_id!("!changed:example.invalid");
    let other = room_id!("!other:example.invalid");
    let own = client.user_id().expect("own user").to_owned();
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(changed).add_state_event(
                    EventFactory::new()
                        .room(changed)
                        .sender(&own)
                        .room_name("Changed")
                        .into_raw_sync_state(),
                ),
            );
            builder.add_joined_room(
                JoinedRoomBuilder::new(other).add_state_event(
                    EventFactory::new()
                        .room(other)
                        .sender(&own)
                        .room_name("Other")
                        .into_raw_sync_state(),
                ),
            );
        })
        .await;
    let session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        SessionInfo {
            homeserver: server.uri(),
            user_id: "@observer:example.invalid".to_owned(),
            device_id: "OBSERVER".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let direct_state = DirectClassificationState::from_targets(
        koushi_sdk::MatrixDirectTargetsByRoom::new(),
        DirectAccountDataSource::LocalStore,
    );
    let entries = |client: &matrix_sdk::Client| {
        let mut rooms = client.joined_rooms();
        rooms.sort_by_key(|room| room.room_id().to_string());
        eyeball_im::Vector::from_iter(
            rooms
                .into_iter()
                .map(matrix_sdk_ui::room_list_service::RoomListItem::from),
        )
    };
    let (action_tx, mut action_rx) = mpsc::channel(8);
    let (event_tx, _event_rx) = broadcast::channel(8);
    let (room_tx, _room_rx) = mpsc::channel(8);
    let known_room_ids = Arc::new(RwLock::new(BTreeSet::new()));
    let known_dm_rooms = Arc::new(RwLock::new(Vec::new()));
    let authoritative = Arc::new(AtomicBool::new(false));
    let diagnostics = crate::SlidingSyncDiagnostics::default();
    let mut reconciliation = LiveRoomListReconciliation::default();
    let mut projection_state = RoomListProjectionState::new();
    let mut traced = RoomListTraceLedgers::default();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
    let initial_current = entries(&client);
    let (_, initial_ack) = project_and_ack(
        &mut reconciliation,
        &session,
        &initial_current,
        &direct_state,
        &mut projection_state,
        &invalidation,
        &mut traced,
        &mut action_rx,
        &action_tx,
        &event_tx,
        &room_tx,
        &known_room_ids,
        &known_dm_rooms,
        &authoritative,
        &diagnostics,
        11,
    )
    .await;
    assert!(matches!(
        initial_ack,
        RoomListReconcileAck::Reconciled {
            backend_generation: 7,
            response_sequence: 11,
            ..
        }
    ));

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed).add_state_event(
                EventFactory::new()
                    .room(changed)
                    .sender(&own)
                    .room_name("Changed again")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    let changed_current = entries(&client);
    let reads_before = koushi_sdk::persisted_event_read_diagnostics(&session)
        .await
        .expect("persisted read diagnostics");
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.observed_rooms.insert(changed.to_string());
    let (incremental_actions, incremental_ack) = project_and_ack(
        &mut reconciliation,
        &session,
        &changed_current,
        &direct_state,
        &mut projection_state,
        &invalidation,
        &mut traced,
        &mut action_rx,
        &action_tx,
        &event_tx,
        &room_tx,
        &known_room_ids,
        &known_dm_rooms,
        &authoritative,
        &diagnostics,
        12,
    )
    .await;
    assert!(matches!(
        incremental_ack,
        RoomListReconcileAck::Reconciled {
            backend_generation: 7,
            response_sequence: 12,
            ..
        }
    ));
    let reads_after = koushi_sdk::persisted_event_read_diagnostics(&session)
        .await
        .expect("persisted read diagnostics");
    assert_eq!(
        reads_after.chunk_body_opens, reads_before.chunk_body_opens,
        "room-list projection must not open persisted event chunks"
    );
    assert_eq!(
        reads_after.body_bytes_decoded, reads_before.body_bytes_decoded,
        "room-list projection must not decode persisted event bytes"
    );

    let mut full_state = RoomListProjectionState::new();
    let mut full_traced = RoomListTraceLedgers::default();
    let mut full_invalidation = RoomListProjectionInvalidation::default();
    full_invalidation.mark_full();
    let mut full_reconciliation = LiveRoomListReconciliation::default();
    let (full_action_tx, mut full_action_rx) = mpsc::channel(8);
    let (full_event_tx, _full_event_rx) = broadcast::channel(8);
    let (full_room_tx, _full_room_rx) = mpsc::channel(8);
    let full_known_room_ids = Arc::new(RwLock::new(BTreeSet::new()));
    let full_known_dm_rooms = Arc::new(RwLock::new(Vec::new()));
    let full_authoritative = Arc::new(AtomicBool::new(false));
    let (full_actions, full_ack) = project_and_ack(
        &mut full_reconciliation,
        &session,
        &changed_current,
        &direct_state,
        &mut full_state,
        &full_invalidation,
        &mut full_traced,
        &mut full_action_rx,
        &full_action_tx,
        &full_event_tx,
        &full_room_tx,
        &full_known_room_ids,
        &full_known_dm_rooms,
        &full_authoritative,
        &diagnostics,
        13,
    )
    .await;
    assert!(matches!(full_ack, RoomListReconcileAck::Reconciled { .. }));
    assert_eq!(incremental_actions, full_actions);

    // Lag/reset (full invalidation) still matches a fresh full recomputation.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(other).add_state_event(
                EventFactory::new()
                    .room(other)
                    .sender(&own)
                    .room_name("Other again")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    let reset_current = entries(&client);
    let mut reset_invalidation = RoomListProjectionInvalidation::default();
    reset_invalidation.mark_full();
    let (reset_actions, reset_ack) = project_and_ack(
        &mut reconciliation,
        &session,
        &reset_current,
        &direct_state,
        &mut projection_state,
        &reset_invalidation,
        &mut traced,
        &mut action_rx,
        &action_tx,
        &event_tx,
        &room_tx,
        &known_room_ids,
        &known_dm_rooms,
        &authoritative,
        &diagnostics,
        14,
    )
    .await;
    assert!(matches!(reset_ack, RoomListReconcileAck::Reconciled { .. }));
    let mut fresh_state = RoomListProjectionState::new();
    let mut fresh_traced = RoomListTraceLedgers::default();
    let mut fresh_reconciliation = LiveRoomListReconciliation::default();
    let (fresh_action_tx, mut fresh_action_rx) = mpsc::channel(8);
    let (fresh_event_tx, _fresh_event_rx) = broadcast::channel(8);
    let (fresh_room_tx, _fresh_room_rx) = mpsc::channel(8);
    let fresh_known_room_ids = Arc::new(RwLock::new(BTreeSet::new()));
    let fresh_known_dm_rooms = Arc::new(RwLock::new(Vec::new()));
    let fresh_authoritative = Arc::new(AtomicBool::new(false));
    let (fresh_actions, _) = project_and_ack(
        &mut fresh_reconciliation,
        &session,
        &reset_current,
        &direct_state,
        &mut fresh_state,
        &full_invalidation,
        &mut fresh_traced,
        &mut fresh_action_rx,
        &fresh_action_tx,
        &fresh_event_tx,
        &fresh_room_tx,
        &fresh_known_room_ids,
        &fresh_known_dm_rooms,
        &fresh_authoritative,
        &diagnostics,
        15,
    )
    .await;
    assert_eq!(reset_actions, fresh_actions);
}
