//! Repeatable synthetic measurement harness for #2688 (history batching and
//! mixed history/live workloads).
//!
//! This module is ignored by default. Run one case per process so peak RSS and
//! process CPU belong to that case alone:
//!
//! ```text
//! KOUSHI_BENCH_CASE=history_1room_100k cargo test --release -p koushi-core \
//!   --lib search_crawler::tests::measurement_2688::benchmark_2688_measurement \
//!   -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Live-search deadlines are scaled 180x (5 s ordinary window instead of 15 min;
//! 167 ms between messages instead of 30 s) so a repeatable run fits a worker
//! turn. The ratio between message spacing and the window is preserved, so the
//! batching decision and the number of commits match the production cadence.

use super::*;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
use matrix_sdk::ruma::{OwnedRoomId, events::AnySyncTimelineEvent, serde::Raw};

const LIVE_WINDOW: Duration = Duration::from_secs(5);
const LIVE_LOW_PRIORITY_WINDOW: Duration = Duration::from_secs(20);
const LIVE_SPACING: Duration = Duration::from_millis(167);

#[cfg(target_os = "linux")]
fn process_cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let Some(after_comm) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
        return 0.0;
    };
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    let utime: u64 = fields.get(11).and_then(|s| s.parse().ok()).unwrap_or(0);
    let stime: u64 = fields.get(12).and_then(|s| s.parse().ok()).unwrap_or(0);
    (utime + stime) as f64 / 100.0
}

#[cfg(not(target_os = "linux"))]
fn process_cpu_seconds() -> f64 {
    0.0
}

#[cfg(target_os = "linux")]
fn process_peak_rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| {
            let rest = line.strip_prefix("VmHWM:")?;
            rest.split_whitespace().next()?.parse::<u64>().ok()
        })
        .unwrap_or(0)
}

#[cfg(not(target_os = "linux"))]
fn process_peak_rss_kib() -> u64 {
    0
}

#[cfg(target_os = "linux")]
fn process_wchar_bytes() -> u64 {
    std::fs::read_to_string("/proc/self/io")
        .unwrap_or_default()
        .lines()
        .find_map(|line| {
            let rest = line.strip_prefix("wchar:")?;
            rest.trim().parse::<u64>().ok()
        })
        .unwrap_or(0)
}

#[cfg(not(target_os = "linux"))]
fn process_wchar_bytes() -> u64 {
    0
}

fn p95_ms(samples: &mut [f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let idx = ((samples.len() as f64 * 0.95).ceil() as usize).saturating_sub(1);
    samples[idx.min(samples.len() - 1)]
}

fn dir_size_bytes(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| {
            let entry_path = entry.path();
            if entry_path.is_dir() {
                dir_size_bytes(&entry_path)
            } else {
                entry.metadata().map_or(0, |meta| meta.len())
            }
        })
        .sum()
}

#[derive(Clone, Debug, Default)]
struct SegmentState {
    bytes: u64,
    docs: u64,
}

#[derive(Default)]
struct RoomTracker {
    files: BTreeMap<String, u64>,
    segments: BTreeMap<String, SegmentState>,
}

#[derive(Default)]
struct Metrics {
    commits: u64,
    merges: u64,
    docs_rewritten: u64,
    bytes_rewritten: u64,
    bytes_written: u64,
    max_segments_per_room: u64,
}

fn scan_room(index_dir: &Path, room_id: &str) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
    let room_dir = index_dir.join(room_id);
    let mut files = BTreeMap::new();
    let mut segment_ids = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(&room_dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        files.insert(name.to_owned(), meta.len());
        if name.ends_with(".term")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            segment_ids.insert(stem.to_owned());
        }
    }
    let mut segments = BTreeMap::new();
    for id in &segment_ids {
        let mut bytes = 0u64;
        for (name, size) in &files {
            if Path::new(name).file_stem().and_then(|s| s.to_str()) == Some(id.as_str()) {
                bytes = bytes.saturating_add(*size);
            }
        }
        segments.insert(id.clone(), bytes);
    }
    (files, segments)
}

impl RoomTracker {
    /// Observe the room's index after a step that added `docs_added` operations.
    /// Returns the step's persistent index bytes written.
    fn observe(
        &mut self,
        index_dir: &Path,
        room_id: &str,
        docs_added: u64,
        metrics: &mut Metrics,
    ) -> u64 {
        let (files, seg_bytes) = scan_room(index_dir, room_id);
        let mut step_written = 0u64;
        for (name, size) in &files {
            match self.files.get(name) {
                None => step_written = step_written.saturating_add(*size),
                Some(old) if old != size => {
                    step_written = step_written.saturating_add(old.abs_diff(*size));
                }
                Some(_) => {}
            }
        }

        let added: Vec<&String> = seg_bytes
            .keys()
            .filter(|id| !self.segments.contains_key(*id))
            .collect();
        let removed: Vec<&String> = self
            .segments
            .keys()
            .filter(|id| !seg_bytes.contains_key(*id))
            .collect();
        if !removed.is_empty() {
            metrics.merges += 1;
            metrics.commits += 1;
            for id in &removed {
                if let Some(old) = self.segments.get(*id) {
                    metrics.bytes_rewritten = metrics.bytes_rewritten.saturating_add(old.bytes);
                    metrics.docs_rewritten = metrics.docs_rewritten.saturating_add(old.docs);
                }
            }
        } else {
            metrics.commits += added.len() as u64;
        }
        metrics.bytes_written = metrics.bytes_written.saturating_add(step_written);
        metrics.max_segments_per_room = metrics
            .max_segments_per_room
            .max(seg_bytes.len() as u64);

        let surviving_docs: u64 = seg_bytes
            .keys()
            .filter_map(|id| self.segments.get(id).map(|state| state.docs))
            .sum();
        let before_docs: u64 = self.segments.values().map(|state| state.docs).sum();
        let new_docs_total = before_docs
            .saturating_add(docs_added)
            .saturating_sub(surviving_docs);
        let added_count = added.len() as u64;
        let mut next_segments = BTreeMap::new();
        for (id, bytes) in &seg_bytes {
            let docs = if let Some(old) = self.segments.get(id) {
                old.docs
            } else if added_count > 0 {
                new_docs_total / added_count
            } else {
                0
            };
            next_segments.insert(id.clone(), SegmentState { bytes: *bytes, docs });
        }
        self.segments = next_segments;
        self.files = files;
        step_written
    }
}

async fn seed_history_room(
    client: &matrix_sdk::Client,
    room_id: &OwnedRoomId,
    room_index: usize,
    events_per_room: usize,
) {
    let cache_store = client.event_cache_store().lock().await.unwrap();
    let guard = cache_store.as_clean().unwrap();
    let mut prev_chunk: Option<ChunkIdentifier> = None;
    let mut chunk_seq = 0u64;
    let mut idx = 0usize;
    // One store transaction per 1,000 events (10 chunks of 100 events).
    while idx < events_per_room {
        let outer_end = (idx + 1_000).min(events_per_room);
        let mut updates = Vec::new();
        if idx == 0 {
            updates.push(Update::Clear);
        }
        while idx < outer_end {
            let end = (idx + 100).min(outer_end);
            let mut items = Vec::with_capacity(end - idx);
            for n in idx..end {
                let event_id = format!("$b{room_index}e{n}:example.invalid");
                let raw_json = if n > 10 && n % 33 == 0 {
                    let target = format!("$b{room_index}e{}:example.invalid", n - 3);
                    serde_json::json!({
                        "type": "m.room.redaction",
                        "event_id": event_id,
                        "sender": "@bench:example.invalid",
                        "origin_server_ts": (n + 1) as u64 * 1000,
                        "redacts": target,
                        "content": {}
                    })
                } else if n > 10 && n % 33 == 1 {
                    let target = format!("$b{room_index}e{}:example.invalid", n - 2);
                    serde_json::json!({
                        "type": "m.room.message",
                        "event_id": event_id,
                        "sender": "@bench:example.invalid",
                        "origin_server_ts": (n + 1) as u64 * 1000,
                        "content": {
                            "msgtype": "m.text",
                            "body": format!("* edited synthetic benchword room{room_index} msg{n} needle{:04}", n % 1000),
                            "m.new_content": {
                                "msgtype": "m.text",
                                "body": format!("edited synthetic benchword room{room_index} msg{n} needle{:04}", n % 1000)
                            },
                            "m.relates_to": {
                                "rel_type": "m.replace",
                                "event_id": target
                            }
                        }
                    })
                } else {
                    serde_json::json!({
                        "type": "m.room.message",
                        "event_id": event_id,
                        "sender": "@bench:example.invalid",
                        "origin_server_ts": (n + 1) as u64 * 1000,
                        "content": {
                            "msgtype": "m.text",
                            "body": format!("synthetic history benchword room{room_index} msg{n} needle{:04}", n % 1000)
                        }
                    })
                };
                let raw: Raw<AnySyncTimelineEvent> = serde_json::from_value(raw_json).unwrap();
                items.push(TimelineEvent::from_plaintext(raw));
            }
            let chunk_id = ChunkIdentifier::new(chunk_seq);
            updates.push(Update::NewItemsChunk {
                previous: prev_chunk,
                new: chunk_id,
                next: None,
            });
            updates.push(Update::PushItems {
                at: Position::new(chunk_id, 0),
                items,
            });
            prev_chunk = Some(chunk_id);
            chunk_seq += 1;
            idx = end;
        }
        guard
            .handle_linked_chunk_updates(LinkedChunkId::Room(room_id), updates)
            .await
            .unwrap();
    }
}

async fn build_client_async(
    server: &MatrixMockServer,
    index_dir: &Path,
    sdk_dir: &Path,
    cache_dir: &Path,
) -> matrix_sdk::Client {
    let store = matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.to_owned(),
        "synthetic-measure-key".into(),
        2,
        4,
    )
    .unwrap();
    server
        .client_builder()
        .on_builder(|builder| {
            builder
                .sqlite_store_with_cache_path(sdk_dir, cache_dir, Some("synthetic-sdk-key"))
                .search_index_store(store)
                .with_live_search_batching(Some(matrix_sdk::event_cache::LiveSearchBatching {
                    normal: LIVE_WINDOW,
                    low_priority: LIVE_LOW_PRIORITY_WINDOW,
                }))
        })
        .build()
        .await
}

async fn create_joined_rooms(
    server: &MatrixMockServer,
    client: &matrix_sdk::Client,
    room_ids: &[OwnedRoomId],
) {
    server
        .mock_sync()
        .ok_and_run(client, |builder| {
            for room_id in room_ids {
                builder.add_joined_room(JoinedRoomBuilder::new(room_id));
            }
        })
        .await;
}

fn live_room_id(index: usize) -> OwnedRoomId {
    OwnedRoomId::try_from(format!("!benchlive{index:03}:example.invalid")).unwrap()
}

fn live_factory(room_id: &matrix_sdk::ruma::RoomId) -> EventFactory {
    EventFactory::new()
        .room(room_id)
        .sender(user_id!("@live:example.invalid"))
}

async fn deliver_live_events(
    server: &MatrixMockServer,
    client: &matrix_sdk::Client,
    room_id: &OwnedRoomId,
    first_seq: usize,
    count: usize,
) -> Vec<(String, String)> {
    let mut delivered = Vec::with_capacity(count);
    for offset in 0..count {
        let seq = first_seq + offset;
        let event_id = format!("$live{seq:05}:example.invalid");
        let needle = format!("uniq{seq:05}");
        let factory = live_factory(room_id);
        let joined = JoinedRoomBuilder::new(room_id).add_timeline_event(
            factory
                .text_msg(format!("livebenchneedle msg{seq:05} {needle}"))
                .event_id(event_id.parse::<matrix_sdk::ruma::OwnedEventId>().unwrap()),
        );
        server
            .mock_sync()
            .ok_and_run(client, move |builder| {
                builder.add_joined_room(joined);
            })
            .await;
        delivered.push((event_id, needle));
    }
    delivered
}

async fn deliver_live_round(
    server: &MatrixMockServer,
    client: &matrix_sdk::Client,
    room_ids: &[OwnedRoomId],
    seq: usize,
) -> Vec<(String, String, String)> {
    let mut delivered = Vec::new();
    let mut joined = Vec::new();
    for (index, room_id) in room_ids.iter().enumerate() {
        let event_id = format!("$burst{index:02}{seq:04}:example.invalid");
        let needle = format!("burst{index:02}x{seq:04}");
        let factory = live_factory(room_id);
        joined.push(
            JoinedRoomBuilder::new(room_id).add_timeline_event(
                factory
                    .text_msg(format!("livebenchneedle burst{seq:04} {needle}"))
                    .event_id(event_id.parse::<matrix_sdk::ruma::OwnedEventId>().unwrap()),
            ),
        );
        delivered.push((room_id.to_string(), event_id, needle));
    }
    server
        .mock_sync()
        .ok_and_run(client, move |builder| {
            for room in joined {
                builder.add_joined_room(room);
            }
        })
        .await;
    delivered
}

async fn wait_for_event_searchable(
    session: &Arc<MatrixClientSession>,
    room_id: &str,
    needle: &str,
    event_id: &str,
    timeout: Duration,
) {
    let started = Instant::now();
    tokio::time::timeout(timeout, async {
        loop {
            let hits = koushi_sdk::search_message_candidates_scoped(
                session,
                needle,
                koushi_sdk::MatrixSearchScope::CurrentRoom {
                    room_id: room_id.to_owned(),
                },
                5,
            )
            .await
            .unwrap();
            if hits.iter().any(|hit| hit.event_id == event_id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("event {event_id} ({needle}) was not searchable"));
    let _ = started;
}

async fn pending_rooms(client: &matrix_sdk::Client) -> usize {
    let (matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Clean(store)
    | matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Dirty(store)) =
        client.event_cache_store().lock().await.unwrap();
    store.deferred_search_rooms().await.unwrap().len()
}

async fn wait_for_live_drain(client: &matrix_sdk::Client, timeout: Duration) {
    tokio::time::timeout(timeout, async {
        while pending_rooms(client).await != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("deferred live search batches did not drain");
}

async fn wait_for_room_hits(
    session: &Arc<MatrixClientSession>,
    room_id: &str,
    query: &str,
    expected: usize,
    timeout: Duration,
) {
    tokio::time::timeout(timeout, async {
        loop {
            let hits = koushi_sdk::search_message_candidates_scoped(
                session,
                query,
                koushi_sdk::MatrixSearchScope::CurrentRoom {
                    room_id: room_id.to_owned(),
                },
                1_000,
            )
            .await
            .unwrap();
            if hits.len() >= expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("room {room_id} did not reach {expected} hits for {query}"));
}

async fn timed_room_search(
    session: &Arc<MatrixClientSession>,
    room_id: &str,
    query: &str,
) -> f64 {
    let started = Instant::now();
    let _ = koushi_sdk::search_message_candidates_scoped(
        session,
        query,
        koushi_sdk::MatrixSearchScope::CurrentRoom {
            room_id: room_id.to_owned(),
        },
        20,
    )
    .await
    .unwrap();
    started.elapsed().as_secs_f64() * 1000.0
}

async fn timed_global_search(session: &Arc<MatrixClientSession>, query: &str) -> f64 {
    let started = Instant::now();
    let _ = koushi_sdk::search_message_candidates(session, query, 20)
        .await
        .unwrap();
    started.elapsed().as_secs_f64() * 1000.0
}

struct CaseReport {
    case: &'static str,
    events: usize,
    metrics: Metrics,
    cpu_s: f64,
    wall_s: f64,
    first_searchable_ms: Option<f64>,
    live_searchable_ms: Option<f64>,
    room_p95_ms: f64,
    global_p95_ms: f64,
    first_pending_room_ms: Option<f64>,
    first_pending_global_ms: Option<f64>,
    peak_rss_kib: u64,
    decrypted_bytes: u64,
    proc_wchar_bytes: u64,
    index_disk_bytes: u64,
    final_segments: u64,
}

impl CaseReport {
    fn print(&self) {
        println!(
            "BENCH2688 case={} events={} commits={} merges={} docs_rewritten={} \
             bytes_rewritten={} bytes_written={} proc_wchar_bytes={} cpu_s={:.3} wall_s={:.3} \
             first_searchable_ms={:.1} live_searchable_ms={:.1} room_p95_ms={:.2} \
             global_p95_ms={:.2} first_pending_room_ms={:.2} first_pending_global_ms={:.2} \
             peak_rss_kib={} decrypted_bytes={} index_disk_bytes={} final_segments={} \
             max_segments_per_room={}",
            self.case,
            self.events,
            self.metrics.commits,
            self.metrics.merges,
            self.metrics.docs_rewritten,
            self.metrics.bytes_rewritten,
            self.metrics.bytes_written,
            self.proc_wchar_bytes,
            self.cpu_s,
            self.wall_s,
            self.first_searchable_ms.unwrap_or(0.0),
            self.live_searchable_ms.unwrap_or(0.0),
            self.room_p95_ms,
            self.global_p95_ms,
            self.first_pending_room_ms.unwrap_or(0.0),
            self.first_pending_global_ms.unwrap_or(0.0),
            self.peak_rss_kib,
            self.decrypted_bytes,
            self.index_disk_bytes,
            self.final_segments,
            self.metrics.max_segments_per_room,
        );
    }
}

async fn run_history_case(
    case: &'static str,
    rooms_count: usize,
    events_per_room: usize,
) -> CaseReport {
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = build_client_async(&server, index_dir.path(), sdk_dir.path(), cache_dir.path())
        .await;

    let room_ids: Vec<OwnedRoomId> = (0..rooms_count)
        .map(|r| OwnedRoomId::try_from(format!("!benchhist{r:03}:example.invalid")).unwrap())
        .collect();
    create_joined_rooms(&server, &client, &room_ids).await;
    for (index, room_id) in room_ids.iter().enumerate() {
        seed_history_room(&client, room_id, index, events_per_room).await;
    }
    let session = indexed_session_for(&client, &server, index_dir.path());

    let diag_before = client.search_index().diagnostics().await;
    let cpu_before = process_cpu_seconds();
    let wchar_before = process_wchar_bytes();
    let wall_before = Instant::now();

    let mut metrics = Metrics::default();
    let mut trackers: BTreeMap<String, RoomTracker> = room_ids
        .iter()
        .map(|room_id| (room_id.to_string(), RoomTracker::default()))
        .collect();
    let mut room_samples = Vec::new();
    let mut global_samples = Vec::new();
    let mut first_searchable_ms = None;
    let mut first_pending_room_ms = None;
    let mut first_pending_global_ms = None;
    let total_events = rooms_count.saturating_mul(events_per_room);
    let sample_stride = (total_events / 20).max(1);
    let mut next_sample = 0usize;
    let mut processed_total = 0usize;

    for room_id in &room_ids {
        let mut checkpoint = HistoryCrawlCheckpoint::new(
            room_id.to_string(),
            SearchCrawlerSettings::default(),
            1,
            true,
        );
        loop {
            let processed_before = checkpoint.processed;
            let HistoryCrawlPageResult::Success {
                checkpoint: next,
                messages,
                completed,
                ..
            } = run_history_crawl_page(
                session.clone(),
                AccountWorkScheduler::default(),
                checkpoint,
            )
            .await
            else {
                panic!("history crawl failed for {room_id}");
            };
            let docs_added = messages.len() as u64;
            let tracker = trackers.get_mut(room_id.as_str()).unwrap();
            tracker.observe(
                index_dir.path(),
                room_id.as_str(),
                docs_added,
                &mut metrics,
            );
            processed_total = processed_total
                .saturating_add(next.processed.saturating_sub(processed_before) as usize);

            if processed_total >= next_sample {
                let needle = format!("needle{:04}", (processed_total / sample_stride * 17) % 1000);
                let room_ms = timed_room_search(&session, room_id.as_str(), &needle).await;
                room_samples.push(room_ms);
                if first_searchable_ms.is_none() {
                    first_searchable_ms = Some(wall_before.elapsed().as_secs_f64() * 1000.0);
                    let global_ms = timed_global_search(&session, &needle).await;
                    global_samples.push(global_ms);
                    first_pending_room_ms = Some(room_ms);
                    first_pending_global_ms = Some(global_ms);
                }
                next_sample = processed_total.saturating_add(sample_stride);
            }

            checkpoint = next;
            if completed {
                break;
            }
        }
    }

    for q in 0..20 {
        let needle = format!("needle{:04}", (q * 17) % 1000);
        let room_id = room_ids[q % room_ids.len()].to_string();
        room_samples.push(timed_room_search(&session, &room_id, &needle).await);
    }
    for q in 0..5 {
        let needle = format!("needle{:04}", (q * 29) % 1000);
        global_samples.push(timed_global_search(&session, &needle).await);
    }

    let cpu_s = process_cpu_seconds() - cpu_before;
    let wall_s = wall_before.elapsed().as_secs_f64();
    let proc_wchar_bytes = process_wchar_bytes().saturating_sub(wchar_before);
    let diag_after = client.search_index().diagnostics().await;
    let decrypted_bytes = diag_after.decrypted_bytes_total - diag_before.decrypted_bytes_total;
    let index_disk_bytes = dir_size_bytes(index_dir.path());
    let final_segments: u64 = room_ids
        .iter()
        .map(|room_id| {
            trackers
                .get(room_id.as_str())
                .map_or(0, |tracker| tracker.segments.len() as u64)
        })
        .sum();

    CaseReport {
        case,
        events: total_events,
        metrics,
        cpu_s,
        wall_s,
        first_searchable_ms,
        live_searchable_ms: None,
        room_p95_ms: p95_ms(&mut room_samples),
        global_p95_ms: p95_ms(&mut global_samples),
        first_pending_room_ms,
        first_pending_global_ms,
        peak_rss_kib: process_peak_rss_kib(),
        decrypted_bytes,
        proc_wchar_bytes,
        index_disk_bytes,
        final_segments,
    }
}

async fn run_live_single_room_case() -> CaseReport {
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = build_client_async(&server, index_dir.path(), sdk_dir.path(), cache_dir.path())
        .await;
    let room_id = live_room_id(0);
    create_joined_rooms(&server, &client, &[room_id.clone()]).await;
    let session = indexed_session_for(&client, &server, index_dir.path());

    let diag_before = client.search_index().diagnostics().await;
    let cpu_before = process_cpu_seconds();
    let wchar_before = process_wchar_bytes();
    let wall_before = Instant::now();

    let mut metrics = Metrics::default();
    let mut tracker = RoomTracker::default();
    let mut room_samples = Vec::new();
    let mut global_samples = Vec::new();
    let mut first_pending_room_ms = None;
    let mut first_pending_global_ms = None;

    // First delivery starts the window. Search while work is pending before the
    // deadline; this is the first search with work pending.
    let delivered_first =
        deliver_live_events(&server, &client, &room_id, 0, 1).await;
    let first_delivered_at = Instant::now();
    let pending_room_ms = timed_room_search(&session, room_id.as_str(), "livebenchneedle").await;
    let pending_global_ms = timed_global_search(&session, "livebenchneedle").await;
    first_pending_room_ms = Some(pending_room_ms);
    first_pending_global_ms = Some(pending_global_ms);
    room_samples.push(pending_room_ms);
    global_samples.push(pending_global_ms);

    // Remaining messages arrive 167 ms apart (scaled 30 s), inside one window.
    let mut delivered = delivered_first;
    for seq in 1..20usize {
        tokio::time::sleep(LIVE_SPACING).await;
        delivered.extend(deliver_live_events(&server, &client, &room_id, seq, 1).await);
    }

    // Measure time-to-searchable by polling the durable queue, then verify the
    // first message is searchable.
    let live_searchable_ms = loop {
        if pending_rooms(&client).await == 0 {
            break first_delivered_at.elapsed().as_secs_f64() * 1000.0;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    wait_for_room_hits(&session, room_id.as_str(), "livebenchneedle", 20, Duration::from_secs(30))
        .await;
    tracker.observe(index_dir.path(), room_id.as_str(), 20, &mut metrics);

    for q in 0..20 {
        let (_, needle) = &delivered[q % delivered.len()];
        room_samples.push(timed_room_search(&session, room_id.as_str(), needle).await);
    }
    for q in 0..5 {
        let (_, needle) = &delivered[(q * 3) % delivered.len()];
        global_samples.push(timed_global_search(&session, needle).await);
    }

    let cpu_s = process_cpu_seconds() - cpu_before;
    let wall_s = wall_before.elapsed().as_secs_f64();
    let proc_wchar_bytes = process_wchar_bytes().saturating_sub(wchar_before);
    let diag_after = client.search_index().diagnostics().await;
    let decrypted_bytes = diag_after.decrypted_bytes_total - diag_before.decrypted_bytes_total;
    let index_disk_bytes = dir_size_bytes(index_dir.path());

    CaseReport {
        case: "live_1room_30s",
        events: 20,
        metrics,
        cpu_s,
        wall_s,
        first_searchable_ms: None,
        live_searchable_ms: Some(live_searchable_ms),
        room_p95_ms: p95_ms(&mut room_samples),
        global_p95_ms: p95_ms(&mut global_samples),
        first_pending_room_ms,
        first_pending_global_ms,
        peak_rss_kib: process_peak_rss_kib(),
        decrypted_bytes,
        proc_wchar_bytes,
        index_disk_bytes,
        final_segments: tracker.segments.len() as u64,
    }
}

async fn run_live_burst_case() -> CaseReport {
    const ROOMS: usize = 10;
    const ROUNDS: usize = 20;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = build_client_async(&server, index_dir.path(), sdk_dir.path(), cache_dir.path())
        .await;
    let room_ids: Vec<OwnedRoomId> = (0..ROOMS).map(live_room_id).collect();
    create_joined_rooms(&server, &client, &room_ids).await;
    let session = indexed_session_for(&client, &server, index_dir.path());

    let diag_before = client.search_index().diagnostics().await;
    let cpu_before = process_cpu_seconds();
    let wchar_before = process_wchar_bytes();
    let wall_before = Instant::now();

    let mut metrics = Metrics::default();
    let mut trackers: BTreeMap<String, RoomTracker> = room_ids
        .iter()
        .map(|room_id| (room_id.to_string(), RoomTracker::default()))
        .collect();
    let mut room_samples = Vec::new();
    let mut global_samples = Vec::new();
    let mut first_pending_room_ms = None;
    let mut first_pending_global_ms = None;
    let mut delivered: Vec<(String, String, String)> = Vec::new();
    let first_round = deliver_live_round(&server, &client, &room_ids, 0).await;
    let first_delivered_at = Instant::now();
    delivered.extend(first_round);

    let pending_room_ms = timed_room_search(&session, room_ids[0].as_str(), "livebenchneedle").await;
    let pending_global_ms = timed_global_search(&session, "livebenchneedle").await;
    first_pending_room_ms = Some(pending_room_ms);
    first_pending_global_ms = Some(pending_global_ms);
    room_samples.push(pending_room_ms);
    global_samples.push(pending_global_ms);

    for round in 1..ROUNDS {
        tokio::time::sleep(Duration::from_millis(50)).await;
        delivered.extend(deliver_live_round(&server, &client, &room_ids, round).await);
    }

    let live_searchable_ms = loop {
        if pending_rooms(&client).await == 0 {
            break first_delivered_at.elapsed().as_secs_f64() * 1000.0;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    for room_id in &room_ids {
        wait_for_room_hits(
            &session,
            room_id.as_str(),
            "livebenchneedle",
            ROUNDS,
            Duration::from_secs(30),
        )
        .await;
        trackers
            .get_mut(room_id.as_str())
            .unwrap()
            .observe(index_dir.path(), room_id.as_str(), ROUNDS as u64, &mut metrics);
    }

    for q in 0..20 {
        let (room_id, _, needle) = &delivered[(q * 7) % delivered.len()];
        room_samples.push(timed_room_search(&session, room_id, needle).await);
    }
    for q in 0..5 {
        let (_, _, needle) = &delivered[(q * 31) % delivered.len()];
        global_samples.push(timed_global_search(&session, needle).await);
    }

    let cpu_s = process_cpu_seconds() - cpu_before;
    let wall_s = wall_before.elapsed().as_secs_f64();
    let proc_wchar_bytes = process_wchar_bytes().saturating_sub(wchar_before);
    let diag_after = client.search_index().diagnostics().await;
    let decrypted_bytes = diag_after.decrypted_bytes_total - diag_before.decrypted_bytes_total;
    let index_disk_bytes = dir_size_bytes(index_dir.path());
    let final_segments: u64 = trackers.values().map(|t| t.segments.len() as u64).sum();

    CaseReport {
        case: "live_burst_multiroom",
        events: ROOMS * ROUNDS,
        metrics,
        cpu_s,
        wall_s,
        first_searchable_ms: None,
        live_searchable_ms: Some(live_searchable_ms),
        room_p95_ms: p95_ms(&mut room_samples),
        global_p95_ms: p95_ms(&mut global_samples),
        first_pending_room_ms,
        first_pending_global_ms,
        peak_rss_kib: process_peak_rss_kib(),
        decrypted_bytes,
        proc_wchar_bytes,
        index_disk_bytes,
        final_segments,
    }
}

async fn run_mixed_1m_case() -> CaseReport {
    const HISTORY_EVENTS: usize = 1_000_000;
    let index_dir = tempfile::tempdir().unwrap();
    let sdk_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let server = MatrixMockServer::new().await;
    let client = build_client_async(&server, index_dir.path(), sdk_dir.path(), cache_dir.path())
        .await;

    let history_room = OwnedRoomId::try_from("!benchmixedhist:example.invalid").unwrap();
    let live_rooms: Vec<OwnedRoomId> = (0..4).map(live_room_id).collect();
    let mut all_rooms = vec![history_room.clone()];
    all_rooms.extend(live_rooms.iter().cloned());
    create_joined_rooms(&server, &client, &all_rooms).await;
    seed_history_room(&client, &history_room, 0, HISTORY_EVENTS).await;
    let session = indexed_session_for(&client, &server, index_dir.path());

    let diag_before = client.search_index().diagnostics().await;
    let cpu_before = process_cpu_seconds();
    let wchar_before = process_wchar_bytes();
    let wall_before = Instant::now();

    let mut metrics = Metrics::default();
    let mut trackers: BTreeMap<String, RoomTracker> = all_rooms
        .iter()
        .map(|room_id| (room_id.to_string(), RoomTracker::default()))
        .collect();
    let mut room_samples = Vec::new();
    let mut global_samples = Vec::new();
    let mut first_searchable_ms = None;
    let mut first_pending_room_ms = None;
    let mut first_pending_global_ms = None;
    let mut live_searchable_ms = None;

    let sample_stride = (HISTORY_EVENTS / 20).max(1);
    let mut next_sample = 0usize;
    let mut processed_total = 0usize;
    let mut injected_mid = false;
    let mut injected_late = false;
    let mut live_seq = 0usize;

    let mut checkpoint = HistoryCrawlCheckpoint::new(
        history_room.to_string(),
        SearchCrawlerSettings::default(),
        1,
        true,
    );
    loop {
        let processed_before = checkpoint.processed;
        let HistoryCrawlPageResult::Success {
            checkpoint: next,
            messages,
            completed,
            ..
        } = run_history_crawl_page(
            session.clone(),
            AccountWorkScheduler::default(),
            checkpoint,
        )
        .await
        else {
            panic!("mixed history crawl failed");
        };
        let docs_added = messages.len() as u64;
        trackers
            .get_mut(history_room.as_str())
            .unwrap()
            .observe(
                index_dir.path(),
                history_room.as_str(),
                docs_added,
                &mut metrics,
            );
        processed_total = processed_total
            .saturating_add(next.processed.saturating_sub(processed_before) as usize);

        if processed_total >= next_sample {
            let needle = format!("needle{:04}", (processed_total / sample_stride * 17) % 1000);
            let room_ms = timed_room_search(&session, history_room.as_str(), &needle).await;
            room_samples.push(room_ms);
            if first_searchable_ms.is_none() {
                first_searchable_ms = Some(wall_before.elapsed().as_secs_f64() * 1000.0);
                let global_ms = timed_global_search(&session, &needle).await;
                global_samples.push(global_ms);
                first_pending_room_ms = Some(room_ms);
                first_pending_global_ms = Some(global_ms);
            }
            next_sample = processed_total.saturating_add(sample_stride);
        }

        // Inject live traffic into the history room at ~50% and into the live
        // rooms at ~25% and ~75%. We wait for the live batch to drain while the
        // history crawl is paused, so the observation is not ambiguous.
        if !injected_mid && processed_total >= HISTORY_EVENTS / 2 {
            injected_mid = true;
            let delivered = deliver_live_events(
                &server,
                &client,
                &history_room,
                live_seq,
                20,
            )
            .await;
            live_seq += 20;
            let first_at = Instant::now();
            wait_for_live_drain(&client, Duration::from_secs(30)).await;
            if live_searchable_ms.is_none() {
                live_searchable_ms = Some(first_at.elapsed().as_secs_f64() * 1000.0);
            }
            wait_for_room_hits(
                &session,
                history_room.as_str(),
                "livebenchneedle",
                20,
                Duration::from_secs(30),
            )
            .await;
            trackers
                .get_mut(history_room.as_str())
                .unwrap()
                .observe(index_dir.path(), history_room.as_str(), 20, &mut metrics);
            let _ = delivered;
        }
        if !injected_late && processed_total >= HISTORY_EVENTS / 4 {
            injected_late = true;
            for room_id in &live_rooms {
                deliver_live_events(&server, &client, room_id, live_seq, 5).await;
                live_seq += 5;
            }
            wait_for_live_drain(&client, Duration::from_secs(30)).await;
            for room_id in &live_rooms {
                wait_for_room_hits(
                    &session,
                    room_id.as_str(),
                    "livebenchneedle",
                    5,
                    Duration::from_secs(30),
                )
                .await;
                trackers
                    .get_mut(room_id.as_str())
                    .unwrap()
                    .observe(index_dir.path(), room_id.as_str(), 5, &mut metrics);
            }
        }

        checkpoint = next;
        if completed {
            break;
        }
    }

    // Second live burst across the live rooms after history completion.
    for room_id in &live_rooms {
        deliver_live_events(&server, &client, room_id, live_seq, 5).await;
        live_seq += 5;
    }
    wait_for_live_drain(&client, Duration::from_secs(30)).await;
    for room_id in &live_rooms {
        wait_for_room_hits(
            &session,
            room_id.as_str(),
            "livebenchneedle",
            10,
            Duration::from_secs(30),
        )
        .await;
        trackers
            .get_mut(room_id.as_str())
            .unwrap()
            .observe(index_dir.path(), room_id.as_str(), 5, &mut metrics);
    }

    for q in 0..20 {
        let needle = format!("needle{:04}", (q * 17) % 1000);
        room_samples.push(timed_room_search(&session, history_room.as_str(), &needle).await);
    }
    for q in 0..5 {
        let needle = format!("needle{:04}", (q * 29) % 1000);
        global_samples.push(timed_global_search(&session, &needle).await);
    }

    let cpu_s = process_cpu_seconds() - cpu_before;
    let wall_s = wall_before.elapsed().as_secs_f64();
    let proc_wchar_bytes = process_wchar_bytes().saturating_sub(wchar_before);
    let diag_after = client.search_index().diagnostics().await;
    let decrypted_bytes = diag_after.decrypted_bytes_total - diag_before.decrypted_bytes_total;
    let index_disk_bytes = dir_size_bytes(index_dir.path());
    let final_segments: u64 = trackers.values().map(|t| t.segments.len() as u64).sum();

    CaseReport {
        case: "mixed_history_live_1M",
        events: HISTORY_EVENTS + live_seq,
        metrics,
        cpu_s,
        wall_s,
        first_searchable_ms,
        live_searchable_ms,
        room_p95_ms: p95_ms(&mut room_samples),
        global_p95_ms: p95_ms(&mut global_samples),
        first_pending_room_ms,
        first_pending_global_ms,
        peak_rss_kib: process_peak_rss_kib(),
        decrypted_bytes,
        proc_wchar_bytes,
        index_disk_bytes,
        final_segments,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2688 synthetic measurement harness"]
async fn benchmark_2688_measurement() {
    let case = std::env::var("KOUSHI_BENCH_CASE").expect("set KOUSHI_BENCH_CASE");
    let report = match case.as_str() {
        "history_1room_100k" => run_history_case("history_1room_100k", 1, 100_000).await,
        "history_multiroom_100k" => {
            run_history_case("history_multiroom_100k", 100, 1_000).await
        }
        "history_1room_1M" => run_history_case("history_1room_1M", 1, 1_000_000).await,
        "history_multiroom_1M" => {
            run_history_case("history_multiroom_1M", 100, 10_000).await
        }
        "live_1room_30s" => run_live_single_room_case().await,
        "live_burst_multiroom" => run_live_burst_case().await,
        "mixed_history_live_1M" => run_mixed_1m_case().await,
        other => panic!("unknown KOUSHI_BENCH_CASE={other}"),
    };
    report.print();
}
