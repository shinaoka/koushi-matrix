//! #2724 part 6: synthetic read-budget checks for the index write/read path.
//!
//! A counting event-cache store wrapper records logical store calls and the
//! encoded bytes of every event body returned by `find_event`,
//! `find_event_relations`, and `get_room_events`.

use std::{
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
    deserialized_responses::TimelineEvent,
    linked_chunk::{
        ChunkIdentifier, ChunkIdentifierGenerator, ChunkMetadata, LinkedChunkId, Position,
        RawChunk, Update,
    },
    ruma::{
        EventId, OwnedEventId, RoomId, event_id, events::relation::RelationType, room_id,
        serde::Raw, user_id,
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
    all_room_rows: AtomicU64,
    all_room_bytes: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct CallSnapshot {
    find_event_body_lookups: u64,
    find_event_body_bytes: u64,
    relation_queries: u64,
    relation_body_bytes: u64,
    room_message_rows: u64,
    room_message_bytes: u64,
    all_room_rows: u64,
    all_room_bytes: u64,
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
            all_room_rows: self.all_room_rows.load(Ordering::Relaxed),
            all_room_bytes: self.all_room_bytes.load(Ordering::Relaxed),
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
        all_room_rows: after.all_room_rows - before.all_room_rows,
        all_room_bytes: after.all_room_bytes - before.all_room_bytes,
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
        self.inner
            .load_chunk_events_before_position(linked_chunk_id, chunk_id, before_position)
            .await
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
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_redaction_with_an_index_scans_at_most_once_per_snapshot() {
    let room_id = room_id!("!budget-absent-indexed:example.invalid");
    let fixture = fixture(room_id).await;
    let count = 50;
    let events = messages(room_id, count, "absentword");
    save_events(&fixture.client, room_id, &events).await;
    index_room_events_now(&fixture.session, room_id.as_str(), events)
        .await
        .unwrap();
    let redaction = unapplied_redaction("$redaction:example.invalid", "$absent:example.invalid");

    let before = fixture.calls.snapshot();
    index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
        .await
        .unwrap();
    let first = delta(fixture.calls.snapshot(), before);
    assert_eq!(first.room_message_rows, count as u64);
    assert_eq!(first.find_event_body_lookups, 0);

    for _ in 0..2 {
        let before = fixture.calls.snapshot();
        index_room_events_now(&fixture.session, room_id.as_str(), vec![redaction.clone()])
            .await
            .unwrap();
        let delta = delta(fixture.calls.snapshot(), before);
        assert_eq!(delta.room_message_rows, 0);
        assert_eq!(delta.room_message_bytes, 0);
        assert_eq!(delta.find_event_body_lookups, 0);
    }
}
