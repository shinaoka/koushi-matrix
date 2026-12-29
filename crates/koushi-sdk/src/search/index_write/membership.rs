//! Authenticated local committed-membership metadata store and bounded
//! aggregate instrumentation for crawler search-index checks (#2770).
//!
//! Stores each committed room segment's `(doc_id, event_id, original_event_id)`
//! membership in `<search_index_dir>/<room_id>/koushi-membership.sqlite3`,
//! cryptographically bound to `SHA-256(meta.json)` and protected under the
//! room's existing `seshat-index.key` (ChaCha20-Poly1305 AEAD payloads +
//! HMAC-SHA256 blind indexes). Missing, stale, unreadable, or tampered metadata
//! never trusts stale answers and recovers via incremental segment sync or
//! fallback to the SDK's full-text lookup.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use chacha20poly1305::{
    ChaCha20Poly1305, Key, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use hmac::{Hmac, Mac};
use koushi_diagnostics::DiagnosticCounterContext;
use matrix_sdk::ruma::OwnedEventId;
use rand::RngCore;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, types::Value as SqlValue};
use sha2::{Digest, Sha256};

use super::segment_sync::{self, RoomCryptoKeys, RoomProtection, SegmentIoStats, SegmentReadError};
use crate::MatrixSearchIndexKey;

const MEMBERSHIP_DB_FILE: &str = "koushi-membership.sqlite3";
const SCHEMA_VERSION: i64 = 1;
const TAG_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const MAX_CACHED_ROOM_KEYS: usize = 256;
const SQLITE_LOOKUP_CHUNK_SIZE: usize = 200;

/// Bounded, content-free aggregate counters for crawler search-index membership
/// lookups and writes (#2770).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixSearchMembershipDiagnostics {
    /// Total membership lookup attempts made by `index_room_events_now`.
    pub lookups_total: u64,
    /// Lookups satisfied by narrow authenticated local membership metadata
    /// without constructing a full Tantivy `IndexReader`.
    pub fast_hits_total: u64,
    /// Full Tantivy `IndexReader` builds triggered by crawler membership checks
    /// (fallback `held_documents` queries).
    pub reader_builds_total: u64,
    /// Fallback lookups to the SDK's full-text search authority.
    pub fallback_lookups_total: u64,
    /// Cumulative component bytes opened/decrypted during crawler membership
    /// checks and narrow metadata syncs.
    pub component_bytes_opened_total: u64,
    /// Cumulative component files opened during crawler membership checks and
    /// narrow metadata syncs.
    pub component_files_opened_total: u64,
    /// Narrow metadata syncs/rebuilds from Tantivy segment files.
    pub metadata_syncs_total: u64,
    /// Component bytes opened during narrow metadata segment syncs (also
    /// counted in `component_bytes_opened_total`).
    pub metadata_sync_bytes_total: u64,
    /// Effective write batches committed via `bulk_handle_timeline_event`.
    pub effective_writes_total: u64,
    /// Total timeline events handed to `bulk_handle_timeline_event`.
    pub effective_events_written_total: u64,
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct KeyCacheEntryKey {
    room_dir: PathBuf,
    keyfile_sha256: [u8; 32],
    passphrase_sha256: [u8; 32],
}

#[derive(Default)]
struct BoundedKeyCache {
    order: VecDeque<KeyCacheEntryKey>,
    entries: HashMap<KeyCacheEntryKey, Arc<RoomCryptoKeys>>,
}

impl BoundedKeyCache {
    fn get(&self, key: &KeyCacheEntryKey) -> Option<Arc<RoomCryptoKeys>> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: KeyCacheEntryKey, value: Arc<RoomCryptoKeys>) {
        if let Some(existing) = self.entries.get_mut(&key) {
            *existing = value;
            return;
        }
        while self.entries.len() >= MAX_CACHED_ROOM_KEYS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
    }
}

/// Session-scoped runtime state and bounded aggregate counters for crawler
/// membership checks.
#[derive(Default)]
pub(crate) struct SearchMembershipRuntime {
    lookups_total: AtomicU64,
    fast_hits_total: AtomicU64,
    reader_builds_total: AtomicU64,
    fallback_lookups_total: AtomicU64,
    component_bytes_opened_total: AtomicU64,
    component_files_opened_total: AtomicU64,
    metadata_syncs_total: AtomicU64,
    metadata_sync_bytes_total: AtomicU64,
    effective_writes_total: AtomicU64,
    effective_events_written_total: AtomicU64,
    key_cache: Mutex<BoundedKeyCache>,
    pub(super) bundle_cache: Mutex<super::BundleCache>,
}

impl SearchMembershipRuntime {
    pub(crate) fn snapshot(&self) -> MatrixSearchMembershipDiagnostics {
        MatrixSearchMembershipDiagnostics {
            lookups_total: self.lookups_total.load(Ordering::Relaxed),
            fast_hits_total: self.fast_hits_total.load(Ordering::Relaxed),
            reader_builds_total: self.reader_builds_total.load(Ordering::Relaxed),
            fallback_lookups_total: self.fallback_lookups_total.load(Ordering::Relaxed),
            component_bytes_opened_total: self.component_bytes_opened_total.load(Ordering::Relaxed),
            component_files_opened_total: self.component_files_opened_total.load(Ordering::Relaxed),
            metadata_syncs_total: self.metadata_syncs_total.load(Ordering::Relaxed),
            metadata_sync_bytes_total: self.metadata_sync_bytes_total.load(Ordering::Relaxed),
            effective_writes_total: self.effective_writes_total.load(Ordering::Relaxed),
            effective_events_written_total: self
                .effective_events_written_total
                .load(Ordering::Relaxed),
        }
    }

    pub(crate) fn record_component_io(
        &self,
        counters: &DiagnosticCounterContext,
        opened_files_delta: u64,
        decrypted_bytes_delta: u64,
    ) {
        if opened_files_delta == 0 && decrypted_bytes_delta == 0 {
            return;
        }
        let files = self
            .component_files_opened_total
            .fetch_add(opened_files_delta, Ordering::Relaxed)
            + opened_files_delta;
        let bytes = self
            .component_bytes_opened_total
            .fetch_add(decrypted_bytes_delta, Ordering::Relaxed)
            + decrypted_bytes_delta;
        counters.set("search_membership_component_files_opened_total", files);
        counters.set("search_membership_component_bytes_opened_total", bytes);
    }

    pub(crate) fn record_fallback_lookup(
        &self,
        counters: &DiagnosticCounterContext,
        opened_files_delta: u64,
        decrypted_bytes_delta: u64,
    ) {
        let lookups = self.lookups_total.fetch_add(1, Ordering::Relaxed) + 1;
        let fallbacks = self.fallback_lookups_total.fetch_add(1, Ordering::Relaxed) + 1;
        let readers = self.reader_builds_total.fetch_add(1, Ordering::Relaxed) + 1;
        let files = self
            .component_files_opened_total
            .fetch_add(opened_files_delta, Ordering::Relaxed)
            + opened_files_delta;
        let bytes = self
            .component_bytes_opened_total
            .fetch_add(decrypted_bytes_delta, Ordering::Relaxed)
            + decrypted_bytes_delta;
        counters.set("search_membership_lookups_total", lookups);
        counters.set("search_membership_fallback_lookups_total", fallbacks);
        counters.set("search_membership_reader_builds_total", readers);
        counters.set("search_membership_component_files_opened_total", files);
        counters.set("search_membership_component_bytes_opened_total", bytes);
    }

    pub(crate) fn record_fast_hit(&self, counters: &DiagnosticCounterContext) {
        let lookups = self.lookups_total.fetch_add(1, Ordering::Relaxed) + 1;
        let fast_hits = self.fast_hits_total.fetch_add(1, Ordering::Relaxed) + 1;
        counters.set("search_membership_lookups_total", lookups);
        counters.set("search_membership_fast_hits_total", fast_hits);
    }

    pub(crate) fn record_metadata_sync(
        &self,
        counters: &DiagnosticCounterContext,
        opened_files_delta: u64,
        opened_bytes_delta: u64,
    ) {
        let syncs = self.metadata_syncs_total.fetch_add(1, Ordering::Relaxed) + 1;
        let sync_bytes = self
            .metadata_sync_bytes_total
            .fetch_add(opened_bytes_delta, Ordering::Relaxed)
            + opened_bytes_delta;
        let files = self
            .component_files_opened_total
            .fetch_add(opened_files_delta, Ordering::Relaxed)
            + opened_files_delta;
        let bytes = self
            .component_bytes_opened_total
            .fetch_add(opened_bytes_delta, Ordering::Relaxed)
            + opened_bytes_delta;
        counters.set("search_membership_metadata_syncs_total", syncs);
        counters.set("search_membership_metadata_sync_bytes_total", sync_bytes);
        counters.set("search_membership_component_files_opened_total", files);
        counters.set("search_membership_component_bytes_opened_total", bytes);
    }

    pub(crate) fn record_effective_write(
        &self,
        counters: &DiagnosticCounterContext,
        events_written: u64,
    ) {
        let writes = self.effective_writes_total.fetch_add(1, Ordering::Relaxed) + 1;
        let events = self
            .effective_events_written_total
            .fetch_add(events_written, Ordering::Relaxed)
            + events_written;
        counters.set("search_membership_effective_writes_total", writes);
        counters.set("search_membership_effective_events_written_total", events);
    }

    /// Resolve room storage protection mode, reusing cached derived keys when
    /// `seshat-index.key` is unchanged. Fails closed (`Ok(None)`) if an
    /// encrypted index exists without the session's search index key.
    pub(super) fn resolve_protection(
        &self,
        room_dir: &Path,
        search_index_key: Option<&MatrixSearchIndexKey>,
    ) -> io::Result<Option<RoomProtection>> {
        let Some(keyfile_bytes) = segment_sync::read_keyfile_bytes(room_dir)? else {
            return match search_index_key {
                // Encrypted store configured, but room has no keyfile: fail closed
                // (do not store plaintext metadata for an encrypted store).
                Some(_) => Ok(None),
                // Unencrypted directory (test fixtures).
                None => Ok(Some(RoomProtection::Unencrypted)),
            };
        };

        let Some(passphrase) = search_index_key.map(MatrixSearchIndexKey::expose_key) else {
            // Encrypted index on disk, but caller did not supply a key: fail closed.
            return Ok(None);
        };

        let cache_key = KeyCacheEntryKey {
            room_dir: room_dir.to_path_buf(),
            keyfile_sha256: sha256_bytes(&keyfile_bytes),
            passphrase_sha256: sha256_bytes(passphrase.as_bytes()),
        };
        if let Some(keys) = self
            .key_cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(&cache_key)
        {
            return Ok(Some(RoomProtection::Encrypted(keys)));
        }

        let keys = Arc::new(segment_sync::unlock_room_keys(&keyfile_bytes, passphrase)?);
        self.key_cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(cache_key, keys.clone());
        Ok(Some(RoomProtection::Encrypted(keys)))
    }
}

/// Result of an optimistic read-only lookup against `koushi-membership.sqlite3`.
pub(super) enum OptimisticLookupResult {
    /// Metadata matched `meta.json`'s generation and answered the query.
    Hit(HashSet<OwnedEventId>),
    /// Metadata is missing, stale, corrupt, or unavailable; caller should sync
    /// under `SearchIndexGuard` or fall back to `held_documents`.
    NeedsSync,
}

/// Result of a locked sync+lookup under `SearchIndexGuard`.
pub(super) struct LockedLookupOutcome {
    pub(super) held: HashSet<OwnedEventId>,
    pub(super) sync_stats: Option<SegmentIoStats>,
}

/// Perform a read-only narrow membership lookup for `roots` bound to `raw_meta`.
/// Never modifies disk and never opens Tantivy segment files.
pub(super) fn lookup_optimistic(
    runtime: &SearchMembershipRuntime,
    room_dir: &Path,
    room_id: &str,
    raw_meta: &[u8],
    search_index_key: Option<&MatrixSearchIndexKey>,
    roots: &HashSet<OwnedEventId>,
) -> OptimisticLookupResult {
    if roots.is_empty() {
        return OptimisticLookupResult::Hit(HashSet::new());
    }
    let Ok(Some(protection)) = runtime.resolve_protection(room_dir, search_index_key) else {
        return OptimisticLookupResult::NeedsSync;
    };
    let db_path = room_dir.join(MEMBERSHIP_DB_FILE);
    if !db_path.is_file() {
        return OptimisticLookupResult::NeedsSync;
    }
    let gen_hash = sha256_bytes(raw_meta);
    let Ok(conn) = open_connection(&db_path, true) else {
        return OptimisticLookupResult::NeedsSync;
    };
    match lookup_verified_in_connection(&conn, room_id, &gen_hash, &protection, roots) {
        Ok(Some(held)) => OptimisticLookupResult::Hit(held),
        Ok(None) | Err(_) => OptimisticLookupResult::NeedsSync,
    }
}

/// Under `SearchIndexGuard`: ensure `koushi-membership.sqlite3` matches
/// `raw_meta` (incrementally syncing changed/new segments if needed) and query
/// `roots`. Returns `None` if narrow lookup/sync cannot establish the answer
/// (caller must fall back to `held_documents`).
pub(super) fn sync_and_lookup_locked(
    runtime: &SearchMembershipRuntime,
    room_dir: &Path,
    room_id: &str,
    raw_meta: &[u8],
    search_index_key: Option<&MatrixSearchIndexKey>,
    roots: &HashSet<OwnedEventId>,
) -> Option<LockedLookupOutcome> {
    let protection = runtime
        .resolve_protection(room_dir, search_index_key)
        .ok()??;
    let gen_hash = sha256_bytes(raw_meta);
    let db_path = room_dir.join(MEMBERSHIP_DB_FILE);

    // Fast re-check under lock in case another caller already synced this generation.
    // If verification returns `Err`, the on-disk DB is corrupted or tampered:
    // drop it so `sync_db_to_generation` performs a clean authenticated rebuild.
    if db_path.is_file() {
        match open_connection(&db_path, true)
            .map_err(io::Error::other)
            .and_then(|conn| {
                lookup_verified_in_connection(&conn, room_id, &gen_hash, &protection, roots)
            }) {
            Ok(Some(held)) => {
                return Some(LockedLookupOutcome {
                    held,
                    sync_stats: None,
                });
            }
            Ok(None) => {}
            Err(_) => {
                remove_db_files(&db_path);
            }
        }
    }

    let sync_stats = sync_db_to_generation(
        room_dir,
        &db_path,
        room_id,
        raw_meta,
        &gen_hash,
        &protection,
    )
    .ok()?;

    let conn = open_connection(&db_path, true).ok()?;
    let held =
        lookup_verified_in_connection(&conn, room_id, &gen_hash, &protection, roots).ok()??;
    Some(LockedLookupOutcome {
        held,
        sync_stats: Some(sync_stats),
    })
}

/// Under `SearchIndexGuard`, right after a crawler commit advances `meta.json`:
/// incrementally incorporate the newly flushed segment(s) and updated `.del`
/// files so the next crawler batch hits the fast path with zero rebuilds.
pub(super) fn sync_after_commit_locked(
    runtime: &SearchMembershipRuntime,
    room_dir: &Path,
    room_id: &str,
    raw_meta: &[u8],
    search_index_key: Option<&MatrixSearchIndexKey>,
) -> Option<SegmentIoStats> {
    let protection = runtime
        .resolve_protection(room_dir, search_index_key)
        .ok()??;
    let gen_hash = sha256_bytes(raw_meta);
    let db_path = room_dir.join(MEMBERSHIP_DB_FILE);
    sync_db_to_generation(
        room_dir,
        &db_path,
        room_id,
        raw_meta,
        &gen_hash,
        &protection,
    )
    .ok()
}

fn open_connection(path: &Path, read_only: bool) -> rusqlite::Result<Connection> {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
    };
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(std::time::Duration::from_millis(2_000))?;
    conn.pragma_update(None, "cache_size", -2048)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    if !read_only {
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    }
    Ok(conn)
}

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            schema_version INTEGER NOT NULL,
            protected INTEGER NOT NULL,
            generation_hash BLOB NOT NULL,
            total_docs INTEGER NOT NULL,
            segments_digest BLOB NOT NULL,
            auth_blob BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS segments (
            segment_id TEXT PRIMARY KEY,
            max_doc INTEGER NOT NULL,
            del_opstamp INTEGER,
            doc_count INTEGER NOT NULL,
            auth_blob BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS docs (
            segment_id TEXT NOT NULL,
            doc_id INTEGER NOT NULL,
            event_id_tag BLOB NOT NULL,
            original_event_id_tag BLOB NOT NULL,
            payload BLOB NOT NULL,
            PRIMARY KEY (segment_id, doc_id)
        );
        CREATE INDEX IF NOT EXISTS idx_docs_event_id ON docs(event_id_tag);
        CREATE INDEX IF NOT EXISTS idx_docs_original_event_id ON docs(original_event_id_tag);",
    )
}

fn remove_db_files(db_path: &Path) {
    let _ = fs::remove_file(db_path);
    if let Some(name) = db_path.file_name().and_then(|s| s.to_str()) {
        let _ = fs::remove_file(db_path.with_file_name(format!("{name}-wal")));
        let _ = fs::remove_file(db_path.with_file_name(format!("{name}-shm")));
        let _ = fs::remove_file(db_path.with_file_name(format!("{name}-journal")));
    }
}

#[derive(Clone, Debug)]
struct StoredSegmentRow {
    segment_id: String,
    max_doc: u32,
    del_opstamp: Option<u64>,
    doc_count: u32,
}

fn sync_db_to_generation(
    room_dir: &Path,
    db_path: &Path,
    room_id: &str,
    raw_meta: &[u8],
    gen_hash: &[u8; 32],
    protection: &RoomProtection,
) -> io::Result<SegmentIoStats> {
    let existed_before = db_path.is_file();
    let (parsed, meta_stats) = segment_sync::parse_meta_json(raw_meta, protection)?;
    let mut total_stats = meta_stats;

    let mut conn = match open_connection(db_path, false).and_then(|c| {
        init_schema(&c)?;
        Ok(c)
    }) {
        Ok(conn) => conn,
        Err(_) => {
            remove_db_files(db_path);
            let conn = open_connection(db_path, false).map_err(io::Error::other)?;
            init_schema(&conn).map_err(io::Error::other)?;
            conn
        }
    };

    let tx_result = apply_incremental_sync(
        &mut conn,
        room_dir,
        room_id,
        &parsed,
        gen_hash,
        protection,
        &mut total_stats,
    );

    match tx_result {
        Ok(()) => Ok(total_stats),
        Err(SyncError::CorruptDb) => {
            drop(conn);
            remove_db_files(db_path);
            let mut fresh = open_connection(db_path, false).map_err(io::Error::other)?;
            init_schema(&fresh).map_err(io::Error::other)?;
            let mut retry_stats = meta_stats;
            let retry_res = apply_incremental_sync(
                &mut fresh,
                room_dir,
                room_id,
                &parsed,
                gen_hash,
                protection,
                &mut retry_stats,
            );
            match retry_res {
                Ok(()) => Ok(retry_stats),
                Err(err) => {
                    drop(fresh);
                    remove_db_files(db_path);
                    Err(match err {
                        SyncError::Io(e) => e,
                        SyncError::CorruptDb => {
                            io::Error::new(io::ErrorKind::InvalidData, "fresh membership db failed")
                        }
                    })
                }
            }
        }
        Err(SyncError::Io(err)) => {
            if !existed_before {
                drop(conn);
                remove_db_files(db_path);
            }
            Err(err)
        }
    }
}

enum SyncError {
    Io(io::Error),
    CorruptDb,
}

fn apply_incremental_sync(
    conn: &mut Connection,
    room_dir: &Path,
    room_id: &str,
    parsed: &segment_sync::ParsedIndexMeta,
    gen_hash: &[u8; 32],
    protection: &RoomProtection,
    total_stats: &mut SegmentIoStats,
) -> Result<(), SyncError> {
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| SyncError::CorruptDb)?;

    let existing_segments = match load_and_verify_existing_segments(&tx, room_id, protection) {
        Ok(Some(map)) => map,
        Ok(None) => {
            // Fresh or unverified DB state: clear tables before rebuilding.
            tx.execute("DELETE FROM docs", [])
                .map_err(|_| SyncError::CorruptDb)?;
            tx.execute("DELETE FROM segments", [])
                .map_err(|_| SyncError::CorruptDb)?;
            tx.execute("DELETE FROM meta", [])
                .map_err(|_| SyncError::CorruptDb)?;
            HashMap::new()
        }
        Err(_) => return Err(SyncError::CorruptDb),
    };

    let target_ids: HashSet<&str> = parsed
        .segments
        .iter()
        .map(|s| s.segment_id.as_str())
        .collect();

    // 1. Drop removed segments.
    for old_id in existing_segments.keys() {
        if !target_ids.contains(old_id.as_str()) {
            tx.execute("DELETE FROM docs WHERE segment_id = ?1", params![old_id])
                .map_err(|_| SyncError::CorruptDb)?;
            tx.execute(
                "DELETE FROM segments WHERE segment_id = ?1",
                params![old_id],
            )
            .map_err(|_| SyncError::CorruptDb)?;
        }
    }

    let mut final_segments: Vec<StoredSegmentRow> = Vec::with_capacity(parsed.segments.len());

    // On a large initial rebuild (empty DB with >= 10k docs), drop secondary
    // indexes during bulk insertion and recreate them inside the same atomic
    // transaction to cut B-tree write amplification.
    let bulk_rebuild = existing_segments.is_empty()
        && parsed
            .segments
            .iter()
            .map(|s| u64::from(s.max_doc.saturating_sub(s.num_deleted_docs)))
            .sum::<u64>()
            >= 10_000;
    if bulk_rebuild {
        tx.execute_batch(
            "DROP INDEX IF EXISTS idx_docs_event_id;
             DROP INDEX IF EXISTS idx_docs_original_event_id;",
        )
        .map_err(|_| SyncError::CorruptDb)?;
    }

    // 2. Sync each target segment: skip unchanged, patch .del-only, or stream new.
    for target in &parsed.segments {
        let expected_alive = target.max_doc.saturating_sub(target.num_deleted_docs);
        if let Some(existing) = existing_segments.get(&target.segment_id)
            && existing.max_doc == target.max_doc
        {
            if existing.del_opstamp == target.del_opstamp && existing.doc_count == expected_alive {
                // Unchanged segment: zero Tantivy bytes read.
                final_segments.push(existing.clone());
                continue;
            }
            if target.del_opstamp.is_some()
                && existing
                    .del_opstamp
                    .is_none_or(|old| target.del_opstamp.unwrap_or(0) > old)
            {
                // Only deletes changed on an immutable segment: read ONLY `.del`.
                let (deleted_docs, del_stats) =
                    segment_sync::read_deleted_doc_ids(room_dir, target, protection)
                        .map_err(SyncError::Io)?;
                total_stats.opened_files += del_stats.opened_files;
                total_stats.opened_bytes += del_stats.opened_bytes;

                {
                    let mut del_stmt = tx
                        .prepare_cached("DELETE FROM docs WHERE segment_id = ?1 AND doc_id = ?2")
                        .map_err(|_| SyncError::CorruptDb)?;
                    for doc_id in deleted_docs {
                        del_stmt
                            .execute(params![&target.segment_id, i64::from(doc_id)])
                            .map_err(|_| SyncError::CorruptDb)?;
                    }
                }
                let updated = StoredSegmentRow {
                    segment_id: target.segment_id.clone(),
                    max_doc: target.max_doc,
                    del_opstamp: target.del_opstamp,
                    doc_count: expected_alive,
                };
                upsert_segment_row(&tx, room_id, &updated, protection)
                    .map_err(|_| SyncError::CorruptDb)?;
                final_segments.push(updated);
                continue;
            }
        }

        // New segment (or unexpected metadata regression): clear any stale rows
        // for this segment id and stream alive docs from the narrow segment reader.
        tx.execute(
            "DELETE FROM docs WHERE segment_id = ?1",
            params![&target.segment_id],
        )
        .map_err(|_| SyncError::CorruptDb)?;

        let seg_count = {
            let mut insert_stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO docs
                     (segment_id, doc_id, event_id_tag, original_event_id_tag, payload)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )
                .map_err(|_| SyncError::CorruptDb)?;

            let (count, seg_stats) = segment_sync::stream_segment_membership(
                room_dir,
                parsed.meta_json_plaintext.clone(),
                parsed.original_event_id_field,
                &target.segment_id,
                protection,
                |doc_id, event_id, original_event_id| -> Result<(), SyncError> {
                    let pk_tag = compute_id_tag(protection, b"pk:", event_id);
                    let dk_tag = compute_id_tag(protection, b"dk:", original_event_id);
                    let payload = encode_doc_payload(
                        protection,
                        room_id,
                        &target.segment_id,
                        doc_id,
                        &pk_tag,
                        &dk_tag,
                        event_id,
                        original_event_id,
                    )
                    .map_err(SyncError::Io)?;
                    insert_stmt
                        .execute(params![
                            &target.segment_id,
                            i64::from(doc_id),
                            pk_tag.as_slice(),
                            dk_tag.as_slice(),
                            payload.as_slice(),
                        ])
                        .map_err(|_| SyncError::CorruptDb)?;
                    Ok(())
                },
            )
            .map_err(|err| match err {
                SegmentReadError::Io(e) => SyncError::Io(e),
                SegmentReadError::Callback(e) => e,
            })?;
            total_stats.opened_files += seg_stats.opened_files;
            total_stats.opened_bytes += seg_stats.opened_bytes;
            count
        };

        let stored = StoredSegmentRow {
            segment_id: target.segment_id.clone(),
            max_doc: target.max_doc,
            del_opstamp: target.del_opstamp,
            doc_count: seg_count,
        };
        upsert_segment_row(&tx, room_id, &stored, protection).map_err(|_| SyncError::CorruptDb)?;
        final_segments.push(stored);
    }

    if bulk_rebuild {
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_docs_event_id ON docs(event_id_tag);
             CREATE INDEX IF NOT EXISTS idx_docs_original_event_id ON docs(original_event_id_tag);",
        )
        .map_err(|_| SyncError::CorruptDb)?;
    }

    let total_docs: u64 = final_segments.iter().map(|s| u64::from(s.doc_count)).sum();
    let seg_digest = compute_segments_digest(&final_segments);
    let protected_flag = protection_flag(protection);
    let meta_auth = encode_meta_auth(
        protection,
        room_id,
        SCHEMA_VERSION,
        protected_flag,
        gen_hash,
        total_docs,
        &seg_digest,
    )
    .map_err(SyncError::Io)?;

    tx.execute(
        "INSERT OR REPLACE INTO meta
         (id, schema_version, protected, generation_hash, total_docs, segments_digest, auth_blob)
         VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            SCHEMA_VERSION,
            protected_flag,
            gen_hash.as_slice(),
            total_docs as i64,
            seg_digest.as_slice(),
            meta_auth.as_slice(),
        ],
    )
    .map_err(|_| SyncError::CorruptDb)?;

    tx.commit().map_err(|_| SyncError::CorruptDb)?;
    Ok(())
}

struct StoredMetaRow {
    schema_version: i64,
    protected: i64,
    generation_hash: Vec<u8>,
    total_docs: i64,
    segments_digest: Vec<u8>,
    auth_blob: Vec<u8>,
}

fn query_meta_row(conn: &Connection) -> rusqlite::Result<Option<StoredMetaRow>> {
    conn.query_row(
        "SELECT schema_version, protected, generation_hash, total_docs, segments_digest, auth_blob
         FROM meta WHERE id = 1",
        [],
        |row| {
            Ok(StoredMetaRow {
                schema_version: row.get(0)?,
                protected: row.get(1)?,
                generation_hash: row.get(2)?,
                total_docs: row.get(3)?,
                segments_digest: row.get(4)?,
                auth_blob: row.get(5)?,
            })
        },
    )
    .optional()
}

fn load_and_verify_existing_segments(
    tx: &rusqlite::Transaction<'_>,
    room_id: &str,
    protection: &RoomProtection,
) -> rusqlite::Result<Option<HashMap<String, StoredSegmentRow>>> {
    let Some(StoredMetaRow {
        schema_version,
        protected,
        generation_hash: gen_hash,
        total_docs,
        segments_digest: seg_digest,
        auth_blob,
    }) = query_meta_row(tx)?
    else {
        return Ok(None);
    };
    let expected_protected = protection_flag(protection);
    if schema_version != SCHEMA_VERSION
        || protected != expected_protected
        || gen_hash.len() != 32
        || seg_digest.len() != 32
        || total_docs < 0
    {
        return Ok(None);
    }
    let gen_arr: [u8; 32] = gen_hash.try_into().expect("32 bytes");
    let digest_arr: [u8; 32] = seg_digest.try_into().expect("32 bytes");
    if !verify_meta_auth(
        protection,
        room_id,
        schema_version,
        protected,
        &gen_arr,
        total_docs as u64,
        &digest_arr,
        &auth_blob,
    ) {
        return Ok(None);
    }

    let mut stmt =
        tx.prepare("SELECT segment_id, max_doc, del_opstamp, doc_count, auth_blob FROM segments")?;
    let rows = stmt.query_map([], |row| {
        let segment_id: String = row.get(0)?;
        let max_doc: i64 = row.get(1)?;
        let del_opstamp: Option<i64> = row.get(2)?;
        let doc_count: i64 = row.get(3)?;
        let auth: Vec<u8> = row.get(4)?;
        Ok((segment_id, max_doc, del_opstamp, doc_count, auth))
    })?;

    let mut segments_vec = Vec::new();
    let mut map = HashMap::new();
    for row in rows {
        let (segment_id, max_doc, del_opstamp, doc_count, auth) = row?;
        let Ok(max_doc) = u32::try_from(max_doc) else {
            return Ok(None);
        };
        let del_opstamp = match del_opstamp {
            Some(v) => match u64::try_from(v) {
                Ok(u) => Some(u),
                Err(_) => return Ok(None),
            },
            None => None,
        };
        let Ok(doc_count) = u32::try_from(doc_count) else {
            return Ok(None);
        };
        let stored = StoredSegmentRow {
            segment_id,
            max_doc,
            del_opstamp,
            doc_count,
        };
        if !verify_segment_auth(protection, room_id, &stored, &auth) {
            return Ok(None);
        }
        segments_vec.push(stored.clone());
        map.insert(stored.segment_id.clone(), stored);
    }

    let computed_total: u64 = segments_vec.iter().map(|s| u64::from(s.doc_count)).sum();
    if computed_total != total_docs as u64 || compute_segments_digest(&segments_vec) != digest_arr {
        return Ok(None);
    }

    Ok(Some(map))
}

fn upsert_segment_row(
    tx: &rusqlite::Transaction<'_>,
    room_id: &str,
    row: &StoredSegmentRow,
    protection: &RoomProtection,
) -> io::Result<()> {
    let auth = encode_segment_auth(protection, room_id, row)?;
    tx.execute(
        "INSERT OR REPLACE INTO segments (segment_id, max_doc, del_opstamp, doc_count, auth_blob)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            &row.segment_id,
            i64::from(row.max_doc),
            row.del_opstamp.map(|v| v as i64),
            i64::from(row.doc_count),
            auth.as_slice(),
        ],
    )
    .map_err(io::Error::other)?;
    Ok(())
}

/// Verify `meta` header against `expected_gen` and query `docs` for `roots`.
/// Returns `Ok(None)` if metadata is missing or stale (generation mismatch),
/// or `Err` if the DB or any matched row fails integrity/authentication checks.
fn lookup_verified_in_connection(
    conn: &Connection,
    room_id: &str,
    expected_gen: &[u8; 32],
    protection: &RoomProtection,
    roots: &HashSet<OwnedEventId>,
) -> io::Result<Option<HashSet<OwnedEventId>>> {
    let Some(StoredMetaRow {
        schema_version,
        protected,
        generation_hash: gen_hash,
        total_docs,
        segments_digest: seg_digest,
        auth_blob,
    }) = query_meta_row(conn).map_err(io::Error::other)?
    else {
        return Ok(None);
    };
    if schema_version != SCHEMA_VERSION
        || protected != protection_flag(protection)
        || gen_hash.len() != 32
        || seg_digest.len() != 32
        || total_docs < 0
    {
        return Ok(None);
    }
    let gen_arr: [u8; 32] = gen_hash.try_into().expect("32 bytes");
    if &gen_arr != expected_gen {
        return Ok(None);
    }
    let digest_arr: [u8; 32] = seg_digest.try_into().expect("32 bytes");
    if !verify_meta_auth(
        protection,
        room_id,
        schema_version,
        protected,
        &gen_arr,
        total_docs as u64,
        &digest_arr,
        &auth_blob,
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "membership metadata header authentication failed",
        ));
    }

    let mut held = HashSet::new();
    if roots.is_empty() {
        return Ok(Some(held));
    }

    let root_list: Vec<&OwnedEventId> = roots.iter().collect();
    for chunk in root_list.chunks(SQLITE_LOOKUP_CHUNK_SIZE) {
        let n = chunk.len();
        let placeholders: String = (0..n).map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT segment_id, doc_id, event_id_tag, original_event_id_tag, payload
             FROM docs
             WHERE event_id_tag IN ({placeholders})
                OR original_event_id_tag IN ({placeholders})"
        );
        let mut bind_values: Vec<SqlValue> = Vec::with_capacity(n * 2);
        for root in chunk {
            bind_values.push(SqlValue::Blob(
                compute_id_tag(protection, b"pk:", root.as_str()).to_vec(),
            ));
        }
        for root in chunk {
            bind_values.push(SqlValue::Blob(
                compute_id_tag(protection, b"dk:", root.as_str()).to_vec(),
            ));
        }

        let mut stmt = conn.prepare(&sql).map_err(io::Error::other)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_values), |row| {
                let segment_id: String = row.get(0)?;
                let doc_id: i64 = row.get(1)?;
                let pk_tag: Vec<u8> = row.get(2)?;
                let dk_tag: Vec<u8> = row.get(3)?;
                let payload: Vec<u8> = row.get(4)?;
                Ok((segment_id, doc_id, pk_tag, dk_tag, payload))
            })
            .map_err(io::Error::other)?;

        for row in rows {
            let (segment_id, doc_id, pk_tag, dk_tag, payload) = row.map_err(io::Error::other)?;
            let doc_id = u32::try_from(doc_id)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid doc_id"))?;
            let (event_id_str, original_id_str) = decode_doc_payload(
                protection,
                room_id,
                &segment_id,
                doc_id,
                &pk_tag,
                &dk_tag,
                &payload,
            )?;
            let event_id = OwnedEventId::try_from(event_id_str.as_str())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid event_id"))?;
            let original_id = OwnedEventId::try_from(original_id_str.as_str()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid original_event_id")
            })?;
            // Confirm exact match after decrypting to rule out blind-index collisions.
            if roots.contains(&event_id) || roots.contains(&original_id) {
                held.insert(event_id);
            }
        }
    }

    Ok(Some(held))
}

fn protection_flag(protection: &RoomProtection) -> i64 {
    match protection {
        RoomProtection::Encrypted(_) => 1,
        RoomProtection::Unencrypted => 0,
    }
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn compute_id_tag(protection: &RoomProtection, domain: &[u8], id: &str) -> [u8; TAG_LEN] {
    let full: [u8; 32] = match protection {
        RoomProtection::Encrypted(keys) => {
            let mut mac =
                <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&*keys.membership_hash_key)
                    .expect("32-byte HMAC key");
            mac.update(domain);
            mac.update(id.as_bytes());
            mac.finalize().into_bytes().into()
        }
        RoomProtection::Unencrypted => {
            let mut hasher = Sha256::new();
            hasher.update(domain);
            hasher.update(id.as_bytes());
            hasher.finalize().into()
        }
    };
    let mut tag = [0u8; TAG_LEN];
    tag.copy_from_slice(&full[..TAG_LEN]);
    tag
}

fn compute_segments_digest(segments: &[StoredSegmentRow]) -> [u8; 32] {
    let mut sorted: Vec<&StoredSegmentRow> = segments.iter().collect();
    sorted.sort_by(|a, b| a.segment_id.cmp(&b.segment_id));
    let mut hasher = Sha256::new();
    hasher.update(b"koushi-membership-segments-v1");
    for seg in sorted {
        hasher.update((seg.segment_id.len() as u32).to_be_bytes());
        hasher.update(seg.segment_id.as_bytes());
        hasher.update(seg.max_doc.to_be_bytes());
        match seg.del_opstamp {
            Some(op) => {
                hasher.update([1u8]);
                hasher.update(op.to_be_bytes());
            }
            None => hasher.update([0u8]),
        }
        hasher.update(seg.doc_count.to_be_bytes());
    }
    hasher.finalize().into()
}

fn doc_aad(room_id: &str, segment_id: &str, doc_id: u32, pk_tag: &[u8], dk_tag: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(room_id.len() + segment_id.len() + 64);
    aad.extend_from_slice(b"doc:v1|");
    aad.extend_from_slice((room_id.len() as u32).to_be_bytes().as_slice());
    aad.extend_from_slice(room_id.as_bytes());
    aad.extend_from_slice((segment_id.len() as u32).to_be_bytes().as_slice());
    aad.extend_from_slice(segment_id.as_bytes());
    aad.extend_from_slice(&doc_id.to_be_bytes());
    aad.extend_from_slice(pk_tag);
    aad.extend_from_slice(dk_tag);
    aad
}

fn segment_aad(room_id: &str, row: &StoredSegmentRow) -> Vec<u8> {
    let mut aad = Vec::with_capacity(room_id.len() + row.segment_id.len() + 40);
    aad.extend_from_slice(b"seg:v1|");
    aad.extend_from_slice((room_id.len() as u32).to_be_bytes().as_slice());
    aad.extend_from_slice(room_id.as_bytes());
    aad.extend_from_slice((row.segment_id.len() as u32).to_be_bytes().as_slice());
    aad.extend_from_slice(row.segment_id.as_bytes());
    aad.extend_from_slice(&row.max_doc.to_be_bytes());
    match row.del_opstamp {
        Some(op) => {
            aad.push(1);
            aad.extend_from_slice(&op.to_be_bytes());
        }
        None => aad.push(0),
    }
    aad.extend_from_slice(&row.doc_count.to_be_bytes());
    aad
}

fn meta_aad(
    room_id: &str,
    schema_version: i64,
    protected: i64,
    gen_hash: &[u8; 32],
    total_docs: u64,
    segments_digest: &[u8; 32],
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(room_id.len() + 100);
    aad.extend_from_slice(b"meta:v1|");
    aad.extend_from_slice((room_id.len() as u32).to_be_bytes().as_slice());
    aad.extend_from_slice(room_id.as_bytes());
    aad.extend_from_slice(&schema_version.to_be_bytes());
    aad.extend_from_slice(&protected.to_be_bytes());
    aad.extend_from_slice(gen_hash);
    aad.extend_from_slice(&total_docs.to_be_bytes());
    aad.extend_from_slice(segments_digest);
    aad
}

fn seal_aead(key_bytes: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> io::Result<Vec<u8>> {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key_bytes));
    let mut nonce_bytes = [0u8; NONCE_LEN];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| io::Error::other("aead encrypt failed"))?;
    let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn open_aead(key_bytes: &[u8; 32], aad: &[u8], sealed: &[u8]) -> io::Result<Vec<u8>> {
    if sealed.len() < NONCE_LEN + 16 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated aead blob",
        ));
    }
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key_bytes));
    cipher
        .decrypt(
            Nonce::from_slice(&sealed[..NONCE_LEN]),
            Payload {
                msg: &sealed[NONCE_LEN..],
                aad,
            },
        )
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "aead decrypt failed"))
}

/// Seal a small room-scoped sidecar payload with the room's existing search
/// index protection (or a digest wrapper for unencrypted test indexes).
pub(super) fn seal_room_blob(
    protection: &RoomProtection,
    domain: &[u8],
    room_id: &str,
    plaintext: &[u8],
) -> io::Result<Vec<u8>> {
    let mut aad = Vec::with_capacity(domain.len() + 4 + room_id.len());
    aad.extend_from_slice(domain);
    aad.extend_from_slice(&(room_id.len() as u32).to_be_bytes());
    aad.extend_from_slice(room_id.as_bytes());
    match protection {
        RoomProtection::Encrypted(keys) => seal_aead(&keys.membership_aead_key, &aad, plaintext),
        RoomProtection::Unencrypted => {
            let mut hasher = Sha256::new();
            hasher.update(&aad);
            hasher.update(plaintext);
            let digest: [u8; 32] = hasher.finalize().into();
            let mut out = Vec::with_capacity(32 + plaintext.len());
            out.extend_from_slice(&digest);
            out.extend_from_slice(plaintext);
            Ok(out)
        }
    }
}

/// Open a sidecar payload produced by [`seal_room_blob`].
pub(super) fn open_room_blob(
    protection: &RoomProtection,
    domain: &[u8],
    room_id: &str,
    sealed: &[u8],
) -> io::Result<Vec<u8>> {
    let mut aad = Vec::with_capacity(domain.len() + 4 + room_id.len());
    aad.extend_from_slice(domain);
    aad.extend_from_slice(&(room_id.len() as u32).to_be_bytes());
    aad.extend_from_slice(room_id.as_bytes());
    match protection {
        RoomProtection::Encrypted(keys) => open_aead(&keys.membership_aead_key, &aad, sealed),
        RoomProtection::Unencrypted => {
            if sealed.len() < 32 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "truncated unencrypted room blob",
                ));
            }
            let (expected, body) = sealed.split_at(32);
            let mut hasher = Sha256::new();
            hasher.update(&aad);
            hasher.update(body);
            let digest: [u8; 32] = hasher.finalize().into();
            if digest.as_slice() != expected {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unencrypted room blob integrity check failed",
                ));
            }
            Ok(body.to_vec())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_doc_payload(
    protection: &RoomProtection,
    room_id: &str,
    segment_id: &str,
    doc_id: u32,
    pk_tag: &[u8],
    dk_tag: &[u8],
    event_id: &str,
    original_event_id: &str,
) -> io::Result<Vec<u8>> {
    let mut plain = Vec::with_capacity(4 + event_id.len() + original_event_id.len());
    plain.extend_from_slice(&(event_id.len() as u32).to_be_bytes());
    plain.extend_from_slice(event_id.as_bytes());
    plain.extend_from_slice(original_event_id.as_bytes());
    let aad = doc_aad(room_id, segment_id, doc_id, pk_tag, dk_tag);
    match protection {
        RoomProtection::Encrypted(keys) => seal_aead(&keys.membership_aead_key, &aad, &plain),
        RoomProtection::Unencrypted => {
            let mut hasher = Sha256::new();
            hasher.update(&aad);
            hasher.update(&plain);
            let digest: [u8; 32] = hasher.finalize().into();
            let mut out = Vec::with_capacity(32 + plain.len());
            out.extend_from_slice(&digest);
            out.extend_from_slice(&plain);
            Ok(out)
        }
    }
}

fn decode_doc_payload(
    protection: &RoomProtection,
    room_id: &str,
    segment_id: &str,
    doc_id: u32,
    pk_tag: &[u8],
    dk_tag: &[u8],
    payload: &[u8],
) -> io::Result<(String, String)> {
    let aad = doc_aad(room_id, segment_id, doc_id, pk_tag, dk_tag);
    let plain = match protection {
        RoomProtection::Encrypted(keys) => open_aead(&keys.membership_aead_key, &aad, payload)?,
        RoomProtection::Unencrypted => {
            if payload.len() < 32 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "truncated unencrypted doc payload",
                ));
            }
            let (expected, body) = payload.split_at(32);
            let mut hasher = Sha256::new();
            hasher.update(&aad);
            hasher.update(body);
            let digest: [u8; 32] = hasher.finalize().into();
            if digest.as_slice() != expected {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unencrypted doc payload integrity check failed",
                ));
            }
            body.to_vec()
        }
    };
    if plain.len() < 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated doc plaintext",
        ));
    }
    let event_len = u32::from_be_bytes(plain[..4].try_into().expect("4 bytes")) as usize;
    if plain.len() < 4 + event_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid event_id length",
        ));
    }
    let event_id = String::from_utf8(plain[4..4 + event_len].to_vec())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid event_id utf8"))?;
    let original_id = String::from_utf8(plain[4 + event_len..].to_vec())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid original_id utf8"))?;
    Ok((event_id, original_id))
}

fn encode_segment_auth(
    protection: &RoomProtection,
    room_id: &str,
    row: &StoredSegmentRow,
) -> io::Result<Vec<u8>> {
    let aad = segment_aad(room_id, row);
    match protection {
        RoomProtection::Encrypted(keys) => seal_aead(&keys.membership_aead_key, &aad, &[]),
        RoomProtection::Unencrypted => Ok(sha256_bytes(&aad).to_vec()),
    }
}

fn verify_segment_auth(
    protection: &RoomProtection,
    room_id: &str,
    row: &StoredSegmentRow,
    auth: &[u8],
) -> bool {
    let aad = segment_aad(room_id, row);
    match protection {
        RoomProtection::Encrypted(keys) => open_aead(&keys.membership_aead_key, &aad, auth)
            .map(|plain| plain.is_empty())
            .unwrap_or(false),
        RoomProtection::Unencrypted => sha256_bytes(&aad).as_slice() == auth,
    }
}

fn encode_meta_auth(
    protection: &RoomProtection,
    room_id: &str,
    schema_version: i64,
    protected: i64,
    gen_hash: &[u8; 32],
    total_docs: u64,
    segments_digest: &[u8; 32],
) -> io::Result<Vec<u8>> {
    let aad = meta_aad(
        room_id,
        schema_version,
        protected,
        gen_hash,
        total_docs,
        segments_digest,
    );
    match protection {
        RoomProtection::Encrypted(keys) => seal_aead(&keys.membership_aead_key, &aad, &[]),
        RoomProtection::Unencrypted => Ok(sha256_bytes(&aad).to_vec()),
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_meta_auth(
    protection: &RoomProtection,
    room_id: &str,
    schema_version: i64,
    protected: i64,
    gen_hash: &[u8; 32],
    total_docs: u64,
    segments_digest: &[u8; 32],
    auth: &[u8],
) -> bool {
    let aad = meta_aad(
        room_id,
        schema_version,
        protected,
        gen_hash,
        total_docs,
        segments_digest,
    );
    match protection {
        RoomProtection::Encrypted(keys) => open_aead(&keys.membership_aead_key, &aad, auth)
            .map(|plain| plain.is_empty())
            .unwrap_or(false),
        RoomProtection::Unencrypted => sha256_bytes(&aad).as_slice() == auth,
    }
}
