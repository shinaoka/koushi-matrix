//! Headless bridge between the Koushi Rust core and the experimental GPUI
//! client (#2566). It owns the async runtime, forwards typed commands, and
//! turns Core events into messages a single-threaded UI can drain. It holds no
//! product semantics: every decision stays in `koushi-state`/`koushi-core`.

pub mod drafts;
pub mod keys;
pub mod timeline;

use std::{path::PathBuf, sync::Arc, time::Duration};

use futures_channel::mpsc;
pub use koushi_core::{
    AttachmentFetchFailure, FetchedAttachment, renderable_thumbnail::lookup_renderable_thumbnail,
};
use koushi_core::{CoreCommandHandle, CoreConnection, CoreRuntime};
pub use koushi_protocol as protocol;
use koushi_protocol::{
    AccountCommand, AccountKey, AppCommand, CoreCommand, CoreEvent, CoreFailure,
    InitialBackfillPolicy, PaginationDirection, RequestId, RoomCommand, TimelineCommand,
    TimelineEvent, TimelineKey, TimelineKind,
};
pub use koushi_state as state;
use koushi_state::{AppState, AuthSecret, ComposerDocument, DisplayPlatform, LoginRequest};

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoginRefusal {
    /// This experiment only talks to disposable local homeservers.
    NotLoopback,
}

pub struct Bridge {
    tokio: Option<tokio::runtime::Runtime>,
    core: Option<Arc<CoreRuntime>>,
    conn: Arc<CoreConnection>,
    commands: CoreCommandHandle,
    drafts: Option<drafts::Drafts>,
}

impl Bridge {
    /// Starts Core over `data_dir`. Credentials go to a file store inside it,
    /// which is why sign-in is restricted to loopback homeservers.
    pub fn start(data_dir: PathBuf) -> std::io::Result<(Self, mpsc::UnboundedReceiver<BridgeMsg>)> {
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("koushi-core")
            .thread_stack_size(8 * 1024 * 1024)
            .build()?;
        let credentials = data_dir.join("credentials");
        let paste_dir = data_dir.join("pasted");
        std::fs::create_dir_all(&credentials)?;
        let guard = tokio.enter();
        let core = Arc::new(CoreRuntime::start_with_data_dir_and_file_credentials(
            data_dir,
            credentials,
        ));
        let events = core.attach();
        let conn = Arc::new(core.attach_without_events());
        // Upload staging attaches its own connection when it first has a file.
        let staging = Arc::new(tokio::sync::Mutex::new(None));
        drop(guard);
        let commands = conn.command_handle();
        let (tx, rx) = mpsc::unbounded();
        tokio.spawn(pump(events, tx));
        let drafts = conn
            .begin_composer_draft_renderer_generation()
            .ok()
            .map(|generation| drafts::Drafts {
                conn: Arc::clone(&conn),
                staging,
                core: Arc::downgrade(&core),
                commands: commands.clone(),
                generation,
                runtime: tokio.handle().clone(),
                paste_dir,
            });
        Ok((
            Self {
                tokio: Some(tokio),
                core: Some(core),
                conn,
                commands,
                drafts,
            },
            rx,
        ))
    }

    /// Submits the command built for a fresh request id and returns that id.
    pub fn send(&self, build: impl FnOnce(RequestId) -> CoreCommand) -> RequestId {
        let id = self.conn.next_request_id();
        let command = build(id);
        let handle = self.commands.clone();
        self.spawn(async move {
            // A closed runtime means the app is exiting; there is no one to tell.
            let _ = handle.command(command).await;
        });
        id
    }

    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        if let Some(tokio) = &self.tokio {
            tokio.spawn(task);
        }
    }

    pub fn snapshot(&self) -> AppState {
        self.conn.snapshot()
    }

    pub fn login(
        &self,
        homeserver: String,
        username: String,
        password: String,
    ) -> Result<RequestId, LoginRefusal> {
        if !is_loopback(&homeserver) {
            return Err(LoginRefusal::NotLoopback);
        }
        Ok(self.send(|request_id| {
            CoreCommand::Account(AccountCommand::LoginPassword {
                request_id,
                request: LoginRequest {
                    homeserver,
                    username,
                    password: AuthSecret::new(password),
                    device_display_name: Some("Koushi GPUI experiment".to_owned()),
                },
                platform: DisplayPlatform::Macos,
            })
        }))
    }

    pub fn restore_last_session(&self) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::RestoreLastSession { request_id })
        })
    }

    /// Creates the identity of an account that has none; `password` answers the
    /// server's re-authentication and also protects the secret store. Core then
    /// reveals a recovery key in its state.
    pub fn bootstrap_identity(&self, password: String) -> RequestId {
        self.send(|request_id| {
            CoreCommand::Account(AccountCommand::StartSessionBootstrap {
                request_id,
                flow_id: request_id.sequence,
                auth: Some(AuthSecret::new(password.clone())),
                passphrase: Some(AuthSecret::new(password)),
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

    /// Stops Core and waits for its stores to close.
    pub fn shutdown(&mut self) {
        let (Some(tokio), Some(core)) = (self.tokio.take(), self.core.take()) else {
            return;
        };
        // `Drafts` only holds a weak reference, so this is the last owner.
        let core = Arc::try_unwrap(core).ok();
        tokio.block_on(async {
            // Core closes its stores once told to; it would otherwise wait for
            // every connection of this process to be dropped.
            let request_id = self.conn.next_request_id();
            let stop = CoreCommand::App(AppCommand::Shutdown { request_id });
            let _ = self.commands.command(stop).await;
            if let Some(core) = core {
                let _ = tokio::time::timeout(Duration::from_secs(10), core.shutdown()).await;
            }
        });
        tokio.shutdown_timeout(Duration::from_secs(2));
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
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

pub fn is_loopback(homeserver: &str) -> bool {
    let rest = homeserver
        .strip_prefix("http://")
        .or_else(|| homeserver.strip_prefix("https://"))
        .unwrap_or(homeserver);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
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
