//! What a desktop application adds to the bridge, without its toolkit: the
//! `mcp.enabled` switch, the launcher in its package, and the registration with
//! the assistants on this computer. The application shows
//! [`McpAssistantsState`](crate::consent::McpAssistantsState) and forwards the
//! user's answers.

pub mod extension;
pub mod launcher;
pub mod register;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use koushi_core::account_runtime_manager::AccountRuntimeManager;
use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

use crate::consent::{BridgeStatus, ConsentBroker, ConsentMode, LauncherStatus};
use crate::registration::{Platform, RegistrationClient};
use crate::{BridgeAccounts, BridgeHandle};
use extension::ExtensionOutcome;
use register::RegisterOutcome;

/// Owner of the broker and the running bridge, for the life of the process.
pub struct AssistantHost {
    pub broker: Arc<ConsentBroker>,
    data_dir: PathBuf,
    bridge: Mutex<Bridge>,
    /// Serializes switch changes, which await the bridge's shutdown.
    switch: tokio::sync::Mutex<()>,
    /// Set while a client's registration CLI runs; one at a time.
    registering: AtomicBool,
}

/// Never held across an await, so the end of the process can always stop it.
#[derive(Default)]
struct Bridge {
    running: Option<BridgeHandle>,
    /// The process ends: a start under way must not leave a bridge behind.
    ended: bool,
}

impl AssistantHost {
    /// `executable` is the application's own; its package holds the launcher.
    pub fn new(data_dir: PathBuf, executable: Option<&Path>) -> Arc<Self> {
        let broker = ConsentBroker::new(data_dir.clone(), ConsentMode::Interactive);
        broker.set_launcher(launcher::resolve(executable, &data_dir));
        Arc::new(Self {
            broker,
            data_dir,
            bridge: Mutex::default(),
            switch: tokio::sync::Mutex::new(()),
            registering: AtomicBool::new(false),
        })
    }

    /// Starts or stops the bridge whenever the setting changes; ends with the
    /// accounts. The first decision waits for the settings file: an unreadable
    /// file keeps the bridge off rather than falling back to the default.
    pub async fn follow_setting(self: Arc<Self>, accounts: Arc<AccountRuntimeManager>) {
        // Subscribe first: a change saved while the file loads is then seen
        // by the loop below rather than lost.
        let mut updates = accounts.subscribe_app_settings_updates();
        updates.borrow_and_update();
        let loader = Arc::clone(&accounts);
        let mut enabled = tokio::task::spawn_blocking(move || loader.load_app_settings())
            .await
            .ok()
            .and_then(Result::ok)
            .is_some_and(|values| values.mcp.enabled);
        loop {
            let accounts = Arc::clone(&accounts) as Arc<dyn BridgeAccounts>;
            self.apply(accounts, enabled).await;
            if updates.changed().await.is_err() {
                return;
            }
            enabled = updates.borrow_and_update().mcp.enabled;
        }
    }

    async fn apply(&self, accounts: Arc<dyn BridgeAccounts>, enabled: bool) {
        let _switch = self.switch.lock().await;
        if !enabled {
            if let Some(handle) = self.take(false) {
                handle.shutdown().await;
            }
            self.broker.set_bridge_status(BridgeStatus::Disabled);
            return;
        }
        let mut bridge = self.bridge.lock().unwrap_or_else(PoisonError::into_inner);
        if bridge.running.is_some() || bridge.ended {
            return;
        }
        let status = match crate::start(accounts, self.data_dir.clone(), Arc::clone(&self.broker)) {
            Ok(handle) => {
                bridge.running = Some(handle);
                BridgeStatus::Running
            }
            Err(reason) => {
                koushi_diagnostics::record(
                    DiagnosticEvent::new(DiagnosticLevel::Warn, "mcp.bridge", "start_failed")
                        .field(DiagnosticField::token("reason", reason)),
                );
                BridgeStatus::StartFailed
            }
        };
        drop(bridge);
        self.broker.set_bridge_status(status);
    }

    fn take(&self, ended: bool) -> Option<BridgeHandle> {
        let mut bridge = self.bridge.lock().unwrap_or_else(PoisonError::into_inner);
        bridge.ended |= ended;
        bridge.running.take()
    }

    /// Stops the bridge at the end of the process: removes the endpoint file
    /// and socket and releases waiting calls. No later setting starts another.
    pub fn stop_now(&self) {
        if let Some(handle) = self.take(true) {
            handle.stop();
        }
    }

    /// The launcher path the application resolved, never one a view supplied.
    fn launcher_path(&self) -> Option<String> {
        match &self.broker.subscribe().borrow().launcher {
            LauncherStatus::Available { path } => Some(path.clone()),
            LauncherStatus::Unavailable { .. } => None,
        }
    }

    /// Runs `client`'s own registration CLI with the bundled launcher. The
    /// command is built here from the client's name. One at a time.
    pub async fn register(&self, client: RegistrationClient) -> RegisterOutcome {
        let Some(launcher) = self.launcher_path() else {
            return RegisterOutcome::LauncherUnavailable;
        };
        if self.registering.swap(true, Ordering::SeqCst) {
            return RegisterOutcome::InProgress;
        }
        // Cleared on every exit, including a panic or a dropped future.
        struct Registering<'a>(&'a AtomicBool);
        impl Drop for Registering<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _registering = Registering(&self.registering);
        let outcome = register::register(client, &launcher).await;
        record("mcp.register", outcome.kind());
        outcome
    }

    /// Writes the Claude Desktop extension to `downloads`, or to the data
    /// folder without one, and has `open` hand it to the system.
    pub async fn create_extension(
        &self,
        version: &'static str,
        icon: &'static [u8],
        downloads: Option<PathBuf>,
        open: impl FnOnce(&str) -> bool,
    ) -> ExtensionOutcome {
        let platform = Platform::current();
        if platform == Platform::Linux {
            return ExtensionOutcome::Unsupported;
        }
        let Some(launcher) = self.launcher_path() else {
            return ExtensionOutcome::LauncherUnavailable;
        };
        let directory = downloads
            .filter(|folder| folder.is_dir())
            .unwrap_or_else(|| self.data_dir.join("mcp"));
        let written = tokio::task::spawn_blocking(move || {
            let bytes = extension::build_bundle(Path::new(&launcher), version, icon, platform)?;
            extension::write_bundle(&directory, &bytes)
        })
        .await;
        let Ok(Ok(path)) = written else {
            record("mcp.extension", "write_failed");
            return ExtensionOutcome::WriteFailed;
        };
        let path = path.to_string_lossy().into_owned();
        if open(&path) {
            record("mcp.extension", "opened");
            ExtensionOutcome::Opened { path }
        } else {
            record("mcp.extension", "saved");
            ExtensionOutcome::Saved { path }
        }
    }
}

/// Outcome codes only; the client's output and paths stay out of diagnostics.
fn record(source: &'static str, outcome: &'static str) {
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Info, source, "outcome")
            .field(DiagnosticField::token("kind", outcome)),
    );
}

#[cfg(test)]
mod tests;
