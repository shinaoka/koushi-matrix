use super::{
    MatrixDirectTargetsByRoom, RoomListFact, RoomListProjectionCounters,
    RoomListProjectionInvalidation, RoomListProjectionState, SdkUnreadTraceLedger,
};
use matrix_sdk::{
    Client, Room,
    ruma::{OwnedRoomId, RoomVersionId, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{InvitedRoomBuilder, JoinedRoomBuilder, event_factory::EventFactory};

fn synthetic_room(index: usize) -> OwnedRoomId {
    OwnedRoomId::try_from(format!("!unrelated{index}:example.invalid")).unwrap()
}

fn space_member(index: usize) -> matrix_sdk::ruma::OwnedUserId {
    matrix_sdk::ruma::OwnedUserId::try_from(format!("@space-member{index}:example.invalid"))
        .unwrap()
}

async fn build_client(
    count: usize,
    space_members: usize,
    with_dm: bool,
) -> (MatrixMockServer, Client) {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let own = client.user_id().expect("own user").to_owned();
    let changed_id = room_id!("!changed:example.invalid");
    let dm_id = room_id!("!dm:example.invalid");
    let space_id = room_id!("!space:example.invalid");
    let dm_target = user_id!("@dm-target:example.invalid");

    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(changed_id).add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_name("Changed")
                        .into_raw_sync_state(),
                ),
            );
            if with_dm {
                builder.add_joined_room(
                    JoinedRoomBuilder::new(dm_id)
                        .add_state_event(
                            EventFactory::new()
                                .room(dm_id)
                                .sender(&own)
                                .member(dm_target)
                                .display_name("DM Target")
                                .into_raw_sync_state(),
                        )
                        .add_state_event(
                            EventFactory::new()
                                .room(dm_id)
                                .sender(&own)
                                .room_name("DM")
                                .into_raw_sync_state(),
                        ),
                );
            }
            let mut space_builder = JoinedRoomBuilder::new(space_id)
                .add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .create(&own, RoomVersionId::V10)
                        .with_space_type()
                        .into_raw_sync_state(),
                )
                .add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .sender(&own)
                        .member(&own)
                        .into_raw_sync_state(),
                )
                .add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .sender(&own)
                        .room_name("Space")
                        .into_raw_sync_state(),
                );
            for index in 0..space_members {
                space_builder = space_builder.add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .sender(&own)
                        .member(space_member(index))
                        .display_name(format!("Member {index}"))
                        .into_raw_sync_state(),
                );
            }
            builder.add_joined_room(space_builder);
            for index in 0..count {
                let room_id = synthetic_room(index);
                builder.add_joined_room(
                    JoinedRoomBuilder::new(&room_id).add_state_event(
                        EventFactory::new()
                            .room(&room_id)
                            .sender(&own)
                            .room_name(format!("Unrelated {index}"))
                            .into_raw_sync_state(),
                    ),
                );
            }
        })
        .await;
    (server, client)
}

fn ordered_joined(client: &Client) -> Vec<Room> {
    let mut rooms = client.joined_rooms();
    rooms.sort_by_key(|room| room.room_id().to_string());
    rooms
}

fn direct_targets(with_dm: bool) -> MatrixDirectTargetsByRoom {
    if with_dm {
        MatrixDirectTargetsByRoom::from([(
            "!dm:example.invalid".to_owned(),
            vec!["@dm-target:example.invalid".to_owned()],
        )])
    } else {
        MatrixDirectTargetsByRoom::new()
    }
}

fn delta(
    before: RoomListProjectionCounters,
    after: RoomListProjectionCounters,
) -> RoomListProjectionCounters {
    RoomListProjectionCounters {
        room_projections: after.room_projections - before.room_projections,
        space_projections: after.space_projections - before.space_projections,
        invite_projections: after.invite_projections - before.invite_projections,
        access_projections: after.access_projections - before.access_projections,
        membership_enumerations: after.membership_enumerations - before.membership_enumerations,
        profile_lookups: after.profile_lookups - before.profile_lookups,
        receipt_reads: after.receipt_reads - before.receipt_reads,
        state_reads: after.state_reads - before.state_reads,
    }
}

async fn full_projection(
    joined: Vec<Room>,
    invited: Vec<Room>,
    direct: &MatrixDirectTargetsByRoom,
) -> (
    super::MatrixRoomListSnapshot,
    std::collections::BTreeMap<String, super::MatrixRoomAccessFacts>,
) {
    let mut state = RoomListProjectionState::new(crate::MatrixLatestEventText::withheld);
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
    let result = state
        .project(
            joined,
            invited,
            Some(direct),
            &invalidation,
            &mut SdkUnreadTraceLedger::default(),
        )
        .await;
    (result.snapshot, result.access_facts)
}

#[tokio::test]
async fn duplicate_and_reorder_do_no_sdk_work_and_space_membership_is_localized() {
    for (count, space_members) in [(10, 1000), (1000, 10), (100, 100)] {
        let (server, client) = build_client(count, space_members, true).await;
        let space_id = room_id!("!space:example.invalid");
        let own = client.user_id().expect("own user").to_owned();
        let direct = direct_targets(true);
        let mut state = RoomListProjectionState::new(crate::MatrixLatestEventText::withheld);
        let mut ledger = SdkUnreadTraceLedger::default();
        let mut invalidation = RoomListProjectionInvalidation::default();
        invalidation.mark_full();
        state
            .project(
                ordered_joined(&client),
                Vec::new(),
                Some(&direct),
                &invalidation,
                &mut ledger,
            )
            .await;
        state.reset_counters();
        let before = RoomListProjectionCounters::default();

        // The same observed Set with an unchanged signature is a proven duplicate.
        let mut invalidation = RoomListProjectionInvalidation::default();
        invalidation
            .observed_rooms
            .insert("!changed:example.invalid".to_owned());
        state
            .project(
                ordered_joined(&client),
                Vec::new(),
                Some(&direct),
                &invalidation,
                &mut ledger,
            )
            .await;
        assert_eq!(
            delta(before, state.counters()),
            RoomListProjectionCounters::default(),
            "count={count}, space_members={space_members}: a duplicate Set must do no SDK work"
        );

        // A pure reorder changes no room or Space facts.
        let mut reordered = ordered_joined(&client);
        reordered.reverse();
        let mut invalidation = RoomListProjectionInvalidation::default();
        for room in &reordered {
            invalidation
                .observed_rooms
                .insert(room.room_id().to_string());
        }
        state.reset_counters();
        let reordered_result = state
            .project(
                reordered.clone(),
                Vec::new(),
                Some(&direct),
                &invalidation,
                &mut ledger,
            )
            .await;
        assert_eq!(
            delta(before, state.counters()),
            RoomListProjectionCounters::default(),
            "count={count}, space_members={space_members}: a pure reorder must not project any room or enumerate members"
        );
        assert_eq!(
            reordered_result
                .snapshot
                .rooms
                .iter()
                .map(|room| room.room_id.clone())
                .collect::<Vec<_>>(),
            reordered
                .iter()
                .filter(|room| !room.is_space())
                .map(|room| room.room_id().to_string())
                .collect::<Vec<_>>()
        );

        // A real Space member change re-enumerates only that Space.
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(space_id).add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .sender(&own)
                        .member(space_member(space_members))
                        .display_name("Late member")
                        .into_raw_sync_state(),
                ),
            )
            .await;
        let mut invalidation = RoomListProjectionInvalidation::default();
        invalidation.invalidate_room(space_id.as_str(), RoomListFact::Membership);
        state.reset_counters();
        let _ = state
            .project(
                ordered_joined(&client),
                Vec::new(),
                Some(&direct),
                &invalidation,
                &mut ledger,
            )
            .await;
        let counters = state.counters();
        assert_eq!(counters.room_projections, 0, "count={count}");
        assert_eq!(counters.space_projections, 1, "count={count}");
        assert_eq!(counters.membership_enumerations, 1, "count={count}");
        assert_eq!(counters.receipt_reads, 0, "count={count}");
        assert_eq!(counters.profile_lookups, 0, "count={count}");
    }
}

#[tokio::test]
async fn localized_room_change_projects_only_that_room_for_varying_counts() {
    for (count, space_members) in [(10, 1000), (1000, 10), (100, 100)] {
        let (server, client) = build_client(count, space_members, true).await;
        let changed_id = room_id!("!changed:example.invalid");
        let own = client.user_id().expect("own user").to_owned();
        let direct = direct_targets(true);
        let mut state = RoomListProjectionState::new(crate::MatrixLatestEventText::withheld);
        let mut ledger = SdkUnreadTraceLedger::default();
        let mut invalidation = RoomListProjectionInvalidation::default();
        invalidation.mark_full();
        state
            .project(
                ordered_joined(&client),
                Vec::new(),
                Some(&direct),
                &invalidation,
                &mut ledger,
            )
            .await;
        state.reset_counters();

        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(changed_id).add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_name("Changed again")
                        .into_raw_sync_state(),
                ),
            )
            .await;
        let mut invalidation = RoomListProjectionInvalidation::default();
        invalidation.observed_rooms.insert(changed_id.to_string());
        // The matching base update for the same change is combined into the
        // same wake and must not cause a second room projection.
        invalidation.invalidate_room(changed_id.as_str(), RoomListFact::Profiles);
        state
            .project(
                ordered_joined(&client),
                Vec::new(),
                Some(&direct),
                &invalidation,
                &mut ledger,
            )
            .await;
        let counters = state.counters();
        assert_eq!(counters.room_projections, 1, "count={count}");
        assert_eq!(counters.space_projections, 0, "count={count}");
        assert_eq!(counters.membership_enumerations, 0, "count={count}");
        assert_eq!(counters.profile_lookups, 0, "count={count}");
        assert_eq!(
            counters.receipt_reads, 0,
            "count={count}: a rename does not touch the receipts"
        );
        assert_eq!(counters.invite_projections, 0, "count={count}");
    }
}

#[tokio::test]
async fn incremental_projection_matches_full_recomputation_for_each_invalidation_kind() {
    let (server, client) = build_client(2, 2, true).await;
    let own = client.user_id().expect("own user").to_owned();
    let room_a = room_id!("!room-a:example.invalid");
    let room_b = room_id!("!room-b:example.invalid");
    let dm_id = room_id!("!dm:example.invalid");
    let invite_id = room_id!("!invite:example.invalid");
    let dm_target = user_id!("@dm-target:example.invalid");

    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_a).add_state_event(
                    EventFactory::new()
                        .room(room_a)
                        .sender(&own)
                        .room_name("Room A")
                        .into_raw_sync_state(),
                ),
            );
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_b).add_state_event(
                    EventFactory::new()
                        .room(room_b)
                        .sender(&own)
                        .room_name("Room B")
                        .into_raw_sync_state(),
                ),
            );
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_b).add_state_event(
                    EventFactory::new()
                        .room(room_b)
                        .sender(&own)
                        .member(dm_target)
                        .display_name("DM Target")
                        .into_raw_sync_state(),
                ),
            );
        })
        .await;
    // Replace the accidental joined invite id with a real invite.
    let invite_name = EventFactory::new()
        .room(invite_id)
        .sender(&own)
        .room_name("Invite");
    server
        .sync_room(
            &client,
            InvitedRoomBuilder::new(invite_id).add_state_event(invite_name),
        )
        .await;

    let direct = direct_targets(true);
    let mut state = RoomListProjectionState::new(crate::MatrixLatestEventText::withheld);
    let mut ledger = SdkUnreadTraceLedger::default();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
    state
        .project(
            ordered_joined(&client),
            client.invited_rooms(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;

    // 1. Real membership change in one room.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_a).add_state_event(
                EventFactory::new()
                    .room(room_a)
                    .sender(&own)
                    .member(dm_target)
                    .display_name("New Member")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(room_a.as_str(), RoomListFact::Membership);
    invalidation.invalidate_room(room_a.as_str(), RoomListFact::Profiles);
    let incremental = state
        .project(
            ordered_joined(&client),
            client.invited_rooms(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let (expected_snapshot, expected_access) =
        full_projection(ordered_joined(&client), client.invited_rooms(), &direct).await;
    assert_eq!(incremental.snapshot, expected_snapshot);
    assert_eq!(incremental.access_facts, expected_access);
    let counters = state.counters();
    assert_eq!(counters.room_projections, 1);
    assert_eq!(counters.space_projections, 0);
    assert_eq!(counters.membership_enumerations, 0);

    // 2. Direct-target change moves the DM classification to another room.
    let mut moved_direct = MatrixDirectTargetsByRoom::new();
    moved_direct.insert(room_b.to_string(), vec![dm_target.to_string()]);
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_global(RoomListFact::DirectTargets);
    let incremental = state
        .project(
            ordered_joined(&client),
            client.invited_rooms(),
            Some(&moved_direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let (expected_snapshot, expected_access) = full_projection(
        ordered_joined(&client),
        client.invited_rooms(),
        &moved_direct,
    )
    .await;
    assert_eq!(incremental.snapshot, expected_snapshot);
    assert_eq!(incremental.access_facts, expected_access);
    let counters = state.counters();
    assert_eq!(counters.room_projections, 0);
    assert_eq!(counters.space_projections, 0);
    assert_eq!(counters.membership_enumerations, 0);
    assert_eq!(counters.receipt_reads, 0);

    // 3. Push-rule change updates only notification modes.
    let rules: matrix_sdk::ruma::push::Ruleset = serde_json::from_value(serde_json::json!({
        "override": [{
            "rule_id": dm_id,
            "default": false,
            "enabled": true,
            "conditions": [{"kind":"event_match","key":"room_id","pattern": dm_id}],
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
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_global(RoomListFact::NotificationRules);
    let incremental = state
        .project(
            ordered_joined(&client),
            client.invited_rooms(),
            Some(&moved_direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let (expected_snapshot, expected_access) = full_projection(
        ordered_joined(&client),
        client.invited_rooms(),
        &moved_direct,
    )
    .await;
    assert_eq!(incremental.snapshot, expected_snapshot);
    assert_eq!(incremental.access_facts, expected_access);
    assert_eq!(
        incremental
            .snapshot
            .room_notification_modes
            .get(dm_id.as_str()),
        Some(&koushi_state::RoomNotificationMode::Mute)
    );
    let counters = state.counters();
    assert_eq!(counters.room_projections, 0);
    assert_eq!(counters.space_projections, 0);
    assert_eq!(counters.membership_enumerations, 0);
    assert_eq!(counters.profile_lookups, 0);
    assert_eq!(counters.receipt_reads, 0);

    // 4. Invite updates refresh only the invite entry.
    let invite_name = EventFactory::new()
        .room(invite_id)
        .sender(&own)
        .room_name("Invite again");
    server
        .sync_room(
            &client,
            InvitedRoomBuilder::new(invite_id).add_state_event(invite_name),
        )
        .await;
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room_all_facts(invite_id.as_str());
    let incremental = state
        .project(
            ordered_joined(&client),
            client.invited_rooms(),
            Some(&moved_direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let (expected_snapshot, expected_access) = full_projection(
        ordered_joined(&client),
        client.invited_rooms(),
        &moved_direct,
    )
    .await;
    assert_eq!(incremental.snapshot, expected_snapshot);
    assert_eq!(incremental.access_facts, expected_access);
    let counters = state.counters();
    assert_eq!(counters.invite_projections, 1);
    assert_eq!(counters.room_projections, 0);
    assert_eq!(counters.space_projections, 0);
    assert_eq!(counters.membership_enumerations, 0);
    assert_eq!(counters.profile_lookups, 0);
    assert_eq!(counters.receipt_reads, 0);

    // 5. Reset/lag rebuilds every fact and still matches full recomputation.
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
    let incremental = state
        .project(
            ordered_joined(&client),
            client.invited_rooms(),
            Some(&moved_direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let (expected_snapshot, expected_access) = full_projection(
        ordered_joined(&client),
        client.invited_rooms(),
        &moved_direct,
    )
    .await;
    assert_eq!(incremental.snapshot, expected_snapshot);
    assert_eq!(incremental.access_facts, expected_access);
    assert!(state.counters().room_projections > 0);
    assert!(state.counters().space_projections > 0);

    // 6. Removed entries are evicted without rebuilding unrelated entries.
    let mut reduced_joined = ordered_joined(&client);
    let removed_room_id = synthetic_room(0).to_string();
    reduced_joined.retain(|room| room.room_id().as_str() != removed_room_id);
    state.reset_counters();
    let invalidation = RoomListProjectionInvalidation::default();
    let incremental = state
        .project(
            reduced_joined.clone(),
            client.invited_rooms(),
            Some(&moved_direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let (expected_snapshot, expected_access) =
        full_projection(reduced_joined, client.invited_rooms(), &moved_direct).await;
    assert_eq!(incremental.snapshot, expected_snapshot);
    assert_eq!(incremental.access_facts, expected_access);
    assert_eq!(
        delta(RoomListProjectionCounters::default(), state.counters()),
        RoomListProjectionCounters::default(),
        "eviction must not rebuild remaining entries"
    );
    assert_eq!(
        state.cached_entry_count(),
        expected_snapshot.rooms.len()
            + expected_snapshot.spaces.len()
            + expected_snapshot.invites.len()
    );
    let _ = (own, dm_target, room_a, room_b);
}

#[test]
fn latest_event_signature_distinguishes_variant_payload_encryption_and_inviter() {
    use super::cache::latest_event_signature;
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::latest_events::{LatestEventValue, LocalLatestEventValue};
    use matrix_sdk::ruma::{
        MilliSecondsSinceUnixEpoch, events::AnyMessageLikeEventContent,
        events::room::message::RoomMessageEventContent, serde::Raw, uint,
    };

    let local = |body: &str| LocalLatestEventValue {
        timestamp: MilliSecondsSinceUnixEpoch(uint!(1)),
        content: matrix_sdk::store::SerializableEventContent::new(
            &AnyMessageLikeEventContent::RoomMessage(RoomMessageEventContent::text_plain(body)),
        )
        .unwrap(),
    };
    assert_ne!(
        latest_event_signature(&LatestEventValue::LocalIsSending(local("hello"))),
        latest_event_signature(&LatestEventValue::LocalCannotBeSent(local("hello"))),
        "sending and failed local echoes must differ"
    );
    assert_ne!(
        latest_event_signature(&LatestEventValue::RemoteInvite {
            event_id: None,
            timestamp: MilliSecondsSinceUnixEpoch(uint!(1)),
            inviter: None,
        }),
        latest_event_signature(&LatestEventValue::RemoteInvite {
            event_id: None,
            timestamp: MilliSecondsSinceUnixEpoch(uint!(1)),
            inviter: Some(user_id!("@inviter:example.invalid").to_owned()),
        }),
        "invite inviter changes must differ"
    );

    let raw: Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent> =
        serde_json::from_value(serde_json::json!({
            "type": "m.room.encrypted",
            "event_id": "$latest:example.invalid",
            "sender": "@sender:example.invalid",
            "origin_server_ts": 1,
            "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"}
        }))
        .unwrap();
    let plain = TimelineEvent::from_plaintext(raw.clone());
    let utd = TimelineEvent::from_utd(
        raw.clone(),
        matrix_sdk::deserialized_responses::UnableToDecryptInfo {
            session_id: None,
            reason: matrix_sdk::deserialized_responses::UnableToDecryptReason::Unknown,
        },
    );
    assert_ne!(
        latest_event_signature(&LatestEventValue::Remote(plain.clone())),
        latest_event_signature(&LatestEventValue::Remote(utd)),
        "in-place UTD decryption state must differ"
    );
    let redacted_raw = Raw::from_json(
        serde_json::value::to_raw_value(&serde_json::json!({
            "type": "m.room.encrypted",
            "event_id": "$latest:example.invalid",
            "sender": "@sender:example.invalid",
            "origin_server_ts": 1,
            "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "x"},
            "unsigned": {"redacted_because": {"type": "m.room.redaction"}}
        }))
        .unwrap(),
    );
    assert_ne!(
        latest_event_signature(&LatestEventValue::Remote(plain)),
        latest_event_signature(&LatestEventValue::Remote(TimelineEvent::from_plaintext(
            redacted_raw
        ))),
        "in-place redaction state must differ"
    );
}

async fn warm_state(
    client: &Client,
    direct: &MatrixDirectTargetsByRoom,
) -> (RoomListProjectionState, SdkUnreadTraceLedger) {
    let mut state = RoomListProjectionState::new(crate::MatrixLatestEventText::withheld);
    let mut ledger = SdkUnreadTraceLedger::default();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
    state
        .project(
            ordered_joined(client),
            Vec::new(),
            Some(direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    (state, ledger)
}

#[tokio::test]
async fn entries_and_base_wakes_in_either_order_project_once() {
    for base_first in [false, true] {
        let (server, client) = build_client(2, 2, true).await;
        let changed_id = room_id!("!changed:example.invalid");
        let own = client.user_id().expect("own user").to_owned();
        let direct = direct_targets(true);
        let (mut state, mut ledger) = warm_state(&client, &direct).await;
        state.reset_counters();

        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(changed_id).add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_name("Changed twice")
                        .into_raw_sync_state(),
                ),
            )
            .await;
        let mut entries = RoomListProjectionInvalidation::default();
        entries.observed_rooms.insert(changed_id.to_string());
        let mut base = RoomListProjectionInvalidation::default();
        base.invalidate_room(changed_id.as_str(), RoomListFact::Profiles);

        if base_first {
            state
                .project(
                    ordered_joined(&client),
                    Vec::new(),
                    Some(&direct),
                    &base,
                    &mut ledger,
                )
                .await;
            state
                .project(
                    ordered_joined(&client),
                    Vec::new(),
                    Some(&direct),
                    &entries,
                    &mut ledger,
                )
                .await;
        } else {
            state
                .project(
                    ordered_joined(&client),
                    Vec::new(),
                    Some(&direct),
                    &entries,
                    &mut ledger,
                )
                .await;
            state
                .project(
                    ordered_joined(&client),
                    Vec::new(),
                    Some(&direct),
                    &base,
                    &mut ledger,
                )
                .await;
        }
        let counters = state.counters();
        assert_eq!(
            counters.room_projections, 1,
            "base_first={base_first}: one room projection total"
        );
        assert_eq!(counters.space_projections, 0, "base_first={base_first}");
        assert_eq!(
            counters.membership_enumerations, 0,
            "base_first={base_first}"
        );
        assert_eq!(counters.profile_lookups, 0, "base_first={base_first}");
    }
}

async fn sync_raw_state(
    server: &MatrixMockServer,
    client: &Client,
    room_id: OwnedRoomId,
    event_type: &str,
    state_key: &str,
    content: serde_json::Value,
) {
    let raw: matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncStateEvent> =
        serde_json::from_value(serde_json::json!({
            "type": event_type,
            "state_key": state_key,
            "sender": "@sender:example.invalid",
            "event_id": "$state:example.invalid",
            "origin_server_ts": 1,
            "content": content,
        }))
        .unwrap();
    server
        .sync_room(
            client,
            JoinedRoomBuilder::new(&room_id).add_state_event(raw),
        )
        .await;
}

#[tokio::test]
async fn account_data_and_space_relation_duplicates_do_not_repeat_projection() {
    use matrix_sdk::ruma::events::tag::{TagInfo, TagName, Tags};

    let (server, client) = build_client(2, 2, true).await;
    let changed_id = room_id!("!changed:example.invalid");
    let space_id = room_id!("!space:example.invalid");
    let own = client.user_id().expect("own user").to_owned();
    let direct = direct_targets(true);
    let (mut state, mut ledger) = warm_state(&client, &direct).await;

    // Seed a favourite tag order, then change only its order.
    let mut first_tag = TagInfo::new();
    first_tag.order = Some(0.1);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed_id).add_account_data(
                EventFactory::new().tag(Tags::from([(TagName::Favorite, first_tag)])),
            ),
        )
        .await;
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(changed_id.as_str(), RoomListFact::Profiles);
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    state.reset_counters();
    let mut second_tag = TagInfo::new();
    second_tag.order = Some(0.2);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed_id).add_account_data(
                EventFactory::new().tag(Tags::from([(TagName::Favorite, second_tag)])),
            ),
        )
        .await;
    let mut entries = RoomListProjectionInvalidation::default();
    entries.observed_rooms.insert(changed_id.to_string());
    let mut base = RoomListProjectionInvalidation::default();
    base.invalidate_room(changed_id.as_str(), RoomListFact::Profiles);
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &entries,
            &mut ledger,
        )
        .await;
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &base,
            &mut ledger,
        )
        .await;
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &base,
            &mut ledger,
        )
        .await;
    assert_eq!(
        state.counters().room_projections,
        1,
        "tag order change projects once and a duplicate wake does nothing"
    );

    // m.fully_read changes only the receipt fingerprint.
    state.reset_counters();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed_id).add_account_data(
                EventFactory::new()
                    .fully_read(matrix_sdk::ruma::event_id!("$read:example.invalid").to_owned()),
            ),
        )
        .await;
    let mut base = RoomListProjectionInvalidation::default();
    base.invalidate_room(changed_id.as_str(), RoomListFact::Receipts);
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &entries,
            &mut ledger,
        )
        .await;
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &base,
            &mut ledger,
        )
        .await;
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &base,
            &mut ledger,
        )
        .await;
    assert_eq!(
        state.counters().room_projections,
        1,
        "m.fully_read projects once and a duplicate wake does nothing"
    );

    // m.space.child / m.space.parent update both the Space and the child room.
    state.reset_counters();
    sync_raw_state(
        &server,
        &client,
        space_id.to_owned(),
        "m.space.child",
        changed_id.as_str(),
        serde_json::json!({"via": ["example.invalid"]}),
    )
    .await;
    sync_raw_state(
        &server,
        &client,
        changed_id.to_owned(),
        "m.space.parent",
        space_id.as_str(),
        serde_json::json!({"via": ["example.invalid"]}),
    )
    .await;
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(space_id.as_str(), RoomListFact::SpaceRelations);
    invalidation.invalidate_room(changed_id.as_str(), RoomListFact::SpaceRelations);
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let first = delta(RoomListProjectionCounters::default(), state.counters());
    assert_eq!(first.space_projections, 1);
    assert_eq!(first.room_projections, 1);
    state.reset_counters();
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let duplicate = delta(RoomListProjectionCounters::default(), state.counters());
    assert_eq!(duplicate.room_projections, 0);
    assert_eq!(duplicate.space_projections, 0);
    assert_eq!(
        duplicate.state_reads, 2,
        "a duplicate SpaceRelations wake counts the parent/child state reads it performs"
    );
    let _ = own;
}

#[tokio::test]
async fn partial_fact_update_does_not_cover_concurrent_room_change() {
    use matrix_sdk::ruma::events::room::join_rules::JoinRule;

    let (server, client) = build_client(2, 2, true).await;
    let changed_id = room_id!("!changed:example.invalid");
    let own = client.user_id().expect("own user").to_owned();
    let direct = direct_targets(true);
    let (mut state, mut ledger) = warm_state(&client, &direct).await;

    // A concurrent profile change is already visible in the SDK store while
    // only the Access fact is invalidated.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed_id)
                .add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_name("Concurrent name")
                        .into_raw_sync_state(),
                )
                .add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_join_rules(JoinRule::Public)
                        .into_raw_sync_state(),
                ),
        )
        .await;
    state.reset_counters();
    let mut partial = RoomListProjectionInvalidation::default();
    partial.invalidate_room(changed_id.as_str(), RoomListFact::Access);
    let partial_result = state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &partial,
            &mut ledger,
        )
        .await;
    let partial_room = partial_result
        .snapshot
        .rooms
        .iter()
        .find(|room| room.room_id == changed_id.as_str())
        .expect("changed room");
    assert_eq!(
        partial_room.display_name, "Changed",
        "the Access-only projection must not claim the concurrent profile change"
    );
    assert_eq!(state.counters().room_projections, 0);

    let mut observed = RoomListProjectionInvalidation::default();
    observed.observed_rooms.insert(changed_id.to_string());
    let observed_result = state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &observed,
            &mut ledger,
        )
        .await;
    let observed_room = observed_result
        .snapshot
        .rooms
        .iter()
        .find(|room| room.room_id == changed_id.as_str())
        .expect("changed room");
    assert_eq!(observed_room.display_name, "Concurrent name");
    assert_eq!(
        state.counters().room_projections,
        1,
        "the entries wake must project the concurrent profile change"
    );
}

#[tokio::test]
async fn full_update_without_access_does_not_absorb_concurrent_access_change() {
    use matrix_sdk::ruma::events::room::{
        history_visibility::HistoryVisibility, join_rules::JoinRule,
    };

    let (server, client) = build_client(2, 2, true).await;
    let changed_id = room_id!("!changed:example.invalid");
    let space_id = room_id!("!space:example.invalid");
    let own = client.user_id().expect("own user").to_owned();
    let direct = direct_targets(true);
    let (mut state, mut ledger) = warm_state(&client, &direct).await;

    // Concurrent access changes are visible in the SDK store while non-Access
    // facts force a full projection of the room and the Space.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(changed_id)
                .add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_join_rules(JoinRule::Public)
                        .into_raw_sync_state(),
                )
                .add_state_event(
                    EventFactory::new()
                        .room(changed_id)
                        .sender(&own)
                        .room_history_visibility(HistoryVisibility::WorldReadable)
                        .into_raw_sync_state(),
                ),
        )
        .await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(space_id).add_state_event(
                EventFactory::new()
                    .room(space_id)
                    .sender(&own)
                    .room_join_rules(JoinRule::Public)
                    .into_raw_sync_state(),
            ),
        )
        .await;

    state.reset_counters();
    let mut non_access = RoomListProjectionInvalidation::default();
    non_access.invalidate_room(changed_id.as_str(), RoomListFact::Membership);
    non_access.invalidate_room(space_id.as_str(), RoomListFact::Membership);
    let first = state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &non_access,
            &mut ledger,
        )
        .await;
    for room_id in [changed_id.as_str(), space_id.as_str()] {
        assert_eq!(
            first
                .access_facts
                .get(room_id)
                .expect("access facts")
                .join_rule,
            None,
            "a non-Access full projection must not stamp the concurrent join-rule change"
        );
    }
    assert_eq!(
        first
            .access_facts
            .get(changed_id.as_str())
            .expect("changed access facts")
            .history_visibility,
        super::MatrixRoomHistoryVisibility::Shared,
        "a non-Access full projection must not stamp the concurrent history change"
    );
    assert_eq!(state.counters().room_projections, 1);
    assert_eq!(state.counters().space_projections, 1);

    // The next Access wake must still project the concurrent changes.
    state.reset_counters();
    let mut access = RoomListProjectionInvalidation::default();
    access.invalidate_room(changed_id.as_str(), RoomListFact::Access);
    access.invalidate_room(space_id.as_str(), RoomListFact::Access);
    let second = state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &access,
            &mut ledger,
        )
        .await;
    assert_eq!(
        second
            .access_facts
            .get(changed_id.as_str())
            .expect("changed access facts")
            .join_rule,
        Some(super::MatrixRoomJoinRule::Public)
    );
    assert_eq!(
        second
            .access_facts
            .get(changed_id.as_str())
            .expect("changed access facts")
            .history_visibility,
        super::MatrixRoomHistoryVisibility::WorldReadable
    );
    assert_eq!(
        second
            .access_facts
            .get(space_id.as_str())
            .expect("space access facts")
            .join_rule,
        Some(super::MatrixRoomJoinRule::Public)
    );
}

#[tokio::test]
async fn dm_profile_change_after_entries_wake_is_projected() {
    let (server, client) = build_client(2, 2, true).await;
    let dm_id = room_id!("!dm:example.invalid");
    let dm_target = user_id!("@dm-target:example.invalid");
    let own = client.user_id().expect("own user").to_owned();
    let direct = direct_targets(true);
    let (mut state, mut ledger) = warm_state(&client, &direct).await;

    // An entries-stream wake that projects the DM room must not make later
    // membership/profile invalidations sticky-covered.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(dm_id).add_state_event(
                EventFactory::new()
                    .room(dm_id)
                    .sender(&own)
                    .room_name("DM updated")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    let mut entries = RoomListProjectionInvalidation::default();
    entries.observed_rooms.insert(dm_id.to_string());
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &entries,
            &mut ledger,
        )
        .await;

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(dm_id).add_state_event(
                EventFactory::new()
                    .room(dm_id)
                    .sender(&own)
                    .member(dm_target)
                    .display_name("Renamed DM Target")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(dm_id.as_str(), RoomListFact::Membership);
    invalidation.invalidate_room(dm_id.as_str(), RoomListFact::Profiles);
    let incremental = state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let profile = incremental
        .snapshot
        .user_profiles
        .iter()
        .find(|profile| profile.user_id == dm_target.as_str())
        .expect("DM target profile");
    assert_eq!(profile.display_name.as_deref(), Some("Renamed DM Target"));
    assert_eq!(state.counters().room_projections, 1);
    let (expected_snapshot, _) =
        full_projection(ordered_joined(&client), Vec::new(), &direct).await;
    assert_eq!(incremental.snapshot, expected_snapshot);
}

#[tokio::test]
async fn space_leave_and_join_after_entries_wake_is_projected() {
    use matrix_sdk::ruma::events::room::member::MembershipState;

    let (server, client) = build_client(2, 2, true).await;
    let space_id = room_id!("!space:example.invalid");
    let removed = space_member(0);
    let added = space_member(99);
    let own = client.user_id().expect("own user").to_owned();
    let direct = direct_targets(true);
    let (mut state, mut ledger) = warm_state(&client, &direct).await;

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(space_id).add_state_event(
                EventFactory::new()
                    .room(space_id)
                    .sender(&own)
                    .room_name("Space updated")
                    .into_raw_sync_state(),
            ),
        )
        .await;
    let mut entries = RoomListProjectionInvalidation::default();
    entries.observed_rooms.insert(space_id.to_string());
    state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &entries,
            &mut ledger,
        )
        .await;

    // One member leaves and another joins in the same sync: the member count
    // is unchanged, but the member id list is not.
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(space_id)
                .add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .sender(&own)
                        .member(&removed)
                        .membership(MembershipState::Leave)
                        .into_raw_sync_state(),
                )
                .add_state_event(
                    EventFactory::new()
                        .room(space_id)
                        .sender(&own)
                        .member(&added)
                        .display_name("Added Member")
                        .into_raw_sync_state(),
                ),
        )
        .await;
    state.reset_counters();
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.invalidate_room(space_id.as_str(), RoomListFact::Membership);
    invalidation.invalidate_room(space_id.as_str(), RoomListFact::Profiles);
    let incremental = state
        .project(
            ordered_joined(&client),
            Vec::new(),
            Some(&direct),
            &invalidation,
            &mut ledger,
        )
        .await;
    let space = incremental
        .snapshot
        .spaces
        .iter()
        .find(|space| space.space_id == space_id.as_str())
        .expect("space");
    assert!(space.member_user_ids.contains(&added.to_string()));
    assert!(!space.member_user_ids.contains(&removed.to_string()));
    assert_eq!(state.counters().space_projections, 1);
    assert_eq!(state.counters().membership_enumerations, 1);
    let (expected_snapshot, _) =
        full_projection(ordered_joined(&client), Vec::new(), &direct).await;
    assert_eq!(incremental.snapshot, expected_snapshot);
}
