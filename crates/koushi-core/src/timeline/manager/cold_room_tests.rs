use std::{sync::Arc, time::Duration};

use koushi_protocol::{
    command::TimelineCommand,
    event::{CoreEvent, LiveSignalsEvent, TimelineEvent},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use matrix_sdk::{
    ruma::{OwnedEventId, event_id, room_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use tokio::sync::{broadcast, mpsc, oneshot};

use super::{TimelineManagerControl, TimelineMessage, TimelineResidencyDiagnostics};
use crate::{
    executor,
    timeline::{
        NavigationProjectionIngress, NavigationProjectionIntent,
        read_state::ReadWorkerSupervisor,
        test_support::{fake_rid, live_tail_test_manager},
    },
};

#[test]
fn another_selection_invalidates_a_late_cold_room_ready_report() {
    let account = AccountKey("@reader:example.invalid".to_owned());
    let first = TimelineKey::room(account.clone(), "!first:example.invalid".to_owned());
    let second = TimelineKey::room(account, "!second:example.invalid".to_owned());
    let mut manager = live_tail_test_manager(Default::default());
    manager.cold_rooms.select(first.clone(), 1);
    manager.cold_rooms.select(second, 2);
    let old_fence = super::super::cold_room::ColdRoomFence {
        selection: 2,
        actor_generation: 7,
        activity: 4,
    };
    manager.send_cold_room_probe(first.clone(), old_fence, None);
    assert!(manager.cold_rooms.has_ready_candidate(&first));

    manager.cold_rooms.select(first.clone(), 3);
    manager.record_cold_room_ready(first.clone(), 7, old_fence, Default::default());
    assert!(!manager.cold_rooms.has_ready_candidate(&first));
}

async fn next_initial(events: &mut broadcast::Receiver<CoreEvent>, expected: &TimelineKey) -> u64 {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::InitialItems {
                key,
                actor_generation,
                items,
                ..
            }) = events.recv().await.expect("Room event stream")
                && &key == expected
            {
                assert!(items.iter().any(|item| item.body.is_some()));
                return actor_generation;
            }
        }
    })
    .await
    .expect("Room selection publishes a readable initial timeline")
}

async fn residency(control: &mpsc::Sender<TimelineManagerControl>) -> TimelineResidencyDiagnostics {
    let (response, result) = oneshot::channel();
    control
        .send(TimelineManagerControl::ResidencyDiagnostics { response })
        .await
        .expect("manager accepts the residency query");
    result
        .await
        .expect("manager replies")
        .expect("live manager")
        .resolve()
        .await
}

async fn wait_for_released_room(
    control: &mpsc::Sender<TimelineManagerControl>,
) -> TimelineResidencyDiagnostics {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let snapshot = residency(control).await;
            if snapshot.resident_room_actors == 1 && snapshot.session_resident_rooms == 2 {
                return snapshot;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the previous Room actor retires while both sync intents stay resident")
}

async fn expect_confirmed_marker(
    events: &mut broadcast::Receiver<CoreEvent>,
    expected_room: &TimelineKey,
    expected_event: &str,
) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let CoreEvent::Timeline(TimelineEvent::NavigationUpdated { key, snapshot }) =
                events.recv().await.expect("reopened navigation stream")
                && &key == expected_room
            {
                assert_eq!(
                    snapshot.server_confirmed_read_event_id.as_deref(),
                    Some(expected_event)
                );
                break;
            }
        }
    })
    .await
    .expect("the new actor preserves the acknowledged marker before sync");
}

async fn acknowledge_room_command(
    manager: &mpsc::Sender<TimelineMessage>,
    room_id: &str,
    event_id: &str,
) {
    let (acknowledged, acceptance) = oneshot::channel();
    manager
        .send(TimelineMessage::RoomReadAcknowledged {
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
            acknowledged,
        })
        .await
        .expect("submit the RoomActor acknowledgement");
    tokio::time::timeout(Duration::from_secs(3), acceptance)
        .await
        .expect("RoomActor acknowledgement settles")
        .expect("manager handled the acknowledgement");
}

#[tokio::test]
async fn committed_room_switch_releases_cold_history_and_reentry_builds_a_fresh_actor() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let user = client.user_id().expect("test account").to_owned();
    let first = room_id!("!cold-first:example.invalid");
    let second = room_id!("!cold-second:example.invalid");
    let events = EventFactory::new().sender(&user);
    let event_id = |room_index, index| {
        OwnedEventId::try_from(format!("$cold-{room_index}-{index}:example.invalid"))
            .expect("synthetic history event ID")
    };
    const EVENTS: usize = 170;
    for (room_index, room) in [first, second].into_iter().enumerate() {
        let mut sync = JoinedRoomBuilder::new(room);
        for index in 0..EVENTS {
            sync = sync.add_timeline_event(
                events
                    .text_msg(format!("Synthetic history {index}"))
                    .room(room)
                    .event_id(event_id(room_index, index))
                    .into_raw_sync(),
            );
        }
        server.sync_room(&client, sync).await;
    }
    let (old_cache, _cache_lifetime) = client
        .event_cache()
        .expect("room cache")
        .room(first)
        .await
        .expect("first room cache");
    let before_shrink = old_cache.events().await.expect("loaded history").len();
    let oldest = event_id(0, 0);
    let read_boundary = event_id(0, EVENTS - 2);
    let room_command_boundary = event_id(0, EVENTS - 1);

    let mut manager = live_tail_test_manager(Default::default());
    let (read_requests, mut reads) = mpsc::unbounded_channel();
    manager.read_workers = ReadWorkerSupervisor::synthetic(read_requests, Duration::from_secs(20));
    manager.session = Some(Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        koushi_state::SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: user.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )));
    let (action_tx, mut actions) = mpsc::channel(128);
    manager.action_tx = action_tx;
    let drain = executor::spawn(async move { while actions.recv().await.is_some() {} });
    let (event_tx, mut events) = broadcast::channel(256);
    manager.event_tx = event_tx;
    let (control, control_rx) = mpsc::channel(8);
    manager.control_rx = Some(control_rx);
    let (navigation, navigation_rx) = NavigationProjectionIngress::channel();
    manager.navigation_projection_rx = Some(navigation_rx);
    let manager_tx = manager.msg_tx.clone();
    let actor = executor::spawn(manager.run());

    let first_key = TimelineKey::room(AccountKey(user.to_string()), first.to_string());
    let second_key = TimelineKey::room(AccountKey(user.to_string()), second.to_string());
    let select = |generation, key| {
        navigation.admit(
            NavigationProjectionIntent {
                generation,
                key,
                cause_request_id: fake_rid(generation),
                replay_existing: true,
                cleanup: Default::default(),
            },
            None,
        );
    };
    select(1, first_key.clone());
    let first_actor_generation = next_initial(&mut events, &first_key).await;
    // The earlier RoomActor write is outside the current position index. The
    // later TimelineActor write must replace it on acknowledgement.
    acknowledge_room_command(
        &manager_tx,
        first.as_str(),
        "$outside-window:example.invalid",
    )
    .await;
    let mark_request_id = fake_rid(10);
    manager_tx
        .send(TimelineMessage::Command(TimelineCommand::SetFullyRead {
            request_id: mark_request_id,
            key: first_key.clone(),
            event_id: read_boundary.to_string(),
        }))
        .await
        .expect("admit an explicit read without a viewport correlation");
    let read = tokio::time::timeout(Duration::from_secs(3), reads.recv())
        .await
        .expect("explicit read reaches the network")
        .expect("network request");
    select(2, second_key.clone());
    next_initial(&mut events, &second_key).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (response, answer) = oneshot::channel();
            manager_tx
                .send(TimelineMessage::ColdRoomReadyProbe {
                    key: first_key.clone(),
                    response,
                })
                .await
                .expect("manager accepts probe");
            if answer.await.expect("manager checks Ready fence") {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("old actor reaches Ready while explicit read is in flight");
    assert_eq!(residency(&control).await.resident_room_actors, 2);
    read.response
        .send(Ok(()))
        .expect("settle SDK write without a sync echo");
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let CoreEvent::LiveSignals(LiveSignalsEvent::FullyReadSet { request_id, .. }) =
                events.recv().await.expect("read terminal stream")
                && request_id == mark_request_id
            {
                break;
            }
        }
    })
    .await
    .expect("cold Room's accepted read succeeds");
    let after_switch = wait_for_released_room(&control).await;
    assert!(after_switch.resident_event_items > 0);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if old_cache
                .events()
                .await
                .expect("room cache stays available")
                .len()
                < before_shrink
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("last room subscriber releases the older loaded chunks");
    assert!(
        old_cache
            .find_event(&oldest)
            .await
            .expect("cached lookup")
            .is_some()
    );

    select(3, first_key.clone());
    let reentered_generation = next_initial(&mut events, &first_key).await;
    assert_ne!(reentered_generation, first_actor_generation);
    expect_confirmed_marker(&mut events, &first_key, read_boundary.as_str()).await;

    select(4, second_key.clone());
    next_initial(&mut events, &second_key).await;
    wait_for_released_room(&control).await;
    // The room-wide read command can succeed while the Room has no actor.
    acknowledge_room_command(&manager_tx, first.as_str(), room_command_boundary.as_str()).await;
    select(5, first_key.clone());
    next_initial(&mut events, &first_key).await;
    expect_confirmed_marker(&mut events, &first_key, room_command_boundary.as_str()).await;

    let (acknowledged, finished) = oneshot::channel();
    control
        .send(TimelineManagerControl::Shutdown { acknowledged })
        .await
        .expect("manager accepts shutdown");
    finished.await.expect("manager shuts down");
    actor.await.expect("manager joins");
    drain.await.expect("action receiver closes on shutdown");
}

/// #2795: a room the reader left has no viewport and no quote to fill in. What
/// sync brings it is fetched for when the reader comes back.
#[tokio::test]
async fn a_room_left_behind_fetches_a_quote_only_when_it_is_opened_again() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let user = client.user_id().expect("test account").to_owned();
    let first = room_id!("!left-first:example.invalid");
    let second = room_id!("!left-second:example.invalid");
    let factory = EventFactory::new().sender(&user);
    let original = event_id!("$left-original:example.invalid");
    for room in [first, second] {
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room).add_timeline_event(
                    factory
                        .text_msg("Synthetic message")
                        .room(room)
                        .event_id(
                            OwnedEventId::try_from(format!("$in-{}", &room.as_str()[1..])).unwrap(),
                        )
                        .into_raw_sync(),
                ),
            )
            .await;
    }
    server
        .mock_room_event()
        .match_event_id()
        .ok(factory
            .text_msg("Synthetic original")
            .room(first)
            .event_id(original)
            .into())
        .mount()
        .await;
    let lookups = async || {
        server
            .received_requests()
            .await
            .expect("request recording")
            .iter()
            .filter(|request| request.url.path().contains("/event/"))
            .count()
    };

    let mut manager = live_tail_test_manager(Default::default());
    manager.session = Some(Arc::new(MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: "https://example.invalid".into(),
            user_id: user.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )));
    let (action_tx, mut actions) = mpsc::channel(128);
    manager.action_tx = action_tx;
    let drain = executor::spawn(async move { while actions.recv().await.is_some() {} });
    let (event_tx, mut events) = broadcast::channel(256);
    manager.event_tx = event_tx;
    let (control, control_rx) = mpsc::channel(8);
    manager.control_rx = Some(control_rx);
    let (navigation, navigation_rx) = NavigationProjectionIngress::channel();
    manager.navigation_projection_rx = Some(navigation_rx);
    let actor = executor::spawn(manager.run());
    let first_key = TimelineKey::room(AccountKey(user.to_string()), first.to_string());
    let second_key = TimelineKey::room(AccountKey(user.to_string()), second.to_string());
    let select = |generation, key| {
        navigation.admit(
            NavigationProjectionIntent {
                generation,
                key,
                cause_request_id: fake_rid(generation),
                replay_existing: true,
                cleanup: Default::default(),
            },
            None,
        );
    };

    select(1, first_key.clone());
    next_initial(&mut events, &first_key).await;
    select(2, second_key.clone());
    next_initial(&mut events, &second_key).await;
    wait_for_released_room(&control).await;
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(first).add_timeline_event(
                factory
                    .text_msg("Synthetic reply")
                    .room(first)
                    .event_id(event_id!("$left-reply:example.invalid"))
                    .reply_to(original)
                    .into_raw_sync(),
            ),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(lookups().await, 0, "nobody is reading the first room");

    select(3, first_key.clone());
    next_initial(&mut events, &first_key).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while lookups().await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the reopened room looks its quote up");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(lookups().await, 1, "one lookup for one quote");

    let (acknowledged, finished) = oneshot::channel();
    control
        .send(TimelineManagerControl::Shutdown { acknowledged })
        .await
        .expect("manager accepts shutdown");
    finished.await.expect("manager shuts down");
    actor.await.expect("manager joins");
    drain.await.expect("action receiver closes on shutdown");
}
