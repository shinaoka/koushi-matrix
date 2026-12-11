//! The owner surface (owner-surface design, stage 2): the perimeter.
//!
//! A second local socket, `owner.sock`, with its own listener, hello and a
//! closed request set (two reads, `status` and `profile/list`, and five
//! mutations, `profile/create`, `set_senders`, `set_rooms`, `set_wake` and
//! `revoke`), authenticated by the delegate credential the owner provisions,
//! **off by default**, and every request audited. The mutations are validated
//! against the owner's `scope.json` in `mutate`; the requests it serves are the
//! only way the dispatcher changes anything.
//!
//! Why an agent cannot reach it: it is a different file in a different
//! directory (`0700`), served by `serve::accept_loop` over an [`ops::Ops`] that
//! holds no `Shared`, no dispatcher and no consent path, and its hello and
//! request frames are their own types that refuse unknown fields. This is a
//! structural separation, not a name check, and it is no boundary between two
//! processes of the same OS user: such a process can open the socket and read
//! the secret file exactly as it can read `endpoint.json` today.

mod audit;
mod broker;
mod mutate;
mod ops;
mod request;
mod serve;
mod store;
#[cfg(test)]
mod tests;
mod view;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;

use crate::BridgeAccounts;
use crate::consent::ConsentBroker;
use crate::profile_socket;
use crate::profiles::ProfileSocket;
pub use store::OwnerSurfaceConfig;

/// How long a disable waits for a request that is running.
const DISABLE_GRACE: Duration = Duration::from_secs(10);

/// `sun_path` holds this many bytes including the terminating NUL.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
pub(crate) const SUN_PATH_LIMIT: usize = 104;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
pub(crate) const SUN_PATH_LIMIT: usize = 108;

/// Why the owner could not switch the surface on or off. Closed, and carrying
/// nothing private.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerSurfaceError {
    /// The socket path (or the staging path beside it) does not fit `sun_path`.
    /// The owner picks a shorter `owner_dir`.
    SocketPathTooLong {
        limit: usize,
    },
    /// `owner_dir` is not an absolute path.
    InvalidOwnerDir,
    /// `scope.json` exists but cannot be used; it is left as it is.
    ScopeUnusable,
    /// The mutation audit line could not be written, so nothing was changed.
    AuditUnavailable,
    /// What the owner was shown is not what would be applied now; nothing was
    /// changed, and the owner looks again.
    Stale,
    /// The socket could not be bound.
    BindFailed,
    Io,
}

/// Records, without anything private, that the owner's revoke held a slot and
/// tombstoned the revoked profile's label (D17, #2191). Owner path: called with
/// the broker's writer lock held. A hold/tombstone that cannot be written is
/// reported and does not stop the revoke.
pub(crate) fn hold_slot_and_tombstone(
    data_dir: &Path,
    account_id: &str,
    label: &str,
    profile_id: &str,
    now_ms: u64,
) {
    let scope_dir = match store::load_scope(data_dir) {
        store::ScopeLoad::Ok(scope) => scope.owner_dir,
        _ => return,
    };
    let canonical = crate::profiles::canonical_label(label);
    let tombstone = store::RevocationTombstone {
        label: canonical.clone(),
        slot_account: account_id.to_owned(),
        profile_id: profile_id.to_owned(),
        revoked_by: "owner".to_owned(),
        revoked_at_ms: now_ms,
    };
    match store::hold_and_tombstone(data_dir, account_id, tombstone) {
        Ok(_) => {
            let mut line = audit::Line::new(
                audit::Caller::owner(),
                "owner/hold",
                audit::Outcome::Granted,
                "ok",
                true,
            );
            line.detail = Some(serde_json::json!({"slot_account": account_id, "label": canonical}));
            if audit::Audit::new(&scope_dir).record(&line).is_err() {
                record("audit_unavailable");
            }
        }
        Err(_) => {
            record("slot_hold_unwritable");
            let mut line = audit::Line::new(
                audit::Caller::owner(),
                "owner/hold",
                audit::Outcome::Failed,
                "slot_hold_unwritable",
                true,
            );
            line.detail = Some(serde_json::json!({"slot_account": account_id, "label": canonical}));
            if audit::Audit::new(&scope_dir).record(&line).is_err() {
                record("audit_unavailable");
            }
        }
    }
}

/// What the owner gets from enabling: where the dispatcher finds the socket and
/// the one-time secret file. The secret itself is in the file only.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedOwnerSurface {
    pub credential_id: String,
    pub secret_path: PathBuf,
    pub socket_path: PathBuf,
    /// Whether a running bridge bound the socket now. When no bridge is
    /// running it is bound at the next start.
    pub listening: bool,
}

/// The longest path `bind` accepts: the socket and its staging path both fit.
pub(crate) fn check_socket_path(owner_dir: &Path, limit: usize) -> Result<(), OwnerSurfaceError> {
    let socket = owner_dir.join(store::SOCKET_NAME);
    // `bind` makes the socket in `<owner_dir>/.koushi-sock-XXXXXX/s` first.
    let staging = owner_dir.join(".koushi-sock-XXXXXX").join("s");
    let longest = socket.as_os_str().len().max(staging.as_os_str().len());
    if longest >= limit {
        Err(OwnerSurfaceError::SocketPathTooLong { limit })
    } else {
        Ok(())
    }
}

struct Bound {
    path: PathBuf,
    inode: u64,
    uids: Vec<u32>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

/// The one owner listener, when the surface is on.
pub(crate) struct OwnerSurface {
    ops: Arc<ops::Ops>,
    shutdown: watch::Receiver<bool>,
    rates: Arc<serve::RateLimiter>,
    bound: Mutex<Option<Bound>>,
    retiring: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

fn record(reason: &'static str) {
    koushi_diagnostics::record(
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Warn,
            "mcp.owner_surface",
            "bind",
        )
        .field(koushi_diagnostics::DiagnosticField::token("reason", reason)),
    );
}

impl OwnerSurface {
    pub(crate) fn new(
        accounts: Arc<dyn BridgeAccounts>,
        data_dir: PathBuf,
        broker: Arc<ConsentBroker>,
        shutdown: watch::Receiver<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            ops: Arc::new(ops::Ops {
                data_dir,
                accounts,
                broker,
            }),
            shutdown,
            rates: Arc::new(serve::RateLimiter::new()),
            bound: Mutex::new(None),
            retiring: Mutex::new(Vec::new()),
        })
    }

    /// Transfers or retires the rate-limit bucket of a rotated credential so
    /// the 60 s overlap window shares one 60 req/min budget and any expired
    /// refusal run is audited.
    pub(crate) async fn on_credential_rotated(&self, old_id: &str, new_id: &str, owner_dir: &Path) {
        if let Some(retired) = self
            .rates
            .on_rotate(old_id, new_id, std::time::Instant::now())
        {
            let dir = owner_dir.to_owned();
            let _ = tokio::task::spawn_blocking(move || {
                serve::audit_retired_refusals(&audit::Audit::new(&dir), vec![retired]);
            })
            .await;
        }
    }

    /// The recovery sweep (§5.3, §9): a per-account sender list or wake override
    /// of a **pool account that has no live profile** is what a create that did
    /// not finish leaves (or what an owner revoke leaves behind), so it is
    /// removed; an account outside the pool is never touched. A delegate row
    /// whose socket is not bound is revoked. It runs under the writer lock, so
    /// it cannot remove the list of a create that has written step 1 and not
    /// yet the row.
    pub(crate) async fn sweep_orphans(&self) {
        let data_dir = self.ops.data_dir.clone();
        let loaded = {
            let data_dir = data_dir.clone();
            tokio::task::spawn_blocking(move || {
                (
                    store::load_scope(&data_dir),
                    crate::profiles::load(&data_dir),
                )
            })
            .await
        };
        let Ok((store::ScopeLoad::Ok(scope), profiles)) = loaded else {
            return;
        };
        if !profiles.writable() {
            return;
        }
        {
            let _writer = self.ops.broker.owner_writer().await;
            let now_ms = self.ops.broker.owner_now_ms();
            let _ = store::prune_expired_previous(&scope.owner_dir, now_ms);
            let retired = self.rates.reap_expired(std::time::Instant::now());
            if !retired.is_empty() {
                serve::audit_retired_refusals(&audit::Audit::new(&scope.owner_dir), retired);
            }
            // Read again under the lock: a create may have finished meanwhile.
            let live = crate::profiles::load(&data_dir);
            if !live.writable() {
                return;
            }
            for account_id in scope.pool.keys() {
                if live
                    .store
                    .profiles()
                    .any(|row| &row.account_id == account_id)
                {
                    continue;
                }
                let Some(account) = self
                    .ops
                    .accounts
                    .accounts()
                    .into_iter()
                    .find(|account| &account.id == account_id)
                else {
                    continue;
                };
                let Some(user) = account_id.strip_prefix("account:") else {
                    continue;
                };
                if mutate::has_lists(&account.connection.snapshot(), user) {
                    let _ = mutate::reset_account_lists(&account, None).await;
                    record("orphan_lists_removed");
                }
            }
        }
        for id in self.ops.broker.reconcile_sockets().await {
            let is_delegate =
                crate::profiles::lookup(&data_dir, &id).is_some_and(|row| row.is_delegate());
            if is_delegate {
                let _ = self.ops.broker.revoke_delegate_profile(&id).await;
            }
        }
    }

    /// Reports an `intent` audit line that has no outcome (the process ended
    /// between an effect and its line). Called once at start.
    pub(crate) fn describe_unfinished(&self) {
        if let store::ScopeLoad::Ok(scope) = store::load_scope(&self.ops.data_dir)
            && !audit::Audit::new(&scope.owner_dir)
                .describe_unfinished()
                .is_empty()
        {
            record("intent_without_outcome");
        }
    }

    /// Binds the socket if the owner switched the surface on. Called when the
    /// bridge starts; with no `scope.json`, or one that is off, it does nothing
    /// and creates nothing.
    pub(crate) fn bind_if_enabled(&self) {
        match store::load_scope(&self.ops.data_dir) {
            store::ScopeLoad::Ok(scope) if scope.enabled => {
                self.describe_unfinished();
                if self
                    .bind(&scope.owner_dir, &scope.allowed_peer_uids)
                    .is_err()
                {
                    record("owner_socket_bind_failed");
                }
            }
            store::ScopeLoad::Unusable => record("owner_scope_unusable"),
            _ => {}
        }
    }

    /// Binds `owner.sock` in `owner_dir`, replacing a listener with other
    /// settings and keeping one that already matches.
    pub(crate) fn bind(
        &self,
        owner_dir: &Path,
        extra_uids: &[u32],
    ) -> Result<(), OwnerSurfaceError> {
        use std::os::unix::fs::MetadataExt;
        check_socket_path(owner_dir, SUN_PATH_LIMIT)?;
        let path = owner_dir.join(store::SOCKET_NAME);
        let mut bound = self.bound.lock().unwrap_or_else(PoisonError::into_inner);
        if bound
            .as_ref()
            .is_some_and(|b| b.path == path && b.uids == extra_uids)
        {
            return Ok(());
        }
        if let Some(old) = bound.take() {
            self.release(old);
        }
        if *self.shutdown.borrow() {
            return Err(OwnerSurfaceError::BindFailed);
        }
        store::ensure_private_dir(owner_dir).map_err(|_| OwnerSurfaceError::Io)?;
        let (listener, inode) = profile_socket::bind(&ProfileSocket {
            path: path.clone(),
            group: None,
        })
        .map_err(|_| OwnerSurfaceError::BindFailed)?;
        // The socket is ours, so its owner is the app's uid.
        let own_uid = std::fs::symlink_metadata(&path)
            .map_err(|_| OwnerSurfaceError::Io)?
            .uid();
        let mut uids = vec![own_uid];
        uids.extend_from_slice(extra_uids);
        let ctx = Arc::new(serve::Context::new(
            Arc::clone(&self.ops),
            Arc::new(audit::Audit::new(owner_dir)),
            owner_dir.to_owned(),
            uids,
            Arc::clone(&self.rates),
        ));
        let (stop, stop_rx) = watch::channel(false);
        let task = tokio::spawn(serve::accept_loop(
            listener,
            ctx,
            stop_rx,
            self.shutdown.clone(),
        ));
        *bound = Some(Bound {
            path,
            inode,
            uids: extra_uids.to_vec(),
            stop,
            task,
        });
        Ok(())
    }

    /// Whether the listener is bound.
    pub(crate) fn is_bound(&self) -> bool {
        self.bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    fn release(&self, entry: Bound) {
        let _ = entry.stop.send(true);
        profile_socket::remove_if_inode(&entry.path, entry.inode);
        self.retiring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(entry.task);
    }

    /// Unbinds the socket and waits (at most 10 s) for a running request;
    /// open connections get one `surface_off` error. Returns whether it was
    /// bound.
    pub(crate) async fn unbind(&self) -> bool {
        let Some(entry) = self
            .bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return false;
        };
        let _ = entry.stop.send(true);
        profile_socket::remove_if_inode(&entry.path, entry.inode);
        let mut task = entry.task;
        if tokio::time::timeout(DISABLE_GRACE, &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
        true
    }

    /// Stops accepting and removes the socket file (bridge stop).
    pub(crate) fn close_all(&self) {
        if let Some(entry) = self
            .bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            self.release(entry);
        }
    }

    pub(crate) async fn join(&self, grace: Duration) {
        let tasks: Vec<_> =
            std::mem::take(&mut *self.retiring.lock().unwrap_or_else(PoisonError::into_inner));
        for mut task in tasks {
            if tokio::time::timeout(grace, &mut task).await.is_err() {
                task.abort();
                let _ = task.await;
            }
        }
    }
}
