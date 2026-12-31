#[tokio::test]
async fn persisted_new_message_waits_while_the_search_writer_processes_the_sync_batch() {
    use matrix_sdk::{ruma::events::room::ImageInfo, test_utils::mocks::MatrixMockServer};

    let directory = tempfile::tempdir().unwrap();
    let config = store(directory.path());
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|builder| config.apply_to_builder(builder))
        .build()
        .await;
    let room_id = room_id!("!live-search:example.invalid");
    let factory = timeline_factory(room_id);
    let marker = || {
        factory
            .sticker(
                "barrierneedle",
                ImageInfo::new(),
                "mxc://example.invalid/a".into(),
            )
            .event_id(event_id!("$barrier"))
    };
    let room = server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(marker()),
        )
        .await;
    let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    client
        .search_index()
        .lock()
        .await
        .bulk_handle_timeline_event(
            std::iter::once(marker().into_event()),
            &cache,
            room_id,
            &room.clone_info().room_version_rules_or_default().redaction,
        )
        .await
        .unwrap();
    assert_eq!(
        room.search("barrierneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        1
    );

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(
                    factory
                        .text_msg("deferredneedle")
                        .event_id(event_id!("$new")),
                )
                .add_timeline_event(
                    factory
                        .redaction(event_id!("$barrier"))
                        .event_id(event_id!("$redaction")),
                ),
        )
        .await;
    // The queued redaction passes through the ordinary writer while the new
    // message stays in the durable delay queue.
    wait_for_hits(&room, "barrierneedle", 0).await;
    assert_eq!(
        room.search("deferredneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        0,
        "the new message must wait for the room's scheduled batch",
    );

    let pending = cache.find_event(event_id!("$new")).await.unwrap().unwrap();
    let session = crate::MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )
    .with_search_index_directory_for_testing(&directory.path().join("index"));
    crate::index_room_events_now(&session, room_id.as_str(), vec![pending])
        .await
        .unwrap();
    assert_eq!(
        room.search("deferredneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        0,
        "a history write must leave a live root to the scheduled writer",
    );
}

use std::{collections::BTreeMap, path::Path, time::Duration};

use matrix_sdk::{
    Client, Room,
    event_cache::LiveSearchBatching,
    ruma::{
        EventId, RoomId, event_id,
        events::tag::{TagInfo, TagName, Tags},
        room_id, user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

use crate::{
    MatrixClientStoreConfig, MatrixClientStoreKey, MatrixSearchIndexKey,
    MatrixSearchIndexStoreConfig,
};

const KEY: &str = "synthetic search benchmark store key";

fn store(root: &Path) -> MatrixClientStoreConfig {
    MatrixClientStoreConfig::new(root.join("store"), MatrixClientStoreKey::new([7; 32]))
        .with_live_search_batching(
            Duration::from_secs(15 * 60),
            Duration::from_secs(24 * 60 * 60),
        )
        .with_search_index_store(MatrixSearchIndexStoreConfig::new(
            root.join("index"),
            MatrixSearchIndexKey::new(KEY),
        ))
        .with_exclusive_store_root()
}

async fn client(
    server: &MatrixMockServer,
    config: &MatrixClientStoreConfig,
    batching: Option<LiveSearchBatching>,
) -> Client {
    server
        .client_builder()
        .on_builder(|builder| {
            config
                .apply_to_builder(builder)
                .with_live_search_batching(batching)
        })
        .build()
        .await
}

fn low_priority_tag() -> Tags {
    BTreeMap::from([(TagName::LowPriority, TagInfo::new())])
}

fn timeline_factory(room: &RoomId) -> EventFactory {
    EventFactory::new()
        .room(room)
        .sender(user_id!("@sender:example.invalid"))
}

async fn wait_for_hits(room: &Room, query: &str, hits: usize) {
    tokio::time::timeout(Duration::from_secs(50), async {
        loop {
            if room.search(query, 1, None).await.unwrap().total_count == hits {
                return;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    })
    .await
    .expect("expected synthetic documents are searchable");
}

async fn pending_rooms(client: &Client) -> usize {
    let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
        client.event_cache_store().lock().await.unwrap();
    store.deferred_search_rooms().await.unwrap().len()
}

#[tokio::test]
async fn low_priority_queue_survives_reopen_and_uses_the_new_room_tag() {
    let root = tempfile::tempdir().unwrap();
    let config = store(root.path());
    let policy = LiveSearchBatching {
        normal: Duration::from_millis(500),
        low_priority: Duration::from_secs(24 * 60 * 60),
    };
    let server = MatrixMockServer::new().await;
    let room_id = room_id!("!deferred-tag:example.invalid");
    let factory = timeline_factory(room_id);
    let relay = client(&server, &config, Some(policy)).await;
    let room = server
        .sync_room(
            &relay,
            JoinedRoomBuilder::new(room_id)
                .add_account_data(factory.tag(low_priority_tag()))
                .add_timeline_event(
                    factory
                        .text_msg("restartneedle")
                        .event_id(event_id!("$restart")),
                ),
        )
        .await;
    assert!(room.is_low_priority());
    assert_eq!(pending_rooms(&relay).await, 1);
    assert_eq!(
        room.search("restartneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        0
    );

    drop(room);
    drop(relay);
    let reopened = client(&server, &config, Some(policy)).await;
    let low = server
        .sync_room(
            &reopened,
            JoinedRoomBuilder::new(room_id).add_account_data(factory.tag(low_priority_tag())),
        )
        .await;
    assert!(low.is_low_priority());
    assert_eq!(pending_rooms(&reopened).await, 1);
    assert_eq!(
        low.search("restartneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        0
    );

    let ordinary = server
        .sync_room(
            &reopened,
            JoinedRoomBuilder::new(room_id).add_account_data(factory.tag(Tags::new())),
        )
        .await;
    assert!(!ordinary.is_low_priority());
    wait_for_hits(&ordinary, "restartneedle", 1).await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while pending_rooms(&reopened).await != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the durable page is acknowledged after the index commit");
}

#[tokio::test]
async fn pending_deadline_fails_open_to_normal_when_room_is_missing() {
    use matrix_sdk::linked_chunk::LinkedChunkId;

    let root = tempfile::tempdir().unwrap();
    let config = store(root.path());
    let server = MatrixMockServer::new().await;
    let policy = LiveSearchBatching {
        normal: Duration::from_secs(60),
        low_priority: Duration::from_secs(24 * 60 * 60),
    };
    let relay = client(&server, &config, Some(policy)).await;
    let room_id = room_id!("!missing-deadline:example.invalid");
    let first_pending_ms = {
        let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
            relay.event_cache_store().lock().await.unwrap();
        store
            .persist_deferred_search(
                LinkedChunkId::Room(room_id),
                Vec::new(),
                vec![event_id!("$missing:example.invalid").to_owned()],
            )
            .await
            .unwrap();
        store
            .deferred_search_rooms()
            .await
            .unwrap()
            .pop()
            .expect("pending room")
            .first_pending_ms
    };
    let session = crate::MatrixClientSession::from_client_for_testing(
        relay.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: relay.user_id().unwrap().to_string(),
            device_id: relay.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let deadlines = crate::live_search_pending_deadlines(&session)
        .await
        .unwrap();
    assert_eq!(
        deadlines.get(room_id.as_str()).copied(),
        Some(first_pending_ms + 60_000),
        "a pending room absent from the client must use the normal delay"
    );
}

#[tokio::test]
async fn an_old_search_acknowledgement_does_not_discard_a_newer_delivery() {
    use matrix_sdk::linked_chunk::LinkedChunkId;

    let root = tempfile::tempdir().unwrap();
    let config = store(root.path());
    let server = MatrixMockServer::new().await;
    let relay = server
        .client_builder()
        .on_builder(|builder| config.apply_to_builder(builder))
        .build()
        .await;
    let room_id = room_id!("!deferred-generation:example.invalid");
    let event_id = event_id!("$version");
    server
        .sync_room(
            &relay,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                timeline_factory(room_id)
                    .text_msg("generationneedle")
                    .event_id(event_id),
            ),
        )
        .await;
    let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
        relay.event_cache_store().lock().await.unwrap();
    let first = store.deferred_search_rooms().await.unwrap().pop().unwrap();
    // A reinserted overlap updates the same queue key and refreshes its
    // generation, without extending the room's original deadline.
    store
        .persist_deferred_search(
            LinkedChunkId::Room(room_id),
            Vec::new(),
            vec![event_id.to_owned()],
        )
        .await
        .unwrap();
    store
        .acknowledge_deferred_search(room_id, first.through)
        .await
        .unwrap();
    let current = store.deferred_search_rooms().await.unwrap().pop().unwrap();
    assert!(current.through > first.through);
    assert_eq!(current.first_pending_ms, first.first_pending_ms);

    store.clear_all_events(Some(room_id)).await.unwrap();
    assert!(store.deferred_search_rooms().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run with the local CPU/SSD measurement harness"]
async fn benchmark_live_search_batching() {
    use matrix_sdk_search::{
        config::SearchIndexConfig,
        index::{IndexableEvent, RoomIndexOperation, builder::RoomIndexBuilder},
    };
    use std::io::{self, Write};

    const HISTORY: usize = 10_000;
    const UPDATES: usize = 90;
    let enabled = std::env::var("KOUSHI_BENCH_LIVE_SEARCH_BATCHED").unwrap() == "1";
    let location = std::env::var("KOUSHI_BENCH_LIVE_SEARCH_FIXTURE").unwrap();
    let root = Path::new(&location);
    let index_directory = root.join("index");
    let ordinary_id = room_id!("!bench-ordinary:example.invalid");
    let busy_id = room_id!("!bench-low:example.invalid");
    let sender = user_id!("@sender:example.invalid");

    if std::env::var("KOUSHI_BENCH_LIVE_SEARCH_SEED").is_ok() {
        for id in [ordinary_id, busy_id] {
            let mut index = RoomIndexBuilder::new_on_disk(index_directory.clone(), id)
                .config(SearchIndexConfig::ngram(2, 4).unwrap())
                .encrypted(KEY)
                .build()
                .unwrap();
            index.bulk_execute((0..HISTORY).map(|n| {
                let id = EventId::parse(format!("$history{n}")).unwrap();
                let body = format!(
                    "東京 京都 temperature weather coordinates {:09x} {:09x} synthetic indexed room history",
                    n.wrapping_mul(2_654_435_761), n.wrapping_mul(1_037_583_251),
                );
                RoomIndexOperation::Add(IndexableEvent::new(id.clone(), id, sender.to_owned(), None, body))
            }).collect()).unwrap();
            index.merge_segments().unwrap();
        }
        return;
    }

    let config = store(root);
    let policy = enabled.then_some(LiveSearchBatching {
        normal: Duration::from_secs(5),
        low_priority: Duration::from_secs(20),
    });
    let server = MatrixMockServer::new().await;
    let client = client(&server, &config, policy).await;
    let ordinary = server.sync_joined_room(&client, ordinary_id).await;
    let busy_factory = timeline_factory(busy_id);
    let busy = server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(busy_id).add_account_data(busy_factory.tag(low_priority_tag())),
        )
        .await;
    assert!(busy.is_low_priority());

    let baseline = client.search_index().diagnostics().await;
    println!("KOUSHI_MEASURE_READY");
    io::stdout().flush().unwrap();
    io::stdin().read_line(&mut String::new()).unwrap();

    let started = tokio::time::Instant::now();
    let ordinary_factory = timeline_factory(ordinary_id);
    for number in 0..UPDATES {
        let normal_id = EventId::parse(format!("$newnormal{number}")).unwrap();
        let low_id = EventId::parse(format!("$newlow{number}")).unwrap();
        let ordinary = JoinedRoomBuilder::new(ordinary_id).add_timeline_event(
            ordinary_factory
                .text_msg(format!("livebenchneedle ordinary {number}"))
                .event_id(&normal_id),
        );
        let busy = JoinedRoomBuilder::new(busy_id).add_timeline_event(
            busy_factory
                .text_msg(format!("livebenchneedle busy {number}"))
                .event_id(&low_id),
        );
        server
            .mock_sync()
            .ok_and_run(&client, move |builder| {
                builder.add_joined_room(ordinary).add_joined_room(busy);
            })
            .await;
        tokio::time::sleep_until(started + Duration::from_millis(45 * (number + 1) as u64)).await;
    }

    if enabled {
        tokio::time::timeout(Duration::from_secs(45), async {
            while pending_rooms(&client).await != 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("both pending room batches drained");
    }
    // Give both trials the same minimum observation window, including
    // the deferred deadline. An immediate writer can still have queued
    // work after this point. Measure through publication of every message.
    tokio::time::sleep_until(started + Duration::from_secs(24)).await;
    tokio::time::timeout(Duration::from_secs(65), async {
        loop {
            let ordinary_count = ordinary
                .search("livebenchneedle", 1, None)
                .await
                .unwrap()
                .total_count;
            let busy_count = busy
                .search("livebenchneedle", 1, None)
                .await
                .unwrap()
                .total_count;
            if ordinary_count == UPDATES && busy_count == UPDATES {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
    .await
    .expect("both indexes contain every delivered message");
    let final_counts = client.search_index().diagnostics().await;
    println!(
        "KOUSHI_MEASURE_DONE {} {} {}",
        final_counts.opened_files_total - baseline.opened_files_total,
        final_counts.decrypted_bytes_total - baseline.decrypted_bytes_total,
        UPDATES * 2,
    );
    io::stdout().flush().unwrap();
    io::stdin().read_line(&mut String::new()).unwrap();
}

/// #2780: a disabled room keeps existing results, still applies redactions,
/// drops new live content, and leaves no unbounded deferred tail.
#[tokio::test]
async fn disabled_room_drops_new_live_content_but_applies_redactions() {
    let root = tempfile::tempdir().unwrap();
    let config = store(root.path());
    let policy = LiveSearchBatching {
        normal: Duration::from_millis(100),
        low_priority: Duration::from_millis(100),
    };
    let server = MatrixMockServer::new().await;
    let room_id = room_id!("!disabled-live:example.invalid");
    let factory = timeline_factory(room_id);
    let relay = client(&server, &config, Some(policy)).await;
    let room = server
        .sync_room(
            &relay,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(factory.text_msg("keptneedle").event_id(event_id!("$kept"))),
        )
        .await;
    wait_for_hits(&room, "keptneedle", 1).await;

    let session = crate::MatrixClientSession::from_client_for_testing(
        relay.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: relay.user_id().unwrap().to_string(),
            device_id: relay.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let disabled: std::collections::BTreeSet<String> = [room_id.to_string()].into_iter().collect();
    session.apply_search_indexing_policy(&disabled, false).await;

    server
        .sync_room(
            &relay,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg("blockedneedle")
                    .event_id(event_id!("$blocked")),
            ),
        )
        .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while pending_rooms(&relay).await != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("disabled room's deferred queue is acknowledged/dropped");
    assert_eq!(
        room.search("blockedneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        0
    );
    assert_eq!(
        room.search("keptneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        1
    );

    assert_eq!(
        session
            .search_indexing_policy_diagnostics()
            .skipped_live_events,
        1,
        "the dropped message is counted, whichever writer dropped it"
    );

    // Replaying an unchanged root while disabled must not delete the retained
    // document.
    let (room_cache, _drop_handles) = relay.event_cache().unwrap().room(room_id).await.unwrap();
    let replay = factory
        .text_msg("keptneedle")
        .event_id(event_id!("$kept"))
        .into_event();
    relay
        .search_index()
        .lock()
        .await
        .bulk_handle_timeline_event_with_policy(
            std::iter::once(replay),
            &room_cache,
            room_id,
            &room.clone_info().room_version_rules_or_default().redaction,
            false,
        )
        .await
        .unwrap();
    assert_eq!(
        room.search("keptneedle", 1, None)
            .await
            .unwrap()
            .total_count,
        1,
        "an unchanged replay must retain the committed result while disabled"
    );

    server
        .sync_room(
            &relay,
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .redaction(event_id!("$kept"))
                    .event_id(event_id!("$redact")),
            ),
        )
        .await;
    wait_for_hits(&room, "keptneedle", 0).await;
    assert!(
        session
            .search_indexing_policy_diagnostics()
            .skipped_live_batches
            >= 1
    );
}
