//! One socket per profile (#2156).
//!
//! A profile created with a socket path is served on that path and nowhere
//! else. The host binds one file per profile, so bind-mounting that file into
//! an agent's container gives the container that profile and nothing more: no
//! `endpoint.json`, no per-launch token, no secret, no other profile's socket,
//! and no way to name the owner's account.
//!
//! The file is the credential. It is created with the mode the owner chose
//! (`0600`, or `0660` owned by a named group) at a path nobody else could reach
//! while it was being made: bound in a private staging directory beside the
//! final path, given its mode and group, and only then renamed into place.
//!
//! What a holder of the mounted socket can do: act on the bound account with
//! the profile's granted permissions and allowed rooms, hold the profile's push
//! subscription (so the real plugin gets `profile_busy`), and acknowledge wake
//! cursors. What it cannot do: name another profile (a hello that does is
//! refused), act as the owner's account or any other, create or widen any
//! profile or grant (no IPC method exists for it), or connect after the owner
//! revokes the profile (the file is removed, and open connections are closed).
//! It is not isolation from the host: anyone who can open the file on the host
//! can use it, which is what the file mode is for.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
use tokio::sync::watch;

use crate::profiles::{self, ProfileSocket};
use crate::server::{ConnectionAuth, Shared, accept_loop};
use crate::subject::ProfileId;

type Listener = tokio::net::UnixListener;

struct Bound {
    config: ProfileSocket,
    /// The socket file's inode, so a later bridge's file at the same path is
    /// never removed by this one.
    inode: u64,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

/// The listeners of the profiles that have their own socket.
pub(crate) struct ProfileSockets {
    shared: Shared,
    shutdown: watch::Receiver<bool>,
    bound: Mutex<HashMap<ProfileId, Bound>>,
    /// Listener tasks that were told to stop, awaited at shutdown.
    retiring: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

fn record(reason: &'static str) {
    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Warn, "mcp.profile_socket", "bind")
            .field(DiagnosticField::token("reason", reason)),
    );
}

impl ProfileSockets {
    pub(crate) fn new(shared: Shared, shutdown: watch::Receiver<bool>) -> Arc<Self> {
        Arc::new(Self {
            shared,
            shutdown,
            bound: Mutex::new(HashMap::new()),
            retiring: Mutex::new(Vec::new()),
        })
    }

    /// Re-reads the store and binds or releases sockets to match it. The disk is
    /// read off the async worker.
    /// Returns the profiles whose socket could not be bound.
    pub(crate) async fn reconcile(self: &Arc<Self>) -> Vec<ProfileId> {
        let data_dir = self.shared.broker.data_dir().to_owned();
        let Ok(rows) = tokio::task::spawn_blocking(move || profiles::socket_rows(&data_dir)).await
        else {
            return Vec::new();
        };
        rows.map(|rows| self.apply(rows)).unwrap_or_default()
    }

    /// Makes the bound set equal `rows`. Synchronous, so the bridge can bind
    /// every profile's socket before `start` returns.
    pub(crate) fn apply(self: &Arc<Self>, rows: Vec<(ProfileId, ProfileSocket)>) -> Vec<ProfileId> {
        let mut failed = Vec::new();
        let mut bound = self.bound.lock().unwrap_or_else(PoisonError::into_inner);
        // Release what is gone or moved.
        let stale: Vec<ProfileId> = bound
            .iter()
            .filter(|(id, entry)| {
                !rows
                    .iter()
                    .any(|(row_id, config)| row_id == *id && *config == entry.config)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            if let Some(entry) = bound.remove(&id) {
                let revoked = !rows.iter().any(|(row_id, _)| *row_id == id);
                self.release(entry);
                if revoked {
                    // A revoke made by another process: its open connections
                    // end as they would for one made here.
                    self.shared.broker.signal_revoked(&id);
                }
            }
        }
        // Bind what is new. A failure is retried on the next reconcile.
        for (id, config) in rows {
            if bound.contains_key(&id) || *self.shutdown.borrow() {
                continue;
            }
            match bind(&config) {
                Ok((listener, inode)) => {
                    let (stop, stop_rx) = watch::channel(false);
                    let task = tokio::spawn(accept_loop(
                        listener,
                        self.shared.clone(),
                        ConnectionAuth::Profile(id.clone()),
                        stop_rx,
                        self.shutdown.clone(),
                    ));
                    bound.insert(
                        id,
                        Bound {
                            config,
                            inode,
                            stop,
                            task,
                        },
                    );
                }
                Err(_) => {
                    record("profile_socket_bind_failed");
                    failed.push(id);
                }
            }
        }
        failed
    }

    fn release(&self, entry: Bound) {
        let _ = entry.stop.send(true);
        remove_if_inode(&entry.config.path, entry.inode);
        self.retiring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(entry.task);
    }

    /// Stops accepting on every profile socket and removes the files.
    pub(crate) fn close_all(&self) {
        let entries: Vec<Bound> = self
            .bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .map(|(_, entry)| entry)
            .collect();
        for entry in entries {
            self.release(entry);
        }
    }

    /// Waits for the listener tasks (and with them their connections) to end.
    pub(crate) async fn join(&self, grace: std::time::Duration) {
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

pub(crate) fn remove_if_inode(path: &Path, inode: u64) {
    use std::os::unix::fs::MetadataExt;
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.ino() == inode) {
        profiles::remove_socket_file(path);
    }
}

/// Binds `config.path` with exactly the configured mode and group.
///
/// The socket is made in a fresh `0700` directory beside the final path, given
/// its mode and group there, and renamed into place, so it is never reachable
/// with wider access than the owner configured. An existing socket at the path
/// is stale and replaced; anything else is left alone and the bind fails.
pub(crate) fn bind(config: &ProfileSocket) -> std::io::Result<(Listener, u64)> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    let path: &Path = &config.path;
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(parent)?;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(path)?,
        Ok(_) => return Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let staging = tempfile::Builder::new()
        .prefix(".koushi-sock-")
        .tempdir_in(parent)?;
    let staged: PathBuf = staging.path().join("s");
    let listener = std::os::unix::net::UnixListener::bind(&staged)?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(config.mode()))?;
    if let Some(group) = config.group {
        std::os::unix::fs::chown(&staged, None, Some(group))?;
    }
    std::fs::rename(&staged, path)?;
    let inode = std::fs::symlink_metadata(path)?.ino();
    listener.set_nonblocking(true)?;
    Ok((Listener::from_std(listener)?, inode))
}
