//! TimelineActor: per-`TimelineKey` subscription, diff relay, pagination,
//! send/edit/redact.
//!
//! ## Ownership
//! One `TimelineActor` per `TimelineKey`, owned by `AccountActor` in a
//! `HashMap<TimelineKey, TimelineActorHandle>`. `Unsubscribe` removes and drops
//! the entry — the runtime never leaks timeline state (Async rule 7).
//!
//! ## Generations & overflow protocol (canon pre-resolved decision B)
//! The relay task holds an `mpsc::Sender<DiffBatch>` of capacity 128
//! (`TIMELINE_DIFF_QUEUE_CAPACITY`). On `try_send` overflow:
//!   1. Stop forwarding diffs for the current generation.
//!   2. Bump `TimelineGeneration` (stored in `Arc<AtomicU64>`).
//!   3. Emit `ResyncRequired { reason: QueueOverflow }`.
//!   4. Emit a fresh `InitialItems` with the new generation from the current
//!      SDK timeline snapshot.
//!
//! ## Batch IDs (canon pre-resolved decision C)
//! Monotonic per generation starting at 0; the relay task increments
//! `next_batch_id` before emitting each `ItemsUpdated`.
//!
//! ## Transaction ID mapping (canon pre-resolved decision D)
//! The stable timeline manager registers each client transaction/request before
//! enqueue. Its supervised worker binds that registration to the SDK transaction
//! returned by `Timeline::send`/the attachment SendHandle. The sole session-global
//! send-queue observer then correlates exact SDK terminals and emits manager-owned
//! reducer/completion handoffs. Replaceable actor-local room observers use SDK
//! transaction IDs only for presentation state.
//!
//! ## Pagination
//! `Timeline::paginate_backwards(n)` returns `Ok(true)` when the start of
//! history is reached (EndReached), `Ok(false)` when more history exists, and
//! `Err(_)` on failure. We emit:
//!   Idle → Paginating → (EndReached | Idle | Failed)
//! Forward pagination is only allowed on Focused timelines (Async rule 5).
//!
//! ## Thread/Focused support
//! The vendored SDK supports `TimelineFocus::Thread` and `TimelineFocus::Event`
//! (`::Focused`). Both are implemented. paginate_forwards is valid on Focused
//! (SDK: returns Ok(true) for Live focus, actually does work for Event focus).
//!
//! ## SDK handle lifecycle
//! The `Arc<matrix_sdk_ui::Timeline>` is held by the relay task. Dropping the
//! relay task's sender (on Unsubscribe or AccountActor shutdown) cancels the
//! relay task, which drops the Timeline handle — cancelling its background tasks.
//!
//! ## Security
//! Message bodies appear in `TimelineItem.body` (visible UI state per canon)

pub(crate) mod activity_index;
mod actor;
mod batch_delta;
mod cold_room;
pub(crate) mod composer;
mod composer_preview;
pub use composer_preview::{
    render_composer_preview, render_composer_preview_for_state, render_composer_preview_with_packs,
};
mod diagnostics;
mod direct_attachment;
mod direct_message;
mod direct_room_messages;
mod display_projection;
mod focused_build;
mod focused_live_tail;
mod gap_repair;
mod history_cap;
pub(crate) mod html_sanitize;
mod markdown_document;
pub use markdown_document::{
    MARKDOWN_QUOTE_MAX_CHARS, MarkdownDiffHunk, MarkdownDiffLine, MarkdownDiffLineKind,
    MarkdownDocumentBlock, MarkdownDocumentDiff, RenderedMarkdownDocument, diff_markdown_documents,
    format_markdown_block_quote, normalize_markdown_quote_text, render_markdown_document,
    render_markdown_document_model,
};
mod item_projection;
mod manager;
mod media;
mod media_browser;
pub(crate) mod media_cache_budget;
pub use media_browser::MEDIA_BROWSER_START_SETTLE_TIMEOUT;
pub use media_cache_budget::{
    MEDIA_CACHE_LEASE_MAX_AGE, MEDIA_CACHE_LEASE_MAX_COUNT, MEDIA_CACHE_LEASE_RENEW_INTERVAL,
    MediaCacheLeaseError, MediaDownloadCacheStats, cache_stats as media_download_cache_stats,
    release_media_cache_lease, release_media_cache_lease_for_session,
    release_media_cache_leases_for_session, renew_media_cache_lease, retire_media_cache_session,
    try_acquire_media_cache_lease,
};
mod mutation;
pub(crate) use direct_attachment::{AttachmentFailure, fetch_attachment};
pub(crate) use direct_message::{latest_valid_edit_matching, run_direct_message_action};
pub(crate) use direct_room_messages::read_room_messages;
pub(crate) use media_cache_budget::MediaCachePin;
#[cfg(test)]
pub(crate) use media_cache_budget::{
    is_pinned, lease_registry_test_guard, lease_registry_test_guard_async, live_lease_count,
};
pub(crate) use media_cache_budget::{renew_media_cache_lease_at, try_acquire_media_cache_lease_at};
mod navigation;
mod outbound_send;
mod payload_diagnostics;
mod preview_formulas;
mod preview_projection;
pub use preview_formulas::preview_formulas;
mod read_state;
mod receipt_endpoints;
pub(crate) use receipt_endpoints::{RawReceiptWindow, ReaderAvatarResource, ResolvedReceiptWindow};
mod receipt_index;
mod recovery_model;
mod relay;
mod reply_quote_hydration;
mod residency;
mod room_history_budget;
mod room_key_recovery;
mod room_spawn;
mod sender_device_advisories;
#[cfg(test)]
mod test_support;
mod thread_projection;
mod typing;

pub(crate) use diagnostics::record_thread_summary_reconciliation;

/// The room's `m.fully_read` marker, read from room account data.
pub(crate) async fn room_fully_read_event_id(room: &matrix_sdk::Room) -> Option<String> {
    use matrix_sdk::ruma::events::fully_read::FullyReadEventContent;

    room.account_data_static::<FullyReadEventContent>()
        .await
        .ok()
        .flatten()?
        .deserialize()
        .ok()
        .map(|event| event.content.event_id.to_string())
}

#[cfg(test)]
pub(crate) use focused_build::FOCUSED_TIMELINE_BUILD_TIMEOUT;
#[cfg(test)]
pub(crate) use focused_build::gated_manager::{
    GatedFocusedBuildManager, spawn_gated_focused_build_manager,
};
pub use item_projection::sdk_item_to_timeline_item;
/// #1110: the single authoritative row-visibility policy, shared by the
/// timeline actor's projection and the consumer export.
pub(crate) use item_projection::timeline_item_is_hidden;
pub(crate) use item_projection::{
    mention_marked_message_preview, message_preview_from_mention_facts, raw_content_formatted_body,
    raw_content_spoiler_preview, spoiler_masked_preview,
};
pub(crate) use manager::TimelineMessage;
pub use manager::{
    TIMELINE_DIFF_QUEUE_CAPACITY, TimelineManagerActor, TimelineManagerHandle,
    TimelineResidencyDiagnostics,
};
pub(crate) use navigation::EVENT_NAVIGATION_TIMEOUT;
#[cfg(any(test, feature = "test-hooks"))]
pub use navigation::display_projection_reset_fallback_count;
pub(crate) use navigation::{
    FocusedProjectionCommitted, NavigationProjectionCleanup, NavigationProjectionDemand,
    NavigationProjectionIngress, NavigationProjectionIntent,
};
pub(crate) use payload_diagnostics::TimelineResidencySample;
pub use payload_diagnostics::{
    CachedChunksPayload, CoreProjectionPayload, EventPayload, RoomPayloadDiagnostics,
};
pub(crate) use read_state::{ReadPersistenceIngress, ReadPersistenceRequest};
pub(crate) use residency::{
    RoomMembershipTransition, RoomMembershipTransitionKind, RoomRemovalCause,
    TimelineSubscriptionResidencyHandle, TimelineSubscriptionResidencyPermit,
    VisibleRoomObservation,
};
#[cfg(test)]
pub(crate) use room_history_budget::AccountRoomHistory;
pub use room_history_budget::{RoomHistoryBudget, RoomHistoryBudgetDiagnostics};

#[cfg(test)]
#[path = "../tests/timeline_mutations/mod.rs"]
mod mutation_tests;
