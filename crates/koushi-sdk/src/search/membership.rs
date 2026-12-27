//! Committed-membership metadata for the crawler's write-through (#2770).
//!
//! Opening a room's Tantivy reader decrypts every index component, so a
//! membership check for a handful of roots must not need one. Alongside the
//! encrypted index this module keeps content-free fingerprints of the primary
//! event ids the committed index holds, bound to the exact bytes of the room's
//! commit record (`meta.json`). Every Tantivy commit, an empty one included,
//! rewrites that record, so the binding changes on every commit.
//!
//! The snapshot and append-only log live under the room's index directory. A
//! write through the crawler appends the ids it committed, in time proportional
//! to the batch; a merge appends an empty generation advance. Any other writer
//! (the SDK's live subscriber, an interrupted update, a pre-existing index
//! without metadata) leaves the metadata missing or stale, and the caller falls
//! back to the SDK lookup and rebuilds the metadata from the committed index.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use koushi_diagnostics::DiagnosticCounterContext;
use matrix_sdk::{
    Room,
    ruma::{EventId, OwnedEventId},
};
use sha2::{Digest, Sha256};

use super::{MatrixSearchError, index_write::read_record, matrix_search_error_from_index};

pub(super) const COUNTER_FAST_LOOKUPS: &str = "search_membership_fast_lookups";
pub(super) const COUNTER_FALLBACK_LOOKUPS: &str = "search_membership_fallback_lookups";
pub(super) const COUNTER_READER_BUILDS: &str = "search_membership_reader_builds";
pub(super) const COUNTER_REBUILDS: &str = "search_membership_rebuilds";
pub(super) const COUNTER_EFFECTIVE_WRITES: &str = "search_membership_effective_writes";
pub(super) const COUNTER_METADATA_BYTES_READ: &str = "search_membership_metadata_bytes_read";
pub(super) const COUNTER_METADATA_BYTES_WRITTEN: &str = "search_membership_metadata_bytes_written";

const SNAPSHOT_FILE: &str = "koushi-membership-v1.snap";
const LOG_FILE: &str = "koushi-membership-v1.log";
const SNAPSHOT_MAGIC: &[u8; 8] = b"KMSNAP01";
const LOG_MAGIC: &[u8; 8] = b"KMLOG001";
const DIGEST_LEN: usize = 32;
const GENERATION_LEN: usize = 32;
const SNAPSHOT_HEADER_LEN: usize = 8 + GENERATION_LEN + 8;
const LOG_HEADER_LEN: usize = 8 + 4;
const LOG_PAYLOAD_HEADER_LEN: usize = GENERATION_LEN + GENERATION_LEN + 4;

/// Bound the in-memory membership metadata across rooms.
const MAX_CACHE_ROOMS: usize = 64;
const MAX_CACHE_IDS: usize = 2_000_000;
/// One reader build covers the 100k and 1M acceptance scales.
const REBUILD_FIRST_LIMIT: usize = 1_000_000;
const REBUILD_MAX_DOCS: usize = 2_000_000;

#[derive(Default)]
pub(super) struct MembershipState {
    generation: [u8; 32],
    ids: HashSet<[u8; 32]>,
}

pub(super) type SharedState = Arc<RwLock<MembershipState>>;

struct Cache {
    entries: HashMap<PathBuf, SharedState>,
    counts: HashMap<PathBuf, usize>,
    ticks: HashMap<PathBuf, u64>,
    clock: u64,
    total_ids: usize,
}

impl Cache {
    fn touch(&mut self, path: &Path) {
        self.clock = self.clock.wrapping_add(1);
        self.ticks.insert(path.to_owned(), self.clock);
    }

    fn get(&mut self, path: &Path) -> Option<SharedState> {
        let entry = self.entries.get(path).cloned()?;
        self.touch(path);
        Some(entry)
    }

    fn insert(&mut self, path: PathBuf, state: SharedState, len: usize) {
        if len > MAX_CACHE_IDS {
            self.remove(&path);
            return;
        }
        self.remove(&path);
        self.total_ids = self.total_ids.saturating_add(len);
        self.counts.insert(path.clone(), len);
        self.entries.insert(path.clone(), state);
        self.touch(&path);
        self.evict(&path);
    }

    fn update_len(&mut self, path: &Path, len: usize) {
        if len > MAX_CACHE_IDS {
            self.remove(path);
            return;
        }
        if let Some(old) = self.counts.insert(path.to_owned(), len) {
            self.total_ids = self.total_ids.saturating_sub(old).saturating_add(len);
        } else {
            self.total_ids = self.total_ids.saturating_add(len);
        }
        self.touch(path);
        self.evict(path);
    }

    fn remove(&mut self, path: &Path) {
        self.entries.remove(path);
        if let Some(old) = self.counts.remove(path) {
            self.total_ids = self.total_ids.saturating_sub(old);
        }
        self.ticks.remove(path);
    }

    fn evict(&mut self, keep: &Path) {
        while self.entries.len() > MAX_CACHE_ROOMS || self.total_ids > MAX_CACHE_IDS {
            let victim = self
                .entries
                .keys()
                .filter(|path| path.as_path() != keep)
                .min_by_key(|path| self.ticks.get(*path).copied().unwrap_or(0))
                .cloned();
            let Some(victim) = victim else { break };
            self.remove(&victim);
        }
    }
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(Cache {
            entries: HashMap::new(),
            counts: HashMap::new(),
            ticks: HashMap::new(),
            clock: 0,
            total_ids: 0,
        })
    })
}

fn lock_cache() -> std::sync::MutexGuard<'static, Cache> {
    cache().lock().unwrap_or_else(|error| error.into_inner())
}

fn cached(room_dir: &Path) -> Option<SharedState> {
    lock_cache().get(room_dir)
}

fn insert_cached(room_dir: &Path, state: SharedState, len: usize) {
    lock_cache().insert(room_dir.to_owned(), state, len);
}

fn note_cached_len(room_dir: &Path, len: usize) {
    lock_cache().update_len(room_dir, len);
}

#[cfg(test)]
pub(super) fn clear_cache_for_testing(room_dir: &Path) {
    lock_cache().remove(room_dir);
}

fn generation_hash(record: &[u8]) -> [u8; 32] {
    Sha256::digest(record).into()
}

fn event_fingerprint(id: &EventId) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"koushi-search-membership-v1\0");
    hash.update(id.as_bytes());
    hash.finalize().into()
}

fn snapshot_path(room_dir: &Path) -> PathBuf {
    room_dir.join(SNAPSHOT_FILE)
}

fn log_path(room_dir: &Path) -> PathBuf {
    room_dir.join(LOG_FILE)
}

fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_disk(room_dir: &Path) -> io::Result<Option<(MembershipState, u64)>> {
    let snapshot = match fs::read(snapshot_path(room_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes_read = snapshot.len() as u64;
    let mut state = parse_snapshot(&snapshot)?;
    match fs::read(log_path(room_dir)) {
        Ok(log) => {
            bytes_read += log.len() as u64;
            apply_log(&mut state, &log)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    Ok(Some((state, bytes_read)))
}

fn parse_snapshot(bytes: &[u8]) -> io::Result<MembershipState> {
    if bytes.len() < SNAPSHOT_HEADER_LEN + DIGEST_LEN {
        return Err(invalid_data("membership snapshot is truncated"));
    }
    if &bytes[..8] != SNAPSHOT_MAGIC {
        return Err(invalid_data("membership snapshot magic mismatch"));
    }
    let body = &bytes[..bytes.len() - DIGEST_LEN];
    let digest = &bytes[bytes.len() - DIGEST_LEN..];
    if Sha256::digest(body).as_slice() != digest {
        return Err(invalid_data("membership snapshot checksum mismatch"));
    }
    let generation: [u8; GENERATION_LEN] = bytes[8..8 + GENERATION_LEN]
        .try_into()
        .map_err(|_| invalid_data("membership snapshot generation"))?;
    let count = u64::from_le_bytes(
        bytes[8 + GENERATION_LEN..SNAPSHOT_HEADER_LEN]
            .try_into()
            .map_err(|_| invalid_data("membership snapshot count"))?,
    );
    let count = usize::try_from(count).map_err(|_| invalid_data("membership snapshot count"))?;
    let ids_len = count
        .checked_mul(DIGEST_LEN)
        .ok_or_else(|| invalid_data("membership snapshot count overflow"))?;
    if body.len() != SNAPSHOT_HEADER_LEN + ids_len {
        return Err(invalid_data("membership snapshot length mismatch"));
    }
    let ids = bytes[SNAPSHOT_HEADER_LEN..body.len()]
        .chunks_exact(DIGEST_LEN)
        .map(|chunk| chunk.try_into().expect("chunk is digest length"))
        .collect();
    Ok(MembershipState { generation, ids })
}

fn apply_log(state: &mut MembershipState, bytes: &[u8]) -> io::Result<()> {
    let mut offset = 0usize;
    while offset < bytes.len() {
        if bytes.len() - offset < LOG_HEADER_LEN + LOG_PAYLOAD_HEADER_LEN + DIGEST_LEN {
            return Err(invalid_data("membership log record is truncated"));
        }
        if &bytes[offset..offset + 8] != LOG_MAGIC {
            return Err(invalid_data("membership log magic mismatch"));
        }
        let payload_len = u32::from_le_bytes(
            bytes[offset + 8..offset + 12]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        let body_len = LOG_HEADER_LEN
            .checked_add(payload_len)
            .ok_or_else(|| invalid_data("membership log length overflow"))?;
        let record_len = body_len
            .checked_add(DIGEST_LEN)
            .ok_or_else(|| invalid_data("membership log length overflow"))?;
        if bytes.len() - offset < record_len {
            return Err(invalid_data("membership log record is truncated"));
        }
        let body = &bytes[offset..offset + body_len];
        let digest = &bytes[offset + body_len..offset + record_len];
        if Sha256::digest(body).as_slice() != digest {
            return Err(invalid_data("membership log checksum mismatch"));
        }
        let payload = &bytes[offset + LOG_HEADER_LEN..offset + body_len];
        if payload.len() < LOG_PAYLOAD_HEADER_LEN {
            return Err(invalid_data("membership log payload is truncated"));
        }
        let from: [u8; GENERATION_LEN] = payload[..GENERATION_LEN]
            .try_into()
            .expect("generation length");
        if from != state.generation {
            return Err(invalid_data("membership log generation mismatch"));
        }
        let to: [u8; GENERATION_LEN] = payload[GENERATION_LEN..2 * GENERATION_LEN]
            .try_into()
            .expect("generation length");
        let count = u32::from_le_bytes(
            payload[2 * GENERATION_LEN..LOG_PAYLOAD_HEADER_LEN]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        let expected = LOG_PAYLOAD_HEADER_LEN
            .checked_add(
                count
                    .checked_mul(DIGEST_LEN)
                    .ok_or_else(|| invalid_data("membership log count overflow"))?,
            )
            .ok_or_else(|| invalid_data("membership log count overflow"))?;
        if payload.len() != expected {
            return Err(invalid_data("membership log payload length mismatch"));
        }
        for chunk in payload[LOG_PAYLOAD_HEADER_LEN..].chunks_exact(DIGEST_LEN) {
            state
                .ids
                .insert(chunk.try_into().expect("chunk is digest length"));
        }
        state.generation = to;
        offset += record_len;
    }
    Ok(())
}

fn write_chunk(
    writer: &mut BufWriter<&mut File>,
    hasher: &mut Sha256,
    bytes: &[u8],
) -> io::Result<()> {
    hasher.update(bytes);
    writer.write_all(bytes)
}

fn write_snapshot(room_dir: &Path, state: &MembershipState) -> io::Result<u64> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(room_dir)?;
    let temp_path = room_dir.join(format!(
        ".{SNAPSHOT_FILE}.tmp-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> io::Result<u64> {
        let mut file = File::create(&temp_path)?;
        let mut writer = BufWriter::new(&mut file);
        let mut hasher = Sha256::new();
        let mut header = Vec::with_capacity(SNAPSHOT_HEADER_LEN);
        header.extend_from_slice(SNAPSHOT_MAGIC);
        header.extend_from_slice(&state.generation);
        header.extend_from_slice(&(state.ids.len() as u64).to_le_bytes());
        write_chunk(&mut writer, &mut hasher, &header)?;
        let mut chunk = Vec::with_capacity(DIGEST_LEN * 256);
        for id in &state.ids {
            chunk.extend_from_slice(id);
            if chunk.len() >= DIGEST_LEN * 256 {
                write_chunk(&mut writer, &mut hasher, &chunk)?;
                chunk.clear();
            }
        }
        if !chunk.is_empty() {
            write_chunk(&mut writer, &mut hasher, &chunk)?;
        }
        let digest = hasher.finalize();
        writer.write_all(&digest)?;
        writer.flush()?;
        drop(writer);
        drop(file);
        fs::rename(&temp_path, snapshot_path(room_dir))?;
        let _ = fs::remove_file(log_path(room_dir));
        Ok((SNAPSHOT_HEADER_LEN + state.ids.len() * DIGEST_LEN + DIGEST_LEN) as u64)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn append_log(
    room_dir: &Path,
    from: [u8; 32],
    to: [u8; 32],
    added: &[[u8; 32]],
) -> io::Result<u64> {
    fs::create_dir_all(room_dir)?;
    let count = u32::try_from(added.len()).map_err(|_| invalid_data("membership log count"))?;
    let payload_len = LOG_PAYLOAD_HEADER_LEN + added.len() * DIGEST_LEN;
    let payload_len_u32 =
        u32::try_from(payload_len).map_err(|_| invalid_data("membership log length"))?;
    let mut body = Vec::with_capacity(LOG_HEADER_LEN + payload_len);
    body.extend_from_slice(LOG_MAGIC);
    body.extend_from_slice(&payload_len_u32.to_le_bytes());
    body.extend_from_slice(&from);
    body.extend_from_slice(&to);
    body.extend_from_slice(&count.to_le_bytes());
    for hash in added {
        body.extend_from_slice(hash);
    }
    let digest = Sha256::digest(&body);
    body.extend_from_slice(&digest);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path(room_dir))?;
    file.write_all(&body)?;
    file.flush()?;
    Ok(body.len() as u64)
}

fn cached_or_loaded(room_dir: &Path, counters: &DiagnosticCounterContext) -> Option<SharedState> {
    if let Some(entry) = cached(room_dir) {
        return Some(entry);
    }
    let (state, bytes_read) = read_disk(room_dir).ok().flatten()?;
    counters.add(COUNTER_METADATA_BYTES_READ, bytes_read);
    let len = state.ids.len();
    let entry = Arc::new(RwLock::new(state));
    insert_cached(room_dir, entry.clone(), len);
    Some(entry)
}

pub(super) fn lookup_roots(
    state: &MembershipState,
    roots: &HashSet<OwnedEventId>,
) -> HashSet<OwnedEventId> {
    roots
        .iter()
        .filter(|root| state.ids.contains(&event_fingerprint(root)))
        .cloned()
        .collect()
}

/// The committed primary ids for `roots`, when valid metadata for this exact
/// commit record exists. `None` means missing or stale evidence.
pub(super) fn lookup(
    room_dir: &Path,
    record: &[u8],
    roots: &HashSet<OwnedEventId>,
    counters: &DiagnosticCounterContext,
) -> Option<HashSet<OwnedEventId>> {
    let generation = generation_hash(record);
    let entry = cached_or_loaded(room_dir, counters)?;
    let state = entry.read().unwrap_or_else(|error| error.into_inner());
    if state.generation != generation {
        return None;
    }
    counters.add(COUNTER_FAST_LOOKUPS, 1);
    Some(lookup_roots(&state, roots))
}

pub(super) fn lookup_shared(
    entry: &SharedState,
    roots: &HashSet<OwnedEventId>,
) -> HashSet<OwnedEventId> {
    let state = entry.read().unwrap_or_else(|error| error.into_inner());
    lookup_roots(&state, roots)
}

/// Rebuild the room's complete primary membership from the committed index.
///
/// The search runs without the writer lock; the result is accepted only if the
/// commit record did not change before the lock was taken, and the snapshot is
/// written while holding it.
pub(super) async fn rebuild(
    room: &Room,
    room_dir: &Path,
    record_path: &Path,
    record_before: &[u8],
    counters: &DiagnosticCounterContext,
) -> Result<Option<SharedState>, MatrixSearchError> {
    let first = room
        .search("*", REBUILD_FIRST_LIMIT, None)
        .await
        .map_err(|error| matrix_search_error_from_index(&error))?;
    counters.add(COUNTER_READER_BUILDS, 1);
    let total = first.total_count;
    let mut events = first.events;
    if total > events.len() {
        if total > REBUILD_MAX_DOCS {
            return Ok(None);
        }
        let full = room
            .search("*", total, None)
            .await
            .map_err(|error| matrix_search_error_from_index(&error))?;
        counters.add(COUNTER_READER_BUILDS, 1);
        if full.total_count != total || full.events.len() != total {
            return Ok(None);
        }
        events = full.events;
    }
    if events.len() != total {
        return Ok(None);
    }
    let ids: HashSet<[u8; 32]> = events
        .into_iter()
        .map(|(_, event_id)| event_fingerprint(&event_id))
        .collect();

    let client = room.client();
    let index = client.search_index();
    let guard = index.lock().await;
    let after = read_record(record_path).ok().flatten();
    if after.as_deref() != Some(record_before) {
        drop(guard);
        return Ok(None);
    }
    let state = MembershipState {
        generation: generation_hash(record_before),
        ids,
    };
    let len = state.ids.len();
    match write_snapshot(room_dir, &state) {
        Ok(bytes_written) => {
            counters.add(COUNTER_METADATA_BYTES_WRITTEN, bytes_written);
        }
        Err(_) => {
            drop(guard);
            return Ok(None);
        }
    }
    let entry = Arc::new(RwLock::new(state));
    insert_cached(room_dir, entry.clone(), len);
    counters.add(COUNTER_REBUILDS, 1);
    drop(guard);
    Ok(Some(entry))
}

/// The commit record observed before a write.
#[derive(Clone, Copy)]
pub(super) enum CommitBase<'a> {
    /// No committed index existed (the record was absent).
    Missing,
    /// The exact bytes of the committed record.
    Present(&'a [u8]),
    /// The record could not be read, so it proves nothing.
    Unknown,
}

/// Advance the metadata after a commit through the crawler.
///
/// `added` is the batch's newly committed ordinary-message ids; `Some(&[])`
/// records a generation advance with unchanged membership (a merge). `None`
/// leaves the metadata stale for complex writes. Returns whether the commit
/// record changed.
pub(super) fn record_commit(
    room_dir: &Path,
    record_path: &Path,
    before: CommitBase<'_>,
    added: Option<&[OwnedEventId]>,
    counters: &DiagnosticCounterContext,
) -> bool {
    let after = match read_record(record_path) {
        Ok(after) => after,
        Err(_) => return true,
    };
    let unchanged = match (before, after.as_deref()) {
        (CommitBase::Present(before), Some(after)) => before == after,
        (CommitBase::Missing, None) => true,
        _ => false,
    };
    if unchanged {
        return false;
    }
    let Some(after) = after else {
        return true;
    };
    let Some(added) = added else {
        return true;
    };
    let after_generation = generation_hash(&after);
    match before {
        CommitBase::Present(before) => {
            let before_generation = generation_hash(before);
            let Some(entry) = cached(room_dir) else {
                return true;
            };
            let mut state = entry.write().unwrap_or_else(|error| error.into_inner());
            if state.generation != before_generation {
                return true;
            }
            let hashes: Vec<[u8; 32]> = added.iter().map(|id| event_fingerprint(id)).collect();
            match append_log(room_dir, before_generation, after_generation, &hashes) {
                Ok(bytes) => {
                    counters.add(COUNTER_METADATA_BYTES_WRITTEN, bytes);
                    state.generation = after_generation;
                    state.ids.extend(hashes);
                    let len = state.ids.len();
                    drop(state);
                    note_cached_len(room_dir, len);
                }
                Err(_) => {
                    // Leave the old generation cached; the next lookup sees a
                    // mismatch and rebuilds from the committed index.
                }
            }
        }
        CommitBase::Missing => {
            let state = MembershipState {
                generation: after_generation,
                ids: added.iter().map(|id| event_fingerprint(id)).collect(),
            };
            let len = state.ids.len();
            if let Ok(bytes) = write_snapshot(room_dir, &state) {
                counters.add(COUNTER_METADATA_BYTES_WRITTEN, bytes);
                let entry = Arc::new(RwLock::new(state));
                insert_cached(room_dir, entry, len);
            }
        }
        CommitBase::Unknown => {}
    }
    true
}
