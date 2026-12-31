use super::{CoreCommandEnvelope, CoreRuntime, NEXT_RUNTIME_CONNECTION_ID};
use crate::command_policy::{CoreCommandPolicy, native_artifact_for_command};
use crate::composer_draft_lifecycle::{
    ComposerDraftCommandPermit, ComposerDraftLeaseAdmission, ComposerDraftLeaseAdmissionFailure,
    ComposerDraftLeaseFailure, ComposerDraftLeaseId, ComposerDraftLeaseRegistry,
    ComposerDraftScope, ComposerRendererGeneration,
};
use crate::direct_operations::{AttachmentFetchFailure, FetchedAttachment};
use crate::event_projection::{
    project_room_event_display_labels, project_timeline_event_display_labels,
};
use crate::media_staging::MediaStagingService;
use crate::native_artifact::{NativeArtifactError, NativeArtifactKind, NativeArtifactPort};
use crate::room_event_view::RoomEventViewSnapshot;
use koushi_protocol::command::{
    AppCommand, CoreCommand, EventNavigationMissingTargetPolicy, RoomCommand,
};
use koushi_protocol::event::{CoreEvent, IntentNoOpReason, IntentOutcome};
use koushi_protocol::ids::{RequestId, RuntimeConnectionId};
use koushi_protocol::state_update::{
    AppStateSnapshot, CoreCommandAdmission, VersionedAppStateSnapshot,
};
use koushi_state::ComposerDraftRevision;
use koushi_state::{EventNavigationFailureKind, EventNavigationSource, EventNavigationState};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CommandSubmitError {
    #[error("core runtime is closed")]
    RuntimeClosed,
    #[error("request id does not belong to this connection")]
    InvalidRequestId,
    #[error("composer draft command requires lease admission")]
    ComposerLeaseRequired,
    #[error("command does not carry a composer draft revision")]
    ComposerLeaseNotRequired,
    #[error("composer draft lease admission failed")]
    ComposerLease(ComposerDraftLeaseFailure),
    #[error("native artifact registration failed")]
    NativeArtifact(NativeArtifactError),
}

/// Typed terminal failures returned by [`CoreConnection::select_room_and_wait`].
///
/// A matching `Committed` or benign no-op lifecycle event is only progress;
/// selection succeeds once the requested room is visible in the latest versioned
/// watch snapshot. Other requests and lagged broadcast events are ignored or
/// recovered from that snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EventNavigationError {
    #[error("event navigation command could not be submitted: {0}")]
    CommandSubmit(#[source] CommandSubmitError),
    #[error("event navigation command was rejected")]
    Rejected,
    #[error("event navigation failed: {0:?}")]
    Failed(EventNavigationFailureKind),
    #[error("core event stream closed")]
    EventStreamClosed,
    #[error("event navigation timed out")]
    Timeout,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SelectRoomError {
    #[error("room selection command could not be submitted: {0}")]
    CommandSubmit(#[source] CommandSubmitError),
    #[error("room selection requires a ready session")]
    SessionNotReady,
    #[error("room is not present in the current state")]
    RoomNotInState,
    #[error("room selection failed without a state change: {0:?}")]
    FailedNoOp(IntentNoOpReason),
    #[error("room selection operation failed: {0:?}")]
    OperationFailed(koushi_protocol::failure::CoreFailure),
    #[error("core event stream closed")]
    EventStreamClosed,
    #[error("room selection timed out")]
    Timeout,
}

/// Surfaced when a consumer fell behind the bounded event queue. The
/// consumer must resync from the latest snapshot and (in later phases) the
/// per-timeline resync events; intermediate discrete events were dropped
/// for this consumer only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EventStreamLag {
    pub skipped: u64,
}

/// A cancellation signal for an attached reader subscription.
#[derive(Clone)]
pub struct ReaderSubscriptionCloser(watch::Sender<bool>);

impl ReaderSubscriptionCloser {
    /// Stop a pending receive without requiring the subscription mutex.
    pub fn close(&self) {
        self.0.send_replace(true);
    }
}

/// One attached consumer: allocates request ids, submits commands, and
/// observes the shared event stream plus the latest snapshot.
pub struct ReaderSubscription {
    consumer: crate::view_scope_lifecycle::ViewConsumer,
    scope: crate::view_scope_lifecycle::OwnedViewScope,
    close_tx: watch::Sender<bool>,
    close_rx: watch::Receiver<bool>,
}

/// Non-receiving capability for one subscription. Does not retain the scope
/// owner or require the mutex held by a pending delivery.
#[derive(Clone)]
pub struct ReaderSubscriptionControl {
    consumer: crate::view_scope_lifecycle::ViewConsumer,
    scope: koushi_protocol::view::ViewScopeId,
    close_rx: watch::Receiver<bool>,
}

impl ReaderSubscription {
    pub fn control(&self) -> ReaderSubscriptionControl {
        ReaderSubscriptionControl {
            consumer: self.consumer.clone(),
            scope: self.scope.id(),
            close_rx: self.close_rx.clone(),
        }
    }
    pub fn id(&self) -> koushi_protocol::view::ViewScopeId {
        self.scope.id()
    }

    pub fn close_handle(&self) -> ReaderSubscriptionCloser {
        ReaderSubscriptionCloser(self.close_tx.clone())
    }

    pub async fn next_delivery(&mut self) -> Option<koushi_protocol::view::ViewDelivery> {
        let mut close_rx = self.close_rx.clone();
        let delivery = tokio::select! {
            _ = wait_for_reader_close(&mut close_rx) => return None,
            delivery = self.scope.next_delivery() => delivery?,
        };
        if *self.close_rx.borrow() {
            return None;
        }
        match delivery {
            crate::view_scope_lifecycle::ScopeDelivery::Model { revision, model } => {
                Some(koushi_protocol::view::ViewDelivery::Model {
                    scope: self.scope.id(),
                    revision,
                    model: model.model.clone(),
                })
            }
            crate::view_scope_lifecycle::ScopeDelivery::Retired(reason) => {
                Some(koushi_protocol::view::ViewDelivery::Retired {
                    scope: self.scope.id(),
                    reason,
                })
            }
        }
    }

    pub fn ack_model(
        &self,
        revision: koushi_protocol::view::ViewRevision,
    ) -> Result<(), crate::view_scope_lifecycle::ScopeError> {
        self.control().ack_model(revision)
    }

    pub fn observe_avatars(
        &self,
        revision: koushi_protocol::view::ViewRevision,
        sequence: u64,
        visible: &[String],
        prefetch: &[String],
    ) -> Result<(), crate::view_scope_lifecycle::ScopeError> {
        self.control()
            .observe_avatars(revision, sequence, visible, prefetch)
    }

    pub fn update_window(
        &self,
        request: koushi_protocol::view::ReaderWindowRequest,
    ) -> Result<(), crate::view_scope_lifecycle::ScopeError> {
        self.control().update_window(request)
    }

    pub fn resource_content(
        &self,
        revision: koushi_protocol::view::ViewRevision,
        source_ref: &str,
    ) -> Result<
        Option<crate::renderable_thumbnail::RenderableThumbnailContent>,
        crate::view_scope_lifecycle::ScopeError,
    > {
        self.control().resource_content(revision, source_ref)
    }
}

impl ReaderSubscriptionControl {
    pub fn ack_model(
        &self,
        revision: koushi_protocol::view::ViewRevision,
    ) -> Result<(), crate::view_scope_lifecycle::ScopeError> {
        if *self.close_rx.borrow() {
            return Err(crate::view_scope_lifecycle::ScopeError::Closed);
        }
        self.consumer.ack_model(self.scope, revision)
    }

    /// Report visible and bounded prefetch user IDs from an acknowledged model.
    /// Rust supplies session context and resolves private resource identities.
    pub fn observe_avatars(
        &self,
        revision: koushi_protocol::view::ViewRevision,
        sequence: u64,
        visible: &[String],
        prefetch: &[String],
    ) -> Result<(), crate::view_scope_lifecycle::ScopeError> {
        if *self.close_rx.borrow() {
            return Err(crate::view_scope_lifecycle::ScopeError::Closed);
        }
        self.consumer
            .observe_current_reader_avatars(self.scope, revision, sequence, visible, prefetch)
    }

    pub fn update_window(
        &self,
        request: koushi_protocol::view::ReaderWindowRequest,
    ) -> Result<(), crate::view_scope_lifecycle::ScopeError> {
        if *self.close_rx.borrow() {
            return Err(crate::view_scope_lifecycle::ScopeError::Closed);
        }
        self.consumer.update_reader_window(
            self.scope,
            request.installed_revision,
            request.sequence,
            request.target,
            request.limit,
        )
    }

    /// Read an installed resource only through this consumer's live scope.
    /// Bytes are copied after Core has checked ownership and revision.
    pub fn resource_content(
        &self,
        revision: koushi_protocol::view::ViewRevision,
        source_ref: &str,
    ) -> Result<
        Option<crate::renderable_thumbnail::RenderableThumbnailContent>,
        crate::view_scope_lifecycle::ScopeError,
    > {
        if *self.close_rx.borrow() {
            return Err(crate::view_scope_lifecycle::ScopeError::Closed);
        }
        self.consumer
            .resource(self.scope, revision, source_ref)
            .map(|lease| lease.map(|lease| lease.content()))
    }
}

async fn wait_for_reader_close(close_rx: &mut watch::Receiver<bool>) {
    if *close_rx.borrow() {
        return;
    }
    while close_rx.changed().await.is_ok() {
        if *close_rx.borrow() {
            return;
        }
    }
}

pub struct CoreConnection {
    view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry,
    connection_id: RuntimeConnectionId,
    command_tx: mpsc::Sender<CoreCommandEnvelope>,
    composer_draft_leases: Arc<ComposerDraftLeaseRegistry>,
    pub(super) native_artifacts: Arc<dyn NativeArtifactPort>,
    pub(super) media_staging: Arc<MediaStagingService>,
    pub(super) event_rx: Option<broadcast::Receiver<CoreEvent>>,
    pub(super) snapshot_rx: watch::Receiver<VersionedAppStateSnapshot>,
    room_event_view_rx: watch::Receiver<Arc<RoomEventViewSnapshot>>,
    /// This runtime's diagnostics lane, so a caller can scope the
    /// process-wide diagnostic ring to the runtime it is talking to.
    sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
    next_sequence: AtomicU64,
    /// #2367: the per-room SDK sender-name hints of the timeline rows this
    /// consumer was shown, so a profile-change patch is projected per room.
    timeline_sender_hints: std::sync::Mutex<crate::event_projection::TimelineSenderHints>,
    /// #2545 stage 4: the account runtime's display demand service.
    display_demand: crate::display_demand_service::DisplayDemandHandle,
}

/// Lightweight command submitter that can be cloned without cloning event or
/// snapshot receivers. Also holds the native-artifact registry this request's
/// artifacts were registered with, so an adapter can ask whether Core handed one
/// back un-consumed (#1879).
#[derive(Clone)]
pub struct CoreCommandHandle {
    connection_id: RuntimeConnectionId,
    command_tx: mpsc::Sender<CoreCommandEnvelope>,
    composer_draft_leases: Arc<ComposerDraftLeaseRegistry>,
    native_artifacts: Arc<dyn NativeArtifactPort>,
}

struct NativeArtifactRegistrationGuard {
    port: Arc<dyn NativeArtifactPort>,
    request_id: RequestId,
    kind: NativeArtifactKind,
    armed: bool,
}

impl NativeArtifactRegistrationGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for NativeArtifactRegistrationGuard {
    fn drop(&mut self) {
        if self.armed {
            self.port.unregister(self.request_id, self.kind);
        }
    }
}

impl CoreRuntime {
    /// Attach a consumer. Returns its connection handle; the handle's
    /// `RuntimeConnectionId` is the only id its commands may carry.
    pub fn attach(&self) -> CoreConnection {
        self.attach_with_event_receiver(Some(self.event_tx.subscribe()))
    }

    /// Attach for commands and watch snapshots only. Never subscribes to the
    /// event broadcast, including when an event receive is attempted. Use
    /// `attach()` before submitting operations that need event-based settlement.
    pub fn attach_without_events(&self) -> CoreConnection {
        self.attach_with_event_receiver(None)
    }

    fn attach_with_event_receiver(
        &self,
        event_rx: Option<broadcast::Receiver<CoreEvent>>,
    ) -> CoreConnection {
        CoreConnection {
            view_scopes: self.view_scopes.clone(),
            connection_id: RuntimeConnectionId(
                NEXT_RUNTIME_CONNECTION_ID.fetch_add(1, Ordering::Relaxed),
            ),
            command_tx: self.command_tx.clone(),
            composer_draft_leases: Arc::clone(&self.composer_draft_leases),
            native_artifacts: Arc::clone(&self.native_artifacts),
            media_staging: Arc::clone(&self.media_staging),
            event_rx,
            snapshot_rx: self.snapshot_rx.clone(),
            room_event_view_rx: self.room_event_view_rx.clone(),
            sliding_sync_diagnostics: self.sliding_sync_diagnostics.clone(),
            next_sequence: AtomicU64::new(1),
            timeline_sender_hints: Default::default(),
            display_demand: self.display_demand.clone(),
        }
    }
}

impl CoreCommandHandle {
    /// Submit a command without a composer lease. Fails locally — before
    /// routing and before any `CoreEvent` is published — if the request id
    /// belongs to another connection or the command carries a composer
    /// revision and therefore requires [`Self::command_with_composer_lease`].
    pub async fn command(&self, command: CoreCommand) -> Result<(), CommandSubmitError> {
        self.validate_request_id(&command)?;
        if command.composer_draft_scope().is_some() {
            return Err(CommandSubmitError::ComposerLeaseRequired);
        }
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command,
                composer_permit: None,
                admission: None,
            })
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    /// Submit a command and wait until AppActor has handled it and published
    /// the synchronous state it owns. This is admission, not terminal outcome.
    pub async fn command_with_admission(
        &self,
        command: CoreCommand,
    ) -> Result<CoreCommandAdmission, CommandSubmitError> {
        self.validate_request_id(&command)?;
        if command.composer_draft_scope().is_some() {
            return Err(CommandSubmitError::ComposerLeaseRequired);
        }
        let (admission_tx, admission_rx) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command,
                composer_permit: None,
                admission: Some(admission_tx),
            })
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)?;
        admission_rx
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    /// Register one native path and transfer its ownership atomically with
    /// command enqueue. Cancellation before enqueue removes the registration;
    /// after enqueue, Core owns consumption or rejection cleanup.
    pub async fn command_with_native_artifact_and_admission(
        &self,
        command: CoreCommand,
        kind: NativeArtifactKind,
        path: std::path::PathBuf,
    ) -> Result<CoreCommandAdmission, CommandSubmitError> {
        self.validate_request_id(&command)?;
        if command.composer_draft_scope().is_some() {
            return Err(CommandSubmitError::ComposerLeaseRequired);
        }
        let request_id = command.request_id();
        if native_artifact_for_command(&command) != Some((request_id, kind)) {
            return Err(CommandSubmitError::NativeArtifact(
                NativeArtifactError::Missing,
            ));
        }
        self.native_artifacts
            .register(request_id, kind, path)
            .map_err(CommandSubmitError::NativeArtifact)?;
        let mut registration = NativeArtifactRegistrationGuard {
            port: Arc::clone(&self.native_artifacts),
            request_id,
            kind,
            armed: true,
        };
        let (admission_tx, admission_rx) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command,
                composer_permit: None,
                admission: Some(admission_tx),
            })
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)?;
        registration.disarm();
        admission_rx
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    /// Whether Core handed this request's native artifact back un-consumed, i.e.
    /// the command was rejected before any handler could take it. An adapter
    /// whose artifact is plaintext it staged itself reports that rejection
    /// instead of an admission (#1879). Taking it clears the record.
    pub fn take_native_artifact_rejection(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
    ) -> bool {
        self.native_artifacts.take_rejection(request_id, kind)
    }

    /// Gives up on this request's native artifact after a submit whose outcome
    /// is unknown (it timed out): releases the registration, deleting a staging
    /// file the adapter wrote itself, and clears any rejection record so a late
    /// rejection by Core leaves nothing behind (#1879).
    pub fn abandon_native_artifact(&self, request_id: RequestId, kind: NativeArtifactKind) {
        self.native_artifacts.abandon(request_id, kind);
    }

    pub fn begin_composer_draft_renderer_generation(
        &self,
    ) -> Result<ComposerRendererGeneration, ComposerDraftLeaseFailure> {
        self.composer_draft_leases.begin_renderer_generation()
    }

    pub fn acquire_composer_draft_lease(
        &self,
        generation: ComposerRendererGeneration,
        scope: ComposerDraftScope,
    ) -> Result<ComposerDraftLeaseId, ComposerDraftLeaseFailure> {
        self.composer_draft_leases.acquire(generation, scope)
    }

    pub fn release_composer_draft_lease(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
    ) -> Result<(), ComposerDraftLeaseFailure> {
        self.composer_draft_leases.release(generation, lease_id)
    }

    pub fn acquire_composer_draft_command_permit(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        scope: &ComposerDraftScope,
    ) -> Result<ComposerDraftCommandPermit, ComposerDraftLeaseFailure> {
        self.composer_draft_leases
            .try_command_permit(generation, lease_id, scope)
    }

    pub async fn command_with_composer_lease(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        command: CoreCommand,
    ) -> Result<(), CommandSubmitError> {
        let envelope = self.admit_composer_command(generation, lease_id, command)?;
        self.command_tx
            .send(envelope)
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    pub async fn command_with_composer_lease_and_admission(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        command: CoreCommand,
    ) -> Result<CoreCommandAdmission, CommandSubmitError> {
        let envelope = self.admit_composer_command(generation, lease_id, command)?;
        let (admission_tx, admission_rx) = oneshot::channel();
        let (command, composer_permit) = match envelope {
            CoreCommandEnvelope::Public {
                command,
                composer_permit,
                admission: _,
            } => (command, composer_permit),
            CoreCommandEnvelope::ReadReceiptWindow { .. }
            | CoreCommandEnvelope::ReaderPrepared(_)
            | CoreCommandEnvelope::DirectSearch { .. }
            | CoreCommandEnvelope::DirectAttachment { .. }
            | CoreCommandEnvelope::DirectRoomMessages { .. }
            | CoreCommandEnvelope::DirectMessageAction { .. }
            | CoreCommandEnvelope::DirectComposerDraft { .. }
            | CoreCommandEnvelope::DirectRecentActivity { .. }
            | CoreCommandEnvelope::DirectSessionAccessToken { .. }
            | CoreCommandEnvelope::ValidateSessionAccessToken { .. } => {
                unreachable!("composer admission creates a public command")
            }
            #[cfg(test)]
            CoreCommandEnvelope::ResolveReceiptWindow { .. } => {
                unreachable!("composer admission creates a public command")
            }
            #[cfg(any(test, feature = "test-hooks"))]
            CoreCommandEnvelope::Qa(_) | CoreCommandEnvelope::FlushActorActionsForTesting(_) => {
                unreachable!("composer admission creates a public command")
            }
            CoreCommandEnvelope::RetentionDiagnostics(_) => {
                unreachable!("composer admission creates a public command")
            }
            CoreCommandEnvelope::TimelineResidencyDiagnostics(_) => {
                unreachable!("composer admission creates a public command")
            }
        };
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command,
                composer_permit,
                admission: Some(admission_tx),
            })
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)?;
        admission_rx
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn command_with_composer_lease_after_admission(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        command: CoreCommand,
        admitted: oneshot::Sender<()>,
        release: oneshot::Receiver<()>,
    ) -> Result<(), CommandSubmitError> {
        let envelope = self.admit_composer_command(generation, lease_id, command)?;
        let _ = admitted.send(());
        let _ = release.await;
        self.command_tx
            .send(envelope)
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    fn validate_request_id(&self, command: &CoreCommand) -> Result<(), CommandSubmitError> {
        if command.request_id().connection_id != self.connection_id {
            return Err(CommandSubmitError::InvalidRequestId);
        }
        Ok(())
    }

    fn admit_composer_command(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        command: CoreCommand,
    ) -> Result<CoreCommandEnvelope, CommandSubmitError> {
        self.validate_request_id(&command)?;
        let scope = command
            .composer_draft_scope()
            .ok_or(CommandSubmitError::ComposerLeaseNotRequired)?;
        let composer_permit = self
            .composer_draft_leases
            .try_command_permit(generation, lease_id, &scope)
            .map_err(CommandSubmitError::ComposerLease)?;
        Ok(CoreCommandEnvelope::Public {
            command,
            composer_permit: Some(composer_permit),
            admission: None,
        })
    }
}

#[cfg(any(test, feature = "test-hooks"))]
#[doc(hidden)]
pub struct CoreConnectionTestControl {
    command_rx: mpsc::Receiver<CoreCommandEnvelope>,
    event_tx: broadcast::Sender<CoreEvent>,
    snapshot_tx: watch::Sender<VersionedAppStateSnapshot>,
}

#[cfg(any(test, feature = "test-hooks"))]
impl CoreConnectionTestControl {
    #[doc(hidden)]
    pub async fn recv_command(&mut self) -> Option<CoreCommand> {
        self.command_rx.recv().await.map(|envelope| match envelope {
            CoreCommandEnvelope::DirectSearch { .. }
            | CoreCommandEnvelope::DirectAttachment { .. }
            | CoreCommandEnvelope::DirectRoomMessages { .. }
            | CoreCommandEnvelope::DirectMessageAction { .. }
            | CoreCommandEnvelope::DirectComposerDraft { .. }
            | CoreCommandEnvelope::DirectRecentActivity { .. }
            | CoreCommandEnvelope::DirectSessionAccessToken { .. }
            | CoreCommandEnvelope::ValidateSessionAccessToken { .. } => {
                unreachable!("direct operations are not public commands")
            }
            CoreCommandEnvelope::Public {
                command, admission, ..
            } => {
                if let Some(admission) = admission {
                    let admitted_generation = self.snapshot_tx.borrow().generation;
                    let _ = admission.send(CoreCommandAdmission {
                        admitted_generation,
                    });
                }
                command
            }
            #[cfg(any(test, feature = "test-hooks"))]
            CoreCommandEnvelope::Qa(_) | CoreCommandEnvelope::FlushActorActionsForTesting(_) => {
                unreachable!("test control received internal test command")
            }
            CoreCommandEnvelope::ReadReceiptWindow { .. }
            | CoreCommandEnvelope::ReaderPrepared(_) => {
                unreachable!("test control expected a public command")
            }
            #[cfg(test)]
            CoreCommandEnvelope::ResolveReceiptWindow { .. } => {
                unreachable!("test control expected a public command")
            }
            CoreCommandEnvelope::RetentionDiagnostics(_) => {
                unreachable!("test control expected a public command")
            }
            CoreCommandEnvelope::TimelineResidencyDiagnostics(_) => {
                unreachable!("test control expected a public command")
            }
        })
    }

    #[doc(hidden)]
    pub fn send_event(&self, event: CoreEvent) {
        let _ = self.event_tx.send(event);
    }

    #[doc(hidden)]
    pub fn send_snapshot(&self, snapshot: VersionedAppStateSnapshot) {
        let _ = self.snapshot_tx.send(snapshot);
    }
}

impl CoreConnection {
    /// The process-unique owner of this runtime's `core.sync` / `core.runtime`
    /// diagnostic records.
    ///
    /// The diagnostic ring is process-wide, so a caller that reports a failure
    /// must name the runtime it was talking to before it can attribute records;
    /// `backend_generation` then separates that runtime's sync runs.
    pub fn sync_diagnostics_owner(&self) -> crate::SyncDiagnosticsOwner {
        self.sliding_sync_diagnostics.owner()
    }

    pub(crate) fn view_consumer(
        &self,
    ) -> Result<crate::view_scope_lifecycle::ViewConsumer, crate::view_scope_lifecycle::ScopeError>
    {
        self.view_scopes.consumer(self.connection_id)
    }

    pub fn subscribe_reader(
        &self,
        source: koushi_protocol::view::ReceiptSourceRef,
        start: u64,
        limit: koushi_protocol::view::ReaderWindowLimit,
    ) -> Result<ReaderSubscription, crate::view_scope_lifecycle::ScopeError> {
        let consumer = self.view_consumer()?;
        let scope = consumer.open_reader(source, start, limit)?;
        let (close_tx, close_rx) = watch::channel(false);
        Ok(ReaderSubscription {
            consumer,
            scope,
            close_tx,
            close_rx,
        })
    }

    /// Return an authorized byte owner; callers copy transport bytes outside registry locks.
    #[cfg(test)]
    pub(crate) fn view_resource(
        &self,
        consumer: &crate::view_scope_lifecycle::ViewConsumer,
        scope: koushi_protocol::view::ViewScopeId,
        revision: koushi_protocol::view::ViewRevision,
        source_ref: &str,
    ) -> Result<
        Option<crate::renderable_thumbnail::RenderableThumbnailLease>,
        crate::view_scope_lifecycle::ScopeError,
    > {
        if !consumer.is_current_for(&self.view_scopes, self.connection_id) {
            return Err(crate::view_scope_lifecycle::ScopeError::NotOwned);
        }
        consumer.resource(scope, revision, source_ref)
    }

    /// Fetch one attachment for an out-of-band caller (#1524).
    ///
    /// Resolves the room and event from the account's session, so neither a
    /// resident timeline nor a cached media source is required. The file lands
    /// in the account's managed media cache and the reply carries only this
    /// caller's result.
    pub async fn fetch_attachment(
        &self,
        room_id: String,
        event_id: String,
        thumbnail: bool,
    ) -> Result<FetchedAttachment, AttachmentFetchFailure> {
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectAttachment {
                room_id,
                event_id,
                thumbnail,
                response,
            })
            .await
            .map_err(|_| AttachmentFetchFailure::AccountInactive)?;
        result
            .await
            .map_err(|_| AttachmentFetchFailure::AccountInactive)?
    }

    /// Explicit private reply; never joins snapshot/event replay.
    pub async fn current_session_access_token(
        &self,
        expected: koushi_state::SessionInfo,
    ) -> Result<
        crate::session_access_token::SessionAccessToken,
        crate::session_access_token::SessionAccessTokenError,
    > {
        use crate::session_access_token::SessionAccessTokenError as Failure;
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectSessionAccessToken {
                expected: expected.clone(),
                response,
            })
            .await
            .map_err(|_| Failure::AccountInactive)?;
        let token = result.await.map_err(|_| Failure::AccountInactive)??;
        self.validate_session_access_token(&token).await?;
        Ok(token)
    }

    /// Recheck immediately before an adapter delivers an already acquired reply.
    pub async fn validate_session_access_token(
        &self,
        token: &crate::session_access_token::SessionAccessToken,
    ) -> Result<(), crate::session_access_token::SessionAccessTokenError> {
        use crate::session_access_token::SessionAccessTokenError as Failure;
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::ValidateSessionAccessToken {
                expected: token.session().clone(),
                revision: token.session_revision(),
                response,
            })
            .await
            .map_err(|_| Failure::AccountInactive)?;
        if !result.await.map_err(|_| Failure::AccountInactive)? {
            return Err(Failure::StaleSession);
        }
        Ok(())
    }

    pub fn begin_navigation_operation_for_request(
        &self,
        cause: koushi_diagnostics::NavigationCause,
        origin: koushi_diagnostics::NavigationOrigin,
        request: RequestId,
    ) -> crate::NavigationOperation {
        crate::navigation_diagnostics::NavigationOperation::new(
            self.snapshot_rx.clone(),
            cause,
            origin,
            request,
        )
    }

    pub fn begin_navigation_operation(
        &self,
        cause: koushi_diagnostics::NavigationCause,
        origin: koushi_diagnostics::NavigationOrigin,
    ) -> crate::NavigationOperation {
        crate::navigation_diagnostics::NavigationOperation::new(
            self.snapshot_rx.clone(),
            cause,
            origin,
            self.next_request_id(),
        )
    }

    pub async fn read_recent_activity(
        &self,
    ) -> Result<
        crate::direct_activity::RecentActivitySnapshot,
        crate::direct_activity::RecentActivityFailure,
    > {
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectRecentActivity { response })
            .await
            .map_err(|_| crate::direct_activity::RecentActivityFailure::AccountInactive)?;
        result
            .await
            .map_err(|_| crate::direct_activity::RecentActivityFailure::AccountInactive)?
    }

    pub fn shares_runtime_with(&self, other: &Self) -> bool {
        self.command_tx.same_channel(&other.command_tx)
    }

    /// Read one page of a room's recent messages for an out-of-band caller
    /// (#1530).
    ///
    /// The page comes from the account's session: no timeline actor is mounted,
    /// no app action is reduced, and no `CoreEvent` is emitted, so the GUI's
    /// selected room, scroll position, and pagination state are unaffected.
    pub async fn read_room_messages(
        &self,
        room_id: String,
        limit: u32,
        from: Option<String>,
    ) -> Result<
        koushi_protocol::event::RoomMessagesPage,
        crate::direct_operations::RoomMessagesFailure,
    > {
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectRoomMessages {
                room_id,
                limit,
                from,
                response,
            })
            .await
            .map_err(|_| crate::direct_operations::RoomMessagesFailure::AccountInactive)?;
        result
            .await
            .map_err(|_| crate::direct_operations::RoomMessagesFailure::AccountInactive)?
    }

    /// Run one direct (display-independent) message read or action (#1628).
    ///
    /// The answer travels only on this caller's reply channel: no app action is
    /// reduced, no `CoreEvent` is emitted, and no timeline actor is mounted, so
    /// the GUI's selected room, scroll position, read markers, and unread counts
    /// are untouched. A thread reply is the one exception (#1853): when its
    /// thread belongs to the room the main pane displays, `AppActor` opens that
    /// thread pane before it answers, and reports it in the outcome instead of
    /// in an event.
    pub async fn direct_message_action(
        &self,
        request: crate::direct_operations::DirectMessageRequest,
    ) -> Result<
        crate::direct_operations::DirectMessageResponse,
        crate::direct_operations::DirectMessageFailure,
    > {
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectMessageAction { request, response })
            .await
            .map_err(|_| crate::direct_operations::DirectMessageFailure::AccountInactive)?;
        result
            .await
            .map_err(|_| crate::direct_operations::DirectMessageFailure::AccountInactive)?
    }

    /// Stage an assistant draft for MCP `draft_message` (#1644).
    ///
    /// The one direct operation that reduces an app action: it writes only the
    /// target composer's draft and its assistant marker, never sends, and never
    /// selects a room, pane, or thread. A non-empty or busy target is refused
    /// with `Conflict` and left untouched.
    pub async fn stage_assistant_draft(
        &self,
        request: crate::direct_operations::AssistantDraftRequest,
    ) -> Result<
        crate::direct_operations::StagedAssistantDraft,
        crate::direct_operations::AssistantDraftFailure,
    > {
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectComposerDraft {
                request_id: self.next_request_id(),
                request,
                response,
            })
            .await
            .map_err(|_| crate::direct_operations::AssistantDraftFailure::AccountInactive)?;
        result
            .await
            .map_err(|_| crate::direct_operations::AssistantDraftFailure::AccountInactive)?
    }

    /// Run one search for an out-of-band caller (#1524).
    ///
    /// The reply carries only this caller's results. No app action is reduced
    /// and no `CoreEvent` is emitted, so GUI search state, its latest-query
    /// lifetime, and any concurrent GUI or MCP search are unaffected.
    pub async fn direct_search(
        &self,
        query: String,
        room_ids: Vec<String>,
    ) -> Result<Vec<koushi_protocol::event::SearchResultItem>, crate::search::DirectSearchFailure>
    {
        let (response, result) = oneshot::channel();
        self.command_tx
            .send(CoreCommandEnvelope::DirectSearch {
                query,
                room_ids,
                response,
            })
            .await
            .map_err(|_| crate::search::DirectSearchFailure::AccountInactive)?;
        result
            .await
            .map_err(|_| crate::search::DirectSearchFailure::AccountInactive)?
    }

    #[cfg(test)]
    pub(crate) async fn read_receipt_window(
        &self,
        consumer: &crate::view_scope_lifecycle::ViewConsumer,
        source: koushi_protocol::view::ReceiptSourceRef,
        start: u64,
        limit: koushi_protocol::view::ReaderWindowLimit,
    ) -> Result<crate::timeline::ResolvedReceiptWindow, crate::view_scope_lifecycle::ScopeError>
    {
        use crate::view_scope_lifecycle::ScopeError;
        let work = async {
            if !consumer.is_current_for(&self.view_scopes, self.connection_id) {
                return Err(ScopeError::NotOwned);
            }
            let (response, result) = oneshot::channel();
            self.command_tx
                .send(CoreCommandEnvelope::ReadReceiptWindow {
                    source: source.clone(),
                    start,
                    limit,
                    response,
                })
                .await
                .map_err(|_| ScopeError::Closed)?;
            let window = result.await.map_err(|_| ScopeError::Closed)??;
            if !consumer.is_current_for(&self.view_scopes, self.connection_id) {
                return Err(ScopeError::Closed);
            }
            let (response, result) = oneshot::channel();
            self.command_tx
                .send(CoreCommandEnvelope::ResolveReceiptWindow {
                    source,
                    window,
                    response,
                })
                .await
                .map_err(|_| ScopeError::Closed)?;
            let window = result.await.map_err(|_| ScopeError::Closed)??;
            let _source = window
                .acquire_source()
                .ok_or(ScopeError::SourceUnavailable)?;
            if !consumer.is_current_for(&self.view_scopes, self.connection_id) {
                return Err(ScopeError::Closed);
            }
            Ok(window)
        };
        tokio::select! {
            _ = consumer.cancelled() => Err(ScopeError::Closed),
            result = work => result,
        }
    }

    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn new_for_testing(event_capacity: usize) -> (Self, CoreConnectionTestControl) {
        let (command_tx, command_rx) = mpsc::channel(1);
        let (event_tx, event_rx) = broadcast::channel(event_capacity);
        let (snapshot_tx, snapshot_rx) = watch::channel(VersionedAppStateSnapshot {
            generation: 0,
            state: koushi_state::AppState::default(),
        });
        let room_event_view_rx = crate::room_event_view::RoomEventViewState::from_rooms(
            &koushi_state::SharedVec::default(),
        )
        .subscribe();
        (
            Self {
                view_scopes: crate::view_scope_lifecycle::ViewScopeRegistry::default(),
                connection_id: RuntimeConnectionId(41),
                command_tx,
                composer_draft_leases: Arc::new(ComposerDraftLeaseRegistry::new()),
                native_artifacts: Arc::new(crate::native_artifact::RejectingNativeArtifactPort),
                media_staging: Arc::new(MediaStagingService::new(Arc::new(
                    crate::media_preparation::MediaPreparationService::default(),
                ))),
                event_rx: Some(event_rx),
                snapshot_rx,
                room_event_view_rx,
                sliding_sync_diagnostics: crate::SlidingSyncDiagnostics::default(),
                next_sequence: AtomicU64::new(1),
                timeline_sender_hints: Default::default(),
                display_demand: crate::display_demand_service::DisplayDemandHandle::detached(),
            },
            CoreConnectionTestControl {
                command_rx,
                event_tx,
                snapshot_tx,
            },
        )
    }

    pub fn connection_id(&self) -> RuntimeConnectionId {
        self.connection_id
    }

    pub fn register_native_artifact(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
        path: std::path::PathBuf,
    ) -> Result<(), NativeArtifactError> {
        self.native_artifacts.register(request_id, kind, path)
    }

    pub fn unregister_native_artifact(&self, request_id: RequestId, kind: NativeArtifactKind) {
        self.native_artifacts.unregister(request_id, kind);
    }

    /// Whether Core handed this request's native artifact back un-consumed, i.e.
    /// the command was rejected before any handler could take it. Adapters that
    /// staged plaintext themselves must report that rejection rather than an
    /// admission (#1879). Taking it clears the record.
    pub fn take_native_artifact_rejection(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
    ) -> bool {
        self.native_artifacts.take_rejection(request_id, kind)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn qa_set_local_device_blacklisted(
        &self,
        target: koushi_state::VerificationTarget,
        room_id: String,
    ) -> Result<(), ()> {
        let request_id = self.next_request_id();
        let (acknowledged, result) = oneshot::channel();
        self.command_tx
            .send(super::CoreCommandEnvelope::Qa(
                super::CoreQaCommand::SetLocalDeviceBlacklisted {
                    request_id,
                    target,
                    room_id,
                    acknowledged,
                },
            ))
            .await
            .map_err(|_| ())?;
        result.await.map_err(|_| ())?
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn qa_refresh_device_keys_and_assert_known(
        &self,
        target: koushi_state::VerificationTarget,
    ) -> Result<(), ()> {
        let request_id = self.next_request_id();
        let (acknowledged, result) = oneshot::channel();
        self.command_tx
            .send(super::CoreCommandEnvelope::Qa(
                super::CoreQaCommand::RefreshDeviceKeysAndAssertKnown {
                    request_id,
                    target,
                    acknowledged,
                },
            ))
            .await
            .map_err(|_| ())?;
        result.await.map_err(|_| ())?
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn qa_assert_inbound_sessions_start_at_zero(
        &self,
        room_id: String,
    ) -> Result<usize, ()> {
        let request_id = self.next_request_id();
        let (acknowledged, result) = oneshot::channel();
        self.command_tx
            .send(super::CoreCommandEnvelope::Qa(
                super::CoreQaCommand::AssertInboundSessionsStartAtZero {
                    request_id,
                    room_id,
                    acknowledged,
                },
            ))
            .await
            .map_err(|_| ())?;
        result.await.map_err(|_| ())?
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn sync_once_for_qa(&self) -> Result<(), CommandSubmitError> {
        let request_id = self.next_request_id();
        self.command_tx
            .send(super::CoreCommandEnvelope::Qa(
                super::CoreQaCommand::SyncOnce { request_id },
            ))
            .await
            .map_err(|_| CommandSubmitError::RuntimeClosed)
    }

    /// Clone a lightweight command submitter for callers that must not hold
    /// the full connection guard while awaiting bounded channel capacity.
    pub fn command_handle(&self) -> CoreCommandHandle {
        CoreCommandHandle {
            connection_id: self.connection_id,
            command_tx: self.command_tx.clone(),
            composer_draft_leases: Arc::clone(&self.composer_draft_leases),
            native_artifacts: Arc::clone(&self.native_artifacts),
        }
    }

    /// Allocate the next request id for this connection. Request ids are
    /// allocated here, never hand-built by callers.
    pub fn next_request_id(&self) -> RequestId {
        RequestId {
            connection_id: self.connection_id,
            sequence: self.next_sequence.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Stage bytes through the Core-owned media preparation service.
    /// Return the published generation after this operation settles.
    pub async fn stage_upload_bytes(
        &mut self,
        target: koushi_state::ComposerTarget,
        items: Vec<crate::media_preparation::StageUploadBytesInput>,
        composer_document: Option<koushi_state::ComposerDocument>,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        Box::pin(service.stage_upload_bytes_with_composer_document(
            self,
            target,
            items,
            composer_document,
        ))
        .await
    }

    /// Return the published generation after this operation settles.
    pub async fn select_staged_upload_output(
        &mut self,
        target: koushi_state::ComposerTarget,
        staged_id: String,
        selection: koushi_state::StagedUploadOutputSelection,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        Box::pin(service.select_staged_upload_output(self, target, staged_id, selection)).await
    }

    /// Return the published generation after this operation settles.
    pub async fn retry_staged_upload_preparation(
        &mut self,
        target: koushi_state::ComposerTarget,
        staged_id: String,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        Box::pin(service.retry_staged_upload_preparation(self, target, staged_id)).await
    }

    /// Return the published generation after this operation settles.
    pub async fn update_staged_upload_caption(
        &mut self,
        target: koushi_state::ComposerTarget,
        staged_id: String,
        caption: Option<koushi_state::ComposerDocument>,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        service
            .update_caption(self, target, staged_id, caption)
            .await
    }

    /// Return the published generation after this operation settles.
    pub async fn update_staged_upload_compression(
        &mut self,
        target: koushi_state::ComposerTarget,
        staged_id: String,
        compression_choice: koushi_state::StagedUploadCompressionChoice,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        service
            .update_compression(self, target, staged_id, compression_choice)
            .await
    }

    /// Return the published generation after this operation settles.
    pub async fn use_original_staged_upload(
        &mut self,
        target: koushi_state::ComposerTarget,
        staged_id: String,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        Box::pin(service.use_original(self, target, staged_id)).await
    }

    /// Return the published generation after this operation settles.
    pub async fn clear_upload_staging(
        &mut self,
        target: koushi_state::ComposerTarget,
    ) -> Result<u64, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        Box::pin(service.clear(self, target)).await
    }

    pub async fn prepared_upload_preview(
        &mut self,
        target: koushi_state::ComposerTarget,
        staged_id: String,
        variant_id: String,
    ) -> Result<Vec<u8>, crate::media_staging::MediaStagingError> {
        let service = Arc::clone(&self.media_staging);
        service
            .prepared_upload_preview(self, target, staged_id, variant_id)
            .await
    }

    pub async fn send_prepared_uploads(
        &mut self,
        expected_account: koushi_protocol::SessionKeyId,
        generation: crate::composer_draft_lifecycle::ComposerRendererGeneration,
        lease: crate::composer_draft_lifecycle::ComposerDraftLeaseId,
        target: koushi_state::ComposerTarget,
        draft_revision: koushi_state::ComposerDraftRevision,
        draft_document: Option<koushi_state::ComposerDocument>,
    ) -> Result<
        crate::media_staging::PreparedUploadSendResult,
        crate::media_staging::PreparedUploadSendError,
    > {
        let service = Arc::clone(&self.media_staging);
        Box::pin(service.send_prepared_uploads(
            self,
            expected_account,
            generation,
            lease,
            target,
            draft_revision,
            draft_document,
        ))
        .await
    }

    /// Submit a command without a composer lease. Revision-bearing composer
    /// commands fail closed and must use [`Self::command_with_composer_lease`].
    pub async fn command(&self, command: CoreCommand) -> Result<(), CommandSubmitError> {
        self.command_handle().command(command).await
    }

    /// #2545 stage 4: the typed display demand operations of this account.
    pub fn display_demand(&self) -> &crate::display_demand_service::DisplayDemandHandle {
        &self.display_demand
    }

    pub fn begin_composer_draft_renderer_generation(
        &self,
    ) -> Result<ComposerRendererGeneration, ComposerDraftLeaseFailure> {
        self.command_handle()
            .begin_composer_draft_renderer_generation()
    }

    pub fn acquire_composer_draft_lease(
        &self,
        generation: ComposerRendererGeneration,
        scope: ComposerDraftScope,
    ) -> Result<ComposerDraftLeaseId, ComposerDraftLeaseFailure> {
        self.command_handle()
            .acquire_composer_draft_lease(generation, scope)
    }

    pub fn acquire_composer_draft_lease_for_active_target(
        &self,
        expected_account: koushi_protocol::SessionKeyId,
        generation: ComposerRendererGeneration,
        target: koushi_state::ComposerTarget,
    ) -> Result<ComposerDraftLeaseAdmission, ComposerDraftLeaseAdmissionFailure> {
        let snapshot = self.snapshot();
        validate_active_composer_scope(&snapshot, &expected_account, &target)?;
        let lease_id = self
            .composer_draft_leases
            .acquire(
                generation,
                ComposerDraftScope {
                    account: expected_account,
                    target: target.clone(),
                },
            )
            .map_err(ComposerDraftLeaseAdmissionFailure::Registry)?;
        Ok(ComposerDraftLeaseAdmission {
            lease_id,
            revision: composer_draft_revision(&snapshot, &target),
            last_accepted_clear_revision: composer_draft_last_accepted_clear_revision(
                &snapshot, &target,
            ),
            has_authoritative_content: composer_draft_has_content(&snapshot, &target),
        })
    }

    pub fn acquire_composer_draft_command_permit_for_active_target(
        &self,
        expected_account: koushi_protocol::SessionKeyId,
        target: koushi_state::ComposerTarget,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
    ) -> Result<ComposerDraftCommandPermit, ComposerDraftLeaseAdmissionFailure> {
        let snapshot = self.snapshot();
        validate_active_composer_scope(&snapshot, &expected_account, &target)?;
        self.composer_draft_leases
            .try_command_permit(
                generation,
                lease_id,
                &ComposerDraftScope {
                    account: expected_account,
                    target,
                },
            )
            .map_err(ComposerDraftLeaseAdmissionFailure::Registry)
    }

    pub fn release_composer_draft_lease(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
    ) -> Result<(), ComposerDraftLeaseFailure> {
        self.command_handle()
            .release_composer_draft_lease(generation, lease_id)
    }

    pub fn acquire_composer_draft_command_permit(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        scope: &ComposerDraftScope,
    ) -> Result<ComposerDraftCommandPermit, ComposerDraftLeaseFailure> {
        self.command_handle()
            .acquire_composer_draft_command_permit(generation, lease_id, scope)
    }

    pub async fn command_with_admission(
        &self,
        command: CoreCommand,
    ) -> Result<CoreCommandAdmission, CommandSubmitError> {
        self.command_handle().command_with_admission(command).await
    }

    pub async fn command_with_composer_lease(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        command: CoreCommand,
    ) -> Result<(), CommandSubmitError> {
        self.command_handle()
            .command_with_composer_lease(generation, lease_id, command)
            .await
    }

    pub async fn command_with_composer_lease_and_admission(
        &self,
        generation: ComposerRendererGeneration,
        lease_id: ComposerDraftLeaseId,
        command: CoreCommand,
    ) -> Result<CoreCommandAdmission, CommandSubmitError> {
        self.command_handle()
            .command_with_composer_lease_and_admission(generation, lease_id, command)
            .await
    }

    /// Receive the next event. On lag, intermediate events were dropped for
    /// this consumer; resync from [`Self::snapshot`].
    pub async fn recv_event(&mut self) -> Result<CoreEvent, EventStreamLag> {
        match Self::recv_raw_event(&mut self.event_rx).await {
            Ok(event) => Ok(self.project_event_for_consumer(event)),
            Err(broadcast::error::RecvError::Lagged(skipped)) => Err(EventStreamLag { skipped }),
            Err(broadcast::error::RecvError::Closed) => {
                // No event subscription or runtime shut down; preserve the
                // closed-stream surface so callers can observe the snapshot.
                Err(EventStreamLag { skipped: 0 })
            }
        }
    }

    pub(super) async fn recv_raw_event(
        receiver: &mut Option<broadcast::Receiver<CoreEvent>>,
    ) -> Result<CoreEvent, broadcast::error::RecvError> {
        match receiver {
            Some(receiver) => receiver.recv().await,
            None => Err(broadcast::error::RecvError::Closed),
        }
    }

    pub(super) fn project_event_for_consumer(&self, mut event: CoreEvent) -> CoreEvent {
        match &mut event {
            CoreEvent::Timeline(timeline_event) => {
                let snapshot = self.snapshot_rx.borrow().state.clone();
                // #2367: record the raw SDK hints before projection replaces
                // them, and project profile patches per room from that record.
                let mut hints = self
                    .timeline_sender_hints
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                hints.observe(timeline_event);
                if let koushi_protocol::event::TimelineEvent::DisplayLabelsUpdated { labels } =
                    timeline_event
                {
                    hints.project_label_updates(labels, &snapshot);
                }
                drop(hints);
                project_timeline_event_display_labels(timeline_event, &snapshot);
            }
            CoreEvent::Room(room_event) => {
                let snapshot = self.snapshot_rx.borrow().state.clone();
                project_room_event_display_labels(room_event, &snapshot);
            }
            CoreEvent::StateDelta(_)
            | CoreEvent::Account(_)
            | CoreEvent::Sync(_)
            | CoreEvent::LiveSignals(_)
            | CoreEvent::Search(_)
            | CoreEvent::E2eeTrust(_)
            | CoreEvent::Activity(_)
            | CoreEvent::LocalEncryption(_)
            | CoreEvent::NativeAttention(_)
            | CoreEvent::CjkTextPolicy(_)
            | CoreEvent::ThreadsList(_)
            | CoreEvent::OperationFailed { .. }
            | CoreEvent::IntentLifecycle { .. } => {}
        }
        event
    }

    /// Preview an unsent room address against the current Ready Matrix account.
    /// This borrows only the session; it neither clones AppState nor probes availability.
    /// An unedited address (`alias_localpart == None`) is the create session's
    /// random default (#1416): the attachment Space's Matrix name, never a
    /// local presentation name or the room name, plus the session's suffix. A
    /// session without a draft has no default and previews as empty.
    pub fn preview_room_address(
        &self,
        alias_localpart: Option<&str>,
        create_session_id: u64,
    ) -> koushi_state::RoomAddressPreview {
        let snapshot = self.snapshot_rx.borrow();
        let state = &snapshot.state;
        let user_id = match &state.session {
            koushi_state::SessionState::Ready(session) => Some(session.user_id.as_str()),
            _ => None,
        };
        let localpart = match alias_localpart {
            Some(localpart) => localpart.to_owned(),
            None => state
                .room_management
                .draft
                .as_ref()
                .filter(|draft| {
                    draft.scope
                        == koushi_state::RoomAccessDraftScope::Create {
                            session_id: create_session_id,
                        }
                })
                .and_then(|draft| {
                    let suffix = draft.create_address_suffix.as_deref()?;
                    let space_name = draft.create_parent_space_id.as_deref().and_then(|id| {
                        state
                            .spaces
                            .iter()
                            .find(|space| space.space_id == id)
                            .and_then(|space| space.raw_name.as_deref())
                    });
                    Some(koushi_state::default_room_alias_localpart(
                        space_name, suffix,
                    ))
                })
                .unwrap_or_default(),
        };
        koushi_sdk::preview_room_address(&localpart, user_id)
    }

    /// A stateless preview of one Room Info access/history panel (#1177).
    ///
    /// It borrows the current published snapshot, applies the Rust-owned draft
    /// only when its scope matches, and never supplies a trusted verified-Space
    /// or confirmed-publication assertion. The returned identity lets the
    /// caller fence an older result.
    pub fn preview_room_access(
        &self,
        scope: &koushi_state::RoomAccessDraftScope,
        context: koushi_state::RoomAccessPreviewContext,
    ) -> koushi_state::RoomAccessPreview {
        let snapshot = self.snapshot_rx.borrow();
        koushi_state::preview_room_access_draft(&snapshot.state, scope, context)
    }

    /// A stateless preview of the create dialog's effective proposed access
    /// tuple (#1177), normalized with the same rules Create applies.
    pub fn preview_create_room_access(
        &self,
        scope: &koushi_state::RoomAccessDraftScope,
        input: koushi_state::CreateRoomAccessPreviewInput,
    ) -> koushi_state::CreateRoomAccessPreview {
        let snapshot = self.snapshot_rx.borrow();
        koushi_state::preview_create_room_access(&snapshot.state, scope, input)
    }

    /// Cheap immutable view of joined-room latest-event facts.
    ///
    /// The watch borrow ends before the returned snapshot is read, so a
    /// sampled feed never holds a watch borrow across its scan or an await.
    pub fn room_event_view(&self) -> Arc<RoomEventViewSnapshot> {
        self.room_event_view_rx.borrow().clone()
    }

    /// Latest state snapshot (latest-wins watch semantics).
    pub fn snapshot(&self) -> AppStateSnapshot {
        #[cfg(any(test, feature = "test-hooks"))]
        crate::room_event_view::counters::record_whole_state_snapshot_clone();
        self.snapshot_rx.borrow().state.clone()
    }

    /// Read the current published state without cloning the whole account
    /// snapshot. Used by the account strip to derive small per-account
    /// projections under the watch borrow.
    pub fn with_state_snapshot<R>(&self, read: impl FnOnce(&koushi_state::AppState) -> R) -> R {
        let snapshot = self.snapshot_rx.borrow();
        read(&snapshot.state)
    }

    /// Current published state generation, without cloning account state.
    ///
    /// ```
    /// # fn observe(connection: &koushi_core::CoreConnection) {
    /// let generation: u64 = connection.state_generation();
    /// # }
    /// ```
    pub fn state_generation(&self) -> u64 {
        self.snapshot_rx.borrow().generation
    }

    /// Latest state snapshot with the generation used by `StateDelta`.
    pub fn versioned_snapshot(&self) -> VersionedAppStateSnapshot {
        #[cfg(any(test, feature = "test-hooks"))]
        crate::room_event_view::counters::record_whole_state_snapshot_clone();
        self.snapshot_rx.borrow().clone()
    }

    /// Wait for the next latest-wins snapshot publication.
    ///
    /// The returned generation may equal the current generation when Core-only
    /// state outside the desktop `StateDelta` contract changes.
    pub async fn next_versioned_snapshot(&mut self) -> Option<VersionedAppStateSnapshot> {
        self.snapshot_rx.changed().await.ok()?;
        Some(self.snapshot_rx.borrow_and_update().clone())
    }

    /// Select `room_id` and wait until the latest versioned watch snapshot names
    /// it as the active room. The typed outcome service owns the event/snapshot
    /// settlement; this method preserves the historical error surface.
    pub async fn navigate_to_event_and_wait(
        &mut self,
        room_id: String,
        event_id: String,
        source: EventNavigationSource,
        missing_target_policy: EventNavigationMissingTargetPolicy,
        timeout: Duration,
    ) -> Result<VersionedAppStateSnapshot, EventNavigationError> {
        let deadline = crate::executor::Instant::now() + timeout;
        let baseline = self.snapshot().navigation.event_navigation.generation();
        let generation = baseline
            .checked_add(1)
            .ok_or(EventNavigationError::Rejected)?;
        let request_id = self.next_request_id();
        let (target_room_id, target_event_id) = (room_id.clone(), event_id.clone());
        crate::executor::timeout_at(
            deadline,
            self.command(CoreCommand::App(AppCommand::NavigateToEvent {
                request_id,
                room_id,
                event_id,
                source,
                missing_target_policy,
            })),
        )
        .await
        .map_err(|_| EventNavigationError::Timeout)?
        .map_err(EventNavigationError::CommandSubmit)?;

        let terminal = |snapshot: &VersionedAppStateSnapshot| {
            if snapshot.state.navigation.event_navigation.generation() > generation {
                return Some(Ok(snapshot.clone()));
            }
            match snapshot.state.navigation.event_navigation {
                EventNavigationState::Anchored {
                    generation: current,
                    ..
                }
                | EventNavigationState::LiveFallback {
                    generation: current,
                    ..
                }
                | EventNavigationState::InPlace {
                    generation: current,
                    ..
                } if current == generation => Some(Ok(snapshot.clone())),
                EventNavigationState::Failed {
                    generation: current,
                    failure_kind,
                    ..
                } if current == generation => Some(Err(EventNavigationError::Failed(failure_kind))),
                _ => None,
            }
            .or_else(|| thread_navigation_terminal(snapshot, &target_room_id, &target_event_id))
        };

        let mut event_stream_open = true;
        let mut snapshot_stream_open = true;
        loop {
            if let Some(result) = terminal(&self.versioned_snapshot()) {
                return result;
            }
            if !event_stream_open && !snapshot_stream_open {
                return Err(EventNavigationError::EventStreamClosed);
            }

            tokio::select! {
                event = Self::recv_raw_event(&mut self.event_rx), if event_stream_open => match event {
                    Ok(CoreEvent::OperationFailed {
                        request_id: failed_request_id,
                        ..
                    }) if failed_request_id == request_id => {
                        return Err(EventNavigationError::Rejected);
                    }
                    Ok(CoreEvent::IntentLifecycle {
                        request_id: lifecycle_request_id,
                        outcome: IntentOutcome::BenignNoOp(IntentNoOpReason::Superseded),
                        ..
                    }) if lifecycle_request_id == request_id => {
                        return Ok(self.versioned_snapshot());
                    }
                    // #1854: a target that is a reply inside a thread is
                    // carried by the thread pane, so the navigation commits
                    // without ever reaching `Anchored` or `LiveFallback`.
                    Ok(CoreEvent::IntentLifecycle {
                        request_id: lifecycle_request_id,
                        outcome: IntentOutcome::Committed,
                        ..
                    }) if lifecycle_request_id == request_id => {
                        return Ok(self.versioned_snapshot());
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        event_stream_open = false;
                    }
                },
                changed = self.snapshot_rx.changed(), if snapshot_stream_open => match changed {
                    Ok(()) => {
                        let _ = self.snapshot_rx.borrow_and_update();
                    }
                    Err(_) => {
                        snapshot_stream_open = false;
                    }
                },
                _ = crate::executor::sleep_until(deadline) => {
                    return terminal(&self.versioned_snapshot())
                        .unwrap_or(Err(EventNavigationError::Timeout));
                }
            }
        }
    }

    /// Select a room and return its settled published generation.
    /// Read current state separately when inspection is required.
    ///
    /// ```
    /// # async fn select(connection: &mut koushi_core::CoreConnection, room_id: String) {
    /// let generation: u64 = connection
    ///     .select_room_and_wait(room_id, std::time::Duration::from_secs(1))
    ///     .await.expect("room selection settled");
    /// # }
    /// ```
    pub async fn select_room_and_wait(
        &mut self,
        room_id: String,
        timeout: Duration,
    ) -> Result<u64, SelectRoomError> {
        self.select_room_and_wait_with_origin(
            room_id,
            timeout,
            koushi_diagnostics::NavigationOrigin::Unknown,
        )
        .await
    }

    pub async fn select_room_and_wait_with_origin(
        &mut self,
        room_id: String,
        timeout: Duration,
        origin: koushi_diagnostics::NavigationOrigin,
    ) -> Result<u64, SelectRoomError> {
        let deadline = crate::executor::Instant::now() + timeout;
        let baseline_generation = self.state_generation();
        let request_id = self.next_request_id();
        let operation = crate::navigation_diagnostics::NavigationOperation::room_selection(
            self.snapshot_rx.clone(),
            origin,
            request_id,
            room_id.clone(),
        );
        let result = async {
            crate::executor::timeout_at(
                deadline,
                self.command(CoreCommand::Room(RoomCommand::SelectRoom {
                    request_id,
                    room_id: room_id.clone(),
                })),
            )
            .await
            .map_err(|_| SelectRoomError::Timeout)?
            .map_err(SelectRoomError::CommandSubmit)?;

            match self
                .wait_for_request_outcome(
                    super::request_outcome::OutcomeCorrelation::Request(request_id),
                    super::request_outcome::RequestOutcomeExpectation::RoomSelected {
                        request_id,
                        room_id,
                        account_key: None,
                        allow_initial: true,
                    },
                    baseline_generation,
                    deadline,
                )
                .await
            {
                Ok(super::request_outcome::RequestOutcome::RoomSelected { generation }) => {
                    Ok(generation)
                }
                Ok(_) => Err(SelectRoomError::Timeout),
                Err(super::request_outcome::RequestOutcomeError::OperationFailed { failure }) => {
                    Err(SelectRoomError::OperationFailed(failure))
                }
                Err(super::request_outcome::RequestOutcomeError::FailedNoOp { reason }) => {
                    Err(match reason {
                        IntentNoOpReason::SessionNotReady => SelectRoomError::SessionNotReady,
                        IntentNoOpReason::RoomNotInState => SelectRoomError::RoomNotInState,
                        reason => SelectRoomError::FailedNoOp(reason),
                    })
                }
                Err(super::request_outcome::RequestOutcomeError::Disconnected) => {
                    Err(SelectRoomError::EventStreamClosed)
                }
                Err(super::request_outcome::RequestOutcomeError::TimedOut)
                | Err(super::request_outcome::RequestOutcomeError::Lagged)
                | Err(super::request_outcome::RequestOutcomeError::InvalidOutcome) => {
                    Err(SelectRoomError::Timeout)
                }
            }
        }
        .await;
        operation.finish(result.is_ok());
        result
    }
}

/// #1854: a navigation whose target is a reply inside a thread is delivered by
/// the thread pane, and that route settles the event navigation as `Idle`
/// instead of publishing `Anchored`/`LiveFallback`. The pane is therefore the
/// only snapshot fact that carries the outcome, so a waiter that missed the
/// correlated `Committed` broadcast still settles on it instead of timing out.
/// `Failed` is a failure: the pane is visible, but the target was not delivered.
fn thread_navigation_terminal(
    snapshot: &VersionedAppStateSnapshot,
    room_id: &str,
    event_id: &str,
) -> Option<Result<VersionedAppStateSnapshot, EventNavigationError>> {
    use koushi_state::{ThreadOpenIntent, ThreadPaneState};

    let (pane_room_id, intent, failed) = match &snapshot.state.thread {
        ThreadPaneState::Opening {
            room_id, intent, ..
        }
        | ThreadPaneState::Open {
            room_id, intent, ..
        } => (room_id, intent, false),
        ThreadPaneState::Failed {
            room_id, intent, ..
        } => (room_id, intent, true),
        ThreadPaneState::Closed => return None,
    };
    let ThreadOpenIntent::PinnedReply { event_id: pinned } = intent else {
        return None;
    };
    if pane_room_id != room_id || pinned != event_id {
        return None;
    }
    Some(if failed {
        Err(EventNavigationError::Failed(
            koushi_state::EventNavigationFailureKind::Timeline,
        ))
    } else {
        Ok(snapshot.clone())
    })
}

fn validate_active_composer_scope(
    snapshot: &AppStateSnapshot,
    expected_account: &koushi_protocol::SessionKeyId,
    target: &koushi_state::ComposerTarget,
) -> Result<(), ComposerDraftLeaseAdmissionFailure> {
    let koushi_state::SessionState::Ready(info) = &snapshot.session else {
        return Err(ComposerDraftLeaseAdmissionFailure::SessionNotReady);
    };
    if &crate::store::session_key_id_from_info(info) != expected_account {
        return Err(ComposerDraftLeaseAdmissionFailure::AccountMismatch);
    }
    let active = match target {
        koushi_state::ComposerTarget::Main { room_id } => {
            snapshot.timeline.room_id.as_deref() == Some(room_id)
        }
        koushi_state::ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => matches!(
            &snapshot.thread,
            koushi_state::ThreadPaneState::Open {
                room_id: active_room_id,
                root_event_id: active_root_event_id,
                ..
            } if active_room_id == room_id && active_root_event_id == root_event_id
        ),
    };
    active
        .then_some(())
        .ok_or(ComposerDraftLeaseAdmissionFailure::TargetInactive)
}

fn composer_draft_revision(
    state: &AppStateSnapshot,
    target: &koushi_state::ComposerTarget,
) -> ComposerDraftRevision {
    match target {
        koushi_state::ComposerTarget::Main { room_id } => {
            state.composer_drafts.room_revision(room_id)
        }
        koushi_state::ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => state
            .composer_drafts
            .thread_revision(room_id, root_event_id),
    }
}

fn composer_draft_last_accepted_clear_revision(
    state: &AppStateSnapshot,
    target: &koushi_state::ComposerTarget,
) -> ComposerDraftRevision {
    match target {
        koushi_state::ComposerTarget::Main { room_id } => state
            .composer_drafts
            .room_last_accepted_clear_revisions
            .get(room_id)
            .copied()
            .unwrap_or_default(),
        koushi_state::ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => state
            .composer_drafts
            .thread_last_accepted_clear_revisions
            .get(room_id)
            .and_then(|threads| threads.get(root_event_id))
            .copied()
            .unwrap_or_default(),
    }
}

fn composer_draft_has_content(
    state: &AppStateSnapshot,
    target: &koushi_state::ComposerTarget,
) -> bool {
    match target {
        koushi_state::ComposerTarget::Main { room_id } => state
            .composer_drafts
            .rooms
            .get(room_id)
            .is_some_and(|draft| !draft.is_empty()),
        koushi_state::ComposerTarget::Thread {
            room_id,
            root_event_id,
        } => state
            .composer_drafts
            .threads
            .get(room_id)
            .and_then(|threads| threads.get(root_event_id))
            .is_some_and(|draft| !draft.is_empty()),
    }
}

#[cfg(test)]
mod direct_message_tests;
#[cfg(test)]
mod event_navigation_tests;
#[cfg(test)]
mod tests;
