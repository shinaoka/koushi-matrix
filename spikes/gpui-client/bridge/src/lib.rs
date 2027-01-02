//! Headless bridge between the Koushi Rust core and the experimental GPUI
//! client (#2566). It owns the async runtime, forwards typed commands, and
//! turns Core events into messages a single-threaded UI can drain. It holds no
//! product semantics: every decision stays in `koushi-state`/`koushi-core`.

pub mod access_token;
pub mod accounts;
pub mod assistants;
pub mod delivery;
pub mod diagnostics;
pub mod documents;
pub mod drafts;
pub mod keys;
pub mod migration;
pub mod receipts;
pub mod rooms;
pub mod sign_in;
pub mod updates;

use std::{path::PathBuf, sync::Arc, time::Duration};

use futures_channel::mpsc;
pub use koushi_core::{
    AttachmentFetchFailure, FetchedAttachment, link_preview::extract_formatted_link_ranges,
    renderable_thumbnail::lookup_renderable_thumbnail, timeline::preview_formulas,
};
use koushi_core::{CoreCommandHandle, CoreConnection};
/// Reads the framing of a GIF without decoding it.
pub mod gif {
    pub use koushi_core::gif_provider::{
        count_gif_frames, extract_gif_first_frame, probe_gif_dimensions,
    };
}
pub use koushi_gpui_timeline::timeline;
pub use koushi_protocol as protocol;
use koushi_protocol::{
    AccountCommand, AccountKey, CoreCommand, CoreEvent, CoreFailure, InitialBackfillPolicy,
    PaginationDirection, RequestId, RoomCommand, TimelineCommand, TimelineEvent, TimelineKey,
    TimelineKind,
};
pub use koushi_state as state;
use koushi_state::{AppState, AuthSecret, ComposerDocument};

/// State deltas are coalesced to at most one snapshot per interval.
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(16);

/// One message for the UI thread, in Core order.
pub enum BridgeMsg {
    /// A newer application snapshot. Only the latest one matters.
    State(Arc<AppState>),
    Timeline(TimelineEvent),
    Failed {
        request_id: RequestId,
        failure: CoreFailure,
    },
    /// Any other Core event.
    Event(CoreEvent),
    /// Events were dropped; timelines must be replayed.
    Lagged,
}

pub use sign_in::{LoginRefusal, is_loopback};

/// Test-only Core owned by a [`Bridge::start_isolated`] bridge.
#[cfg(feature = "local-qa")]
pub struct IsolatedCore {
    runtime: Option<tokio::runtime::Runtime>,
    core: Option<Arc<koushi_core::CoreRuntime>>,
    /// Keeps the temporary data and credential directories alive.
    _stores: Option<koushi_core::runtime::IsolatedStores>,
}

#[cfg(feature = "local-qa")]
impl IsolatedCore {
    /// Injects reducer actions into Core, as an actor side effect would.
    pub fn inject_actions(&self, actions: Vec<koushi_state::AppAction>) {
        if let (Some(runtime), Some(core)) = (&self.runtime, &self.core) {
            runtime.block_on(core.inject_actions(actions));
        }
    }

    /// Pauses media preparation after the Preparing publication, for checks
    /// that need to observe it.
    pub fn install_preparation_barrier(
        &self,
    ) -> koushi_core::media_staging::PreparationBarrierForTesting {
        self.core
            .as_ref()
            .expect("isolated Core is running")
            .media_staging()
            .install_preparation_barrier_for_testing()
    }
}

#[cfg(feature = "local-qa")]
impl Drop for IsolatedCore {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

type Attach = Arc<dyn Fn() -> Option<CoreConnection> + Send + Sync>;
type OpenElsewhere = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// The way to one account. See [`accounts::Accounts`] for all of them.
pub struct Bridge {
    runtime: tokio::runtime::Handle,
    conn: Arc<CoreConnection>,
    commands: CoreCommandHandle,
    /// To the one task that submits commands, so that they arrive in the order
    /// they were sent: a key is forgotten before the account signs out.
    ordered: tokio::sync::mpsc::UnboundedSender<CoreCommand>,
    opened_dir: PathBuf,
    drafts: Option<drafts::Drafts>,
    pump: tokio::task::JoinHandle<()>,
    open_elsewhere: OpenElsewhere,
    local_only: bool,
    tab: accounts::AccountTabId,
    accounts: std::sync::Weak<accounts::Inner>,
    /// Set when this bridge is the whole client.
    owner: Option<accounts::Accounts>,
}

impl Bridge {
    /// Core over `data_dir` for a single account, without the others saved
    /// there. The bridge stops Core when it is dropped. For checks against a
    /// server on this computer: credentials go to files.
    #[cfg(feature = "local-qa")]
    pub fn start(data_dir: PathBuf) -> std::io::Result<(Self, mpsc::UnboundedReceiver<BridgeMsg>)> {
        let (accounts, _) = accounts::Accounts::start(data_dir, accounts::Credentials::Files)?;
        let (mut bridge, rx) = accounts.open();
        bridge.owner = Some(accounts);
        Ok((bridge, rx))
    }

    /// A single isolated Core with fresh temporary stores, for headless checks
    /// that stage files without a homeserver. The returned [`IsolatedCore`]
    /// keeps the runtime alive and injects reducer actions into it.
    #[cfg(feature = "local-qa")]
    pub fn start_isolated(
        paste_dir: PathBuf,
    ) -> std::io::Result<(Self, mpsc::UnboundedReceiver<BridgeMsg>, IsolatedCore)> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("koushi-core-test")
            .thread_stack_size(8 * 1024 * 1024)
            .build()?;
        let (bridge, rx, core, stores) = {
            let _guard = runtime.enter();
            let (core, stores) = koushi_core::CoreRuntime::start_isolated_with_event_capacity(64);
            let core = Arc::new(core);
            let commands = core.attach_without_events();
            let events = core.attach();
            let attach_core = Arc::clone(&core);
            let attach: Attach = Arc::new(move || Some(attach_core.attach()));
            let open_elsewhere: OpenElsewhere = Arc::new(|_, _| false);
            let tab = koushi_core::account_runtime_manager::AccountTabId::from_string(
                "account:@me:example.invalid".to_owned(),
            );
            let (bridge, rx) = Bridge::over(
                runtime.handle().clone(),
                commands,
                events,
                attach,
                open_elsewhere,
                true,
                tab,
                std::sync::Weak::new(),
                paste_dir,
            );
            (bridge, rx, core, stores)
        };
        Ok((
            bridge,
            rx,
            IsolatedCore {
                runtime: Some(runtime),
                core: Some(core),
                _stores: Some(stores),
            },
        ))
    }

    /// `conn` and `events` are connections of the account, `events` the one
    /// that receives them; `attach` makes further ones.
    /// `open_elsewhere` shows the tab of an account that is signed in already.
    #[allow(clippy::too_many_arguments)]
    fn over(
        runtime: tokio::runtime::Handle,
        conn: CoreConnection,
        events: CoreConnection,
        attach: Attach,
        open_elsewhere: OpenElsewhere,
        local_only: bool,
        tab: accounts::AccountTabId,
        accounts: std::sync::Weak<accounts::Inner>,
        paste_dir: PathBuf,
    ) -> (Self, mpsc::UnboundedReceiver<BridgeMsg>) {
        let conn = Arc::new(conn);
        let commands = conn.command_handle();
        let (ordered, mut submitted) = tokio::sync::mpsc::unbounded_channel();
        let handle = commands.clone();
        runtime.spawn(async move {
            while let Some(command) = submitted.recv().await {
                // A closed runtime means the app is exiting; there is no one
                // to tell.
                let _ = handle.command(command).await;
            }
        });
        let opened_dir = paste_dir.with_file_name(accounts::OPENED);
        let drafts = conn
            .begin_composer_draft_renderer_generation()
            .ok()
            .map(|generation| drafts::Drafts {
                conn: Arc::clone(&conn),
                // Upload staging attaches its own connection when it first
                // has a file.
                staging: Default::default(),
                attach,
                commands: commands.clone(),
                generation,
                runtime: runtime.clone(),
                paste_dir,
            });
        let (tx, rx) = mpsc::unbounded();
        let pump = runtime.spawn(pump(events, tx));
        (
            Self {
                runtime,
                conn,
                commands,
                ordered,
                opened_dir,
                drafts,
                pump,
                open_elsewhere,
                local_only,
                tab,
                accounts,
                owner: None,
            },
            rx,
        )
    }

    /// Submits the command built for a fresh request id, after those sent
    /// before, and returns that id.
    pub fn send(&self, build: impl FnOnce(RequestId) -> CoreCommand) -> RequestId {
        let id = self.conn.next_request_id();
        let _ = self.ordered.send(build(id));
        id
    }

    /// Whether the resolved credential store is the native OS backend.
    pub fn uses_system_credential_store(&self) -> bool {
        self.accounts
            .upgrade()
            .is_some_and(|accounts| accounts.uses_system_credential_store)
    }

    /// Where copies of attachments go that another application shows. Emptied
    /// when the client starts and when it ends.
    pub fn opened_dir(&self) -> &std::path::Path {
        &self.opened_dir
    }

    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(task);
    }

    pub fn snapshot(&self) -> AppState {
        self.conn.snapshot()
    }

    pub fn restore_last_session(&self) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::RestoreLastSession { request_id })
        })
    }

    /// Creates the identity of an account that has none. `password` answers a
    /// server that asks for it again. `passphrase` protects the backup next to
    /// the recovery key Core then reveals in its state; it is never the account
    /// password, which the server may know.
    pub fn bootstrap_identity(
        &self,
        password: Option<String>,
        passphrase: Option<String>,
    ) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::StartSessionBootstrap {
                request_id,
                flow_id: request_id.sequence,
                auth: password.map(AuthSecret::new),
                passphrase: passphrase.map(AuthSecret::new),
            })
        })
    }

    pub fn confirm_recovery_key_saved(&self, flow_id: u64) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::ConfirmSessionBootstrapSaved {
                request_id,
                flow_id,
            })
        })
    }

    /// Verifies this device with the account's recovery key or passphrase.
    pub fn recover(&self, secret: String) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::SubmitRecovery {
                request_id,
                request: koushi_state::RecoveryRequest {
                    secret: AuthSecret::new(secret),
                },
            })
        })
    }

    /// The recovery key in this computer's credential store.
    pub fn kept_recovery_key(
        &self,
        operation: koushi_protocol::command::KeptRecoveryKeyOperation,
    ) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::KeptRecoveryKey {
                request_id,
                operation,
            })
        })
    }

    pub fn recovery_key_question(
        &self,
        step: koushi_protocol::command::RecoveryKeyQuestionStep,
    ) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::RecoveryKeyQuestion { request_id, step })
        })
    }

    /// `recover` and `recover_backup`, keeping the key if it is the right one.
    pub fn recover_and_keep(&self, secret: String) -> RequestId {
        self.kept_recovery_key(
            koushi_protocol::command::KeptRecoveryKeyOperation::RecoverAndKeep {
                request: koushi_state::RecoveryRequest {
                    secret: AuthSecret::new(secret),
                },
            },
        )
    }

    /// Replaces the account's encryption identity with one of this device.
    /// Nothing is deleted before the server approved it.
    pub fn reset_identity(&self) -> RequestId {
        self.send(|request_id| CoreCommand::Account(AccountCommand::ResetIdentity { request_id }))
    }

    /// Answers the approval `reset` waits for: with the password, or without
    /// one when the user approves on the server's own page.
    pub fn approve_identity_reset(&self, reset: u64, password: Option<String>) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::SubmitIdentityResetAuth {
                request_id,
                flow_id: reset,
                request: match password {
                    Some(password) => koushi_state::IdentityResetAuthRequest::UiaaPassword {
                        password: AuthSecret::new(password),
                    },
                    None => koushi_state::IdentityResetAuthRequest::OAuthApproved,
                },
            })
        })
    }

    pub fn cancel_identity_reset(&self, reset: u64) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::CancelIdentityReset {
                request_id,
                flow_id: reset,
            })
        })
    }

    /// Creates the backup of a signed-in account and its recovery key, which
    /// Core then reveals in its state.
    pub fn create_recovery_key(
        &self,
        intent: koushi_state::SecureBackupSetupIntent,
        passphrase: Option<String>,
    ) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::BootstrapSecureBackup {
                request_id,
                request: koushi_protocol::command::SecureBackupSetupRequest {
                    passphrase: passphrase.map(AuthSecret::new),
                    recovery_key_destination_requested: false,
                    intent,
                },
            })
        })
    }

    /// Unlocks the existing backup of a signed-in account.
    pub fn recover_backup(&self, secret: String) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::RecoverSecureBackup {
                request_id,
                request: koushi_state::RecoveryRequest {
                    secret: AuthSecret::new(secret),
                },
            })
        })
    }

    pub fn retry_backup_inspection(&self) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::RetrySecureBackupInspection { request_id })
        })
    }

    /// The user keeps the key that request `reveal` revealed.
    pub fn confirm_new_recovery_key(&self, reveal: u64) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::ConfirmSecureBackupRecoveryKeySaved {
                request_id,
                reveal_request_id: reveal,
            })
        })
    }

    /// Draft leases, submissions and uploads; `None` if Core refused a
    /// renderer generation.
    pub fn drafts(&self) -> Option<drafts::Drafts> {
        self.drafts.clone()
    }

    pub fn set_typing(&self, key: TimelineKey, is_typing: bool) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Timeline(TimelineCommand::SetTyping {
                request_id,
                key,
                is_typing,
            })
        })
    }

    pub fn query_mentions(
        &self,
        account_key: AccountKey,
        room_id: String,
        surface: koushi_state::MentionSurface,
        query: String,
    ) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Room(RoomCommand::QueryMentionCandidates {
                request_id,
                account_key,
                room_id,
                surface,
                query,
            })
        })
    }

    /// Replaces the text of `event_id` with `document`.
    pub fn edit_message(
        &self,
        key: TimelineKey,
        event_id: String,
        document: ComposerDocument,
    ) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Timeline(TimelineCommand::EditText {
                request_id,
                key,
                event_id,
                document,
            })
        })
    }

    /// Signs in again after the server ended the session softly.
    pub fn soft_logout_reauth(&self, password: String) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::SoftLogoutReauth {
                request_id,
                password: AuthSecret::new(password),
            })
        })
    }

    pub fn logout(&self) -> RequestId {
        self.send(|request_id| CoreCommand::Account(AccountCommand::Logout { request_id }))
    }

    pub fn select_room(&self, room_id: String) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Room(RoomCommand::SelectRoom {
                request_id,
                room_id,
            })
        })
    }

    pub fn paginate(&self, key: TimelineKey, direction: PaginationDirection) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Timeline(TimelineCommand::Paginate {
                request_id,
                key,
                direction,
                event_count: 50,
            })
        })
    }

    /// Moves the bounded window of `key` back to the newest messages.
    pub fn return_to_live(&self, key: TimelineKey) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Timeline(TimelineCommand::ReturnToLive { request_id, key })
        })
    }

    /// Asks Core for the current rows of `key`, starting its actor for a room.
    /// Thread timelines are started by `OpenThread` and only replayed here.
    pub fn subscribe(&self, key: TimelineKey) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Timeline(if matches!(key.kind, TimelineKind::Thread { .. }) {
                TimelineCommand::EnsureSubscribed {
                    request_id,
                    key,
                    replay_existing: true,
                }
            } else {
                TimelineCommand::Subscribe {
                    request_id,
                    key,
                    initial_backfill: InitialBackfillPolicy::Disabled,
                }
            })
        })
    }

    /// Sends `document`, as a rich reply when `in_reply_to` is set.
    pub fn send_message(
        &self,
        key: TimelineKey,
        document: ComposerDocument,
        in_reply_to: Option<String>,
    ) -> RequestId {
        self.send(|request_id| {
            let transaction_id = format!(
                "gpui-{}-{}-{}",
                std::process::id(),
                request_id.connection_id.0,
                request_id.sequence
            );
            CoreCommand::Timeline(match in_reply_to {
                Some(in_reply_to_event_id) => TimelineCommand::SendReply {
                    request_id,
                    key,
                    transaction_id,
                    in_reply_to_event_id,
                    document,
                },
                None => TimelineCommand::SendText {
                    request_id,
                    key,
                    transaction_id,
                    document,
                },
            })
        })
    }

    /// Downloads (or finds cached) an attachment and passes it to `done`.
    pub fn fetch_attachment(
        &self,
        room_id: String,
        event_id: String,
        thumbnail: bool,
        done: impl FnOnce(Result<FetchedAttachment, AttachmentFetchFailure>) + Send + 'static,
    ) {
        let conn = Arc::clone(&self.conn);
        self.spawn(async move { done(conn.fetch_attachment(room_id, event_id, thumbnail).await) });
    }

    /// Stops Core, if this bridge started it, and waits for its stores to close.
    pub fn shutdown(&mut self) {
        if let Some(mut accounts) = self.owner.take() {
            accounts.shutdown();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        // A closing account waits for every connection to it.
        self.pump.abort();
        self.shutdown();
    }
}

/// The key of the signed-in account, once it is known.
pub fn account_key(state: &AppState) -> Option<AccountKey> {
    use koushi_state::SessionState::{Locked, Ready};
    match &state.session {
        Ready(info) | Locked(info) => Some(AccountKey(info.user_id.clone())),
        _ => None,
    }
}

async fn pump(mut conn: CoreConnection, tx: mpsc::UnboundedSender<BridgeMsg>) {
    let mut dirty = true;
    let mut tick = tokio::time::interval(SNAPSHOT_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let msg = tokio::select! {
            biased;
            event = conn.recv_event() => match event {
                Ok(CoreEvent::StateDelta(_)) => {
                    dirty = true;
                    continue;
                }
                Ok(CoreEvent::Timeline(event)) => BridgeMsg::Timeline(event),
                Ok(CoreEvent::OperationFailed { request_id, failure }) => {
                    BridgeMsg::Failed { request_id, failure }
                }
                Ok(event) => BridgeMsg::Event(event),
                // Zero skipped events means the stream is closed.
                Err(lag) if lag.skipped == 0 => return,
                Err(_) => {
                    dirty = true;
                    BridgeMsg::Lagged
                }
            },
            _ = tick.tick(), if dirty => {
                dirty = false;
                BridgeMsg::State(Arc::new(conn.snapshot()))
            }
        };
        if tx.unbounded_send(msg).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_loopback;

    #[test]
    fn only_loopback_homeservers_are_accepted() {
        for ok in [
            "http://127.0.0.1:8008",
            "http://localhost:1/",
            "http://[::1]:80",
            "localhost",
        ] {
            assert!(is_loopback(ok), "{ok}");
        }
        for no in [
            "https://example.invalid",
            "http://localhost.example.invalid",
            "http://localhost@example.invalid",
            "http://127.0.0.1.example.invalid",
            "http://example.invalid/localhost",
            "",
        ] {
            assert!(!is_loopback(no), "{no}");
        }
    }
}
