//! Synthetic 100k- and 1M-event benchmarks for #2770 workstream B.
//!
//! Runs the exact same crawler batch sequence (duplicates + new batches
//! advancing the committed generation + post-advance replay) to the exact same
//! committed checkpoint against an already-populated encrypted ngram(2, 4)
//! index, comparing baseline (`held_documents` via `room.search`) against
//! workstream B (authenticated local membership metadata), reporting setup /
//! rebuild separately from steady crawl work.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use matrix_sdk::{
    Client,
    deserialized_responses::TimelineEvent,
    ruma::{EventId, MilliSecondsSinceUnixEpoch, RoomId, UInt, room_id, user_id},
    search_index::SearchIndexStoreKind,
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_search::{
    config::SearchIndexConfig,
    index::{IndexableEvent, RoomIndexOperation, builder::RoomIndexBuilder},
};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

use super::{held_documents_fallback, index_events_with, index_room_events_now};
use crate::{MatrixClientSession, MatrixSearchIndexKey};

const BENCH_KEY: &str = "synthetic-2770-workstream-b-bench-key";
const BENCH_ROOM: &str = "!bench2770b:example.invalid";

#[derive(Clone, Copy, Debug, Default)]
struct ProcIo {
    rchar: u64,
    wchar: u64,
    read_bytes: u64,
    write_bytes: u64,
}

#[cfg(target_os = "linux")]
fn proc_io() -> ProcIo {
    let text = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let mut io = ProcIo::default();
    for line in text.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let parsed = val.trim().parse::<u64>().unwrap_or(0);
        match key {
            "rchar" => io.rchar = parsed,
            "wchar" => io.wchar = parsed,
            "read_bytes" => io.read_bytes = parsed,
            "write_bytes" => io.write_bytes = parsed,
            _ => {}
        }
    }
    io
}

#[cfg(not(target_os = "linux"))]
fn proc_io() -> ProcIo {
    ProcIo::default()
}

#[cfg(target_os = "linux")]
fn process_cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return 0.0;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = fields.get(11).and_then(|s| s.parse().ok()).unwrap_or(0);
    let stime: u64 = fields.get(12).and_then(|s| s.parse().ok()).unwrap_or(0);
    (utime + stime) as f64 / 100.0
}

#[cfg(not(target_os = "linux"))]
fn process_cpu_seconds() -> f64 {
    0.0
}

#[cfg(target_os = "linux")]
fn process_rss_kib() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mut hwm = 0;
    let mut rss = 0;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            hwm = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        }
    }
    (hwm, rss)
}

#[cfg(not(target_os = "linux"))]
fn process_rss_kib() -> (u64, u64) {
    (0, 0)
}

fn dir_size_bytes(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| {
            let p = entry.path();
            if p.is_dir() {
                dir_size_bytes(&p)
            } else {
                entry.metadata().map_or(0, |m| m.len())
            }
        })
        .sum()
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path);
        } else {
            std::fs::copy(&src_path, &dst_path).unwrap();
        }
    }
}

fn seed_encrypted_index(index_dir: &Path, room_id: &RoomId, count: usize) {
    let sender = user_id!("@bench:example.invalid");
    let mut room_index = RoomIndexBuilder::new_on_disk(index_dir.to_path_buf(), room_id)
        .config(SearchIndexConfig::ngram(2, 4).unwrap())
        .encrypted(BENCH_KEY)
        .build()
        .unwrap();

    const CHUNK: usize = 50_000;
    let mut offset = 0usize;
    while offset < count {
        let end = (offset + CHUNK).min(count);
        let ops: Vec<RoomIndexOperation> = (offset..end)
            .map(|i| {
                let id = EventId::parse(format!("$seed-{i:07}:example.invalid")).unwrap();
                let body = format!(
                    "synthetic room history entry {i:07} token_{:04} alpha beta",
                    i % 2048
                );
                let ts = MilliSecondsSinceUnixEpoch(UInt::new_saturating((i + 1) as u64 * 1000));
                RoomIndexOperation::Add(IndexableEvent::new(
                    id.clone(),
                    id,
                    sender.to_owned(),
                    Some(ts),
                    body,
                ))
            })
            .collect();
        room_index.bulk_execute(ops).unwrap();
        offset = end;
    }
    room_index.merge_segments().unwrap();
}

fn build_workload_batches(room_id: &RoomId) -> (Vec<TimelineEvent>, Vec<Vec<TimelineEvent>>) {
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@bench:example.invalid"));

    // 5 duplicate batches referencing seeded events + 5 new batches advancing
    // the committed generation + 1 final replay of batch 5 (11 batches, 220 events).
    let mut all_cache_events = Vec::new();
    let mut dup_batches: Vec<Vec<TimelineEvent>> = Vec::new();
    for b in 0..5usize {
        let mut batch = Vec::with_capacity(20);
        for j in 0..20usize {
            let idx = b * 100 + j;
            let id = EventId::parse(format!("$seed-{idx:07}:example.invalid")).unwrap();
            let ev = factory
                .text_msg(format!(
                    "synthetic room history entry {idx:07} token_{:04} alpha beta",
                    idx % 2048
                ))
                .server_ts((idx + 1) as u64 * 1000)
                .event_id(&id)
                .into_event();
            batch.push(ev);
        }
        all_cache_events.extend(batch.iter().cloned());
        dup_batches.push(batch);
    }

    let mut new_batches: Vec<Vec<TimelineEvent>> = Vec::new();
    for b in 0..5usize {
        let mut batch = Vec::with_capacity(20);
        for j in 0..20usize {
            let id = EventId::parse(format!("$crawl-new-{b}-{j:02}:example.invalid")).unwrap();
            let ev = factory
                .text_msg(format!(
                    "crawled new message batch {b} item {j} benchmarker_{b}_{j:02}"
                ))
                .server_ts(2_000_000_000 + (b * 100 + j) as u64 * 1000)
                .event_id(&id)
                .into_event();
            batch.push(ev);
        }
        all_cache_events.extend(batch.iter().cloned());
        new_batches.push(batch);
    }

    // Interleave duplicates and generation-advancing new batches, ending with a
    // replay of the last new batch at the newest generation.
    let mut sequence = Vec::with_capacity(11);
    for b in 0..5 {
        sequence.push(dup_batches[b].clone());
        sequence.push(new_batches[b].clone());
    }
    sequence.push(new_batches[4].clone());
    (all_cache_events, sequence)
}

async fn open_bench_client(
    server: &MatrixMockServer,
    index_dir: &Path,
    room_id: &RoomId,
    cache_events: &[TimelineEvent],
) -> (Client, MatrixClientSession) {
    let store = SearchIndexStoreKind::encrypted_directory_ngram(
        index_dir.to_owned(),
        BENCH_KEY.to_owned(),
        2,
        4,
    )
    .unwrap();
    let client = server
        .client_builder()
        .on_builder(|builder| builder.search_index_store(store))
        .build()
        .await;
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_joined_room(JoinedRoomBuilder::new(room_id));
        })
        .await;
    {
        let store = client.event_cache_store().lock().await.unwrap();
        let store = store.as_clean().unwrap();
        for event in cache_events {
            store.save_event(room_id, event.clone()).await.unwrap();
        }
    }
    let session = MatrixClientSession::from_client_for_testing(
        client.clone(),
        koushi_state::SessionInfo {
            homeserver: server.server().uri(),
            user_id: client.user_id().unwrap().to_string(),
            device_id: client.device_id().unwrap().to_string(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    )
    .with_search_index_store_for_testing(index_dir, MatrixSearchIndexKey::new(BENCH_KEY));
    (client, session)
}

async fn run_mode(scale: usize, mode: &str, seed_dir: &Path) {
    let room_id = room_id!("!bench2770b:example.invalid");
    let work_tmp = tempfile::tempdir().unwrap();
    let work_index_dir = work_tmp.path().join("index");
    copy_dir_recursive(seed_dir, &work_index_dir);

    let (cache_events, batches) = build_workload_batches(room_id);
    let server = MatrixMockServer::new().await;
    let (client, session) =
        open_bench_client(&server, &work_index_dir, room_id, &cache_events).await;

    let disk_before = dir_size_bytes(&work_index_dir);

    // If `fast_warm`, perform the one-time setup outside the measured window
    // (representing steady-state / post-restart crawls where the DB already exists).
    if mode == "fast_warm" {
        let setup_wall = Instant::now();
        let setup_cpu = process_cpu_seconds();
        let setup_io = proc_io();
        let setup_sdk = client.search_index().diagnostics().await;
        // Single-event duplicate check triggers one-time metadata build at G0.
        index_room_events_now(&session, room_id.as_str(), vec![batches[0][0].clone()])
            .await
            .unwrap();
        let setup_wall_s = setup_wall.elapsed().as_secs_f64();
        let setup_cpu_s = process_cpu_seconds() - setup_cpu;
        let setup_io_after = proc_io();
        let setup_sdk_after = client.search_index().diagnostics().await;
        let setup_metrics = session.search_membership_diagnostics();
        let (hwm, rss) = process_rss_kib();
        println!(
            "BENCH_B scale={scale} mode=setup_rebuild wall_s={setup_wall_s:.4} cpu_s={setup_cpu_s:.4} reader_builds={} fallbacks={} fast_hits={} syncs={} writes={} logical_bytes={} sdk_decrypted_bytes={} sdk_opened_files={} rchar={} wchar={} read_bytes={} write_bytes={} peak_rss_kib={hwm} rss_kib={rss} live_decrypted_bytes={} index_disk_bytes={disk_before}",
            setup_metrics.reader_builds_total,
            setup_metrics.fallback_lookups_total,
            setup_metrics.fast_hits_total,
            setup_metrics.metadata_syncs_total,
            setup_metrics.effective_writes_total,
            setup_metrics.component_bytes_opened_total,
            setup_sdk_after
                .decrypted_bytes_total
                .saturating_sub(setup_sdk.decrypted_bytes_total),
            setup_sdk_after
                .opened_files_total
                .saturating_sub(setup_sdk.opened_files_total),
            setup_io_after.rchar.saturating_sub(setup_io.rchar),
            setup_io_after.wchar.saturating_sub(setup_io.wchar),
            setup_io_after
                .read_bytes
                .saturating_sub(setup_io.read_bytes),
            setup_io_after
                .write_bytes
                .saturating_sub(setup_io.write_bytes),
            setup_sdk_after.live_decrypted_len_bytes,
        );
    }

    let metrics_before = session.search_membership_diagnostics();
    let sdk_before = client.search_index().diagnostics().await;
    let io_before = proc_io();
    let cpu_before = process_cpu_seconds();
    let wall_before = Instant::now();

    for batch in &batches {
        match mode {
            "baseline" => {
                index_events_with(
                    &session,
                    room_id.as_str(),
                    batch.clone(),
                    async |room: &matrix_sdk::Room, query: &str| {
                        held_documents_fallback(&session, room, query).await
                    },
                )
                .await
                .unwrap();
            }
            "fast_cold" | "fast_warm" => {
                index_room_events_now(&session, room_id.as_str(), batch.clone())
                    .await
                    .unwrap();
            }
            other => panic!("unsupported mode {other}"),
        }
    }

    let wall_s = wall_before.elapsed().as_secs_f64();
    let cpu_s = process_cpu_seconds() - cpu_before;
    let io_after = proc_io();
    let sdk_after = client.search_index().diagnostics().await;
    let metrics_after = session.search_membership_diagnostics();
    let (hwm, rss) = process_rss_kib();
    let disk_after = dir_size_bytes(&work_index_dir);

    // Search-result and latency check after crawl completes.
    let room = client.get_room(room_id).unwrap();
    let search_start = Instant::now();
    let hit_new = room.search("benchmarker_4_19", 10, None).await.unwrap();
    let hit_seed = room
        .search("entry 0000000 token_0000", 10, None)
        .await
        .unwrap();
    let search_ms = search_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(hit_new.total_count, 1);
    assert!(hit_seed.total_count >= 1);

    let reader_builds = metrics_after
        .reader_builds_total
        .saturating_sub(metrics_before.reader_builds_total);
    let fallbacks = metrics_after
        .fallback_lookups_total
        .saturating_sub(metrics_before.fallback_lookups_total);
    let fast_hits = metrics_after
        .fast_hits_total
        .saturating_sub(metrics_before.fast_hits_total);
    let syncs = metrics_after
        .metadata_syncs_total
        .saturating_sub(metrics_before.metadata_syncs_total);
    let writes = metrics_after
        .effective_writes_total
        .saturating_sub(metrics_before.effective_writes_total);
    let events_written = metrics_after
        .effective_events_written_total
        .saturating_sub(metrics_before.effective_events_written_total);
    let logical_bytes = metrics_after
        .component_bytes_opened_total
        .saturating_sub(metrics_before.component_bytes_opened_total);
    let sdk_decrypted = sdk_after
        .decrypted_bytes_total
        .saturating_sub(sdk_before.decrypted_bytes_total);
    let sdk_files = sdk_after
        .opened_files_total
        .saturating_sub(sdk_before.opened_files_total);

    assert_eq!(writes, 5);
    assert_eq!(events_written, 100);
    if mode != "baseline" {
        assert_eq!(reader_builds, 0);
        assert_eq!(fallbacks, 0);
    }

    println!(
        "BENCH_B scale={scale} mode={mode} wall_s={wall_s:.4} cpu_s={cpu_s:.4} reader_builds={reader_builds} fallbacks={fallbacks} fast_hits={fast_hits} syncs={syncs} writes={writes} events_written={events_written} logical_bytes={logical_bytes} sdk_decrypted_bytes={sdk_decrypted} sdk_opened_files={sdk_files} rchar={} wchar={} read_bytes={} write_bytes={} peak_rss_kib={hwm} rss_kib={rss} live_decrypted_bytes={} index_disk_before={disk_before} index_disk_after={disk_after} search_ms={search_ms:.2} hit_new={} hit_seed={}",
        io_after.rchar.saturating_sub(io_before.rchar),
        io_after.wchar.saturating_sub(io_before.wchar),
        io_after.read_bytes.saturating_sub(io_before.read_bytes),
        io_after.write_bytes.saturating_sub(io_before.write_bytes),
        sdk_after.live_decrypted_len_bytes,
        hit_new.total_count,
        hit_seed.total_count,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "explicit #2770 workstream B synthetic 100k/1M benchmark"]
async fn benchmark_workstream_b_membership_lookup() {
    let scale: usize = std::env::var("KOUSHI_BENCH_B_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000);
    let mode = std::env::var("KOUSHI_BENCH_B_MODE").unwrap_or_else(|_| "all".to_owned());
    let fixture_env = std::env::var("KOUSHI_BENCH_B_FIXTURE").ok();

    let temp_seed;
    let seed_dir: PathBuf = if let Some(path) = fixture_env {
        PathBuf::from(path)
    } else {
        temp_seed = tempfile::tempdir().unwrap();
        temp_seed.path().join("seed-index")
    };

    let room_id = RoomId::parse(BENCH_ROOM).unwrap();
    if mode == "seed" {
        let start = Instant::now();
        let cpu = process_cpu_seconds();
        seed_encrypted_index(&seed_dir, &room_id, scale);
        let (hwm, _) = process_rss_kib();
        println!(
            "BENCH_B scale={scale} mode=seed wall_s={:.4} cpu_s={:.4} index_disk_bytes={} peak_rss_kib={hwm}",
            start.elapsed().as_secs_f64(),
            process_cpu_seconds() - cpu,
            dir_size_bytes(&seed_dir),
        );
        return;
    }

    if !seed_dir.join(BENCH_ROOM).join("meta.json").is_file() {
        seed_encrypted_index(&seed_dir, &room_id, scale);
    }

    if mode == "all" {
        run_mode(scale, "baseline", &seed_dir).await;
        run_mode(scale, "fast_cold", &seed_dir).await;
        run_mode(scale, "fast_warm", &seed_dir).await;
    } else {
        run_mode(scale, &mode, &seed_dir).await;
    }
}
