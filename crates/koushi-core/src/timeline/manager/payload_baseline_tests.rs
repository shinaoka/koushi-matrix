//! #2701 item 2, stage 1: per-room payload counters and the memory baseline.
//!
//! The baseline drives the running manager over an encrypted SQLite store and
//! an in-process mock homeserver. It is one process per phase and run, because
//! heap and footprint are process-wide; `scripts/measure-timeline-payload.mjs`
//! seeds the stores, runs the matrix and prints the table.

use std::{path::Path, sync::Arc, time::Duration};

use koushi_protocol::{
    command::TimelineCommand,
    event::{CoreEvent, PaginationDirection, PaginationState, TimelineEvent},
    ids::{AccountKey, TimelineKey},
};
use koushi_sdk::MatrixClientSession;
use matrix_sdk::{
    Client,
    cross_process_lock::CrossProcessLockConfig,
    linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update},
    ruma::{
        OwnedEventId, RoomId, events::room::message::RoomMessageEventContentWithoutRelation,
        room_id, user_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_base::event_cache::{Event, Gap};
use matrix_sdk_test::event_factory::EventFactory;
use tokio::sync::{broadcast, mpsc, oneshot};

use super::{TimelineManagerControl, TimelineMessage, TimelineResidencyDiagnostics};
use crate::{
    executor,
    timeline::{
        NavigationProjectionIngress, NavigationProjectionIntent,
        test_support::{fake_rid, live_tail_test_manager},
    },
};

/// The SDK event cache's own chunk capacity.
pub(super) const EVENTS_PER_CHUNK: usize = 128;
const GAP_TOKEN: &str = "stored-gap-token";
/// Stored chunks above the gap in the deep variant: beyond the 32-batch ceiling.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const DEEP_GAP_CHUNKS: usize = 40;
pub(super) const STEP_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) fn main_room() -> &'static RoomId {
    room_id!("!payload-main:example.invalid")
}

pub(super) fn stored_id(index: usize) -> OwnedEventId {
    OwnedEventId::try_from(format!("$stored-{index}:example.invalid")).expect("synthetic id")
}

/// 60 % short text, 20 % formatted, 10 % reactions, 10 % edits, and one
/// 32, 48 or 64 KiB message per 1,000 events.
fn stored_event(factory: &EventFactory, index: usize) -> Event {
    let id = stored_id(index);
    if index % 1_000 == 500 {
        let size = [32, 48, 64][index / 1_000 % 3] * 1_024;
        return factory
            .text_msg("x".repeat(size))
            .event_id(&id)
            .into_event();
    }
    match index % 10 {
        2 | 6 => factory
            .text_html(
                format!("formatted message {index} with a few more words"),
                format!("<p>formatted <strong>message {index}</strong> with <em>a few</em> more words</p>"),
            )
            .event_id(&id)
            .into_event(),
        3 => factory.reaction(stored_id(index - 2), "👍").event_id(&id).into_event(),
        7 => factory
            .text_msg(format!("* edited message {index}"))
            .edit(
                stored_id(index - 2),
                RoomMessageEventContentWithoutRelation::text_plain(format!(
                    "edited message {index}"
                )),
            )
            .event_id(&id)
            .into_event(),
        _ => factory
            .text_msg(format!("short message {index}, about one line of text"))
            .event_id(&id)
            .into_event(),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GapVariant {
    None,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    Visible,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    Deep,
}

impl GapVariant {
    fn chunks_above(self) -> Option<usize> {
        match self {
            Self::None => None,
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            Self::Visible => Some(1),
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            Self::Deep => Some(DEEP_GAP_CHUNKS),
        }
    }
}

pub(super) async fn client_at(
    server: &MatrixMockServer,
    store: &Path,
    passphrase: Option<&str>,
    config: CrossProcessLockConfig,
) -> Client {
    server
        .client_builder()
        .on_builder(|builder| {
            builder
                .sqlite_store(store, passphrase)
                .cross_process_store_config(config)
        })
        .build()
        .await
}

/// Persist `events` in full chunks, with the variant's gap between two chunks.
pub(super) async fn seed(
    client: &Client,
    room: &RoomId,
    events: usize,
    gap: GapVariant,
) -> Vec<u64> {
    let factory = EventFactory::new()
        .room(room)
        .sender(user_id!("@alice:example.invalid"));
    factory.set_next_ts(1_700_000_000_000);
    let chunks = events.div_ceil(EVENTS_PER_CHUNK);
    let mut chunk_bytes = Vec::with_capacity(chunks);
    let gap_before = gap.chunks_above().map(|above| {
        assert!(above < chunks, "the room is too short for this gap");
        chunks - above
    });
    let mut previous = None;
    let mut next = 0;
    let mut link = move || {
        let new = ChunkIdentifier::new(next);
        next += 1;
        (previous.replace(new), new)
    };
    let store = client.event_cache_store().lock().await.expect("store");
    let store = store.as_clean().expect("clean store");
    let mut updates = Vec::new();
    for chunk in 0..chunks {
        if gap_before == Some(chunk) {
            let (previous, new) = link();
            updates.push(Update::NewGapChunk {
                previous,
                new,
                next: None,
                gap: Gap {
                    token: GAP_TOKEN.to_owned(),
                },
            });
        }
        let (previous, new) = link();
        updates.push(Update::NewItemsChunk {
            previous,
            new,
            next: None,
        });
        let first = chunk * EVENTS_PER_CHUNK;
        let items: Vec<_> = (first..events.min(first + EVENTS_PER_CHUNK))
            .map(|index| stored_event(&factory, index))
            .collect();
        chunk_bytes.push(
            items
                .iter()
                .map(|event| event.raw().json().get().len() as u64)
                .sum(),
        );
        updates.push(Update::PushItems {
            at: Position::new(new, 0),
            items,
        });
        // One transaction per 100 chunks: each one syncs the disk.
        if chunk % 100 == 99 || chunk + 1 == chunks {
            store
                .handle_linked_chunk_updates(
                    LinkedChunkId::Room(room),
                    std::mem::take(&mut updates),
                )
                .await
                .expect("seed chunks");
        }
    }
    chunk_bytes
}

/// Events of `room` in the store, loaded or not.
pub(super) async fn stored_event_count(client: &Client, room: &RoomId) -> usize {
    client
        .event_cache_store()
        .lock()
        .await
        .expect("store")
        .as_clean()
        .expect("clean store")
        .load_all_chunks_metadata(LinkedChunkId::Room(room))
        .await
        .expect("chunk metadata")
        .iter()
        .map(|chunk| chunk.num_items)
        .sum()
}

pub(super) struct Reader {
    commands: mpsc::Sender<TimelineMessage>,
    control: mpsc::Sender<TimelineManagerControl>,
    navigation: NavigationProjectionIngress,
    pub(super) events: broadcast::Receiver<CoreEvent>,
    pub(super) account: AccountKey,
    sequence: u64,
    /// History requests already attributed to a reported step.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    requests_seen: usize,
    actor: executor::JoinHandle<()>,
    drain: executor::JoinHandle<()>,
}

impl Reader {
    pub(super) fn new(client: Client) -> Self {
        let user = client.user_id().expect("test account").to_string();
        let mut manager = live_tail_test_manager(Default::default());
        manager.session = Some(Arc::new(MatrixClientSession::from_client_for_testing(
            client,
            koushi_state::SessionInfo {
                homeserver: "https://example.invalid".into(),
                user_id: user.clone(),
                device_id: "SYNTHETIC".into(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
        )));
        let (action_tx, mut actions) = mpsc::channel(1_024);
        manager.action_tx = action_tx;
        let drain = executor::spawn(async move { while actions.recv().await.is_some() {} });
        let (event_tx, events) = broadcast::channel(4_096);
        manager.event_tx = event_tx;
        let (control, control_rx) = mpsc::channel(8);
        manager.control_rx = Some(control_rx);
        let (navigation, navigation_rx) = NavigationProjectionIngress::channel();
        manager.navigation_projection_rx = Some(navigation_rx);
        let commands = manager.msg_tx.clone();
        Self {
            commands,
            control,
            navigation,
            events,
            account: AccountKey(user),
            sequence: 0,
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            requests_seen: 0,
            actor: executor::spawn(manager.run()),
            drain,
        }
    }

    pub(super) fn next_sequence(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    pub(super) fn room_key(&self, room: &RoomId) -> TimelineKey {
        TimelineKey::room(self.account.clone(), room.to_string())
    }

    pub(super) async fn command(&self, command: TimelineCommand) {
        self.commands
            .send(TimelineMessage::Command(command))
            .await
            .expect("manager accepts commands");
    }

    pub(super) async fn wait_for<T>(
        &mut self,
        mut pick: impl FnMut(TimelineEvent) -> Option<T>,
    ) -> T {
        tokio::time::timeout(STEP_TIMEOUT, async {
            loop {
                match self.events.recv().await {
                    Ok(CoreEvent::Timeline(event)) => {
                        if let Some(found) = pick(event) {
                            return found;
                        }
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(error) => panic!("timeline events ended: {error}"),
                }
            }
        })
        .await
        .expect("the timeline event arrives")
    }

    pub(super) async fn wait_for_failure(&mut self, request_id: koushi_protocol::RequestId) {
        tokio::time::timeout(STEP_TIMEOUT, async {
            loop {
                match self.events.recv().await {
                    Ok(CoreEvent::OperationFailed { request_id: id, .. }) if id == request_id => {
                        return;
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(error) => panic!("timeline events ended: {error}"),
                }
            }
        })
        .await
        .expect("the command fails");
    }

    pub(super) async fn initial_items(&mut self, expected: &TimelineKey) {
        self.wait_for(|event| match event {
            TimelineEvent::InitialItems { key, .. } if &key == expected => Some(()),
            _ => None,
        })
        .await;
    }

    pub(super) async fn select(&mut self, room: &RoomId) {
        let key = self.room_key(room);
        let generation = self.next_sequence();
        self.navigation.admit(
            NavigationProjectionIntent {
                generation,
                key: key.clone(),
                cause_request_id: fake_rid(generation),
                replay_existing: true,
                cleanup: Default::default(),
            },
            None,
        );
        self.initial_items(&key).await;
    }

    pub(super) async fn page_back(&mut self, room: &RoomId) -> PaginationState {
        let key = self.room_key(room);
        let request_id = fake_rid(self.next_sequence());
        self.command(TimelineCommand::Paginate {
            request_id,
            key,
            direction: PaginationDirection::Backward,
            event_count: 50,
        })
        .await;
        self.wait_for(|event| match event {
            TimelineEvent::PaginationStateChanged {
                request_id: Some(id),
                state,
                ..
            } if id == request_id && state != PaginationState::Paginating => Some(state),
            _ => None,
        })
        .await
    }

    pub(super) async fn return_to_live(&mut self, room: &RoomId) {
        let request_id = fake_rid(self.next_sequence());
        let key = self.room_key(room);
        self.command(TimelineCommand::ReturnToLive { request_id, key })
            .await;
    }

    pub(super) async fn residency(&self) -> TimelineResidencyDiagnostics {
        let (response, answer) = oneshot::channel();
        self.control
            .send(TimelineManagerControl::ResidencyDiagnostics { response })
            .await
            .expect("manager accepts the query");
        answer
            .await
            .expect("manager replies")
            .expect("live manager")
            .resolve()
            .await
    }

    /// Events of the one resident room in the SDK event cache.
    pub(super) async fn cached_events(&self) -> u64 {
        let [room] = self.residency().await.room_payloads[..] else {
            panic!("one resident room");
        };
        room.cached_chunks.expect("readable cache").payload.events
    }

    /// The room is quiet once ten samples 50 ms apart agree.
    pub(super) async fn settle(&self) -> TimelineResidencyDiagnostics {
        tokio::time::timeout(STEP_TIMEOUT, async {
            let mut last = self.residency().await;
            let mut equal = 0;
            while equal < 10 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let sample = self.residency().await;
                equal = if sample == last { equal + 1 } else { 0 };
                last = sample;
            }
            last
        })
        .await
        .expect("the payload settles")
    }

    pub(super) async fn shut_down(self) {
        let (acknowledged, finished) = oneshot::channel();
        self.control
            .send(TimelineManagerControl::Shutdown { acknowledged })
            .await
            .expect("manager accepts shutdown");
        finished.await.expect("manager shuts down");
        self.actor.await.expect("manager joins");
        self.drain.await.expect("actions end");
    }
}

/// The three layers count the same events, stored history that was not loaded
/// is not counted, and a store shared between processes is not touched.
#[tokio::test]
async fn payload_counters_report_each_layer_and_only_loaded_history() {
    for (config, cache_is_readable) in [
        (CrossProcessLockConfig::SingleProcess, true),
        (CrossProcessLockConfig::multi_process("synthetic"), false),
    ] {
        let store = tempfile::tempdir().expect("store");
        let server = MatrixMockServer::new().await;
        let client = client_at(&server, store.path(), None, config).await;
        let chunk_bytes = seed(&client, main_room(), 2 * EVENTS_PER_CHUNK, GapVariant::None).await;
        server.sync_joined_room(&client, main_room()).await;
        let mut reader = Reader::new(client);
        // select waits for InitialItems; the manager answers the probe after installing the actor.
        reader.select(main_room()).await;
        let [room] = reader.residency().await.room_payloads[..] else {
            panic!("one resident room");
        };

        let timeline = room.sdk_timeline.expect("live SDK timeline");
        assert!(timeline.events > 0 && timeline.json_bytes > 0);
        assert_eq!(room.core_projection.events, timeline.events);
        assert!(room.core_projection.struct_bytes > 0 && room.core_projection.text_bytes > 0);
        assert_eq!(room.cached_chunks.is_some(), cache_is_readable);
        if let Some(cached) = room.cached_chunks {
            assert_eq!((cached.chunks, cached.payload.events), (1, 128));
            assert_eq!(cached.payload.json_bytes, chunk_bytes[1]);

            // Each request waits for its terminal pagination event. The first pages
            // may only widen the display window over loaded rows.
            for _ in 0..EVENTS_PER_CHUNK.div_ceil(50) + 1 {
                let state = reader.page_back(main_room()).await;
                assert!(matches!(
                    state,
                    PaginationState::Idle | PaginationState::EndReached
                ));
                if state == PaginationState::EndReached || reader.cached_events().await > 128 {
                    break;
                }
            }
            let [room] = reader.residency().await.room_payloads[..] else {
                panic!("one resident room");
            };
            let cached = room.cached_chunks.expect("readable cache");
            assert_eq!((cached.chunks, cached.payload.events), (2, 256));
            assert_eq!(cached.payload.json_bytes, chunk_bytes.iter().sum::<u64>());
        }
        reader.shut_down().await;
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod baseline {
    use super::*;
    use crate::timeline::{RoomPayloadDiagnostics, batch_delta::take_copied_rows};
    use koushi_protocol::{command::InitialBackfillPolicy, ids::TimelineKind};
    use matrix_sdk::{
        ruma::{
            OwnedUserId,
            events::receipt::{ReceiptThread, ReceiptType},
        },
        test_utils::mocks::{RoomContextResponseTemplate, RoomMessagesResponseTemplate},
    };
    use matrix_sdk_test::JoinedRoomBuilder;

    const PASSPHRASE: Option<&str> = Some("synthetic-store-secret");
    const SMALL_UPDATES: usize = 100;
    const SCROLL_BACK_EVENTS: u64 = 5_000;

    fn other_room() -> &'static RoomId {
        room_id!("!payload-other:example.invalid")
    }

    fn is_plain_text(index: usize) -> bool {
        !matches!(index % 10, 2 | 3 | 6 | 7)
    }

    fn setting(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set"))
    }

    fn room_shape() -> (usize, GapVariant) {
        let gap = match setting("KOUSHI_PAYLOAD_GAP").as_str() {
            "none" => GapVariant::None,
            "visible" => GapVariant::Visible,
            "deep" => GapVariant::Deep,
            other => panic!("unknown gap variant {other}"),
        };
        let events = setting("KOUSHI_PAYLOAD_EVENTS")
            .parse()
            .expect("event count");
        (events, gap)
    }

    /// glibc's live heap: bytes in use in every arena plus mapped blocks.
    fn live_heap_bytes() -> u64 {
        #[repr(C)]
        struct MallInfo2 {
            arena: usize,
            ordblks: usize,
            smblks: usize,
            hblks: usize,
            hblkhd: usize,
            usmblks: usize,
            fsmblks: usize,
            uordblks: usize,
            fordblks: usize,
            keepcost: usize,
        }
        unsafe extern "C" {
            fn mallinfo2() -> MallInfo2;
        }
        // SAFETY: `mallinfo2` takes no arguments, returns the declared struct
        // by value and reads allocator statistics only.
        let info = unsafe { mallinfo2() };
        (info.uordblks + info.hblkhd) as u64
    }

    fn status_bytes(field: &str) -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .expect("process status")
            .lines()
            .find_map(|line| {
                line.strip_prefix(field)?
                    .strip_suffix("kB")?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .expect("status field")
            * 1_024
    }

    async fn report(
        step: &str,
        reader: &mut Reader,
        server: &MatrixMockServer,
        extra: serde_json::Value,
    ) -> RoomPayloadDiagnostics {
        // Peak since the previous step, then restart the high-water mark.
        let [room] = reader.settle().await.room_payloads[..] else {
            panic!("{step}: expected exactly one resident room payload");
        };
        let cached = room
            .cached_chunks
            .unwrap_or_else(|| panic!("{step}: SDK cache sample unavailable"));
        let timeline = room
            .sdk_timeline
            .unwrap_or_else(|| panic!("{step}: SDK timeline sample unavailable"));
        // A renderer reads the event bus; unread events would count as heap.
        while !matches!(
            reader.events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed)
        ) {}
        let requests = history_requests(server).await;
        let new_requests = &requests[reader.requests_seen..];
        reader.requests_seen = requests.len();
        let peak = status_bytes("VmHWM:");
        std::fs::write("/proc/self/clear_refs", "5").expect("reset peak RSS");
        println!(
            "PAYLOAD {}",
            serde_json::json!({
                "step": step,
                "chunks": cached.chunks,
                "cache_events": cached.payload.events,
                "cache_json": cached.payload.json_bytes,
                "timeline_events": timeline.events,
                "timeline_json": timeline.json_bytes,
                "core_events": room.core_projection.events,
                "core_struct": room.core_projection.struct_bytes,
                "core_text": room.core_projection.text_bytes,
                "heap": live_heap_bytes(),
                "rss": status_bytes("VmRSS:"),
                "peak_rss": peak,
                "history_requests": new_requests.len(),
                "history_request_urls": new_requests,
                "extra": extra,
            })
        );
        room
    }

    /// Path and query of every history request so far. All ids are synthetic.
    async fn history_requests(server: &MatrixMockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .expect("recorded requests")
            .iter()
            .map(|request| {
                let url = &request.url;
                format!("{}?{}", url.path(), url.query().unwrap_or_default())
            })
            .filter(|request| request.contains("/messages?") || request.contains("/context/"))
            .collect()
    }

    #[tokio::test]
    #[ignore = "#2701 baseline: run through scripts/measure-timeline-payload.mjs"]
    async fn seed_store() {
        let (events, gap) = room_shape();
        let server = MatrixMockServer::new().await;
        let client = client_at(
            &server,
            Path::new(&setting("KOUSHI_PAYLOAD_STORE")),
            PASSPHRASE,
            CrossProcessLockConfig::SingleProcess,
        )
        .await;
        drop(seed(&client, main_room(), events, gap).await);
    }

    // One thread, so the copied-row counter sees every actor.
    #[tokio::test(flavor = "current_thread")]
    #[ignore = "#2701 baseline: run through scripts/measure-timeline-payload.mjs"]
    async fn measure() {
        let (stored, gap) = room_shape();
        let store = setting("KOUSHI_PAYLOAD_STORE");
        let server = MatrixMockServer::new().await;
        let client = client_at(
            &server,
            Path::new(&store),
            PASSPHRASE,
            CrossProcessLockConfig::SingleProcess,
        )
        .await;
        let alice = user_id!("@alice:example.invalid");
        let factory = EventFactory::new().room(main_room()).sender(alice);
        if let Some(above) = gap.chunks_above() {
            // One missing event, then the newest stored one below the gap, so
            // that a single page closes the gap.
            let below = (stored.div_ceil(EVENTS_PER_CHUNK) - above) * EVENTS_PER_CHUNK - 1;
            server
                .mock_room_messages()
                .match_from(GAP_TOKEN)
                .ok(RoomMessagesResponseTemplate::default().events(vec![
                    factory
                        .text_msg("missing")
                        .event_id(OwnedEventId::try_from("$missing:example.invalid").unwrap())
                        .into_raw_timeline(),
                    stored_event(&factory, below).into_raw().cast_unchecked(),
                ]))
                .mount()
                .await;
        }
        let target = (stored / 20..)
            .find(|index| is_plain_text(*index))
            .expect("old message");
        server
            .mock_room_event_context()
            .ok(RoomContextResponseTemplate::new(
                factory
                    .text_msg("old target")
                    .event_id(stored_id(target))
                    .into_event(),
            ))
            .mount()
            .await;

        // The rooms are known; the reader's room carries 200 read receipts.
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(other_room()).add_timeline_event(
                    EventFactory::new()
                        .room(other_room())
                        .sender(alice)
                        .text_msg("other room")
                        .into_raw_sync(),
                ),
            )
            .await;
        let receipt_targets = (stored - 100..stored)
            .filter(|index| is_plain_text(*index))
            .collect::<Vec<_>>();
        let mut receipts = factory.read_receipts();
        for reader in 0..200 {
            let user = OwnedUserId::try_from(format!("@reader-{reader}:example.invalid")).unwrap();
            receipts = receipts.add(
                stored_id(receipt_targets[reader % receipt_targets.len()]),
                &user,
                ReceiptType::Read,
                ReceiptThread::Unthreaded,
            );
        }
        server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(main_room()).add_receipt(receipts.into_event()),
            )
            .await;

        let mut reader = Reader::new(client.clone());
        reader.select(main_room()).await;
        report("open", &mut reader, &server, serde_json::json!({})).await;

        // Left alone.
        tokio::time::sleep(Duration::from_secs(3)).await;
        report("idle", &mut reader, &server, serde_json::json!({})).await;

        take_copied_rows();
        for index in 0..SMALL_UPDATES {
            let id = OwnedEventId::try_from(format!("$live-{index}:example.invalid")).unwrap();
            let event = match index % 4 {
                0 => factory
                    .reaction(
                        stored_id(receipt_targets[index % receipt_targets.len()]),
                        format!("r{index}"),
                    )
                    .event_id(&id)
                    .into_raw_sync(),
                1 => factory
                    .text_msg("* edited")
                    .edit(
                        stored_id(receipt_targets[index % receipt_targets.len()]),
                        RoomMessageEventContentWithoutRelation::text_plain(format!(
                            "edited {index}"
                        )),
                    )
                    .event_id(&id)
                    .into_raw_sync(),
                _ => factory
                    .text_msg(format!("live {index}"))
                    .event_id(&id)
                    .into_raw_sync(),
            };
            server
                .sync_room(
                    &client,
                    JoinedRoomBuilder::new(main_room()).add_timeline_event(event),
                )
                .await;
        }
        let updated = reader.settle().await;
        let copied_rows = take_copied_rows();
        drop(updated);
        report(
            "updates",
            &mut reader,
            &server,
            serde_json::json!({ "copied_rows": copied_rows }),
        )
        .await;

        // Scroll back until 5,000 more events are loaded or history ends. Only
        // the pages that loaded events are timed: the others move the display
        // window over rows already in memory.
        let start = reader.cached_events().await;
        let mut loaded = start;
        let mut pages = 0;
        let mut page_ms = Vec::new();
        loop {
            let started = std::time::Instant::now();
            let state = reader.page_back(main_room()).await;
            let elapsed = started.elapsed();
            assert!(
                matches!(state, PaginationState::Idle | PaginationState::EndReached),
                "scrollback failed: {state:?}"
            );
            pages += 1;
            let now = reader.cached_events().await;
            if now > loaded {
                page_ms.push(elapsed.as_secs_f64() * 1_000.0);
                loaded = now;
            }
            if state == PaginationState::EndReached || loaded >= start + SCROLL_BACK_EVENTS {
                break;
            }
        }
        page_ms.sort_by(f64::total_cmp);
        let p95 = page_ms[(page_ms.len() * 95).div_ceil(100) - 1];
        let scrolled = report(
            "scrolled",
            &mut reader,
            &server,
            serde_json::json!({
                "pages": pages,
                "loading_pages": page_ms.len(),
                "load_p95_ms": p95,
            }),
        )
        .await;

        reader.return_to_live(main_room()).await;
        let requests = reader.requests_seen;
        let live_edge = report("live_edge", &mut reader, &server, serde_json::json!({})).await;
        // #2713: a gap among the rows to keep can forbid the trim.
        if gap == GapVariant::None {
            let events = |room: RoomPayloadDiagnostics| {
                room.cached_chunks.expect("readable cache").payload.events
            };
            let before = events(scrolled);
            let after = events(live_edge);
            if before > 1_536 {
                // Whole chunks are unloaded.
                let limit = 1_024..1_024 + EVENTS_PER_CHUNK as u64;
                assert!(limit.contains(&after), "{after} events at the live edge");
            } else {
                assert_eq!(after, before);
            }
            assert_eq!(reader.requests_seen, requests, "a trim makes no request");
        }

        let focused = TimelineKey {
            account_key: reader.account.clone(),
            kind: TimelineKind::Focused {
                room_id: main_room().to_string(),
                event_id: stored_id(target).to_string(),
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
        reader.initial_items(&focused).await;
        report("jumped", &mut reader, &server, serde_json::json!({})).await;
        if gap == GapVariant::None {
            assert_eq!(reader.requests_seen, requests, "a jump reads the store");
        }
        let request_id = fake_rid(reader.next_sequence());
        reader
            .command(TimelineCommand::Unsubscribe {
                request_id,
                key: focused,
            })
            .await;

        reader.select(other_room()).await;
        tokio::time::timeout(STEP_TIMEOUT, async {
            while reader.residency().await.resident_room_actors > 1 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the previous room's actor retires");
        let cache = client
            .event_cache()
            .expect("event cache")
            .memory_diagnostics()
            .await;
        report(
            "switched",
            &mut reader,
            &server,
            serde_json::json!({ "cache_events_all_rooms": cache.events }),
        )
        .await;

        // Reopen from the store alone: a second client, and no endpoint answers.
        reader.shut_down().await;
        drop(client);
        server.server().reset().await;
        let client = client_at(
            &server,
            Path::new(&store),
            PASSPHRASE,
            CrossProcessLockConfig::SingleProcess,
        )
        .await;
        assert!(
            client.get_room(main_room()).is_some(),
            "the room is restored offline"
        );
        let mut reader = Reader::new(client);
        reader.select(main_room()).await;
        let room = report("offline", &mut reader, &server, serde_json::json!({})).await;
        assert!(
            room.core_projection.events > 0,
            "stored history is readable offline"
        );
        reader.shut_down().await;
    }
}
