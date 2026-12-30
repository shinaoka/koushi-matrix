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
    let mut state = RoomListProjectionState::new();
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
    for count in [10, 100, 1000] {
        let (server, client) = build_client(count, count, true).await;
        let space_id = room_id!("!space:example.invalid");
        let own = client.user_id().expect("own user").to_owned();
        let direct = direct_targets(true);
        let mut state = RoomListProjectionState::new();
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
            "count={count}: a duplicate Set must do no SDK work"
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
            "count={count}: a pure reorder must not project any room or enumerate members"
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
                        .member(space_member(count))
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
    for count in [10, 100, 1000] {
        let (server, client) = build_client(count, count, true).await;
        let changed_id = room_id!("!changed:example.invalid");
        let own = client.user_id().expect("own user").to_owned();
        let direct = direct_targets(true);
        let mut state = RoomListProjectionState::new();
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
            counters.receipt_reads, 2,
            "count={count}: changed room only"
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
    let space_id = room_id!("!space:example.invalid");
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
    let mut state = RoomListProjectionState::new();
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

    // 6. Removed entries are evicted from the cache.
    let mut reduced_joined = ordered_joined(&client);
    reduced_joined.retain(|room| room.room_id() != space_id);
    let mut invalidation = RoomListProjectionInvalidation::default();
    invalidation.mark_full();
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
        state.cached_entry_count(),
        expected_snapshot.rooms.len()
            + expected_snapshot.spaces.len()
            + expected_snapshot.invites.len()
    );
    let _ = (own, dm_target);
}
