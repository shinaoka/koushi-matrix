//! SyncActor: the single production Simplified Sliding Sync owner.
//!
//! `AccountActor` owns this actor and supplies the encryption-sync permit that
//! was previously held by provisional verification. A normal session creates
//! exactly one SDK `SyncService`; that service owns exactly one unfiltered
//! `all_rooms` list and the encryption connection.
//!
//! `SyncService::State::Running` means only that the SDK engine is running. It
//! is not connectivity evidence. Koushi becomes connected and hands the live
//! room-list service to dependent actors after the SDK reports a committed
//! `all_rooms` response with a Sliding Sync position, and RoomActor
//! acknowledges projecting that exact committed response. The SDK may omit a
//! room count for an empty account, so complete-range status remains a
//! projection diagnostic rather than a startup gate.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel, record};
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, RoomListSource, SyncLifecycleStatus};
#[cfg(any(test, feature = "test-hooks"))]
use matrix_sdk_ui::room_list_service::RoomListService;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::executor;
use crate::room::{RoomListReconcileAck, RoomMessage};
use crate::{
    SlidingSyncDiagnostics, SlidingSyncFailureDiagnostic, SlidingSyncFailureKind,
    SlidingSyncFailureOrigin, SlidingSyncFailureRetryability, SlidingSyncFailureStage,
    SlidingSyncFailureVariant, SlidingSyncHttpErrorSource, SlidingSyncHttpStatus,
    SlidingSyncMatrixErrorKind, SlidingSyncSdkVersion, SyncDiagnosticsOwner,
};
use koushi_protocol::command::SyncCommand;
use koushi_protocol::event::{CoreEvent, SyncEvent};
#[cfg(any(test, feature = "test-hooks"))]
use koushi_protocol::failure::CoreFailure;
use koushi_protocol::failure::SyncFailureKind;
use koushi_protocol::ids::RequestId;

const SYNC_ACTOR_SHUTDOWN_SEND_TIMEOUT: Duration = Duration::from_secs(1);
const SYNC_ACTOR_SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_secs(10);
const SYNC_SERVICE_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// Bound on forwarding a still-pending ignored-user set at teardown. The drain
/// is best-effort: it must stay well inside the sync actor's shutdown budget,
/// and a new session re-reads the list during account hydration. A restart
/// within one session resumes the shared sliding-sync position and does not
/// re-deliver unchanged account data, so the drain is still attempted there.
const IGNORED_USER_LIST_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
const ROOM_OBSERVATION_ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// First bounded window of the #1755 first-response watchdog. A cold start
/// legitimately takes seconds, so the first record waits longer than the
/// room-list reconcile ack above.
const FIRST_RESPONSE_STALL_FIRST_WINDOW: Duration = Duration::from_secs(30);
/// A stalled run repeats its record with a doubling window capped here, so an
/// idle stall cannot flood the detail ring.
const FIRST_RESPONSE_STALL_MAX_WINDOW: Duration = Duration::from_secs(5 * 60);

/// Emit one `core.sync` record for `owner`.
///
/// Every record names its account runtime, because the diagnostic ring is
/// process-wide while one process may run several runtimes (the headless
/// aggregate lane runs one `CoreRuntime` per participant). Without the owner a
/// reader cannot tell whose stall a record describes; see
/// `SyncDiagnosticsOwner`.
macro_rules! trace_sync {
    ($owner:expr, $stage:expr, [$($field:expr),* $(,)?], $($arg:tt)*) => {{
        let event = DiagnosticEvent::new(DiagnosticLevel::Debug, "core.sync", $stage)
            .field(DiagnosticField::count("sync_owner", $owner.get()))
            $(.field($field))*;
        record(event);
    }};
}

pub enum SyncMessage {
    Command(SyncCommand),
    /// Explicit startup-gate recovery; ordinary Start remains idempotent.
    RetryFirstSync {
        request_id: RequestId,
    },
    #[cfg(any(test, feature = "test-hooks"))]
    SyncOnceForQa {
        request_id: RequestId,
    },
    Shutdown,
}

pub struct SyncActorHandle {
    tx: mpsc::Sender<SyncMessage>,
    task: executor::JoinHandle<()>,
}

impl SyncActorHandle {
    pub async fn send(&self, msg: SyncMessage) -> bool {
        self.tx.send(msg).await.is_ok()
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn sync_once_for_qa(&self, request_id: RequestId) -> bool {
        self.send(SyncMessage::SyncOnceForQa { request_id }).await
    }

    pub async fn shutdown(self) -> bool {
        self.shutdown_with_timeout(SYNC_ACTOR_SHUTDOWN_JOIN_TIMEOUT)
            .await
    }

    async fn shutdown_with_timeout(mut self, timeout: Duration) -> bool {
        let _ = executor::timeout(
            SYNC_ACTOR_SHUTDOWN_SEND_TIMEOUT,
            self.tx.send(SyncMessage::Shutdown),
        )
        .await;
        match executor::timeout(timeout, &mut self.task).await {
            Ok(_) => true,
            Err(_) => {
                self.task.abort();
                let _ = self.task.await;
                false
            }
        }
    }

    pub async fn join(self) {
        let _ = self.task.await;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SyncLifecycle {
    Stopped,
    Starting,
    Running,
    Reconnecting,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SyncActorControl {
    FirstResponseCommitted {
        run_generation: u64,
    },
    Reconnecting {
        run_generation: u64,
        reason: &'static str,
    },
    /// #2894: sync keeps failing without progress while the server answers, so
    /// restarts are paused between attempts. Sent once per stall.
    Stalled {
        run_generation: u64,
    },
    Recovered {
        run_generation: u64,
    },
}

fn accepts_control(
    lifecycle: SyncLifecycle,
    active_generation: u64,
    observed_generation: u64,
    expected: &[SyncLifecycle],
) -> bool {
    active_generation == observed_generation && expected.contains(&lifecycle)
}

#[derive(Debug)]
enum SyncTaskOutcome {
    Stopped,
    Failed {
        kind: SyncFailureKind,
        ever_connected: bool,
    },
    /// #2569: the server rejected this session's credentials and an
    /// independent probe confirmed it. The run ends as an auth failure and the
    /// account actor's lock flow decides what happens to the session.
    CredentialsRejected {
        soft_logout: bool,
    },
    Panicked,
}

fn internal_observer_failure(ever_connected: bool) -> SyncTaskOutcome {
    SyncTaskOutcome::Failed {
        kind: SyncFailureKind::Internal,
        ever_connected,
    }
}

fn internal_observer_failure_at(
    owner: SyncDiagnosticsOwner,
    reason: &'static str,
    ever_connected: bool,
) -> SyncTaskOutcome {
    trace_sync!(
        owner,
        "observer_exit",
        [
            DiagnosticField::token("reason", reason),
            DiagnosticField::boolean("ever_connected", ever_connected),
        ],
        "reason={} ever_connected={}",
        reason,
        ever_connected
    );
    internal_observer_failure(ever_connected)
}

#[cfg(any(test, feature = "test-hooks"))]
fn sync_once_admitted(
    lifecycle: SyncLifecycle,
    sync_task_active: bool,
    sync_service_active: bool,
) -> bool {
    matches!(lifecycle, SyncLifecycle::Stopped | SyncLifecycle::Failed)
        && !sync_task_active
        && !sync_service_active
}

fn sync_lifecycle_label(lifecycle: SyncLifecycle) -> &'static str {
    match lifecycle {
        SyncLifecycle::Stopped => "stopped",
        SyncLifecycle::Starting => "starting",
        SyncLifecycle::Running => "running",
        SyncLifecycle::Reconnecting => "reconnecting",
        SyncLifecycle::Failed => "failed",
    }
}

fn sync_status_trace_label(status: &SyncLifecycleStatus) -> &'static str {
    match status {
        SyncLifecycleStatus::Stopped => "stopped",
        SyncLifecycleStatus::Starting => "starting",
        SyncLifecycleStatus::Running => "running",
        SyncLifecycleStatus::Failed { .. } => "failed",
        SyncLifecycleStatus::Reconnecting { .. } => "reconnecting",
    }
}

/// Project one sync status into the reducer.
///
/// Returns whether the projection reached the AppActor's action queue. The
/// record is written before the send, so a projection that never arrives is
/// still visible in the ring. The queue is `ACTION_QUEUE_CAPACITY` (16384)
/// batches deep, so a send waits only while the AppActor is not reducing at
/// all; callers that must retry a failed projection use the return value.
async fn send_sync_status(
    action_tx: &mpsc::Sender<Vec<AppAction>>,
    generation: &AtomicU64,
    owner: SyncDiagnosticsOwner,
    status: SyncLifecycleStatus,
) -> bool {
    let label = sync_status_trace_label(&status);
    let generation = generation.fetch_add(1, Ordering::Relaxed) + 1;
    trace_sync!(
        owner,
        "status_projected",
        [
            DiagnosticField::count("generation", generation),
            DiagnosticField::token("lifecycle", label),
        ],
        "generation={} lifecycle={}",
        generation,
        label
    );
    action_tx
        .send(vec![AppAction::SyncStatusChanged { generation, status }])
        .await
        .is_ok()
}

/// One `handoff_step` record for a step on the first-response handoff path.
///
/// The `handoff` pair brackets the block that closes a run's sync lifecycle:
/// the status projection, then the control send that follows it. The `refresh`,
/// `timeline` and `reconcile` pairs bracket the awaits that only keep the room
/// list provisional. `entered` without a matching `completed` for the same run
/// names the step a stalled observer is sitting in, which is the question #1634
/// could not answer from the ring: a stall there used to leave the sync
/// lifecycle at `Starting` while the service kept committing. The commit-path
/// pairs are recorded only while the handoff is open (`!connected ||
/// reconnecting`), so a proven run does not flood the ring.
fn record_handoff_step(
    owner: SyncDiagnosticsOwner,
    run_generation: u64,
    step: &'static str,
    phase: &'static str,
    sequence: u64,
) {
    trace_sync!(
        owner,
        "handoff_step",
        [
            DiagnosticField::token("step", step),
            DiagnosticField::token("phase", phase),
            DiagnosticField::count("sequence", sequence),
            DiagnosticField::count("backend_generation", run_generation),
        ],
        "step={} phase={} sequence={} backend_generation={}",
        step,
        phase,
        sequence,
        run_generation
    );
}

fn sync_command_trace_parts(command: &SyncCommand) -> (&'static str, RequestId) {
    match command {
        SyncCommand::Start { request_id } => ("start", *request_id),
        SyncCommand::Stop { request_id } => ("stop", *request_id),
        SyncCommand::Restart { request_id } => ("restart", *request_id),
    }
}

fn sync_service_state_trace_label(state: &matrix_sdk_ui::sync_service::State) -> &'static str {
    match state {
        matrix_sdk_ui::sync_service::State::Idle => "idle",
        matrix_sdk_ui::sync_service::State::Running => "running",
        matrix_sdk_ui::sync_service::State::Offline(_) => "offline",
        matrix_sdk_ui::sync_service::State::Error(_) => "error",
        matrix_sdk_ui::sync_service::State::Terminated => "terminated",
    }
}

fn committed_response_is_handoff_evidence(
    pos_present: bool,
    response_sequence: u64,
    last_committed_sequence: u64,
) -> bool {
    pos_present && response_sequence > last_committed_sequence
}

#[derive(Debug, Default)]
struct SyncObserverStop {
    requested: AtomicBool,
    notify: tokio::sync::Notify,
}

impl SyncObserverStop {
    fn request(&self) {
        self.requested.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }
}

async fn replacement_restart_backoff(observer_stop: &SyncObserverStop, duration: Duration) -> bool {
    tokio::select! {
        biased;
        _ = observer_stop.notify.notified() => false,
        _ = executor::sleep(duration) => !observer_stop.is_requested(),
    }
}

pub struct SyncActor {
    session: Arc<MatrixClientSession>,
    action_tx: mpsc::Sender<Vec<AppAction>>,
    event_tx: broadcast::Sender<CoreEvent>,
    command_rx: mpsc::Receiver<SyncMessage>,
    control_tx: mpsc::Sender<SyncActorControl>,
    control_rx: mpsc::Receiver<SyncActorControl>,
    room_tx: mpsc::Sender<RoomMessage>,
    timeline_tx: mpsc::Sender<crate::timeline::TimelineMessage>,
    /// #2569: where a confirmed credential rejection is handed for the
    /// existing lock/reauthentication flow. `None` only in isolated tests.
    account_tx: Option<mpsc::Sender<crate::account::AccountMessage>>,
    lifecycle: SyncLifecycle,
    sync_generation: Arc<AtomicU64>,
    encryption_sync_permit: koushi_sdk::EncryptionSyncPermitOwner,
    run_generation: u64,
    sync_task: Option<executor::JoinHandle<SyncTaskOutcome>>,
    sync_service: Option<Arc<matrix_sdk_ui::sync_service::SyncService>>,
    sync_observer_stop: Option<Arc<SyncObserverStop>>,
    active_start_request_id: Option<RequestId>,
    ignored_user_list_forwarder: Option<IgnoredUserListForwarder>,
    /// #2110: the durable mention feed's handlers, registered per sync run.
    mention_intake: Option<crate::mention_feed::MentionIntake>,
    mention_handlers: Vec<matrix_sdk::event_handler::EventHandlerHandle>,
    diagnostics: SlidingSyncDiagnostics,
}

impl SyncActor {
    #[expect(
        clippy::too_many_arguments,
        reason = "actor wiring: independent owned handles moved into one task"
    )]
    pub(crate) fn spawn(
        session: Arc<MatrixClientSession>,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        event_tx: broadcast::Sender<CoreEvent>,
        room_tx: mpsc::Sender<RoomMessage>,
        timeline_tx: mpsc::Sender<crate::timeline::TimelineMessage>,
        sync_generation: Arc<AtomicU64>,
        encryption_sync_permit: koushi_sdk::EncryptionSyncPermitOwner,
        diagnostics: SlidingSyncDiagnostics,
        mention_intake: Option<crate::mention_feed::MentionIntake>,
        account_tx: Option<mpsc::Sender<crate::account::AccountMessage>>,
    ) -> SyncActorHandle {
        let (tx, command_rx) = mpsc::channel(16);
        let (control_tx, control_rx) = mpsc::channel(4);
        let actor = Self {
            session,
            action_tx,
            event_tx,
            command_rx,
            control_tx,
            control_rx,
            room_tx,
            timeline_tx,
            account_tx,
            lifecycle: SyncLifecycle::Stopped,
            sync_generation,
            encryption_sync_permit,
            run_generation: 0,
            sync_task: None,
            sync_service: None,
            sync_observer_stop: None,
            active_start_request_id: None,
            ignored_user_list_forwarder: None,
            mention_intake,
            mention_handlers: Vec::new(),
            diagnostics,
        };
        let task = executor::spawn(actor.run());
        SyncActorHandle { tx, task }
    }

    async fn run(mut self) {
        loop {
            if self.sync_task.is_some() {
                tokio::select! {
                    biased;
                    outcome = async { self.sync_task.as_mut().unwrap().await } => {
                        let outcome = outcome.unwrap_or(SyncTaskOutcome::Panicked);
                        self.sync_task = None;
                        self.handle_sync_task_ended(outcome).await;
                    }
                    msg = self.command_rx.recv() => match msg {
                        None | Some(SyncMessage::Shutdown) => {
                            self.do_stop(None).await;
                            break;
                        }
                        Some(SyncMessage::Command(command)) => self.handle_command(command).await,
                        Some(SyncMessage::RetryFirstSync { request_id }) => self.retry_first_sync(request_id).await,
                        #[cfg(any(test, feature = "test-hooks"))]
                        Some(SyncMessage::SyncOnceForQa { request_id }) => self.handle_sync_once(request_id).await,
                    },
                    control = self.control_rx.recv() => {
                        if let Some(control) = control {
                            self.handle_control(control).await;
                        }
                    }
                }
            } else {
                match self.command_rx.recv().await {
                    None | Some(SyncMessage::Shutdown) => break,
                    Some(SyncMessage::Command(command)) => self.handle_command(command).await,
                    Some(SyncMessage::RetryFirstSync { request_id }) => {
                        self.retry_first_sync(request_id).await
                    }
                    #[cfg(any(test, feature = "test-hooks"))]
                    Some(SyncMessage::SyncOnceForQa { request_id }) => {
                        self.handle_sync_once(request_id).await
                    }
                }
            }
        }
        if self.sync_task.is_some() {
            self.do_stop(None).await;
        }
    }

    async fn handle_control(&mut self, control: SyncActorControl) {
        match control {
            SyncActorControl::FirstResponseCommitted { run_generation }
                if accepts_control(
                    self.lifecycle,
                    self.run_generation,
                    run_generation,
                    &[SyncLifecycle::Starting, SyncLifecycle::Reconnecting],
                ) =>
            {
                self.lifecycle = SyncLifecycle::Running;
            }
            SyncActorControl::Reconnecting {
                run_generation,
                reason,
            } if accepts_control(
                self.lifecycle,
                self.run_generation,
                run_generation,
                &[SyncLifecycle::Starting, SyncLifecycle::Running],
            ) =>
            {
                self.lifecycle = SyncLifecycle::Reconnecting;
                self.emit(CoreEvent::Sync(SyncEvent::Reconnecting));
                self.project_sync_status(SyncLifecycleStatus::Reconnecting {
                    reason: reason.to_owned(),
                })
                .await;
            }
            SyncActorControl::Stalled { run_generation }
                if accepts_control(
                    self.lifecycle,
                    self.run_generation,
                    run_generation,
                    &[
                        SyncLifecycle::Starting,
                        SyncLifecycle::Running,
                        SyncLifecycle::Reconnecting,
                    ],
                ) =>
            {
                if self.lifecycle != SyncLifecycle::Reconnecting {
                    self.lifecycle = SyncLifecycle::Reconnecting;
                    self.emit(CoreEvent::Sync(SyncEvent::Reconnecting));
                }
                self.project_sync_status(SyncLifecycleStatus::Reconnecting {
                    reason: koushi_state::SYNC_REASON_STALLED.to_owned(),
                })
                .await;
            }
            SyncActorControl::Recovered { run_generation }
                if accepts_control(
                    self.lifecycle,
                    self.run_generation,
                    run_generation,
                    &[SyncLifecycle::Reconnecting],
                ) =>
            {
                self.lifecycle = SyncLifecycle::Running;
                self.emit(CoreEvent::Sync(SyncEvent::Running));
                self.project_sync_status(SyncLifecycleStatus::Running).await;
            }
            _ => {}
        }
    }

    async fn handle_sync_task_ended(&mut self, outcome: SyncTaskOutcome) {
        let run_generation = self.run_generation;
        notify_room_runtime_stopped(self.room_tx.clone(), run_generation).await;
        self.cleanup_runtime().await;
        match outcome {
            SyncTaskOutcome::Stopped => {}
            SyncTaskOutcome::Failed {
                kind,
                ever_connected,
            } => {
                trace_sync!(
                    self.diagnostics.owner(),
                    "task_ended",
                    [
                        DiagnosticField::token("outcome", "failed"),
                        DiagnosticField::token("kind", sync_failure_kind_label(kind)),
                        DiagnosticField::boolean("ever_connected", ever_connected),
                    ],
                    "outcome=failed kind={} ever_connected={}",
                    sync_failure_kind_label(kind),
                    ever_connected
                );
                self.fail(kind).await;
            }
            SyncTaskOutcome::CredentialsRejected { soft_logout } => {
                trace_sync!(
                    self.diagnostics.owner(),
                    "task_ended",
                    [
                        DiagnosticField::token("outcome", "credentials_rejected"),
                        DiagnosticField::boolean("soft_logout", soft_logout),
                        DiagnosticField::count("backend_generation", run_generation),
                    ],
                    "outcome=credentials_rejected soft_logout={} backend_generation={}",
                    soft_logout,
                    run_generation
                );
                self.fail(SyncFailureKind::Auth).await;
                self.report_credentials_rejected(soft_logout);
            }
            SyncTaskOutcome::Panicked => self.fail(SyncFailureKind::Internal).await,
        }
    }

    /// Hand a confirmed rejection to the account actor. The message names the
    /// exact session this actor was built for, so it cannot lock a replacement
    /// session or another account; the account actor drops it when that
    /// session is no longer current, which also deduplicates it against the
    /// SDK's own `SessionChange::UnknownToken` in either order.
    ///
    /// The send is detached: the account actor may be the one waiting for
    /// this actor to stop, and a full mailbox must not hold that stop.
    fn report_credentials_rejected(&self, soft_logout: bool) {
        let Some(account_tx) = self.account_tx.clone() else {
            return;
        };
        let session = Arc::downgrade(&self.session);
        executor::spawn(async move {
            let _ = account_tx
                .send(crate::account::AccountMessage::SyncCredentialsRejected {
                    session,
                    soft_logout,
                })
                .await;
        });
    }

    async fn fail(&mut self, kind: SyncFailureKind) {
        self.lifecycle = SyncLifecycle::Failed;
        self.emit(CoreEvent::Sync(SyncEvent::Failed));
        self.project_sync_status(SyncLifecycleStatus::Failed {
            reason: sync_failure_kind_label(kind).to_owned(),
        })
        .await;
    }

    async fn handle_command(&mut self, command: SyncCommand) {
        let (kind, request_id) = sync_command_trace_parts(&command);
        trace_sync!(
            self.diagnostics.owner(),
            "command",
            [
                DiagnosticField::token("kind", kind),
                DiagnosticField::request_id(
                    "request_id",
                    request_id.connection_id.0,
                    request_id.sequence,
                ),
                DiagnosticField::token("lifecycle", sync_lifecycle_label(self.lifecycle)),
            ],
            "kind={} lifecycle={}",
            kind,
            sync_lifecycle_label(self.lifecycle)
        );
        match command {
            SyncCommand::Start { request_id } => self.handle_start(request_id).await,
            SyncCommand::Stop { request_id } => self.do_stop(Some(request_id)).await,
            SyncCommand::Restart { request_id } => {
                self.do_stop(None).await;
                self.handle_start(request_id).await;
            }
        }
    }

    async fn retry_first_sync(&mut self, request_id: RequestId) {
        if self.lifecycle == SyncLifecycle::Starting {
            // Joining the old observer fences its direct status projections;
            // queued controls are rejected by the replacement run_generation.
            self.do_stop(None).await;
        }
        self.handle_start(request_id).await;
    }

    async fn handle_start(&mut self, request_id: RequestId) {
        if matches!(
            self.lifecycle,
            SyncLifecycle::Starting | SyncLifecycle::Running | SyncLifecycle::Reconnecting
        ) {
            self.emit(CoreEvent::Sync(SyncEvent::Started {
                request_id: Some(request_id),
            }));
            if self.lifecycle == SyncLifecycle::Running {
                self.project_sync_status(SyncLifecycleStatus::Running).await;
                self.emit(CoreEvent::Sync(SyncEvent::Running));
            }
            return;
        }

        self.lifecycle = SyncLifecycle::Starting;
        self.active_start_request_id = Some(request_id);
        self.project_sync_status(SyncLifecycleStatus::Starting)
            .await;
        self.emit(CoreEvent::Sync(SyncEvent::Started {
            request_id: Some(request_id),
        }));

        if self.start_sync_service().await.is_err() {
            self.diagnostics.failed(SlidingSyncFailureDiagnostic {
                origin: SlidingSyncFailureOrigin::Supervisor,
                kind: SlidingSyncFailureKind::Internal,
                stage: SlidingSyncFailureStage::Supervisor,
                ..SlidingSyncFailureDiagnostic::default()
            });
            self.fail(SyncFailureKind::Internal).await;
        }
    }

    async fn start_sync_service(&mut self) -> Result<(), ()> {
        let client = self.session.client();
        self.diagnostics
            .runtime_profile(match client.sliding_sync_version() {
                matrix_sdk::sliding_sync::Version::None => SlidingSyncSdkVersion::None,
                matrix_sdk::sliding_sync::Version::Unstable
                | matrix_sdk::sliding_sync::Version::Stable => SlidingSyncSdkVersion::Native,
            });
        self.ignored_user_list_forwarder = Some(IgnoredUserListForwarder::register(
            &client,
            self.action_tx.clone(),
            self.timeline_tx.clone(),
        ));
        if let Some(intake) = &self.mention_intake {
            self.mention_handlers = intake.register(&client);
        }
        self.run_generation = self.run_generation.wrapping_add(1).max(1);
        let run_generation = self.run_generation;
        // #1755: the run generation's observation epoch, shared with the
        // watchdog so `elapsed_ms` spans the whole generation.
        let run_started_at = Instant::now();

        let service = match matrix_sdk_ui::sync_service::SyncService::builder(client.clone())
            .with_offline_mode()
            .with_encryption_sync_permit(self.encryption_sync_permit.clone())
            .build()
            .await
        {
            Ok(service) => service,
            Err(_) => {
                record(DiagnosticEvent::new(
                    DiagnosticLevel::Error,
                    "core.sync",
                    "service_build_failed",
                ));
                self.shutdown_ignored_user_list_forwarder().await;
                return Err(());
            }
        };
        let service = Arc::new(service);
        let room_list_service = service.room_list_service();
        let state_sub = service.state();
        let committed_all_rooms_response = room_list_service.committed_all_rooms_response();
        let observer_stop = Arc::new(SyncObserverStop::default());
        let task = executor::spawn(observe_sync_service(
            service.clone(),
            observer_stop.clone(),
            state_sub,
            committed_all_rooms_response,
            client.subscribe_to_encryption_sync_readiness(),
            self.event_tx.clone(),
            self.action_tx.clone(),
            self.sync_generation.clone(),
            self.session.clone(),
            self.room_tx.clone(),
            self.timeline_tx.clone(),
            room_list_service,
            self.control_tx.clone(),
            run_generation,
            run_started_at,
            self.diagnostics.clone(),
        ));

        self.diagnostics.sync_started(run_generation);
        service.start().await;
        self.sync_service = Some(service);
        self.sync_observer_stop = Some(observer_stop);
        self.sync_task = Some(task);
        Ok(())
    }

    async fn cleanup_runtime(&mut self) {
        if let Some(stop) = self.sync_observer_stop.take() {
            stop.request();
        }
        if let Some(service) = self.sync_service.take() {
            let _ = executor::timeout(SYNC_SERVICE_STOP_TIMEOUT, service.stop()).await;
        }
        self.shutdown_ignored_user_list_forwarder().await;
        self.active_start_request_id = None;
    }

    async fn do_stop(&mut self, request_id: Option<RequestId>) {
        let run_generation = self.run_generation;
        let service = self.sync_service.take();
        if let Some(stop) = self.sync_observer_stop.take() {
            stop.request();
        }
        // Join the observer before the final SDK stop. If a recoverable
        // Terminated observation was already in its backoff/start path, this
        // barrier lets that path finish first and the final stop still wins.
        if let Some(mut task) = self.sync_task.take()
            && executor::timeout(SYNC_ACTOR_SHUTDOWN_JOIN_TIMEOUT, &mut task)
                .await
                .is_err()
        {
            task.abort();
            let _ = task.await;
        }
        if let Some(service) = service {
            let _ = executor::timeout(SYNC_SERVICE_STOP_TIMEOUT, service.stop()).await;
        }
        self.shutdown_ignored_user_list_forwarder().await;
        stop_room_observation(self.room_tx.clone(), run_generation).await;
        self.active_start_request_id = None;
        self.lifecycle = SyncLifecycle::Stopped;
        self.diagnostics.stopped();
        self.emit(CoreEvent::Sync(SyncEvent::Stopped { request_id }));
        self.project_sync_status(SyncLifecycleStatus::Stopped).await;
    }

    #[cfg(any(test, feature = "test-hooks"))]
    async fn handle_sync_once(&self, request_id: RequestId) {
        if !sync_once_admitted(
            self.lifecycle,
            self.sync_task.is_some(),
            self.sync_service.is_some(),
        ) {
            self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::SyncFailed {
                    kind: SyncFailureKind::Internal,
                },
            });
            return;
        }
        match koushi_sdk::sync_once(&self.session).await {
            Ok(()) => self.emit(CoreEvent::Sync(SyncEvent::Stopped {
                request_id: Some(request_id),
            })),
            Err(_) => self.emit(CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::SyncFailed {
                    kind: SyncFailureKind::Http,
                },
            }),
        }
    }

    fn emit(&self, event: CoreEvent) {
        let _ = self.event_tx.send(event);
    }

    async fn shutdown_ignored_user_list_forwarder(&mut self) {
        let client = self.session.client();
        for handler in self.mention_handlers.drain(..) {
            client.remove_event_handler(handler);
        }
        if let Some(forwarder) = self.ignored_user_list_forwarder.take() {
            forwarder.shutdown(&self.session.client()).await;
        }
    }

    async fn project_sync_status(&self, status: SyncLifecycleStatus) {
        let _ = send_sync_status(
            &self.action_tx,
            &self.sync_generation,
            self.diagnostics.owner(),
            status,
        )
        .await;
    }
}

/// Account-data handler for `m.ignored_user_list`. The handler only records the
/// latest set; one owned task forwards it with reliable sends to the AppActor
/// and the timeline manager, so a full mailbox delays the update instead of
/// dropping it and a newer set supersedes one still waiting for capacity.
struct IgnoredUserListForwarder {
    handler: matrix_sdk::event_handler::EventHandlerHandle,
    task: executor::JoinHandle<()>,
}

impl IgnoredUserListForwarder {
    fn register(
        client: &matrix_sdk::Client,
        action_tx: mpsc::Sender<Vec<AppAction>>,
        timeline_tx: mpsc::Sender<crate::timeline::TimelineMessage>,
    ) -> Self {
        use matrix_sdk::ruma::events::{
            GlobalAccountDataEvent, ignored_user_list::IgnoredUserListEventContent,
        };

        let (latest_tx, latest_rx) = watch::channel(BTreeSet::new());
        let task = executor::spawn(forward_ignored_user_lists(
            latest_rx,
            action_tx,
            timeline_tx,
        ));
        // The closure owns the only sender: removing the handler closes the
        // channel, and the task forwards any unseen set before it exits.
        let handler = client.add_event_handler(
            move |ev: GlobalAccountDataEvent<IgnoredUserListEventContent>| {
                latest_tx.send_replace(
                    ev.content
                        .ignored_users
                        .keys()
                        .map(ToString::to_string)
                        .collect(),
                );
                async {}
            },
        );
        Self { handler, task }
    }

    async fn shutdown(mut self, client: &matrix_sdk::Client) {
        client.remove_event_handler(self.handler.clone());
        if executor::timeout(IGNORED_USER_LIST_DRAIN_TIMEOUT, &mut self.task)
            .await
            .is_err()
        {
            self.task.abort();
            let _ = (&mut self.task).await;
        }
    }
}

impl Drop for IgnoredUserListForwarder {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn forward_ignored_user_lists(
    mut latest_rx: watch::Receiver<BTreeSet<String>>,
    action_tx: mpsc::Sender<Vec<AppAction>>,
    timeline_tx: mpsc::Sender<crate::timeline::TimelineMessage>,
) {
    while latest_rx.changed().await.is_ok() {
        let user_ids = latest_rx.borrow_and_update().clone();
        if action_tx
            .send(vec![AppAction::IgnoredUsersLoaded {
                user_ids: user_ids.clone(),
            }])
            .await
            .is_err()
            || timeline_tx
                .send(crate::timeline::TimelineMessage::IgnoredUsersUpdated { user_ids })
                .await
                .is_err()
        {
            break;
        }
    }
}

async fn start_room_observation(
    session: Arc<MatrixClientSession>,
    room_tx: mpsc::Sender<RoomMessage>,
    room_list_service: Arc<matrix_sdk_ui::room_list_service::RoomListService>,
    run_generation: u64,
) -> bool {
    room_tx
        .send(RoomMessage::SyncStarted {
            session,
            room_list_service,
            source: RoomListSource::Live,
            backend_generation: run_generation,
        })
        .await
        .is_ok()
}

async fn start_timeline_observation(
    timeline_tx: &mpsc::Sender<crate::timeline::TimelineMessage>,
    room_list_service: Arc<matrix_sdk_ui::room_list_service::RoomListService>,
    core_generation: u64,
) {
    let _ = timeline_tx
        .send(crate::timeline::TimelineMessage::SyncStarted {
            room_list_service,
            core_generation,
        })
        .await;
}

#[cfg(any(test, feature = "test-hooks"))]
pub(crate) async fn room_subscription_residency_start_order_for_testing(
    session: Arc<MatrixClientSession>,
    service: Arc<RoomListService>,
) -> bool {
    let (timeline_tx, mut timeline_rx) = mpsc::channel(1);
    let (room_tx, mut room_rx) = mpsc::channel(1);

    start_timeline_observation(&timeline_tx, service.clone(), 1).await;
    let Some(crate::timeline::TimelineMessage::SyncStarted {
        room_list_service,
        core_generation,
    }) = timeline_rx.recv().await
    else {
        return false;
    };
    if core_generation != 1 || !Arc::ptr_eq(&room_list_service, &service) {
        return false;
    }

    if !start_room_observation(session.clone(), room_tx, service.clone(), 1).await {
        return false;
    }
    matches!(
        room_rx.recv().await,
        Some(RoomMessage::SyncStarted {
            session: observed_session,
            room_list_service: observed_service,
            source: RoomListSource::Live,
            backend_generation: 1,
        }) if Arc::ptr_eq(&observed_session, &session)
            && Arc::ptr_eq(&observed_service, &service)
    )
}

async fn forward_latest_timeline_response_commit(
    timeline_tx: &mpsc::Sender<crate::timeline::TimelineMessage>,
    core_generation: u64,
    response_sequence: u64,
) -> bool {
    timeline_tx
        .send(
            crate::timeline::TimelineMessage::AllRoomsResponseCommitted {
                core_generation,
                response_sequence,
            },
        )
        .await
        .is_ok()
}

async fn reconcile_committed_room_list(
    room_tx: &mpsc::Sender<RoomMessage>,
    owner: SyncDiagnosticsOwner,
    run_generation: u64,
    response_sequence: u64,
) -> RoomListReconcileResult {
    // #1634 test hook: one account runtime can hold this round trip open, so a
    // test can prove that a committed response alone closes the sync lifecycle
    // instead of relying on the SDK race that produced the nightly stall.
    #[cfg(any(test, feature = "test-hooks"))]
    crate::sync_test_support::wait_for_held_live_room_list_reconcile(owner).await;

    let started_at = Instant::now();
    let (ack_tx, mut ack_rx) = oneshot::channel();
    if room_tx
        .send(RoomMessage::ReconcileCommittedRange {
            source: RoomListSource::Live,
            backend_generation: run_generation,
            response_sequence,
            ack: ack_tx,
        })
        .await
        .is_err()
    {
        record_room_list_reconcile_diagnostic(
            owner,
            RoomListReconcileDiagnosticOutcome::SendClosed,
            started_at.elapsed(),
            run_generation,
            response_sequence,
        );
        return RoomListReconcileResult::Failed;
    }
    // A slow live projection is not a failed sync owner. Keep the same receiver
    // after the diagnostic threshold; the observer polls this future alongside
    // SDK lifecycle and stop signals, so waiting never blocks supervision.
    let ack = match executor::timeout(ROOM_OBSERVATION_ACK_TIMEOUT, &mut ack_rx).await {
        Ok(result) => result,
        Err(_) => {
            record_room_list_reconcile_diagnostic(
                owner,
                RoomListReconcileDiagnosticOutcome::Timeout,
                started_at.elapsed(),
                run_generation,
                response_sequence,
            );
            ack_rx.await
        }
    };
    match ack {
        Ok(ack) => {
            // #1634: a stale-generation answer is a named cause, not an
            // anonymous invalid ack; its outcome for the waiter stays `Failed`.
            let stale_generation = matches!(ack, RoomListReconcileAck::StaleGeneration { .. });
            let result = classify_room_list_reconcile_ack(run_generation, response_sequence, ack);
            record_room_list_reconcile_diagnostic(
                owner,
                if stale_generation {
                    RoomListReconcileDiagnosticOutcome::StaleGeneration
                } else if result == RoomListReconcileResult::Failed {
                    RoomListReconcileDiagnosticOutcome::InvalidAck
                } else {
                    RoomListReconcileDiagnosticOutcome::Received
                },
                started_at.elapsed(),
                run_generation,
                response_sequence,
            );
            result
        }
        Err(_) => {
            record_room_list_reconcile_diagnostic(
                owner,
                RoomListReconcileDiagnosticOutcome::AckClosed,
                started_at.elapsed(),
                run_generation,
                response_sequence,
            );
            RoomListReconcileResult::Failed
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RoomListReconcileDiagnosticOutcome {
    Received,
    SendClosed,
    Timeout,
    AckClosed,
    InvalidAck,
    StaleGeneration,
}

fn room_list_reconcile_diagnostic_outcome_token(
    outcome: RoomListReconcileDiagnosticOutcome,
) -> &'static str {
    match outcome {
        RoomListReconcileDiagnosticOutcome::Received => "received",
        RoomListReconcileDiagnosticOutcome::SendClosed => "send_closed",
        RoomListReconcileDiagnosticOutcome::Timeout => "timeout",
        RoomListReconcileDiagnosticOutcome::AckClosed => "ack_closed",
        RoomListReconcileDiagnosticOutcome::InvalidAck => "invalid_ack",
        RoomListReconcileDiagnosticOutcome::StaleGeneration => "stale_generation",
    }
}

fn room_list_reconcile_diagnostic_event(
    outcome: RoomListReconcileDiagnosticOutcome,
    elapsed_ms: u128,
) -> DiagnosticEvent {
    DiagnosticEvent::new(
        if outcome == RoomListReconcileDiagnosticOutcome::Received {
            DiagnosticLevel::Debug
        } else {
            DiagnosticLevel::Warn
        },
        "core.sync",
        "room_list_reconcile_wait",
    )
    .field(DiagnosticField::token(
        "outcome",
        room_list_reconcile_diagnostic_outcome_token(outcome),
    ))
    .field(DiagnosticField::milliseconds("elapsed_ms", elapsed_ms))
}

fn record_room_list_reconcile_diagnostic(
    owner: SyncDiagnosticsOwner,
    outcome: RoomListReconcileDiagnosticOutcome,
    elapsed: Duration,
    run_generation: u64,
    response_sequence: u64,
) {
    record(
        room_list_reconcile_diagnostic_event(outcome, elapsed.as_millis())
            .field(DiagnosticField::count("sync_owner", owner.get()))
            .field(DiagnosticField::count("backend_generation", run_generation))
            .field(DiagnosticField::count(
                "response_sequence",
                response_sequence,
            )),
    );
}

fn classify_room_list_reconcile_ack(
    run_generation: u64,
    requested_sequence: u64,
    ack: RoomListReconcileAck,
) -> RoomListReconcileResult {
    match ack {
        RoomListReconcileAck::Projected {
            backend_generation,
            room_generation,
            response_sequence: acknowledged_sequence,
        } if backend_generation == run_generation
            && room_generation > 0
            && acknowledged_sequence >= requested_sequence =>
        {
            RoomListReconcileResult::Projected {
                response_sequence: acknowledged_sequence,
            }
        }
        RoomListReconcileAck::Reconciled {
            backend_generation,
            room_generation,
            response_sequence: acknowledged_sequence,
        } if backend_generation == run_generation
            && room_generation > 0
            && acknowledged_sequence >= requested_sequence =>
        {
            RoomListReconcileResult::Reconciled {
                response_sequence: acknowledged_sequence,
            }
        }
        RoomListReconcileAck::Superseded {
            backend_generation,
            room_generation,
            response_sequence: acknowledged_sequence,
        } if backend_generation == run_generation
            && room_generation > 0
            && acknowledged_sequence > requested_sequence =>
        {
            RoomListReconcileResult::Superseded {
                response_sequence: acknowledged_sequence,
            }
        }
        // #1634: the actor no longer owns this request; the waiter keeps its
        // existing `Failed` outcome and the record names the cause.
        RoomListReconcileAck::StaleGeneration { .. } => RoomListReconcileResult::Failed,
        _ => RoomListReconcileResult::Failed,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RoomListReconcileResult {
    Projected { response_sequence: u64 },
    Reconciled { response_sequence: u64 },
    Superseded { response_sequence: u64 },
    Failed,
}

async fn stop_room_observation(room_tx: mpsc::Sender<RoomMessage>, run_generation: u64) {
    let (ack_tx, ack_rx) = oneshot::channel();
    if room_tx
        .send(RoomMessage::StopSyncObservation {
            backend_generation: run_generation,
            ack: ack_tx,
        })
        .await
        .is_ok()
    {
        let _ = executor::timeout(ROOM_OBSERVATION_ACK_TIMEOUT, ack_rx).await;
    }
}

async fn notify_room_runtime_stopped(room_tx: mpsc::Sender<RoomMessage>, run_generation: u64) {
    let _ = room_tx
        .send(RoomMessage::BackendSyncStopped {
            source: RoomListSource::Live,
            backend_generation: run_generation,
        })
        .await;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ReplacementRecoveryProof {
    started: std::time::Instant,
    lost_encryption_generation: u64,
    replacement_encryption_generation: Option<u64>,
    room_response_baseline: u64,
    latest_room_response_sequence: u64,
    room_response_committed: bool,
    encryption_response_committed: bool,
}

impl ReplacementRecoveryProof {
    fn new(lost_encryption_generation: u64, room_response_baseline: u64) -> Self {
        Self {
            started: std::time::Instant::now(),
            lost_encryption_generation,
            replacement_encryption_generation: None,
            room_response_baseline,
            latest_room_response_sequence: room_response_baseline,
            room_response_committed: false,
            encryption_response_committed: false,
        }
    }

    fn observe_encryption(
        &mut self,
        snapshot: matrix_sdk::encryption::EncryptionSyncReadinessSnapshot,
    ) -> bool {
        if snapshot.generation <= self.lost_encryption_generation {
            return false;
        }
        match self.replacement_encryption_generation {
            None => self.replacement_encryption_generation = Some(snapshot.generation),
            Some(current) if current != snapshot.generation => {
                self.replacement_encryption_generation = Some(snapshot.generation);
                self.room_response_baseline = self.latest_room_response_sequence;
                self.room_response_committed = false;
                self.encryption_response_committed = false;
            }
            Some(_) => {}
        }
        self.encryption_response_committed =
            snapshot.state == matrix_sdk::encryption::EncryptionSyncReadinessState::Received;
        self.ready()
    }

    fn observe_room_response(&mut self, sequence: u64) -> bool {
        self.latest_room_response_sequence = self.latest_room_response_sequence.max(sequence);
        self.room_response_committed = sequence > self.room_response_baseline;
        self.ready()
    }

    fn ready(self) -> bool {
        self.replacement_encryption_generation.is_some()
            && self.room_response_committed
            && self.encryption_response_committed
    }
}

/// #1755: the last first-response step one run generation completed.
///
/// The phases name only what the actor can observe. The list stops at
/// `EncryptionSyncRequested` because the SDK exposes no per-request observable
/// for the `room-list` connection: `SyncService`/`RoomListService` states only
/// advance after a committed response, so a request count (`attempt`) or a
/// `request_issued` phase cannot be reported without guessing.
///
/// Transitions, each advanced once and never moved back:
///
/// - `SyncStarted`: this generation's observer starts, i.e. the actor admitted
///   the generation, built the SDK service and bound the room/timeline
///   observers; `SyncService::start` follows immediately.
/// - `SyncRunning`: `SyncService::State::Running` was published, i.e. the SDK
///   supervisor actually started this generation's sync loop. Before it, the
///   run has asked the homeserver for nothing.
/// - `EncryptionSyncRequested`: the encryption sync stream for a new generation
///   started (its readiness snapshot moved to `Pending`). `Pending` is set at the
///   head of that stream, before the cross-process lock is acquired and the first
///   request is polled (`matrix-sdk-ui/src/encryption_sync_service.rs`), so this
///   is **not** proof that a request was sent: a lock wait holds here. It is still
///   the only request-adjacent evidence available, and it is session-level, so it
///   says nothing about the `room-list` connection.
///
/// A reader therefore separates "nothing beyond starting" (`sync_started`,
/// `sync_running`) from "the encryption sync generation began and still no
/// committed answer" (`encryption_sync_requested`), which is the closest
/// available stand-in for the `issued` split #1755 asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum FirstResponsePhase {
    SyncStarted,
    SyncRunning,
    EncryptionSyncRequested,
}

impl FirstResponsePhase {
    fn token(self) -> &'static str {
        match self {
            Self::SyncStarted => "sync_started",
            Self::SyncRunning => "sync_running",
            Self::EncryptionSyncRequested => "encryption_sync_requested",
        }
    }
}

/// #1755: exactly one first-response watchdog per run generation.
///
/// It is instrumentation only: waiting for the first committed response keeps
/// its behaviour, no retry policy changes, and the record never reaches the
/// user as a failure.
struct FirstResponseWatchdog {
    started_at: Instant,
    phase: FirstResponsePhase,
    window: Duration,
    deadline: Option<Instant>,
    stalled: bool,
    committed: bool,
}

impl FirstResponseWatchdog {
    fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            phase: FirstResponsePhase::SyncStarted,
            window: FIRST_RESPONSE_STALL_FIRST_WINDOW,
            deadline: Some(started_at + FIRST_RESPONSE_STALL_FIRST_WINDOW),
            stalled: false,
            committed: false,
        }
    }

    fn advance(&mut self, phase: FirstResponsePhase) {
        self.phase = self.phase.max(phase);
    }

    /// `None` once a committed response arrived: nothing left to watch.
    fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// One bounded record per window, then the next window doubles.
    fn window_elapsed(&mut self, run_generation: u64) {
        if self.committed {
            return;
        }
        self.stalled = true;
        record(first_response_diagnostic_event(
            "first_response_stalled",
            DiagnosticLevel::Warn,
            self.phase,
            self.started_at.elapsed(),
            run_generation,
        ));
        self.window = next_first_response_stall_window(self.window);
        self.deadline = Some(Instant::now() + self.window);
    }

    /// A committed response closes a reported stall exactly once. A run that
    /// ends without one keeps its last stall record and pairs it with the
    /// existing lifecycle records instead of a clear.
    fn response_committed(&mut self, run_generation: u64) {
        if self.committed {
            return;
        }
        self.committed = true;
        self.deadline = None;
        if self.stalled {
            record(first_response_diagnostic_event(
                "first_response_stalled_cleared",
                DiagnosticLevel::Debug,
                self.phase,
                self.started_at.elapsed(),
                run_generation,
            ));
        }
    }
}

/// Doubling backoff for the repeated stall record, capped so an idle stall
/// cannot flood the detail ring.
fn next_first_response_stall_window(window: Duration) -> Duration {
    (window * 2).min(FIRST_RESPONSE_STALL_MAX_WINDOW)
}

fn first_response_diagnostic_event(
    stage: &'static str,
    level: DiagnosticLevel,
    phase: FirstResponsePhase,
    elapsed: Duration,
    run_generation: u64,
) -> DiagnosticEvent {
    DiagnosticEvent::new(level, "core.sync", stage)
        .field(DiagnosticField::token("phase", phase.token()))
        .field(DiagnosticField::milliseconds(
            "elapsed_ms",
            elapsed.as_millis(),
        ))
        .field(DiagnosticField::count("generation", run_generation))
}

mod failure_variant;
use failure_variant::{event_cache_error_variant, sdk_error_variant};

mod error_recovery;
use error_recovery::{
    RecoveryDecision, SessionProbe, classify_session_probe, classify_sync_error,
    decide_error_recovery,
};

mod restart_budget;
use restart_budget::{RestartBudget, StalledRestart, decide_stalled_restart, stalled_failure_kind};

/// Pause before the replacement of a worker that ended without an error.
const TERMINATED_RESTART_PAUSE: Duration = Duration::from_millis(250);

/// #2894: pause between two `/versions` checks that failed, as in the SDK's
/// own offline mode. Each check already retries with a backoff.
const SERVER_CHECK_RETRY_PAUSE: Duration = Duration::from_secs(1);

/// #2894: wait until the server answers `/versions`, like the SDK's offline
/// mode, which the observer has stopped. `false` when the run is stopped.
async fn wait_until_server_answers(
    client: &matrix_sdk::Client,
    observer_stop: &SyncObserverStop,
) -> bool {
    let answered = async {
        loop {
            let config = matrix_sdk::config::RequestConfig::default()
                .retry_limit(5)
                .skip_auth();
            if client.fetch_server_versions(Some(config)).await.is_ok() {
                return;
            }
            executor::sleep(SERVER_CHECK_RETRY_PAUSE).await;
        }
    };
    if observer_stop.is_requested() {
        return false;
    }
    tokio::select! {
        biased;
        _ = observer_stop.notify.notified() => false,
        () = answered => !observer_stop.is_requested(),
    }
}

/// One record per failure without progress, with fixed tokens and counts only.
fn record_stalled_restart(
    owner: SyncDiagnosticsOwner,
    run_generation: u64,
    origin: SlidingSyncFailureOrigin,
    failures: u32,
    decision: StalledRestart,
) {
    let origin = match origin {
        SlidingSyncFailureOrigin::None => "none",
        SlidingSyncFailureOrigin::RoomList => "room_list",
        SlidingSyncFailureOrigin::Encryption => "encryption",
        SlidingSyncFailureOrigin::Supervisor => "supervisor",
    };
    trace_sync!(
        owner,
        "stalled_restart",
        [
            DiagnosticField::count("backend_generation", run_generation),
            DiagnosticField::token("origin", origin),
            DiagnosticField::count("failures_without_progress", u64::from(failures)),
            DiagnosticField::token("decision", decision.token()),
            DiagnosticField::milliseconds("pause_ms", decision.pause().as_millis()),
        ],
        "backend_generation={} origin={} failures_without_progress={} decision={} pause_ms={}",
        run_generation,
        origin,
        failures,
        decision.token(),
        decision.pause().as_millis()
    );
}

/// #2569: bound on the independent session probe. A probe that does not answer
/// proves nothing, so it counts as `Unavailable`.
const SESSION_PROBE_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether the sync error carries a soft-logout rejection.
fn sync_service_error_soft_logout(error: &matrix_sdk_ui::sync_service::Error) -> bool {
    use matrix_sdk::ruma::api::error::ErrorKind;
    use matrix_sdk_ui::{encryption_sync_service, room_list_service, sync_service};

    let (sync_service::Error::RoomList(room_list_service::Error::SlidingSync(error))
    | sync_service::Error::EncryptionSync(encryption_sync_service::Error::SlidingSync(error))) =
        error
    else {
        return false;
    };
    matches!(
        error.client_api_error_kind(),
        Some(ErrorKind::UnknownToken(data)) if data.soft_logout
    )
}

/// Probe the session with an authenticated request outside both sync
/// connections. Cancelled by the observer's stop signal.
async fn probe_session(
    session: &MatrixClientSession,
    observer_stop: &SyncObserverStop,
) -> Option<SessionProbe> {
    if observer_stop.is_requested() {
        return None;
    }
    let client = session.client();
    tokio::select! {
        biased;
        _ = observer_stop.notify.notified() => None,
        result = executor::timeout(SESSION_PROBE_TIMEOUT, client.whoami()) => {
            if observer_stop.is_requested() {
                return None;
            }
            Some(match result {
                Ok(result) => classify_session_probe(&result),
                Err(_) => SessionProbe::Unavailable,
            })
        }
    }
}

fn record_error_recovery(
    owner: SyncDiagnosticsOwner,
    run_generation: u64,
    class: error_recovery::SyncErrorClass,
    probe: Option<SessionProbe>,
    decision: RecoveryDecision,
    attempts_used: u32,
) {
    let probe = probe.map_or("none", SessionProbe::token);
    trace_sync!(
        owner,
        "error_recovery",
        [
            DiagnosticField::count("backend_generation", run_generation),
            DiagnosticField::token("error_class", class.token()),
            DiagnosticField::token("session_probe", probe),
            DiagnosticField::token("decision", decision.token()),
            DiagnosticField::count("attempts_used", u64::from(attempts_used)),
        ],
        "backend_generation={} error_class={} session_probe={} decision={} attempts_used={}",
        run_generation,
        class.token(),
        probe,
        decision.token(),
        attempts_used
    );
}

mod observer;
use observer::retire_room_recovery;
use observer::{
    PendingRoomReconciliation, SyncObserverSignal as Signal, next_sync_observer_signal,
};

#[expect(
    clippy::too_many_arguments,
    reason = "actor wiring: independent owned handles moved into one task"
)]
async fn observe_sync_service(
    sync_service: Arc<matrix_sdk_ui::sync_service::SyncService>,
    observer_stop: Arc<SyncObserverStop>,
    mut state_sub: eyeball::Subscriber<matrix_sdk_ui::sync_service::State>,
    mut committed_all_rooms_response: eyeball::Subscriber<
        matrix_sdk_ui::room_list_service::CommittedAllRoomsResponse,
    >,
    mut encryption_readiness: tokio::sync::watch::Receiver<
        matrix_sdk::encryption::EncryptionSyncReadinessSnapshot,
    >,
    event_tx: broadcast::Sender<CoreEvent>,
    action_tx: mpsc::Sender<Vec<AppAction>>,
    sync_generation: Arc<AtomicU64>,
    session: Arc<MatrixClientSession>,
    room_tx: mpsc::Sender<RoomMessage>,
    timeline_tx: mpsc::Sender<crate::timeline::TimelineMessage>,
    room_list_service: Arc<matrix_sdk_ui::room_list_service::RoomListService>,
    control_tx: mpsc::Sender<SyncActorControl>,
    run_generation: u64,
    run_started_at: Instant,
    diagnostics: SlidingSyncDiagnostics,
) -> SyncTaskOutcome {
    let mut first_response = FirstResponseWatchdog::new(run_started_at);
    let mut connected = false;
    let mut reconnecting = false;
    // #1634: whether this run's sync lifecycle has been closed by its own
    // evidence (a committed response). `connected` still tracks the room-list
    // side of the run and is set later, by the reconcile handoff.
    let mut running_projected = false;
    let mut replacement_recovery: Option<ReplacementRecoveryProof> = None;
    let mut last_committed_sequence = 0;
    let mut pending_state = Some(state_sub.get());
    let mut pending_commit = Some(committed_all_rooms_response.get());
    let mut pending_encryption = Some(*encryption_readiness.borrow_and_update());
    let mut last_encryption_started_generation = 0;
    let mut last_encryption_response_generation = 0;
    let mut pending_reconciliation: Option<PendingRoomReconciliation> = None;
    // #2569: supervised restarts after a terminal SDK `Error` since this run
    // last proved recovery.
    let mut error_recovery_attempts: u32 = 0;
    // #2894: failures without progress, and whether this loss was already
    // reported to the user as stalled.
    let mut restart_budget = RestartBudget::default();
    let mut stalled = false;
    // Whether the restart in progress waited for an answer of the server.
    let mut restart_after_answer = false;

    // #1737: bind the TimelineManager before the room observer (the existing
    // order), then start both immediately instead of waiting for the first
    // committed response. The SDK store already holds the restored cache, so a
    // trusted session can read it while this run's first response is pending;
    // the reconciliation fence keeps that projection provisional until the run
    // actually commits a response.
    start_timeline_observation(&timeline_tx, room_list_service.clone(), run_generation).await;
    if !start_room_observation(
        session.clone(),
        room_tx.clone(),
        room_list_service.clone(),
        run_generation,
    )
    .await
    {
        return internal_observer_failure_at(
            diagnostics.owner(),
            "room_observation_start_failed",
            connected,
        );
    }

    loop {
        if observer_stop.is_requested() {
            return SyncTaskOutcome::Stopped;
        }
        let signal = if let Some(state) = pending_state.take() {
            Some(Signal::State(state))
        } else if pending_reconciliation.is_none()
            && let Some(committed) = pending_commit.take()
        {
            Some(Signal::Committed(committed))
        } else if let Some(encryption) = pending_encryption.take() {
            Some(Signal::Encryption(encryption))
        } else {
            let waiting = next_sync_observer_signal(
                &observer_stop,
                &mut state_sub,
                &mut committed_all_rooms_response,
                &mut encryption_readiness,
                &mut pending_reconciliation,
            );
            // #1755: a stalled first response produces no SDK signal at all, so
            // the watchdog's deadline has to race the observer's own wait.
            match first_response.deadline() {
                Some(deadline) => tokio::select! {
                    signal = waiting => Some(signal),
                    () = executor::sleep(deadline.saturating_duration_since(Instant::now())) => {
                        None
                    }
                },
                None => Some(waiting.await),
            }
        };
        let Some(signal) = signal else {
            first_response.window_elapsed(run_generation);
            continue;
        };

        match signal {
            Signal::Committed(committed)
                if committed_response_is_handoff_evidence(
                    committed.pos_present(),
                    committed.sequence(),
                    last_committed_sequence,
                ) =>
            {
                last_committed_sequence = committed.sequence();
                first_response.response_committed(run_generation);
                trace_sync!(
                    diagnostics.owner(),
                    "committed_response",
                    [
                        DiagnosticField::count("sequence", committed.sequence()),
                        DiagnosticField::boolean(
                            "range_fully_loaded",
                            committed.range_fully_loaded()
                        ),
                        DiagnosticField::count(
                            "rooms_from_response",
                            committed.rooms_from_response_count() as u64,
                        ),
                        DiagnosticField::boolean("pos_present", committed.pos_present()),
                        DiagnosticField::count("backend_generation", run_generation),
                    ],
                    "sequence={} range_fully_loaded={} rooms_from_response={} pos_present={} \
                     backend_generation={}",
                    committed.sequence(),
                    committed.range_fully_loaded(),
                    committed.rooms_from_response_count(),
                    committed.pos_present(),
                    run_generation
                );
                // #1634: the run's own evidence closes the sync lifecycle. A
                // committed response for this run is proof that the sync service
                // is running, so `Running` is projected here and not after the
                // room-list reconcile: the reconcile is room-list authority, and
                // no await on this path may precede the projection.
                //
                // Order matters. The ring push and the broadcast are not awaits.
                // The status projection is the one send that must land first:
                // it is the value `AppState.sync` is derived from. The control
                // send follows it, because the sync actor's control loop may not
                // be draining (that is the state this change exists to survive)
                // and its channel holds four messages. `running_projected` is set
                // only when the projection was delivered, so a failed one is
                // retried on the next committed response instead of being lost.
                let owner = diagnostics.owner();
                let sequence = committed.sequence();
                // #2569: once a loss (terminal Error or Terminated) installed
                // a replacement proof, `Running` comes only from proof
                // completion (`Recovered`), never from this path: a loss
                // before the first committed response leaves
                // `running_projected` false, and a fresh room-list response
                // alone does not prove the replacement encryption connection.
                if !running_projected && replacement_recovery.is_none() {
                    record_handoff_step(owner, run_generation, "handoff", "entered", sequence);
                    let _ = event_tx.send(CoreEvent::Sync(SyncEvent::Running));
                    let projected = send_sync_status(
                        &action_tx,
                        &sync_generation,
                        owner,
                        SyncLifecycleStatus::Running,
                    )
                    .await;
                    let _ = control_tx
                        .send(SyncActorControl::FirstResponseCommitted { run_generation })
                        .await;
                    record_handoff_step(owner, run_generation, "handoff", "completed", sequence);
                    running_projected = projected;
                }
                // The first-response handoff is the only window whose awaits
                // can leave the room-list projection provisional while the
                // service commits, so it is the only window that records them.
                let handoff_open = !connected || reconnecting;
                if committed.rooms_from_response_count() > 0 {
                    if handoff_open {
                        record_handoff_step(owner, run_generation, "refresh", "entered", sequence);
                    }
                    let _ = room_tx
                        .send(RoomMessage::RefreshCommittedProjection {
                            source: RoomListSource::Live,
                            backend_generation: run_generation,
                        })
                        .await;
                    if handoff_open {
                        record_handoff_step(
                            owner,
                            run_generation,
                            "refresh",
                            "completed",
                            sequence,
                        );
                    }
                }
                if handoff_open {
                    record_handoff_step(owner, run_generation, "timeline", "entered", sequence);
                }
                if !forward_latest_timeline_response_commit(
                    &timeline_tx,
                    run_generation,
                    committed.sequence(),
                )
                .await
                {
                    trace_sync!(
                        owner,
                        "timeline_commit_forward_unavailable",
                        [
                            DiagnosticField::count("sequence", committed.sequence()),
                            DiagnosticField::boolean("connected", connected),
                        ],
                        "sequence={} connected={}",
                        committed.sequence(),
                        connected
                    );
                }
                if handoff_open {
                    record_handoff_step(owner, run_generation, "timeline", "completed", sequence);
                    record_handoff_step(owner, run_generation, "reconcile", "entered", sequence);
                    let room_tx = room_tx.clone();
                    pending_reconciliation = Some(Box::pin(async move {
                        (
                            sequence,
                            reconcile_committed_room_list(
                                &room_tx,
                                owner,
                                run_generation,
                                sequence,
                            )
                            .await,
                        )
                    }));
                } else {
                    diagnostics.response_committed(run_generation, committed.pos_present());
                }
            }
            Signal::Committed(_) => {}
            Signal::Reconciled(requested_sequence, result) => {
                pending_reconciliation = None;
                record_handoff_step(
                    diagnostics.owner(),
                    run_generation,
                    "reconcile",
                    "completed",
                    requested_sequence,
                );
                match result {
                    RoomListReconcileResult::Projected { response_sequence }
                    | RoomListReconcileResult::Reconciled { response_sequence } => {
                        last_committed_sequence = last_committed_sequence.max(response_sequence);
                    }
                    RoomListReconcileResult::Superseded { response_sequence } => {
                        last_committed_sequence = last_committed_sequence.max(response_sequence);
                        pending_commit = Some(committed_all_rooms_response.get());
                        continue;
                    }
                    RoomListReconcileResult::Failed => {
                        return internal_observer_failure_at(
                            diagnostics.owner(),
                            if connected {
                                "reconnect_room_reconcile_failed"
                            } else {
                                "initial_room_reconcile_failed"
                            },
                            connected,
                        );
                    }
                }
                let replacement_elapsed = replacement_recovery
                    .as_ref()
                    .map(|proof| proof.started.elapsed())
                    .unwrap_or_default();
                let replacement_ready = replacement_recovery
                    .as_mut()
                    .is_none_or(|proof| proof.observe_room_response(requested_sequence));
                if replacement_ready {
                    if connected && replacement_recovery.is_some() {
                        koushi_sdk::record_encryption_sync_lifecycle(
                            koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                            *encryption_readiness.borrow(),
                            koushi_sdk::EncryptionSyncLifecycleStage::Handoff,
                            replacement_elapsed,
                        );
                    }
                    // #2569: `reconnecting` means `Reconnecting` was
                    // projected for a loss (Offline, Error, Terminated), which
                    // replaced any `Running` from the first committed
                    // response. Proof completion must restore it even when
                    // the loss came before the first room-list handoff.
                    let running_lost = reconnecting;
                    reconnecting = false;
                    replacement_recovery = None;
                    error_recovery_attempts = 0;
                    restart_budget.replacement_proven();
                    stalled = false;
                    // #2894: only the full proof. During an encryption stall
                    // the room list commits on every attempt.
                    diagnostics.response_committed(run_generation, true);
                    let owner = diagnostics.owner();
                    record_handoff_step(
                        owner,
                        run_generation,
                        "handoff",
                        "entered",
                        requested_sequence,
                    );
                    if connected || running_lost {
                        connected = true;
                        // `Recovered` projects `Running` in the actor.
                        running_projected = true;
                        let _ = control_tx
                            .send(SyncActorControl::Recovered { run_generation })
                            .await;
                        record_handoff_step(
                            owner,
                            run_generation,
                            "handoff",
                            "completed",
                            requested_sequence,
                        );
                    } else {
                        // #1634: `Running` was projected by this run's first
                        // committed response and no loss replaced it since, so
                        // the room-list handoff only records that the run is
                        // now room-list connected.
                        connected = true;
                        record_handoff_step(
                            owner,
                            run_generation,
                            "handoff",
                            "completed",
                            requested_sequence,
                        );
                    }
                }
            }
            Signal::Stopped => return SyncTaskOutcome::Stopped,
            Signal::Closed(reason) => {
                return internal_observer_failure_at(diagnostics.owner(), reason, connected);
            }
            Signal::Encryption(snapshot) => {
                if replacement_recovery.as_ref().is_some_and(|proof| {
                    proof
                        .replacement_encryption_generation
                        .is_some_and(|generation| snapshot.generation > generation)
                }) {
                    retire_room_recovery(
                        &mut pending_reconciliation,
                        &mut pending_commit,
                        &mut last_committed_sequence,
                        &mut replacement_recovery,
                        committed_all_rooms_response.get().sequence(),
                    );
                }
                let lifecycle_elapsed = replacement_recovery
                    .as_ref()
                    .map(|proof| proof.started.elapsed())
                    .unwrap_or_default();
                if snapshot.state == matrix_sdk::encryption::EncryptionSyncReadinessState::Pending
                    && snapshot.generation != last_encryption_started_generation
                {
                    last_encryption_started_generation = snapshot.generation;
                    first_response.advance(FirstResponsePhase::EncryptionSyncRequested);
                    koushi_sdk::record_encryption_sync_lifecycle(
                        koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                        snapshot,
                        koushi_sdk::EncryptionSyncLifecycleStage::Created,
                        lifecycle_elapsed,
                    );
                    koushi_sdk::record_encryption_sync_lifecycle(
                        koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                        snapshot,
                        koushi_sdk::EncryptionSyncLifecycleStage::FirstRequest,
                        lifecycle_elapsed,
                    );
                }
                if snapshot.state == matrix_sdk::encryption::EncryptionSyncReadinessState::Received
                    && snapshot.generation != last_encryption_response_generation
                {
                    last_encryption_response_generation = snapshot.generation;
                    koushi_sdk::record_encryption_sync_lifecycle(
                        koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                        snapshot,
                        koushi_sdk::EncryptionSyncLifecycleStage::FirstResponse,
                        lifecycle_elapsed,
                    );
                }
                if let Some(proof) = replacement_recovery.as_mut() {
                    let elapsed = proof.started.elapsed();
                    let previous_generation = proof.replacement_encryption_generation;
                    let replacement_ready = proof.observe_encryption(snapshot);
                    if proof.replacement_encryption_generation != previous_generation {
                        koushi_sdk::record_encryption_sync_lifecycle(
                            koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                            snapshot,
                            koushi_sdk::EncryptionSyncLifecycleStage::Replaced,
                            elapsed,
                        );
                    }
                    if replacement_ready {
                        // #2569: see the room-list handoff above.
                        let running_lost = reconnecting;
                        reconnecting = false;
                        replacement_recovery = None;
                        error_recovery_attempts = 0;
                        restart_budget.replacement_proven();
                        stalled = false;
                        diagnostics.response_committed(run_generation, true);
                        koushi_sdk::record_encryption_sync_lifecycle(
                            koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                            snapshot,
                            koushi_sdk::EncryptionSyncLifecycleStage::Handoff,
                            elapsed,
                        );
                        let owner = diagnostics.owner();
                        record_handoff_step(
                            owner,
                            run_generation,
                            "handoff",
                            "entered",
                            last_committed_sequence,
                        );
                        if connected || running_lost {
                            connected = true;
                            // `Recovered` projects `Running` in the actor.
                            running_projected = true;
                            let _ = control_tx
                                .send(SyncActorControl::Recovered { run_generation })
                                .await;
                            record_handoff_step(
                                owner,
                                run_generation,
                                "handoff",
                                "completed",
                                last_committed_sequence,
                            );
                        } else {
                            // #1634: `Running` belongs to this run's committed
                            // response, not to the encryption/room-list handoff.
                            connected = true;
                            record_handoff_step(
                                owner,
                                run_generation,
                                "handoff",
                                "completed",
                                last_committed_sequence,
                            );
                        }
                    }
                }
            }
            Signal::State(state) => {
                if matches!(state, matrix_sdk_ui::sync_service::State::Running) {
                    first_response.advance(FirstResponsePhase::SyncRunning);
                    if reconnecting {
                        diagnostics.workers_restarted(restart_after_answer);
                    }
                }
                if matches!(
                    state,
                    matrix_sdk_ui::sync_service::State::Offline(_)
                        | matrix_sdk_ui::sync_service::State::Error(_)
                        | matrix_sdk_ui::sync_service::State::Terminated
                ) {
                    retire_room_recovery(
                        &mut pending_reconciliation,
                        &mut pending_commit,
                        &mut last_committed_sequence,
                        &mut replacement_recovery,
                        committed_all_rooms_response.get().sequence(),
                    );
                }
                let state_label = sync_service_state_trace_label(&state);
                // #2894: every failure is tagged, not only the first of a
                // reconnect: a later one can be a different error.
                let failure_variant = match &state {
                    matrix_sdk_ui::sync_service::State::Offline(error)
                    | matrix_sdk_ui::sync_service::State::Error(error) => {
                        classify_sync_service_error(error).variant
                    }
                    _ => SlidingSyncFailureVariant::None,
                };
                trace_sync!(
                    diagnostics.owner(),
                    "sync_service_state",
                    [
                        DiagnosticField::token("state", state_label),
                        DiagnosticField::boolean("connected", connected),
                        DiagnosticField::boolean("reconnecting", reconnecting),
                        DiagnosticField::token("failure_variant", failure_variant.as_str()),
                    ],
                    "state={} connected={} reconnecting={}",
                    state_label,
                    connected,
                    reconnecting
                );
                match state {
                    matrix_sdk_ui::sync_service::State::Offline(error) => {
                        let diagnostic = classify_sync_service_error(&error);
                        diagnostics.sync_offline(diagnostic);
                        // The SDK leaves offline mode, and the observer
                        // restarts below, only after `/versions` answered.
                        restart_after_answer = true;
                        if !reconnecting {
                            reconnecting = true;
                            let _ = control_tx
                                .send(SyncActorControl::Reconnecting {
                                    run_generation,
                                    reason: "network_offline",
                                })
                                .await;
                        }
                        // #2894: the SDK restarts as soon as `/versions`
                        // answers, however often sync itself fails.
                        let failures = restart_budget.failed(
                            diagnostic.origin,
                            sync_service.position_advances().await,
                            Instant::now(),
                        );
                        diagnostics.failures_without_progress(failures);
                        let decision = decide_stalled_restart(failures, diagnostic.retryability);
                        record_stalled_restart(
                            diagnostics.owner(),
                            run_generation,
                            diagnostic.origin,
                            failures,
                            decision,
                        );
                        if decision == StalledRestart::LeaveToSdk {
                            continue;
                        }
                        // Take the restart over from the SDK's offline mode,
                        // also to end it: no request may follow the last one.
                        if executor::timeout(SYNC_SERVICE_STOP_TIMEOUT, sync_service.stop())
                            .await
                            .is_err()
                        {
                            diagnostics.gave_up();
                            return internal_observer_failure_at(
                                diagnostics.owner(),
                                "stalled_service_stop_timeout",
                                connected,
                            );
                        }
                        // The SDK may have restarted before the stop reached
                        // it. An end it cannot leave by itself keeps its own
                        // handling (#2569). `Terminated` would only restart,
                        // so it does not prolong a run that gives up.
                        let stopped = state_sub.next_now();
                        let keeps_own_handling =
                            matches!(stopped, matrix_sdk_ui::sync_service::State::Error(_))
                                || (decision != StalledRestart::GiveUp
                                    && matches!(
                                        stopped,
                                        matrix_sdk_ui::sync_service::State::Terminated
                                    ));
                        if keeps_own_handling {
                            pending_state = Some(stopped);
                            continue;
                        }
                        let StalledRestart::Pause(pause) = decision else {
                            diagnostics.gave_up();
                            return SyncTaskOutcome::Failed {
                                kind: stalled_failure_kind(&diagnostic),
                                ever_connected: connected,
                            };
                        };
                        if !stalled {
                            stalled = true;
                            let _ = control_tx
                                .send(SyncActorControl::Stalled { run_generation })
                                .await;
                        }
                        // `Running` now needs both connections to answer:
                        // the one that keeps failing may not be the room list.
                        replacement_recovery = Some(ReplacementRecoveryProof::new(
                            encryption_readiness.borrow().generation,
                            last_committed_sequence
                                .max(committed_all_rooms_response.get().sequence()),
                        ));
                        if !replacement_restart_backoff(&observer_stop, pause).await
                            || !Box::pin(wait_until_server_answers(
                                &session.client(),
                                &observer_stop,
                            ))
                            .await
                        {
                            return SyncTaskOutcome::Stopped;
                        }
                        sync_service.start().await;
                    }
                    // #2569: the SDK publishes `Error` after stopping both
                    // workers and never retries on its own, so it is handled
                    // even while an offline-mode reconnect is in progress.
                    matrix_sdk_ui::sync_service::State::Error(error) => {
                        pending_reconciliation = None;
                        if observer_stop.is_requested() {
                            return SyncTaskOutcome::Stopped;
                        }
                        let diagnostic = classify_sync_service_error(&error);
                        diagnostics.failed(diagnostic);
                        let class = classify_sync_error(
                            &diagnostic,
                            sync_service_error_soft_logout(&error),
                        );
                        let mut probe = None;
                        let mut decision =
                            decide_error_recovery(class, probe, error_recovery_attempts);
                        if decision == RecoveryDecision::Probe {
                            // Reconnecting means an active recovery attempt:
                            // the probe is the first step of one.
                            if !reconnecting {
                                reconnecting = true;
                                let _ = control_tx
                                    .send(SyncActorControl::Reconnecting {
                                        run_generation,
                                        reason: "network_error",
                                    })
                                    .await;
                            }
                            probe = probe_session(&session, &observer_stop).await;
                            if probe.is_none() {
                                return SyncTaskOutcome::Stopped;
                            }
                            decision = decide_error_recovery(class, probe, error_recovery_attempts);
                        }
                        record_error_recovery(
                            diagnostics.owner(),
                            run_generation,
                            class,
                            probe,
                            decision,
                            error_recovery_attempts,
                        );
                        match decision {
                            RecoveryDecision::Restart { attempt, backoff } => {
                                // `reconnecting` was set before the probe.
                                error_recovery_attempts = attempt;
                                // A restart needs a usable session probe.
                                restart_after_answer = true;
                                // Retire the dead workers' evidence: recovery
                                // needs a fresh room-list response and a new
                                // encryption generation that received one.
                                let lost = *encryption_readiness.borrow();
                                let room_response_baseline = last_committed_sequence
                                    .max(committed_all_rooms_response.get().sequence());
                                replacement_recovery = Some(ReplacementRecoveryProof::new(
                                    lost.generation,
                                    room_response_baseline,
                                ));
                                if !replacement_restart_backoff(&observer_stop, backoff).await {
                                    return SyncTaskOutcome::Stopped;
                                }
                                sync_service.start().await;
                            }
                            RecoveryDecision::LockSession { soft_logout } => {
                                return SyncTaskOutcome::CredentialsRejected { soft_logout };
                            }
                            RecoveryDecision::Fail(kind) => {
                                return SyncTaskOutcome::Failed {
                                    kind,
                                    ever_connected: connected,
                                };
                            }
                            RecoveryDecision::Probe => {
                                return internal_observer_failure_at(
                                    diagnostics.owner(),
                                    "error_recovery_unresolved",
                                    connected,
                                );
                            }
                        }
                    }
                    matrix_sdk_ui::sync_service::State::Terminated => {
                        pending_reconciliation = None;
                        if observer_stop.is_requested() {
                            return SyncTaskOutcome::Stopped;
                        }
                        let lost = *encryption_readiness.borrow();
                        koushi_sdk::record_encryption_sync_lifecycle(
                            koushi_sdk::EncryptionSyncLifecycleOwner::Steady,
                            lost,
                            koushi_sdk::EncryptionSyncLifecycleStage::Terminated,
                            Duration::ZERO,
                        );
                        // #2894: a worker that keeps ending before both
                        // connections answered is the same endless restart.
                        let failures = restart_budget.failed(
                            SlidingSyncFailureOrigin::None,
                            sync_service.position_advances().await,
                            Instant::now(),
                        );
                        diagnostics.sync_offline(SlidingSyncFailureDiagnostic {
                            origin: SlidingSyncFailureOrigin::Supervisor,
                            kind: SlidingSyncFailureKind::Internal,
                            stage: SlidingSyncFailureStage::Supervisor,
                            ..SlidingSyncFailureDiagnostic::default()
                        });
                        diagnostics.failures_without_progress(failures);
                        restart_after_answer = false;
                        let decision = decide_stalled_restart(
                            failures,
                            SlidingSyncFailureRetryability::Unknown,
                        );
                        record_stalled_restart(
                            diagnostics.owner(),
                            run_generation,
                            SlidingSyncFailureOrigin::None,
                            failures,
                            decision,
                        );
                        if decision == StalledRestart::GiveUp {
                            diagnostics.gave_up();
                            return internal_observer_failure_at(
                                diagnostics.owner(),
                                "sync_owner_terminated_repeatedly",
                                connected,
                            );
                        }
                        let newly_lost = !reconnecting;
                        reconnecting = true;
                        let room_response_baseline = last_committed_sequence
                            .max(committed_all_rooms_response.get().sequence());
                        replacement_recovery = Some(ReplacementRecoveryProof::new(
                            lost.generation,
                            room_response_baseline,
                        ));
                        if newly_lost {
                            let _ = control_tx
                                .send(SyncActorControl::Reconnecting {
                                    run_generation,
                                    reason: "sync_owner_terminated",
                                })
                                .await;
                        }
                        if !stalled && decision != StalledRestart::LeaveToSdk {
                            stalled = true;
                            let _ = control_tx
                                .send(SyncActorControl::Stalled { run_generation })
                                .await;
                        }
                        let pause = decision.pause().max(TERMINATED_RESTART_PAUSE);
                        if !replacement_restart_backoff(&observer_stop, pause).await {
                            return SyncTaskOutcome::Stopped;
                        }
                        sync_service.start().await;
                    }
                    _ => {}
                }
            }
        }
    }
}

fn classify_http_status(code: Option<u16>) -> SlidingSyncHttpStatus {
    match code {
        Some(400) => SlidingSyncHttpStatus::BadRequest,
        Some(401) => SlidingSyncHttpStatus::Unauthorized,
        Some(403) => SlidingSyncHttpStatus::Forbidden,
        Some(404) => SlidingSyncHttpStatus::NotFound,
        Some(429) => SlidingSyncHttpStatus::RateLimited,
        Some(400..=499) => SlidingSyncHttpStatus::ClientError,
        Some(500..=599) => SlidingSyncHttpStatus::ServerError,
        Some(_) => SlidingSyncHttpStatus::Other,
        None => SlidingSyncHttpStatus::None,
    }
}

fn classify_matrix_error_kind(
    kind: Option<&matrix_sdk::ruma::api::error::ErrorKind>,
) -> SlidingSyncMatrixErrorKind {
    use matrix_sdk::ruma::api::error::ErrorKind;

    match kind {
        Some(ErrorKind::MissingToken) => SlidingSyncMatrixErrorKind::MissingToken,
        Some(ErrorKind::Unknown) => SlidingSyncMatrixErrorKind::Unknown,
        Some(ErrorKind::BadJson) => SlidingSyncMatrixErrorKind::BadJson,
        Some(ErrorKind::InvalidParam) => SlidingSyncMatrixErrorKind::InvalidParam,
        Some(ErrorKind::MissingParam) => SlidingSyncMatrixErrorKind::MissingParam,
        Some(ErrorKind::NotJson) => SlidingSyncMatrixErrorKind::NotJson,
        Some(ErrorKind::NotFound) => SlidingSyncMatrixErrorKind::NotFound,
        Some(ErrorKind::Unauthorized) => SlidingSyncMatrixErrorKind::Unauthorized,
        Some(ErrorKind::UnknownToken { .. }) => SlidingSyncMatrixErrorKind::UnknownToken,
        Some(ErrorKind::Forbidden) => SlidingSyncMatrixErrorKind::Forbidden,
        Some(ErrorKind::UnknownPos) => SlidingSyncMatrixErrorKind::UnknownPos,
        Some(ErrorKind::Unrecognized) => SlidingSyncMatrixErrorKind::Unrecognized,
        Some(ErrorKind::LimitExceeded(_)) => SlidingSyncMatrixErrorKind::LimitExceeded,
        Some(_) => SlidingSyncMatrixErrorKind::Other,
        None => SlidingSyncMatrixErrorKind::None,
    }
}

fn retryability_for_http(
    status: SlidingSyncHttpStatus,
    matrix_kind: SlidingSyncMatrixErrorKind,
    default: SlidingSyncFailureRetryability,
) -> SlidingSyncFailureRetryability {
    match matrix_kind {
        SlidingSyncMatrixErrorKind::UnknownPos | SlidingSyncMatrixErrorKind::LimitExceeded => {
            SlidingSyncFailureRetryability::Transient
        }
        SlidingSyncMatrixErrorKind::MissingToken
        | SlidingSyncMatrixErrorKind::UnknownToken
        | SlidingSyncMatrixErrorKind::Forbidden
        | SlidingSyncMatrixErrorKind::Unrecognized => SlidingSyncFailureRetryability::Permanent,
        _ => match status {
            SlidingSyncHttpStatus::RateLimited | SlidingSyncHttpStatus::ServerError => {
                SlidingSyncFailureRetryability::Transient
            }
            SlidingSyncHttpStatus::Unauthorized
            | SlidingSyncHttpStatus::Forbidden
            | SlidingSyncHttpStatus::NotFound
            | SlidingSyncHttpStatus::BadRequest
            | SlidingSyncHttpStatus::ClientError => SlidingSyncFailureRetryability::Permanent,
            _ => default,
        },
    }
}

fn classify_http_error(
    http_error: &matrix_sdk::HttpError,
) -> (
    SlidingSyncHttpErrorSource,
    SlidingSyncHttpStatus,
    SlidingSyncMatrixErrorKind,
    SlidingSyncFailureRetryability,
) {
    use matrix_sdk::ruma::api::error::FromHttpResponseError;

    match http_error {
        matrix_sdk::HttpError::Reqwest(error) => {
            let status = classify_http_status(error.status().map(|status| status.as_u16()));
            let retryability = retryability_for_http(
                status,
                SlidingSyncMatrixErrorKind::None,
                SlidingSyncFailureRetryability::Transient,
            );
            (
                SlidingSyncHttpErrorSource::Transport,
                status,
                SlidingSyncMatrixErrorKind::None,
                retryability,
            )
        }
        matrix_sdk::HttpError::Api(error) => match error.as_ref() {
            FromHttpResponseError::Deserialization(_) => (
                SlidingSyncHttpErrorSource::ResponseDecode,
                SlidingSyncHttpStatus::None,
                SlidingSyncMatrixErrorKind::None,
                SlidingSyncFailureRetryability::Permanent,
            ),
            FromHttpResponseError::Server(_) => {
                let status = classify_http_status(
                    http_error
                        .as_client_api_error()
                        .map(|error| error.status_code.as_u16()),
                );
                let matrix_kind = classify_matrix_error_kind(http_error.client_api_error_kind());
                let retryability = retryability_for_http(
                    status,
                    matrix_kind,
                    SlidingSyncFailureRetryability::Unknown,
                );
                (
                    SlidingSyncHttpErrorSource::ServerResponse,
                    status,
                    matrix_kind,
                    retryability,
                )
            }
            _ => (
                SlidingSyncHttpErrorSource::NotHttp,
                SlidingSyncHttpStatus::None,
                SlidingSyncMatrixErrorKind::None,
                SlidingSyncFailureRetryability::Unknown,
            ),
        },
        matrix_sdk::HttpError::IntoHttp(_) => (
            SlidingSyncHttpErrorSource::RequestBuild,
            SlidingSyncHttpStatus::None,
            SlidingSyncMatrixErrorKind::None,
            SlidingSyncFailureRetryability::Permanent,
        ),
        matrix_sdk::HttpError::RefreshToken(_) => (
            SlidingSyncHttpErrorSource::TokenRefresh,
            SlidingSyncHttpStatus::None,
            SlidingSyncMatrixErrorKind::None,
            SlidingSyncFailureRetryability::Unknown,
        ),
        matrix_sdk::HttpError::Cached(inner) => {
            let (_, status, matrix_kind, retryability) = classify_http_error(inner);
            (
                SlidingSyncHttpErrorSource::Cached,
                status,
                matrix_kind,
                retryability,
            )
        }
        #[cfg(target_os = "android")]
        matrix_sdk::HttpError::VerifierBuilder(_) => (
            SlidingSyncHttpErrorSource::Tls,
            SlidingSyncHttpStatus::None,
            SlidingSyncMatrixErrorKind::None,
            SlidingSyncFailureRetryability::Permanent,
        ),
    }
}

fn classify_matrix_sync_error(
    error: &matrix_sdk::Error,
    origin: SlidingSyncFailureOrigin,
    stage: SlidingSyncFailureStage,
) -> SlidingSyncFailureDiagnostic {
    let mut diagnostic = SlidingSyncFailureDiagnostic {
        origin,
        stage,
        variant: sdk_error_variant(error),
        ..SlidingSyncFailureDiagnostic::default()
    };
    match error {
        matrix_sdk::Error::AuthenticationRequired => {
            diagnostic.kind = SlidingSyncFailureKind::Auth;
            diagnostic.retryability = SlidingSyncFailureRetryability::Permanent;
        }
        matrix_sdk::Error::Http(error) => {
            let (source, status, matrix_kind, retryability) = classify_http_error(error);
            diagnostic.kind = if matches!(
                matrix_kind,
                SlidingSyncMatrixErrorKind::MissingToken
                    | SlidingSyncMatrixErrorKind::UnknownToken
                    | SlidingSyncMatrixErrorKind::Forbidden
            ) || matches!(
                status,
                SlidingSyncHttpStatus::Unauthorized | SlidingSyncHttpStatus::Forbidden
            ) {
                SlidingSyncFailureKind::Auth
            } else {
                SlidingSyncFailureKind::Http
            };
            diagnostic.http_error_source = source;
            diagnostic.http_status = status;
            diagnostic.matrix_error_kind = matrix_kind;
            diagnostic.retryability = retryability;
        }
        matrix_sdk::Error::Timeout => {
            diagnostic.kind = SlidingSyncFailureKind::Http;
            diagnostic.http_error_source = SlidingSyncHttpErrorSource::Transport;
            diagnostic.retryability = SlidingSyncFailureRetryability::Transient;
        }
        matrix_sdk::Error::StateStore(_)
        | matrix_sdk::Error::EventCacheStore(_)
        | matrix_sdk::Error::MediaStore(_)
        | matrix_sdk::Error::BadCryptoStoreState
        | matrix_sdk::Error::CryptoStoreError(_) => {
            diagnostic.kind = SlidingSyncFailureKind::Store;
            diagnostic.retryability = SlidingSyncFailureRetryability::Unknown;
        }
        matrix_sdk::Error::SerdeJson(_)
        | matrix_sdk::Error::Identifier(_)
        | matrix_sdk::Error::Url(_)
        | matrix_sdk::Error::SlidingSync(_) => {
            diagnostic.kind = SlidingSyncFailureKind::Protocol;
            diagnostic.retryability = SlidingSyncFailureRetryability::Permanent;
        }
        _ => {
            diagnostic.kind = SlidingSyncFailureKind::Internal;
            diagnostic.retryability = SlidingSyncFailureRetryability::Unknown;
        }
    }
    diagnostic
}

fn classify_sync_service_error(
    error: &matrix_sdk_ui::sync_service::Error,
) -> SlidingSyncFailureDiagnostic {
    use matrix_sdk_ui::{encryption_sync_service, room_list_service, sync_service};

    match error {
        sync_service::Error::RoomList(room_list_service::Error::SlidingSync(error)) => {
            classify_matrix_sync_error(
                error,
                SlidingSyncFailureOrigin::RoomList,
                SlidingSyncFailureStage::RoomListSlidingSync,
            )
        }
        sync_service::Error::RoomList(room_list_service::Error::EventCache(error)) => {
            SlidingSyncFailureDiagnostic {
                origin: SlidingSyncFailureOrigin::RoomList,
                kind: SlidingSyncFailureKind::Store,
                stage: SlidingSyncFailureStage::RoomListEventCache,
                variant: event_cache_error_variant(error),
                retryability: SlidingSyncFailureRetryability::Unknown,
                ..SlidingSyncFailureDiagnostic::default()
            }
        }
        sync_service::Error::RoomList(
            error @ (room_list_service::Error::UnknownList(_)
            | room_list_service::Error::RoomNotFound(_)),
        ) => SlidingSyncFailureDiagnostic {
            origin: SlidingSyncFailureOrigin::RoomList,
            kind: SlidingSyncFailureKind::Internal,
            stage: SlidingSyncFailureStage::RoomListProjection,
            variant: if matches!(error, room_list_service::Error::UnknownList(_)) {
                SlidingSyncFailureVariant::RoomListUnknownList
            } else {
                SlidingSyncFailureVariant::RoomListRoomNotFound
            },
            retryability: SlidingSyncFailureRetryability::Permanent,
            ..SlidingSyncFailureDiagnostic::default()
        },
        sync_service::Error::EncryptionSync(encryption_sync_service::Error::SlidingSync(error)) => {
            classify_matrix_sync_error(
                error,
                SlidingSyncFailureOrigin::Encryption,
                SlidingSyncFailureStage::EncryptionSlidingSync,
            )
        }
        sync_service::Error::EncryptionSync(encryption_sync_service::Error::ClientError(error)) => {
            classify_matrix_sync_error(
                error,
                SlidingSyncFailureOrigin::Encryption,
                SlidingSyncFailureStage::EncryptionClient,
            )
        }
        sync_service::Error::EncryptionSync(encryption_sync_service::Error::LockError(error)) => {
            classify_matrix_sync_error(
                error,
                SlidingSyncFailureOrigin::Encryption,
                SlidingSyncFailureStage::EncryptionLock,
            )
        }
        sync_service::Error::Supervisor => SlidingSyncFailureDiagnostic {
            origin: SlidingSyncFailureOrigin::Supervisor,
            kind: SlidingSyncFailureKind::Internal,
            stage: SlidingSyncFailureStage::Supervisor,
            variant: SlidingSyncFailureVariant::Supervisor,
            retryability: SlidingSyncFailureRetryability::Permanent,
            ..SlidingSyncFailureDiagnostic::default()
        },
    }
}

pub(crate) fn sync_failure_kind_label(kind: SyncFailureKind) -> &'static str {
    match kind {
        SyncFailureKind::Http => "sync_failed_http",
        SyncFailureKind::Auth => "sync_failed_auth",
        SyncFailureKind::Store => "sync_failed_store",
        SyncFailureKind::Internal => "sync_failed_internal",
    }
}

#[cfg(test)]
pub mod tests;

#[cfg(test)]
mod reconcile_tests;

#[cfg(test)]
mod observer_tests;

#[cfg(test)]
mod ignored_user_list_tests;

#[cfg(test)]
mod error_recovery_tests;
