//! The crawler's write-through to the persistent index (#2688).
//!
//! The SDK suppresses a repeated write only while its in-memory receipt (256
//! roots per room) survives; after that, or in a new process, it replaces an
//! unchanged document with another commit. The committed index is the one
//! record that stays atomic with its own commits, so ask it which versions it
//! holds and write only the rest.
//!
//! The lookup normally runs before the writer lock is taken, so searches do not
//! wait for it, and is accepted only if the room's commit record is still the
//! same once the lock is held; every commit rewrites that record. Otherwise the
//! index is searched again right before the lock is taken, as often as another
//! commit still lands in between (`search_then_lock`), and the events are judged
//! under the lock.
//!
//! An index kept in memory has no commit record. There the second search is not
//! verified: a writer that enqueues at the wrong moment can make the crawler
//! write a document again, which costs a commit and changes no search result.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::poll_fn,
    io,
    path::{Path, PathBuf},
    pin::pin,
    task::Poll,
};

use koushi_diagnostics::{
    HistoryMetric, HistoryOrigin, increment_history_metric, process_cpu_nanos,
    record_history_metric,
};
use matrix_sdk::{
    deserialized_responses::TimelineEvent,
    event_cache::RoomEventCache,
    linked_chunk::LinkedChunkId,
    ruma::{
        EventId, MilliSecondsSinceUnixEpoch, OwnedEventId, RoomId,
        events::{
            AnySyncMessageLikeEvent, AnySyncTimelineEvent,
            relation::RelationType,
            room::message::{MessageType, Relation, SyncRoomMessageEvent},
        },
        room_version_rules::RedactionRules,
    },
    search_index::{SearchIndex, SearchIndexGuard},
};
use matrix_sdk_base::event_cache::store::{EventCacheStoreLockState, StoredEventWatch};
use matrix_sdk_search::error::IndexError;

mod membership;
mod segment_sync;
pub use membership::MatrixSearchMembershipDiagnostics;
pub(crate) use membership::SearchMembershipRuntime;

use super::{MatrixSearchError, matrix_search_error_from_index};
use crate::MatrixClientSession;

/// Index a room's events in the persistent ngram index now, awaiting the commit.
///
/// The SDK's own indexing runs in a background subscriber task that consumes
/// linked-chunk updates and can lag (`RecvError::Lagged`) or fail silently, so a
/// caller that needs an acknowledgement before reporting a successful crawl page
/// must write through here instead: the fork's index guard commits synchronously, so
/// an `Ok` return acknowledges the prepared operations. Events whose document
/// version the committed index already holds are left out, so a replay commits
/// nothing; the guard's mutex serialises the write with the subscriber.
/// Unindexable events may produce no operation.
///
/// A room the local indexing policy excludes (#2780) commits only corrections
/// and returns [`MatrixSearchError::IndexingDisabled`]: the events are not
/// acknowledged, so a crawl keeps its cursor and reads them again later.
pub async fn index_room_events_now(
    session: &MatrixClientSession,
    room_id: &str,
    events: Vec<TimelineEvent>,
) -> Result<(), MatrixSearchError> {
    index_room_events_now_for_origin(session, room_id, events, HistoryOrigin::Crawler).await
}

/// Index events with an explicit history origin for shared instrumentation.
pub async fn index_room_events_now_for_origin(
    session: &MatrixClientSession,
    room_id: &str,
    events: Vec<TimelineEvent>,
    origin: HistoryOrigin,
) -> Result<(), MatrixSearchError> {
    index_room_events_now_for_origin_committed(session, room_id, events, origin)
        .await
        .map(|_| ())
}

/// Like [`index_room_events_now_for_origin`], reporting whether an effective
/// write was committed (false when every event was already indexed or no
/// indexable operation remained).
pub async fn index_room_events_now_for_origin_committed(
    session: &MatrixClientSession,
    room_id: &str,
    events: Vec<TimelineEvent>,
    origin: HistoryOrigin,
) -> Result<bool, MatrixSearchError> {
    index_room_events_fast(session, room_id, events, origin).await
}

fn micros(duration: std::time::Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

fn commit_index_failure_metric(error: &IndexError) -> HistoryMetric {
    match error {
        IndexError::OpenDirectoryError(_) | IndexError::IO(_) => {
            HistoryMetric::CrawlerFailureCommitIoOpenDir
        }
        IndexError::TantivyError(_)
        | IndexError::IndexWriteError(_)
        | IndexError::IndexSchemaError(_) => HistoryMetric::CrawlerFailureCommitTantivyWriteSchema,
        IndexError::QueryParserError(_) | IndexError::EmptyMessage => {
            HistoryMetric::CrawlerFailureCommitQueryEmpty
        }
        IndexError::MessageTypeNotSupported
        | IndexError::CannotIndexRedactedMessage
        | IndexError::EventPreparationFailed => {
            HistoryMetric::CrawlerFailureCommitUnsupportedRedactedPrep
        }
    }
}

fn record_commit_index_failure(origin: HistoryOrigin, error: &IndexError) {
    increment_history_metric(origin, commit_index_failure_metric(error));
}

async fn lock_index(
    index: &SearchIndex,
    origin: HistoryOrigin,
    metric: HistoryMetric,
) -> SearchIndexGuard<'_> {
    let started = std::time::Instant::now();
    let guard = index.lock().await;
    record_history_metric(origin, metric, micros(started.elapsed()));
    guard
}

async fn membership_blocking<T>(
    origin: HistoryOrigin,
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError>
where
    T: Send + 'static,
{
    let started = std::time::Instant::now();
    let result = tokio::task::spawn_blocking(job).await;
    record_history_metric(
        origin,
        HistoryMetric::ElapsedMicros,
        micros(started.elapsed()),
    );
    increment_history_metric(origin, HistoryMetric::StatementWork);
    result
}

/// Production crawler write path using narrow authenticated local membership
/// metadata bound to `meta.json` (#2770 workstream B), retaining `held_documents`
/// via `search_then_lock` as the fallback authority for missing, stale,
/// unreadable, or keyless evidence.
async fn index_room_events_fast(
    session: &MatrixClientSession,
    room_id: &str,
    events: Vec<TimelineEvent>,
    origin: HistoryOrigin,
) -> Result<bool, MatrixSearchError> {
    if events.is_empty() {
        return Ok(false);
    }

    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| {
        increment_history_metric(origin, HistoryMetric::CrawlerFailureLookupRoomCacheStore);
        MatrixSearchError::Query
    })?;
    let Some(room) = session.client().get_room(&room_id) else {
        increment_history_metric(origin, HistoryMetric::CrawlerFailureLookupRoomCacheStore);
        return Err(MatrixSearchError::Query);
    };
    let (room_cache, _drop_handles) = room
        .client()
        .event_cache()
        .ok_or_else(|| {
            increment_history_metric(origin, HistoryMetric::CrawlerFailureLookupRoomCacheStore);
            MatrixSearchError::Internal
        })?
        .room(room.room_id())
        .await
        .map_err(|_| {
            increment_history_metric(origin, HistoryMetric::CrawlerFailureLookupRoomCacheStore);
            MatrixSearchError::Internal
        })?;
    // #2780: a disabled room accepts no new searchable content. Corrections
    // (redactions; edits reduced to removals) still settle under the writer
    // lock so obsolete results do not survive.
    let redaction_rules = room.clone_info().room_version_rules_or_default().redaction;
    if !session.search_indexing_allows_room(room_id.as_str()) {
        let client = session.client();
        let guard = client.search_index().lock().await;
        if !session.search_indexing_allows_room(room_id.as_str()) {
            return Err(reject_disabled_page(
                session,
                guard,
                events,
                &room_cache,
                &room_id,
                &redaction_rules,
                origin,
            )
            .await);
        }
        drop(guard);
    }
    let mut events = events;
    // The durable live queue owns these roots until their due batch. A history
    // scan may certify its cursor because the pending IDs survive independently.
    if room
        .client()
        .event_cache()
        .and_then(|cache| cache.live_search_batching())
        .is_some()
    {
        let pending = {
            let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
                room.client()
                    .event_cache_store()
                    .lock()
                    .await
                    .map_err(|_| {
                        increment_history_metric(
                            origin,
                            HistoryMetric::CrawlerFailureLookupRoomCacheStore,
                        );
                        MatrixSearchError::Internal
                    })?;
            store
                .pending_search_ids(
                    &room_id,
                    events
                        .iter()
                        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
                        .collect(),
                )
                .await
                .map_err(|_| {
                    increment_history_metric(
                        origin,
                        HistoryMetric::CrawlerFailureLookupRoomCacheStore,
                    );
                    MatrixSearchError::Internal
                })?
        };
        if !pending.is_empty() {
            let pending: HashSet<_> = pending.into_iter().collect();
            events.retain(|event| event.event_id().is_none_or(|id| !pending.contains(id)));
        }
    }
    if events.is_empty() {
        return Ok(false);
    }
    let client = session.client();
    let room_dir: Option<PathBuf> = session
        .search_index_directory()
        .map(|directory| directory.join(room_id.as_str()));
    let record: Option<PathBuf> = room_dir.as_ref().map(|dir| dir.join("meta.json"));
    let has_index = record.as_ref().is_none_or(|path| path.exists());
    let roots_refresh = roots_to_refresh(
        &room,
        &room_cache,
        session.search_membership(),
        &redaction_rules,
        &events,
        has_index,
    )
    .await
    .inspect_err(|_| {
        increment_history_metric(origin, HistoryMetric::CrawlerFailureUnindexedRefresh);
    })?;
    // After the redactions, so each root is rewritten in the same commit.
    events.extend(roots_refresh);

    let roots = document_roots(&redaction_rules, &events);
    let query = document_query_for_roots(&roots);
    let index = client.search_index();

    // Phase 1: optimistic narrow lookup before acquiring the writer lock,
    // accepted only if `meta.json` is byte-for-byte unchanged once locked.
    let (mut guard, missing) = if roots.is_empty() {
        (
            lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await,
            Some(events.clone()),
        )
    } else if let (Some(room_dir), Some(record)) = (room_dir.as_ref(), record.as_ref()) {
        match read_record(record) {
            Ok(None) => {
                // Room has no committed index yet: `held` is empty.
                let computed = unindexed_events(
                    &room,
                    &room_cache,
                    &redaction_rules,
                    &events,
                    &HashSet::new(),
                )
                .await
                .inspect_err(|_| {
                    increment_history_metric(origin, HistoryMetric::CrawlerFailureUnindexedRefresh);
                })?;
                let guard = lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await;
                let unchanged = read_record(record).ok() == Some(None);
                if unchanged {
                    session
                        .search_membership()
                        .record_fast_hit(session.diagnostic_counters());
                    (guard, Some(computed))
                } else {
                    (guard, None)
                }
            }
            Ok(Some(before_bytes)) => {
                let runtime = session.search_membership_arc();
                let room_dir_owned = room_dir.clone();
                let room_id_str = room_id.to_string();
                let key = session.search_index_key().cloned();
                let roots_owned = roots.clone();
                let before_for_task = before_bytes.clone();
                let optimistic = membership_blocking(origin, move || {
                    membership::lookup_optimistic(
                        &runtime,
                        &room_dir_owned,
                        &room_id_str,
                        &before_for_task,
                        key.as_ref(),
                        &roots_owned,
                    )
                })
                .await
                .map_err(|_| {
                    increment_history_metric(
                        origin,
                        HistoryMetric::CrawlerFailureLookupMembershipHeld,
                    );
                    MatrixSearchError::Internal
                })?;
                match optimistic {
                    membership::OptimisticLookupResult::Hit(held) => {
                        let computed =
                            unindexed_events(&room, &room_cache, &redaction_rules, &events, &held)
                                .await
                                .inspect_err(|_| {
                                    increment_history_metric(
                                        origin,
                                        HistoryMetric::CrawlerFailureUnindexedRefresh,
                                    );
                                })?;
                        let guard =
                            lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await;
                        let unchanged =
                            read_record(record).ok().as_ref() == Some(&Some(before_bytes));
                        if unchanged {
                            session
                                .search_membership()
                                .record_fast_hit(session.diagnostic_counters());
                            (guard, Some(computed))
                        } else {
                            (guard, None)
                        }
                    }
                    membership::OptimisticLookupResult::NeedsSync => (
                        lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await,
                        None,
                    ),
                }
            }
            Err(_) => (
                lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await,
                None,
            ),
        }
    } else {
        (
            lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await,
            None,
        )
    };

    // Phase 2: locked resolution when optimistic lookup was missing, stale, or
    // overtaken by another writer.
    let mut fallback_diag_before = None;
    let events = match (missing, &query) {
        (Some(missing), _) => missing,
        (None, None) => events,
        (None, Some(query)) => {
            let resolved_held =
                if let (Some(room_dir), Some(record)) = (room_dir.as_ref(), record.as_ref()) {
                    let current_meta = read_record(record).map_err(|_| {
                        increment_history_metric(
                            origin,
                            HistoryMetric::CrawlerFailureLookupMembershipHeld,
                        );
                        MatrixSearchError::Internal
                    })?;
                    match current_meta {
                        None => {
                            session
                                .search_membership()
                                .record_fast_hit(session.diagnostic_counters());
                            Some(HashSet::new())
                        }
                        Some(meta_bytes) => {
                            let runtime = session.search_membership_arc();
                            let room_dir_owned = room_dir.clone();
                            let room_id_str = room_id.to_string();
                            let key = session.search_index_key().cloned();
                            let roots_owned = roots.clone();
                            let locked = membership_blocking(origin, move || {
                                membership::sync_and_lookup_locked(
                                    &runtime,
                                    &room_dir_owned,
                                    &room_id_str,
                                    &meta_bytes,
                                    key.as_ref(),
                                    &roots_owned,
                                )
                            })
                            .await
                            .map_err(|_| {
                                increment_history_metric(
                                    origin,
                                    HistoryMetric::CrawlerFailureLookupMembershipHeld,
                                );
                                MatrixSearchError::Internal
                            })?;
                            if let Some(outcome) = locked {
                                if let Some(stats) = outcome.sync_stats {
                                    session.search_membership().record_metadata_sync(
                                        session.diagnostic_counters(),
                                        stats.opened_files,
                                        stats.opened_bytes,
                                    );
                                }
                                session
                                    .search_membership()
                                    .record_fast_hit(session.diagnostic_counters());
                                Some(outcome.held)
                            } else {
                                None
                            }
                        }
                    }
                } else {
                    None
                };

            let held = match resolved_held {
                Some(held) => held,
                None => {
                    // Release the lock briefly to snapshot SDK diagnostics before
                    // falling back; `search_then_lock` releases it immediately anyway.
                    drop(guard);
                    fallback_diag_before = Some(index.diagnostics().await);
                    guard = lock_index(index, origin, HistoryMetric::WriterCommitWaitMicros).await;
                    let held;
                    (guard, held) = search_then_lock(index, guard, record.as_deref(), || {
                        held_documents_fallback(session, &room, query)
                    })
                    .await
                    .inspect_err(|_| {
                        increment_history_metric(
                            origin,
                            HistoryMetric::CrawlerFailureLookupMembershipHeld,
                        );
                    })?;
                    held
                }
            };
            unindexed_events(&room, &room_cache, &redaction_rules, &events, &held)
                .await
                .inspect_err(|_| {
                    increment_history_metric(origin, HistoryMetric::CrawlerFailureUnindexedRefresh);
                })?
        }
    };

    if events.is_empty() {
        drop(guard);
        if let Some(before) = fallback_diag_before {
            let after = index.diagnostics().await;
            session.search_membership().record_component_io(
                session.diagnostic_counters(),
                after
                    .opened_files_total
                    .saturating_sub(before.opened_files_total),
                after
                    .decrypted_bytes_total
                    .saturating_sub(before.decrypted_bytes_total),
            );
        }
        return Ok(false);
    }

    let meta_before_commit = record
        .as_deref()
        .and_then(|path| read_record(path).ok().flatten());
    if !session.search_indexing_allows_room(room_id.as_str()) {
        return Err(reject_disabled_page(
            session,
            guard,
            events,
            &room_cache,
            &room_id,
            &redaction_rules,
            origin,
        )
        .await);
    }
    let written_count = events.len() as u64;
    let commit_bytes = events
        .iter()
        .map(|event| event.kind.raw().json().get().len() as u64)
        .sum::<u64>();
    let commit_started = std::time::Instant::now();
    let commit_cpu_started = process_cpu_nanos();
    let commit_result = guard
        .bulk_handle_timeline_event(events.into_iter(), &room_cache, &room_id, &redaction_rules)
        .await;
    record_history_metric(
        origin,
        HistoryMetric::WriterCommitElapsedMicros,
        micros(commit_started.elapsed()),
    );
    record_history_metric(
        origin,
        HistoryMetric::WriterCommitCpuMicros,
        process_cpu_nanos()
            .saturating_sub(commit_cpu_started)
            .saturating_div(1_000),
    );
    commit_result.map_err(|error| {
        record_commit_index_failure(origin, &error);
        matrix_search_error_from_index(&error)
    })?;
    record_history_metric(origin, HistoryMetric::WriterCommitBatches, 1);
    record_history_metric(origin, HistoryMetric::WriterCommitEvents, written_count);
    record_history_metric(origin, HistoryMetric::WriterCommitBytes, commit_bytes);
    session
        .search_membership()
        .record_effective_write(session.diagnostic_counters(), written_count);

    // Phase 3: while still holding the writer lock, incrementally sync the
    // newly flushed segment(s) into the authenticated membership store so the
    // next batch stays on the fast path across committed generations.
    if let (Some(room_dir), Some(record)) = (room_dir, record)
        && let Ok(Some(after_bytes)) = read_record(&record)
        && meta_before_commit.as_deref() != Some(after_bytes.as_slice())
    {
        let runtime = session.search_membership_arc();
        let room_id_str = room_id.to_string();
        let key = session.search_index_key().cloned();
        if let Ok(Some(stats)) = membership_blocking(origin, move || {
            membership::sync_after_commit_locked(
                &runtime,
                &room_dir,
                &room_id_str,
                &after_bytes,
                key.as_ref(),
            )
        })
        .await
        {
            session.search_membership().record_metadata_sync(
                session.diagnostic_counters(),
                stats.opened_files,
                stats.opened_bytes,
            );
        }
    }

    drop(guard);
    if let Some(before) = fallback_diag_before {
        let after = index.diagnostics().await;
        session.search_membership().record_component_io(
            session.diagnostic_counters(),
            after
                .opened_files_total
                .saturating_sub(before.opened_files_total),
            after
                .decrypted_bytes_total
                .saturating_sub(before.decrypted_bytes_total),
        );
    }

    Ok(true)
}

/// Settle a page the local indexing policy refused (#2780).
///
/// Corrections in it still commit under the held writer lock, so obsolete
/// results do not survive. The caller always gets an error, never an
/// acknowledgement of the page.
async fn reject_disabled_page(
    session: &MatrixClientSession,
    mut guard: SearchIndexGuard<'_>,
    events: Vec<TimelineEvent>,
    room_cache: &RoomEventCache,
    room_id: &RoomId,
    redaction_rules: &RedactionRules,
    origin: HistoryOrigin,
) -> MatrixSearchError {
    let settled = guard
        .bulk_handle_timeline_event_with_policy(
            events.into_iter(),
            room_cache,
            room_id,
            redaction_rules,
            false,
        )
        .await;
    drop(guard);
    session.record_rejected_crawl_page();
    match settled {
        Ok(()) => MatrixSearchError::IndexingDisabled,
        Err(error) => {
            record_commit_index_failure(origin, &error);
            matrix_search_error_from_index(&error)
        }
    }
}

/// [`index_room_events_now`] with the lookup of the committed documents as a
/// parameter, so a test can let another writer in at a chosen point.
#[cfg(test)]
async fn index_events_with(
    session: &MatrixClientSession,
    room_id: &str,
    events: Vec<TimelineEvent>,
    held_documents: impl AsyncFn(
        &matrix_sdk::Room,
        &str,
    ) -> Result<HashSet<OwnedEventId>, MatrixSearchError>,
) -> Result<(), MatrixSearchError> {
    if events.is_empty() {
        return Ok(());
    }

    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let Some(room) = session.client().get_room(&room_id) else {
        return Err(MatrixSearchError::Query);
    };
    let (room_cache, _drop_handles) = room
        .client()
        .event_cache()
        .ok_or(MatrixSearchError::Internal)?
        .room(room.room_id())
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let mut events = events;
    // The durable live queue owns these roots until their due batch. A history
    // scan may certify its cursor because the pending IDs survive independently.
    if room
        .client()
        .event_cache()
        .and_then(|cache| cache.live_search_batching())
        .is_some()
    {
        let pending = {
            let (EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store)) =
                room.client()
                    .event_cache_store()
                    .lock()
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?;
            store
                .pending_search_ids(
                    &room_id,
                    events
                        .iter()
                        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
                        .collect(),
                )
                .await
                .map_err(|_| MatrixSearchError::Internal)?
        };
        if !pending.is_empty() {
            let pending: HashSet<_> = pending.into_iter().collect();
            events.retain(|event| event.event_id().is_none_or(|id| !pending.contains(id)));
        }
    }
    if events.is_empty() {
        return Ok(());
    }
    let redaction_rules = room.clone_info().room_version_rules_or_default().redaction;
    let client = session.client();
    let record: Option<PathBuf> = session
        .search_index_directory()
        .map(|directory| directory.join(room_id.as_str()).join("meta.json"));
    let has_index = record.as_ref().is_none_or(|path| path.exists());
    let roots = roots_to_refresh(
        &room,
        &room_cache,
        session.search_membership(),
        &redaction_rules,
        &events,
        has_index,
    )
    .await?;
    // After the redactions, so each root is rewritten in the same commit.
    events.extend(roots);

    let query = document_query(&redaction_rules, &events);
    let optimistic = async || {
        let held = match &query {
            Some(query) => {
                // `lookup_then_lock` runs before the index lock is acquired, so
                // sampling SDK diagnostics around the lookup cannot deadlock.
                let before = session.client().search_index().diagnostics().await;
                let result = held_documents(&room, query).await;
                let after = session.client().search_index().diagnostics().await;
                session.search_membership().record_component_io(
                    session.diagnostic_counters(),
                    after
                        .opened_files_total
                        .saturating_sub(before.opened_files_total),
                    after
                        .decrypted_bytes_total
                        .saturating_sub(before.decrypted_bytes_total),
                );
                result?
            }
            None => HashSet::new(),
        };
        unindexed_events(&room, &room_cache, &redaction_rules, &events, &held).await
    };
    let index = client.search_index();
    let (mut guard, missing) =
        lookup_then_lock(record.as_deref(), optimistic, || index.lock()).await?;
    let events = match (missing, &query) {
        (Some(missing), _) => missing,
        // Nothing in the batch names a document that could be held already.
        (None, None) => events,
        (None, Some(query)) => {
            let held;
            (guard, held) = search_then_lock(index, guard, record.as_deref(), || {
                held_documents(&room, query)
            })
            .await?;
            unindexed_events(&room, &room_cache, &redaction_rules, &events, &held).await?
        }
    };
    if events.is_empty() {
        return Ok(());
    }
    if !session.search_indexing_allows_room(room_id.as_str()) {
        return Err(reject_disabled_page(
            session,
            guard,
            events,
            &room_cache,
            &room_id,
            &redaction_rules,
            HistoryOrigin::Crawler,
        )
        .await);
    }
    let written_count = events.len() as u64;
    guard
        .bulk_handle_timeline_event(events.into_iter(), &room_cache, &room_id, &redaction_rules)
        .await
        .map_err(|error| matrix_search_error_from_index(&error))?;
    session
        .search_membership()
        .record_effective_write(session.diagnostic_counters(), written_count);
    Ok(())
}

type BundleFingerprint = Vec<(u64, Option<u64>, Option<u64>, usize)>;

/// Session-scoped reverse lookup of bundled replacement ids to their roots.
///
/// A complete room scan is cached with the store's chunk topology fingerprint
/// and watches every message root and queried target, so a new or changed event
/// invalidates it. Discovered bundle-only replacements are saved as standalone
/// cached events during the scan, repairing legacy data durably.
#[derive(Default)]
pub(super) struct BundleCache {
    rooms: VecDeque<CachedBundleRoom>,
}

struct CachedBundleRoom {
    room_id: matrix_sdk::ruma::OwnedRoomId,
    fingerprint: BundleFingerprint,
    watch: StoredEventWatch,
    roots: HashMap<OwnedEventId, OwnedEventId>,
}

impl BundleCache {
    fn lookup(
        &mut self,
        room_id: &RoomId,
        fingerprint: &BundleFingerprint,
        unresolved: &HashSet<OwnedEventId>,
    ) -> Option<Vec<OwnedEventId>> {
        let index = self.rooms.iter().position(|room| room.room_id == room_id)?;
        let changed = !self.rooms[index].watch.take_changed().is_empty();
        if changed || self.rooms[index].fingerprint != *fingerprint {
            self.rooms.remove(index);
            return None;
        }
        for target in unresolved {
            self.rooms[index].watch.watch(target.clone());
        }
        Some(
            unresolved
                .iter()
                .filter_map(|target| self.rooms[index].roots.get(target).cloned())
                .collect(),
        )
    }

    fn insert(
        &mut self,
        room_id: matrix_sdk::ruma::OwnedRoomId,
        fingerprint: BundleFingerprint,
        watch: StoredEventWatch,
        roots: HashMap<OwnedEventId, OwnedEventId>,
    ) {
        const MAX_ROOMS: usize = 16;
        self.rooms.retain(|room| room.room_id != room_id);
        while self.rooms.len() >= MAX_ROOMS {
            self.rooms.pop_front();
        }
        self.rooms.push_back(CachedBundleRoom {
            room_id,
            fingerprint,
            watch,
            roots,
        });
    }
}

/// The cached messages whose document a redaction in `events` can leave stale.
///
/// A replacement indexed from its root's bundle may be keyed by the root, and
/// redacting it strips its relation, so neither the index nor the redacted copy
/// leads back to the root. The SDK's writer then removes by the replacement's
/// id and changes nothing. The root's own bundle still names it.
async fn roots_to_refresh(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    runtime: &SearchMembershipRuntime,
    redaction_rules: &RedactionRules,
    events: &[TimelineEvent],
    has_index: bool,
) -> Result<Vec<TimelineEvent>, MatrixSearchError> {
    let mut roots = HashSet::new();
    let mut unresolved = HashSet::new();
    for event in events {
        let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomRedaction(
            redaction,
        ))) = event.raw().deserialize()
        else {
            continue;
        };
        let Some(target) = redaction.redacts(redaction_rules) else {
            continue;
        };
        let Some(cached) = room_cache
            .find_event(target)
            .await
            .map_err(|_| MatrixSearchError::Internal)?
        else {
            unresolved.insert(target.to_owned());
            continue;
        };
        match cached_root(target, &cached) {
            Some(root) if root != target => {
                roots.insert(root);
            }
            Some(_) => {}
            // Only a message can have been an edit: a redacted reaction, the
            // common case, needs no search for its root.
            None if may_be_message(&cached) => {
                unresolved.insert(target.to_owned());
            }
            None => {}
        }
    }

    if !unresolved.is_empty() && has_index {
        // The store has no index over bundles. Scan once per consistent room
        // snapshot, reuse the reverse lookup afterwards, and save discovered
        // bundle-only replacements so legacy rooms repair durably.
        let client = room.client();
        let state = client
            .event_cache_store()
            .lock()
            .await
            .map_err(|_| MatrixSearchError::Internal)?;
        let store = match state {
            EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store) => {
                store
            }
        };
        let metadata = store
            .load_all_chunks_metadata(LinkedChunkId::Room(room.room_id()))
            .await
            .map_err(|_| MatrixSearchError::Internal)?;
        let mut fingerprint: BundleFingerprint = metadata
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
        fingerprint.sort_unstable();
        let cached = {
            let mut cache = runtime
                .bundle_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            cache.lookup(room.room_id(), &fingerprint, &unresolved)
        };
        let matched = match cached {
            Some(found) => found,
            None => {
                let messages = store
                    .get_room_events(room.room_id(), Some("m.room.message"), None)
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?;
                let stored_ids: HashSet<OwnedEventId> = messages
                    .iter()
                    .filter_map(|message| message.event_id().map(ToOwned::to_owned))
                    .collect();
                let mut redacted_targets = HashSet::new();
                for event in events {
                    if let Ok(AnySyncTimelineEvent::MessageLike(
                        AnySyncMessageLikeEvent::RoomRedaction(redaction),
                    )) = event.raw().deserialize()
                        && let Some(target) = redaction.redacts(redaction_rules)
                    {
                        redacted_targets.insert(target.to_owned());
                    }
                }
                for redaction in store
                    .get_room_events(room.room_id(), Some("m.room.redaction"), None)
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?
                {
                    if let Ok(AnySyncTimelineEvent::MessageLike(
                        AnySyncMessageLikeEvent::RoomRedaction(redaction),
                    )) = redaction.raw().deserialize()
                        && let Some(target) = redaction.redacts(redaction_rules)
                    {
                        redacted_targets.insert(target.to_owned());
                    }
                }
                let mut map = HashMap::new();
                let mut repaired = Vec::new();
                for message in &messages {
                    let Some(root) = message.event_id().map(ToOwned::to_owned) else {
                        continue;
                    };
                    let Some(bundle) = message.bundled_replacement() else {
                        continue;
                    };
                    let Some(edit_id) = bundle.event_id().map(ToOwned::to_owned) else {
                        continue;
                    };
                    map.insert(edit_id.clone(), root.clone());
                    if !stored_ids.contains(&edit_id)
                        && !redacted_targets.contains(&edit_id)
                        && !redacted_targets.contains(&root)
                    {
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
                        .save_event(room.room_id(), event)
                        .await
                        .map_err(|_| MatrixSearchError::Internal)?;
                }
                let watch = store.watch_events(room.room_id());
                for message in &messages {
                    if let Some(id) = message.event_id() {
                        watch.watch(id.to_owned());
                    }
                }
                for target in &unresolved {
                    watch.watch(target.clone());
                }
                let found: Vec<OwnedEventId> = unresolved
                    .iter()
                    .filter_map(|target| map.get(target).cloned())
                    .collect();
                let mut cache = runtime
                    .bundle_cache
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                cache.insert(room.room_id().to_owned(), fingerprint, watch, map);
                found
            }
        };
        roots.extend(matched);
    }

    for event in events {
        if let Some(id) = event.event_id() {
            roots.remove(id);
        }
    }
    let mut found = Vec::with_capacity(roots.len());
    for root in roots {
        // A redacted root has no document to restore.
        if let Some(event) = room_cache
            .find_event(&root)
            .await
            .map_err(|_| MatrixSearchError::Internal)?
            && cached_root(&root, &event).is_some()
        {
            found.push(event);
        }
    }
    Ok(found)
}

/// Whether a cached event is, or may once have been, a room message.
fn may_be_message(event: &TimelineEvent) -> bool {
    matches!(
        event.raw().deserialize(),
        Err(_)
            | Ok(AnySyncTimelineEvent::MessageLike(
                AnySyncMessageLikeEvent::RoomMessage(_) | AnySyncMessageLikeEvent::RoomEncrypted(_)
            ))
    )
}

/// Run `lookup`, then take the writer lock. The result is returned only if no
/// commit landed in between; `None` means there is no trustworthy lookup.
#[cfg(test)]
async fn lookup_then_lock<G, T, E, L, W>(
    record: Option<&Path>,
    lookup: impl FnOnce() -> L,
    lock: impl FnOnce() -> W,
) -> Result<(G, Option<T>), E>
where
    L: Future<Output = Result<T, E>>,
    W: Future<Output = G>,
{
    let Some((record, before)) =
        record.and_then(|record| Some((record, read_record(record).ok()?)))
    else {
        return Ok((lock().await, None));
    };
    let found = lookup().await?;
    let guard = lock().await;
    let current = read_record(record).ok().as_ref() == Some(&before);
    Ok((guard, current.then_some(found)))
}

/// Run `search`, which takes the index lock itself, and return with the lock
/// held. With a commit `record`, no commit was made in between.
///
/// The SDK exposes no search on its guard, so the lock changes hands around the
/// search. Three requests are queued while the lock is still held: one to read
/// the record, the search, and our own. The lock is granted in the order of the
/// requests, so writers queued earlier commit before the record is read and
/// cannot starve us. A writer on another thread can still enqueue between two
/// of our requests; its commit changes the record, and the search is repeated.
///
/// Without a record (an index kept in memory) such a writer goes unnoticed, and
/// the caller may then write a document that writer has just written.
async fn search_then_lock<'a, T, L>(
    index: &'a SearchIndex,
    mut held: SearchIndexGuard<'a>,
    record: Option<&Path>,
    search: impl Fn() -> L,
) -> Result<(SearchIndexGuard<'a>, T), MatrixSearchError>
where
    L: Future<Output = Result<T, MatrixSearchError>>,
{
    // Unreadable is not "unchanged": fail, and let the crawler retry the batch.
    let read = || {
        record
            .map(read_record)
            .transpose()
            .map_err(|_| MatrixSearchError::Internal)
    };
    loop {
        // Unconstrained: an exhausted task budget would return before queueing.
        let mut first = pin!(tokio::task::unconstrained(index.lock()));
        let mut search = pin!(tokio::task::unconstrained(search()));
        let mut last = pin!(tokio::task::unconstrained(index.lock()));
        poll_fn(|cx| {
            // None can finish while `held` is alive.
            assert!(first.as_mut().poll(cx).is_pending());
            assert!(search.as_mut().poll(cx).is_pending());
            assert!(last.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        drop(held);
        let before = {
            let _guard = first.await;
            read()?
        };
        let found = search.await?;
        held = last.await;
        if read()? == before {
            return Ok((held, found));
        }
    }
}

/// The room's commit record, `None` while the room has no index.
fn read_record(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The message, sticker or poll whose documents `event` can change: every
/// version of a message is stored under the message it replaces. It follows
/// from the event alone, so a search for it cannot be outdated by the cache.
fn document_root(rules: &RedactionRules, event: &AnySyncTimelineEvent) -> Option<OwnedEventId> {
    let AnySyncTimelineEvent::MessageLike(event) = event else {
        return None;
    };
    let root = match event {
        AnySyncMessageLikeEvent::RoomRedaction(redaction) => redaction.redacts(rules)?.to_owned(),
        AnySyncMessageLikeEvent::RoomMessage(message) => {
            message_root(message).unwrap_or_else(|| message.event_id().to_owned())
        }
        AnySyncMessageLikeEvent::Sticker(_)
        | AnySyncMessageLikeEvent::PollStart(_)
        | AnySyncMessageLikeEvent::UnstablePollStart(_) => event.event_id().to_owned(),
        _ => return None,
    };
    // The id is quoted into a query.
    (!root.as_str().contains(['"', '\\'])).then_some(root)
}

/// Unique document roots the batch can inspect or change.
fn document_roots(rules: &RedactionRules, events: &[TimelineEvent]) -> HashSet<OwnedEventId> {
    events
        .iter()
        .filter_map(|event| document_root(rules, &event.raw().deserialize().ok()?))
        .collect()
}

/// One query for every document the batch can change: each query opens (and
/// decrypts) the whole index when executed via `room.search`.
fn document_query_for_roots(roots: &HashSet<OwnedEventId>) -> Option<String> {
    let terms: Vec<String> = roots
        .iter()
        .map(|root| format!("event_id:\"{root}\" OR original_event_id:\"{root}\""))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

#[cfg(test)]
fn document_query(rules: &RedactionRules, events: &[TimelineEvent]) -> Option<String> {
    document_query_for_roots(&document_roots(rules, events))
}

/// The ids of the documents the committed index holds for `query`.
async fn held_documents(
    room: &matrix_sdk::Room,
    query: &str,
) -> Result<HashSet<OwnedEventId>, MatrixSearchError> {
    Ok(room
        .search(query, 10_000, None)
        .await
        .map_err(|error| matrix_search_error_from_index(&error))?
        .events
        .into_iter()
        .map(|(_, event_id)| event_id)
        .collect())
}

/// [`held_documents`] with lock-free aggregate counter recording for reader
/// builds and fallback lookups (#2770).
///
/// Must not acquire `SearchIndex::diagnostics()` here because `search_then_lock`
/// relies on `held_documents` taking the index mutex exactly once.
async fn held_documents_fallback(
    session: &MatrixClientSession,
    room: &matrix_sdk::Room,
    query: &str,
) -> Result<HashSet<OwnedEventId>, MatrixSearchError> {
    let result = held_documents(room, query).await;
    session
        .search_membership()
        .record_fallback_lookup(session.diagnostic_counters(), 0, 0);
    result
}

/// What the committed index must say before an event is written.
enum IndexCheck {
    Write {
        ids: Vec<OwnedEventId>,
    },
    /// A message: skip it when its current version already has a document.
    UnlessHolds {
        current: OwnedEventId,
        ids: Vec<OwnedEventId>,
    },
    /// A redaction: skip it when the index holds nothing of its target.
    Redaction(OwnedEventId),
}

/// The cache's edit/redaction evidence for one message root.
#[derive(Clone)]
enum RootEvidence {
    /// The root is missing or redacted in the cache.
    Missing,
    /// The root's bundle-only replacement is itself redacted.
    RedactedBundle,
    /// The visible version of the root (the root itself or its latest edit).
    Current(OwnedEventId),
}

/// Whether a cached event carries a redaction envelope.
fn timeline_event_is_redacted(event: &TimelineEvent) -> bool {
    #[derive(serde::Deserialize)]
    struct Unsigned {
        redacted_because: Option<serde_json::Value>,
    }

    match event.raw().get_field::<Unsigned>("unsigned") {
        Ok(Some(unsigned)) => unsigned.redacted_because.is_some(),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Whether a room message carries searchable text or an attachment filename.
fn message_has_visible_content(event: &TimelineEvent) -> bool {
    let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(message))) =
        event.raw().deserialize()
    else {
        return false;
    };
    let Some(original) = message.as_original() else {
        return false;
    };
    let msgtype = match &original.content.relates_to {
        Some(Relation::Replacement(replacement)) => &replacement.new_content.msgtype,
        _ => &original.content.msgtype,
    };
    matches!(
        msgtype,
        MessageType::Text(_)
            | MessageType::Emote(_)
            | MessageType::Notice(_)
            | MessageType::ServerNotice(_)
            | MessageType::Location(_)
            | MessageType::Image(_)
            | MessageType::Video(_)
            | MessageType::Audio(_)
            | MessageType::File(_)
    )
}

/// Resolve a message root's visible version and edit/redaction evidence once
/// per batch snapshot, reading the root event at most once.
async fn resolve_root_evidence(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    root: &OwnedEventId,
) -> Result<RootEvidence, MatrixSearchError> {
    let Some(root_event) = room_cache
        .find_event(root)
        .await
        .map_err(|_| MatrixSearchError::Internal)?
    else {
        return Ok(RootEvidence::Missing);
    };
    if timeline_event_is_redacted(&root_event) {
        return Ok(RootEvidence::Missing);
    }
    let Ok(AnySyncTimelineEvent::MessageLike(parsed)) = root_event.raw().deserialize() else {
        return Ok(RootEvidence::Missing);
    };
    if let AnySyncMessageLikeEvent::Sticker(sticker) = parsed {
        return Ok(if sticker.as_original().is_some() {
            RootEvidence::Current(root.clone())
        } else {
            RootEvidence::Missing
        });
    }
    let AnySyncMessageLikeEvent::RoomMessage(message) = parsed else {
        return Ok(RootEvidence::Missing);
    };
    if message.as_original().is_none() {
        return Ok(RootEvidence::Missing);
    }

    let related = room_cache
        .find_event_relations(root, Some(vec![RelationType::Replacement]))
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let stored_ids: HashSet<OwnedEventId> = related
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    let mut candidates = related;
    let mut bundle_for_current = None;
    let mut bundle_redacted = false;
    if let Some(bundle) = root_event.bundled_replacement() {
        let bundle = *bundle;
        if let Some(id) = bundle.event_id().map(ToOwned::to_owned) {
            let redacted = room_cache
                .redacted_event_ids(std::slice::from_ref(&id))
                .await
                .map_err(|_| MatrixSearchError::Internal)?;
            if redacted.contains(&id) {
                bundle_redacted = true;
            } else if !bundle.kind.is_utd() {
                if !stored_ids.contains(&id) {
                    bundle_for_current = Some(bundle.clone());
                }
                candidates.push(bundle);
            }
        }
    }

    let mut latest: Option<(MilliSecondsSinceUnixEpoch, OwnedEventId, TimelineEvent)> = None;
    for edit in candidates {
        if edit.kind.is_utd() {
            continue;
        }
        if matrix_sdk_base::check_validity_of_replacement_events(
            root_event.raw(),
            root_event.encryption_info().map(AsRef::as_ref),
            edit.raw(),
            edit.encryption_info().map(AsRef::as_ref),
        )
        .is_err()
        {
            continue;
        }
        let Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
            latest_event,
        ))) = edit.raw().deserialize()
        else {
            continue;
        };
        let Some(original) = latest_event.as_original() else {
            continue;
        };
        let key = (original.origin_server_ts, original.event_id.clone());
        if latest
            .as_ref()
            .is_none_or(|(ts, id, _)| key > (*ts, id.clone()))
        {
            latest = Some((key.0, key.1, edit));
        }
    }

    let current = match latest {
        Some((_, id, event)) => {
            if !message_has_visible_content(&event) {
                return Ok(RootEvidence::Missing);
            }
            id
        }
        None => {
            if !message_has_visible_content(&root_event) {
                return Ok(RootEvidence::Missing);
            }
            root.clone()
        }
    };

    if current != *root {
        if !stored_ids.contains(&current)
            && let Some(bundle) = bundle_for_current
            && bundle.event_id() == Some(current.as_ref())
        {
            let client = room.client();
            let state = client
                .event_cache_store()
                .lock()
                .await
                .map_err(|_| MatrixSearchError::Internal)?;
            let store = match state {
                EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store) => {
                    store
                }
            };
            store
                .save_event(room.room_id(), bundle)
                .await
                .map_err(|_| MatrixSearchError::Internal)?;
        }
        Ok(RootEvidence::Current(current))
    } else if bundle_redacted {
        // A root-keyed document may still hold the redacted content.
        Ok(RootEvidence::RedactedBundle)
    } else {
        Ok(RootEvidence::Current(current))
    }
}

fn message_check(event_id: OwnedEventId, root: OwnedEventId, evidence: RootEvidence) -> IndexCheck {
    let ids = vec![event_id, root];
    match evidence {
        RootEvidence::Missing | RootEvidence::RedactedBundle => IndexCheck::Write { ids },
        RootEvidence::Current(current) => IndexCheck::UnlessHolds { current, ids },
    }
}

/// The events of `events` whose effect the committed index, holding `held` for
/// them, does not show yet.
async fn unindexed_events(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    redaction_rules: &RedactionRules,
    events: &[TimelineEvent],
    held: &HashSet<OwnedEventId>,
) -> Result<Vec<TimelineEvent>, MatrixSearchError> {
    let mut checks = Vec::with_capacity(events.len());
    let mut resolved_roots = HashMap::new();
    for event in events {
        checks.push(
            index_check(
                room,
                room_cache,
                redaction_rules,
                event,
                &mut resolved_roots,
            )
            .await?,
        );
    }

    // The messages whose documents a redaction would touch: every hit and the
    // message it replaces, and whatever this batch is about to write.
    let mut touched = HashSet::new();
    let mut unexplained = false;
    if checks
        .iter()
        .any(|check| matches!(check, IndexCheck::Redaction(_)))
    {
        for hit in held {
            match replaced_message(room_cache, hit).await? {
                Some(root) => {
                    touched.insert(root);
                }
                // The hit may be an edit of any target: keep every redaction.
                None => unexplained = true,
            }
            touched.insert(hit.clone());
        }
    }
    for check in &checks {
        match check {
            IndexCheck::UnlessHolds { current, ids } if !held.contains(current) => {
                touched.extend(ids.iter().cloned());
            }
            IndexCheck::Write { ids } => touched.extend(ids.iter().cloned()),
            _ => {}
        }
    }

    Ok(events
        .iter()
        .zip(&checks)
        .filter(|(_, check)| match check {
            IndexCheck::Write { .. } => true,
            IndexCheck::UnlessHolds { current, .. } => !held.contains(current),
            IndexCheck::Redaction(target) => unexplained || touched.contains(target),
        })
        .map(|(event, _)| event.clone())
        .collect())
}

/// The message `event_id` belongs to: the one it replaces, or itself. `None`
/// when the cache can no longer tell (a missing, redacted or encrypted event).
async fn replaced_message(
    room_cache: &RoomEventCache,
    event_id: &EventId,
) -> Result<Option<OwnedEventId>, MatrixSearchError> {
    let redacted = room_cache
        .redacted_event_ids(&[event_id.to_owned()])
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    if redacted.contains(event_id) {
        return Ok(None);
    }
    let Some(event) = room_cache
        .find_event(event_id)
        .await
        .map_err(|_| MatrixSearchError::Internal)?
    else {
        return Ok(None);
    };
    Ok(cached_root(event_id, &event))
}

/// The message a cached event belongs to, as far as its cached form says.
///
/// Redaction strips the relation and ciphertext is not a message yet, so
/// neither proves the event is a message of its own. The form is judged here,
/// on the copy just read: a redaction can land after `redacted_event_ids`.
fn cached_root(event_id: &EventId, event: &TimelineEvent) -> Option<OwnedEventId> {
    match event.raw().deserialize() {
        Ok(AnySyncTimelineEvent::MessageLike(message))
            if message.is_redacted()
                || matches!(message, AnySyncMessageLikeEvent::RoomEncrypted(_)) =>
        {
            None
        }
        Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(message))) => {
            Some(message_root(&message).unwrap_or_else(|| event_id.to_owned()))
        }
        Ok(_) => Some(event_id.to_owned()),
        Err(_) => None,
    }
}

/// The message an edit replaces.
fn message_root(message: &SyncRoomMessageEvent) -> Option<OwnedEventId> {
    match &message.as_original()?.content.relates_to {
        Some(Relation::Replacement(replacement)) => Some(replacement.event_id.clone()),
        _ => None,
    }
}

async fn index_check(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    redaction_rules: &RedactionRules,
    event: &TimelineEvent,
    resolved_roots: &mut HashMap<OwnedEventId, RootEvidence>,
) -> Result<IndexCheck, MatrixSearchError> {
    let write = || IndexCheck::Write {
        ids: event
            .event_id()
            .map(ToOwned::to_owned)
            .into_iter()
            .collect(),
    };
    // The same parse, including the room version's redaction target, as the
    // SDK's writer.
    let Ok(parsed) = event.raw().deserialize() else {
        return Ok(write());
    };
    let Some(root) = document_root(redaction_rules, &parsed) else {
        return Ok(write());
    };
    let AnySyncTimelineEvent::MessageLike(parsed) = parsed else {
        return Ok(write());
    };
    let event_id = parsed.event_id().to_owned();
    Ok(match parsed {
        AnySyncMessageLikeEvent::RoomRedaction(_) => IndexCheck::Redaction(root),
        AnySyncMessageLikeEvent::Sticker(_)
        | AnySyncMessageLikeEvent::PollStart(_)
        | AnySyncMessageLikeEvent::UnstablePollStart(_) => IndexCheck::UnlessHolds {
            current: event_id.clone(),
            ids: vec![event_id],
        },
        AnySyncMessageLikeEvent::RoomMessage(_) => {
            let evidence = if let Some(evidence) = resolved_roots.get(&root) {
                evidence.clone()
            } else {
                let evidence = resolve_root_evidence(room, room_cache, &root).await?;
                resolved_roots.insert(root.clone(), evidence.clone());
                evidence
            };
            message_check(event_id, root, evidence)
        }
        _ => write(),
    })
}

#[cfg(test)]
mod race_tests;

#[cfg(test)]
mod membership_tests;

#[cfg(test)]
mod membership_bench;

#[cfg(test)]
mod budget_tests;

#[cfg(test)]
mod tests {
    use matrix_sdk::{deserialized_responses::TimelineEvent, ruma::event_id, ruma::serde::Raw};
    use serde_json::{Value, json};

    use super::{IndexCheck, cached_root, commit_index_failure_metric, lookup_then_lock};
    use koushi_diagnostics::HistoryMetric;
    use matrix_sdk_search::error::IndexError;

    /// Whether a lookup is trusted, with or without a commit landing after it.
    async fn trusted(overtaken: bool) -> bool {
        let directory = tempfile::tempdir().unwrap();
        let record = directory.path().join("meta.json");
        let ((), found) = lookup_then_lock(
            Some(&record),
            || {
                if overtaken {
                    std::fs::write(&record, "another commit").unwrap();
                }
                std::future::ready(Ok::<_, ()>(()))
            },
            || std::future::ready(()),
        )
        .await
        .unwrap();
        found.is_some()
    }

    /// #2688: a lookup overtaken by another commit is not trusted, nor is
    /// there one without a commit record; the caller then judges the batch
    /// under the lock.
    #[tokio::test]
    async fn an_overtaken_lookup_is_not_trusted() {
        assert!(trusted(false).await);
        assert!(!trusted(true).await);
        let ((), found) = lookup_then_lock(
            None,
            || std::future::ready(Ok::<_, ()>(())),
            || std::future::ready(()),
        )
        .await
        .unwrap();
        assert_eq!(found, None);
    }

    fn cached(kind: &str, content: Value, unsigned: Value) -> TimelineEvent {
        let json = json!({
            "type": kind,
            "event_id": "$hit:example.invalid",
            "sender": "@writer:example.invalid",
            "origin_server_ts": 1000,
            "content": content,
            "unsigned": unsigned,
        });
        TimelineEvent::from_plaintext(Raw::from_json_string(json.to_string()).unwrap())
    }

    /// #2688: redaction strips the relation, so a redacted hit may have edited
    /// any message and must not be mistaken for a message of its own.
    #[test]
    fn a_redacted_hit_does_not_say_which_message_it_belongs_to() {
        let hit = event_id!("$hit:example.invalid");
        let redacted = json!({ "redacted_because": {
            "type": "m.room.redaction",
            "event_id": "$redaction:example.invalid",
            "sender": "@writer:example.invalid",
            "origin_server_ts": 2000,
            "redacts": "$hit:example.invalid",
            "content": {},
        }});
        for kind in ["m.room.message", "m.room.encrypted"] {
            let event = cached(kind, json!({}), redacted.clone());
            assert_eq!(cached_root(hit, &event), None, "redacted {kind}");
        }

        let original = json!({ "msgtype": "m.text", "body": "synthetic" });
        let event = cached("m.room.message", original, json!({}));
        assert_eq!(cached_root(hit, &event).as_deref(), Some(hit));

        let edit = json!({
            "msgtype": "m.text",
            "body": "* synthetic",
            "m.new_content": { "msgtype": "m.text", "body": "synthetic" },
            "m.relates_to": { "rel_type": "m.replace", "event_id": "$root:example.invalid" },
        });
        let event = cached("m.room.message", edit, json!({}));
        assert_eq!(
            cached_root(hit, &event).as_deref(),
            Some(event_id!("$root:example.invalid"))
        );
    }

    #[test]
    fn commit_index_failures_map_to_closed_categories() {
        assert_eq!(
            commit_index_failure_metric(&IndexError::IO(std::io::Error::other("synthetic"))),
            HistoryMetric::CrawlerFailureCommitIoOpenDir
        );
        assert_eq!(
            commit_index_failure_metric(&IndexError::EmptyMessage),
            HistoryMetric::CrawlerFailureCommitQueryEmpty
        );
        assert_eq!(
            commit_index_failure_metric(&IndexError::MessageTypeNotSupported),
            HistoryMetric::CrawlerFailureCommitUnsupportedRedactedPrep
        );
        assert_eq!(
            commit_index_failure_metric(&IndexError::EventPreparationFailed),
            HistoryMetric::CrawlerFailureCommitUnsupportedRedactedPrep
        );
    }

    /// #2724 part 4: per-batch root resolution keeps edit and redaction
    /// evidence; a missing or redacted bundle root writes, and a resolved
    /// current version other than the root is compared with the index.
    #[test]
    fn message_check_uses_resolved_root_evidence() {
        use super::{RootEvidence, message_check};
        use matrix_sdk::ruma::OwnedEventId;

        let hit: OwnedEventId = event_id!("$hit:example.invalid").to_owned();
        let root: OwnedEventId = event_id!("$root:example.invalid").to_owned();
        let edit: OwnedEventId = event_id!("$edit:example.invalid").to_owned();
        let expected = vec![hit.clone(), root.clone()];

        assert!(matches!(
            message_check(hit.clone(), root.clone(), RootEvidence::Missing),
            IndexCheck::Write { ids } if ids == expected
        ));
        assert!(matches!(
            message_check(hit.clone(), root.clone(), RootEvidence::RedactedBundle),
            IndexCheck::Write { ids } if ids == expected
        ));
        assert!(matches!(
            message_check(hit.clone(), root.clone(), RootEvidence::Current(edit.clone())),
            IndexCheck::UnlessHolds { current, ids } if current == edit && ids == expected
        ));
    }
}
