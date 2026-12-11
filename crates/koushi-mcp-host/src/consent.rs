//! In-app approval of MCP assistants (#1536).
//!
//! A tool call that needs a permission the grant store does not hold becomes a
//! pending approval, keyed by (grant subject, account, permission), and waits
//! for the user's answer in Koushi. Allow writes exactly that permission to
//! the store; Deny is remembered for the rest of this bridge run.
//!
//! The broker is process-wide and toolkit-independent. A host publishes its
//! state through [`ConsentBroker::subscribe`] and forwards the user's answers;
//! it holds no grant logic itself. Lock discipline: one `std::sync::Mutex` for
//! broker state with no await and no file I/O under it, and one async writer
//! lock that serializes every write of `connections.json`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use koushi_mcp::wire::{ErrorCode, WireError};
use serde::Serialize;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use crate::grants::{self, Need, Store, StoreStatus};
use crate::profile_view::{Live, ProfileFacts, ProfileStatus, ProfileView};
use crate::profiles::{self, CreatedProfile, ProfileError, ProfileGrants};
use crate::registration::{self, Registration};

pub use crate::subject::{ClientIdentity, ClientName, GrantSubject, Label, ProfileId};

/// How long a tool call waits for the user before answering
/// `consent_required`. The launcher allows 70 s per call and Codex's default
/// tool timeout is 60 s.
pub const APPROVAL_WAIT: Duration = Duration::from_secs(40);
/// How long an unanswered approval stays on screen.
pub const APPROVAL_LIFETIME: Duration = Duration::from_secs(5 * 60);
/// Pending approvals one client name may hold at once.
pub const PENDING_PER_CLIENT: usize = 4;
/// Pending approvals across all clients.
pub const PENDING_TOTAL: usize = 16;
/// Characters of an outgoing message shown as approval context.
pub const PREVIEW_CHARS: usize = 280;
/// Client names remembered for their version and last use.
const SEEN_LIMIT: usize = 64;
/// Granularity of the "last used" time, so routine calls do not republish.
const LAST_USED_GRANULARITY_MS: u64 = 30_000;

/// Whether this host can ask the user.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsentMode {
    /// Missing permissions become pending approvals answered in the app.
    Interactive,
    /// No consent surface: a missing permission fails at once with
    /// `consent_required` and nothing is created. Used by headless hosts.
    FailClosed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeStatus {
    Disabled,
    Running,
    StartFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherUnavailable {
    /// This build does not contain the launcher.
    NotBundled,
    /// macOS runs the app from a disk image or a translocated copy, so the
    /// launcher path would change; Koushi must be moved to Applications.
    Translocated,
    /// The launcher exists only at a temporary path (an AppImage mount) and
    /// could not be copied to a stable one.
    Ephemeral,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LauncherStatus {
    Available { path: String },
    Unavailable { reason: LauncherUnavailable },
}

/// What the dialog shows besides the client, account, and permission.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ConsentContext {
    /// The target room's label, only when the room resolved to a joined room.
    pub room_label: Option<String>,
    /// The beginning of the message a send is waiting to deliver.
    pub message_preview: Option<String>,
}

impl std::fmt::Debug for ConsentContext {
    // The room label and message are user content; only their presence shows.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ConsentContext")
            .field("room_label", &self.room_label.is_some())
            .field("message_preview", &self.message_preview.is_some())
            .finish()
    }
}

/// Who is asking, derived in Core from the connection's [`GrantSubject`]
/// (#2153). A `client` chose its own name; a `profile` proved the owner's
/// profile secret and its name is the owner's label.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalSubjectKind {
    Client,
    Profile,
}

impl From<&GrantSubject> for ApprovalSubjectKind {
    fn from(subject: &GrantSubject) -> Self {
        match subject {
            GrantSubject::Client(_) => Self::Client,
            GrantSubject::Profile(_) => Self::Profile,
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct PendingApproval {
    pub request_id: u64,
    pub subject_kind: ApprovalSubjectKind,
    /// A client's self-declared name, or a profile's owner-chosen label.
    pub client_name: String,
    pub client_version: String,
    pub account_id: String,
    pub need: Need,
    pub room_label: Option<String>,
    pub message_preview: Option<String>,
    /// Whether a tool call is still waiting for this answer.
    pub waiting: bool,
    /// How many tool calls wait for this answer. Allow releases all of them;
    /// the preview shows the most recent one.
    pub waiting_calls: usize,
}

#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct AssistantAccount {
    pub account_id: String,
    pub read: bool,
    pub send: bool,
    pub attachments: bool,
    pub message_actions: bool,
    pub draft: bool,
    /// Permissions denied for this account during this bridge run.
    pub denied: Vec<Need>,
}

#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct AssistantView {
    pub client_name: String,
    pub client_version: Option<String>,
    pub last_used_ms: Option<u64>,
    pub accounts: Vec<AssistantAccount>,
}

/// Everything the settings page and the approval dialog render.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct McpAssistantsState {
    pub bridge: BridgeStatus,
    pub store: StoreStatus,
    pub launcher: LauncherStatus,
    pub pending: Vec<PendingApproval>,
    pub assistants: Vec<AssistantView>,
    pub registrations: Vec<Registration>,
    /// Client names whose launcher speaks an older bridge protocol, so they
    /// must be registered again (or the Claude Desktop extension recreated).
    pub outdated_launchers: Vec<String>,
    /// The owner's agent profiles with their live status (#2132).
    pub profiles: Vec<ProfileView>,
    /// The accounts a profile may be bound to: agent accounts only. Rust owns
    /// the role check.
    pub agent_accounts: Vec<String>,
}

impl std::fmt::Debug for McpAssistantsState {
    // Names, account ids, room labels, and previews stay out of logs.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpAssistantsState")
            .field("bridge", &self.bridge)
            .field("store", &self.store)
            .field(
                "launcher",
                &matches!(self.launcher, LauncherStatus::Available { .. }),
            )
            .field("pending", &self.pending.len())
            .field("assistants", &self.assistants.len())
            .field("profiles", &self.profiles.len())
            .finish()
    }
}

/// The result of answering an approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerOutcome {
    Applied,
    /// The request was already answered, expired, or never existed.
    Stale,
    /// Allow could not be saved; the request stays pending.
    StoreFailed,
}

/// A permission change from the settings page that could not be saved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StoreError(pub StoreStatus);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Allowed,
    Denied,
    StoreFailed,
    Unavailable,
    /// The profile was revoked while the call waited.
    Revoked,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    subject: GrantSubject,
    account: String,
    need: Need,
}

struct Pending {
    request_id: u64,
    key: Key,
    /// Text for the dialog. It names the connection and keys nothing.
    label: String,
    client_version: String,
    room_label: Option<String>,
    message_preview: Option<String>,
    expires_at: Instant,
    waiters: usize,
    senders: Vec<oneshot::Sender<Outcome>>,
}

impl Pending {
    fn resolve(&mut self, outcome: Outcome) {
        for sender in self.senders.drain(..) {
            let _ = sender.send(outcome);
        }
    }
}

struct Seen {
    version: String,
    last_used_ms: u64,
}

struct Inner {
    next_request_id: u64,
    pending: Vec<Pending>,
    denied: HashSet<Key>,
    seen: HashMap<GrantSubject, Seen>,
    outdated: std::collections::BTreeSet<String>,
    bridge: BridgeStatus,
    launcher: LauncherStatus,
    store_status: StoreStatus,
    store: Store,
    /// Bumped by every write of the store. A read that started before a write
    /// must not replace what that write installed (a revocation would briefly
    /// come undone).
    store_generation: u64,
    /// Profile rows as the last refresh read them.
    profiles: Vec<ProfileFacts>,
    agent_accounts: Vec<String>,
    /// Live connections and leases by profile.
    live: HashMap<ProfileId, Live>,
    /// Controller narrowings of a profile's allowed rooms (#2157). Memory only:
    /// a restart drops them, which can only widen back to the owner's list.
    narrowings: HashMap<ProfileId, crate::allowed_rooms::Narrowing>,
}

impl Inner {
    /// Adopts a store read that began at `generation`, unless a write landed
    /// since. Returns whether the visible state changed.
    fn adopt(&mut self, generation: u64, loaded: grants::Loaded) -> bool {
        if self.store_generation != generation {
            return false;
        }
        let changed = self.store_status != loaded.status || self.store != loaded.store;
        self.store_status = loaded.status;
        self.store = loaded.store;
        changed
    }

    /// Installs what a successful write produced.
    fn written(&mut self, store: Store) {
        self.store_generation += 1;
        self.store_status = StoreStatus::Ok;
        self.store = store;
    }
}

/// The process-wide approval broker.
pub struct ConsentBroker {
    data_dir: PathBuf,
    mode: ConsentMode,
    inner: Mutex<Inner>,
    writer: tokio::sync::Mutex<()>,
    state: watch::Sender<McpAssistantsState>,
    /// One signal per profile with a live connection, fired when it is
    /// revoked. Entries are created by connections and removed by revocation.
    revocations: Mutex<HashMap<ProfileId, watch::Sender<bool>>>,
    /// The wake-budget ledgers (#2155). Only the owner paths below change a
    /// budget or reset a ledger; the IPC has no method for either.
    budgets: crate::wake_budget::Budgets,
    /// The running bridge's profile sockets (#2156), so creating or revoking a
    /// profile binds or removes its socket before the call returns. Weak: the
    /// bridge handle owns them, and the sockets hold this broker.
    sockets: Mutex<std::sync::Weak<crate::profile_socket::ProfileSockets>>,
    /// The running bridge's owner surface (owner-surface design, stage 2). Only
    /// the owner paths in `owner_surface::broker` use it.
    #[cfg(unix)]
    owner_surface: Mutex<std::sync::Weak<crate::owner_surface::OwnerSurface>>,
    /// Test-only override for the owner surface clock (`0` means wall clock).
    #[cfg(all(unix, any(debug_assertions, test, feature = "test-hooks")))]
    owner_clock_ms: std::sync::atomic::AtomicU64,
}

impl ConsentBroker {
    pub fn new(data_dir: PathBuf, mode: ConsentMode) -> Arc<Self> {
        let loaded = grants::load(&data_dir);
        let inner = Inner {
            next_request_id: 1,
            pending: Vec::new(),
            denied: HashSet::new(),
            seen: HashMap::new(),
            outdated: std::collections::BTreeSet::new(),
            bridge: BridgeStatus::Disabled,
            launcher: LauncherStatus::Unavailable {
                reason: LauncherUnavailable::NotBundled,
            },
            store_status: loaded.status,
            store: loaded.store,
            store_generation: 0,
            profiles: Vec::new(),
            agent_accounts: Vec::new(),
            live: HashMap::new(),
            narrowings: HashMap::new(),
        };
        let (state, _) = watch::channel(view(&inner));
        Arc::new(Self {
            data_dir,
            mode,
            inner: Mutex::new(inner),
            writer: tokio::sync::Mutex::new(()),
            state,
            revocations: Mutex::new(HashMap::new()),
            budgets: crate::wake_budget::Budgets::default(),
            sockets: Mutex::new(std::sync::Weak::new()),
            #[cfg(unix)]
            owner_surface: Mutex::new(std::sync::Weak::new()),
            #[cfg(all(unix, any(debug_assertions, test, feature = "test-hooks")))]
            owner_clock_ms: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Current epoch milliseconds for the owner surface (rotation overlap and
    /// revocation tombstones). Uses wall clock unless overridden by a test.
    #[cfg(unix)]
    pub(crate) fn owner_now_ms(&self) -> u64 {
        #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
        {
            let fixed = self
                .owner_clock_ms
                .load(std::sync::atomic::Ordering::Acquire);
            if fixed != 0 {
                return fixed;
            }
        }
        profiles::now_ms()
    }

    /// Fixes the owner surface clock for deterministic tests (`0` restores
    /// system time). Compiled out of production release builds unless the
    /// `test-hooks` feature is enabled.
    #[cfg(all(unix, any(debug_assertions, test, feature = "test-hooks")))]
    #[doc(hidden)]
    pub fn set_owner_clock_ms(&self, now_ms: u64) {
        self.owner_clock_ms
            .store(now_ms, std::sync::atomic::Ordering::Release);
    }

    #[cfg(unix)]
    pub(crate) fn attach_owner_surface(
        &self,
        surface: std::sync::Weak<crate::owner_surface::OwnerSurface>,
    ) {
        *self
            .owner_surface
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = surface;
    }

    #[cfg(unix)]
    pub(crate) fn owner_surface(&self) -> Option<Arc<crate::owner_surface::OwnerSurface>> {
        self.owner_surface
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upgrade()
    }

    /// Serialises the owner paths with the other store writers.
    #[cfg(unix)]
    pub(crate) async fn owner_writer(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.writer.lock().await
    }

    pub(crate) fn attach_sockets(
        &self,
        sockets: std::sync::Weak<crate::profile_socket::ProfileSockets>,
    ) {
        *self
            .sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = sockets;
    }

    /// Brings the bound profile sockets in line with the store. A no-op when no
    /// bridge is running: the bridge binds every profile's socket at start.
    pub(crate) async fn reconcile_sockets(&self) -> Vec<ProfileId> {
        let sockets = self
            .sockets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upgrade();
        match sockets {
            Some(sockets) => sockets.reconcile().await,
            None => Vec::new(),
        }
    }

    pub fn mode(&self) -> ConsentMode {
        self.mode
    }

    /// The grant store as it is on disk now.
    pub(crate) fn store(&self) -> Store {
        grants::load(&self.data_dir).store
    }

    /// The current state. Every change is also published here, in order.
    pub fn subscribe(&self) -> watch::Receiver<McpAssistantsState> {
        self.state.subscribe()
    }

    /// Re-reads the grant store (a person may have edited it) and returns the
    /// refreshed state.
    pub fn refresh(&self) -> McpAssistantsState {
        let generation = self.lock().store_generation;
        let loaded = grants::load(&self.data_dir);
        self.update(|inner| {
            inner.adopt(generation, loaded);
        })
    }

    /// Records a launcher that authenticated but speaks another bridge
    /// protocol. The name is cleared once that client completes a handshake on
    /// the current protocol. Bounded like the other per-name memory.
    pub fn note_outdated_launcher(&self, client_name: &str) {
        self.update(|inner| {
            if inner.outdated.len() < SEEN_LIMIT || inner.outdated.contains(client_name) {
                inner.outdated.insert(client_name.to_owned());
            }
        });
    }

    /// A client completed a handshake on the current protocol.
    pub fn note_current_launcher(&self, client_name: &str) {
        let mut inner = self.lock();
        if inner.outdated.remove(client_name) {
            self.publish(&inner);
        }
    }

    pub fn set_bridge_status(&self, bridge: BridgeStatus) {
        self.update(|inner| inner.bridge = bridge);
    }

    pub fn set_launcher(&self, launcher: LauncherStatus) {
        self.update(|inner| inner.launcher = launcher);
    }

    /// The bridge stopped or was turned off: every waiting call answers
    /// `koushi_unavailable`, open approvals close, and denials are forgotten.
    pub fn reset(&self) {
        self.update(|inner| {
            for mut pending in inner.pending.drain(..) {
                pending.resolve(Outcome::Unavailable);
            }
            inner.denied.clear();
        });
    }

    /// Closes approvals that outlived [`APPROVAL_LIFETIME`].
    pub fn sweep(&self) {
        let now = Instant::now();
        let mut inner = self.lock();
        let before = inner.pending.len();
        inner.pending.retain_mut(|pending| {
            let live = pending.expires_at > now;
            if !live {
                pending.resolve(Outcome::Unavailable);
            }
            live
        });
        if inner.pending.len() != before {
            self.publish(&inner);
        }
    }

    /// Checks a permission, asking the user when the store lacks it.
    ///
    /// The caller has already resolved `account_id` to a live account.
    pub async fn authorize(
        &self,
        client: &ClientIdentity,
        account_id: &str,
        need: Need,
        context: ConsentContext,
    ) -> Result<(), WireError> {
        let generation = self.lock().store_generation;
        let loaded = grants::load(&self.data_dir);
        // A profile's grants are its own row, read here and never under the
        // state lock; a revoked profile or another account fails before any
        // approval can exist.
        let profile_grants = self.profile_grants(client.subject(), account_id)?;
        let key = Key {
            subject: client.subject().clone(),
            account: account_id.to_owned(),
            need,
        };
        let receiver = {
            let mut inner = self.lock();
            let mut changed = inner.adopt(generation, loaded);
            changed |= note_use(&mut inner, client);
            let granted = match &key.subject {
                GrantSubject::Client(name) => inner.store.allows(name.as_str(), &key.account, need),
                GrantSubject::Profile(_) => {
                    profile_grants.is_some_and(|grants| grants.allows(need))
                }
            };
            if granted {
                if changed {
                    self.publish(&inner);
                }
                return Ok(());
            }
            if self.mode == ConsentMode::FailClosed {
                return Err(consent_required(client, need));
            }
            if inner.denied.contains(&key) {
                if changed {
                    self.publish(&inner);
                }
                return Err(WireError::new(
                    ErrorCode::NotPermitted,
                    format!(
                        "{} was denied {} access in Koushi",
                        client.label(),
                        need_word(need)
                    ),
                ));
            }
            let (sender, receiver) = oneshot::channel();
            let now = Instant::now();
            let room_label = context.room_label.map(|label| sanitize(&label, 120));
            let message_preview = context
                .message_preview
                .map(|text| sanitize(&text, PREVIEW_CHARS));
            let request_id = match inner
                .pending
                .iter_mut()
                .find(|pending| pending.key == key && pending.expires_at > now)
            {
                Some(pending) => {
                    // A retry or a second call joins; the dialog shows what
                    // the newest caller is waiting to do.
                    pending.waiters += 1;
                    pending.senders.push(sender);
                    pending.room_label = room_label;
                    pending.message_preview = message_preview;
                    pending.request_id
                }
                None => {
                    let per_client = inner
                        .pending
                        .iter()
                        .filter(|pending| pending.key.subject == key.subject)
                        .count();
                    if per_client >= PENDING_PER_CLIENT || inner.pending.len() >= PENDING_TOTAL {
                        if changed {
                            self.publish(&inner);
                        }
                        return Err(WireError::new(
                            ErrorCode::Busy,
                            "too many approvals are waiting in Koushi",
                        ));
                    }
                    let request_id = inner.next_request_id;
                    inner.next_request_id += 1;
                    inner.pending.push(Pending {
                        request_id,
                        key: key.clone(),
                        label: sanitize(&client.label().to_string(), 120),
                        client_version: client.version().to_owned(),
                        room_label,
                        message_preview,
                        expires_at: now + APPROVAL_LIFETIME,
                        waiters: 1,
                        senders: vec![sender],
                    });
                    request_id
                }
            };
            self.publish(&inner);
            Waiter {
                broker: self,
                request_id,
                receiver,
            }
        };
        receiver.wait(client, need).await
    }

    /// Answers a pending approval by its id.
    pub async fn answer(&self, request_id: u64, allow: bool) -> AnswerOutcome {
        // Deny is serialized with writes too, so an Allow and a Deny for the
        // same request cannot both apply.
        let _writer = self.writer.lock().await;
        if !allow {
            let mut inner = self.lock();
            let Some(index) = live_index(&inner, request_id) else {
                return AnswerOutcome::Stale;
            };
            let mut pending = inner.pending.remove(index);
            pending.resolve(Outcome::Denied);
            inner.denied.insert(pending.key);
            self.publish(&inner);
            return AnswerOutcome::Applied;
        }

        let key = {
            let inner = self.lock();
            match live_index(&inner, request_id) {
                Some(index) => inner.pending[index].key.clone(),
                None => return AnswerOutcome::Stale,
            }
        };
        let saved = self.write_grant(&key.subject, &key.account, key.need, true);
        let mut inner = self.lock();
        let index = live_index(&inner, request_id);
        match saved {
            Ok(written) => {
                if let Some(store) = written {
                    inner.written(store);
                }
                inner.denied.remove(&key);
                // Settle every approval for this key, including one created
                // after the answered one expired during the write.
                inner.pending.retain_mut(|pending| {
                    let settled = pending.key == key;
                    if settled {
                        pending.resolve(Outcome::Allowed);
                    }
                    !settled
                });
                self.publish(&inner);
                AnswerOutcome::Applied
            }
            Err(status) => {
                inner.store_status = status;
                if let Some(index) = index {
                    inner.pending[index].resolve(Outcome::StoreFailed);
                }
                self.publish(&inner);
                AnswerOutcome::StoreFailed
            }
        }
    }

    /// Turns one permission on or off from the settings page. Turning it on
    /// also clears a remembered denial and settles a matching approval.
    pub async fn set_permission(
        &self,
        subject: &GrantSubject,
        account_id: &str,
        need: Need,
        allowed: bool,
    ) -> Result<(), StoreError> {
        let _writer = self.writer.lock().await;
        let saved = self.write_grant(subject, account_id, need, allowed);
        let key = Key {
            subject: subject.clone(),
            account: account_id.to_owned(),
            need,
        };
        let mut inner = self.lock();
        match saved {
            Ok(written) => {
                if let Some(store) = written {
                    inner.written(store);
                }
                if allowed {
                    inner.denied.remove(&key);
                    if let Some(index) = inner.pending.iter().position(|pending| pending.key == key)
                    {
                        inner.pending.remove(index).resolve(Outcome::Allowed);
                    }
                }
                self.publish(&inner);
                Ok(())
            }
            Err(status) => {
                inner.store_status = status;
                self.publish(&inner);
                Err(StoreError(status))
            }
        }
    }

    /// Removes a subject's approvals, remembered denials and last-use record,
    /// and, for an unprofiled client, its grants. A profile's row is not touched
    /// here: revoking a profile is [`ConsentBroker::revoke_profile`].
    pub async fn remove_subject(&self, subject: &GrantSubject) -> Result<(), StoreError> {
        let _writer = self.writer.lock().await;
        let saved = match subject {
            GrantSubject::Client(name) => self
                .write_store(|store| {
                    store.remove(name.as_str());
                })
                .map(Some),
            GrantSubject::Profile(_) => Ok(None),
        };
        let mut inner = self.lock();
        match saved {
            Ok(written) => {
                if let Some(store) = written {
                    inner.written(store);
                }
                inner.denied.retain(|key| &key.subject != subject);
                inner.pending.retain_mut(|pending| {
                    let keep = &pending.key.subject != subject;
                    if !keep {
                        pending.resolve(Outcome::Denied);
                    }
                    keep
                });
                inner.seen.remove(subject);
                self.publish(&inner);
                Ok(())
            }
            Err(status) => {
                inner.store_status = status;
                self.publish(&inner);
                Err(StoreError(status))
            }
        }
    }

    /// Writes one grant to where the subject's grants live. An unprofiled
    /// client's store is returned so the caller installs it; a profile's row
    /// is its own file and has nothing to install.
    fn write_grant(
        &self,
        subject: &GrantSubject,
        account_id: &str,
        need: Need,
        allowed: bool,
    ) -> Result<Option<Store>, StoreStatus> {
        match subject {
            GrantSubject::Client(name) => self
                .write_store(|store| store.set(name.as_str(), account_id, need, allowed))
                .map(Some),
            GrantSubject::Profile(id) => {
                profiles::set_grant(&self.data_dir, id, account_id, need, allowed)
                    .map(|()| None)
                    .map_err(|error| match error {
                        ProfileError::StoreUnusable(status) => status,
                        _ => StoreStatus::WriteFailed,
                    })
            }
        }
    }

    /// The grants of a profile subject for `account_id`, `None` for an
    /// unprofiled client. A deleted row is `unauthorized/profile_revoked`;
    /// another account is `not_permitted/profile_account`.
    fn profile_grants(
        &self,
        subject: &GrantSubject,
        account_id: &str,
    ) -> Result<Option<ProfileGrants>, WireError> {
        let GrantSubject::Profile(id) = subject else {
            return Ok(None);
        };
        let row = match profiles::lookup_checked(&self.data_dir, id) {
            profiles::Lookup::Found(row) => row,
            profiles::Lookup::Gone => return Err(profile_revoked()),
            profiles::Lookup::Unusable => return Err(profile_store_unusable()),
        };
        if row.account_id != account_id {
            return Err(profile_account());
        }
        Ok(Some(row.grants))
    }

    /// The permissions a subject holds for an account, as the store has them
    /// now. A client reads `connections.json`; a profile reads its row, and
    /// only for its bound account. Never a path from one to the other.
    pub(crate) fn permissions(&self, subject: &GrantSubject, account_id: &str) -> ProfileGrants {
        match subject {
            GrantSubject::Client(name) => self
                .store()
                .account(name.as_str(), account_id)
                .map(|grant| ProfileGrants {
                    read: grant.read,
                    send: grant.send,
                    attachments: grant.attachments,
                    message_actions: grant.message_actions,
                    draft: grant.draft,
                })
                .unwrap_or_default(),
            GrantSubject::Profile(_) => self
                .profile_grants(subject, account_id)
                .ok()
                .flatten()
                .unwrap_or_default(),
        }
    }

    /// Whether the subject holds `need` for the account right now, without
    /// asking.
    pub(crate) fn allows(&self, subject: &GrantSubject, account_id: &str, need: Need) -> bool {
        self.permissions(subject, account_id).allows(need)
    }

    /// Creates a profile bound to an agent account (owner path). The secret is
    /// written once to the returned file and nowhere else.
    pub async fn create_profile(
        &self,
        accounts: &dyn crate::BridgeAccounts,
        label: &str,
        account_id: &str,
        grants: ProfileGrants,
    ) -> Result<CreatedProfile, ProfileError> {
        self.create_profile_inner(accounts, label, account_id, grants, None)
            .await
    }

    /// Creates a profile that is reached through its own socket (#2156), the
    /// file a host bind-mounts into the agent's container. The socket is bound
    /// before this returns. No secret is written: the socket is the credential,
    /// and the shared socket never serves this profile.
    pub async fn create_profile_with_socket(
        &self,
        accounts: &dyn crate::BridgeAccounts,
        label: &str,
        account_id: &str,
        grants: ProfileGrants,
        socket: crate::profiles::ProfileSocket,
    ) -> Result<CreatedProfile, ProfileError> {
        self.create_profile_inner(accounts, label, account_id, grants, Some(socket))
            .await
    }

    async fn create_profile_inner(
        &self,
        accounts: &dyn crate::BridgeAccounts,
        label: &str,
        account_id: &str,
        grants: ProfileGrants,
        socket: Option<crate::profiles::ProfileSocket>,
    ) -> Result<CreatedProfile, ProfileError> {
        let Some(account) = accounts
            .accounts()
            .into_iter()
            .find(|account| account.id == account_id)
        else {
            return Err(ProfileError::AccountUnavailable);
        };
        if !account.connection.snapshot().is_agent_account() {
            return Err(ProfileError::NotAgentAccount);
        }
        let baseline = match accounts.mention_feed(account_id) {
            Some(feed) => match feed.wait(None, Duration::ZERO, 1).await {
                Ok(page) => baseline_from_cursor(page.cursor),
                Err(_) => None,
            },
            None => None,
        };
        let _writer = self.writer.lock().await;
        // The store lock can wait on another process; never on this thread.
        let data_dir = self.data_dir.clone();
        let label = label.to_owned();
        let account_id = account_id.to_owned();
        let created = tokio::task::spawn_blocking(move || {
            profiles::create_with(
                &data_dir,
                &label,
                &account_id,
                grants,
                baseline,
                profiles::now_ms(),
                socket,
            )
        })
        .await
        .map_err(|_| ProfileError::Io)??;
        drop(_writer);
        self.refresh_profiles(accounts).await;
        // A socket the host cannot bind is no use to the container: the profile
        // is not kept.
        if self.reconcile_sockets().await.contains(&created.profile_id) {
            let _ = self.revoke_profile(&created.profile_id).await;
            return Err(ProfileError::SocketUnavailable);
        }
        Ok(created)
    }

    /// Re-reads the profile store, the secret files and the accounts' roles and
    /// publishes the profile rows and the choosable agent accounts. The disk is
    /// read off the async worker and never under the state lock.
    ///
    /// The read and the update both run under the writer lock, so a revoke or
    /// create cannot land between them and be overwritten by the stale read.
    pub async fn refresh_profiles(&self, accounts: &dyn crate::BridgeAccounts) {
        self.refresh_profiles_between(accounts, async {}).await;
    }

    /// `refresh_profiles`, with `between` run after the disk read and before
    /// the update, so a test can put a writer in that window.
    async fn refresh_profiles_between(
        &self,
        accounts: &dyn crate::BridgeAccounts,
        between: impl std::future::Future<Output = ()>,
    ) {
        let _writer = self.writer.lock().await;
        let roles: HashMap<String, bool> = accounts
            .accounts()
            .into_iter()
            .map(|account| {
                let agent = account.connection.snapshot().is_agent_account();
                (account.id, agent)
            })
            .collect();
        let data_dir = self.data_dir.clone();
        let Ok(mut rows) =
            tokio::task::spawn_blocking(move || read_profile_facts(&data_dir, &roles)).await
        else {
            return;
        };
        // #2133: each profile's rooms with the owner's wake policy, from its
        // account's snapshot. Rust projects it; the page renders it.
        let snapshots: HashMap<String, koushi_state::AppState> = accounts
            .accounts()
            .into_iter()
            .map(|account| (account.id, account.connection.snapshot()))
            .collect();
        for row in &mut rows {
            if let (Some(state), Some(user_id)) = (
                snapshots.get(&row.account_id),
                row.account_id.strip_prefix("account:"),
            ) {
                row.room_wake = crate::room_wake::project(state, user_id);
            }
        }
        let mut agent_accounts: Vec<String> = accounts
            .accounts()
            .into_iter()
            .filter(|account| account.connection.snapshot().is_agent_account())
            .map(|account| account.id)
            .collect();
        agent_accounts.sort();
        between.await;
        self.update(|inner| {
            inner.profiles = rows;
            inner.agent_accounts = agent_accounts;
        });
    }

    /// A live connection of `id` has authenticated. The returned guard marks it
    /// gone when dropped, however the connection ends.
    pub(crate) fn profile_connected(self: &Arc<Self>, id: &ProfileId) -> ProfileConnection {
        self.update(|inner| {
            let live = inner.live.entry(id.clone()).or_default();
            live.connections += 1;
            live.last_seen_ms = Some(profiles::now_ms());
        });
        ProfileConnection {
            broker: Arc::clone(self),
            id: id.clone(),
        }
    }

    /// The profile's lease was taken or released.
    pub(crate) fn profile_subscribed(&self, id: &ProfileId, subscribed: bool) {
        self.update(|inner| {
            // A release after a revoke must not recreate the removed entry.
            let live = if subscribed {
                Some(inner.live.entry(id.clone()).or_default())
            } else {
                inner.live.get_mut(id)
            };
            if let Some(live) = live {
                live.subscribed = subscribed;
                live.last_seen_ms = Some(profiles::now_ms());
            }
        });
    }

    /// Sets a profile's wake budget (owner path, #2155). The pump reads the row
    /// on every page, so a change applies to the next page.
    pub async fn set_wake_budget(
        &self,
        id: &ProfileId,
        budget: crate::wake_budget::WakeBudget,
    ) -> Result<(), ProfileError> {
        if !budget.is_valid() {
            return Err(ProfileError::InvalidBudget);
        }
        let _writer = self.writer.lock().await;
        {
            let data_dir = self.data_dir.clone();
            let id = id.clone();
            let stored = budget.clone();
            tokio::task::spawn_blocking(move || profiles::set_wake_budget(&data_dir, &id, &stored))
                .await
                .map_err(|_| ProfileError::Io)??;
        }
        self.update(|inner| {
            if let Some(facts) = inner
                .profiles
                .iter_mut()
                .find(|facts| facts.profile_id == id.as_str())
            {
                facts.wake_budget = budget;
            }
        });
        Ok(())
    }

    /// Sets the profile's allowed rooms (owner path, #2157): room ids and Space
    /// ids; empty means no restriction. Nothing on the IPC reaches it, and the
    /// next write checks the row afresh.
    pub async fn set_allowed_rooms(
        &self,
        id: &ProfileId,
        allowed: crate::allowed_rooms::AllowedRooms,
    ) -> Result<(), ProfileError> {
        if !allowed.is_valid() {
            return Err(ProfileError::InvalidAllowedRooms);
        }
        let _writer = self.writer.lock().await;
        {
            let data_dir = self.data_dir.clone();
            let id = id.clone();
            let stored = allowed.clone();
            tokio::task::spawn_blocking(move || {
                profiles::set_allowed_rooms(&data_dir, &id, &stored)
            })
            .await
            .map_err(|_| ProfileError::Io)??;
        }
        self.update(|inner| {
            if let Some(facts) = inner
                .profiles
                .iter_mut()
                .find(|facts| facts.profile_id == id.as_str())
            {
                facts.allowed_rooms = allowed;
            }
        });
        Ok(())
    }

    /// Sets one room's wake policy for the profile's agent (owner path, #2133).
    /// Validated here (the profile exists, its account is an agent account, the
    /// room is one the account has joined), then submitted to Core as a settings
    /// patch, which is where the feed intake reads it. Nothing on the IPC
    /// reaches it. Publishes the profile rows again once Core has applied it.
    pub async fn set_room_wake(
        &self,
        accounts: &dyn crate::BridgeAccounts,
        id: &ProfileId,
        room_id: &str,
        policy: koushi_state::RoomWakePolicy,
    ) -> Result<(), crate::RoomWakeError> {
        use crate::RoomWakeError;
        let data_dir = self.data_dir.clone();
        let wanted = id.clone();
        // The row is read afresh: a revoked profile must not take the write.
        let account_id = tokio::task::spawn_blocking(move || {
            let loaded = profiles::load(&data_dir);
            if loaded.status != StoreStatus::Ok {
                return Err(RoomWakeError::Io);
            }
            loaded
                .store
                .find(&wanted)
                .map(|profile| profile.account_id.clone())
                .ok_or(RoomWakeError::ProfileNotFound)
        })
        .await
        .map_err(|_| RoomWakeError::Io)??;
        let Some(account) = accounts
            .accounts()
            .into_iter()
            .find(|account| account.id == account_id)
        else {
            return Err(RoomWakeError::AccountUnavailable);
        };
        let user_id = account_id
            .strip_prefix("account:")
            .ok_or(RoomWakeError::AccountUnavailable)?;
        let patch = crate::room_wake::validated_patch(
            &account.connection.snapshot(),
            user_id,
            room_id,
            policy,
        )?;
        let request_id = account.connection.next_request_id();
        account
            .connection
            .command_with_admission(koushi_protocol::CoreCommand::App(
                koushi_protocol::AppCommand::UpdateSettings { request_id, patch },
            ))
            .await
            .map_err(|_| RoomWakeError::Io)?;
        self.refresh_profiles(accounts).await;
        Ok(())
    }

    /// Sets the namespaces the profile may write as room state (owner path,
    /// #2160). Empty withdraws the grant. Each entry must be something Core
    /// would grant (`koushi_core::room_state::valid_namespace`): `m.*` and the
    /// other reserved prefixes can never be listed. Nothing on the IPC reaches
    /// it, and the next write checks the row afresh.
    pub async fn set_state_namespaces(
        &self,
        id: &ProfileId,
        namespaces: Vec<String>,
    ) -> Result<(), ProfileError> {
        let mut namespaces = namespaces;
        namespaces.sort();
        namespaces.dedup();
        if namespaces.len() > koushi_core::room_state::MAX_NAMESPACES
            || !namespaces
                .iter()
                .all(|pattern| koushi_core::room_state::valid_namespace(pattern))
        {
            return Err(ProfileError::InvalidNamespaces);
        }
        let _writer = self.writer.lock().await;
        let data_dir = self.data_dir.clone();
        let id = id.clone();
        tokio::task::spawn_blocking(move || {
            profiles::set_state_namespaces(&data_dir, &id, &namespaces)
        })
        .await
        .map_err(|_| ProfileError::Io)?
    }

    /// Creates the controller credential for the host daemon (owner path,
    /// #2157), replacing any earlier one. The secret is written once to the
    /// returned file. Nothing on the IPC reaches this.
    pub async fn create_controller(&self) -> Result<crate::CreatedController, ProfileError> {
        let _writer = self.writer.lock().await;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || crate::controller::create(&data_dir))
            .await
            .map_err(|_| ProfileError::Io)?
            .map_err(|_| ProfileError::Io)
    }

    /// Revokes the controller credential and drops every narrowing it laid
    /// (owner path). A narrowing only ever restricts, so dropping them can only
    /// return a profile to the owner's list.
    pub async fn revoke_controller(&self) -> Result<bool, ProfileError> {
        let _writer = self.writer.lock().await;
        let data_dir = self.data_dir.clone();
        let removed = tokio::task::spawn_blocking(move || crate::controller::revoke(&data_dir))
            .await
            .map_err(|_| ProfileError::Io)?
            .map_err(|_| ProfileError::Io)?;
        self.update(|inner| inner.narrowings.clear());
        Ok(removed)
    }

    /// Lays a controller narrowing over a profile's allowed rooms until
    /// `expires`. Called only by the controller connection
    /// (`controller.rs`); the profile need not exist on the row yet to be
    /// narrowed, but a narrowing never widens anything.
    pub(crate) fn controller_narrow(
        &self,
        id: &ProfileId,
        rooms: crate::allowed_rooms::AllowedRooms,
        expires: std::time::Instant,
    ) {
        self.update(|inner| {
            inner.narrowings.insert(
                id.clone(),
                crate::allowed_rooms::Narrowing { rooms, expires },
            );
        });
    }

    /// Drops a profile's narrowing (the job ended).
    pub(crate) fn controller_clear(&self, id: &ProfileId) -> bool {
        let mut had = false;
        self.update(|inner| had = inner.narrowings.remove(id).is_some());
        had
    }

    /// The profile's live narrowing; an expired one is dropped on the way.
    pub(crate) fn active_narrowing(
        &self,
        id: &ProfileId,
    ) -> Option<crate::allowed_rooms::Narrowing> {
        let now = std::time::Instant::now();
        let mut inner = self.lock();
        match inner.narrowings.get(id) {
            Some(narrowing) if narrowing.active(now) => Some(narrowing.clone()),
            Some(_) => {
                inner.narrowings.remove(id);
                self.publish(&inner);
                None
            }
            None => None,
        }
    }

    /// Resets a profile's wake budget (owner path, #2155): the window is
    /// forgotten and held rows are pushed at once, in order.
    pub fn reset_wake_budget(&self, id: &ProfileId) {
        self.budgets.reset(id);
        self.update(|inner| {
            if let Some(live) = inner.live.get_mut(id) {
                live.over_budget = None;
            }
        });
    }

    pub(crate) fn budgets(&self) -> &crate::wake_budget::Budgets {
        &self.budgets
    }

    /// The pump holds rows past the budget (`Some`), or no longer does.
    pub(crate) fn profile_over_budget(
        &self,
        id: &ProfileId,
        held: Option<crate::wake_budget::HeldView>,
    ) {
        self.update(|inner| match held {
            Some(held) => inner.live.entry(id.clone()).or_default().over_budget = Some(held),
            None => {
                if let Some(live) = inner.live.get_mut(id) {
                    live.over_budget = None;
                }
            }
        });
    }

    /// Revokes a profile (owner path): the row goes first, the secret file
    /// after, then every live connection of it is signalled and its approvals
    /// end as `unauthorized/profile_revoked`. A send already on the wire
    /// cannot be recalled.
    ///
    /// Revoking a profile the owner surface's dispatcher created **holds its
    /// slot** (D17): the dispatcher's next `create` for that account is
    /// `slot_held` until the owner releases it, so the program the owner just
    /// distrusted cannot undo the revoke. The hold is written first (harmless
    /// if the revoke then fails). The dispatcher's own revoke does not come
    /// through here.
    pub async fn revoke_profile(&self, id: &ProfileId) -> Result<bool, ProfileError> {
        let removed = self.revoke_profile_inner(id, true).await?;
        // The account's per-account lists belong to the profile (I4).
        #[cfg(unix)]
        if let Some(surface) = self.owner_surface() {
            surface.sweep_orphans().await;
        }
        Ok(removed)
    }

    /// `revoke_profile` for the dispatcher's own revoke: no hold.
    #[cfg(unix)]
    pub(crate) async fn revoke_delegate_profile(
        &self,
        id: &ProfileId,
    ) -> Result<bool, ProfileError> {
        self.revoke_profile_inner(id, false).await
    }

    async fn revoke_profile_inner(&self, id: &ProfileId, hold: bool) -> Result<bool, ProfileError> {
        let writer = self.writer.lock().await;
        let removed = self.revoke_unlocked(id, hold).await;
        drop(writer);
        self.reconcile_sockets().await;
        removed
    }

    /// The owner surface's revoke, for a caller that already holds the writer
    /// lock (`owner_writer`) and binds or unbinds sockets itself afterwards.
    #[cfg(unix)]
    pub(crate) async fn revoke_delegate_unlocked(
        &self,
        id: &ProfileId,
    ) -> Result<bool, ProfileError> {
        self.revoke_unlocked(id, false).await
    }

    /// Revoke with the writer lock held by the caller.
    async fn revoke_unlocked(&self, id: &ProfileId, hold: bool) -> Result<bool, ProfileError> {
        #[cfg(unix)]
        if hold {
            let data_dir = self.data_dir.clone();
            let wanted = id.clone();
            let now_ms = self.owner_now_ms();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(row) = profiles::lookup(&data_dir, &wanted)
                    && row.is_delegate()
                {
                    crate::owner_surface::hold_slot_and_tombstone(
                        &data_dir,
                        &row.account_id,
                        &row.label,
                        row.id.as_str(),
                        now_ms,
                    );
                }
            })
            .await;
        }
        #[cfg(not(unix))]
        let _ = hold;
        let removed = {
            let data_dir = self.data_dir.clone();
            let id = id.clone();
            tokio::task::spawn_blocking(move || profiles::revoke(&data_dir, &id))
                .await
                .map_err(|_| ProfileError::Io)??
        };
        self.signal_revoked(id);
        let subject = GrantSubject::Profile(id.clone());
        {
            let mut inner = self.lock();
            inner.denied.retain(|key| key.subject != subject);
            inner.narrowings.remove(id);
            inner.pending.retain_mut(|pending| {
                let keep = pending.key.subject != subject;
                if !keep {
                    pending.resolve(Outcome::Revoked);
                }
                keep
            });
            inner.seen.remove(&subject);
            inner.live.remove(id);
            self.budgets.forget(id);
            inner
                .profiles
                .retain(|profile| profile.profile_id != id.as_str());
            self.publish(&inner);
        }
        Ok(removed)
    }

    /// Tells every live connection of `id` that the profile is gone. Also used
    /// when a revoke from another process is noticed.
    pub(crate) fn signal_revoked(&self, id: &ProfileId) {
        if let Some(signal) = self
            .revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
        {
            let _ = signal.send(true);
        }
    }

    /// When a connection last presented this profile with a wrong secret.
    pub fn profile_last_rejected_ms(&self, id: &ProfileId) -> Option<u64> {
        crate::profile_state::load(&self.data_dir, id).last_rejected_ms
    }

    /// A signal that fires when the profile is revoked. Held by each live
    /// connection of the profile.
    pub(crate) fn watch_revocation(&self, id: &ProfileId) -> watch::Receiver<bool> {
        self.revocations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(id.clone())
            .or_insert_with(|| watch::channel(false).0)
            .subscribe()
    }

    pub(crate) fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    /// Reads, changes, and writes the store. Called with the writer lock held
    /// and the state lock released.
    fn write_store(&self, change: impl FnOnce(&mut Store)) -> Result<Store, StoreStatus> {
        let mut loaded = grants::load(&self.data_dir);
        if !loaded.writable() {
            return Err(loaded.status);
        }
        change(&mut loaded.store);
        grants::save(&self.data_dir, &loaded.store).map_err(|_| StoreStatus::WriteFailed)?;
        Ok(loaded.store)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic under the lock leaves plain data; keep serving.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut Inner)) -> McpAssistantsState {
        let mut inner = self.lock();
        change(&mut inner);
        self.publish(&inner)
    }

    fn publish(&self, inner: &Inner) -> McpAssistantsState {
        let state = view(inner);
        self.state.send_if_modified(|current| {
            if *current == state {
                false
            } else {
                *current = state.clone();
                true
            }
        });
        state
    }

    /// Called when a waiting call goes away (answered, timed out, or its
    /// connection closed). The approval stays open; its preview is cleared
    /// once nobody waits for that message any more.
    fn release(&self, request_id: u64) {
        let mut inner = self.lock();
        if let Some(pending) = inner
            .pending
            .iter_mut()
            .find(|pending| pending.request_id == request_id)
        {
            pending.waiters = pending.waiters.saturating_sub(1);
            if pending.waiters == 0 {
                pending.message_preview = None;
            }
            self.publish(&inner);
        }
    }
}

/// A call waiting for an answer. Dropping it (a timeout, or the connection
/// closing mid-wait) releases its place without running the tool.
struct Waiter<'a> {
    broker: &'a ConsentBroker,
    request_id: u64,
    receiver: oneshot::Receiver<Outcome>,
}

impl Waiter<'_> {
    async fn wait(mut self, client: &ClientIdentity, need: Need) -> Result<(), WireError> {
        let outcome = tokio::time::timeout(APPROVAL_WAIT, &mut self.receiver).await;
        match outcome {
            Ok(Ok(Outcome::Allowed)) => Ok(()),
            Ok(Ok(Outcome::Revoked)) => Err(profile_revoked()),
            Ok(Ok(Outcome::Denied)) => Err(WireError::new(
                ErrorCode::NotPermitted,
                format!(
                    "{} was denied {} access in Koushi",
                    client.label(),
                    need_word(need)
                ),
            )),
            Ok(Ok(Outcome::StoreFailed)) => Err(WireError::new(
                ErrorCode::Internal,
                "Koushi could not save the approval",
            )),
            Ok(Ok(Outcome::Unavailable)) | Ok(Err(_)) => Err(WireError::new(
                ErrorCode::KoushiUnavailable,
                "the Koushi bridge stopped before the approval was answered",
            )),
            Err(_) => Err(WireError::new(
                ErrorCode::ConsentRequired,
                format!(
                    "waiting for approval in Koushi timed out; approve {} for {} in Koushi, then retry",
                    need_word(need),
                    client.label()
                ),
            )),
        }
    }
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.broker.release(self.request_id);
    }
}

fn consent_required(client: &ClientIdentity, need: Need) -> WireError {
    WireError::new(
        ErrorCode::ConsentRequired,
        format!(
            "no Koushi grant gives {} {} access",
            client.label(),
            need_word(need)
        ),
    )
}

/// The error for a profile whose row is gone.
pub(crate) fn profile_revoked() -> WireError {
    WireError::with_reason(
        ErrorCode::Unauthorized,
        "profile_revoked",
        "this agent profile was revoked in Koushi",
    )
}

/// The error for a live profile connection when the profile store cannot be
/// read. Not a revocation: the row may well still exist.
pub(crate) fn profile_store_unusable() -> WireError {
    WireError::with_reason(
        ErrorCode::Unauthorized,
        "profile_store_unusable",
        "Koushi cannot read the agent profile store right now",
    )
}

/// The one error for any account other than the profile's own. Identical for
/// an account that exists and one that does not.
pub(crate) fn profile_account() -> WireError {
    WireError::with_reason(
        ErrorCode::NotPermitted,
        "profile_account",
        "this agent profile can use only its own account",
    )
}

/// The creation baseline of a profile from the feed's head cursor
/// (`mf1.<generation>.<seq>`).
pub(crate) fn baseline_from_cursor(cursor: String) -> Option<crate::profile_state::Baseline> {
    let generation = cursor.split('.').nth(1)?.to_owned();
    Some(crate::profile_state::Baseline {
        feed_generation: generation,
        head_cursor: cursor,
    })
}

fn need_word(need: Need) -> &'static str {
    match need {
        Need::Read => "read",
        Need::Send => "send",
        Need::Attachments => "attachment",
        Need::MessageActions => "message actions",
        Need::Draft => "draft",
    }
}

fn live_index(inner: &Inner, request_id: u64) -> Option<usize> {
    let now = Instant::now();
    inner
        .pending
        .iter()
        .position(|pending| pending.request_id == request_id && pending.expires_at > now)
}

/// Records the client's version and last use. Returns whether the visible
/// state changed.
fn note_use(inner: &mut Inner, client: &ClientIdentity) -> bool {
    let now_ms = now_ms();
    match inner.seen.get_mut(client.subject()) {
        Some(seen)
            if seen.version == client.version()
                && now_ms.saturating_sub(seen.last_used_ms) < LAST_USED_GRANULARITY_MS =>
        {
            false
        }
        _ => {
            if inner.seen.len() >= SEEN_LIMIT && !inner.seen.contains_key(client.subject()) {
                prune_seen(inner);
            }
            inner.seen.insert(
                client.subject().clone(),
                Seen {
                    version: client.version().to_owned(),
                    last_used_ms: now_ms,
                },
            );
            true
        }
    }
}

/// Self-declared names are free to invent, so names that hold no grant, no
/// denial, and no approval are forgotten once the map is full.
fn prune_seen(inner: &mut Inner) {
    let Inner {
        seen,
        store,
        denied,
        pending,
        ..
    } = inner;
    seen.retain(|subject, _| {
        matches!(subject, GrantSubject::Client(name) if store.client(name.as_str()).is_some())
            || denied.iter().any(|key| &key.subject == subject)
            || pending
                .iter()
                .any(|request| &request.key.subject == subject)
    });
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Text the assistant chose, made safe to show: control, bidirectional,
/// invisible formatting, and tag characters removed (they could hide or
/// reorder text), length capped.
pub fn sanitize(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for character in text.chars() {
        let formatting = matches!(
            character,
            // Zero-width joiners stay: emoji sequences and some scripts need them.
            '\u{200B}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{061C}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E007F}'
        );
        if formatting {
            continue;
        }
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if count == max_chars {
            out.push('…');
            break;
        }
        out.push(character);
        count += 1;
    }
    out
}

/// Marks one profiled connection gone when dropped.
pub(crate) struct ProfileConnection {
    broker: Arc<ConsentBroker>,
    id: ProfileId,
}

impl Drop for ProfileConnection {
    fn drop(&mut self) {
        self.broker.update(|inner| {
            if let Some(live) = inner.live.get_mut(&self.id) {
                live.connections = live.connections.saturating_sub(1);
                live.last_seen_ms = Some(profiles::now_ms());
            }
        });
    }
}

/// The profile rows with their status, from disk. A store that cannot be read
/// lists nothing: it authorises nothing either.
fn read_profile_facts(
    data_dir: &std::path::Path,
    roles: &HashMap<String, bool>,
) -> Vec<ProfileFacts> {
    let loaded = profiles::load(data_dir);
    if loaded.status != StoreStatus::Ok {
        return Vec::new();
    }
    loaded
        .store
        .profiles()
        .map(|profile| {
            let secret = profiles::secret_path(data_dir, &profile.id);
            let status = if !secret.is_file() {
                ProfileStatus::SecretMissing
            } else {
                match roles.get(&profile.account_id) {
                    None => ProfileStatus::AccountUnavailable,
                    Some(false) => ProfileStatus::NotAgentAccount,
                    Some(true) => ProfileStatus::Ready,
                }
            };
            ProfileFacts {
                profile_id: profile.id.as_str().to_owned(),
                label: profile.label.clone(),
                account_id: profile.account_id.clone(),
                grants: profile.grants,
                status,
                secret_path: secret.to_string_lossy().into_owned(),
                last_rejected_ms: crate::profile_state::load(data_dir, &profile.id)
                    .last_rejected_ms,
                wake_budget: profile.wake_budget.clone(),
                allowed_rooms: profile.allowed_rooms.clone(),
                room_wake: Vec::new(),
                delegate: profile.is_delegate(),
                delegate_template: profile.delegate_template_name(),
            }
        })
        .collect()
}

fn view(inner: &Inner) -> McpAssistantsState {
    let pending = inner
        .pending
        .iter()
        .map(|pending| PendingApproval {
            request_id: pending.request_id,
            subject_kind: ApprovalSubjectKind::from(&pending.key.subject),
            client_name: pending.label.clone(),
            client_version: pending.client_version.clone(),
            account_id: pending.key.account.clone(),
            need: pending.key.need,
            room_label: pending.room_label.clone(),
            message_preview: pending.message_preview.clone(),
            waiting: pending.waiters > 0,
            waiting_calls: pending.waiters,
        })
        .collect();

    let mut assistants: Vec<AssistantView> = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for grant in inner.store.clients() {
        if !names.contains(&grant.client_name.as_str()) {
            names.push(&grant.client_name);
        }
    }
    // Profiles are listed by the profile section, not as assistants by name.
    let mut denied: Vec<(&str, &Key)> = inner
        .denied
        .iter()
        .filter_map(|key| match &key.subject {
            GrantSubject::Client(name) => Some((name.as_str(), key)),
            GrantSubject::Profile(_) => None,
        })
        .collect();
    denied.sort_by(|a, b| (a.0, &a.1.account).cmp(&(b.0, &b.1.account)));
    for (client, _) in &denied {
        if !names.contains(client) {
            names.push(client);
        }
    }
    for name in names {
        let mut accounts: Vec<AssistantAccount> = inner
            .store
            .client(name)
            .map(|grant| {
                grant
                    .accounts
                    .iter()
                    .map(|account| AssistantAccount {
                        account_id: account.account_id.clone(),
                        read: account.read,
                        send: account.send,
                        attachments: account.attachments,
                        message_actions: account.message_actions,
                        draft: account.draft,
                        denied: Vec::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (_, key) in denied.iter().filter(|(client, _)| *client == name) {
            let row = match accounts
                .iter_mut()
                .position(|row| row.account_id == key.account)
            {
                Some(index) => &mut accounts[index],
                None => {
                    accounts.push(AssistantAccount {
                        account_id: key.account.clone(),
                        read: false,
                        send: false,
                        attachments: false,
                        message_actions: false,
                        draft: false,
                        denied: Vec::new(),
                    });
                    accounts.last_mut().expect("just pushed")
                }
            };
            row.denied.push(key.need);
        }
        for row in &mut accounts {
            row.denied
                .sort_by_key(|need| Need::ALL.iter().position(|n| n == need));
        }
        let seen = inner.seen.get(&GrantSubject::client(name));
        assistants.push(AssistantView {
            client_name: name.to_owned(),
            client_version: seen.map(|seen| seen.version.clone()),
            last_used_ms: seen.map(|seen| seen.last_used_ms),
            accounts,
        });
    }

    let registrations = match &inner.launcher {
        LauncherStatus::Available { path } => {
            registration::registrations(path, registration::Platform::current())
        }
        LauncherStatus::Unavailable { .. } => Vec::new(),
    };

    let launcher_path = match &inner.launcher {
        LauncherStatus::Available { path } => Some(path.as_str()),
        LauncherStatus::Unavailable { .. } => None,
    };
    let now = std::time::Instant::now();
    let profiles = inner
        .profiles
        .iter()
        .map(|facts| {
            let live = ProfileId::parse(&facts.profile_id)
                .and_then(|id| inner.live.get(&id).cloned())
                .unwrap_or_default();
            ProfileView {
                profile_id: facts.profile_id.clone(),
                label: facts.label.clone(),
                account_id: facts.account_id.clone(),
                read: facts.grants.read,
                send: facts.grants.send,
                attachments: facts.grants.attachments,
                message_actions: facts.grants.message_actions,
                draft: facts.grants.draft,
                status: facts.status,
                connected: live.connections > 0,
                subscribed: live.subscribed,
                last_seen_ms: live.last_seen_ms,
                last_rejected_ms: facts.last_rejected_ms,
                wake_budget: (&facts.wake_budget).into(),
                allowed_rooms: crate::allowed_rooms::AllowedRoomsView::new(
                    &facts.allowed_rooms,
                    ProfileId::parse(&facts.profile_id).and_then(|id| inner.narrowings.get(&id)),
                    now,
                ),
                over_budget: live.over_budget,
                room_wake: facts.room_wake.clone(),
                delegate: facts.delegate,
                delegate_template: facts.delegate_template.clone(),
                snippets: launcher_path
                    .map(|launcher| {
                        registration::profile_registrations(
                            launcher,
                            registration::Platform::current(),
                            &facts.profile_id,
                            &facts.secret_path,
                        )
                    })
                    .unwrap_or_default(),
            }
        })
        .collect();

    McpAssistantsState {
        profiles,
        agent_accounts: inner.agent_accounts.clone(),
        bridge: inner.bridge,
        store: inner.store_status,
        launcher: inner.launcher.clone(),
        pending,
        assistants,
        registrations,
        outdated_launchers: inner.outdated.iter().cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner(generation: u64) -> Inner {
        Inner {
            next_request_id: 1,
            pending: Vec::new(),
            denied: HashSet::new(),
            seen: HashMap::new(),
            outdated: std::collections::BTreeSet::new(),
            bridge: BridgeStatus::Running,
            launcher: LauncherStatus::Unavailable {
                reason: LauncherUnavailable::NotBundled,
            },
            store_status: StoreStatus::Ok,
            store: Store::default(),
            store_generation: generation,
            profiles: Vec::new(),
            agent_accounts: Vec::new(),
            live: HashMap::new(),
            narrowings: HashMap::new(),
        }
    }

    #[test]
    fn a_read_that_started_before_a_write_does_not_replace_it() {
        let mut granted = Store::default();
        granted.set("pi", "account:@alice:example.invalid", Need::Read, true);
        let stale = grants::Loaded {
            status: StoreStatus::Ok,
            store: granted.clone(),
        };

        // A revocation wrote generation 1 while this read was in flight.
        let mut state = inner(1);
        assert!(!state.adopt(0, stale.clone()));
        assert!(
            !state
                .store
                .allows("pi", "account:@alice:example.invalid", Need::Read)
        );

        // The same read with no intervening write is adopted.
        assert!(state.adopt(1, stale));
        assert!(
            state
                .store
                .allows("pi", "account:@alice:example.invalid", Need::Read)
        );
    }

    struct NoAccounts;

    impl crate::BridgeAccounts for NoAccounts {
        fn accounts(&self) -> Vec<crate::BridgeAccount> {
            Vec::new()
        }
    }

    /// A revoke that lands between a refresh's disk read and its update must
    /// not be overwritten by the stale read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_revoke_between_a_refresh_read_and_its_update_does_not_resurrect_the_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let broker = ConsentBroker::new(dir.path().to_path_buf(), ConsentMode::FailClosed);
        let created = profiles::create(
            dir.path(),
            "Reader",
            "account:@agent:example.invalid",
            ProfileGrants::default(),
            None,
            1,
        )
        .expect("created");
        broker.refresh_profiles(&NoAccounts).await;
        assert_eq!(broker.subscribe().borrow().profiles.len(), 1);

        let (read_done, read_done_rx) = tokio::sync::oneshot::channel::<()>();
        let (release, release_rx) = tokio::sync::oneshot::channel::<()>();
        let refresher = Arc::clone(&broker);
        let refresh = tokio::spawn(async move {
            refresher
                .refresh_profiles_between(&NoAccounts, async {
                    let _ = read_done.send(());
                    let _ = release_rx.await;
                })
                .await;
        });
        // The stale read has the row; the revoke starts in the window.
        read_done_rx.await.expect("read finished");
        let revoker = Arc::clone(&broker);
        let id = created.profile_id.clone();
        let revoke = tokio::spawn(async move { revoker.revoke_profile(&id).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.send(()).expect("release");
        refresh.await.expect("refresh");
        assert_eq!(revoke.await.expect("revoke"), Ok(true));
        assert!(
            broker.subscribe().borrow().profiles.is_empty(),
            "the revoked row came back"
        );
    }
}
