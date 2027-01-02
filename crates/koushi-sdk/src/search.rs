use crate::MatrixClientSession;
use futures_util::{StreamExt as _, pin_mut};
use koushi_diagnostics::{
    HistoryMetric, HistoryOrigin, HistoryWorkSample, record_history_metric, record_history_work,
};
use matrix_sdk_search::error::IndexError;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt,
    path::{Path, PathBuf},
};
use thiserror::Error;
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct MatrixSearchIndexStoreConfig {
    path: PathBuf,
    key: MatrixSearchIndexKey,
}

impl MatrixSearchIndexStoreConfig {
    pub fn new(path: impl Into<PathBuf>, key: MatrixSearchIndexKey) -> Self {
        Self {
            path: path.into(),
            key,
        }
    }

    pub fn path(&self) -> &Path {
        self.path.as_path()
    }

    pub(crate) fn key(&self) -> &MatrixSearchIndexKey {
        &self.key
    }

    pub(super) fn as_sdk_store_kind(&self) -> matrix_sdk::search_index::SearchIndexStoreKind {
        matrix_sdk::search_index::SearchIndexStoreKind::encrypted_directory_ngram(
            self.path.clone(),
            self.key.expose_key().to_owned(),
            2,
            4,
        )
        .expect("desktop ngram search bounds should be valid")
    }
}

impl fmt::Debug for MatrixSearchIndexStoreConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MatrixSearchIndexStoreConfig")
            .field("path", &self.path)
            .field("key", &self.key)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct MatrixSearchIndexKey {
    key: Zeroizing<String>,
}

impl MatrixSearchIndexKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: Zeroizing::new(key.into()),
        }
    }

    pub(crate) fn expose_key(&self) -> &str {
        self.key.as_str()
    }
}

impl fmt::Debug for MatrixSearchIndexKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MatrixSearchIndexKey(..)")
    }
}

/// Delay for a room's automatic catch-up, matching the live index worker.
pub fn live_search_batch_delay(
    session: &MatrixClientSession,
    room_id: &str,
) -> Option<std::time::Duration> {
    let policy = session.client().event_cache()?.live_search_batching()?;
    let room = session
        .client()
        .get_room(matrix_sdk::ruma::RoomId::parse(room_id).ok()?.as_ref())?;
    Some(if room.is_low_priority() {
        policy.low_priority
    } else {
        policy.normal
    })
}

/// Wall-clock epoch milliseconds at which each room's deferred live-search
/// queue becomes due, keyed by room id.
///
/// Empty when durable live batching is disabled or no room has waiting live
/// roots. The worker may acknowledge a due page later, so callers re-check.
pub async fn live_search_pending_deadlines(
    session: &MatrixClientSession,
) -> Result<HashMap<String, u64>, MatrixSearchError> {
    let client = session.client();
    let Some(policy) = client
        .event_cache()
        .and_then(|cache| cache.live_search_batching())
    else {
        return Ok(HashMap::new());
    };
    let state = client
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let (matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Clean(store)
    | matrix_sdk_base::event_cache::store::EventCacheStoreLockState::Dirty(store)) = state;
    let rooms = store
        .deferred_search_rooms()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let mut deadlines = HashMap::with_capacity(rooms.len());
    for pending in rooms {
        // A missing room must fail open to the shorter normal delay rather
        // than omit the room, or the caller would think no roots are pending.
        let delay = if client
            .get_room(&pending.room_id)
            .is_some_and(|room| room.is_low_priority())
        {
            policy.low_priority
        } else {
            policy.normal
        };
        let delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        deadlines.insert(
            pending.room_id.to_string(),
            pending.first_pending_ms.saturating_add(delay_ms),
        );
    }
    Ok(deadlines)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixSearchCandidate {
    pub room_id: String,
    pub event_id: String,
    pub score_millis: u32,
}

/// Opaque paging cursor over the persistent literal index, newest first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixSearchCursor(matrix_sdk_search::index::SearchCursor);

impl MatrixSearchCursor {
    /// Milliseconds since the Unix epoch of the boundary event.
    pub fn timestamp_millis(&self) -> i64 {
        self.0.timestamp_millis
    }

    /// Event id of the boundary event.
    pub fn event_id(&self) -> &str {
        self.0.event_id.as_str()
    }
}

/// One page of literal search candidates from the persistent index.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MatrixLiteralCandidate {
    pub room_id: String,
    /// The event id the index holds for this match. It may be an edit event id;
    /// resolution reports the original message identity.
    pub event_id: String,
    /// Milliseconds since the Unix epoch of the indexed entry, as the index
    /// ordered it. Together with `event_id` this is the key the candidate scan
    /// is ordered by, which is not necessarily the resolved content's timestamp.
    pub timestamp_millis: i64,
}

/// Current visible content resolved from the local event cache, edits and
/// redactions applied.
#[derive(Clone, Eq, PartialEq)]
pub struct MatrixResolvedMessage {
    pub event_id: String,
    pub current_event_id: String,
    pub sender: String,
    pub timestamp_ms: Option<u64>,
    /// Visible text: the body of a text message, or a media caption.
    pub body: Option<String>,
    /// HTML for the current body, including any spoiler spans.
    pub formatted_body: Option<String>,
    /// Filename of a media message; never logged.
    pub attachment_filename: Option<String>,
}

impl fmt::Debug for MatrixResolvedMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MatrixResolvedMessage")
            .field("event_id", &"EventId(..)")
            .field("current_event_id", &"EventId(..)")
            .field("sender", &"UserId(..)")
            .field("timestamp_ms", &self.timestamp_ms)
            .field("body", &self.body.as_ref().map(|_| "MessageBody(..)"))
            .field(
                "formatted_body",
                &self.formatted_body.as_ref().map(|_| "FormattedBody(..)"),
            )
            .field(
                "attachment_filename",
                &self
                    .attachment_filename
                    .as_ref()
                    .map(|_| "AttachmentFilename(..)"),
            )
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MatrixSearchScope {
    AllRooms,
    CurrentRoom { room_id: String },
    RoomSet { room_ids: Vec<String> },
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum MatrixSearchError {
    #[error("Matrix search index unavailable")]
    IndexUnavailable,
    #[error("Matrix search query failed")]
    Query,
    #[error("Matrix search internal failure")]
    Internal,
    /// The local indexing policy refused the room (#2780). Nothing new was
    /// committed, so a caller must not treat the events as indexed.
    #[error("Matrix search indexing is disabled for this room")]
    IndexingDisabled,
}

pub fn search_message_candidates_blocking(
    session: &MatrixClientSession,
    query: &str,
    limit: usize,
) -> Result<Vec<MatrixSearchCandidate>, MatrixSearchError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|_| MatrixSearchError::Internal)?;

    runtime.block_on(search_message_candidates(session, query, limit))
}

pub async fn search_message_candidates(
    session: &MatrixClientSession,
    query: &str,
    limit: usize,
) -> Result<Vec<MatrixSearchCandidate>, MatrixSearchError> {
    search_message_candidates_scoped(session, query, MatrixSearchScope::AllRooms, limit).await
}

pub async fn search_message_candidates_scoped(
    session: &MatrixClientSession,
    query: &str,
    scope: MatrixSearchScope,
    limit: usize,
) -> Result<Vec<MatrixSearchCandidate>, MatrixSearchError> {
    if query.trim().is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    match scope {
        MatrixSearchScope::CurrentRoom { room_id } => {
            let room_id =
                matrix_sdk::ruma::RoomId::parse(&room_id).map_err(|_| MatrixSearchError::Query)?;
            let Some(room) = session.client().get_room(&room_id) else {
                return Ok(Vec::new());
            };
            let iterator = room.search_messages(query.to_owned());
            pin_mut!(iterator);
            let Some(candidates) = iterator
                .next()
                .await
                .transpose()
                .map_err(|error| matrix_search_error_from_index(&error))?
            else {
                return Ok(Vec::new());
            };

            return Ok(candidates
                .events
                .into_iter()
                .take(limit)
                .enumerate()
                .map(|(index, (_score, event_id))| MatrixSearchCandidate {
                    room_id: room_id.to_string(),
                    event_id: event_id.to_string(),
                    score_millis: 1_000_u32.saturating_sub(index as u32),
                })
                .collect());
        }
        MatrixSearchScope::AllRooms | MatrixSearchScope::RoomSet { .. } => {}
    }

    let builder = session.client().search_messages(query.to_owned());
    let iterator = builder.build();
    pin_mut!(iterator);
    let Some(candidates) = iterator
        .next()
        .await
        .transpose()
        .map_err(|error| matrix_search_error_from_index(&error))?
    else {
        return Ok(Vec::new());
    };

    let mut candidates = candidates
        .into_iter()
        .take(limit)
        .enumerate()
        .map(
            |(index, (room_id, _score, event_id))| MatrixSearchCandidate {
                room_id: room_id.to_string(),
                event_id: event_id.to_string(),
                score_millis: 1_000_u32.saturating_sub(index as u32),
            },
        )
        .collect::<Vec<_>>();
    if let MatrixSearchScope::RoomSet { room_ids } = scope {
        candidates.retain(|candidate| room_ids.iter().any(|room_id| room_id == &candidate.room_id));
    }
    Ok(candidates)
}

fn matrix_search_error_from_index(error: &IndexError) -> MatrixSearchError {
    match error {
        IndexError::OpenDirectoryError(_) | IndexError::IO(_) => {
            MatrixSearchError::IndexUnavailable
        }
        IndexError::QueryParserError(_) => MatrixSearchError::Query,
        // A literal query that tokenizes to nothing: callers must fall back.
        IndexError::EmptyMessage => MatrixSearchError::Query,
        IndexError::TantivyError(_)
        | IndexError::IndexSchemaError(_)
        | IndexError::IndexWriteError(_)
        | IndexError::MessageTypeNotSupported
        | IndexError::CannotIndexRedactedMessage
        | IndexError::EventPreparationFailed => MatrixSearchError::Internal,
    }
}

/// Fetch one bounded, newest-first page of cursors for a single room.
async fn fetch_literal_page(
    session: &MatrixClientSession,
    query: &str,
    room_id: &str,
    limit: usize,
    cursor: Option<MatrixSearchCursor>,
) -> Result<Vec<MatrixSearchCursor>, MatrixSearchError> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let Some(room) = session.client().get_room(&room_id) else {
        return Ok(Vec::new());
    };

    let page = room
        .search_literal_page(query, limit, cursor.map(|cursor| cursor.0))
        .await
        .map_err(|error| matrix_search_error_from_index(&error))?;

    Ok(page.into_iter().map(MatrixSearchCursor).collect())
}

/// One room's buffered position while merging literal index pages.
struct MatrixLiteralRoomStream {
    room_id: String,
    /// Exclusive upper bound for this room's next page.
    cursor: Option<MatrixSearchCursor>,
    /// Candidates already fetched for this room, newest first.
    buffered: VecDeque<MatrixLiteralCandidate>,
    /// Set once the room returned a page shorter than the page size.
    exhausted: bool,
}

/// Pages literal index matches across a search scope, newest first, without
/// offsets.
///
/// The ngram index is per room, so a scoped search keeps one bounded page per
/// room and refills a room only when its buffer drains. Buffered memory stays
/// bounded by `page_size * rooms`, independent of history depth, and skipping
/// no offset keeps Tantivy from collecting hits it discards.
pub struct MatrixLiteralSearchPager {
    query: String,
    page_size: usize,
    rooms: Vec<MatrixLiteralRoomStream>,
}

impl MatrixLiteralSearchPager {
    /// Build a pager over `scope`, newest match first.
    pub fn new(
        session: &MatrixClientSession,
        query: &str,
        scope: &MatrixSearchScope,
        page_size: usize,
    ) -> Self {
        Self {
            query: query.to_owned(),
            page_size: page_size.max(1),
            rooms: scope_room_ids(session, scope)
                .into_iter()
                .map(|room_id| MatrixLiteralRoomStream {
                    room_id,
                    cursor: None,
                    buffered: VecDeque::new(),
                    exhausted: false,
                })
                .collect(),
        }
    }

    /// Fetch the next globally newest `limit` candidates, refilling rooms as
    /// their buffers drain.
    ///
    /// Returns fewer than `limit` candidates only when every room in scope is
    /// exhausted.
    pub async fn next_page(
        &mut self,
        session: &MatrixClientSession,
        limit: usize,
    ) -> Result<Vec<MatrixLiteralCandidate>, MatrixSearchError> {
        let Self {
            query,
            page_size,
            rooms,
        } = self;
        let page_size = *page_size;
        let mut page = Vec::with_capacity(limit);

        while page.len() < limit {
            for room in rooms.iter_mut() {
                if !room.buffered.is_empty() || room.exhausted {
                    continue;
                }
                let fetched = fetch_literal_page(
                    session,
                    query.as_str(),
                    &room.room_id,
                    page_size,
                    room.cursor.clone(),
                )
                .await?;
                if fetched.len() < page_size {
                    room.exhausted = true;
                }
                room.cursor = fetched.last().cloned();
                room.buffered = fetched
                    .into_iter()
                    .map(|cursor| MatrixLiteralCandidate {
                        room_id: room.room_id.clone(),
                        event_id: cursor.event_id().to_owned(),
                        timestamp_millis: cursor.timestamp_millis(),
                    })
                    .collect();
            }

            let Some(index) = newest_buffered_room(rooms) else {
                break;
            };
            let hit = rooms[index]
                .buffered
                .pop_front()
                .expect("the chosen room has a buffered candidate");
            page.push(hit);
        }

        Ok(page)
    }
}

/// Rooms in `scope`, in a stable order.
fn scope_room_ids(session: &MatrixClientSession, scope: &MatrixSearchScope) -> Vec<String> {
    match scope {
        MatrixSearchScope::CurrentRoom { room_id } => vec![room_id.clone()],
        MatrixSearchScope::RoomSet { room_ids } => room_ids.clone(),
        MatrixSearchScope::AllRooms => session
            .client()
            .rooms()
            .into_iter()
            .map(|room| room.room_id().to_string())
            .collect(),
    }
}

/// Index of the room holding the globally newest buffered candidate.
///
/// The index pages by descending `(timestamp, event_id)`, so the same order
/// picks the next match across rooms.
fn newest_buffered_room(rooms: &[MatrixLiteralRoomStream]) -> Option<usize> {
    rooms
        .iter()
        .enumerate()
        .filter_map(|(index, room)| room.buffered.front().map(|hit| (index, hit)))
        .max_by(|(_, left), (_, right)| {
            left.timestamp_millis
                .cmp(&right.timestamp_millis)
                .then_with(|| left.event_id.cmp(&right.event_id))
        })
        .map(|(index, _)| index)
}

/// Inspect explicit cached redactions, including those whose targets are absent.
/// Missing events are not redaction evidence. The batch uses one SDK cache guard
/// and makes no network request.
///
/// # Errors
/// Returns `Query` for invalid identifiers or an unknown room, and `Internal`
/// when the SDK cannot read or decode its encrypted event cache.
pub async fn cached_redacted_event_ids(
    session: &MatrixClientSession,
    room_id: &str,
    event_ids: &[String],
) -> Result<HashSet<String>, MatrixSearchError> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let event_ids = event_ids
        .iter()
        .map(matrix_sdk::ruma::EventId::parse)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| MatrixSearchError::Query)?;
    let room = session
        .client()
        .get_room(&room_id)
        .ok_or(MatrixSearchError::Query)?;
    let (cache, _handles) = room
        .client()
        .event_cache()
        .ok_or(MatrixSearchError::Internal)?
        .room(room.room_id())
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let redacted = cache
        .redacted_event_ids(&event_ids)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    Ok(redacted.into_iter().map(|id| id.to_string()).collect())
}

/// Return positively invalid replacements for one target using the SDK rules.
/// Both events are read from the same room cache. Missing/UTD events are unknown,
/// not invalid; read failures propagate. This makes no network request.
///
/// # Errors
/// Returns `Query` for invalid identifiers/unknown rooms and `Internal` for
/// cache-read failures.
pub async fn cached_invalid_replacement_ids(
    session: &MatrixClientSession,
    room_id: &str,
    target: &str,
    event_ids: &[String],
) -> Result<HashSet<String>, MatrixSearchError> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let target = matrix_sdk::ruma::EventId::parse(target).map_err(|_| MatrixSearchError::Query)?;
    let event_ids = event_ids
        .iter()
        .map(matrix_sdk::ruma::EventId::parse)
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|_| MatrixSearchError::Query)?;
    let room = session
        .client()
        .get_room(&room_id)
        .ok_or(MatrixSearchError::Query)?;
    let (cache, _handles) = room
        .client()
        .event_cache()
        .ok_or(MatrixSearchError::Internal)?
        .room(room.room_id())
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let Some(root) = cache
        .find_event(&target)
        .await
        .map_err(|_| MatrixSearchError::Internal)?
    else {
        return Ok(HashSet::new());
    };
    if root.kind.is_utd() {
        return Ok(HashSet::new());
    }
    let mut invalid = HashSet::new();
    for id in event_ids {
        if id == target {
            continue;
        }
        let Some(edit) = cache
            .find_event(&id)
            .await
            .map_err(|_| MatrixSearchError::Internal)?
        else {
            continue;
        };
        if edit.kind.is_utd() {
            continue;
        }
        if matrix_sdk_base::check_validity_of_replacement_events(
            root.raw(),
            root.encryption_info().map(AsRef::as_ref),
            edit.raw(),
            edit.encryption_info().map(AsRef::as_ref),
        )
        .is_err()
        {
            invalid.insert(id.to_string());
        }
    }
    Ok(invalid)
}

/// Resolve a message to its current visible content, reading only the local
/// event cache (no network). Returns `None` when it is missing or redacted.
pub async fn resolve_cached_message(
    session: &MatrixClientSession,
    room_id: &str,
    event_id: &str,
) -> Result<Option<MatrixResolvedMessage>, MatrixSearchError> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let event_id =
        matrix_sdk::ruma::EventId::parse(event_id).map_err(|_| MatrixSearchError::Query)?;
    let Some(room) = session.client().get_room(&room_id) else {
        return Ok(None);
    };

    let resolved = room
        .resolve_cached_message(&event_id)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;

    let Some(message) = resolved else {
        return Ok(None);
    };
    let (cache, _handles) = room
        .client()
        .event_cache()
        .ok_or(MatrixSearchError::Internal)?
        .room(room.room_id())
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let mut current = cache
        .find_event(&message.current_event_id)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    if current.is_none() && message.current_event_id != message.event_id {
        current = cache
            .find_event(&message.event_id)
            .await
            .map_err(|_| MatrixSearchError::Internal)?
            .and_then(|root| root.bundled_replacement())
            .filter(|edit| edit.event_id() == Some(message.current_event_id.as_ref()))
            .map(|edit| *edit);
    }
    let Some(current) = current else {
        return Ok(None);
    };
    use matrix_sdk::ruma::events::{
        AnySyncMessageLikeEvent, AnySyncTimelineEvent, room::message::Relation,
    };
    let formatted_body = match current.raw().deserialize() {
        Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(event))) => {
            let Some(event) = event.as_original() else {
                return Ok(None);
            };
            let msgtype = match &event.content.relates_to {
                Some(Relation::Replacement(edit)) => &edit.new_content.msgtype,
                _ => &event.content.msgtype,
            };
            crate::room_projection::formatted_message_html(msgtype).map(str::to_owned)
        }
        Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Sticker(_))) => None,
        _ => return Ok(None),
    };
    Ok(Some(MatrixResolvedMessage {
        event_id: message.event_id.to_string(),
        current_event_id: message.current_event_id.to_string(),
        sender: message.sender.to_string(),
        timestamp_ms: message.timestamp_millis,
        body: message.body,
        formatted_body,
        attachment_filename: message.attachment_filename,
    }))
}

/// Opaque cursor into a room's persisted event chunks.
///
/// It names a persisted chunk identifier, which is stable and independent of
/// anything resident in memory: a caller may hold it across pages, an actor
/// turn, or a restart (through its stable id form) without depending on a loaded
/// linked chunk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MatrixPersistedEventCursor(matrix_sdk::linked_chunk::ChunkIdentifier);

impl MatrixPersistedEventCursor {
    /// A text form a caller may store and hand back to
    /// [`persisted_room_event_page`] later, e.g. in a durable crawl record.
    pub fn as_stable_id(&self) -> String {
        self.0.index().to_string()
    }

    /// Parse a cursor produced by [`MatrixPersistedEventCursor::as_stable_id`].
    pub fn from_stable_id(id: &str) -> Option<Self> {
        id.parse::<u64>().ok().map(|index| {
            MatrixPersistedEventCursor(matrix_sdk::linked_chunk::ChunkIdentifier::new(index))
        })
    }
}

/// A persisted gap: where it is stored and where the missing history continues
/// on the server. Opaque and comparable across reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatrixPersistedGapPosition(matrix_sdk::event_cache::RoomStoredGap);

/// Ask the server once for the history missing at `gap` and store the answer in
/// its place (#2724).
///
/// The history above the gap is neither read nor made resident, so asking again
/// costs the same however much of it there is.
pub async fn resolve_persisted_gap(
    session: &MatrixClientSession,
    room_id: &str,
    gap: &MatrixPersistedGapPosition,
    event_limit: u16,
) -> Result<matrix_sdk::event_cache::RoomStoredGapOutcome, MatrixSearchError> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let client = session.client();
    let event_cache = client.event_cache().ok_or(MatrixSearchError::Internal)?;
    let (room, _drop_handles) = event_cache
        .room(&room_id)
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    room.pagination()
        .resolve_stored_gap(&gap.0, event_limit)
        .await
        .map_err(|_| MatrixSearchError::Internal)
}

/// Content-free work counters for one persisted page read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixPersistedEventPageDiagnostics {
    pub events: u64,
    pub sqlite_bytes: u64,
    pub decoded_bodies: u64,
    pub decoded_bytes: u64,
    pub statement_work: u64,
    pub metadata_rows: u64,
    pub chain_hops: u64,
    /// Stored chunks this page was read from, gaps and empty ones included.
    pub chunks: u64,
    pub lock_wait_micros: u64,
    pub elapsed_micros: u64,
}

/// One bounded page of a room's persisted events, newest first.
pub struct MatrixPersistedEventPage {
    pub events: Vec<matrix_sdk::deserialized_responses::TimelineEvent>,
    /// Persisted chunk cursor for each entry in `events`, parallel to `events`.
    pub event_cursors: Vec<MatrixPersistedEventCursor>,
    /// Continuation of the local walk. A validated page also returns `None`
    /// when blocked by a gap. Check `gap_at` before declaring completion.
    pub next: Option<MatrixPersistedEventCursor>,
    /// How many events of this page are newer than the first gap chunk the walk
    /// crossed, i.e. the position at which continuity breaks.
    ///
    /// A gap means the store does not hold the history between two of its
    /// chunks. `events[..gap_at]` are contiguous with the previous page;
    /// `events[gap_at..]` are contiguous amongst themselves but separated from
    /// the newer block by missing history. `None` when no gap was crossed.
    pub gap_at: Option<usize>,
    pub gap_position: Option<MatrixPersistedGapPosition>,
    /// Aggregate work spent producing this page (no identifiers or content).
    pub diagnostics: MatrixPersistedEventPageDiagnostics,
}

/// Outcome of reading a persisted-store page after re-validating its cursor
/// (and optionally checking whether newer events or a sync gap arrived above
/// the cursor) under the same store lock (#2688).
pub enum MatrixPersistedEventPageOutcome {
    /// The cursor (when supplied) remained valid under the store lock and the
    /// page was loaded under that same lock.
    Page(MatrixPersistedEventPage),
    /// The supplied cursor's anchor event no longer lies in the named chunk
    /// under the store lock (for example after a timeline reset). Callers must
    /// not record completion and must restart from the newest event.
    CursorInvalidated,
    /// The cursor is still valid, but newer events or a sync gap now sit above
    /// `expected_tail_event_id` / `cursor` in the persisted store. Callers must
    /// catch up from the newest event down to the prior tail (repairing any
    /// sync gap so redactions inside it are applied) before committing older
    /// chunks below `cursor`.
    TailAdvanced {
        /// Newest persisted event id currently at the room's store tail, if
        /// the last chunk holds items rather than a trailing gap.
        newest_event_id: Option<String>,
    },
}

#[derive(Default)]
struct PageReadWork {
    metadata_rows: u64,
    chain_hops: u64,
    chunks: u64,
    statement_work: u64,
}

impl PageReadWork {
    fn finish(
        &self,
        origin: HistoryOrigin,
        events: &[matrix_sdk::deserialized_responses::TimelineEvent],
        before: matrix_sdk_base::event_cache::store::PersistedEventReadDiagnostics,
        after: matrix_sdk_base::event_cache::store::PersistedEventReadDiagnostics,
        lock_wait: std::time::Duration,
        elapsed: std::time::Duration,
    ) -> MatrixPersistedEventPageDiagnostics {
        let decoded_bodies = after
            .body_rows_decoded
            .saturating_sub(before.body_rows_decoded);
        let sqlite_bytes = after
            .body_bytes_decoded
            .saturating_sub(before.body_bytes_decoded);
        let decoded_bytes = events
            .iter()
            .map(|event| event.kind.raw().json().get().len() as u64)
            .sum::<u64>();
        let lock_wait_micros = micros(lock_wait);
        let elapsed_micros = micros(elapsed);
        let diagnostics = MatrixPersistedEventPageDiagnostics {
            events: events.len() as u64,
            sqlite_bytes,
            decoded_bodies,
            decoded_bytes,
            statement_work: self.statement_work,
            metadata_rows: self.metadata_rows,
            chain_hops: self.chain_hops,
            chunks: self.chunks,
            lock_wait_micros,
            elapsed_micros,
        };
        record_history_work(
            origin,
            HistoryWorkSample {
                sqlite_rows: decoded_bodies,
                sqlite_bytes,
                decoded_bodies,
                decoded_bytes,
                statement_work: self.statement_work,
                metadata_rows: self.metadata_rows,
                chain_hops: self.chain_hops,
                lock_wait_micros,
                elapsed_micros,
            },
        );
        diagnostics
    }
}

fn micros(duration: std::time::Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

/// Files can use older local events immediately. The crawler must first
/// repair any gap that could contain a redaction of those events.
enum PageLimit {
    AcrossGaps(usize),
    UntilGap(usize),
}

async fn read_persisted_chunks_locked(
    guard: &matrix_sdk_base::event_cache::store::EventCacheStoreLockGuard,
    linked_chunk_id: matrix_sdk::linked_chunk::LinkedChunkId<'_>,
    mut current: Option<
        matrix_sdk::linked_chunk::RawChunk<
            matrix_sdk::deserialized_responses::TimelineEvent,
            matrix_sdk_base::event_cache::Gap,
        >,
    >,
    mut events: Vec<matrix_sdk::deserialized_responses::TimelineEvent>,
    mut event_cursors: Vec<MatrixPersistedEventCursor>,
    limit: PageLimit,
    work: &mut PageReadWork,
) -> Result<MatrixPersistedEventPage, MatrixSearchError> {
    use matrix_sdk::linked_chunk::{ChunkContent, RawChunk};

    let max_events = match limit {
        PageLimit::AcrossGaps(n) | PageLimit::UntilGap(n) => n,
    };
    let mut next = None;
    let mut gap_at = None;
    let mut gap_position = None;
    while let Some(chunk) = current.take() {
        work.chunks = work.chunks.saturating_add(1);
        let gap = matrix_sdk::event_cache::RoomStoredGap::from_chunk(&chunk);
        let RawChunk {
            content,
            identifier,
            ..
        } = chunk;
        let chunk_cursor = MatrixPersistedEventCursor(identifier);
        match content {
            ChunkContent::Items(chunk_events) => {
                // Items inside a chunk run oldest first while chunks are walked
                // newest first, so reverse each chunk to keep the page ordered
                // newest first.
                let count = chunk_events.len();
                events.extend(chunk_events.into_iter().rev());
                event_cursors.extend(std::iter::repeat_n(chunk_cursor, count));
            }
            ChunkContent::Gap(_) => {
                if gap_at.is_none() {
                    gap_at = Some(events.len());
                    gap_position = gap.map(MatrixPersistedGapPosition);
                }
                if matches!(limit, PageLimit::UntilGap(_)) {
                    break;
                }
            }
        }
        if events.len() >= max_events {
            // Stop at a chunk boundary so the cursor resumes exactly here.
            next = Some(chunk_cursor);
            break;
        }
        work.chain_hops = work.chain_hops.saturating_add(1);
        work.statement_work = work.statement_work.saturating_add(1);
        current = guard
            .load_previous_chunk(linked_chunk_id, identifier)
            .await
            .map_err(|_| MatrixSearchError::Internal)?;
    }

    Ok(MatrixPersistedEventPage {
        events,
        event_cursors,
        next,
        gap_at,
        gap_position,
        diagnostics: MatrixPersistedEventPageDiagnostics::default(),
    })
}

/// Read one bounded page of a room's persisted events from the local encrypted
/// event cache, newest chunk first.
///
/// Unlike `RoomEventCache::events` this is not limited to the chunks the cache
/// holds in memory, and unlike `RoomEventCache::pagination().run_backwards_once`
/// it never inserts what it reads into the shared room-timeline linked chunk and
/// never reaches the network. That matters for a history crawl: paging through
/// the shared cache left every crawled room's whole history resident (measured:
/// 70,120 events in 1,015 chunks across 160 rooms).
///
/// The store lock is held only while one page is loaded, so a caller may page a
/// whole room in bounded batches. Chunks are returned whole, so `max_events` is
/// an approximate bound.
pub async fn persisted_room_event_page(
    session: &MatrixClientSession,
    room_id: &str,
    cursor: Option<MatrixPersistedEventCursor>,
    max_events: usize,
    origin: HistoryOrigin,
) -> Result<MatrixPersistedEventPage, MatrixSearchError> {
    use matrix_sdk::linked_chunk::LinkedChunkId;
    use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;

    let started = std::time::Instant::now();
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let linked_chunk_id = LinkedChunkId::Room(&room_id);
    let lock_started = std::time::Instant::now();
    let state = session
        .client()
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let lock_wait = lock_started.elapsed();
    // `Dirty` says another holder may have written since this process last
    // acquired the lock, which matters for synchronization; the rows are still
    // readable, and this is a read-only traversal.
    let guard = match state {
        EventCacheStoreLockState::Clean(guard) | EventCacheStoreLockState::Dirty(guard) => guard,
    };
    let read_before = guard.persisted_event_read_diagnostics();
    let mut work = PageReadWork::default();

    let max_events = max_events.max(1);
    let current = match cursor {
        // The caller owns the cursor's validity. The store reports "no previous
        // chunk" for a cursor whose chunk is gone exactly as it does for the
        // oldest chunk, so a caller that persists or holds a cursor across
        // locks should use [`persisted_room_event_page_validated`].
        Some(MatrixPersistedEventCursor(identifier)) => {
            work.chain_hops = work.chain_hops.saturating_add(1);
            work.statement_work = work.statement_work.saturating_add(1);
            guard
                .load_previous_chunk(linked_chunk_id, identifier)
                .await
                .map_err(|_| MatrixSearchError::Internal)?
        }
        None => {
            work.statement_work = work.statement_work.saturating_add(1);
            guard
                .load_last_chunk(linked_chunk_id)
                .await
                .map_err(|_| MatrixSearchError::Internal)?
                .0
        }
    };

    let mut page = read_persisted_chunks_locked(
        &guard,
        linked_chunk_id,
        current,
        Vec::new(),
        Vec::new(),
        PageLimit::AcrossGaps(max_events),
        &mut work,
    )
    .await?;
    let read_after = guard.persisted_event_read_diagnostics();
    page.diagnostics = work.finish(
        origin,
        &page.events,
        read_before,
        read_after,
        lock_wait,
        started.elapsed(),
    );
    Ok(page)
}

/// Read one bounded page of a room's persisted events strictly older than an
/// optional `(cursor, anchor_event_id)`, re-validating that the anchor event
/// still resides in `cursor`'s chunk under the **same** store lock that reads
/// the page (#2688).
///
/// Stop at the first unresolved gap, including one immediately after the
/// anchor. Resume from the last consumed event after repairing the gap.
///
/// When `expected_tail_event_id` is supplied alongside a cursor, this also
/// checks under the same lock whether newer events or a sync gap now sit above
/// the cursor / expected tail, returning
/// [`MatrixPersistedEventPageOutcome::TailAdvanced`] so a resumed crawl can
/// catch up and repair any sync gap (including redactions inside it) before
/// committing older chunks.
///
/// Unlike calling [`validate_persisted_room_cursor`] followed by
/// [`persisted_room_event_page`], a timeline reset cannot land between
/// validation and the read. Also supports resuming mid-chunk when the anchor
/// event is not at index 0 of its chunk.
pub async fn persisted_room_event_page_validated(
    session: &MatrixClientSession,
    room_id: &str,
    cursor: Option<(MatrixPersistedEventCursor, &str)>,
    expected_tail_event_id: Option<&str>,
    max_events: usize,
    origin: HistoryOrigin,
) -> Result<MatrixPersistedEventPageOutcome, MatrixSearchError> {
    use matrix_sdk::linked_chunk::{ChunkContent, LinkedChunkId, RawChunk};
    use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;

    let started = std::time::Instant::now();
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let parsed_cursor = match cursor {
        Some((cursor, anchor)) => {
            let Ok(anchor_event_id) = matrix_sdk::ruma::EventId::parse(anchor) else {
                return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
            };
            Some((cursor, anchor_event_id))
        }
        None => None,
    };
    let parsed_expected_tail =
        expected_tail_event_id.map(|tail| matrix_sdk::ruma::EventId::parse(tail).ok());
    let linked_chunk_id = LinkedChunkId::Room(&room_id);
    let lock_started = std::time::Instant::now();
    let state = session
        .client()
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let lock_wait = lock_started.elapsed();
    let guard = match state {
        EventCacheStoreLockState::Clean(guard) | EventCacheStoreLockState::Dirty(guard) => guard,
    };
    let read_before = guard.persisted_event_read_diagnostics();
    let mut work = PageReadWork::default();

    let result: Result<MatrixPersistedEventPageOutcome, MatrixSearchError> = async {
        let max_events = max_events.max(1);
        let mut events = Vec::new();
        let mut event_cursors = Vec::new();
        let current = match parsed_cursor {
            Some((cursor, anchor_event_id)) => {
                // Re-validate under the exact same store lock that reads the page.
                let mut lookup_ids = vec![anchor_event_id.clone()];
                if let Some(Some(tail_id)) = parsed_expected_tail.as_ref()
                    && *tail_id != anchor_event_id
                {
                    lookup_ids.push(tail_id.clone());
                }
                work.statement_work = work.statement_work.saturating_add(1);
                let positions = guard
                    .filter_duplicated_events(linked_chunk_id, lookup_ids)
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?;
                let Some(anchor_position) = positions
                    .iter()
                    .find(|(id, position)| {
                        *id == anchor_event_id && position.chunk_identifier() == cursor.0
                    })
                    .map(|(_, position)| *position)
                else {
                    return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
                };

                let tail_position = parsed_expected_tail.as_ref().and_then(|tail| {
                    let tail_id = tail.as_ref()?;
                    positions
                        .iter()
                        .find(|(id, _)| id == tail_id)
                        .map(|(_, position)| *position)
                });
                let anchor_index = anchor_position.index();
                // A fresh indexed proof avoids walking a stable gap-free chain.
                // Failure to prove it says nothing about the resume outcome.
                let tail_proven = if let Some(position) = tail_position {
                    work.statement_work = work.statement_work.saturating_add(1);
                    guard
                        .proves_gap_free_tail(
                            linked_chunk_id,
                            position.chunk_identifier(),
                            u64::try_from(position.index()).unwrap_or(u64::MAX),
                        )
                        .await
                        .map_err(|_| MatrixSearchError::Internal)?
                } else {
                    false
                };
                let needs_metadata = parsed_expected_tail.is_some() && !tail_proven;
                let metadata = if needs_metadata {
                    work.statement_work = work.statement_work.saturating_add(1);
                    let rows = guard
                        .load_all_chunks_metadata(linked_chunk_id)
                        .await
                        .map_err(|_| MatrixSearchError::Internal)?;
                    work.metadata_rows = work.metadata_rows.saturating_add(rows.len() as u64);
                    Some(
                        rows.into_iter()
                            .map(|chunk| (chunk.identifier, chunk))
                            .collect::<HashMap<_, _>>(),
                    )
                } else {
                    None
                };
                let cursor_meta = if let Some(metadata) = metadata.as_ref() {
                    let Some(meta) = metadata.get(&cursor.0) else {
                        return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
                    };
                    Some(meta)
                } else {
                    None
                };

                // Check whether newer events or a sync gap arrived above the cursor
                // / expected tail while stopped or between batches (#2688).
                if let (Some(_), Some(metadata), Some(cursor_meta)) = (
                    parsed_expected_tail.as_ref(),
                    metadata.as_ref(),
                    cursor_meta,
                ) {
                    let mut tail_advanced = false;
                    let mut next_id = cursor_meta.next;
                    let mut steps = 0usize;
                    while let Some(id) = next_id {
                        if steps >= metadata.len() {
                            return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
                        }
                        steps += 1;
                        work.chain_hops = work.chain_hops.saturating_add(1);
                        let Some(meta) = metadata.get(&id) else {
                            return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
                        };
                        if meta.num_items == 0 {
                            // `ChunkMetadata` reports `num_items == 0` for both a
                            // `Gap` chunk and an empty `Items` chunk (e.g. after
                            // deduplication empties a chunk). Load this zero-item
                            // chunk (no event bodies to decrypt) to check whether
                            // it is actually a `Gap`.
                            work.statement_work = work.statement_work.saturating_add(1);
                            let chunk = match meta.next {
                                Some(after_id) => guard
                                    .load_previous_chunk(linked_chunk_id, after_id)
                                    .await
                                    .map_err(|_| MatrixSearchError::Internal)?,
                                None => {
                                    guard
                                        .load_last_chunk(linked_chunk_id)
                                        .await
                                        .map_err(|_| MatrixSearchError::Internal)?
                                        .0
                                }
                            };
                            if matches!(
                                chunk,
                                Some(RawChunk {
                                    content: ChunkContent::Gap(_),
                                    ..
                                })
                            ) {
                                tail_advanced = true;
                                break;
                            }
                        }
                        next_id = meta.next;
                    }
                    if !tail_advanced {
                        match tail_position {
                            None => {
                                tail_advanced = true;
                            }
                            Some(tail_pos) => {
                                match metadata.get(&tail_pos.chunk_identifier()) {
                                    None => {
                                        tail_advanced = true;
                                    }
                                    Some(tail_meta) => {
                                        work.statement_work = work.statement_work.saturating_add(1);
                                        let has_later_item = guard
                                            .chunk_has_events_after_position(
                                                linked_chunk_id,
                                                tail_pos.chunk_identifier(),
                                                u64::try_from(tail_pos.index()).unwrap_or(u64::MAX),
                                            )
                                            .await
                                            .map_err(|_| MatrixSearchError::Internal)?;
                                        if has_later_item {
                                            tail_advanced = true;
                                        } else {
                                            // Any non-empty chunk newer than
                                            // `tail_meta` means newer events arrived
                                            // (empty `Items` chunks hold nothing).
                                            let mut after_tail = tail_meta.next;
                                            let mut tail_steps = 0usize;
                                            while let Some(after_id) = after_tail {
                                                if tail_steps >= metadata.len() {
                                                    return Ok(
                                                        MatrixPersistedEventPageOutcome::CursorInvalidated,
                                                    );
                                                }
                                                tail_steps += 1;
                                                work.chain_hops =
                                                    work.chain_hops.saturating_add(1);
                                                let Some(after_meta) = metadata.get(&after_id)
                                                else {
                                                    return Ok(
                                                        MatrixPersistedEventPageOutcome::CursorInvalidated,
                                                    );
                                                };
                                                if after_meta.num_items > 0 {
                                                    tail_advanced = true;
                                                    break;
                                                }
                                                after_tail = after_meta.next;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if tail_advanced {
                        work.statement_work = work.statement_work.saturating_add(1);
                        let newest_event_id = guard
                            .load_last_chunk(linked_chunk_id)
                            .await
                            .map_err(|_| MatrixSearchError::Internal)?
                            .0
                            .and_then(|chunk| match chunk.content {
                                ChunkContent::Items(items) => items
                                    .last()
                                    .and_then(|event| event.event_id().map(ToString::to_string)),
                                ChunkContent::Gap(_) => None,
                            });
                        return Ok(MatrixPersistedEventPageOutcome::TailAdvanced {
                            newest_event_id,
                        });
                    }
                }

                if anchor_index > 0 {
                    // The previous batch stopped mid-chunk: load only rows with a
                    // persisted position strictly older than the validated anchor.
                    work.statement_work = work.statement_work.saturating_add(1);
                    let chunk = guard
                        .load_chunk_events_before_position(
                            linked_chunk_id,
                            cursor.0,
                            u64::try_from(anchor_index).unwrap_or(u64::MAX),
                        )
                        .await
                        .map_err(|_| MatrixSearchError::Internal)?;
                    let Some(RawChunk {
                        content: ChunkContent::Items(chunk_events),
                        identifier,
                        previous,
                        ..
                    }) = chunk
                    else {
                        return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
                    };
                    if identifier != cursor.0 {
                        return Ok(MatrixPersistedEventPageOutcome::CursorInvalidated);
                    }
                    work.chunks = work.chunks.saturating_add(1);
                    let count = chunk_events.len();
                    events.extend(chunk_events.into_iter().rev());
                    event_cursors.extend(std::iter::repeat_n(cursor, count));
                    if events.len() >= max_events {
                        let next = previous.map(|_| cursor);
                        return Ok(MatrixPersistedEventPageOutcome::Page(
                            MatrixPersistedEventPage {
                                events,
                                event_cursors,
                                next,
                                gap_at: None,
                                gap_position: None,
                                diagnostics: MatrixPersistedEventPageDiagnostics::default(),
                            },
                        ));
                    }
                }

                work.chain_hops = work.chain_hops.saturating_add(1);
                work.statement_work = work.statement_work.saturating_add(1);
                guard
                    .load_previous_chunk(linked_chunk_id, cursor.0)
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?
            }
            None => {
                work.statement_work = work.statement_work.saturating_add(1);
                guard
                    .load_last_chunk(linked_chunk_id)
                    .await
                    .map_err(|_| MatrixSearchError::Internal)?
                    .0
            }
        };

        let page = read_persisted_chunks_locked(
            &guard,
            linked_chunk_id,
            current,
            events,
            event_cursors,
            PageLimit::UntilGap(max_events),
            &mut work,
        )
        .await?;
        Ok(MatrixPersistedEventPageOutcome::Page(page))
    }
    .await;

    let read_after = guard.persisted_event_read_diagnostics();
    match result {
        Ok(MatrixPersistedEventPageOutcome::Page(mut page)) => {
            page.diagnostics = work.finish(
                origin,
                &page.events,
                read_before,
                read_after,
                lock_wait,
                started.elapsed(),
            );
            Ok(MatrixPersistedEventPageOutcome::Page(page))
        }
        other => {
            let _ = work.finish(
                origin,
                &[],
                read_before,
                read_after,
                lock_wait,
                started.elapsed(),
            );
            other
        }
    }
}

/// Content-free aggregate counters for persisted event-body reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MatrixPersistedEventReadDiagnostics {
    pub chunk_body_opens: u64,
    pub bounded_chunk_body_opens: u64,
    pub body_rows_decoded: u64,
    pub bounded_body_rows_decoded: u64,
    pub body_bytes_decoded: u64,
    pub body_read_cpu_nanos: u64,
}

/// Sample the event-cache store's aggregate persisted event-body read counters.
pub async fn persisted_event_read_diagnostics(
    session: &MatrixClientSession,
) -> Result<MatrixPersistedEventReadDiagnostics, MatrixSearchError> {
    use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;

    let state = session
        .client()
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let guard = match state {
        EventCacheStoreLockState::Clean(guard) | EventCacheStoreLockState::Dirty(guard) => guard,
    };
    let counters = guard.persisted_event_read_diagnostics();
    Ok(MatrixPersistedEventReadDiagnostics {
        chunk_body_opens: counters.chunk_body_opens,
        bounded_chunk_body_opens: counters.bounded_chunk_body_opens,
        body_rows_decoded: counters.body_rows_decoded,
        bounded_body_rows_decoded: counters.bounded_body_rows_decoded,
        body_bytes_decoded: counters.body_bytes_decoded,
        body_read_cpu_nanos: counters.body_read_cpu_nanos,
    })
}

pub async fn persisted_read_sample(
    session: &MatrixClientSession,
) -> Option<MatrixPersistedEventReadDiagnostics> {
    persisted_event_read_diagnostics(session).await.ok()
}

pub fn record_persisted_read_delta(
    origin: HistoryOrigin,
    before: Option<MatrixPersistedEventReadDiagnostics>,
    after: Option<MatrixPersistedEventReadDiagnostics>,
    elapsed: std::time::Duration,
    event_rows: u64,
) {
    let elapsed_micros = micros(elapsed);
    if let (Some(before), Some(after)) = (before, after) {
        let decoded = after
            .body_rows_decoded
            .saturating_sub(before.body_rows_decoded);
        record_history_work(
            origin,
            HistoryWorkSample {
                sqlite_rows: decoded,
                sqlite_bytes: after
                    .body_bytes_decoded
                    .saturating_sub(before.body_bytes_decoded),
                decoded_bodies: decoded,
                statement_work: after
                    .chunk_body_opens
                    .saturating_sub(before.chunk_body_opens),
                elapsed_micros,
                ..HistoryWorkSample::default()
            },
        );
    } else {
        record_history_metric(origin, HistoryMetric::ElapsedMicros, elapsed_micros);
    }
    record_history_metric(origin, HistoryMetric::EventCacheRows, event_rows);
}

/// Validate a durable [`MatrixPersistedEventCursor`] before resuming a
/// persisted-store history crawl across sessions (#2688).
///
/// [`persisted_room_event_page`] reports `next == None` both when a cursor
/// names the oldest chunk and when that chunk disappeared (for example after a
/// timeline reset). Checking that the cursor's anchor event lies in the named
/// chunk ensures a reset room restarts cleanly from its newest event instead of
/// falsely claiming completion.
pub async fn validate_persisted_room_cursor(
    session: &MatrixClientSession,
    room_id: &str,
    cursor: MatrixPersistedEventCursor,
    anchor_event_id: &str,
) -> Result<bool, MatrixSearchError> {
    use matrix_sdk::linked_chunk::LinkedChunkId;
    use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;

    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    let anchor_event_id =
        matrix_sdk::ruma::EventId::parse(anchor_event_id).map_err(|_| MatrixSearchError::Query)?;
    let linked_chunk_id = LinkedChunkId::Room(&room_id);
    let state = session
        .client()
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let guard = match state {
        EventCacheStoreLockState::Clean(guard) | EventCacheStoreLockState::Dirty(guard) => guard,
    };

    // The anchor must sit in the chunk the cursor names: a reset timeline can
    // reuse chunk ids while the same event is stored elsewhere.
    let positions = guard
        .filter_duplicated_events(linked_chunk_id, vec![anchor_event_id])
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    Ok(positions
        .iter()
        .any(|(_, position)| position.chunk_identifier() == cursor.0))
}

/// Whether the room's on-disk index has more than one committed segment.
///
/// `None` when the index directory cannot be inspected (for example an
/// in-memory store); callers then use the SDK merge path.
fn room_index_has_multiple_segments(
    session: &MatrixClientSession,
    room_id: &matrix_sdk::ruma::RoomId,
) -> Option<bool> {
    let room_dir = session.search_index_directory()?.join(room_id.as_str());
    let entries = match std::fs::read_dir(room_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    let mut segments = 0usize;
    for entry in entries {
        let entry = entry.ok()?;
        if entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            == Some("term")
        {
            segments += 1;
        }
    }
    Some(segments > 1)
}

/// Merge a room's index into one segment, once its history is indexed (#2645).
pub async fn merge_room_index(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<(), MatrixSearchError> {
    merge_room_index_for_origin(session, room_id, HistoryOrigin::Crawler).await
}

/// Merge a room's index with an explicit origin for shared instrumentation.
pub async fn merge_room_index_for_origin(
    session: &MatrixClientSession,
    room_id: &str,
    origin: HistoryOrigin,
) -> Result<(), MatrixSearchError> {
    let room_id = matrix_sdk::ruma::RoomId::parse(room_id).map_err(|_| MatrixSearchError::Query)?;
    // A completed room with zero or one segment is already merged. Avoid
    // locking the index and constructing a Tantivy writer for a no-op merge
    // (#2724 part 4). If the directory cannot be inspected, fall through to
    // the SDK merge path.
    if room_index_has_multiple_segments(session, &room_id) == Some(false) {
        return Ok(());
    }
    let client = session.client();
    let index = client.search_index();
    let wait_started = std::time::Instant::now();
    let before = index.diagnostics().await;
    let mut guard = index.lock().await;
    record_history_metric(
        origin,
        HistoryMetric::WriterMergeWaitMicros,
        micros(wait_started.elapsed()),
    );
    let started = std::time::Instant::now();
    let cpu_started = koushi_diagnostics::process_cpu_nanos();
    let result = guard
        .merge_segments(&room_id)
        .map_err(|error| matrix_search_error_from_index(&error));
    record_history_metric(
        origin,
        HistoryMetric::WriterMergeElapsedMicros,
        micros(started.elapsed()),
    );
    record_history_metric(
        origin,
        HistoryMetric::WriterMergeCpuMicros,
        koushi_diagnostics::process_cpu_nanos()
            .saturating_sub(cpu_started)
            .saturating_div(1_000),
    );
    drop(guard);
    let after = index.diagnostics().await;
    record_history_metric(origin, HistoryMetric::WriterMergeCalls, 1);
    record_history_metric(
        origin,
        HistoryMetric::WriterMergeBytes,
        after
            .decrypted_bytes_total
            .saturating_sub(before.decrypted_bytes_total),
    );
    result
}

mod index_write;
pub(crate) use index_write::SearchMembershipRuntime;
pub use index_write::{
    MatrixSearchMembershipDiagnostics, index_room_events_now, index_room_events_now_for_origin,
    index_room_events_now_for_origin_committed,
};

#[cfg(test)]
mod tests {
    use super::{
        MatrixLiteralCandidate, MatrixLiteralRoomStream, MatrixSearchIndexKey,
        MatrixSearchIndexStoreConfig, newest_buffered_room,
    };

    use std::collections::VecDeque;
    use std::path::PathBuf;

    use matrix_sdk::ruma::{OwnedEventId, event_id};
    #[test]
    fn search_index_store_config_uses_encrypted_ngram_index() {
        let config = MatrixSearchIndexStoreConfig::new(
            PathBuf::from("search-index"),
            MatrixSearchIndexKey::new("synthetic-search-key"),
        );

        let kind = config.as_sdk_store_kind();

        assert!(matches!(
            kind,
            matrix_sdk::search_index::SearchIndexStoreKind::EncryptedDirectoryWithConfig(_, _, _)
        ));
    }

    fn room(room_id: &str, hits: &[(i64, OwnedEventId)]) -> MatrixLiteralRoomStream {
        MatrixLiteralRoomStream {
            room_id: room_id.to_owned(),
            cursor: None,
            exhausted: false,
            buffered: hits
                .iter()
                .map(|(timestamp_millis, event_id)| MatrixLiteralCandidate {
                    room_id: room_id.to_owned(),
                    event_id: event_id.to_string(),
                    timestamp_millis: *timestamp_millis,
                })
                .collect(),
        }
    }

    #[test]
    fn newest_buffered_room_merges_rooms_newest_first() {
        let mut rooms = vec![
            room(
                "!a:localhost",
                &[
                    (100, event_id!("$a1:localhost").to_owned()),
                    (50, event_id!("$a2:localhost").to_owned()),
                ],
            ),
            room(
                "!b:localhost",
                &[
                    (200, event_id!("$b1:localhost").to_owned()),
                    (100, event_id!("$b2:localhost").to_owned()),
                ],
            ),
        ];

        let mut order = Vec::new();
        while let Some(index) = newest_buffered_room(&rooms) {
            order.push(
                rooms[index]
                    .buffered
                    .pop_front()
                    .expect("non-empty")
                    .event_id,
            );
        }

        // Same-timestamp ties break by larger event id, matching the index.
        assert_eq!(
            order,
            [
                "$b1:localhost",
                "$b2:localhost",
                "$a1:localhost",
                "$a2:localhost"
            ]
        );
    }

    #[test]
    fn newest_buffered_room_ignores_drained_rooms() {
        let rooms = vec![MatrixLiteralRoomStream {
            room_id: "!a:localhost".to_owned(),
            cursor: None,
            exhausted: true,
            buffered: VecDeque::new(),
        }];

        assert!(newest_buffered_room(&rooms).is_none());
    }
}
