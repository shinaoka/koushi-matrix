use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{
    MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY, MEDIA_DOWNLOAD_STAGING_STALE_AFTER,
    MediaDownloadCacheStats, StagedCacheEntry, cache_stats, evict_after_download,
    evict_managed_media_download_cache, record_cache_hit, record_cache_miss, reset_cache_stats,
    staging_path_for,
};

const MIB: u64 = 1024 * 1024;

/// Age every entry in a budget test is given: outside the residency window, so
/// the pass may evict it.
fn aged(index: u64) -> SystemTime {
    SystemTime::now() - MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY - Duration::from_secs(index)
}

/// A sparse file of `bytes`: `set_len` costs no write for the file content, so a
/// budget test can build a directory larger than RAM in milliseconds.
fn sparse_file(path: &Path, bytes: u64, modified: SystemTime) {
    std::fs::create_dir_all(path.parent().expect("cache room dir")).expect("room dir");
    let file = std::fs::File::create(path).expect("sparse file");
    file.set_len(bytes).expect("sparse length");
    file.set_modified(modified).expect("mtime");
}

fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("media-downloads")
}

fn total_bytes(root: &Path) -> u64 {
    let mut total = 0;
    let Ok(rooms) = std::fs::read_dir(root) else {
        return 0;
    };
    for room in rooms.flatten() {
        let Ok(files) = std::fs::read_dir(room.path()) else {
            continue;
        };
        for file in files.flatten() {
            total += file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        }
    }
    total
}

/// Every staging (`*.part`) file under `root`.
fn staging_files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(rooms) = std::fs::read_dir(root) else {
        return found;
    };
    for room in rooms.flatten() {
        let Ok(files) = std::fs::read_dir(room.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".part"))
            {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn evicts_oldest_entries_until_the_byte_budget_fits() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    for (index, age) in [300_u64, 200, 100, 10].into_iter().enumerate() {
        sparse_file(
            &root.join("room-a").join(format!("entry-{index}.bin")),
            4 * MIB,
            aged(age),
        );
    }

    let report = evict_managed_media_download_cache(&root, 8 * MIB, None).expect("eviction");

    assert_eq!(report.entries, 4);
    assert_eq!(report.bytes, 16 * MIB);
    assert_eq!(report.entries_evicted, 2);
    assert_eq!(report.bytes_evicted, 8 * MIB);
    assert_eq!(report.bytes_after, 8 * MIB);
    assert!(total_bytes(&root) <= 8 * MIB);
    // The two oldest went; the two newest stayed.
    assert!(!root.join("room-a").join("entry-0.bin").exists());
    assert!(!root.join("room-a").join("entry-1.bin").exists());
    assert!(root.join("room-a").join("entry-2.bin").exists());
    assert!(root.join("room-a").join("entry-3.bin").exists());
}

#[test]
fn a_cache_within_budget_is_left_untouched() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    sparse_file(
        &root.join("room-a").join("entry.bin"),
        MIB,
        SystemTime::now(),
    );

    let report = evict_managed_media_download_cache(&root, 8 * MIB, None).expect("eviction");

    assert_eq!(report.entries_evicted, 0);
    assert_eq!(report.bytes_after, MIB);
    assert!(root.join("room-a").join("entry.bin").exists());
}

#[test]
fn never_evicts_the_entry_the_download_just_wrote() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    // The just-written entry is the oldest by mtime, as a cached re-download of
    // an old attachment is; it still must survive its own download.
    let keep = root.join("room-a").join("kept.bin");
    sparse_file(&keep, 4 * MIB, aged(600));
    sparse_file(&root.join("room-a").join("newer.bin"), 4 * MIB, aged(60));

    let report = evict_managed_media_download_cache(&root, 4 * MIB, Some(&keep)).expect("eviction");

    assert_eq!(report.entries_evicted, 1);
    assert!(keep.exists(), "the downloading entry survives its own pass");
    assert!(!root.join("room-a").join("newer.bin").exists());
}

#[test]
fn an_entry_larger_than_the_whole_budget_survives_its_own_download() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let keep = root.join("room-a").join("huge.bin");
    sparse_file(&keep, 8 * MIB, SystemTime::now());
    sparse_file(&root.join("room-b").join("small.bin"), MIB, aged(60));

    let report = evict_managed_media_download_cache(&root, MIB, Some(&keep)).expect("eviction");

    assert_eq!(report.entries_evicted, 1);
    assert!(keep.exists());
    assert_eq!(report.bytes_after, 8 * MIB);
}

#[test]
fn a_missing_cache_directory_is_a_no_op() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());

    let report = evict_managed_media_download_cache(&root, MIB, None).expect("eviction");

    assert_eq!(report, Default::default());
    assert!(
        !root.exists(),
        "budget enforcement must not create the cache directory"
    );
}

/// A large directory is bounded by metadata reads only: the pass reports exact
/// byte accounting for 400 entries of 4 MiB (1.6 GiB of cache) in one sweep.
#[test]
fn bounds_a_large_directory_in_one_pass() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    for index in 0..400_u64 {
        sparse_file(
            &root
                .join(format!("room-{}", index % 8))
                .join(format!("{index}.bin")),
            4 * MIB,
            aged(400 - index),
        );
    }

    let report = evict_managed_media_download_cache(&root, 64 * MIB, None).expect("eviction");

    assert_eq!(report.entries, 400);
    assert_eq!(report.bytes, 1600 * MIB);
    assert_eq!(report.bytes_after, 64 * MIB);
    assert_eq!(report.entries_evicted, 384);
    assert_eq!(report.entries_protected, 0);
    assert_eq!(total_bytes(&root), 64 * MIB);
}

/// The per-account budget the download path enforces is the documented
/// constant: 10 sparse 64 MiB entries (640 MiB) shrink to the 512 MiB budget.
#[test]
fn the_account_budget_bounds_freshly_written_entries() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    for index in 0..10_u64 {
        sparse_file(
            &root.join("room-a").join(format!("{index}.bin")),
            64 * MIB,
            aged(100 - index),
        );
    }
    let keep = root.join("room-a").join("9.bin");

    evict_after_download(data_dir.path(), &keep);

    assert!(total_bytes(&root) <= super::MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES);
    assert!(keep.exists());
}

/// A `source_ref` that was just handed to the renderer must keep resolving: an
/// entry inside the residency window is never evicted, even over budget, and the
/// pass says so (`entries_protected`, `bytes_after` above the budget).
#[test]
fn never_evicts_an_entry_inside_the_residency_window() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let fresh = root.join("room-a").join("fresh.bin");
    sparse_file(&fresh, 4 * MIB, SystemTime::now());
    let just_published = root.join("room-a").join("published.bin");
    sparse_file(&just_published, 4 * MIB, SystemTime::now());
    sparse_file(&root.join("room-b").join("old.bin"), 4 * MIB, aged(60));

    let report = evict_managed_media_download_cache(&root, 4 * MIB, Some(&just_published))
        .expect("eviction");

    assert!(fresh.exists(), "a young entry is not evictable");
    assert!(just_published.exists());
    assert!(!root.join("room-b").join("old.bin").exists());
    assert_eq!(report.entries_evicted, 1);
    assert_eq!(report.entries_protected, 2);
    // The pass stops when only protected entries are left, so it reports the
    // over-budget result instead of pretending the budget was met.
    assert_eq!(report.bytes_after, 8 * MIB);
}

/// A staging file left behind by a killed process is collected once it is older
/// than the staging window; one inside the window belongs to a live attempt and
/// is left alone — and neither is ever evicted as a budget entry.
#[test]
fn staging_files_are_never_budget_entries_and_only_orphans_are_collected() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let destination = root.join("room-a").join("entry.bin");
    let orphan = staging_path_for(&destination, 1, 7);
    sparse_file(&orphan, 8 * MIB, SystemTime::now());
    let active = staging_path_for(&destination, 1, 8);
    sparse_file(&active, 8 * MIB, SystemTime::now());
    std::fs::File::options()
        .write(true)
        .open(&active)
        .expect("active staging")
        .set_modified(SystemTime::now())
        .expect("mtime");
    sparse_file(&root.join("room-a").join("old.bin"), MIB, aged(60));

    let report = evict_managed_media_download_cache(&root, MIB, None).expect("eviction");

    // Only the published entry is budgeted, so the pass already fits and evicts
    // nothing — the two staging files are not counted as 16 MiB of cache.
    assert_eq!(report.entries, 1);
    assert_eq!(report.bytes, MIB);
    assert_eq!(report.entries_evicted, 0);
    assert_eq!(report.staging_removed, 0);
    assert!(active.exists(), "a live staging file is never collected");
    assert!(
        orphan.exists(),
        "a young staging file stays inside the window"
    );

    // Age the orphan past the staging window: the next pass collects it and
    // leaves the active attempt's file alone.
    std::fs::File::options()
        .write(true)
        .open(&orphan)
        .expect("orphan staging")
        .set_modified(
            SystemTime::now() - MEDIA_DOWNLOAD_STAGING_STALE_AFTER - Duration::from_secs(1),
        )
        .expect("mtime");
    let report = evict_managed_media_download_cache(&root, MIB, None).expect("eviction");
    assert_eq!(report.staging_removed, 1);
    assert!(!orphan.exists());
    assert!(active.exists());
}

#[test]
fn hit_rate_reports_percent_over_requests() {
    reset_cache_stats();
    let empty = cache_stats();
    assert_eq!(empty.requests(), 0);
    assert_eq!(empty.hit_rate_percent(), None);

    for _ in 0..3 {
        record_cache_hit();
    }
    record_cache_miss();
    let stats = cache_stats();
    assert_eq!(
        stats,
        MediaDownloadCacheStats {
            hits: 3,
            misses: 1,
            ..MediaDownloadCacheStats::default()
        }
    );
    assert_eq!(stats.requests(), 4);
    assert_eq!(stats.hit_rate_percent(), Some(75));
    reset_cache_stats();
}

#[tokio::test]
async fn a_published_entry_is_written_through_a_part_file() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    super::write_cache_entry_atomically(&path, b"attachment")
        .await
        .expect("atomic write");

    assert_eq!(std::fs::read(&path).expect("entry"), b"attachment");
    assert!(
        staging_files(&root).is_empty(),
        "the staging file is renamed away"
    );
}

/// A cancelled or failed write leaves neither a servable entry nor a staging
/// file: a truncated entry under the real name would be served as a hit forever.
#[tokio::test]
async fn a_failed_write_publishes_nothing() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let path = cache_dir(data_dir.path())
        .join("missing-room")
        .join("entry.bin");

    super::write_cache_entry_atomically(&path, b"attachment")
        .await
        .expect_err("a write into a missing directory fails");

    assert!(!path.exists());
}

/// Cancellation after staging has started: the guard is dropped mid-write (a
/// cancelled task drops its future the same way), and neither the staging file
/// nor an entry survives.
#[tokio::test]
async fn cancellation_after_staging_started_leaves_no_staging_file() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    {
        let staged = StagedCacheEntry::stage(&path, b"half an attachment")
            .await
            .expect("stage");
        assert!(staged.staging_path().exists(), "staging started");
        assert!(!path.exists(), "nothing is published yet");
        // Dropped without `publish()`: this is the cancelled-download case.
    }

    assert!(!path.exists(), "a cancelled download publishes nothing");
    assert!(
        staging_files(&root).is_empty(),
        "cancellation removes its own staging file"
    );
}

/// Two attempts for one destination never share a staging path: each writes its
/// own bytes and publishes a complete file, so an interleaving cannot truncate
/// the other attempt's staging file or write through a published entry.
#[tokio::test]
async fn overlapping_writers_to_one_destination_never_share_a_staging_file() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    let mut first = StagedCacheEntry::stage(&path, b"first attempt bytes")
        .await
        .expect("first stage");
    let mut second = StagedCacheEntry::stage(&path, b"second attempt bytes")
        .await
        .expect("second stage");
    assert_ne!(first.staging_path(), second.staging_path());

    // The second attempt publishes first, the first attempt afterwards: both
    // staging files still hold their own complete bytes.
    second.publish().await.expect("second publish");
    assert_eq!(
        std::fs::read(&path).expect("entry"),
        b"second attempt bytes"
    );
    assert_eq!(
        std::fs::read(first.staging_path()).expect("first staging"),
        b"first attempt bytes"
    );
    first.publish().await.expect("first publish");

    // A whole payload won, never a mix or a truncation, and no staging remains.
    assert_eq!(std::fs::read(&path).expect("entry"), b"first attempt bytes");
    assert!(staging_files(&root).is_empty());
}

/// Over budget, with concurrent publications: every file a worker published
/// still exists when the passes are done, the aged filler is what pays for the
/// budget, and no staging file is left behind. (The previous concurrent test
/// stayed under budget and therefore deleted nothing.)
#[test]
fn concurrent_publications_over_budget_only_evict_aged_entries() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let now = SystemTime::now();
    // 512 MiB of aged filler: evictable, and enough to fund the budget.
    for index in 0..8_u64 {
        sparse_file(
            &root.join("room-filler").join(format!("{index}.bin")),
            64 * MIB,
            now - MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY - Duration::from_secs(600 - index),
        );
    }

    for worker in 0..4_u64 {
        std::fs::create_dir_all(root.join(format!("room-{worker}"))).expect("worker room dir");
    }

    let data_dir = data_dir.path().to_path_buf();
    let handles: Vec<_> = (0..4_u64)
        .map(|worker| {
            let data_dir = data_dir.clone();
            std::thread::spawn(move || {
                let root = cache_dir(&data_dir);
                let published = root.join(format!("room-{worker}")).join("entry.bin");
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("runtime");
                runtime
                    .block_on(super::write_cache_entry_atomically(
                        &published,
                        &vec![7_u8; (16 * MIB) as usize],
                    ))
                    .expect("publish");
                // Each worker runs its own pass against the shared directory,
                // with the entry it just published protected and every other
                // worker's fresh entry protected by the residency window.
                evict_after_download(&data_dir, &published);
                published
            })
        })
        .collect();
    let published: Vec<PathBuf> = handles
        .into_iter()
        .map(|handle| handle.join().expect("publish worker"))
        .collect();

    for path in &published {
        let metadata = std::fs::metadata(path).expect("a published entry survives the passes");
        assert_eq!(metadata.len(), 16 * MIB, "and survives it complete");
    }
    assert!(
        staging_files(&root).is_empty(),
        "no attempt leaves staging behind"
    );
    // The aged filler paid for the budget, so the directory is bounded by
    // `budget + the four young entries` rather than by the filler's full size.
    let filler = total_bytes(&root.join("room-filler"));
    assert!(
        filler < 512 * MIB,
        "aged filler was evicted ({filler} bytes left)"
    );
}

/// Headless byte-budget evidence for the #2509 report: peak cache bytes before
/// the pass, bytes after it, wall time and the per-kind accounting. Run with
/// `--nocapture` to read the tokens.
#[test]
fn reports_byte_budget_evidence() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    for index in 0..256_u64 {
        sparse_file(
            &root
                .join(format!("room-{}", index % 16))
                .join(format!("{index}.bin")),
            4 * MIB,
            aged(256 - index),
        );
    }
    let peak = total_bytes(&root);

    let started = std::time::Instant::now();
    let report = evict_managed_media_download_cache(&root, 128 * MIB, None).expect("eviction");
    let elapsed = started.elapsed();

    println!("media_cache_evidence peak_bytes={peak}");
    println!(
        "media_cache_evidence post_eviction_bytes={}",
        report.bytes_after
    );
    println!("media_cache_evidence entries={}", report.entries);
    println!(
        "media_cache_evidence entries_evicted={}",
        report.entries_evicted
    );
    println!(
        "media_cache_evidence bytes_evicted={}",
        report.bytes_evicted
    );
    println!(
        "media_cache_evidence eviction_micros={}",
        elapsed.as_micros()
    );

    assert_eq!(peak, 1024 * MIB);
    assert_eq!(report.bytes_after, 128 * MIB);
    assert_eq!(report.entries_evicted, 224);
}

/// Review finding (p180.13) 1: a task cancelled while its staging write is still
/// queued on the blocking pool must not leave an orphan. The single blocking
/// thread is held busy so the write cannot start before the abort; the write
/// then runs after the task is gone, and its file must not survive it.
#[test]
fn cancellation_while_the_staging_write_is_pending_leaves_no_orphan() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = release_rx.recv();
        });

        let task_path = path.clone();
        let task = tokio::spawn(async move {
            super::write_cache_entry_atomically(&task_path, b"never published")
                .await
                .expect("write");
        });
        // Let the task reach its staging write: queued, not started, because
        // the only blocking thread is held.
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
        assert!(staging_files(&root).is_empty(), "the write has not started");
        task.abort();
        let _ = task.await;

        // The queued write now runs after its task was cancelled.
        release_tx.send(()).expect("release");
        blocker.await.expect("blocker");
        tokio::task::spawn_blocking(|| {}).await.expect("drain");
    });
    drop(runtime);

    assert!(!path.exists(), "a cancelled download publishes nothing");
    assert!(
        staging_files(&root).is_empty(),
        "the cancelled attempt's staging write left an orphan: {:?}",
        staging_files(&root)
    );
}

/// Review finding (p180.13) 1: staging is created exclusively. A leftover file
/// under a name this process could pick again (PID reuse after a crash) is never
/// opened and truncated by a new attempt.
#[tokio::test]
async fn staging_never_truncates_a_leftover_file_with_a_reused_name() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    let next = super::STAGING_SEQUENCE.load(std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let leftovers: Vec<PathBuf> = (next..next + 8)
        .map(|sequence| staging_path_for(&path, pid, sequence))
        .collect();
    for leftover in &leftovers {
        std::fs::write(leftover, b"leftover of a dead process").expect("leftover");
    }

    super::write_cache_entry_atomically(&path, b"attachment")
        .await
        .expect("atomic write");

    assert_eq!(std::fs::read(&path).expect("entry"), b"attachment");
    for leftover in &leftovers {
        assert_eq!(
            std::fs::read(leftover).expect("the leftover is still there"),
            b"leftover of a dead process",
            "a new attempt opened and replaced {}",
            leftover.display()
        );
    }
}
