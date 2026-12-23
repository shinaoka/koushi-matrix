//! Updates of the application itself. `koushi-updates` decides what may happen
//! next; this gives it the feeds and an application to replace.

#[cfg(target_os = "macos")]
pub use koushi_updates::native::relaunch_for_predecessor;
use std::sync::Arc;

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
}

/// What releases are called that run on this computer. `None` where none can
/// be installed yet.
const TARGET: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("darwin-aarch64")
} else {
    None
};

pub struct Updates {
    shared: Arc<Shared<Release>>,
    settings: watch::Receiver<AppSettingsValues>,
    runtime: tokio::runtime::Handle,
    tx: UnboundedSender<UpdateMsg>,
}

impl Updates {
    /// Checks at once and then daily, if the user wants that. Without the key
    /// that releases are signed with, or outside of an application that can be
    /// replaced, updates are unsupported and nothing is ever asked for.
    pub fn start(
        accounts: &Accounts,
        public_key: Option<&str>,
        version: &str,
    ) -> (Self, UnboundedReceiver<UpdateMsg>) {
        let (tx, rx) = mpsc::unbounded();
        let backend = public_key
            .and_then(|key| Native::new(key, version, tx.clone()))
            .filter(|_| TARGET.is_some());
        let shared = Arc::new(Shared::new(initial_state(backend.is_some())));
        let mut settings = accounts.inner.manager.subscribe_app_settings_updates();
        let runtime = accounts.inner.runtime.clone();
        let this = Self {
            shared: Arc::clone(&shared),
            settings: settings.clone(),
            runtime: runtime.clone(),
            tx,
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
        let _ = self.change(|lifecycle| lifecycle.begin_install());
    }

    /// Ends all work; an installation under way is finished first. For the end
    /// of the process, before the accounts stop.
    pub fn stop(&self) {
        self.runtime.block_on(self.shared.shutdown());
    }
}

struct Native {
    feeds: Feeds,
    version: String,
    #[cfg(target_os = "macos")]
    bundle: std::path::PathBuf,
    tx: UnboundedSender<UpdateMsg>,
}

impl Native {
    #[cfg(target_os = "macos")]
    fn new(key: &str, version: &str, tx: UnboundedSender<UpdateMsg>) -> Option<Self> {
        Some(Self {
            feeds: Feeds::new(key, version)?,
            version: version.to_owned(),
            bundle: koushi_updates::native::running_bundle()
                .filter(|bundle| koushi_updates::native::is_replaceable(bundle))?,
            tx,
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn new(_: &str, _: &str, _: UnboundedSender<UpdateMsg>) -> Option<Self> {
        None
    }

    #[cfg(target_os = "macos")]
    fn install(&self, update: PendingUpdate<Release>) -> UpdateFuture<'static, Result<(), ()>> {
        let bundle = self.bundle.clone();
        let install = tokio::task::spawn_blocking(move || {
            let archive = update.bytes.ok_or(())?;
            koushi_updates::native::install(&bundle, &archive, &update.update)
        });
        Box::pin(async move { install.await.unwrap_or(Err(())) })
    }

    #[cfg(not(target_os = "macos"))]
    fn install(&self, _: PendingUpdate<Release>) -> UpdateFuture<'static, Result<(), ()>> {
        Box::pin(async { Err(()) })
    }
}

impl Backend<Release> for Native {
    fn start(&self, work: Work<Release>) -> UpdateFuture<'static, Completion<Release>> {
        let feeds = self.feeds.clone();
        match work {
            Work::Check(prereleases) => Box::pin(async move {
                let target = TARGET.unwrap_or_default();
                Completion::Check(feeds.check(update_endpoints(prereleases), target).await)
            }),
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
