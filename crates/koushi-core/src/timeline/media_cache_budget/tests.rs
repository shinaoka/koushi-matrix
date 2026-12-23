use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{
    BudgetPolicy, MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY, MEDIA_DOWNLOAD_STAGING_STALE_AFTER,
    MediaCachePin, MediaDownloadCacheStats, StagedCacheEntry, cache_stats, confirmation_path,
    enforce_budget, enforce_budget_on_touch_of_root, evict_after_download,
    evict_managed_media_download_cache, is_over_budget, record_cache_hit, record_cache_miss,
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

/// #2674: the record of a confirmed original is no budget entry of its own and
/// leaves with its entry.
#[test]
fn a_confirmation_record_is_evicted_only_with_its_entry() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let entry = root.join("room-a").join("entry.bin");
    let record = confirmation_path(&entry);
    sparse_file(&entry, 4 * MIB, aged(600));
    sparse_file(&record, 32, aged(900));

    let report = evict_managed_media_download_cache(&root, 8 * MIB, None).expect("eviction");
    assert_eq!(report.entries, 1);
    assert!(record.exists());

    evict_managed_media_download_cache(&root, 0, None).expect("eviction");
    assert!(!entry.exists());
    assert!(!record.exists());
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

/// The arithmetic is checked on a local value: the process-wide counters are
/// shared with every download and eviction test running in parallel, so only
/// their monotonic increments are asserted.
#[test]
fn hit_rate_reports_percent_over_requests() {
    let empty = MediaDownloadCacheStats::default();
    assert_eq!(empty.requests(), 0);
    assert_eq!(empty.hit_rate_percent(), None);

    let stats = MediaDownloadCacheStats {
        hits: 3,
        misses: 1,
        ..MediaDownloadCacheStats::default()
    };
    assert_eq!(stats.requests(), 4);
    assert_eq!(stats.hit_rate_percent(), Some(75));
    let all_misses = MediaDownloadCacheStats {
        misses: 7,
        ..MediaDownloadCacheStats::default()
    };
    assert_eq!(all_misses.hit_rate_percent(), Some(0));

    let before = cache_stats();
    record_cache_hit();
    record_cache_miss();
    let after = cache_stats();
    assert!(after.hits > before.hits, "a hit is counted");
    assert!(after.misses > before.misses, "a miss is counted");
}

#[tokio::test]
async fn a_published_entry_is_written_through_a_part_file() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    super::write_cache_entry_atomically(&path, b"attachment".to_vec())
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

    super::write_cache_entry_atomically(&path, b"attachment".to_vec())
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
        let staged = StagedCacheEntry::stage(&path, b"half an attachment".to_vec())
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

    let first = StagedCacheEntry::stage(&path, b"first attempt bytes".to_vec())
        .await
        .expect("first stage");
    let second = StagedCacheEntry::stage(&path, b"second attempt bytes".to_vec())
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
                        vec![7_u8; (16 * MIB) as usize],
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
    // The aged filler paid for the budget: 512 MiB of filler plus 64 MiB of
    // fresh entries started over the 512 MiB budget, and the whole cache root
    // (filler and published entries together) ends within it.
    let total = total_bytes(&root);
    assert!(
        total <= super::MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES,
        "the cache root ends within budget ({total} bytes)"
    );
    let filler_left = std::fs::read_dir(root.join("room-filler"))
        .expect("filler room")
        .count();
    assert!(
        filler_left < 8,
        "aged filler was evicted ({filler_left} of 8 left)"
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
        let (blocker_started_tx, blocker_started_rx) = tokio::sync::oneshot::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = blocker_started_tx.send(());
            let _ = release_rx.recv();
        });
        // The only blocking thread is now provably occupied.
        blocker_started_rx.await.expect("blocker started");

        let (submitted_tx, submitted_rx) = tokio::sync::oneshot::channel::<()>();
        let task_path = path.clone();
        let task = tokio::spawn(async move {
            StagedCacheEntry::stage_with(
                &task_path,
                b"never published".to_vec(),
                super::next_staging_sequence,
                move || {
                    let _ = submitted_tx.send(());
                },
            )
            .await
            .expect("stage");
        });
        // The staging job has been handed to the (busy) blocking pool: it is
        // queued, not started, when the task is aborted.
        submitted_rx.await.expect("staging job submitted");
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

    // A sequence source of this test only: the global counter is shared with
    // every parallel test, so seeding leftovers ahead of it would not prove the
    // new attempt ever met them.
    const FIRST: u64 = 7_000_000;
    let pid = std::process::id();
    let leftovers: Vec<PathBuf> = (FIRST..FIRST + 8)
        .map(|sequence| staging_path_for(&path, pid, sequence))
        .collect();
    for leftover in &leftovers {
        std::fs::write(leftover, b"leftover of a dead process").expect("leftover");
    }

    let tried = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(FIRST));
    let counter = tried.clone();
    let staged = StagedCacheEntry::stage_with(
        &path,
        b"attachment".to_vec(),
        move || counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        || {},
    )
    .await
    .expect("stage past the leftovers");
    assert_eq!(
        tried.load(std::sync::atomic::Ordering::Relaxed),
        FIRST + 9,
        "every leftover name was tried and skipped before a free one"
    );
    assert_eq!(
        staged.staging_path(),
        staging_path_for(&path, pid, FIRST + 8)
    );
    staged.publish().await.expect("publish");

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

/// The rename is the commit point: when it fails, nothing is published under
/// the entry's name and the attempt's staging file is removed with the guard.
#[tokio::test]
async fn a_failed_commit_rename_leaves_neither_an_entry_nor_a_staging_file() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    // A non-empty directory under the destination name makes the rename fail
    // after staging succeeded.
    std::fs::create_dir_all(path.join("occupied")).expect("blocking directory");

    let staged = StagedCacheEntry::stage(&path, b"attachment".to_vec())
        .await
        .expect("stage");
    let staging = staged.staging_path().to_path_buf();
    assert!(staging.exists(), "staging succeeded");
    staged.publish().await.expect_err("the commit rename fails");

    assert!(
        !staging.exists(),
        "the failed commit removed its staging file"
    );
    assert!(staging_files(&root).is_empty());
    assert!(path.is_dir(), "the destination was never replaced");

    // The same through the one-call path a download uses.
    super::write_cache_entry_atomically(&path, b"attachment".to_vec())
        .await
        .expect_err("the commit rename fails");
    assert!(staging_files(&root).is_empty());
}

fn small_policy(budget_bytes: u64, min_residency: Duration) -> BudgetPolicy {
    BudgetPolicy {
        budget_bytes,
        min_residency,
        staging_stale_after: MEDIA_DOWNLOAD_STAGING_STALE_AFTER,
    }
}

fn set_mtime(path: &Path, modified: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("entry")
        .set_modified(modified)
        .expect("mtime");
}

/// Wait (bounded) until `root` fits `budget`.
async fn converges_within(root: &Path, budget: u64) -> bool {
    for _ in 0..200 {
        if total_bytes(root) <= budget {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// Review round 2 (media.rs:742): a burst left over budget by the residency
/// window is cleaned up by a later cache hit, not only by the next publish.
#[test]
fn a_cache_hit_converges_a_cache_left_over_budget_by_a_burst() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let first = root.join("room-a").join("first.bin");
    let second = root.join("room-a").join("second.bin");
    sparse_file(&first, 4 * MIB, SystemTime::now() - Duration::from_secs(1));
    sparse_file(&second, 4 * MIB, SystemTime::now());
    let policy = small_policy(4 * MIB, Duration::from_secs(3600));

    let report = enforce_budget(&root, Some(&second), policy).expect("pass");
    assert_eq!(report.bytes_after, 8 * MIB, "both entries are resident");
    assert!(is_over_budget(&root), "the root is recorded over budget");

    // The residency window ends for both; nothing new is downloaded. A hit on
    // `second` is what runs the pass.
    set_mtime(&first, SystemTime::now() - Duration::from_secs(7200));
    set_mtime(&second, SystemTime::now() - Duration::from_secs(7100));
    enforce_budget_on_touch_of_root(&root, &second);

    assert!(!first.exists(), "the aged entry was evicted on the hit");
    assert!(second.exists(), "the hit entry itself is kept");
    assert!(total_bytes(&root) <= 4 * MIB);
    assert!(!is_over_budget(&root), "the root is back within budget");

    // Under budget, a touch is a lookup only: nothing more is evicted.
    enforce_budget_on_touch_of_root(&root, &second);
    assert!(second.exists());
}

/// Review round 2 (media.rs:742): with no hit and no download at all, the
/// expiry of the residency window alone brings the cache back within budget.
#[tokio::test]
async fn residency_expiry_converges_a_cache_left_over_budget() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let first = root.join("room-a").join("first.bin");
    let second = root.join("room-a").join("second.bin");
    sparse_file(&first, 4 * MIB, SystemTime::now());
    sparse_file(&second, 4 * MIB, SystemTime::now());
    let policy = small_policy(4 * MIB, Duration::from_millis(300));

    let report = enforce_budget(&root, None, policy).expect("pass");
    assert_eq!(report.entries_evicted, 0, "both are inside the window");
    let expiry = report
        .next_residency_expiry
        .expect("the pass knows when the window ends");
    assert!(expiry <= Duration::from_millis(300));
    assert!(is_over_budget(&root));

    assert!(
        converges_within(&root, 4 * MIB).await,
        "the deferred pass evicted down to budget ({} bytes)",
        total_bytes(&root)
    );
    assert!(converges_within(&root, 4 * MIB).await);
    // The deferred pass records the root as within budget once it has run.
    for _ in 0..200 {
        if !is_over_budget(&root) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!is_over_budget(&root));
}

/// Review round 2 (media.rs:742): a cache held above budget only by a consumer
/// pin converges when that pin is released.
#[tokio::test]
async fn releasing_the_last_pin_converges_a_cache_held_over_budget() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let pinned = root.join("room-a").join("pinned.bin");
    let young = root.join("room-a").join("young.bin");
    sparse_file(
        &pinned,
        8 * MIB,
        SystemTime::now() - Duration::from_secs(7200),
    );
    sparse_file(&young, MIB, SystemTime::now());
    let policy = small_policy(4 * MIB, Duration::from_secs(3600));

    let pin = MediaCachePin::acquire(&pinned);
    let clone = pin.clone();
    let report = enforce_budget(&root, None, policy).expect("pass");
    assert_eq!(report.entries_evicted, 0, "the pinned entry is protected");
    assert!(pinned.exists());
    assert!(is_over_budget(&root));

    drop(pin);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(pinned.exists(), "a clone still holds the entry");

    drop(clone);
    assert!(
        converges_within(&root, 4 * MIB).await,
        "the pass ran when the last holder released ({} bytes)",
        total_bytes(&root)
    );
    assert!(!pinned.exists());
    assert!(young.exists(), "the young entry is still inside its window");
}

/// Review round 2 (relay.rs:809): a platform consumer (Save) leases the entry
/// before its dialog and keeps it through the copy; the row going away does not
/// release it. Releasing the lease makes it evictable again.
#[test]
fn a_consumer_lease_keeps_an_aged_entry_until_released() {
    let _lease_guard = crate::timeline::lease_registry_test_guard();
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let saved = root.join("room-a").join("saved.bin");
    sparse_file(
        &saved,
        8 * MIB,
        SystemTime::now() - Duration::from_secs(7200),
    );
    let policy = small_policy(4 * MIB, Duration::from_secs(3600));

    let lease = super::acquire_media_cache_lease_for_path(&saved, std::time::Instant::now())
        .expect("lease an existing entry");
    enforce_budget(&root, None, policy).expect("pass");
    assert!(saved.exists(), "a leased entry is not evicted");

    assert!(super::release_media_cache_lease(lease));
    assert!(
        !super::release_media_cache_lease(lease),
        "release is idempotent"
    );
    enforce_budget(&root, None, policy).expect("pass");
    assert!(!saved.exists(), "the released entry is evictable again");

    // A ref whose file is already gone yields no lease.
    assert_eq!(
        super::acquire_media_cache_lease_for_path(&saved, std::time::Instant::now()),
        None
    );
}

/// A lease whose release never arrives is bounded by its age cap.
#[test]
fn an_unreleased_lease_expires_after_its_age_cap() {
    let _lease_guard = crate::timeline::lease_registry_test_guard();
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let saved = root.join("room-a").join("saved.bin");
    sparse_file(&saved, MIB, aged(600));
    let start = std::time::Instant::now();

    let lease = super::acquire_media_cache_lease_for_path(&saved, start).expect("lease an entry");
    super::expire_lease_at(lease, start + super::MEDIA_CACHE_LEASE_MAX_AGE / 2);
    assert!(super::lease_is_held(lease));
    super::expire_lease_at(lease, start + super::MEDIA_CACHE_LEASE_MAX_AGE);
    assert!(!super::lease_is_held(lease), "the age cap released it");
}

/// A root left above budget only by a lease converges when that lease reaches
/// its age cap, without another hit or download, and records the expiry.
#[tokio::test]
async fn an_expired_lease_converges_a_cache_without_another_hit_or_download() {
    let _lease_guard = crate::timeline::lease_registry_test_guard_async().await;
    // The diagnostic assertion reads the process-wide ring.
    let _diagnostic_lock = koushi_diagnostics::test_support::lock_async().await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let saved = root.join("room-a").join("saved.bin");
    sparse_file(
        &saved,
        8 * MIB,
        SystemTime::now() - Duration::from_secs(7200),
    );
    let policy = small_policy(4 * MIB, Duration::from_secs(3600));

    // The root is already over budget (the entry was the one just published),
    // then a lease on it acquires just before its age cap.
    let report = enforce_budget(&root, Some(&saved), policy).expect("pass");
    assert_eq!(report.entries_evicted, 0);
    assert!(is_over_budget(&root));
    let start =
        std::time::Instant::now() - (super::MEDIA_CACHE_LEASE_MAX_AGE - Duration::from_millis(150));
    let lease = super::acquire_media_cache_lease_for_path(&saved, start).expect("lease an entry");
    assert!(saved.exists());

    assert!(
        converges_within(&root, 4 * MIB).await,
        "the deferred lease-expiry pass evicted the entry ({} bytes)",
        total_bytes(&root)
    );
    assert!(
        !saved.exists(),
        "the expired lease no longer protects the entry"
    );
    assert!(!is_over_budget(&root));
    assert!(
        !super::lease_is_held(lease),
        "the expiry sweep dropped the lease"
    );
    assert!(
        koushi_diagnostics::snapshot().records.iter().any(|record| {
            record.event.source == "core.media_download_cache"
                && record.event.stage == "lease_expired"
        }),
        "lease expiry records a diagnostic"
    );
}

/// A pass that ends within budget reports no pending residency expiry, and
/// one held by the window reports the time left on the youngest-protected entry.
#[test]
fn the_pass_reports_when_the_residency_window_next_frees_an_entry() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let now = SystemTime::now();
    sparse_file(
        &root.join("room-a").join("a.bin"),
        4 * MIB,
        now - Duration::from_secs(100),
    );
    sparse_file(
        &root.join("room-a").join("b.bin"),
        4 * MIB,
        now - Duration::from_secs(250),
    );

    let report = super::evict_managed_media_download_cache_at(
        &root,
        4 * MIB,
        None,
        now,
        Duration::from_secs(300),
        MEDIA_DOWNLOAD_STAGING_STALE_AFTER,
    )
    .expect("pass");
    assert_eq!(report.entries_evicted, 0);
    assert_eq!(report.next_residency_expiry, Some(Duration::from_secs(50)));
}

/// Review round 2 (media_cache_budget.rs:372): a download aborted while its
/// commit is in flight. The rename and the budget pass run in one blocking job
/// that owns the guard, so the abort cannot race the cleanup against the rename,
/// and a rename that wins is still followed by the pass: the entry is published
/// complete, the aged filler is evicted down to budget, and no staging remains.
#[test]
fn cancellation_at_publication_still_runs_the_budget_pass() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");
    let aged_filler = SystemTime::now() - Duration::from_secs(7200);
    for index in 0..4_u64 {
        sparse_file(
            &root.join("room-filler").join(format!("{index}.bin")),
            4 * MIB,
            aged_filler - Duration::from_secs(index),
        );
    }
    let policy = small_policy(4 * MIB, Duration::from_secs(3600));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let staged = StagedCacheEntry::stage(&path, b"published despite the abort".to_vec())
            .await
            .expect("stage");
        let staging = staged.staging_path().to_path_buf();

        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (blocker_started_tx, blocker_started_rx) = tokio::sync::oneshot::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = blocker_started_tx.send(());
            let _ = release_rx.recv();
        });
        blocker_started_rx.await.expect("blocker started");

        let (submitted_tx, submitted_rx) = tokio::sync::oneshot::channel::<()>();
        let job_root = root.clone();
        let task = tokio::spawn(async move {
            staged
                .publish_with(Some((job_root, policy)), move || {
                    let _ = submitted_tx.send(());
                })
                .await
                .expect("publish");
        });
        // The commit job is queued behind the blocker; abort the download now.
        submitted_rx.await.expect("commit job submitted");
        assert!(staging.exists() && !path.exists(), "nothing committed yet");
        task.abort();
        let _ = task.await;

        release_tx.send(()).expect("release");
        blocker.await.expect("blocker");
        tokio::task::spawn_blocking(|| {}).await.expect("drain");
    });
    drop(runtime);

    assert_eq!(
        std::fs::read(&path).expect("the commit completed"),
        b"published despite the abort"
    );
    assert!(staging_files(&root).is_empty(), "no staging is left behind");
    assert!(
        total_bytes(&root) <= 4 * MIB,
        "the pass ran after the aborted commit ({} bytes left)",
        total_bytes(&root)
    );
}

/// Stage B (#2605): a live external reader that renews on the 10-minute
/// heartbeat survives past its original 30-minute deadline; stopping renewal
/// expires it 30 minutes after the last accepted renewal.
#[test]
fn repro_2605_live_lease_expires_at_the_age_cap_without_renewal() {
    let _lease_guard = crate::timeline::lease_registry_test_guard();
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let saved = root.join("room-a").join("live-reader.bin");
    sparse_file(&saved, MIB, aged(600));
    let start = std::time::Instant::now();

    let lease =
        super::try_acquire_media_cache_lease_for_path(&saved, super::TEST_LEASE_EPOCH + 42, start)
            .expect("lease an entry");
    // Renew at 10 min and 20 min heartbeats; at 35 min it is still alive.
    super::renew_media_cache_lease_at(
        lease,
        super::TEST_LEASE_EPOCH + 42,
        start + super::MEDIA_CACHE_LEASE_RENEW_INTERVAL,
    )
    .expect("10 min renewal");
    super::renew_media_cache_lease_at(
        lease,
        super::TEST_LEASE_EPOCH + 42,
        start + super::MEDIA_CACHE_LEASE_RENEW_INTERVAL * 2,
    )
    .expect("20 min renewal");
    super::expire_lease_at(lease, start + Duration::from_secs(35 * 60));
    assert!(
        super::lease_is_held(lease),
        "renewed live reader survives past original 30-minute deadline"
    );
    // 30 minutes after the 20-minute renewal (= 50 min), inactivity expires it.
    super::expire_lease_at(
        lease,
        start + super::MEDIA_CACHE_LEASE_RENEW_INTERVAL * 2 + super::MEDIA_CACHE_LEASE_MAX_AGE,
    );
    assert!(
        !super::lease_is_held(lease),
        "inactivity expires the lease 30 minutes after the last accepted renewal"
    );
}

/// #2605 AC8: 64 live holds reject the 65th without evicting any; release one
/// and retry succeeds; one tick before expiry vs exact expiry; renewed reader
/// survives past original deadline; lost renewal expires; duplicate & foreign
/// releases; late acquisition after close; dialog cancel, copy failure,
/// disconnect, logout and shutdown; managed file readability during forced
/// budget pass and eviction eligibility after final release + residency window.
#[test]
fn ac8_lease_capacity_renewal_expiry_foreign_release_and_managed_file_readability() {
    use super::{
        LeaseRegistry, MEDIA_CACHE_LEASE_MAX_AGE, MEDIA_CACHE_LEASE_MAX_COUNT,
        MEDIA_CACHE_LEASE_RENEW_INTERVAL, MediaCacheLeaseError,
    };

    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let policy = small_policy(2 * MIB, Duration::from_secs(300));
    let t0 = std::time::Instant::now();

    let mut registry = LeaseRegistry::default();
    let mut paths = Vec::new();
    let mut leases = Vec::new();

    // 1. Acquire 64 live leases (session 10).
    for index in 0..MEDIA_CACHE_LEASE_MAX_COUNT {
        let p = root.join("room-a").join(format!("held-{index}.bin"));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("payload-{index}")).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(aged(600 + index as u64))
            .unwrap();
        let (res, expired) = registry.acquire_for_path(&p, 10, t0);
        assert!(expired.is_empty());
        let id = res.expect("first 64 live holds succeed");
        paths.push(p);
        leases.push(id);
    }
    assert_eq!(registry.len(), 64);

    // 2. 65th live acquisition fails with Capacity without evicting any of the 64.
    let extra = root.join("room-a").join("extra-65.bin");
    std::fs::write(&extra, b"extra-payload").unwrap();
    let (res65, _) = registry.acquire_for_path(&extra, 10, t0);
    assert_eq!(res65, Err(MediaCacheLeaseError::Capacity));
    for &id in &leases {
        assert!(registry.is_held(id), "all 64 existing leases preserved");
    }

    // 3. Foreign session release is rejected and preserves the lease; duplicate
    //    release of the owning session returns None on the second call.
    assert!(
        registry.release_for_session(leases[0], Some(999)).is_none(),
        "foreign session cannot release another session's lease"
    );
    assert!(registry.is_held(leases[0]));
    assert!(registry.release_for_session(leases[0], Some(10)).is_some());
    assert!(
        registry.release_for_session(leases[0], Some(10)).is_none(),
        "duplicate release is a no-op"
    );

    // 4. Retry 65th acquisition after releasing one succeeds.
    let (res_retry, _) = registry.acquire_for_path(&extra, 10, t0);
    let lease65 = res_retry.expect("retry succeeds once a slot freed");

    // 5. Managed file readability during a forced over-budget pass: lease[1]
    //    is oversized (> 2 MiB) and aged beyond residency, yet stays readable
    //    while leased, and becomes evictable after final release.
    let protected = root.join("room-a").join("readable-under-budget.bin");
    let content = vec![0x5Au8; 3 * MIB as usize];
    std::fs::write(&protected, &content).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&protected)
        .unwrap()
        .set_modified(aged(900))
        .unwrap();
    assert!(registry.release_for_session(lease65, Some(10)).is_some());
    let (res_prot, _) = registry.acquire_for_path(&protected, 10, t0);
    let lease_prot = res_prot.expect("lease protected file");
    enforce_budget(&root, None, policy).expect("forced over-budget pass");
    assert_eq!(
        std::fs::read(&protected).expect("managed file remains readable under forced budget pass"),
        content
    );

    // 6. Expiry boundaries: one tick before expiry stays held; renewal on
    //    10-min heartbeat survives past original 30-min deadline; lost renewal
    //    expires exactly at 30 min since last accepted renewal.
    let one_tick_before = t0 + MEDIA_CACHE_LEASE_MAX_AGE - Duration::from_nanos(1);
    assert!(registry.sweep_expired(one_tick_before).is_empty());
    assert!(registry.is_held(lease_prot));

    let renew_at = t0 + MEDIA_CACHE_LEASE_RENEW_INTERVAL;
    let (renew_res, _) = registry.renew(lease_prot, 10, renew_at);
    assert!(renew_res.is_ok());
    // Foreign session renewal is refused.
    let (foreign_renew, _) = registry.renew(lease_prot, 999, renew_at);
    assert_eq!(foreign_renew, Err(MediaCacheLeaseError::InvalidOrExpired));

    // At original 30-min deadline, unrenewed leases expire, renewed lease survives!
    let expired_at_30m = registry.sweep_expired(t0 + MEDIA_CACHE_LEASE_MAX_AGE);
    assert_eq!(
        expired_at_30m.len(),
        63,
        "63 unrenewed leases expired at 30 min"
    );
    drop(expired_at_30m);
    assert!(
        registry.is_held(lease_prot),
        "renewed reader survives past original 30-min deadline"
    );

    // Lost renewal: one tick before 30m after renew_at still held; exact 30m expires.
    let new_deadline = renew_at + MEDIA_CACHE_LEASE_MAX_AGE;
    assert!(
        registry
            .sweep_expired(new_deadline - Duration::from_nanos(1))
            .is_empty()
    );
    assert!(registry.is_held(lease_prot));
    let expired_renewed = registry.sweep_expired(new_deadline);
    assert_eq!(expired_renewed.len(), 1);
    drop(expired_renewed);
    assert!(!registry.is_held(lease_prot));

    // After final release (and aged beyond residency window), forced budget
    // pass evicts the file.
    enforce_budget(&root, None, policy).expect("eviction after release");
    assert!(
        !protected.exists(),
        "entry becomes eligible for eviction after final release and residency window"
    );

    // 7. Late acquisition after eviction/close fails with Missing.
    let (late_res, _) = registry.acquire_for_path(&protected, 10, new_deadline);
    assert_eq!(late_res, Err(MediaCacheLeaseError::Missing));

    // 8. Dialog cancel / copy failure (native save copy guard drops cleanly on
    //    copy failure so the entry is not leaked), plus disconnect / logout /
    //    shutdown releasing all leases of that session.
    let save_src = root.join("room-a").join("save-fail.bin");
    std::fs::write(&save_src, vec![0x33u8; 3 * MIB as usize]).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&save_src)
        .unwrap()
        .set_modified(aged(900))
        .unwrap();
    let (s1, _) = registry.acquire_for_path(&save_src, 20, new_deadline);
    let lease_dialog = s1.expect("dialog hold");
    // Dialog cancel releases hold.
    assert!(
        registry
            .release_for_session(lease_dialog, Some(20))
            .is_some()
    );
    // Copy failure through save_downloaded_media (destination parent is a file).
    let bad_dest_parent = data_dir.path().join("not-a-dir");
    std::fs::write(&bad_dest_parent, b"blocker").unwrap();
    struct StdFs;
    impl crate::media_save::MediaSaveFilesystem for StdFs {
        fn canonicalize(&self, p: &Path) -> Result<PathBuf, crate::media_save::MediaSaveIoError> {
            std::fs::canonicalize(p).map_err(|_| crate::media_save::MediaSaveIoError::Other)
        }
        fn create_dir_all(&self, p: &Path) -> Result<(), crate::media_save::MediaSaveIoError> {
            std::fs::create_dir_all(p).map_err(|_| crate::media_save::MediaSaveIoError::Other)
        }
        fn copy(&self, src: &Path, dst: &Path) -> Result<(), crate::media_save::MediaSaveIoError> {
            std::fs::copy(src, dst)
                .map(|_| ())
                .map_err(|_| crate::media_save::MediaSaveIoError::Other)
        }
    }
    assert!(
        crate::save_downloaded_media(&StdFs, &root, &save_src, &bad_dest_parent.join("child.bin"),)
            .is_err()
    );
    // Neither copy failure nor dialog cancel leaked a pin: budget pass evicts.
    enforce_budget(&root, None, policy).expect("evict after copy failure");
    assert!(!save_src.exists());

    // Disconnect / logout / shutdown releases every session lease cleanly.
    let session_file = root.join("room-a").join("session-held.bin");
    std::fs::write(&session_file, b"session").unwrap();
    let (a, _) = registry.acquire_for_path(&session_file, 30, new_deadline);
    let (b, _) = registry.acquire_for_path(&session_file, 30, new_deadline);
    let (other_sess, _) = registry.acquire_for_path(&session_file, 31, new_deadline);
    let _ = (a.unwrap(), b.unwrap());
    let other_id = other_sess.unwrap();
    let dropped_30 = registry.release_session(30);
    assert_eq!(
        dropped_30.len(),
        2,
        "disconnect/logout drops session 30 leases"
    );
    drop(dropped_30);
    assert!(registry.is_held(other_id), "other session preserved");
    let dropped_31 = registry.release_session(31);
    assert_eq!(dropped_31.len(), 1, "shutdown drops remaining session");
    drop(dropped_31);
    assert_eq!(registry.len(), 0);
}

/// #2605 stage-0 contract: the unpinned disk target, the minimum residency
/// and the platform lease bounds the frozen table quotes.
#[test]
fn repro_2605_disk_target_residency_and_lease_caps_are_the_frozen_values() {
    assert_eq!(super::MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES, 512 * 1024 * 1024);
    assert_eq!(
        super::MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY,
        Duration::from_secs(300)
    );
    assert_eq!(super::MEDIA_CACHE_LEASE_MAX_COUNT, 64);
    assert_eq!(
        super::MEDIA_CACHE_LEASE_MAX_AGE,
        Duration::from_secs(30 * 60)
    );
    assert_eq!(
        super::MEDIA_CACHE_LEASE_RENEW_INTERVAL,
        Duration::from_secs(10 * 60)
    );
}

/// #2605 F1: retiring a session epoch releases its leases and fences it, so an
/// acquisition that still carries the retired epoch is refused under the same
/// lock as the sweep; other epochs, and the placeholder epoch 0, stay usable.
#[test]
fn retired_session_epoch_refuses_later_acquisition() {
    use super::{LeaseRegistry, MediaCacheLeaseError};

    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("held.bin");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"payload").unwrap();
    let t0 = std::time::Instant::now();
    let mut registry = LeaseRegistry::default();

    let (held, _) = registry.acquire_for_path(&path, 21, t0);
    let held = held.expect("live epoch acquires");
    assert_eq!(registry.retire_session(21).len(), 1);
    assert!(!registry.is_held(held));

    let (late, _) = registry.acquire_for_path(&path, 21, t0);
    assert_eq!(late, Err(MediaCacheLeaseError::InvalidOrExpired));
    assert_eq!(
        registry.len(),
        0,
        "a retired epoch cannot re-enter the table"
    );

    let (other, _) = registry.acquire_for_path(&path, 22, t0);
    assert!(other.is_ok(), "another epoch is unaffected");
    registry.retire_session(0);
    let (zero, _) = registry.acquire_for_path(&path, 0, t0);
    assert!(zero.is_ok(), "epoch 0 is never fenced");
}

/// #2605 F1: the fence holds for every epoch retired within the memory bound
/// even when retirements arrive fully out of order. Every epoch here is
/// retired in descending order, so each one is the smallest value in the set
/// when it is retired; once the set is full, a value-ordered eviction would
/// drop the epoch it just fenced, and a snapshot published after it could
/// still carry that epoch unfenced.
#[test]
fn out_of_order_retirements_keep_every_recent_fence() {
    use super::{LeaseRegistry, MediaCacheLeaseError, RETIRED_EPOCH_MEMORY};

    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let path = root.join("room-a").join("held.bin");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"payload").unwrap();
    let t0 = std::time::Instant::now();
    let mut registry = LeaseRegistry::default();

    let total = 2 * RETIRED_EPOCH_MEMORY as u64;
    let retired: Vec<u64> = (1..=total).rev().collect();
    for (index, &epoch) in retired.iter().enumerate() {
        registry.retire_session(epoch);
        let (late, _) = registry.acquire_for_path(&path, epoch, t0);
        assert_eq!(
            late,
            Err(MediaCacheLeaseError::InvalidOrExpired),
            "retirement #{index} (epoch {epoch}) is fenced right after it retires"
        );
    }
    let recent = &retired[retired.len() - RETIRED_EPOCH_MEMORY..];
    for &epoch in recent {
        let (late, _) = registry.acquire_for_path(&path, epoch, t0);
        assert_eq!(
            late,
            Err(MediaCacheLeaseError::InvalidOrExpired),
            "epoch {epoch} is among the last {RETIRED_EPOCH_MEMORY} retirements"
        );
    }
    assert_eq!(registry.len(), 0, "no retired epoch re-entered the table");

    // The least recently retired epoch is the one forgotten, whatever its value.
    let (forgotten, _) = registry.acquire_for_path(&path, total, t0);
    assert!(forgotten.is_ok(), "the first retirement aged out of memory");
}
