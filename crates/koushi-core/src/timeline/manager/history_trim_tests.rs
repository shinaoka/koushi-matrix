//! #2713: the memory cap of one displayed room.
//!
//! The running manager drives a real room actor over a stored history, with the
//! harness of the memory baseline (#2701). Every layer is measured where it
//! holds the rows.

use koushi_protocol::event::PaginationState;
use matrix_sdk::{
    Client, cross_process_lock::CrossProcessLockConfig, test_utils::mocks::MatrixMockServer,
};

use super::payload_baseline_tests::{
    GapVariant, Reader, client_at, main_room, seed, stored_event_count,
};
use crate::timeline::RoomPayloadDiagnostics;

/// The accepted limits: trim to 1,024 events when a room holds more than 1,536.
const TRIM_ABOVE_EVENTS: u64 = 1_536;
const TRIM_TO_EVENTS: u64 = 1_024;
/// Sixteen full chunks.
const STORED_EVENTS: usize = 2_048;

async fn open_and_scroll_back(store: &std::path::Path) -> (MatrixMockServer, Client, Reader) {
    let server = MatrixMockServer::new().await;
    let client = client_at(&server, store, None, CrossProcessLockConfig::SingleProcess).await;
    seed(&client, main_room(), STORED_EVENTS, GapVariant::None).await;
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
    let (_server, client, mut reader) = open_and_scroll_back(store.path()).await;

    // Decision (c): a reader deep in history is not trimmed.
    let scrolled = room(&reader).await;
    let cached = scrolled.cached_chunks.expect("readable cache");
    assert_eq!(cached.payload.events, STORED_EVENTS as u64);

    reader.return_to_live(main_room()).await;

    let settled = room(&reader).await;
    let cached = settled.cached_chunks.expect("readable cache");
    let timeline = settled.sdk_timeline.expect("live SDK timeline");
    assert!(
        (TRIM_TO_EVENTS..=TRIM_ABOVE_EVENTS).contains(&cached.payload.events),
        "the SDK event cache holds {} events",
        cached.payload.events
    );
    assert!(timeline.events < cached.payload.events);
    assert_eq!(settled.core_projection.events, timeline.events);
    assert_eq!(
        stored_event_count(&client, main_room()).await,
        STORED_EVENTS,
        "a trim never touches the stored history"
    );
    reader.shut_down().await;
}
