use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;

use koushi_state::AppSettingsValues;
pub use koushi_updates::DesktopUpdateState;
use koushi_updates::{
    AppSettingsSource, PolicySnapshot, Shared, initial_state, select_backend, start_owner,
};
#[cfg(not(koushi_updater_backend))]
use koushi_updates::{Backend, Completion, UpdateFuture, Work};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;

// Compilation boundary (#1035, overview.md "Desktop Application Updates"):
// the lifecycle engine is `koushi-updates`, which every desktop target compiles
// and tests. A platform contributes
// only a `Backend` implementation plus its candidate type. Targets without an
// install backend use the uninhabited `PlatformBackend` below, so the engine
// stays type-checked there while no update work can ever start.
#[cfg(target_os = "macos")]
mod macos_backend;
#[cfg(target_os = "macos")]
use macos_backend::{Candidate, MacosBackend as PlatformBackend};
#[cfg(windows)]
mod windows_backend;
#[cfg(windows)]
use windows_backend::{Candidate, WindowsBackend as PlatformBackend};

pub const DESKTOP_UPDATE_EVENT_NAME: &str = "koushi-desktop://update";

/// Placeholder backend for installations without a supported install path.
/// It is uninhabited: `for_app` can only return `None`, so the owner is never
/// started, while the shared engine remains compiled against the same
/// `Backend` contract a future Linux backend implements.
#[cfg(not(koushi_updater_backend))]
enum PlatformBackend {}
#[cfg(not(koushi_updater_backend))]
type Candidate = ();

#[cfg(not(koushi_updater_backend))]
impl PlatformBackend {
    fn for_app(_app: &AppHandle) -> Option<Self> {
        None
    }
}

#[cfg(not(koushi_updater_backend))]
impl Backend<Candidate> for PlatformBackend {
    fn start(&self, _work: Work<Candidate>) -> UpdateFuture<'static, Completion<Candidate>> {
        match *self {}
    }
    fn emit(&self, _state: DesktopUpdateState) {
        match *self {}
    }
    fn current_version(&self) -> &str {
        match *self {}
    }
    fn restart(&self) {
        match *self {}
    }
}

pub struct DesktopUpdateManager {
    shared: Arc<Shared<Candidate>>,
    #[cfg(windows)]
    install_owner: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl DesktopUpdateManager {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared::new(initial_state(
                cfg!(target_os = "windows")
                    || (cfg!(koushi_updater_backend) && configured_updater_public_key().is_some()),
            ))),
            #[cfg(windows)]
            install_owner: Mutex::new(None),
        }
    }

    pub fn state(&self) -> DesktopUpdateState {
        self.shared.state()
    }
}

pub(crate) fn configured_updater_public_key() -> Option<&'static str> {
    option_env!("KOUSHI_UPDATER_PUBLIC_KEY").filter(|key| !key.trim().is_empty())
}

pub fn spawn_auto_update_loop(
    app: AppHandle,
    mut settings_updates: watch::Receiver<AppSettingsValues>,
) {
    if configured_updater_public_key().is_none() && !cfg!(target_os = "windows") {
        return;
    }
    let shared = app.state::<DesktopUpdateManager>().shared.clone();
    let Some(backend) = select_backend(&shared.state(), || PlatformBackend::for_app(&app)) else {
        return;
    };
    let initial_settings = settings_updates.borrow_and_update().clone();
    shared.transition(
        |state| {
            let _ = app.emit(DESKTOP_UPDATE_EVENT_NAME, state);
        },
        |lifecycle| {
            lifecycle.observe(PolicySnapshot {
                generation: 0,
                settings: initial_settings.updates,
            });
        },
    );
    start_owner(
        tauri::async_runtime::handle().inner(),
        shared,
        backend,
        AppSettingsSource {
            updates: settings_updates,
            generation: 0,
        },
    );
}

pub async fn shutdown(app: &AppHandle) {
    let shared = app.state::<DesktopUpdateManager>().shared.clone();
    shared.shutdown().await;
}

pub async fn check_for_update(
    app: &AppHandle,
    snapshot: koushi_protocol::state_update::VersionedAppStateSnapshot,
) {
    app.state::<DesktopUpdateManager>().shared.transition(
        |state| {
            let _ = app.emit(DESKTOP_UPDATE_EVENT_NAME, state);
        },
        |lifecycle| {
            lifecycle.request_check(PolicySnapshot {
                generation: snapshot.generation,
                settings: snapshot.state.settings.values.updates,
            });
        },
    );
}

/// Records an explicit user decision to stop automatic reminders for one exact
/// version. Feed checks continue and a newer eligible release is still
/// announced; the decision is scoped to that exact version and lasts until
/// Koushi exits. A request for any version that is not the current offer is
/// ignored so it cannot overwrite the live decision.
pub fn ignore_update(app: &AppHandle, version: String) {
    app.state::<DesktopUpdateManager>().shared.transition(
        |state| {
            let _ = app.emit(DESKTOP_UPDATE_EVENT_NAME, state);
        },
        |lifecycle| {
            lifecycle.ignore(&version);
        },
    );
}

pub async fn download_and_prepare(
    app: &AppHandle,
    snapshot: koushi_protocol::state_update::VersionedAppStateSnapshot,
    expected_generation: u64,
) -> Result<(), ()> {
    if cfg!(target_os = "windows") && configured_updater_public_key().is_none() {
        return Err(());
    }
    app.state::<DesktopUpdateManager>().shared.transition(
        |state| {
            let _ = app.emit(DESKTOP_UPDATE_EVENT_NAME, state);
        },
        |lifecycle| {
            lifecycle.request_download(
                PolicySnapshot {
                    generation: snapshot.generation,
                    settings: snapshot.state.settings.values.updates,
                },
                expected_generation,
            )
        },
    )
}

pub fn install_and_restart(app: &AppHandle) -> Result<(), ()> {
    #[cfg(windows)]
    {
        if configured_updater_public_key().is_none() {
            return Err(());
        }
        let shared = app.state::<DesktopUpdateManager>().shared.clone();
        let pending = shared.transition(
            |state| {
                let _ = app.emit(DESKTOP_UPDATE_EVENT_NAME, state);
            },
            |lifecycle| {
                lifecycle.take_install_for_shutdown(|| crate::claim_windows_update_shutdown(app))
            },
        )?;
        let app = app.clone();
        let owner = crate::begin_windows_update_shutdown(
            app.clone(),
            async move {
                shared.shutdown().await;
            },
            move || windows_backend::install_verified(pending),
        );
        *app.state::<DesktopUpdateManager>()
            .install_owner
            .lock()
            .expect("Windows install owner mutex") = Some(owner);
        Ok(())
    }
    #[cfg(not(windows))]
    app.state::<DesktopUpdateManager>().shared.transition(
        |state| {
            let _ = app.emit(DESKTOP_UPDATE_EVENT_NAME, state);
        },
        |lifecycle| lifecycle.begin_install(),
    )
}
