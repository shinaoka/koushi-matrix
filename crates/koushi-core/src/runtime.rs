//! `CoreRuntime`, `CoreConnection`, and the `AppActor` loop.
//!
//! Channel topology (overview.md, Async rule 10):
//! - command inbox per runtime: bounded mpsc, capacity 256
//! - discrete core events per consumer: broadcast, capacity 16384; a lagged
//!   consumer observes `EventStreamLag` and resyncs from the snapshot watch
//! - state snapshots: latest-wins watch, coalesced to at most one
//!   `StateDelta` per processed command batch

mod activity;
mod avatar_diagnostics;
mod composer;
mod connection;
mod deferred_dispatch;
mod gif_picker;
mod navigation;
mod notification_delivery;
mod profile_display_diagnostics;
mod readers;
mod reducer_support;
pub mod request_outcome;
mod room_activity;
mod scheduled_send;
#[cfg(test)]
mod secure_backup_admission_tests;
mod space_order;

pub(crate) use crate::executor::AbortOnDrop;

pub use composer::COMPOSER_DRAFT_PERSIST_DEBOUNCE;
use composer::{
    ComposerAcceptanceIdentity, ComposerDraftLoadStatus, PendingComposerAcceptance,
    PendingComposerDraftPersist, composer_acceptance_identity_for_action,
    composer_acceptance_identity_for_timeline_command, composer_draft_acceptance_would_exhaust,
    composer_draft_account_matches, composer_draft_session_key,
    timeline_submission_revision_exhaustion,
};
use navigation::{
    EventNavigationPrepared, NavigationPersistenceStatus, NavigationReplacementRoomForCleanup,
    PendingEventNavigation, PendingFocusedNavigation, PendingNavigationPersist,
    cancel_replaced_room_timeline_link_previews_key, cancel_replaced_room_timeline_pagination_key,
    command_supersedes_event_navigation, effects_open_focused_timeline,
    navigation_replacement_room_for_cleanup, unsubscribe_replaced_timeline_key,
};
use scheduled_send::{scheduled_send_id, scheduled_send_session_key};

pub use crate::view_scope_lifecycle::ScopeError;
#[cfg(any(test, feature = "test-hooks"))]
pub use connection::CoreConnectionTestControl;
pub use connection::{
    CommandSubmitError, CoreCommandHandle, CoreConnection, EventNavigationError, EventStreamLag,
    ReaderSubscription, ReaderSubscriptionCloser, ReaderSubscriptionControl, SelectRoomError,
};
pub use koushi_protocol::state_update::CoreCommandAdmission;
pub use request_outcome::{
    OutcomeCorrelation, RequestOutcome, RequestOutcomeError, RequestOutcomeExpectation,
    RoomOperationKind,
};
use std::collections::{BTreeSet, HashMap};
use std::future;
use std::path::PathBuf;
#[cfg(any(test, feature = "test-hooks"))]
use std::sync::atomic::Ordering;
use std::sync::{Arc, atomic::AtomicU64};
#[cfg(test)]
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
#[cfg(any(test, feature = "test-hooks"))]
use koushi_state::ComposerDraftStore;
use koushi_state::{
    AccountManagementOperation, ActivityState, AppAction, AppEffect, AppSettingsValues, AppState,
    ComposerTarget, LoginAttemptId, ProfileUpdateRequest, RoomHistorySettings,
    ScheduledSendCapability, ScheduledSendHandle, ScheduledSendItem, SearchScope as AppSearchScope,
    SecureBackupSetupAdmission, SessionState, SettingsPatchScope, SpaceMembersCommandRejection,
    ThreadOpenIntent, ThreadPaneState, UiEvent, admit_space_member_cancellation,
    admit_space_member_invite, admit_space_member_role, admit_space_members_load, reduce,
};
#[cfg(test)]
use koushi_state::{NavigationState, OperationFailureKind};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::account::{AccountActorHandle, AccountMessage};
use crate::activity_resolution::ActivityResolutionRequest;
use crate::command_policy::{
    CoreCommandPolicy, admit_leave_space_command, native_artifact_for_account_command,
    native_artifact_for_command, search_scope_to_state, space_member_forward_failure_action,
    timeline_composer_account_fence,
};
use crate::composer_draft_lifecycle::{ComposerDraftCommandPermit, ComposerDraftLeaseRegistry};
use crate::direct_operations::{AttachmentFetchFailure, FetchedAttachment};
pub use activity::ACTIVITY_RECENT_MAX_ROWS;
use activity::{
    ActivityProjection, activity_tab_token, cap_activity_resolution_requests,
    guard_activity_resolution_completion, normalize_activity_resolution_action,
    record_activity_transition,
};
use koushi_protocol::command::{
    AccountCommand, AppCommand, CoreCommand, SearchCommand, SearchScope, SyncCommand,
    TimelineCommand,
};
use koushi_protocol::event::{
    ActivityEvent, CoreEvent, IntentNoOpReason, IntentOutcome, NativeAttentionEvent, TimelineEvent,
};
use koushi_protocol::state_update::VersionedAppStateSnapshot;

use crate::executor;
use crate::native_artifact::{NativeArtifactPort, RejectingNativeArtifactPort};
use crate::settings::SettingsStore;
use crate::state_delta::build_state_delta;
use crate::store::{StoreActor, session_key_id_from_info};
use koushi_protocol::failure::{CoreFailure, RoomFailureKind, TimelineFailureKind};
use koushi_protocol::ids::{
    AccountKey, RequestId, RuntimeConnectionId, TimelineGeneration, TimelineKey, TimelineKind,
};

pub const COMMAND_INBOX_CAPACITY: usize = 256;

/// Reply bound for the export-time diagnostic sampling (#1344 search
/// retention, #1394 timeline residency); a stalled read settles as unavailable
/// instead of holding the export.
const EXPORT_SAMPLE_REPLY_TIMEOUT_MS: u64 = 2_000;
/// Per-consumer broadcast capacity. On large accounts (100+ rooms) initial and
/// room-open sync bursts can emit thousands of `CoreEvent`s faster than a
/// consumer (the Tauri forwarder, or a transient command connection waiting for
/// a correlated event) drains them. `tokio::broadcast` silently drops the
/// overflowed messages for a lagged consumer, which previously dropped a room's
/// `InitialItems` (blank timeline) and `select_room`'s correlated event ("room
/// selection did not complete"). Sized to absorb a full large-account burst;
/// genuine lag still self-heals via `EventStreamLag` -> resync.
///
/// The ring pre-allocates one slot per capacity entry per account, so large
/// payloads must stay boxed out of the inline `CoreEvent` representation; see
/// `EVENT_QUEUE_SLOT_BUDGET_BYTES` below for the enforced bound (#1150).
pub const EVENT_QUEUE_CAPACITY: usize = 16384;

/// Event receivers the runtime holds for itself while it runs: the display
/// demand service (#2545) mirrors published timeline rows to validate demand.
pub(crate) const RUNTIME_INTERNAL_EVENT_RECEIVERS: usize = 1;
/// Byte budget for the per-account event-queue slots. `CoreEvent` must stay
/// compact enough that the always-allocated ring fits here; see the compile-time
/// assertion below. Retained heap payloads are NOT budgeted here: a lagging
/// consumer can still retain boxed `StateDelta`/timeline payloads, and bounding
/// those needs a separate admission policy (follow-up).
pub const EVENT_QUEUE_SLOT_BUDGET_BYTES: usize = 5 * 1024 * 1024;
/// Conservative per-slot overhead outside the event value. `tokio::broadcast`
/// stores `Mutex<Slot<T>>` (a reader count and a position alongside the value),
/// and rounds capacity up to a power of two, so `size_of::<T>()` alone
/// understates the ring.
const EVENT_QUEUE_SLOT_OVERHEAD_BYTES: usize = 32;
const _: () = assert!(
    EVENT_QUEUE_CAPACITY.next_power_of_two()
        * (std::mem::size_of::<CoreEvent>() + EVENT_QUEUE_SLOT_OVERHEAD_BYTES)
        <= EVENT_QUEUE_SLOT_BUDGET_BYTES,
    "CoreEvent no longer fits the per-account event-queue slot budget; box the new payload (#1150)"
);
/// AppActor action-projection inbox. Actors project a high volume of
/// `Vec<AppAction>` here during large-account (100+ room) sync. It MUST be large
/// enough that bursts never overflow.
///
/// Lane contract:
/// - user-intent commands use the reliable command lane (`send().await`) and
///   keep request-id correlation; they are never routed through a drop-on-full
///   path;
/// - foreground active-room work (timeline subscription, pagination, visible
///   avatars) may wait on bounded actor capacity but must not wait behind
///   background crawler availability;
/// - background work (search-crawler room availability, inactive enrichment,
///   non-visible media) is latest-wins / coalesced / drop-recoverable only.
///
/// The action queue remains large because actors project action bursts here
/// during large-account sync. The RoomActor delivers through `send().await`,
/// so a too-small queue backpressures it; a drop-on-full sender would lose
/// one-shot actions such as room-settings/member loads, which is the
/// large-account blank-timeline / unloaded-members bug class. Room and Space
/// selection never use this queue:
/// AppActor reduces them locally (#1060). See the async channel-capacity rule
/// in docs/policies/engineering-rules.md.
pub const ACTION_QUEUE_CAPACITY: usize = 16384;
const INTERNAL_RUNTIME_CONNECTION_ID: RuntimeConnectionId = RuntimeConnectionId(0);
// The desktop adapter dispatches requests across account runtimes by this ID.
static NEXT_RUNTIME_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);
macro_rules! trace_runtime_sync {
    ($stage:expr, [$($field:expr),* $(,)?], $($arg:tt)*) => {{
        let event = DiagnosticEvent::new(
            DiagnosticLevel::Debug,
            "core.runtime",
            $stage,
        )$(.field($field))*;
        record(event);
    }};
}

fn intent_outcome_token(outcome: &IntentOutcome) -> &'static str {
    match outcome {
        IntentOutcome::Committed => "committed",
        IntentOutcome::BenignNoOp(_) => "benign_no_op",
        IntentOutcome::FailedNoOp(_) => "failed_no_op",
    }
}

/// Diagnostic-only, private-data-free record of slow AppActor loop iterations.
/// A loop iteration that takes hundreds of ms (e.g. a full `self.state.clone()`
/// of a 100+ room account) starves the
/// command arm, which is why `select_room` can time out under large-account
/// sync. Logs the arm, items handled, explicit pre-state clone time, and total
/// time. Command turns do not clone state for measurement; their zero clone
/// field does not exclude publication copies from the total duration.
fn app_loop_trace(arm: &'static str, count: u32, clone_ms: u128, total: std::time::Duration) {
    let total_ms = total.as_millis();
    if total_ms < 100 {
        return;
    }
    record(
        DiagnosticEvent::new(DiagnosticLevel::Debug, "core.runtime", "app_loop")
            .field(DiagnosticField::token("arm", arm))
            .field(DiagnosticField::count("count", count as u64))
            .field(DiagnosticField::milliseconds("clone", clone_ms))
            .field(DiagnosticField::milliseconds("duration", total_ms)),
    );
}

fn record_space_member_command_rejection(
    trigger: &'static str,
    rejection: SpaceMembersCommandRejection,
) {
    let reason = match rejection {
        SpaceMembersCommandRejection::NoSelectedSpace => "no_selected_space",
        SpaceMembersCommandRejection::WrongSpace => "wrong_space",
        SpaceMembersCommandRejection::StaleGeneration => "stale_generation",
        SpaceMembersCommandRejection::InviteAlreadyInFlight => "invite_already_in_flight",
        SpaceMembersCommandRejection::CancellationAlreadyInFlight => {
            "cancellation_already_in_flight"
        }
        SpaceMembersCommandRejection::LoadBlockedByInvite => "load_blocked_by_invite",
        SpaceMembersCommandRejection::AlreadyJoined => "already_joined",
        SpaceMembersCommandRejection::AlreadyInvited => "already_invited",
        SpaceMembersCommandRejection::NotInvited => "not_invited",
        SpaceMembersCommandRejection::NotChildRoomOnly => "not_child_room_only",
        SpaceMembersCommandRejection::RoleUpdateAlreadyInFlight => "role_update_already_in_flight",
        SpaceMembersCommandRejection::RoleNotEditable => "role_not_editable",
        SpaceMembersCommandRejection::RoleTargetInvalid => "role_target_invalid",
        SpaceMembersCommandRejection::RoleOptionUnavailable => "role_option_unavailable",
        SpaceMembersCommandRejection::RoleRevisionMismatch => "role_revision_mismatch",
        SpaceMembersCommandRejection::RoleCurrentPowerMismatch => "role_current_power_mismatch",
        SpaceMembersCommandRejection::RoleConfirmationRequired => "role_confirmation_required",
        SpaceMembersCommandRejection::RoleSessionRequired => "role_session_required",
    };
    let outcome = match rejection {
        SpaceMembersCommandRejection::StaleGeneration => "stale_generation",
        SpaceMembersCommandRejection::InviteAlreadyInFlight
        | SpaceMembersCommandRejection::CancellationAlreadyInFlight
        | SpaceMembersCommandRejection::AlreadyJoined
        | SpaceMembersCommandRejection::AlreadyInvited
        | SpaceMembersCommandRejection::RoleUpdateAlreadyInFlight => "duplicate",
        SpaceMembersCommandRejection::NoSelectedSpace
        | SpaceMembersCommandRejection::WrongSpace
        | SpaceMembersCommandRejection::LoadBlockedByInvite
        | SpaceMembersCommandRejection::NotInvited
        | SpaceMembersCommandRejection::NotChildRoomOnly
        | SpaceMembersCommandRejection::RoleNotEditable
        | SpaceMembersCommandRejection::RoleTargetInvalid
        | SpaceMembersCommandRejection::RoleOptionUnavailable
        | SpaceMembersCommandRejection::RoleRevisionMismatch
        | SpaceMembersCommandRejection::RoleCurrentPowerMismatch
        | SpaceMembersCommandRejection::RoleConfirmationRequired
        | SpaceMembersCommandRejection::RoleSessionRequired => "rejected",
    };
    record(
        DiagnosticEvent::new(
            DiagnosticLevel::Debug,
            "core.space_members_projection",
            "command_rejected",
        )
        .field(DiagnosticField::token("trigger", trigger))
        .field(DiagnosticField::token("reason", reason))
        .field(DiagnosticField::token("outcome", outcome))
        .field(DiagnosticField::count("rejection_count", 1)),
    );
}

#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub enum CoreQaCommand {
    SetLocalDeviceBlacklisted {
        request_id: RequestId,
        target: koushi_state::VerificationTarget,
        room_id: String,
        acknowledged: oneshot::Sender<Result<(), ()>>,
    },
    RefreshDeviceKeysAndAssertKnown {
        request_id: RequestId,
        target: koushi_state::VerificationTarget,
        acknowledged: oneshot::Sender<Result<(), ()>>,
    },
    AssertInboundSessionsStartAtZero {
        request_id: RequestId,
        room_id: String,
        acknowledged: oneshot::Sender<Result<usize, ()>>,
    },
    SyncOnce {
        request_id: RequestId,
    },
}

#[expect(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would add an allocation per message and churn every construction and match site"
)]
enum CoreCommandEnvelope {
    ReaderPrepared(readers::ReaderPrepared),
    DirectSessionAccessToken {
        expected: koushi_state::SessionInfo,
        response: oneshot::Sender<
            Result<
                crate::session_access_token::SessionAccessToken,
                crate::session_access_token::SessionAccessTokenError,
            >,
        >,
    },
    ValidateSessionAccessToken {
        expected: koushi_state::SessionInfo,
        revision: u64,
        response: oneshot::Sender<bool>,
    },
    DirectRecentActivity {
        response: oneshot::Sender<
            Result<
                crate::direct_activity::RecentActivitySnapshot,
                crate::direct_activity::RecentActivityFailure,
            >,
        >,
    },
    #[cfg(test)]
    ResolveReceiptWindow {
        source: koushi_protocol::view::ReceiptSourceRef,
        window: crate::timeline::RawReceiptWindow,
        response: oneshot::Sender<
            Result<crate::timeline::ResolvedReceiptWindow, crate::view_scope_lifecycle::ScopeError>,
        >,
    },
    ReadReceiptWindow {
        source: koushi_protocol::view::ReceiptSourceRef,
        start: u64,
        limit: koushi_protocol::view::ReaderWindowLimit,
        response: oneshot::Sender<
            Result<crate::timeline::RawReceiptWindow, crate::view_scope_lifecycle::ScopeError>,
        >,
    },
    Public {
        command: CoreCommand,
        composer_permit: Option<ComposerDraftCommandPermit>,
        admission: Option<oneshot::Sender<CoreCommandAdmission>>,
    },
    #[cfg(any(test, feature = "test-hooks"))]
    Qa(CoreQaCommand),
    /// Test hook: drain already-queued actor action batches through the reducer
    /// and publish the resulting snapshot before acknowledging.
    #[cfg(any(test, feature = "test-hooks"))]
    FlushActorActionsForTesting(oneshot::Sender<()>),
    /// Export-time retention sample (#1344). Answered with the account's
    /// owner-side counters or `None`; the caller bounds the wait.
    RetentionDiagnostics(oneshot::Sender<Option<crate::search::AccountRetentionDiagnostics>>),
    /// Export-time resident-set sample (#1394). Answered with the account's
    /// resident timeline counts or `None`; the caller bounds the wait.
    TimelineResidencyDiagnostics(
        oneshot::Sender<Option<crate::timeline::TimelineResidencyDiagnostics>>,
    ),
    /// An attachment fetch for an out-of-band caller (#1524). Answered on the
    /// reply channel only; no timeline subscription or GUI event is produced.
    DirectAttachment {
        room_id: String,
        event_id: String,
        thumbnail: bool,
        response: oneshot::Sender<Result<FetchedAttachment, AttachmentFetchFailure>>,
    },
    /// A room timeline page for an out-of-band caller (#1530). Answered on the
    /// reply channel only; no timeline is mounted and no GUI event is produced.
    DirectRoomMessages {
        room_id: String,
        limit: u32,
        from: Option<String>,
        response: oneshot::Sender<
            Result<
                koushi_protocol::event::RoomMessagesPage,
                crate::direct_operations::RoomMessagesFailure,
            >,
        >,
    },
    /// One message read or action for an out-of-band caller (#1628). Answered
    /// on the reply channel only; no timeline actor, app action, or GUI event
    /// is produced.
    DirectMessageAction {
        request: crate::direct_operations::DirectMessageRequest,
        response: oneshot::Sender<
            Result<
                crate::direct_operations::DirectMessageResponse,
                crate::direct_operations::DirectMessageFailure,
            >,
        >,
    },
    /// An assistant draft for MCP `draft_message` (#1644). The one direct
    /// operation that reduces an app action: it writes only the target's draft
    /// and marker, and is answered on the reply channel.
    DirectComposerDraft {
        request_id: RequestId,
        request: crate::direct_operations::AssistantDraftRequest,
        response: oneshot::Sender<
            Result<
                crate::direct_operations::StagedAssistantDraft,
                crate::direct_operations::AssistantDraftFailure,
            >,
        >,
    },
    /// A search for an out-of-band caller (#1524). Answered on the reply
    /// channel only; no app action or GUI event is produced.
    DirectSearch {
        query: String,
        room_ids: Vec<String>,
        response: oneshot::Sender<
            Result<
                Vec<koushi_protocol::event::SearchResultItem>,
                crate::search::DirectSearchFailure,
            >,
        >,
    },
}

#[cfg(test)]
impl CoreCommandEnvelope {
    fn command(&self) -> &CoreCommand {
        match self {
            Self::Public { command, .. } => command,
            Self::ReadReceiptWindow { .. } | Self::ReaderPrepared(_) => {
                panic!("expected public command envelope")
            }
            Self::RetentionDiagnostics(_) => panic!("expected public command envelope"),
            Self::DirectSearch { .. } => panic!("expected public command envelope"),
            Self::DirectRoomMessages { .. }
            | Self::DirectMessageAction { .. }
            | Self::DirectComposerDraft { .. }
            | Self::DirectRecentActivity { .. }
            | Self::DirectSessionAccessToken { .. }
            | Self::ValidateSessionAccessToken { .. } => panic!("expected public command envelope"),
            Self::DirectAttachment { .. } => panic!("expected public command envelope"),
            Self::TimelineResidencyDiagnostics(_) => panic!("expected public command envelope"),
            #[cfg(test)]
            Self::ResolveReceiptWindow { .. } => {
                panic!("expected public command envelope")
            }
            Self::Qa(_) | Self::FlushActorActionsForTesting(_) => {
                panic!("expected public command envelope")
            }
        }
    }
}

/// Cloneable retention sampler for one account runtime (#1344).
#[derive(Clone)]
pub struct RetentionDiagnosticsProbe {
    command_tx: mpsc::Sender<CoreCommandEnvelope>,
}

impl RetentionDiagnosticsProbe {
    /// Sample the account's owner-side retention counters now. Bounded: a
    /// stalled reply settles as `None` instead of holding the export.
    pub async fn sample(&self) -> Option<crate::search::AccountRetentionDiagnostics> {
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        if self
            .command_tx
            .try_send(CoreCommandEnvelope::RetentionDiagnostics(response_tx))
            .is_err()
        {
            // Inbox full: the export proceeds without this account.
            return None;
        }
        match crate::executor::timeout(
            std::time::Duration::from_millis(EXPORT_SAMPLE_REPLY_TIMEOUT_MS),
            response_rx,
        )
        .await
        {
            Ok(Ok(reply)) => reply,
            _ => None,
        }
    }
}

/// Cloneable resident-set sampler for one account runtime (#1394).
#[derive(Clone)]
pub struct TimelineResidencyProbe {
    command_tx: mpsc::Sender<CoreCommandEnvelope>,
}

impl TimelineResidencyProbe {
    /// Sample the account's resident timeline set now. Bounded: a stalled reply
    /// settles as `None` instead of holding the export.
    pub async fn sample(&self) -> Option<crate::timeline::TimelineResidencyDiagnostics> {
        let (response_tx, response_rx) = tokio::sync::oneshot::channel();
        if self
            .command_tx
            .try_send(CoreCommandEnvelope::TimelineResidencyDiagnostics(
                response_tx,
            ))
            .is_err()
        {
            // Inbox full: the export proceeds without this account.
            return None;
        }
        match crate::executor::timeout(
            std::time::Duration::from_millis(EXPORT_SAMPLE_REPLY_TIMEOUT_MS),
            response_rx,
        )
        .await
        {
            Ok(Ok(reply)) => reply,
            _ => None,
        }
    }
}

/// Owns the actor tree and creates [`CoreConnection`] handles.
pub struct CoreRuntime {
    shutdown_completion: watch::Receiver<Option<Result<(), CoreShutdownError>>>,
    view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry,
    command_tx: mpsc::Sender<CoreCommandEnvelope>,
    event_tx: broadcast::Sender<CoreEvent>,
    event_capacity: usize,
    snapshot_rx: watch::Receiver<VersionedAppStateSnapshot>,
    composer_draft_leases: Arc<ComposerDraftLeaseRegistry>,
    sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
    native_artifacts: Arc<dyn NativeArtifactPort>,
    // Internal action channel: actors project side-effect outcomes through
    // the reducer with this in later phases; tests inject through it today.
    #[cfg_attr(not(any(test, feature = "test-hooks")), allow(dead_code))]
    action_tx: mpsc::Sender<Vec<AppAction>>,
    #[cfg(any(test, feature = "test-hooks"))]
    injected_action_tx: mpsc::Sender<Vec<AppAction>>,
    #[cfg(any(test, feature = "test-hooks"))]
    composer_draft_test_tx: mpsc::Sender<ComposerDraftTestMutation>,
    /// Account-runtime-owned source and prepared variant bytes. The WebView
    /// receives descriptors only; adapters may operate on this cache through
    /// the typed runtime boundary.
    media_preparation: Arc<crate::media_preparation::MediaPreparationService>,
    media_staging: Arc<crate::media_staging::MediaStagingService>,
    media_lifecycle: AbortOnDrop<()>,
    /// #2545 stage 4: the display demand service of this account runtime.
    display_demand: crate::display_demand_service::DisplayDemandHandle,
    display_demand_task: AbortOnDrop<()>,
    #[cfg(any(test, feature = "test-hooks"))]
    account_actor_test_handle: AccountActorHandle,
    #[cfg(any(test, feature = "test-hooks"))]
    composer_draft_store_actor_for_testing: StoreActor,
    actor: AbortOnDrop<()>,
}

/// Temporary data and credential directories for one test runtime. Dropping
/// it deletes both, so keep it alive for as long as the runtime runs.
#[cfg(any(test, feature = "test-hooks"))]
pub struct IsolatedStores {
    data: tempfile::TempDir,
    credentials: tempfile::TempDir,
}

#[cfg(any(test, feature = "test-hooks"))]
impl IsolatedStores {
    pub fn new() -> Self {
        Self {
            data: tempfile::tempdir().expect("isolated runtime data directory"),
            credentials: tempfile::tempdir().expect("isolated runtime credential directory"),
        }
    }

    pub fn data_dir(&self) -> &std::path::Path {
        self.data.path()
    }

    pub fn credential_dir(&self) -> &std::path::Path {
        self.credentials.path()
    }
}

#[cfg(any(test, feature = "test-hooks"))]
impl Default for IsolatedStores {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub struct ComposerDraftIoBarrierForTesting {
    save_started: oneshot::Receiver<()>,
    save_release: Option<std::sync::mpsc::Sender<()>>,
    save_completed: oneshot::Receiver<()>,
    load_started: oneshot::Receiver<()>,
    load_completed: oneshot::Receiver<()>,
    load_counts: crate::store::ComposerDraftLoadCounts,
}

#[cfg(any(test, feature = "test-hooks"))]
impl ComposerDraftIoBarrierForTesting {
    pub async fn wait_for_save_started(&mut self) {
        (&mut self.save_started)
            .await
            .expect("composer draft save-start probe must remain available");
    }

    pub fn load_attempt_count(&self) -> usize {
        self.load_counts.attempts.load(Ordering::Acquire)
    }

    /// Failed loads of this runtime only (each also records one
    /// `core.composer_draft/load_failed` diagnostic).
    pub fn load_failure_count(&self) -> usize {
        self.load_counts.failures.load(Ordering::Acquire)
    }

    pub fn load_started_before_release(&mut self) -> bool {
        match self.load_started.try_recv() {
            Ok(()) => true,
            Err(oneshot::error::TryRecvError::Empty) => false,
            Err(oneshot::error::TryRecvError::Closed) => {
                panic!("composer draft load-start probe closed before observation")
            }
        }
    }

    pub fn release_save(&mut self) {
        self.save_release
            .take()
            .expect("composer draft save release is single-use")
            .send(())
            .expect("composer draft save must still be blocked");
    }

    pub async fn wait_for_save_completed(&mut self) {
        (&mut self.save_completed)
            .await
            .expect("composer draft save-completion probe must remain available");
    }

    pub async fn wait_for_load_started(&mut self) {
        (&mut self.load_started)
            .await
            .expect("composer draft load-start probe must remain available");
    }

    pub async fn wait_for_load_completed(&mut self) {
        (&mut self.load_completed)
            .await
            .expect("composer draft load-completion probe must remain available");
    }
}

fn initial_send_read_receipts(state: &AppState) -> bool {
    state.settings.values.notifications.send_read_receipts
}

impl CoreRuntime {
    /// Start with a custom data directory (used by QA binaries and tests).
    /// There is deliberately no constructor that defaults to the user's
    /// profile: tests use [`Self::start_isolated`].
    pub fn start_with_data_dir(data_dir: PathBuf) -> Self {
        #[cfg(any(test, feature = "test-hooks"))]
        crate::test_isolation::assert_not_user_profile(&data_dir);
        let account_store_actor = StoreActor::new(data_dir.clone());
        let composer_draft_store_actor = StoreActor::new(data_dir.clone());
        #[cfg(any(test, feature = "test-hooks"))]
        let native_artifacts: Arc<dyn NativeArtifactPort> =
            Arc::new(crate::native_artifact::NativeArtifactRegistry::new());
        #[cfg(not(any(test, feature = "test-hooks")))]
        let native_artifacts: Arc<dyn NativeArtifactPort> = Arc::new(RejectingNativeArtifactPort);
        Self::start_inner(
            EVENT_QUEUE_CAPACITY,
            data_dir,
            account_store_actor,
            composer_draft_store_actor,
            native_artifacts,
        )
    }

    /// Start with a custom data directory and injected native artifact port.
    pub fn start_with_data_dir_and_native_artifact_port(
        data_dir: PathBuf,
        native_artifacts: Arc<dyn NativeArtifactPort>,
    ) -> Self {
        #[cfg(any(test, feature = "test-hooks"))]
        crate::test_isolation::assert_not_user_profile(&data_dir);
        let account_store_actor = StoreActor::new(data_dir.clone());
        let composer_draft_store_actor = StoreActor::new(data_dir.clone());
        Self::start_inner(
            EVENT_QUEUE_CAPACITY,
            data_dir,
            account_store_actor,
            composer_draft_store_actor,
            native_artifacts,
        )
    }

    /// Start with a custom data directory and an injected OS credential store
    /// backend. Used by the production Tauri binary to inject the real keyring
    /// adapter (`KeyringCredentialBackend`).
    pub fn start_with_data_dir_and_os_backend(
        data_dir: PathBuf,
        os_backend: std::sync::Arc<dyn koushi_key::CredentialBackend>,
    ) -> Self {
        // The OS-backed actor owns the in-memory credential-vault cache.  Keep one
        // instance per runtime and clone it for the independent consumers so a
        // single launch never asks Keychain for the vault master key twice.
        let account_store_actor =
            StoreActor::with_os_backend(data_dir.clone(), os_backend).with_exclusive_store_root();
        let composer_draft_store_actor = account_store_actor.clone();
        Self::start_inner(
            EVENT_QUEUE_CAPACITY,
            data_dir,
            account_store_actor,
            composer_draft_store_actor,
            Arc::new(RejectingNativeArtifactPort),
        )
    }

    /// Start with an injected native artifact path port.
    pub fn start_with_data_dir_and_os_backend_and_native_artifact_port(
        data_dir: PathBuf,
        os_backend: std::sync::Arc<dyn koushi_key::CredentialBackend>,
        native_artifacts: Arc<dyn NativeArtifactPort>,
    ) -> Self {
        let account_store_actor =
            StoreActor::with_os_backend(data_dir.clone(), os_backend).with_exclusive_store_root();
        Self::start_inner(
            EVENT_QUEUE_CAPACITY,
            data_dir,
            account_store_actor.clone(),
            account_store_actor,
            native_artifacts,
        )
    }

    /// Start over fresh temporary data and credential directories. The
    /// returned [`IsolatedStores`] owns them and must outlive the runtime.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn start_isolated() -> (Self, IsolatedStores) {
        Self::start_isolated_with_event_capacity(EVENT_QUEUE_CAPACITY)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn start_isolated_with_event_capacity(event_capacity: usize) -> (Self, IsolatedStores) {
        let stores = IsolatedStores::new();
        let runtime = Self::start_with_event_capacity_and_file_credentials(
            event_capacity,
            stores.data_dir().to_path_buf(),
            stores.credential_dir().to_path_buf(),
        );
        (runtime, stores)
    }

    /// Start again over the same isolated stores, for persistence tests.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn restart_isolated(stores: &IsolatedStores) -> Self {
        Self::start_with_data_dir_and_file_credentials(
            stores.data_dir().to_path_buf(),
            stores.credential_dir().to_path_buf(),
        )
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn start_with_data_dir_and_file_credentials(
        data_dir: PathBuf,
        credential_dir: PathBuf,
    ) -> Self {
        Self::start_with_event_capacity_and_file_credentials(
            EVENT_QUEUE_CAPACITY,
            data_dir,
            credential_dir,
        )
    }

    /// Start over test-owned data and credential directories, so concurrent
    /// test processes never share persisted session views.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn start_with_event_capacity_and_file_credentials(
        event_capacity: usize,
        data_dir: PathBuf,
        credential_dir: PathBuf,
    ) -> Self {
        Self::start_with_file_credentials_and_native_image_decoder(
            event_capacity,
            data_dir,
            credential_dir,
            None,
        )
    }

    /// Isolated test runtime whose media preparation uses an injected
    /// still-image decoder, as the desktop adapter does on macOS (#1147).
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn start_isolated_with_native_image_decoder(
        event_capacity: usize,
        native_image_decoder: Arc<dyn crate::NativeStillImageDecoder>,
    ) -> (Self, IsolatedStores) {
        let stores = IsolatedStores::new();
        let runtime = Self::start_with_file_credentials_and_native_image_decoder(
            event_capacity,
            stores.data_dir().to_path_buf(),
            stores.credential_dir().to_path_buf(),
            Some(native_image_decoder),
        );
        (runtime, stores)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    fn start_with_file_credentials_and_native_image_decoder(
        event_capacity: usize,
        data_dir: PathBuf,
        credential_dir: PathBuf,
        native_image_decoder: Option<Arc<dyn crate::NativeStillImageDecoder>>,
    ) -> Self {
        let account_store_actor = StoreActor::with_backend(
            koushi_store::CredentialStoreBackend::FileDir(koushi_store::FileCredentialStore::new(
                credential_dir.clone(),
            )),
            data_dir.clone(),
        );
        let composer_draft_store_actor = StoreActor::with_backend(
            koushi_store::CredentialStoreBackend::FileDir(koushi_store::FileCredentialStore::new(
                credential_dir,
            )),
            data_dir.clone(),
        );
        let settings_store = SettingsStore::new(&data_dir);
        Self::start_inner_with_settings_store(
            event_capacity,
            account_store_actor,
            composer_draft_store_actor,
            Arc::new(crate::native_artifact::NativeArtifactRegistry::new()),
            settings_store,
            crate::account_work::AccountWorkScheduler::default(),
            native_image_decoder,
        )
    }

    /// Start a per-account runtime using stores shared by the outer account
    /// manager. Each runtime keeps independent actors/state while the shared
    /// credential and app-settings stores serialize cross-account writes.
    pub(crate) fn start_with_shared_stores(
        store_actor: StoreActor,
        settings_store: SettingsStore,
        native_artifacts: Arc<dyn NativeArtifactPort>,
        account_work: crate::account_work::AccountWorkScheduler,
        native_image_decoder: Option<Arc<dyn crate::NativeStillImageDecoder>>,
    ) -> Self {
        Self::start_inner_with_settings_store(
            EVENT_QUEUE_CAPACITY,
            store_actor.clone(),
            store_actor,
            native_artifacts,
            settings_store,
            account_work,
            native_image_decoder,
        )
    }

    fn start_inner(
        event_capacity: usize,
        data_dir: PathBuf,
        store_actor: StoreActor,
        composer_draft_store_actor: StoreActor,
        native_artifacts: Arc<dyn NativeArtifactPort>,
    ) -> Self {
        let settings_store = SettingsStore::new(&data_dir);
        Self::start_inner_with_settings_store(
            event_capacity,
            store_actor,
            composer_draft_store_actor,
            native_artifacts,
            settings_store,
            crate::account_work::AccountWorkScheduler::default(),
            None,
        )
    }

    fn start_inner_with_settings_store(
        event_capacity: usize,
        store_actor: StoreActor,
        composer_draft_store_actor: StoreActor,
        native_artifacts: Arc<dyn NativeArtifactPort>,
        settings_store: SettingsStore,
        account_work: crate::account_work::AccountWorkScheduler,
        native_image_decoder: Option<Arc<dyn crate::NativeStillImageDecoder>>,
    ) -> Self {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_INBOX_CAPACITY);
        // NOTE: action_tx is the high-volume action-projection inbox; it must be
        // ACTION_QUEUE_CAPACITY (not COMMAND_INBOX_CAPACITY) so large-account
        // sync bursts do not backpressure the projecting actors.
        let (event_tx, _) = broadcast::channel(event_capacity);
        let (action_tx, action_rx) = mpsc::channel(ACTION_QUEUE_CAPACITY);
        #[cfg(any(test, feature = "test-hooks"))]
        let (injected_action_tx, injected_action_rx) = mpsc::channel(ACTION_QUEUE_CAPACITY);
        let (event_navigation_prepared_tx, event_navigation_prepared_rx) =
            mpsc::unbounded_channel();
        #[cfg(any(test, feature = "test-hooks"))]
        let (composer_draft_test_tx, composer_draft_test_rx) = mpsc::channel(1);
        let composer_draft_leases = Arc::new(ComposerDraftLeaseRegistry::new());
        let sliding_sync_diagnostics = crate::SlidingSyncDiagnostics::default();
        let composer_draft_lease_changes = composer_draft_leases.subscribe();
        let (composer_draft_rejected_tx, composer_draft_rejected_rx) = mpsc::unbounded_channel();

        let mut initial_state = AppState {
            session_disclosure_epoch: crate::session_access_token::next_disclosure_epoch(),
            ..Default::default()
        };
        // Subscribe before loading so a settings write that commits during
        // startup is observed rather than lost between the load and subscribe.
        let settings_updates = settings_store.subscribe();
        let (settings_action, settings_load_status) = match settings_store.load() {
            Ok(values) => (
                AppAction::SettingsLoaded { values },
                SettingsLoadStatus::Loaded,
            ),
            Err(_) => (
                AppAction::SettingsLoadFailed {
                    message: "settings could not be loaded".to_owned(),
                },
                SettingsLoadStatus::Failed,
            ),
        };
        let _ = reduce(&mut initial_state, settings_action);
        account_work.set_search_crawler_speed(initial_state.settings.values.search_crawler.speed);
        // #2614: the app-wide inactive room-history budget follows the setting.
        crate::timeline::RoomHistoryBudget::global().set_capacity(
            initial_state
                .settings
                .values
                .room_history
                .inactive_room_capacity,
        );
        let (snapshot_tx, snapshot_rx) = watch::channel(VersionedAppStateSnapshot {
            generation: 0,
            state: initial_state.clone(),
        });

        // Spawn AccountActor with shared channels.
        let account_actor =
            crate::account::AccountActor::spawn_with_diagnostics_and_native_artifacts(
                store_actor,
                action_tx.clone(),
                event_tx.clone(),
                crate::link_preview::LinkPreviewContext::from_settings(
                    &initial_state.settings.values,
                ),
                Arc::clone(&composer_draft_leases),
                initial_send_read_receipts(&initial_state),
                sliding_sync_diagnostics.clone(),
                Arc::clone(&native_artifacts),
                account_work.clone(),
                snapshot_rx.clone(),
            );

        let (display_demand, display_demand_task) =
            crate::display_demand_service::spawn_display_demand_service(
                event_tx.subscribe(),
                snapshot_rx.clone(),
                account_actor.clone(),
            );
        let focused_projection_rx = account_actor
            .take_focused_projection_commits()
            .expect("AppActor must own the focused projection commit receiver");
        #[cfg(any(test, feature = "test-hooks"))]
        let account_actor_test_handle = account_actor.clone();
        #[cfg(any(test, feature = "test-hooks"))]
        let composer_draft_store_actor_for_testing = composer_draft_store_actor.clone();
        let view_scopes = crate::view_scope_lifecycle::ViewScopeRegistry::default();
        let (notification_delivery_outcome_tx, notification_delivery_outcome_rx) =
            mpsc::channel(notification_delivery::MAX_INFLIGHT_NOTIFICATION_DELIVERY_SENDS);
        let (gif_picker_outcome_tx, gif_picker_outcome_rx) = mpsc::unbounded_channel();
        // Each lane arms its dwell from its own destination's timing on its first observation,
        // so the channel itself starts empty, with a fresh idempotency nonce for this run.
        let notification_delivery =
            crate::notification_delivery::channel::NotificationDeliveryChannel::new();
        let actor = AppActor {
            view_scopes: view_scopes.clone(),
            sliding_sync_diagnostics: sliding_sync_diagnostics.clone(),
            command_tx: command_tx.downgrade(),
            command_rx,
            action_rx,
            #[cfg(any(test, feature = "test-hooks"))]
            injected_action_rx: Some(injected_action_rx),
            event_navigation_prepared_tx,
            event_navigation_prepared_rx,
            pending_event_navigation: None,
            event_navigation_task: None,
            event_navigation_deadline_task: None,
            focused_projection_rx: Some(focused_projection_rx),
            #[cfg(any(test, feature = "test-hooks"))]
            composer_draft_test_rx,
            event_tx: event_tx.clone(),
            snapshot_tx,
            state: initial_state,
            settings_store,
            settings_updates: Some(settings_updates),
            settings_load_status,
            composer_draft_store_actor,
            composer_draft_load_status: ComposerDraftLoadStatus::Unloaded,
            composer_draft_reload_required: false,
            navigation_loaded_for: None,
            navigation_persistence_status: NavigationPersistenceStatus::Unloaded,
            scheduled_sends_loaded_for: None,
            room_preferences_loaded_for: None,
            room_activity_loaded_for: None,
            account_settings_loaded_for: None,
            state_generation: 0,
            session_revision: Some(0),
            active_search_request: None,
            pending_composer_draft_persist: None,
            pending_navigation_persist: None,
            composer_draft_leases: Arc::clone(&composer_draft_leases),
            composer_draft_lease_changes,
            composer_draft_rejected_tx,
            composer_draft_rejected_rx,
            pending_composer_acceptances: HashMap::new(),
            pending_command_admissions: Vec::new(),
            pending_direct_thread_replies: FuturesUnordered::new(),
            account_work: account_work.clone(),
            account_actor,
            activity_projection: ActivityProjection::default(),
            unread_trace_ledger: Default::default(),
            activity_resolution_generation: 0,
            deferred_account_dispatch: Default::default(),
            next_internal_request_sequence: 1,
            navigation_projection_generation: 0,
            pending_select: HashMap::new(),
            pending_focused_navigation: None,
            latest_focused_projection_generation: HashMap::new(),
            pending_date_navigation_request_id: None,
            cancelled_date_navigation_request_id: None,
            notification_delivery,
            notification_delivery_sends: Vec::new(),
            notification_delivery_outcome_tx,
            notification_delivery_outcome_rx,
            gif_picker_tasks: Vec::new(),
            gif_picker_key_epoch: 0,
            gif_picker_outcome_tx,
            gif_picker_outcome_rx,
        };
        let view_lifetime = crate::view_scope_lifecycle::ViewRuntimeLifetime(view_scopes.clone());
        let (actor_completion_tx, actor_completion_rx) = watch::channel(None);
        let (shutdown_completion_tx, shutdown_completion) = watch::channel(None);
        let actor = executor::spawn(async move {
            let _view_lifetime = view_lifetime;
            let result = Box::pin(actor.run()).await;
            drop(_view_lifetime);
            actor_completion_tx.send_replace(Some(result));
        });
        let media_preparation = Arc::new(
            crate::media_preparation::MediaPreparationService::with_native_image_decoder(
                native_image_decoder,
            ),
        );
        let media_staging = Arc::new(crate::media_staging::MediaStagingService::new(Arc::clone(
            &media_preparation,
        )));
        let media_preparation_for_lifecycle = Arc::clone(&media_preparation);
        let mut media_snapshot_rx = snapshot_rx.clone();
        let media_cleanup = async move {
            loop {
                let snapshot = media_snapshot_rx.borrow().state.clone();
                media_preparation_for_lifecycle
                    .reconcile_snapshot(&snapshot)
                    .await;
                if media_snapshot_rx.changed().await.is_err() {
                    break;
                }
            }
            drop(media_snapshot_rx);
            drop(media_preparation_for_lifecycle);
        };
        let media_lifecycle = executor::spawn(publish_shutdown_completion(
            media_cleanup,
            actor_completion_rx,
            shutdown_completion_tx,
        ));

        Self {
            shutdown_completion,
            view_scopes,
            command_tx,
            event_tx,
            event_capacity: event_capacity.next_power_of_two(),
            snapshot_rx,
            composer_draft_leases,
            sliding_sync_diagnostics,
            native_artifacts,
            action_tx,
            #[cfg(any(test, feature = "test-hooks"))]
            injected_action_tx,
            #[cfg(any(test, feature = "test-hooks"))]
            composer_draft_test_tx,
            media_preparation,
            media_staging,
            media_lifecycle: AbortOnDrop::new(media_lifecycle),
            display_demand,
            display_demand_task: AbortOnDrop::new(display_demand_task),
            #[cfg(any(test, feature = "test-hooks"))]
            account_actor_test_handle,
            #[cfg(any(test, feature = "test-hooks"))]
            composer_draft_store_actor_for_testing,
            actor: AbortOnDrop::new(actor),
        }
    }

    pub fn media_preparation(&self) -> Arc<crate::media_preparation::MediaPreparationService> {
        Arc::clone(&self.media_preparation)
    }

    pub fn media_staging(&self) -> &crate::media_staging::MediaStagingService {
        &self.media_staging
    }

    pub fn sliding_sync_diagnostics(&self) -> crate::SlidingSyncDiagnosticsSnapshot {
        self.sliding_sync_diagnostics.snapshot()
    }

    /// Cloneable probe for this runtime's retention sample (#1344). Captured
    /// under the manager lock and sampled after it is released, so the export
    /// never awaits while holding shared state.
    pub fn retention_diagnostics_probe(&self) -> RetentionDiagnosticsProbe {
        RetentionDiagnosticsProbe {
            command_tx: self.command_tx.clone(),
        }
    }

    /// Cloneable probe for this runtime's resident timeline set (#1394).
    pub fn timeline_residency_probe(&self) -> TimelineResidencyProbe {
        TimelineResidencyProbe {
            command_tx: self.command_tx.clone(),
        }
    }

    /// Test hook: inject reducer actions as if an actor side effect produced
    /// them. Not part of the public production API.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn inject_actions(&self, actions: Vec<AppAction>) {
        let _ = self.injected_action_tx.send(actions).await;
    }

    /// Test hook: a sender for [`Self::inject_actions`] that outlives a
    /// borrow of the runtime (the account manager keeps runtimes behind a
    /// lock that cannot be held across an await).
    #[cfg(test)]
    pub(crate) fn action_injector(&self) -> mpsc::Sender<Vec<AppAction>> {
        self.injected_action_tx.clone()
    }

    /// Test hook: inject one typed persisted-draft mutation and wait until the
    /// AppActor has reduced, lifecycle-reconciled, and persisted it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn inject_composer_drafts_and_wait_for_testing(
        &self,
        drafts: ComposerDraftStore,
    ) -> AppState {
        let (completion_tx, completion_rx) = oneshot::channel();
        self.composer_draft_test_tx
            .send(ComposerDraftTestMutation {
                #[cfg(test)]
                pending_shutdown_persist: None,
                drafts,
                completion: completion_tx,
            })
            .await
            .expect("AppActor composer draft test hook must remain available");
        self.action_tx
            .send(Vec::new())
            .await
            .expect("AppActor action inbox must remain available");
        completion_rx
            .await
            .expect("AppActor composer draft test hook must acknowledge completion")
    }

    /// Test hook: retain the lease registry across runtime shutdown so tests
    /// can prove the account-owned teardown barrier retired the live renderer.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn composer_draft_lease_registry_for_testing(&self) -> Arc<ComposerDraftLeaseRegistry> {
        Arc::clone(&self.composer_draft_leases)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn fail_next_composer_draft_persistence_permit_for_testing(&self) {
        self.composer_draft_leases
            .fail_next_persistence_permit_for_testing();
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn install_composer_draft_io_barrier_for_testing(
        &self,
    ) -> ComposerDraftIoBarrierForTesting {
        let (save_started_tx, save_started) = oneshot::channel();
        let (save_release, save_release_rx) = std::sync::mpsc::channel();
        let (save_completed_tx, save_completed) = oneshot::channel();
        let (load_started_tx, load_started) = oneshot::channel();
        let (load_completed_tx, load_completed) = oneshot::channel();
        let load_counts = crate::store::ComposerDraftLoadCounts::default();
        self.composer_draft_store_actor_for_testing
            .install_composer_draft_io_probe(
                save_started_tx,
                save_release_rx,
                save_completed_tx,
                load_started_tx,
                load_completed_tx,
                load_counts.clone(),
            );
        ComposerDraftIoBarrierForTesting {
            save_started,
            save_release: Some(save_release),
            save_completed,
            load_started,
            load_completed,
            load_counts,
        }
    }

    /// Test hook: override current-device trust observation through the typed
    /// AccountActor path. Not part of the public production API.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn configure_trust_observation_for_testing(
        &self,
        observation: koushi_sdk::CurrentDeviceTrustObservation,
    ) -> bool {
        self.account_actor_test_handle
            .send(AccountMessage::ConfigureTrustObservation { observation })
            .await
    }

    /// Test hook: project a Secure Backup gate verdict without a server
    /// inspection, through the AccountActor path that applies send admission and
    /// publishes the gate. Waits until AccountActor has applied send admission
    /// and AppActor has reduced and published the resulting snapshot. Not part
    /// of the public production API.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn project_secure_backup_gate_for_testing(
        &self,
        gate: koushi_state::SecureBackupGateState,
    ) -> bool {
        if !self
            .account_actor_test_handle
            .project_secure_backup_gate_for_testing(gate)
            .await
        {
            return false;
        }
        let (acknowledged, completed) = oneshot::channel();
        if self
            .command_tx
            .send(CoreCommandEnvelope::FlushActorActionsForTesting(
                acknowledged,
            ))
            .await
            .is_err()
        {
            return false;
        }
        completed.await.is_ok()
    }

    /// Test hook: install an SDK session (for example one bound to a mock
    /// homeserver) into this runtime's AccountActor and RoomActor, without a
    /// login or restore flow. Not part of the public production API.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn pause_next_history_key_import_for_testing(
        &self,
    ) -> Option<(oneshot::Receiver<()>, oneshot::Sender<()>)> {
        self.pause_history_key_operation_for_testing(false).await
    }

    /// Pause after identity refresh, before final room-policy refresh and disclosure.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn pause_next_history_key_disclosure_for_testing(
        &self,
    ) -> Option<(oneshot::Receiver<()>, oneshot::Sender<()>)> {
        self.pause_history_key_operation_for_testing(true).await
    }

    #[cfg(any(test, feature = "test-hooks"))]
    async fn pause_history_key_operation_for_testing(
        &self,
        disclosure: bool,
    ) -> Option<(oneshot::Receiver<()>, oneshot::Sender<()>)> {
        let (reached, receive_reached) = oneshot::channel();
        let (resume, receive_resume) = oneshot::channel();
        let (installed, receive_installed) = oneshot::channel();
        if self
            .account_actor_test_handle
            .send(AccountMessage::PauseHistoryKeyImport {
                disclosure,
                reached,
                resume: receive_resume,
                installed,
            })
            .await
            && receive_installed.await.ok() == Some(true)
        {
            Some((receive_reached, resume))
        } else {
            None
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn history_recovery_barrier_for_testing(
        &self,
    ) -> Option<crate::room::HistoryKeyRecoveryDiagnostics> {
        self.history_recovery_diagnostics_for_testing(None).await
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn history_recovery_diagnostics_for_testing(
        &self,
        room_id: Option<String>,
    ) -> Option<crate::room::HistoryKeyRecoveryDiagnostics> {
        let (completed, receiver) = oneshot::channel();
        if self
            .account_actor_test_handle
            .send(AccountMessage::HistoryRecoveryBarrier { room_id, completed })
            .await
        {
            receiver.await.ok()
        } else {
            None
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn install_account_session_for_testing(
        &self,
        session: Arc<koushi_sdk::MatrixClientSession>,
    ) -> bool {
        self.account_actor_test_handle
            .install_residency_test_session(session)
            .await
    }

    /// Test hook: mark the session installed by
    /// [`Self::install_account_session_for_testing`] as promoted, which is what
    /// admits user content. A session installed without a login or restore flow
    /// never passes through promotion on its own.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn promote_account_session_for_testing(&self) -> bool {
        self.account_actor_test_handle
            .promote_session_for_testing()
            .await
    }

    /// Hold every room-list reconciliation of this runtime until the returned
    /// sender is used or dropped (#1634).
    ///
    /// The sync lifecycle must not depend on that round trip: a run that has
    /// committed a response is `Running` even while the RoomActor reconciliation
    /// is still pending.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn hold_live_room_list_reconcile_for_testing(&self) -> tokio::sync::oneshot::Sender<()> {
        crate::sync_test_support::hold_live_room_list_reconcile(
            self.sliding_sync_diagnostics.owner(),
        )
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn inspect_sync_owners_for_testing(&self) -> (bool, bool, bool) {
        let (response, receiver) = oneshot::channel();
        assert!(
            self.account_actor_test_handle
                .send(AccountMessage::InspectSyncOwners { response })
                .await
        );
        receiver.await.expect("sync owner inspection response")
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn set_current_device_trust_for_testing(
        &self,
        trust: koushi_state::CurrentDeviceTrustState,
    ) -> bool {
        self.account_actor_test_handle
            .send(AccountMessage::SetCurrentDeviceTrustForTesting { trust })
            .await
    }

    pub fn shutdown_handle(&self) -> &executor::JoinHandle<()> {
        self.actor.get()
    }

    /// Observe ordered shutdown without consuming the runtime or owning its tasks.
    /// Cancelling this waiter does not cancel shutdown. A shutdown command (or
    /// closing the command inbox) must initiate shutdown separately.
    pub async fn wait_for_shutdown(&self) -> Result<(), CoreShutdownError> {
        await_shutdown_completion(self.shutdown_completion.clone()).await
    }

    /// Close the command inbox and wait until AppActor has completed its
    /// ordered AccountActor/store shutdown barrier.
    pub async fn shutdown(self) {
        if self.shutdown_checked().await.is_err() {
            record(DiagnosticEvent::new(
                DiagnosticLevel::Warn,
                "core.runtime",
                "shutdown_incomplete",
            ));
        }
    }

    /// Same ordered shutdown as `shutdown`, returning incomplete barriers to owners.
    pub async fn shutdown_checked(self) -> Result<(), CoreShutdownError> {
        let Self {
            shutdown_completion,
            view_scopes: _,
            command_tx,
            event_tx: _,
            event_capacity: _,
            snapshot_rx: _,
            composer_draft_leases: _,
            sliding_sync_diagnostics: _,
            native_artifacts: _,
            action_tx: _,
            #[cfg(any(test, feature = "test-hooks"))]
                injected_action_tx: _,
            #[cfg(any(test, feature = "test-hooks"))]
                composer_draft_test_tx: _,
            media_preparation: _,
            media_staging: _,
            mut media_lifecycle,
            display_demand: _,
            mut display_demand_task,
            #[cfg(any(test, feature = "test-hooks"))]
                account_actor_test_handle: _,
            #[cfg(any(test, feature = "test-hooks"))]
                composer_draft_store_actor_for_testing: _,
            mut actor,
        } = self;
        drop(command_tx);
        // #2545: the display demand service holds an account actor handle;
        // stop it before waiting for the actors, so it never keeps one alive.
        let display_demand_task = display_demand_task.take();
        display_demand_task.abort();
        let _ = display_demand_task.await;
        actor
            .take()
            .await
            .map_err(|_| CoreShutdownError::Incomplete)?;
        media_lifecycle
            .take()
            .await
            .map_err(|_| CoreShutdownError::Incomplete)?;
        await_shutdown_completion(shutdown_completion).await
    }
}

/// Core could not confirm that every shutdown owner completed normally.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CoreShutdownError {
    #[error("a Core shutdown owner ended without confirming cleanup")]
    Incomplete,
}

async fn await_shutdown_completion(
    mut completion: watch::Receiver<Option<Result<(), CoreShutdownError>>>,
) -> Result<(), CoreShutdownError> {
    loop {
        if let Some(result) = *completion.borrow_and_update() {
            return result;
        }
        completion
            .changed()
            .await
            .map_err(|_| CoreShutdownError::Incomplete)?;
    }
}

async fn publish_shutdown_completion(
    lifecycle: impl std::future::Future<Output = ()>,
    actor_completion: watch::Receiver<Option<Result<(), CoreShutdownError>>>,
    completion: watch::Sender<Option<Result<(), CoreShutdownError>>>,
) {
    lifecycle.await;
    let result = await_shutdown_completion(actor_completion).await;
    completion.send_replace(Some(result));
}

#[cfg(test)]
#[path = "runtime/shutdown_completion_tests.rs"]
mod shutdown_completion_tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SettingsLoadStatus {
    Loaded,
    Failed,
}

/// The search request the state owns.
#[derive(Clone, Copy, Debug)]
struct ActiveSearchRequest {
    request_id: RequestId,
    /// The state admitted this request's result, so a later transition must not
    /// report it as superseded. Publication still needs the identity.
    settled: bool,
}

impl ActiveSearchRequest {
    fn dispatched(request_id: RequestId) -> Self {
        Self {
            request_id,
            settled: false,
        }
    }
}

/// #1853: one direct thread reply awaiting its send result.
///
/// The session revision the request was made in travels with it: a settlement
/// that arrives after the account's session changed answers without opening a
/// pane.
struct PendingDirectThreadReply {
    room_id: String,
    session_revision: Option<u64>,
    caller: oneshot::Sender<
        Result<
            crate::direct_operations::DirectMessageResponse,
            crate::direct_operations::DirectMessageFailure,
        >,
    >,
    result: Result<
        crate::direct_operations::DirectMessageResponse,
        crate::direct_operations::DirectMessageFailure,
    >,
}

/// Kept `Sync` as well as `Send`: the actor holds `&AppActor` across awaits, so
/// one non-`Sync` field would make the whole run loop non-`Send`.
type PendingDirectThreadReplyFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = PendingDirectThreadReply> + Send + Sync>>;

struct AppActor {
    view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry,
    /// This runtime's diagnostics lane, so a runtime-level record names the
    /// account runtime that produced it (the ring is process-wide).
    sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
    command_tx: mpsc::WeakSender<CoreCommandEnvelope>,
    command_rx: mpsc::Receiver<CoreCommandEnvelope>,
    action_rx: mpsc::Receiver<Vec<AppAction>>,
    #[cfg(any(test, feature = "test-hooks"))]
    injected_action_rx: Option<mpsc::Receiver<Vec<AppAction>>>,
    event_navigation_prepared_tx: mpsc::UnboundedSender<EventNavigationPrepared>,
    event_navigation_prepared_rx: mpsc::UnboundedReceiver<EventNavigationPrepared>,
    pending_event_navigation: Option<PendingEventNavigation>,
    event_navigation_task: Option<AbortOnDrop<()>>,
    event_navigation_deadline_task: Option<AbortOnDrop<()>>,
    focused_projection_rx:
        Option<mpsc::UnboundedReceiver<crate::timeline::FocusedProjectionCommitted>>,
    #[cfg(any(test, feature = "test-hooks"))]
    composer_draft_test_rx: mpsc::Receiver<ComposerDraftTestMutation>,
    event_tx: broadcast::Sender<CoreEvent>,
    snapshot_tx: watch::Sender<VersionedAppStateSnapshot>,
    state: AppState,
    settings_store: SettingsStore,
    settings_updates: Option<watch::Receiver<AppSettingsValues>>,
    settings_load_status: SettingsLoadStatus,
    composer_draft_store_actor: StoreActor,
    composer_draft_load_status: ComposerDraftLoadStatus,
    /// A lock/unlock can retain the same account key but still requires a
    /// fresh draft load after any captured pre-transition save is flushed.
    composer_draft_reload_required: bool,
    navigation_loaded_for: Option<koushi_protocol::SessionKeyId>,
    navigation_persistence_status: NavigationPersistenceStatus,
    scheduled_sends_loaded_for: Option<koushi_protocol::SessionKeyId>,
    room_preferences_loaded_for: Option<koushi_protocol::SessionKeyId>,
    room_activity_loaded_for: Option<koushi_protocol::SessionKeyId>,
    account_settings_loaded_for: Option<koushi_protocol::SessionKeyId>,
    state_generation: u64,
    session_revision: Option<u64>,
    pending_composer_draft_persist: Option<PendingComposerDraftPersist>,
    pending_navigation_persist: Option<PendingNavigationPersist>,
    composer_draft_leases: Arc<ComposerDraftLeaseRegistry>,
    composer_draft_lease_changes: watch::Receiver<()>,
    composer_draft_rejected_tx: mpsc::UnboundedSender<RequestId>,
    composer_draft_rejected_rx: mpsc::UnboundedReceiver<RequestId>,
    pending_composer_acceptances: HashMap<RequestId, PendingComposerAcceptance>,
    pending_command_admissions: Vec<oneshot::Sender<CoreCommandAdmission>>,
    /// #1853: direct thread replies whose send has not settled yet. The caller's
    /// answer waits here, so the runtime can open the thread pane before it
    /// answers instead of holding the command loop on a send.
    pending_direct_thread_replies: FuturesUnordered<PendingDirectThreadReplyFuture>,
    /// #1853: the scheduler's account-tab identity, so a reveal can tell whether
    /// this account is the one the app displays.
    account_work: crate::account_work::AccountWorkScheduler,
    account_actor: AccountActorHandle,
    activity_projection: ActivityProjection,
    /// #1915: last recorded `room_list_applied` unread trace per room.
    unread_trace_ledger: crate::unread_trace::UnreadTraceLedger,
    activity_resolution_generation: u64,
    /// #1060: batch-commit dispatches waiting for AccountActor mailbox
    /// capacity; delivered from the run loop, never awaited in a commit.
    deferred_account_dispatch: deferred_dispatch::DeferredAccountDispatch,
    next_internal_request_sequence: u64,
    /// Private ordering fence for committed room projections. Request ids are
    /// correlation values and are not monotonic across connections.
    navigation_projection_generation: u64,
    /// Correlation map for SelectRoom intents: room_id → FIFO queue of request_ids.
    /// Multiple concurrent SelectRoom commands for the same room are queued in
    /// submission order; each `AppAction::SelectRoom` pops the oldest entry so
    /// every submitted command receives a terminal `IntentLifecycle` outcome.
    /// Private-data-free: stores opaque ids only, never room names or content.
    pending_select: HashMap<String, std::collections::VecDeque<RequestId>>,
    /// Main-pane Focused navigation awaiting proof that the WebView canonical
    /// store applied the actor-owned InitialItems projection.
    pending_focused_navigation: Option<PendingFocusedNavigation>,
    latest_focused_projection_generation: HashMap<TimelineKey, (u64, TimelineGeneration)>,
    pending_date_navigation_request_id: Option<RequestId>,
    /// The search request currently owned by the search state, so a transition
    /// that supersedes it can settle it with `IntentLifecycle` (the
    /// `SearchActor` aborts its in-flight query without emitting an outcome).
    /// The search request the state owns, with whether it already produced the
    /// result the state holds.
    ///
    /// Publication needs the full request identity after admission, while the
    /// supersede check needs to know that an admitted request must not later be
    /// reported as superseded.
    active_search_request: Option<ActiveSearchRequest>,
    /// #1037: a date jump superseded by an accepted main send while its
    /// server lookup was in flight. The account actor's late
    /// `OpenFocusedContext` + `EnterAnchoredTimeline` reply is dropped and its
    /// focused subscription released instead of re-anchoring the main pane.
    cancelled_date_navigation_request_id: Option<RequestId>,
    /// #1427: the device-local delivery channel's runtime state - the dwell trackers, the
    /// rooms held for the next coalescing window, which sinks hold a credential, and the
    /// armed retries. In memory only, and it never holds a secret.
    notification_delivery: crate::notification_delivery::channel::NotificationDeliveryChannel,
    /// One retained owner per in-flight delivery send, keyed by its sink id, so dropping the
    /// actor aborts them and saving or clearing a sink's credential aborts that sink's sends.
    notification_delivery_sends: Vec<(String, AbortOnDrop<()>)>,
    notification_delivery_outcome_tx:
        mpsc::Sender<notification_delivery::NotificationDeliverySendResult>,
    notification_delivery_outcome_rx:
        mpsc::Receiver<notification_delivery::NotificationDeliverySendResult>,
    /// #2202: retained async tasks for GIF provider queries and remote GIF fetches.
    gif_picker_tasks: Vec<AbortOnDrop<()>>,
    /// Invalidates stale GIF API key hydrations after a newer hydration or key
    /// mutation is requested or settles.
    gif_picker_key_epoch: u64,
    gif_picker_outcome_tx: mpsc::UnboundedSender<gif_picker::GifPickerAsyncOutcome>,
    gif_picker_outcome_rx: mpsc::UnboundedReceiver<gif_picker::GifPickerAsyncOutcome>,
}

#[derive(Clone, Copy)]
enum ActionBatchOrigin {
    Actor,
    /// AppActor-admitted room/Space navigation (#1060). It never crossed an
    /// AccountActor/RoomActor mailbox, so it cannot wait for network work.
    LocalNavigation,
    #[cfg(any(test, feature = "test-hooks"))]
    TestInjected,
}

impl ActionBatchOrigin {
    fn trace_stage(self) -> &'static str {
        match self {
            Self::LocalNavigation => "local_navigation",
            _ => "action",
        }
    }

    fn is_test_injected(self) -> bool {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            matches!(self, Self::TestInjected)
        }
        #[cfg(not(any(test, feature = "test-hooks")))]
        {
            false
        }
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would add an allocation per message and churn every construction and match site"
)]
enum CommandDisposition {
    Handle(CoreCommandEnvelope),
    Shutdown,
}

fn command_disposition(envelope: CoreCommandEnvelope) -> CommandDisposition {
    if matches!(
        &envelope,
        CoreCommandEnvelope::Public {
            command: CoreCommand::App(AppCommand::Shutdown { .. }),
            ..
        }
    ) {
        CommandDisposition::Shutdown
    } else {
        CommandDisposition::Handle(envelope)
    }
}

async fn receive_app_settings_update(
    receiver: &mut Option<watch::Receiver<AppSettingsValues>>,
) -> Option<AppSettingsValues> {
    let Some(active) = receiver.as_mut() else {
        return future::pending().await;
    };
    match active.changed().await {
        Ok(()) => Some(active.borrow_and_update().clone()),
        Err(_) => {
            *receiver = None;
            None
        }
    }
}

async fn receive_focused_projection_commit(
    receiver: &mut Option<mpsc::UnboundedReceiver<crate::timeline::FocusedProjectionCommitted>>,
) -> Option<crate::timeline::FocusedProjectionCommitted> {
    let Some(active) = receiver.as_mut() else {
        return future::pending().await;
    };
    match active.recv().await {
        Some(commit) => Some(commit),
        None => {
            *receiver = None;
            None
        }
    }
}

#[cfg(any(test, feature = "test-hooks"))]
async fn receive_injected_action_batch(
    receiver: &mut Option<mpsc::Receiver<Vec<AppAction>>>,
) -> Option<Vec<AppAction>> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => future::pending().await,
    }
}

async fn receive_action_batch(
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
    #[cfg(any(test, feature = "test-hooks"))] injected_action_rx: &mut Option<
        mpsc::Receiver<Vec<AppAction>>,
    >,
) -> Option<(Vec<AppAction>, ActionBatchOrigin)> {
    #[cfg(any(test, feature = "test-hooks"))]
    {
        let mut action_closed = false;
        let mut injected_action_closed = false;
        loop {
            if action_closed && injected_action_closed {
                return None;
            }
            tokio::select! {
                actions = action_rx.recv(), if !action_closed => {
                    match actions {
                        Some(actions) => return Some((actions, ActionBatchOrigin::Actor)),
                        None => action_closed = true,
                    }
                }
                actions = receive_injected_action_batch(injected_action_rx), if !injected_action_closed => {
                    match actions {
                        Some(actions) => return Some((actions, ActionBatchOrigin::TestInjected)),
                        None => {
                            injected_action_closed = true;
                            *injected_action_rx = None;
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(any(test, feature = "test-hooks")))]
    {
        action_rx
            .recv()
            .await
            .map(|actions| (actions, ActionBatchOrigin::Actor))
    }
}

#[cfg(any(test, feature = "test-hooks"))]
struct ComposerDraftTestMutation {
    #[cfg(test)]
    pending_shutdown_persist: Option<PendingComposerDraftPersist>,
    drafts: ComposerDraftStore,
    completion: oneshot::Sender<AppState>,
}

/// Reducer output deferred until the batch's projection is published:
/// effects, settled generation, request, navigation cleanup, deferred side
/// effects, and composer acceptance.
type PostProjectionWork = (
    Vec<AppEffect>,
    Option<u64>,
    Option<RequestId>,
    crate::timeline::NavigationProjectionCleanup,
    reducer_support::DeferredReducerSideEffects,
    Option<ComposerAcceptanceIdentity>,
);

impl AppActor {
    /// #2535: refuse a cancel or reschedule that would act on a `Local`
    /// scheduled send whose dispatch is already in flight, reporting
    /// `InvalidSendState` for the command's own request. Returns `true` when
    /// the caller must stop.
    ///
    /// `ScheduledSendDispatchStarted` sets the flag before the captured
    /// document leaves this actor, so while it is set the item belongs to that
    /// dispatch. Removing the row would report a cancel while the send still
    /// delivers the message; replacing it would let the stale completion remove
    /// or retime the replacement under the shared `scheduled_id`; and a
    /// reschedule clears the flag, so a new time already in the past would
    /// re-arm a second local dispatch for the same item.
    ///
    /// Only `Local` items have this state. A `Server` item in flight is a
    /// delivery check, and the server check, delivery and cancellation results
    /// act only on the `delay_id` that is still the item's current handle
    /// (#1973, #2488).
    fn refuse_local_scheduled_send_in_flight(
        &self,
        request_id: RequestId,
        scheduled_id: &str,
    ) -> bool {
        let in_flight = self
            .state
            .scheduled_sends
            .items
            .get(scheduled_id)
            .is_some_and(|item| {
                item.is_dispatching && matches!(item.handle, ScheduledSendHandle::Local)
            });
        if !in_flight {
            return false;
        }
        self.emit(CoreEvent::OperationFailed {
            request_id,
            failure: CoreFailure::TimelineOperationFailed {
                kind: TimelineFailureKind::InvalidSendState,
            },
        });
        true
    }

    /// Issue #450: the TimelineKey of the composer target a slash-command
    /// rejection should be keyed to (canonical user id account key).
    fn composer_target_notice_key(
        &self,
        account: &koushi_protocol::SessionKeyId,
        target: &ComposerTarget,
    ) -> Option<TimelineKey> {
        let account_key = koushi_protocol::ids::AccountKey(account.user_id.clone());
        match target {
            ComposerTarget::Main { room_id } => {
                Some(TimelineKey::room(account_key, room_id.clone()))
            }
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => Some(TimelineKey {
                account_key,
                kind: koushi_protocol::ids::TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: root_event_id.clone(),
                },
            }),
        }
    }

    async fn run(mut self) -> Result<(), CoreShutdownError> {
        if self.state.settings.values.gif_picker.enabled {
            self.spawn_gif_provider_key_hydration();
        }
        loop {
            // #1634: release (or move) the live-room gap-repair hold once the
            // event navigation that owned it settled during the last turn.
            self.sync_gap_repair_hold();
            // #1427: the attention projection this iteration sees is the one the previous one
            // published, so the delivery channel observes the same rooms the badge and the unread
            // marks already show. It publishes its own projection when it moves, which is once per
            // credential read and once per send outcome.
            if self.observe_notification_delivery().await {
                let published_state = self.snapshot_tx.borrow().state.clone();
                self.publish_state_change(&published_state);
            }
            let composer_draft_persist_delay = self.composer_draft_persist_delay();
            let navigation_persist_delay = self.navigation_persist_delay();
            let scheduled_send_delay = self.scheduled_send_delay();
            let notification_delivery_delay = self.notification_delivery_wake_delay();
            // #1060: wait for AccountActor capacity only while a batch-commit
            // dispatch is deferred.
            let deferred_dispatch_permit = self
                .deferred_account_dispatch
                .is_pending()
                .then(|| self.account_actor.reserve_owned());
            tokio::select! {
                _ = async {
                    match composer_draft_persist_delay {
                        Some(delay) => executor::sleep(delay).await,
                        None => future::pending::<()>().await,
                    }
                } => {
                    self.flush_pending_composer_drafts().await;
                }
                _ = async {
                    match navigation_persist_delay {
                        Some(delay) => executor::sleep(delay).await,
                        None => future::pending::<()>().await,
                    }
                } => {
                    self.flush_pending_navigation().await;
                }
                _ = async {
                    match scheduled_send_delay {
                        Some(delay) => executor::sleep(delay).await,
                        None => future::pending::<()>().await,
                    }
                } => {
                    let before_state = self.state.clone();
                    if self.dispatch_due_scheduled_send().await {
                        self.publish_state_change(&before_state);
                    }
                }
                // #1427: one sleep for the whole delivery channel, on the core executor's
                // clock: the earliest dwell deadline, or an armed retry. The body is empty
                // because the top of the loop re-observes: waking is all this arm has to do,
                // and a late wake-up delivers the same rooms a punctual one would.
                _ = async {
                    match notification_delivery_delay {
                        Some(delay) => executor::sleep(delay).await,
                        None => future::pending::<()>().await,
                    }
                } => {}
                delivery_result = self.notification_delivery_outcome_rx.recv() => {
                    if let Some(delivery_result) = delivery_result {
                        let before_state = self.snapshot_tx.borrow().state.clone();
                        if self.record_notification_delivery_outcome(delivery_result).await {
                            self.publish_state_change(&before_state);
                        }
                    }
                }
                Some(gif_outcome) = self.gif_picker_outcome_rx.recv() => {
                    let before_state = self.snapshot_tx.borrow().state.clone();
                    if Box::pin(self.handle_gif_picker_async_outcome(gif_outcome)).await {
                        self.publish_state_change(&before_state);
                    }
                }
                settings_changed = receive_app_settings_update(&mut self.settings_updates) => {
                    if let Some(values) = settings_changed {
                        let prev_gif_picker = self.state.settings.values.gif_picker;
                        self.account_actor
                            .set_search_crawler_speed(values.search_crawler_speed);
                        // #2614: a reduction evicts now; an increase loads nothing.
                        crate::timeline::RoomHistoryBudget::global()
                            .set_capacity(values.room_history.inactive_room_capacity);
                        let before_state = self.state.clone();
                        let effects = self
                            .reduce_app_action(AppAction::AppSettingsSynchronized { values })
                            .await;
                        self.handle_ui_event_effects(&effects).await;
                        if self.state.settings.values.gif_picker != prev_gif_picker {
                            self.dispatch_settings_policy();
                            if self.state.settings.values.gif_picker.enabled {
                                self.spawn_gif_provider_key_hydration();
                            }
                        }
                        if self.state != before_state {
                            self.publish_state_change(&before_state);
                        }
                    }
                }
                lease_change = self.composer_draft_lease_changes.changed() => {
                    if lease_change.is_err() {
                        break;
                    }
                    let before_state = self.state.clone();
                    if self
                        .reconcile_composer_draft_lifecycle_after_permit_change()
                        .await
                    {
                        self.publish_state_change(&before_state);
                    }
                }
                rejected_request_id = self.composer_draft_rejected_rx.recv() => {
                    let Some(rejected_request_id) = rejected_request_id else {
                        break;
                    };
                    self.pending_composer_acceptances.remove(&rejected_request_id);
                }
                _ = self.view_scopes.reader_work_ready() => {
                    self.start_reader_work();
                }
                command = self.command_rx.recv() => {
                    let Some(command) = command else { break };
                    let loop_started = std::time::Instant::now();
                    let mut state_changed = match command_disposition(command) {
                        CommandDisposition::Handle(command) => self.handle_command(command).await,
                        CommandDisposition::Shutdown => break,
                    };
                    let mut handled = 1u32;
                    let mut shutdown = false;
                    // Coalesce at most 32 commands before returning to event
                    // selection. Check the cap before dequeuing. Shutdown is
                    // an ordered barrier: publish preceding changes, then stop
                    // without handling duplicate or later commands.
                    while handled < 32 {
                        let Ok(next) = self.command_rx.try_recv() else { break };
                        match command_disposition(next) {
                            CommandDisposition::Handle(next) => {
                                state_changed |= self.handle_command(next).await;
                                handled += 1;
                            }
                            CommandDisposition::Shutdown => {
                                shutdown = true;
                                break;
                            }
                        }
                    }
                    if state_changed {
                        // A command arm may have published an intent commit point
                        // already. Diff only from the latest published watch value so
                        // coalescing cannot duplicate that delta or skip later commands.
                        let published_state = self.snapshot_tx.borrow().state.clone();
                        self.publish_state_change(&published_state);
                    }
                    self.settle_command_admissions();
                    app_loop_trace("command", handled, 0, loop_started.elapsed());
                    if shutdown {
                        break;
                    }
                }
                // Guarded: without a deferred dispatch this arm is disabled,
                // so free mailbox capacity cannot spin the loop.
                permit = async {
                    match deferred_dispatch_permit {
                        Some(permit) => permit.await,
                        None => future::pending().await,
                    }
                }, if self.deferred_account_dispatch.is_pending() => {
                    self.deliver_deferred_account_dispatch(permit).await;
                }
                event_navigation_prepared = self.event_navigation_prepared_rx.recv() => {
                    if let Some(event_navigation_prepared) = event_navigation_prepared {
                        Box::pin(self.handle_event_navigation_prepared(event_navigation_prepared)).await;
                    } else {
                        break;
                    }
                }
                focused_projection = receive_focused_projection_commit(
                    &mut self.focused_projection_rx
                ) => {
                    if let Some(focused_projection) = focused_projection {
                        Box::pin(self.handle_focused_projection_commit(focused_projection)).await;
                    }
                }
                settled = self.pending_direct_thread_replies.next(), if !self.pending_direct_thread_replies.is_empty() => {
                    if let Some(settled) = settled {
                        self.handle_direct_thread_reply_settled(settled).await;
                    }
                }
                action_batch = receive_action_batch(
                    &mut self.action_rx,
                    #[cfg(any(test, feature = "test-hooks"))]
                    &mut self.injected_action_rx,
                ) => {
                    let Some((actions, batch_origin)) = action_batch else { break };
                    #[cfg(any(test, feature = "test-hooks"))]
                    let composer_draft_test_completions =
                        self.apply_pending_composer_draft_test_mutations().await;
                    Box::pin(self.commit_action_batch(actions, batch_origin)).await;
                    #[cfg(any(test, feature = "test-hooks"))]
                    for completion in composer_draft_test_completions {
                        let _ = completion.send(self.state.clone());
                    }
                }
            }
        }
        // Finish owned work before publishing completion, not merely enqueueing
        // AccountActor shutdown. Its acknowledgment follows child/store cleanup.
        let draft_flush_ok = self.flush_pending_composer_drafts().await;
        let navigation_flush_ok = self.flush_pending_navigation().await;
        for task in [
            &mut self.event_navigation_task,
            &mut self.event_navigation_deadline_task,
        ] {
            if let Some(mut task) = task.take() {
                task.abort();
                let _ = task.take().await;
            }
        }
        let (acknowledged, completion) = oneshot::channel();
        if !self
            .account_actor
            .send(AccountMessage::ShutdownWithAck { acknowledged })
            .await
        {
            return Err(CoreShutdownError::Incomplete);
        }
        match completion.await {
            Ok(true) if draft_flush_ok && navigation_flush_ok => Ok(()),
            Ok(_) | Err(_) => Err(CoreShutdownError::Incomplete),
        }
    }

    /// The single action-batch commit pipeline (#1060). Actor projections and
    /// AppActor-local navigation both enter here, so session/room guards,
    /// composer hydration, request correlation, publication, exactly-once
    /// room-intent settlement, projection generations, and ordered cleanup
    /// stay authoritative in one reducer turn.
    async fn commit_action_batch(
        &mut self,
        actions: Vec<AppAction>,
        batch_origin: ActionBatchOrigin,
    ) {
        let loop_started = std::time::Instant::now();
        let action_batch = actions.len() as u32;
        let before_state = self.state.clone();
        let clone_ms = loop_started.elapsed().as_millis();
        let mut state_changed = false;
        let mut pending_select_settlements = Vec::new();
        let mut post_projection_work: Vec<PostProjectionWork> = Vec::new();
        // #1060: the requested room (`None` for a Space) of AppActor-local
        // navigation whose enrichment is scheduled after publication.
        let mut local_navigation_target: Option<Option<String>> = None;
        // #1146: event navigations whose focused subscription failed in this
        // batch; settled after publication like select outcomes.
        let mut focused_subscription_failures = Vec::new();
        for action in actions {
            let Some(action) = normalize_activity_resolution_action(&self.state, action) else {
                continue;
            };
            if matches!(batch_origin, ActionBatchOrigin::LocalNavigation) {
                match &action {
                    AppAction::SelectRoom { room_id } => {
                        local_navigation_target = Some(Some(room_id.clone()));
                    }
                    AppAction::SelectSpace { .. } | AppAction::SelectSpaceWithoutRoom { .. } => {
                        local_navigation_target = Some(None)
                    }
                    _ => {}
                }
            }
            if let AppAction::SelectRoom { room_id } = &action
                && self
                    .pending_select
                    .get(room_id)
                    .is_none_or(|queue| queue.is_empty())
                && !batch_origin.is_test_injected()
            {
                // A cancelled internal selection has no request owner left;
                // do not let its delayed actor projection resurrect the room.
                continue;
            }
            // Load each session-owned view before later projections can
            // mutate it, unless an earlier action in this batch captured a
            // persistence fence that must be applied first post-commit.
            let navigation_load_fenced = post_projection_work
                .iter()
                .any(|(_, _, _, _, deferred, _)| deferred.has_navigation_persist());
            let composer_load_fenced = post_projection_work
                .iter()
                .any(|(_, _, _, _, deferred, _)| deferred.has_composer_draft_persist());
            let scheduled_load_fenced = post_projection_work
                .iter()
                .any(|(_, _, _, _, deferred, _)| deferred.has_scheduled_send_persist());
            if !navigation_load_fenced && !matches!(&action, AppAction::NavigationLoaded { .. }) {
                self.load_navigation_for_current_session().await;
            }
            if !composer_load_fenced {
                self.load_composer_drafts_for_current_session().await;
            }
            if !scheduled_load_fenced {
                self.load_scheduled_sends_for_current_session().await;
            }
            let action = guard_activity_resolution_completion(&self.state, action);
            let composer_acceptance = composer_acceptance_identity_for_action(&action);
            let trust_projection_transition = match &action {
                AppAction::AuthoritativeDeviceTrustChanged {
                    generation,
                    transition_id,
                    ..
                } => Some((*generation, *transition_id)),
                _ => None,
            };
            match &action {
                AppAction::ActivityRowsObserved { rows } => {
                    self.activity_projection.ingest(rows.clone());
                }
                AppAction::CanonicalActivityWindowReconciled {
                    room_id,
                    rows,
                    redacted_event_ids,
                    hidden_event_ids,
                } => {
                    self.activity_projection.reconcile_canonical_window(
                        room_id.clone(),
                        rows.clone(),
                        redacted_event_ids.clone(),
                        hidden_event_ids.clone(),
                    );
                }
                AppAction::CanonicalActivityWindowReleased { room_id } => {
                    self.activity_projection.release_canonical_window(room_id);
                }
                AppAction::ActivityResolutionRowsObserved { rows, .. } => {
                    self.activity_projection
                        .ingest_resolution_rows(rows.clone(), &self.state);
                }
                _ => {}
            }
            if self.cancelled_date_navigation_request_id.is_some() {
                // #1037: an accepted send superseded this date jump
                // while its server lookup was in flight. Drop the
                // account actor's atomic reply pair; nothing was
                // subscribed for it (#1060: AppActor subscribes only a
                // reduced reply).
                match &action {
                    AppAction::OpenFocusedContext { .. } => {
                        continue;
                    }
                    AppAction::EnterAnchoredTimeline { .. } => {
                        self.cancelled_date_navigation_request_id = None;
                        continue;
                    }
                    _ => {}
                }
            }
            if let (
                Some(projection_request_id),
                AppAction::OpenFocusedContext { room_id, event_id },
            ) = (self.pending_date_navigation_request_id, &action)
                && let Some(account_key) = self.current_account_key()
            {
                self.pending_focused_navigation = Some(PendingFocusedNavigation {
                    projection_request_id,
                    key: TimelineKey {
                        account_key,
                        kind: TimelineKind::Focused {
                            room_id: room_id.clone(),
                            event_id: event_id.clone(),
                        },
                    },
                    room_id: room_id.clone(),
                    event_id: event_id.clone(),
                    allow_live_fallback: true,
                    generation: None,
                });
            }
            if self.pending_date_navigation_request_id.is_some()
                && matches!(&action, AppAction::EnterAnchoredTimeline { .. })
            {
                // The account actor emits the legacy pair atomically;
                // retain only Open and wait for the WebView projection ACK.
                self.pending_date_navigation_request_id = None;
                continue;
            }
            if let AppAction::FocusedContextSubscriptionFailed {
                room_id,
                event_id,
                failure_kind,
                ..
            } = &action
                && let Some((request_id, generation)) =
                    self.focused_subscription_failure_owner(room_id, event_id)
            {
                focused_subscription_failures.push((request_id, generation, *failure_kind));
            }
            // For SelectRoom: capture observable facts BEFORE reduce so
            // we can classify the outcome afterwards and emit the
            // telemetry-lane IntentLifecycle event. Private-data-free:
            // we capture only boolean flags and a count.
            let select_intent_pre: Option<(String, bool, bool, bool, usize)> =
                if let AppAction::SelectRoom { room_id } = &action {
                    let session_ready = matches!(self.state.session, SessionState::Ready(_));
                    let found = self.state.rooms.iter().any(|r| r.room_id == *room_id);
                    let already =
                        self.state.navigation.active_room_id.as_deref() == Some(room_id.as_str());
                    let rooms_len = self.state.rooms.len();
                    Some((room_id.clone(), session_ready, found, already, rooms_len))
                } else {
                    None
                };
            // Actor-originated actions are post-side-effect
            // projections: the owner actor has already performed
            // the corresponding Matrix/store/sync operation.
            // AppActor owns AppCommand effects above; replaying
            // actor-projection effects here would double-execute
            // login, restore, sync, or recovery work.
            let active_room_before_reduce = self.state.navigation.active_room_id.clone();
            let room_timeline_before_reduce = self.current_room_timeline_key();
            let action_for_navigation_cleanup = action.clone();
            let (post_projection_effects, deferred_reducer_side_effects) =
                self.reduce_app_action_state(action);
            if deferred_reducer_side_effects.discards_composer_drafts() {
                // A destructive transition in this same reducer batch
                // supersedes draft saves captured by earlier actions.
                for (_, _, _, _, queued_deferred, _) in &mut post_projection_work {
                    queued_deferred.cancel_composer_draft_persist();
                }
            }
            let active_room_changed =
                active_room_before_reduce != self.state.navigation.active_room_id;
            let replacement_room_for_cleanup = navigation_replacement_room_for_cleanup(
                &action_for_navigation_cleanup,
                active_room_before_reduce.as_deref(),
                self.state.navigation.active_room_id.as_deref(),
            );
            let replacement_room_id_for_cleanup = replacement_room_for_cleanup
                .as_ref()
                .and_then(NavigationReplacementRoomForCleanup::room_id);
            let cancel_replaced_room_timeline_pagination =
                replacement_room_for_cleanup.as_ref().and_then(|_| {
                    cancel_replaced_room_timeline_pagination_key(
                        room_timeline_before_reduce.clone(),
                        replacement_room_id_for_cleanup,
                    )
                });
            let cancel_replaced_room_timeline_link_previews =
                replacement_room_for_cleanup.as_ref().and_then(|_| {
                    cancel_replaced_room_timeline_link_previews_key(
                        room_timeline_before_reduce.clone(),
                        replacement_room_id_for_cleanup,
                    )
                });
            let navigation_projection_generation = if active_room_changed {
                match self.navigation_projection_generation.checked_add(1) {
                    Some(generation) => {
                        self.navigation_projection_generation = generation;
                        Some(generation)
                    }
                    None => {
                        record(DiagnosticEvent::new(
                            DiagnosticLevel::Error,
                            "core.navigation",
                            "projection_generation_exhausted",
                        ));
                        None
                    }
                }
            } else {
                None
            };
            if matches!(
                action_for_navigation_cleanup,
                AppAction::SelectSpace { .. } | AppAction::SelectSpaceWithoutRoom { .. }
            ) {
                record(
                    DiagnosticEvent::new(DiagnosticLevel::Debug, "core.space.transition", "reduce")
                        .field(DiagnosticField::boolean(
                            "active_room_changed",
                            active_room_changed,
                        ))
                        .field(DiagnosticField::boolean(
                            "active_room_present",
                            self.state.navigation.active_room_id.is_some(),
                        ))
                        .field(DiagnosticField::boolean(
                            "cleanup_pending",
                            cancel_replaced_room_timeline_pagination.is_some()
                                || cancel_replaced_room_timeline_link_previews.is_some(),
                        ))
                        .field(DiagnosticField::count(
                            "rooms",
                            self.state.rooms.len() as u64,
                        ))
                        .field(DiagnosticField::count(
                            "projection_generation",
                            navigation_projection_generation.unwrap_or(0),
                        )),
                );
            }
            let mut navigation_projection_cause = None;
            if let Some((generation, transition_id)) = trust_projection_transition {
                let ready = matches!(self.state.session, SessionState::Ready(_));
                let locked = matches!(self.state.session, SessionState::Locked(_));
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Info,
                        "core.verification_admission",
                        if ready {
                            "trust_projection_reduced_ready"
                        } else if locked {
                            "trust_projection_reduced_locked"
                        } else {
                            "trust_projection_reduced_gated"
                        },
                    )
                    .field(DiagnosticField::count("generation", generation))
                    .field(DiagnosticField::count("transition_id", transition_id)),
                );
                let delivered = self
                    .account_actor
                    .send(AccountMessage::TrustProjectionApplied {
                        generation,
                        transition_id,
                        ready,
                        locked,
                    })
                    .await;
                record(
                    DiagnosticEvent::new(
                        if delivered {
                            DiagnosticLevel::Info
                        } else {
                            DiagnosticLevel::Warn
                        },
                        "core.verification_admission",
                        if delivered {
                            "trust_projection_ack_delivered"
                        } else {
                            "trust_projection_ack_delivery_failed"
                        },
                    )
                    .field(DiagnosticField::count("generation", generation))
                    .field(DiagnosticField::count("transition_id", transition_id)),
                );
            }
            // Capture the correlated request now, but settle its outcome after
            // the whole action batch has reduced. This keeps telemetry before
            // publication while ensuring a superseded intermediate room is not
            // reported as committed.
            let select_request_id = select_intent_pre.as_ref().and_then(|(room_id, ..)| {
                let request_id = self
                    .pending_select
                    .get_mut(room_id)
                    .and_then(|q| q.pop_front());
                if self
                    .pending_select
                    .get(room_id)
                    .map(|q| q.is_empty())
                    .unwrap_or(false)
                {
                    self.pending_select.remove(room_id);
                }
                request_id
            });
            if let Some((room_id, session_ready, found, already, rooms_len)) = select_intent_pre {
                let committed =
                    self.state.navigation.active_room_id.as_deref() == Some(room_id.as_str());
                record(
                    DiagnosticEvent::new(DiagnosticLevel::Debug, "core.intent", "select_reduce")
                        .field(DiagnosticField::boolean("found", found))
                        .field(DiagnosticField::boolean("session_ready", session_ready))
                        .field(DiagnosticField::count("rooms", rooms_len as u64))
                        .field(DiagnosticField::boolean("committed", committed)),
                );
                if let Some(request_id) = select_request_id {
                    pending_select_settlements.push((
                        request_id,
                        room_id,
                        session_ready,
                        found,
                        already,
                        rooms_len,
                        committed,
                    ));
                }
                if committed {
                    navigation_projection_cause = select_request_id;
                }
            }
            // Stage 1 keeps only synchronous state derivation before publish.
            // Every transport, cleanup, persistence, and UI effect from this
            // action is queued uniformly for the post-commit stage below.
            if let Some(activity_update) = self
                .activity_projection
                .update_action_for_open_state(&self.state)
            {
                let (activity_effects, activity_deferred) =
                    self.reduce_app_action_state(activity_update);
                post_projection_work.push((
                    activity_effects,
                    None,
                    None,
                    crate::timeline::NavigationProjectionCleanup::default(),
                    activity_deferred,
                    None,
                ));
            }
            post_projection_work.push((
                post_projection_effects,
                navigation_projection_generation,
                navigation_projection_cause,
                crate::timeline::NavigationProjectionCleanup {
                    cancel_pagination: cancel_replaced_room_timeline_pagination,
                    cancel_link_previews: cancel_replaced_room_timeline_link_previews,
                },
                deferred_reducer_side_effects,
                composer_acceptance,
            ));
            state_changed = true;
        }
        let published_generation = if state_changed {
            self.publish_state_change(&before_state)
        } else {
            self.state_generation
        };
        if let Some(requested_room_id) = local_navigation_target {
            // Scheduled before the terminal, never awaited by it.
            self.admit_navigation_enrichment(requested_room_id.as_deref());
        }
        let final_active_room_id = self.state.navigation.active_room_id.clone();
        for (request_id, room_id, session_ready, found, already, rooms_len, reduced_committed) in
            pending_select_settlements
        {
            let outcome = if !session_ready {
                IntentOutcome::FailedNoOp(IntentNoOpReason::SessionNotReady)
            } else if !found {
                IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState)
            } else if (already || reduced_committed)
                && final_active_room_id.as_deref() != Some(room_id.as_str())
            {
                IntentOutcome::FailedNoOp(IntentNoOpReason::Superseded)
            } else if already {
                IntentOutcome::BenignNoOp(IntentNoOpReason::AlreadyActive)
            } else if reduced_committed {
                IntentOutcome::Committed
            } else {
                IntentOutcome::FailedNoOp(IntentNoOpReason::RoomNotInState)
            };
            record(
                DiagnosticEvent::new(DiagnosticLevel::Debug, "core.intent", "lifecycle")
                    .field(DiagnosticField::request_id(
                        "request_id",
                        request_id.connection_id.0,
                        request_id.sequence,
                    ))
                    .field(DiagnosticField::count("rooms", rooms_len as u64))
                    .field(DiagnosticField::token(
                        "outcome",
                        intent_outcome_token(&outcome),
                    )),
            );
            self.handle_event_navigation_select_outcome(request_id, outcome)
                .await;
            self.emit(CoreEvent::IntentLifecycle {
                request_id,
                outcome,
                published_generation,
            });
        }

        for (request_id, generation, failure_kind) in focused_subscription_failures {
            self.settle_focused_subscription_failure(request_id, generation, failure_kind)
                .await;
        }

        // Only after publication and every terminal has been emitted may
        // cleanup, persistence, and other post-commit effects run.
        for (
            effects,
            navigation_projection_generation,
            navigation_projection_cause,
            navigation_cleanup,
            deferred_reducer_side_effects,
            composer_acceptance,
        ) in post_projection_work
        {
            let before_post_projection = self.state.clone();
            self.handle_post_projection_effects(
                &effects,
                navigation_projection_generation,
                navigation_projection_cause,
                navigation_cleanup,
            )
            .await;
            self.apply_deferred_reducer_side_effects(deferred_reducer_side_effects)
                .await;
            if let Some(identity) = composer_acceptance {
                self.pending_composer_acceptances
                    .retain(|_, pending| pending.identity != identity);
            }
            self.handle_ui_event_effects(&effects).await;
            if self.state != before_post_projection {
                self.publish_state_change(&before_post_projection);
            }
        }
        // Apply every captured persistence effect before loading the
        // final session's views. In particular, an old-account draft
        // save must not be overtaken by the new-account load.
        let before_post_commit_loads = self.state.clone();
        self.load_account_settings_for_current_session().await;
        self.load_room_preferences_for_current_session().await;
        self.load_room_activity_for_current_session().await;
        // A queued old-account navigation write must not be
        // overtaken by the new account's load (#971).
        self.flush_pending_navigation().await;
        self.load_navigation_for_current_session().await;
        self.load_composer_drafts_for_current_session().await;
        self.load_scheduled_sends_for_current_session().await;
        if self.state != before_post_commit_loads {
            self.publish_state_change(&before_post_commit_loads);
        }
        // #1061: live room-list and resolution updates can leave
        // open Activity with unattempted room-unread candidates.
        if self
            .activity_projection
            .has_unattempted_resolution_candidate(&self.state)
        {
            let before_activity_resolution = self.state.clone();
            self.start_activity_resolution().await;
            if self.state != before_activity_resolution {
                self.publish_state_change(&before_activity_resolution);
            }
        }
        app_loop_trace(
            batch_origin.trace_stage(),
            action_batch,
            clone_ms,
            loop_started.elapsed(),
        );
    }

    #[cfg(any(test, feature = "test-hooks"))]
    async fn apply_pending_composer_draft_test_mutations(
        &mut self,
    ) -> Vec<oneshot::Sender<AppState>> {
        let mut completions = Vec::new();
        while let Ok(mutation) = self.composer_draft_test_rx.try_recv() {
            #[cfg(test)]
            if let Some(pending) = mutation.pending_shutdown_persist {
                self.pending_composer_draft_persist = Some(pending);
                completions.push(mutation.completion);
                continue;
            }
            self.flush_pending_composer_drafts().await;
            let before_state = self.state.clone();
            let effects = self
                .reduce_app_action(AppAction::ComposerDraftsLoaded {
                    drafts: mutation.drafts,
                })
                .await;
            self.handle_ui_event_effects(&effects).await;
            self.publish_state_delta(&before_state);
            self.flush_pending_composer_drafts().await;
            let before_reconcile = self.state.clone();
            if self
                .reconcile_composer_draft_lifecycle_after_permit_change()
                .await
            {
                self.publish_state_delta(&before_reconcile);
            }
            self.flush_pending_composer_drafts().await;
            completions.push(mutation.completion);
        }
        completions
    }

    async fn load_room_preferences_for_current_session(&mut self) {
        let Some(key_id) = room_preferences_session_key(&self.state) else {
            self.room_preferences_loaded_for = None;
            return;
        };
        if self.room_preferences_loaded_for.as_ref() == Some(&key_id) {
            return;
        }

        let store = self.composer_draft_store_actor.clone();
        let load_key_id = key_id.clone();
        let preferences = executor::spawn_blocking(move || {
            store
                .load_room_preferences(&load_key_id)
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        let effects = reduce(
            &mut self.state,
            AppAction::RoomPreferencesLoaded { preferences },
        );
        self.room_preferences_loaded_for = Some(key_id);
        self.handle_ui_event_effects(&effects).await;
    }

    async fn load_account_settings_for_current_session(&mut self) {
        let Some(key_id) = account_settings_session_key(&self.state) else {
            if self.account_settings_loaded_for.take().is_some() {
                let effects = self
                    .reduce_app_action(AppAction::AccountSettingsLoaded {
                        values: koushi_state::AccountSettingsValues::default(),
                    })
                    .await;
                self.handle_ui_event_effects(&effects).await;
            }
            return;
        };
        if self.account_settings_loaded_for.as_ref() == Some(&key_id) {
            return;
        }
        self.account_settings_loaded_for = None;
        self.notification_delivery_sends.clear();
        self.notification_delivery =
            crate::notification_delivery::channel::NotificationDeliveryChannel::new();
        // Resolve the read before applying policy. An intermediate fallback
        // would invalidate caches and send policy updates even on a successful
        // load; those sends can also block the read behind a full mailbox.
        let account_store = self.composer_draft_store_actor.clone();
        let settings_store = self.settings_store.clone();
        let load_key_id = key_id.clone();
        let loaded = executor::spawn_blocking(move || {
            let legacy = settings_store
                .legacy_account_settings()
                .map_err(|_| koushi_protocol::failure::CoreFailure::StoreUnavailable)?;
            if let Some(legacy) = legacy {
                account_store.seed_account_settings_from_legacy(&load_key_id, &legacy)?;
            }
            let defaults = settings_store
                .legacy_notification_defaults()
                .map_err(|_| koushi_protocol::failure::CoreFailure::StoreUnavailable)?;
            account_store.migrate_account_notifications(&load_key_id, defaults)?;
            account_store.load_account_settings(&load_key_id)
        })
        .await;
        let values = match loaded {
            Ok(Ok(values)) => {
                self.account_settings_loaded_for = Some(key_id);
                values
            }
            Ok(Err(_)) | Err(_) => {
                record(DiagnosticEvent::new(
                    DiagnosticLevel::Warn,
                    "core.account_settings",
                    "load_failed",
                ));
                koushi_state::AccountSettingsValues::privacy_safe_fallback()
            }
        };
        let effects = self
            .reduce_app_action(AppAction::AccountSettingsLoaded { values })
            .await;
        self.handle_ui_event_effects(&effects).await;
    }

    async fn persist_room_preferences(&mut self, preferences: &koushi_state::RoomPreferencesState) {
        let Some(key_id) = room_preferences_session_key(&self.state) else {
            return;
        };
        let store = self.composer_draft_store_actor.clone();
        let preferences = preferences.clone();
        let _ =
            executor::spawn_blocking(move || store.save_room_preferences(&key_id, &preferences))
                .await;
    }

    /// Issue #1062: route a reducer-admitted Space children reload to the room
    /// actor. The reducer already put the slice in `Loading` under
    /// `generation`; if the command cannot be delivered, settle it as failed so
    /// the slice does not stay loading and the cached children remain. A live
    /// leave emits this inside the action-batch commit, so it never waits for
    /// AccountActor mailbox capacity (#1060).
    async fn forward_space_children_reload(&mut self, space_id: String, generation: u64) {
        let request_id = self.next_internal_request_id();
        if let deferred_dispatch::GuardedDispatch::Closed =
            self.dispatch_space_children_reload(request_id, space_id.clone(), generation)
        {
            let effects = self
                .reduce_app_action(AppAction::SpaceChildrenLoadFailed {
                    space_id,
                    generation,
                    failure: koushi_state::OperationFailureKind::Sdk,
                })
                .await;
            self.handle_ui_event_effects(&effects).await;
        }
    }

    fn next_internal_request_id(&mut self) -> RequestId {
        let sequence = self.next_internal_request_sequence;
        self.next_internal_request_sequence = self.next_internal_request_sequence.saturating_add(1);
        RequestId {
            connection_id: INTERNAL_RUNTIME_CONNECTION_ID,
            sequence,
        }
    }

    async fn start_activity_resolution(&mut self) {
        let Some(candidates) = ActivityProjection::resolution_candidates(&self.state) else {
            return;
        };
        let placeholder_room_ids = candidates.keys().cloned().collect::<BTreeSet<_>>();
        self.activity_projection
            .record_resolution_attempt(candidates);
        if placeholder_room_ids.is_empty() {
            return;
        }
        let total_unresolved_room_count = placeholder_room_ids.len().try_into().unwrap_or(u32::MAX);
        let requests = self
            .state
            .rooms
            .iter()
            .filter(|room| placeholder_room_ids.contains(room.room_id.as_str()))
            .map(|room| ActivityResolutionRequest {
                room_id: room.room_id.clone(),
                own_user_id: match &self.state.session {
                    SessionState::Ready(info) => info.user_id.clone(),
                    _ => String::new(),
                },
                fully_read_event_id: self
                    .state
                    .live_signals
                    .rooms
                    .get(&room.room_id)
                    .and_then(|signals| signals.fully_read_event_id.clone()),
            })
            .collect::<Vec<_>>();
        if requests.is_empty() {
            return;
        }
        self.activity_resolution_generation = self.activity_resolution_generation.saturating_add(1);
        let generation = self.activity_resolution_generation;
        let requests = cap_activity_resolution_requests(requests, generation);
        self.activity_projection
            .record_resolution_request_markers(&requests);
        let effects = self
            .reduce_app_action(AppAction::ActivityResolutionStarted {
                generation,
                unresolved_room_count: total_unresolved_room_count,
            })
            .await;
        self.handle_ui_event_effects(&effects).await;
        // #1060: this runs inside the action-batch commit, so the dispatch
        // must never wait for AccountActor mailbox capacity.
        if let deferred_dispatch::GuardedDispatch::Closed =
            self.dispatch_activity_resolution(generation, total_unresolved_room_count, requests)
        {
            // No task will settle this generation; keep it retryable.
            let effects = self
                .reduce_app_action(AppAction::ActivityResolutionFailed {
                    generation,
                    unresolved_room_count: total_unresolved_room_count,
                    kind: koushi_state::OperationFailureKind::Sdk,
                })
                .await;
            self.handle_ui_event_effects(&effects).await;
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    async fn handle_qa_command(&mut self, command: CoreQaCommand) -> bool {
        match command {
            CoreQaCommand::SetLocalDeviceBlacklisted {
                request_id: _,
                target,
                room_id,
                acknowledged,
            } => {
                let _ = self
                    .account_actor
                    .send(
                        crate::account::AccountMessage::QaSetLocalDeviceBlacklisted {
                            target,
                            room_id,
                            acknowledged,
                        },
                    )
                    .await;
            }
            CoreQaCommand::RefreshDeviceKeysAndAssertKnown {
                request_id: _,
                target,
                acknowledged,
            } => {
                let _ = self
                    .account_actor
                    .send(
                        crate::account::AccountMessage::QaRefreshDeviceKeysAndAssertKnown {
                            target,
                            acknowledged,
                        },
                    )
                    .await;
            }
            CoreQaCommand::AssertInboundSessionsStartAtZero {
                request_id: _,
                room_id,
                acknowledged,
            } => {
                let _ = self
                    .account_actor
                    .send(
                        crate::account::AccountMessage::QaAssertInboundSessionsStartAtZero {
                            room_id,
                            acknowledged,
                        },
                    )
                    .await;
            }
            CoreQaCommand::SyncOnce { request_id } => {
                let _ = self
                    .account_actor
                    .send(crate::account::AccountMessage::QaSyncOnce { request_id })
                    .await;
            }
        }
        false
    }

    /// Returns whether `AppState` changed.
    async fn handle_command(&mut self, envelope: CoreCommandEnvelope) -> bool {
        // Test-only causal fence: the command is being handled, so the run
        // loop cannot deliver a deferred dispatch until it returns.
        #[cfg(test)]
        self.deferred_account_dispatch.observe("command");
        match envelope {
            CoreCommandEnvelope::ReaderPrepared(prepared) => {
                self.handle_reader_prepared(prepared);
                false
            }
            #[cfg(test)]
            CoreCommandEnvelope::ResolveReceiptWindow {
                source,
                window,
                response,
            } => Box::pin(self.handle_resolve_receipt_window(source, window, response)).await,
            CoreCommandEnvelope::ReadReceiptWindow {
                source,
                start,
                limit,
                response,
            } => Box::pin(self.handle_read_receipt_window(source, start, limit, response)).await,
            CoreCommandEnvelope::RetentionDiagnostics(response) => {
                Box::pin(self.handle_retention_diagnostics(response)).await
            }
            CoreCommandEnvelope::TimelineResidencyDiagnostics(response) => {
                Box::pin(self.handle_timeline_residency_diagnostics(response)).await
            }
            CoreCommandEnvelope::DirectSessionAccessToken { expected, response } => {
                if matches!(&self.state.session, SessionState::Ready(actual) if actual.user_id == expected.user_id && actual.device_id == expected.device_id && actual.homeserver == expected.homeserver)
                    && let Some(revision) = self.session_revision
                {
                    let SessionState::Ready(expected) = self.state.session.clone() else {
                        unreachable!()
                    };
                    if let Err(error) =
                        self.account_actor
                            .try_send(AccountMessage::DirectSessionAccessToken {
                                expected,
                                revision,
                                response,
                            })
                        && let AccountMessage::DirectSessionAccessToken { response, .. } =
                            error.into_inner()
                    {
                        let _ = response.send(Err(
                            crate::session_access_token::SessionAccessTokenError::Unavailable,
                        ));
                    }
                } else {
                    let _ = response.send(Err(
                        crate::session_access_token::SessionAccessTokenError::AccountInactive,
                    ));
                }
                false
            }
            CoreCommandEnvelope::ValidateSessionAccessToken {
                expected,
                revision,
                response,
            } => {
                let _ = response.send(matches!(&self.state.session, SessionState::Ready(actual) if actual.user_id == expected.user_id && actual.device_id == expected.device_id && actual.homeserver == expected.homeserver) && self.session_revision == Some(revision));
                false
            }
            CoreCommandEnvelope::DirectRecentActivity { response } => {
                let _ = response.send(self.read_recent_activity());
                false
            }
            CoreCommandEnvelope::DirectSearch {
                query,
                room_ids,
                response,
            } => Box::pin(self.handle_direct_search(query, room_ids, response)).await,
            CoreCommandEnvelope::DirectAttachment {
                room_id,
                event_id,
                thumbnail,
                response,
            } => {
                Box::pin(self.handle_direct_attachment(room_id, event_id, thumbnail, response))
                    .await
            }
            CoreCommandEnvelope::DirectRoomMessages {
                room_id,
                limit,
                from,
                response,
            } => Box::pin(self.handle_direct_room_messages(room_id, limit, from, response)).await,
            CoreCommandEnvelope::DirectMessageAction { request, response } => {
                Box::pin(self.handle_direct_message_action(request, response)).await
            }
            CoreCommandEnvelope::DirectComposerDraft {
                request_id,
                request,
                response,
            } => {
                let result = Box::pin(self.handle_assistant_draft(request_id, request)).await;
                let staged = result.is_ok();
                let _ = response.send(result);
                staged
            }
            #[cfg(any(test, feature = "test-hooks"))]
            CoreCommandEnvelope::FlushActorActionsForTesting(acknowledged) => {
                Box::pin(self.handle_flush_actor_actions_for_testing(acknowledged)).await
            }
            envelope => Box::pin(self.handle_public_command(envelope)).await,
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    async fn handle_flush_actor_actions_for_testing(
        &mut self,
        acknowledged: oneshot::Sender<()>,
    ) -> bool {
        {
            let published_state = self.snapshot_tx.borrow().state.clone();
            if self.state != published_state {
                self.publish_state_change(&published_state);
            }
        }
        while let Ok(actions) = self.action_rx.try_recv() {
            let composer_draft_test_completions =
                Box::pin(self.apply_pending_composer_draft_test_mutations()).await;
            Box::pin(self.commit_action_batch(actions, ActionBatchOrigin::Actor)).await;
            for completion in composer_draft_test_completions {
                let _ = completion.send(self.state.clone());
            }
        }
        let _ = acknowledged.send(());
        false
    }

    /// #1644: stage an MCP assistant draft. Every guard runs before the
    /// reducer, so a refused draft changes nothing; the reducer repeats the
    /// state guards it can see.
    async fn handle_assistant_draft(
        &mut self,
        request_id: RequestId,
        request: crate::direct_operations::AssistantDraftRequest,
    ) -> Result<
        crate::direct_operations::StagedAssistantDraft,
        crate::direct_operations::AssistantDraftFailure,
    > {
        use crate::direct_operations::{AssistantDraftFailure, StagedAssistantDraft};
        let Some(account) = composer_draft_session_key(&self.state) else {
            return Err(AssistantDraftFailure::AccountInactive);
        };
        if !matches!(
            &self.composer_draft_load_status,
            ComposerDraftLoadStatus::Loaded(loaded) if *loaded == account
        ) {
            return Err(AssistantDraftFailure::Unavailable);
        }
        let room_id = match &request.target {
            koushi_state::ComposerTarget::Main { room_id }
            | koushi_state::ComposerTarget::Thread { room_id, .. } => room_id,
        };
        if !self.state.rooms.iter().any(|room| &room.room_id == room_id) {
            return Err(AssistantDraftFailure::RoomNotFound);
        }
        let open_composer_pending = match &request.target {
            koushi_state::ComposerTarget::Main { room_id } => {
                self.state.timeline.room_id.as_deref() == Some(room_id.as_str())
                    && self
                        .state
                        .timeline
                        .composer
                        .pending_transaction_id
                        .is_some()
            }
            koushi_state::ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => matches!(
                &self.state.thread,
                koushi_state::ThreadPaneState::Open {
                    room_id: open_room,
                    root_event_id: open_root,
                    composer,
                    ..
                } if open_room == room_id
                    && open_root == root_event_id
                    && composer.pending_transaction_id.is_some()
            ),
        };
        let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
            account,
            target: request.target.clone(),
        };
        // #1905: `replace` overwrites only a target that still holds exactly the
        // draft an assistant staged; the user's own text never reaches here.
        let replaceable = request.replace
            && self
                .state
                .composer_drafts
                .assistant_draft_is_untouched(&request.target);
        if (!self.state.composer_drafts.target_is_empty(&request.target) && !replaceable)
            || open_composer_pending
            || self.composer_draft_leases.has_command_permit(&scope)
        {
            return Err(AssistantDraftFailure::Conflict);
        }
        let target = request.target.clone();
        let before = self.composer_draft_revision(&target);
        let effects = Box::pin(self.reduce_app_action(AppAction::AssistantDraftStaged {
            target: request.target,
            document: request.document,
            client_name: request.client_name,
            replace: request.replace,
            reply_to_event_id: request.reply_to_event_id,
        }))
        .await;
        Box::pin(self.handle_app_effects(request_id, effects)).await;
        // The write is what the revision says: a refusal anywhere in the reducer
        // leaves it where it was, and a replaced draft keeps content, so the
        // stored revision is the only answer that cannot be stale.
        let revision = self.composer_draft_revision(&target);
        match revision > before {
            true => Ok(StagedAssistantDraft { revision }),
            false => Err(AssistantDraftFailure::Conflict),
        }
    }

    fn composer_draft_revision(
        &self,
        target: &koushi_state::ComposerTarget,
    ) -> koushi_state::ComposerDraftRevision {
        match target {
            koushi_state::ComposerTarget::Main { room_id } => {
                self.state.composer_drafts.room_revision(room_id)
            }
            koushi_state::ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => self
                .state
                .composer_drafts
                .thread_revision(room_id, root_event_id),
        }
    }

    fn read_recent_activity(
        &mut self,
    ) -> Result<
        crate::direct_activity::RecentActivitySnapshot,
        crate::direct_activity::RecentActivityFailure,
    > {
        let SessionState::Ready(session) = &self.state.session else {
            return Err(crate::direct_activity::RecentActivityFailure::AccountInactive);
        };
        let session = session.clone();
        let session_revision = self
            .session_revision
            .ok_or(crate::direct_activity::RecentActivityFailure::AccountInactive)?;
        let (recent, _, _) = self.activity_projection.snapshot(&self.state);
        Ok(crate::direct_activity::RecentActivitySnapshot {
            session,
            session_revision,
            session_epoch: self.state.session_disclosure_epoch,
            notification_modes: recent
                .rows
                .iter()
                .map(|row| {
                    (
                        row.room_id.clone(),
                        self.state
                            .room_notification_settings
                            .get(&row.room_id)
                            .map(|settings| settings.mode)
                            .unwrap_or_default(),
                    )
                })
                .collect(),
            rows: recent.rows,
        })
    }

    #[cfg(test)]
    async fn handle_resolve_receipt_window(
        &mut self,
        source: koushi_protocol::view::ReceiptSourceRef,
        mut window: crate::timeline::RawReceiptWindow,
        response: oneshot::Sender<
            Result<crate::timeline::ResolvedReceiptWindow, crate::view_scope_lifecycle::ScopeError>,
        >,
    ) -> bool {
        if response.is_closed() {
            return false;
        }
        if let Err(error) = window.source_revision() {
            let _ = response.send(Err(error));
            return false;
        }
        let Some(_source_lease) = window.acquire_source() else {
            let _ = response.send(Err(
                crate::view_scope_lifecycle::ScopeError::SourceUnavailable,
            ));
            return false;
        };
        if let SessionState::Ready(info) = &self.state.session
            && info.user_id == source.timeline.key.account_key.0
        {
            window.resolve_profiles(
                &self.state.profile,
                source.timeline.key.room_id(),
                Some(&info.user_id),
            );
            // Receipt changes may race profile projection on another executor.
            // Recheck before enqueue; scoped installation still needs its revision fence.
            let window = window.into_resolved(koushi_state::resolve_catalog_locale(
                &self.state.settings.values.locale,
            ));
            let current = window.acquire_source().is_some();
            let _ = response.send(if current {
                Ok(window)
            } else {
                Err(crate::view_scope_lifecycle::ScopeError::SourceUnavailable)
            });
        } else {
            let _ = response.send(Err(
                crate::view_scope_lifecycle::ScopeError::InactiveSession,
            ));
        }
        false
    }

    async fn handle_retention_diagnostics(
        &mut self,
        response: oneshot::Sender<Option<crate::search::AccountRetentionDiagnostics>>,
    ) -> bool {
        // A diagnostic sample changes no app state: never report state
        // changed, so the command loop skips the state-delta publication work.
        // The forward is bounded; on timeout the sender is dropped and the
        // caller's bounded wait settles as unavailable.
        let _ = crate::executor::timeout(
            std::time::Duration::from_millis(EXPORT_SAMPLE_REPLY_TIMEOUT_MS),
            self.account_actor
                .send(AccountMessage::SearchRetentionDiagnostics { response }),
        )
        .await;
        false
    }

    async fn handle_timeline_residency_diagnostics(
        &mut self,
        response: oneshot::Sender<Option<crate::timeline::TimelineResidencyDiagnostics>>,
    ) -> bool {
        // A diagnostic sample changes no app state: never report state
        // changed, so the command loop skips the state-delta publication work.
        // Enqueued without waiting for mailbox capacity (#1060): an export must
        // never hold AppActor's loop, so a full mailbox settles the caller's
        // bounded wait as unavailable instead.
        let _ = self
            .account_actor
            .try_send(AccountMessage::TimelineResidencyDiagnostics { response });
        false
    }

    /// Route one direct (non-GUI) attachment fetch to the account runtime
    /// (#1524). Only session readiness and the reply live here: the account
    /// actor resolves the room and event from its session, so no timeline
    /// subscription or cached media entry is involved.
    async fn handle_direct_attachment(
        &mut self,
        room_id: String,
        event_id: String,
        thumbnail: bool,
        response: oneshot::Sender<Result<FetchedAttachment, AttachmentFetchFailure>>,
    ) -> bool {
        if response.is_closed() {
            return false;
        }
        if is_ready_session_for_commands(&self.state.session) {
            let _ = self
                .account_actor
                .send(AccountMessage::DirectAttachment {
                    room_id,
                    event_id,
                    thumbnail,
                    response,
                })
                .await;
        } else {
            let _ = response.send(Err(AttachmentFetchFailure::AccountInactive));
        }
        false
    }

    /// Route one direct (non-GUI) room read to the account runtime (#1530).
    ///
    /// The runtime only decides session readiness; the account actor owns the
    /// bounded read and the reply. No app action is reduced, so an open room's
    /// timeline and scroll position cannot change.
    /// Route one direct (non-GUI) message read or action to the account (#1628).
    ///
    /// The runtime decides session readiness and the session's send admission
    /// (#1737); the account actor owns the bounded execution, the reaction lane,
    /// and the reply. No app action is reduced and no timeline actor is mounted,
    /// except the thread reply reveal below (#1853), which opens that thread's
    /// pane in the room the main pane displays and marks the outcome.
    async fn handle_direct_message_action(
        &mut self,
        request: crate::direct_operations::DirectMessageRequest,
        response: oneshot::Sender<
            Result<
                crate::direct_operations::DirectMessageResponse,
                crate::direct_operations::DirectMessageFailure,
            >,
        >,
    ) -> bool {
        if response.is_closed() {
            return false;
        }
        if is_ready_session_for_commands(&self.state.session) {
            // #1737: these direct mutations bypass the timeline send queue, so
            // they honour the same send admission themselves. Reading a message
            // source stays available.
            if !matches!(
                request,
                crate::direct_operations::DirectMessageRequest::Read { .. }
            ) && !self.state.conversation_access().send_admitted
            {
                let _ = response.send(Err(
                    crate::direct_operations::DirectMessageFailure::SendNotAdmitted,
                ));
                return false;
            }
            // #1853: a thread reply settles here instead of at the caller, so
            // the runtime can open the thread's pane first when that thread
            // belongs to the room this account's main pane displays.
            let response = match &request {
                crate::direct_operations::DirectMessageRequest::ThreadReply { room_id, .. } => {
                    let (settled_tx, settled_rx) = oneshot::channel();
                    let room_id = room_id.clone();
                    let session_revision = self.session_revision;
                    let caller = response;
                    self.pending_direct_thread_replies
                        .push(Box::pin(async move {
                            let result = settled_rx.await.unwrap_or(Err(
                                crate::direct_operations::DirectMessageFailure::AccountInactive,
                            ));
                            PendingDirectThreadReply {
                                room_id,
                                session_revision,
                                caller,
                                result,
                            }
                        }));
                    settled_tx
                }
                _ => response,
            };
            let _ = self
                .account_actor
                .send(AccountMessage::DirectMessageAction { request, response })
                .await;
        } else {
            let _ = response.send(Err(
                crate::direct_operations::DirectMessageFailure::AccountInactive,
            ));
        }
        false
    }

    /// #1853: answer one settled direct thread reply.
    ///
    /// The pane opens only when the thread's room is the room this account's
    /// main pane displays: the account, the selected Space and the selected
    /// room stay untouched, so the user's view does not move. Every other case
    /// answers the send result unchanged, and the caller can tell the two apart
    /// by `thread_pane`.
    ///
    /// Returns a boxed future so the run loop's frame holds one pointer instead
    /// of this whole settlement (#1554 stack budget).
    fn handle_direct_thread_reply_settled<'a>(
        &'a mut self,
        settled: PendingDirectThreadReply,
    ) -> futures_util::future::BoxFuture<'a, ()> {
        Box::pin(async move {
            let PendingDirectThreadReply {
                room_id,
                session_revision,
                caller,
                result,
            } = settled;
            let result = match result {
                Ok(crate::direct_operations::DirectMessageResponse::ThreadReply(mut outcome)) => {
                    use crate::direct_operations::DirectThreadPaneOutcome as Pane;
                    let targeted =
                        self.thread_pane_targets(&room_id, &outcome.thread_root_event_id);
                    let shown_room =
                        self.state.timeline.room_id.as_deref() == Some(room_id.as_str());
                    let pane = if session_revision != self.session_revision {
                        // The room this send was made for is no longer the one
                        // the pane would cover.
                        Pane::SessionChanged
                    } else if !self.account_work.is_selected_account() {
                        // Another account tab is the one on screen: this
                        // account's hidden pane is left untouched.
                        Pane::BackgroundAccount
                    } else if targeted {
                        // A pane already on this thread keeps its composer and
                        // its staged uploads: re-opening it would reinitialize
                        // both, and it already shows the thread replied to.
                        Pane::Opened
                    } else if !shown_room {
                        Pane::OtherRoom
                    } else {
                        let request_id = self.next_internal_request_id();
                        let opened = Box::pin(self.open_thread_pane(
                            request_id,
                            room_id.clone(),
                            outcome.thread_root_event_id.clone(),
                            ThreadOpenIntent::ExistingThread,
                        ))
                        .await;
                        if opened {
                            let published_state = self.snapshot_tx.borrow().state.clone();
                            self.publish_state_change(&published_state);
                            Pane::Opened
                        } else if self.state.timeline.room_id.as_deref() == Some(room_id.as_str()) {
                            // The reducer refused the open with the room still
                            // on screen, so the session admitted nothing.
                            Pane::SessionChanged
                        } else {
                            Pane::OtherRoom
                        }
                    };
                    outcome.thread_pane = Some(pane);
                    Ok(crate::direct_operations::DirectMessageResponse::ThreadReply(outcome))
                }
                other => other,
            };
            let _ = caller.send(result);
        })
    }

    async fn handle_direct_room_messages(
        &mut self,
        room_id: String,
        limit: u32,
        from: Option<String>,
        response: oneshot::Sender<
            Result<
                koushi_protocol::event::RoomMessagesPage,
                crate::direct_operations::RoomMessagesFailure,
            >,
        >,
    ) -> bool {
        if response.is_closed() {
            return false;
        }
        if is_ready_session_for_commands(&self.state.session) {
            let _ = self
                .account_actor
                .send(AccountMessage::DirectRoomMessages {
                    room_id,
                    limit,
                    from,
                    response,
                })
                .await;
        } else {
            let _ = response.send(Err(
                crate::direct_operations::RoomMessagesFailure::AccountInactive,
            ));
        }
        false
    }

    /// Route one direct (non-GUI) search to the account runtime (#1524).
    ///
    /// The runtime only decides session readiness and carries the account's
    /// search content policy; the account actor owns the bounded execution and
    /// the reply. No app action is reduced, so GUI search state cannot change.
    async fn handle_direct_search(
        &mut self,
        query: String,
        room_ids: Vec<String>,
        response: oneshot::Sender<
            Result<
                Vec<koushi_protocol::event::SearchResultItem>,
                crate::search::DirectSearchFailure,
            >,
        >,
    ) -> bool {
        if response.is_closed() {
            return false;
        }
        if is_ready_session_for_commands(&self.state.session) {
            let content_policy = self.state.settings.values.search_crawler.clone();
            let _ = self
                .account_actor
                .send(AccountMessage::DirectSearch {
                    query,
                    room_ids,
                    content_policy,
                    response,
                })
                .await;
        } else {
            let _ = response.send(Err(crate::search::DirectSearchFailure::AccountInactive));
        }
        false
    }

    async fn handle_read_receipt_window(
        &mut self,
        source: koushi_protocol::view::ReceiptSourceRef,
        start: u64,
        limit: koushi_protocol::view::ReaderWindowLimit,
        response: oneshot::Sender<
            Result<crate::timeline::RawReceiptWindow, crate::view_scope_lifecycle::ScopeError>,
        >,
    ) -> bool {
        if response.is_closed() {
            return false;
        }
        if is_ready_session_for_commands(&self.state.session) {
            let _ = self
                .account_actor
                .send(AccountMessage::ReadReceiptWindow {
                    source,
                    start,
                    limit,
                    response,
                })
                .await;
        } else {
            let _ = response.send(Err(
                crate::view_scope_lifecycle::ScopeError::InactiveSession,
            ));
        }
        false
    }

    async fn handle_public_command(&mut self, envelope: CoreCommandEnvelope) -> bool {
        let (command, composer_permit, admission) = match envelope {
            CoreCommandEnvelope::Public {
                command,
                composer_permit,
                admission,
            } => (command, composer_permit, admission),
            #[cfg(any(test, feature = "test-hooks"))]
            CoreCommandEnvelope::Qa(command) => return self.handle_qa_command(command).await,
            CoreCommandEnvelope::ReaderPrepared(_)
            | CoreCommandEnvelope::ReadReceiptWindow { .. } => {
                unreachable!("internal command routed to public handler")
            }
            CoreCommandEnvelope::RetentionDiagnostics(_) => {
                unreachable!("internal command routed to public handler")
            }
            CoreCommandEnvelope::TimelineResidencyDiagnostics(_) => {
                unreachable!("internal command routed to public handler")
            }
            CoreCommandEnvelope::DirectSearch { .. }
            | CoreCommandEnvelope::DirectAttachment { .. }
            | CoreCommandEnvelope::DirectRoomMessages { .. }
            | CoreCommandEnvelope::DirectMessageAction { .. }
            | CoreCommandEnvelope::DirectComposerDraft { .. }
            | CoreCommandEnvelope::DirectRecentActivity { .. }
            | CoreCommandEnvelope::DirectSessionAccessToken { .. }
            | CoreCommandEnvelope::ValidateSessionAccessToken { .. } => {
                unreachable!("internal command routed to public handler")
            }
            #[cfg(test)]
            CoreCommandEnvelope::ResolveReceiptWindow { .. } => {
                unreachable!("internal command routed to public handler")
            }
            #[cfg(any(test, feature = "test-hooks"))]
            CoreCommandEnvelope::FlushActorActionsForTesting(_) => {
                unreachable!("internal command routed to public handler")
            }
        };
        if let Some(admission) = admission {
            self.pending_command_admissions.push(admission);
        }
        debug_assert_eq!(
            command.composer_draft_scope().is_some(),
            composer_permit.is_some(),
            "composer revision commands must enter AppActor with an exact permit"
        );
        let mut composer_permit = composer_permit;
        let command_request_id = command.request_id();
        if command.composer_draft_scope().is_some()
            && !composer_draft_session_key(&self.state).is_some_and(|key_id| {
                matches!(
                    &self.composer_draft_load_status,
                    ComposerDraftLoadStatus::Loaded(loaded_key) if loaded_key == &key_id
                )
            })
        {
            self.emit(CoreEvent::OperationFailed {
                request_id: command_request_id,
                failure: CoreFailure::StoreUnavailable,
            });
            return false;
        }
        if command.requires_ready_session()
            && !is_ready_session_for_commands(&self.state.session)
            && !is_verification_gate_command(&command, &self.state.session)
        {
            trace_runtime_sync!(
                "command_rejected",
                [
                    DiagnosticField::request_id(
                        "request_id",
                        command.request_id().connection_id.0,
                        command.request_id().sequence
                    ),
                    DiagnosticField::token("reason", "session_required"),
                    DiagnosticField::token("action", "emit_operation_failed"),
                ],
                "request_id={} reason=session_required action=emit_operation_failed",
                runtime_request_id_trace_label(command.request_id())
            );
            self.emit(CoreEvent::OperationFailed {
                request_id: command_request_id,
                failure: CoreFailure::SessionRequired,
            });
            if let Some((request_id, kind)) = native_artifact_for_command(&command) {
                self.account_actor
                    .unregister_native_artifact(request_id, kind);
            }
            return false;
        }
        let readiness_refusal = if command.requires_authoritative_read_state()
            && !self.state.conversation_access().list_authoritative
        {
            // #1737: a provisional cache projection may omit or misorder the
            // newest events, so writing a fully-read marker from it would claim
            // more than this device knows.
            Some((
                "read_state_not_authoritative",
                CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::Forbidden,
                },
            ))
        } else if command.requires_send_admission()
            && !self.state.conversation_access().send_admitted
        {
            // #1737: a restored session may read its cached conversations before
            // Secure Backup admission, but nothing is written to the server from
            // that read-only surface. The projected Secure Backup gate is the
            // reason; this refusal covers every room kind, including plaintext
            // rooms the startup screen used to hide entirely.
            Some((
                "secure_backup_required",
                CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::SecureBackupRequired,
                },
            ))
        } else {
            None
        };
        if let Some((reason, failure)) = readiness_refusal {
            trace_runtime_sync!(
                "command_rejected",
                [
                    DiagnosticField::request_id(
                        "request_id",
                        command.request_id().connection_id.0,
                        command.request_id().sequence
                    ),
                    DiagnosticField::token("reason", reason),
                    DiagnosticField::token("action", "emit_operation_failed"),
                ],
                "request_id={} reason={} action=emit_operation_failed",
                runtime_request_id_trace_label(command.request_id()),
                reason
            );
            self.emit(CoreEvent::OperationFailed {
                request_id: command_request_id,
                failure,
            });
            if let Some((request_id, kind)) = native_artifact_for_command(&command) {
                self.account_actor
                    .unregister_native_artifact(request_id, kind);
            }
            return false;
        }
        // #1848: only an explicit CloseFocusedContext restores the selection a
        // cancelled navigation displaced; other supersessions keep their own.
        let cancelled_prior_selection = if command_supersedes_event_navigation(&command) {
            self.cancel_event_navigation_owner().await
        } else {
            None
        };

        match command {
            CoreCommand::Account(account_command) => {
                if let AccountCommand::LoginPassword { request_id, .. }
                | AccountCommand::CompleteOidcLogin { request_id, .. } = &account_command
                    && !matches!(
                        self.state.session,
                        SessionState::SignedOut | SessionState::Authenticating { .. }
                    )
                {
                    self.emit(CoreEvent::OperationFailed {
                        request_id: *request_id,
                        failure: CoreFailure::SessionRequired,
                    });
                    return false;
                }
                let current_session_status_already_checking = matches!(
                    self.state.current_session_status,
                    koushi_state::CurrentSessionStatusState::Checking { .. }
                );
                let effects =
                    if let Some(action) = account_command_projected_action(&account_command) {
                        self.reduce_app_action(action).await
                    } else {
                        Vec::new()
                    };
                let projected_state_changed = !effects.is_empty();
                if matches!(
                    &account_command,
                    AccountCommand::RefreshCurrentSessionStatus { .. }
                ) {
                    self.handle_app_effects(command_request_id, effects).await;
                    if let Some(event) = current_session_status_noop_event(
                        command_request_id,
                        current_session_status_already_checking,
                        self.state_generation,
                    ) {
                        self.emit(event);
                    }
                    return projected_state_changed;
                }
                self.handle_ui_event_effects(&effects).await;
                if matches!(&account_command, AccountCommand::SavedMessages { .. })
                    && let koushi_state::SavedMessagesOperationState::Failed {
                        request_id,
                        failure_kind,
                        ..
                    } = self.state.saved_messages.operation
                    && request_id == command_request_id.sequence
                {
                    self.emit(CoreEvent::OperationFailed {
                        request_id: command_request_id,
                        failure: CoreFailure::SavedMessagesOperationFailed { kind: failure_kind },
                    });
                    return projected_state_changed;
                }
                let requires_projection_acceptance = matches!(
                    &account_command,
                    AccountCommand::BootstrapSecureBackup { .. }
                        | AccountCommand::ChangeSecureBackupPassphrase { .. }
                        | AccountCommand::ConfirmSecureBackupRecoveryKeySaved { .. }
                        | AccountCommand::RestoreSession { .. }
                        | AccountCommand::RestoreLastSession { .. }
                        | AccountCommand::ResetLocalData { .. }
                        | AccountCommand::StartDeviceCleanup { .. }
                        | AccountCommand::SubmitDeviceCleanupUia { .. }
                        | AccountCommand::EraseDeviceCleanupLocalDataAnyway { .. }
                        | AccountCommand::ChangePassword { .. }
                        | AccountCommand::DeactivateAccount { .. }
                        | AccountCommand::SignOutOtherSessions { .. }
                        | AccountCommand::SubmitAccountManagementUia { .. }
                        | AccountCommand::SubmitRecovery { .. }
                        | AccountCommand::StartSessionBootstrap { .. }
                        | AccountCommand::StartOwnUserSas { .. }
                        | AccountCommand::ExportHistory { .. }
                        | AccountCommand::RetryHistoryExport { .. }
                        // Verify user must not start an SDK flow the reducer
                        // refused (another verification is active) (#1024).
                        | AccountCommand::ContactSecurity {
                            request: koushi_protocol::command::ContactSecurityRequest::RequestVerification { .. },
                            ..
                        }
                );
                let should_route = !requires_projection_acceptance || projected_state_changed;
                if !should_route {
                    let failure =
                        secure_backup_setup_projection_failure(&self.state, &account_command)
                            .or_else(|| history_export_projection_failure(&account_command))
                            .or_else(|| {
                                contact_security_projection_failure(&self.state, &account_command)
                            })
                            .or_else(|| {
                                account_management_projection_failure(&self.state, &account_command)
                            })
                            .unwrap_or(CoreFailure::SessionRequired);
                    self.emit(CoreEvent::OperationFailed {
                        request_id: command_request_id,
                        failure,
                    });
                    if let Some((request_id, kind)) =
                        native_artifact_for_account_command(&account_command)
                    {
                        self.account_actor
                            .unregister_native_artifact(request_id, kind);
                    }
                    return false;
                }
                // Route to AccountActor; it will produce AppActions and
                // CoreEvents. AppActor does not immediately know the result —
                // it observes it via the action channel.
                let native_artifact = native_artifact_for_account_command(&account_command);
                let message = match account_command {
                    AccountCommand::ExportHistory {
                        request_id,
                        request,
                    } => AccountMessage::ExportHistory {
                        request_id,
                        request,
                        locale: koushi_state::resolve_catalog_locale(
                            &self.state.settings.values.locale,
                        ),
                    },
                    command => AccountMessage::Command(command),
                };
                let sent = self.account_actor.send(message).await;
                if !sent && let Some((request_id, kind)) = native_artifact {
                    self.account_actor
                        .unregister_native_artifact(request_id, kind);
                }
                projected_state_changed
            }
            CoreCommand::App(app_command) => {
                // #1554: each arm runs in its own heap future. Without that the
                // dispatcher's poll frame sums all command arms (measured at
                // 1.2 MiB on Linux release) and overflows the 2 MiB Windows
                // worker stack on an attachment send.
                Box::pin(async move {
                    match app_command {
                        AppCommand::NavigateToEvent {
                            request_id,
                            room_id,
                            event_id,
                            source,
                            missing_target_policy,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.handle_event_navigation_command(
                                    request_id,
                                    room_id,
                                    event_id,
                                    source,
                                    missing_target_policy,
                                ))
                                .await
                            })
                            .await
                        }
                        AppCommand::Shutdown { .. } => {
                            Box::pin(async move {
                                unreachable!(
                                    "shutdown is handled by the AppActor command disposition"
                                )
                            })
                            .await
                        }
                        AppCommand::SetComposerReplyTarget {
                            request_id,
                            room_id,
                            event_id,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ComposerReplyTargetSelected { room_id, event_id },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CancelComposerReply { request_id } => {
                            Box::pin(async move {
                                let effects = Box::pin(
                                    self.reduce_app_action(AppAction::ComposerReplyCancelled),
                                )
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SetThreadComposerReplyTarget {
                            request_id,
                            room_id,
                            root_event_id,
                            event_id,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ThreadComposerReplyTargetSelected {
                                        room_id,
                                        root_event_id,
                                        event_id,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CancelThreadComposerReply {
                            request_id,
                            room_id,
                            root_event_id,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ThreadComposerReplyCancelled {
                                        room_id,
                                        root_event_id,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SetComposerDraft {
                            request_id,
                            expected_account,
                            room_id,
                            document,
                            revision,
                        } => {
                            Box::pin(async move {
                                if !composer_draft_account_matches(&self.state, &expected_account) {
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ComposerDraftChangedAtRevision {
                                        room_id,
                                        document,
                                        revision,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SeedComposerDraft {
                            request_id,
                            expected_account,
                            room_id,
                            document,
                        } => {
                            Box::pin(async move {
                                if !composer_draft_account_matches(&self.state, &expected_account) {
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ComposerDraftSeeded { room_id, document },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::DismissAssistantDraftMarker {
                            request_id,
                            expected_account,
                            target,
                        } => {
                            Box::pin(async move {
                                if !composer_draft_account_matches(&self.state, &expected_account) {
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::AssistantDraftMarkerDismissed { target },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SetThreadComposerDraft {
                            request_id,
                            expected_account,
                            room_id,
                            root_event_id,
                            document,
                            revision,
                        } => {
                            Box::pin(async move {
                                if !composer_draft_account_matches(&self.state, &expected_account) {
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ThreadComposerDraftChangedAtRevision {
                                        room_id,
                                        root_event_id,
                                        document,
                                        revision,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::AcceptComposerDraft {
                            request_id,
                            expected_account,
                            target,
                            submitted_revision,
                            consumes_draft,
                        } => {
                            Box::pin(async move {
                                if !composer_draft_account_matches(&self.state, &expected_account) {
                                    return false;
                                }
                                if composer_draft_acceptance_would_exhaust(
                                    &self.state,
                                    &target,
                                    submitted_revision,
                                ) {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::TimelineOperationFailed {
                                            kind: TimelineFailureKind::ComposerRevisionExhausted,
                                        },
                                    });
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ComposerDraftAccepted {
                                        target,
                                        submitted_revision,
                                        consumes_draft,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SetUploadStaging {
                            request_id,
                            target,
                            items,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::UploadStagingChanged { target, items },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::UpdateStagedUploadCaption {
                            request_id,
                            target,
                            staged_id,
                            caption,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::UploadStagingCaptionChanged {
                                        target,
                                        staged_id,
                                        caption,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::UpdateStagedUploadCompression {
                            request_id,
                            target,
                            staged_id,
                            compression_choice,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::UploadStagingCompressionChanged {
                                        target,
                                        staged_id,
                                        compression_choice,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SelectStagedUploadOutput {
                            request_id,
                            target,
                            staged_id,
                            selection,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::UploadStagingOutputSelected {
                                        target,
                                        staged_id,
                                        selection,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::ClearUploadStaging { request_id, target } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(
                                        AppAction::UploadStagingCleared { target },
                                    ))
                                    .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::ScheduleSend {
                            request_id,
                            expected_account,
                            room_id,
                            thread_root_event_id,
                            document,
                            send_at_ms,
                            draft_revision,
                        } => {
                            Box::pin(async move {
                                if !composer_draft_account_matches(&self.state, &expected_account) {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::SessionRequired,
                                    });
                                    return false;
                                }
                                let target = match &thread_root_event_id {
                                    Some(root_event_id) => ComposerTarget::Thread {
                                        room_id: room_id.clone(),
                                        root_event_id: root_event_id.clone(),
                                    },
                                    None => ComposerTarget::Main {
                                        room_id: room_id.clone(),
                                    },
                                };
                                if composer_draft_acceptance_would_exhaust(
                                    &self.state,
                                    &target,
                                    draft_revision,
                                ) {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::TimelineOperationFailed {
                                            kind: TimelineFailureKind::ComposerRevisionExhausted,
                                        },
                                    });
                                    return false;
                                }
                                let body = document.plain_body();
                                // Issue #450: validate slash semantics BEFORE either
                                // scheduled-send acceptance path clears the draft — a
                                // recognized-but-unavailable command (/join, /invite) is
                                // rejected terminally here instead of being scheduled and
                                // entering a permanent dispatch/retry loop. The rejection
                                // is keyed to the composer target so the UI routes the
                                // notice to the right pane (no frontend correlation
                                // needed).
                                if let Err(kind) =
                                crate::timeline::composer::validate_composer_body_for_timeline_send(
                                    &body,
                                )
                            {
                                if kind == TimelineFailureKind::UnsupportedSlashCommand
                                    && let Some(key) =
                                        self.composer_target_notice_key(&expected_account, &target)
                                {
                                    self.emit(CoreEvent::Room(
                                koushi_protocol::event::RoomEvent::ComposerSlashCommandRejected {
                                    key,
                                    request_id,
                                },
                            ));
                                } else {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::TimelineOperationFailed { kind },
                                    });
                                }
                                return false;
                            }
                                if self.state.scheduled_sends.capability
                                    != ScheduledSendCapability::LocalFallback
                                {
                                    let scheduled_id = scheduled_send_id();
                                    let forwarded_permit = self.forward_composer_draft_permit(
                                    request_id,
                                    ComposerAcceptanceIdentity::ScheduledSend(scheduled_id.clone()),
                                    composer_permit.take().expect(
                                        "server schedule command must carry its admitted permit",
                                    ),
                                );
                                    if !Box::pin(
                                        self.account_actor.send(
                                            AccountMessage::ScheduleServerDelayedSend {
                                                request_id,
                                                expected_account,
                                                scheduled_id,
                                                room_id,
                                                thread_root_event_id,
                                                document,
                                                send_at_ms,
                                                draft_revision,
                                                composer_permit: forwarded_permit,
                                                // #1348: the delayed content is built by the
                                                // account actor, so the live composer
                                                // formatting travels with the command.
                                                formatting_options: self
                                                    .state
                                                    .settings
                                                    .values
                                                    .composer
                                                    .formatting_options(),
                                            },
                                        ),
                                    )
                                    .await
                                    {
                                        self.emit(CoreEvent::OperationFailed {
                                            request_id,
                                            failure: CoreFailure::TimelineOperationFailed {
                                                kind: TimelineFailureKind::QueueOverflow,
                                            },
                                        });
                                    }
                                    return false;
                                }
                                let capability_effects = Box::pin(self.reduce_app_action(
                                    AppAction::ScheduledSendCapabilityChanged {
                                        capability: ScheduledSendCapability::LocalFallback,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, capability_effects))
                                    .await;
                                let item = ScheduledSendItem {
                                    scheduled_id: scheduled_send_id(),
                                    room_id,
                                    thread_root_event_id,
                                    body,
                                    document: Some(document),
                                    send_at_ms,
                                    handle: ScheduledSendHandle::Local,
                                    is_dispatching: false,
                                };
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ScheduledSendCreatedAtRevision {
                                        item,
                                        draft_revision,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CancelScheduledSend {
                            request_id,
                            scheduled_id,
                        } => {
                            Box::pin(async move {
                                if self.refuse_local_scheduled_send_in_flight(
                                    request_id,
                                    &scheduled_id,
                                ) {
                                    return false;
                                }
                                if let Some(ScheduledSendHandle::Server { delay_id }) = self
                                    .state
                                    .scheduled_sends
                                    .items
                                    .get(&scheduled_id)
                                    .map(|item| item.handle.clone())
                                {
                                    let Some(origin_session_key) =
                                        scheduled_send_session_key(&self.state)
                                    else {
                                        self.emit(CoreEvent::OperationFailed {
                                            request_id,
                                            failure: CoreFailure::SessionRequired,
                                        });
                                        return false;
                                    };
                                    if !Box::pin(self.account_actor.send(
                                        AccountMessage::CancelServerDelayedSend {
                                            request_id,
                                            origin_session_key,
                                            scheduled_id,
                                            delay_id,
                                        },
                                    ))
                                    .await
                                    {
                                        self.emit(CoreEvent::OperationFailed {
                                            request_id,
                                            failure: CoreFailure::TimelineOperationFailed {
                                                kind: TimelineFailureKind::QueueOverflow,
                                            },
                                        });
                                    }
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ScheduledSendCancelled {
                                        scheduled_id,
                                        delay_id: None,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::RescheduleScheduledSend {
                            request_id,
                            scheduled_id,
                            document,
                            send_at_ms,
                        } => {
                            Box::pin(async move {
                                // #2535: the fence comes before content validation.
                                // An item whose dispatch is in flight is not editable
                                // at all, so the answer is the in-flight send, not a
                                // property of the replacement body.
                                if self.refuse_local_scheduled_send_in_flight(
                                    request_id,
                                    &scheduled_id,
                                ) {
                                    return false;
                                }
                                let body = document.plain_body();
                                // Issue #450: rescheduling must apply the same slash
                                // validation as the initial schedule — otherwise a
                                // recognized-but-unavailable command (/join, /invite)
                                // could be stored and enter the permanent dispatch/retry
                                // loop. Reject terminally and leave the existing item
                                // untouched. Scheduled items are edited from the main-pane
                                // scheduled list (thread items included), so the notice is
                                // keyed to the item's room — visible without the thread
                                // being open.
                                if let Err(kind) =
                                crate::timeline::composer::validate_composer_body_for_timeline_send(
                                    &body,
                                )
                            {
                                let notice_key =
                                    composer_draft_session_key(&self.state).and_then(|account| {
                                        self.state
                                            .scheduled_sends
                                            .items
                                            .get(&scheduled_id)
                                            .and_then(|item| {
                                                self.composer_target_notice_key(
                                                    &account,
                                                    &ComposerTarget::Main {
                                                        room_id: item.room_id.clone(),
                                                    },
                                                )
                                            })
                                    });
                                if kind == TimelineFailureKind::UnsupportedSlashCommand
                                    && let Some(key) = notice_key
                                {
                                    self.emit(CoreEvent::Room(
                                koushi_protocol::event::RoomEvent::ComposerSlashCommandRejected {
                                    key,
                                    request_id,
                                },
                            ));
                                } else {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::TimelineOperationFailed { kind },
                                    });
                                }
                                return false;
                            }
                                if let Some(item) =
                                    self.state.scheduled_sends.items.get(&scheduled_id).cloned()
                                    && let ScheduledSendHandle::Server { ref delay_id } =
                                        item.handle
                                {
                                    let Some(origin_session_key) =
                                        scheduled_send_session_key(&self.state)
                                    else {
                                        self.emit(CoreEvent::OperationFailed {
                                            request_id,
                                            failure: CoreFailure::SessionRequired,
                                        });
                                        return false;
                                    };
                                    let delay_id = delay_id.clone();
                                    if !Box::pin(
                                        self.account_actor.send(
                                            AccountMessage::RescheduleServerDelayedSend {
                                                request_id,
                                                origin_session_key,
                                                scheduled_id,
                                                room_id: item.room_id,
                                                thread_root_event_id: item.thread_root_event_id,
                                                document,
                                                delay_id,
                                                send_at_ms,
                                                // #1348: the replacement content also
                                                // follows the live composer formatting.
                                                formatting_options: self
                                                    .state
                                                    .settings
                                                    .values
                                                    .composer
                                                    .formatting_options(),
                                            },
                                        ),
                                    )
                                    .await
                                    {
                                        self.emit(CoreEvent::OperationFailed {
                                            request_id,
                                            failure: CoreFailure::TimelineOperationFailed {
                                                kind: TimelineFailureKind::QueueOverflow,
                                            },
                                        });
                                    }
                                    return false;
                                }
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ScheduledSendRescheduled {
                                        scheduled_id,
                                        body,
                                        document: Some(document),
                                        send_at_ms,
                                        handle: ScheduledSendHandle::Local,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenThread {
                            request_id,
                            room_id,
                            root_event_id,
                            intent,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.open_thread_pane(
                                    request_id,
                                    room_id,
                                    root_event_id,
                                    intent,
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::CloseThread { request_id } => {
                            Box::pin(async move {
                                let thread_key = self.current_thread_timeline_key();
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::CloseThread)).await;
                                if let Some(key) = thread_key {
                                    Box::pin(self.send_timeline_command_or_fail(
                                        request_id,
                                        TimelineCommand::Unsubscribe { request_id, key },
                                    ))
                                    .await;
                                }
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenFocusedContext {
                            request_id,
                            room_id,
                            event_id,
                        } => {
                            Box::pin(async move {
                                self.pending_focused_navigation = None;
                                if !Box::pin(
                                    self.ensure_room_event_cached(request_id, &room_id, &event_id),
                                )
                                .await
                                {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::TimelineOperationFailed {
                                            kind: TimelineFailureKind::Timeout,
                                        },
                                    });
                                    return true;
                                }
                                let replaced_focused_key = self
                                    .unsubscribe_replaced_focused_context_timeline(
                                        &room_id, &event_id,
                                    );
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::OpenFocusedContext { room_id, event_id },
                                ))
                                .await;
                                if effects_open_focused_timeline(&effects) {
                                    if let Some(key) = replaced_focused_key {
                                        Box::pin(self.send_timeline_command_or_fail(
                                            request_id,
                                            TimelineCommand::Unsubscribe { request_id, key },
                                        ))
                                        .await;
                                    }
                                } else {
                                    self.pending_focused_navigation = None;
                                }
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenAnchoredTimeline {
                            request_id,
                            room_id,
                            event_id,
                            allow_live_fallback,
                        } => {
                            Box::pin(async move {
                                if !Box::pin(
                                    self.ensure_room_event_cached(request_id, &room_id, &event_id),
                                )
                                .await
                                {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::TimelineOperationFailed {
                                            kind: TimelineFailureKind::Timeout,
                                        },
                                    });
                                    return true;
                                }
                                let replaced_focused_key = self
                                    .unsubscribe_replaced_focused_context_timeline(
                                        &room_id, &event_id,
                                    );
                                let Some(account_key) = self.current_account_key() else {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::SessionRequired,
                                    });
                                    return true;
                                };
                                let key = TimelineKey {
                                    account_key,
                                    kind: TimelineKind::Focused {
                                        room_id: room_id.clone(),
                                        event_id: event_id.clone(),
                                    },
                                };
                                self.pending_focused_navigation = Some(PendingFocusedNavigation {
                                    projection_request_id: request_id,
                                    key,
                                    room_id: room_id.clone(),
                                    event_id: event_id.clone(),
                                    allow_live_fallback,
                                    generation: None,
                                });
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::OpenFocusedContext { room_id, event_id },
                                ))
                                .await;
                                if effects_open_focused_timeline(&effects) {
                                    if let Some(key) = replaced_focused_key {
                                        Box::pin(self.send_timeline_command_or_fail(
                                            request_id,
                                            TimelineCommand::Unsubscribe { request_id, key },
                                        ))
                                        .await;
                                    }
                                } else {
                                    self.pending_focused_navigation = None;
                                }
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::EnterAnchoredTimeline {
                            request_id,
                            room_id,
                            event_id,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::EnterAnchoredTimeline { room_id, event_id },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::RepairRoomTimeline {
                            request_id,
                            room_id,
                        } => {
                            Box::pin(async move {
                                let Some(account_key) = self.current_account_key() else {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::SessionRequired,
                                    });
                                    return true;
                                };
                                let _ = Box::pin(self.account_actor.send(
                                    AccountMessage::RepairRoomTimeline {
                                        request_id,
                                        account_key,
                                        room_id,
                                    },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenTimelineAtTimestamp {
                            request_id,
                            room_id,
                            timestamp_ms,
                        } => {
                            Box::pin(async move {
                                // A newer jump owns the next account-actor reply.
                                self.cancelled_date_navigation_request_id = None;
                                let focused_key = self.current_focused_context_timeline_key();
                                let effects = Box::pin(
                                    self.reduce_app_action(AppAction::CloseFocusedContext),
                                )
                                .await;
                                if let Some(key) = focused_key {
                                    Box::pin(self.send_timeline_command_or_fail(
                                        request_id,
                                        TimelineCommand::Unsubscribe { request_id, key },
                                    ))
                                    .await;
                                }
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                if let Some(event_id) = self
                                    .activity_projection
                                    .event_at_or_after(&room_id, timestamp_ms)
                                {
                                    // #161: jump-to-date reuses the focused-context timeline
                                    // subscription lifecycle but renders it in the MAIN pane
                                    // (marked by `main_timeline_anchor`), not the right panel.
                                    let Some(account_key) = self.current_account_key() else {
                                        self.emit(CoreEvent::OperationFailed {
                                            request_id,
                                            failure: CoreFailure::SessionRequired,
                                        });
                                        return true;
                                    };
                                    self.pending_focused_navigation =
                                        Some(PendingFocusedNavigation {
                                            projection_request_id: request_id,
                                            key: TimelineKey {
                                                account_key,
                                                kind: TimelineKind::Focused {
                                                    room_id: room_id.clone(),
                                                    event_id: event_id.clone(),
                                                },
                                            },
                                            room_id: room_id.clone(),
                                            event_id: event_id.clone(),
                                            allow_live_fallback: true,
                                            generation: None,
                                        });
                                    let effects = Box::pin(self.reduce_app_action(
                                        AppAction::OpenFocusedContext {
                                            room_id: room_id.clone(),
                                            event_id: event_id.clone(),
                                        },
                                    ))
                                    .await;
                                    Box::pin(self.handle_app_effects(request_id, effects)).await;
                                    return true;
                                }
                                self.pending_date_navigation_request_id = Some(request_id);
                                let _ = Box::pin(self.account_actor.send(
                                    AccountMessage::OpenTimelineAtTimestamp {
                                        request_id,
                                        room_id,
                                        timestamp_ms,
                                    },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::TimelineScrollAnchorUpdated {
                            request_id,
                            room_id,
                            anchor,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::TimelineScrollAnchorUpdated { room_id, anchor },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CloseFocusedContext { request_id } => {
                            Box::pin(async move {
                                self.pending_focused_navigation = None;
                                let focused_key = self.current_focused_context_timeline_key();
                                // #1848: restore before the close publishes, so the
                                // close waiter observes the restored selection.
                                if let Some(prior) = cancelled_prior_selection {
                                    Box::pin(self.restore_prior_selection(prior)).await;
                                }
                                let effects = Box::pin(
                                    self.reduce_app_action(AppAction::CloseFocusedContext),
                                )
                                .await;
                                if let Some(key) = focused_key {
                                    Box::pin(self.send_timeline_command_or_fail(
                                        request_id,
                                        TimelineCommand::Unsubscribe { request_id, key },
                                    ))
                                    .await;
                                }
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                // #1848: published after the restore and the close, so a
                                // waiter that needs the final selection can wait for it.
                                self.emit(CoreEvent::IntentLifecycle {
                                    request_id,
                                    outcome: IntentOutcome::Committed,
                                    published_generation: self.state_generation,
                                });
                                true
                            })
                            .await
                        }
                        AppCommand::CloseSearch { request_id } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::SearchClosed)).await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::DismissEventNavigationFailure { request_id } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(
                                        AppAction::EventNavigationFailureDismissed,
                                    ))
                                    .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::DismissUnverifiedOwnSessionsAlert { request_id } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::UnverifiedOwnSessionsAlertDismissed,
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenInviteWorkflow {
                            request_id,
                            room_id,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.settle_invite_workflow_action(
                                    request_id,
                                    AppAction::InviteWorkflowOpened { room_id },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::CloseInviteWorkflow { request_id } => {
                            Box::pin(async move {
                                Box::pin(self.settle_invite_workflow_action(
                                    request_id,
                                    AppAction::InviteWorkflowClosed,
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::SearchInviteTargets {
                            request_id,
                            room_id,
                            query,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.settle_invite_workflow_action(
                                    request_id,
                                    AppAction::InviteTargetQueryChanged { room_id, query },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::SetInviteScope {
                            request_id,
                            room_id,
                            scope,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.settle_invite_workflow_action(
                                    request_id,
                                    AppAction::InviteScopeSelected { room_id, scope },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::SelectInviteTarget {
                            request_id,
                            room_id,
                            user_id,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.settle_invite_workflow_action(
                                    request_id,
                                    AppAction::InviteTargetSelected { room_id, user_id },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::RemoveInviteTarget {
                            request_id,
                            user_id,
                        } => {
                            Box::pin(async move {
                                Box::pin(self.settle_invite_workflow_action(
                                    request_id,
                                    AppAction::InviteTargetRemoved { user_id },
                                ))
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::UpdateSettings { request_id, patch } => {
                            Box::pin(async move {
                                if patch.affects_account_settings()
                                    && !account_settings_session_key(&self.state).is_some_and(
                                        |key| {
                                            self.account_settings_loaded_for.as_ref() == Some(&key)
                                        },
                                    )
                                {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::StoreUnavailable,
                                    });
                                    return false;
                                }
                                let prev_gif_picker = self.state.settings.values.gif_picker;
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::SettingsUpdateRequested {
                                        request_id: request_id.sequence,
                                        patch,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                if self.state.settings.values.gif_picker != prev_gif_picker {
                                    self.dispatch_settings_policy();
                                    if self.state.settings.values.gif_picker.enabled {
                                        self.spawn_gif_provider_key_hydration();
                                    }
                                }
                                true
                            })
                            .await
                        }
                        AppCommand::SetNotificationDeliverySecret {
                            request_id,
                            sink_id,
                            secret,
                        } => {
                            Box::pin(async move {
                                // The secret is moved straight into the store call and is not
                                // reduced, published, or logged. The command settles on the
                                // projection the write publishes, so a store that refuses the value
                                // is the only failure.
                                let result = Box::pin(self.set_notification_delivery_secret(
                                    request_id, &sink_id, secret,
                                ))
                                .await;
                                Box::pin(
                                    self.settle_notification_delivery_command(request_id, result),
                                )
                                .await;
                                false
                            })
                            .await
                        }
                        AppCommand::SaveNotificationSink {
                            request_id,
                            sink,
                            secret,
                            accept_content_consent,
                        } => {
                            Box::pin(async move {
                                // #1468: one Save on the settings screen. The secret, when one
                                // travels, is moved into the store call exactly as above.
                                let result = Box::pin(self.save_notification_sink(
                                    request_id,
                                    sink,
                                    secret,
                                    accept_content_consent,
                                ))
                                .await;
                                Box::pin(
                                    self.settle_notification_delivery_command(request_id, result),
                                )
                                .await;
                                false
                            })
                            .await
                        }
                        AppCommand::ClearNotificationDeliverySecret {
                            request_id,
                            sink_id,
                        } => {
                            Box::pin(async move {
                                let result = Box::pin(
                                    self.clear_notification_delivery_secret(request_id, &sink_id),
                                )
                                .await;
                                Box::pin(
                                    self.settle_notification_delivery_command(request_id, result),
                                )
                                .await;
                                false
                            })
                            .await
                        }
                        AppCommand::TestNotificationDelivery {
                            request_id,
                            sink_id,
                        } => {
                            Box::pin(async move {
                                let window_id =
                                    self.next_notification_delivery_test_window(&sink_id);
                                let result = Box::pin(
                                    self.dispatch_notification_delivery_test(&sink_id, window_id),
                                )
                                .await;
                                Box::pin(
                                    self.settle_notification_delivery_command(request_id, result),
                                )
                                .await;
                                false
                            })
                            .await
                        }
                        AppCommand::SetGifProviderApiKey {
                            request_id,
                            provider,
                            api_key,
                        } => {
                            Box::pin(
                                self.handle_set_gif_provider_api_key(request_id, provider, api_key),
                            )
                            .await
                        }
                        AppCommand::ClearGifProviderApiKey {
                            request_id,
                            provider,
                        } => {
                            Box::pin(self.handle_clear_gif_provider_api_key(request_id, provider))
                                .await
                        }
                        AppCommand::QueryGifPicker {
                            request_id,
                            kind,
                            query,
                            offset,
                            limit,
                        } => {
                            Box::pin(
                                self.handle_query_gif_picker(
                                    request_id, kind, query, offset, limit,
                                ),
                            )
                            .await
                        }
                        AppCommand::FetchRemoteGifMedia { request_id, url } => {
                            Box::pin(self.handle_fetch_remote_gif_media(request_id, url)).await
                        }
                        AppCommand::ResetGifPickerSearch { .. } => {
                            Box::pin(self.handle_reset_gif_picker_search()).await
                        }
                        AppCommand::ImportLegacySettings {
                            request_id,
                            mut patch,
                        } => {
                            Box::pin(async move {
                                if self.settings_load_status == SettingsLoadStatus::Failed {
                                    self.emit(CoreEvent::OperationFailed {
                                        request_id,
                                        failure: CoreFailure::StoreUnavailable,
                                    });
                                    true
                                } else if self
                                    .state
                                    .settings
                                    .values
                                    .legacy_frontend_preferences_imported
                                {
                                    true
                                } else {
                                    patch.legacy_frontend_preferences_imported = Some(true);
                                    let persist_account_settings = patch.affects_account_settings();
                                    let mut values = self.state.settings.values.clone();
                                    values.apply_patch(patch.clone());
                                    let projected_values = values.clone();
                                    let account_values = values.account_settings();
                                    let key_id = account_settings_session_key(&self.state);
                                    let account_settings_ready =
                                        key_id.as_ref().is_some_and(|key| {
                                            self.account_settings_loaded_for.as_ref() == Some(key)
                                        });
                                    let account_store = self.composer_draft_store_actor.clone();
                                    let store = self.settings_store.clone();
                                    let saved = Box::pin(executor::spawn_blocking(move || {
                                        if persist_account_settings {
                                            if !account_settings_ready {
                                                return Err(());
                                            }
                                            let Some(key_id) = key_id else {
                                                return Err(());
                                            };
                                            account_store
                                                .save_account_settings(&key_id, &account_values)
                                                .map_err(|_| ())?;
                                        }
                                        store.save_patch(&patch).map_err(|_| ())?;
                                        Ok::<_, ()>(())
                                    }))
                                    .await;
                                    match saved {
                                        Ok(Ok(())) => {
                                            let effects = Box::pin(self.reduce_app_action(
                                                AppAction::SettingsLoaded {
                                                    values: projected_values,
                                                },
                                            ))
                                            .await;
                                            Box::pin(self.handle_app_effects(request_id, effects))
                                                .await;
                                        }
                                        Ok(Err(_)) | Err(_) => {
                                            self.emit(CoreEvent::OperationFailed {
                                                request_id,
                                                failure: CoreFailure::StoreUnavailable,
                                            });
                                        }
                                    }
                                    true
                                }
                            })
                            .await
                        }
                        AppCommand::UpdateNavigationPreference { request_id, update } => {
                            Box::pin(async move {
                                Box::pin(
                                    self.handle_navigation_preference_command(request_id, update),
                                )
                                .await;
                                true
                            })
                            .await
                        }
                        AppCommand::RebuildSearchIndex { request_id } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::SearchIndexRebuildRequested {
                                        request_id: request_id.sequence,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SetRoomUrlPreviewOverride {
                            request_id,
                            room_id,
                            enabled,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::RoomUrlPreviewOverrideSet {
                                        request_id: request_id.sequence,
                                        room_id,
                                        enabled,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenActivity { request_id } => {
                            Box::pin(async move {
                                let previous_tab = match self.state.activity {
                                    ActivityState::Closed { last_selected_tab } => {
                                        last_selected_tab
                                    }
                                    ActivityState::Opening { tab, .. } => {
                                        record_activity_transition(
                                            "open_applied",
                                            request_id,
                                            "already_opening",
                                            tab,
                                            tab,
                                        );
                                        return true;
                                    }
                                    ActivityState::Open { active_tab, .. } => {
                                        record_activity_transition(
                                            "open_applied",
                                            request_id,
                                            "already_open",
                                            active_tab,
                                            active_tab,
                                        );
                                        return true;
                                    }
                                };
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::ActivityOpened {
                                        request_id: request_id.sequence,
                                    }))
                                    .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                let opening_tab = match self.state.activity {
                                    ActivityState::Opening {
                                        request_id: active_request_id,
                                        tab,
                                    } if active_request_id == request_id.sequence => tab,
                                    _ => {
                                        record_activity_transition(
                                            "open_applied",
                                            request_id,
                                            "stale",
                                            previous_tab,
                                            previous_tab,
                                        );
                                        return true;
                                    }
                                };
                                let (recent, unread, excluded_room_ids) =
                                    self.activity_projection.snapshot(&self.state);
                                let snapshot_effects = Box::pin(self.reduce_app_action(
                                    AppAction::ActivitySnapshotLoaded {
                                        request_id: request_id.sequence,
                                        active_tab: opening_tab,
                                        recent: recent.clone(),
                                        unread: unread.clone(),
                                        excluded_room_ids,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, snapshot_effects))
                                    .await;
                                Box::pin(self.start_activity_resolution()).await;
                                self.emit(CoreEvent::Activity(ActivityEvent::Opened {
                                    request_id,
                                }));
                                let (recent, unread, selected_tab) = match &self.state.activity {
                                    ActivityState::Open {
                                        active_tab,
                                        recent,
                                        unread,
                                        ..
                                    } => (recent.clone(), unread.clone(), *active_tab),
                                    _ => (recent, unread, opening_tab),
                                };
                                record_activity_transition(
                                    "open_applied",
                                    request_id,
                                    "opened",
                                    previous_tab,
                                    selected_tab,
                                );
                                self.emit(CoreEvent::Activity(ActivityEvent::SnapshotLoaded {
                                    request_id,
                                    active_tab: selected_tab,
                                    recent,
                                    unread,
                                }));
                                true
                            })
                            .await
                        }
                        AppCommand::CloseActivity { request_id } => {
                            Box::pin(async move {
                                self.dispatch_cancel_activity_resolution();
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::ActivityClosed))
                                        .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                self.emit(CoreEvent::Activity(ActivityEvent::Closed {
                                    request_id,
                                }));
                                true
                            })
                            .await
                        }
                        AppCommand::SetActivityTab { request_id, tab } => {
                            Box::pin(async move {
                                let previous_tab = match self.state.activity {
                                    ActivityState::Open { active_tab, .. } => Some(active_tab),
                                    _ => None,
                                };
                                let effects = Box::pin(
                                    self.reduce_app_action(AppAction::ActivityTabSelected { tab }),
                                )
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                if let Some(previous_tab) = previous_tab
                                    && previous_tab != tab
                                {
                                    record(
                                        DiagnosticEvent::new(
                                            DiagnosticLevel::Info,
                                            "core.activity",
                                            "tab_selected",
                                        )
                                        .field(DiagnosticField::request_id(
                                            "request_id",
                                            request_id.connection_id.0,
                                            request_id.sequence,
                                        ))
                                        .field(DiagnosticField::token(
                                            "previous_tab",
                                            activity_tab_token(previous_tab),
                                        ))
                                        .field(
                                            DiagnosticField::token(
                                                "selected_tab",
                                                activity_tab_token(tab),
                                            ),
                                        ),
                                    );
                                }
                                self.emit(CoreEvent::Activity(ActivityEvent::TabSelected {
                                    request_id,
                                    tab,
                                }));
                                true
                            })
                            .await
                        }
                        AppCommand::PaginateActivity {
                            request_id, tab, ..
                        } => {
                            Box::pin(async move {
                                let (recent, unread, excluded_room_ids) = self
                                    .activity_projection
                                    .snapshot_preserving_resolution(&self.state);
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ActivityRowsUpdated {
                                        recent: recent.clone(),
                                        unread: unread.clone(),
                                        excluded_room_ids,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                self.emit(CoreEvent::Activity(ActivityEvent::SnapshotLoaded {
                                    request_id,
                                    active_tab: tab,
                                    recent,
                                    unread,
                                }));
                                true
                            })
                            .await
                        }
                        AppCommand::RetryActivityResolution { request_id } => {
                            Box::pin(async move {
                                Box::pin(self.start_activity_resolution()).await;
                                self.emit(CoreEvent::Activity(ActivityEvent::ResolutionRetried {
                                    request_id,
                                    generation: self.activity_resolution_generation,
                                }));
                                true
                            })
                            .await
                        }
                        AppCommand::MarkActivityRead { request_id, target } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::ActivityMarkReadRequested {
                                        request_id: request_id.sequence,
                                        target: target.clone(),
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                let fully_read_updates = self
                                    .activity_projection
                                    .fully_read_marker_updates(&self.state, &target);
                                let mark_read_result =
                                    self.activity_projection.mark_read(&self.state, &target);
                                let cleared_room_ids =
                                    self.activity_projection.room_ids_without_remaining_unread(
                                        &self.state,
                                        &mark_read_result.cleared_event_ids,
                                    );
                                let success_effects = Box::pin(self.reduce_app_action(
                                    AppAction::ActivityMarkReadSucceeded {
                                        request_id: request_id.sequence,
                                        cleared_event_ids:
                                            mark_read_result.cleared_event_ids.clone(),
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, success_effects))
                                    .await;
                                for room_id in mark_read_result.cleared_placeholder_room_ids {
                                    let room_effects = Box::pin(self.reduce_app_action(
                                        AppAction::RoomMarkedAsReadSucceeded {
                                            request_id: request_id.sequence,
                                            room_id,
                                        },
                                    ))
                                    .await;
                                    Box::pin(self.handle_app_effects(request_id, room_effects))
                                        .await;
                                }
                                for room_id in cleared_room_ids {
                                    let room_effects = Box::pin(self.reduce_app_action(
                                        AppAction::RoomMarkedAsReadSucceeded {
                                            request_id: request_id.sequence,
                                            room_id,
                                        },
                                    ))
                                    .await;
                                    Box::pin(self.handle_app_effects(request_id, room_effects))
                                        .await;
                                }
                                for (room_id, event_id) in fully_read_updates {
                                    let room_read_request_id = self.next_internal_request_id();
                                    let _ = Box::pin(self.account_actor.send(
                                        AccountMessage::RoomCommand(
                                            koushi_protocol::command::RoomCommand::MarkRoomAsRead {
                                                request_id: room_read_request_id,
                                                room_id: room_id.clone(),
                                                event_id: event_id.clone(),
                                            },
                                        ),
                                    ))
                                    .await;
                                    let marker_effects = Box::pin(self.reduce_app_action(
                                        AppAction::FullyReadMarkerUpdated {
                                            room_id,
                                            event_id: Some(event_id),
                                        },
                                    ))
                                    .await;
                                    Box::pin(self.handle_app_effects(request_id, marker_effects))
                                        .await;
                                }
                                if let Some(activity_update) = self
                                    .activity_projection
                                    .update_action_for_open_state(&self.state)
                                {
                                    let activity_update_effects =
                                        Box::pin(self.reduce_app_action(activity_update)).await;
                                    Box::pin(
                                        self.handle_app_effects(
                                            request_id,
                                            activity_update_effects,
                                        ),
                                    )
                                    .await;
                                }
                                self.emit(CoreEvent::Activity(ActivityEvent::MarkedRead {
                                    request_id,
                                    cleared_event_ids: mark_read_result.cleared_event_ids,
                                }));
                                true
                            })
                            .await
                        }
                        AppCommand::OpenFilesView {
                            request_id,
                            scope,
                            filter,
                            sort,
                        } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::FilesViewOpened {
                                        request_id: request_id.sequence,
                                        scope,
                                        filter,
                                        sort,
                                    }))
                                    .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CloseFilesView { request_id } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::FilesViewClosed))
                                        .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenThreadsList { request_id, scope } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::OpenThreadsList {
                                        request_id: request_id.sequence,
                                        room_id: scope.scope_key(),
                                    }))
                                    .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CloseThreadsList { request_id } => {
                            Box::pin(async move {
                                let effects =
                                    Box::pin(self.reduce_app_action(AppAction::CloseThreadsList))
                                        .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::OpenScheduledSendsList { request_id, scope } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::OpenScheduledSendsList { scope },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::CloseScheduledSendsList { request_id } => {
                            Box::pin(async move {
                                let effects = Box::pin(
                                    self.reduce_app_action(AppAction::CloseScheduledSendsList),
                                )
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::PaginateThreadsList { request_id, scope } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::PaginateThreadsList {
                                        request_id: request_id.sequence,
                                        room_id: scope.scope_key(),
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::RecordLocalEncryptionHealth { request_id, health } => {
                            Box::pin(async move {
                                let probe_effects = Box::pin(self.reduce_app_action(
                                    AppAction::LocalEncryptionProbeRequested {
                                        request_id: request_id.sequence,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, probe_effects)).await;
                                let health_effects = Box::pin(self.reduce_app_action(
                                    AppAction::LocalEncryptionHealthChanged {
                                        request_id: request_id.sequence,
                                        health,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, health_effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::UpdateNativeAttentionState {
                            request_id,
                            attention,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::NativeAttentionUpdated { attention },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::ObserveNativeWindowFocus {
                            request_id,
                            focused,
                            observation_generation,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::NativeWindowFocusChanged {
                                        focused,
                                        observation_generation,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::StartNativeAttentionDispatch {
                            request_id,
                            dispatch_id,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::NativeAttentionDispatchStarted { dispatch_id },
                                ))
                                .await;
                                self.emit(CoreEvent::NativeAttention(
                                    NativeAttentionEvent::DispatchAdmission {
                                        dispatch_id,
                                        accepted: !effects.is_empty(),
                                    },
                                ));
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SettleNativeAttentionDispatch {
                            request_id,
                            dispatch_id,
                            outcome,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::NativeAttentionDispatchSettled {
                                        dispatch_id,
                                        outcome,
                                    },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::UpdateJapaneseCatalogProfile {
                            request_id,
                            profile,
                        } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::JapaneseCatalogProfileChanged { profile },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                        AppCommand::SelectRoomListFilter { request_id, filter } => {
                            Box::pin(async move {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::RoomListFilterSelected { filter },
                                ))
                                .await;
                                Box::pin(self.handle_app_effects(request_id, effects)).await;
                                true
                            })
                            .await
                        }
                    }
                })
                .await
            }
            CoreCommand::Sync(sync_command) => {
                // Route to AccountActor (which forwards to SyncActor).
                let _ = self
                    .account_actor
                    .send(crate::account::AccountMessage::SyncCommand(sync_command))
                    .await;
                false
            }
            CoreCommand::Room(room_command) => {
                let mut state_changed = false;
                match &room_command {
                    koushi_protocol::command::RoomCommand::LoadSpaceMembers {
                        request_id,
                        space_id,
                        generation,
                    } => {
                        if let Err(rejection) =
                            admit_space_members_load(&self.state, space_id, *generation)
                        {
                            record_space_member_command_rejection("load", rejection);
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        let effects = self
                            .reduce_app_action(AppAction::SpaceMembersLoadRequested {
                                request_id: request_id.sequence,
                                space_id: space_id.clone(),
                                generation: *generation,
                            })
                            .await;
                        if effects.is_empty() {
                            record_space_member_command_rejection(
                                "load",
                                SpaceMembersCommandRejection::StaleGeneration,
                            );
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    koushi_protocol::command::RoomCommand::LoadSpaceChildren {
                        request_id,
                        space_id,
                        generation,
                    } => {
                        // Issue #961: only the selected Space's current
                        // generation may ask for children, so a request left
                        // over from the previous Space settles as a failure
                        // instead of painting rooms that are no longer shown.
                        let effects = self
                            .reduce_app_action(AppAction::SpaceChildrenLoadRequested {
                                space_id: space_id.clone(),
                                generation: *generation,
                            })
                            .await;
                        if effects.is_empty() {
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        // This command is forwarded below; a held live-leave
                        // reload of the same generation would only repeat it.
                        self.drop_deferred_space_children_reload(space_id, *generation);
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    koushi_protocol::command::RoomCommand::InviteUserToSpace {
                        request_id,
                        space_id,
                        user_id,
                        generation,
                    } => {
                        if let Err(rejection) = admit_space_member_invite(
                            &self.state.space_members,
                            space_id,
                            user_id,
                            *generation,
                        ) {
                            record_space_member_command_rejection("invite", rejection);
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        let effects = self
                            .reduce_app_action(AppAction::SpaceMemberInviteRequested {
                                request_id: request_id.sequence,
                                space_id: space_id.clone(),
                                user_id: user_id.clone(),
                                generation: *generation,
                            })
                            .await;
                        if effects.is_empty() {
                            record_space_member_command_rejection(
                                "invite",
                                SpaceMembersCommandRejection::InviteAlreadyInFlight,
                            );
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    koushi_protocol::command::RoomCommand::CancelSpaceInvite {
                        request_id,
                        space_id,
                        user_id,
                        generation,
                    } => {
                        if let Err(rejection) = admit_space_member_cancellation(
                            &self.state.space_members,
                            space_id,
                            user_id,
                            *generation,
                        ) {
                            record_space_member_command_rejection("cancel", rejection);
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        let effects = self
                            .reduce_app_action(AppAction::SpaceMemberInviteCancellationRequested {
                                request_id: request_id.sequence,
                                space_id: space_id.clone(),
                                user_id: user_id.clone(),
                                generation: *generation,
                            })
                            .await;
                        if effects.is_empty() {
                            record_space_member_command_rejection(
                                "cancel",
                                SpaceMembersCommandRejection::CancellationAlreadyInFlight,
                            );
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    koushi_protocol::command::RoomCommand::UpdateSpaceMemberRole {
                        request_id,
                        space_id,
                        user_id,
                        generation,
                        expected_power_levels_revision,
                        expected_power_level,
                        power_level,
                        confirmed,
                    } => {
                        if let Err(rejection) = admit_space_member_role(
                            &self.state,
                            space_id,
                            user_id,
                            *generation,
                            expected_power_levels_revision.as_deref(),
                            *expected_power_level,
                            *power_level,
                            *confirmed,
                        ) {
                            record_space_member_command_rejection("role_update", rejection);
                            let failure =
                                if rejection == SpaceMembersCommandRejection::RoleSessionRequired {
                                    CoreFailure::SessionRequired
                                } else {
                                    CoreFailure::RoomOperationFailed {
                                        kind: match rejection {
                                            SpaceMembersCommandRejection::RoleNotEditable => {
                                                RoomFailureKind::Forbidden
                                            }
                                            SpaceMembersCommandRejection::RoleTargetInvalid => {
                                                RoomFailureKind::NotFound
                                            }
                                            _ => RoomFailureKind::Sdk,
                                        },
                                    }
                                };
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure,
                            });
                            return false;
                        }
                        let effects = self
                            .reduce_app_action(AppAction::SpaceMemberRoleUpdateRequested {
                                request_id: request_id.sequence,
                                space_id: space_id.clone(),
                                user_id: user_id.clone(),
                                generation: *generation,
                                expected_power_levels_revision: expected_power_levels_revision
                                    .clone(),
                                expected_power_level: *expected_power_level,
                                power_level: *power_level,
                                confirmed: *confirmed,
                            })
                            .await;
                        if effects.is_empty() {
                            record_space_member_command_rejection(
                                "role_update",
                                SpaceMembersCommandRejection::RoleUpdateAlreadyInFlight,
                            );
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    // Issue #1410: the reducer admits a toggle only for an
                    // admin of the selected Space, one at a time, and a bulk
                    // join only for the offer it holds.
                    koushi_protocol::command::RoomCommand::SetSpaceChildSuggested {
                        request_id,
                        space_id,
                        child_room_id,
                        suggested,
                    } => {
                        let effects = self
                            .reduce_app_action(AppAction::SpaceChildSuggestedUpdateRequested {
                                request_id: request_id.sequence,
                                space_id: space_id.clone(),
                                child_room_id: child_room_id.clone(),
                                suggested: *suggested,
                            })
                            .await;
                        if effects.is_empty() {
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    koushi_protocol::command::RoomCommand::JoinSuggestedSpaceRooms {
                        request_id,
                        space_id,
                        ..
                    } => {
                        let effects = self
                            .reduce_app_action(AppAction::SuggestedRoomsJoinRequested {
                                request_id: request_id.sequence,
                                space_id: space_id.clone(),
                            })
                            .await;
                        if effects.is_empty() {
                            self.emit(CoreEvent::OperationFailed {
                                request_id: *request_id,
                                failure: CoreFailure::RoomOperationFailed {
                                    kind: RoomFailureKind::Sdk,
                                },
                            });
                            return false;
                        }
                        self.handle_ui_event_effects(&effects).await;
                        state_changed = true;
                    }
                    _ => {}
                }
                // #1060: room and Space selection are purely local navigation.
                // AppActor reduces them through the action-batch commit
                // pipeline instead of a round trip through the AccountActor /
                // RoomActor network-operation mailboxes.
                match room_command {
                    koushi_protocol::command::RoomCommand::SelectRoom {
                        request_id,
                        room_id,
                    } => {
                        // User-intent lane: record the request_id→room_id
                        // correlation BEFORE reducing so the commit pipeline
                        // emits exactly one terminal IntentLifecycle outcome.
                        self.pending_select
                            .entry(room_id.clone())
                            .or_default()
                            .push_back(request_id);
                        self.commit_local_navigation(AppAction::SelectRoom { room_id })
                            .await;
                        return state_changed;
                    }
                    koushi_protocol::command::RoomCommand::SelectSpace {
                        request_id,
                        space_id,
                    } => {
                        let observation =
                            crate::navigation_diagnostics::NavigationObservation::begin(
                                &self.state,
                                &AppAction::SelectSpace {
                                    space_id: space_id.clone(),
                                },
                                koushi_diagnostics::NavigationOrigin::Unknown,
                                Some(request_id),
                            );
                        self.commit_local_navigation(AppAction::SelectSpace { space_id })
                            .await;
                        observation.finish(&self.state);
                        return state_changed;
                    }
                    // Space rail order is `m.space_order` account data planned
                    // from AppActor's Space list (state-machine canon, "Space
                    // rail order"); RoomActor only performs the writes.
                    koushi_protocol::command::RoomCommand::ReorderSpaces {
                        request_id,
                        space_ids,
                    } => {
                        let reordered = Box::pin(self.reorder_spaces(request_id, space_ids)).await;
                        return state_changed || reordered;
                    }
                    _ => {}
                }
                let room_command = admit_leave_space_command(&self.state, room_command);
                let forward_failure = space_member_forward_failure_action(&room_command);
                // Route to AccountActor (which forwards to RoomActor).
                let forwarded = self
                    .account_actor
                    .send(crate::account::AccountMessage::RoomCommand(room_command))
                    .await;
                if !forwarded && let Some((request_id, failure_action)) = forward_failure {
                    let effects = self.reduce_app_action(failure_action).await;
                    self.handle_ui_event_effects(&effects).await;
                    self.emit(CoreEvent::OperationFailed {
                        request_id,
                        failure: CoreFailure::RoomOperationFailed {
                            kind: RoomFailureKind::Sdk,
                        },
                    });
                    state_changed = true;
                }
                state_changed
            }
            CoreCommand::Timeline(timeline_command) => {
                if let Some((request_id, expected_account)) =
                    timeline_composer_account_fence(&timeline_command)
                    && !composer_draft_account_matches(&self.state, expected_account)
                {
                    self.emit(CoreEvent::OperationFailed {
                        request_id,
                        failure: CoreFailure::SessionRequired,
                    });
                    return false;
                }
                if let Some((request_id, key, submission_id)) =
                    timeline_submission_revision_exhaustion(&self.state, &timeline_command)
                {
                    self.emit(CoreEvent::Timeline(TimelineEvent::SubmissionRejected {
                        request_id,
                        key,
                        submission_id,
                        kind: TimelineFailureKind::ComposerRevisionExhausted,
                    }));
                    return false;
                }
                if self.should_suppress_timeline_command_for_privacy(&timeline_command) {
                    return false;
                }
                let formatting_options = self.state.settings.values.composer.formatting_options();
                let catalog_locale =
                    koushi_state::resolve_catalog_locale(&self.state.settings.values.locale);
                // Route to AccountActor (which forwards to TimelineManagerActor).
                let message = if let Some(permit) = composer_permit.take() {
                    let request_id = timeline_composer_account_fence(&timeline_command)
                        .map(|(request_id, _)| request_id)
                        .expect("leased timeline command must have an account fence");
                    let identity =
                        composer_acceptance_identity_for_timeline_command(&timeline_command)
                            .expect("leased timeline command must have an acceptance identity");
                    crate::account::AccountMessage::LeasedTimelineCommandWithComposerFormatting {
                        command: timeline_command,
                        composer_permit: self
                            .forward_composer_draft_permit(request_id, identity, permit),
                        formatting_options,
                        catalog_locale,
                    }
                } else {
                    crate::account::AccountMessage::TimelineCommandWithComposerFormatting {
                        command: timeline_command,
                        formatting_options,
                        catalog_locale,
                    }
                };
                let _ = self.account_actor.send(message).await;
                false
            }
            CoreCommand::Search(search_command) => {
                match search_command {
                    SearchCommand::Query {
                        request_id,
                        query,
                        scope,
                        ..
                    } => {
                        let effects = self
                            .reduce_app_action(AppAction::SearchSubmitted {
                                request_id: request_id.sequence,
                                connection_id: request_id.connection_id.0,
                                query: query.clone(),
                                scope: search_scope_to_state(&scope),
                            })
                            .await;
                        self.handle_app_effects(request_id, effects).await;
                        true
                    }
                    SearchCommand::Attachments { .. } => {
                        // Attachments are driven by `AppAction::FilesViewOpened` in
                        // Phase A; a direct `CoreCommand::Search(Attachments)` is not
                        // wired to the reducer.
                        false
                    }
                    SearchCommand::StartHistoryCrawl { .. }
                    | SearchCommand::StopHistoryCrawl { .. } => {
                        // Forward directly to the SearchActor; the crawler task sends
                        // HistoryCrawlStarted/Progress/Completed/Failed actions itself.
                        let _ = self
                            .account_actor
                            .send(crate::account::AccountMessage::SearchCommand(
                                search_command,
                            ))
                            .await;
                        false
                    }
                }
            }
        }
    }

    fn should_suppress_timeline_command_for_privacy(
        &self,
        command: &koushi_protocol::command::TimelineCommand,
    ) -> bool {
        match command {
            koushi_protocol::command::TimelineCommand::SendReadReceipt { .. } => {
                !self.state.settings.values.notifications.send_read_receipts
            }
            koushi_protocol::command::TimelineCommand::SetTyping { .. } => {
                !self
                    .state
                    .settings
                    .values
                    .notifications
                    .send_typing_notifications
            }
            _ => false,
        }
    }

    async fn settle_invite_workflow_action(&mut self, request_id: RequestId, action: AppAction) {
        // Include earlier commands coalesced in this actor turn in the delta.
        let before = self.snapshot_tx.borrow().state.clone();
        let effects = self.reduce_app_action(action).await;
        let admitted = effects.contains(&AppEffect::EmitUiEvent(UiEvent::InviteWorkflowChanged));
        let published_generation = self.publish_state_change(&before);
        self.handle_app_effects(request_id, effects).await;
        self.emit(CoreEvent::IntentLifecycle {
            request_id,
            outcome: if admitted {
                IntentOutcome::Committed
            } else {
                IntentOutcome::FailedNoOp(IntentNoOpReason::Superseded)
            },
            published_generation,
        });
    }

    async fn handle_app_effects(&mut self, request_id: RequestId, effects: Vec<AppEffect>) {
        for effect in effects {
            match effect {
                AppEffect::PublishSearchResults {
                    request_id: effect_request_id,
                    ref results,
                } => {
                    self.publish_admitted_search_results(effect_request_id, results);
                }
                AppEffect::ContinueSlidingSyncAdmission {
                    account_epoch,
                    request_id,
                    source,
                    ..
                } => {
                    let _ = Box::pin(self.account_actor.send(
                        AccountMessage::ContinueSlidingSyncAdmission {
                            account_epoch,
                            request_id,
                            source,
                        },
                    ))
                    .await;
                }
                AppEffect::RetrySlidingSyncCapabilityDiscovery {
                    account_epoch,
                    blocked_request_id,
                    request_id,
                } => {
                    let _ = Box::pin(self.account_actor.send(
                        AccountMessage::RetrySlidingSyncCapabilityDiscovery {
                            account_epoch,
                            blocked_request_id,
                            request_id,
                        },
                    ))
                    .await;
                }
                AppEffect::ScheduleSlidingSyncCapabilityRevalidation { account_epoch } => {
                    let _ = Box::pin(self.account_actor.send(
                        AccountMessage::ScheduleSlidingSyncCapabilityRevalidation { account_epoch },
                    ))
                    .await;
                }
                AppEffect::SettleSlidingSyncCapabilityRevalidation {
                    account_epoch,
                    request_id,
                    result,
                } => {
                    let _ = Box::pin(self.account_actor.send(
                        AccountMessage::SettleSlidingSyncCapabilityRevalidation {
                            account_epoch,
                            request_id,
                            result,
                        },
                    ))
                    .await;
                }
                AppEffect::StartSync => {
                    trace_runtime_sync!(
                        "effect_start_sync",
                        [
                            DiagnosticField::token("source", "command_effect"),
                            DiagnosticField::request_id(
                                "request_id",
                                request_id.connection_id.0,
                                request_id.sequence
                            ),
                            DiagnosticField::token("action", "send_sync_start"),
                        ],
                        "source=command_effect request_id={} action=send_sync_start",
                        runtime_request_id_trace_label(request_id)
                    );
                    let _ = Box::pin(self.account_actor.send(AccountMessage::SyncCommand(
                        SyncCommand::Start { request_id },
                    )))
                    .await;
                }
                AppEffect::StopSync => {
                    trace_runtime_sync!(
                        "effect_stop_sync",
                        [
                            DiagnosticField::count(
                                "sync_owner",
                                self.sliding_sync_diagnostics.owner().get()
                            ),
                            DiagnosticField::token("source", "command_effect"),
                            DiagnosticField::request_id(
                                "request_id",
                                request_id.connection_id.0,
                                request_id.sequence
                            ),
                            DiagnosticField::token("action", "send_sync_stop"),
                        ],
                        "source=command_effect request_id={} action=send_sync_stop",
                        runtime_request_id_trace_label(request_id)
                    );
                    let _ = Box::pin(self.account_actor.send(AccountMessage::SyncCommand(
                        SyncCommand::Stop { request_id },
                    )))
                    .await;
                }
                AppEffect::SubscribeTimeline { room_id } => {
                    let Some(account_key) = self.current_account_key() else {
                        self.emit(CoreEvent::OperationFailed {
                            request_id,
                            failure: CoreFailure::SessionRequired,
                        });
                        continue;
                    };
                    Box::pin(self.send_timeline_command_or_fail(
                        request_id,
                        TimelineCommand::EnsureSubscribed {
                            request_id,
                            key: TimelineKey {
                                account_key,
                                kind: TimelineKind::Room { room_id },
                            },
                            replay_existing: false,
                        },
                    ))
                    .await;
                }
                AppEffect::OpenThreadTimeline {
                    room_id,
                    root_event_id,
                    intent,
                } => {
                    let Some(account_key) = self.current_account_key() else {
                        self.emit(CoreEvent::OperationFailed {
                            request_id,
                            failure: CoreFailure::SessionRequired,
                        });
                        continue;
                    };
                    Box::pin(self.send_timeline_command_or_fail(
                        request_id,
                        TimelineCommand::Subscribe {
                            request_id,
                            key: TimelineKey {
                                account_key,
                                kind: TimelineKind::Thread {
                                    room_id,
                                    root_event_id,
                                },
                            },
                            initial_backfill: match intent {
                                ThreadOpenIntent::ExistingThread
                                | ThreadOpenIntent::PinnedReply { .. } => {
                                    koushi_protocol::command::InitialBackfillPolicy::RequiredForExistingThread
                                }
                                ThreadOpenIntent::NewThreadDraft => {
                                    koushi_protocol::command::InitialBackfillPolicy::Disabled
                                }
                            },
                        },
                    ))
                    .await;
                }
                AppEffect::CancelPendingMainTimelineNavigation { room_id } => {
                    Box::pin(self.cancel_pending_main_timeline_navigation(&room_id)).await;
                }
                AppEffect::OpenFocusedTimeline { room_id, event_id } => {
                    let Some(account_key) = self.current_account_key() else {
                        self.emit(CoreEvent::OperationFailed {
                            request_id,
                            failure: CoreFailure::SessionRequired,
                        });
                        continue;
                    };
                    // #1060: publish the new desired focused owner before its
                    // Subscribe enters the mailbox, so the retained demand can
                    // never retire it.
                    self.admit_focused_foreground();
                    Box::pin(self.send_timeline_command_or_fail(
                        request_id,
                        TimelineCommand::Subscribe {
                            request_id,
                            key: TimelineKey {
                                account_key,
                                kind: TimelineKind::Focused { room_id, event_id },
                            },
                            initial_backfill:
                                koushi_protocol::command::InitialBackfillPolicy::Disabled,
                        },
                    ))
                    .await;
                }
                AppEffect::SearchMessages {
                    request_id: effect_request_id,
                    query,
                    scope,
                    room_filter,
                    content_policy,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    // The state now owns this query. Replacing the owner retires
                    // the previous request: the state no longer names it, so it
                    // can never settle through the reducer, and its caller must
                    // be told here. This also covers two connections whose
                    // connection-local sequences collide.
                    if let Some(previous) = self
                        .active_search_request
                        .replace(ActiveSearchRequest::dispatched(request_id))
                        && previous.request_id != request_id
                        && !previous.settled
                    {
                        self.emit(CoreEvent::IntentLifecycle {
                            request_id: previous.request_id,
                            outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                            published_generation: self.state_generation,
                        });
                    }
                    let _ = Box::pin(self.account_actor.send(
                        crate::account::AccountMessage::SearchWithPolicy {
                            command: SearchCommand::Query {
                                request_id,
                                query,
                                scope: map_state_search_scope_to_core(scope),
                                room_filter,
                            },
                            content_policy,
                        },
                    ))
                    .await;
                }
                AppEffect::SearchAttachments {
                    request_id: effect_request_id,
                    scope,
                    filter,
                    sort,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    let _ = Box::pin(self.account_actor.send(
                        crate::account::AccountMessage::SearchWithPolicy {
                            command: SearchCommand::Attachments {
                                request_id,
                                scope,
                                filter,
                                sort,
                            },
                            content_policy: self.state.settings.values.search_crawler.clone(),
                        },
                    ))
                    .await;
                }
                AppEffect::SubscribeThreadsList {
                    request_id: effect_request_id,
                    room_id,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    let _ = Box::pin(self.account_actor.send(
                        crate::account::AccountMessage::ThreadsListCommand(
                            koushi_protocol::command::ThreadsListCommand::Open {
                                request_id,
                                scope: koushi_state::ThreadsListScope::Room {
                                    room_id: room_id.clone(),
                                },
                                room_ids: vec![room_id],
                            },
                        ),
                    ))
                    .await;
                }
                AppEffect::SubscribeThreadsListScoped {
                    request_id: effect_request_id,
                    scope,
                    room_ids,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    let _ = Box::pin(self.account_actor.send(
                        crate::account::AccountMessage::ThreadsListCommand(
                            koushi_protocol::command::ThreadsListCommand::Open {
                                request_id,
                                scope,
                                room_ids,
                            },
                        ),
                    ))
                    .await;
                }
                AppEffect::PaginateThreadsList {
                    request_id: effect_request_id,
                    room_id,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    let _ = Box::pin(self.account_actor.send(
                        crate::account::AccountMessage::ThreadsListCommand(
                            koushi_protocol::command::ThreadsListCommand::Paginate {
                                request_id,
                                scope: koushi_state::ThreadsListScope::from_scope_key(&room_id),
                            },
                        ),
                    ))
                    .await;
                }
                AppEffect::UnsubscribeThreadsList => {
                    let _ = Box::pin(self.account_actor.send(
                        crate::account::AccountMessage::ThreadsListCommand(
                            koushi_protocol::command::ThreadsListCommand::Close { request_id },
                        ),
                    ))
                    .await;
                }
                // #1060: one ordered crawler lane for every path, so a held
                // notification is never delivered after a newer settings
                // change (a caption opt-out must stay effective).
                AppEffect::NotifySearchCrawlerRoomsAvailable {
                    room_ids,
                    latest_event_ids,
                    settings,
                } => {
                    self.dispatch_crawler(deferred_dispatch::CrawlerDispatch::Notify(
                        deferred_dispatch::CrawlerRooms {
                            room_ids,
                            latest_event_ids,
                            settings,
                        },
                    ));
                }
                AppEffect::InvalidateSearchCrawlerCache => {
                    self.dispatch_crawler(deferred_dispatch::CrawlerDispatch::Invalidate);
                }
                AppEffect::RebuildSearchIndex => {
                    self.dispatch_crawler(deferred_dispatch::CrawlerDispatch::Rebuild);
                }
                AppEffect::LoadSpaceChildren {
                    space_id,
                    generation,
                } => {
                    Box::pin(self.forward_space_children_reload(space_id, generation)).await;
                }
                AppEffect::PersistSettings {
                    request_id: effect_request_id,
                    values,
                    patch,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    let persist_account_settings = patch.affects_account_settings();
                    let account_values = values.account_settings();
                    let persisted_app_values = values.app_settings();
                    let committed_room_history = if patch.scope
                        == Some(SettingsPatchScope::Account)
                    {
                        None
                    } else {
                        patch.room_history.map(RoomHistorySettings::canonicalized)
                    };
                    let key_id = account_settings_session_key(&self.state);
                    let account_settings_ready = key_id
                        .as_ref()
                        .is_some_and(|key| self.account_settings_loaded_for.as_ref() == Some(key));
                    let account_store = self.composer_draft_store_actor.clone();
                    let settings_store = self.settings_store.clone();
                    let saved = Box::pin(executor::spawn_blocking(move || {
                        if persist_account_settings {
                            if !account_settings_ready {
                                return Err(());
                            }
                            let Some(key_id) = key_id else {
                                return Err(());
                            };
                            account_store
                                .save_account_settings(&key_id, &account_values)
                                .map_err(|_| ())?;
                        }
                        settings_store.save_patch(&patch).map_err(|_| ())?;
                        Ok::<_, ()>(())
                    }))
                    .await;
                    match saved {
                        Ok(Ok(())) => {
                            // Apply the committed app-wide runtime inputs before
                            // publishing the snapshot or handling the next queued
                            // command.
                            self.account_actor
                                .set_search_crawler_speed(persisted_app_values.search_crawler_speed);
                            crate::timeline::RoomHistoryBudget::global().set_capacity(
                                persisted_app_values
                                    .room_history
                                    .inactive_room_capacity,
                            );
                            let _ = Box::pin(self.reduce_app_action(
                                AppAction::SettingsPersisted {
                                    request_id: effect_request_id,
                                },
                            ))
                            .await;
                            if let Some(room_history) = committed_room_history {
                                let effects = Box::pin(self.reduce_app_action(
                                    AppAction::RoomHistoryCommitted { room_history },
                                ))
                                .await;
                                self.handle_ui_event_effects(&effects).await;
                            }
                        }
                        Ok(Err(_)) | Err(_) => {
                            let _ = Box::pin(self.reduce_app_action(
                                AppAction::SettingsPersistFailed {
                                    request_id: effect_request_id,
                                    message: "settings could not be saved".to_owned(),
                                },
                            ))
                            .await;
                        }
                    }
                }
                AppEffect::PersistRoomPreferences {
                    request_id: effect_request_id,
                    preferences,
                } => {
                    if effect_request_id != request_id.sequence {
                        continue;
                    }
                    Box::pin(self.persist_room_preferences(&preferences)).await;
                }
                AppEffect::EmitUiEvent(ui_event) => {
                    Box::pin(self.handle_ui_event_effect(&ui_event)).await;
                }
                AppEffect::RejectProvisionalSession => {
                    let _ = Box::pin(
                        self.account_actor
                            .send(AccountMessage::RejectProvisionalSession { request_id }),
                    )
                    .await;
                }
                AppEffect::CheckCurrentDeviceTrust => {
                    let _ = Box::pin(
                        self.account_actor
                            .send(AccountMessage::CheckCurrentDeviceTrust),
                    )
                    .await;
                }
                AppEffect::InspectSecureBackup => {
                    let _ = Box::pin(self.account_actor.send(AccountMessage::InspectSecureBackup))
                        .await;
                }
                AppEffect::SyncConnectivityChanged { proven } => {
                    let _ = Box::pin(
                        self.account_actor
                            .send(AccountMessage::SyncConnectivityChanged { proven }),
                    )
                    .await;
                }
                AppEffect::ArmCurrentSessionStatusCheck { token, due_at_ms } => {
                    let _ =
                        Box::pin(self.account_actor.send(
                            AccountMessage::ArmCurrentSessionStatusCheck { token, due_at_ms },
                        ))
                        .await;
                }
                AppEffect::RefreshCurrentSessionStatus {
                    request_id,
                    trigger,
                } => {
                    let _ = Box::pin(self.account_actor.send(
                        AccountMessage::RefreshCurrentSessionStatus {
                            request_id,
                            trigger,
                            sync_state: current_session_sync_state(&self.state.sync),
                        },
                    ))
                    .await;
                }
                AppEffect::RestoreSession
                | AppEffect::DiscoverLogin { .. }
                | AppEffect::Login { .. }
                | AppEffect::DiscoverVerificationMethods
                | AppEffect::BeginSessionVerification { .. }
                | AppEffect::RecoverE2ee(_)
                | AppEffect::RequestVerification { .. }
                | AppEffect::AcceptVerification { .. }
                | AppEffect::ConfirmSasVerification { .. }
                | AppEffect::CancelVerification { .. }
                | AppEffect::BootstrapCrossSigning { .. }
                | AppEffect::EnableKeyBackup { .. }
                | AppEffect::RestoreKeyBackup { .. }
                | AppEffect::ResetIdentity { .. }
                | AppEffect::PersistSession(_)
                | AppEffect::PaginateTimelineBackwards { .. }
                | AppEffect::SendText { .. }
                | AppEffect::RecordNativeAttentionRecomputed { .. }
                // Forwarded by `handle_ui_event_effects`.
                | AppEffect::WriteSpaceOrders { .. } => {}
            }
        }
    }

    async fn handle_post_projection_effects(
        &mut self,
        effects: &[AppEffect],
        navigation_projection_generation: Option<u64>,
        navigation_projection_cause: Option<RequestId>,
        navigation_cleanup: crate::timeline::NavigationProjectionCleanup,
    ) {
        for effect in effects {
            match effect {
                AppEffect::PublishSearchResults {
                    request_id: effect_request_id,
                    results,
                } => {
                    // The state admitted these results against the accepted query
                    // and the account's current content policy, so this is the
                    // authoritative publication point. This path owns the effects
                    // of actor-originated (projection) actions, which is where a
                    // search result arrives.
                    self.publish_admitted_search_results(*effect_request_id, results);
                }
                AppEffect::ContinueSlidingSyncAdmission {
                    account_epoch,
                    request_id,
                    source,
                    ..
                } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::ContinueSlidingSyncAdmission {
                            account_epoch: *account_epoch,
                            request_id: *request_id,
                            source: *source,
                        })
                        .await;
                }
                AppEffect::RetrySlidingSyncCapabilityDiscovery {
                    account_epoch,
                    blocked_request_id,
                    request_id,
                } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::RetrySlidingSyncCapabilityDiscovery {
                            account_epoch: *account_epoch,
                            blocked_request_id: *blocked_request_id,
                            request_id: *request_id,
                        })
                        .await;
                }
                AppEffect::ScheduleSlidingSyncCapabilityRevalidation { account_epoch } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::ScheduleSlidingSyncCapabilityRevalidation {
                            account_epoch: *account_epoch,
                        })
                        .await;
                }
                AppEffect::SettleSlidingSyncCapabilityRevalidation {
                    account_epoch,
                    request_id,
                    result,
                } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::SettleSlidingSyncCapabilityRevalidation {
                            account_epoch: *account_epoch,
                            request_id: *request_id,
                            result: result.clone(),
                        })
                        .await;
                }
                AppEffect::StartSync => {
                    let request_id = self.next_internal_request_id();
                    trace_runtime_sync!(
                        "effect_start_sync",
                        [
                            DiagnosticField::token("source", "actor_projection"),
                            DiagnosticField::request_id(
                                "request_id",
                                request_id.connection_id.0,
                                request_id.sequence
                            ),
                            DiagnosticField::token("action", "send_sync_start"),
                        ],
                        "source=actor_projection request_id={} action=send_sync_start",
                        runtime_request_id_trace_label(request_id)
                    );
                    let _ = self
                        .account_actor
                        .send(AccountMessage::SyncCommand(SyncCommand::Start {
                            request_id,
                        }))
                        .await;
                }
                AppEffect::StopSync => {
                    let request_id = self.next_internal_request_id();
                    trace_runtime_sync!(
                        "effect_stop_sync",
                        [
                            DiagnosticField::count(
                                "sync_owner",
                                self.sliding_sync_diagnostics.owner().get()
                            ),
                            DiagnosticField::token("source", "actor_projection"),
                            DiagnosticField::request_id(
                                "request_id",
                                request_id.connection_id.0,
                                request_id.sequence
                            ),
                            DiagnosticField::token("action", "send_sync_stop"),
                        ],
                        "source=actor_projection request_id={} action=send_sync_stop",
                        runtime_request_id_trace_label(request_id)
                    );
                    let _ = self
                        .account_actor
                        .send(AccountMessage::SyncCommand(SyncCommand::Stop {
                            request_id,
                        }))
                        .await;
                }
                AppEffect::SubscribeTimeline { room_id } => {
                    if self.state.navigation.active_room_id.as_deref() != Some(room_id.as_str()) {
                        continue;
                    }
                    if self.navigation_projection_generation == 0 {
                        self.navigation_projection_generation = 1;
                    }
                    let request_id = navigation_projection_cause
                        .unwrap_or_else(|| self.next_internal_request_id());
                    let Some(account_key) = self.current_account_key() else {
                        self.emit(CoreEvent::OperationFailed {
                            request_id,
                            failure: CoreFailure::SessionRequired,
                        });
                        continue;
                    };
                    // #1634: an event navigation's own room selection is
                    // admitted already held.
                    self.sync_gap_repair_hold();
                    let _ = self.account_actor.admit_navigation_projection(
                        crate::timeline::NavigationProjectionIntent {
                            generation: navigation_projection_generation
                                .unwrap_or(self.navigation_projection_generation),
                            key: TimelineKey {
                                account_key,
                                kind: TimelineKind::Room {
                                    room_id: room_id.clone(),
                                },
                            },
                            cause_request_id: request_id,
                            replay_existing: true,
                            cleanup: navigation_cleanup.clone(),
                        },
                        self.desired_focused_foreground(),
                    );
                }
                AppEffect::PersistRoomPreferences { preferences, .. } => {
                    self.persist_room_preferences(preferences).await;
                }
                AppEffect::OpenFocusedTimeline { room_id, event_id } => {
                    // #1060: an actor-projected focused open (the date-jump
                    // reply) is subscribed here, after its key is admitted as
                    // the desired focused foreground, so no concurrent focused
                    // admission can retire it before this reduction.
                    let Some(account_key) = self.current_account_key() else {
                        continue;
                    };
                    let key = TimelineKey {
                        account_key,
                        kind: TimelineKind::Focused {
                            room_id: room_id.clone(),
                            event_id: event_id.clone(),
                        },
                    };
                    let request_id = self
                        .pending_focused_navigation
                        .as_ref()
                        .filter(|pending| pending.key == key)
                        .map(|pending| pending.projection_request_id)
                        .unwrap_or_else(|| self.next_internal_request_id());
                    self.admit_focused_foreground();
                    self.send_timeline_command_or_fail(
                        request_id,
                        TimelineCommand::Subscribe {
                            request_id,
                            key,
                            initial_backfill:
                                koushi_protocol::command::InitialBackfillPolicy::Disabled,
                        },
                    )
                    .await;
                }
                AppEffect::RejectProvisionalSession => {
                    let request_id = self.next_internal_request_id();
                    let _ = self
                        .account_actor
                        .send(AccountMessage::RejectProvisionalSession { request_id })
                        .await;
                }
                AppEffect::CheckCurrentDeviceTrust => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::CheckCurrentDeviceTrust)
                        .await;
                }
                AppEffect::InspectSecureBackup => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::InspectSecureBackup)
                        .await;
                }
                AppEffect::SyncConnectivityChanged { proven } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::SyncConnectivityChanged { proven: *proven })
                        .await;
                }
                AppEffect::ArmCurrentSessionStatusCheck { token, due_at_ms } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::ArmCurrentSessionStatusCheck {
                            token: *token,
                            due_at_ms: *due_at_ms,
                        })
                        .await;
                }
                AppEffect::RefreshCurrentSessionStatus {
                    request_id,
                    trigger,
                } => {
                    let _ = self
                        .account_actor
                        .send(AccountMessage::RefreshCurrentSessionStatus {
                            request_id: *request_id,
                            trigger: *trigger,
                            sync_state: current_session_sync_state(&self.state.sync),
                        })
                        .await;
                }
                // Actor-projected accepted sends need Core-owned navigation
                // cleanup (not a replayed Matrix operation) post-commit too.
                AppEffect::CancelPendingMainTimelineNavigation { room_id } => {
                    Box::pin(self.cancel_pending_main_timeline_navigation(room_id)).await;
                }
                AppEffect::LoadSpaceChildren {
                    space_id,
                    generation,
                } => {
                    Box::pin(self.forward_space_children_reload(space_id.clone(), *generation))
                        .await;
                }
                AppEffect::RestoreSession
                | AppEffect::DiscoverLogin { .. }
                | AppEffect::Login { .. }
                | AppEffect::DiscoverVerificationMethods
                | AppEffect::BeginSessionVerification { .. }
                | AppEffect::RecoverE2ee(_)
                | AppEffect::RequestVerification { .. }
                | AppEffect::AcceptVerification { .. }
                | AppEffect::ConfirmSasVerification { .. }
                | AppEffect::CancelVerification { .. }
                | AppEffect::BootstrapCrossSigning { .. }
                | AppEffect::EnableKeyBackup { .. }
                | AppEffect::RestoreKeyBackup { .. }
                | AppEffect::ResetIdentity { .. }
                | AppEffect::PersistSession(_)
                | AppEffect::PersistSettings { .. }
                | AppEffect::PaginateTimelineBackwards { .. }
                | AppEffect::SendText { .. }
                | AppEffect::OpenThreadTimeline { .. }
                | AppEffect::SearchMessages { .. }
                | AppEffect::SearchAttachments { .. }
                | AppEffect::SubscribeThreadsList { .. }
                | AppEffect::SubscribeThreadsListScoped { .. }
                | AppEffect::PaginateThreadsList { .. }
                | AppEffect::UnsubscribeThreadsList
                | AppEffect::NotifySearchCrawlerRoomsAvailable { .. }
                | AppEffect::InvalidateSearchCrawlerCache
                | AppEffect::RebuildSearchIndex
                | AppEffect::RecordNativeAttentionRecomputed { .. }
                // Forwarded by `handle_ui_event_effects`.
                | AppEffect::WriteSpaceOrders { .. }
                | AppEffect::EmitUiEvent(_) => {}
            }
        }
    }

    async fn handle_ui_event_effects(&mut self, effects: &[AppEffect]) {
        for effect in effects {
            if let AppEffect::EmitUiEvent(ui_event) = effect {
                self.handle_ui_event_effect(ui_event).await;
            } else if let AppEffect::NotifySearchCrawlerRoomsAvailable {
                room_ids,
                latest_event_ids,
                settings,
            } = effect
            {
                // Route from actor-projection path: forward to SearchActor via
                // AccountActor (fire-and-forget, idempotent). Every live
                // room-list update emits this, so it joins the ordered crawler
                // lane rather than awaiting a full mailbox (#1060).
                self.dispatch_crawler(deferred_dispatch::CrawlerDispatch::Notify(
                    deferred_dispatch::CrawlerRooms {
                        room_ids: room_ids.clone(),
                        latest_event_ids: latest_event_ids.clone(),
                        settings: settings.clone(),
                    },
                ));
            } else if let AppEffect::InvalidateSearchCrawlerCache = effect {
                self.dispatch_crawler(deferred_dispatch::CrawlerDispatch::Invalidate);
            } else if let AppEffect::RebuildSearchIndex = effect {
                self.dispatch_crawler(deferred_dispatch::CrawlerDispatch::Rebuild);
            } else if let AppEffect::WriteSpaceOrders { writes } = effect {
                // Reducer-initiated writes (the one-time legacy seed); a user
                // reorder forwards its own writes under its request id.
                let request_id = self.next_internal_request_id();
                Box::pin(self.forward_space_order_writes(request_id, writes.clone())).await;
            }
        }
    }

    async fn handle_ui_event_effect(&mut self, ui_event: &UiEvent) {
        if let UiEvent::ProfileChanged(change) = ui_event {
            self.emit_timeline_display_label_updates(&change.user_ids);
        }
        if *ui_event == UiEvent::SettingsChanged {
            self.emit_timeline_display_policy_update();
            self.dispatch_settings_policy();
        }
        if *ui_event == UiEvent::LinkPreviewSettingsChanged {
            self.broadcast_link_preview_policy().await;
        }
        if *ui_event == UiEvent::ImagePacksChanged {
            let _ = Box::pin(
                self.account_actor
                    .send(AccountMessage::SyncImagePacks(Arc::new(
                        self.state.image_packs.clone(),
                    ))),
            )
            .await;
        }
    }

    async fn broadcast_link_preview_policy(&mut self) {
        if self.current_account_key().is_some() {
            self.dispatch_settings_policy();
        }
    }

    fn emit_timeline_display_label_updates(&self, user_ids: &[String]) {
        let own_user_id = crate::event_projection::timeline_projection_own_user_id(&self.state);
        let labels = crate::event_projection::derive_display_label_updates_for_user_ids(
            &self.state.profile,
            own_user_id,
            user_ids.iter().map(String::as_str),
        );
        if !labels.is_empty() {
            self.emit(CoreEvent::Timeline(TimelineEvent::DisplayLabelsUpdated {
                labels,
            }));
        }
    }

    fn emit_timeline_display_policy_update(&self) {
        self.emit(CoreEvent::Timeline(TimelineEvent::DisplayPolicyUpdated {
            hide_redacted: self.state.settings.values.display.hide_redacted,
            show_room_and_member_changes: self
                .state
                .settings
                .values
                .display
                .show_room_and_member_changes,
        }));
    }

    async fn send_timeline_command_or_fail(&self, request_id: RequestId, command: TimelineCommand) {
        if !self
            .account_actor
            .send(AccountMessage::TimelineCommand(command))
            .await
        {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::ShutdownFailed,
            });
        }
    }

    async fn ensure_room_event_cached(
        &self,
        request_id: RequestId,
        room_id: &str,
        event_id: &str,
    ) -> bool {
        let (response_tx, response_rx) = oneshot::channel();
        if !self
            .account_actor
            .send(AccountMessage::EnsureRoomEventCached {
                request_id,
                room_id: room_id.to_owned(),
                event_id: event_id.to_owned(),
                response_tx,
            })
            .await
        {
            return false;
        }
        response_rx
            .await
            .map(|r| matches!(r, crate::account::RoomEventLookupResult::Located { .. }))
            .unwrap_or(false)
    }

    fn current_account_key(&self) -> Option<AccountKey> {
        match &self.state.session {
            SessionState::Provisional { info, .. }
            | SessionState::AwaitingVerification { info, .. }
            | SessionState::Verifying { info, .. }
            | SessionState::AwaitingBootstrapConfirmation { info, .. }
            | SessionState::Rejecting { info, .. }
            | SessionState::Ready(info)
            | SessionState::Locked(info) => Some(AccountKey(info.user_id.clone())),
            SessionState::SignedOut
            | SessionState::Restoring
            | SessionState::SwitchingAccount { .. }
            | SessionState::Authenticating { .. }
            | SessionState::CapabilityBlocked { .. }
            | SessionState::LoggingOut => None,
        }
    }

    fn current_thread_timeline_key(&self) -> Option<TimelineKey> {
        let account_key = self.current_account_key()?;
        match &self.state.thread {
            ThreadPaneState::Opening {
                room_id,
                root_event_id,
                ..
            }
            | ThreadPaneState::Open {
                room_id,
                root_event_id,
                ..
            }
            // #1473: a Failed pane still owns its key so closing or replacing
            // it unsubscribes any actor the failed open left behind.
            | ThreadPaneState::Failed {
                room_id,
                root_event_id,
                ..
            } => Some(TimelineKey {
                account_key,
                kind: TimelineKind::Thread {
                    room_id: room_id.clone(),
                    root_event_id: root_event_id.clone(),
                },
            }),
            ThreadPaneState::Closed => None,
        }
    }

    fn current_room_timeline_key(&self) -> Option<TimelineKey> {
        let account_key = self.current_account_key()?;
        let room_id = self.state.navigation.active_room_id.clone()?;
        Some(TimelineKey {
            account_key,
            kind: TimelineKind::Room { room_id },
        })
    }

    /// Whether the thread pane already shows this thread, in any of its open
    /// states. Such a pane keeps its composer and staged uploads.
    fn thread_pane_targets(&self, room_id: &str, root_event_id: &str) -> bool {
        match &self.state.thread {
            ThreadPaneState::Opening {
                room_id: open_room,
                root_event_id: open_root,
                ..
            }
            | ThreadPaneState::Open {
                room_id: open_room,
                root_event_id: open_root,
                ..
            } => open_room == room_id && open_root == root_event_id,
            // #1473: a failed pane is terminal until a user transition, so a
            // reply retries the open instead of reporting a failed pane as open.
            ThreadPaneState::Failed { .. } => false,
            ThreadPaneState::Closed => false,
        }
    }

    /// Open the thread pane on one root: release the pane this replaces, reduce
    /// the open, and dispatch its effects.
    ///
    /// Reports whether the reducer opened the pane. Both the renderer's
    /// `OpenThread` command and the #1853 direct-reply reveal go through here, so
    /// a thread pane opens one way whatever asked for it.
    async fn open_thread_pane(
        &mut self,
        request_id: RequestId,
        room_id: String,
        root_event_id: String,
        intent: ThreadOpenIntent,
    ) -> bool {
        let replaced_thread_key =
            self.unsubscribe_replaced_thread_timeline(&room_id, &root_event_id);
        let effects = Box::pin(self.reduce_app_action(AppAction::OpenThread {
            room_id,
            root_event_id,
            intent,
        }))
        .await;
        let opened = effects_open_thread_timeline(&effects);
        if opened && let Some(key) = replaced_thread_key {
            Box::pin(self.send_timeline_command_or_fail(
                request_id,
                TimelineCommand::Unsubscribe { request_id, key },
            ))
            .await;
        }
        Box::pin(self.handle_app_effects(request_id, effects)).await;
        opened
    }

    fn unsubscribe_replaced_thread_timeline(
        &self,
        room_id: &str,
        root_event_id: &str,
    ) -> Option<TimelineKey> {
        let replacement_key = TimelineKey {
            account_key: self.current_account_key()?,
            kind: TimelineKind::Thread {
                room_id: room_id.to_owned(),
                root_event_id: root_event_id.to_owned(),
            },
        };
        unsubscribe_replaced_thread_timeline_key(
            self.current_thread_timeline_key(),
            replacement_key,
        )
    }

    /// Publish a result set the state admitted.
    ///
    /// Only the accepted query's own result reaches the event stream, and only
    /// once: the state is the authority on both.
    fn publish_admitted_search_results(
        &mut self,
        request_sequence: u64,
        results: &[koushi_state::SearchResult],
    ) {
        let Some(active) = self
            .active_search_request
            .as_ref()
            .filter(|active| active.request_id.sequence == request_sequence)
        else {
            return;
        };
        let request_id = active.request_id;
        self.emit(CoreEvent::Search(
            koushi_protocol::event::SearchEvent::Results {
                request_id,
                results: crate::search::compact_search_results(results),
            },
        ));
    }

    fn emit(&self, event: CoreEvent) {
        // A send error only means no consumer is currently attached.
        let _ = self.event_tx.send(event);
    }

    fn settle_command_admissions(&mut self) {
        let generation = self.state_generation;
        for admission in self.pending_command_admissions.drain(..) {
            let _ = admission.send(CoreCommandAdmission {
                admitted_generation: generation,
            });
        }
    }

    fn publish_state_change(&mut self, before_state: &AppState) -> u64 {
        if let Some(generation) = self.publish_state_delta(before_state) {
            return generation;
        }
        if &self.state != before_state {
            self.publish_snapshot_refresh_without_delta();
        }
        self.state_generation
    }

    /// Refresh internal snapshot-only state without inventing a StateDelta
    /// generation. Composer drafts and scheduled-send persistence are excluded
    /// from the WebView delta contract but remain observable to Core consumers.
    fn publish_snapshot_refresh_without_delta(&self) {
        let _ = self.snapshot_tx.send(VersionedAppStateSnapshot {
            generation: self.state_generation,
            state: self.state.clone(),
        });
    }

    fn publish_state_delta(&mut self, before_state: &AppState) -> Option<u64> {
        let delta = build_state_delta(self.state_generation + 1, before_state, &self.state)?;
        self.state_generation = delta.generation;
        let _ = self.snapshot_tx.send(VersionedAppStateSnapshot {
            generation: self.state_generation,
            state: self.state.clone(),
        });
        self.emit(CoreEvent::StateDelta(delta));
        Some(self.state_generation)
    }
}

fn unsubscribe_replaced_thread_timeline_key(
    current_key: Option<TimelineKey>,
    replacement_key: TimelineKey,
) -> Option<TimelineKey> {
    unsubscribe_replaced_timeline_key(current_key, replacement_key)
}

fn current_session_status_noop_event(
    request_id: RequestId,
    already_checking: bool,
    published_generation: u64,
) -> Option<CoreEvent> {
    already_checking.then_some(CoreEvent::IntentLifecycle {
        request_id,
        outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::AlreadyActive),
        published_generation,
    })
}

fn is_ready_session_for_commands(session: &SessionState) -> bool {
    matches!(session, SessionState::Ready(_))
}

/// A rejected history export or retry (range, unknown room or Space, a stale
/// retry target, or one already in flight) leaves the reducer unchanged; the
/// command settles as a room failure.
fn history_export_projection_failure(command: &AccountCommand) -> Option<CoreFailure> {
    matches!(
        command,
        AccountCommand::ExportHistory { .. } | AccountCommand::RetryHistoryExport { .. }
    )
    .then_some(CoreFailure::RoomOperationFailed {
        kind: RoomFailureKind::Sdk,
    })
}

/// Verify user refused by the reducer in a ready session: another
/// verification flow is in progress (#1024). Without a ready session the
/// refusal stays `SessionRequired`.
fn contact_security_projection_failure(
    state: &AppState,
    command: &AccountCommand,
) -> Option<CoreFailure> {
    let AccountCommand::ContactSecurity {
        request: koushi_protocol::command::ContactSecurityRequest::RequestVerification { .. },
        ..
    } = command
    else {
        return None;
    };
    (matches!(state.session, SessionState::Ready(_))
        && state.e2ee_trust.verification.is_in_progress())
    .then_some(CoreFailure::VerificationInProgress)
}

/// Account-management and UIA continuation commands refused by the reducer in
/// a ready session: another operation is active, or the UIA flow does not
/// match the pending continuation (#2480). Without a ready session the
/// refusal stays `SessionRequired`.
fn account_management_projection_failure(
    state: &AppState,
    command: &AccountCommand,
) -> Option<CoreFailure> {
    if !matches!(
        command,
        AccountCommand::ChangePassword { .. }
            | AccountCommand::DeactivateAccount { .. }
            | AccountCommand::SignOutOtherSessions { .. }
            | AccountCommand::SubmitAccountManagementUia { .. }
    ) {
        return None;
    }
    matches!(state.session, SessionState::Ready(_)).then_some(CoreFailure::AccountOperationFailed {
        kind: koushi_state::AuthFailureKind::Unsupported,
    })
}

fn secure_backup_setup_projection_failure(
    state: &AppState,
    command: &AccountCommand,
) -> Option<CoreFailure> {
    match command {
        // Stale or forged confirmation: no revealed key matches (#927).
        AccountCommand::ConfirmSecureBackupRecoveryKeySaved { .. } => {
            return Some(CoreFailure::SecureBackupSetupFailedNoOp);
        }
        // A passphrase change that would replace a revealed key or duplicate
        // one in flight; without a ready session it stays SessionRequired.
        AccountCommand::ChangeSecureBackupPassphrase { .. } => {
            return matches!(state.session, SessionState::Ready(_))
                .then_some(CoreFailure::SecureBackupSetupFailedNoOp);
        }
        _ => {}
    }
    let AccountCommand::BootstrapSecureBackup { request, .. } = command else {
        return None;
    };
    if matches!(
        state.e2ee_trust.key_management.secure_backup_setup,
        koushi_state::SecureBackupSetupState::SettingUp { .. }
    ) {
        return Some(CoreFailure::SecureBackupSetupFailedNoOp);
    }
    Some(match request.intent.admission(&state.secure_backup_gate) {
        SecureBackupSetupAdmission::ConfirmationRequired => {
            CoreFailure::SecureBackupSetupConfirmationRequired
        }
        SecureBackupSetupAdmission::Allowed => CoreFailure::SecureBackupSetupFailedNoOp,
        SecureBackupSetupAdmission::FailedNoOp => CoreFailure::SecureBackupSetupFailedNoOp,
    })
}

fn is_verification_gate_command(command: &CoreCommand, session: &SessionState) -> bool {
    // The optional "Save to file" for the identity bootstrap's revealed key
    // (#1049); AccountActor validates the reveal id against its held copy.
    if matches!(
        command,
        CoreCommand::Account(AccountCommand::SaveSecureBackupRecoveryKey { .. })
    ) {
        return matches!(session, SessionState::AwaitingBootstrapConfirmation { .. });
    }
    if let CoreCommand::Account(AccountCommand::KeptRecoveryKey { operation, .. }) = command {
        use koushi_protocol::command::KeptRecoveryKeyOperation as Operation;
        return match operation {
            Operation::KeepRevealed { .. } => {
                matches!(session, SessionState::AwaitingBootstrapConfirmation { .. })
            }
            Operation::Forget => matches!(
                session,
                SessionState::AwaitingVerification { .. }
                    | SessionState::AwaitingBootstrapConfirmation { .. }
            ),
            Operation::Inspect | Operation::RecoverAndKeep { .. } | Operation::RecoverWithKept => {
                matches!(session, SessionState::AwaitingVerification { .. })
            }
        };
    }
    if matches!(
        command,
        CoreCommand::Account(
            AccountCommand::ResetIdentity { .. }
                | AccountCommand::SubmitIdentityResetAuth { .. }
                | AccountCommand::CancelIdentityReset { .. }
                // Keys another app still holds are brought to safety before
                // the reset gives up the backup.
                | AccountCommand::ImportMigratedRoomKeys { .. }
        )
    ) {
        return session.is_existing_identity_gate();
    }
    if matches!(
        command,
        CoreCommand::Account(AccountCommand::RetryCurrentDeviceTrustDiscovery { .. })
    ) {
        return matches!(
            session,
            SessionState::Provisional {
                phase: koushi_state::ProvisionalPhase::RecheckingTrust { .. },
                ..
            } | SessionState::AwaitingVerification { .. }
        );
    }
    if matches!(
        command,
        CoreCommand::Account(
            AccountCommand::StartDeviceCleanup { .. }
                | AccountCommand::SubmitDeviceCleanupUia { .. }
                | AccountCommand::EraseDeviceCleanupLocalDataAnyway { .. }
        )
    ) {
        return matches!(
            session,
            SessionState::AwaitingVerification { .. }
                | SessionState::Provisional {
                    phase: koushi_state::ProvisionalPhase::RecheckingTrust { .. },
                    ..
                }
        );
    }
    if !matches!(
        session,
        SessionState::Provisional { .. }
            | SessionState::AwaitingVerification { .. }
            | SessionState::Verifying { .. }
            | SessionState::AwaitingBootstrapConfirmation { .. }
    ) {
        return false;
    }
    matches!(
        command,
        CoreCommand::Account(
            AccountCommand::RequestVerification { .. }
                | AccountCommand::RetryCurrentDeviceTrustDiscovery { .. }
                | AccountCommand::SubmitRecovery { .. }
                | AccountCommand::StartSessionBootstrap { .. }
                | AccountCommand::ConfirmSessionBootstrapSaved { .. }
                | AccountCommand::ResetLocalData { .. }
                | AccountCommand::StartOwnUserSas { .. }
                | AccountCommand::AcceptVerification { .. }
                | AccountCommand::ConfirmSasVerification { .. }
                | AccountCommand::CancelVerification { .. }
        )
    )
}

fn account_settings_session_key(state: &AppState) -> Option<koushi_protocol::SessionKeyId> {
    let info = match &state.session {
        SessionState::SwitchingAccount { info }
        | SessionState::Provisional { info, .. }
        | SessionState::AwaitingVerification { info, .. }
        | SessionState::Verifying { info, .. }
        | SessionState::AwaitingBootstrapConfirmation { info, .. }
        | SessionState::Rejecting { info, .. }
        | SessionState::Ready(info)
        | SessionState::Locked(info)
        | SessionState::CapabilityBlocked { info, .. } => info,
        SessionState::SignedOut
        | SessionState::Restoring
        | SessionState::Authenticating { .. }
        | SessionState::LoggingOut => return None,
    };
    Some(session_key_id_from_info(info))
}

fn room_preferences_session_key(state: &AppState) -> Option<koushi_protocol::SessionKeyId> {
    composer_draft_session_key(state)
}

fn effects_open_thread_timeline(effects: &[AppEffect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, AppEffect::OpenThreadTimeline { .. }))
}

fn account_command_projected_action(command: &AccountCommand) -> Option<AppAction> {
    match command {
        AccountCommand::DiscoverLogin { homeserver, .. } => {
            Some(AppAction::LoginDiscoveryRequested {
                homeserver: homeserver.clone(),
            })
        }
        AccountCommand::RequestVerification { request_id, target } => {
            Some(AppAction::VerificationRequestSent {
                request_id: request_id.sequence,
                target: target.clone(),
            })
        }
        AccountCommand::SubmitRecovery {
            request_id,
            request,
        } => Some(AppAction::E2eeRecoverySubmitted {
            flow_id: request_id.sequence,
            request: request.clone(),
        }),
        AccountCommand::StartSessionBootstrap { flow_id, .. } => {
            Some(AppAction::VerificationMethodSubmitted {
                method: koushi_state::VerificationMethod::Bootstrap,
                flow_id: *flow_id,
            })
        }
        AccountCommand::StartOwnUserSas { flow_id, .. } => {
            Some(AppAction::VerificationMethodSubmitted {
                method: koushi_state::VerificationMethod::ExistingDeviceSas,
                flow_id: *flow_id,
            })
        }
        AccountCommand::AcceptVerification { flow_id, .. } => {
            Some(AppAction::VerificationAccepted {
                request_id: *flow_id,
            })
        }
        AccountCommand::ConfirmSasVerification { flow_id, .. } => {
            Some(AppAction::VerificationConfirmed {
                request_id: *flow_id,
            })
        }
        AccountCommand::BootstrapCrossSigning { request_id, .. } => {
            Some(AppAction::BootstrapCrossSigningRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::EnableKeyBackup { request_id, .. } => {
            Some(AppAction::EnableKeyBackupRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::RestoreKeyBackup {
            request_id,
            version,
            ..
        } => Some(AppAction::RestoreKeyBackupRequested {
            request_id: request_id.sequence,
            version: version.clone(),
        }),
        AccountCommand::ExportRoomKeys { request_id, .. } => {
            Some(AppAction::RoomKeyExportRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::ExportHistory {
            request_id,
            request,
        } => Some(AppAction::HistoryExportRequested {
            request_id: request_id.sequence,
            scope: request.scope.clone(),
            range: request.range.clone(),
        }),
        AccountCommand::StopHistoryExport {
            target_request_id, ..
        } => Some(AppAction::HistoryExportStopRequested {
            request_id: target_request_id.sequence,
        }),
        AccountCommand::RetryHistoryExport {
            request_id,
            target_request_id,
        } => Some(AppAction::HistoryExportRetryRequested {
            request_id: request_id.sequence,
            target_request_id: target_request_id.sequence,
        }),
        AccountCommand::ImportRoomKeys { request_id, .. } => {
            Some(AppAction::RoomKeyImportRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::ImportMigratedRoomKeys { request_id } => {
            Some(AppAction::RoomKeyImportRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::BootstrapSecureBackup {
            request_id,
            request,
        } => Some(AppAction::SecureBackupSetupRequested {
            request_id: request_id.sequence,
            intent: request.intent,
        }),
        AccountCommand::RecoverSecureBackup { .. }
        | AccountCommand::RetrySecureBackupInspection { .. } => Some(
            AppAction::SecureBackupGateChanged(koushi_state::SecureBackupGateState::Checking),
        ),
        AccountCommand::ChangeSecureBackupPassphrase { request_id, .. } => {
            Some(AppAction::SecureBackupPassphraseChangeRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::ConfirmSecureBackupRecoveryKeySaved {
            reveal_request_id, ..
        } => Some(AppAction::SecureBackupRecoveryKeyConfirmed {
            reveal_request_id: *reveal_request_id,
        }),
        AccountCommand::ResetIdentity { request_id } => Some(AppAction::ResetIdentityRequested {
            request_id: request_id.sequence,
        }),
        AccountCommand::CancelIdentityReset { flow_id, .. } => {
            Some(AppAction::ResetIdentityCancelled {
                request_id: *flow_id,
            })
        }
        AccountCommand::ProbeLocalEncryptionHealth { request_id } => {
            Some(AppAction::LocalEncryptionProbeRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::ResetLocalData { request_id } => Some(AppAction::ResetLocalDataRequested {
            request_id: request_id.sequence,
        }),
        AccountCommand::StartDeviceCleanup { request_id } => {
            Some(AppAction::DeviceCleanupStartRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::SubmitDeviceCleanupUia {
            request_id: _,
            flow_id,
            ..
        } => Some(AppAction::DeviceCleanupUiaSubmitted {
            request_id: *flow_id,
            flow_id: *flow_id,
        }),
        AccountCommand::EraseDeviceCleanupLocalDataAnyway { request_id } => {
            Some(AppAction::DeviceCleanupEraseLocalAnywayRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::SubmitIdentityResetAuth { flow_id, .. } => {
            Some(AppAction::ResetIdentityAuthSubmitted {
                request_id: *flow_id,
            })
        }
        AccountCommand::RefreshCurrentSessionStatus {
            request_id,
            trigger,
        } => Some(AppAction::CurrentSessionStatusRefreshRequested {
            request_id: request_id.sequence,
            trigger: *trigger,
            now_ms: crate::time::current_epoch_ms(),
        }),
        AccountCommand::LoadAccountManagementCapabilities { .. } => {
            Some(AppAction::AccountManagementCapabilitiesLoadRequested)
        }
        AccountCommand::ChangePassword { request_id, .. } => {
            Some(AppAction::AccountManagementRequested {
                request_id: request_id.sequence,
                operation: AccountManagementOperation::ChangePassword,
            })
        }
        AccountCommand::DeactivateAccount { request_id, .. } => {
            Some(AppAction::AccountManagementRequested {
                request_id: request_id.sequence,
                operation: AccountManagementOperation::DeactivateAccount,
            })
        }
        AccountCommand::SignOutOtherSessions { request_id, .. } => {
            Some(AppAction::AccountManagementRequested {
                request_id: request_id.sequence,
                operation: AccountManagementOperation::SignOutOtherSessions,
            })
        }
        AccountCommand::SubmitAccountManagementUia {
            request_id: _,
            flow_id,
            ..
        } => Some(AppAction::AccountManagementAuthSubmitted {
            request_id: *flow_id,
            flow_id: *flow_id,
        }),
        AccountCommand::AccountNotifications {
            request_id,
            request,
        } => Some(account_notifications_action(request_id.sequence, request)),
        AccountCommand::SavedMessages {
            request_id,
            request,
        } => Some(saved_messages_action(request_id.sequence, request)),
        AccountCommand::ImagePacks {
            request_id,
            request,
        } => image_packs_action(request_id.sequence, request),
        AccountCommand::ContactSecurity {
            request_id,
            request,
        } => Some(match request {
            koushi_protocol::command::ContactSecurityRequest::Load { user_id } => {
                AppAction::ContactSecurityLoadRequested {
                    request_id: request_id.sequence,
                    user_id: user_id.clone(),
                }
            }
            koushi_protocol::command::ContactSecurityRequest::RequestVerification { user_id } => {
                AppAction::VerificationRequestSent {
                    request_id: request_id.sequence,
                    target: koushi_state::VerificationTarget {
                        user_id: user_id.clone(),
                        // In-room requests target the user; the answering
                        // device is only known once they accept.
                        device_id: String::new(),
                    },
                }
            }
            koushi_protocol::command::ContactSecurityRequest::Close => {
                AppAction::ContactSecurityClosed
            }
        }),
        AccountCommand::SoftLogoutReauth { request_id, .. } => {
            Some(AppAction::SoftLogoutReauthRequested {
                request_id: request_id.sequence,
            })
        }
        AccountCommand::SetDisplayName {
            request_id,
            display_name,
        } => Some(AppAction::ProfileUpdateRequested {
            request_id: request_id.sequence,
            request: ProfileUpdateRequest::SetDisplayName {
                display_name: display_name.clone(),
            },
        }),
        AccountCommand::SetLocalUserAlias {
            request_id,
            user_id,
            alias,
        } => Some(AppAction::LocalUserAliasUpdateRequested {
            request_id: request_id.sequence,
            user_id: user_id.clone(),
            alias: alias.clone(),
        }),
        // An empty picture stands for none.
        AccountCommand::RemoveAvatar { request_id } => Some(AppAction::ProfileUpdateRequested {
            request_id: request_id.sequence,
            request: ProfileUpdateRequest::SetAvatar {
                mime_type: String::new(),
                byte_count: 0,
            },
        }),
        AccountCommand::SetAvatar {
            request_id,
            request,
        } => Some(AppAction::ProfileUpdateRequested {
            request_id: request_id.sequence,
            request: ProfileUpdateRequest::SetAvatar {
                mime_type: request.mime_type.clone(),
                byte_count: request.bytes.len() as u64,
            },
        }),
        AccountCommand::IgnoreUser {
            request_id,
            user_id,
        } => Some(AppAction::IgnoredUserUpdateRequested {
            request_id: request_id.sequence,
            user_id: user_id.clone(),
            ignored: true,
        }),
        AccountCommand::UnignoreUser {
            request_id,
            user_id,
        } => Some(AppAction::IgnoredUserUpdateRequested {
            request_id: request_id.sequence,
            user_id: user_id.clone(),
            ignored: false,
        }),
        AccountCommand::ReportUser { .. } => None,
        AccountCommand::LoginPassword {
            request_id,
            request,
            ..
        } => Some(AppAction::AuthenticationStarted {
            attempt_id: LoginAttemptId::new(request_id.connection_id.0, request_id.sequence),
            homeserver: request.homeserver.clone(),
        }),
        AccountCommand::RestoreSession { .. } | AccountCommand::RestoreLastSession { .. } => {
            Some(AppAction::RestoreSessionRequested)
        }
        AccountCommand::CompleteOidcLogin { .. }
        | AccountCommand::StartOidcLogin { .. }
        | AccountCommand::CancelOidcLogin { .. }
        | AccountCommand::RetrySlidingSyncCapability { .. }
        | AccountCommand::ChangeHomeserver { .. }
        | AccountCommand::QuerySavedSessions { .. }
        | AccountCommand::SetPresence { .. }
        | AccountCommand::DownloadAvatarThumbnail { .. }
        | AccountCommand::CancelAvatarThumbnail { .. }
        | AccountCommand::Logout { .. }
        | AccountCommand::CancelVerification { .. }
        | AccountCommand::RetryCurrentDeviceTrustDiscovery { .. }
        // The actor says what the store holds, and submits a recovery itself.
        | AccountCommand::KeptRecoveryKey { .. }
        | AccountCommand::RecoveryKeyQuestion { .. }
        // The actor validates the revealed key and settles the save outcome.
        | AccountCommand::SaveSecureBackupRecoveryKey { .. }
        // The actor clears the persisted delivery marker before the reveal
        // may drop the key (#1049), then settles the confirmation.
        | AccountCommand::ConfirmSessionBootstrapSaved { .. }
        | AccountCommand::SwitchAccount { .. } => None,
    }
}

fn current_session_sync_state(
    sync: &koushi_state::SyncState,
) -> koushi_state::CurrentSessionSyncState {
    match sync {
        koushi_state::SyncState::Stopped => koushi_state::CurrentSessionSyncState::Stopped,
        koushi_state::SyncState::Starting => koushi_state::CurrentSessionSyncState::Starting,
        koushi_state::SyncState::Running => koushi_state::CurrentSessionSyncState::Running,
        koushi_state::SyncState::Failed { .. } | koushi_state::SyncState::Reconnecting { .. } => {
            koushi_state::CurrentSessionSyncState::Error
        }
    }
}

fn map_state_search_scope_to_core(scope: AppSearchScope) -> SearchScope {
    match scope {
        AppSearchScope::AllRooms => SearchScope::AllRooms,
        AppSearchScope::CurrentSpace { space_id } => SearchScope::CurrentSpace { space_id },
        AppSearchScope::CurrentRoom { room_id } => SearchScope::CurrentRoom { room_id },
    }
}

mod event_queue_diagnostics;
#[cfg(test)]
mod event_queue_diagnostics_tests;
#[cfg(test)]
mod notification_delivery_tests;
#[cfg(test)]
mod tests;
pub use event_queue_diagnostics::{EventQueueDiagnostics, EventReceiverDiagnostics};

/// Reducer projection of an account-notifications command (#981). Only the
/// operation kind crosses into reducer state; addresses and credentials stay
/// in the command for the account actor.
fn account_notifications_action(
    request_id: u64,
    request: &koushi_protocol::command::AccountNotificationsRequest,
) -> AppAction {
    use koushi_protocol::command::AccountNotificationsRequest as Request;
    use koushi_state::AccountNotificationsOperation as Operation;

    let operation = match request {
        Request::Load => return AppAction::AccountNotificationsLoadRequested { request_id },
        Request::SubmitUia { flow_id, .. } => {
            return AppAction::AccountNotificationsUiaSubmitted {
                request_id: *flow_id,
                flow_id: *flow_id,
            };
        }
        Request::CancelPendingEmail => return AppAction::AccountNotificationsPendingEmailCancelled,
        Request::SetCategory { category, enabled } => Operation::SetCategory {
            category: *category,
            enabled: *enabled,
        },
        Request::SetAccountPush { enabled } => Operation::SetAccountPush { enabled: *enabled },
        Request::RequestEmailToken { .. } => Operation::RequestEmailToken,
        Request::ResendEmailToken => Operation::ResendEmailToken,
        Request::ConfirmEmail => Operation::ConfirmEmail,
        Request::EnableEmailNotifications { .. } => Operation::EnableEmailNotifications,
        Request::DisableEmailNotifications => Operation::DisableEmailNotifications,
        Request::AddKeyword { pattern } => Operation::AddNotificationKeyword {
            pattern: pattern.clone(),
        },
        Request::RemoveKeyword { rule_id } => Operation::RemoveNotificationKeyword {
            rule_id: rule_id.clone(),
        },
    };
    AppAction::AccountNotificationsOperationRequested {
        request_id,
        operation,
    }
}

fn saved_messages_action(
    request_id: u64,
    request: &koushi_protocol::command::SavedMessagesRequest,
) -> AppAction {
    use koushi_protocol::command::SavedMessagesRequest as Request;
    match request {
        Request::List => AppAction::SavedMessagesLoadRequested { request_id },
        Request::Save { room_id, event_id } => AppAction::SavedMessageSaveRequested {
            request_id,
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        },
        Request::Unsave { room_id, event_id } => AppAction::SavedMessageUnsaveRequested {
            request_id,
            room_id: room_id.clone(),
            event_id: event_id.clone(),
        },
    }
}

fn image_packs_action(
    request_id: u64,
    request: &koushi_protocol::command::ImagePacksRequest,
) -> Option<AppAction> {
    use koushi_protocol::command::ImagePacksRequest as Request;
    use koushi_state::ImagePacksOperation;
    match request {
        Request::List { .. } => Some(AppAction::ImagePacksLoadRequested { request_id }),
        Request::LoadRoomPacks { .. } => None,
        Request::CreatePack { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::CreatePack,
        }),
        Request::DeletePack { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::DeletePack,
        }),
        Request::AddImage { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::AddImage,
        }),
        Request::RemoveImage { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::RemoveImage,
        }),
        Request::SetShortcode { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::SetShortcode,
        }),
        Request::ImportPack { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::ImportPack,
        }),
        Request::ExportPack { .. } => Some(AppAction::ImagePackMutationRequested {
            request_id,
            operation: ImagePacksOperation::ExportPack,
        }),
        Request::DownloadThumbnail { mxc_uri } => Some(AppAction::ImagePackThumbnailRequested {
            request_id,
            mxc_uri: mxc_uri.clone(),
        }),
    }
}
