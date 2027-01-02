//! Read budgets of the room list (#2918).
//!
//! These tests drive the observer's own invalidation code with real sync
//! updates over a real SQLite event store, and count the store's operations by
//! origin. An empty lookup is an operation too.

use super::{
    PendingRoomUpdates, drain_pending_room_updates, observe_all_entries, present_latest_event_text,
};
use koushi_sdk::{
    MatrixClientSession, MatrixDirectTargetsByRoom, MatrixRoomListSnapshot,
    RoomListProjectionInvalidation, RoomListProjectionState, SdkUnreadTraceLedger,
};
use koushi_state::SessionInfo;
use matrix_sdk::{
    Client,
    linked_chunk::{ChunkContent, ChunkIdentifier, LinkedChunkId, Position, Update},
    ruma::{
        EventId, MilliSecondsSinceUnixEpoch, OwnedEventId, OwnedRoomId, RoomId, UInt, event_id,
        events::receipt::{ReceiptThread, ReceiptType},
        mxc_uri, user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::{
    event_cache::{
        Event, Gap,
        store::{
            EventCacheStoreLockState,
            read_attribution::{PersistedReadAttribution, PersistedReadOrigin},
        },
    },
    sync::RoomUpdates,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use std::{future::Future, time::Duration};
use tokio::sync::broadcast;

mod recovery;

/// Run a test that owns a mock server.
fn run(body: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::wiremock_test_support::with_mock_servers(body));
}

const CHUNKS: u64 = 3;
/// Rooms arrive in parts, as with sliding sync. The SDK stops computing latest
/// events for good when one sync changes more rooms than its channel holds.
const ROOMS_PER_SYNC: usize = 50;
const EVENTS_PER_CHUNK: u64 = 2;
/// The events a sync brings are newer than the seeded ones.
const LATER_MS: u64 = 1_000_000;

fn room_id(index: usize) -> OwnedRoomId {
    OwnedRoomId::try_from(format!("!room{index:04}:example.invalid")).unwrap()
}

fn space_id() -> OwnedRoomId {
    OwnedRoomId::try_from("!space:example.invalid").unwrap()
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

async fn eventually<F: Future<Output = bool>>(what: &str, mut condition: impl FnMut() -> F) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !condition().await {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"));
}

/// A directory for a store. Most of the time of these tests would be spent in
/// waiting for the disk; a memory file system runs the same SQLite code.
fn store_directory() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm")
        .or_else(|_| tempfile::tempdir())
        .unwrap()
}

/// Every other room is encrypted. There, the newest conversation event may be
/// one that the SDK's latest event leaves out.
fn is_encrypted(index: usize) -> bool {
    index.is_multiple_of(2)
}

impl Fixture {
    async fn new(rooms: usize) -> Self {
        let server = MatrixMockServer::new().await;
        let stores = [store_directory(), store_directory()];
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
        for batch in (0..rooms).collect::<Vec<_>>().chunks(ROOMS_PER_SYNC) {
            server
                .mock_sync()
                .ok_and_run(&client, |builder| {
                    for &index in batch {
                        let room_id = room_id(index);
                        let f = EventFactory::new().room(&room_id).sender(&own);
                        let mut room = JoinedRoomBuilder::new(&room_id)
                            .add_state_event(f.room_name(format!("Room {index}")))
                            .add_state_event(f.member(&own));
                        if is_encrypted(index) {
                            room = room.add_state_event(f.room_encryption());
                        }
                        builder.add_joined_room(room);
                    }
                })
                .await;
        }
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                let space = space_id();
                let f = EventFactory::new().room(&space).sender(&own);
                builder.add_joined_room(
                    JoinedRoomBuilder::new(&space)
                        .add_state_event(
                            f.create(&own, matrix_sdk::ruma::RoomVersionId::V10)
                                .with_space_type(),
                        )
                        .add_state_event(f.member(&own)),
                );
            })
            .await;
        // Sliding sync tells this when it asks for the encryption state.
        for index in (0..rooms).filter(|index| !is_encrypted(*index)) {
            let room = client.get_room(&room_id(index)).unwrap();
            room.update_room_info(|mut info| {
                info.mark_encryption_state_synced();
                (info, Default::default())
            })
            .await;
        }
        let mut fixture = Self::around(server, client, stores);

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

    /// A room list that was never projected.
    fn around(server: MatrixMockServer, client: Client, stores: [tempfile::TempDir; 2]) -> Self {
        let session = MatrixClientSession::from_client_for_testing(
            client.clone(),
            SessionInfo {
                homeserver: server.uri(),
                user_id: client.user_id().unwrap().to_string(),
                device_id: "BUDGET".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        );
        Self {
            updates: client.subscribe_to_all_room_updates(),
            server,
            client,
            session,
            state: RoomListProjectionState::new(present_latest_event_text),
            ledger: SdkUnreadTraceLedger::default(),
            direct: MatrixDirectTargetsByRoom::new(),
            _stores: stores,
        }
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
        eventually("the SDK computes the latest event", || async {
            room.latest_event().event_id().as_deref() == Some(event_id)
        })
        .await;
    }

    async fn evict(&self) {
        let event_cache = self.client.event_cache().unwrap();
        // A subscriber that has just gone may still be known to the room.
        eventually("the rooms are unloaded", || async {
            event_cache
                .unload_unretained_room_histories()
                .await
                .unwrap();
            event_cache.memory_diagnostics().await.events == 0
        })
        .await;
    }

    fn reads(&self) -> PersistedReadAttribution {
        self.client.event_cache_store().persisted_read_attribution()
    }

    fn projection_reads(&self) -> u64 {
        self.reads()
            .total_calls(PersistedReadOrigin::RoomProjection)
    }

    /// The timestamp of the newest stored conversation event after the last
    /// gap, from all chunks of the room and with no code of the projection.
    async fn stored_activity(&self, room_id: &RoomId) -> Option<u64> {
        let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
            self.client.event_cache_store().lock().await.unwrap();
        let chunks = store
            .load_all_chunks(LinkedChunkId::Room(room_id))
            .await
            .unwrap();
        let mut last = chunks.iter().find(|chunk| chunk.next.is_none());
        while let Some(chunk) = last {
            let ChunkContent::Items(events) = &chunk.content else {
                return None;
            };
            for event in events.iter().rev() {
                let event: serde_json::Value = event.raw().deserialize_as_unchecked().unwrap();
                let relation = event["content"]["m.relates_to"]["rel_type"].as_str();
                if matches!(
                    event["type"].as_str(),
                    Some("m.room.message" | "m.room.encrypted")
                ) && !matches!(relation, Some("m.replace" | "m.annotation"))
                    && event["unsigned"]["redacted_because"].is_null()
                {
                    return event["origin_server_ts"].as_u64();
                }
            }
            last = chunks
                .iter()
                .find(|previous| Some(previous.identifier) == chunk.previous);
        }
        None
    }

    /// Compare with a projection that remembers nothing, and the order with
    /// what is stored.
    async fn assert_matches_reference(&mut self) {
        let incremental = self
            .project(&RoomListProjectionInvalidation::default())
            .await;
        let reference = RoomListProjectionState::new(present_latest_event_text)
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
        for room in &incremental.rooms {
            let stored = self
                .stored_activity(&RoomId::parse(&room.room_id).unwrap())
                .await;
            let latest = room.latest_event.as_ref().map(|latest| latest.timestamp_ms);
            assert_eq!(
                room.conversation_activity
                    .map(|activity| activity.timestamp_ms),
                stored.max(latest),
                "activity of {}",
                room.room_id
            );
        }
    }

    /// Reads of every origin.
    fn all_reads(&self) -> Vec<(PersistedReadOrigin, u64)> {
        let reads = self.reads();
        PersistedReadOrigin::ALL
            .into_iter()
            .map(|origin| (origin, reads.total_calls(origin)))
            .collect()
    }
}

fn seeded_event(index: usize, event: u64) -> Event {
    factory(&room_id(index))
        .text_msg(format!("seeded {event}"))
        .event_id(seeded_event_id(index, event))
        .server_ts(timestamp(1_000 * index as u64 + event + 1))
        .into_event()
}

/// Persist [`CHUNKS`] chunks of messages for a room.
async fn seed_history(client: &Client, index: usize) {
    let room_id = room_id(index);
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
                .map(|position| seeded_event(index, chunk * EVENTS_PER_CHUNK + position))
                .collect(),
        });
    }
    update_history(client, &room_id, updates).await;
}

async fn update_history(client: &Client, room_id: &RoomId, updates: Vec<Update<Event, Gap>>) {
    let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
        client.event_cache_store().lock().await.unwrap();
    store
        .handle_linked_chunk_updates(LinkedChunkId::Room(room_id), updates)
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

#[test]
fn warm_summaries_of_evicted_rooms_need_no_history_for_ordinary_changes() {
    run(async {
        const ROOMS: usize = 1_000;
        const CHANGED: usize = 100;
        let mut fixture = Fixture::new(ROOMS).await;
        let own = fixture.client.user_id().unwrap().to_owned();
        println!("BUDGET2918 startup {:?}", fixture.all_reads());
        // The next session remembers no summary, but the SDK's stored room
        // infos still have the latest events: this client keeps them as a
        // restart would load them. Only an encrypted room, which may hold a
        // newer message than those, needs its history.
        let before = fixture.projection_reads();
        let warm = std::mem::replace(
            &mut fixture.state,
            RoomListProjectionState::new(present_latest_event_text),
        );
        fixture
            .project(&RoomListProjectionInvalidation::full_rebuild())
            .await;
        let reads = fixture.projection_reads() - before;
        println!("BUDGET2918 next_session projection_reads={reads}");
        assert!(reads <= ROOMS as u64 / 2, "{reads} reads");
        fixture.state = warm;
        let mut projected = Vec::new();

        macro_rules! measure {
        ($label:literal, $rooms:expr, $project:expr) => {{
            let before = (fixture.projection_reads(), fixture.reads());
            let counters = fixture.state.counters();
            let cpu = koushi_diagnostics::process_cpu_nanos();
            $project;
            let reads = fixture.projection_reads() - before.0;
            let rooms = fixture.state.counters().room_projections - counters.room_projections;
            let work = fixture.reads().work(PersistedReadOrigin::RoomProjection);
            let work_before = before.1.work(PersistedReadOrigin::RoomProjection);
            println!(
                "BUDGET2918 {} projection_reads={reads} rooms={rooms} bodies={} bytes={} cpu_ms={}",
                $label,
                work.body_opens - work_before.body_opens,
                work.bytes - work_before.bytes,
                (koushi_diagnostics::process_cpu_nanos() - cpu) / 1_000_000,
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
                .sync([JoinedRoomBuilder::new(room_id(202)).add_account_data(tags)])
                .await;
            fixture.project_updates().await;
            fixture.project_observed().await;
        });
        measure!("space_relations", 1, {
            let child = room_id(203);
            let space = space_id();
            let content = serde_json::json!({ "via": ["example.invalid"] });
            let relation = |kind: &str, state_key: &RoomId| {
                matrix_sdk::ruma::serde::Raw::<matrix_sdk::ruma::events::AnySyncStateEvent>::from_json_string(
                serde_json::json!({
                    "type": kind,
                    "state_key": state_key,
                    "sender": own,
                    "event_id": format!("${kind}:example.invalid"),
                    "origin_server_ts": 1,
                    "content": content,
                })
                .to_string(),
            )
            .unwrap()
            };
            fixture
                .sync([
                    JoinedRoomBuilder::new(&space)
                        .add_state_event(relation("m.space.child", &child)),
                    JoinedRoomBuilder::new(&child)
                        .add_state_event(relation("m.space.parent", &space)),
                ])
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
        // The sync and the SDK's latest event may reach the observer in two wakes.
        measure!("new_message", 2, {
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
        assert_eq!(room(203).parent_space_ids, [space_id().as_str()]);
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
    });
}
