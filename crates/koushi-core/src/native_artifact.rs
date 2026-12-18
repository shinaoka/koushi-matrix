use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use koushi_protocol::ids::RequestId;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum NativeArtifactKind {
    RoomKeyExportDestination,
    RoomKeyImportSource,
    /// Room keys the desktop adapter extracted from another local Matrix app
    /// and staged itself in a private temporary file (#1871). Kept apart from
    /// [`Self::RoomKeyImportSource`], which is a file the user picked: nobody
    /// asked for this one, so a rejected command deletes it instead of handing
    /// it back (#1879).
    MigratedRoomKeysStaging,
    RecoveryKeyDestination,
    HistoryExportDirectory,
}

impl NativeArtifactKind {
    /// Whether an artifact of this kind that no handler consumed holds plaintext
    /// key material the owner staged itself. Such a file must be deleted when the
    /// command is rejected; a user-picked path must never be.
    fn deletes_itself_when_rejected(self) -> bool {
        matches!(self, Self::MigratedRoomKeysStaging)
    }
}

impl fmt::Display for NativeArtifactKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RoomKeyExportDestination => "room_key_export_destination",
            Self::RoomKeyImportSource => "room_key_import_source",
            Self::MigratedRoomKeysStaging => "migrated_room_keys_staging",
            Self::RecoveryKeyDestination => "recovery_key_destination",
            Self::HistoryExportDirectory => "history_export_directory",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum NativeArtifactError {
    #[error("native artifact registration is unavailable")]
    Unavailable,
    #[error("native artifact registration is missing or mismatched")]
    Missing,
    #[error("native artifact registration already exists")]
    AlreadyRegistered,
}

pub trait NativeArtifactPort: Send + Sync {
    fn register(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
        path: PathBuf,
    ) -> Result<(), NativeArtifactError>;
    fn take(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
    ) -> Result<PathBuf, NativeArtifactError>;
    fn unregister(&self, request_id: RequestId, kind: NativeArtifactKind);

    /// Takes the record that Core handed this exact artifact back un-consumed,
    /// which means the command was rejected before any handler could take it.
    /// Adapters whose artifact is plaintext staging they wrote themselves use
    /// this to report the rejection instead of an admission (#1879).
    fn take_rejection(&self, _request_id: RequestId, _kind: NativeArtifactKind) -> bool {
        false
    }

    /// The submitter gives up on this artifact without learning Core's answer
    /// (its submit timed out). Releases the registration — deleting a
    /// self-deleting staging file — and clears any rejection record, so a
    /// rejection Core reaches afterwards finds nothing to record and no entry
    /// waits in the registry until the account runtime ends (#1879).
    fn abandon(&self, request_id: RequestId, kind: NativeArtifactKind) {
        self.unregister(request_id, kind);
        let _ = self.take_rejection(request_id, kind);
    }
}

#[derive(Default)]
pub struct RejectingNativeArtifactPort;

impl NativeArtifactPort for RejectingNativeArtifactPort {
    fn register(
        &self,
        _request_id: RequestId,
        _kind: NativeArtifactKind,
        _path: PathBuf,
    ) -> Result<(), NativeArtifactError> {
        Err(NativeArtifactError::Unavailable)
    }

    fn take(
        &self,
        _request_id: RequestId,
        _kind: NativeArtifactKind,
    ) -> Result<PathBuf, NativeArtifactError> {
        Err(NativeArtifactError::Unavailable)
    }

    fn unregister(&self, _request_id: RequestId, _kind: NativeArtifactKind) {}
}

/// Narrow injectable registry used by the native adapter and Core test hooks.
/// Paths are only retained until the exact request/kind is consumed or removed.
#[derive(Default)]
pub struct NativeArtifactRegistry {
    state: Mutex<RegistryState>,
}

#[derive(Default)]
struct RegistryState {
    entries: HashMap<(RequestId, NativeArtifactKind), PathBuf>,
    // Rejected staging artifacts. Shares the entries lock so abandon cannot
    // miss a rejection that is in the middle of being recorded.
    rejected: HashSet<(RequestId, NativeArtifactKind)>,
}

impl fmt::Debug for NativeArtifactRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeArtifactRegistry")
            .field(
                "registered_count",
                &self
                    .state
                    .lock()
                    .map(|state| state.entries.len())
                    .unwrap_or(0),
            )
            .finish()
    }
}

impl NativeArtifactRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.state
            .lock()
            .expect("native artifact registry lock")
            .entries
            .is_empty()
    }

    fn unregister_with_cleanup(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
        cleanup: impl FnOnce(PathBuf),
    ) {
        let path = {
            let mut state = self.state.lock().expect("native artifact registry lock");
            let key = (request_id, kind);
            let path = state.entries.remove(&key);
            if path.is_some() && kind.deletes_itself_when_rejected() {
                state.rejected.insert(key);
                path
            } else {
                None
            }
        };
        if let Some(path) = path {
            cleanup(path);
        }
    }
}

impl Drop for NativeArtifactRegistry {
    /// #2288: if the account actor's queue is dropped after an import was
    /// admitted but before the handler took the file (shutdown, tab close), the
    /// staged plaintext keys would wait for the startup / hourly sweep. Delete
    /// every remaining self-deleting artifact; user-picked paths are left alone.
    fn drop(&mut self) {
        let state = match self.state.get_mut() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        for ((_, kind), path) in state.entries.drain() {
            if kind.deletes_itself_when_rejected() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

impl NativeArtifactPort for NativeArtifactRegistry {
    fn register(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
        path: PathBuf,
    ) -> Result<(), NativeArtifactError> {
        let mut state = self.state.lock().expect("native artifact registry lock");
        match state.entries.entry((request_id, kind)) {
            Entry::Vacant(entry) => {
                entry.insert(path);
                Ok(())
            }
            Entry::Occupied(_) => Err(NativeArtifactError::AlreadyRegistered),
        }
    }

    fn take(
        &self,
        request_id: RequestId,
        kind: NativeArtifactKind,
    ) -> Result<PathBuf, NativeArtifactError> {
        self.state
            .lock()
            .expect("native artifact registry lock")
            .entries
            .remove(&(request_id, kind))
            .ok_or(NativeArtifactError::Missing)
    }

    fn unregister(&self, request_id: RequestId, kind: NativeArtifactKind) {
        // #1879: delete rejected plaintext staging; the age-based sweep is a
        // crash backstop. Filesystem cleanup does not hold the registry lock.
        self.unregister_with_cleanup(request_id, kind, |path| {
            let _ = std::fs::remove_file(path);
        });
    }

    fn take_rejection(&self, request_id: RequestId, kind: NativeArtifactKind) -> bool {
        self.state
            .lock()
            .expect("native artifact registry lock")
            .rejected
            .remove(&(request_id, kind))
    }

    fn abandon(&self, request_id: RequestId, kind: NativeArtifactKind) {
        let path = {
            let mut state = self.state.lock().expect("native artifact registry lock");
            let key = (request_id, kind);
            state.rejected.remove(&key);
            state.entries.remove(&key)
        };
        if let Some(path) = path.filter(|_| kind.deletes_itself_when_rejected()) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Releases an unconsumed native artifact registration — and deletes a
/// self-deleting staging file — if the queued message carrying it is dropped
/// before a handler takes the artifact (#2542).
///
/// Once the handler takes the artifact, the registry no longer holds it and
/// dropping this guard is a no-op.
pub(crate) struct QueuedNativeArtifactGuard {
    port: Arc<dyn NativeArtifactPort>,
    request_id: RequestId,
    kind: NativeArtifactKind,
}

impl QueuedNativeArtifactGuard {
    pub(crate) fn new(
        port: Arc<dyn NativeArtifactPort>,
        request_id: RequestId,
        kind: NativeArtifactKind,
    ) -> Self {
        Self {
            port,
            request_id,
            kind,
        }
    }
}

impl Drop for QueuedNativeArtifactGuard {
    fn drop(&mut self) {
        self.port.unregister(self.request_id, self.kind);
    }
}

#[cfg(test)]
#[path = "native_artifact/tests.rs"]
mod tests;
