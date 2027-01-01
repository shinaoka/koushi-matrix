//! All signed-in accounts of the process. Core's `AccountRuntimeManager` owns
//! one runtime per account tab; this module runs it on a thread pool, watches
//! every tab, and tells the UI which tab to show and what to announce.
//!
//! The UI holds one [`Bridge`] at a time, for the tab it shows. The others go
//! on receiving messages in Core.

use std::{
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_channel::{mpsc, oneshot};
pub use koushi_core::account_runtime_manager::{
    AccountTabId, AccountTabStatus, AccountTabSummary, AccountTabsSnapshot,
};
use koushi_core::{
    CoreConnection, NativeArtifactPort, NativeArtifactRegistry,
    account_runtime_manager::{AccountRuntimeManager, TabSessionConflict},
    attention_delivery::{AttentionTracker, dispatch_attention_sound},
    settings::SettingsStore,
    store::StoreActor,
};
pub use koushi_key::{CredentialBackend, CredentialBackendErrorKind};
use koushi_protocol::{AccountCommand, AccountKey, AppCommand, CoreCommand};
use koushi_state::{
    AppState, DisplayPlatform, NativeAttentionSoundOutcome, NativeNotificationPayload, SessionState,
};
use koushi_store::CredentialStoreBackend;
#[cfg(feature = "local-qa")]
use koushi_store::FileCredentialStore;
use tokio::task::JoinHandle;

use crate::{Bridge, BridgeMsg};

pub(crate) const PLATFORM: DisplayPlatform = if cfg!(target_os = "macos") {
    DisplayPlatform::Macos
} else if cfg!(target_os = "windows") {
    DisplayPlatform::Windows
} else {
    DisplayPlatform::Linux
};

/// The tab strip is refreshed at most this often.
const TABS_INTERVAL: Duration = Duration::from_millis(50);

pub enum AccountsMsg {
    Tabs(AccountTabsSnapshot),
    /// Show this tab: call [`Accounts::open`] and drop the previous bridge.
    Show(AccountTabId),
    /// A signed-out account's tab was answered with another account.
    IdentityMismatch,
    Banner(Banner),
    /// Play the alert sound and answer with what happened.
    Sound(oneshot::Sender<NativeAttentionSoundOutcome>),
    /// Take the banners of this tab away.
    ClearBanners(AccountTabId),
    /// A close request settled: whether the tab was removed.
    CloseResult {
        tab: AccountTabId,
        closed: bool,
    },
}

/// A banner and the account it was raised for.
#[derive(Clone)]
pub struct Banner {
    pub tab: AccountTabId,
    pub account: AccountKey,
    pub payload: NativeNotificationPayload,
}

pub(crate) struct Inner {
    pub(crate) manager: Arc<AccountRuntimeManager>,
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) uses_system_credential_store: bool,
    local_only: bool,
    tx: mpsc::UnboundedSender<AccountsMsg>,
    /// Tab changes happen one after another.
    changes: tokio::sync::Mutex<()>,
    watchers: tokio::sync::Mutex<Vec<JoinHandle<()>>>,
    tabs_changed: tokio::sync::Notify,
    tracker: Mutex<AttentionTracker>,
    sound: tokio::sync::Mutex<()>,
    focused: AtomicBool,
    focus_generation: AtomicU64,
    paste_dir: PathBuf,
}

/// Who else may open the stores under the data folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreRoot {
    /// Another process may: the SDK's cross-process store locks stay on.
    Shared,
    /// Only this process, for as long as it runs: the caller holds the lock on
    /// the data folder and has kept the Tauri client out. The SDK's store locks
    /// are switched off, so no lease is renewed while the client is idle
    /// (#2692).
    Exclusive,
}

/// Where the accounts' credentials are kept.
pub enum Credentials {
    /// The system's store, such as the Keychain.
    System(Arc<dyn CredentialBackend>),
    /// Plain files in the data folder, for checks against a disposable server
    /// on this computer. No other server is allowed with them.
    #[cfg(feature = "local-qa")]
    Files,
}

impl Credentials {
    fn is_local_only(&self) -> bool {
        !matches!(self, Self::System(_))
    }

    fn open(self, data_dir: &Path, root: StoreRoot) -> std::io::Result<StoreActor> {
        Ok(match self {
            Self::System(backend) => {
                let store = StoreActor::with_os_backend(data_dir, backend);
                match root {
                    StoreRoot::Shared => store,
                    StoreRoot::Exclusive => store.with_exclusive_store_root(),
                }
            }
            // Checks may reuse a folder, so `root` is not listened to.
            #[cfg(feature = "local-qa")]
            Self::Files => {
                let dir = data_dir.join("credentials");
                std::fs::create_dir_all(&dir)?;
                StoreActor::with_backend(
                    CredentialStoreBackend::FileDir(FileCredentialStore::new(dir)),
                    data_dir,
                )
            }
        })
    }
}

pub struct Accounts {
    tokio: Option<tokio::runtime::Runtime>,
    pub(crate) inner: Arc<Inner>,
}

/// How a tab change is asked for.
enum Change {
    Select(AccountTabId),
    Add,
    /// Close the tab, be it an unused sign-in tab or a signed-out account.
    Close(AccountTabId),
}

const PASTED: &str = "pasted";
pub(crate) const OPENED: &str = "opened";

/// Files outside the encrypted stores: pictures pasted but not sent, and
/// attachments another application was asked to show. The caller owns the data
/// directory, so no other client uses them.
fn remove_plaintext(data_dir: &Path) {
    for name in [PASTED, OPENED] {
        let _ = std::fs::remove_dir_all(data_dir.join(name));
    }
}

/// A directory only this user can enter.
pub fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

impl Accounts {
    /// [`Self::start_in`] for a data folder that others may open too.
    pub fn start(
        data_dir: PathBuf,
        credentials: Credentials,
    ) -> std::io::Result<(Self, mpsc::UnboundedReceiver<AccountsMsg>)> {
        Self::start_in(data_dir, StoreRoot::Shared, credentials)
    }

    /// Seeds signed-out saved account tabs into `data_dir` so local-QA and
    /// integration tests can exercise the real `restore` / `select` / `close`
    /// path without a live homeserver.
    #[cfg(feature = "local-qa")]
    pub fn seed_saved_tabs(
        data_dir: &Path,
        accounts: &[(&str, &str)],
        selected: Option<&str>,
    ) -> std::io::Result<()> {
        let store = Credentials::Files.open(data_dir, StoreRoot::Shared)?;
        for (account_key, homeserver) in accounts {
            let is_selected = selected == Some(*account_key);
            store
                .ensure_saved_account_tab(
                    &AccountKey((*account_key).to_owned()),
                    homeserver,
                    is_selected,
                )
                .map_err(|err| std::io::Error::other(format!("seed saved tab failed: {err:?}")))?;
        }
        Ok(())
    }

    /// Opens the stores in `data_dir`. Saved accounts come back with
    /// [`Self::restore`].
    pub fn start_in(
        data_dir: PathBuf,
        root: StoreRoot,
        credentials: Credentials,
    ) -> std::io::Result<(Self, mpsc::UnboundedReceiver<AccountsMsg>)> {
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("koushi-core")
            .thread_stack_size(8 * 1024 * 1024)
            .build()?;
        let local_only = credentials.is_local_only();
        let store = credentials.open(&data_dir, root)?;
        let uses_system_credential_store = matches!(
            store.credential_store_backend(),
            CredentialStoreBackend::OsKeychain(_)
        );
        remove_plaintext(&data_dir);
        let (tx, rx) = mpsc::unbounded();
        let guard = tokio.enter();
        let manager = Arc::new(AccountRuntimeManager::new(
            store,
            SettingsStore::new(&data_dir),
            Arc::new(|| Arc::new(NativeArtifactRegistry::new()) as Arc<dyn NativeArtifactPort>),
        ));
        drop(guard);
        let inner = Arc::new(Inner {
            manager,
            runtime: tokio.handle().clone(),
            uses_system_credential_store,
            local_only,
            tx,
            changes: Default::default(),
            watchers: Default::default(),
            tabs_changed: Default::default(),
            tracker: Mutex::new({
                let tracker = AttentionTracker::new(PLATFORM);
                #[cfg(target_os = "linux")]
                let tracker = tracker.with_sound_backend();
                tracker
            }),
            sound: Default::default(),
            focused: AtomicBool::new(false),
            focus_generation: AtomicU64::new(0),
            paste_dir: data_dir.join(PASTED),
        });
        tokio.spawn(publish_tabs(Arc::downgrade(&inner)));
        Ok((
            Self {
                tokio: Some(tokio),
                inner,
            },
            rx,
        ))
    }

    /// Brings every saved account back, then asks for the one last used.
    pub fn restore(&self) {
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            let _change = inner.changes.lock().await;
            // A store that cannot be read leaves the sign-in tab to show.
            let _ = inner.manager.restore_saved_accounts().await;
            inner.watch().await;
            inner.show_selected().await;
        });
    }

    /// The bridge to the selected tab.
    pub fn open(&self) -> (Bridge, mpsc::UnboundedReceiver<BridgeMsg>) {
        self.inner.open()
    }

    pub fn tabs(&self) -> AccountTabsSnapshot {
        self.inner.manager.tabs_snapshot()
    }

    pub fn select(&self, tab: AccountTabId) {
        self.change(Change::Select(tab));
    }

    /// Opens a sign-in tab, or returns to the one already open.
    pub fn add(&self) {
        self.change(Change::Add);
    }

    /// Closes an unused sign-in tab, or removes a signed-out account from this
    /// device. A signed-in account is left alone.
    pub fn close(&self, tab: AccountTabId) {
        self.change(Change::Close(tab));
    }

    fn change(&self, change: Change) {
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(inner.change(change));
    }

    /// Whether the window has the focus. Only the shown account counts as
    /// being looked at.
    pub fn set_focused(&self, focused: bool) {
        self.inner.focused.store(focused, Ordering::Relaxed);
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            let _change = inner.changes.lock().await;
            let tab = inner.manager.selected_tab_id();
            inner
                .observe_focus(&tab, inner.focused.load(Ordering::Relaxed))
                .await;
        });
    }

    /// Whether `banner` still belongs to the account signed in on its tab.
    pub fn is_current(&self, banner: &Banner) -> bool {
        self.inner
            .manager
            .tab_descriptors()
            .iter()
            .any(|tab| tab.id == banner.tab && tab.account_key.as_ref() == Some(&banner.account))
    }

    /// Stops every account and waits for the stores to close. Returns whether
    /// every store closed cleanly before the deadline.
    pub fn shutdown(&mut self) -> bool {
        let Some(tokio) = self.tokio.take() else {
            return true;
        };
        let inner = Arc::clone(&self.inner);
        let closed = tokio.block_on(async {
            inner.stop_watching().await;
            // Core closes its stores once told to; it would otherwise wait for
            // every connection of this process to be dropped.
            for (_, connection) in inner.manager.tab_connections_without_events() {
                let request_id = connection.next_request_id();
                let stop = CoreCommand::App(AppCommand::Shutdown { request_id });
                let _ = connection.command(stop).await;
            }
            match tokio::time::timeout(
                Duration::from_secs(10),
                inner.manager.shutdown_all_checked(),
            )
            .await
            {
                Ok(Ok(())) => true,
                Ok(Err(_)) | Err(_) => {
                    koushi_diagnostics::record(koushi_diagnostics::DiagnosticEvent::new(
                        koushi_diagnostics::DiagnosticLevel::Warn,
                        "core.account_runtime_manager",
                        "shutdown_incomplete",
                    ));
                    false
                }
            }
        });
        tokio.shutdown_timeout(Duration::from_secs(2));
        // Here and not on drop: macOS ends the process without dropping.
        if let Some(data_dir) = self.inner.paste_dir.parent() {
            remove_plaintext(data_dir);
        }
        closed
    }
}

impl Drop for Accounts {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Inner {
    fn open(self: &Arc<Self>) -> (Bridge, mpsc::UnboundedReceiver<BridgeMsg>) {
        let _guard = self.runtime.enter();
        let tab = self.manager.selected_tab_id();
        // Neither can fail: the selected tab exists for as long as Core runs.
        let commands = self.manager.tab_connection_without_events(&tab);
        let events = self.manager.tab_connection(&tab);
        let (commands, events) = commands.zip(events).expect("the selected tab exists");
        let weak = Arc::downgrade(self);
        let attach = {
            let (weak, tab) = (weak.clone(), tab.clone());
            Arc::new(move || weak.upgrade()?.manager.tab_connection(&tab))
        };
        let own = tab.clone();
        let open_elsewhere = Arc::new(move |homeserver: &str, username: &str| {
            let Some(inner) = weak.upgrade() else {
                return false;
            };
            let Some(existing) = inner
                .manager
                .account_tab_for_existing_password_login(&own, homeserver, username)
            else {
                return false;
            };
            let runtime = inner.runtime.clone();
            runtime.spawn(inner.change(Change::Select(existing)));
            true
        });
        Bridge::over(
            self.runtime.clone(),
            commands,
            events,
            attach,
            open_elsewhere,
            self.local_only,
            tab,
            Arc::downgrade(self),
            self.paste_dir.clone(),
        )
    }

    pub(crate) fn select(self: &Arc<Self>, tab: AccountTabId) {
        self.runtime
            .spawn(Arc::clone(self).change(Change::Select(tab)));
    }

    /// Boxed, because a watcher can start a change, which starts watchers.
    fn change(self: Arc<Self>, change: Change) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move { self.change_now(change).await })
    }

    async fn change_now(self: &Arc<Self>, change: Change) {
        let _change = self.changes.lock().await;
        let before = self.manager.selected_tab_id();
        // A closing runtime waits for its last connection to go.
        self.stop_watching().await;
        // On failure the selection has not moved, and the UI stays as it is.
        match change {
            Change::Select(tab) => {
                let _ = self.manager.select_tab(&tab).await;
            }
            Change::Add => {
                let _ = self.manager.add_account_tab().await;
            }
            Change::Close(tab) => {
                let unused = self.manager.cancel_add_account_tab(&tab).await;
                let closed = matches!(unused, Ok(true))
                    || matches!(self.manager.remove_signed_out_tab(&tab).await, Ok(true));
                if closed {
                    self.tracker.lock().unwrap().forget(&tab);
                    self.send(AccountsMsg::ClearBanners(tab.clone()));
                }
                self.send(AccountsMsg::CloseResult { tab, closed });
            }
        }
        self.watch().await;
        if self.manager.selected_tab_id() != before {
            self.observe_focus(&before, false).await;
            self.show_selected().await;
        }
    }

    async fn show_selected(&self) {
        let tab = self.manager.selected_tab_id();
        self.observe_focus(&tab, self.focused.load(Ordering::Relaxed))
            .await;
        self.send(AccountsMsg::Tabs(self.manager.tabs_snapshot()));
        self.send(AccountsMsg::Show(tab));
    }

    async fn observe_focus(&self, tab: &AccountTabId, focused: bool) {
        let Some(connection) = self.manager.tab_connection_without_events(tab) else {
            return;
        };
        let observation_generation = self.focus_generation.fetch_add(1, Ordering::Relaxed) + 1;
        let request_id = connection.next_request_id();
        let _ = connection
            .command(CoreCommand::App(AppCommand::ObserveNativeWindowFocus {
                request_id,
                focused,
                observation_generation,
            }))
            .await;
    }

    async fn stop_watching(&self) {
        for watcher in std::mem::take(&mut *self.watchers.lock().await) {
            watcher.abort();
            let _ = watcher.await;
        }
    }

    async fn watch(self: &Arc<Self>) {
        self.stop_watching().await;
        let mut watchers = self.watchers.lock().await;
        for (tab, connection) in self.manager.tab_connections_without_events() {
            watchers.push(
                self.runtime
                    .spawn(Arc::clone(self).watch_tab(tab.id, connection)),
            );
        }
        self.tabs_changed.notify_one();
    }

    /// Follows one account for as long as its tab exists, shown or not.
    async fn watch_tab(self: Arc<Self>, tab: AccountTabId, mut connection: CoreConnection) {
        let mut state = connection.snapshot();
        let mut pictured = None;
        let mut last_projection = self.manager.tab_projection(&tab);
        loop {
            self.settle(&tab, &mut connection, &state).await;
            picture(&mut connection, &state, &mut pictured).await;
            self.deliver(&tab, &state);
            // Only a change in this tab's small summary projection wakes the
            // account strip; unrelated snapshot churn does not.
            let projection = self.manager.tab_projection(&tab);
            if projection != last_projection {
                last_projection = projection;
                self.tabs_changed.notify_one();
            }
            match connection.next_versioned_snapshot().await {
                Some(next) => state = next.state,
                None => return,
            }
        }
    }

    async fn settle(
        self: &Arc<Self>,
        tab: &AccountTabId,
        connection: &mut CoreConnection,
        state: &AppState,
    ) {
        match self
            .manager
            .settle_tab_session(tab, connection, &state.session)
            .await
        {
            // The change stops this watcher, so it cannot run inside it.
            Some(TabSessionConflict::SignedInElsewhere(existing)) => {
                let this = Arc::clone(self);
                self.runtime.spawn(this.change(Change::Select(existing)));
            }
            Some(TabSessionConflict::IdentityMismatch) => self.send(AccountsMsg::IdentityMismatch),
            None => {}
        }
    }

    fn deliver(self: &Arc<Self>, tab: &AccountTabId, state: &AppState) {
        let delivery = self
            .tracker
            .lock()
            .unwrap()
            .observe(tab, state, Instant::now());
        if delivery.clear {
            self.send(AccountsMsg::ClearBanners(tab.clone()));
        }
        if let (Some(payload), Some(info)) = (delivery.banner, state.session.account_info()) {
            self.send(AccountsMsg::Banner(Banner {
                tab: tab.clone(),
                account: AccountKey(info.user_id.clone()),
                payload,
            }));
        }
        if delivery.sound {
            self.runtime.spawn(Arc::clone(self).sound(tab.clone()));
        }
    }

    async fn sound(self: Arc<Self>, tab: AccountTabId) {
        let Some(connection) = self.manager.tab_connection(&tab) else {
            return;
        };
        let play = || async {
            let (done, outcome) = oneshot::channel();
            self.send(AccountsMsg::Sound(done));
            outcome.await.unwrap_or(NativeAttentionSoundOutcome::Failed)
        };
        let (outcome, _) = dispatch_attention_sound(connection, play, &self.sound).await;
        if outcome == NativeAttentionSoundOutcome::Played {
            self.tracker.lock().unwrap().sound_played(Instant::now());
        }
    }

    fn send(&self, msg: AccountsMsg) {
        // A closed channel means the app is exiting; there is no one to tell.
        let _ = self.tx.unbounded_send(msg);
    }
}

async fn publish_tabs(inner: std::sync::Weak<Inner>) {
    let mut last = None;
    loop {
        let Some(this) = inner.upgrade() else { return };
        this.tabs_changed.notified().await;
        let tabs = this.manager.tabs_snapshot();
        if last.as_ref() != Some(&tabs) && !tabs.tabs.is_empty() {
            last = Some(tabs.clone());
            this.send(AccountsMsg::Tabs(tabs));
        }
        drop(this);
        tokio::time::sleep(TABS_INTERVAL).await;
    }
}

/// Asks once for the account's own picture, which its tab shows also while
/// none of its rooms are on screen.
async fn picture(connection: &mut CoreConnection, state: &AppState, asked: &mut Option<String>) {
    let mxc_uri = match (&state.session, &state.profile.own.avatar) {
        (SessionState::Ready(_), Some(avatar)) => &avatar.mxc_uri,
        _ => return,
    };
    if asked.as_ref() == Some(mxc_uri) {
        return;
    }
    *asked = Some(mxc_uri.clone());
    let command = AccountCommand::DownloadAvatarThumbnail {
        request_id: connection.next_request_id(),
        mxc_uri: mxc_uri.clone(),
    };
    // Without it the tab keeps the initial.
    let _ = connection.command(CoreCommand::Account(command)).await;
}

#[cfg(all(test, feature = "local-qa"))]
mod tests {
    use super::*;
    use koushi_protocol::SessionKeyId;

    /// Whether the SDK store configuration Core hands to a client of `store`
    /// is the single-process one.
    fn single_process(store: &StoreActor) -> bool {
        let key = SessionKeyId {
            homeserver: "https://example.invalid".into(),
            user_id: "@synthetic:example.invalid".into(),
            device_id: "SYNTHETIC".into(),
        };
        let config = store.account_store_config(&key).unwrap();
        config.store_config.is_exclusive_store_root()
    }

    /// #2692.
    #[test]
    fn only_an_exclusive_system_store_is_single_process() {
        let system =
            || Credentials::System(Arc::new(koushi_key::InMemoryCredentialBackend::default()));
        for (tag, credentials, root, single) in [
            ("exclusive", system(), StoreRoot::Exclusive, true),
            ("shared", system(), StoreRoot::Shared, false),
            ("files", Credentials::Files, StoreRoot::Exclusive, false),
            ("files-shared", Credentials::Files, StoreRoot::Shared, false),
        ] {
            let dir =
                std::env::temp_dir().join(format!("koushi-gpui-root-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let store = credentials.open(&dir, root).unwrap();
            assert_eq!(single_process(&store), single, "{tag}");
            drop(store);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_bridge_tells_the_system_credential_store_from_files() {
        for (tag, credentials, system) in [
            (
                "system",
                // Memory stands in for the system's store.
                Credentials::System(Arc::new(koushi_key::InMemoryCredentialBackend::default())),
                true,
            ),
            ("files", Credentials::Files, false),
        ] {
            let dir = std::env::temp_dir()
                .join(format!("koushi-gpui-store-{tag}-{}", std::process::id()));
            let (mut accounts, _events) = Accounts::start(dir.clone(), credentials).unwrap();
            let (bridge, _rx) = accounts.open();
            assert_eq!(bridge.uses_system_credential_store(), system, "{tag}");
            drop(bridge);
            accounts.shutdown();
            drop(accounts);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn shutdown_reports_incomplete_core_cleanup() {
        let _guard = koushi_diagnostics::test_support::lock();
        let dir = std::env::temp_dir().join(format!("koushi-gpui-shutdown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut accounts, _events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        accounts.inner.manager.abort_tab_shutdown_for_testing();
        let cursor = koushi_diagnostics::test_support::detail_cursor();
        assert!(!accounts.shutdown());
        let records = koushi_diagnostics::test_support::detail_records_since(cursor);
        assert!(records.iter().any(|record| {
            record.event.source == "core.account_runtime_manager"
                && record.event.stage == "shutdown_incomplete"
        }));
        drop(accounts);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn close_reports_when_the_tab_cannot_be_removed() {
        let dir = std::env::temp_dir().join(format!("koushi-gpui-close-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mut accounts, mut events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        let tab = AccountTabId::from_string(accounts.tabs().selected_tab_id);
        accounts.close(tab.clone());
        let start = Instant::now();
        let closed = 'result: loop {
            while let Ok(msg) = events.try_recv() {
                if let AccountsMsg::CloseResult {
                    tab: closed_tab,
                    closed,
                } = msg
                {
                    assert_eq!(closed_tab, tab);
                    break 'result closed;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out waiting for close result"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(!closed, "the last tab must stay");
        accounts.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_outside_the_stores_go_at_the_start_and_at_the_end() {
        let dir = std::env::temp_dir().join(format!("koushi-gpui-plain-{}", std::process::id()));
        let leave = || {
            for name in [PASTED, OPENED] {
                private_dir(&dir.join(name)).unwrap();
                std::fs::write(dir.join(name).join("synthetic.txt"), b"synthetic").unwrap();
            }
        };
        let left = || [PASTED, OPENED].map(|name| dir.join(name).exists());
        leave();
        let (mut accounts, _events) = Accounts::start(dir.clone(), Credentials::Files).unwrap();
        assert_eq!(left(), [false, false]);
        leave();
        // What the client calls when it quits.
        accounts.shutdown();
        assert_eq!(left(), [false, false]);
        drop(accounts);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
