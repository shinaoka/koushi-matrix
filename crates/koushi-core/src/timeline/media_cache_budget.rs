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
//! Two classes of entries are never evicted:
//!
//! * **the entry a download just published**, and any entry younger than
//!   [`MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY`]. A `source_ref` handed to the
//!   renderer has to keep resolving while the row, the player or a `Save`
//!   dialog holds it, and the session `Arc` does not pin the file. The budget is
//!   therefore a best-effort *post-write target* over entries that have been
//!   resident long enough, not a hard peak-byte guarantee: a burst of downloads
//!   can leave the directory above budget for one residency window.
//! * **an entry a consumer holds** ([`MediaCachePin`]). A download hands its
//!   `source_ref` out with a pin taken *before* the cache-hit check, and the
//!   pass decides and removes each candidate under the pin registry lock, so a
//!   hit on an entry older than the residency window is never the victim of
//!   another download's pass between handoff and the consumer opening it. The
//!   timeline actor holds the pin while the event is resident (the row, its
//!   player or `Save` can still resolve the ref) and the direct-attachment
//!   caller holds it inside the [`FetchedAttachment`](crate::FetchedAttachment)
//!   it receives.
//! * **staging files** (`*.part`). Each write attempt stages into its own
//!   uniquely named file and publishes with a rename, so two attempts for the
//!   same destination never share a staging path; a staging file left behind by
//!   a killed process is removed once it is older than
//!   [`MEDIA_DOWNLOAD_STAGING_STALE_AFTER`].

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

/// Per-account byte budget for the managed media download cache.
///
/// Sized from the #2505 attribution: the `media` phase of the #2505 workload
/// holds `16.00 MiB` of video plus `6` images (well under `1 MiB` each), and the
/// `#2503` long-session rooms that showed the growth are text-and-image rooms.
/// `512 MiB` keeps a session's worth of viewed attachments resident while it
/// bounds the directory an 8–24 h mixed run can accumulate.
pub(super) const MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// How long a published entry is exempt from eviction.
///
/// This is what keeps a `source_ref` that was just handed to the renderer — or
/// that a player or `Save` dialog is still reading — resolvable while newer
/// media pushes the directory over budget. An entry older than this is evictable
/// again, so the exemption costs at most one residency window of over-budget
/// bytes per burst of downloads.
pub(super) const MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY: Duration = Duration::from_secs(300);

/// Age at which a `*.part` file is an orphan from a process that died mid-write.
///
/// Far longer than any real write (the bytes come from an in-memory buffer), so
/// an attempt that is still staging is never collected.
pub(super) const MEDIA_DOWNLOAD_STAGING_STALE_AFTER: Duration = Duration::from_secs(3600);

const STAGING_SUFFIX: &str = ".part";

/// Serialises budget enforcement so concurrent downloads cannot each evict
/// against a stale scan of the directory.
static EVICTION_LOCK: Mutex<()> = Mutex::new(());

/// Distinguishes the staging files of concurrent attempts in one process.
static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Cache entries a consumer currently holds, with their holder count.
///
/// Eviction checks and removes each candidate while holding this lock, and
/// [`MediaCachePin::acquire`] takes it to register a holder, so a pin is either
/// registered before the pass looks at that entry (the pass skips it) or after
/// the entry is gone (the caller's existence check then misses and re-downloads).
static PINNED_ENTRIES: Mutex<Option<HashMap<PathBuf, usize>>> = Mutex::new(None);

fn pinned_entries() -> std::sync::MutexGuard<'static, Option<HashMap<PathBuf, usize>>> {
    PINNED_ENTRIES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

/// A consumer's hold on one managed cache entry: while any clone of it is
/// alive, no budget pass evicts that file.
///
/// Acquire it **before** checking that the entry exists and hand it out with
/// the `source_ref`; drop it when the consumer is done with the file. Clones
/// share one hold.
#[derive(Clone)]
pub(crate) struct MediaCachePin(Arc<PinnedPath>);

struct PinnedPath(PathBuf);

impl MediaCachePin {
    pub(super) fn acquire(path: &Path) -> Self {
        let mut pinned = pinned_entries();
        *pinned
            .get_or_insert_with(HashMap::new)
            .entry(path.to_path_buf())
            .or_insert(0) += 1;
        Self(Arc::new(PinnedPath(path.to_path_buf())))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0.0
    }
}

impl Drop for PinnedPath {
    fn drop(&mut self) {
        let mut pinned = pinned_entries();
        if let Some(map) = pinned.as_mut()
            && let Some(count) = map.get_mut(&self.0)
        {
            *count -= 1;
            if *count == 0 {
                map.remove(&self.0);
            }
        }
    }
}

impl std::fmt::Debug for MediaCachePin {
    // The path is private account data; only the fact of the hold is shown.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MediaCachePin(..)")
    }
}

/// A pin is a lifetime, not part of the value it travels with.
impl PartialEq for MediaCachePin {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for MediaCachePin {}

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
    /// Entries inside the residency window, the publishing entry, or an entry a
    /// consumer holds ([`MediaCachePin`]) that the pass refused to evict.
    pub entries_protected: usize,
    /// Orphaned staging files removed by the pass.
    pub staging_removed: usize,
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

/// Enforce the budget on `<data_dir>/media-downloads` after a download published
/// `keep`.
///
/// Errors are reported, not propagated: a failed eviction must not turn a
/// successful download into a failure. The next download retries the pass.
pub(super) fn evict_after_download(data_dir: &Path, keep: &Path) {
    let root = data_dir.join("media-downloads");
    let _guard = EVICTION_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    match evict_managed_media_download_cache(&root, MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES, Some(keep)) {
        Ok(report) => {
            // A pass that removed something is reported, and so is one that
            // ended over budget because everything left was protected
            // (residency window, the publishing entry or a consumer pin): the
            // directory is then above its target and the event says so.
            let over_budget = report.bytes_after > MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES;
            if report.entries_evicted > 0 || report.staging_removed > 0 || over_budget {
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
                    .field(DiagnosticField::count("bytes_after", report.bytes_after))
                    .field(DiagnosticField::count(
                        "over_budget",
                        u64::from(over_budget),
                    ))
                    .field(DiagnosticField::count(
                        "budget_bytes",
                        MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES,
                    ))
                    .field(DiagnosticField::count(
                        "entries_protected",
                        report.entries_protected as u64,
                    ))
                    .field(DiagnosticField::count(
                        "staging_removed",
                        report.staging_removed as u64,
                    ))
                    .field(DiagnosticField::count(
                        "min_residency_seconds",
                        MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY.as_secs(),
                    ))
                    .field(DiagnosticField::count("cache_hits", stats.hits))
                    .field(DiagnosticField::count("cache_misses", stats.misses))
                    .field(DiagnosticField::count(
                        "cache_hit_rate_percent",
                        stats.hit_rate_percent().unwrap_or(0),
                    ))
                    .field(DiagnosticField::count("evictions_total", stats.evictions))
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

/// The staging file one write attempt owns.
///
/// The name is unique per attempt (`<entry>.<pid>-<sequence>.part`), so two
/// attempts for the same destination never write through one another: each
/// stages its own bytes and the rename publishes a complete file. A staging file
/// is never served as a cache hit, and dropping the guard without a successful
/// publish removes it, which is what covers a cancelled task.
pub(super) struct StagedCacheEntry {
    staging: PathBuf,
    destination: PathBuf,
    published: bool,
}

/// How many staging names one attempt tries before giving up: a name is skipped
/// only when a file already holds it (a leftover of a dead process whose PID
/// this process reused).
const STAGING_NAME_ATTEMPTS: u32 = 64;

impl StagedCacheEntry {
    /// Stage `bytes` in a staging file only this attempt created.
    ///
    /// The file is created with `create_new` (never opened over a leftover), and
    /// the create, the write and — on any failure — the cleanup all run inside
    /// one blocking job. That job owns the staging file until it returns: if the
    /// calling task is cancelled while the job is still queued or running, the
    /// job still finishes, and its result (this guard) is dropped by the runtime,
    /// which removes the file. Cleanup can therefore never run before the file
    /// exists and leave the write to create an orphan afterwards.
    pub(super) async fn stage(destination: &Path, bytes: &[u8]) -> io::Result<Self> {
        let destination = destination.to_path_buf();
        let bytes = bytes.to_vec();
        crate::executor::spawn_blocking(move || Self::stage_blocking(destination, &bytes))
            .await
            .map_err(io::Error::other)?
    }

    fn stage_blocking(destination: PathBuf, bytes: &[u8]) -> io::Result<Self> {
        use std::io::Write;
        let mut last_collision = None;
        for _ in 0..STAGING_NAME_ATTEMPTS {
            let sequence = STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let staging = staging_path_for(&destination, std::process::id(), sequence);
            let mut file = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging)
            {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    last_collision = Some(error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            // From here on the guard owns the file: any error below drops it,
            // which removes exactly the file this attempt created.
            let entry = Self {
                staging,
                destination,
                published: false,
            };
            file.write_all(bytes)?;
            return Ok(entry);
        }
        Err(last_collision.unwrap_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists)))
    }

    pub(super) async fn publish(&mut self) -> io::Result<()> {
        tokio::fs::rename(&self.staging, &self.destination).await?;
        self.published = true;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn staging_path(&self) -> &Path {
        &self.staging
    }
}

impl Drop for StagedCacheEntry {
    fn drop(&mut self) {
        if !self.published {
            // Best-effort and synchronous: this also runs when a cancelled task
            // drops the future, where awaiting is no longer possible. The file
            // exists by construction (the guard is built only after
            // `create_new` succeeded), so this never races its own creation.
            let _ = std::fs::remove_file(&self.staging);
        }
    }
}

/// The staging path one attempt owns. Unique per `(destination, process,
/// sequence)` so overlapping attempts never share it.
pub(super) fn staging_path_for(destination: &Path, process_id: u32, sequence: u64) -> PathBuf {
    let mut name = destination.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{process_id}-{sequence}{STAGING_SUFFIX}"));
    destination.with_file_name(name)
}

fn is_staging_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(STAGING_SUFFIX))
}

/// Publish a cache entry by staging its bytes in a file only this attempt owns
/// and renaming it into place.
///
/// A cancelled or failed download must not leave a truncated file under the
/// entry's name: a later request reads any non-empty file there as a cache hit,
/// so a partial write would serve half an attachment forever.
pub(super) async fn write_cache_entry_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut staged = StagedCacheEntry::stage(path, bytes).await?;
    staged.publish().await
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

/// Delete the oldest evictable cache entries under `root` until the directory
/// fits `budget_bytes`.
///
/// `keep` (the entry a download just published) is never evicted by the pass
/// that wrote it, and neither is any entry younger than
/// [`MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY`] or any entry a consumer holds a
/// [`MediaCachePin`] on. Staging files are never evicted as
/// entries; one older than [`MEDIA_DOWNLOAD_STAGING_STALE_AFTER`] is an orphan
/// and is removed.
pub(super) fn evict_managed_media_download_cache(
    root: &Path,
    budget_bytes: u64,
    keep: Option<&Path>,
) -> io::Result<MediaDownloadCacheEviction> {
    evict_managed_media_download_cache_at(
        root,
        budget_bytes,
        keep,
        SystemTime::now(),
        MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY,
        MEDIA_DOWNLOAD_STAGING_STALE_AFTER,
    )
}

/// [`evict_managed_media_download_cache`] with the clock and both windows given
/// explicitly, so a test can place entries either side of a boundary.
fn evict_managed_media_download_cache_at(
    root: &Path,
    budget_bytes: u64,
    keep: Option<&Path>,
    now: SystemTime,
    min_residency: Duration,
    staging_stale_after: Duration,
) -> io::Result<MediaDownloadCacheEviction> {
    let (entries, staging) = scan_cache_entries(root)?;
    let mut report = MediaDownloadCacheEviction {
        entries: entries.len(),
        bytes: entries.iter().map(|entry| entry.bytes).sum(),
        ..MediaDownloadCacheEviction::default()
    };
    report.bytes_after = report.bytes;

    // Orphaned staging files are dead bytes from a process that died mid-write;
    // they are removed first and are never budget candidates or budgeted bytes.
    // A staging file inside the window belongs to an attempt that may still be
    // writing, so the pass leaves it alone.
    for entry in staging {
        let age = now.duration_since(entry.modified).unwrap_or_default();
        if age < staging_stale_after {
            continue;
        }
        match std::fs::remove_file(&entry.path) {
            Ok(()) => report.staging_removed += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }

    if report.bytes <= budget_bytes {
        return Ok(report);
    }

    let protected = |entry: &CacheEntry| {
        keep == Some(entry.path.as_path())
            || now.duration_since(entry.modified).unwrap_or_default() < min_residency
    };
    let mut candidates: Vec<&CacheEntry> =
        entries.iter().filter(|entry| !protected(entry)).collect();
    report.entries_protected = entries.len() - candidates.len();
    candidates.sort_by(|left, right| {
        left.modified
            .cmp(&right.modified)
            .then_with(|| left.path.cmp(&right.path))
    });

    for entry in candidates {
        if report.bytes_after <= budget_bytes {
            break;
        }
        // Decide and remove under the pin lock: a consumer that pins this entry
        // concurrently either is seen here or finds the file already gone.
        let pinned = pinned_entries();
        if pinned
            .as_ref()
            .is_some_and(|map| map.contains_key(&entry.path))
        {
            report.entries_protected += 1;
            continue;
        }
        let removed = std::fs::remove_file(&entry.path);
        drop(pinned);
        match removed {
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

/// Published entries and staging files under `root`, from directory metadata
/// only.
fn scan_cache_entries(root: &Path) -> io::Result<(Vec<CacheEntry>, Vec<CacheEntry>)> {
    let mut entries = Vec::new();
    let mut staging = Vec::new();
    let rooms = match std::fs::read_dir(root) {
        Ok(rooms) => rooms,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((entries, staging)),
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
            let entry = CacheEntry {
                path: file.path(),
                bytes: metadata.len(),
                modified: metadata.modified().unwrap_or(UNIX_EPOCH),
            };
            if is_staging_path(&entry.path) {
                staging.push(entry);
            } else {
                entries.push(entry);
            }
        }
    }
    Ok((entries, staging))
}

#[cfg(test)]
mod tests;
