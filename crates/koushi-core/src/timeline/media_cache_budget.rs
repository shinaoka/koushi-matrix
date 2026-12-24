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
//!   display service holds it through the last grant. A player, viewer or
//!   save takes its own lease, and the direct-attachment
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

/// Suffix of the record kept beside an entry whose original fetch is confirmed
/// (#2674). It is not a budget entry: it lives and goes with its entry.
const CONFIRMATION_SUFFIX: &str = ".confirmed";

pub(super) fn confirmation_path(entry: &Path) -> PathBuf {
    let mut path = entry.as_os_str().to_owned();
    path.push(CONFIRMATION_SUFFIX);
    PathBuf::from(path)
}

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
    pub(crate) fn acquire(path: &Path) -> Self {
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
        let released = {
            let mut pinned = pinned_entries();
            let mut released = false;
            if let Some(map) = pinned.as_mut()
                && let Some(count) = map.get_mut(&self.0)
            {
                *count -= 1;
                if *count == 0 {
                    map.remove(&self.0);
                    released = true;
                }
            }
            released
        };
        // The last holder is gone: if this entry kept its cache above budget,
        // the pass that could not evict it runs again now (outside the pin lock).
        if released && let Some(root) = cache_root_of_entry(&self.0) {
            schedule_pass_if_over_budget(root.to_path_buf(), Duration::ZERO);
        }
    }
}

/// `<root>/<room hash>/<entry>` → `<root>`.
fn cache_root_of_entry(entry: &Path) -> Option<&Path> {
    entry.parent()?.parent()
}

/// Whether any consumer pins `path` (test probe).
#[cfg(test)]
pub(crate) fn is_pinned(path: &Path) -> bool {
    pinned_entries()
        .as_ref()
        .is_some_and(|map| map.contains_key(path))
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

/// A lease is released by its consumer when it is done (a `Save` copies the
/// file after the user picks a destination); the inactivity cap only bounds a
/// lease whose release never arrives.
///
/// How long a platform consumer's lease ([`try_acquire_media_cache_lease`]) may
/// hold an entry without a renewal before the budget gives up on it (#2605).
pub const MEDIA_CACHE_LEASE_MAX_AGE: Duration = Duration::from_secs(30 * 60);

/// Heartbeat interval for renewing a live external reader's lease (#2605).
pub const MEDIA_CACHE_LEASE_RENEW_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Most live leases held at once per process; the 65th live acquisition is
/// rejected with [`MediaCacheLeaseError::Capacity`] without evicting any of
/// the first 64 (#2605).
pub const MEDIA_CACHE_LEASE_MAX_COUNT: usize = 64;

/// Typed refusal of a platform media-cache lease operation (#2605).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCacheLeaseError {
    /// The reference is invalid or the managed file is no longer on disk.
    Missing,
    /// `MEDIA_CACHE_LEASE_MAX_COUNT` (64) live leases are already held.
    Capacity,
    /// The lease id is unknown, expired, already released, or belongs to a
    /// different session.
    InvalidOrExpired,
}

pub(super) struct Lease {
    /// Held only for its `Drop`: the lease is the pin's lifetime.
    _pin: MediaCachePin,
    path: PathBuf,
    session_epoch: u64,
    last_activity: std::time::Instant,
}

#[derive(Default)]
pub(super) struct LeaseRegistry {
    next_id: u64,
    leases: std::collections::BTreeMap<u64, Lease>,
    /// #2605 F1: session epochs whose leases were swept. The reducer retires
    /// an epoch before the runtime publishes the snapshot with its successor,
    /// so a hold that still reads the old epoch must be refused here, under
    /// the same lock as the sweep, rather than by a snapshot recheck.
    retired_epochs: std::collections::BTreeSet<u64>,
    /// Retirement order of `retired_epochs`, oldest first. Eviction follows
    /// retirement order, not epoch value: statuses can retire epochs out of
    /// order, and evicting the smallest value could drop the epoch that was
    /// just retired before the snapshot with its successor is published.
    retired_order: std::collections::VecDeque<u64>,
}

/// Bound on remembered retired epochs. The least recently retired epoch is
/// forgotten first; a hold carrying it has had thousands of later
/// retirements (each followed by a snapshot publication) to observe its own.
pub(super) const RETIRED_EPOCH_MEMORY: usize = 4096;

impl LeaseRegistry {
    pub(super) fn acquire_for_path(
        &mut self,
        path: &Path,
        session_epoch: u64,
        now: std::time::Instant,
    ) -> (Result<u64, MediaCacheLeaseError>, Vec<Lease>) {
        if self.retired_epochs.contains(&session_epoch) {
            return (Err(MediaCacheLeaseError::InvalidOrExpired), Vec::new());
        }
        // Pin first, then check: a pass either sees the pin or already removed it.
        let pin = MediaCachePin::acquire(path);
        if !std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            return (Err(MediaCacheLeaseError::Missing), Vec::new());
        }
        // Reclaim expired leases first before checking the 64-lease cap.
        let expired = take_expired_leases(&mut self.leases, now);
        if self.leases.len() >= MEDIA_CACHE_LEASE_MAX_COUNT {
            return (Err(MediaCacheLeaseError::Capacity), expired);
        }
        self.next_id = self.next_id.saturating_add(1);
        let id = self.next_id;
        self.leases.insert(
            id,
            Lease {
                _pin: pin,
                path: path.to_path_buf(),
                session_epoch,
                last_activity: now,
            },
        );
        (Ok(id), expired)
    }

    pub(super) fn renew(
        &mut self,
        id: u64,
        session_epoch: u64,
        now: std::time::Instant,
    ) -> (Result<PathBuf, MediaCacheLeaseError>, Vec<Lease>) {
        let expired = take_expired_leases(&mut self.leases, now);
        let Some(lease) = self.leases.get_mut(&id) else {
            return (Err(MediaCacheLeaseError::InvalidOrExpired), expired);
        };
        if lease.session_epoch != session_epoch {
            return (Err(MediaCacheLeaseError::InvalidOrExpired), expired);
        }
        lease.last_activity = now;
        (Ok(lease.path.clone()), expired)
    }

    pub(super) fn release_for_session(
        &mut self,
        id: u64,
        session_epoch: Option<u64>,
    ) -> Option<Lease> {
        let matches = self
            .leases
            .get(&id)
            .is_some_and(|lease| session_epoch.is_none_or(|epoch| lease.session_epoch == epoch));
        if matches {
            self.leases.remove(&id)
        } else {
            None
        }
    }

    pub(super) fn release_session(&mut self, session_epoch: u64) -> Vec<Lease> {
        let ids: Vec<u64> = self
            .leases
            .iter()
            .filter(|(_, lease)| lease.session_epoch == session_epoch)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| self.leases.remove(&id))
            .collect()
    }

    /// End `session_epoch`: release its leases and refuse every later
    /// acquisition for it (#2605 F1). Epoch 0 is the signed-out/exhausted
    /// placeholder and is never fenced.
    pub(super) fn retire_session(&mut self, session_epoch: u64) -> Vec<Lease> {
        if session_epoch != 0 {
            if !self.retired_epochs.insert(session_epoch) {
                // A repeated retirement refreshes the fence: it must outlive
                // the publication that follows this retirement too.
                self.retired_order.retain(|epoch| *epoch != session_epoch);
            }
            self.retired_order.push_back(session_epoch);
            while self.retired_order.len() > RETIRED_EPOCH_MEMORY {
                if let Some(oldest) = self.retired_order.pop_front() {
                    self.retired_epochs.remove(&oldest);
                }
            }
        }
        self.release_session(session_epoch)
    }

    pub(super) fn sweep_expired(&mut self, now: std::time::Instant) -> Vec<Lease> {
        take_expired_leases(&mut self.leases, now)
    }

    #[cfg(test)]
    pub(super) fn is_held(&self, id: u64) -> bool {
        self.leases.contains_key(&id)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.leases.len()
    }
}

static LEASES: Mutex<Option<LeaseRegistry>> = Mutex::new(None);

/// Serializes the lib tests that drive the process-global lease registry:
/// a fake-clock sweep or a 64-lease capacity check must not observe another
/// test's leases.
#[cfg(test)]
static LEASE_TEST_GUARD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
pub(crate) fn lease_registry_test_guard() -> tokio::sync::MutexGuard<'static, ()> {
    LEASE_TEST_GUARD.blocking_lock()
}

#[cfg(test)]
pub(crate) async fn lease_registry_test_guard_async() -> tokio::sync::MutexGuard<'static, ()> {
    LEASE_TEST_GUARD.lock().await
}

/// A session epoch no runtime mints (disclosure epochs stay below 2^53), for
/// tests that drive the process-global registry directly: a runtime's
/// session change elsewhere in the test process can never release it.
#[cfg(test)]
pub(crate) const TEST_LEASE_EPOCH: u64 = 1 << 60;

/// Live leases in the process-global registry (test observation).
#[cfg(test)]
pub(crate) fn live_lease_count() -> usize {
    LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_ref()
        .map_or(0, LeaseRegistry::len)
}

fn schedule_lease_expiry_pass(path: &Path, now: std::time::Instant) {
    // A lease bounds an entry the consumer holds outside the core's view; if
    // the root is over budget, schedule a deferred pass for when this lease
    // reaches its inactivity expiry so the root converges without another hit
    // or write.
    if let Some(root) = cache_root_of_entry(path) {
        let age = std::time::Instant::now().saturating_duration_since(now);
        let remaining = MEDIA_CACHE_LEASE_MAX_AGE.saturating_sub(age);
        schedule_pass_if_over_budget(root.to_path_buf(), remaining);
    }
}

/// Typed platform lease acquisition (#2605): reclaims expired leases first,
/// rejects the 65th live lease with [`MediaCacheLeaseError::Capacity`] without
/// evicting any of the first 64, and binds the lease to `session_epoch`.
pub fn try_acquire_media_cache_lease(
    cache_root: &Path,
    source_ref: &str,
    session_epoch: u64,
) -> Result<u64, MediaCacheLeaseError> {
    try_acquire_media_cache_lease_at(
        cache_root,
        source_ref,
        session_epoch,
        std::time::Instant::now(),
    )
}

/// [`try_acquire_media_cache_lease`] at a caller-supplied monotonic instant
/// (the account manager's fake-clock seam).
pub(crate) fn try_acquire_media_cache_lease_at(
    cache_root: &Path,
    source_ref: &str,
    session_epoch: u64,
    now: std::time::Instant,
) -> Result<u64, MediaCacheLeaseError> {
    let Some(path) = crate::media_download_ref::media_download_cache_path(cache_root, source_ref)
    else {
        return Err(MediaCacheLeaseError::Missing);
    };
    try_acquire_media_cache_lease_for_path(&path, session_epoch, now)
}

pub(super) fn try_acquire_media_cache_lease_for_path(
    path: &Path,
    session_epoch: u64,
    now: std::time::Instant,
) -> Result<u64, MediaCacheLeaseError> {
    let (result, expired) = {
        let mut guard = LEASES.lock().unwrap_or_else(|poison| poison.into_inner());
        let registry = guard.get_or_insert_with(LeaseRegistry::default);
        registry.acquire_for_path(path, session_epoch, now)
    };
    finish_expired_leases(expired);
    if result.is_ok() {
        schedule_lease_expiry_pass(path, now);
    }
    result
}

#[cfg(test)]
pub(super) fn acquire_media_cache_lease_for_path(
    path: &Path,
    now: std::time::Instant,
) -> Option<u64> {
    try_acquire_media_cache_lease_for_path(path, TEST_LEASE_EPOCH, now).ok()
}

/// Renew a live external reader's lease (#2605). Rejects unknown, expired, or
/// foreign-session leases with [`MediaCacheLeaseError::InvalidOrExpired`].
pub fn renew_media_cache_lease(id: u64, session_epoch: u64) -> Result<(), MediaCacheLeaseError> {
    renew_media_cache_lease_at(id, session_epoch, std::time::Instant::now())
}

pub(crate) fn renew_media_cache_lease_at(
    id: u64,
    session_epoch: u64,
    now: std::time::Instant,
) -> Result<(), MediaCacheLeaseError> {
    let (result, expired) = {
        let mut guard = LEASES.lock().unwrap_or_else(|poison| poison.into_inner());
        let registry = guard.get_or_insert_with(LeaseRegistry::default);
        registry.renew(id, session_epoch, now)
    };
    finish_expired_leases(expired);
    match result {
        Ok(path) => {
            schedule_lease_expiry_pass(&path, now);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Release a lease from [`try_acquire_media_cache_lease`] regardless of its
/// session (tests and process-level cleanup). Returns whether it was
/// still held (an expired or unknown id is a no-op).
pub fn release_media_cache_lease(id: u64) -> bool {
    let released = LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_mut()
        .and_then(|registry| registry.release_for_session(id, None));
    released.is_some()
}

/// Release a session-bound lease; a foreign session id cannot drop another
/// session's hold (#2605).
pub fn release_media_cache_lease_for_session(id: u64, session_epoch: u64) -> bool {
    let released = LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_mut()
        .and_then(|registry| registry.release_for_session(id, Some(session_epoch)));
    released.is_some()
}

/// Release every live lease owned by `session_epoch` (disconnect, logout,
/// shutdown). Returns how many leases were dropped (#2605).
pub fn release_media_cache_leases_for_session(session_epoch: u64) -> usize {
    let released = LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_mut()
        .map(|registry| registry.release_session(session_epoch))
        .unwrap_or_default();
    let count = released.len();
    drop(released);
    count
}

/// End `session_epoch` for good (logout, disconnect, account switch, lock,
/// tab removal, shutdown): release its leases and fence the epoch so an
/// acquisition that read it before the new snapshot was published is refused
/// atomically with the sweep (#2605 F1). Returns how many leases were dropped.
pub fn retire_media_cache_session(session_epoch: u64) -> usize {
    let released = LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get_or_insert_with(LeaseRegistry::default)
        .retire_session(session_epoch);
    let count = released.len();
    drop(released);
    count
}

fn take_expired_leases(
    leases: &mut std::collections::BTreeMap<u64, Lease>,
    now: std::time::Instant,
) -> Vec<Lease> {
    let expired: Vec<u64> = leases
        .iter()
        .filter(|(_, lease)| {
            now.saturating_duration_since(lease.last_activity) >= MEDIA_CACHE_LEASE_MAX_AGE
        })
        .map(|(id, _)| *id)
        .collect();
    expired
        .into_iter()
        .filter_map(|id| leases.remove(&id))
        .collect()
}

fn sweep_expired_leases() {
    sweep_expired_leases_at(std::time::Instant::now());
}

pub(super) fn sweep_expired_leases_at(now: std::time::Instant) {
    let expired = LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_mut()
        .map(|registry| registry.sweep_expired(now))
        .unwrap_or_default();
    finish_expired_leases(expired);
}

/// Expire only `id` at `now` (a test scoped sweep so one test cannot release
/// another test's lease through the process-global registry).
#[cfg(test)]
pub(super) fn expire_lease_at(id: u64, now: std::time::Instant) {
    let expired = LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_mut()
        .and_then(|registry| {
            let expired = registry.leases.get(&id).is_some_and(|lease| {
                now.saturating_duration_since(lease.last_activity) >= MEDIA_CACHE_LEASE_MAX_AGE
            });
            expired.then(|| registry.leases.remove(&id)).flatten()
        });
    finish_expired_leases(expired.into_iter().collect());
}

fn finish_expired_leases(expired: Vec<Lease>) {
    let expired_count = expired.len() as u64;
    if expired_count > 0 {
        koushi_diagnostics::record(
            DiagnosticEvent::new(
                DiagnosticLevel::Info,
                "core.media_download_cache",
                "lease_expired",
            )
            .field(DiagnosticField::count("leases_expired", expired_count)),
        );
    }
    drop(expired);
}

#[cfg(test)]
pub(super) fn lease_is_held(id: u64) -> bool {
    LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_ref()
        .is_some_and(|registry| registry.is_held(id))
}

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
    /// Time until the youngest-protected entry leaves the residency window:
    /// when a pass ends over budget, this is when the next pass can make
    /// progress without any new download. `None` when no entry is held by the
    /// window.
    pub next_residency_expiry: Option<Duration>,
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

/// The budget, the residency window and the staging window one cache root is
/// enforced with. Production uses [`BudgetPolicy::PRODUCTION`]; a test gives a
/// root its own small policy, and every follow-up pass on that root (touch,
/// residency expiry, pin release) reuses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BudgetPolicy {
    pub budget_bytes: u64,
    pub min_residency: Duration,
    pub staging_stale_after: Duration,
}

impl BudgetPolicy {
    pub(super) const PRODUCTION: Self = Self {
        budget_bytes: MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES,
        min_residency: MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY,
        staging_stale_after: MEDIA_DOWNLOAD_STAGING_STALE_AFTER,
    };
}

/// Cache roots whose last pass ended above budget, with the policy it ran
/// under (#2509 review round 2).
///
/// A pass can end over budget only because what is left is protected — inside
/// the residency window, the publishing entry, or pinned by a consumer. Each of
/// those protections has an end, and each end re-runs the pass on a root listed
/// here: a cache hit ([`enforce_budget_on_touch`]), the earliest residency
/// expiry (a deferred pass) and the last pin on an entry being released. So a
/// burst that leaves the cache over budget converges back to the target without
/// waiting for another successful download.
static OVER_BUDGET_ROOTS: Mutex<Option<HashMap<PathBuf, BudgetPolicy>>> = Mutex::new(None);

/// Roots with a deferred (residency/lease expiry or pin release) pass already
/// scheduled, with its deadline and task, so a burst schedules one pass per
/// root rather than one per download, expiry or pin.
static DEFERRED_PASS_ROOTS: Mutex<Option<HashMap<PathBuf, PendingPass>>> = Mutex::new(None);

struct PendingPass {
    deadline: std::time::Instant,
    generation: u64,
    task: Option<crate::executor::JoinHandle<()>>,
}

static NEXT_DEFERRED_PASS_GENERATION: AtomicU64 = AtomicU64::new(1);

fn over_budget_policy(root: &Path) -> Option<BudgetPolicy> {
    OVER_BUDGET_ROOTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_ref()
        .and_then(|roots| roots.get(root).copied())
}

#[cfg(test)]
pub(super) fn is_over_budget(root: &Path) -> bool {
    over_budget_policy(root).is_some()
}

/// Run a pass on `root` after `delay` if its last pass ended over budget.
///
/// At most one pass is pending per root: a later deadline leaves the existing
/// timer alone, while an earlier (or immediate) request cancels the old timer
/// and replaces it with the earlier one.
///
/// Needs a Tokio runtime; without one (a pin dropped on a plain thread) nothing
/// is scheduled and the next touch or download runs the pass instead.
fn schedule_pass_if_over_budget(root: PathBuf, delay: Duration) {
    if over_budget_policy(&root).is_none() {
        return;
    }
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let deadline = std::time::Instant::now() + delay;
    let generation = NEXT_DEFERRED_PASS_GENERATION.fetch_add(1, Ordering::Relaxed);
    {
        let mut pending = DEFERRED_PASS_ROOTS
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let pending = pending.get_or_insert_with(HashMap::new);
        if let Some(existing) = pending.get(&root) {
            if existing.deadline <= deadline {
                return;
            }
            if let Some(task) = &existing.task {
                task.abort();
            }
        }
        pending.insert(
            root.clone(),
            PendingPass {
                deadline,
                generation,
                task: None,
            },
        );
    }
    let task_root = root.clone();
    let task = crate::executor::spawn(async move {
        crate::executor::sleep(delay).await;
        let _ = crate::executor::spawn_blocking(move || {
            let run = {
                let mut pending = DEFERRED_PASS_ROOTS
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                pending.as_mut().is_some_and(|pending| {
                    if pending
                        .get(&task_root)
                        .is_some_and(|entry| entry.generation == generation)
                    {
                        pending.remove(&task_root);
                        true
                    } else {
                        false
                    }
                })
            };
            if run && let Some(policy) = over_budget_policy(&task_root) {
                enforce_budget(&task_root, None, policy);
            }
        })
        .await;
    });
    let mut pending = DEFERRED_PASS_ROOTS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some(entry) = pending.as_mut().and_then(|pending| pending.get_mut(&root))
        && entry.generation == generation
    {
        entry.task = Some(task);
    }
}

/// Enforce the budget on `<data_dir>/media-downloads` after a download published
/// `keep`.
///
/// Errors are reported, not propagated: a failed eviction must not turn a
/// successful download into a failure. The next download retries the pass.
#[cfg(test)]
pub(super) fn evict_after_download(data_dir: &Path, keep: &Path) {
    enforce_budget(
        &data_dir.join("media-downloads"),
        Some(keep),
        BudgetPolicy::PRODUCTION,
    );
}

/// A cache hit on `hit` under `<data_dir>/media-downloads`: if the cache is
/// still above budget from an earlier burst, run the pass now (the hit itself
/// is pinned by its caller). Under budget this is one map lookup, no scan.
pub(super) fn enforce_budget_on_touch(data_dir: &Path, hit: &Path) {
    let root = data_dir.join("media-downloads");
    enforce_budget_on_touch_of_root(&root, hit);
}

pub(super) fn enforce_budget_on_touch_of_root(root: &Path, hit: &Path) {
    if let Some(policy) = over_budget_policy(root) {
        enforce_budget(root, Some(hit), policy);
    }
}

/// One budget pass on `root` under `policy`: evict, report, and record whether
/// the root is still above budget (scheduling the residency-expiry pass if so).
pub(super) fn enforce_budget(
    root: &Path,
    keep: Option<&Path>,
    policy: BudgetPolicy,
) -> Option<MediaDownloadCacheEviction> {
    sweep_expired_leases();
    let _guard = EVICTION_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let result = evict_managed_media_download_cache_at(
        root,
        policy.budget_bytes,
        keep,
        SystemTime::now(),
        policy.min_residency,
        policy.staging_stale_after,
    );
    match result {
        Ok(report) => {
            // A pass that removed something is reported, and so is one that
            // ended over budget because everything left was protected
            // (residency window, the publishing entry or a consumer pin): the
            // directory is then above its target and the event says so.
            let over_budget = report.bytes_after > policy.budget_bytes;
            record_budget_state(root, policy, over_budget, report.next_residency_expiry);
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
                    .field(DiagnosticField::count("budget_bytes", policy.budget_bytes))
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
                        policy.min_residency.as_secs(),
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
            Some(report)
        }
        Err(error) => {
            koushi_diagnostics::record(
                DiagnosticEvent::new(DiagnosticLevel::Warn, "core.media_download_cache", "error")
                    .field(DiagnosticField::token(
                        "reason",
                        media_cache_eviction_error_token(&error),
                    )),
            );
            None
        }
    }
}

fn record_budget_state(
    root: &Path,
    policy: BudgetPolicy,
    over_budget: bool,
    next_residency_expiry: Option<Duration>,
) {
    {
        let mut roots = OVER_BUDGET_ROOTS
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let roots = roots.get_or_insert_with(HashMap::new);
        if over_budget {
            roots.insert(root.to_path_buf(), policy);
        } else {
            roots.remove(root);
        }
    }
    let next_expiry = match (next_residency_expiry, next_lease_expiry_under(root)) {
        (Some(residency), Some(lease)) => Some(residency.min(lease)),
        (residency, lease) => residency.or(lease),
    };
    if over_budget && let Some(expiry) = next_expiry {
        // Slack past the boundary so the deferred pass sees the entry aged out.
        schedule_pass_if_over_budget(root.to_path_buf(), expiry + Duration::from_millis(50));
    }
}

/// Time until the earliest lease on an entry under `root` reaches its age cap.
fn next_lease_expiry_under(root: &Path) -> Option<Duration> {
    let now = std::time::Instant::now();
    LEASES
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .as_ref()
        .and_then(|registry| {
            registry
                .leases
                .values()
                .filter(|lease| cache_root_of_entry(lease._pin.path()) == Some(root))
                .map(|lease| {
                    MEDIA_CACHE_LEASE_MAX_AGE
                        .saturating_sub(now.saturating_duration_since(lease.last_activity))
                })
                .min()
        })
}

/// The staging file one write attempt owns.
///
/// The name is unique per attempt (`<entry>.<pid>-<sequence>.part`), so two
/// attempts for the same destination never write through one another: each
/// stages its own bytes and the rename publishes a complete file. A staging file
/// is never served as a cache hit, and dropping the guard without a successful
/// publish removes it, which is what covers a cancelled task.
pub(crate) struct StagedCacheEntry {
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
    ///
    /// `bytes` is moved into the blocking job, not copied: the fetched buffer is
    /// the only copy of the attachment in memory while it is staged.
    pub(crate) async fn stage(destination: &Path, bytes: Vec<u8>) -> io::Result<Self> {
        Self::stage_with(destination, bytes, next_staging_sequence, || {}).await
    }

    /// Create an empty staging file owned by this attempt, returning both the
    /// cleanup guard and the open file handle for streaming writes (#2667).
    pub(crate) fn create_for_streaming_blocking(
        destination: PathBuf,
    ) -> io::Result<(Self, std::fs::File)> {
        let mut last_collision = None;
        for _ in 0..STAGING_NAME_ATTEMPTS {
            let sequence = next_staging_sequence();
            let staging = staging_path_for(&destination, std::process::id(), sequence);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staging)
            {
                Ok(file) => {
                    let entry = Self {
                        staging,
                        destination,
                        published: false,
                    };
                    return Ok((entry, file));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    last_collision = Some(error);
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_collision.unwrap_or_else(|| io::Error::from(io::ErrorKind::AlreadyExists)))
    }

    pub(crate) fn staging_path_ref(&self) -> &Path {
        &self.staging
    }

    /// [`Self::stage`] with the staging sequence source and a hook that runs
    /// once the blocking job has been submitted, so a test can pin both.
    pub(super) async fn stage_with(
        destination: &Path,
        bytes: Vec<u8>,
        next_sequence: impl FnMut() -> u64 + Send + 'static,
        on_submitted: impl FnOnce(),
    ) -> io::Result<Self> {
        let destination = destination.to_path_buf();
        let job = crate::executor::spawn_blocking(move || {
            Self::stage_blocking(destination, &bytes, next_sequence)
        });
        on_submitted();
        job.await.map_err(io::Error::other)?
    }

    fn stage_blocking(
        destination: PathBuf,
        bytes: &[u8],
        mut next_sequence: impl FnMut() -> u64,
    ) -> io::Result<Self> {
        use std::io::Write;
        let mut last_collision = None;
        for _ in 0..STAGING_NAME_ATTEMPTS {
            let sequence = next_sequence();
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

    /// The commit point: the rename is the only step that makes the entry
    /// visible under its real name, and it is atomic on one filesystem (the
    /// staging file sits next to the destination). Before it returns `Ok`,
    /// nothing is published; if it fails the guard is still unpublished and
    /// dropping it removes the staging file, so a failed commit leaves neither
    /// an entry nor an orphan.
    ///
    /// The guard moves into one blocking job that renames and then, when a
    /// `budget` is given, runs the budget pass for the entry it just published.
    /// Cancelling the caller cannot split those steps: the job always runs to
    /// the end, so a rename that wins against an abort is still followed by the
    /// pass, and a cleanup can never race a rename in flight (#2509 review).
    #[cfg(test)]
    pub(super) async fn publish(self) -> io::Result<()> {
        self.publish_with(None, || {}).await
    }

    /// [`Self::publish`] followed by the budget pass on `root`, in one job.
    pub(super) async fn publish_and_enforce(
        self,
        root: PathBuf,
        policy: BudgetPolicy,
    ) -> io::Result<()> {
        self.publish_with(Some((root, policy)), || {}).await
    }

    pub(super) async fn publish_with(
        self,
        budget: Option<(PathBuf, BudgetPolicy)>,
        on_submitted: impl FnOnce(),
    ) -> io::Result<()> {
        let job = crate::executor::spawn_blocking(move || {
            let mut staged = self;
            std::fs::rename(&staged.staging, &staged.destination)?;
            staged.published = true;
            if let Some((root, policy)) = budget {
                enforce_budget(&root, Some(&staged.destination), policy);
            }
            Ok(())
        });
        on_submitted();
        job.await.map_err(io::Error::other)?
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

fn next_staging_sequence() -> u64 {
    STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed)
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
#[cfg(test)]
pub(super) async fn write_cache_entry_atomically(path: &Path, bytes: Vec<u8>) -> io::Result<()> {
    StagedCacheEntry::stage(path, bytes).await?.publish().await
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
#[cfg(test)]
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

    let residency_left = |entry: &CacheEntry| {
        min_residency
            .checked_sub(now.duration_since(entry.modified).unwrap_or_default())
            .filter(|left| !left.is_zero())
    };
    report.next_residency_expiry = entries.iter().filter_map(residency_left).min();
    let protected =
        |entry: &CacheEntry| keep == Some(entry.path.as_path()) || residency_left(entry).is_some();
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
        if removed.is_ok() {
            // Best effort: a leftover record only matches the bytes it names.
            let _ = std::fs::remove_file(confirmation_path(&entry.path));
        }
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
            if !metadata.is_file()
                || file
                    .file_name()
                    .to_string_lossy()
                    .ends_with(CONFIRMATION_SUFFIX)
            {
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
