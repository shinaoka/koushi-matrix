//! #2780: the AppActor side of the local message-indexing policy.
//!
//! Two facts are owned here, and neither may ever block the AppActor loop:
//!
//! - **Whether the account's room preferences are loaded.** The effective
//!   policy is derived from them, so a failed load is not an empty policy. Until
//!   a load succeeds, crawler notifications are marked unresolved and the
//!   AccountActor keeps every index writer held (fail closed). A later room-list
//!   update, or the settings command, retries the load.
//! - **Which settings commands wait for their fence.** A command is committed to
//!   the state (published and persisted) only after the SDK worker and the
//!   crawler have settled under a policy that already includes it. The fence
//!   travels the ordered crawler lane without waiting for mailbox capacity, and
//!   its answer is a branch of the run loop. The AppActor is the only consumer
//!   of the actors' action queue, so awaiting the answer inside a command could
//!   deadlock with an actor that waits for room in that queue.
//!
//! While a command waits, every policy sent to the AccountActor is the union of
//! the rooms disabled now and after each waiting command. A room is therefore
//! disabled at least as early, and enabled no earlier, than the state says.

use std::collections::{BTreeSet, VecDeque};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticLevel, record};
use koushi_protocol::SessionKeyId;
use koushi_protocol::event::CoreEvent;
use koushi_protocol::failure::CoreFailure;
use koushi_protocol::ids::RequestId;
use koushi_state::{AppAction, AppEffect, LocalIndexingOverride};
use tokio::sync::oneshot;

use super::deferred_dispatch::{CrawlerDispatch, CrawlerRooms};
use super::{AppActor, room_preferences_session_key};
use crate::executor;

/// One admitted settings command waiting for its fence.
struct PendingIndexingOverride {
    request_id: RequestId,
    session_key: SessionKeyId,
    room_id: String,
    preference: Option<LocalIndexingOverride>,
}

/// A crawler notification produced before the preferences were loaded.
struct WaitingCrawlerRooms {
    session_key: Option<SessionKeyId>,
    rooms: CrawlerRooms,
}

#[derive(Default)]
pub(super) struct IndexingPolicyOwner {
    /// The session whose preferences the state holds.
    loaded_for: Option<SessionKeyId>,
    /// The session whose last load failed. Its policy stays unresolved.
    failed_for: Option<SessionKeyId>,
    /// Whether something asked for the preferences since that failure. Bounds the
    /// retries to room-list updates and settings commands.
    retry_load: bool,
    waiting_rooms: Option<WaitingCrawlerRooms>,
    pending: VecDeque<PendingIndexingOverride>,
    /// The answer to the fence of the first pending command.
    fence: Option<oneshot::Receiver<()>>,
}

/// Wait for the fence in flight; never resolves without one.
pub(super) async fn indexing_fence_settled(
    fence: &mut Option<oneshot::Receiver<()>>,
) -> Result<(), oneshot::error::RecvError> {
    match fence.as_mut() {
        Some(fence) => fence.await,
        None => std::future::pending().await,
    }
}

impl IndexingPolicyOwner {
    /// A fixture whose state already holds this session's preferences.
    #[cfg(test)]
    pub(super) fn loaded_for_test(session_key: SessionKeyId) -> Self {
        Self {
            loaded_for: Some(session_key),
            ..Self::default()
        }
    }

    pub(super) fn fence_mut(&mut self) -> &mut Option<oneshot::Receiver<()>> {
        &mut self.fence
    }
}

impl AppActor {
    fn room_preferences_are_loaded(&self) -> bool {
        self.indexing_policy.loaded_for.is_some()
            && self.indexing_policy.loaded_for == room_preferences_session_key(&self.state)
    }

    /// Load the current session's room preferences once. Returns whether the
    /// state changed.
    pub(super) async fn load_room_preferences_for_current_session(&mut self) -> bool {
        let Some(key_id) = room_preferences_session_key(&self.state) else {
            self.indexing_policy.loaded_for = None;
            self.indexing_policy.failed_for = None;
            self.indexing_policy.waiting_rooms = None;
            return false;
        };
        if self.indexing_policy.loaded_for.as_ref() == Some(&key_id) {
            return false;
        }
        let failed_before = self.indexing_policy.failed_for.as_ref() == Some(&key_id);
        if failed_before && !self.indexing_policy.retry_load {
            return false;
        }
        self.indexing_policy.retry_load = false;
        self.indexing_policy.loaded_for = None;

        let store = self.composer_draft_store_actor.clone();
        let load_key_id = key_id.clone();
        let loaded =
            executor::spawn_blocking(move || store.load_room_preferences(&load_key_id)).await;
        let Ok(Ok(preferences)) = loaded else {
            // Not an empty policy: the rooms the user excluded are unknown.
            record(DiagnosticEvent::new(
                DiagnosticLevel::Warn,
                "core.room_preferences",
                "load_failed",
            ));
            self.indexing_policy.failed_for = Some(key_id);
            if !failed_before && let Some(rooms) = self.waiting_crawler_rooms() {
                self.dispatch_crawler(CrawlerDispatch::Notify(rooms));
            }
            return false;
        };
        self.indexing_policy.failed_for = None;
        self.indexing_policy.loaded_for = Some(key_id);
        let waiting = self.waiting_crawler_rooms();
        self.indexing_policy.waiting_rooms = None;
        let effects = koushi_state::reduce(
            &mut self.state,
            AppAction::RoomPreferencesLoaded { preferences },
        );
        let notified = effects
            .iter()
            .any(|effect| matches!(effect, AppEffect::NotifySearchCrawlerRoomsAvailable { .. }));
        self.handle_ui_event_effects(&effects).await;
        if !notified && let Some(rooms) = waiting {
            self.dispatch_crawler_rooms(rooms);
        }
        true
    }

    /// The notification held back for this session, if any.
    fn waiting_crawler_rooms(&self) -> Option<CrawlerRooms> {
        let waiting = self.indexing_policy.waiting_rooms.as_ref()?;
        (waiting.session_key == room_preferences_session_key(&self.state))
            .then(|| waiting.rooms.clone())
    }

    /// Whether the preferences file must be left alone because it could not be
    /// read. Writing the state over it would drop every stored choice and enable
    /// indexing for the excluded rooms at the next start.
    pub(super) fn room_preferences_are_unreadable(&self) -> bool {
        self.indexing_policy.failed_for.is_some()
            && self.indexing_policy.failed_for == room_preferences_session_key(&self.state)
    }

    /// Send room availability with the policy that applies to it now.
    pub(super) fn dispatch_crawler_rooms(&mut self, mut rooms: CrawlerRooms) {
        if self.room_preferences_are_loaded() {
            rooms.disabled_room_ids = self.disabled_rooms_while_pending();
            rooms.policy_resolved = true;
            self.indexing_policy.waiting_rooms = None;
            self.dispatch_crawler(CrawlerDispatch::Notify(rooms));
            return;
        }
        rooms.policy_resolved = false;
        self.indexing_policy.waiting_rooms = Some(WaitingCrawlerRooms {
            session_key: room_preferences_session_key(&self.state),
            rooms: rooms.clone(),
        });
        if self.room_preferences_are_unreadable() {
            self.indexing_policy.retry_load = true;
            self.dispatch_crawler(CrawlerDispatch::Notify(rooms));
        }
        // Otherwise the load that follows this batch sends it, resolved or held.
    }

    /// Rooms disabled now or by any waiting command.
    fn disabled_rooms_while_pending(&self) -> BTreeSet<String> {
        koushi_state::disabled_indexing_rooms_while_pending(
            &self.state,
            self.indexing_policy
                .pending
                .iter()
                .map(|pending| (pending.room_id.as_str(), pending.preference)),
        )
    }

    /// Admit a settings command. It is committed when its fence settles.
    pub(super) async fn request_room_indexing_override(
        &mut self,
        request_id: RequestId,
        room_id: String,
        preference: Option<LocalIndexingOverride>,
    ) -> bool {
        self.indexing_policy.retry_load = true;
        let state_changed = self.load_room_preferences_for_current_session().await;
        let session_key = room_preferences_session_key(&self.state);
        let Some(session_key) = session_key.filter(|_| self.room_preferences_are_loaded()) else {
            // The other stored choices are unknown, so this one cannot be saved
            // with them or resolved against them.
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::StoreUnavailable,
            });
            return state_changed;
        };
        self.indexing_policy
            .pending
            .push_back(PendingIndexingOverride {
                request_id,
                session_key,
                room_id,
                preference,
            });
        self.start_next_indexing_fence();
        state_changed
    }

    fn start_next_indexing_fence(&mut self) {
        if self.indexing_policy.fence.is_some() || self.indexing_policy.pending.is_empty() {
            return;
        }
        let (response, fence) = oneshot::channel();
        let disabled_room_ids = self.disabled_rooms_while_pending();
        self.dispatch_crawler(CrawlerDispatch::Policy {
            disabled_room_ids,
            response,
        });
        self.indexing_policy.fence = Some(fence);
    }

    /// Commit the command whose fence settled. Returns whether the state changed.
    pub(super) async fn settle_indexing_fence(
        &mut self,
        settled: Result<(), oneshot::error::RecvError>,
    ) -> bool {
        self.indexing_policy.fence = None;
        let mut state_changed = false;
        if let Some(pending) = self.indexing_policy.pending.pop_front() {
            if settled.is_ok()
                && room_preferences_session_key(&self.state).as_ref() == Some(&pending.session_key)
            {
                state_changed = self.commit_indexing_override(pending).await;
            } else {
                // The session, or the actor that owned the fence, is gone.
                self.emit(CoreEvent::OperationFailed {
                    request_id: pending.request_id,
                    failure: CoreFailure::SessionRequired,
                });
            }
        }
        self.start_next_indexing_fence();
        state_changed
    }

    async fn commit_indexing_override(&mut self, pending: PendingIndexingOverride) -> bool {
        let request_id = pending.request_id;
        let effects = Box::pin(self.reduce_app_action(AppAction::RoomIndexingOverrideSet {
            request_id: request_id.sequence,
            room_id: pending.room_id,
            preference: pending.preference,
        }))
        .await;
        if effects.is_empty() {
            return false;
        }
        Box::pin(self.handle_app_effects(request_id, effects)).await;
        true
    }

    /// Shutdown is an ordered barrier: commands admitted before it are saved.
    /// Their fence is moot, because every index writer stops with the runtime
    /// and the next start applies the saved policy first.
    pub(super) async fn commit_pending_indexing_overrides_for_shutdown(&mut self) {
        self.indexing_policy.fence = None;
        let session_key = room_preferences_session_key(&self.state);
        while let Some(pending) = self.indexing_policy.pending.pop_front() {
            if session_key.as_ref() == Some(&pending.session_key) {
                self.commit_indexing_override(pending).await;
            }
        }
    }
}
