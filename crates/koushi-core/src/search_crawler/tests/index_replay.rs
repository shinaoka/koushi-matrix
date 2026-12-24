use super::*;

/// #2688: the catch-up's index commit is acknowledged, but the app dies before
/// its checkpoint is saved. The new process has no write receipts, so only the
/// committed index can tell that the replayed message is unchanged, whether the
/// room is idle or live commits keep overtaking the crawler.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn catchup_replayed_after_a_restart_before_its_checkpoint_save_commits_nothing() {
    let server = MatrixMockServer::new().await;
    let directory = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let open_client = async || {
        let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            directory.path().to_owned(),
            "synthetic-key".into(),
            2,
            4,
        )
        .unwrap();
        server
            .client_builder()
            .on_builder(|builder| {
                builder
                    .sqlite_store_with_cache_path(
                        sdk_dir.path(),
                        cache_dir.path(),
                        Some("synthetic-sdk-key"),
                    )
                    .search_index_store(store)
            })
            .build()
            .await
    };
    let client = open_client().await;
    let room_id = room_id!("!catchup-replay:example.invalid");
    let session = indexed_session_for(&client, &server, directory.path());
    let events = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));

    // Give the index enough distinct ngrams that reopening its component files
    // is distinguishable from reading commit metadata, regardless of page size.
    let history: String = (0..2048_u32)
        .map(|n| format!("{:08x}", n.wrapping_mul(2654435761)))
        .collect();
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(
                JoinedRoomBuilder::new(room_id)
                    .add_timeline_event(events.text_msg(history).event_id(event_id!("$boundary")))
                    .add_timeline_event(
                        events
                            .text_msg("needlereplay")
                            .event_id(event_id!("$arrival")),
                    ),
            );
        })
        .await;

    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while !find_arrival(&session, room_id).await {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK live indexing should commit the arrival");

    // Every commit, an empty one included, rewrites this file.
    let commit_record =
        || std::fs::read(directory.path().join(room_id.as_str()).join("meta.json")).unwrap();
    let committed = commit_record();
    // The checkpoint every process starts from: no turn's result is saved.
    let catch_up = async |session: &Arc<MatrixClientSession>| {
        let checkpoint = HistoryCrawlCheckpoint::catch_up(
            room_id.to_string(),
            SearchCrawlerSettings::default(),
            1,
            "$boundary".to_owned(),
            0,
            0,
        );
        let HistoryCrawlPageResult::Success {
            completed,
            messages,
            ..
        } = run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint)
            .await
        else {
            panic!("catch-up should complete from the cache");
        };
        assert!(completed);
        assert_eq!(upserted_ids(&messages), ["$arrival"]);
    };
    catch_up(&session).await;
    assert_eq!(commit_record(), committed);

    drop(session);
    drop(client);
    let client = open_client().await;
    let session = indexed_session_for(&client, &server, directory.path());

    let index = client.search_index();
    let before = index.diagnostics().await;
    assert_eq!(before.rooms_total, 0, "the restart must drop every receipt");
    assert!(find_arrival(&session, room_id).await);
    let after_query = index.diagnostics().await;
    let reader_bytes = after_query.decrypted_bytes_total - before.decrypted_bytes_total;
    assert!(reader_bytes > 0);

    catch_up(&session).await;
    let after = index.diagnostics().await;
    let replay_bytes = after.decrypted_bytes_total - after_query.decrypted_bytes_total;
    // One lookup of what the index already holds, and no write.
    assert!(
        replay_bytes <= reader_bytes,
        "catch-up decrypted {replay_bytes} bytes, a query read {reader_bytes}"
    );
    assert_eq!(after.live_decrypted_capacity_bytes, 0);
    assert_eq!(commit_record(), committed);

    let contender = ContendingWriter::start(&client, directory.path(), room_id).await;
    let before = contender.commits();
    catch_up(&session).await;
    assert!(contender.commits() > before, "the replay must be contended");
    assert_eq!(
        contender.foreign_commits().await,
        0,
        "a replay without receipts must not write the unchanged message"
    );
    assert!(find_arrival(&session, room_id).await);
}

async fn find_arrival(session: &MatrixClientSession, room_id: &matrix_sdk::ruma::RoomId) -> bool {
    koushi_sdk::search_message_candidates_scoped(
        session,
        "needlereplay",
        koushi_sdk::MatrixSearchScope::CurrentRoom {
            room_id: room_id.to_string(),
        },
        2,
    )
    .await
    .unwrap()
    .iter()
    .any(|hit| hit.event_id == "$arrival")
}

/// #2645: commits merge rarely while a room is indexed, so the end of its
/// history has to leave the single segment that a global search opens fastest.
/// A catch-up adds a few events and does not rewrite the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_end_of_a_rooms_history_merges_its_index() {
    let server = MatrixMockServer::new().await;
    let directory = tempfile::tempdir().unwrap();
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        directory.path().to_owned(),
        "synthetic-key".into(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|b| b.search_index_store(store))
        .build()
        .await;
    let room_id = room_id!("!segments:example.invalid");
    let session = indexed_session_for(&client, &server, directory.path());
    let events = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let segments = || {
        std::fs::read_dir(directory.path().join(room_id.as_str()))
            .into_iter()
            .flatten()
            .filter(|file| {
                file.as_ref()
                    .is_ok_and(|file| file.path().extension().is_some_and(|kind| kind == "term"))
            })
            .count()
    };
    let arrivals = [event_id!("$one"), event_id!("$two"), event_id!("$three")];
    for (index, id) in arrivals.into_iter().enumerate() {
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(
                    JoinedRoomBuilder::new(room_id)
                        .add_timeline_event(events.text_msg("arrival").event_id(id)),
                );
            })
            .await;
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while segments() != index + 1 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the SDK should index each arrival in a segment of its own");
    }

    let settings = SearchCrawlerSettings::default();
    let catch_up = HistoryCrawlCheckpoint::catch_up(
        room_id.to_string(),
        settings.clone(),
        1,
        "$one".to_owned(),
        0,
        0,
    );
    let history = HistoryCrawlCheckpoint::new(room_id.to_string(), settings, 1, true);
    for (checkpoint, left) in [(catch_up, 3), (history, 1)] {
        let (.., completed) = drain_crawl_pages(
            session.clone(),
            AccountWorkScheduler::default(),
            checkpoint,
            4,
        )
        .await;
        assert!(completed);
        assert_eq!(segments(), left);
    }
}

/// A client with a persistent index and one synced room of version 11.
async fn indexed_v11_room(
    room_id: &matrix_sdk::ruma::RoomId,
    timeline: Vec<matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent>>,
) -> (
    MatrixMockServer,
    matrix_sdk::Client,
    Arc<MatrixClientSession>,
    tempfile::TempDir,
) {
    let server = MatrixMockServer::new().await;
    let directory = tempfile::tempdir().unwrap();
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        directory.path().to_owned(),
        "synthetic-key".into(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|b| b.search_index_store(store))
        .build()
        .await;
    let session = indexed_session_for(&client, &server, directory.path());
    let creator = user_id!("@writer:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(creator);
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            let mut room = JoinedRoomBuilder::new(room_id).add_state_event(
                factory.create(creator.to_owned(), matrix_sdk::ruma::RoomVersionId::V11),
            );
            for event in timeline {
                room = room.add_timeline_event(event);
            }
            builder.add_joined_room(room);
        })
        .await;
    (server, client, session, directory)
}

/// A redaction handed to the crawler's writer before the SDK cache applied it.
fn unapplied_redaction(
    top_level: &str,
    content: &str,
) -> matrix_sdk::deserialized_responses::TimelineEvent {
    let json = serde_json::json!({
        "type": "m.room.redaction",
        "event_id": "$redaction:example.invalid",
        "sender": "@writer:example.invalid",
        "origin_server_ts": 1000,
        "redacts": top_level,
        "content": { "redacts": content },
    });
    matrix_sdk::deserialized_responses::TimelineEvent::from_plaintext(
        matrix_sdk::ruma::serde::Raw::from_json_string(json.to_string()).unwrap(),
    )
}

async fn wait_for_hit(session: &MatrixClientSession, room_id: &matrix_sdk::ruma::RoomId, q: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while hit_count(session, room_id, q).await == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("SDK live indexing should commit the message");
}

async fn hit_count(
    session: &MatrixClientSession,
    room_id: &matrix_sdk::ruma::RoomId,
    query: &str,
) -> usize {
    session
        .client()
        .get_room(room_id)
        .unwrap()
        .search_literal_page(query, 10, None)
        .await
        .unwrap()
        .len()
}

/// #2688: the redaction target is read as the writer reads it for the room
/// version, so a conflicting top-level `redacts` cannot drop the delete.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v11_redaction_is_judged_on_its_content_target() {
    let room_id = room_id!("!v11-redaction:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let (_server, _client, session, _directory) = indexed_v11_room(
        room_id,
        vec![
            factory
                .text_msg("keptneedle")
                .event_id(event_id!("$kept:example.invalid"))
                .into(),
            factory
                .text_msg("doomedneedle")
                .event_id(event_id!("$doomed:example.invalid"))
                .into(),
        ],
    )
    .await;
    wait_for_hit(&session, room_id, "doomedneedle").await;

    koushi_sdk::index_room_events_now(
        &session,
        room_id.as_str(),
        vec![unapplied_redaction(
            "$absent:example.invalid",
            "$doomed:example.invalid",
        )],
    )
    .await
    .unwrap();

    assert_eq!(hit_count(&session, room_id, "doomedneedle").await, 0);
    assert_eq!(hit_count(&session, room_id, "keptneedle").await, 1);
}

/// #2688: a hit for the edit of a redacted root must not hide that the root is
/// indexed when that edit is part of the same batch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redaction_of_a_root_is_kept_when_its_edit_shares_the_batch() {
    let room_id = room_id!("!edit-redaction:example.invalid");
    let root = event_id!("$root:example.invalid");
    let edit = event_id!("$edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let (_server, client, session, _directory) = indexed_v11_room(
        room_id,
        vec![
            factory.text_msg("originalneedle").event_id(root).into(),
            factory
                .text_msg("* editedneedle")
                .edit(
                    root,
                    matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation::text_plain(
                        "editedneedle",
                    ),
                )
                .event_id(edit)
                .into(),
        ],
    )
    .await;
    wait_for_hit(&session, room_id, "editedneedle").await;
    let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    let edit = cache.find_event(edit).await.unwrap().unwrap();

    koushi_sdk::index_room_events_now(
        &session,
        room_id.as_str(),
        vec![edit, unapplied_redaction(root.as_str(), root.as_str())],
    )
    .await
    .unwrap();

    assert_eq!(hit_count(&session, room_id, "editedneedle").await, 0);
}

/// #2688: a redaction-only batch must restore a cached version even when
/// the index has no hit for the readable edit being redacted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redaction_of_a_readable_edit_restores_the_surviving_text() {
    use matrix_sdk::{
        deserialized_responses::TimelineEvent,
        ruma::events::room::message::RoomMessageEventContentWithoutRelation,
    };

    let room_id = room_id!("!readable-edit-redaction:example.invalid");
    let root = event_id!("$root:example.invalid");
    let edit = event_id!("$edit:example.invalid");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let (_server, client, session, _directory) = indexed_v11_room(
        room_id,
        vec![
            factory
                .text_msg("seedneedle")
                .event_id(event_id!("$seed"))
                .into(),
        ],
    )
    .await;
    wait_for_hit(&session, room_id, "seedneedle").await;

    let replacement = |text: &str| {
        factory.text_msg(format!("* {text}")).edit(
            root,
            RoomMessageEventContentWithoutRelation::text_plain(text),
        )
    };
    let readable = TimelineEvent::from_plaintext(
        replacement("deletedneedle")
            .server_ts(100_u64)
            .event_id(edit)
            .into_raw_sync(),
    );
    let original = TimelineEvent::from_plaintext(
        factory
            .text_msg("originalneedle")
            .server_ts(50_u64)
            .event_id(root)
            .with_bundled_edit(
                replacement("survivingneedle")
                    .server_ts(150_u64)
                    .event_id(event_id!("$survivor")),
            )
            .into_raw_sync(),
    );
    // Populate the cache without invoking the live indexer or applying the
    // redaction, so the target still has its m.replace relation.
    {
        let store = client.event_cache_store().lock().await.unwrap();
        let store = store.as_clean().unwrap();
        store.save_event(room_id, original).await.unwrap();
        store.save_event(room_id, readable.clone()).await.unwrap();
    }
    let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    assert_eq!(
        cache
            .find_event(edit)
            .await
            .unwrap()
            .unwrap()
            .raw()
            .json()
            .get(),
        readable.raw().json().get()
    );
    assert_eq!(hit_count(&session, room_id, "survivingneedle").await, 0);

    koushi_sdk::index_room_events_now(
        &session,
        room_id.as_str(),
        vec![unapplied_redaction(edit.as_str(), edit.as_str())],
    )
    .await
    .unwrap();

    assert_eq!(hit_count(&session, room_id, "survivingneedle").await, 1);
}

/// #2688: an edit indexed from its root's bundle is keyed by the root, so its
/// redaction alone names no document. The root must be rewritten from the cache.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redaction_of_a_bundle_only_edit_restores_the_surviving_text() {
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContentWithoutRelation;

    let room_id = room_id!("!bundle-redaction:example.invalid");
    let root = event_id!("$root:example.invalid");
    let edit = event_id!("$edit:example.invalid");
    let writer = user_id!("@writer:example.invalid");
    let factory = EventFactory::new().room(room_id).sender(writer);
    let (server, client, session, _directory) = indexed_v11_room(
        room_id,
        vec![
            factory
                .text_msg("originalwording")
                .server_ts(50_u64)
                .event_id(root)
                .with_bundled_edit(
                    factory
                        .text_msg("* deletedsecret")
                        .server_ts(100_u64)
                        .event_id(edit)
                        .edit(
                            root,
                            RoomMessageEventContentWithoutRelation::text_plain("deletedsecret"),
                        ),
                )
                .into(),
        ],
    )
    .await;
    wait_for_hit(&session, room_id, "deletedsecret").await;
    let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
    assert!(
        cache.find_event(edit).await.unwrap().is_none(),
        "the replacement must be bundle-only"
    );

    let redaction_id = event_id!("$redaction:example.invalid");
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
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

    koushi_sdk::index_room_events_now(&session, room_id.as_str(), vec![redaction])
        .await
        .unwrap();

    assert_eq!(hit_count(&session, room_id, "deletedsecret").await, 0);
    assert_eq!(hit_count(&session, room_id, "originalwording").await, 1);
}
