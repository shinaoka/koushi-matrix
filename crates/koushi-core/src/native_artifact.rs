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
pub struct NativeArtifactRegistry {
    entries: Mutex<HashMap<(RequestId, NativeArtifactKind), PathBuf>>,
    /// Request/kind pairs whose staging file a rejection deleted. Kept apart
    /// from `entries` (never locked together) so a reader cannot observe a
    /// half-handled rejection.
    rejected: Mutex<HashSet<(RequestId, NativeArtifactKind)>>,
}

impl fmt::Debug for NativeArtifactRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeArtifactRegistry")
            .field(
                "registered_count",
                &self
                    .entries
                    .lock()
                    .map(|entries| entries.len())
                    .unwrap_or(0),
            )
            .finish()
    }
}

impl Default for NativeArtifactRegistry {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            rejected: Mutex::new(HashSet::new()),
        }
    }
}

impl NativeArtifactRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries
            .lock()
            .expect("native artifact registry lock")
            .is_empty()
    }
}

impl Drop for NativeArtifactRegistry {
    /// #2288: if the account actor's queue is dropped after an import was
    /// admitted but before the handler took the file (shutdown, tab close), the
    /// staged plaintext keys would wait for the startup / hourly sweep. Delete
    /// every remaining self-deleting artifact; user-picked paths are left alone.
    fn drop(&mut self) {
        let entries = match self.entries.get_mut() {
            Ok(entries) => entries,
            Err(poisoned) => poisoned.into_inner(),
        };
        for ((_, kind), path) in entries.drain() {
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
        let mut entries = self.entries.lock().expect("native artifact registry lock");
        match entries.entry((request_id, kind)) {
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
        self.entries
            .lock()
            .expect("native artifact registry lock")
            .remove(&(request_id, kind))
            .ok_or(NativeArtifactError::Missing)
    }

    fn unregister(&self, request_id: RequestId, kind: NativeArtifactKind) {
        let released = self
            .entries
            .lock()
            .expect("native artifact registry lock")
            .remove(&(request_id, kind));
        let Some(path) = released else {
            return;
        };
        if !kind.deletes_itself_when_rejected() {
            return;
        }
        // #1879: the command will never consume this staging file, and it is the
        // only plaintext copy of those room keys. Deleting it here is what makes
        // a rejected import safe; the age-based sweep stays as a crash backstop.
        let _ = std::fs::remove_file(path);
        self.rejected
            .lock()
            .expect("native artifact registry lock")
            .insert((request_id, kind));
    }

    fn take_rejection(&self, request_id: RequestId, kind: NativeArtifactKind) -> bool {
        self.rejected
            .lock()
            .expect("native artifact registry lock")
            .remove(&(request_id, kind))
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
