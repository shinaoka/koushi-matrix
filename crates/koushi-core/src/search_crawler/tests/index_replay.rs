use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catchup_of_a_live_indexed_message_reads_less_than_opening_the_room_index() {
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
    let room_id = room_id!("!catchup-replay:example.invalid");
    let session = session_for(&client, &server);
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

    let index = client.search_index();
    let before = index.diagnostics().await;
    assert!(find_arrival(&session, room_id).await);
    let after_query = index.diagnostics().await;
    let reader_bytes = after_query.decrypted_bytes_total - before.decrypted_bytes_total;
    assert!(reader_bytes > 0);

    let checkpoint = HistoryCrawlCheckpoint::catch_up(
        room_id.to_string(),
        SearchCrawlerSettings::default(),
        1,
        "$boundary".to_owned(),
        0,
        0,
    );
    let result =
        run_history_crawl_page(session.clone(), AccountWorkScheduler::default(), checkpoint).await;
    let HistoryCrawlPageResult::Success {
        completed,
        messages,
        ..
    } = result
    else {
        panic!("catch-up should complete from the cache");
    };
    assert!(completed);
    assert_eq!(upserted_ids(&messages), ["$arrival"]);
    let after = index.diagnostics().await;
    let replay_bytes = after.decrypted_bytes_total - after_query.decrypted_bytes_total;
    assert!(
        replay_bytes < reader_bytes,
        "catch-up decrypted {replay_bytes} bytes, a query read {reader_bytes}"
    );
    assert_eq!(after.live_decrypted_capacity_bytes, 0);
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
