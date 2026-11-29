//! The owner surface (owner-surface design, stage 2): the perimeter.
//!
//! A second local socket, `owner.sock`, with its own listener, hello and a
//! closed request set of two reads (`status`, `profile/list`), authenticated by
//! the delegate credential the owner provisions, **off by default**, and every
//! request audited. No request here changes state; the mutating requests are a
//! later stage, reviewed separately.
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
mod ops;
mod serve;
mod store;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;

use crate::BridgeAccounts;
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
    /// The socket could not be bound.
    BindFailed,
    Io,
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
        shutdown: watch::Receiver<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            ops: Arc::new(ops::Ops { data_dir, accounts }),
            shutdown,
            bound: Mutex::new(None),
            retiring: Mutex::new(Vec::new()),
        })
    }

    /// Binds the socket if the owner switched the surface on. Called when the
    /// bridge starts; with no `scope.json`, or one that is off, it does nothing
    /// and creates nothing.
    pub(crate) fn bind_if_enabled(&self) {
        match store::load_scope(&self.ops.data_dir) {
            store::ScopeLoad::Ok(scope) if scope.enabled => {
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
