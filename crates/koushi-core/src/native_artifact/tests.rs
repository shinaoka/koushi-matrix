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
    assert!(registry.state.lock().unwrap().rejected.is_empty());

    // Core's rejection arriving after the timeout finds nothing to release.
    registry.unregister(id, kind);
    assert!(registry.state.lock().unwrap().rejected.is_empty());
    assert!(!registry.take_rejection(id, kind));
    // A handler that reaches the command after the timeout cannot take it.
    assert_eq!(registry.take(id, kind), Err(NativeArtifactError::Missing));
}

#[test]
fn abandoning_during_rejection_cleanup_leaves_no_rejection_record() {
    use std::{sync::mpsc, thread, time::Duration};

    let directory = tempfile::tempdir().expect("tempdir");
    let staging = directory.path().join("staged-keys.json");
    std::fs::write(&staging, b"synthetic").expect("staging file");
    let registry = NativeArtifactRegistry::new();
    let id = request(1);
    let kind = NativeArtifactKind::MigratedRoomKeysStaging;
    registry.register(id, kind, staging.clone()).unwrap();

    thread::scope(|scope| {
        let (removed, wait_removed) = mpsc::channel();
        let (resume, wait_resume) = mpsc::channel();
        let registry = &registry;
        let rejection = scope.spawn(move || {
            registry.unregister_with_cleanup(id, kind, |path| {
                removed.send(()).unwrap();
                wait_resume.recv_timeout(Duration::from_secs(5)).unwrap();
                std::fs::remove_file(path).unwrap();
            });
        });

        // Force the timeout to land after Core removes the registration but
        // before cleanup finishes. Recording after cleanup would leak here.
        wait_removed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(registry.is_empty());
        registry.abandon(id, kind);
        resume.send(()).unwrap();
        rejection.join().unwrap();
    });

    assert!(!staging.exists());
    assert!(!registry.take_rejection(id, kind));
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
    assert!(registry.state.lock().unwrap().rejected.is_empty());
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
    assert!(registry.state.lock().unwrap().rejected.is_empty());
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
