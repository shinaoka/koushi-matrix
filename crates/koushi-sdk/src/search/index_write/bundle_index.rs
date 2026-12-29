//! Durable reverse lookup of bundled replacement ids to their message roots.
//!
//! The event cache store has no index over bundled replacements. A redaction
//! of a bundle-only edit therefore cannot find its root from the edit id alone.
//! This module keeps a small encrypted sidecar per room mapping each observed
//! bundled edit id to its root, plus the chunk topology snapshot it was built
//! from. Normal indexing records mappings as it sees roots; a legacy room with
//! no sidecar is repaired with one bounded full scan and then uses the sidecar.
//! Later changes are picked up from `StoredEventWatch` and from bounded reads
//! of only the linked chunks whose metadata changed.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use matrix_sdk::{
    event_cache::RoomEventCache,
    linked_chunk::{ChunkContent, ChunkIdentifier, LinkedChunkId, Position},
    ruma::{
        OwnedEventId, OwnedRoomId, RoomId,
        events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent, room::message::Relation},
        room_version_rules::RedactionRules,
    },
};
use matrix_sdk_base::event_cache::store::{EventCacheStoreLockGuard, StoredEventWatch};
use serde::{Deserialize, Serialize};

use super::{MatrixSearchError, SearchMembershipRuntime, cached_root};
use crate::MatrixSearchIndexKey;

const SIDECAR_FILE: &str = "koushi-bundle-index.bin";
const SIDECAR_DOMAIN: &[u8] = b"koushi-bundle-index-v1";
const SIDECAR_VERSION: u8 = 2;
const MAX_CACHED_ROOMS: usize = 16;
static SIDECAR_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(super) type ChunkFingerprint = Vec<(u64, Option<u64>, Option<u64>, usize)>;

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct RoomFingerprint {
    room: ChunkFingerprint,
    threads: Vec<(String, ChunkFingerprint)>,
}

#[derive(Serialize, Deserialize)]
struct PersistedBundleIndex {
    version: u8,
    complete: bool,
    roots: Vec<String>,
    bundles: Vec<(String, String)>,
    threads: Vec<String>,
    utd_roots: Vec<String>,
    fingerprint: RoomFingerprint,
}

pub(super) struct BundleRoom {
    room_id: OwnedRoomId,
    fingerprint: RoomFingerprint,
    /// In-memory watch of out-of-band writes. It is not persisted, so a plain
    /// root overwritten in place with `save_event` while this room is evicted
    /// or across a restart is not observed; linked-chunk deltas and the
    /// one-time legacy repair still cover it. Unresolved UTD roots are kept in
    /// `utd_roots` and re-checked when a redaction target is still missing.
    watch: Option<StoredEventWatch>,
    bundles: HashMap<OwnedEventId, OwnedEventId>,
    roots: HashSet<OwnedEventId>,
    threads: HashSet<OwnedEventId>,
    utd_roots: HashSet<OwnedEventId>,
    complete: bool,
    dirty_rebuilt: bool,
    persisted: bool,
}

impl BundleRoom {
    fn new(room_id: OwnedRoomId) -> Self {
        Self {
            room_id,
            fingerprint: RoomFingerprint::default(),
            watch: None,
            bundles: HashMap::new(),
            roots: HashSet::new(),
            threads: HashSet::new(),
            utd_roots: HashSet::new(),
            complete: false,
            dirty_rebuilt: false,
            persisted: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct BundleCache {
    rooms: VecDeque<BundleRoom>,
}

impl BundleCache {
    fn take(&mut self, room_id: &RoomId) -> Option<BundleRoom> {
        let index = self.rooms.iter().position(|room| room.room_id == room_id)?;
        self.rooms.remove(index)
    }

    fn put(&mut self, room: BundleRoom) {
        self.rooms
            .retain(|existing| existing.room_id != room.room_id);
        while self.rooms.len() >= MAX_CACHED_ROOMS {
            self.rooms.pop_front();
        }
        self.rooms.push_back(room);
    }
}

pub(super) struct BundleContext<'a> {
    runtime: &'a SearchMembershipRuntime,
    room_dir: Option<&'a Path>,
    search_index_key: Option<&'a MatrixSearchIndexKey>,
}

impl<'a> BundleContext<'a> {
    pub(super) fn new(
        runtime: &'a SearchMembershipRuntime,
        room_dir: Option<&'a Path>,
        search_index_key: Option<&'a MatrixSearchIndexKey>,
    ) -> Self {
        Self {
            runtime,
            room_dir,
            search_index_key,
        }
    }

    fn sidecar_path(&self) -> Option<PathBuf> {
        self.room_dir.map(|dir| dir.join(SIDECAR_FILE))
    }

    fn load_persisted(&self, room_id: &RoomId) -> Option<BundleRoom> {
        let dir = self.room_dir?;
        let path = self.sidecar_path()?;
        let sealed = std::fs::read(&path).ok()?;
        let protection = self
            .runtime
            .resolve_protection(dir, self.search_index_key)
            .ok()??;
        let plaintext = super::membership::open_room_blob(
            &protection,
            SIDECAR_DOMAIN,
            room_id.as_str(),
            &sealed,
        )
        .ok()?;
        let persisted: PersistedBundleIndex = serde_json::from_slice(&plaintext).ok()?;
        if persisted.version != SIDECAR_VERSION {
            return None;
        }
        let mut room = BundleRoom::new(room_id.to_owned());
        room.complete = persisted.complete;
        room.persisted = true;
        room.fingerprint = persisted.fingerprint;
        room.roots = persisted
            .roots
            .into_iter()
            .filter_map(|id| OwnedEventId::try_from(id).ok())
            .collect();
        room.bundles = persisted
            .bundles
            .into_iter()
            .filter_map(|(edit, root)| {
                Some((
                    OwnedEventId::try_from(edit).ok()?,
                    OwnedEventId::try_from(root).ok()?,
                ))
            })
            .collect();
        room.threads = persisted
            .threads
            .into_iter()
            .filter_map(|id| OwnedEventId::try_from(id).ok())
            .collect();
        room.utd_roots = persisted
            .utd_roots
            .into_iter()
            .filter_map(|id| OwnedEventId::try_from(id).ok())
            .collect();
        Some(room)
    }

    fn persist(&self, room: &BundleRoom) -> Result<bool, MatrixSearchError> {
        let (Some(dir), Some(path)) = (self.room_dir, self.sidecar_path()) else {
            return Ok(false);
        };
        let Ok(Some(protection)) = self.runtime.resolve_protection(dir, self.search_index_key)
        else {
            // Encrypted index without a key: fail closed, keep in-memory only.
            return Ok(false);
        };
        let mut roots: Vec<String> = room.roots.iter().map(ToString::to_string).collect();
        roots.sort();
        let mut bundles: Vec<(String, String)> = room
            .bundles
            .iter()
            .map(|(edit, root)| (edit.to_string(), root.to_string()))
            .collect();
        bundles.sort();
        let mut threads: Vec<String> = room.threads.iter().map(ToString::to_string).collect();
        threads.sort();
        let mut utd_roots: Vec<String> = room.utd_roots.iter().map(ToString::to_string).collect();
        utd_roots.sort();
        let persisted = PersistedBundleIndex {
            version: SIDECAR_VERSION,
            complete: room.complete,
            roots,
            bundles,
            threads,
            utd_roots,
            fingerprint: room.fingerprint.clone(),
        };
        let plaintext = serde_json::to_vec(&persisted).map_err(|_| MatrixSearchError::Internal)?;
        let sealed = super::membership::seal_room_blob(
            &protection,
            SIDECAR_DOMAIN,
            room.room_id.as_str(),
            &plaintext,
        )
        .map_err(|_| MatrixSearchError::Internal)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| MatrixSearchError::Internal)?;
        }
        let tmp = path.with_extension(format!(
            "bin.{}.{}.tmp",
            std::process::id(),
            SIDECAR_TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::write(&tmp, &sealed).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(MatrixSearchError::Internal);
        }
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(MatrixSearchError::Internal);
        }
        Ok(true)
    }

    /// Record the message roots of a batch in the sidecar. A room whose
    /// committed index predates the sidecar stays incomplete until its one
    /// legacy repair scan.
    pub(super) async fn record_events(
        &self,
        room: &matrix_sdk::Room,
        events: &[matrix_sdk::deserialized_responses::TimelineEvent],
        has_index: bool,
    ) -> Result<(), MatrixSearchError> {
        let message_roots: Vec<_> = events
            .iter()
            .filter(|event| event_is_message_root(event))
            .collect();
        if message_roots.is_empty() {
            return Ok(());
        }
        let room_id = room.room_id();
        let existing = {
            let mut cache = self
                .runtime
                .bundle_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.take(room_id)
        };
        let (mut room_entry, loaded_from_sidecar) = match existing {
            Some(entry) => (entry, true),
            None => match self.load_persisted(room_id) {
                Some(entry) => (entry, true),
                None => (BundleRoom::new(room_id.to_owned()), false),
            },
        };
        let mut changed = false;
        for event in message_roots {
            changed |= record_root_event(&mut room_entry, event);
        }
        if !loaded_from_sidecar && has_index {
            // Existing index built before the sidecar: leave incomplete so the
            // first unresolved redaction runs the legacy repair once.
            if room_entry.complete {
                room_entry.complete = false;
                changed = true;
            }
        }
        let batch_ids: Vec<OwnedEventId> = events
            .iter()
            .filter_map(|event| event.event_id().map(ToOwned::to_owned))
            .collect();
        if changed || room_entry.watch.is_none() {
            if let Ok(state) = room.client().event_cache_store().lock().await {
                match state {
                    matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Clean(store) => {
                        if changed
                            && let Some(current) =
                                fingerprint_with_store(&store, room_id, &room_entry.threads).await?
                        {
                            let unseen = advance_fingerprint_for_batch(
                                &store,
                                room_id,
                                &mut room_entry,
                                &current,
                                &batch_ids,
                            )
                            .await?;
                            if !has_index {
                                let complete = !unseen;
                                if room_entry.complete != complete {
                                    room_entry.complete = complete;
                                    changed = true;
                                }
                            }
                        }
                        if room_entry.watch.is_none() {
                            room_entry.watch = Some(store.watch_events(room_id));
                        }
                    }
                    matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Dirty(store) => {
                        // Another process may have changed stored events without
                        // reporting to our watches: keep the prior snapshot and
                        // force the next lookup to rebuild from it.
                        room_entry.dirty_rebuilt = false;
                        if !has_index && room_entry.complete {
                            room_entry.complete = false;
                            changed = true;
                        }
                        if room_entry.watch.is_none() {
                            room_entry.watch = Some(store.watch_events(room_id));
                        }
                    }
                }
                if let Some(watch) = &room_entry.watch {
                    for root in &room_entry.roots {
                        watch.watch(root.clone());
                    }
                }
            }
            if changed {
                room_entry.persisted = self.persist(&room_entry)?;
            }
        }
        let mut cache = self
            .runtime
            .bundle_cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        cache.put(room_entry);
        Ok(())
    }

    /// Record a root event resolved outside the indexed batch (for example an
    /// edit batch naming an older root).
    pub(super) fn record_root_event(
        &self,
        room_id: &RoomId,
        event: &matrix_sdk::deserialized_responses::TimelineEvent,
    ) -> Result<(), MatrixSearchError> {
        if !event_is_message_root(event) {
            return Ok(());
        }
        let existing = {
            let mut cache = self
                .runtime
                .bundle_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.take(room_id)
        };
        let Some(mut room_entry) = existing.or_else(|| self.load_persisted(room_id)) else {
            return Ok(());
        };
        let changed = record_root_event(&mut room_entry, event);
        if changed {
            if let Some(watch) = &room_entry.watch {
                for root in &room_entry.roots {
                    watch.watch(root.clone());
                }
            }
            room_entry.persisted = self.persist(&room_entry)?;
        }
        let mut cache = self
            .runtime
            .bundle_cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        cache.put(room_entry);
        Ok(())
    }

    /// Retry persisting a cached room after the first index commit created the
    /// room's keyfile (an encrypted index fails closed before that).
    pub(super) fn persist_cached(&self, room_id: &RoomId) -> Result<(), MatrixSearchError> {
        let mut cache = self
            .runtime
            .bundle_cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(entry) = cache.rooms.iter_mut().find(|room| room.room_id == *room_id) else {
            return Ok(());
        };
        if !entry.persisted {
            entry.persisted = self.persist(entry)?;
        }
        Ok(())
    }

    /// Resolve the roots of bundle-only redaction targets, updating the
    /// sidecar from watched writes and changed linked chunks without scanning
    /// the whole room.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn lookup(
        &self,
        room: &matrix_sdk::Room,
        room_cache: &RoomEventCache,
        store: &EventCacheStoreLockGuard,
        dirty: bool,
        unresolved: &HashSet<OwnedEventId>,
        events: &[matrix_sdk::deserialized_responses::TimelineEvent],
        redaction_rules: &RedactionRules,
    ) -> Result<Vec<OwnedEventId>, MatrixSearchError> {
        let room_id = room.room_id();
        let mut room_entry = {
            let mut cache = self
                .runtime
                .bundle_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.take(room_id)
        };
        if dirty && room_entry.as_ref().is_none_or(|entry| !entry.dirty_rebuilt) {
            // A dirty cross-process lock means another process may have
            // changed stored events without reporting to our watches. Reload
            // the on-disk sidecar rather than trusting the in-memory copy.
            room_entry = None;
        }
        let mut room_entry = match room_entry {
            Some(entry) => entry,
            None => match self.load_persisted(room_id) {
                Some(entry) => entry,
                None => {
                    let mut entry =
                        legacy_scan(room, room_cache, store, events, redaction_rules, unresolved)
                            .await?;
                    entry.dirty_rebuilt = dirty;
                    entry.persisted = self.persist(&entry)?;
                    let found: Vec<OwnedEventId> = unresolved
                        .iter()
                        .filter_map(|target| entry.bundles.get(target).cloned())
                        .collect();
                    let mut cache = self
                        .runtime
                        .bundle_cache
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    cache.put(entry);
                    return Ok(found);
                }
            },
        };
        if !dirty {
            room_entry.dirty_rebuilt = false;
        }

        if room_entry.watch.is_none() {
            let watch = store.watch_events(room_id);
            for root in &room_entry.roots {
                watch.watch(root.clone());
            }
            for target in unresolved {
                watch.watch(target.clone());
            }
            room_entry.watch = Some(watch);
        }

        let mut changed = false;
        let mut resolved_roots = HashSet::new();

        // Writes reported by the store watch: re-read only the changed roots
        // (or targets) and update the reverse map.
        let watch_changed = room_entry
            .watch
            .as_ref()
            .map(StoredEventWatch::take_changed)
            .unwrap_or_default();
        for id in watch_changed {
            let event = room_cache
                .find_event(&id)
                .await
                .map_err(|_| MatrixSearchError::Internal)?;
            if let Some(event) = &event {
                if room_entry.roots.contains(&id)
                    || unresolved.contains(&id)
                    || event_is_message_root(event)
                {
                    changed |= record_root_event(&mut room_entry, event);
                }
            } else if room_entry.roots.contains(&id) {
                // Removed root: drop its bundle mappings.
                let old: Vec<_> = room_entry
                    .bundles
                    .iter()
                    .filter(|(_, root)| **root == id)
                    .map(|(edit, _)| edit.clone())
                    .collect();
                for edit in old {
                    room_entry.bundles.remove(&edit);
                    changed = true;
                }
            }
            if unresolved.contains(&id)
                && let Some(event) = event
                && let Some(root) = cached_root(&id, &event)
                && root != id
            {
                resolved_roots.insert(root);
            }
        }

        // Process bounded linked-chunk deltas since the sidecar snapshot.
        let batch_ids: Vec<OwnedEventId> = events
            .iter()
            .filter_map(|event| event.event_id().map(ToOwned::to_owned))
            .collect();
        for _ in 0..2 {
            let Some(current) = fingerprint_with_store(store, room_id, &room_entry.threads).await?
            else {
                break;
            };
            let (chunk_changed, thread_changed) = process_chunk_deltas(
                room,
                room_cache,
                store,
                &mut room_entry,
                &current,
                &batch_ids,
            )
            .await?;
            changed |= chunk_changed || thread_changed;
            if room_entry.fingerprint == current {
                break;
            }
            room_entry.fingerprint = current;
            changed = true;
        }

        // A dirty lock without a rebuild may hide cross-process writes that no
        // watch or chunk delta names (for example an out-of-band saved root).
        // Rebuild once when a target is still missing.
        let mut still_missing = unresolved.iter().any(|target| {
            !room_entry.bundles.contains_key(target) && !resolved_roots.contains(target)
        });
        if still_missing && !room_entry.utd_roots.is_empty() {
            let tracked: Vec<OwnedEventId> = room_entry.utd_roots.iter().cloned().collect();
            for root in tracked {
                if let Some(event) = store
                    .find_event(room_id, &root)
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?
                {
                    changed |= record_root_event(&mut room_entry, &event);
                } else if room_entry.utd_roots.remove(&root) {
                    changed = true;
                }
            }
            still_missing = unresolved.iter().any(|target| {
                !room_entry.bundles.contains_key(target) && !resolved_roots.contains(target)
            });
        }
        if (dirty && !room_entry.dirty_rebuilt && still_missing)
            || (!room_entry.complete && still_missing)
        {
            let mut entry =
                legacy_scan(room, room_cache, store, events, redaction_rules, unresolved).await?;
            entry.dirty_rebuilt = dirty;
            entry.persisted = self.persist(&entry)?;
            room_entry = entry;
            changed = false;
        }

        if let Some(watch) = &room_entry.watch {
            for root in &room_entry.roots {
                watch.watch(root.clone());
            }
            for target in unresolved {
                watch.watch(target.clone());
            }
        }
        if changed {
            room_entry.persisted = self.persist(&room_entry)?;
        }
        let mut found = Vec::new();
        for target in unresolved {
            if let Some(root) = room_entry.bundles.get(target) {
                found.push(root.clone());
            }
        }
        found.extend(resolved_roots);
        let mut cache = self
            .runtime
            .bundle_cache
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        cache.put(room_entry);
        Ok(found)
    }
}

fn event_is_message_root(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> bool {
    matches!(
        event.raw().deserialize(),
        Ok(AnySyncTimelineEvent::MessageLike(
            AnySyncMessageLikeEvent::RoomMessage(_)
                | AnySyncMessageLikeEvent::RoomEncrypted(_)
                | AnySyncMessageLikeEvent::Sticker(_)
                | AnySyncMessageLikeEvent::PollStart(_)
                | AnySyncMessageLikeEvent::UnstablePollStart(_)
        ))
    )
}

fn thread_id_of(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> Option<OwnedEventId> {
    if event.is_thread_root() {
        return event.event_id().map(ToOwned::to_owned);
    }
    let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(message))) =
        event.raw().deserialize()
    else {
        return None;
    };
    let original = message.as_original()?;
    match &original.content.relates_to {
        Some(Relation::Thread(thread)) => Some(thread.event_id.clone()),
        _ => None,
    }
}

fn root_is_utd(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> bool {
    matches!(
        event.raw().deserialize(),
        Ok(AnySyncTimelineEvent::MessageLike(
            AnySyncMessageLikeEvent::RoomEncrypted(_)
        ))
    )
}

/// Record one root event's bundle mapping and identity in `entry`.
fn record_root_event(
    entry: &mut BundleRoom,
    event: &matrix_sdk::deserialized_responses::TimelineEvent,
) -> bool {
    let Some(root_id) = event.event_id().map(ToOwned::to_owned) else {
        return false;
    };
    let mut changed = entry.roots.insert(root_id.clone());
    if root_is_utd(event) {
        changed |= entry.utd_roots.insert(root_id.clone());
    } else {
        changed |= entry.utd_roots.remove(&root_id);
    }
    if let Some(thread_id) = thread_id_of(event)
        && entry.threads.insert(thread_id)
    {
        changed = true;
    }
    // A standalone replacement edit also maps to the message it replaces, so
    // a later redaction can still find the root after the relation is stripped.
    if let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(message))) =
        event.raw().deserialize()
        && let Some(original) = message.as_original()
        && let Some(Relation::Replacement(replacement)) = &original.content.relates_to
        && replacement.event_id != root_id
        && entry
            .bundles
            .insert(root_id.clone(), replacement.event_id.clone())
            .is_none()
    {
        changed = true;
    }
    let bundle_id = event
        .bundled_replacement()
        .and_then(|bundle| bundle.event_id().map(ToOwned::to_owned));
    if let Some(edit_id) = bundle_id
        && entry.bundles.insert(edit_id, root_id).is_none()
    {
        changed = true;
    }
    changed
}

async fn advance_fingerprint_for_batch(
    store: &EventCacheStoreLockGuard,
    room_id: &RoomId,
    entry: &mut BundleRoom,
    current: &RoomFingerprint,
    batch_ids: &[OwnedEventId],
) -> Result<bool, MatrixSearchError> {
    let old_room = entry.fingerprint.room.clone();
    let old_threads: HashMap<String, ChunkFingerprint> =
        entry.fingerprint.threads.iter().cloned().collect();
    let mut unseen = false;
    let room_positions = if old_room != current.room && !batch_ids.is_empty() {
        store
            .filter_duplicated_events(LinkedChunkId::Room(room_id), batch_ids.to_vec())
            .await
            .map_err(|_| MatrixSearchError::Internal)?
    } else {
        Vec::new()
    };
    let (room_fp, room_unseen) = merge_chunk_fingerprint(&old_room, &current.room, &room_positions);
    entry.fingerprint.room = room_fp;
    unseen |= room_unseen;

    let empty = ChunkFingerprint::new();
    let mut merged_threads = Vec::with_capacity(current.threads.len());
    for (thread_str, current_fp) in &current.threads {
        let old_fp = old_threads.get(thread_str.as_str()).unwrap_or(&empty);
        let positions = if old_fp != current_fp && !batch_ids.is_empty() {
            match OwnedEventId::try_from(thread_str.clone()) {
                Ok(thread_id) => store
                    .filter_duplicated_events(
                        LinkedChunkId::Thread(room_id, &thread_id),
                        batch_ids.to_vec(),
                    )
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?,
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let (merged, thread_unseen) = merge_chunk_fingerprint(old_fp, current_fp, &positions);
        unseen |= thread_unseen;
        merged_threads.push((thread_str.clone(), merged));
    }
    merged_threads.sort_by(|a, b| a.0.cmp(&b.0));
    entry.fingerprint.threads = merged_threads;
    Ok(unseen)
}

/// Advance chunk metadata only when every item in a changed chunk is part of
/// this batch. Any other change keeps the old metadata so `lookup` reads the
/// chunk as a delta instead of swallowing unseen stored items.
fn merge_chunk_fingerprint(
    old: &ChunkFingerprint,
    current: &ChunkFingerprint,
    batch_positions: &[(OwnedEventId, Position)],
) -> (ChunkFingerprint, bool) {
    let old_map: HashMap<u64, (Option<u64>, Option<u64>, usize)> = old
        .iter()
        .map(|&(id, prev, next, num)| (id, (prev, next, num)))
        .collect();
    let mut merged = Vec::with_capacity(current.len());
    let mut unseen = false;
    for &(id, prev, next, num) in current {
        let batch_in_chunk = batch_positions
            .iter()
            .filter(|(_, position)| position.chunk_identifier().index() == id)
            .count();
        let new_meta = (id, prev, next, num);
        match old_map.get(&id) {
            Some(&(old_prev, old_next, old_num)) => {
                let old_meta = (id, old_prev, old_next, old_num);
                if old_meta == new_meta || num == 0 || batch_in_chunk == num {
                    merged.push(new_meta);
                } else {
                    merged.push(old_meta);
                    unseen = true;
                }
            }
            None => {
                if num == 0 || batch_in_chunk == num {
                    merged.push(new_meta);
                } else {
                    unseen = true;
                }
            }
        }
    }
    merged.sort_unstable();
    (merged, unseen)
}

async fn fingerprint_with_store(
    store: &EventCacheStoreLockGuard,
    room_id: &RoomId,
    threads: &HashSet<OwnedEventId>,
) -> Result<Option<RoomFingerprint>, MatrixSearchError> {
    let Some(room_fp) = chunk_fingerprint(store, LinkedChunkId::Room(room_id)).await? else {
        return Ok(None);
    };
    let mut thread_fps = Vec::new();
    for thread in threads {
        let fp = chunk_fingerprint(store, LinkedChunkId::Thread(room_id, thread))
            .await?
            .unwrap_or_default();
        thread_fps.push((thread.to_string(), fp));
    }
    thread_fps.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Some(RoomFingerprint {
        room: room_fp,
        threads: thread_fps,
    }))
}

async fn chunk_fingerprint(
    store: &EventCacheStoreLockGuard,
    linked_chunk_id: LinkedChunkId<'_>,
) -> Result<Option<ChunkFingerprint>, MatrixSearchError> {
    let metadata = store
        .load_all_chunks_metadata(linked_chunk_id)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    if metadata.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut fp: ChunkFingerprint = metadata
        .iter()
        .map(|chunk| {
            (
                chunk.identifier.index(),
                chunk.previous.map(|id| id.index()),
                chunk.next.map(|id| id.index()),
                chunk.num_items,
            )
        })
        .collect();
    fp.sort_unstable();
    Ok(Some(fp))
}

fn changed_chunk_ids(old: &ChunkFingerprint, new: &ChunkFingerprint) -> Vec<u64> {
    let old_map: HashMap<u64, (Option<u64>, Option<u64>, usize)> = old
        .iter()
        .map(|&(id, prev, next, num)| (id, (prev, next, num)))
        .collect();
    let mut changed = Vec::new();
    for &(id, prev, next, num) in new {
        match old_map.get(&id) {
            Some(&(old_prev, old_next, old_num))
                if old_prev == prev && old_next == next && old_num == num => {}
            _ => changed.push(id),
        }
    }
    changed
}

async fn process_chunk_deltas(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    store: &EventCacheStoreLockGuard,
    entry: &mut BundleRoom,
    current: &RoomFingerprint,
    batch_ids: &[OwnedEventId],
) -> Result<(bool, bool), MatrixSearchError> {
    let room_id = room.room_id();
    let mut changed = false;
    let mut thread_changed = false;

    let old_threads: HashMap<String, ChunkFingerprint> =
        entry.fingerprint.threads.iter().cloned().collect();

    // Room chunk deltas.
    let room_changed = changed_chunk_ids(&entry.fingerprint.room, &current.room);
    if !room_changed.is_empty() {
        let batch_positions = if batch_ids.is_empty() {
            Vec::new()
        } else {
            store
                .filter_duplicated_events(LinkedChunkId::Room(room_id), batch_ids.to_vec())
                .await
                .map_err(|_| MatrixSearchError::Internal)?
        };
        for chunk_id in room_changed {
            let old_meta = entry
                .fingerprint
                .room
                .iter()
                .find(|&&(id, _, _, _)| id == chunk_id);
            let new_meta = current.room.iter().find(|&&(id, _, _, _)| id == chunk_id);
            let old_num = old_meta.map(|m| m.3);
            let batch_in_chunk = batch_positions
                .iter()
                .filter(|(_, position)| {
                    position.chunk_identifier().index() == chunk_id
                        && old_num.is_none_or(|old_num| position.index() >= old_num)
                })
                .count();
            if skip_chunk_read(old_meta, new_meta, batch_in_chunk) {
                continue;
            }
            changed |=
                load_chunk_events(store, LinkedChunkId::Room(room_id), chunk_id, entry).await?;
        }
    }

    // Known thread chunk deltas.
    let empty_fp = ChunkFingerprint::new();
    for (thread_str, new_fp) in &current.threads {
        let old_fp = old_threads.get(thread_str.as_str()).unwrap_or(&empty_fp);
        let Ok(thread_id) = OwnedEventId::try_from(thread_str.clone()) else {
            continue;
        };
        let changed_ids = changed_chunk_ids(old_fp, new_fp);
        if changed_ids.is_empty() {
            continue;
        }
        let linked = LinkedChunkId::Thread(room_id, &thread_id);
        let batch_positions = if batch_ids.is_empty() {
            Vec::new()
        } else {
            store
                .filter_duplicated_events(linked, batch_ids.to_vec())
                .await
                .map_err(|_| MatrixSearchError::Internal)?
        };
        for chunk_id in changed_ids {
            let old_meta = old_fp.iter().find(|&&(id, _, _, _)| id == chunk_id);
            let new_meta = new_fp.iter().find(|&&(id, _, _, _)| id == chunk_id);
            let old_num = old_meta.map(|m| m.3);
            let batch_in_chunk = batch_positions
                .iter()
                .filter(|(_, position)| {
                    position.chunk_identifier().index() == chunk_id
                        && old_num.is_none_or(|old_num| position.index() >= old_num)
                })
                .count();
            if skip_chunk_read(old_meta, new_meta, batch_in_chunk) {
                continue;
            }
            thread_changed |= load_chunk_events(store, linked, chunk_id, entry).await?;
        }
    }

    // Keep the watch aligned with roots discovered by loading chunks.
    if let Some(watch) = &entry.watch {
        for root in &entry.roots {
            watch.watch(root.clone());
        }
    }
    let _ = room_cache;
    Ok((changed, thread_changed))
}

fn skip_chunk_read(
    old_meta: Option<&(u64, Option<u64>, Option<u64>, usize)>,
    new_meta: Option<&(u64, Option<u64>, Option<u64>, usize)>,
    batch_in_chunk: usize,
) -> bool {
    let Some(&(_, _, _, new_num)) = new_meta else {
        // Removed chunk: no new bundles.
        return true;
    };
    let Some(&(_, old_prev, old_next, old_num)) = old_meta else {
        // New chunk: only skip when every item is accounted for by this batch.
        return new_num == batch_in_chunk;
    };
    let new_prev = new_meta.map(|m| m.1).unwrap_or(None);
    let new_next = new_meta.map(|m| m.2).unwrap_or(None);
    if old_prev != new_prev || old_next != new_next {
        return false;
    }
    if new_num < old_num {
        // A removal can share a chunk update with unseen pushes; read it.
        return false;
    }
    let added = new_num - old_num;
    added == 0 || added == batch_in_chunk
}

async fn load_chunk_events(
    store: &EventCacheStoreLockGuard,
    linked_chunk_id: LinkedChunkId<'_>,
    chunk_id: u64,
    entry: &mut BundleRoom,
) -> Result<bool, MatrixSearchError> {
    let Some(chunk) = store
        .load_chunk_events_before_position(
            linked_chunk_id,
            ChunkIdentifier::new(chunk_id),
            i64::MAX as u64,
        )
        .await
        .map_err(|_| MatrixSearchError::Internal)?
    else {
        return Ok(false);
    };
    let ChunkContent::Items(items) = chunk.content else {
        return Ok(false);
    };
    let mut changed = false;
    for event in items {
        if event_is_message_root(&event) {
            changed |= record_root_event(entry, &event);
        }
    }
    Ok(changed)
}

async fn legacy_scan(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    store: &EventCacheStoreLockGuard,
    events: &[matrix_sdk::deserialized_responses::TimelineEvent],
    redaction_rules: &RedactionRules,
    unresolved: &HashSet<OwnedEventId>,
) -> Result<BundleRoom, MatrixSearchError> {
    let room_id = room.room_id();
    let mut entry = BundleRoom::new(room_id.to_owned());
    entry.complete = true;

    let messages = store
        .get_room_events(room_id, Some("m.room.message"), None)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let encrypted = store
        .get_room_events(room_id, Some("m.room.encrypted"), None)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let redactions = store
        .get_room_events(room_id, Some("m.room.redaction"), None)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;

    let mut all_roots: Vec<&matrix_sdk::deserialized_responses::TimelineEvent> =
        Vec::with_capacity(messages.len() + encrypted.len());
    all_roots.extend(messages.iter());
    all_roots.extend(encrypted.iter());

    let stored_ids: HashSet<OwnedEventId> = all_roots
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    let mut redacted_targets = HashSet::new();
    for event in events.iter().chain(redactions.iter()) {
        if let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomRedaction(
            redaction,
        ))) = event.raw().deserialize()
            && let Some(target) = redaction.redacts(redaction_rules)
        {
            redacted_targets.insert(target.to_owned());
        }
    }

    let mut repaired = Vec::new();
    for event in &all_roots {
        let Some(root_id) = event.event_id().map(ToOwned::to_owned) else {
            continue;
        };
        record_root_event(&mut entry, event);
        let Some(bundle) = event.bundled_replacement() else {
            continue;
        };
        let Some(edit_id) = bundle.event_id().map(ToOwned::to_owned) else {
            continue;
        };
        entry.bundles.insert(edit_id.clone(), root_id.clone());
        // Skip UTD bundles and already-redacted roots/targets in the repair
        // pass; the redaction path itself handles them.
        if bundle.kind.is_utd()
            || redacted_targets.contains(&edit_id)
            || redacted_targets.contains(&root_id)
            || super::timeline_event_is_redacted(event)
        {
            continue;
        }
        if !stored_ids.contains(&edit_id) {
            repaired.push(*bundle);
        }
    }

    let mut saved = HashSet::new();
    for event in repaired {
        let Some(id) = event.event_id().map(ToOwned::to_owned) else {
            continue;
        };
        if !saved.insert(id) {
            continue;
        }
        store
            .save_event(room_id, event)
            .await
            .map_err(|_| MatrixSearchError::Internal)?;
    }

    let watch = store.watch_events(room_id);
    for root in &entry.roots {
        watch.watch(root.clone());
    }
    for target in unresolved {
        watch.watch(target.clone());
    }
    entry.watch = Some(watch);
    entry.fingerprint = fingerprint_with_store(store, room_id, &entry.threads)
        .await?
        .unwrap_or_default();
    let _ = room_cache;
    Ok(entry)
}
