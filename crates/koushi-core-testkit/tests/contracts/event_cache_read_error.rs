//! #2705: a stored chunk that cannot be read must not cost the chat its saved
//! backlog.
//!
//! A real SQLite event-cache store holds several chunks of one room. One row is
//! made undecodable through a second connection, so exactly one chunk read
//! fails, and is put back afterwards, so the read can be retried.

use std::path::Path;

use matrix_sdk::{
    Client,
    linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    ruma::{EventId, OwnedEventId, RoomId, event_id, room_id, user_id},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

const CHUNKS: u64 = 4;
const EVENTS_PER_CHUNK: usize = 3;
const DATABASE: &str = "matrix-sdk-event-cache.sqlite3";

fn event_id(chunk: u64, index: usize) -> OwnedEventId {
    OwnedEventId::try_from(format!("$chunk{chunk}event{index}:example.invalid")).unwrap()
}

/// A client on an unencrypted SQLite store, so a test can address one row.
async fn open_client(server: &MatrixMockServer, directory: &Path) -> Client {
    server
        .client_builder()
        .on_builder(|builder| builder.sqlite_store_with_cache_path(directory, directory, None))
        .build()
        .await
}

/// Store `CHUNKS` chunks of `EVENTS_PER_CHUNK` events of `room_id`.
async fn seed(client: &Client, room_id: &RoomId, linked_chunk_id: LinkedChunkId<'_>) {
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@peer:example.invalid"));
    let mut updates = Vec::new();
    for chunk in 0..CHUNKS {
        updates.push(Update::NewItemsChunk {
            previous: chunk.checked_sub(1).map(ChunkIdentifier::new),
            new: ChunkIdentifier::new(chunk),
            next: None,
        });
        updates.push(Update::PushItems {
            at: Position::new(ChunkIdentifier::new(chunk), 0),
            items: (0..EVENTS_PER_CHUNK)
                .map(|index| {
                    factory
                        .text_msg(format!("synthetic {chunk}/{index}"))
                        .event_id(event_id(chunk, index))
                        .into_event()
                })
                .collect(),
        });
    }
    let store = client.event_cache_store().lock().await.unwrap();
    store
        .as_clean()
        .unwrap()
        .handle_linked_chunk_updates(linked_chunk_id, updates)
        .await
        .unwrap();
}

/// The number of events in each stored chunk, oldest first. Reads no event
/// content.
async fn stored_backlog(client: &Client, linked_chunk_id: LinkedChunkId<'_>) -> Vec<usize> {
    let store = client.event_cache_store().lock().await.unwrap();
    store
        .as_clean()
        .unwrap()
        .load_all_chunks_metadata(linked_chunk_id)
        .await
        .unwrap()
        .into_iter()
        .map(|chunk| chunk.num_items)
        .collect()
}

/// Replace the stored content of one event, returning what was there.
fn replace_content(directory: &Path, event_id: &OwnedEventId, content: &[u8]) -> Vec<u8> {
    let database = rusqlite::Connection::open(directory.join(DATABASE)).unwrap();
    let key = event_id.as_bytes();
    let previous = database
        .query_row(
            "SELECT content FROM events WHERE CAST(event_id AS BLOB) = ?1",
            [key],
            |row| row.get(0),
        )
        .unwrap();
    let changed = database
        .execute(
            "UPDATE events SET content = ?1 WHERE CAST(event_id AS BLOB) = ?2",
            rusqlite::params![content, key],
        )
        .unwrap();
    assert_eq!(changed, 1);
    previous
}

#[tokio::test]
async fn failed_chunk_read_while_scrolling_back_keeps_the_saved_backlog() {
    let room_id = room_id!("!read-error-scrollback:example.invalid");
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, LinkedChunkId::Room(room_id)).await;
    server.sync_joined_room(&client, room_id).await;
    let (cache, _drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let before = stored_backlog(&client, LinkedChunkId::Room(room_id)).await;
    assert_eq!(before, [EVENTS_PER_CHUNK; CHUNKS as usize]);

    // The last chunk is resident; the one before it cannot be read.
    let unreadable = event_id(CHUNKS - 2, 1);
    let content = replace_content(directory.path(), &unreadable, b"not json");
    for _ in 0..2 {
        cache
            .pagination()
            .run_backwards_once(20)
            .await
            .expect_err("an unreadable chunk is an error, not the start of the chat");
        assert_eq!(
            stored_backlog(&client, LinkedChunkId::Room(room_id)).await,
            before
        );
    }

    // Once the chunk can be read again, the same request continues.
    replace_content(directory.path(), &unreadable, &content);
    let mut reached_start = false;
    for _ in 1..CHUNKS {
        reached_start = cache
            .pagination()
            .run_backwards_once(20)
            .await
            .unwrap()
            .reached_start;
    }
    assert!(reached_start);
    assert_eq!(
        cache.events().await.unwrap().len(),
        CHUNKS as usize * EVENTS_PER_CHUNK
    );
}

#[tokio::test]
async fn failed_chunk_read_during_sync_keeps_the_saved_backlog_and_the_new_message() {
    let room_id = room_id!("!read-error-sync:example.invalid");
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, LinkedChunkId::Room(room_id)).await;
    server.sync_joined_room(&client, room_id).await;
    // As in the app: a chat that is not open keeps nothing in memory, so every
    // sync for it reads its last chunk again.
    client
        .event_cache()
        .unwrap()
        .set_unload_unretained_room_history(true)
        .await
        .unwrap();

    let unreadable = event_id(CHUNKS - 1, 1);
    let content = replace_content(directory.path(), &unreadable, b"not json");
    let new_event = OwnedEventId::try_from("$new:example.invalid").unwrap();
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@peer:example.invalid"));
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.text_msg("new").event_id(&new_event)),
        )
        .await;

    let stored = stored_backlog(&client, LinkedChunkId::Room(room_id)).await;
    assert_eq!(
        stored.iter().sum::<usize>(),
        CHUNKS as usize * EVENTS_PER_CHUNK + 1,
        "the backlog and the new message are both stored: {stored:?}"
    );

    // Once the chunk can be read again, the whole chat is there, in order.
    replace_content(directory.path(), &unreadable, &content);
    let (cache, _drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let (_events, _subscriber) = cache.subscribe().await.unwrap();
    while !cache
        .pagination()
        .run_backwards_once(20)
        .await
        .unwrap()
        .reached_start
    {}
    let expected: Vec<_> = (0..CHUNKS)
        .flat_map(|chunk| (0..EVENTS_PER_CHUNK).map(move |index| event_id(chunk, index)))
        .chain([new_event])
        .collect();
    let events: Vec<_> = cache
        .events()
        .await
        .unwrap()
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    assert_eq!(events, expected);
}

#[tokio::test]
async fn failed_chunk_read_during_a_limited_sync_keeps_the_saved_backlog_and_the_gap() {
    let room_id = room_id!("!read-error-limited:example.invalid");
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, LinkedChunkId::Room(room_id)).await;
    replace_content(directory.path(), &event_id(CHUNKS - 1, 1), b"not json");

    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@peer:example.invalid"));
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .set_timeline_limited()
                .set_timeline_prev_batch("gap-token")
                .add_timeline_event(
                    factory
                        .text_msg("new")
                        .event_id(event_id!("$new:example.invalid")),
                ),
        )
        .await;

    let stored = stored_backlog(&client, LinkedChunkId::Room(room_id)).await;
    assert_eq!(
        stored[..CHUNKS as usize],
        [EVENTS_PER_CHUNK; CHUNKS as usize]
    );
    // The gap holds no event; the new message comes after it.
    assert_eq!(stored[stored.len() - 2..], [0, 1], "{stored:?}");
}

#[tokio::test]
async fn failed_chunk_read_in_a_thread_keeps_its_saved_backlog() {
    let room_id = room_id!("!read-error-thread:example.invalid");
    let root = event_id!("$root:example.invalid");
    let thread = LinkedChunkId::Thread(room_id, root);
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, thread).await;
    server.sync_joined_room(&client, room_id).await;

    // Opening the thread cannot read the last chunk, scrolling back neither.
    let unreadable = event_id(CHUNKS - 1, 1);
    let content = replace_content(directory.path(), &unreadable, b"not json");
    let (cache, _drop_handles) = client
        .event_cache()
        .unwrap()
        .thread(room_id, root)
        .await
        .unwrap();
    let pagination = cache.pagination();
    pagination
        .run_backwards_once(20)
        .await
        .expect_err("an unreadable chunk is an error");
    let stored = stored_backlog(&client, thread).await;
    assert_eq!(
        stored[..CHUNKS as usize],
        [EVENTS_PER_CHUNK; CHUNKS as usize]
    );

    replace_content(directory.path(), &unreadable, &content);
    let outcome = pagination.run_backwards_once(20).await.unwrap();
    assert_eq!(outcome.events.len(), EVENTS_PER_CHUNK);
}

/// Store a redaction of `target` outside the linked chunk.
async fn save_redaction(client: &Client, room_id: &RoomId, id: &OwnedEventId, target: &EventId) {
    let redaction = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@peer:example.invalid"))
        .redaction(target)
        .event_id(id)
        .into_event();
    let store = client.event_cache_store().lock().await.unwrap();
    store
        .as_clean()
        .unwrap()
        .save_event(room_id, redaction)
        .await
        .unwrap();
}

/// Two syncs with one new message each: both must be processed, and the
/// backlog must stay.
async fn sync_twice_and_check_the_backlog(
    server: &MatrixMockServer,
    client: &Client,
    room_id: &RoomId,
) {
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@peer:example.invalid"));
    for sync in 1..=2 {
        let new_event = OwnedEventId::try_from(format!("$new{sync}:example.invalid")).unwrap();
        server
            .sync_room(
                client,
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(factory.text_msg("new").event_id(&new_event)),
            )
            .await;
        // Initializing the cache is what reads the saved redactions.
        client.event_cache().unwrap().room(room_id).await.unwrap();
        let stored = stored_backlog(client, LinkedChunkId::Room(room_id)).await;
        assert_eq!(
            stored[..CHUNKS as usize - 1],
            [EVENTS_PER_CHUNK; CHUNKS as usize - 1]
        );
        assert_eq!(
            stored.iter().sum::<usize>(),
            CHUNKS as usize * EVENTS_PER_CHUNK + sync,
            "the backlog and every new message are stored: {stored:?}"
        );
    }
}

#[tokio::test]
async fn unreadable_saved_redaction_does_not_block_sync_or_the_other_redactions() {
    let room_id = room_id!("!read-error-redaction:example.invalid");
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, LinkedChunkId::Room(room_id)).await;
    let broken = OwnedEventId::try_from("$broken-redaction:example.invalid").unwrap();
    let healthy = OwnedEventId::try_from("$healthy-redaction:example.invalid").unwrap();
    let healthy_target = event_id(CHUNKS - 1, 2);
    save_redaction(&client, room_id, &broken, &event_id(CHUNKS - 1, 0)).await;
    save_redaction(&client, room_id, &healthy, &healthy_target).await;
    replace_content(directory.path(), &broken, b"not json");

    sync_twice_and_check_the_backlog(&server, &client, room_id).await;

    // The healthy redaction was applied to its target.
    let store = client.event_cache_store().lock().await.unwrap();
    let target = store
        .as_clean()
        .unwrap()
        .find_event(room_id, &healthy_target)
        .await
        .unwrap()
        .unwrap();
    assert!(target.raw().deserialize().unwrap().is_redacted());
    // The unreadable one is still on disk, as it was.
    assert_eq!(
        replace_content(directory.path(), &broken, b"not json"),
        b"not json"
    );
}

#[tokio::test]
async fn saved_redaction_of_an_unreadable_message_does_not_block_sync() {
    let room_id = room_id!("!read-error-redacted:example.invalid");
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, LinkedChunkId::Room(room_id)).await;
    let unreadable = event_id(CHUNKS - 1, 1);
    let redaction = OwnedEventId::try_from("$redaction:example.invalid").unwrap();
    save_redaction(&client, room_id, &redaction, &unreadable).await;
    replace_content(directory.path(), &unreadable, b"not json");

    sync_twice_and_check_the_backlog(&server, &client, room_id).await;
}

#[tokio::test]
async fn live_redaction_of_an_unreadable_message_does_not_fail_sync() {
    let room_id = room_id!("!live-redaction-unreadable:example.invalid");
    let directory = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = open_client(&server, directory.path()).await;
    seed(&client, room_id, LinkedChunkId::Room(room_id)).await;
    server.sync_joined_room(&client, room_id).await;
    let (cache, drop_handles) = client.event_cache().unwrap().room(room_id).await.unwrap();

    // An older chunk is not resident, so looking up its event reads SQLite.
    let target = event_id(CHUNKS - 2, 1);
    let content = replace_content(directory.path(), &target, b"not json");

    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@peer:example.invalid"));
    let redaction_id = OwnedEventId::try_from("$live-redaction:example.invalid").unwrap();
    let redaction = factory.redaction(&target).event_id(&redaction_id);

    let scope = server
        .mock_sync()
        .ok(|builder| {
            builder.add_joined_room(JoinedRoomBuilder::new(room_id).add_timeline_event(redaction));
        })
        .mount_as_scoped()
        .await;
    let result = client.sync_once(Default::default()).await;
    drop(scope);
    result.expect("a live redaction of an unreadable row must not fail the sync");

    // The unreadable row is still there, and every other seeded row remains.
    assert_eq!(
        replace_content(directory.path(), &target, b"not json"),
        b"not json"
    );
    let stored = stored_backlog(&client, LinkedChunkId::Room(room_id)).await;
    assert_eq!(
        stored.iter().sum::<usize>(),
        CHUNKS as usize * EVENTS_PER_CHUNK + 1,
        "the backlog and the new redaction are stored: {stored:?}"
    );
    for chunk in 0..CHUNKS {
        for index in 0..EVENTS_PER_CHUNK {
            if (chunk, index) == (CHUNKS - 2, 1) {
                continue;
            }
            let row = event_id(chunk, index);
            let store = client.event_cache_store().lock().await.unwrap();
            let found = store
                .as_clean()
                .unwrap()
                .find_event(room_id, &row)
                .await
                .unwrap()
                .unwrap_or_else(|| panic!("row {chunk}/{index} must stay"));
            assert!(
                found.raw().deserialize().is_ok(),
                "row {chunk}/{index} must stay decodable"
            );
        }
    }

    // A later sync still succeeds instead of repeating the failure.
    let next = OwnedEventId::try_from("$next-after-redaction:example.invalid").unwrap();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.text_msg("next").event_id(&next)),
        )
        .await;

    // Restoring the row lets a freshly opened cache apply the pending redaction.
    replace_content(directory.path(), &target, &content);
    drop(cache);
    drop(drop_handles);
    drop(client);
    let client = open_client(&server, directory.path()).await;
    server.sync_joined_room(&client, room_id).await;
    client.event_cache().unwrap().room(room_id).await.unwrap();
    let store = client.event_cache_store().lock().await.unwrap();
    let target_event = store
        .as_clean()
        .unwrap()
        .find_event(room_id, &target)
        .await
        .unwrap()
        .unwrap();
    assert!(
        target_event.raw().deserialize().unwrap().is_redacted(),
        "the pending redaction must apply once the target row decodes"
    );
}
