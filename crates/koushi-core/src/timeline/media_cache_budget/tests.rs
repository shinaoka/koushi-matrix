use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{
    MediaDownloadCacheStats, cache_stats, evict_after_download, evict_managed_media_download_cache,
    record_cache_hit, record_cache_miss, reset_cache_stats,
};

const MIB: u64 = 1024 * 1024;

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

#[test]
fn evicts_oldest_entries_until_the_byte_budget_fits() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let now = SystemTime::now();
    for (index, age) in [300_u64, 200, 100, 10].into_iter().enumerate() {
        sparse_file(
            &root.join("room-a").join(format!("entry-{index}.bin")),
            4 * MIB,
            now - Duration::from_secs(age),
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
    let now = SystemTime::now();
    // The just-written entry is the oldest by mtime, as a cached re-download of
    // an old attachment is; it still must survive its own download.
    let keep = root.join("room-a").join("kept.bin");
    sparse_file(&keep, 4 * MIB, now - Duration::from_secs(600));
    sparse_file(
        &root.join("room-a").join("newer.bin"),
        4 * MIB,
        now - Duration::from_secs(60),
    );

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
    sparse_file(
        &root.join("room-b").join("small.bin"),
        MIB,
        SystemTime::now() - Duration::from_secs(60),
    );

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
    let now = SystemTime::now();
    for index in 0..400_u64 {
        sparse_file(
            &root
                .join(format!("room-{}", index % 8))
                .join(format!("{index}.bin")),
            4 * MIB,
            now - Duration::from_secs(400 - index),
        );
    }

    let report = evict_managed_media_download_cache(&root, 64 * MIB, None).expect("eviction");

    assert_eq!(report.entries, 400);
    assert_eq!(report.bytes, 1600 * MIB);
    assert_eq!(report.bytes_after, 64 * MIB);
    assert_eq!(report.entries_evicted, 384);
    assert_eq!(total_bytes(&root), 64 * MIB);
}

/// The per-account budget the download path enforces is the documented
/// constant: 10 sparse 64 MiB entries (640 MiB) shrink to the 512 MiB budget.
#[test]
fn the_account_budget_bounds_freshly_written_entries() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let now = SystemTime::now();
    for index in 0..10_u64 {
        sparse_file(
            &root.join("room-a").join(format!("{index}.bin")),
            64 * MIB,
            now - Duration::from_secs(100 - index),
        );
    }
    let keep = root.join("room-a").join("9.bin");

    evict_after_download(data_dir.path(), &keep);

    assert!(total_bytes(&root) <= super::MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES);
    assert!(keep.exists());
}

#[test]
fn concurrent_downloads_share_one_budget_pass() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let now = SystemTime::now();
    for index in 0..32_u64 {
        sparse_file(
            &root
                .join(format!("room-{}", index % 4))
                .join(format!("{index}.bin")),
            8 * MIB,
            now - Duration::from_secs(32 - index),
        );
    }
    let data_dir = data_dir.path().to_path_buf();
    let handles: Vec<_> = (0..4)
        .map(|worker| {
            let data_dir = data_dir.clone();
            std::thread::spawn(move || {
                let keep = cache_dir(&data_dir)
                    .join(format!("room-{}", worker % 4))
                    .join("31.bin");
                evict_after_download(&data_dir, &keep);
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("eviction worker");
    }

    // 32 * 8 = 256 MiB, under the 512 MiB account budget: every pass is a
    // no-op and the directory stays whole.
    assert_eq!(total_bytes(&root), 256 * MIB);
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
    let path = cache_dir(data_dir.path()).join("room-a").join("entry.bin");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("room dir");

    super::write_cache_entry_atomically(&path, b"attachment")
        .await
        .expect("atomic write");

    assert_eq!(std::fs::read(&path).expect("entry"), b"attachment");
    assert!(
        !super::temporary_cache_path(&path).exists(),
        "the .part file is renamed away"
    );
}

/// A cancelled or failed write leaves neither a servable entry nor a temp file:
/// a truncated entry under the real name would be served as a cache hit forever.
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
    assert!(!super::temporary_cache_path(&path).exists());
}

/// Headless byte-budget evidence for the #2509 report: peak cache bytes before
/// the pass, bytes after it, wall time and the per-kind accounting. Run with
/// `--nocapture` to read the tokens.
#[test]
fn reports_byte_budget_evidence() {
    let data_dir = tempfile::tempdir().expect("data dir");
    let root = cache_dir(data_dir.path());
    let now = SystemTime::now();
    for index in 0..256_u64 {
        sparse_file(
            &root
                .join(format!("room-{}", index % 16))
                .join(format!("{index}.bin")),
            4 * MIB,
            now - Duration::from_secs(256 - index),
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
