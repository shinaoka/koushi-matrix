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
mod tests {
    use super::*;

    fn request(sequence: u64) -> RequestId {
        RequestId {
            connection_id: koushi_protocol::ids::RuntimeConnectionId(1),
            sequence,
        }
    }

    #[test]
    fn registry_consumes_only_exact_request_and_kind() {
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        registry
            .register(
                id,
                NativeArtifactKind::RoomKeyExportDestination,
                PathBuf::from("synthetic"),
            )
            .unwrap();
        assert_eq!(
            registry.take(id, NativeArtifactKind::RoomKeyImportSource),
            Err(NativeArtifactError::Missing)
        );
        assert_eq!(
            registry.take(request(2), NativeArtifactKind::RoomKeyExportDestination),
            Err(NativeArtifactError::Missing)
        );
        assert_eq!(
            registry
                .take(id, NativeArtifactKind::RoomKeyExportDestination)
                .unwrap(),
            PathBuf::from("synthetic")
        );
        assert_eq!(
            registry.take(id, NativeArtifactKind::RoomKeyExportDestination),
            Err(NativeArtifactError::Missing)
        );
    }

    /// A staging file the adapter wrote itself is plaintext key material nobody
    /// will consume after a rejection, so the rejection deletes it (#1879).
    #[test]
    fn a_rejected_staging_artifact_is_deleted_and_recorded() {
        let directory = tempfile::tempdir().expect("tempdir");
        let staging = directory.path().join("staged-keys.json");
        std::fs::write(&staging, b"{\"version\":1,\"keys\":[]}").expect("staging file");
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        registry
            .register(
                id,
                NativeArtifactKind::MigratedRoomKeysStaging,
                staging.clone(),
            )
            .unwrap();

        registry.unregister(id, NativeArtifactKind::MigratedRoomKeysStaging);

        assert!(!staging.exists(), "a rejected staging file must be deleted");
        assert!(registry.is_empty());
        assert!(registry.take_rejection(id, NativeArtifactKind::MigratedRoomKeysStaging));
        // Taking it reports the rejection once.
        assert!(!registry.take_rejection(id, NativeArtifactKind::MigratedRoomKeysStaging));
    }

    /// A path the user picked for a manual import belongs to the user: a
    /// rejection releases the registration and must not delete the file.
    #[test]
    fn a_rejected_user_picked_path_is_never_deleted() {
        let directory = tempfile::tempdir().expect("tempdir");
        let picked = directory.path().join("user-export.txt");
        std::fs::write(&picked, b"user file").expect("picked file");
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        registry
            .register(id, NativeArtifactKind::RoomKeyImportSource, picked.clone())
            .unwrap();

        registry.unregister(id, NativeArtifactKind::RoomKeyImportSource);

        assert!(
            picked.exists(),
            "a user-picked file must survive a rejection"
        );
        assert!(registry.is_empty());
        assert!(!registry.take_rejection(id, NativeArtifactKind::RoomKeyImportSource));
    }

    /// #1879: when the adapter's submit times out, Core may still reject the
    /// command afterwards. Abandoning the artifact on timeout deletes the
    /// staging file now and leaves no rejection record behind, neither from the
    /// abandon itself nor from Core's late rejection.
    #[test]
    fn an_abandoned_staging_artifact_is_deleted_and_leaves_no_rejection_record() {
        let directory = tempfile::tempdir().expect("tempdir");
        let staging = directory.path().join("staged-keys.json");
        std::fs::write(&staging, b"{\"version\":1,\"keys\":[]}").expect("staging file");
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        let kind = NativeArtifactKind::MigratedRoomKeysStaging;
        registry.register(id, kind, staging.clone()).unwrap();

        registry.abandon(id, kind);

        assert!(
            !staging.exists(),
            "an abandoned staging file must be deleted"
        );
        assert!(registry.is_empty());
        assert!(registry.rejected.lock().unwrap().is_empty());

        // Core's rejection arriving after the timeout finds nothing to release.
        registry.unregister(id, kind);
        assert!(registry.rejected.lock().unwrap().is_empty());
        assert!(!registry.take_rejection(id, kind));
        // A handler that reaches the command after the timeout cannot take it.
        assert_eq!(registry.take(id, kind), Err(NativeArtifactError::Missing));
    }

    /// Abandoning after the handler already took the artifact changes nothing:
    /// the handler owns the file from then on.
    #[test]
    fn abandoning_a_taken_artifact_is_a_no_op() {
        let directory = tempfile::tempdir().expect("tempdir");
        let staging = directory.path().join("staged-keys.json");
        std::fs::write(&staging, b"synthetic").expect("staging file");
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        let kind = NativeArtifactKind::MigratedRoomKeysStaging;
        registry.register(id, kind, staging.clone()).unwrap();
        assert_eq!(registry.take(id, kind).unwrap(), staging);

        registry.abandon(id, kind);

        assert!(staging.exists(), "the handler owns a taken file");
        assert!(registry.rejected.lock().unwrap().is_empty());
    }

    /// A user-picked path is released but never deleted by an abandon.
    #[test]
    fn abandoning_a_user_picked_path_never_deletes_it() {
        let directory = tempfile::tempdir().expect("tempdir");
        let picked = directory.path().join("user-export.txt");
        std::fs::write(&picked, b"user file").expect("picked file");
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        let kind = NativeArtifactKind::RoomKeyImportSource;
        registry.register(id, kind, picked.clone()).unwrap();

        registry.abandon(id, kind);

        assert!(picked.exists());
        assert!(registry.is_empty());
        assert!(registry.rejected.lock().unwrap().is_empty());
    }

    #[test]
    fn duplicate_registration_preserves_the_original_path() {
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        registry
            .register(
                id,
                NativeArtifactKind::RoomKeyExportDestination,
                PathBuf::from("first"),
            )
            .unwrap();
        assert_eq!(
            registry.register(
                id,
                NativeArtifactKind::RoomKeyExportDestination,
                PathBuf::from("second"),
            ),
            Err(NativeArtifactError::AlreadyRegistered)
        );
        assert_eq!(
            registry
                .take(id, NativeArtifactKind::RoomKeyExportDestination)
                .unwrap(),
            PathBuf::from("first")
        );
    }

    #[test]
    fn unregister_and_drop_clear_paths_without_printing_them() {
        let registry = NativeArtifactRegistry::new();
        let id = request(1);
        registry
            .register(
                id,
                NativeArtifactKind::RecoveryKeyDestination,
                PathBuf::from("private-synthetic-path"),
            )
            .unwrap();
        registry.unregister(id, NativeArtifactKind::RecoveryKeyDestination);
        assert!(registry.is_empty());
        let debug = format!("{registry:?}");
        assert!(!debug.contains("private-synthetic-path"));
    }

    #[test]
    fn dropping_the_registry_deletes_unconsumed_staging_files_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let staging = dir.path().join("koushi-migrated-keys-left-over.json");
        let picked = dir.path().join("user-picked-keys.json");
        std::fs::write(&staging, b"synthetic").expect("staging file");
        std::fs::write(&picked, b"synthetic").expect("picked file");
        let registry = NativeArtifactRegistry::new();
        registry
            .register(
                request(1),
                NativeArtifactKind::MigratedRoomKeysStaging,
                staging.clone(),
            )
            .unwrap();
        registry
            .register(
                request(2),
                NativeArtifactKind::RoomKeyImportSource,
                picked.clone(),
            )
            .unwrap();
        drop(registry);
        assert!(!staging.exists(), "leftover staging file must be deleted");
        assert!(picked.exists(), "a user-picked file is never deleted");
    }
}
