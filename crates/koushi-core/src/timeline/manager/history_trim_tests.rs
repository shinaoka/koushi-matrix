//! #2713: the memory cap of one displayed room.
//!
//! The running manager drives a real room actor over a stored history, with the
//! harness of the memory baseline (#2701). Every layer is measured where it
//! holds the rows.

use std::time::Duration;

use koushi_protocol::{
    command::{InitialBackfillPolicy, TimelineCommand},
    event::{
        CoreEvent, PaginationDirection, PaginationState, TimelineEvent, TimelineItemId,
        TimelineViewportObservation,
    },
    ids::{TimelineKey, TimelineKind},
};
use matrix_sdk::{
    Client, cross_process_lock::CrossProcessLockConfig, test_utils::mocks::MatrixMockServer,
};

use super::payload_baseline_tests::{
    EVENTS_PER_CHUNK, GapVariant, Reader, STEP_TIMEOUT, client_at, main_room, seed,
    stored_event_count, stored_id,
};
use crate::timeline::{
    RoomPayloadDiagnostics,
    history_cap::{HistoryLimits, hold_test_trims, set_test_limits},
    test_support::fake_rid,
};

/// The accepted limit, which is eight full chunks.
const TRIM_TO_EVENTS: u64 = 1_024;
/// Sixteen full chunks.
const STORED_EVENTS: usize = 2_048;

async fn open_and_scroll_back(
    store: &std::path::Path,
    events: usize,
) -> (MatrixMockServer, Client, Reader) {
    let server = MatrixMockServer::new().await;
    let client = client_at(&server, store, None, CrossProcessLockConfig::SingleProcess).await;
    seed(&client, main_room(), events, GapVariant::None).await;
    server.sync_joined_room(&client, main_room()).await;
    let mut reader = Reader::new(client.clone());
    reader.select(main_room()).await;
    while reader.page_back(main_room()).await != PaginationState::EndReached {}
    (server, client, reader)
}

async fn room(reader: &Reader) -> RoomPayloadDiagnostics {
    let [room] = reader.settle().await.room_payloads[..] else {
        panic!("one resident room");
    };
    room
}

#[tokio::test]
async fn returning_to_the_live_edge_trims_every_layer_to_the_limit() {
    let store = tempfile::tempdir().expect("store");
    let (_server, client, mut reader) = open_and_scroll_back(store.path(), STORED_EVENTS).await;

    // Decision (c): a reader deep in history is not trimmed.
    let scrolled = room(&reader).await;
    let cached = scrolled.cached_chunks.expect("readable cache");
    assert_eq!(cached.payload.events, STORED_EVENTS as u64);

    reader.return_to_live(main_room()).await;

    let settled = room(&reader).await;
    let cached = settled.cached_chunks.expect("readable cache");
    let timeline = settled.sdk_timeline.expect("live SDK timeline");
    assert_eq!(cached.payload.events, TRIM_TO_EVENTS);
    assert!(timeline.events < cached.payload.events);
    assert_eq!(settled.core_projection.events, timeline.events);
    assert_eq!(
        stored_event_count(&client, main_room()).await,
        STORED_EVENTS,
        "a trim never touches the stored history"
    );
    reader.shut_down().await;
}

/// Limits small enough for a short history, which still leave more than one
/// display window of rows.
fn use_small_limits() {
    set_test_limits(HistoryLimits {
        trim_above_events: 6 * EVENTS_PER_CHUNK,
        keep_events: 4 * EVENTS_PER_CHUNK,
        max_estimated_bytes: usize::MAX,
    });
}

const SMALL_HISTORY: usize = 10 * EVENTS_PER_CHUNK;

async fn history_requests(server: &MatrixMockServer) -> usize {
    let requests = server.received_requests().await.expect("requests");
    requests
        .iter()
        .map(|request| request.url.path())
        .filter(|path| path.ends_with("/messages") || path.contains("/context/"))
        .count()
}

/// The reader is told that there is more to load again, sees every message
/// again when scrolling back, and no request is made for any of them.
#[tokio::test]
async fn trimmed_history_comes_back_from_the_store() {
    use_small_limits();
    let store = tempfile::tempdir().expect("store");
    let (server, client, mut reader) = open_and_scroll_back(store.path(), SMALL_HISTORY).await;
    let before = room(&reader).await;
    let events = |room: RoomPayloadDiagnostics| {
        (
            room.cached_chunks.expect("readable cache").payload.events,
            room.sdk_timeline.expect("live SDK timeline").events,
            room.core_projection.events,
        )
    };
    assert_eq!(events(before).0, SMALL_HISTORY as u64);
    let requests = history_requests(&server).await;

    reader.return_to_live(main_room()).await;
    let told = reader
        .wait_for(|event| match event {
            TimelineEvent::PaginationStateChanged {
                request_id: None, ..
            } => Some(event),
            _ => None,
        })
        .await;
    // The GPUI client's own test reads this file.
    let expected: TimelineEvent = serde_json::from_str(include_str!(
        "../../../tests/fixtures/timeline_trim/pagination_event.json"
    ))
    .expect("an event");
    assert_eq!(told, expected);
    assert_eq!(
        events(room(&reader).await).0,
        4 * EVENTS_PER_CHUNK as u64,
        "trimmed"
    );

    while reader.page_back(main_room()).await != PaginationState::EndReached {}
    assert_eq!(events(room(&reader).await), events(before));
    assert_eq!(
        stored_event_count(&client, main_room()).await,
        SMALL_HISTORY
    );
    assert_eq!(history_requests(&server).await, requests);
    reader.shut_down().await;
}

/// The reader scrolls away while the trim waits for the event cache.
#[tokio::test]
async fn a_trim_is_withdrawn_when_the_reader_scrolls_away() {
    use_small_limits();
    let gate = hold_test_trims();
    let store = tempfile::tempdir().expect("store");
    let (_server, _client, mut reader) = open_and_scroll_back(store.path(), SMALL_HISTORY).await;
    while reader.events.try_recv().is_ok() {}
    reader.return_to_live(main_room()).await;
    gate.arrived.acquire().await.expect("a trim").forget();

    let mut window = None;
    while let Ok(event) = reader.events.try_recv() {
        if let CoreEvent::Timeline(TimelineEvent::NavigationUpdated { snapshot, .. }) = event {
            window = snapshot.display_window.or(window);
        }
    }
    let window = window.expect("the live window");
    assert!(window.reaches_live_end);
    let key = reader.room_key(main_room());
    let request_id = fake_rid(reader.next_sequence());
    reader
        .command(TimelineCommand::ObserveViewport {
            request_id,
            key: key.clone(),
            observation: TimelineViewportObservation {
                display_window_revision: Some(window.revision),
                first_visible_event_id: window.first_event_id.clone(),
                last_visible_event_id: window.first_event_id,
                at_bottom: false,
                ..Default::default()
            },
        })
        .await;
    // A room can't page forward. The answer comes after the observation.
    let request_id = fake_rid(reader.next_sequence());
    reader
        .command(TimelineCommand::Paginate {
            request_id,
            key,
            direction: PaginationDirection::Forward,
            event_count: 1,
        })
        .await;
    reader.wait_for_failure(request_id).await;

    gate.open.add_permits(1);
    assert_eq!(
        room(&reader)
            .await
            .cached_chunks
            .expect("cache")
            .payload
            .events,
        SMALL_HISTORY as u64,
        "nothing leaves under a reader who has scrolled away"
    );

    // It is asked for again at the live edge.
    gate.open.add_permits(10);
    reader.return_to_live(main_room()).await;
    gate.arrived.acquire().await.expect("a trim").forget();
    assert_eq!(
        room(&reader)
            .await
            .cached_chunks
            .expect("cache")
            .payload
            .events,
        4 * EVENTS_PER_CHUNK as u64
    );
    reader.shut_down().await;
}

/// Opening a message that was unloaded shows it from the store.
#[tokio::test]
async fn a_trimmed_message_opens_from_the_store() {
    use_small_limits();
    let store = tempfile::tempdir().expect("store");
    let (server, _client, mut reader) = open_and_scroll_back(store.path(), SMALL_HISTORY).await;
    let requests = history_requests(&server).await;
    reader.return_to_live(main_room()).await;
    assert!(
        room(&reader)
            .await
            .cached_chunks
            .expect("cache")
            .payload
            .events
            < SMALL_HISTORY as u64
    );

    // The edited message 5 is in the first chunk.
    let target = stored_id(5).to_string();
    let focused = TimelineKey {
        account_key: reader.account.clone(),
        kind: TimelineKind::Focused {
            room_id: main_room().to_string(),
            event_id: target.clone(),
        },
    };
    let request_id = fake_rid(reader.next_sequence());
    reader
        .command(TimelineCommand::Subscribe {
            request_id,
            key: focused.clone(),
            initial_backfill: InitialBackfillPolicy::Disabled,
        })
        .await;
    let body = reader
        .wait_for(|event| match event {
            TimelineEvent::InitialItems { key, items, .. } if key == focused => Some(
                items
                    .into_iter()
                    .find(|item| {
                        matches!(&item.id, TimelineItemId::Event { event_id } if *event_id == target)
                    })
                    .and_then(|item| item.body),
            ),
            _ => None,
        })
        .await;
    assert_eq!(body.as_deref(), Some("edited message 7"));
    assert_eq!(history_requests(&server).await, requests);
    reader.shut_down().await;
}

/// Nothing is unloaded while a message is being sent; it is afterwards.
#[tokio::test]
async fn history_is_not_trimmed_while_a_message_is_being_sent() {
    use_small_limits();
    let store = tempfile::tempdir().expect("store");
    let (server, _client, mut reader) = open_and_scroll_back(store.path(), SMALL_HISTORY).await;
    server.mock_room_state_encryption().plain().mount().await;
    server
        .mock_room_send()
        .respond_with(
            wiremock::ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "event_id": "$sent:example.invalid" }))
                .set_delay(Duration::from_secs(3)),
        )
        .mount()
        .await;

    let request_id = fake_rid(reader.next_sequence());
    let key = reader.room_key(main_room());
    reader
        .command(TimelineCommand::SendText {
            request_id,
            key,
            transaction_id: "synthetic-transaction".to_owned(),
            document: koushi_state::ComposerDocument::from_plain_text("synthetic"),
        })
        .await;
    reader.return_to_live(main_room()).await;
    // Shorter than the send, longer than a trim.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(reader.cached_events().await, SMALL_HISTORY as u64);

    tokio::time::timeout(STEP_TIMEOUT, async {
        while reader.cached_events().await >= SMALL_HISTORY as u64 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("trimmed once the message is sent");
    reader.shut_down().await;
}
