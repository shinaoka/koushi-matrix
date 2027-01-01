#![recursion_limit = "256"]

//! Koushi core runtime.
//!
//! The only production runtime owner: actor lifecycle, command routing,
//! event emission, SDK session handles, background tasks, and AppState
//! projection live here, behind the `CoreCommand`/`CoreEvent` boundary.
//!
//! Normative architecture: `docs/architecture/overview.md`.
//! Migration spec: `docs/superpowers/specs/2026-06-12-headless-core-runtime-design.md`.

pub mod account;
pub mod account_runtime_manager;
pub mod attention_delivery;

/// Inter-actor command/message inboxes (AppActor -> AccountActor ->
/// Room/Timeline actors). Sized so that forwarding a command under heavy sync
/// does not block the forwarding actor's loop.
pub(crate) const ACTOR_MESSAGE_QUEUE_CAPACITY: usize = 1024;
pub(crate) mod account_work;
mod activity_resolution;
mod causal_projection;
mod command_policy;
pub mod composer_draft_lifecycle;
pub mod diagnostic_report;
mod direct_message_classification;
pub mod direct_operations;
pub mod display_demand;
pub mod display_demand_service;
pub mod display_task_places;
mod event_projection;
pub mod executor;
pub mod gif_provider;
pub mod link_preview;
mod live_catchup;
mod live_tail_freshness;
pub mod local_upload;
#[cfg(any(test, feature = "test-hooks"))]
pub mod login_store_test_support;
pub mod media_download;
pub mod media_download_ref;
pub mod media_preparation;
pub mod media_save;
pub mod media_staging;
pub(crate) mod mention_candidates;
pub mod mention_feed;
pub mod native_artifact;
pub mod native_image_decoder;
pub mod notification_delivery;
pub(crate) mod read_state;
pub mod renderable_thumbnail;
mod report;
pub mod room;
pub mod room_event_view;
pub mod room_history_export;
mod room_key_receive;
pub(crate) mod room_profile;
#[cfg(any(test, feature = "test-hooks"))]
pub mod room_subscription_residency_test_support;
pub mod runtime;
pub(crate) mod scheduled_send;
pub mod search;
pub(crate) mod search_crawler;
mod send_diagnostics;
pub mod session_check_diagnostics;
pub mod settings;
mod sliding_sync_diagnostics;
pub(crate) mod startup_trace;
pub mod store;
pub mod sync;
#[cfg(any(test, feature = "test-hooks"))]
pub mod sync_test_support;
#[cfg(any(test, feature = "test-hooks"))]
mod test_isolation;
pub mod text_preview;
pub mod threads_list;
mod time;
pub mod timeline;
pub(crate) mod unread_trace;
mod view_budget;
mod view_scope_lifecycle;
#[cfg(test)]
mod wiremock_test_support;

pub use command_policy::CoreCommandPolicy;
pub use direct_message_classification::DirectAccountDataSource;
pub use direct_operations::{
    AssistantDraftFailure, AssistantDraftRequest, AttachmentFetchFailure, DirectEditOutcome,
    DirectMessageEdit, DirectMessageFailure, DirectMessageReaction, DirectMessageRequest,
    DirectMessageResponse, DirectMessageView, DirectReactionOutcome, DirectRedactOutcome,
    DirectRetryKey, DirectThreadPaneOutcome, DirectThreadReplyOutcome, FetchedAttachment,
    RoomMessagesFailure, StagedAssistantDraft,
};
// #2899: pure projections live in their own crate; the original paths stay valid.
pub use koushi_core_projection::state_delta;
pub use koushi_protocol::command::*;
pub use koushi_protocol::event::*;
pub use koushi_protocol::failure::*;
pub use koushi_protocol::ids::*;
pub use koushi_protocol::state_update::*;
pub use koushi_state::MediaTransferProgress;
pub use media_save::{
    MediaSaveError, MediaSaveFilesystem, MediaSaveIoError, MediaSaveKind, MediaSaveNameFacts,
    default_media_save_filename, default_media_save_path, safe_media_save_filename,
    save_downloaded_media,
};
pub use native_artifact::{
    NativeArtifactError, NativeArtifactKind, NativeArtifactPort, NativeArtifactRegistry,
};
pub use native_image_decoder::{NativeImageDecodeError, NativeStillImageDecoder};
pub use runtime::{
    COMMAND_INBOX_CAPACITY, CommandSubmitError, CoreCommandHandle, CoreConnection, CoreRuntime,
    CoreShutdownError, EVENT_QUEUE_CAPACITY, EventNavigationError, EventStreamLag,
    OutcomeCorrelation, ReaderSubscription, ReaderSubscriptionCloser, ReaderSubscriptionControl,
    RequestOutcome, RequestOutcomeError, RequestOutcomeExpectation, RoomOperationKind,
    SelectRoomError,
};
pub use sliding_sync_diagnostics::{
    DiagnosticAgeBucket, SlidingSyncDiagnostics, SlidingSyncDiagnosticsSnapshot,
    SlidingSyncDiscoveryDiagnostic, SlidingSyncDiscoverySource, SlidingSyncDiscoveryState,
    SlidingSyncEngine, SlidingSyncFailureDiagnostic, SlidingSyncFailureKind,
    SlidingSyncFailureOrigin, SlidingSyncFailureRetryability, SlidingSyncFailureStage,
    SlidingSyncFailureVariant, SlidingSyncHttpErrorSource, SlidingSyncHttpStatus,
    SlidingSyncHttpStatusClass, SlidingSyncLifecycle, SlidingSyncMatrixErrorKind,
    SlidingSyncProvisionalHandoffBucket, SlidingSyncRequestSchema, SlidingSyncSdkVersion,
    SyncDiagnosticsOwner,
};
pub use state_delta::build_state_delta;

/// Effective media-prefetch admission bound for QA in-flight expectations.
#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub use account_work::MEDIA_PREFETCH_INFLIGHT_LIMIT;

#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub fn project_timeline_event_for_qa(
    event: &mut koushi_protocol::TimelineEvent,
    state: &koushi_state::AppState,
) {
    event_projection::project_timeline_event_display_labels(event, state);
}

pub mod direct_activity;

mod navigation_diagnostics;

pub mod session_access_token;

pub use navigation_diagnostics::NavigationOperation;
