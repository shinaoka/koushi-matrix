//! Authenticated committed-membership metadata for the crawler's write-through
//! (#2770).
//!
//! Opening a room's Tantivy reader decrypts every index component, so a
//! membership check for a handful of roots must not need one. Alongside the
//! encrypted index this module keeps keyed fingerprints of the primary event
//! ids the committed index holds, bound to the exact bytes of the room's commit
//! record (`meta.json`) and to a manifest of its component files. Every Tantivy
//! commit, an empty one included, rewrites that record, so the binding changes
//! on every commit.
//!
//! The snapshot and append-only log live under the room's index directory and
//! are authenticated with the search-index key. A write through the crawler
//! appends the ids it committed, in time proportional to the batch; a merge
//! appends an empty generation advance. Any other writer (the SDK's live
//! subscriber, an interrupted update, a pre-existing index without metadata)
//! leaves the metadata missing or stale, and the caller falls back to the SDK
//! lookup and rebuilds the metadata from the committed index.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use hmac::{Hmac, Mac};
use koushi_diagnostics::DiagnosticCounterContext;
use matrix_sdk::{
    Room,
    ruma::{EventId, OwnedEventId},
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{MatrixSearchError, index_write::read_record, matrix_search_error_from_index};

type HmacSha256 = Hmac<Sha256>;
type Manifest = BTreeMap<String, u64>;
type DecodedLogRecord = ([u8; 32], [u8; 32], Vec<[u8; 32]>, Manifest);

pub(super) const COUNTER_FAST_LOOKUPS: &str = "search_membership_fast_lookups";
pub(super) const COUNTER_FALLBACK_LOOKUPS: &str = "search_membership_fallback_lookups";
pub(super) const COUNTER_READER_BUILDS: &str = "search_membership_reader_builds";
pub(super) const COUNTER_REBUILDS: &str = "search_membership_rebuilds";
pub(super) const COUNTER_EFFECTIVE_WRITES: &str = "search_membership_effective_writes";
pub(super) const COUNTER_METADATA_BYTES_READ: &str = "search_membership_metadata_bytes_read";
pub(super) const COUNTER_METADATA_BYTES_WRITTEN: &str = "search_membership_metadata_bytes_written";

const SNAPSHOT_FILE: &str = "koushi-membership-v2.snap";
const LOG_FILE: &str = "koushi-membership-v2.log";
const SNAPSHOT_MAGIC: &[u8; 8] = b"KMSNAP02";
const LOG_MAGIC: &[u8; 8] = b"KMLOG002";
const DIGEST_LEN: usize = 32;
const GENERATION_LEN: usize = 32;
const SNAPSHOT_HEADER_LEN: usize = 8 + GENERATION_LEN + 8 + 4;
const LOG_HEADER_LEN: usize = 8 + 4;
const LOG_PAYLOAD_HEADER_LEN: usize = GENERATION_LEN + GENERATION_LEN + 4;
const COMPACT_LOG_BYTES: u64 = 1024 * 1024;

/// Bound the in-memory membership metadata across rooms.
const MAX_CACHE_ROOMS: usize = 64;
const MAX_CACHE_IDS: usize = 2_000_000;
const MAX_VERIFIED_ROOMS: usize = 64;
/// One reader build covers the 100k and 1M acceptance scales.
const REBUILD_FIRST_LIMIT: usize = 1_000_000;
const REBUILD_MAX_DOCS: usize = 2_000_000;

/// Search-index keys by index directory, registered when a store is built.
fn keys() -> &'static Mutex<HashMap<PathBuf, Zeroizing<String>>> {
    static KEYS: OnceLock<Mutex<HashMap<PathBuf, Zeroizing<String>>>> = OnceLock::new();
    KEYS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn register_key(directory: &Path, key: &str) {
    let mut keys = keys().lock().unwrap_or_else(|error| error.into_inner());
    keys.insert(directory.to_owned(), Zeroizing::new(key.to_owned()));
}

pub(super) fn key_for_directory(directory: &Path) -> Option<Zeroizing<String>> {
    let keys = keys().lock().unwrap_or_else(|error| error.into_inner());
    keys.get(directory).cloned()
}

#[derive(Default)]
pub(super) struct MembershipState {
    generation: [u8; 32],
    key_tag: [u8; 32],
    ids: HashSet<[u8; 32]>,
    manifest: Manifest,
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
        if !self.entries.contains_key(path) {
            return;
        }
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

fn remove_cached(room_dir: &Path) {
    lock_cache().remove(room_dir);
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
    verified_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(room_dir);
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
}

fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
            dev: meta.dev(),
            ino: meta.ino(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        }
    }
    #[cfg(not(unix))]
    {
        FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

#[derive(Clone)]
struct VerifiedSnapshot {
    key_tag: [u8; 32],
    generation: [u8; 32],
    manifest: Manifest,
    ids_offset: u64,
    ids_count: u64,
    stamp: FileStamp,
}

fn verified_cache() -> &'static Mutex<HashMap<PathBuf, VerifiedSnapshot>> {
    static VERIFIED: OnceLock<Mutex<HashMap<PathBuf, VerifiedSnapshot>>> = OnceLock::new();
    VERIFIED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn verified_get(room_dir: &Path) -> Option<VerifiedSnapshot> {
    verified_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(room_dir)
        .cloned()
}

fn verified_insert(room_dir: &Path, snapshot: VerifiedSnapshot) {
    let mut cache = verified_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if cache.len() >= MAX_VERIFIED_ROOMS
        && !cache.contains_key(room_dir)
        && let Some(victim) = cache.keys().next().cloned()
    {
        cache.remove(&victim);
    }
    cache.insert(room_dir.to_owned(), snapshot);
}

fn verified_remove(room_dir: &Path) {
    verified_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(room_dir);
}

fn generation_hash(record: &[u8]) -> [u8; 32] {
    Sha256::digest(record).into()
}

fn key_tag(key: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"koushi-search-membership-key-v2\0");
    hash.update(key);
    hash.finalize().into()
}

fn event_fingerprint(key: &[u8], id: &EventId) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(b"koushi-search-membership-event-v2\0");
    mac.update(id.as_bytes());
    mac.finalize().into_bytes().into()
}

fn mac_bytes(key: &[u8], bytes: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(bytes);
    mac.finalize().into_bytes().into()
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

fn component_manifest(room_dir: &Path) -> io::Result<Manifest> {
    let mut manifest = BTreeMap::new();
    for entry in fs::read_dir(room_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name == "meta.json"
            || name == "seshat-index.key"
            || name == SNAPSHOT_FILE
            || name == LOG_FILE
            || name.starts_with('.')
        {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.is_file() {
            manifest.insert(name.to_owned(), meta.len());
        }
    }
    Ok(manifest)
}

fn manifest_matches(room_dir: &Path, manifest: &Manifest) -> bool {
    manifest.iter().all(|(name, size)| {
        fs::metadata(room_dir.join(name)).is_ok_and(|meta| meta.is_file() && meta.len() == *size)
    })
}

fn encode_manifest(manifest: &Manifest) -> io::Result<Vec<u8>> {
    let count = u32::try_from(manifest.len()).map_err(|_| invalid_data("manifest count"))?;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&count.to_le_bytes());
    for (name, size) in manifest {
        let len = u32::try_from(name.len()).map_err(|_| invalid_data("manifest name length"))?;
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
    }
    Ok(bytes)
}

fn decode_manifest(bytes: &[u8], offset: &mut usize) -> io::Result<Manifest> {
    let count = take_u32(bytes, offset)? as usize;
    let mut manifest = BTreeMap::new();
    for _ in 0..count {
        let len = take_u32(bytes, offset)? as usize;
        let name_end = offset
            .checked_add(len)
            .ok_or_else(|| invalid_data("manifest name length overflow"))?;
        if name_end > bytes.len() {
            return Err(invalid_data("manifest name is truncated"));
        }
        let name = std::str::from_utf8(&bytes[*offset..name_end])
            .map_err(|_| invalid_data("manifest name is not utf-8"))?
            .to_owned();
        *offset = name_end;
        let size = take_u64(bytes, offset)?;
        manifest.insert(name, size);
    }
    Ok(manifest)
}

fn take_u32(bytes: &[u8], offset: &mut usize) -> io::Result<u32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| invalid_data("integer overflow"))?;
    if end > bytes.len() {
        return Err(invalid_data("record is truncated"));
    }
    let value = u32::from_le_bytes(bytes[*offset..end].try_into().expect("four bytes"));
    *offset = end;
    Ok(value)
}

fn take_u64(bytes: &[u8], offset: &mut usize) -> io::Result<u64> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| invalid_data("integer overflow"))?;
    if end > bytes.len() {
        return Err(invalid_data("record is truncated"));
    }
    let value = u64::from_le_bytes(bytes[*offset..end].try_into().expect("eight bytes"));
    *offset = end;
    Ok(value)
}

fn parse_snapshot(
    key: &[u8],
    bytes: &[u8],
    collect_ids: bool,
) -> io::Result<(MembershipState, u64, u64)> {
    if bytes.len() < SNAPSHOT_HEADER_LEN + DIGEST_LEN {
        return Err(invalid_data("membership snapshot is truncated"));
    }
    if &bytes[..8] != SNAPSHOT_MAGIC {
        return Err(invalid_data("membership snapshot magic mismatch"));
    }
    let body = &bytes[..bytes.len() - DIGEST_LEN];
    let digest = &bytes[bytes.len() - DIGEST_LEN..];
    if mac_bytes(key, body).as_slice() != digest {
        return Err(invalid_data("membership snapshot authentication mismatch"));
    }
    let generation: [u8; GENERATION_LEN] = bytes[8..8 + GENERATION_LEN]
        .try_into()
        .map_err(|_| invalid_data("membership snapshot generation"))?;
    let mut offset = 8 + GENERATION_LEN;
    let count = take_u64(bytes, &mut offset)?;
    let count_usize =
        usize::try_from(count).map_err(|_| invalid_data("membership snapshot count"))?;
    let manifest = decode_manifest(body, &mut offset)?;
    let ids_offset = offset;
    let ids_len = count_usize
        .checked_mul(DIGEST_LEN)
        .ok_or_else(|| invalid_data("membership snapshot count overflow"))?;
    if body.len() != ids_offset + ids_len {
        return Err(invalid_data("membership snapshot length mismatch"));
    }
    let mut ids = HashSet::with_capacity(if collect_ids { count_usize } else { 0 });
    let mut previous: Option<[u8; 32]> = None;
    for chunk in body[ids_offset..].chunks_exact(DIGEST_LEN) {
        let id: [u8; 32] = chunk.try_into().expect("chunk is digest length");
        if previous.is_some_and(|previous| previous > id) {
            return Err(invalid_data("membership snapshot ids are not sorted"));
        }
        previous = Some(id);
        if collect_ids {
            ids.insert(id);
        }
    }
    Ok((
        MembershipState {
            generation,
            key_tag: key_tag(key),
            ids,
            manifest,
        },
        ids_offset as u64,
        count,
    ))
}

fn decode_log_record(key: &[u8], bytes: &[u8], offset: &mut usize) -> io::Result<DecodedLogRecord> {
    if bytes.len() - *offset < LOG_HEADER_LEN + LOG_PAYLOAD_HEADER_LEN + DIGEST_LEN {
        return Err(invalid_data("membership log record is truncated"));
    }
    if &bytes[*offset..*offset + 8] != LOG_MAGIC {
        return Err(invalid_data("membership log magic mismatch"));
    }
    let payload_len = u32::from_le_bytes(
        bytes[*offset + 8..*offset + 12]
            .try_into()
            .expect("four bytes"),
    ) as usize;
    let body_len = LOG_HEADER_LEN
        .checked_add(payload_len)
        .ok_or_else(|| invalid_data("membership log length overflow"))?;
    let record_len = body_len
        .checked_add(DIGEST_LEN)
        .ok_or_else(|| invalid_data("membership log length overflow"))?;
    if bytes.len() - *offset < record_len {
        return Err(invalid_data("membership log record is truncated"));
    }
    let body = &bytes[*offset..*offset + body_len];
    let digest = &bytes[*offset + body_len..*offset + record_len];
    if mac_bytes(key, body).as_slice() != digest {
        return Err(invalid_data("membership log authentication mismatch"));
    }
    let payload = &bytes[*offset + LOG_HEADER_LEN..*offset + body_len];
    let mut cursor = 0usize;
    if payload.len() < LOG_PAYLOAD_HEADER_LEN {
        return Err(invalid_data("membership log payload is truncated"));
    }
    let from: [u8; GENERATION_LEN] = payload[..GENERATION_LEN]
        .try_into()
        .expect("generation length");
    cursor += GENERATION_LEN;
    let to: [u8; GENERATION_LEN] = payload[cursor..cursor + GENERATION_LEN]
        .try_into()
        .expect("generation length");
    cursor += GENERATION_LEN;
    let count = take_u32(payload, &mut cursor)? as usize;
    let hashes_len = count
        .checked_mul(DIGEST_LEN)
        .ok_or_else(|| invalid_data("membership log count overflow"))?;
    if cursor + hashes_len > payload.len() {
        return Err(invalid_data("membership log payload length mismatch"));
    }
    let mut hashes = Vec::with_capacity(count);
    for chunk in payload[cursor..cursor + hashes_len].chunks_exact(DIGEST_LEN) {
        hashes.push(chunk.try_into().expect("chunk is digest length"));
    }
    cursor += hashes_len;
    let manifest = decode_manifest(payload, &mut cursor)?;
    if cursor != payload.len() {
        return Err(invalid_data("membership log payload has trailing bytes"));
    }
    *offset += record_len;
    Ok((from, to, hashes, manifest))
}

fn apply_log(key: &[u8], state: &mut MembershipState, bytes: &[u8]) -> io::Result<()> {
    let mut offset = 0usize;
    while offset < bytes.len() {
        let (from, to, hashes, manifest) = decode_log_record(key, bytes, &mut offset)?;
        if from != state.generation {
            return Err(invalid_data("membership log generation mismatch"));
        }
        state.ids.extend(hashes);
        state.manifest = manifest;
        state.generation = to;
    }
    Ok(())
}

fn scan_log(
    key: &[u8],
    bytes: &[u8],
    start_generation: [u8; 32],
    wanted: &HashMap<[u8; 32], Vec<OwnedEventId>>,
    held: &mut HashSet<OwnedEventId>,
) -> io::Result<([u8; 32], Option<Manifest>)> {
    let mut generation = start_generation;
    let mut manifest = None;
    let mut offset = 0usize;
    while offset < bytes.len() {
        let (from, to, hashes, record_manifest) = decode_log_record(key, bytes, &mut offset)?;
        if from != generation {
            return Err(invalid_data("membership log generation mismatch"));
        }
        for hash in hashes {
            if let Some(ids) = wanted.get(&hash) {
                held.extend(ids.iter().cloned());
            }
        }
        manifest = Some(record_manifest);
        generation = to;
    }
    Ok((generation, manifest))
}

fn read_disk(
    key: &[u8],
    room_dir: &Path,
    counters: &DiagnosticCounterContext,
) -> io::Result<Option<(MembershipState, u64)>> {
    let snapshot = match fs::read(snapshot_path(room_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes_read = snapshot.len() as u64;
    let (mut state, _, _) = parse_snapshot(key, &snapshot, true)?;
    match fs::read(log_path(room_dir)) {
        Ok(log) => {
            bytes_read += log.len() as u64;
            apply_log(key, &mut state, &log)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    counters.add(COUNTER_METADATA_BYTES_READ, bytes_read);
    Ok(Some((state, bytes_read)))
}

fn write_chunk(
    writer: &mut BufWriter<&mut File>,
    hasher: &mut HmacSha256,
    bytes: &[u8],
) -> io::Result<()> {
    hasher.update(bytes);
    writer.write_all(bytes)
}

fn write_snapshot(key: &[u8], room_dir: &Path, state: &MembershipState) -> io::Result<u64> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(room_dir)?;
    let temp_path = room_dir.join(format!(
        ".{SNAPSHOT_FILE}.tmp-{}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> io::Result<u64> {
        let mut ids: Vec<[u8; 32]> = state.ids.iter().copied().collect();
        ids.sort_unstable();
        let manifest = encode_manifest(&state.manifest)?;
        let mut header = Vec::with_capacity(SNAPSHOT_HEADER_LEN);
        header.extend_from_slice(SNAPSHOT_MAGIC);
        header.extend_from_slice(&state.generation);
        header.extend_from_slice(&(ids.len() as u64).to_le_bytes());
        header.extend_from_slice(&manifest);
        let mut file = File::create(&temp_path)?;
        let mut writer = BufWriter::new(&mut file);
        let mut hasher = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
        write_chunk(&mut writer, &mut hasher, &header)?;
        let mut chunk = Vec::with_capacity(DIGEST_LEN * 256);
        for id in &ids {
            chunk.extend_from_slice(id);
            if chunk.len() >= DIGEST_LEN * 256 {
                write_chunk(&mut writer, &mut hasher, &chunk)?;
                chunk.clear();
            }
        }
        if !chunk.is_empty() {
            write_chunk(&mut writer, &mut hasher, &chunk)?;
        }
        let digest = hasher.finalize().into_bytes();
        writer.write_all(&digest)?;
        writer.flush()?;
        drop(writer);
        drop(file);
        fs::rename(&temp_path, snapshot_path(room_dir))?;
        let _ = fs::remove_file(log_path(room_dir));
        Ok((header.len() + ids.len() * DIGEST_LEN + DIGEST_LEN) as u64)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

fn append_log(
    key: &[u8],
    room_dir: &Path,
    from: [u8; 32],
    to: [u8; 32],
    added: &[[u8; 32]],
    manifest: &Manifest,
) -> io::Result<u64> {
    fs::create_dir_all(room_dir)?;
    let manifest = encode_manifest(manifest)?;
    let count = u32::try_from(added.len()).map_err(|_| invalid_data("membership log count"))?;
    let payload_len = LOG_PAYLOAD_HEADER_LEN + added.len() * DIGEST_LEN + manifest.len();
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
    body.extend_from_slice(&manifest);
    let digest = mac_bytes(key, &body);
    body.extend_from_slice(&digest);
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path(room_dir))?;
    file.write_all(&body)?;
    file.flush()?;
    Ok(body.len() as u64)
}

fn verified_snapshot(
    key: &[u8],
    room_dir: &Path,
    key_tag: [u8; 32],
    counters: &DiagnosticCounterContext,
) -> Option<VerifiedSnapshot> {
    let path = snapshot_path(room_dir);
    let meta = fs::metadata(&path).ok()?;
    let stamp = file_stamp(&meta);
    if let Some(snapshot) = verified_get(room_dir)
        && snapshot.key_tag == key_tag
        && snapshot.stamp == stamp
    {
        return Some(snapshot);
    }
    let bytes = fs::read(&path).ok()?;
    counters.add(COUNTER_METADATA_BYTES_READ, bytes.len() as u64);
    let (state, ids_offset, count) = parse_snapshot(key, &bytes, false).ok()?;
    let snapshot = VerifiedSnapshot {
        key_tag,
        generation: state.generation,
        manifest: state.manifest,
        ids_offset,
        ids_count: count,
        stamp,
    };
    verified_insert(room_dir, snapshot.clone());
    Some(snapshot)
}

fn sorted_contains(
    file: &mut File,
    ids_offset: u64,
    count: u64,
    target: [u8; 32],
) -> io::Result<bool> {
    let mut low = 0u64;
    let mut high = count;
    let mut buffer = [0u8; DIGEST_LEN];
    while low < high {
        let mid = low + (high - low) / 2;
        file.seek(SeekFrom::Start(ids_offset + mid * DIGEST_LEN as u64))?;
        file.read_exact(&mut buffer)?;
        match buffer.cmp(&target) {
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
            std::cmp::Ordering::Equal => return Ok(true),
        }
    }
    Ok(false)
}

fn point_lookup(
    key: &[u8],
    room_dir: &Path,
    key_tag: [u8; 32],
    record_generation: [u8; 32],
    roots: &HashSet<OwnedEventId>,
    counters: &DiagnosticCounterContext,
) -> Option<HashSet<OwnedEventId>> {
    let snapshot = verified_snapshot(key, room_dir, key_tag, counters)?;
    let mut wanted: HashMap<[u8; 32], Vec<OwnedEventId>> = HashMap::new();
    for root in roots {
        wanted
            .entry(event_fingerprint(key, root))
            .or_default()
            .push(root.clone());
    }
    let mut held = HashSet::new();
    let mut file = File::open(snapshot_path(room_dir)).ok()?;
    for (hash, ids) in &wanted {
        if sorted_contains(&mut file, snapshot.ids_offset, snapshot.ids_count, *hash).ok()? {
            held.extend(ids.iter().cloned());
        }
    }
    let mut generation = snapshot.generation;
    let mut manifest = snapshot.manifest.clone();
    match fs::read(log_path(room_dir)) {
        Ok(log) => {
            counters.add(COUNTER_METADATA_BYTES_READ, log.len() as u64);
            let (next_generation, last_manifest) =
                scan_log(key, &log, generation, &wanted, &mut held).ok()?;
            generation = next_generation;
            if let Some(last_manifest) = last_manifest {
                manifest = last_manifest;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    if generation != record_generation {
        return None;
    }
    if !manifest_matches(room_dir, &manifest) {
        verified_remove(room_dir);
        return None;
    }
    Some(held)
}

fn lookup_roots(
    state: &MembershipState,
    key: &[u8],
    roots: &HashSet<OwnedEventId>,
) -> HashSet<OwnedEventId> {
    roots
        .iter()
        .filter(|root| state.ids.contains(&event_fingerprint(key, root)))
        .cloned()
        .collect()
}

/// The committed primary ids for `roots`, when valid metadata for this exact
/// commit record exists. `None` means missing or stale evidence.
pub(super) fn lookup(
    room_dir: &Path,
    key: &[u8],
    record: &[u8],
    roots: &HashSet<OwnedEventId>,
    counters: &DiagnosticCounterContext,
) -> Option<HashSet<OwnedEventId>> {
    let generation = generation_hash(record);
    let tag = key_tag(key);
    if let Some(entry) = cached(room_dir) {
        let state = entry.read().unwrap_or_else(|error| error.into_inner());
        if state.generation == generation && state.key_tag == tag {
            if !manifest_matches(room_dir, &state.manifest) {
                drop(state);
                remove_cached(room_dir);
                verified_remove(room_dir);
                return None;
            }
            counters.add(COUNTER_FAST_LOOKUPS, 1);
            return Some(lookup_roots(&state, key, roots));
        }
    }
    let held = point_lookup(key, room_dir, tag, generation, roots, counters)?;
    counters.add(COUNTER_FAST_LOOKUPS, 1);
    Some(held)
}

pub(super) fn lookup_shared(
    entry: &SharedState,
    key: &[u8],
    roots: &HashSet<OwnedEventId>,
) -> HashSet<OwnedEventId> {
    let state = entry.read().unwrap_or_else(|error| error.into_inner());
    lookup_roots(&state, key, roots)
}

/// Whether the room's metadata is valid for the exact commit record bytes.
pub(super) fn is_valid_at(
    room_dir: &Path,
    key: &[u8],
    record: &[u8],
    counters: &DiagnosticCounterContext,
) -> bool {
    let generation = generation_hash(record);
    let tag = key_tag(key);
    if let Some(entry) = cached(room_dir) {
        let state = entry.read().unwrap_or_else(|error| error.into_inner());
        if state.generation == generation
            && state.key_tag == tag
            && manifest_matches(room_dir, &state.manifest)
        {
            return true;
        }
    }
    point_lookup(key, room_dir, tag, generation, &HashSet::new(), counters).is_some()
}

/// Rebuild the room's complete primary membership from the committed index.
///
/// The search runs without the writer lock; the result is accepted only if the
/// commit record did not change before the lock was taken, and the snapshot is
/// written while holding it.
pub(super) async fn rebuild(
    room: &Room,
    room_dir: &Path,
    key: &[u8],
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
        .map(|(_, event_id)| event_fingerprint(key, &event_id))
        .collect();

    let client = room.client();
    let index = client.search_index();
    let guard = index.lock().await;
    let after = read_record(record_path).ok().flatten();
    if after.as_deref() != Some(record_before) {
        drop(guard);
        return Ok(None);
    }
    let manifest = match component_manifest(room_dir) {
        Ok(manifest) => manifest,
        Err(_) => {
            drop(guard);
            return Ok(None);
        }
    };
    let state = MembershipState {
        generation: generation_hash(record_before),
        key_tag: key_tag(key),
        ids,
        manifest,
    };
    let len = state.ids.len();
    match write_snapshot(key, room_dir, &state) {
        Ok(bytes_written) => {
            counters.add(COUNTER_METADATA_BYTES_WRITTEN, bytes_written);
        }
        Err(_) => {
            drop(guard);
            return Ok(None);
        }
    }
    verified_remove(room_dir);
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

fn maybe_compact(
    key: &[u8],
    room_dir: &Path,
    key_tag: [u8; 32],
    counters: &DiagnosticCounterContext,
) {
    let Ok(log_meta) = fs::metadata(log_path(room_dir)) else {
        return;
    };
    if log_meta.len() <= COMPACT_LOG_BYTES {
        return;
    }
    let Ok(Some((state, _))) = read_disk(key, room_dir, counters) else {
        return;
    };
    if state.key_tag != key_tag {
        return;
    }
    let len = state.ids.len();
    if write_snapshot(key, room_dir, &state).is_ok() {
        verified_remove(room_dir);
        let entry = Arc::new(RwLock::new(state));
        insert_cached(room_dir, entry, len);
    }
}

/// Advance the metadata after a commit through the crawler.
///
/// `added` is the batch's newly committed ordinary-message ids; `Some(&[])`
/// records a generation advance with unchanged membership (a merge). `None`
/// leaves the metadata stale for complex writes. Returns whether the commit
/// record changed.
pub(super) fn record_commit(
    room_dir: &Path,
    key: &[u8],
    record_path: &Path,
    before: CommitBase<'_>,
    prior_valid: Option<bool>,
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
    let tag = key_tag(key);
    let Ok(manifest) = component_manifest(room_dir) else {
        return true;
    };
    let hashes: Vec<[u8; 32]> = added.iter().map(|id| event_fingerprint(key, id)).collect();
    match before {
        CommitBase::Present(before) => {
            let before_generation = generation_hash(before);
            let valid = match prior_valid {
                Some(valid) => valid,
                None => {
                    let cached_valid = cached(room_dir).is_some_and(|entry| {
                        let state = entry.read().unwrap_or_else(|error| error.into_inner());
                        state.generation == before_generation
                            && state.key_tag == tag
                            && manifest_matches(room_dir, &state.manifest)
                    });
                    cached_valid
                        || point_lookup(
                            key,
                            room_dir,
                            tag,
                            before_generation,
                            &HashSet::new(),
                            counters,
                        )
                        .is_some()
                }
            };
            if !valid {
                return true;
            }
            match append_log(
                key,
                room_dir,
                before_generation,
                after_generation,
                &hashes,
                &manifest,
            ) {
                Ok(bytes) => {
                    counters.add(COUNTER_METADATA_BYTES_WRITTEN, bytes);
                    if let Some(entry) = cached(room_dir) {
                        let mut state = entry.write().unwrap_or_else(|error| error.into_inner());
                        if state.generation == before_generation && state.key_tag == tag {
                            state.generation = after_generation;
                            state.ids.extend(hashes);
                            state.manifest = manifest;
                            let len = state.ids.len();
                            drop(state);
                            note_cached_len(room_dir, len);
                        }
                    }
                    maybe_compact(key, room_dir, tag, counters);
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
                key_tag: tag,
                ids: hashes.into_iter().collect(),
                manifest,
            };
            let len = state.ids.len();
            if let Ok(bytes) = write_snapshot(key, room_dir, &state) {
                counters.add(COUNTER_METADATA_BYTES_WRITTEN, bytes);
                verified_remove(room_dir);
                let entry = Arc::new(RwLock::new(state));
                insert_cached(room_dir, entry, len);
            }
        }
        CommitBase::Unknown => {}
    }
    true
}
