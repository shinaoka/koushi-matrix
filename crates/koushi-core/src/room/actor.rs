use super::list_observer::{
    RoomListObservation, RoomListObservationCommand, room_stop_matches_generation,
};
use super::mentions::MentionDemand;
use super::navigation_enrichment::{
    NavigationEnrichmentApplied, NavigationEnrichmentDemand, NavigationEnrichmentIngress,
    receive_navigation_enrichment,
};
use super::operations::SpaceChildLinkKey;
#[cfg(any(test, feature = "test-hooks"))]
use super::operations::{RoomOperationTestControl, RoomOperationTestControlSlot};
use super::space_members::{SpaceMemberDemand, SpaceMemberRefreshFence};
use crate::account_work::AccountWorkScheduler;
use crate::executor;
use crate::timeline::TimelineSubscriptionResidencyHandle;
#[cfg(any(test, feature = "test-hooks"))]
use crate::timeline::{RoomMembershipTransition, VisibleRoomObservation};
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_protocol::command::RoomCommand;
use koushi_protocol::event::CoreEvent;
use koushi_protocol::failure::{CoreFailure, RoomFailureKind};
use koushi_protocol::ids::RequestId;
#[cfg(test)]
use koushi_protocol::ids::RuntimeConnectionId;
use koushi_sdk::{
    MatrixActiveMemberSnapshot, MatrixClientSession, MatrixRoomOperationError,
    MatrixSpaceMembersProjection,
};
use koushi_state::{AppAction, MentionSurface, PinnedEvent, RoomListFailureKind, RoomListSource};
#[cfg(any(test, feature = "test-hooks"))]
use std::sync::{Mutex, atomic::AtomicUsize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, RwLock},
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

const ROOM_ACTOR_SHUTDOWN_SEND_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) const ROOM_ACTOR_SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) const ROOM_OBSERVATION_SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingSpaceChildLink {
    pub(super) space_id: String,
    pub(super) child_room_id: String,
}

/// Messages sent to the RoomActor from AccountActor / SyncActor.
pub(crate) enum RoomMessage {
    #[cfg(any(test, feature = "test-hooks"))]
    PauseHistoryKeyImport {
        disclosure: bool,
        reached: oneshot::Sender<()>,
        resume: oneshot::Receiver<()>,
        installed: oneshot::Sender<bool>,
    },
    #[cfg(any(test, feature = "test-hooks"))]
    HistoryRecoveryBarrier {
        room_id: Option<String>,
        completed: oneshot::Sender<super::HistoryKeyRecoveryDiagnostics>,
    },
    HistoryUndecryptableObserved {
        room_id: String,
        unresolved: bool,
    },
    /// Route a `RoomCommand` to the actor.
    Command(RoomCommand),
    /// Write AppActor's planned `m.space_order` orders as room account data.
    WriteSpaceOrders {
        request_id: RequestId,
        writes: Vec<koushi_state::SpaceOrderWrite>,
    },
    #[cfg(any(test, feature = "test-hooks"))]
    TestCommand {
        command: RoomCommand,
        processed: oneshot::Sender<()>,
    },
    /// A store-backed session was established (login/restore/switch).
    /// Enables room operations; does NOT start the room-list observation —
    /// that starts on `SyncStarted` when its live `RoomListService` is known.
    SessionEstablished {
        account_epoch: u64,
        session: Arc<MatrixClientSession>,
    },
    /// Sync started. Sent by `SyncActor` after the backend is launched.
    /// `room_list_service` is the ONE live service owned by the running
    /// `SyncService`. Ad-hoc `RoomListService` instances are prohibited.
    SyncStarted {
        session: Arc<MatrixClientSession>,
        room_list_service: Arc<matrix_sdk_ui::room_list_service::RoomListService>,
        source: RoomListSource,
        backend_generation: u64,
    },
    /// A committed response must not become connected until the matching
    /// response has been projected reliably. Empty accounts may omit the SDK
    /// room count, so that response is treated as a complete empty projection.
    ReconcileCommittedRange {
        source: RoomListSource,
        backend_generation: u64,
        response_sequence: u64,
        ack: oneshot::Sender<RoomListReconcileAck>,
    },
    /// Re-project the current entries after a committed Sliding Sync response.
    /// The source remains the single live `RoomListService`; this wake only
    /// closes the response/store publication window for membership changes.
    RefreshCommittedProjection {
        source: RoomListSource,
        backend_generation: u64,
    },
    /// Re-project after the base client reports an invite/leave membership
    /// update. The dynamic room-list stream can observe that update before
    /// the client room store publishes the corresponding room, so the actor
    /// performs the same bounded live-service refresh used by local room
    /// mutations.
    RefreshMembershipProjection {
        source: RoomListSource,
        room_generation: u64,
    },
    /// Authoritative room-list removal invalidated in-flight room operations.
    /// Stop only the observation owned by this runtime generation and
    /// acknowledge after its task has joined.
    StopSyncObservation {
        backend_generation: u64,
        ack: oneshot::Sender<()>,
    },
    /// A backend task ended. The source/generation fence prevents a delayed
    /// stop from failing a replacement backend that already started.
    BackendSyncStopped {
        source: RoomListSource,
        backend_generation: u64,
    },
    /// The active account is logging out/switching/resetting while the
    /// RoomActor stays alive for future sessions. The oneshot acknowledges
    /// that the actor completed the encryption-debug cancel/join/settle
    /// sequence before clearing the session (issue #538).
    SessionCleared {
        ack: oneshot::Sender<()>,
    },
    /// Observer relay: parent-only space links discovered in a room-list
    /// snapshot. RoomActor owns dedupe, server writes, and retry policy.
    MissingSpaceChildLinks {
        links: Vec<MissingSpaceChildLink>,
    },
    /// Account-data aliases are identity presentation inputs, never mention
    /// eligibility inputs. Reproject only already-demanded joined members.
    LocalUserAliasesUpdated {
        aliases: BTreeMap<String, String>,
    },
    MentionMembersRefreshed {
        room_id: String,
        session_generation: u64,
        refresh_generation: u64,
        result: Result<MatrixActiveMemberSnapshot, MatrixRoomOperationError>,
    },
    /// Base-client room updates can include membership state changes. Only
    /// demanded rooms are recomputed; `None` means the broadcast lagged and
    /// every demanded room must be self-healed.
    MentionMembershipChanged {
        room_ids: Option<BTreeSet<String>>,
    },
    /// Completion of a local-only sync-driven Space-member projection.
    SpaceMembersProjectionRefreshed {
        request_id: RequestId,
        session_generation: u64,
        demand_generation: u64,
        refresh_generation: u64,
        space_id: String,
        generation: u64,
        result: Result<MatrixSpaceMembersProjection, MatrixRoomOperationError>,
    },
    /// A sync update changed the authoritative `m.room.pinned_events` state.
    /// The actor reloads only the affected rooms so external pin/unpin actions
    /// become visible without polling every room.
    PinnedEventsChanged {
        room_ids: BTreeSet<String>,
    },
    PinnedRefreshCompleted {
        generation: u64,
        sequence: u64,
        request_id: Option<RequestId>,
        room_id: String,
        result: Result<Vec<PinnedEvent>, RoomFailureKind>,
    },
    #[cfg(test)]
    TestSettingsRoomDemand {
        room_id: String,
    },
    #[cfg(any(test, feature = "test-hooks"))]
    TestVisibleRoomsObserved {
        core_generation: u64,
        reconciliation_is_complete: bool,
        room_ids: Vec<VisibleRoomObservation>,
        forwarded: oneshot::Sender<bool>,
    },
    #[cfg(any(test, feature = "test-hooks"))]
    TestMembershipObserved {
        core_generation: u64,
        transitions: Vec<RoomMembershipTransition>,
        forwarded: oneshot::Sender<bool>,
    },
    #[cfg(test)]
    InspectObservationGeneration {
        response: oneshot::Sender<Option<u64>>,
    },
    #[cfg(test)]
    TestSetKnownRooms {
        room_ids: Vec<String>,
    },
    /// Ordered shutdown.
    Shutdown,
}

#[derive(Clone)]
pub(super) struct TimelineResidencyBinding {
    pub(super) session: Arc<MatrixClientSession>,
    pub(super) handle: TimelineSubscriptionResidencyHandle,
}

/// Handle to the RoomActor background task (owned by AccountActor).
pub struct RoomActorHandle {
    pub(crate) tx: mpsc::Sender<RoomMessage>,
    timeline_residency: watch::Sender<Option<TimelineResidencyBinding>>,
    navigation_enrichment: NavigationEnrichmentIngress,
    #[cfg(any(test, feature = "test-hooks"))]
    session: watch::Sender<Option<Arc<MatrixClientSession>>>,
    #[cfg(any(test, feature = "test-hooks"))]
    room_operation_test_control: RoomOperationTestControlSlot,
    #[cfg(any(test, feature = "test-hooks"))]
    room_operation_test_reached_count: Arc<AtomicUsize>,
    task: Option<executor::JoinHandle<()>>,
}

#[cfg(test)]
#[path = "shutdown_result_tests.rs"]
mod shutdown_result_tests;

impl RoomActorHandle {
    pub(crate) fn spawn_with_account_work(
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
        _account_work: AccountWorkScheduler,
    ) -> Self {
        RoomActor::spawn(action_tx, event_tx, sliding_sync_diagnostics)
    }

    pub(crate) fn sender(&self) -> mpsc::Sender<RoomMessage> {
        self.tx.clone()
    }

    /// Retained post-commit navigation demand (#1060); AppActor admits into
    /// it without touching this actor's mailbox.
    pub(crate) fn navigation_enrichment(&self) -> NavigationEnrichmentIngress {
        self.navigation_enrichment.clone()
    }

    pub(crate) fn bind_timeline_residency(
        &self,
        session: Arc<MatrixClientSession>,
        handle: TimelineSubscriptionResidencyHandle,
    ) {
        self.timeline_residency
            .send_replace(Some(TimelineResidencyBinding { session, handle }));
    }

    pub(crate) fn clear_timeline_residency(&self) {
        self.timeline_residency.send_replace(None);
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn operation_test_reached_count(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.room_operation_test_reached_count)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn install_room_operation_test_control(
        &self,
        control: RoomOperationTestControl,
    ) -> bool {
        let mut slot = self
            .room_operation_test_control
            .lock()
            .expect("room operation test control lock");
        if slot.is_some() {
            return false;
        }
        *slot = Some(control);
        true
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn timeline_residency_snapshot(
        &self,
    ) -> Option<(
        Arc<MatrixClientSession>,
        TimelineSubscriptionResidencyHandle,
    )> {
        self.timeline_residency
            .borrow()
            .as_ref()
            .map(|binding| (binding.session.clone(), binding.handle.clone()))
    }

    #[cfg(test)]
    pub(super) async fn test_set_known_rooms(
        &self,
        room_ids: impl IntoIterator<Item = String>,
    ) -> bool {
        self.send(RoomMessage::TestSetKnownRooms {
            room_ids: room_ids.into_iter().collect(),
        })
        .await
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn session_snapshot(&self) -> Option<Arc<MatrixClientSession>> {
        self.session.borrow().clone()
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) async fn wait_for_session(&self, expected: &Arc<MatrixClientSession>) -> bool {
        let mut session = self.session.subscribe();
        session
            .wait_for(|current| {
                current
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, expected))
            })
            .await
            .is_ok()
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) async fn room_subscription_residency_test_observe_visible(
        &self,
        core_generation: u64,
        reconciliation_is_complete: bool,
        room_ids: Vec<VisibleRoomObservation>,
    ) -> bool {
        let (forwarded_tx, forwarded_rx) = oneshot::channel();
        if !self
            .send(RoomMessage::TestVisibleRoomsObserved {
                core_generation,
                reconciliation_is_complete,
                room_ids,
                forwarded: forwarded_tx,
            })
            .await
        {
            return false;
        }
        forwarded_rx.await.unwrap_or(false)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) async fn room_subscription_residency_test_observe_membership(
        &self,
        core_generation: u64,
        transitions: Vec<RoomMembershipTransition>,
    ) -> bool {
        let (forwarded_tx, forwarded_rx) = oneshot::channel();
        if !self
            .send(RoomMessage::TestMembershipObserved {
                core_generation,
                transitions,
                forwarded: forwarded_tx,
            })
            .await
        {
            return false;
        }
        forwarded_rx.await.unwrap_or(false)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn clear_room_operation_test_control(&self) {
        self.room_operation_test_control
            .lock()
            .expect("room operation test control lock")
            .take();
    }

    pub(crate) async fn send(&self, msg: RoomMessage) -> bool {
        self.tx.send(msg).await.is_ok()
    }

    /// Wait for the actor task to complete (used in ordered shutdown).
    pub async fn shutdown(&mut self) -> bool {
        self.shutdown_with_timeouts(
            ROOM_ACTOR_SHUTDOWN_SEND_TIMEOUT,
            ROOM_ACTOR_SHUTDOWN_JOIN_TIMEOUT,
        )
        .await
    }

    async fn shutdown_with_timeouts(
        &mut self,
        send_timeout: Duration,
        join_timeout: Duration,
    ) -> bool {
        let sent = matches!(
            executor::timeout(send_timeout, self.tx.send(RoomMessage::Shutdown)).await,
            Ok(Ok(()))
        );
        let Some(mut task) = self.task.take() else {
            return sent;
        };
        if sent {
            match executor::timeout(join_timeout, &mut task).await {
                Ok(Ok(())) => return true,
                // The task has already been joined; do not poll it again.
                Ok(Err(_)) => return false,
                Err(_) => {}
            }
        }
        task.abort();
        let _ = task.await;
        false
    }

    pub async fn join(mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoomListReconcileAck {
    Projected {
        backend_generation: u64,
        room_generation: u64,
        response_sequence: u64,
    },
    Reconciled {
        backend_generation: u64,
        room_generation: u64,
        response_sequence: u64,
    },
    Superseded {
        backend_generation: u64,
        room_generation: u64,
        response_sequence: u64,
    },
    /// #1634: the request asked about a source or generation this actor no
    /// longer owns. The waiter cannot act on the stale request, but it must see
    /// an answer instead of a silently dropped channel.
    StaleGeneration {
        backend_generation: u64,
        observed_generation: Option<u64>,
    },
}

/// Answer a reconcile request the actor will not forward (#1634).
///
/// The generation race's winner is unchanged: only the current
/// `source`/`generation` pair with a current observation is forwarded. What
/// changes is that a lost request is answered and recorded, so the waiting
/// observer sees `RoomListReconcileAck::StaleGeneration` with both generations
/// instead of a closed channel, and the ring names the cause.
fn stale_reconcile_ack(
    source: RoomListSource,
    requested_generation: u64,
    actor_source: Option<RoomListSource>,
    actor_generation: Option<u64>,
    observation_current: bool,
) -> Option<RoomListReconcileAck> {
    if observation_current
        && actor_source == Some(source)
        && actor_generation == Some(requested_generation)
    {
        return None;
    }
    koushi_diagnostics::record(
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Warn,
            "core.room",
            "reconcile_ack_stale",
        )
        .field(koushi_diagnostics::DiagnosticField::token(
            "cause",
            "stale_generation",
        ))
        .field(koushi_diagnostics::DiagnosticField::count(
            "backend_generation",
            requested_generation,
        ))
        .field(koushi_diagnostics::DiagnosticField::count(
            "observed_generation",
            actor_generation.unwrap_or(0),
        )),
    );
    Some(RoomListReconcileAck::StaleGeneration {
        backend_generation: requested_generation,
        observed_generation: actor_generation,
    })
}

pub struct RoomActor {
    history_keys: Option<super::history_keys::HistoryKeyRecoveryHandle>,
    pub(super) session: Option<Arc<MatrixClientSession>>,
    pub(super) settings_room_id: Option<String>,
    pub(super) settings_account_epoch: u64,
    pub(super) timeline_residency: watch::Receiver<Option<TimelineResidencyBinding>>,
    session_slot: watch::Sender<Option<Arc<MatrixClientSession>>>,
    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) room_operation_test_control: RoomOperationTestControlSlot,
    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) room_operation_test_reached_count: Arc<AtomicUsize>,
    pub(super) observation: Option<RoomListObservation>,
    pub(super) space_hydration_enqueue_task: Option<executor::JoinHandle<()>>,
    pub(super) navigation_enrichment_rx:
        Option<watch::Receiver<Option<NavigationEnrichmentDemand>>>,
    pub(super) navigation_enrichment_applied: NavigationEnrichmentApplied,
    room_list_generation: u64,
    room_list_source: Option<RoomListSource>,
    pub(super) room_list_backend_generation: Option<u64>,
    pub(super) known_room_ids: Arc<RwLock<BTreeSet<String>>>,
    pub(super) known_dm_rooms: Arc<RwLock<Vec<koushi_state::RoomSummary>>>,
    pub(super) attempted_space_child_repairs: Arc<RwLock<BTreeSet<SpaceChildLinkKey>>>,
    pub(super) mention_demands: HashMap<(String, MentionSurface), MentionDemand>,
    pub(super) mention_member_snapshots: HashMap<String, MatrixActiveMemberSnapshot>,
    pub(super) mention_refresh_generations: HashMap<String, u64>,
    pub(super) mention_refresh_sequence: u64,
    pub(super) mention_session_generation: u64,
    pub(super) mention_local_aliases: BTreeMap<String, String>,
    pub(super) space_member_demand: Option<SpaceMemberDemand>,
    pub(super) space_member_demand_generation: u64,
    pub(super) space_member_refresh_sequence: u64,
    pub(super) space_member_session_generation: u64,
    pub(super) space_member_refresh_in_flight: Option<SpaceMemberRefreshFence>,
    pub(super) space_member_refresh_pending: bool,
    pub(super) action_tx: mpsc::Sender<Vec<AppAction>>,
    pub(super) event_tx: broadcast::Sender<CoreEvent>,
    pub(super) sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
    pub(super) self_tx: mpsc::Sender<RoomMessage>,
    pub(super) pinned_generation: u64,
    pub(super) pinned_refresh_sequence: u64,
    pub(super) pinned_latest_refresh: HashMap<String, u64>,
    pub(super) pinned_refresh_tasks: Vec<executor::JoinHandle<()>>,
    /// The one in-flight advisory address lookup (#1006); a newer check,
    /// clear, session clear or shutdown aborts and joins it.
    pub(super) room_address_check_task: Option<executor::JoinHandle<()>>,
    command_rx: mpsc::Receiver<RoomMessage>,
}

impl RoomActor {
    pub fn spawn(
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
    ) -> RoomActorHandle {
        Self::spawn_with_account_work(
            action_tx,
            event_tx,
            sliding_sync_diagnostics,
            AccountWorkScheduler::default(),
        )
    }

    pub(crate) fn spawn_with_account_work(
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        sliding_sync_diagnostics: crate::SlidingSyncDiagnostics,
        _account_work: AccountWorkScheduler,
    ) -> RoomActorHandle {
        let (tx, command_rx) = mpsc::channel(crate::ACTOR_MESSAGE_QUEUE_CAPACITY);
        let (timeline_residency, timeline_residency_rx) = watch::channel(None);
        let (navigation_enrichment, navigation_enrichment_rx) =
            NavigationEnrichmentIngress::channel();
        let (session_slot, _session_rx) = watch::channel(None);
        #[cfg(any(test, feature = "test-hooks"))]
        let room_operation_test_control = Arc::new(Mutex::new(None));
        #[cfg(any(test, feature = "test-hooks"))]
        let room_operation_test_reached_count = Arc::new(AtomicUsize::new(0));
        let actor = RoomActor {
            history_keys: None,
            session: None,
            settings_room_id: None,
            settings_account_epoch: 0,
            timeline_residency: timeline_residency_rx,
            session_slot: session_slot.clone(),
            #[cfg(any(test, feature = "test-hooks"))]
            room_operation_test_control: room_operation_test_control.clone(),
            #[cfg(any(test, feature = "test-hooks"))]
            room_operation_test_reached_count: room_operation_test_reached_count.clone(),
            observation: None,
            space_hydration_enqueue_task: None,
            navigation_enrichment_rx: Some(navigation_enrichment_rx),
            navigation_enrichment_applied: NavigationEnrichmentApplied::default(),
            room_list_generation: 0,
            room_list_source: None,
            room_list_backend_generation: None,
            known_room_ids: Arc::new(RwLock::new(BTreeSet::new())),
            known_dm_rooms: Arc::new(RwLock::new(Vec::new())),
            attempted_space_child_repairs: Arc::new(RwLock::new(BTreeSet::new())),
            mention_demands: HashMap::new(),
            mention_member_snapshots: HashMap::new(),
            mention_refresh_generations: HashMap::new(),
            mention_refresh_sequence: 0,
            mention_session_generation: 0,
            mention_local_aliases: BTreeMap::new(),
            space_member_demand: None,
            space_member_demand_generation: 0,
            space_member_refresh_sequence: 0,
            space_member_session_generation: 0,
            space_member_refresh_in_flight: None,
            space_member_refresh_pending: false,
            action_tx,
            event_tx,
            sliding_sync_diagnostics,
            self_tx: tx.clone(),
            pinned_generation: 0,
            pinned_refresh_sequence: 0,
            pinned_latest_refresh: HashMap::new(),
            pinned_refresh_tasks: Vec::new(),
            room_address_check_task: None,
            command_rx,
        };
        let task = executor::spawn(actor.run());
        RoomActorHandle {
            tx,
            timeline_residency,
            navigation_enrichment,
            #[cfg(any(test, feature = "test-hooks"))]
            session: session_slot,
            #[cfg(any(test, feature = "test-hooks"))]
            room_operation_test_control,
            #[cfg(any(test, feature = "test-hooks"))]
            room_operation_test_reached_count,
            task: Some(task),
        }
    }

    async fn run(mut self) {
        loop {
            let msg = tokio::select! {
                msg = self.command_rx.recv() => {
                    let Some(msg) = msg else { break };
                    msg
                }
                _ = receive_navigation_enrichment(&mut self.navigation_enrichment_rx) => {
                    self.apply_navigation_enrichment().await;
                    continue;
                }
            };
            match msg {
                #[cfg(any(test, feature = "test-hooks"))]
                RoomMessage::PauseHistoryKeyImport {
                    disclosure,
                    reached,
                    resume,
                    installed,
                } => {
                    if let Some(history) = &self.history_keys {
                        history
                            .pause_import(disclosure, reached, resume, installed)
                            .await;
                    }
                }
                #[cfg(any(test, feature = "test-hooks"))]
                RoomMessage::HistoryRecoveryBarrier { room_id, completed } => {
                    let diagnostics = if let Some(history) = &self.history_keys {
                        history.barrier(room_id).await
                    } else {
                        Default::default()
                    };
                    let _ = completed.send(diagnostics);
                }
                RoomMessage::HistoryUndecryptableObserved {
                    room_id,
                    unresolved,
                } => {
                    if let Some(history) = &self.history_keys {
                        history.note_unresolved(room_id, unresolved).await;
                    }
                }
                RoomMessage::Shutdown => {
                    if let Some(history) = self.history_keys.take() {
                        history.stop().await;
                    }
                    self.stop_pinned_refreshes().await;
                    self.stop_room_address_check().await;
                    self.stop_observation().await;
                    break;
                }
                RoomMessage::Command(command) => {
                    self.handle_command(command).await;
                }
                #[cfg(any(test, feature = "test-hooks"))]
                RoomMessage::TestCommand { command, processed } => {
                    self.handle_command(command).await;
                    let _ = processed.send(());
                }
                RoomMessage::SessionEstablished {
                    session,
                    account_epoch,
                } => {
                    self.settings_room_id = None;
                    self.settings_account_epoch = account_epoch;
                    if let Some(history) = self.history_keys.take() {
                        history.stop().await;
                    }
                    self.history_keys = Some(super::history_keys::HistoryKeyRecoveryHandle::start(
                        session.clone(),
                        self.action_tx.clone(),
                        self.event_tx.clone(),
                    ));
                    self.stop_pinned_refreshes().await;
                    // Room operations become available; observation starts
                    // later on SyncStarted (backend then known).
                    self.reset_space_member_session();
                    self.session = Some(session.clone());
                    self.session_slot.send_replace(Some(session));
                    self.clear_known_rooms();
                    self.clear_space_child_repair_attempts();
                    self.clear_mention_candidates();
                    // Replay the retained navigation for the new session.
                    self.navigation_enrichment_applied.reset_session();
                    self.apply_navigation_enrichment().await;
                }
                RoomMessage::SyncStarted {
                    session,
                    room_list_service,
                    source,
                    backend_generation,
                } => {
                    self.stop_pinned_refreshes().await;
                    // Guard against two observation loops running: a previous
                    // loop (from an earlier SyncStarted) is stopped before the
                    // replacement is spawned.
                    self.stop_observation().await;
                    self.reset_space_member_session();
                    self.session = Some(session.clone());
                    self.session_slot.send_replace(Some(session.clone()));
                    self.room_list_generation = self.room_list_generation.wrapping_add(1).max(1);
                    self.room_list_source = Some(source);
                    self.room_list_backend_generation = Some(backend_generation);
                    // Keep the actor-known room book across backend handoff so
                    // cached rows remain actionable while the new generation
                    // is still loading. SessionEstablished/SessionCleared own
                    // the account-bound reset of this book.
                    self.clear_space_child_repair_attempts();
                    self.reduce_reliable(vec![AppAction::RoomListBootstrapStarted {
                        generation: self.room_list_generation,
                        source,
                    }])
                    .await;
                    // Its first diff batch (Reset with the current entries)
                    // provides the initial snapshot, so no separate initial
                    // refresh is needed. Cached rows remain available until
                    // that generation settles.
                    let timeline_residency = self
                        .timeline_residency
                        .borrow()
                        .as_ref()
                        .filter(|binding| Arc::ptr_eq(&binding.session, &session))
                        .map(|binding| binding.handle.clone());
                    self.start_live_observation(
                        session,
                        room_list_service,
                        self.room_list_generation,
                        source,
                        timeline_residency,
                    );
                    self.admit_loaded_settings_room().await;
                    // Pinned refreshes were stopped above and the observation
                    // is new: replay the retained navigation for both.
                    self.navigation_enrichment_applied.reset_session();
                    self.apply_navigation_enrichment().await;
                }
                RoomMessage::ReconcileCommittedRange {
                    source,
                    backend_generation,
                    response_sequence,
                    ack,
                } => {
                    let observation_current =
                        self.observation.as_ref().is_some_and(|observation| {
                            observation.source == source
                                && observation.generation == self.room_list_generation
                        });
                    if let Some(stale) = stale_reconcile_ack(
                        source,
                        backend_generation,
                        self.room_list_source,
                        self.room_list_backend_generation,
                        observation_current,
                    ) {
                        let _ = ack.send(stale);
                    } else if let Some(observation) = &self.observation {
                        let _ = observation
                            .command_tx
                            .send(RoomListObservationCommand::Reconcile {
                                backend_generation,
                                response_sequence,
                                ack,
                            })
                            .await;
                    }
                }
                RoomMessage::RefreshCommittedProjection {
                    source,
                    backend_generation,
                } => {
                    if self.room_list_source == Some(source)
                        && self.room_list_backend_generation == Some(backend_generation)
                        && let Some(observation) = &self.observation
                        && observation.source == source
                        && observation.generation == self.room_list_generation
                    {
                        // This is a single post-commit wake. Operation
                        // refreshes use bounded retries because the local
                        // mutation may settle asynchronously; a sync response
                        // must not spawn retry work for every response.
                        let _ = observation
                            .command_tx
                            .try_send(RoomListObservationCommand::RefreshObserved);
                    }
                }
                RoomMessage::RefreshMembershipProjection {
                    source,
                    room_generation,
                } => {
                    if self.room_list_source == Some(source)
                        && self.room_list_generation == room_generation
                    {
                        // Membership updates are sparse and can precede the
                        // SDK room-store publication. Use the bounded observed
                        // refresh path so only entries whose covered facts
                        // changed are rebuilt after that publication window closes.
                        self.refresh_room_list_observed();
                    }
                }
                RoomMessage::StopSyncObservation {
                    backend_generation,
                    ack,
                } => {
                    if room_stop_matches_generation(
                        self.room_list_backend_generation,
                        backend_generation,
                    ) {
                        self.stop_observation().await;
                        self.reset_space_member_session();
                        self.clear_known_rooms();
                        self.clear_space_child_repair_attempts();
                        self.room_list_source = None;
                        self.room_list_backend_generation = None;
                    }
                    let _ = ack.send(());
                }
                RoomMessage::BackendSyncStopped {
                    source,
                    backend_generation,
                } => {
                    if self.room_list_source == Some(source)
                        && self.room_list_backend_generation == Some(backend_generation)
                    {
                        self.stop_observation().await;
                        self.reduce_reliable(vec![AppAction::RoomListBootstrapFailed {
                            generation: self.room_list_generation,
                            source,
                            kind: RoomListFailureKind::Stopped,
                        }])
                        .await;
                        self.room_list_source = None;
                        self.room_list_backend_generation = None;
                    }
                }
                RoomMessage::SessionCleared { ack } => {
                    self.settings_room_id = None;
                    if let Some(history) = self.history_keys.take() {
                        history.stop().await;
                    }
                    self.stop_pinned_refreshes().await;
                    self.stop_room_address_check().await;
                    self.stop_observation().await;
                    self.reset_space_member_session();
                    self.session = None;
                    self.session_slot.send_replace(None);
                    self.navigation_enrichment_applied.reset_session();
                    self.clear_known_rooms();
                    self.clear_space_child_repair_attempts();
                    self.clear_mention_candidates();
                    let _ = ack.send(());
                }

                RoomMessage::MissingSpaceChildLinks { links } => {
                    self.handle_missing_space_child_links(links).await;
                }
                RoomMessage::WriteSpaceOrders { request_id, writes } => {
                    Box::pin(self.handle_write_space_orders(request_id, writes)).await;
                }
                RoomMessage::LocalUserAliasesUpdated { aliases } => {
                    self.handle_mention_local_aliases_updated(aliases).await;
                }
                RoomMessage::MentionMembersRefreshed {
                    room_id,
                    session_generation,
                    refresh_generation,
                    result,
                } => {
                    self.handle_mention_members_refreshed(
                        room_id,
                        session_generation,
                        refresh_generation,
                        result,
                    )
                    .await;
                }
                RoomMessage::MentionMembershipChanged { room_ids } => {
                    self.observe_loaded_topic(room_ids.as_ref()).await;
                    self.handle_mention_membership_changed(room_ids).await;
                }
                RoomMessage::SpaceMembersProjectionRefreshed {
                    request_id,
                    session_generation,
                    demand_generation,
                    refresh_generation,
                    space_id,
                    generation,
                    result,
                } => {
                    self.handle_space_members_projection_refreshed(
                        request_id,
                        session_generation,
                        demand_generation,
                        refresh_generation,
                        space_id,
                        generation,
                        result,
                    )
                    .await;
                }
                RoomMessage::PinnedEventsChanged { room_ids } => {
                    self.handle_pinned_events_changed(room_ids);
                }
                RoomMessage::PinnedRefreshCompleted {
                    generation,
                    sequence,
                    request_id,
                    room_id,
                    result,
                } => {
                    if generation == self.pinned_generation
                        && self.pinned_latest_refresh.get(&room_id) == Some(&sequence)
                    {
                        self.pinned_latest_refresh.remove(&room_id);
                        self.handle_pinned_refresh_completed(request_id, room_id, result)
                            .await;
                    }
                }
                #[cfg(test)]
                RoomMessage::TestSettingsRoomDemand { room_id } => {
                    self.settings_room_id = Some(room_id);
                    self.admit_loaded_settings_room().await;
                }
                #[cfg(any(test, feature = "test-hooks"))]
                RoomMessage::TestVisibleRoomsObserved {
                    core_generation,
                    reconciliation_is_complete,
                    room_ids,
                    forwarded,
                } => {
                    self.handle_test_visible_rooms_observed(
                        core_generation,
                        reconciliation_is_complete,
                        room_ids,
                        forwarded,
                    )
                    .await;
                }
                #[cfg(any(test, feature = "test-hooks"))]
                RoomMessage::TestMembershipObserved {
                    core_generation,
                    transitions,
                    forwarded,
                } => {
                    self.handle_test_membership_observed(core_generation, transitions, forwarded)
                        .await;
                }
                #[cfg(test)]
                RoomMessage::InspectObservationGeneration { response } => {
                    let _ = response.send(self.room_list_backend_generation);
                }
                #[cfg(test)]
                RoomMessage::TestSetKnownRooms { room_ids } => {
                    if let Ok(mut known) = self.known_room_ids.write() {
                        *known = room_ids.into_iter().collect();
                    }
                }
            }
        }
    }

    async fn handle_command(&mut self, command: RoomCommand) {
        match command {
            RoomCommand::RequestHistoryKeys {
                request_id,
                room_id,
                force_all,
            } => {
                if let Some(history) = &self.history_keys {
                    if !Box::pin(history.request(room_id, force_all, request_id)).await {
                        self.emit_failure(request_id, CoreFailure::StoreUnavailable);
                    }
                } else {
                    self.emit_failure(request_id, CoreFailure::SessionRequired);
                }
            }
            RoomCommand::CreateRoom {
                request_id,
                options,
            } => {
                Box::pin(self.handle_create_room(request_id, options)).await;
            }
            RoomCommand::CreatePublicDirectoryRoom {
                request_id,
                name,
                alias_localpart,
            } => {
                Box::pin(self.handle_create_public_directory_room(
                    request_id,
                    name,
                    alias_localpart,
                ))
                .await;
            }
            RoomCommand::CreateSpace { request_id, name } => {
                Box::pin(self.handle_create_space(request_id, name)).await;
            }
            RoomCommand::CheckRoomAddressAvailability {
                request_id,
                alias_localpart,
            } => {
                Box::pin(self.handle_check_room_address_availability(request_id, alias_localpart))
                    .await;
            }
            RoomCommand::ClearRoomAddressAvailability { request_id: _ } => {
                Box::pin(self.stop_room_address_check()).await;
                Box::pin(self.reduce_reliable(vec![AppAction::RoomAddressAvailabilityCleared]))
                    .await;
            }
            RoomCommand::SetSpaceChild {
                request_id,
                space_id,
                child_room_id,
            } => {
                Box::pin(self.handle_set_space_child(request_id, space_id, child_room_id)).await;
            }
            RoomCommand::SetSpaceChildSuggested {
                request_id,
                space_id,
                child_room_id,
                suggested,
            } => {
                Box::pin(self.handle_set_space_child_suggested(
                    request_id,
                    space_id,
                    child_room_id,
                    suggested,
                ))
                .await;
            }
            RoomCommand::JoinSuggestedSpaceRooms {
                request_id,
                space_id,
                room_ids,
            } => {
                Box::pin(self.handle_join_suggested_space_rooms(request_id, space_id, room_ids))
                    .await;
            }
            RoomCommand::DismissSuggestedSpaceRooms {
                request_id: _,
                space_id,
            } => {
                Box::pin(
                    self.reduce_reliable(vec![AppAction::SuggestedRoomsOfferDismissed {
                        space_id,
                    }]),
                )
                .await;
            }
            RoomCommand::InviteUser {
                request_id,
                room_id,
                user_id,
            } => {
                Box::pin(self.handle_invite_user(request_id, room_id, user_id)).await;
            }
            RoomCommand::LoadSpaceMembers {
                request_id,
                space_id,
                generation,
            } => {
                Box::pin(self.handle_load_space_members(request_id, space_id, generation)).await;
            }
            RoomCommand::LoadSpaceChildren {
                request_id,
                space_id,
                generation,
            } => {
                Box::pin(self.handle_load_space_children(request_id, space_id, generation)).await;
            }
            RoomCommand::InviteUserToSpace {
                request_id,
                space_id,
                user_id,
                generation,
            } => {
                Box::pin(
                    self.handle_invite_user_to_space(request_id, space_id, user_id, generation),
                )
                .await;
            }
            RoomCommand::CancelSpaceInvite {
                request_id,
                space_id,
                user_id,
                generation,
            } => {
                Box::pin(
                    self.handle_cancel_space_invite(request_id, space_id, user_id, generation),
                )
                .await;
            }
            RoomCommand::InviteTargets {
                request_id,
                room_id,
                user_ids,
                scope,
            } => {
                Box::pin(self.handle_invite_targets(request_id, room_id, user_ids, scope)).await;
            }
            RoomCommand::AcceptInvite {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_accept_invite(request_id, room_id)).await;
            }
            RoomCommand::DeclineInvite {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_decline_invite(request_id, room_id)).await;
            }
            RoomCommand::StartDirectMessage {
                request_id,
                user_id,
                missing,
            } => {
                Box::pin(self.handle_start_direct_message(request_id, user_id, missing)).await;
            }
            RoomCommand::JoinRoom {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_join_room(request_id, room_id)).await;
            }
            RoomCommand::LeaveRoom {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_leave_room(request_id, room_id)).await;
            }
            RoomCommand::LeaveSpace {
                request_id,
                space_id,
                child_room_ids,
            } => {
                Box::pin(self.handle_leave_space(request_id, space_id, child_room_ids)).await;
            }
            RoomCommand::ForgetRoom {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_forget_room(request_id, room_id)).await;
            }
            RoomCommand::SetTag {
                request_id,
                room_id,
                tag,
                order,
            } => {
                Box::pin(self.handle_set_tag(request_id, room_id, tag, order)).await;
            }
            RoomCommand::RemoveTag {
                request_id,
                room_id,
                tag,
            } => {
                Box::pin(self.handle_remove_tag(request_id, room_id, tag)).await;
            }
            RoomCommand::PinEvent {
                request_id,
                room_id,
                event_id,
            } => {
                Box::pin(self.handle_pin_event(request_id, room_id, event_id)).await;
            }
            RoomCommand::UnpinEvent {
                request_id,
                room_id,
                event_id,
            } => {
                Box::pin(self.handle_unpin_event(request_id, room_id, event_id)).await;
            }
            RoomCommand::QueryDirectory { request_id, query } => {
                Box::pin(self.handle_query_directory(request_id, query)).await;
            }
            RoomCommand::PreviewJoinTarget {
                request_id,
                room_id_or_alias,
                via_servers,
            } => {
                Box::pin(self.handle_preview_join_target(
                    request_id,
                    room_id_or_alias,
                    via_servers,
                ))
                .await;
            }
            RoomCommand::DismissDirectoryPreview { request_id: _ } => {
                Box::pin(self.reduce_reliable(vec![AppAction::DirectoryPreviewDismissed])).await;
            }
            RoomCommand::JoinDirectoryRoom {
                request_id,
                room_id_or_alias,
                via_servers,
            } => {
                Box::pin(self.handle_join_directory_room(
                    request_id,
                    room_id_or_alias,
                    via_servers,
                ))
                .await;
            }
            RoomCommand::LoadRoomSettings {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_load_room_settings(request_id, room_id)).await;
            }
            RoomCommand::SetRoomAccessDraft {
                request_id: _,
                command,
            } => {
                Box::pin(self.handle_set_room_access_draft(command)).await;
            }
            RoomCommand::QueryMentionCandidates {
                request_id,
                account_key,
                room_id,
                surface,
                query,
            } => {
                Box::pin(self.handle_query_mention_candidates(
                    request_id,
                    account_key,
                    room_id,
                    surface,
                    query,
                ))
                .await;
            }
            RoomCommand::UpdateRoomSetting {
                request_id,
                room_id,
                change,
            } => {
                Box::pin(self.handle_update_room_setting(request_id, room_id, change)).await;
            }
            RoomCommand::ModerateRoomMember {
                request_id,
                room_id,
                target_user_id,
                action,
                reason,
            } => {
                Box::pin(self.handle_moderate_room_member(
                    request_id,
                    room_id,
                    target_user_id,
                    action,
                    reason,
                ))
                .await;
            }
            RoomCommand::UpdateRoomMemberRole {
                request_id,
                room_id,
                target_user_id,
                power_level,
            } => {
                Box::pin(self.handle_update_room_member_role(
                    request_id,
                    room_id,
                    target_user_id,
                    power_level,
                ))
                .await;
            }
            RoomCommand::UpdateSpaceMemberRole {
                request_id,
                space_id,
                user_id,
                generation,
                expected_power_levels_revision,
                expected_power_level,
                power_level,
                confirmed,
            } => {
                Box::pin(self.handle_update_space_member_role(
                    request_id,
                    space_id,
                    user_id,
                    generation,
                    expected_power_levels_revision,
                    expected_power_level,
                    power_level,
                    confirmed,
                ))
                .await;
            }
            RoomCommand::SelectSpace { .. } | RoomCommand::SelectRoom { .. } => {
                // #1060: AppActor admits and reduces navigation locally and
                // never routes it here. Its post-commit enrichment (pinned
                // events, Space-member hydration) arrives through the retained
                // navigation-enrichment ingress; this actor must never project
                // a selection.
            }
            RoomCommand::ReorderSpaces { .. } => {
                // AppActor reduces Space reorders and sends only the planned
                // writes (`WriteSpaceOrders`); reaching here is a routing bug.
                record(
                    DiagnosticEvent::new(
                        DiagnosticLevel::Warn,
                        "core.space_order",
                        "unexpected_room_actor_route",
                    )
                    .field(DiagnosticField::token("command", "reorder_spaces")),
                );
            }
            RoomCommand::MarkRoomAsRead {
                request_id,
                room_id,
                event_id,
            } => {
                Box::pin(self.handle_mark_room_as_read(request_id, room_id, event_id)).await;
            }
            RoomCommand::MarkRoomAndThreadsAsRead {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_mark_room_and_threads_as_read(request_id, room_id)).await;
            }
            RoomCommand::MarkRoomAsUnread {
                request_id,
                room_id,
                unread,
            } => {
                Box::pin(self.handle_mark_room_as_unread(request_id, room_id, unread)).await;
            }
            RoomCommand::ForceRotateOutboundSession {
                request_id,
                room_id,
            } => {
                Box::pin(self.handle_force_rotate_outbound_session(request_id, room_id)).await;
            }
            RoomCommand::SetRoomNotificationMode {
                request_id,
                room_id,
                mode,
            } => {
                Box::pin(self.handle_set_room_notification_mode(request_id, room_id, mode)).await;
            }
            RoomCommand::ReportContent {
                request_id,
                room_id,
                event_id,
                reason,
            } => {
                Box::pin(self.handle_report_content(request_id, room_id, event_id, reason)).await;
            }
            RoomCommand::ReportRoom {
                request_id,
                room_id,
                reason,
            } => {
                Box::pin(self.handle_report_room(request_id, room_id, reason)).await;
            }
        }
    }

    fn clear_known_rooms(&self) {
        if let Ok(mut known_room_ids) = self.known_room_ids.write() {
            known_room_ids.clear();
        }
        if let Ok(mut known_dm_rooms) = self.known_dm_rooms.write() {
            known_dm_rooms.clear();
        }
        // No ledger reset here (#1915): the room-list trace ledgers belong to
        // the observation task, which the next session start creates afresh, so
        // one account's session never clears another account's dedup state.
    }

    pub(super) fn emit(&self, event: CoreEvent) {
        let _ = self.event_tx.send(event);
    }

    pub(super) fn emit_failure(&self, request_id: RequestId, failure: CoreFailure) {
        self.emit(CoreEvent::OperationFailed {
            request_id,
            failure,
        });
    }

    /// Reliable projection for one-shot, non-re-projected actions (navigation,
    /// command results) that MUST NOT be dropped under large-account sync load.
    /// Backpressures instead of dropping; the AppActor drains the action inbox
    /// continuously, so this does not deadlock.
    pub(super) async fn reduce_reliable(&self, actions: Vec<AppAction>) {
        let _ = self.action_tx.send(actions).await;
    }
}

#[cfg(test)]
pub(super) fn make_request_id(seq: u64) -> RequestId {
    RequestId {
        connection_id: RuntimeConnectionId(1),
        sequence: seq,
    }
}

#[cfg(test)]
mod tests;
