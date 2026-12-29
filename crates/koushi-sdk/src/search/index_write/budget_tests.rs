//! #2724 part 6: synthetic read-budget checks for the index write/read path.
//!
//! A counting event-cache store wrapper records logical store calls and the
//! encoded bytes of every event body returned by `find_event`,
//! `find_event_relations`, and `get_room_events`.

use std::{
    collections::HashSet,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use matrix_sdk::{
    Client, SqliteCryptoStore, SqliteEventCacheStore, SqliteMediaStore, SqliteStateStore,
    SqliteStoreConfig,
    config::StoreConfig,
    cross_process_lock::CrossProcessLockConfig,
    deserialized_responses::{TimelineEvent, UnableToDecryptInfo, UnableToDecryptReason},
    linked_chunk::{
        ChunkContent, ChunkIdentifier, ChunkIdentifierGenerator, ChunkMetadata, LinkedChunkId,
        Position, RawChunk, Update,
    },
    ruma::{
        EventId, OwnedEventId, RoomId, event_id,
        events::{
            AnySyncTimelineEvent, relation::RelationType,
            room::message::RoomMessageEventContentWithoutRelation,
        },
        room_id,
        serde::Raw,
        user_id,
    },
    search_index::SearchIndexStoreKind,
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::event_cache::{
    Event, Gap,
    store::{
        DeferredSearchPage, DeferredSearchRoom, EventCacheStore, PersistedChunkTopology,
        PersistedEventReadDiagnostics,
    },
    thread::ThreadInfo,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use serde_json::json;

use super::{index_room_events_now, index_room_events_now_for_origin_committed};
use crate::{MatrixClientSession, MatrixSearchIndexKey};
use koushi_diagnostics::HistoryOrigin;

const TEST_INDEX_KEY: &str = "synthetic-budget-key";
const TEST_STORE_KEY: &str = "synthetic-sdk-key";

#[derive(Default)]
struct StoreCalls {
    find_event_body_lookups: AtomicU64,
    find_event_body_bytes: AtomicU64,
    relation_queries: AtomicU64,
    relation_body_bytes: AtomicU64,
    room_message_rows: AtomicU64,
    room_message_bytes: AtomicU64,
    room_redaction_rows: AtomicU64,
    room_redaction_bytes: AtomicU64,
    all_room_rows: AtomicU64,
    all_room_bytes: AtomicU64,
    chunk_body_rows: AtomicU64,
    chunk_body_bytes: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct CallSnapshot {
    find_event_body_lookups: u64,
    find_event_body_bytes: u64,
    relation_queries: u64,
    relation_body_bytes: u64,
    room_message_rows: u64,
    room_message_bytes: u64,
    room_redaction_rows: u64,
    room_redaction_bytes: u64,
    all_room_rows: u64,
    all_room_bytes: u64,
    chunk_body_rows: u64,
    chunk_body_bytes: u64,
}

impl StoreCalls {
    fn snapshot(&self) -> CallSnapshot {
        CallSnapshot {
            find_event_body_lookups: self.find_event_body_lookups.load(Ordering::Relaxed),
            find_event_body_bytes: self.find_event_body_bytes.load(Ordering::Relaxed),
            relation_queries: self.relation_queries.load(Ordering::Relaxed),
            relation_body_bytes: self.relation_body_bytes.load(Ordering::Relaxed),
            room_message_rows: self.room_message_rows.load(Ordering::Relaxed),
            room_message_bytes: self.room_message_bytes.load(Ordering::Relaxed),
            room_redaction_rows: self.room_redaction_rows.load(Ordering::Relaxed),
            room_redaction_bytes: self.room_redaction_bytes.load(Ordering::Relaxed),
            all_room_rows: self.all_room_rows.load(Ordering::Relaxed),
            all_room_bytes: self.all_room_bytes.load(Ordering::Relaxed),
            chunk_body_rows: self.chunk_body_rows.load(Ordering::Relaxed),
            chunk_body_bytes: self.chunk_body_bytes.load(Ordering::Relaxed),
        }
    }

    fn record_event(&self, event: &TimelineEvent) -> u64 {
        event.raw().json().get().len() as u64
    }
}

fn delta(after: CallSnapshot, before: CallSnapshot) -> CallSnapshot {
    CallSnapshot {
        find_event_body_lookups: after.find_event_body_lookups - before.find_event_body_lookups,
        find_event_body_bytes: after.find_event_body_bytes - before.find_event_body_bytes,
        relation_queries: after.relation_queries - before.relation_queries,
        relation_body_bytes: after.relation_body_bytes - before.relation_body_bytes,
        room_message_rows: after.room_message_rows - before.room_message_rows,
        room_message_bytes: after.room_message_bytes - before.room_message_bytes,
        room_redaction_rows: after.room_redaction_rows - before.room_redaction_rows,
        room_redaction_bytes: after.room_redaction_bytes - before.room_redaction_bytes,
        all_room_rows: after.all_room_rows - before.all_room_rows,
        all_room_bytes: after.all_room_bytes - before.all_room_bytes,
        chunk_body_rows: after.chunk_body_rows - before.chunk_body_rows,
        chunk_body_bytes: after.chunk_body_bytes - before.chunk_body_bytes,
    }
}

struct CountingStore<S> {
    inner: S,
    calls: Arc<StoreCalls>,
}

impl<S: std::fmt::Debug> std::fmt::Debug for CountingStore<S> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CountingStore")
            .field("inner", &self.inner)
            .finish()
    }
}

#[async_trait]
impl<S: EventCacheStore> EventCacheStore for CountingStore<S> {
    type Error = S::Error;

    async fn try_take_leased_lock(
        &self,
        lease_duration_ms: u32,
        key: &str,
        holder: &str,
    ) -> Result<Option<matrix_sdk::cross_process_lock::CrossProcessLockGeneration>, Self::Error>
    {
        self.inner
            .try_take_leased_lock(lease_duration_ms, key, holder)
            .await
    }

    async fn handle_linked_chunk_updates(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
        updates: Vec<Update<Event, Gap>>,
    ) -> Result<(), Self::Error> {
        self.inner
            .handle_linked_chunk_updates(linked_chunk_id, updates)
            .await
    }

    fn supports_deferred_search(&self) -> bool {
        self.inner.supports_deferred_search()
    }

    async fn persist_deferred_search(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
        updates: Vec<Update<Event, Gap>>,
        deferred: Vec<OwnedEventId>,
    ) -> Result<(), Self::Error> {
        self.inner
            .persist_deferred_search(linked_chunk_id, updates, deferred)
            .await
    }

    async fn deferred_search_rooms(&self) -> Result<Vec<DeferredSearchRoom>, Self::Error> {
        self.inner.deferred_search_rooms().await
    }

    async fn deferred_search_page(
        &self,
        room: &RoomId,
        through: i64,
        limit: usize,
    ) -> Result<Option<DeferredSearchPage>, Self::Error> {
        self.inner.deferred_search_page(room, through, limit).await
    }

    async fn acknowledge_deferred_search(
        &self,
        room: &RoomId,
        through: i64,
    ) -> Result<u64, Self::Error> {
        self.inner.acknowledge_deferred_search(room, through).await
    }

    async fn pending_search_ids(
        &self,
        room: &RoomId,
        events: Vec<OwnedEventId>,
    ) -> Result<Vec<OwnedEventId>, Self::Error> {
        self.inner.pending_search_ids(room, events).await
    }

    async fn load_all_chunks(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
    ) -> Result<Vec<RawChunk<Event, Gap>>, Self::Error> {
        self.inner.load_all_chunks(linked_chunk_id).await
    }

    async fn load_chunk_topology(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
    ) -> Result<PersistedChunkTopology, Self::Error> {
        self.inner.load_chunk_topology(linked_chunk_id).await
    }

    async fn load_all_chunks_metadata(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
    ) -> Result<Vec<ChunkMetadata>, Self::Error> {
        self.inner.load_all_chunks_metadata(linked_chunk_id).await
    }

    async fn load_last_chunk(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
    ) -> Result<(Option<RawChunk<Event, Gap>>, ChunkIdentifierGenerator), Self::Error> {
        self.inner.load_last_chunk(linked_chunk_id).await
    }

    async fn load_previous_chunk(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
        before_chunk_identifier: ChunkIdentifier,
    ) -> Result<Option<RawChunk<Event, Gap>>, Self::Error> {
        self.inner
            .load_previous_chunk(linked_chunk_id, before_chunk_identifier)
            .await
    }

    async fn load_chunk_events_before_position(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
        chunk_id: ChunkIdentifier,
        before_position: u64,
    ) -> Result<Option<RawChunk<Event, Gap>>, Self::Error> {
        let result = self
            .inner
            .load_chunk_events_before_position(linked_chunk_id, chunk_id, before_position)
            .await;
        if let Ok(Some(chunk)) = &result
            && let ChunkContent::Items(items) = &chunk.content
        {
            let bytes: u64 = items
                .iter()
                .map(|event| self.calls.record_event(event))
                .sum();
            self.calls
                .chunk_body_rows
                .fetch_add(items.len() as u64, Ordering::Relaxed);
            self.calls
                .chunk_body_bytes
                .fetch_add(bytes, Ordering::Relaxed);
        }
        result
    }

    async fn chunk_has_events_after_position(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
        chunk_id: ChunkIdentifier,
        after_position: u64,
    ) -> Result<bool, Self::Error> {
        self.inner
            .chunk_has_events_after_position(linked_chunk_id, chunk_id, after_position)
            .await
    }

    fn persisted_event_read_diagnostics(&self) -> PersistedEventReadDiagnostics {
        self.inner.persisted_event_read_diagnostics()
    }

    async fn load_thread_info(
        &self,
        room_id: &RoomId,
        thread_id: &EventId,
        insert_default_if_missing: bool,
    ) -> Result<Option<ThreadInfo>, Self::Error> {
        self.inner
            .load_thread_info(room_id, thread_id, insert_default_if_missing)
            .await
    }

    async fn update_thread_info(
        &self,
        room_id: &RoomId,
        thread_id: &EventId,
        thread_info: &ThreadInfo,
    ) -> Result<(), Self::Error> {
        self.inner
            .update_thread_info(room_id, thread_id, thread_info)
            .await
    }

    async fn clear_all_events(&self, room_id: Option<&RoomId>) -> Result<(), Self::Error> {
        self.inner.clear_all_events(room_id).await
    }

    async fn filter_duplicated_events(
        &self,
        linked_chunk_id: LinkedChunkId<'_>,
        events: Vec<OwnedEventId>,
    ) -> Result<Vec<(OwnedEventId, Position)>, Self::Error> {
        self.inner
            .filter_duplicated_events(linked_chunk_id, events)
            .await
    }

    async fn find_event(
        &self,
        room_id: &RoomId,
        event_id: &EventId,
    ) -> Result<Option<Event>, Self::Error> {
        let result = self.inner.find_event(room_id, event_id).await;
        if let Ok(Some(event)) = &result {
            let bytes = self.calls.record_event(event);
            self.calls
                .find_event_body_lookups
                .fetch_add(1, Ordering::Relaxed);
            self.calls
                .find_event_body_bytes
                .fetch_add(bytes, Ordering::Relaxed);
        }
        result
    }

    async fn find_event_relations(
        &self,
        room_id: &RoomId,
        event_id: &EventId,
        filter: Option<&[RelationType]>,
    ) -> Result<Vec<(Event, Option<Position>)>, Self::Error> {
        let result = self
            .inner
            .find_event_relations(room_id, event_id, filter)
            .await;
        self.calls.relation_queries.fetch_add(1, Ordering::Relaxed);
        if let Ok(related) = &result {
            let bytes: u64 = related
                .iter()
                .map(|(event, _)| self.calls.record_event(event))
                .sum();
            self.calls
                .relation_body_bytes
                .fetch_add(bytes, Ordering::Relaxed);
        }
        result
    }

    async fn find_events_before_timestamp(
        &self,
        room_id: &RoomId,
        cutoff_ms: u64,
    ) -> Result<Vec<Event>, Self::Error> {
        self.inner
            .find_events_before_timestamp(room_id, cutoff_ms)
            .await
    }

    async fn get_room_events(
        &self,
        room_id: &RoomId,
        event_type: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<Vec<Event>, Self::Error> {
        let result = self
            .inner
            .get_room_events(room_id, event_type, session_id)
            .await;
        if let Ok(events) = &result {
            let bytes: u64 = events
                .iter()
                .map(|event| self.calls.record_event(event))
                .sum();
            self.calls
                .all_room_rows
                .fetch_add(events.len() as u64, Ordering::Relaxed);
            self.calls
                .all_room_bytes
                .fetch_add(bytes, Ordering::Relaxed);
            if event_type == Some("m.room.message") {
                self.calls
                    .room_message_rows
                    .fetch_add(events.len() as u64, Ordering::Relaxed);
                self.calls
                    .room_message_bytes
                    .fetch_add(bytes, Ordering::Relaxed);
            }
            if event_type == Some("m.room.redaction") {
                self.calls
                    .room_redaction_rows
                    .fetch_add(events.len() as u64, Ordering::Relaxed);
                self.calls
                    .room_redaction_bytes
                    .fetch_add(bytes, Ordering::Relaxed);
            }
        }
        result
    }

    async fn save_event(&self, room_id: &RoomId, event: Event) -> Result<(), Self::Error> {
        self.inner.save_event(room_id, event).await
    }

    async fn close(&self) -> Result<(), Self::Error> {
        self.inner.close().await
    }

    async fn reopen(&self) -> Result<(), Self::Error> {
        self.inner.reopen().await
    }

    async fn optimize(&self) -> Result<(), Self::Error> {
        self.inner.optimize().await
    }

    async fn get_size(&self) -> Result<Option<usize>, Self::Error> {
        self.inner.get_size().await
    }
}

struct Fixture {
    _server: MatrixMockServer,
    client: Client,
    session: MatrixClientSession,
    calls: Arc<StoreCalls>,
    index_dir: tempfile::TempDir,
    _state_dir: tempfile::TempDir,
    _cache_dir: tempfile::TempDir,
}

fn index_store(path: &Path) -> SearchIndexStoreKind {
    SearchIndexStoreKind::encrypted_directory_ngram(
        path.to_owned(),
        TEST_INDEX_KEY.to_owned(),
        2,
        4,
    )
    .expect("valid ngram bounds")
}

async fn fixture(room_id: &RoomId) -> Fixture {
    fixture_with_lock(room_id, CrossProcessLockConfig::SingleProcess).await
}

async fn fixture_with_lock(room_id: &RoomId, lock_config: CrossProcessLockConfig) -> Fixture {
    let server = MatrixMockServer::new().await;
    let index_dir = tempfile::tempdir().unwrap();
    let state_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let state_config = SqliteStoreConfig::new(state_dir.path()).passphrase(Some(TEST_STORE_KEY));
    let cache_config = SqliteStoreConfig::new(cache_dir.path()).passphrase(Some(TEST_STORE_KEY));
    let state_store = SqliteStateStore::open_with_config(&state_config)
        .await
        .unwrap();
    let media_store = SqliteMediaStore::open_with_config(&cache_config)
        .await
        .unwrap();
    let crypto_store = SqliteCryptoStore::open_with_config(&state_config)
        .await
        .unwrap();
    let event_cache_store = SqliteEventCacheStore::open_with_config(&cache_config)
        .await
        .unwrap();
    let calls = Arc::new(StoreCalls::default());
    let counting = CountingStore {
        inner: event_cache_store,
        calls: calls.clone(),
    };
    let store_config = StoreConfig::new(lock_config)
        .state_store(state_store)
        .event_cache_store(counting)
        .media_store(media_store)
        .crypto_store(crypto_store);
    let store = index_store(index_dir.path());
    let client = server
        .client_builder()
        .on_builder(move |builder| builder.store_config(store_config).search_index_store(store))
        .build()
        .await;
    server
        .sync_room(&client, JoinedRoomBuilder::new(room_id))
        .await;
    let session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )
    .with_search_index_store_for_testing(
        index_dir.path(),
        MatrixSearchIndexKey::new(TEST_INDEX_KEY),
    );
    Fixture {
        _server: server,
        client,
        session,
        calls,
        index_dir,
        _state_dir: state_dir,
        _cache_dir: cache_dir,
    }
}

async fn restart_fixture(fixture: Fixture, room_id: &RoomId) -> Fixture {
    let Fixture {
        _server: server,
        client,
        session,
        calls,
        index_dir,
        _state_dir: state_dir,
        _cache_dir: cache_dir,
    } = fixture;
    drop(session);
    drop(client);

    let state_config = SqliteStoreConfig::new(state_dir.path()).passphrase(Some(TEST_STORE_KEY));
    let cache_config = SqliteStoreConfig::new(cache_dir.path()).passphrase(Some(TEST_STORE_KEY));
    let state_store = SqliteStateStore::open_with_config(&state_config)
        .await
        .unwrap();
    let media_store = SqliteMediaStore::open_with_config(&cache_config)
        .await
        .unwrap();
    let crypto_store = SqliteCryptoStore::open_with_config(&state_config)
        .await
        .unwrap();
    let event_cache_store = SqliteEventCacheStore::open_with_config(&cache_config)
        .await
        .unwrap();
    let counting = CountingStore {
        inner: event_cache_store,
        calls: calls.clone(),
    };
    let store_config = StoreConfig::new(CrossProcessLockConfig::SingleProcess)
        .state_store(state_store)
        .event_cache_store(counting)
        .media_store(media_store)
        .crypto_store(crypto_store);
    let store = index_store(index_dir.path());
    let client = server
        .client_builder()
        .on_builder(move |builder| builder.store_config(store_config).search_index_store(store))
        .build()
        .await;
    let session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )
    .with_search_index_store_for_testing(
        index_dir.path(),
        MatrixSearchIndexKey::new(TEST_INDEX_KEY),
    );
    let _ = room_id;
    Fixture {
        _server: server,
        client,
        session,
        calls,
        index_dir,
        _state_dir: state_dir,
        _cache_dir: cache_dir,
    }
}

fn messages(room_id: &RoomId, count: usize, prefix: &str) -> Vec<TimelineEvent> {
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    (0..count)
        .map(|n| {
            let id = EventId::parse(format!("${prefix}{n:04}:example.invalid")).unwrap();
            factory
                .text_msg(format!("{prefix} synthetic payload {n}"))
                .server_ts(1_000 + n as u64)
                .event_id(&id)
                .into_event()
        })
        .collect()
}

fn unapplied_redaction(event_id: &str, target: &str) -> TimelineEvent {
    let payload = json!({
        "type": "m.room.redaction",
        "event_id": event_id,
        "sender": "@writer:example.invalid",
        "origin_server_ts": 9_000,
        "redacts": target,
        "content": { "redacts": target },
    });
    TimelineEvent::from_plaintext(Raw::from_json_string(payload.to_string()).unwrap())
}

async fn save_events(client: &Client, room_id: &RoomId, events: &[TimelineEvent]) {
    let store = client.event_cache_store().lock().await.unwrap();
    let store = store.as_clean().unwrap();
    for event in events {
        store.save_event(room_id, event.clone()).await.unwrap();
    }
}

async fn save_events_in_room_chunk(client: &Client, room_id: &RoomId, events: &[TimelineEvent]) {
    let state = client.event_cache_store().lock().await.unwrap();
    let store = match state {
        matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Clean(store)
        | matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Dirty(store) => store,
    };
    let chunk = ChunkIdentifier::new(0);
    store
        .handle_linked_chunk_updates(
            LinkedChunkId::Room(room_id),
            vec![
                Update::NewItemsChunk {
                    previous: None,
                    new: chunk,
                    next: None,
                },
                Update::PushItems {
                    at: Position::new(chunk, 0),
                    items: events.to_vec(),
                },
            ],
        )
        .await
        .unwrap();
}

async fn append_room_chunk_event(
    client: &Client,
    room_id: &RoomId,
    position: usize,
    event: TimelineEvent,
) {
    let state = client.event_cache_store().lock().await.unwrap();
    let store = match state {
        matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Clean(store)
        | matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Dirty(store) => store,
    };
    let chunk = ChunkIdentifier::new(0);
    store
        .handle_linked_chunk_updates(
            LinkedChunkId::Room(room_id),
            vec![Update::PushItems {
                at: Position::new(chunk, position),
                items: vec![event],
            }],
        )
        .await
        .unwrap();
}

async fn save_thread_chunk_event(
    client: &Client,
    room_id: &RoomId,
    thread_root: &EventId,
    event: TimelineEvent,
) {
    let state = client.event_cache_store().lock().await.unwrap();
    let store = match state {
        matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Clean(store)
        | matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Dirty(store) => store,
    };
    let chunk = ChunkIdentifier::new(0);
    store
        .handle_linked_chunk_updates(
            LinkedChunkId::Thread(room_id, thread_root),
            vec![
                Update::NewItemsChunk {
                    previous: None,
                    new: chunk,
                    next: None,
                },
                Update::PushItems {
                    at: Position::new(chunk, 0),
                    items: vec![event],
                },
            ],
        )
        .await
        .unwrap();
}

async fn sync_redaction(
    fixture: &Fixture,
    room_id: &RoomId,
    target: &EventId,
    redaction_id: &EventId,
) -> TimelineEvent {
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    fixture
        ._server
        .mock_sync()
        .ok_and_run(&fixture.client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(factory.redaction(target).event_id(redaction_id)),
            );
        })
        .await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            if let Some(event) = cache.find_event(redaction_id).await.unwrap() {
                break event;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the event cache stores the redaction")
}

async fn sync_event(
    fixture: &Fixture,
    room_id: &RoomId,
    event: &TimelineEvent,
    event_id: &EventId,
) -> TimelineEvent {
    fixture
        ._server
        .mock_sync()
        .ok_and_run(&fixture.client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id).add_timeline_event(event.raw().clone()),
            );
        })
        .await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            if let Some(event) = cache.find_event(event_id).await.unwrap() {
                break event;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the event cache stores the synced event")
}

async fn search_hits(client: &Client, room_id: &RoomId, query: &str) -> usize {
    client
        .get_room(room_id)
        .unwrap()
        .search(query, 20, None)
        .await
        .unwrap()
        .total_count
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replaying_an_indexed_batch_reads_each_message_at_most_once() {
    let room_id = room_id!("!budget-replay:example.invalid");
    let fixture = fixture(room_id).await;
    let count = 50;
    let events = messages(room_id, count, "replayword");
    save_events(&fixture.client, room_id, &events).await;

    index_room_events_now(&fixture.session, room_id.as_str(), events.clone())
        .await
        .unwrap();
    let writes_after_first = fixture
        .session
        .search_membership_diagnostics()
        .effective_writes_total;
    assert!(writes_after_first > 0);
    let record = fixture
        .index_dir
        .path()
        .join(room_id.as_str())
        .join("meta.json");
    let committed = std::fs::read(&record).unwrap();
    let expected_bytes: u64 = events
        .iter()
        .map(|event| event.raw().json().get().len() as u64)
        .sum();

    for _ in 0..2 {
        let before = fixture.calls.snapshot();
        let committed_now = index_room_events_now_for_origin_committed(
            &fixture.session,
            room_id.as_str(),
            events.clone(),
            HistoryOrigin::Crawler,
        )
        .await
        .unwrap();
        let delta = delta(fixture.calls.snapshot(), before);
        assert!(!committed_now);
        assert_eq!(delta.find_event_body_lookups, count as u64);
        assert_eq!(delta.find_event_body_bytes, expected_bytes);
        assert_eq!(delta.relation_queries, count as u64);
        assert_eq!(delta.relation_body_bytes, 0);
        assert_eq!(delta.room_message_rows, 0);
        assert_eq!(delta.room_message_bytes, 0);
    }
    assert_eq!(
        fixture
            .session
            .search_membership_diagnostics()
            .effective_writes_total,
        writes_after_first
    );
    assert_eq!(std::fs::read(&record).unwrap(), committed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_redaction_reads_nothing_without_a_committed_index() {
    let room_id = room_id!("!budget-no-index:example.invalid");
    let fixture = fixture(room_id).await;
    let events = messages(room_id, 200, "noindexword");
    save_events(&fixture.client, room_id, &events).await;
    let redaction = unapplied_redaction("$redaction:example.invalid", "$absent:example.invalid");

    for _ in 0..2 {
        let before = fixture.calls.snapshot();
        index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
            .await
            .unwrap();
        let delta = delta(fixture.calls.snapshot(), before);
        assert_eq!(delta.find_event_body_lookups, 0);
        assert_eq!(delta.find_event_body_bytes, 0);
        assert_eq!(delta.room_message_rows, 0);
        assert_eq!(delta.room_message_bytes, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_bundle_redaction_restores_text_and_replays_without_a_room_scan() {
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;

    let room_id = room_id!("!budget-bundle:example.invalid");
    let fixture = fixture(room_id).await;
    let root = event_id!("$root:example.invalid");
    let edit = event_id!("$edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let root_event = factory
        .text_msg("originalwording")
        .server_ts(50)
        .event_id(root)
        .with_bundled_edit(
            factory
                .text_msg("* deletedsecret")
                .server_ts(100)
                .event_id(edit)
                .edit(
                    root,
                    RoomMessageEventContentWithoutRelation::text_plain("deletedsecret"),
                ),
        )
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&root_event)).await;

    // Index the legacy bundle through the SDK guard, as the live subscriber
    // did before this read path existed, so the replacement is bundle-only.
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(root_event), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "deletedsecret").await,
        1
    );
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    assert!(cache.find_event(edit).await.unwrap().is_none());

    let redaction_id = event_id!("$redaction:example.invalid");
    fixture
        ._server
        .mock_sync()
        .ok_and_run(&fixture.client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(factory.redaction(edit).event_id(redaction_id)),
            );
        })
        .await;
    let redaction = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            if let Some(event) = cache.find_event(redaction_id).await.unwrap() {
                break event;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the event cache stores the redaction");
    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
        .await
        .unwrap();
    let first = delta(fixture.calls.snapshot(), before);
    assert_eq!(
        first.room_message_rows, 1,
        "one bounded legacy bundle repair scan"
    );
    assert_eq!(first.room_redaction_rows, 1);
    assert_eq!(first.all_room_rows, 2);
    assert_eq!(
        search_hits(&fixture.client, room_id, "deletedsecret").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalwording").await,
        1
    );

    for _ in 0..2 {
        let before = fixture.calls.snapshot();
        index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
            .await
            .unwrap();
        let delta = delta(fixture.calls.snapshot(), before);
        assert_eq!(
            delta.room_message_rows, 0,
            "replay must not rescan the room"
        );
        assert_eq!(delta.room_message_bytes, 0);
        assert_eq!(delta.room_redaction_rows, 0);
        assert_eq!(delta.all_room_rows, 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_redaction_with_an_index_never_scans_the_room() {
    let room_id = room_id!("!budget-absent-indexed:example.invalid");
    let fixture = fixture(room_id).await;
    let count = 50;
    let events = messages(room_id, count, "absentword");
    save_events_in_room_chunk(&fixture.client, room_id, &events).await;
    index_room_events_now(&fixture.session, room_id.as_str(), events)
        .await
        .unwrap();
    let redaction = unapplied_redaction("$redaction:example.invalid", "$absent:example.invalid");
    append_room_chunk_event(&fixture.client, room_id, count, redaction.clone()).await;

    let assert_no_scan = |delta: CallSnapshot| {
        assert_eq!(delta.room_message_rows, 0);
        assert_eq!(delta.room_message_bytes, 0);
        assert_eq!(delta.room_redaction_rows, 0);
        assert_eq!(delta.room_redaction_bytes, 0);
        assert_eq!(delta.all_room_rows, 0);
        assert_eq!(delta.all_room_bytes, 0);
        assert_eq!(delta.find_event_body_lookups, 0);
        assert_eq!(delta.find_event_body_bytes, 0);
        assert_eq!(delta.relation_queries, 0);
        assert_eq!(delta.relation_body_bytes, 0);
        assert_eq!(delta.chunk_body_rows, 0);
        assert_eq!(delta.chunk_body_bytes, 0);
    };

    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
        .await
        .unwrap();
    assert_no_scan(delta(fixture.calls.snapshot(), before));

    for _ in 0..2 {
        let before = fixture.calls.snapshot();
        index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
            .await
            .unwrap();
        assert_no_scan(delta(fixture.calls.snapshot(), before));
    }

    // Evict this room from the 16-room in-memory cache by indexing other
    // rooms: the durable sidecar and chunk snapshot still avoid any scan.
    for n in 0..16 {
        let other = RoomId::parse(format!("!budget-evict-{n}:example.invalid")).unwrap();
        fixture
            ._server
            .sync_room(&fixture.client, JoinedRoomBuilder::new(&other))
            .await;
        let event = messages(&other, 1, &format!("evict{n}word"));
        save_events(&fixture.client, &other, &event).await;
        index_room_events_now(&fixture.session, other.as_str(), event)
            .await
            .unwrap();
    }
    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
        .await
        .unwrap();
    assert_no_scan(delta(fixture.calls.snapshot(), before));

    // Simulated restart: the durable sidecar and its chunk snapshot replace
    // any room-wide scan. Warm the SDK room cache first: its construction
    // scans stored redactions once independently of this read path.
    let fixture = restart_fixture(fixture, room_id).await;
    let _ = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_no_scan(delta(fixture.calls.snapshot(), before));
}

#[derive(Clone, Copy)]
enum Recovery {
    Eviction,
    Restart,
}

async fn late_utd_decryption_recovers(room_id: &RoomId, recovery: Recovery) {
    let mut fixture = fixture(room_id).await;
    let seed = messages(room_id, 1, "seedword");
    save_events(&fixture.client, room_id, &seed).await;
    index_room_events_now(&fixture.session, room_id.as_str(), seed)
        .await
        .unwrap();

    let root = event_id!("$utd-root:example.invalid");
    let edit = event_id!("$utd-edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let decrypted_root = factory
        .text_msg("originalutdword")
        .server_ts(50)
        .event_id(root)
        .with_bundled_edit(
            factory
                .text_msg("* secretutdword")
                .server_ts(100)
                .event_id(edit)
                .edit(
                    root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretutdword"),
                ),
        )
        .into_event();
    let mut utd_json: serde_json::Value =
        serde_json::from_str(decrypted_root.raw().json().get()).unwrap();
    utd_json["type"] = json!("m.room.encrypted");
    utd_json["content"] = json!({
        "algorithm": "m.megolm.v1.aes-sha2",
        "ciphertext": "synthetic-ciphertext",
        "session_id": "synthetic-session",
        "sender_key": "synthetic-sender-key",
    });
    // The initial UTD must not carry the plaintext bundled replacement.
    utd_json.as_object_mut().unwrap().remove("unsigned");
    let utd_raw: Raw<AnySyncTimelineEvent> = Raw::from_json_string(utd_json.to_string()).unwrap();
    let utd = TimelineEvent::from_utd(
        utd_raw,
        UnableToDecryptInfo {
            session_id: Some("synthetic-session".into()),
            reason: UnableToDecryptReason::MissingMegolmSession {
                withheld_code: None,
            },
        },
    );
    save_events(&fixture.client, room_id, std::slice::from_ref(&utd)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![utd])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretutdword").await,
        0
    );

    // The room key arrives: replace the UTD root in place with the decrypted
    // root, then index its bundled edit as a legacy-style root document.
    save_events(
        &fixture.client,
        room_id,
        std::slice::from_ref(&decrypted_root),
    )
    .await;
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(decrypted_root), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretutdword").await,
        1
    );

    match recovery {
        Recovery::Eviction => {
            for n in 0..16 {
                let other =
                    RoomId::parse(format!("!budget-utd-evict-{n}:example.invalid")).unwrap();
                fixture
                    ._server
                    .sync_room(&fixture.client, JoinedRoomBuilder::new(&other))
                    .await;
                let event = messages(&other, 1, &format!("utdevict{n}word"));
                save_events(&fixture.client, &other, &event).await;
                index_room_events_now(&fixture.session, other.as_str(), event)
                    .await
                    .unwrap();
            }
        }
        Recovery::Restart => {
            fixture = restart_fixture(fixture, room_id).await;
            let _ = fixture
                .client
                .event_cache()
                .unwrap()
                .room(room_id)
                .await
                .unwrap();
        }
    }

    let redaction = sync_redaction(
        &fixture,
        room_id,
        edit,
        event_id!("$utd-redaction:example.invalid"),
    )
    .await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretutdword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalutdword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_decryption_of_a_utd_root_keeps_bundle_redaction_working() {
    let room_id = room_id!("!budget-late-utd:example.invalid");
    late_utd_decryption_recovers(room_id, Recovery::Eviction).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_decryption_of_a_utd_root_survives_restart() {
    let room_id = room_id!("!budget-late-utd-restart:example.invalid");
    late_utd_decryption_recovers(room_id, Recovery::Restart).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn out_of_band_save_event_updates_the_bundle_index() {
    let room_id = room_id!("!budget-oob-save:example.invalid");
    let fixture = fixture(room_id).await;
    let root = event_id!("$oob-root:example.invalid");
    let edit = event_id!("$oob-edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let original = factory
        .text_msg("originaloobword")
        .server_ts(50)
        .event_id(root)
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&original)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![original])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "originaloobword").await,
        1
    );

    // Out-of-band update of a known root adds a bundled edit.
    let updated = factory
        .text_msg("originaloobword")
        .server_ts(50)
        .event_id(root)
        .with_bundled_edit(
            factory
                .text_msg("* secretoobword")
                .server_ts(100)
                .event_id(edit)
                .edit(
                    root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretoobword"),
                ),
        )
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&updated)).await;
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(updated), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretoobword").await,
        1
    );

    let redaction = sync_redaction(
        &fixture,
        room_id,
        edit,
        event_id!("$oob-redaction:example.invalid"),
    )
    .await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretoobword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originaloobword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn thread_chunk_root_is_resolved_without_a_room_scan() {
    let room_id = room_id!("!budget-thread:example.invalid");
    let fixture = fixture(room_id).await;
    let thread_root = event_id!("$thread-root:example.invalid");
    let reply = event_id!("$thread-reply:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let reply_event = factory
        .text_msg("thread reply")
        .server_ts(20)
        .event_id(reply)
        .in_thread(thread_root, reply)
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&reply_event)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![reply_event])
        .await
        .unwrap();

    let root = event_id!("$thread-bundle-root:example.invalid");
    let edit = event_id!("$thread-bundle-edit:example.invalid");
    let bundled = factory
        .text_msg("originalthreadword")
        .server_ts(50)
        .event_id(root)
        .with_bundled_edit(
            factory
                .text_msg("* secretthreadword")
                .server_ts(100)
                .event_id(edit)
                .edit(
                    root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretthreadword"),
                ),
        )
        .into_event();
    save_thread_chunk_event(&fixture.client, room_id, thread_root, bundled.clone()).await;
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(bundled), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretthreadword").await,
        1
    );

    let redaction = sync_redaction(
        &fixture,
        room_id,
        edit,
        event_id!("$thread-redaction:example.invalid"),
    )
    .await;
    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    let delta = delta(fixture.calls.snapshot(), before);
    assert_eq!(delta.all_room_rows, 0, "thread chunk delta is bounded");
    assert_eq!(delta.room_redaction_rows, 0);
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretthreadword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalthreadword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dirty_lock_state_rebuilds_the_bundle_index() {
    let room_id = room_id!("!budget-dirty:example.invalid");
    let fixture =
        fixture_with_lock(room_id, CrossProcessLockConfig::multi_process("process_a")).await;
    let seed = messages(room_id, 5, "dirtyword");
    save_events(&fixture.client, room_id, &seed).await;
    index_room_events_now(&fixture.session, room_id.as_str(), seed)
        .await
        .unwrap();

    let root = event_id!("$dirty-root:example.invalid");
    let edit = event_id!("$dirty-edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let bundled = factory
        .text_msg("originaldirtyword")
        .server_ts(50)
        .event_id(root)
        .with_bundled_edit(
            factory
                .text_msg("* secretdirtyword")
                .server_ts(100)
                .event_id(edit)
                .edit(
                    root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretdirtyword"),
                ),
        )
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&bundled)).await;
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(bundled), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretdirtyword").await,
        1
    );

    let redaction = sync_redaction(
        &fixture,
        room_id,
        edit,
        event_id!("$dirty-redaction:example.invalid"),
    )
    .await;

    // Another process writes and releases the cross-process lease; our next
    // lock acquisition is Dirty.
    let cache_config =
        SqliteStoreConfig::new(fixture._cache_dir.path()).passphrase(Some(TEST_STORE_KEY));
    let other = SqliteEventCacheStore::open_with_config(&cache_config)
        .await
        .unwrap();
    assert!(
        other
            .try_take_leased_lock(60_000, "default", "process_b")
            .await
            .unwrap()
            .is_some()
    );
    let _ = other
        .try_take_leased_lock(0, "default", "process_b")
        .await
        .unwrap();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretdirtyword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originaldirtyword").await,
        1
    );

    // The dirty latch persists until the SDK reloads its state; an
    // absent-target redaction must not rescan the room on every call.
    let absent = unapplied_redaction(
        "$dirty-absent-redaction:example.invalid",
        "$dirty-absent-target:example.invalid",
    );
    for _ in 0..2 {
        let before = fixture.calls.snapshot();
        index_room_events_now(&fixture.session, room_id.as_str(), vec![absent.clone()])
            .await
            .unwrap();
        let delta = delta(fixture.calls.snapshot(), before);
        assert_eq!(delta.room_message_rows, 0);
        assert_eq!(delta.room_redaction_rows, 0);
        assert_eq!(delta.all_room_rows, 0);
    }
    drop(other);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_messages_skip_store_body_reads() {
    let room_id = room_id!("!budget-resident-plain:example.invalid");
    let fixture = fixture(room_id).await;
    let count = 20;
    let events = messages(room_id, count, "residentword");
    save_events_in_room_chunk(&fixture.client, room_id, &events).await;
    let fixture = restart_fixture(fixture, room_id).await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    assert_eq!(cache.events().await.unwrap().len(), count);
    index_room_events_now(&fixture.session, room_id.as_str(), events.clone())
        .await
        .unwrap();

    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), events)
        .await
        .unwrap();
    let replay = delta(fixture.calls.snapshot(), before);
    assert_eq!(replay.find_event_body_lookups, 0);
    assert_eq!(replay.find_event_body_bytes, 0);
    assert_eq!(replay.relation_queries, count as u64);
    assert_eq!(replay.room_message_rows, 0);
    assert_eq!(replay.all_room_rows, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resident_messages_prefer_fresher_in_memory_state() {
    let room_id = room_id!("!budget-resident:example.invalid");
    let fixture = fixture(room_id).await;
    let root = event_id!("$resident-root:example.invalid");
    let fresh_edit = event_id!("$resident-fresh:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let fresh = factory
        .text_msg("originalresidentword")
        .server_ts(50)
        .event_id(root)
        .with_bundled_edit(
            factory
                .text_msg("* freshresidentword")
                .server_ts(100)
                .event_id(fresh_edit)
                .edit(
                    root,
                    RoomMessageEventContentWithoutRelation::text_plain("freshresidentword"),
                ),
        )
        .into_event();
    save_events_in_room_chunk(&fixture.client, room_id, std::slice::from_ref(&fresh)).await;
    let fixture = restart_fixture(fixture, room_id).await;
    let (cache, _handles) = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    assert_eq!(cache.events().await.unwrap().len(), 1);

    // Overwrite the stored copy with an older version: the resident copy is
    // fresher and must win.
    let stale = factory
        .text_msg("originalresidentword")
        .server_ts(50)
        .event_id(root)
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&stale)).await;

    index_room_events_now(&fixture.session, room_id.as_str(), vec![fresh.clone()])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "freshresidentword").await,
        1
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalresidentword").await,
        0
    );

    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![fresh])
        .await
        .unwrap();
    let replay = delta(fixture.calls.snapshot(), before);
    assert_eq!(
        replay.find_event_body_lookups, 1,
        "only the bundle edit check"
    );
    assert_eq!(replay.relation_queries, 1);
    assert_eq!(replay.all_room_rows, 0);
    assert_eq!(
        search_hits(&fixture.client, room_id, "freshresidentword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replaying_revalidates_when_an_edit_or_redaction_arrives() {
    let room_id = room_id!("!budget-revalidate:example.invalid");
    let fixture = fixture(room_id).await;
    let root = event_id!("$revalidate-root:example.invalid");
    let edit1 = event_id!("$revalidate-edit1:example.invalid");
    let edit2 = event_id!("$revalidate-edit2:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let root_event = factory
        .text_msg("originalrevalidateword")
        .server_ts(50)
        .event_id(root)
        .into_event();
    let edit1_event = factory
        .text_msg("* firstrevalidateword")
        .server_ts(100)
        .event_id(edit1)
        .edit(
            root,
            RoomMessageEventContentWithoutRelation::text_plain("firstrevalidateword"),
        )
        .into_event();
    save_events(
        &fixture.client,
        room_id,
        &[root_event.clone(), edit1_event.clone()],
    )
    .await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![root_event.clone()])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "firstrevalidateword").await,
        1
    );

    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![root_event.clone()])
        .await
        .unwrap();
    let replay = delta(fixture.calls.snapshot(), before);
    assert_eq!(replay.room_message_rows, 0);

    // A newer edit arrives between replays.
    let edit2_event = factory
        .text_msg("* secondrevalidateword")
        .server_ts(150)
        .event_id(edit2)
        .edit(
            root,
            RoomMessageEventContentWithoutRelation::text_plain("secondrevalidateword"),
        )
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&edit2_event)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![root_event])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "firstrevalidateword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "secondrevalidateword").await,
        1
    );

    // A redaction of the newer edit arrives between replays.
    let redaction = sync_redaction(
        &fixture,
        room_id,
        edit2,
        event_id!("$revalidate-redaction:example.invalid"),
    )
    .await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secondrevalidateword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "firstrevalidateword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multiple_events_for_one_root_resolve_it_once() {
    let room_id = room_id!("!budget-one-root:example.invalid");
    let fixture = fixture(room_id).await;
    let root = event_id!("$multi-root:example.invalid");
    let edit1 = event_id!("$multi-edit1:example.invalid");
    let edit2 = event_id!("$multi-edit2:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let root_event = factory
        .text_msg("originalmultiword")
        .server_ts(50)
        .event_id(root)
        .into_event();
    let edit1_event = factory
        .text_msg("* firstmultiword")
        .server_ts(100)
        .event_id(edit1)
        .edit(
            root,
            RoomMessageEventContentWithoutRelation::text_plain("firstmultiword"),
        )
        .into_event();
    let edit2_event = factory
        .text_msg("* secondmultiword")
        .server_ts(150)
        .event_id(edit2)
        .edit(
            root,
            RoomMessageEventContentWithoutRelation::text_plain("secondmultiword"),
        )
        .into_event();
    let batch = vec![root_event, edit1_event, edit2_event];
    save_events(&fixture.client, room_id, &batch).await;
    index_room_events_now(&fixture.session, room_id.as_str(), batch.clone())
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secondmultiword").await,
        1
    );

    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), batch)
        .await
        .unwrap();
    let replay = delta(fixture.calls.snapshot(), before);
    assert_eq!(replay.find_event_body_lookups, 1);
    assert_eq!(replay.relation_queries, 1);
    assert_eq!(replay.room_message_rows, 0);
    assert_eq!(replay.all_room_rows, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chunk_addition_is_not_swallowed_by_record_events_fingerprint() {
    let room_id = room_id!("!budget-record-events:example.invalid");
    let fixture = fixture(room_id).await;
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let seed_root = event_id!("$record-seed:example.invalid");
    let seed_event = factory
        .text_msg("seedrecordword")
        .server_ts(10)
        .event_id(seed_root)
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&seed_event)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![seed_event])
        .await
        .unwrap();

    let unseen_root = event_id!("$record-unseen-root:example.invalid");
    let unseen_edit = event_id!("$record-unseen-edit:example.invalid");
    let unseen_event = factory
        .text_msg("originalunseenword")
        .server_ts(50)
        .event_id(unseen_root)
        .with_bundled_edit(
            factory
                .text_msg("* secretunseenword")
                .server_ts(100)
                .event_id(unseen_edit)
                .edit(
                    unseen_root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretunseenword"),
                ),
        )
        .into_event();
    let unseen_event = sync_event(&fixture, room_id, &unseen_event, unseen_root).await;
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(unseen_event), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretunseenword").await,
        1
    );

    // A later batch records a new message root. Its fingerprint update must not
    // swallow the earlier unobserved chunk addition.
    let batch_root = event_id!("$record-batch-root:example.invalid");
    let batch_event = factory
        .text_msg("batchrecordword")
        .server_ts(60)
        .event_id(batch_root)
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&batch_event)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![batch_event])
        .await
        .unwrap();

    let redaction = sync_redaction(
        &fixture,
        room_id,
        unseen_edit,
        event_id!("$record-redaction:example.invalid"),
    )
    .await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretunseenword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalunseenword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_batch_without_index_keeps_incomplete_with_unseen_stored_items() {
    let room_id = room_id!("!budget-record-first:example.invalid");
    let fixture = fixture(room_id).await;
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let batch_root = event_id!("$first-batch-root:example.invalid");
    let batch_event = factory
        .text_msg("batchfirstword")
        .server_ts(10)
        .event_id(batch_root)
        .into_event();
    let unseen_root = event_id!("$first-unseen-root:example.invalid");
    let unseen_edit = event_id!("$first-unseen-edit:example.invalid");
    let unseen_event = factory
        .text_msg("originalfirstword")
        .server_ts(50)
        .event_id(unseen_root)
        .with_bundled_edit(
            factory
                .text_msg("* secretfirstword")
                .server_ts(100)
                .event_id(unseen_edit)
                .edit(
                    unseen_root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretfirstword"),
                ),
        )
        .into_event();
    let batch_event = sync_event(&fixture, room_id, &batch_event, batch_root).await;
    let unseen_event = sync_event(&fixture, room_id, &unseen_event, unseen_root).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![batch_event])
        .await
        .unwrap();

    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(unseen_event), &cache, room_id, &rules)
            .await
            .unwrap();
    }
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretfirstword").await,
        1
    );

    let redaction = sync_redaction(
        &fixture,
        room_id,
        unseen_edit,
        event_id!("$first-redaction:example.invalid"),
    )
    .await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "secretfirstword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalfirstword").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mixed_batch_keeps_redaction_of_root_when_edit_is_redacted() {
    let room_id = room_id!("!budget-mixed-redaction:example.invalid");
    let fixture = fixture(room_id).await;
    let root = event_id!("$mixed-root:example.invalid");
    let edit = event_id!("$mixed-edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let root_event = factory
        .text_msg("originalmixedword")
        .server_ts(50)
        .event_id(root)
        .into_event();
    let edit_event = factory
        .text_msg("* editedmixedword")
        .server_ts(100)
        .event_id(edit)
        .edit(
            root,
            RoomMessageEventContentWithoutRelation::text_plain("editedmixedword"),
        )
        .into_event();
    save_events(&fixture.client, room_id, &[root_event.clone(), edit_event]).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![root_event])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "editedmixedword").await,
        1
    );

    sync_redaction(
        &fixture,
        room_id,
        edit,
        event_id!("$mixed-edit-redaction:example.invalid"),
    )
    .await;
    let redacted_edit = {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        cache
            .find_event(edit)
            .await
            .unwrap()
            .expect("redacted edit cached")
    };
    assert!(
        super::cached_root(edit, &redacted_edit).is_none(),
        "the redacted edit no longer carries its relation"
    );

    let redaction_root =
        unapplied_redaction("$mixed-root-redaction:example.invalid", root.as_str());
    index_room_events_now(
        &fixture.session,
        room_id.as_str(),
        vec![redacted_edit, redaction_root],
    )
    .await
    .unwrap();
    assert_eq!(
        search_hits(&fixture.client, room_id, "editedmixedword").await,
        0
    );
    assert_eq!(
        search_hits(&fixture.client, room_id, "originalmixedword").await,
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dirty_lock_without_rebuild_does_not_suppress_later_missing_target() {
    let room_id = room_id!("!budget-dirty-latch:example.invalid");
    let fixture = fixture(room_id).await;
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));

    let first_root = event_id!("$dirty-latch-first-root:example.invalid");
    let first_edit = event_id!("$dirty-latch-first-edit:example.invalid");
    let first_event = factory
        .text_msg("originaldirtyfirstword")
        .server_ts(50)
        .event_id(first_root)
        .with_bundled_edit(
            factory
                .text_msg("* secretdirtyfirstword")
                .server_ts(100)
                .event_id(first_edit)
                .edit(
                    first_root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretdirtyfirstword"),
                ),
        )
        .into_event();
    save_events(&fixture.client, room_id, std::slice::from_ref(&first_event)).await;
    index_room_events_now(&fixture.session, room_id.as_str(), vec![first_event])
        .await
        .unwrap();

    let second_root = event_id!("$dirty-latch-second-root:example.invalid");
    let second_edit = event_id!("$dirty-latch-second-edit:example.invalid");
    let second_event = factory
        .text_msg("originaldirtysecondword")
        .server_ts(150)
        .event_id(second_root)
        .with_bundled_edit(
            factory
                .text_msg("* secretdirtysecondword")
                .server_ts(200)
                .event_id(second_edit)
                .edit(
                    second_root,
                    RoomMessageEventContentWithoutRelation::text_plain("secretdirtysecondword"),
                ),
        )
        .into_event();
    save_events(
        &fixture.client,
        room_id,
        std::slice::from_ref(&second_event),
    )
    .await;
    {
        let (cache, _handles) = fixture
            .client
            .event_cache()
            .unwrap()
            .room(room_id)
            .await
            .unwrap();
        let rules = fixture
            .client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = fixture.client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(second_event), &cache, room_id, &rules)
            .await
            .unwrap();
    }

    let room = fixture.client.get_room(room_id).unwrap();
    let (room_cache, _handles) = fixture
        .client
        .event_cache()
        .unwrap()
        .room(room_id)
        .await
        .unwrap();
    let rules = room.clone_info().room_version_rules_or_default().redaction;
    let room_dir = fixture.index_dir.path().join(room_id.as_str());
    let key = MatrixSearchIndexKey::new(TEST_INDEX_KEY);
    let bundle_ctx = super::BundleContext::new(
        fixture.session.search_membership(),
        Some(&room_dir),
        Some(&key),
    );
    let state = fixture.client.event_cache_store().lock().await.unwrap();
    let store = state.as_clean().unwrap();

    // The first target resolves from the existing sidecar, so no legacy scan
    // runs. Under a dirty lock that must not latch dirty_rebuilt.
    let first = bundle_ctx
        .lookup(
            &room,
            &room_cache,
            store,
            true,
            &HashSet::from([first_edit.to_owned()]),
            &[],
            &rules,
        )
        .await
        .unwrap();
    assert!(first.contains(&first_root.to_owned()));

    let second = bundle_ctx
        .lookup(
            &room,
            &room_cache,
            store,
            true,
            &HashSet::from([second_edit.to_owned()]),
            &[],
            &rules,
        )
        .await
        .unwrap();
    assert!(second.contains(&second_root.to_owned()));
}
