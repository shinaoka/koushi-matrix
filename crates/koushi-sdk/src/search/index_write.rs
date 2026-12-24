//! The crawler's write-through to the persistent index (#2688).
//!
//! The SDK suppresses a repeated write only while its in-memory receipt (256
//! roots per room) survives; after that, or in a new process, it replaces an
//! unchanged document with another commit. The committed index is the one
//! record that stays atomic with its own commits, so ask it which versions it
//! holds and write only the rest.
//!
//! The SDK exposes no lookup under its write lock. The lookup therefore runs
//! first and is accepted only if the room's commit record is still the same
//! once the lock is held; every commit rewrites that record. After
//! `LOOKUP_ATTEMPTS` overtaken lookups everything is written.

use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use matrix_sdk::{
    deserialized_responses::TimelineEvent,
    event_cache::RoomEventCache,
    ruma::{
        EventId, OwnedEventId,
        events::{
            AnySyncMessageLikeEvent, AnySyncTimelineEvent,
            room::message::{Relation, SyncRoomMessageEvent},
        },
        room_version_rules::RedactionRules,
    },
};
use matrix_sdk_base::event_cache::store::EventCacheStoreLockState;

use super::{MatrixSearchError, matrix_search_error_from_index};
use crate::MatrixClientSession;

/// Lookups overtaken by another commit before everything is written instead.
const LOOKUP_ATTEMPTS: usize = 4;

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
pub async fn index_room_events_now(
    session: &MatrixClientSession,
    room_id: &str,
    events: Vec<TimelineEvent>,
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
    let redaction_rules = room.clone_info().room_version_rules_or_default().redaction;
    let client = session.client();
    let mut events = events;
    let roots = roots_to_refresh(&room, &room_cache, &redaction_rules, &events).await?;
    // After the redactions, so each root is rewritten in the same commit.
    events.extend(roots);

    // Without the record nothing can be left out safely: write everything.
    let record: Option<PathBuf> = session
        .search_index_directory()
        .map(|directory| directory.join(room_id.as_str()).join("meta.json"));
    let (mut guard, missing) = lookup_under_lock(
        record.as_deref(),
        || unindexed_events(&room, &room_cache, &redaction_rules, &events),
        || client.search_index().lock(),
    )
    .await?;
    let events = missing.unwrap_or(events);
    if events.is_empty() {
        return Ok(());
    }
    guard
        .bulk_handle_timeline_event(events.into_iter(), &room_cache, &room_id, &redaction_rules)
        .await
        .map_err(|error| matrix_search_error_from_index(&error))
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
    redaction_rules: &RedactionRules,
    events: &[TimelineEvent],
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

    if !unresolved.is_empty() {
        // The store has no index over bundles. One pass over the room's
        // messages per batch, and only for targets that may have been edits.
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
        let messages = store
            .get_room_events(room.room_id(), Some("m.room.message"), None)
            .await
            .map_err(|_| MatrixSearchError::Internal)?;
        roots.extend(messages.iter().filter_map(|message| {
            let bundled = message.bundled_replacement()?;
            unresolved
                .contains(bundled.event_id()?)
                .then(|| message.event_id().map(ToOwned::to_owned))?
        }));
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
async fn lookup_under_lock<G, T, E, L, W>(
    record: Option<&Path>,
    mut lookup: impl FnMut() -> L,
    mut lock: impl FnMut() -> W,
) -> Result<(G, Option<T>), E>
where
    L: Future<Output = Result<T, E>>,
    W: Future<Output = G>,
{
    if let Some(record) = record {
        for _ in 0..LOOKUP_ATTEMPTS {
            let Ok(before) = read_record(record) else {
                break;
            };
            let found = lookup().await?;
            let guard = lock().await;
            if read_record(record).ok().as_ref() == Some(&before) {
                return Ok((guard, Some(found)));
            }
        }
    }
    Ok((lock().await, None))
}

/// The room's commit record, `None` while the room has no index.
fn read_record(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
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

/// The events of `events` whose effect the committed index does not show yet.
async fn unindexed_events(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    redaction_rules: &RedactionRules,
    events: &[TimelineEvent],
) -> Result<Vec<TimelineEvent>, MatrixSearchError> {
    let mut checks = Vec::with_capacity(events.len());
    for event in events {
        checks.push(index_check(room, room_cache, redaction_rules, event).await?);
    }

    // One query for the batch: each query opens (and decrypts) the whole index.
    // An edit's document names the message it replaces.
    let terms: Vec<String> = checks
        .iter()
        .flat_map(|check| match check {
            IndexCheck::Write { .. } => Vec::new(),
            IndexCheck::UnlessHolds { current, .. } => vec![format!("event_id:\"{current}\"")],
            IndexCheck::Redaction(target) => vec![
                format!("event_id:\"{target}\""),
                format!("original_event_id:\"{target}\""),
            ],
        })
        .collect();
    if terms.is_empty() {
        return Ok(events.to_vec());
    }
    let held: HashSet<OwnedEventId> = room
        .search(&terms.join(" OR "), 10_000, None)
        .await
        .map_err(|error| matrix_search_error_from_index(&error))?
        .events
        .into_iter()
        .map(|(_, event_id)| event_id)
        .collect();

    // The messages whose documents a redaction would touch: every hit and the
    // message it replaces, and whatever this batch is about to write.
    let mut touched = HashSet::new();
    let mut unexplained = false;
    if checks
        .iter()
        .any(|check| matches!(check, IndexCheck::Redaction(_)))
    {
        for hit in &held {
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
    let Ok(AnySyncTimelineEvent::MessageLike(parsed)) = event.raw().deserialize() else {
        return Ok(write());
    };
    // The id is quoted into a query.
    let quotable = |id: &EventId| !id.as_str().contains(['"', '\\']);
    let event_id = parsed.event_id().to_owned();
    if !quotable(&event_id) {
        return Ok(write());
    }
    Ok(match parsed {
        AnySyncMessageLikeEvent::RoomRedaction(redaction) => {
            match redaction.redacts(redaction_rules) {
                Some(target) if quotable(target) => IndexCheck::Redaction(target.to_owned()),
                _ => write(),
            }
        }
        AnySyncMessageLikeEvent::Sticker(_)
        | AnySyncMessageLikeEvent::PollStart(_)
        | AnySyncMessageLikeEvent::UnstablePollStart(_) => IndexCheck::UnlessHolds {
            current: event_id.clone(),
            ids: vec![event_id],
        },
        AnySyncMessageLikeEvent::RoomMessage(message) => {
            let root = message_root(&message).unwrap_or_else(|| event_id.clone());
            let ids = vec![event_id, root.clone()];
            let Some(resolved) = room
                .resolve_cached_message(&root)
                .await
                .map_err(|_| MatrixSearchError::Internal)?
            else {
                return Ok(IndexCheck::Write { ids });
            };
            let current = resolved.current_event_id;
            if !quotable(&current) {
                return Ok(IndexCheck::Write { ids });
            }
            if current != root {
                persist_bundled_replacement(room, room_cache, &root, &current).await?;
            } else if bundled_replacement_is_redacted(room_cache, &root).await? {
                // A root-keyed document may still hold the redacted content.
                return Ok(IndexCheck::Write { ids });
            }
            IndexCheck::UnlessHolds { current, ids }
        }
        _ => write(),
    })
}

/// Save a replacement the cache only knows as part of its root's bundle.
///
/// The index stores no readable content, only ids. A bundle-only replacement is
/// written under the root's id, the same key as the original text, so nothing
/// durable says which of the two the index holds. Once the replacement is a
/// cached event of its own, the SDK keys its document by its id.
async fn persist_bundled_replacement(
    room: &matrix_sdk::Room,
    room_cache: &RoomEventCache,
    root: &EventId,
    current: &EventId,
) -> Result<(), MatrixSearchError> {
    let find = |id| async move {
        room_cache
            .find_event(id)
            .await
            .map_err(|_| MatrixSearchError::Internal)
    };
    if find(current).await?.is_some() {
        return Ok(());
    }
    let Some(replacement) = find(root)
        .await?
        .and_then(|root| root.bundled_replacement())
        .filter(|replacement| replacement.event_id() == Some(current))
    else {
        return Ok(());
    };
    let client = room.client();
    let state = client
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    let store = match state {
        EventCacheStoreLockState::Clean(store) | EventCacheStoreLockState::Dirty(store) => store,
    };
    store
        .save_event(room.room_id(), *replacement)
        .await
        .map_err(|_| MatrixSearchError::Internal)
}

async fn bundled_replacement_is_redacted(
    room_cache: &RoomEventCache,
    root: &EventId,
) -> Result<bool, MatrixSearchError> {
    let Some(id) = room_cache
        .find_event(root)
        .await
        .map_err(|_| MatrixSearchError::Internal)?
        .and_then(|root| root.bundled_replacement())
        .and_then(|replacement| replacement.event_id().map(ToOwned::to_owned))
    else {
        return Ok(false);
    };
    let redacted = room_cache
        .redacted_event_ids(std::slice::from_ref(&id))
        .await
        .map_err(|_| MatrixSearchError::Internal)?;
    Ok(redacted.contains(&id))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use matrix_sdk::{deserialized_responses::TimelineEvent, ruma::event_id, ruma::serde::Raw};
    use serde_json::{Value, json};

    use super::{LOOKUP_ATTEMPTS, cached_root, lookup_under_lock};

    /// Look up while the first `overtaking` lookups each see another commit.
    async fn overtaken_lookup(overtaking: usize) -> (usize, Option<usize>) {
        let directory = tempfile::tempdir().unwrap();
        let record = directory.path().join("meta.json");
        let lookups = Cell::new(0);
        let ((), found) = lookup_under_lock(
            Some(&record),
            || {
                lookups.set(lookups.get() + 1);
                if lookups.get() <= overtaking {
                    std::fs::write(&record, lookups.get().to_string()).unwrap();
                }
                std::future::ready(Ok::<_, ()>(lookups.get()))
            },
            || std::future::ready(()),
        )
        .await
        .unwrap();
        (lookups.get(), found)
    }

    /// #2688: an overtaken lookup is repeated; after the last attempt there is
    /// none to trust, so the caller writes the whole batch.
    #[tokio::test]
    async fn an_overtaken_lookup_is_retried_and_then_abandoned() {
        assert_eq!(overtaken_lookup(1).await, (2, Some(2)));
        assert_eq!(
            overtaken_lookup(LOOKUP_ATTEMPTS).await,
            (LOOKUP_ATTEMPTS, None)
        );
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
}
