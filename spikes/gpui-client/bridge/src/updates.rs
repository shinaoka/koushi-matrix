//! Updates of the application itself. `koushi-updates` decides what may happen
//! next; this gives it the feeds and an application to replace.

#[cfg(target_os = "macos")]
pub use koushi_updates::native::relaunch_for_predecessor;
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::sync::Mutex;

use futures_channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use koushi_updates::{
    AppSettingsSource, Backend, Completion, PendingUpdate, PolicySnapshot, Shared, UpdateFuture,
    Work,
    channel_policy::update_endpoints,
    initial_state,
    native::{Feeds, Release},
    start_owner,
};
pub use koushi_updates::{
    DesktopUpdateFailureStage, DesktopUpdateState, DesktopUpdateUnsupportedReason,
};
use tokio::sync::watch;

use crate::{accounts::Accounts, state::AppSettingsValues};

pub enum UpdateMsg {
    State(DesktopUpdateState),
    /// The new version is in place: end this process and start it.
    Restart,
    /// Windows: the client has to shut down before the installer starts.
    #[cfg(target_os = "windows")]
    Install,
}

/// What releases are called in the updater manifests for this computer.
const TARGET: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("darwin-aarch64")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("linux-x86_64")
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some("windows-x86_64")
} else {
    None
};

pub struct Updates {
    shared: Arc<Shared<Release>>,
    settings: watch::Receiver<AppSettingsValues>,
    runtime: tokio::runtime::Handle,
    tx: UnboundedSender<UpdateMsg>,
    #[cfg(target_os = "windows")]
    pending_install: Mutex<Option<PendingUpdate<Release>>>,
}

impl Updates {
    /// Checks at once and then daily, if the user wants that. Without the key
    /// that releases are signed with, or on an unsupported target, updates are
    /// unsupported and nothing is ever asked for. When the application cannot
    /// replace itself, checks still report newer releases as notification-only.
    pub fn start(
        accounts: &Accounts,
        public_key: Option<&str>,
        version: &str,
    ) -> (Self, UnboundedReceiver<UpdateMsg>) {
        Self::start_inner(
            accounts,
            public_key,
            version,
            #[cfg(feature = "local-qa")]
            None,
        )
    }

    #[cfg(feature = "local-qa")]
    pub fn start_with_manifests(
        accounts: &Accounts,
        public_key: Option<&str>,
        version: &str,
        manifests: Vec<Vec<u8>>,
    ) -> (Self, UnboundedReceiver<UpdateMsg>) {
        Self::start_inner(accounts, public_key, version, Some(manifests))
    }

    fn start_inner(
        accounts: &Accounts,
        public_key: Option<&str>,
        version: &str,
        #[cfg(feature = "local-qa")] test_manifests: Option<Vec<Vec<u8>>>,
    ) -> (Self, UnboundedReceiver<UpdateMsg>) {
        let (tx, rx) = mpsc::unbounded();
        let backend = public_key
            .and_then(|key| {
                Native::new(
                    key,
                    version,
                    tx.clone(),
                    #[cfg(feature = "local-qa")]
                    test_manifests,
                )
            })
            .filter(|_| TARGET.is_some());
        let shared = Arc::new(Shared::new(initial_state(backend.is_some())));
        let mut settings = accounts.inner.manager.subscribe_app_settings_updates();
        let runtime = accounts.inner.runtime.clone();
        let this = Self {
            shared: Arc::clone(&shared),
            settings: settings.clone(),
            runtime: runtime.clone(),
            tx,
            #[cfg(target_os = "windows")]
            pending_install: Mutex::new(None),
        };
        if let (Some(backend), DesktopUpdateState::Idle) = (backend, shared.state()) {
            let first = settings.borrow_and_update().updates;
            this.change(|lifecycle| {
                lifecycle.observe(PolicySnapshot {
                    generation: 0,
                    settings: first,
                })
            });
            let source = AppSettingsSource {
                updates: settings,
                generation: 0,
            };
            start_owner(&runtime, shared, backend, source);
        }
        (this, rx)
    }

    fn change<R>(&self, change: impl FnOnce(&mut koushi_updates::Lifecycle<Release>) -> R) -> R {
        let send = |state| {
            let _ = self.tx.unbounded_send(UpdateMsg::State(state));
        };
        self.shared.transition(send, change)
    }

    /// The settings as last saved. An older generation than the one the
    /// lifecycle knows, so it never overrules what it has seen itself.
    fn policy(&self) -> PolicySnapshot {
        PolicySnapshot {
            generation: 0,
            settings: self.settings.borrow().updates,
        }
    }

    pub fn state(&self) -> DesktopUpdateState {
        self.shared.state()
    }

    pub fn check(&self) {
        let policy = self.policy();
        self.change(|lifecycle| lifecycle.request_check(policy));
    }

    /// Downloads the release offered as `generation`, and no other.
    pub fn download(&self, generation: u64) {
        let policy = self.policy();
        // Refused when another offer took its place, which is then shown.
        let _ = self.change(|lifecycle| lifecycle.request_download(policy, generation));
    }

    pub fn ignore(&self, version: &str) {
        self.change(|lifecycle| lifecycle.ignore(version));
    }

    pub fn install(&self) {
        #[cfg(target_os = "windows")]
        {
            // A quit that started first already stopped the lifecycle; the GPUI
            // quit hook runs on the same thread, so no separate claim is needed.
            let pending = self.change(|lifecycle| lifecycle.take_install_for_shutdown(|| true));
            if let Ok(pending) = pending {
                *self.pending_install.lock().expect("pending install mutex") = Some(pending);
                let _ = self.tx.unbounded_send(UpdateMsg::Install);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = self.change(|lifecycle| lifecycle.begin_install());
    }

    /// Ends all work; an installation under way is finished first. For the end
    /// of the process, before the accounts stop.
    pub fn stop(&self) {
        self.runtime.block_on(self.shared.shutdown());
    }

    /// Windows: whether an update is waiting for the client to shut down.
    #[cfg(target_os = "windows")]
    pub fn has_pending_install(&self) -> bool {
        self.pending_install
            .lock()
            .expect("pending install mutex")
            .is_some()
    }

    /// Windows: starts the installer after the client has shut down. The
    /// installer replaces this application and starts the new version.
    #[cfg(target_os = "windows")]
    pub fn finish_install(&self) -> bool {
        let Some(pending) = self
            .pending_install
            .lock()
            .expect("pending install mutex")
            .take()
        else {
            return false;
        };
        install_pending(pending).is_ok()
    }
}

struct Native {
    feeds: Feeds,
    version: String,
    #[cfg(target_os = "macos")]
    bundle: Option<std::path::PathBuf>,
    #[cfg(feature = "local-qa")]
    test_manifests: Option<Vec<Vec<u8>>>,
    #[cfg(feature = "updater-qa")]
    qa_endpoint: Option<String>,
    tx: UnboundedSender<UpdateMsg>,
}

impl Native {
    fn new(
        key: &str,
        version: &str,
        tx: UnboundedSender<UpdateMsg>,
        #[cfg(feature = "local-qa")] test_manifests: Option<Vec<Vec<u8>>>,
    ) -> Option<Self> {
        #[cfg(target_os = "macos")]
        let bundle = koushi_updates::native::running_bundle()
            .filter(|bundle| koushi_updates::native::is_replaceable(bundle));
        #[cfg(target_os = "macos")]
        let can_install = bundle.is_some();
        #[cfg(target_os = "windows")]
        let can_install = true;
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let can_install = false;
        #[cfg(feature = "updater-qa")]
        let qa_endpoint = std::env::var("KOUSHI_UPDATER_QA_ENDPOINT")
            .ok()
            .map(|endpoint| endpoint.trim().to_owned())
            .filter(|endpoint| !endpoint.is_empty());
        #[cfg(feature = "updater-qa")]
        if qa_endpoint
            .as_deref()
            .is_some_and(|endpoint| !endpoint.starts_with("http://127.0.0.1:"))
        {
            return None;
        }
        #[cfg(feature = "updater-qa")]
        let feeds = match qa_endpoint {
            Some(_) => Feeds::for_local_feed(key, version, can_install)?,
            None => Feeds::new(key, version, can_install)?,
        };
        #[cfg(not(feature = "updater-qa"))]
        let feeds = Feeds::new(key, version, can_install)?;
        Some(Self {
            feeds,
            version: version.to_owned(),
            #[cfg(target_os = "macos")]
            bundle,
            #[cfg(feature = "local-qa")]
            test_manifests,
            #[cfg(feature = "updater-qa")]
            qa_endpoint,
            tx,
        })
    }

    #[cfg(target_os = "macos")]
    fn install(&self, update: PendingUpdate<Release>) -> UpdateFuture<'static, Result<(), ()>> {
        let Some(bundle) = self.bundle.clone() else {
            return Box::pin(async { Err(()) });
        };
        if update.notification_only {
            return Box::pin(async { Err(()) });
        }
        let install = tokio::task::spawn_blocking(move || {
            let archive = update.bytes.ok_or(())?;
            koushi_updates::native::install(&bundle, &archive, &update.update)
        });
        Box::pin(async move { install.await.unwrap_or(Err(())) })
    }

    #[cfg(not(target_os = "macos"))]
    fn install(&self, _: PendingUpdate<Release>) -> UpdateFuture<'static, Result<(), ()>> {
        // On Windows the update is taken by `take_install_for_shutdown` and
        // started by `finish_install` after the client has shut down.
        Box::pin(async { Err(()) })
    }
}

/// Windows: after Core cleanup, launches a pending installer. Returns whether
/// the update failed and recorded a coarse diagnostic; a failed or timed-out
/// Core shutdown skips the launch.
#[cfg(any(target_os = "windows", test))]
pub fn finish_install_after_shutdown(
    has_pending_install: bool,
    stores_closed: bool,
    finish_install: impl FnOnce() -> bool,
) -> bool {
    if has_pending_install && (!stores_closed || !finish_install()) {
        koushi_diagnostics::record(koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Warn,
            "desktop.lifecycle",
            "windows_update_failed",
        ));
        true
    } else {
        false
    }
}

#[cfg(target_os = "windows")]
fn install_pending(update: PendingUpdate<Release>) -> Result<(), ()> {
    if update.notification_only {
        return Err(());
    }
    let archive = update.bytes.ok_or(())?;
    koushi_updates::native::install(&archive, &update.update)
}

impl Backend<Release> for Native {
    fn start(&self, work: Work<Release>) -> UpdateFuture<'static, Completion<Release>> {
        let feeds = self.feeds.clone();
        match work {
            Work::Check(prereleases) => {
                #[cfg(feature = "local-qa")]
                if let Some(manifests) = self.test_manifests.clone() {
                    return Box::pin(async move {
                        let target = TARGET.unwrap_or_default();
                        Completion::Check(
                            feeds.check_manifests(manifests.iter().map(Vec::as_slice), target),
                        )
                    });
                }
                #[cfg(feature = "updater-qa")]
                if let Some(endpoint) = self.qa_endpoint.clone() {
                    return Box::pin(async move {
                        let target = TARGET.unwrap_or_default();
                        Completion::Check(feeds.check(&[endpoint.as_str()], target).await)
                    });
                }
                Box::pin(async move {
                    let target = TARGET.unwrap_or_default();
                    Completion::Check(feeds.check(update_endpoints(prereleases), target).await)
                })
            }
            Work::Download(mut update) => Box::pin(async move {
                let archive = feeds.download(&update.update).await;
                Completion::Download(archive.map(|archive| {
                    update.bytes = Some(archive);
                    update
                }))
            }),
            Work::Install(update) => {
                let install = self.install(update);
                Box::pin(async move { Completion::Install(install.await) })
            }
        }
    }

    fn emit(&self, state: DesktopUpdateState) {
        let _ = self.tx.unbounded_send(UpdateMsg::State(state));
    }

    fn current_version(&self) -> &str {
        &self.version
    }

    fn restart(&self) {
        let _ = self.tx.unbounded_send(UpdateMsg::Restart);
    }
}

#[cfg(all(test, feature = "local-qa"))]
mod tests {
    use super::*;

    const TEST_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDE1Q0FGRDU2MTI5ODFENDUKUldSRkhaZ1NWdjNLRlRydzI2VGhma0pldHFwZllUbEd6L1o3Wm5pbVFnUDNtWmc2OVNCWGtiRG0=";
    const TEST_SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSRkhaZ1NWdjNLRlZ0MDM2bFUzaEFxT0U5MWNMVUpZZnRtZ0VKOFBXTGwvMDg2aGRFRWZXR094cHNPTGZUeW9nTUFrTlNpbHQzYW9mMHRaWFZJb29lWWtMUDFURUxuRFFZPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4NDU4MTMxCWZpbGU6dGVzdC5iaW4JdmVyc2lvbjoyLjAuMApGTWFxVWVaS3psR1VSd29QUjNsd29jclFPT2tEU1BsNlUrL2xoSDVjMFVRTzRUNnhYVG9EVUI1WlJUQnQwQXBnc1UrcWRTRDVGZzlGdjdTNHZGUVFEUT09Cg==";

    #[test]
    fn a_failed_core_shutdown_skips_the_windows_installer_and_records_a_diagnostic() {
        let _guard = koushi_diagnostics::test_support::lock();
        let mut launched = false;
        let cursor = koushi_diagnostics::test_support::detail_cursor();
        assert!(finish_install_after_shutdown(true, false, || {
            launched = true;
            true
        }));
        assert!(
            !launched,
            "the installer must not start after a failed shutdown"
        );
        let records = koushi_diagnostics::test_support::detail_records_since(cursor);
        assert!(records.iter().any(|record| {
            record.event.source == "desktop.lifecycle"
                && record.event.stage == "windows_update_failed"
        }));

        // A clean shutdown launches once; no pending install does nothing.
        let cursor = koushi_diagnostics::test_support::detail_cursor();
        let mut launched = false;
        assert!(!finish_install_after_shutdown(true, true, || {
            launched = true;
            true
        }));
        assert!(launched);
        let mut launched = false;
        assert!(!finish_install_after_shutdown(false, false, || {
            launched = true;
            true
        }));
        assert!(!launched);
        let records = koushi_diagnostics::test_support::detail_records_since(cursor);
        assert!(
            records
                .iter()
                .all(|record| record.event.stage != "windows_update_failed")
        );

        // An installer launch failure is recorded too.
        let cursor = koushi_diagnostics::test_support::detail_cursor();
        assert!(finish_install_after_shutdown(true, true, || false));
        let records = koushi_diagnostics::test_support::detail_records_since(cursor);
        assert!(records.iter().any(|record| {
            record.event.source == "desktop.lifecycle"
                && record.event.stage == "windows_update_failed"
        }));
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn windows_backend_offers_the_windows_artifact_for_install() {
        assert_eq!(TARGET, Some("windows-x86_64"));
        let manifest = serde_json::json!({
            "version": "2.0.0",
            "pub_date": "2026-01-01T00:00:00Z",
            "platforms": {
                "windows-x86_64": {
                    "signature": TEST_SIGNATURE,
                    "url": "https://github.com/shinaoka/koushi-matrix/releases/download/v2.0.0/Koushi-windows-x64-unsigned.exe",
                }
            }
        });
        let (tx, _rx) = mpsc::unbounded();
        let backend = Native::new(
            TEST_PUBLIC_KEY,
            "1.0.0",
            tx,
            Some(vec![serde_json::to_vec(&manifest).unwrap()]),
        )
        .expect("windows updater should be constructed");
        let Completion::Check(Ok(Some(candidate))) = backend.start(Work::Check(false)).await else {
            panic!("expected a newer Windows release candidate");
        };
        assert_eq!(candidate.version, "2.0.0");
        assert!(!candidate.notification_only);
        assert_eq!(candidate.release_url, None);

        let notification = PendingUpdate {
            version: candidate.version.clone(),
            notification_only: true,
            release_url: None,
            update: candidate.update.clone(),
            bytes: Some(b"installer".to_vec()),
        };
        assert_eq!(install_pending(notification), Err(()));
        let missing_bytes = PendingUpdate {
            version: candidate.version,
            notification_only: false,
            release_url: None,
            update: candidate.update,
            bytes: None,
        };
        assert_eq!(install_pending(missing_bytes), Err(()));
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn non_replaceable_backend_emits_notification_only_and_refuses_install() {
        let Some(target) = TARGET else {
            return;
        };
        let manifest = serde_json::json!({
            "version": "2.0.0",
            "pub_date": "2026-01-01T00:00:00Z",
            "platforms": {
                target: {
                    "signature": TEST_SIGNATURE,
                    "url": "https://github.com/shinaoka/koushi-matrix/releases/download/v2.0.0/Koushi.archive",
                }
            }
        });
        let (tx, _rx) = mpsc::unbounded();
        let backend = Native::new(
            TEST_PUBLIC_KEY,
            "1.0.0",
            tx,
            Some(vec![serde_json::to_vec(&manifest).unwrap()]),
        )
        .expect("native updater should be constructed even outside a replaceable bundle");

        let Completion::Check(Ok(Some(candidate))) = backend.start(Work::Check(false)).await else {
            panic!("expected a newer release candidate");
        };
        assert_eq!(candidate.version, "2.0.0");
        assert!(candidate.notification_only);
        assert_eq!(
            candidate.release_url.as_deref(),
            Some("https://github.com/shinaoka/koushi-matrix/releases/tag/v2.0.0")
        );

        let for_install = PendingUpdate {
            version: candidate.version.clone(),
            notification_only: candidate.notification_only,
            release_url: candidate.release_url.clone(),
            update: candidate.update.clone(),
            bytes: Some(b"archive".to_vec()),
        };
        assert!(matches!(
            backend.start(Work::Download(candidate)).await,
            Completion::Download(Err(()))
        ));
        assert!(matches!(
            backend.start(Work::Install(for_install)).await,
            Completion::Install(Err(()))
        ));
    }
}
