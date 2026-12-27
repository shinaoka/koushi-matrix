//! #2770: the crawler's committed-membership lookup avoids full readers.

use std::path::Path;

use matrix_sdk::{
    Client,
    deserialized_responses::{TimelineEvent, UnableToDecryptInfo, UnableToDecryptReason},
    ruma::{
        EventId, RoomId, event_id, events::room::message::RoomMessageEventContentWithoutRelation,
        room_id, user_id,
    },
    search_index::SearchIndexStoreKind,
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

use super::super::membership::clear_cache_for_testing;
use super::{index_room_events_now, read_record};
use crate::{MatrixClientSession, search_membership_diagnostics};

const KEY: &str = "synthetic-membership-key";
const SDK_KEY: &str = "synthetic-membership-sdk-key";

fn room() -> &'static RoomId {
    room_id!("!membership:example.invalid")
}

struct Fixture {
    _server: MatrixMockServer,
    client: Client,
    session: MatrixClientSession,
    directory: tempfile::TempDir,
    sdk_dir: tempfile::TempDir,
    cache_dir: tempfile::TempDir,
}

async fn open_client(
    server: &MatrixMockServer,
    directory: &Path,
    sdk_dir: &Path,
    cache_dir: &Path,
) -> Client {
    let store =
        SearchIndexStoreKind::encrypted_directory_ngram(directory.to_owned(), KEY.into(), 2, 4)
            .unwrap();
    server
        .client_builder()
        .on_builder(|builder| {
            builder
                .sqlite_store_with_cache_path(sdk_dir, cache_dir, Some(SDK_KEY))
                .search_index_store(store)
        })
        .build()
        .await
}

async fn setup() -> Fixture {
    let server = MatrixMockServer::new().await;
    let directory = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let client = open_client(&server, directory.path(), sdk_dir.path(), cache_dir.path()).await;
    server
        .sync_room(&client, JoinedRoomBuilder::new(room()))
        .await;
    let session = session_for(&client, &server, directory.path());
    Fixture {
        _server: server,
        client,
        session,
        directory,
        sdk_dir,
        cache_dir,
    }
}

fn session_for(
    client: &Client,
    server: &MatrixMockServer,
    directory: &Path,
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
    .with_search_index_directory_for_testing(directory)
    .with_search_index_key_for_testing(KEY)
}

fn message(factory: &EventFactory, id: &str, body: &str) -> TimelineEvent {
    let id = EventId::parse(id).unwrap();
    factory.text_msg(body).event_id(&id).into_event()
}

async fn save_events(client: &Client, events: &[TimelineEvent]) {
    let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
        client.event_cache_store().lock().await.unwrap();
    for event in events {
        store.save_event(room(), event.clone()).await.unwrap();
    }
}

/// A commit made by the SDK's own indexer (no crawler metadata).
async fn sdk_write(client: &Client, events: Vec<TimelineEvent>) {
    let mut guard = client.search_index().lock().await;
    let rules = client
        .get_room(room())
        .unwrap()
        .clone_info()
        .room_version_rules_or_default()
        .redaction;
    let (cache, _handles) = client.event_cache().unwrap().room(room()).await.unwrap();
    guard
        .bulk_handle_timeline_event(events.into_iter(), &cache, room(), &rules)
        .await
        .unwrap();
}

async fn hits(client: &Client, query: &str) -> Vec<String> {
    let mut found = client
        .get_room(room())
        .unwrap()
        .search_literal_page(query, 100, None)
        .await
        .unwrap()
        .into_iter()
        .map(|cursor| cursor.event_id.to_string())
        .collect::<Vec<_>>();
    found.sort();
    found
}

async fn commit_record(directory: &Path) -> Option<Vec<u8>> {
    read_record(&directory.join(room().as_str()).join("meta.json")).unwrap()
}

fn sidecar(directory: &Path, name: &str) -> std::path::PathBuf {
    directory.join(room().as_str()).join(name)
}

/// An existing encrypted index without metadata is rebuilt once; every later
/// ordinary batch (including a duplicate and a new generation) is answered
/// from metadata without a full reader, and so is a replay after restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_checks_avoid_full_readers_across_generations_and_restart() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));

    // Existing index populated by the SDK subscriber, with no crawler metadata.
    let seeds: Vec<_> = (0..64)
        .map(|n| {
            message(
                &factory,
                &format!("$seed{n}:example.invalid"),
                &format!("seed{n} body"),
            )
        })
        .collect();
    save_events(&fixture.client, &seeds).await;
    sdk_write(&fixture.client, seeds).await;

    let batch_one = vec![
        message(&factory, "$one-a:example.invalid", "batchonealpha"),
        message(&factory, "$one-b:example.invalid", "batchonebeta"),
    ];
    let batch_two = vec![
        message(&factory, "$two-a:example.invalid", "batchtwoalpha"),
        message(&factory, "$two-b:example.invalid", "batchtwobeta"),
    ];
    let batch_three = vec![message(&factory, "$three:example.invalid", "batchthree")];
    save_events(
        &fixture.client,
        &[batch_one.clone(), batch_two.clone(), batch_three.clone()].concat(),
    )
    .await;

    index_room_events_now(&fixture.session, room().as_str(), batch_one.clone())
        .await
        .unwrap();
    let after_first = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(
        after_first.rebuilds, 1,
        "existing index metadata is rebuilt once"
    );
    assert_eq!(after_first.fallback_lookups, 0);
    assert_eq!(after_first.reader_builds, 1);
    assert_eq!(after_first.effective_writes, 2);
    assert_eq!(
        hits(&fixture.client, "batchonealpha").await,
        ["$one-a:example.invalid"]
    );

    let committed = commit_record(fixture.directory.path()).await;
    index_room_events_now(&fixture.session, room().as_str(), batch_two.clone())
        .await
        .unwrap();
    assert_ne!(commit_record(fixture.directory.path()).await, committed);
    let after_second = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(after_second.fast_lookups, 1);
    assert_eq!(after_second.fallback_lookups, 0);
    assert_eq!(after_second.reader_builds, after_first.reader_builds);
    assert_eq!(after_second.effective_writes, 4);

    // Duplicate replay of an already-indexed batch: no commit, no reader.
    let committed = commit_record(fixture.directory.path()).await;
    let opened = after_second.component_files_opened;
    let decrypted = after_second.component_bytes_opened;
    index_room_events_now(&fixture.session, room().as_str(), batch_one.clone())
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    let after_duplicate = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(after_duplicate.fast_lookups, 2);
    assert_eq!(after_duplicate.fallback_lookups, 0);
    assert_eq!(after_duplicate.reader_builds, after_first.reader_builds);
    assert_eq!(after_duplicate.effective_writes, 4);
    assert_eq!(after_duplicate.component_files_opened, opened);
    assert_eq!(after_duplicate.component_bytes_opened, decrypted);
    assert_eq!(
        hits(&fixture.client, "batchonealpha").await,
        ["$one-a:example.invalid"]
    );

    index_room_events_now(&fixture.session, room().as_str(), batch_three.clone())
        .await
        .unwrap();
    let after_third = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(after_third.fast_lookups, 3);
    assert_eq!(after_third.fallback_lookups, 0);
    assert_eq!(after_third.reader_builds, after_first.reader_builds);
    assert_eq!(after_third.effective_writes, 5);
    assert_eq!(
        hits(&fixture.client, "batchthree").await,
        ["$three:example.invalid"]
    );

    // Restart: the on-disk metadata bound to the committed generation is
    // trusted without rebuilding or opening a reader.
    let directory_path = fixture.directory.path().to_owned();
    let sdk_path = fixture.sdk_dir.path().to_owned();
    let cache_path = fixture.cache_dir.path().to_owned();
    let server = fixture._server;
    drop(fixture.session);
    drop(fixture.client);
    let client = open_client(&server, &directory_path, &sdk_path, &cache_path).await;
    let session = session_for(&client, &server, &directory_path);
    clear_cache_for_testing(&fixture.directory.path().join(room().as_str()));
    let committed = commit_record(&directory_path).await;
    index_room_events_now(&session, room().as_str(), batch_two.clone())
        .await
        .unwrap();
    assert_eq!(commit_record(&directory_path).await, committed);
    let restarted = search_membership_diagnostics(&session).await;
    assert_eq!(restarted.fast_lookups, 1);
    assert_eq!(restarted.fallback_lookups, 0);
    assert_eq!(restarted.reader_builds, 0);
    assert_eq!(restarted.rebuilds, 0);
    assert_eq!(restarted.effective_writes, 0);
    assert!(restarted.metadata_bytes_read > 0);
    assert_eq!(
        hits(&client, "batchtwoalpha").await,
        ["$two-a:example.invalid"]
    );
    assert_eq!(
        hits(&client, "batchonealpha").await,
        ["$one-a:example.invalid"]
    );
}

/// Missing, truncated and foreign-commit-stale metadata recover through
/// fallback/rebuild, and a replay still commits nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_stale_and_interrupted_metadata_recover_without_duplicate_writes() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    let batch = vec![
        message(&factory, "$m-a:example.invalid", "metarecoveralpha"),
        message(&factory, "$m-b:example.invalid", "metarecoverbeta"),
    ];
    save_events(&fixture.client, &batch).await;
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    let committed = commit_record(fixture.directory.path()).await;

    // Simulate an interrupted metadata append.
    std::fs::write(
        sidecar(fixture.directory.path(), "koushi-membership-v2.log"),
        b"partial",
    )
    .unwrap();
    clear_cache_for_testing(&fixture.directory.path().join(room().as_str()));
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    let recovered = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(recovered.rebuilds, 1);
    assert_eq!(recovered.effective_writes, 2);
    assert_eq!(
        hits(&fixture.client, "metarecoveralpha").await,
        ["$m-a:example.invalid"]
    );

    // Missing metadata.
    std::fs::remove_file(sidecar(
        fixture.directory.path(),
        "koushi-membership-v2.snap",
    ))
    .unwrap();
    let _ = std::fs::remove_file(sidecar(
        fixture.directory.path(),
        "koushi-membership-v2.log",
    ));
    clear_cache_for_testing(&fixture.directory.path().join(room().as_str()));
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    let recovered = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(recovered.rebuilds, 2);
    assert_eq!(recovered.effective_writes, 2);

    // A commit by the SDK subscriber leaves the metadata stale. The crawler
    // notices the generation change and does not rewrite the replayed batch.
    let foreign = vec![message(
        &factory,
        "$foreign:example.invalid",
        "foreigncommit",
    )];
    save_events(&fixture.client, &foreign).await;
    sdk_write(&fixture.client, foreign).await;
    let committed = commit_record(fixture.directory.path()).await;
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    let recovered = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(recovered.rebuilds, 3);
    assert_eq!(recovered.effective_writes, 2);
    assert_eq!(
        hits(&fixture.client, "foreigncommit").await,
        ["$foreign:example.invalid"]
    );
    assert_eq!(
        hits(&fixture.client, "metarecoveralpha").await,
        ["$m-a:example.invalid"]
    );

    // Missing metadata on an existing index whose sidecar never existed.
    std::fs::remove_file(sidecar(
        fixture.directory.path(),
        "koushi-membership-v2.snap",
    ))
    .unwrap();
    clear_cache_for_testing(&fixture.directory.path().join(room().as_str()));
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    let recovered = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(recovered.rebuilds, 4);
    assert_eq!(recovered.effective_writes, 2);
}

/// Edits, redactions and late decryption keep their exact search results and
/// write counts; ordinary checks afterwards recover the fast path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edits_redactions_and_late_decryption_stay_correct() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    let root_id = "$root:example.invalid";
    let edit_id = "$edit:example.invalid";
    let original = message(&factory, root_id, "originalneedle");
    save_events(&fixture.client, std::slice::from_ref(&original)).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![original])
        .await
        .unwrap();
    assert_eq!(hits(&fixture.client, "originalneedle").await, [root_id]);

    // Edit: writes the replacement once, replay writes nothing.
    let edit = factory
        .text_msg("* editedneedle")
        .edit(
            EventId::parse(root_id).unwrap(),
            RoomMessageEventContentWithoutRelation::text_plain("editedneedle"),
        )
        .event_id(EventId::parse(edit_id).unwrap())
        .into_event();
    save_events(&fixture.client, std::slice::from_ref(&edit)).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![edit.clone()])
        .await
        .unwrap();
    let after_edit = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(after_edit.effective_writes, 2);
    assert_eq!(hits(&fixture.client, "editedneedle").await, [edit_id]);
    assert!(hits(&fixture.client, "originalneedle").await.is_empty());
    let committed = commit_record(fixture.directory.path()).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![edit])
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    assert_eq!(
        search_membership_diagnostics(&fixture.session)
            .await
            .effective_writes,
        2
    );

    // An ordinary batch after the edit rebuilds once and then runs fast.
    let ordinary = message(&factory, "$after-edit:example.invalid", "aftereditneedle");
    save_events(&fixture.client, std::slice::from_ref(&ordinary)).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![ordinary.clone()])
        .await
        .unwrap();
    let after_ordinary = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(after_ordinary.rebuilds, 1);
    assert_eq!(after_ordinary.effective_writes, 3);
    assert_eq!(
        hits(&fixture.client, "aftereditneedle").await,
        ["$after-edit:example.invalid"]
    );

    // Redaction removes the root/current document and replay commits nothing.
    let redaction = factory
        .redaction(EventId::parse(root_id).unwrap())
        .event_id(event_id!("$redaction:example.invalid"))
        .into_event();
    save_events(&fixture.client, std::slice::from_ref(&redaction)).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![redaction.clone()])
        .await
        .unwrap();
    let after_redaction = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(after_redaction.effective_writes, 4);
    assert!(hits(&fixture.client, "editedneedle").await.is_empty());
    let committed = commit_record(fixture.directory.path()).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![redaction])
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    assert_eq!(
        search_membership_diagnostics(&fixture.session)
            .await
            .effective_writes,
        4
    );

    // Late decryption: the UTD event is a no-op, the decrypted event indexes.
    let late_id = EventId::parse("$late:example.invalid").unwrap();
    let decrypted = message(&factory, late_id.as_str(), "laten needle");
    let utd = decrypted.to_utd(UnableToDecryptInfo {
        session_id: None,
        reason: UnableToDecryptReason::MissingMegolmSession {
            withheld_code: None,
        },
    });
    save_events(&fixture.client, std::slice::from_ref(&utd)).await;
    let committed = commit_record(fixture.directory.path()).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![utd])
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    assert!(hits(&fixture.client, "laten needle").await.is_empty());

    save_events(&fixture.client, std::slice::from_ref(&decrypted)).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![decrypted.clone()])
        .await
        .unwrap();
    assert_eq!(
        hits(&fixture.client, "laten needle").await,
        [late_id.as_str()]
    );
    let committed = commit_record(fixture.directory.path()).await;
    index_room_events_now(&fixture.session, room().as_str(), vec![decrypted])
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
    assert_eq!(
        search_membership_diagnostics(&fixture.session)
            .await
            .effective_writes,
        5
    );
}

/// The crawler's own race with a subscriber commit still notices the changed
/// generation through the metadata fast path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_foreign_commit_between_metadata_lookup_and_lock_is_not_trusted() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    let batch = vec![message(&factory, "$race-a:example.invalid", "racealpha")];
    save_events(&fixture.client, &batch).await;
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    let committed = commit_record(fixture.directory.path()).await;

    // A foreign commit after the metadata was valid makes it stale.
    let foreign = vec![message(&factory, "$race-b:example.invalid", "racebeta")];
    save_events(&fixture.client, &foreign).await;
    sdk_write(&fixture.client, foreign).await;
    let after_foreign = commit_record(fixture.directory.path()).await;
    assert_ne!(after_foreign, committed);

    // The replay must rebuild/verify against the new generation and write
    // nothing for the unchanged batch.
    index_room_events_now(&fixture.session, room().as_str(), batch)
        .await
        .unwrap();
    assert_eq!(commit_record(fixture.directory.path()).await, after_foreign);
    let diagnostics = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(diagnostics.effective_writes, 1);
    assert_eq!(
        hits(&fixture.client, "racealpha").await,
        ["$race-a:example.invalid"]
    );
    assert_eq!(
        hits(&fixture.client, "racebeta").await,
        ["$race-b:example.invalid"]
    );
}

/// #2770: a missing or truncated component is not certified from metadata.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn corrupt_component_is_not_certified_from_membership_metadata() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    let batch = vec![message(
        &factory,
        "$corrupt:example.invalid",
        "corruptneedle",
    )];
    save_events(&fixture.client, &batch).await;
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    let committed = commit_record(fixture.directory.path()).await;
    assert_eq!(
        hits(&fixture.client, "corruptneedle").await,
        ["$corrupt:example.invalid"]
    );

    let room_dir = fixture.directory.path().join(room().as_str());
    let component = std::fs::read_dir(&room_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("term"))
        .expect("index has a terms component");
    let mut bytes = std::fs::read(&component).unwrap();
    bytes.truncate(bytes.len() / 2);
    std::fs::write(&component, bytes).unwrap();

    let result = index_room_events_now(&fixture.session, room().as_str(), batch).await;
    assert!(result.is_err(), "corrupt components must fail the batch");
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
}

/// #2770: a foreign commit between the metadata lookup and the writer lock
/// invalidates the lookup even on the fast path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_foreign_commit_after_metadata_lookup_invalidates_the_fast_lookup() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    let batch = vec![message(
        &factory,
        "$lookup-a:example.invalid",
        "lookupalpha",
    )];
    save_events(&fixture.client, &batch).await;
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    let room_dir = fixture.directory.path().join(room().as_str());
    let record = room_dir.join("meta.json");
    let record_bytes = read_record(&record).unwrap().unwrap();
    let roots: std::collections::HashSet<_> = batch
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    let key = KEY.as_bytes();
    let counters = &fixture.session.diagnostic_counters;
    let foreign = vec![message(&factory, "$lookup-b:example.invalid", "lookupbeta")];
    save_events(&fixture.client, &foreign).await;
    let client = fixture.client.clone();
    let (_, found) = super::lookup_then_lock(
        Some(&record),
        || async {
            let held =
                super::super::membership::lookup(&room_dir, key, &record_bytes, &roots, counters)
                    .expect("metadata answers the lookup");
            assert!(held.contains(&EventId::parse("$lookup-a:example.invalid").unwrap()));
            sdk_write(&client, foreign).await;
            Ok::<_, crate::MatrixSearchError>(held)
        },
        || async { fixture.client.search_index().lock().await },
    )
    .await
    .unwrap();
    assert!(
        found.is_none(),
        "a commit before the lock must invalidate the lookup"
    );
}

/// #2770: a missing encrypted-index key file invalidates the metadata and
/// defers to the authoritative SDK lookup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_index_key_file_is_not_certified_from_metadata() {
    let fixture = setup().await;
    let factory = EventFactory::new()
        .room(room())
        .sender(user_id!("@writer:example.invalid"));
    let batch = vec![message(
        &factory,
        "$keyfile:example.invalid",
        "keyfileneedle",
    )];
    save_events(&fixture.client, &batch).await;
    index_room_events_now(&fixture.session, room().as_str(), batch.clone())
        .await
        .unwrap();
    let committed = commit_record(fixture.directory.path()).await;
    let room_dir = fixture.directory.path().join(room().as_str());
    std::fs::remove_file(room_dir.join("seshat-index.key")).unwrap();
    let before = search_membership_diagnostics(&fixture.session).await;

    let _ = index_room_events_now(&fixture.session, room().as_str(), batch).await;
    let after = search_membership_diagnostics(&fixture.session).await;
    assert_eq!(
        after.fast_lookups, before.fast_lookups,
        "metadata must not certify a missing key file"
    );
    assert_eq!(commit_record(fixture.directory.path()).await, committed);
}
