//! Deterministic headless checks for #2770 workstream B:
//! ordinary crawler membership checks must avoid constructing a full Tantivy
//! reader on an existing encrypted index, including across duplicate batches
//! and batches that advance the committed generation, while preserving exact
//! search results, write counts, storage protection, integrity verification,
//! durable live batching, and recovery across races, edits, redactions, late
//! decryption, interrupted metadata updates, and restarts.

use std::{path::Path, time::Duration};

use matrix_sdk::{
    Client,
    deserialized_responses::TimelineEvent,
    event_cache::LiveSearchBatching,
    ruma::{
        EventId, RoomId, event_id,
        events::{AnySyncTimelineEvent, room::message::RoomMessageEventContentWithoutRelation},
        room_id,
        serde::Raw,
        user_id,
    },
    search_index::SearchIndexStoreKind,
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use rusqlite::Connection;
use serde_json::json;

use super::index_room_events_now;
use crate::{
    MatrixClientSession, MatrixClientStoreConfig, MatrixClientStoreKey, MatrixSearchIndexKey,
    MatrixSearchIndexStoreConfig, search::MatrixSearchError,
};

const TEST_INDEX_KEY: &str = "synthetic-search-membership-key";
const MEMBERSHIP_DB_NAME: &str = "koushi-membership.sqlite3";

fn encrypted_store(path: &Path) -> SearchIndexStoreKind {
    SearchIndexStoreKind::encrypted_directory_ngram(
        path.to_owned(),
        TEST_INDEX_KEY.to_owned(),
        2,
        4,
    )
    .expect("valid ngram bounds")
}

async fn setup_existing_encrypted_index(
    room_id: &RoomId,
    seed_count: usize,
) -> (
    MatrixMockServer,
    Client,
    MatrixClientSession,
    tempfile::TempDir,
    Vec<TimelineEvent>,
) {
    let index_dir = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|builder| builder.search_index_store(encrypted_store(index_dir.path())))
        .build()
        .await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(JoinedRoomBuilder::new(room_id));
        })
        .await;

    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let seed_events: Vec<TimelineEvent> = (0..seed_count)
        .map(|i| {
            let id = EventId::parse(format!("$seed-{i:06}:example.invalid")).unwrap();
            factory
                .text_msg(format!(
                    "seed historical payload number {i} with searchable vocabulary"
                ))
                .server_ts(1_000 + i as u64)
                .event_id(&id)
                .into_event()
        })
        .collect();

    save_events(&client, room_id, &seed_events).await;

    // Populate an existing encrypted room index directly through the SDK guard,
    // representing a pre-existing index before any crawler membership metadata exists.
    {
        let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
        let rules = client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(seed_events.iter().cloned(), &cache, room_id, &rules)
            .await
            .unwrap();
        guard.merge_segments(room_id).unwrap();
    }

    let session = session_with_key(&client, &server, index_dir.path());
    (server, client, session, index_dir, seed_events)
}

fn session_with_key(
    client: &Client,
    server: &MatrixMockServer,
    index_dir: &Path,
) -> MatrixClientSession {
    MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )
    .with_search_index_store_for_testing(index_dir, MatrixSearchIndexKey::new(TEST_INDEX_KEY))
}

async fn save_events(client: &Client, room_id: &RoomId, events: &[TimelineEvent]) {
    let store = client.event_cache_store().lock().await.unwrap();
    let store = store.as_clean().unwrap();
    for event in events {
        store.save_event(room_id, event.clone()).await.unwrap();
    }
}

fn make_batch(room_id: &RoomId, prefix: &str, start_ts: u64, count: usize) -> Vec<TimelineEvent> {
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    (0..count)
        .map(|i| {
            let id = EventId::parse(format!("${prefix}-{i:04}:example.invalid")).unwrap();
            factory
                .text_msg(format!(
                    "crawler batch {prefix} entry {i} unique_{prefix}_{i}"
                ))
                .server_ts(start_ts + i as u64)
                .event_id(&id)
                .into_event()
        })
        .collect()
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

fn db_path(index_dir: &Path, room_id: &RoomId) -> std::path::PathBuf {
    index_dir.join(room_id.as_str()).join(MEMBERSHIP_DB_NAME)
}

fn unapplied_redaction(event_id_str: &str, target: &str, ts: u64) -> TimelineEvent {
    let payload = json!({
        "type": "m.room.redaction",
        "event_id": event_id_str,
        "sender": "@writer:example.invalid",
        "origin_server_ts": ts,
        "redacts": target,
        "content": { "redacts": target },
    });
    TimelineEvent::from_plaintext(Raw::from_json_string(payload.to_string()).unwrap())
}

/// #2770 workstream B: several small history batches on an existing encrypted
/// index — including a duplicate batch and batches advancing the committed
/// generation — must avoid full Tantivy reader construction.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_crawler_batches_avoid_full_reader_opens_across_generations() {
    let room_id = room_id!("!b-repro:example.invalid");
    let (_server, client, session, index_dir, seed_events) =
        setup_existing_encrypted_index(room_id, 200).await;

    let duplicate_seed = seed_events[..10].to_vec();
    let batch_a = make_batch(room_id, "batch-a", 10_000, 10);
    let batch_b = make_batch(room_id, "batch-b", 20_000, 10);
    save_events(&client, room_id, &batch_a).await;
    save_events(&client, room_id, &batch_b).await;

    // 1. Duplicate batch against the pre-existing encrypted index (one-time sync).
    index_room_events_now(&session, room_id.as_str(), duplicate_seed)
        .await
        .unwrap();
    assert!(db_path(index_dir.path(), room_id).is_file());

    // 2. New batch advancing the committed generation (G0 -> G1).
    index_room_events_now(&session, room_id.as_str(), batch_a.clone())
        .await
        .unwrap();

    // 3. Replayed batch_a at G1 (duplicate after advancing generation):
    // must open ZERO Tantivy components and perform ZERO metadata syncs.
    let before_dup = session.search_membership_diagnostics();
    let sdk_before_dup = client.search_index().diagnostics().await;
    index_room_events_now(&session, room_id.as_str(), batch_a)
        .await
        .unwrap();
    let after_dup = session.search_membership_diagnostics();
    let sdk_after_dup = client.search_index().diagnostics().await;
    assert_eq!(
        after_dup.metadata_syncs_total, before_dup.metadata_syncs_total,
        "duplicate batch after generation advance must not re-sync"
    );
    assert_eq!(
        after_dup.component_bytes_opened_total, before_dup.component_bytes_opened_total,
        "duplicate batch must open zero Tantivy component bytes"
    );
    assert_eq!(
        sdk_after_dup.opened_files_total, sdk_before_dup.opened_files_total,
        "duplicate batch must not open any SDK Tantivy file"
    );

    // 4. Second new batch advancing the committed generation (G1 -> G2).
    index_room_events_now(&session, room_id.as_str(), batch_b)
        .await
        .unwrap();

    let metrics = session.search_membership_diagnostics();
    assert_eq!(metrics.effective_writes_total, 2);
    assert_eq!(metrics.effective_events_written_total, 20);
    assert_eq!(metrics.reader_builds_total, 0);
    assert_eq!(metrics.fallback_lookups_total, 0);
    assert_eq!(metrics.fast_hits_total, 4);
    assert_eq!(search_hits(&client, room_id, "unique_batch-a_0").await, 1);
    assert_eq!(search_hits(&client, room_id, "unique_batch-b_9").await, 1);

    // Verify encrypted-at-rest protection: raw event IDs must not appear in plaintext on disk.
    let raw_db = std::fs::read(db_path(index_dir.path(), room_id)).unwrap();
    assert!(
        !raw_db
            .windows(b"$seed-000000:example.invalid".len())
            .any(|w| w == b"$seed-000000:example.invalid"),
        "encrypted membership metadata must not store plaintext event IDs"
    );
}

/// Concurrent live commits (including >256 events that evict the SDK's in-memory
/// receipts) advance `meta.json` between crawler checks; the crawler must
/// incrementally sync only the new live segment(s), skip already-indexed events,
/// and build zero full Tantivy readers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_live_commit_syncs_incrementally_without_reader_build_or_duplicate_write() {
    let room_id = room_id!("!b-live-race:example.invalid");
    let (_server, client, session, _index_dir, seed_events) =
        setup_existing_encrypted_index(room_id, 100).await;

    // Seed metadata DB at G0.
    index_room_events_now(&session, room_id.as_str(), seed_events[..5].to_vec())
        .await
        .unwrap();
    let after_init = session.search_membership_diagnostics();
    assert_eq!(after_init.reader_builds_total, 0);
    assert_eq!(after_init.metadata_syncs_total, 1);

    // Simulate a live commit that indexes a target message plus 270 extra events
    // (evicting the SDK's 256-entry RecentRoots receipt buffer).
    let live_target = make_batch(room_id, "livetarget", 50_000, 1);
    let live_evictors = make_batch(room_id, "liveevict", 60_000, 270);
    save_events(&client, room_id, &live_target).await;
    save_events(&client, room_id, &live_evictors).await;
    {
        let (cache, _handles) = client.event_cache().unwrap().room(room_id).await.unwrap();
        let rules = client
            .get_room(room_id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(
                live_target.iter().chain(live_evictors.iter()).cloned(),
                &cache,
                room_id,
                &rules,
            )
            .await
            .unwrap();
    }

    // Crawler arrives with a mixed batch: the live-committed target + one genuinely new event.
    let new_only = make_batch(room_id, "crawlernew", 70_000, 1);
    save_events(&client, room_id, &new_only).await;
    let mixed = vec![live_target[0].clone(), new_only[0].clone()];

    index_room_events_now(&session, room_id.as_str(), mixed)
        .await
        .unwrap();

    let metrics = session.search_membership_diagnostics();
    assert_eq!(
        metrics.reader_builds_total, 0,
        "live commit sync must not build a full Tantivy reader: {metrics:?}"
    );
    assert_eq!(
        metrics.effective_writes_total, 1,
        "only the single genuinely new event should be written"
    );
    assert_eq!(metrics.effective_events_written_total, 1);
    assert_eq!(
        search_hits(&client, room_id, "unique_livetarget_0").await,
        1
    );
    assert_eq!(
        search_hits(&client, room_id, "unique_crawlernew_0").await,
        1
    );
}

/// Missing, stale, corrupted/tampered metadata, and keyless encrypted sessions
/// must all recover safely without losing events or trusting unauthenticated data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_stale_and_tampered_metadata_recover_cleanly_without_losing_events() {
    let room_id = room_id!("!b-recovery:example.invalid");
    let (server, client, session, index_dir, seed_events) =
        setup_existing_encrypted_index(room_id, 50).await;
    let db = db_path(index_dir.path(), room_id);

    // Build initial metadata at G0.
    index_room_events_now(&session, room_id.as_str(), seed_events[..5].to_vec())
        .await
        .unwrap();
    let stale_snapshot = std::fs::read(&db).unwrap();

    // Advance to G1 with batch_a.
    let batch_a = make_batch(room_id, "rec-a", 10_000, 5);
    save_events(&client, room_id, &batch_a).await;
    index_room_events_now(&session, room_id.as_str(), batch_a.clone())
        .await
        .unwrap();
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        1
    );

    // 1. Missing metadata DB: remove DB files and replay batch_a -> rebuilds, 0 writes.
    std::fs::remove_file(&db).unwrap();
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-wal")));
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-shm")));
    index_room_events_now(&session, room_id.as_str(), batch_a.clone())
        .await
        .unwrap();
    assert!(db.is_file());
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        1
    );
    assert_eq!(
        session.search_membership_diagnostics().reader_builds_total,
        0
    );

    // 2. Stale metadata DB (from G0 while index is at G1): must detect mismatch & re-sync.
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-wal")));
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-shm")));
    std::fs::write(&db, &stale_snapshot).unwrap();
    index_room_events_now(&session, room_id.as_str(), batch_a.clone())
        .await
        .unwrap();
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        1
    );
    assert_eq!(
        session.search_membership_diagnostics().reader_builds_total,
        0
    );

    // 3. Corrupted SQLite file (garbage bytes): must recreate DB cleanly.
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-wal")));
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-shm")));
    std::fs::write(&db, b"not a valid sqlite database").unwrap();
    index_room_events_now(&session, room_id.as_str(), batch_a.clone())
        .await
        .unwrap();
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        1
    );
    assert_eq!(
        session.search_membership_diagnostics().reader_builds_total,
        0
    );

    // 4. Tampered AEAD ciphertext in a matched row (valid SQLite, bit-flipped payload):
    // AEAD check must reject the tampered row and trigger a clean rebuild.
    {
        let conn = Connection::open(&db).unwrap();
        let (seg_id, doc_id, mut payload): (String, i64, Vec<u8>) = conn
            .query_row(
                "SELECT segment_id, doc_id, payload FROM docs LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let last = payload.len() - 1;
        payload[last] ^= 0xFF;
        conn.execute(
            "UPDATE docs SET payload = ?1 WHERE segment_id = ?2 AND doc_id = ?3",
            rusqlite::params![payload, seg_id, doc_id],
        )
        .unwrap();
    }
    let batch_b = make_batch(room_id, "rec-b", 20_000, 3);
    save_events(&client, room_id, &batch_b).await;
    // Replay seed + batch_a + batch_b so the tampered row is hit during lookup.
    let mut mixed = seed_events.clone();
    mixed.extend(batch_a.clone());
    mixed.extend(batch_b.clone());
    index_room_events_now(&session, room_id.as_str(), mixed)
        .await
        .unwrap();
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        2
    );
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_events_written_total,
        8
    );
    assert_eq!(
        session.search_membership_diagnostics().reader_builds_total,
        0
    );
    assert_eq!(search_hits(&client, room_id, "unique_rec-b_2").await, 1);

    // 5. Tampered `meta.total_docs` header: AEAD header verification must reject & rebuild.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE meta SET total_docs = total_docs + 1 WHERE id = 1",
            [],
        )
        .unwrap();
    }
    index_room_events_now(&session, room_id.as_str(), batch_b.clone())
        .await
        .unwrap();
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        2
    );
    assert_eq!(
        session.search_membership_diagnostics().reader_builds_total,
        0
    );

    // 6. Encrypted index with NO session key: must fail closed to `held_documents` fallback.
    let keyless_session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )
    .with_search_index_directory_for_testing(index_dir.path());
    index_room_events_now(&keyless_session, room_id.as_str(), batch_b)
        .await
        .unwrap();
    let keyless_metrics = keyless_session.search_membership_diagnostics();
    assert_eq!(keyless_metrics.fast_hits_total, 0);
    assert_eq!(keyless_metrics.fallback_lookups_total, 1);
    assert_eq!(keyless_metrics.reader_builds_total, 1);
    assert!(keyless_metrics.component_bytes_opened_total > 0);
    assert_eq!(keyless_metrics.effective_writes_total, 0);
}

/// Edits, edit redactions (restoring an earlier version), and root redactions
/// must preserve exact search results and minimal write counts with zero full
/// Tantivy reader builds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edits_and_redactions_keep_exact_search_results_and_write_counts_without_reader_builds() {
    let room_id = room_id!("!b-edits-redactions:example.invalid");
    let (_server, client, session, _index_dir, _seed_events) =
        setup_existing_encrypted_index(room_id, 40).await;
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));

    let root_id = event_id!("$edit-root:example.invalid");
    let edit1_id = event_id!("$edit-v1:example.invalid");
    let edit2_id = event_id!("$edit-v2:example.invalid");

    let original = factory
        .text_msg("alphaoriginalneedle")
        .server_ts(5_000)
        .event_id(root_id)
        .into_event();
    save_events(&client, room_id, std::slice::from_ref(&original)).await;
    index_room_events_now(&session, room_id.as_str(), vec![original.clone()])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&client, room_id, "alphaoriginalneedle").await,
        1
    );

    // Edit 1 replaces original.
    let edit1 = factory
        .text_msg("* betaeditedneedle")
        .edit(
            root_id,
            RoomMessageEventContentWithoutRelation::text_plain("betaeditedneedle"),
        )
        .server_ts(6_000)
        .event_id(edit1_id)
        .into_event();
    save_events(&client, room_id, std::slice::from_ref(&edit1)).await;
    index_room_events_now(&session, room_id.as_str(), vec![edit1.clone()])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&client, room_id, "alphaoriginalneedle").await,
        0
    );
    assert_eq!(search_hits(&client, room_id, "betaeditedneedle").await, 1);

    // Replaying both original and edit1 must commit nothing.
    let writes_before = session
        .search_membership_diagnostics()
        .effective_writes_total;
    index_room_events_now(
        &session,
        room_id.as_str(),
        vec![original.clone(), edit1.clone()],
    )
    .await
    .unwrap();
    assert_eq!(
        session
            .search_membership_diagnostics()
            .effective_writes_total,
        writes_before
    );

    // Edit 2 replaces edit 1.
    let edit2 = factory
        .text_msg("* gammaeditedneedle")
        .edit(
            root_id,
            RoomMessageEventContentWithoutRelation::text_plain("gammaeditedneedle"),
        )
        .server_ts(7_000)
        .event_id(edit2_id)
        .into_event();
    save_events(&client, room_id, std::slice::from_ref(&edit2)).await;
    index_room_events_now(&session, room_id.as_str(), vec![edit2])
        .await
        .unwrap();
    assert_eq!(search_hits(&client, room_id, "betaeditedneedle").await, 0);
    assert_eq!(search_hits(&client, room_id, "gammaeditedneedle").await, 1);

    // Redact edit 2 in the cache (strip content) and process redaction -> restores edit 1.
    let redacted_edit2 = TimelineEvent::from_plaintext(
        Raw::from_json_string(
            json!({
                "type": "m.room.message",
                "event_id": edit2_id,
                "sender": "@writer:example.invalid",
                "origin_server_ts": 7_000,
                "content": {},
                "unsigned": {
                    "redacted_because": {
                        "type": "m.room.redaction",
                        "event_id": "$redact-e2:example.invalid",
                        "sender": "@writer:example.invalid",
                        "origin_server_ts": 8_000,
                        "redacts": edit2_id,
                        "content": { "redacts": edit2_id },
                    }
                }
            })
            .to_string(),
        )
        .unwrap(),
    );
    save_events(&client, room_id, &[redacted_edit2]).await;
    let redact_e2 = unapplied_redaction("$redact-e2:example.invalid", edit2_id.as_str(), 8_000);
    index_room_events_now(
        &session,
        room_id.as_str(),
        vec![redact_e2.clone(), original.clone()],
    )
    .await
    .unwrap();
    assert_eq!(search_hits(&client, room_id, "gammaeditedneedle").await, 0);
    assert_eq!(search_hits(&client, room_id, "betaeditedneedle").await, 1);

    // Redact the root -> removes the surviving edited document.
    let redact_root = unapplied_redaction("$redact-root:example.invalid", root_id.as_str(), 9_000);
    index_room_events_now(&session, room_id.as_str(), vec![redact_root.clone()])
        .await
        .unwrap();
    assert_eq!(search_hits(&client, room_id, "betaeditedneedle").await, 0);

    // Replaying the root redaction must be a no-op (0 writes, 0 reader builds).
    let writes_after_redact = session
        .search_membership_diagnostics()
        .effective_writes_total;
    index_room_events_now(&session, room_id.as_str(), vec![redact_root])
        .await
        .unwrap();
    let metrics = session.search_membership_diagnostics();
    assert_eq!(metrics.effective_writes_total, writes_after_redact);
    assert_eq!(metrics.reader_builds_total, 0);
    assert_eq!(metrics.fallback_lookups_total, 0);
}

/// Late decryption: a UTD event is not indexed while encrypted, is indexed once
/// decrypted under the same event ID, and subsequent replays commit nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_decryption_indexes_once_decrypted_and_dedups_replay() {
    let room_id = room_id!("!b-late-decrypt:example.invalid");
    let (_server, client, session, _index_dir, _seed_events) =
        setup_existing_encrypted_index(room_id, 30).await;

    let late_id = event_id!("$late-decrypt-msg:example.invalid");
    let utd_raw: Raw<AnySyncTimelineEvent> = Raw::from_json_string(
        json!({
            "type": "m.room.encrypted",
            "event_id": late_id,
            "sender": "@writer:example.invalid",
            "origin_server_ts": 12_000,
            "content": {
                "algorithm": "m.megolm.v1.aes-sha2",
                "ciphertext": "synthetic-ciphertext",
                "session_id": "synthetic-session",
                "sender_key": "synthetic-sender-key",
            }
        })
        .to_string(),
    )
    .unwrap();
    let utd = TimelineEvent::from_utd(
        utd_raw,
        matrix_sdk::deserialized_responses::UnableToDecryptInfo {
            session_id: Some("synthetic-session".into()),
            reason:
                matrix_sdk::deserialized_responses::UnableToDecryptReason::MissingMegolmSession {
                    withheld_code: None,
                },
        },
    );
    save_events(&client, room_id, std::slice::from_ref(&utd)).await;
    index_room_events_now(&session, room_id.as_str(), vec![utd])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&client, room_id, "latedecryptedneedle").await,
        0
    );

    // Room key arrives and the event is replaced with its decrypted plaintext.
    let decrypted = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"))
        .text_msg("latedecryptedneedle")
        .server_ts(12_000)
        .event_id(late_id)
        .into_event();
    save_events(&client, room_id, std::slice::from_ref(&decrypted)).await;
    index_room_events_now(&session, room_id.as_str(), vec![decrypted.clone()])
        .await
        .unwrap();
    assert_eq!(
        search_hits(&client, room_id, "latedecryptedneedle").await,
        1
    );

    let writes_before_replay = session
        .search_membership_diagnostics()
        .effective_writes_total;
    index_room_events_now(&session, room_id.as_str(), vec![decrypted])
        .await
        .unwrap();
    let metrics = session.search_membership_diagnostics();
    assert_eq!(metrics.effective_writes_total, writes_before_replay);
    assert_eq!(metrics.reader_builds_total, 0);
    assert_eq!(metrics.fallback_lookups_total, 0);
}

/// Clean restart reuses the persisted authenticated metadata with zero rebuilds
/// and zero reader builds; a restart after an interrupted metadata update
/// recovers cleanly with zero duplicate writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_metadata_update_and_cold_restart_recover_cleanly() {
    let root = tempfile::tempdir().unwrap();
    let room_id = room_id!("!b-restart:example.invalid");
    let config = MatrixClientStoreConfig::new(
        root.path().join("store"),
        MatrixClientStoreKey::new([9; 32]),
    )
    .with_search_index_store(MatrixSearchIndexStoreConfig::new(
        root.path().join("index"),
        MatrixSearchIndexKey::new(TEST_INDEX_KEY),
    ))
    .with_exclusive_store_root();

    let server = MatrixMockServer::new().await;
    let batch_1 = make_batch(room_id, "rst-1", 1_000, 10);
    let batch_2 = make_batch(room_id, "rst-2", 2_000, 10);

    let stale_db_bytes;
    {
        let client = server
            .client_builder()
            .on_builder(|builder| config.apply_to_builder(builder))
            .build()
            .await;
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(JoinedRoomBuilder::new(room_id));
            })
            .await;
        save_events(&client, room_id, &batch_1).await;
        save_events(&client, room_id, &batch_2).await;

        let session = session_with_key(&client, &server, &root.path().join("index"));
        index_room_events_now(&session, room_id.as_str(), batch_1.clone())
            .await
            .unwrap();
        let db = db_path(&root.path().join("index"), room_id);
        stale_db_bytes = std::fs::read(&db).unwrap();

        index_room_events_now(&session, room_id.as_str(), batch_2.clone())
            .await
            .unwrap();
        assert_eq!(
            session.search_membership_diagnostics().reader_builds_total,
            0
        );
    }

    // 1. Clean cold restart: persisted metadata matches committed meta.json ->
    // 0 syncs, 0 reader builds, 0 writes on replay.
    {
        let client = server
            .client_builder()
            .on_builder(|builder| config.apply_to_builder(builder))
            .build()
            .await;
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(JoinedRoomBuilder::new(room_id));
            })
            .await;
        let session = session_with_key(&client, &server, &root.path().join("index"));
        index_room_events_now(&session, room_id.as_str(), batch_2.clone())
            .await
            .unwrap();
        let metrics = session.search_membership_diagnostics();
        assert_eq!(metrics.metadata_syncs_total, 0);
        assert_eq!(metrics.reader_builds_total, 0);
        assert_eq!(metrics.effective_writes_total, 0);
        assert_eq!(metrics.fast_hits_total, 1);
    }

    // 2. Simulated interrupted post-commit metadata update (Tantivy committed batch_2,
    // metadata DB stayed at batch_1's generation) followed by cold restart.
    let db = db_path(&root.path().join("index"), room_id);
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-wal")));
    let _ = std::fs::remove_file(db.with_file_name(format!("{MEMBERSHIP_DB_NAME}-shm")));
    std::fs::write(&db, &stale_db_bytes).unwrap();
    {
        let client = server
            .client_builder()
            .on_builder(|builder| config.apply_to_builder(builder))
            .build()
            .await;
        server
            .mock_sync()
            .ok_and_run(&client, |builder| {
                builder.add_joined_room(JoinedRoomBuilder::new(room_id));
            })
            .await;
        let session = session_with_key(&client, &server, &root.path().join("index"));
        index_room_events_now(&session, room_id.as_str(), batch_2)
            .await
            .unwrap();
        let metrics = session.search_membership_diagnostics();
        assert_eq!(metrics.metadata_syncs_total, 1);
        assert_eq!(metrics.reader_builds_total, 0);
        assert_eq!(metrics.effective_writes_total, 0);
        assert_eq!(search_hits(&client, room_id, "unique_rst-2_9").await, 1);
    }
}

/// Tampering a byte in an encrypted Tantivy component must fail HMAC integrity
/// verification on the narrow sync path and propagate failure rather than
/// silently returning corrupted membership.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tampered_encrypted_segment_component_is_rejected_by_integrity_verification() {
    let room_id = room_id!("!b-tamper:example.invalid");
    let (_server, _client, session, index_dir, seed_events) =
        setup_existing_encrypted_index(room_id, 20).await;

    let room_dir = index_dir.path().join(room_id.as_str());
    let fast_file = std::fs::read_dir(&room_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|e| e.to_str()) == Some("fast"))
        .expect("segment .fast file must exist");
    let mut raw = std::fs::read(&fast_file).unwrap();
    let mid = raw.len() / 2;
    raw[mid] ^= 0xAA;
    std::fs::write(&fast_file, &raw).unwrap();

    let result = index_room_events_now(&session, room_id.as_str(), seed_events[..3].to_vec()).await;
    assert!(
        matches!(
            result,
            Err(MatrixSearchError::IndexUnavailable | MatrixSearchError::Internal)
        ),
        "tampered encrypted component must fail integrity verification, got {result:?}"
    );
    assert!(
        !db_path(index_dir.path(), room_id).exists(),
        "failed integrity verification must not commit a membership DB"
    );
}

/// Durable live search batching (#2740) remains intact: pending live roots stay
/// deferred while non-deferred history batches use the fast membership path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn durable_live_batching_defers_live_roots_while_fast_membership_handles_history() {
    let root = tempfile::tempdir().unwrap();
    let room_id = room_id!("!b-live-batch:example.invalid");
    let config = MatrixClientStoreConfig::new(
        root.path().join("store"),
        MatrixClientStoreKey::new([11; 32]),
    )
    .with_live_search_batching(
        Duration::from_secs(15 * 60),
        Duration::from_secs(24 * 60 * 60),
    )
    .with_search_index_store(MatrixSearchIndexStoreConfig::new(
        root.path().join("index"),
        MatrixSearchIndexKey::new(TEST_INDEX_KEY),
    ))
    .with_exclusive_store_root();

    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .on_builder(|builder| {
            config
                .apply_to_builder(builder)
                .with_live_search_batching(Some(LiveSearchBatching {
                    normal: Duration::from_secs(15 * 60),
                    low_priority: Duration::from_secs(24 * 60 * 60),
                }))
        })
        .build()
        .await;

    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@writer:example.invalid"));
    let deferred_live = factory
        .text_msg("deferredliveneedle")
        .server_ts(50_000)
        .event_id(event_id!("$live-deferred:example.invalid"))
        .into_event();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id).add_timeline_event(deferred_live.raw().clone()),
        )
        .await;

    let history_batch = make_batch(room_id, "hist", 1_000, 5);
    save_events(&client, room_id, &history_batch).await;
    let session = session_with_key(&client, &server, &root.path().join("index"));

    // Pass both the deferred live event and history batch: live event must stay
    // deferred while history batch commits via fast membership with 0 reader builds.
    let mut combined = vec![deferred_live.clone()];
    combined.extend(history_batch.clone());
    index_room_events_now(&session, room_id.as_str(), combined)
        .await
        .unwrap();

    assert_eq!(search_hits(&client, room_id, "deferredliveneedle").await, 0);
    assert_eq!(search_hits(&client, room_id, "unique_hist_0").await, 1);

    // Replay history batch: 0 writes, 0 reader builds.
    index_room_events_now(&session, room_id.as_str(), history_batch)
        .await
        .unwrap();
    let metrics = session.search_membership_diagnostics();
    assert_eq!(metrics.effective_writes_total, 1);
    assert_eq!(metrics.effective_events_written_total, 5);
    assert_eq!(metrics.reader_builds_total, 0);
    assert_eq!(metrics.fallback_lookups_total, 0);
}

#[test]
fn deletion_component_reads_only_the_payload() {
    use super::segment_sync::{CommittedSegmentInfo, RoomProtection, read_deleted_doc_ids};
    use tantivy::{
        Index, TantivyDocument, Term, doc,
        merge_policy::NoMergePolicy,
        schema::{STRING, Schema},
    };
    for count in [2u32, 63, 64, 65, 200, 1024] {
        let dir = tempfile::tempdir().unwrap();
        let mut schema = Schema::builder();
        let id = schema.add_text_field("id", STRING);
        let index = Index::create_in_dir(dir.path(), schema.build()).unwrap();
        let mut writer = index
            .writer_with_num_threads::<TantivyDocument>(1, 20_000_000)
            .unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        for n in 0..count {
            writer.add_document(doc!(id=>n.to_string())).unwrap();
        }
        writer.commit().unwrap();
        writer.delete_term(Term::from_field_text(id, "0"));
        writer.commit().unwrap();
        let meta = index.searchable_segment_metas().unwrap().remove(0);
        let segment = CommittedSegmentInfo {
            segment_id: meta.id().uuid_string(),
            max_doc: meta.max_doc(),
            del_opstamp: meta.delete_opstamp(),
            num_deleted_docs: meta.num_deleted_docs(),
        };
        let (deleted, stats) =
            read_deleted_doc_ids(dir.path(), &segment, &RoomProtection::Unencrypted).unwrap();
        assert_eq!(deleted, [0]);
        let mut wrong = segment.clone();
        wrong.max_doc += 1;
        wrong.num_deleted_docs += 1;
        assert!(read_deleted_doc_ids(dir.path(), &wrong, &RoomProtection::Unencrypted).is_err());
        assert_eq!(stats.opened_files, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deletion_component_encrypted_generation_replays_without_writes() {
    let id = room_id!("!delete-generation:example.invalid");
    let (_server, client, session, dir, seed) = setup_existing_encrypted_index(id, 65).await;
    let survivor = vec![seed[1].clone()];
    index_room_events_now(&session, id.as_str(), survivor.clone())
        .await
        .unwrap();
    let before = session.search_membership_diagnostics();
    let redaction = unapplied_redaction(
        "$removed:example.invalid",
        seed[0].event_id().unwrap().as_str(),
        20_000,
    );
    {
        let (cache, _handles) = client.event_cache().unwrap().room(id).await.unwrap();
        let rules = client
            .get_room(id)
            .unwrap()
            .clone_info()
            .room_version_rules_or_default()
            .redaction;
        let mut guard = client.search_index().lock().await;
        guard
            .bulk_handle_timeline_event(std::iter::once(redaction), &cache, id, &rules)
            .await
            .unwrap();
    }
    assert!(
        std::fs::read_dir(dir.path().join(id.as_str()))
            .unwrap()
            .flatten()
            .any(|file| file.path().extension().is_some_and(|e| e == "del"))
    );
    index_room_events_now(&session, id.as_str(), survivor.clone())
        .await
        .unwrap();
    let after = session.search_membership_diagnostics();
    assert_eq!(after.metadata_syncs_total, before.metadata_syncs_total + 1);
    assert_eq!(after.effective_writes_total, before.effective_writes_total);
    index_room_events_now(&session, id.as_str(), survivor)
        .await
        .unwrap();
    let replay = session.search_membership_diagnostics();
    assert_eq!(replay.metadata_syncs_total, after.metadata_syncs_total);
    assert_eq!(replay.effective_writes_total, after.effective_writes_total);
    assert_eq!(
        replay.component_files_opened_total,
        after.component_files_opened_total
    );
}

#[test]
fn deletion_component_rejects_truncation() {
    use super::segment_sync::{CommittedSegmentInfo, RoomProtection, read_deleted_doc_ids};
    let dir = tempfile::tempdir().unwrap();
    let segment = CommittedSegmentInfo {
        segment_id: "test".to_owned(),
        max_doc: 2,
        del_opstamp: Some(1),
        num_deleted_docs: 1,
    };
    let path = dir.path().join("test.1.del");
    for size in 0..=8 {
        std::fs::write(&path, vec![0; size]).unwrap();
        assert!(read_deleted_doc_ids(dir.path(), &segment, &RoomProtection::Unencrypted).is_err());
    }
}
