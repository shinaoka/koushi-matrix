//! #927: the recovery key Koushi reveals on screen must be the secret-storage
//! key that `recovery().recover()` accepts. The fork's
//! `backups().local_recovery_key()` returns the backup decryption key instead,
//! which `recover()` rejects, so it must never be revealed or saved.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use matrix_sdk::test_utils::mocks::MatrixMockServer;
use wiremock::{Mock, Request, Respond, ResponseTemplate, matchers::path_regex};

use super::{
    MatrixClientSession, MatrixSecureBackupLocalState, MatrixSecureBackupRecoveryState,
    MatrixSecureBackupServerState, SessionInfo, reset_recovery_key,
};
use crate::{MatrixClientStoreConfig, MatrixClientStoreKey};

/// Minimal in-memory global account-data store so secret storage written by
/// one call can be read back by `recover()`.
#[derive(Clone, Default)]
struct AccountDataStore {
    data: Arc<Mutex<HashMap<String, serde_json::Value>>>,
    /// Injects the "new recovery key could not be created" failure a reset hits
    /// when its secret-storage key upload fails (#1997).
    fail_secret_storage_key_writes: Arc<std::sync::atomic::AtomicBool>,
}

impl AccountDataStore {
    fn event_type(request: &Request) -> String {
        request
            .url
            .path()
            .rsplit('/')
            .next()
            .expect("account data path has an event type")
            .to_owned()
    }

    fn set(&self, event_type: &str, content: serde_json::Value) {
        self.data
            .lock()
            .expect("account data store lock")
            .insert(event_type.to_owned(), content);
    }

    fn get(&self, event_type: &str) -> Option<serde_json::Value> {
        self.data
            .lock()
            .expect("account data store lock")
            .get(event_type)
            .cloned()
    }
}

impl Respond for AccountDataStore {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let event_type = Self::event_type(request);
        if request.method.as_str() == "PUT"
            && event_type.starts_with("m.secret_storage.key.")
            && self
                .fail_secret_storage_key_writes
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return ResponseTemplate::new(500).set_body_json(serde_json::json!({
                "errcode": "M_UNKNOWN",
                "error": "synthetic secret storage write failure"
            }));
        }
        let mut store = self.data.lock().expect("account data store lock");
        if request.method.as_str() == "PUT" {
            let body = serde_json::from_slice(&request.body).expect("account data body is JSON");
            store.insert(event_type, body);
            return ResponseTemplate::new(200).set_body_json(serde_json::json!({}));
        }
        match store.get(&event_type) {
            Some(content) => ResponseTemplate::new(200).set_body_json(content),
            None => ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "errcode": "M_NOT_FOUND",
                "error": "Account data not found"
            })),
        }
    }
}

async fn session_with_account_data() -> (MatrixMockServer, MatrixClientSession) {
    let (server, session, _store) = session_with_account_data_store().await;
    (server, session)
}

async fn session_with_account_data_store()
-> (MatrixMockServer, MatrixClientSession, AccountDataStore) {
    session_with_account_data_store_and_builder(None).await
}

async fn session_with_persistent_account_data_store(
    store_config: &MatrixClientStoreConfig,
) -> (MatrixMockServer, MatrixClientSession, AccountDataStore) {
    session_with_account_data_store_and_builder(Some(store_config)).await
}

async fn session_with_account_data_store_and_builder(
    store_config: Option<&MatrixClientStoreConfig>,
) -> (MatrixMockServer, MatrixClientSession, AccountDataStore) {
    let server = MatrixMockServer::new().await;
    let store = AccountDataStore::default();
    Mock::given(path_regex(
        r"^/_matrix/client/(r0|v3)/user/[^/]+/account_data/[^/]+$",
    ))
    .respond_with(store.clone())
    .mount(server.server())
    .await;
    server.mock_query_keys().ok().mount().await;
    server.mock_versions().ok().mount().await;
    let builder = server.client_builder();
    let builder = match store_config {
        Some(store_config) => builder.on_builder(|builder| store_config.apply_to_builder(builder)),
        None => builder,
    };
    let client = builder.build().await;
    let info = SessionInfo {
        homeserver: server.server().uri(),
        user_id: client.user_id().expect("mock user").to_string(),
        device_id: client.device_id().expect("mock device").to_string(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    (
        server,
        MatrixClientSession::from_client_for_testing(client, info),
        store,
    )
}

fn persistent_store_config() -> (tempfile::TempDir, MatrixClientStoreConfig) {
    let dir = tempfile::tempdir().expect("store tempdir");
    let config = MatrixClientStoreConfig::new(dir.path(), MatrixClientStoreKey::new([7; 32]));
    (dir, config)
}

fn copy_store_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).expect("create snapshot store dir");
    for entry in std::fs::read_dir(from).expect("read store dir") {
        let entry = entry.expect("store dir entry");
        let name = entry.file_name();
        let target = to.join(&name);
        if entry.file_type().expect("store entry type").is_dir() {
            copy_store_dir(&entry.path(), &target);
        } else if name.to_string_lossy().ends_with(".sqlite3") {
            // Snapshot each live SQLite database through SQLite itself: a raw
            // file copy races with SQLite removing -wal/-shm sidecars, while
            // VACUUM INTO yields a complete standalone copy of the database.
            let conn = rusqlite::Connection::open(entry.path()).expect("open store sqlite");
            conn.busy_timeout(std::time::Duration::from_secs(5))
                .expect("set store sqlite busy timeout");
            conn.execute(
                "VACUUM INTO ?1",
                rusqlite::params![target.to_str().expect("snapshot path is UTF-8")],
            )
            .expect("snapshot store sqlite database");
        }
    }
}

async fn restart_session(
    session: MatrixClientSession,
    store_config: &MatrixClientStoreConfig,
) -> MatrixClientSession {
    let persistable = session
        .persistable_session()
        .expect("session should be persistable");
    drop(session);
    let restored = crate::restore_session_with_store(&persistable, Some(store_config))
        .await
        .expect("session should restore from the persistent store");
    restored
        .client()
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    restored
}

#[tokio::test]
async fn reset_recovery_key_reveals_a_key_that_recover_accepts() {
    let (_server, session) = session_with_account_data().await;

    let summary = reset_recovery_key(&session, None)
        .await
        .expect("reset_key creates a new secret store");
    let recovery = session.client().encryption().recovery();

    recovery
        .recover(summary.recovery_key.as_str())
        .await
        .expect("the revealed key must unlock secret storage");
}

#[tokio::test]
async fn setup_reveals_the_key_enable_returned_and_recover_accepts_it() {
    let (server, session) = session_with_account_data().await;
    server.mock_room_keys_version().none().mount().await;
    server.mock_add_room_keys_version().ok().mount().await;

    let summary = super::bootstrap_secure_backup(&session, None)
        .await
        .expect("recovery().enable() creates backup and secret storage");

    session
        .client()
        .encryption()
        .recovery()
        .recover(summary.recovery_key.as_str())
        .await
        .expect("the revealed setup key must unlock secret storage");
}

#[tokio::test]
async fn a_backup_decryption_key_is_not_a_recovery_key() {
    let (server, session) = session_with_account_data().await;
    server.mock_room_keys_version().none().mount().await;
    server.mock_add_room_keys_version().ok().mount().await;
    let summary = super::bootstrap_secure_backup(&session, None)
        .await
        .expect("recovery().enable() creates backup and secret storage");

    // The actual export of the fork's `backups().local_recovery_key()`: the
    // base58 backup decryption key. `recover()` must reject it, so Koushi
    // never reveals it as a recovery key.
    let backup_key = session
        .client()
        .encryption()
        .backups()
        .local_recovery_key()
        .await
        .expect("local backup key lookup succeeds")
        .expect("enable() stored a local backup decryption key");
    assert_ne!(backup_key.as_str(), summary.recovery_key.as_str());
    assert!(
        session
            .client()
            .encryption()
            .recovery()
            .recover(backup_key.as_str())
            .await
            .is_err()
    );
}

/// The key returned by `recovery().enable()` is the only copy once setup
/// has created secret storage, so an upload steady-state failure after that
/// point must never drop it (#927 audit regression).
#[tokio::test]
async fn an_upload_settlement_failure_still_reveals_the_created_key() {
    let summary = super::SecureBackupSetupSummary {
        recovery_key: zeroize::Zeroizing::new("synthetic-created-key-927".to_owned()),
    };

    let revealed = super::reveal_created_recovery_key(summary, async {
        Err(super::E2eeTrustError::SecureBackupUploadFailed)
    })
    .await
    .expect("a created key is revealed even when upload has not settled");

    assert_eq!(revealed.recovery_key.as_str(), "synthetic-created-key-927");
}

#[derive(Default)]
struct BackupVersionState {
    body: Option<serde_json::Value>,
    version: u64,
    uploads: Vec<(String, serde_json::Value)>,
    /// A foreign backup installed on the next version read, after that read
    /// itself reports no backup (see `arm_foreign_backup_race`).
    race_backup: Option<serde_json::Value>,
}

/// Minimal server-side key-backup store: echoes back the signed `auth_data`
/// the client created so trust inspection sees a real backup, increments the
/// version on every create, and records room-key uploads per version.
#[derive(Clone, Default)]
struct BackupVersionStore(Arc<Mutex<BackupVersionState>>);

impl BackupVersionStore {
    /// Simulates an out-of-band deletion of the server's active backup version.
    fn delete(&self) {
        self.0.lock().expect("backup version store lock").body = None;
    }

    /// Simulates another client creating a new backup version with a different
    /// key over the current server backup.
    fn create_foreign_backup(&self) {
        let mut state = self.0.lock().expect("backup version store lock");
        let mut body = state.body.clone().expect("an existing backup body");
        body["auth_data"]["public_key"] =
            serde_json::json!(vodozemac::Curve25519PublicKey::from_bytes([9u8; 32]).to_base64());
        state.version += 1;
        state.body = Some(body);
    }

    /// Simulates another client creating a backup between this client's probe
    /// and its `enable_backup()` call: the server starts without a backup, the
    /// next version read reports absent, and the one after that reports a
    /// foreign backup.
    fn arm_foreign_backup_race(&self) {
        let mut state = self.0.lock().expect("backup version store lock");
        let mut body = state.body.take().expect("an existing backup body");
        body["auth_data"]["public_key"] =
            serde_json::json!(vodozemac::Curve25519PublicKey::from_bytes([9u8; 32]).to_base64());
        state.race_backup = Some(body);
    }

    /// Like `arm_foreign_backup_race`, but reveals the existing backup body
    /// unchanged (a valid backup created by another client) on the second read.
    fn arm_hidden_backup_race(&self) {
        let mut state = self.0.lock().expect("backup version store lock");
        state.race_backup = state.body.take();
    }

    fn is_present(&self) -> bool {
        self.0
            .lock()
            .expect("backup version store lock")
            .body
            .is_some()
    }

    fn version(&self) -> String {
        self.0
            .lock()
            .expect("backup version store lock")
            .version
            .to_string()
    }

    fn uploads_for(&self, version: &str) -> Vec<serde_json::Value> {
        self.0
            .lock()
            .expect("backup version store lock")
            .uploads
            .iter()
            .filter(|(uploaded_version, _)| uploaded_version == version)
            .map(|(_, body)| body.clone())
            .collect()
    }
}

impl Respond for BackupVersionStore {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut state = self.0.lock().expect("backup version store lock");
        if request.url.path().ends_with("/room_keys/keys") {
            let version = request
                .url
                .query_pairs()
                .find(|(key, _)| key == "version")
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).expect("room keys upload body is JSON");
            state.uploads.push((version, body));
            return ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "count": 1, "etag": "0" }));
        }
        if request.method.as_str() == "POST" {
            let body: serde_json::Value =
                serde_json::from_slice(&request.body).expect("backup version body is JSON");
            state.version += 1;
            state.body = Some(body);
            return ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "version": state.version.to_string() }));
        }
        if let Some(foreign) = state.race_backup.take() {
            state.version += 1;
            state.body = Some(foreign);
            return ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "errcode": "M_NOT_FOUND",
                "error": "No current backup version"
            }));
        }
        match state.body.as_ref() {
            Some(body) => ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "algorithm": body["algorithm"],
                "auth_data": body["auth_data"],
                "count": 0,
                "etag": "0",
                "version": state.version.to_string(),
            })),
            None => ResponseTemplate::new(404).set_body_json(serde_json::json!({
                "errcode": "M_NOT_FOUND",
                "error": "No current backup version"
            })),
        }
    }
}

async fn mount_backup_version_store(
    server: &MatrixMockServer,
    backup_versions: &BackupVersionStore,
) {
    Mock::given(path_regex(
        r"^/_matrix/client/(r0|v3|unstable)/room_keys/version$",
    ))
    .respond_with(backup_versions.clone())
    .mount(server.server())
    .await;
    Mock::given(path_regex(
        r"^/_matrix/client/(r0|v3|unstable)/room_keys/keys$",
    ))
    .respond_with(backup_versions.clone())
    .mount(server.server())
    .await;
}

/// NEW-1: `enable()` created and enabled the backup but was interrupted before
/// `create_secret_store`. The lost-key reset must be admitted and complete the
/// missing secret storage with a key `recover()` accepts.
#[tokio::test]
async fn reset_completes_secret_storage_after_an_interrupted_enable() {
    let (server, session) = session_with_account_data().await;
    Mock::given(path_regex(
        r"^/_matrix/client/(r0|v3|unstable)/room_keys/version$",
    ))
    .respond_with(BackupVersionStore::default())
    .mount(server.server())
    .await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    let encryption = session.client().encryption();
    encryption
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    // What `enable()` does before creating secret storage.
    encryption.backups().create().await.expect("backup created");

    let inspection = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert!(
        inspection.recovery_key_reset_is_possible(),
        "interrupted enable must admit the reset: {inspection:?}"
    );

    let summary = session
        .reset_secure_backup_recovery_key(None)
        .await
        .expect("reset completes the missing secret storage");
    encryption
        .recovery()
        .recover(summary.recovery_key.as_str())
        .await
        .expect("the reset key unlocks the new secret storage");
}

/// #1997: a reset can start from a healthy backup, so a failure inside
/// `reset_key()` reveals nothing and the previous key still works. Leaving the
/// marker set would present that key as lost, close reading, and offer only a
/// destructive reset as the way out.
#[tokio::test]
async fn a_failed_reset_from_a_healthy_backup_keeps_the_current_key() {
    let (server, session, store) = session_with_account_data_store().await;
    mount_backup_and_cross_signing(&server, &session).await;
    assert!(
        session
            .inspect_secure_backup()
            .await
            .expect("inspection succeeds")
            .recovery_key_reset_is_possible(),
        "a healthy backup admits the reset"
    );
    assert!(
        !session
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "no reveal is awaited yet"
    );

    store
        .fail_secret_storage_key_writes
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        session
            .reset_secure_backup_recovery_key(None)
            .await
            .is_err(),
        "the injected secret-storage failure must fail the reset"
    );
    assert!(
        !session
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "a failed reset reveals no key, so the delivery marker must not claim one"
    );
}

/// The lost-key origin keeps its marker: that reveal really is unknown to the
/// user, so a second failed reset must not make the account look healthy.
#[tokio::test]
async fn a_failed_reset_of_an_awaited_reveal_keeps_the_marker() {
    let (server, session, store) = session_with_account_data_store().await;
    mount_backup_and_cross_signing(&server, &session).await;
    session
        .set_recovery_key_delivery_pending(true)
        .await
        .expect("marker write");

    store
        .fail_secret_storage_key_writes
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        session
            .reset_secure_backup_recovery_key(None)
            .await
            .is_err(),
        "the injected secret-storage failure must fail the reset"
    );
    assert!(
        session
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "an interrupted reveal stays pending"
    );
}

async fn mount_backup_and_cross_signing(server: &MatrixMockServer, session: &MatrixClientSession) {
    Mock::given(path_regex(
        r"^/_matrix/client/(r0|v3|unstable)/room_keys/version$",
    ))
    .respond_with(BackupVersionStore::default())
    .mount(server.server())
    .await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    session
        .client()
        .encryption()
        .backups()
        .create()
        .await
        .expect("backup created");
}

/// #1049: the identity bootstrap sets the delivery-pending marker before
/// `enable()`. When `enable()` then fails no key was revealed, so the marker
/// must not survive to force a later recovery-key reset.
#[tokio::test]
async fn a_failed_identity_bootstrap_enable_clears_the_delivery_marker() {
    let (server, session) = session_with_account_data().await;
    server.mock_room_keys_version().none().mount().await;
    server.mock_add_room_keys_version().error500().mount().await;

    assert!(
        session
            .bootstrap_identity_secure_backup(None)
            .await
            .is_err(),
        "the injected backup-creation failure must fail the bootstrap"
    );
    assert!(
        !session
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "a failed bootstrap must not leave the delivery marker set"
    );
}

/// #2843: after the server's active backup version is deleted out-of-band, the
/// local crypto store still holds the old backup key, so `recovery().enable()`
/// skips creating a server backup. Creating a recovery key must recreate the
/// backup on the server and let the gate open after the saved confirmation.
#[tokio::test]
async fn setup_recreates_the_server_backup_after_its_version_was_deleted() {
    let (_store_dir, store_config) = persistent_store_config();
    let (server, session, _store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    let encryption = session.client().encryption();
    encryption
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");

    // Seed one room key so backup uploads can be observed across versions.
    let key_dir = tempfile::tempdir().expect("key export tempdir");
    let key_path = key_dir.path().join("room-keys.txt");
    std::fs::write(
        &key_path,
        super::e2ee_trust_tests::ELEMENT_COMPATIBLE_KEY_EXPORT,
    )
    .expect("write room key fixture");
    let imported = super::import_room_keys_from_file(
        &session,
        key_path,
        &koushi_state::AuthSecret::new("1234"),
    )
    .await
    .expect("room key fixture imports");
    assert_eq!(imported.imported_count, 1);

    let first_key = session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    assert_eq!(backup_versions.version(), "1");
    assert!(
        !backup_versions.uploads_for("1").is_empty(),
        "the seeded room key must upload to version 1"
    );
    let first_inspection = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        first_inspection.server,
        MatrixSecureBackupServerState::Present
    );
    assert_eq!(
        first_inspection.recommended_gate_state(),
        koushi_state::SecureBackupGateState::Ready
    );

    backup_versions.delete();
    assert!(!backup_versions.is_present());
    // A restart resumes from the stale local backup key in the SQLite store.
    let session = restart_session(session, &store_config).await;
    let after_delete = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(after_delete.server, MatrixSecureBackupServerState::Absent);
    assert_eq!(after_delete.local, MatrixSecureBackupLocalState::Enabled);
    assert_eq!(
        after_delete.recommended_gate_state(),
        koushi_state::SecureBackupGateState::SetupRequired
    );

    let new_key = session
        .setup_secure_backup(None)
        .await
        .expect("creating a recovery key recreates the server backup");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");

    assert!(
        backup_versions.is_present(),
        "a new server backup must exist"
    );
    assert_eq!(backup_versions.version(), "2");
    assert!(
        !backup_versions.uploads_for("2").is_empty(),
        "the room key must upload again to the recreated version 2"
    );
    let final_inspection = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        final_inspection.server,
        MatrixSecureBackupServerState::Present
    );
    assert_eq!(
        final_inspection.local,
        MatrixSecureBackupLocalState::Enabled
    );
    assert_eq!(
        final_inspection.recovery,
        MatrixSecureBackupRecoveryState::Enabled
    );
    assert_eq!(
        final_inspection.recommended_gate_state(),
        koushi_state::SecureBackupGateState::Ready,
        "the gate must not return to SetupRequired"
    );
    assert_ne!(
        new_key.recovery_key.as_str(),
        first_key.recovery_key.as_str()
    );
    session
        .client()
        .encryption()
        .recovery()
        .recover(new_key.recovery_key.as_str())
        .await
        .expect("the new recovery key unlocks secret storage");
}

/// #2843: another client disabled recovery while this device kept the old local
/// backup key across a restart. Re-enabling must recreate the server backup and
/// write both the stable and unstable backup-enabled account-data markers.
#[tokio::test]
async fn reenable_after_external_disable_marks_backups_enabled() {
    let (_store_dir, store_config) = persistent_store_config();
    let (server, session, store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    let first_key = session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    assert_eq!(backup_versions.version(), "1");

    // Another client disables recovery: deletes the server backup, empties the
    // default secret-storage key and marks backups disabled.
    backup_versions.delete();
    store.set("m.secret_storage.default_key", serde_json::json!({}));
    store.set("m.key_backup", serde_json::json!({ "enabled": false }));
    store.set(
        "m.org.matrix.custom.backup_disabled",
        serde_json::json!({ "disabled": true }),
    );

    let session = restart_session(session, &store_config).await;
    let disabled = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(disabled.server, MatrixSecureBackupServerState::Absent);
    assert_eq!(disabled.local, MatrixSecureBackupLocalState::Enabled);
    assert_eq!(disabled.recovery, MatrixSecureBackupRecoveryState::Disabled);
    assert_eq!(
        disabled.recommended_gate_state(),
        koushi_state::SecureBackupGateState::ExplicitlyDisabledRequiresSetup
    );

    let new_key = session
        .reenable_secure_backup(None)
        .await
        .expect("re-enable recreates the server backup");
    assert!(backup_versions.is_present());
    assert_eq!(backup_versions.version(), "2");
    assert_eq!(
        store.get("m.key_backup"),
        Some(serde_json::json!({ "enabled": true })),
        "the stable m.key_backup marker must be enabled"
    );
    assert_eq!(
        store.get("m.org.matrix.custom.backup_disabled"),
        Some(serde_json::json!({ "disabled": false })),
        "the unstable marker must also be enabled"
    );
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    let final_inspection = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        final_inspection.server,
        MatrixSecureBackupServerState::Present
    );
    assert_eq!(
        final_inspection.recovery,
        MatrixSecureBackupRecoveryState::Enabled
    );
    assert_eq!(
        final_inspection.recommended_gate_state(),
        koushi_state::SecureBackupGateState::Ready
    );
    assert_ne!(
        new_key.recovery_key.as_str(),
        first_key.recovery_key.as_str()
    );
    session
        .client()
        .encryption()
        .recovery()
        .recover(new_key.recovery_key.as_str())
        .await
        .expect("the new recovery key unlocks secret storage");
}

/// The passphrase branch of `enable_key_backup` went through `enable()` alone
/// and had the same stale-local-key bug; it must also recreate and mark backups
/// enabled.
#[tokio::test]
async fn enable_key_backup_with_passphrase_recreates_after_external_disable() {
    let (_store_dir, store_config) = persistent_store_config();
    let (server, session, store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");

    backup_versions.delete();
    store.set("m.secret_storage.default_key", serde_json::json!({}));
    store.set("m.key_backup", serde_json::json!({ "enabled": false }));
    store.set(
        "m.org.matrix.custom.backup_disabled",
        serde_json::json!({ "disabled": true }),
    );
    let session = restart_session(session, &store_config).await;

    super::enable_key_backup(
        &session,
        Some(&koushi_state::AuthSecret::new("synthetic-passphrase")),
    )
    .await
    .expect("passphrase enable recreates the server backup");

    assert!(backup_versions.is_present());
    assert_eq!(backup_versions.version(), "2");
    assert_eq!(
        store.get("m.key_backup"),
        Some(serde_json::json!({ "enabled": true }))
    );
    assert_eq!(
        store.get("m.org.matrix.custom.backup_disabled"),
        Some(serde_json::json!({ "disabled": false }))
    );
    let inspection = session
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        inspection.recommended_gate_state(),
        koushi_state::SecureBackupGateState::Ready
    );
}

/// #2866: another client creates a backup between this client's probe and
/// `enable_backup()`. The local key does not fit that backup, so creating a
/// recovery key must refuse instead of continuing with the stale key.
#[tokio::test]
async fn bootstrap_refuses_when_another_client_creates_a_backup_during_recreate() {
    let (_store_dir, store_config) = persistent_store_config();
    let (server, session, store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    assert_eq!(backup_versions.version(), "1");

    backup_versions.arm_foreign_backup_race();
    let session = restart_session(session, &store_config).await;
    let default_key_before = store.get("m.secret_storage.default_key");

    let error = super::bootstrap_secure_backup(&session, None)
        .await
        .expect_err("a backup the local key does not fit must not be overwritten");
    assert_eq!(error, super::E2eeTrustError::SecureBackupAlreadyExists);

    assert!(backup_versions.is_present());
    assert_eq!(
        backup_versions.version(),
        "2",
        "the other client's backup must not be replaced"
    );
    assert_eq!(
        store.get("m.secret_storage.default_key"),
        default_key_before,
        "secret storage must not be rotated after refusing"
    );
}

/// #2866: `enable_key_backup(Some(passphrase))` with a stale local key and a
/// different backup on the server must refuse instead of switching secret
/// storage and default key with the stale key.
#[tokio::test]
async fn enable_key_backup_with_passphrase_refuses_a_different_server_backup() {
    let (_store_dir, store_config) = persistent_store_config();
    let (server, session, store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    assert_eq!(backup_versions.version(), "1");

    backup_versions.create_foreign_backup();
    assert_eq!(backup_versions.version(), "2");
    let default_key_before = store.get("m.secret_storage.default_key");

    let error = super::enable_key_backup(
        &session,
        Some(&koushi_state::AuthSecret::new("synthetic-passphrase")),
    )
    .await
    .expect_err("a backup the local key does not fit must not be overwritten");
    assert_eq!(error, super::E2eeTrustError::SecureBackupAlreadyExists);

    assert_eq!(
        backup_versions.version(),
        "2",
        "the other client's backup must not be replaced"
    );
    assert_eq!(
        store.get("m.secret_storage.default_key"),
        default_key_before,
        "secret storage must not be rotated after refusing"
    );
}

/// #2866: a refused setup race must clear the delivery-pending marker so
/// recovering the other client's valid backup opens the gate instead of
/// blocking on `RecoveryKeyDeliveryRequired`.
#[tokio::test]
async fn setup_refusal_after_foreign_backup_race_clears_the_delivery_marker() {
    let (store_dir, store_config) = persistent_store_config();
    let (server, session, _store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    assert_eq!(backup_versions.version(), "1");
    assert!(
        !session
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "no reveal is awaited after confirmation"
    );

    // Snapshot the store while it still holds the stale local backup key and
    // version 1.
    let persistable = session
        .persistable_session()
        .expect("session should be persistable");
    drop(session);
    let snapshot_dir = tempfile::tempdir().expect("snapshot tempdir");
    copy_store_dir(store_dir.path(), snapshot_dir.path());
    let snapshot_config =
        MatrixClientStoreConfig::new(snapshot_dir.path(), MatrixClientStoreKey::new([7; 32]));

    // The other client replaces the server backup with a valid version 2 and
    // secret storage carrying its recovery key.
    let live = crate::restore_session_with_store(&persistable, Some(&store_config))
        .await
        .expect("session should restore from the persistent store");
    live.client()
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    backup_versions.delete();
    live.client()
        .encryption()
        .backups()
        .create()
        .await
        .expect("the other client creates a new backup");
    let other_recovery_key = live
        .client()
        .encryption()
        .recovery()
        .enable()
        .await
        .expect("the other client creates secret storage for its backup");
    assert_eq!(backup_versions.version(), "2");
    drop(live);

    // Restore the stale session and race its probe against the existing
    // backup, so setup refuses after setting the marker.
    let stale = crate::restore_session_with_store(&persistable, Some(&snapshot_config))
        .await
        .expect("stale session should restore from the snapshot store");
    stale
        .client()
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    backup_versions.arm_hidden_backup_race();

    let error = stale
        .setup_secure_backup(None)
        .await
        .expect_err("a backup the local key does not fit must not be overwritten");
    assert_eq!(error, super::E2eeTrustError::SecureBackupAlreadyExists);
    assert!(
        !stale
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "a refused setup reveals no key, so the delivery marker must be clear"
    );
    let refused = stale
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        refused.recommended_gate_state(),
        koushi_state::SecureBackupGateState::ExistingBackupNeedsRecovery {
            failure: Some(koushi_state::SecureBackupGateFailureKind::BackupKeyMismatch),
        }
    );

    stale
        .recover_secure_backup(&koushi_state::RecoveryRequest {
            secret: koushi_state::AuthSecret::new(other_recovery_key),
        })
        .await
        .expect("recovering the other backup's valid key succeeds");

    let recovered = stale
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        recovered.recommended_gate_state(),
        koushi_state::SecureBackupGateState::Ready,
        "a cleared delivery marker must not block the gate after recovery"
    );
}

/// #2871: a refused setup race must keep a delivery-pending marker that was
/// already set (an interrupted earlier reveal), so recovering the other
/// client's backup still asks for the lost key confirmation.
#[tokio::test]
async fn setup_refusal_after_foreign_backup_race_keeps_an_already_pending_marker() {
    let (store_dir, store_config) = persistent_store_config();
    let (server, session, _store) = session_with_persistent_account_data_store(&store_config).await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;
    session
        .client()
        .encryption()
        .bootstrap_cross_signing(None)
        .await
        .expect("cross-signing bootstrap");
    session
        .setup_secure_backup(None)
        .await
        .expect("initial setup creates backup and recovery key");
    session
        .confirm_recovery_key_delivered()
        .await
        .expect("confirm saved recovery key");
    assert_eq!(backup_versions.version(), "1");

    // Snapshot the store while it still holds the stale local backup key and
    // version 1.
    let persistable = session
        .persistable_session()
        .expect("session should be persistable");
    drop(session);
    let snapshot_dir = tempfile::tempdir().expect("snapshot tempdir");
    copy_store_dir(store_dir.path(), snapshot_dir.path());
    let snapshot_config =
        MatrixClientStoreConfig::new(snapshot_dir.path(), MatrixClientStoreKey::new([7; 32]));

    // The other client replaces the server backup with a valid version 2 and
    // secret storage carrying its recovery key.
    let live = crate::restore_session_with_store(&persistable, Some(&store_config))
        .await
        .expect("session should restore from the persistent store");
    live.client()
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    backup_versions.delete();
    live.client()
        .encryption()
        .backups()
        .create()
        .await
        .expect("the other client creates a new backup");
    let other_recovery_key = live
        .client()
        .encryption()
        .recovery()
        .enable()
        .await
        .expect("the other client creates secret storage for its backup");
    assert_eq!(backup_versions.version(), "2");
    drop(live);

    // Restore the stale session with a delivery marker left by an interrupted
    // earlier reveal, then race its probe against the existing backup so setup
    // refuses after seeing the marker already pending.
    let stale = crate::restore_session_with_store(&persistable, Some(&snapshot_config))
        .await
        .expect("stale session should restore from the snapshot store");
    stale
        .client()
        .encryption()
        .wait_for_e2ee_initialization_tasks()
        .await;
    stale
        .set_recovery_key_delivery_pending(true)
        .await
        .expect("marker write");
    backup_versions.arm_hidden_backup_race();

    let error = stale
        .setup_secure_backup(None)
        .await
        .expect_err("a backup the local key does not fit must not be overwritten");
    assert_eq!(error, super::E2eeTrustError::SecureBackupAlreadyExists);
    assert!(
        stale
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "a refused setup must keep a delivery marker that was already pending"
    );
    let refused = stale
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        refused.recommended_gate_state(),
        koushi_state::SecureBackupGateState::ExistingBackupNeedsRecovery {
            failure: Some(koushi_state::SecureBackupGateFailureKind::BackupKeyMismatch),
        }
    );

    stale
        .recover_secure_backup(&koushi_state::RecoveryRequest {
            secret: koushi_state::AuthSecret::new(other_recovery_key),
        })
        .await
        .expect("recovering the other backup's valid key succeeds");

    let recovered = stale
        .inspect_secure_backup()
        .await
        .expect("inspection succeeds");
    assert_eq!(
        recovered.recommended_gate_state(),
        koushi_state::SecureBackupGateState::RecoveryKeyDeliveryRequired,
        "the kept delivery marker must still require the key confirmation after recovery"
    );
}

/// #2866: when no local backup key is active, `enable()` itself reports
/// `BackupExistsOnServer`. It must map to `SecureBackupAlreadyExists` and clear
/// the delivery marker set by setup, just like the stale-local-key path.
#[tokio::test]
async fn setup_refusal_from_enable_without_local_key_clears_the_delivery_marker() {
    let (server, session, store) = session_with_account_data_store().await;
    let backup_versions = BackupVersionStore::default();
    mount_backup_version_store(&server, &backup_versions).await;
    server.mock_upload_keys().ok().mount().await;
    server.mock_upload_cross_signing_keys().ok().mount().await;
    server
        .mock_upload_cross_signing_signatures()
        .ok()
        .mount()
        .await;

    // Another client already owns a backup on the server.
    let other_client = server.client_builder().build().await;
    other_client
        .encryption()
        .backups()
        .create()
        .await
        .expect("the other client creates a backup");
    assert!(backup_versions.is_present());
    assert_eq!(backup_versions.version(), "1");
    let default_key_before = store.get("m.secret_storage.default_key");

    // This session has no local backup key; hide the server backup from the
    // setup probe so `enable()` is the call that discovers it.
    assert!(
        !session.client().encryption().backups().are_enabled().await,
        "this session must not have an active local backup key"
    );
    backup_versions.arm_hidden_backup_race();

    let error = session
        .setup_secure_backup(None)
        .await
        .expect_err("a server backup must not be overwritten");
    assert_eq!(error, super::E2eeTrustError::SecureBackupAlreadyExists);
    assert!(
        !session
            .recovery_key_delivery_pending()
            .await
            .expect("marker read"),
        "a refused setup reveals no key, so the delivery marker must be clear"
    );
    assert_eq!(
        backup_versions.version(),
        "2",
        "the other client's backup must not be replaced"
    );
    assert_eq!(
        store.get("m.secret_storage.default_key"),
        default_key_before,
        "secret storage must not be rotated after refusing"
    );
}
