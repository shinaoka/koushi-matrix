//! What a room-list summary remembers about a room's newest conversation
//! events (#2918).
//!
//! The list orders rooms by conversation activity. Every sync says which
//! conversation events it brought, so a summary follows them without reading
//! the room's history again. It reads only what no sync can tell it: the
//! newest event of a room it has never seen, and the one below an event that
//! was redacted. Those reads stop after
//! [`CACHED_ACTIVITY_MAX_STORED_CHUNKS`](super::CACHED_ACTIVITY_MAX_STORED_CHUNKS).

use super::{
    CACHED_ACTIVITY_MAX_STORED_CHUNKS, MatrixConversationActivity,
    MatrixConversationActivitySource, matrix_conversation_activity_from_timeline_event,
    matrix_timeline_event_type,
};
use matrix_sdk::{
    deserialized_responses::TimelineEvent,
    event_cache::RFindMapOutcome,
    ruma::{EventId, OwnedEventId},
};
use std::{fmt, mem::size_of};

/// Newest conversation events kept per room, so that redacting the last one
/// or two needs no history.
const RECENT_ACTIVITY_LIMIT: usize = 4;
/// Redactions kept per room. The event cache applies them on its own task, so
/// a read may still see an event the sync has already withdrawn.
const WITHDRAWN_LIMIT: usize = 16;

/// One conversation event: its identity and what the list orders by.
#[derive(Clone, Eq, PartialEq)]
pub(super) struct ActivityFact {
    pub(super) event_id: OwnedEventId,
    pub(super) activity: MatrixConversationActivity,
    standing: Standing,
}

/// What a remembered event is worth against an answer of the stored history.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Standing {
    /// As its sync told.
    Told,
    /// It came after an event that the SDK has left. The event cache may not
    /// have stored it yet, so an answer that does not know it is older.
    Later,
    /// It was unreadable when its sync came. Since then it may have been
    /// decrypted and be no conversation at all, or it may have left the
    /// history. An answer that does not know it refutes it.
    Doubtful,
}

/// The event of the server that the SDK calls the latest one.
pub(super) struct LatestRemoteEvent<'a> {
    pub(super) event_id: &'a str,
    pub(super) timestamp_ms: u64,
    pub(super) is_conversation: bool,
}

impl ActivityFact {
    pub(super) fn new(event_id: OwnedEventId, activity: MatrixConversationActivity) -> Self {
        Self {
            event_id,
            activity,
            standing: Standing::Told,
        }
    }

    pub(super) fn from_event(event: &TimelineEvent) -> Option<Self> {
        let activity = matrix_conversation_activity_from_timeline_event(event)?;
        Some(Self::new(event.event_id()?.to_owned(), activity))
    }

    fn is_undecrypted(&self) -> bool {
        // A decrypted event carries its real type, so this source means that
        // the client could not read it.
        self.activity.source == MatrixConversationActivitySource::EncryptedMessage
    }
}

/// The newest conversation events of one room in timeline order, as far as
/// syncs told.
///
/// The same type carries what one wake of the observer learned and what a
/// summary remembers: [`RecentActivity::append`] adds the former to the latter.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct RecentActivity {
    /// Oldest first.
    recent: Vec<ActivityFact>,
    withdrawn: Vec<OwnedEventId>,
    /// A gap precedes `recent`, so what was known before does not join it.
    replaces: bool,
    /// The timeline has a gap after the last event of `recent`.
    gap: bool,
    /// More redactions than could be kept.
    overflowed: bool,
}

impl fmt::Debug for RecentActivity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecentActivity")
            .field("recent", &self.recent.len())
            .field("withdrawn", &self.withdrawn.len())
            .field("replaces", &self.replaces)
            .field("gap", &self.gap)
            .field("overflowed", &self.overflowed)
            .finish()
    }
}

impl RecentActivity {
    /// Note the timeline of one sync.
    pub(super) fn observe(&mut self, limited: bool, events: &[TimelineEvent]) {
        self.gap |= limited;
        for event in events {
            if let Some(event_id) = redacted_event_id(event) {
                self.withdraw(event_id);
            } else if let Some(fact) = ActivityFact::from_event(event) {
                self.push(fact);
            }
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Add what came later.
    pub(super) fn append(&mut self, later: &Self) {
        self.overflowed |= later.overflowed;
        for event_id in &later.withdrawn {
            self.withdraw(event_id.clone());
        }
        if later.replaces {
            self.recent.clear();
            self.replaces = true;
            self.gap = false;
        }
        for fact in &later.recent {
            self.push(fact.clone());
        }
        self.gap |= later.gap;
    }

    fn push(&mut self, fact: ActivityFact) {
        if self.withdrawn.contains(&fact.event_id) {
            return;
        }
        if std::mem::take(&mut self.gap) {
            self.recent.clear();
            self.replaces = true;
        }
        // The event cache moves an event it receives again to the end.
        self.recent.retain(|known| known.event_id != fact.event_id);
        self.recent.push(fact);
        if self.recent.len() > RECENT_ACTIVITY_LIMIT {
            self.recent.remove(0);
        }
    }

    fn withdraw(&mut self, event_id: OwnedEventId) {
        self.recent.retain(|fact| fact.event_id != event_id);
        if self.withdrawn.contains(&event_id) {
            return;
        }
        self.withdrawn.push(event_id);
        if self.withdrawn.len() > WITHDRAWN_LIMIT {
            self.withdrawn.remove(0);
            self.overflowed = true;
        }
    }
}

/// The event a redaction withdraws. Servers send the target at the top level,
/// in the content, or both, depending on the room version.
fn redacted_event_id(event: &TimelineEvent) -> Option<OwnedEventId> {
    #[derive(serde::Deserialize)]
    struct Content {
        redacts: Option<OwnedEventId>,
    }

    if matrix_timeline_event_type(event).as_deref() != Some("m.room.redaction") {
        return None;
    }
    event
        .raw()
        .get_field::<OwnedEventId>("redacts")
        .ok()
        .flatten()
        .or_else(|| {
            event
                .raw()
                .get_field::<Content>("content")
                .ok()
                .flatten()?
                .redacts
        })
}

/// How much a summary knows about the newest conversation event of its room.
///
/// Only [`Self::Unresolved`] and [`Self::Failed`] ask for a read. The others
/// are answers: asking again at the same boundary cannot give a new one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ActivityKnowledge {
    /// Nothing says what the newest event is.
    #[default]
    Unresolved,
    /// The newest event is the last one remembered.
    Known,
    /// The whole history is stored and has no conversation event.
    ProvenEmpty,
    /// The events below the last gap are unknown.
    Gap,
    /// The newest stored chunks have no conversation event.
    Limit,
    /// The store could not answer. The next change of the room asks again.
    Failed,
}

/// The remembered activity of one cached room.
#[derive(Default)]
pub(super) struct ActivitySummary {
    recent: RecentActivity,
    knowledge: ActivityKnowledge,
    /// Events decrypted late before the sync that brought them was seen here.
    decrypted_early: Vec<OwnedEventId>,
}

impl ActivitySummary {
    pub(super) fn knowledge(&self) -> ActivityKnowledge {
        self.knowledge
    }

    pub(super) fn newest(&self) -> Option<MatrixConversationActivity> {
        self.recent.recent.last().map(|fact| fact.activity)
    }

    pub(super) fn is_withdrawn(&self, event_id: &str) -> bool {
        self.recent
            .withdrawn
            .iter()
            .any(|withdrawn| withdrawn == event_id)
    }

    /// Follow what syncs brought.
    pub(super) fn apply(&mut self, later: &RecentActivity) {
        let had_activity = !self.recent.recent.is_empty();
        self.recent.append(later);
        // Here the oldest redactions were applied long ago.
        self.recent.overflowed = false;
        self.recent.replaces = false;
        let has_activity = !self.recent.recent.is_empty();
        if later.overflowed {
            self.knowledge = ActivityKnowledge::Unresolved;
        } else if has_activity && !later.recent.is_empty() {
            self.knowledge = ActivityKnowledge::Known;
        } else if !has_activity && (had_activity || !later.recent.is_empty()) {
            self.knowledge = ActivityKnowledge::Unresolved;
        } else if later.gap
            && matches!(
                self.knowledge,
                ActivityKnowledge::ProvenEmpty | ActivityKnowledge::Limit
            )
        {
            self.knowledge = ActivityKnowledge::Gap;
        }
        let early = std::mem::take(&mut self.decrypted_early);
        self.decrypted(&early);
    }

    /// The observer missed syncs: any event may have come or gone.
    pub(super) fn distrust(&mut self) {
        self.recent.gap = true;
        self.knowledge = ActivityKnowledge::Unresolved;
    }

    /// The SDK decrypted these events of the room late. One that was counted
    /// as an unreadable message may be an edit or a reaction.
    pub(super) fn decrypted(&mut self, event_ids: &[OwnedEventId]) {
        for event_id in event_ids {
            match self
                .recent
                .recent
                .iter_mut()
                .find(|fact| fact.event_id == *event_id)
            {
                Some(fact) if fact.is_undecrypted() => {
                    fact.standing = Standing::Doubtful;
                    self.knowledge = ActivityKnowledge::Unresolved;
                }
                Some(_) => {}
                None => {
                    self.decrypted_early.push(event_id.clone());
                    if self.decrypted_early.len() > WITHDRAWN_LIMIT {
                        self.decrypted_early.remove(0);
                    }
                }
            }
        }
    }

    /// Reports about late decryption were lost.
    pub(super) fn decryption_reports_lost(&mut self) {
        for fact in &mut self.recent.recent {
            if fact.is_undecrypted() {
                fact.standing = Standing::Doubtful;
                self.knowledge = ActivityKnowledge::Unresolved;
            }
        }
    }

    /// The SDK's latest event was `previous` and is now `latest`, or nothing.
    ///
    /// A redaction in a missed sync, a refresh of the live tail and a
    /// back-pagination change the history without a sync telling it here. The
    /// remembered events that the SDK has left for an older one are then no
    /// longer in the history, and must not stay: no later sync would take them
    /// away. Those after `previous` stay, as the SDK may not have seen them.
    pub(super) fn latest_event_moved(
        &mut self,
        previous: &str,
        latest: Option<LatestRemoteEvent<'_>>,
    ) {
        let position = |event_id: &str| {
            self.recent
                .recent
                .iter()
                .position(|fact| fact.event_id == event_id)
        };
        let Some(left) = position(previous) else {
            return;
        };
        let now = latest.as_ref().and_then(|latest| position(latest.event_id));
        let gone = match latest {
            None => 0..=left,
            // The SDK has yet to apply a redaction that is known here.
            Some(latest) if self.is_withdrawn(latest.event_id) => return,
            Some(latest) => match now {
                Some(now) if latest.is_conversation && left <= now => return,
                Some(now) if latest.is_conversation => now + 1..=left,
                // Redacted in place, or decrypted and no conversation.
                Some(now) => now..=left.max(now),
                // Syncs bring every conversation event here, but of the others,
                // such as stickers, nothing is kept. An older one means that
                // the SDK went back.
                None if !latest.is_conversation
                    && latest.timestamp_ms >= self.recent.recent[left].activity.timestamp_ms =>
                {
                    return;
                }
                None => 0..=left,
            },
        };
        let mut index = 0;
        self.recent.recent.retain_mut(|fact| {
            let at = index;
            index += 1;
            if at > *gone.end() {
                if fact.standing == Standing::Told {
                    fact.standing = Standing::Later;
                }
            } else if gone.contains(&at) {
                // The SDK passes over what it cannot read, so its move says
                // nothing about such an event between the two.
                if at == left || Some(at) == now || !fact.is_undecrypted() {
                    return false;
                }
                fact.standing = Standing::Doubtful;
            }
            true
        });
        self.knowledge = ActivityKnowledge::Unresolved;
    }

    /// The newest event up to a time that the SDK can take as the latest one.
    pub(super) fn newest_readable_until(&self, timestamp_ms: u64) -> Option<&EventId> {
        self.recent
            .recent
            .iter()
            .rev()
            .find(|fact| !fact.is_undecrypted() && fact.activity.timestamp_ms <= timestamp_ms)
            .map(|fact| &*fact.event_id)
    }

    /// The SDK computed another latest event, so the stored history changed.
    pub(super) fn history_changed(&mut self, latest_event_gone: bool) {
        if latest_event_gone
            || (self.recent.recent.is_empty() && self.knowledge != ActivityKnowledge::Known)
        {
            self.knowledge = ActivityKnowledge::Unresolved;
        }
    }

    /// Take the answer from an event that is known to be the newest one.
    pub(super) fn resolve_with(&mut self, fact: ActivityFact) {
        let mut later = std::mem::take(&mut self.recent.recent);
        if std::mem::take(&mut self.recent.gap) {
            later.clear();
        }
        let recent = &mut self.recent.recent;
        match later
            .iter()
            .position(|known| known.event_id == fact.event_id)
        {
            // The event cache has not stored the later ones yet, except those
            // that the answer refutes.
            Some(index) => {
                recent.extend(later.drain(..=index).take(index));
                later.retain(|later| later.standing != Standing::Doubtful);
            }
            None => later.retain(|later| later.standing == Standing::Later),
        }
        recent.push(fact);
        recent.append(&mut later);
        for fact in recent.iter_mut() {
            if fact.standing == Standing::Later {
                fact.standing = Standing::Told;
            }
        }
        let excess = recent.len().saturating_sub(RECENT_ACTIVITY_LIMIT);
        recent.drain(..excess);
        self.knowledge = ActivityKnowledge::Known;
    }

    /// Read the newest stored conversation event, within a fixed number of
    /// chunks. Nothing becomes resident.
    pub(super) async fn resolve_from_history(&mut self, room: &matrix_sdk::Room) {
        let answer = read_newest_activity(room, &self.recent.withdrawn).await;
        self.resolve(answer);
    }

    fn resolve(&mut self, answer: Option<RFindMapOutcome<ActivityFact>>) {
        match answer {
            Some(RFindMapOutcome::Found(fact)) => self.resolve_with(fact),
            Some(RFindMapOutcome::ReachedStart) => {
                let recent = &mut self.recent.recent;
                if std::mem::take(&mut self.recent.gap) {
                    recent.clear();
                }
                // The event cache has not stored the later ones yet.
                recent.retain(|fact| fact.standing == Standing::Later);
                for fact in recent.iter_mut() {
                    fact.standing = Standing::Told;
                }
                self.knowledge = if recent.is_empty() {
                    ActivityKnowledge::ProvenEmpty
                } else {
                    ActivityKnowledge::Known
                };
            }
            Some(RFindMapOutcome::ReachedGap) => {
                self.forget_doubtful();
                self.knowledge = ActivityKnowledge::Gap;
            }
            Some(RFindMapOutcome::ReachedLimit) => {
                self.forget_doubtful();
                self.knowledge = ActivityKnowledge::Limit;
            }
            None => self.knowledge = ActivityKnowledge::Failed,
        }
    }

    /// The walk saw everything above its end, so an event in doubt is not there.
    /// What syncs told before may be below, and is still a lower bound.
    fn forget_doubtful(&mut self) {
        self.recent
            .recent
            .retain(|fact| fact.standing != Standing::Doubtful);
    }

    /// Heap bytes this summary retains.
    pub(super) fn heap_bytes(&self) -> usize {
        let ids = self
            .recent
            .withdrawn
            .iter()
            .chain(&self.decrypted_early)
            .map(|event_id| size_of::<OwnedEventId>() + event_id.as_str().len());
        let facts = self
            .recent
            .recent
            .iter()
            .map(|fact| size_of::<ActivityFact>() + fact.event_id.as_str().len());
        ids.chain(facts).sum()
    }
}

/// `None` is an error: the store could not say anything.
pub(super) async fn read_newest_activity(
    room: &matrix_sdk::Room,
    withdrawn: &[OwnedEventId],
) -> Option<RFindMapOutcome<ActivityFact>> {
    let client = room.client();
    let (event_cache, _drop_handles) = client.event_cache()?.room(room.room_id()).await.ok()?;
    // #2614: an unloaded room keeps nothing in memory; read its persisted
    // tail transiently (a bounded number of stored chunks, never resident).
    event_cache
        .rfind_map_event_until_gap_by(CACHED_ACTIVITY_MAX_STORED_CHUNKS, |event| {
            let fact = ActivityFact::from_event(event)?;
            let event_id: &EventId = &fact.event_id;
            (!withdrawn.iter().any(|withdrawn| withdrawn == event_id)).then_some(fact)
        })
        .await
        .ok()
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
