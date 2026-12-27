//! #2688: another writer enqueues between the crawler's lookup under the lock
//! and the crawler's own request for the lock, and indexes the same message.

use std::{
    future::poll_fn,
    path::Path,
    pin::pin,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
    time::Duration,
};

use matrix_sdk::{
    Client,
    deserialized_responses::TimelineEvent,
    ruma::{EventId, RoomId, event_id, room_id, user_id},
    search_index::SearchIndexStoreKind,
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use tokio::task::JoinHandle;

use super::{held_documents, index_events_with, index_room_events_now, read_record};
use crate::{client_session::MatrixClientSession, search::MatrixSearchError};

/// More than the SDK's 256 receipts.
const EVICTING: usize = 300;

struct Fixture {
    _server: MatrixMockServer,
    client: Client,
    session: MatrixClientSession,
    /// Cached, but in no index.
    missing: TimelineEvent,
    others: Vec<TimelineEvent>,
}

fn room() -> &'static RoomId {
    room_id!("!race:example.invalid")
}

/// A room with one indexed message and more that only the cache knows.
async fn fixture(store: SearchIndexStoreKind, directory: Option<&Path>) -> Fixture {
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|builder| builder.search_index_store(store))
        .build()
        .await;
    let session = MatrixClientSession {
        info: koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
        client: client.clone(),
        diagnostic_counters: koushi_diagnostics::DiagnosticCounterContext::registered(),
        search_index_directory: directory.map(ToOwned::to_owned),
        search_index_key: None,
        search_membership: std::sync::Arc::default(),
    };
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room()).add_timeline_event(
                factory
                    .text_msg("seedneedle")
                    .event_id(event_id!("$seed:example.invalid")),
            ),
        )
        .await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while hits(&client, "seedneedle").await == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK live indexing should commit the seed");

    let missing = factory
        .text_msg("missingneedle")
        .event_id(event_id!("$missing:example.invalid"))
        .into_event();
    let others: Vec<_> = (0..EVICTING)
        .map(|n| {
            let id = EventId::parse(format!("$other{n}:example.invalid")).unwrap();
            factory
                .text_msg(format!("other {n}"))
                .event_id(&id)
                .into_event()
        })
        .collect();
    {
        let store = client.event_cache_store().lock().await.unwrap();
        let store = store.as_clean().unwrap();
        for event in others.iter().chain([&missing]) {
            store.save_event(room(), event.clone()).await.unwrap();
        }
    }
    Fixture {
        _server: server,
        client,
        session,
        missing,
        others,
    }
}

async fn hits(client: &Client, query: &str) -> usize {
    let room = client.get_room(room()).unwrap();
    room.search(query, 10, None).await.unwrap().total_count
}

/// Index each batch in a commit of its own, all under one lock, as the SDK's
/// own indexer writes. The lock is the first thing this waits for.
async fn write(client: Client, batches: Vec<Vec<TimelineEvent>>) {
    let mut guard = client.search_index().lock().await;
    let rules = client
        .get_room(room())
        .unwrap()
        .clone_info()
        .room_version_rules_or_default()
        .redaction;
    let (cache, _handles) = client.event_cache().unwrap().room(room()).await.unwrap();
    for batch in batches {
        guard
            .bulk_handle_timeline_event(batch.into_iter(), &cache, room(), &rules)
            .await
            .unwrap();
    }
}

/// Index the missing message while another writer enqueues right behind the
/// crawler's search number `raced`, ahead of the crawler's own lock request.
/// That writer indexes the same message, then evicts its receipt. Earlier
/// searches are overtaken by an unrelated commit.
///
/// Returns how often the crawler searched and what `observe` saw as the writer
/// finished.
async fn index_while_raced<T: Send + 'static>(
    fixture: &Fixture,
    raced: usize,
    observe: impl Fn() -> T + Clone + Send + 'static,
) -> (usize, T) {
    let searches = AtomicUsize::new(0);
    let racing: Mutex<Option<JoinHandle<T>>> = Mutex::new(None);
    let client = &fixture.client;
    let (searches_ref, racing_ref) = (&searches, &racing);
    let lookup = async |room: &matrix_sdk::Room, query: &str| {
        let search = searches_ref.fetch_add(1, Ordering::SeqCst);
        if search != raced {
            let found = held_documents(room, query).await?;
            if search < raced {
                write(client.clone(), vec![vec![fixture.others[search].clone()]]).await;
            }
            return Ok(found);
        }
        let batches = vec![vec![fixture.missing.clone()], fixture.others.clone()];
        let (writer_client, observe) = (client.clone(), observe.clone());
        let mut writer = Some(Box::pin(async move {
            write(writer_client, batches).await;
            observe()
        }));
        let mut found = pin!(held_documents(room, query));
        poll_fn(|cx| {
            let polled = found.as_mut().poll(cx);
            if let Some(mut writer) = writer.take() {
                assert!(polled.is_pending(), "the crawler must hold the lock");
                assert!(writer.as_mut().poll(cx).is_pending());
                *racing_ref.lock().unwrap() = Some(tokio::spawn(writer));
            }
            match polled {
                Poll::Ready(found) => Poll::Ready(found),
                Poll::Pending => Poll::Pending,
            }
        })
        .await
    };
    tokio::time::timeout(
        Duration::from_secs(60),
        index_events_with(
            &fixture.session,
            room().as_str(),
            vec![fixture.missing.clone()],
            lookup,
        ),
    )
    .await
    .expect("the crawler must not wait forever")
    .unwrap();
    let writer = racing.lock().unwrap().take().expect("the race must happen");
    (searches.load(Ordering::SeqCst), writer.await.unwrap())
}

/// The receipt of the racing write is evicted, so only the commit record can
/// tell that the lookup missed it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_writer_between_lookup_and_lock_is_noticed_after_its_receipt_is_gone() {
    let directory = tempfile::tempdir().unwrap();
    let store = SearchIndexStoreKind::UnencryptedDirectory(directory.path().to_owned());
    let fixture = fixture(store, Some(directory.path())).await;
    let record = directory.path().join(room().as_str()).join("meta.json");

    // Search 0 runs without the lock; search 1 is the first one under it.
    let observe = {
        let record = record.clone();
        move || read_record(&record).unwrap().unwrap()
    };
    let (searches, left_by_writer) = index_while_raced(&fixture, 1, observe).await;

    assert!(
        read_record(&record).unwrap().unwrap() == left_by_writer,
        "the crawler wrote a message that was already indexed"
    );
    assert_eq!(searches, 3, "the overtaken search must be repeated");
    assert_eq!(hits(&fixture.client, "missingneedle").await, 1);
}

/// Without a commit record the race goes unnoticed. The documented limit: the
/// message may be written again, but the index still holds it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_writer_between_lookup_and_lock_leaves_one_document_without_a_record() {
    let fixture = fixture(SearchIndexStoreKind::InMemory, None).await;

    let (searches, ()) = index_while_raced(&fixture, 0, || ()).await;

    assert_eq!(searches, 1, "there is no record to repeat the search for");
    assert_eq!(hits(&fixture.client, "missingneedle").await, 1);
}

/// A record that exists but cannot be read proves nothing, so nothing is
/// written on it; the crawler retries the batch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_commit_record_fails_the_batch() {
    let index = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    // A directory in the record's place cannot be read as a file.
    std::fs::create_dir_all(elsewhere.path().join(room().as_str()).join("meta.json")).unwrap();
    let store = SearchIndexStoreKind::UnencryptedDirectory(index.path().to_owned());
    let fixture = fixture(store, Some(elsewhere.path())).await;

    let result = index_room_events_now(
        &fixture.session,
        room().as_str(),
        vec![fixture.missing.clone()],
    )
    .await;

    assert!(matches!(result, Err(MatrixSearchError::Internal)));
    assert_eq!(hits(&fixture.client, "missingneedle").await, 0);
}
