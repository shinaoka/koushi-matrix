use super::*;
use crate::contracts::{withheld_projection_items_updated, withheld_projection_test_item};
use koushi_core::runtime::CoreConnectionTestControl;
use koushi_protocol::event::TimelineNavigationSnapshot;
use koushi_protocol::ids::TimelineGeneration;
use koushi_protocol::state_update::VersionedAppStateSnapshot;
use koushi_state::{AppState, RoomLatestEventSummary, RoomTags};

const ROOM_ID: &str = "!room:example.invalid";
const MESSAGE_ID: &str = "$message:example.invalid";
const FOLLOW_UP_ID: &str = "$follow-up:example.invalid";

fn room_snapshot(latest_event_id: &str, unread_count: u64) -> VersionedAppStateSnapshot {
    let mut state = AppState::default();
    state.rooms.push(RoomSummary {
        room_id: ROOM_ID.to_owned(),
        display_name: "Synthetic Hidden State Room".to_owned(),
        display_name_placeholder: None,
        display_label: "Synthetic Hidden State Room".to_owned(),
        original_display_label: "Synthetic Hidden State Room".to_owned(),
        display_label_placeholder: None,
        avatar: None,
        is_dm: false,
        dm_user_ids: Vec::new(),
        tags: RoomTags::default(),
        unread_count,
        notification_count: unread_count,
        highlight_count: 0,
        thread_unread_count: 0,
        thread_highlight_count: 0,
        marked_unread: false,
        recency_stamp: Some(100),
        conversation_activity: None,
        latest_event: Some(RoomLatestEventSummary {
            preview_formulas: Vec::new(),
            event_id: latest_event_id.to_owned(),
            relation_type: None,
            relation_event_id: None,
            thread_root_event_id: None,
            sender_id: Some("@sender:example.invalid".to_owned()),
            sender_label: None,
            sender_avatar: None,
            preview: Some(MESSAGE_BODY.to_owned()),
            message_text: Some(MESSAGE_BODY.to_owned()),
            timestamp_ms: 100,
            is_redacted: false,
        }),
        parent_space_ids: Vec::new(),
        dm_space_ids: Vec::new(),
        is_encrypted: false,
        joined_members: 2,
    });
    VersionedAppStateSnapshot {
        generation: 1,
        state,
    }
}

fn key() -> TimelineKey {
    TimelineKey::room(
        koushi_core::AccountKey("@reader:example.invalid".to_owned()),
        "!room:example.invalid",
    )
}

fn acl_ids() -> Vec<String> {
    (0..ACL_UPDATE_COUNT)
        .map(|index| format!("$acl-{index}:example.invalid"))
        .collect()
}

fn snapshot(ids: &[String], with_message: bool) -> Vec<TimelineItem> {
    let mut items: Vec<_> = ids
        .iter()
        .map(|id| {
            let mut item = withheld_projection_test_item(id, "");
            item.is_hidden = true;
            item
        })
        .collect();
    if with_message {
        items.push(withheld_projection_test_item(MESSAGE_ID, MESSAGE_BODY));
    }
    items
}

async fn reply(control: &mut CoreConnectionTestControl, items: Vec<TimelineItem>) {
    let Some(CoreCommand::Timeline(TimelineCommand::Subscribe {
        request_id,
        key: event_key,
        ..
    })) = control.recv_command().await
    else {
        panic!("expected a correlated replay request");
    };
    assert_eq!(event_key, key());
    control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
        request_id: None,
        cause_request_id: Some(request_id),
        key: event_key,
        actor_generation: 1,
        generation: TimelineGeneration(0),
        items,
    }));
}

#[test]
fn room_summary_has_message_rejects_unread_room_whose_latest_event_has_not_caught_up() {
    let unread_join = room_snapshot("$join:example.invalid", 1);
    assert!(
        !room_summary_has_message(&unread_join.state.rooms[0], MESSAGE_ID),
        "pre-burst wait must not proceed while latest_event is still on an earlier event"
    );

    let unread_message = room_snapshot(MESSAGE_ID, 1);
    assert!(room_summary_has_message(
        &unread_message.state.rooms[0],
        MESSAGE_ID
    ));
}

#[test]
fn replay_needs_message_and_all_distinct_acl_events_in_one_snapshot() {
    let ids = acl_ids();
    let acl_set = ids.iter().map(String::as_str).collect();
    assert!(!acl_replay_ready(
        &snapshot(&ids, false),
        MESSAGE_ID,
        &acl_set
    ));
    let mut short = snapshot(&ids[..120], true);
    assert!(!acl_replay_ready(&short, MESSAGE_ID, &acl_set));
    short.extend(snapshot(&ids[..5], false));
    assert!(!acl_replay_ready(&short, MESSAGE_ID, &acl_set));
    assert!(acl_replay_ready(
        &snapshot(&ids, true),
        MESSAGE_ID,
        &acl_set
    ));
}

#[tokio::test(start_paused = true)]
async fn recovery_requires_a_complete_correlated_replay_not_a_historical_union() {
    let ids = acl_ids();
    let acl_set = ids.iter().map(String::as_str).collect();
    let (mut reader, mut control) = CoreConnection::new_for_testing(32);
    let publish = async {
        reply(&mut control, snapshot(&ids[..120], true)).await;
        control.send_event(withheld_projection_items_updated(
            key(),
            snapshot(&ids[120..121], false).remove(0),
        ));
        // Replacing the snapshot with all ACLs but no message must not reuse
        // the message observed in the previous snapshot.
        reply(&mut control, snapshot(&ids, false)).await;
        control.send_event(withheld_projection_items_updated(
            key(),
            withheld_projection_test_item(MESSAGE_ID, MESSAGE_BODY),
        ));
        reply(&mut control, snapshot(&ids, true)).await;
    };
    let mut observation = AclObservation::default();
    let timeline_key = key();
    let (result, ()) = tokio::join!(
        wait_for_acl_replay(
            &mut reader,
            &timeline_key,
            MESSAGE_ID,
            &acl_set,
            &mut observation
        ),
        publish,
    );
    let replay = result.expect("autonomous recovery supplies one complete replay");
    assert!(acl_replay_ready(&replay, MESSAGE_ID, &acl_set));
    assert_eq!(observation.seen.len(), ACL_UPDATE_COUNT);
    observation.require_all_hidden().unwrap();
}

#[tokio::test(start_paused = true)]
async fn visible_acl_before_a_complete_hidden_replay_is_rejected() {
    let ids = acl_ids();
    let acl_set = ids.iter().map(String::as_str).collect();
    let (mut reader, mut control) = CoreConnection::new_for_testing(32);
    let publish = async {
        control.send_event(withheld_projection_items_updated(
            key(),
            withheld_projection_test_item(&ids[0], "Synthetic incorrectly visible ACL"),
        ));
        reply(&mut control, snapshot(&ids, true)).await;
    };
    let mut observation = AclObservation::default();
    let timeline_key = key();
    let (result, ()) = tokio::join!(
        wait_for_acl_replay(
            &mut reader,
            &timeline_key,
            MESSAGE_ID,
            &acl_set,
            &mut observation
        ),
        publish,
    );
    assert!(result.unwrap_err().contains("exported as visible rows"));
}

#[tokio::test(start_paused = true)]
async fn snapshot_and_event_waits_share_one_replay_deadline() {
    let ids = acl_ids();
    let acl_set = ids.iter().map(String::as_str).collect();
    let (mut reader, mut control) = CoreConnection::new_for_testing(32);
    let fixture_ids = ids.clone();
    let publish = tokio::spawn(async move {
        tokio::time::sleep(EVENT_TIMEOUT / 4).await;
        reply(&mut control, snapshot(&fixture_ids[..120], true)).await;
        tokio::time::sleep(EVENT_TIMEOUT / 4).await;
        control.send_event(withheld_projection_items_updated(
            key(),
            snapshot(&fixture_ids[..1], false).remove(0),
        ));
        tokio::time::sleep(EVENT_TIMEOUT / 4).await;
        reply(&mut control, snapshot(&fixture_ids[..120], true)).await;
        tokio::time::sleep(EVENT_TIMEOUT / 8).await;
        control.send_event(withheld_projection_items_updated(
            key(),
            snapshot(&fixture_ids[..1], false).remove(0),
        ));
        // A fresh budget for the next snapshot would incorrectly outlive the
        // original deadline; no reply is supplied within that deadline.
        tokio::time::sleep(EVENT_TIMEOUT).await;
        reply(&mut control, snapshot(&fixture_ids, true)).await;
    });
    let started = tokio::time::Instant::now();
    let error = wait_for_acl_replay(
        &mut reader,
        &key(),
        MESSAGE_ID,
        &acl_set,
        &mut AclObservation::default(),
    )
    .await
    .expect_err("incomplete replay must time out");
    let elapsed = started.elapsed();
    publish.abort();
    assert_eq!(elapsed, EVENT_TIMEOUT);
    assert!(error.contains("before the deadline"), "{error}");
    assert!(error.contains("acl=120"), "{error}");
}

#[tokio::test(start_paused = true)]
async fn first_replay_request_is_also_deadline_bounded() {
    let ids = acl_ids();
    let acl_set = ids.iter().map(String::as_str).collect();
    let (mut reader, _control) = CoreConnection::new_for_testing(32);
    // Fill command capacity so even submission, not only response reception,
    // must be covered by the replay deadline.
    reader
        .command(CoreCommand::Timeline(TimelineCommand::Subscribe {
            request_id: reader.next_request_id(),
            key: key(),
            initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
        }))
        .await
        .unwrap();
    let started = tokio::time::Instant::now();
    let result = wait_for_acl_replay(
        &mut reader,
        &key(),
        MESSAGE_ID,
        &acl_set,
        &mut AclObservation::default(),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(started.elapsed(), EVENT_TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn acl_burst_drains_reader_concurrently_without_dropping_room_list_publication() {
    let ids = acl_ids();
    let (mut reader, mut control) = CoreConnection::new_for_testing(8);
    control.send_snapshot(room_snapshot(MESSAGE_ID, 1));
    let timeline_key = key();

    let burst_ids = ids.clone();
    let replay_ids = ids.clone();
    let (burst_done_tx, mut burst_done_rx) = tokio::sync::oneshot::channel::<()>();

    let publisher = tokio::spawn(async move {
        // Emit one post-burst room-list publication early, then flood more hidden
        // ACL diffs than the 8-slot broadcast buffer while yielding between writes.
        control.send_event(CoreEvent::Room(RoomEvent::RoomListUpdated));
        for id in &replay_ids {
            let mut item = withheld_projection_test_item(id, "");
            item.is_hidden = true;
            control.send_event(withheld_projection_items_updated(key(), item));
            tokio::task::yield_now().await;
        }
        let _ = burst_done_tx.send(());
        // If the reader lagged during the burst, answer its replay Subscribe with
        // the complete hidden ACL snapshot (and no second RoomListUpdated).
        if let Some(CoreCommand::Timeline(TimelineCommand::Subscribe {
            request_id,
            key: event_key,
            ..
        })) = control.recv_command().await
        {
            control.send_event(CoreEvent::Timeline(TimelineEvent::InitialItems {
                request_id: None,
                cause_request_id: Some(request_id),
                key: event_key,
                actor_generation: 1,
                generation: TimelineGeneration(0),
                items: snapshot(&replay_ids, true),
            }));
        }
    });

    let burst = async move {
        let _ = (&mut burst_done_rx).await;
        Ok(burst_ids)
    };

    let (_ids, observation, wait) =
        run_acl_burst_and_observe_reader(&mut reader, &timeline_key, burst)
            .await
            .expect("concurrent burst drain must observe all ACL updates");
    assert_eq!(
        wait.skipped, 0,
        "reader must drain concurrently during the burst without broadcast lag"
    );
    assert!(
        wait.room_list_publications >= 1,
        "RoomListUpdated emitted during the burst must not be dropped by lag"
    );
    observation.require_all_hidden().unwrap();

    verify_room_list_after_acl_burst(
        &mut reader,
        ROOM_ID,
        MESSAGE_ID,
        wait.room_list_publications,
    )
    .await
    .expect("room list after burst must succeed with the observed publication");
    publisher.abort();
}

#[tokio::test(start_paused = true)]
async fn room_list_after_updates_accepts_unchanged_summary_when_hidden_acl_emits_no_room_list_publication()
 {
    let (mut reader, control) = CoreConnection::new_for_testing(32);
    control.send_snapshot(room_snapshot(MESSAGE_ID, 1));

    // Hidden m.room.server_acl timeline events do not mutate room-list entries,
    // so Core may legitimately emit no RoomListUpdated while keeping the room
    // list pointed at the unread message.
    verify_room_list_after_acl_burst(&mut reader, ROOM_ID, MESSAGE_ID, 0)
        .await
        .expect("unchanged room summary after hidden ACL burst must not time out waiting for a redundant RoomListUpdated");
}

#[tokio::test(start_paused = true)]
async fn wait_for_synced_read_recovers_from_event_stream_lag() {
    let (mut reader, mut control) = CoreConnection::new_for_testing(4);
    let timeline_key = key();

    let synced_nav = CoreEvent::Timeline(TimelineEvent::NavigationUpdated {
        key: timeline_key.clone(),
        snapshot: Box::new(TimelineNavigationSnapshot {
            display_window: None,
            pending_send_transactions: Vec::new(),
            read_marker_event_id: Some(FOLLOW_UP_ID.to_owned()),
            read_marker_display_event_id: Some(FOLLOW_UP_ID.to_owned()),
            first_unread_event_id: None,
            first_unread_display_event_id: None,
            unread_event_count: 0,
            unread_position: koushi_protocol::event::TimelineUnreadPosition::None,
            newer_event_count: 0,
            can_jump_to_bottom: false,
            local_viewed_event_id: Some(FOLLOW_UP_ID.to_owned()),
            server_confirmed_read_event_id: Some(FOLLOW_UP_ID.to_owned()),
            read_state_sync: TimelineReadStateSync::Synced,
        }),
    });

    // Overflow the 4-slot broadcast buffer so the initial Synced event is lagged.
    control.send_event(synced_nav.clone());
    for _ in 0..8 {
        control.send_event(CoreEvent::Room(RoomEvent::RoomListUpdated));
    }

    let recover = tokio::spawn(async move {
        let Some(CoreCommand::Timeline(TimelineCommand::Subscribe { key: event_key, .. })) =
            control.recv_command().await
        else {
            panic!("expected Subscribe replay to recover read boundary after lag");
        };
        assert_eq!(event_key, key());
        control.send_event(synced_nav);
    });

    let result = wait_for_synced_read(&mut reader, &timeline_key, FOLLOW_UP_ID).await;
    recover.abort();
    result.expect("wait_for_synced_read must recover cleanly from broadcast lag");
}

#[tokio::test(start_paused = true)]
async fn room_list_after_updates_rejects_drifted_summary_when_no_room_list_publication_arrives() {
    let (mut reader, control) = CoreConnection::new_for_testing(32);
    control.send_snapshot(room_snapshot("$acl-124:example.invalid", 1));

    let error = verify_room_list_after_acl_burst(&mut reader, ROOM_ID, MESSAGE_ID, 0)
        .await
        .expect_err("a room summary that drifted off the message must still fail");
    assert!(error.contains("summary_matches=false"), "{error}");
}

#[tokio::test(start_paused = true)]
async fn acl_burst_rejects_visible_acl_observed_during_concurrent_drain() {
    let ids = acl_ids();
    let (mut reader, control) = CoreConnection::new_for_testing(16);
    let timeline_key = key();

    let burst_ids = ids.clone();
    let (burst_done_tx, mut burst_done_rx) = tokio::sync::oneshot::channel::<()>();

    let publisher = tokio::spawn(async move {
        for (index, id) in ids.iter().enumerate() {
            let mut item = if index == 7 {
                withheld_projection_test_item(id, "Synthetic incorrectly visible ACL")
            } else {
                withheld_projection_test_item(id, "")
            };
            item.is_hidden = index != 7;
            control.send_event(withheld_projection_items_updated(key(), item));
            tokio::task::yield_now().await;
        }
        let _ = burst_done_tx.send(());
        std::future::pending::<()>().await;
    });

    let burst = async move {
        let _ = (&mut burst_done_rx).await;
        Ok(burst_ids)
    };

    let error = match run_acl_burst_and_observe_reader(&mut reader, &timeline_key, burst).await {
        Ok((_, obs, wait)) => panic!(
            "visible ACL item during concurrent burst drain must fail (seen={} visible={} skipped={})",
            obs.seen.len(),
            obs.visible.len(),
            wait.skipped
        ),
        Err(error) => error,
    };
    publisher.abort();
    assert!(error.contains("exported as visible rows"), "{error}");
}

#[tokio::test(start_paused = true)]
async fn wait_for_synced_read_rejects_closed_stream() {
    let (mut reader, control) = CoreConnection::new_for_testing(4);
    let timeline_key = key();
    drop(control);

    let started = tokio::time::Instant::now();
    let error = wait_for_synced_read(&mut reader, &timeline_key, FOLLOW_UP_ID)
        .await
        .expect_err("a closed stream must fail immediately");
    assert!(error.contains("event stream closed"), "{error}");
    assert!(started.elapsed() < EVENT_TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn acl_burst_recovers_via_replay_when_lag_during_burst_skips_last_acl() {
    let ids = acl_ids();
    let (mut reader, mut control) = CoreConnection::new_for_testing(4);
    let timeline_key = key();

    let burst_ids = ids.clone();
    let replay_ids = ids.clone();
    let (burst_done_tx, mut burst_done_rx) = tokio::sync::oneshot::channel::<()>();

    let publisher = tokio::spawn(async move {
        // Send all 125 ACLs without yielding so the 4-slot buffer overflows
        // during the burst and skips `last_acl` before the reader polls again.
        for id in &replay_ids {
            let mut item = withheld_projection_test_item(id, "");
            item.is_hidden = true;
            control.send_event(withheld_projection_items_updated(key(), item));
        }
        // Push 5 extra non-ACL events so `last_acl` itself is evicted by lag.
        for _ in 0..5 {
            control.send_event(CoreEvent::Room(RoomEvent::RoomListUpdated));
        }
        let _ = burst_done_tx.send(());
        reply(&mut control, snapshot(&replay_ids, true)).await;
    });

    let burst = async move {
        let _ = (&mut burst_done_rx).await;
        Ok(burst_ids)
    };

    let (_ids, observation, wait) =
        run_acl_burst_and_observe_reader(&mut reader, &timeline_key, burst)
            .await
            .expect("burst lag that skipped last_acl must recover via authoritative replay");
    publisher.abort();
    assert!(wait.skipped > 0);
    observation.require_all_hidden().unwrap();
}
