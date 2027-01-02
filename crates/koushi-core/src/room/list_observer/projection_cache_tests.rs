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

fn timeline_state_event(
    event_type: &str,
    state_key: &str,
    content: serde_json::Value,
) -> TimelineEvent {
    let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
        "type": event_type,
        "state_key": state_key,
        "sender": "@sender:example.invalid",
        "event_id": "$timeline-state:example.invalid",
        "origin_server_ts": 2,
        "content": content,
    }))
    .expect("raw timeline state event");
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
    assert!(
        invalidation
            .room_facts
            .get("!child:example.invalid")
            .is_some_and(|facts| facts == &BTreeSet::from([RoomListFact::SpaceRelations])),
        "a Space child change also invalidates the child room's parent-Space list"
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
    assert!(invalidation.space_relation_roots.contains(room));

    // Timeline state events (State::Before) are state updates, not messages.
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.timeline.events = vec![timeline_state_event(
        "m.room.join_rules",
        "",
        serde_json::json!({"join_rule": "public"}),
    )];
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    let facts = invalidation.room_facts.get(room).expect("room facts");
    assert!(facts.contains(&RoomListFact::Access));
    assert!(!facts.contains(&RoomListFact::LatestEvents));
    assert!(!facts.contains(&RoomListFact::Receipts));

    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.timeline.events = vec![timeline_state_event(
        "m.space.child",
        "!timeline-child:example.invalid",
        serde_json::json!({"via": ["example.invalid"]}),
    )];
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(
        invalidation
            .room_facts
            .get(room)
            .is_some_and(|facts| facts.contains(&RoomListFact::SpaceRelations))
    );
    assert!(
        invalidation
            .room_facts
            .get("!timeline-child:example.invalid")
            .is_some_and(|facts| facts.contains(&RoomListFact::SpaceRelations))
    );

    // Space parent changes invalidate the parent Space too.
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.space.parent",
        "!parent-space:example.invalid",
        serde_json::json!({"via": ["example.invalid"]}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(
        invalidation
            .room_facts
            .get(room)
            .is_some_and(|facts| facts.contains(&RoomListFact::SpaceRelations))
    );
    assert!(
        invalidation
            .room_facts
            .get("!parent-space:example.invalid")
            .is_some_and(|facts| facts.contains(&RoomListFact::SpaceRelations))
    );

    // Space join/leave and power-level changes resolve referencing rooms.
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(room);
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.room.power_levels",
        "",
        serde_json::json!({}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(invalidation.space_relation_roots.contains(room));
    let mut updates = RoomUpdates::default();
    let (id, _) = joined_update_for(room);
    updates
        .left
        .insert(id, matrix_sdk_base::sync::LeftRoomUpdate::default());
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert!(invalidation.space_relation_roots.contains(room));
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
    let mut projection_state =
        RoomListProjectionState::new(crate::room::normalization::present_latest_event_text);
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

    let mut full_state =
        RoomListProjectionState::new(crate::room::normalization::present_latest_event_text);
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
    let mut fresh_state =
        RoomListProjectionState::new(crate::room::normalization::present_latest_event_text);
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

#[tokio::test]
async fn live_observer_incremental_equivalence_covers_room_list_facts() {
    use matrix_sdk::{
        deserialized_responses::TimelineEvent,
        latest_events::LatestEventValue,
        ruma::{
            OwnedRoomId, OwnedUserId, RoomVersionId, event_id,
            events::{AnySyncTimelineEvent, direct::DirectEventContent},
            user_id,
        },
    };
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let changed = room_id!("!changed:example.invalid");
    let other = room_id!("!other:example.invalid");
    let space = room_id!("!space:example.invalid");
    let own = client.user_id().expect("own user").to_owned();
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(changed)
                    .add_state_event(
                        EventFactory::new()
                            .room(changed)
                            .sender(&own)
                            .room_name("Changed")
                            .into_raw_sync_state(),
                    )
                    .add_state_event(
                        EventFactory::new()
                            .room(changed)
                            .sender(&own)
                            .member(&own)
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
            builder.add_joined_room(
                JoinedRoomBuilder::new(space)
                    .add_state_event(
                        EventFactory::new()
                            .room(space)
                            .sender(&own)
                            .create(&own, RoomVersionId::V10)
                            .with_space_type()
                            .into_raw_sync_state(),
                    )
                    .add_state_event(
                        EventFactory::new()
                            .room(space)
                            .sender(&own)
                            .member(&own)
                            .into_raw_sync_state(),
                    )
                    .add_state_event(
                        EventFactory::new()
                            .room(space)
                            .sender(&own)
                            .room_name("Space")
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
    let mut direct_state = DirectClassificationState::from_targets(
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
    let mut state =
        RoomListProjectionState::new(crate::room::normalization::present_latest_event_text);
    let mut traced = RoomListTraceLedgers::default();
    let mut warm = RoomListProjectionInvalidation::default();
    warm.mark_full();
    let initial = entries(&client);
    let (_, initial_ack) = project_and_ack(
        &mut reconciliation,
        &session,
        &initial,
        &direct_state,
        &mut state,
        &warm,
        &mut traced,
        &mut action_rx,
        &action_tx,
        &event_tx,
        &room_tx,
        &known_room_ids,
        &known_dm_rooms,
        &authoritative,
        &diagnostics,
        21,
    )
    .await;
    assert!(matches!(
        initial_ack,
        RoomListReconcileAck::Reconciled { .. }
    ));
    state.reset_counters();

    macro_rules! assert_equivalent {
        ($label:expr, $invalidation:expr, $sequence:expr, $expected_rooms:expr, $expected_spaces:expr) => {{
            let invalidation = $invalidation;
            let current = entries(&client);
            let reads_before = koushi_sdk::persisted_event_read_diagnostics(&session)
                .await
                .expect("persisted read diagnostics");
            let (actions, ack) = project_and_ack(
                &mut reconciliation,
                &session,
                &current,
                &direct_state,
                &mut state,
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
                $sequence,
            )
            .await;
            assert!(
                matches!(ack, RoomListReconcileAck::Reconciled { .. }),
                "{}",
                $label
            );
            let reads_after = koushi_sdk::persisted_event_read_diagnostics(&session)
                .await
                .expect("persisted read diagnostics");
            assert_eq!(
                reads_after.chunk_body_opens, reads_before.chunk_body_opens,
                "{}: no persisted chunk opens",
                $label
            );
            assert_eq!(
                reads_after.body_bytes_decoded, reads_before.body_bytes_decoded,
                "{}: no persisted body bytes decoded",
                $label
            );
            let counters = state.counters();
            assert_eq!(
                counters.room_projections, $expected_rooms,
                "{}: room projections",
                $label
            );
            assert_eq!(
                counters.space_projections, $expected_spaces,
                "{}: space projections",
                $label
            );

            let mut full_state =
                RoomListProjectionState::new(crate::room::normalization::present_latest_event_text);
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
                &current,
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
                $sequence,
            )
            .await;
            assert!(matches!(full_ack, RoomListReconcileAck::Reconciled { .. }));
            assert_eq!(actions, full_actions, "{}", $label);
            state.reset_counters();
        }};
    }

    // 1. m.fully_read
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed).add_account_data(
                EventFactory::new().fully_read(event_id!("$read:example.invalid").to_owned()),
            ),
        )
        .await;
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(changed.as_str());
    update.account_data = vec![raw_account_data(
        "m.fully_read",
        serde_json::json!({"event_id": "$read:example.invalid"}),
    )];
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert_equivalent!("m.fully_read", invalidation, 22, 1, 0);

    // 2. m.tag order
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed).add_account_data(EventFactory::new().tag(
                matrix_sdk::ruma::events::tag::Tags::from([(
                    matrix_sdk::ruma::events::tag::TagName::Favorite,
                    matrix_sdk::ruma::events::tag::TagInfo::new(),
                )]),
            )),
        )
        .await;
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(changed.as_str());
    update.account_data = vec![raw_account_data(
        "m.tag",
        serde_json::json!({"tags": {"m.favourite": {"order": 0.5}}}),
    )];
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert_equivalent!("m.tag order", invalidation, 23, 1, 0);

    // 3. m.room.join_rules
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed).add_state_event(
                EventFactory::new()
                    .room(changed)
                    .sender(&own)
                    .room_join_rules(matrix_sdk::ruma::events::room::join_rules::JoinRule::Public)
                    .into_raw_sync_state(),
            ),
        )
        .await;
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(changed.as_str());
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.room.join_rules",
        "",
        serde_json::json!({"join_rule": "public"}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert_equivalent!("m.room.join_rules", invalidation, 24, 0, 0);

    // 4. membership
    let dm_target = user_id!("@dm-target:example.invalid");
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed).add_state_event(
                EventFactory::new()
                    .room(changed)
                    .sender(&own)
                    .member(dm_target)
                    .display_name("DM Target")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(changed.as_str());
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.room.member",
        dm_target.as_str(),
        serde_json::json!({"membership": "join", "displayname": "DM Target"}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert_equivalent!("membership", invalidation, 25, 1, 0);

    // 5. direct targets
    let mut content = DirectEventContent::default();
    content.insert(
        matrix_sdk::ruma::events::direct::OwnedDirectUserIdentifier::from(
            OwnedUserId::try_from(dm_target.as_str()).unwrap(),
        ),
        vec![OwnedRoomId::try_from(changed.as_str()).unwrap()],
    );
    assert!(
        direct_state.replace_targets(koushi_sdk::direct_account_data_targets_by_room(&content))
    );
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_global(RoomListFact::DirectTargets);
    assert_equivalent!("direct targets", invalidation, 26, 0, 0);

    // 6a. A lone m.space.child updates the Space and invalidates the child
    // room's parent-Space fact even when no m.space.parent arrives with it.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(space).add_state_event(raw_state(
                "m.space.child",
                other.as_str(),
                serde_json::json!({"via": ["example.invalid"]}),
            )),
        )
        .await;
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(space.as_str());
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.space.child",
        other.as_str(),
        serde_json::json!({"via": ["example.invalid"]}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert_equivalent!("lone m.space.child", invalidation, 27, 0, 1);

    // 6b. The reciprocal m.space.parent updates the child room.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(other).add_state_event(raw_state(
                "m.space.parent",
                space.as_str(),
                serde_json::json!({"via": ["example.invalid"]}),
            )),
        )
        .await;
    let mut updates = RoomUpdates::default();
    let (id, mut update) = joined_update_for(other.as_str());
    update.state = matrix_sdk_base::sync::State::Before(vec![raw_state(
        "m.space.parent",
        space.as_str(),
        serde_json::json!({"via": ["example.invalid"]}),
    )]);
    updates.joined.insert(id, update);
    let mut invalidation = RoomListProjectionInvalidation::default();
    observe_room_updates(&updates, &mut invalidation);
    assert_equivalent!("m.space.parent", invalidation, 28, 1, 0);

    // 7. push rules
    let rules: matrix_sdk::ruma::push::Ruleset = serde_json::from_value(serde_json::json!({
        "override": [{
            "rule_id": changed.as_str(),
            "default": false,
            "enabled": true,
            "conditions": [{"kind":"event_match","key":"room_id","pattern": changed.as_str()}],
            "actions": []
        }]
    }))
    .unwrap();
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_global_account_data(EventFactory::new().push_rules(rules));
        })
        .await;
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_global(RoomListFact::NotificationRules);
    assert_equivalent!("push rules", invalidation, 29, 0, 0);

    // 8. latest event UTD decryption and redaction
    let changed_room = client.get_room(changed).expect("changed room");
    let utd_raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
        "type": "m.room.encrypted",
        "event_id": "$utd:example.invalid",
        "sender": dm_target.as_str(),
        "origin_server_ts": 10,
        "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"}
    }))
    .unwrap();
    changed_room
        .update_room_info(|mut info| {
            info.set_latest_event(LatestEventValue::Remote(TimelineEvent::from_utd(
                utd_raw,
                matrix_sdk::deserialized_responses::UnableToDecryptInfo {
                    session_id: None,
                    reason: matrix_sdk::deserialized_responses::UnableToDecryptReason::Unknown,
                },
            )));
            (
                info,
                matrix_sdk_base::RoomInfoNotableUpdateReasons::LATEST_EVENT,
            )
        })
        .await;
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(changed.as_str(), RoomListFact::LatestEvents);
    assert_equivalent!("latest event UTD", invalidation, 30, 1, 0);

    let plain_raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
        "type": "m.room.message",
        "event_id": "$utd:example.invalid",
        "sender": dm_target.as_str(),
        "origin_server_ts": 10,
        "content": {"msgtype": "m.text", "body": "decrypted"}
    }))
    .unwrap();
    changed_room
        .update_room_info(|mut info| {
            info.set_latest_event(LatestEventValue::Remote(TimelineEvent::from_plaintext(
                plain_raw,
            )));
            (
                info,
                matrix_sdk_base::RoomInfoNotableUpdateReasons::LATEST_EVENT,
            )
        })
        .await;
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(changed.as_str(), RoomListFact::LatestEvents);
    assert_equivalent!("latest event decrypted", invalidation, 31, 1, 0);

    let redacted_raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(serde_json::json!({
        "type": "m.room.message",
        "event_id": "$utd:example.invalid",
        "sender": dm_target.as_str(),
        "origin_server_ts": 10,
        "content": {"msgtype": "m.text", "body": "decrypted"},
        "unsigned": {"redacted_because": {"type": "m.room.redaction"}}
    }))
    .unwrap();
    changed_room
        .update_room_info(|mut info| {
            info.set_latest_event(LatestEventValue::Remote(TimelineEvent::from_plaintext(
                redacted_raw,
            )));
            (
                info,
                matrix_sdk_base::RoomInfoNotableUpdateReasons::LATEST_EVENT,
            )
        })
        .await;
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(changed.as_str(), RoomListFact::LatestEvents);
    assert_equivalent!("latest event redacted", invalidation, 32, 1, 0);

    // 9. lag/reset rebuilds all current entries.
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
    let current = entries(&client);
    let (actions, ack) = project_and_ack(
        &mut reconciliation,
        &session,
        &current,
        &direct_state,
        &mut state,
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
        32,
    )
    .await;
    assert!(matches!(ack, RoomListReconcileAck::Reconciled { .. }));
    assert!(state.counters().room_projections >= 1);
    assert!(state.counters().space_projections >= 1);
    let mut fresh_state =
        RoomListProjectionState::new(crate::room::normalization::present_latest_event_text);
    let mut fresh_traced = RoomListTraceLedgers::default();
    let mut fresh_invalidation = RoomListProjectionInvalidation::default();
    fresh_invalidation.mark_full();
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
        &current,
        &direct_state,
        &mut fresh_state,
        &fresh_invalidation,
        &mut fresh_traced,
        &mut fresh_action_rx,
        &fresh_action_tx,
        &fresh_event_tx,
        &fresh_room_tx,
        &fresh_known_room_ids,
        &fresh_known_dm_rooms,
        &fresh_authoritative,
        &diagnostics,
        32,
    )
    .await;
    assert_eq!(actions, fresh_actions, "lag/reset");
}
