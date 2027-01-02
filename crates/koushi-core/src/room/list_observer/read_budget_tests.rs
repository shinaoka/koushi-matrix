//! Read budgets of the room list (#2918).
//!
//! These tests drive the observer's own invalidation code with real sync
//! updates over a real SQLite event store, and count the store's operations by
//! origin. An empty lookup is an operation too.

use super::{PendingRoomUpdates, drain_pending_room_updates, observe_all_entries};
use koushi_sdk::{
    MatrixClientSession, MatrixDirectTargetsByRoom, MatrixRoomListSnapshot,
    RoomListProjectionInvalidation, RoomListProjectionState, SdkUnreadTraceLedger,
};
use koushi_state::SessionInfo;
use matrix_sdk::{
    Client,
    linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    ruma::{
        EventId, MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedRoomId, RoomId, UInt, event_id,
        events::receipt::{ReceiptThread, ReceiptType},
        mxc_uri, user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::{
    event_cache::store::{
        EventCacheStoreLockState,
        read_attribution::{PersistedReadAttribution, PersistedReadOrigin},
    },
    sync::RoomUpdates,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use std::time::Duration;
use tokio::sync::broadcast;

const CHUNKS: u64 = 3;
const EVENTS_PER_CHUNK: u64 = 2;
/// The events a sync brings are newer than the seeded ones.
const LATER_MS: u64 = 1_000_000;

fn room_id(index: usize) -> OwnedRoomId {
    OwnedRoomId::try_from(format!("!room{index:04}:example.invalid")).unwrap()
}

fn seeded_event_id(index: usize, event: u64) -> OwnedEventId {
    OwnedEventId::try_from(format!("$room{index:04}-{event}:example.invalid")).unwrap()
}

fn factory(room_id: &RoomId) -> EventFactory {
    EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"))
}

fn timestamp(value: u64) -> MilliSecondsSinceUnixEpoch {
    MilliSecondsSinceUnixEpoch(UInt::try_from(value).unwrap())
}

/// A warm room list whose timelines are all out of memory.
struct Fixture {
    server: MatrixMockServer,
    client: Client,
    session: MatrixClientSession,
    updates: broadcast::Receiver<RoomUpdates>,
    state: RoomListProjectionState,
    ledger: SdkUnreadTraceLedger,
    direct: MatrixDirectTargetsByRoom,
    _stores: [tempfile::TempDir; 2],
}

impl Fixture {
    async fn new(rooms: usize) -> Self {
        let server = MatrixMockServer::new().await;
        let stores = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let client = server
            .client_builder()
            .on_builder(|builder| {
                builder.sqlite_store_with_cache_path(stores[0].path(), stores[1].path(), None)
            })
            .build()
            .await;
        client
            .event_cache()
            .unwrap()
            .set_unload_unretained_room_history(true)
            .await
            .unwrap();

        for index in 0..rooms {
            seed_history(&client, index).await;
        }
        let own = client.user_id().unwrap().to_owned();
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                for index in 0..rooms {
                    let room_id = room_id(index);
                    let f = EventFactory::new().room(&room_id).sender(&own);
                    builder.add_joined_room(
                        JoinedRoomBuilder::new(&room_id)
                            .add_state_event(f.room_name(format!("Room {index}")))
                            .add_state_event(f.member(&own)),
                    );
                }
            })
            .await;

        let session = MatrixClientSession::from_client_for_testing(
            client.clone(),
            SessionInfo {
                homeserver: server.uri(),
                user_id: own.to_string(),
                device_id: "BUDGET".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        );
        let mut fixture = Self {
            updates: client.subscribe_to_all_room_updates(),
            server,
            client,
            session,
            state: RoomListProjectionState::new(),
            ledger: SdkUnreadTraceLedger::default(),
            direct: MatrixDirectTargetsByRoom::new(),
            _stores: stores,
        };

        // The first projection asks the SDK for the latest events. Project
        // again once it has them all, as the entries stream would.
        fixture
            .project(&RoomListProjectionInvalidation::full_rebuild())
            .await;
        for index in 0..rooms {
            fixture
                .wait_for_latest(
                    index,
                    &seeded_event_id(index, CHUNKS * EVENTS_PER_CHUNK - 1),
                )
                .await;
        }
        fixture.project_observed().await;
        fixture.evict().await;
        fixture.assert_matches_reference().await;
        fixture.state.reset_counters();
        fixture
    }

    fn rooms(&self) -> Vec<matrix_sdk::Room> {
        let mut rooms = self.client.joined_rooms();
        rooms.sort_by_key(|room| room.room_id().to_string());
        rooms
    }

    async fn project(
        &mut self,
        invalidation: &RoomListProjectionInvalidation,
    ) -> MatrixRoomListSnapshot {
        self.state
            .project(
                self.rooms(),
                Vec::new(),
                Some(&self.direct),
                invalidation,
                &mut self.ledger,
            )
            .await
            .snapshot
    }

    /// The wake of the entries stream: every room may have changed.
    async fn project_observed(&mut self) -> MatrixRoomListSnapshot {
        let entries = eyeball_im::Vector::from_iter(
            self.rooms()
                .into_iter()
                .map(matrix_sdk_ui::room_list_service::RoomListItem::from),
        );
        let mut invalidation = RoomListProjectionInvalidation::default();
        observe_all_entries(&entries, &mut invalidation);
        self.project(&invalidation).await
    }

    /// The wake of the base client: what the observer makes of the sync.
    async fn project_updates(&mut self) -> MatrixRoomListSnapshot {
        let batch: PendingRoomUpdates =
            drain_pending_room_updates(&self.session, &mut self.updates, &mut false);
        assert!(batch.update_count > 0, "a sync must reach the observer");
        self.project(&batch.invalidation).await
    }

    async fn sync(&self, rooms: impl IntoIterator<Item = JoinedRoomBuilder>) {
        self.server
            .mock_sync()
            .ok_and_run(&self.client, |builder| {
                for room in rooms {
                    builder.add_joined_room(room);
                }
            })
            .await;
    }

    async fn wait_for_latest(&self, index: usize, event_id: &EventId) {
        let room = self.client.get_room(&room_id(index)).unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            while room.latest_event().event_id().as_deref() != Some(event_id) {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the SDK computes the latest event");
    }

    async fn evict(&self) {
        let event_cache = self.client.event_cache().unwrap();
        event_cache
            .unload_unretained_room_histories()
            .await
            .unwrap();
        assert_eq!(event_cache.memory_diagnostics().await.events, 0);
    }

    fn reads(&self) -> PersistedReadAttribution {
        self.client.event_cache_store().persisted_read_attribution()
    }

    fn projection_reads(&self) -> u64 {
        self.reads()
            .total_calls(PersistedReadOrigin::RoomProjection)
    }

    /// Compare with a projection that remembers nothing.
    async fn assert_matches_reference(&mut self) {
        let incremental = self
            .project(&RoomListProjectionInvalidation::default())
            .await;
        let reference = RoomListProjectionState::new()
            .project(
                self.rooms(),
                Vec::new(),
                Some(&self.direct),
                &RoomListProjectionInvalidation::full_rebuild(),
                &mut SdkUnreadTraceLedger::default(),
            )
            .await
            .snapshot;
        for (ours, theirs) in incremental.rooms.iter().zip(&reference.rooms) {
            assert_eq!(ours, theirs);
        }
        assert_eq!(incremental, reference);
    }
}

/// Persist [`CHUNKS`] chunks of messages for a room.
async fn seed_history(client: &Client, index: usize) {
    let room_id = room_id(index);
    let f = factory(&room_id);
    let mut updates = Vec::new();
    for chunk in 0..CHUNKS {
        let new = ChunkIdentifier::new(chunk);
        updates.push(Update::NewItemsChunk {
            previous: chunk.checked_sub(1).map(ChunkIdentifier::new),
            new,
            next: None,
        });
        updates.push(Update::PushItems {
            at: Position::new(new, 0),
            items: (0..EVENTS_PER_CHUNK)
                .map(|position| {
                    let event = chunk * EVENTS_PER_CHUNK + position;
                    f.text_msg(format!("seeded {event}"))
                        .event_id(&seeded_event_id(index, event))
                        .server_ts(timestamp(1_000 * index as u64 + event + 1))
                        .into_event()
                })
                .collect(),
        });
    }
    let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
        client.event_cache_store().lock().await.unwrap();
    store
        .handle_linked_chunk_updates(LinkedChunkId::Room(&room_id), updates)
        .await
        .unwrap();
}

fn own_receipt(client: &Client, index: usize) -> JoinedRoomBuilder {
    let room_id = room_id(index);
    let newest = seeded_event_id(index, CHUNKS * EVENTS_PER_CHUNK - 1);
    JoinedRoomBuilder::new(&room_id).add_receipt(
        factory(&room_id)
            .read_receipts()
            .add(
                &newest,
                client.user_id().unwrap(),
                ReceiptType::ReadPrivate,
                ReceiptThread::Unthreaded,
            )
            .into_event(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warm_summaries_of_evicted_rooms_need_no_history_for_ordinary_changes() {
    const ROOMS: usize = 1_000;
    const CHANGED: usize = 100;
    let mut fixture = Fixture::new(ROOMS).await;
    let own = fixture.client.user_id().unwrap().to_owned();
    let mut projected = Vec::new();

    macro_rules! measure {
        ($label:literal, $rooms:expr, $project:expr) => {{
            let before = (fixture.projection_reads(), fixture.reads());
            let counters = fixture.state.counters();
            $project;
            let reads = fixture.projection_reads() - before.0;
            let rooms = fixture.state.counters().room_projections - counters.room_projections;
            println!(
                "BUDGET2918 {} projection_reads={reads} rooms={rooms}",
                $label
            );
            projected.push(($label, reads, rooms, $rooms as u64));
        }};
    }

    // 100 rooms, one receipt each, each its own sync.
    measure!("receipts", CHANGED, {
        for index in 0..CHANGED {
            fixture.sync([own_receipt(&fixture.client, index)]).await;
            fixture.project_updates().await;
        }
        fixture.project_observed().await;
    });

    measure!("names", 1, {
        let id = room_id(200);
        let name = factory(&id).room_name("Renamed");
        fixture
            .sync([JoinedRoomBuilder::new(&id).add_state_event(name)])
            .await;
        fixture.project_updates().await;
        fixture.project_observed().await;
    });
    measure!("avatars", 1, {
        let id = room_id(201);
        let avatar = factory(&id)
            .room_avatar()
            .url(mxc_uri!("mxc://example.invalid/synthetic"));
        fixture
            .sync([JoinedRoomBuilder::new(&id).add_state_event(avatar)])
            .await;
        fixture.project_updates().await;
        fixture.project_observed().await;
    });
    measure!("tags", 1, {
        let tags = matrix_sdk::ruma::serde::Raw::from_json_string(
            serde_json::json!({
                "type": "m.tag",
                "content": { "tags": { "m.favourite": { "order": 0.5 } } },
            })
            .to_string(),
        )
        .unwrap();
        fixture
            .sync([JoinedRoomBuilder::new(&room_id(202)).add_account_data(tags)])
            .await;
        fixture.project_updates().await;
        fixture.project_observed().await;
    });
    measure!("space_relations", 2, {
        let child = room_id(203);
        let parent = room_id(204);
        let relation = EventFactory::new()
            .room(&child)
            .sender(&own)
            .space_parent(parent.clone(), child.clone());
        fixture
            .sync([JoinedRoomBuilder::new(&child).add_state_event(relation)])
            .await;
        fixture.project_updates().await;
        fixture.project_observed().await;
    });
    measure!("unchanged_requests", ROOMS * 3, {
        for _ in 0..3 {
            fixture
                .project(&RoomListProjectionInvalidation::full_rebuild())
                .await;
            fixture.project_observed().await;
        }
    });
    measure!("new_message", 1, {
        let id = room_id(300);
        let message = factory(&id)
            .text_msg("ordinary")
            .event_id(event_id!("$ordinary:example.invalid"))
            .server_ts(timestamp(LATER_MS));
        fixture
            .sync([JoinedRoomBuilder::new(&id).add_timeline_event(message)])
            .await;
        fixture.project_updates().await;
        fixture
            .wait_for_latest(300, event_id!("$ordinary:example.invalid"))
            .await;
        fixture.project_observed().await;
    });

    // Outside the measured windows: the cheap result is the right one.
    fixture.assert_matches_reference().await;
    let snapshot = fixture
        .project(&RoomListProjectionInvalidation::default())
        .await;
    let room = |index: usize| {
        let id = room_id(index);
        snapshot
            .rooms
            .iter()
            .find(|room| room.room_id == id.as_str())
            .unwrap()
    };
    assert_eq!(room(200).display_name, "Renamed");
    assert!(room(201).avatar_mxc_uri.is_some());
    assert!(room(202).tags.favourite.is_some());
    assert_eq!(room(0).unread_count, 0);
    let newest = snapshot
        .rooms
        .iter()
        .max_by_key(|room| {
            room.conversation_activity
                .map(|activity| activity.timestamp_ms)
        })
        .unwrap();
    assert_eq!(newest.room_id, room_id(300).as_str());
    assert_eq!(
        newest.latest_event.as_ref().unwrap().preview.as_deref(),
        Some("ordinary")
    );

    for (label, reads, rooms, budget) in projected {
        assert_eq!(reads, 0, "{label} read stored history for the projection");
        assert!(
            rooms <= budget,
            "{label} projected {rooms} rooms for {budget}"
        );
    }
}
