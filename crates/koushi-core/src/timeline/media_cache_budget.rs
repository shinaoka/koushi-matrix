//! Byte budget for the account's managed `media-downloads/` cache (#2509).
//!
//! `TimelineActor::download_media_for` writes every downloaded attachment into
//! `<account data dir>/media-downloads/<room hash>/<event hash>.<ext>`. Before
//! this module the directory was write-only: an 8–24 h session that keeps
//! opening new media grew the cache by the size of every attachment it ever
//! showed and never released one (#2509 inventory: measured `16.00 MiB` MP4 plus
//! `6` images in the #2506 `media` phase, unbounded with session length).
//!
//! The eviction rule is measured byte usage, not an entry count: the cache is a
//! re-downloadable copy of server-side bytes, so the bound is a byte budget and
//! the oldest entries give way first. The scan reads directory metadata only —
//! no file content — so enforcing the budget never allocates attachment bytes.
//!
//! The file a download just wrote is never evicted by that same download: a
//! single attachment larger than the whole budget stays until newer media
//! displaces it.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

/// Per-account byte budget for the managed media download cache.
///
/// Sized from the #2505 attribution: the `media` phase of the #2505 workload
/// holds `16.00 MiB` of video plus `6` images (well under `1 MiB` each), and the
/// `#2503` long-session rooms that showed the growth are text-and-image rooms.
/// `512 MiB` keeps a session's worth of viewed attachments resident while it
/// bounds the directory an 8–24 h mixed run can accumulate.
pub(super) const MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// Serialises budget enforcement so concurrent downloads cannot each evict
/// against a stale scan of the directory.
static EVICTION_LOCK: Mutex<()> = Mutex::new(());

static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);

/// Managed media download cache counters for a headless hit-rate read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MediaDownloadCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub evicted_bytes: u64,
}

impl MediaDownloadCacheStats {
    pub fn requests(self) -> u64 {
        self.hits + self.misses
    }

    /// Hit rate in percent, or `None` before the first request.
    pub fn hit_rate_percent(self) -> Option<u64> {
        let requests = self.requests();
        if requests == 0 {
            return None;
        }
        Some(self.hits.saturating_mul(100) / requests)
    }
}

/// Result of one budget enforcement pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct MediaDownloadCacheEviction {
    pub entries: usize,
    pub bytes: u64,
    pub entries_evicted: usize,
    pub bytes_evicted: u64,
    pub bytes_after: u64,
}

pub(super) fn record_cache_hit() {
    CACHE_HITS.fetch_add(1, Ordering::Relaxed);
}

pub(super) fn record_cache_miss() {
    CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
}

pub fn cache_stats() -> MediaDownloadCacheStats {
    MediaDownloadCacheStats {
        hits: CACHE_HITS.load(Ordering::Relaxed),
        misses: CACHE_MISSES.load(Ordering::Relaxed),
        evictions: EVICTIONS.load(Ordering::Relaxed),
        evicted_bytes: EVICTED_BYTES.load(Ordering::Relaxed),
    }
}

static EVICTIONS: AtomicU64 = AtomicU64::new(0);
static EVICTED_BYTES: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
pub(super) fn reset_cache_stats() {
    CACHE_HITS.store(0, Ordering::Relaxed);
    CACHE_MISSES.store(0, Ordering::Relaxed);
    EVICTIONS.store(0, Ordering::Relaxed);
    EVICTED_BYTES.store(0, Ordering::Relaxed);
}

/// Enforce the budget on `<data_dir>/media-downloads` after `keep` was written.
///
/// Errors are reported, not propagated: a failed eviction must not turn a
/// successful download into a failure. The next download retries the pass.
pub(super) fn evict_after_download(data_dir: &Path, keep: &Path) {
    let root = data_dir.join("media-downloads");
    let _guard = EVICTION_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    match evict_managed_media_download_cache(&root, MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES, Some(keep)) {
        Ok(report) => {
            if report.entries_evicted > 0 {
                EVICTIONS.fetch_add(report.entries_evicted as u64, Ordering::Relaxed);
                EVICTED_BYTES.fetch_add(report.bytes_evicted, Ordering::Relaxed);
                let stats = cache_stats();
                koushi_diagnostics::record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Info,
                        "core.media_download_cache",
                        "evict",
                    )
                    .field(DiagnosticField::count("entries", report.entries as u64))
                    .field(DiagnosticField::count("bytes", report.bytes))
                    .field(DiagnosticField::count(
                        "entries_evicted",
                        report.entries_evicted as u64,
                    ))
                    .field(DiagnosticField::count(
                        "bytes_evicted",
                        report.bytes_evicted,
                    ))
                    .field(DiagnosticField::count(
                        "bytes_after",
                        report.bytes_after,
                    ))
                    .field(DiagnosticField::count(
                        "budget_bytes",
                        MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES,
                    ))
                    .field(DiagnosticField::count("cache_hits", stats.hits))
                    .field(DiagnosticField::count("cache_misses", stats.misses))
                    .field(DiagnosticField::count(
                        "cache_hit_rate_percent",
                        stats.hit_rate_percent().unwrap_or(0),
                    ))
                    .field(DiagnosticField::count(
                        "evictions_total",
                        stats.evictions,
                    ))
                    .field(DiagnosticField::count(
                        "evicted_bytes_total",
                        stats.evicted_bytes,
                    )),
                );
            }
        }
        Err(error) => {
            koushi_diagnostics::record(
                DiagnosticEvent::new(DiagnosticLevel::Warn, "core.media_download_cache", "error")
                    .field(DiagnosticField::token(
                        "reason",
                        media_cache_eviction_error_token(&error),
                    )),
            );
        }
    }
}

/// Path the entry is written to before the rename that publishes it.
pub(super) fn temporary_cache_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    path.with_file_name(name)
}

/// Publish a cache entry by writing a sibling `.part` file and renaming it into
/// place.
///
/// A cancelled or failed download must not leave a truncated file under the
/// entry's name: a later request reads any non-empty file there as a cache hit,
/// so a partial write would serve half an attachment forever. A `.part` file is
/// never a cache hit and is deleted on failure.
pub(super) async fn write_cache_entry_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = temporary_cache_path(path);
    if let Err(error) = tokio::fs::write(&temporary, bytes).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(error);
    }
    if let Err(error) = tokio::fs::rename(&temporary, path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(error);
    }
    Ok(())
}

fn media_cache_eviction_error_token(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::NotFound => "not_found",
        io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "io",
    }
}

struct CacheEntry {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

/// Delete the oldest cache entries under `root` until the directory fits
/// `budget_bytes`. `keep` (the entry a download just wrote) is never evicted by
/// the pass that wrote it.
pub(super) fn evict_managed_media_download_cache(
    root: &Path,
    budget_bytes: u64,
    keep: Option<&Path>,
) -> io::Result<MediaDownloadCacheEviction> {
    let entries = scan_cache_entries(root)?;
    let mut report = MediaDownloadCacheEviction {
        entries: entries.len(),
        bytes: entries.iter().map(|entry| entry.bytes).sum(),
        ..MediaDownloadCacheEviction::default()
    };
    report.bytes_after = report.bytes;
    if report.bytes <= budget_bytes {
        return Ok(report);
    }

    let mut candidates: Vec<&CacheEntry> = entries
        .iter()
        .filter(|entry| keep != Some(entry.path.as_path()))
        .collect();
    candidates.sort_by(|left, right| {
        left.modified
            .cmp(&right.modified)
            .then_with(|| left.path.cmp(&right.path))
    });

    for entry in candidates {
        if report.bytes_after <= budget_bytes {
            break;
        }
        match std::fs::remove_file(&entry.path) {
            Ok(()) => {
                report.entries_evicted += 1;
                report.bytes_evicted += entry.bytes;
                report.bytes_after = report.bytes_after.saturating_sub(entry.bytes);
            }
            // A concurrent removal is not a failure: the bytes are gone.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                report.bytes_after = report.bytes_after.saturating_sub(entry.bytes);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(report)
}

fn scan_cache_entries(root: &Path) -> io::Result<Vec<CacheEntry>> {
    let mut entries = Vec::new();
    let rooms = match std::fs::read_dir(root) {
        Ok(rooms) => rooms,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(entries),
        Err(error) => return Err(error),
    };
    for room in rooms {
        let room = room?;
        if !room.file_type()?.is_dir() {
            continue;
        }
        let files = match std::fs::read_dir(room.path()) {
            Ok(files) => files,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for file in files {
            let file = file?;
            let metadata = match file.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if !metadata.is_file() {
                continue;
            }
            entries.push(CacheEntry {
                path: file.path(),
                bytes: metadata.len(),
                modified: metadata.modified().unwrap_or(UNIX_EPOCH),
            });
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests;
