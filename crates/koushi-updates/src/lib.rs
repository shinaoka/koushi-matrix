//! Desktop application updates, apart from any client: what an installation may
//! do next, which release it is offered, and how that work is stopped
//! (`docs/architecture/overview.md`, "Desktop Application Updates"). A client
//! contributes a [`Backend`] for its packages and shows the state.

// A failure carries nothing on purpose: what is shown is only its stage.
#![allow(clippy::result_unit_err)]

use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
};

use koushi_state::{AppSettingsValues, UpdatesSettings};
use serde::Serialize;
use tokio::sync::{Notify, watch};

pub mod channel_policy;
#[cfg(feature = "native")]
pub mod native;

const UPDATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DesktopUpdateState {
    Unsupported {
        reason: DesktopUpdateUnsupportedReason,
    },
    Idle,
    UpToDate {
        version: String,
    },
    Checking,
    Available {
        version: String,
        generation: u64,
        notification_only: bool,
        release_url: Option<String>,
        /// The user explicitly chose to ignore this exact version, so automatic
        /// reminders stay suppressed while the offer remains available.
        ignored: bool,
        /// The most recent feed refresh failed; the previous undownloaded offer
        /// is retained so it stays downloadable and is still presented. `false`
        /// after a successful check or a legitimate empty-feed withdrawal.
        check_failed: bool,
    },
    Downloading {
        version: String,
    },
    Ready {
        version: String,
    },
    Failed {
        stage: DesktopUpdateFailureStage,
    },
    Installing {
        version: String,
    },
}

/// Why this installation cannot update itself. `Build` covers targets without
/// an install backend and builds without updater trust material;
/// `PackageManaged` is the packager opt-out (#1063).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopUpdateUnsupportedReason {
    Build,
    PackageManaged,
}

/// Packager opt-out marker (#1063). A distribution package that owns the
/// installed files (for example a repackaged `.deb` under `/usr`) installs this
/// file so the app never selects an install backend or issues update requests.
/// Its contents are ignored; only its presence matters.
pub const LINUX_PACKAGE_MANAGED_MARKER: &str = "/usr/share/koushi-desktop/package-managed";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopUpdateFailureStage {
    Check,
    DownloadOrVerify,
    Install,
}

pub struct PendingUpdate<C> {
    pub version: String,
    pub notification_only: bool,
    pub release_url: Option<String>,
    pub update: C,
    pub bytes: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Check,
    Download,
    Install,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Operation {
    generation: u64,
    phase: Phase,
}

#[derive(Clone)]
pub struct PolicySnapshot {
    pub generation: u64,
    pub settings: UpdatesSettings,
}

pub struct Lifecycle<C> {
    state: DesktopUpdateState,
    pending: Option<PendingUpdate<C>>,
    generation: u64,
    /// Exact version the user asked to stop automatic reminders for. It does
    /// not stop feed checks and never hides a newer eligible release. It is
    /// only ever set for the version currently offered, so the stored marker
    /// and the published `ignored` projection cannot diverge.
    ///
    /// ponytail: adapter-local, so it lasts one process lifetime and there is
    /// deliberately no in-app undo; persist it (for example in
    /// `UpdatesSettings`) and add an un-ignore command when restart-durable
    /// ignore is required.
    ignored_version: Option<String>,
    settings_generation: Option<u64>,
    settings: UpdatesSettings,
    claimed: bool,
    stopping: bool,
    owner: Option<tokio::task::JoinHandle<()>>,
    owner_started: bool,
}

impl<C> Lifecycle<C> {
    pub fn new(state: DesktopUpdateState) -> Self {
        Self {
            state,
            pending: None,
            generation: 0,
            ignored_version: None,
            settings_generation: None,
            settings: UpdatesSettings {
                auto_check: false,
                include_prereleases: false,
            },
            claimed: false,
            stopping: false,
            owner: None,
            owner_started: false,
        }
    }

    fn advance(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("updater generation exhausted");
        self.claimed = false;
    }

    fn operation(&self) -> Option<Operation> {
        let phase = match self.state {
            DesktopUpdateState::Checking => Phase::Check,
            DesktopUpdateState::Downloading { .. } => Phase::Download,
            DesktopUpdateState::Installing { .. } => Phase::Install,
            _ => return None,
        };
        (!self.stopping).then_some(Operation {
            generation: self.generation,
            phase,
        })
    }

    fn begin_check(&mut self) -> bool {
        if self.stopping
            || !matches!(
                self.state,
                DesktopUpdateState::Idle
                    | DesktopUpdateState::UpToDate { .. }
                    | DesktopUpdateState::Failed { .. }
                    | DesktopUpdateState::Available { .. }
            )
        {
            return false;
        }
        // A refresh from `available` keeps the pending candidate so a transient
        // feed failure can retain the offer (#1205); the advanced generation
        // still fences off a stale download click. Every other admitted state
        // has no candidate to retain.
        let retain = matches!(self.state, DesktopUpdateState::Available { .. });
        self.advance();
        if !retain {
            self.pending = None;
        }
        self.state = DesktopUpdateState::Checking;
        true
    }

    /// Records the user's explicit decision to stop automatic reminders for one
    /// exact version. The request is only honored while that version is the
    /// current offer, so a stale click (for a version replaced by a refresh)
    /// cannot overwrite the live decision and desynchronize the projection. The
    /// feed keeps running, an already-offered candidate stays downloadable, and
    /// any newer eligible release is announced normally. Returns `false` when
    /// the request is rejected.
    pub fn ignore(&mut self, version: &str) -> bool {
        if self.stopping {
            return false;
        }
        // Honor the request only for the offer the user is acting on: the
        // `available` candidate, or the same candidate while a refresh of it is
        // in flight (a click may race the scheduled check). A stale request for
        // any other version is rejected so the stored marker and the published
        // `ignored` projection cannot diverge.
        let is_current_offer = match &self.state {
            DesktopUpdateState::Available {
                version: offered, ..
            } => offered == version,
            DesktopUpdateState::Checking => self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.version == version),
            _ => false,
        };
        if !is_current_offer {
            return false;
        }
        if let DesktopUpdateState::Available { ignored, .. } = &mut self.state {
            *ignored = true;
        }
        self.ignored_version = Some(version.to_owned());
        true
    }

    pub fn observe(&mut self, snapshot: PolicySnapshot) -> bool {
        if self.stopping {
            return false;
        }
        if let Some(watermark) = self.settings_generation {
            if snapshot.generation < watermark {
                return false;
            }
            if snapshot.generation == watermark {
                return snapshot.settings == self.settings;
            }
        }
        let channel_changed =
            snapshot.settings.include_prereleases != self.settings.include_prereleases;
        let enable_check = snapshot.settings.auto_check
            && (self.settings_generation.is_none() || !self.settings.auto_check);
        self.settings_generation = Some(snapshot.generation);
        self.settings = snapshot.settings;
        if channel_changed
            && !matches!(
                self.state,
                DesktopUpdateState::Unsupported { .. }
                    | DesktopUpdateState::Downloading { .. }
                    | DesktopUpdateState::Ready { .. }
                    | DesktopUpdateState::Installing { .. }
            )
        {
            self.advance();
            self.pending = None;
            self.state = DesktopUpdateState::Idle;
            if self.settings.auto_check {
                self.begin_check();
            }
        } else if enable_check && !matches!(self.state, DesktopUpdateState::Available { .. }) {
            // Enabling the setting must not discard an offer the user can still
            // download; a scheduled or manual check refreshes it instead (#1205).
            self.begin_check();
        }
        true
    }

    pub fn request_check(&mut self, snapshot: PolicySnapshot) -> bool {
        // An older command snapshot must not roll policy back, but it does not
        // invalidate the user's intent. Admit against the latest owned state.
        self.observe(snapshot);
        self.begin_check()
    }

    pub fn request_download(
        &mut self,
        snapshot: PolicySnapshot,
        expected_generation: u64,
    ) -> Result<(), ()> {
        self.observe(snapshot);
        self.begin_download(expected_generation)
    }

    fn begin_download(&mut self, expected_generation: u64) -> Result<(), ()> {
        if self.stopping {
            return Err(());
        }
        let DesktopUpdateState::Available {
            version,
            generation,
            ..
        } = &self.state
        else {
            return Err(());
        };
        if *generation != expected_generation
            || self
                .pending
                .as_ref()
                .is_none_or(|pending| pending.notification_only)
        {
            return Err(());
        }
        let version = version.clone();
        self.advance();
        self.state = DesktopUpdateState::Downloading { version };
        Ok(())
    }

    pub fn begin_install(&mut self) -> Result<(), ()> {
        if self.stopping {
            return Err(());
        }
        let DesktopUpdateState::Ready { version } = &self.state else {
            return Err(());
        };
        if self
            .pending
            .as_ref()
            .and_then(|pending| pending.bytes.as_ref())
            .is_none()
        {
            return Err(());
        }
        let version = version.clone();
        self.advance();
        self.state = DesktopUpdateState::Installing { version };
        Ok(())
    }

    pub fn take_install_for_shutdown(
        &mut self,
        claim_shutdown: impl FnOnce() -> bool,
    ) -> Result<PendingUpdate<C>, ()> {
        if self.stopping
            || !matches!(self.state, DesktopUpdateState::Ready { .. })
            || !self
                .pending
                .as_ref()
                .is_some_and(|pending| !pending.notification_only && pending.bytes.is_some())
        {
            return Err(());
        }
        if !claim_shutdown() {
            return Err(());
        }
        self.begin_install()?;
        let pending = self.pending.take().ok_or(())?;
        self.stop();
        Ok(pending)
    }

    fn claim_work(&mut self) -> Option<(Operation, Work<C>)> {
        let operation = self.operation()?;
        if self.claimed {
            return None;
        }
        let work = match operation.phase {
            Phase::Check => Work::Check(self.settings.include_prereleases),
            Phase::Download => Work::Download(self.pending.take()?),
            Phase::Install => Work::Install(self.pending.take()?),
        };
        self.claimed = true;
        Some((operation, work))
    }

    fn complete(
        &mut self,
        operation: Operation,
        completion: Completion<C>,
        current_version: &str,
    ) -> bool {
        if self.operation() != Some(operation) || !self.claimed {
            return false;
        }
        if !matches!(
            (&completion, operation.phase),
            (Completion::Check(_), Phase::Check)
                | (Completion::Download(_), Phase::Download)
                | (Completion::Install(_), Phase::Install)
        ) {
            return false;
        }
        self.claimed = false;
        match (operation.phase, completion) {
            (Phase::Check, Completion::Check(Ok(Some(pending)))) => {
                let ignored = self.ignored_version.as_deref() == Some(pending.version.as_str());
                self.state = DesktopUpdateState::Available {
                    version: pending.version.clone(),
                    generation: operation.generation,
                    notification_only: pending.notification_only,
                    release_url: pending.release_url.clone(),
                    ignored,
                    check_failed: false,
                };
                self.pending = Some(pending);
            }
            (Phase::Check, Completion::Check(Ok(None))) => {
                // An eligible feed with no release is a legitimate withdrawal:
                // drop a previously retained undownloaded offer instead of
                // treating the empty response like a transient error.
                self.pending = None;
                self.state = no_update_state(current_version.to_owned());
            }
            (Phase::Check, Completion::Check(Err(()))) => {
                // A transient feed/network failure must not silently destroy an
                // undownloaded offer the user can still install. Retain it
                // under the refreshed generation (so a stale click cannot
                // authorize a replacement) and report that the check failed.
                match self.pending.as_ref() {
                    Some(pending) => {
                        let ignored =
                            self.ignored_version.as_deref() == Some(pending.version.as_str());
                        self.state = DesktopUpdateState::Available {
                            version: pending.version.clone(),
                            generation: operation.generation,
                            ignored,
                            check_failed: true,
                            notification_only: pending.notification_only,
                            release_url: pending.release_url.clone(),
                        };
                    }
                    None => {
                        self.state = DesktopUpdateState::Failed {
                            stage: DesktopUpdateFailureStage::Check,
                        };
                    }
                }
            }
            (Phase::Download, Completion::Download(Ok(pending))) => {
                self.state = DesktopUpdateState::Ready {
                    version: pending.version.clone(),
                };
                self.pending = Some(pending);
            }
            (Phase::Download, Completion::Download(Err(()))) => {
                self.state = DesktopUpdateState::Failed {
                    stage: DesktopUpdateFailureStage::DownloadOrVerify,
                };
            }
            (Phase::Install, Completion::Install(Ok(()))) => return true,
            (Phase::Install, Completion::Install(Err(()))) => {
                self.state = DesktopUpdateState::Failed {
                    stage: DesktopUpdateFailureStage::Install,
                };
            }
            _ => {}
        }
        false
    }

    fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            self.advance();
            self.pending = None;
        }
    }
}

pub struct Shared<C> {
    lifecycle: Mutex<Lifecycle<C>>,
    wake: Notify,
    joined: watch::Sender<bool>,
}

impl<C> Shared<C> {
    pub fn new(state: DesktopUpdateState) -> Self {
        Self {
            lifecycle: Mutex::new(Lifecycle::new(state)),
            wake: Notify::new(),
            joined: watch::channel(true).0,
        }
    }

    pub fn state(&self) -> DesktopUpdateState {
        self.lifecycle
            .lock()
            .expect("desktop update lifecycle mutex")
            .state
            .clone()
    }

    // Emission is synchronous and ordered with the mutation. The emitter must not
    // re-enter the lifecycle; no network, installation or await runs in this lock.
    pub fn transition<R>(
        &self,
        emit: impl FnOnce(DesktopUpdateState),
        action: impl FnOnce(&mut Lifecycle<C>) -> R,
    ) -> R {
        let mut lifecycle = self
            .lifecycle
            .lock()
            .expect("desktop update lifecycle mutex");
        let previous = lifecycle.state.clone();
        let generation = lifecycle.generation;
        let result = action(&mut lifecycle);
        if previous != lifecycle.state {
            emit(lifecycle.state.clone());
        }
        if previous != lifecycle.state || generation != lifecycle.generation {
            self.wake.notify_one();
        }
        result
    }

    pub async fn shutdown(&self) {
        let mut joined = self.joined.subscribe();
        self.transition(
            |_| {},
            |lifecycle| {
                lifecycle.stop();
            },
        );
        while !*joined.borrow_and_update() {
            tokio::select! {
                _ = joined.changed() => {}
                _ = std::future::poll_fn(|cx| {
                    // Poll only the join handle, never its work, while locked.
                    // Keep it retained if this shutdown waiter is cancelled.
                    let mut lifecycle = self.lifecycle.lock().expect("desktop update lifecycle mutex");
                    let ready = lifecycle.owner.as_mut().is_none_or(|owner| Pin::new(owner).poll(cx).is_ready());
                    if ready {
                        lifecycle.owner = None;
                        self.joined.send_replace(true);
                        std::task::Poll::Ready(())
                    } else {
                        std::task::Poll::Pending
                    }
                }) => {}
            }
        }
    }
}

/// What the lifecycle asks of a [`Backend`].
pub enum Work<C> {
    Check(bool),
    Download(PendingUpdate<C>),
    Install(PendingUpdate<C>),
}
pub enum Completion<C> {
    Check(Result<Option<PendingUpdate<C>>, ()>),
    Download(Result<PendingUpdate<C>, ()>),
    Install(Result<(), ()>),
}
pub type UpdateFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait Backend<C>: Send + Sync + 'static {
    fn start(&self, work: Work<C>) -> UpdateFuture<'static, Completion<C>>;
    fn emit(&self, state: DesktopUpdateState);
    fn current_version(&self) -> &str;
    fn restart(&self);
}

pub trait SettingsSource: Send + 'static {
    fn next(&mut self) -> UpdateFuture<'_, Option<PolicySnapshot>>;
}

pub struct AppSettingsSource {
    pub updates: watch::Receiver<AppSettingsValues>,
    pub generation: u64,
}

impl SettingsSource for AppSettingsSource {
    fn next(&mut self) -> UpdateFuture<'_, Option<PolicySnapshot>> {
        Box::pin(async move {
            self.updates.changed().await.ok()?;
            self.generation = self.generation.saturating_add(1);
            Some(PolicySnapshot {
                generation: self.generation,
                settings: self.updates.borrow_and_update().updates,
            })
        })
    }
}

pub fn start_owner<C: Send + 'static>(
    runtime: &tokio::runtime::Handle,
    shared: Arc<Shared<C>>,
    backend: impl Backend<C>,
    source: impl SettingsSource,
) {
    let mut lifecycle = shared
        .lifecycle
        .lock()
        .expect("desktop update lifecycle mutex");
    if lifecycle.owner_started || lifecycle.stopping {
        return;
    }
    lifecycle.owner_started = true;
    shared.joined.send_replace(false);
    lifecycle.owner = Some(runtime.spawn(run_owner(shared.clone(), backend, source)));
}

async fn run_owner<C: Send + 'static>(
    shared: Arc<Shared<C>>,
    backend: impl Backend<C>,
    mut source: impl SettingsSource,
) {
    let mut active: Option<(Operation, UpdateFuture<'static, Completion<C>>)> = None;
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + UPDATE_INTERVAL,
        UPDATE_INTERVAL,
    );
    loop {
        let (stopping, operation) = {
            let lifecycle = shared
                .lifecycle
                .lock()
                .expect("desktop update lifecycle mutex");
            (lifecycle.stopping, lifecycle.operation())
        };
        if active
            .as_ref()
            .is_some_and(|(token, _)| Some(*token) != operation)
        {
            let (token, future) = active.take().expect("active operation");
            if token.phase == Phase::Install {
                let _ = future.await;
            }
            // Dropping a check/download future cancels its network work.
        }
        if stopping {
            break;
        }
        if active.is_none() {
            let claimed = shared
                .lifecycle
                .lock()
                .expect("desktop update lifecycle mutex")
                .claim_work();
            if let Some((operation, work)) = claimed {
                active = Some((operation, backend.start(work)));
            }
        }
        tokio::select! {
            biased;
            _ = shared.wake.notified() => {}
            snapshot = source.next() => {
                shared.transition(|state| backend.emit(state), |lifecycle| {
                    match snapshot {
                        Some(snapshot) => { lifecycle.observe(snapshot); }
                        None => lifecycle.stop(),
                    }
                });
            }
            _ = interval.tick() => {
                shared.transition(|state| backend.emit(state), |lifecycle| {
                    if lifecycle.settings.auto_check { lifecycle.begin_check(); }
                });
            }
            completion = async { active.as_mut().expect("guarded active operation").1.as_mut().await }, if active.is_some() => {
                let (operation, _) = active.take().expect("completed active operation");
                let restart = shared.transition(|state| backend.emit(state), |lifecycle| {
                    lifecycle.complete(operation, completion, backend.current_version())
                });
                if restart {
                    backend.restart();
                    break;
                }
            }
        }
    }
}

fn no_update_state(version: String) -> DesktopUpdateState {
    DesktopUpdateState::UpToDate { version }
}

/// The state an installation starts in. `can_update` says whether this build
/// has an install backend and what it needs to trust an update.
pub fn initial_state(can_update: bool) -> DesktopUpdateState {
    initial_state_for(package_managed_marker(), can_update)
}

/// The marker probed on this target. Only Linux distribution packages can opt
/// out today; other targets have no marker and never read the filesystem here.
fn package_managed_marker() -> Option<&'static Path> {
    cfg!(target_os = "linux").then(|| Path::new(LINUX_PACKAGE_MANAGED_MARKER))
}

fn initial_state_for(marker: Option<&Path>, can_update: bool) -> DesktopUpdateState {
    // `Unsupported` is the capability of this installation, not a permanent
    // platform policy: it changes once the target has an install backend.
    // The packager opt-out is checked at runtime because a repackaged binary is
    // byte-identical to the upstream one (#1063); it wins over every backend.
    if marker.is_some_and(Path::exists) {
        DesktopUpdateState::Unsupported {
            reason: DesktopUpdateUnsupportedReason::PackageManaged,
        }
    } else if can_update {
        DesktopUpdateState::Idle
    } else {
        DesktopUpdateState::Unsupported {
            reason: DesktopUpdateUnsupportedReason::Build,
        }
    }
}

/// Selects the install backend only for an installation whose owned state can
/// update. An `Unsupported` lifecycle (no backend, no trust material, or the
/// packager opt-out) never constructs a backend, so no owner, feed request, or
/// installer process (`pkexec`, `sudo`, `dpkg`, `rpm`) can start.
pub fn select_backend<B>(
    state: &DesktopUpdateState,
    for_app: impl FnOnce() -> Option<B>,
) -> Option<B> {
    if matches!(state, DesktopUpdateState::Unsupported { .. }) {
        None
    } else {
        for_app()
    }
}

#[cfg(test)]
mod install_tests;
#[cfg(test)]
mod package_managed_tests;
#[cfg(test)]
mod regression_tests;
