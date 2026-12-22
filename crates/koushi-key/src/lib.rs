use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex},
};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use hkdf::Hkdf;
use koushi_protocol::SessionKeyId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

pub const LOCAL_UNLOCK_SECRET_LEN: usize = 32;
pub const VAULT_MASTER_KEY_LEN: usize = 32;
const LOCAL_STORE_ID_LEN: usize = 16;

const SDK_STORE_INFO: &[u8] = b"koushi-desktop:sdk-store";
const SEARCH_INDEX_INFO: &[u8] = b"koushi-desktop:search-index";
const COMPOSER_DRAFTS_INFO: &[u8] = b"koushi-desktop:composer-drafts";
const SCHEDULED_SENDS_INFO: &[u8] = b"koushi-desktop:scheduled-sends";
const MENTION_LOG_INFO: &[u8] = b"koushi-desktop:mention-log";
const NAVIGATION_INFO: &[u8] = b"koushi-desktop:navigation";
const ROOM_PREFERENCES_INFO: &[u8] = b"koushi-desktop:room-preferences";
const ROOM_ACTIVITY_INFO: &[u8] = b"koushi-desktop:room-activity";
const OWN_SESSION_CHECK_INFO: &[u8] = b"koushi-desktop:own-session-check";
const RECOVERY_KEY_QUESTION_INFO: &[u8] = b"koushi-desktop:recovery-key-question";
const ACCOUNT_SETTINGS_INFO: &[u8] = b"koushi-desktop:account-settings";
const READ_STATE_OUTBOX_INFO: &[u8] = b"koushi-desktop:read-state-outbox";
const SEARCH_PROGRESS_INFO: &[u8] = b"koushi-desktop:search-progress";
const LAST_SESSION_ACCOUNT_NAME: &str = "koushi-desktop:last-session:v1";
const SAVED_SESSIONS_ACCOUNT_NAME: &str = "koushi-desktop:saved-sessions:v1";
const CREDENTIAL_VAULT_KEY_ACCOUNT_NAME: &str = "koushi-desktop:credential-vault-key:v1";
const PENDING_LOGIN_JOURNAL_ACCOUNT_NAME: &str = "koushi-desktop:pending-login-journal:v1";
const LOCAL_STORE_MIGRATION_ACCOUNT_NAME: &str = "koushi-desktop:local-store-migration:v1";
const NOTIFICATION_SINK_SECRET_PREFIX: &str = "koushi-desktop:notification-sink-secret:v1:";
const NOTIFICATION_SINK_SECRET_ID_MAX_BYTES: usize = 64;
const NOTIFICATION_SINK_SECRET_MAX_BYTES: usize = 512;
const KEPT_RECOVERY_KEY_PREFIX: &str = "koushi-desktop:recovery-key:v1:";
/// Windows stores at most 2560 bytes, as UTF-16.
const KEPT_RECOVERY_KEY_MAX_BYTES: usize = 1024;
const GIF_PROVIDER_API_KEY_PREFIX: &str = "koushi-desktop:gif-provider-api-key:v1:";
const GIF_PROVIDER_SECRET_ID_MAX_BYTES: usize = 64;
const GIF_PROVIDER_API_KEY_MAX_BYTES: usize = 512;

pub fn last_session_account_name() -> &'static str {
    LAST_SESSION_ACCOUNT_NAME
}

pub fn saved_sessions_account_name() -> &'static str {
    SAVED_SESSIONS_ACCOUNT_NAME
}

pub fn credential_vault_key_account_name() -> &'static str {
    CREDENTIAL_VAULT_KEY_ACCOUNT_NAME
}

pub fn pending_login_journal_account_name() -> &'static str {
    PENDING_LOGIN_JOURNAL_ACCOUNT_NAME
}

pub fn local_store_migration_account_name() -> &'static str {
    LOCAL_STORE_MIGRATION_ACCOUNT_NAME
}

#[derive(Debug, Error)]
pub enum LocalSecretError {
    // Credential-backend failures are carried as the platform-free
    // `CredentialBackendErrorKind`; the platform adapter maps raw OS errors
    // into a kind so consumers (e.g. koushi-core) never see platform
    // error types.
    #[error("credential backend error: {0}")]
    CredentialBackend(CredentialBackendErrorKind),
    #[error("key derivation failed")]
    Derivation,
    #[error("base64 decode error: {0}")]
    Base64Decode(#[from] base64::DecodeError),
    #[error("invalid secret length: expected {expected} bytes, got {actual}")]
    InvalidSecretLength { expected: usize, actual: usize },
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid notification sink secret id")]
    InvalidNotificationSinkSecretId,
    #[error("invalid notification sink secret")]
    InvalidNotificationSinkSecret,
    #[error("recovery key to keep is empty or too long")]
    InvalidKeptRecoveryKey,
    #[error("invalid GIF provider secret id")]
    InvalidGifProviderSecretId,
    #[error("invalid GIF provider API key")]
    InvalidGifProviderApiKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialBackendErrorKind {
    Unavailable,
    LockedOrInaccessible,
    MissingCredential,
    Corrupt,
}

impl fmt::Display for CredentialBackendErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => formatter.write_str("unavailable"),
            Self::LockedOrInaccessible => formatter.write_str("locked or inaccessible"),
            Self::MissingCredential => formatter.write_str("missing credential"),
            Self::Corrupt => formatter.write_str("corrupt"),
        }
    }
}

/// Platform-independent credential store port.
///
/// Implementations provide OS-specific or test credential storage. The trait
/// is **object-safe** so callers can use `Arc<dyn CredentialBackend>`.
pub trait CredentialBackend: fmt::Debug + Send + Sync + 'static {
    fn set_password(
        &self,
        service_name: &str,
        account_name: &str,
        value: &str,
    ) -> Result<(), CredentialBackendErrorKind>;

    fn get_password(
        &self,
        service_name: &str,
        account_name: &str,
    ) -> Result<String, CredentialBackendErrorKind>;

    fn delete_password(
        &self,
        service_name: &str,
        account_name: &str,
    ) -> Result<(), CredentialBackendErrorKind>;
}

/// Forwarding blanket impl so `Arc<dyn CredentialBackend>` is itself a
/// `CredentialBackend`. This lets callers hold an `Arc<dyn>` as the backend
/// type and inject the real OS adapter from the platform layer.
impl<T: CredentialBackend + ?Sized> CredentialBackend for Arc<T> {
    fn set_password(
        &self,
        service_name: &str,
        account_name: &str,
        value: &str,
    ) -> Result<(), CredentialBackendErrorKind> {
        (**self).set_password(service_name, account_name, value)
    }

    fn get_password(
        &self,
        service_name: &str,
        account_name: &str,
    ) -> Result<String, CredentialBackendErrorKind> {
        (**self).get_password(service_name, account_name)
    }

    fn delete_password(
        &self,
        service_name: &str,
        account_name: &str,
    ) -> Result<(), CredentialBackendErrorKind> {
        (**self).delete_password(service_name, account_name)
    }
}

#[derive(Clone, Default)]
pub struct InMemoryCredentialBackend {
    inner: Arc<Mutex<InMemoryCredentialBackendState>>,
}

#[derive(Default)]
struct InMemoryCredentialBackendState {
    entries: BTreeMap<(String, String), String>,
    error: Option<CredentialBackendErrorKind>,
    delete_error: Option<CredentialBackendErrorKind>,
    get_password_count: usize,
}

impl InMemoryCredentialBackend {
    pub fn set_error(&self, error: CredentialBackendErrorKind) {
        self.inner.lock().expect("in-memory backend mutex").error = Some(error);
    }

    pub fn clear_error(&self) {
        self.inner.lock().expect("in-memory backend mutex").error = None;
    }

    pub fn set_delete_error(&self, error: CredentialBackendErrorKind) {
        self.inner
            .lock()
            .expect("in-memory backend mutex")
            .delete_error = Some(error);
    }

    pub fn clear_delete_error(&self) {
        self.inner
            .lock()
            .expect("in-memory backend mutex")
            .delete_error = None;
    }

    pub fn get_password_count(&self) -> usize {
        self.inner
            .lock()
            .expect("in-memory backend mutex")
            .get_password_count
    }

    pub fn contains_entry(&self, service_name: &str, account_name: &str) -> bool {
        self.inner
            .lock()
            .expect("in-memory backend mutex")
            .entries
            .contains_key(&(service_name.to_owned(), account_name.to_owned()))
    }
}

impl fmt::Debug for InMemoryCredentialBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.inner.lock().map_err(|_| fmt::Error)?;
        formatter
            .debug_struct("InMemoryCredentialBackend")
            .field("entry_count", &state.entries.len())
            .field("has_error", &state.error.is_some())
            .field("has_delete_error", &state.delete_error.is_some())
            .field("get_password_count", &state.get_password_count)
            .finish()
    }
}

impl CredentialBackend for InMemoryCredentialBackend {
    fn set_password(
        &self,
        service_name: &str,
        account_name: &str,
        value: &str,
    ) -> Result<(), CredentialBackendErrorKind> {
        let mut state = self.inner.lock().expect("in-memory backend mutex");
        if let Some(error) = state.error {
            return Err(error);
        }
        state.entries.insert(
            (service_name.to_owned(), account_name.to_owned()),
            value.to_owned(),
        );
        Ok(())
    }

    fn get_password(
        &self,
        service_name: &str,
        account_name: &str,
    ) -> Result<String, CredentialBackendErrorKind> {
        let mut state = self.inner.lock().expect("in-memory backend mutex");
        state.get_password_count += 1;
        if let Some(error) = state.error {
            return Err(error);
        }
        state
            .entries
            .get(&(service_name.to_owned(), account_name.to_owned()))
            .cloned()
            .ok_or(CredentialBackendErrorKind::MissingCredential)
    }

    fn delete_password(
        &self,
        service_name: &str,
        account_name: &str,
    ) -> Result<(), CredentialBackendErrorKind> {
        let mut state = self.inner.lock().expect("in-memory backend mutex");
        if let Some(error) = state.error {
            return Err(error);
        }
        if let Some(error) = state.delete_error {
            return Err(error);
        }
        state
            .entries
            .remove(&(service_name.to_owned(), account_name.to_owned()));
        Ok(())
    }
}

pub trait SessionKeyIdCredentialNames {
    fn account_name(&self) -> String;
    fn local_unlock_account_name(&self) -> String;
    fn matrix_session_account_name(&self) -> String;
}

impl SessionKeyIdCredentialNames for SessionKeyId {
    fn account_name(&self) -> String {
        self.local_unlock_account_name()
    }

    fn local_unlock_account_name(&self) -> String {
        format!(
            "v1|{}|{}|{}",
            URL_SAFE_NO_PAD.encode(self.homeserver.as_bytes()),
            URL_SAFE_NO_PAD.encode(self.user_id.as_bytes()),
            URL_SAFE_NO_PAD.encode(self.device_id.as_bytes())
        )
    }

    fn matrix_session_account_name(&self) -> String {
        format!("matrix-session|{}", self.local_unlock_account_name())
    }
}

/// Opaque, validated identity for an account-local encrypted store.
///
/// The value is intentionally not printable: it is a filesystem/credential
/// lookup key, not an application or diagnostic identifier.
#[derive(Clone, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub struct LocalStoreId(String);

impl LocalStoreId {
    pub fn generate() -> Self {
        Self(URL_SAFE_NO_PAD.encode(rand::random::<[u8; LOCAL_STORE_ID_LEN]>()))
    }

    pub fn parse(value: &str) -> Result<Self, LocalSecretError> {
        let decoded = URL_SAFE_NO_PAD
            .decode(value)
            .map_err(LocalSecretError::Base64Decode)?;
        if decoded.len() != LOCAL_STORE_ID_LEN || value != URL_SAFE_NO_PAD.encode(&decoded) {
            return Err(LocalSecretError::InvalidSecretLength {
                expected: LOCAL_STORE_ID_LEN,
                actual: decoded.len(),
            });
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LocalStoreId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LocalStoreId(..)")
    }
}

/// The account-local identity and secret used to derive every encrypted store
/// key.  The identity is opaque and the secret never has a printable/debug
/// representation.
pub struct LocalStoreBinding {
    local_store_id: LocalStoreId,
    unlock_secret: LocalUnlockSecret,
}

impl LocalStoreBinding {
    pub fn new(local_store_id: LocalStoreId, unlock_secret: LocalUnlockSecret) -> Self {
        Self {
            local_store_id,
            unlock_secret,
        }
    }

    pub fn generate() -> Self {
        Self::new(LocalStoreId::generate(), LocalUnlockSecret::generate())
    }

    pub fn local_store_id(&self) -> &LocalStoreId {
        &self.local_store_id
    }

    pub fn unlock_secret(&self) -> &LocalUnlockSecret {
        &self.unlock_secret
    }
}

impl fmt::Debug for LocalStoreBinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LocalStoreBinding(..)")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct LastSessionPointer {
    session_key_id: SessionKeyId,
}

impl LastSessionPointer {
    pub fn new(session_key_id: SessionKeyId) -> Self {
        Self { session_key_id }
    }

    pub fn session_key_id(&self) -> &SessionKeyId {
        &self.session_key_id
    }

    pub fn to_json(&self) -> Result<String, LocalSecretError> {
        serde_json::to_string(&self.session_key_id).map_err(LocalSecretError::Json)
    }

    pub fn from_json(value: &str) -> Result<Self, LocalSecretError> {
        Ok(Self {
            session_key_id: serde_json::from_str(value).map_err(LocalSecretError::Json)?,
        })
    }
}

impl fmt::Debug for LastSessionPointer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LastSessionPointer(..)")
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct SavedSessionIndex {
    sessions: Vec<SessionKeyId>,
    tabs: Vec<SavedAccountTab>,
    selected_account: Option<koushi_protocol::AccountKey>,
}

#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
pub struct SavedAccountTab {
    pub account_key: koushi_protocol::AccountKey,
    pub homeserver: String,
}

impl SavedSessionIndex {
    pub fn new() -> Self {
        Self {
            sessions: Vec::new(),
            tabs: Vec::new(),
            selected_account: None,
        }
    }

    pub fn sessions(&self) -> &[SessionKeyId] {
        &self.sessions
    }

    pub fn tabs(&self) -> &[SavedAccountTab] {
        &self.tabs
    }

    pub fn selected_account(&self) -> Option<&koushi_protocol::AccountKey> {
        self.selected_account.as_ref()
    }

    pub fn select_account(&mut self, account_key: &koushi_protocol::AccountKey) -> bool {
        if self.tabs.iter().any(|tab| &tab.account_key == account_key) {
            self.selected_account = Some(account_key.clone());
            true
        } else {
            false
        }
    }

    pub fn ensure_account_tab(
        &mut self,
        account_key: koushi_protocol::AccountKey,
        homeserver: impl Into<String>,
    ) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.account_key == account_key)
        {
            tab.homeserver = homeserver.into();
        } else {
            self.tabs.push(SavedAccountTab {
                account_key,
                homeserver: homeserver.into(),
            });
        }
    }

    pub fn remove_account_tab(&mut self, account_key: &koushi_protocol::AccountKey) -> bool {
        if self
            .sessions
            .iter()
            .any(|session| session.user_id == account_key.0)
        {
            return false;
        }
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| &tab.account_key == account_key)
        else {
            return false;
        };
        self.tabs.remove(index);
        if self.selected_account.as_ref() == Some(account_key) {
            self.selected_account = self
                .tabs
                .get(index.min(self.tabs.len().saturating_sub(1)))
                .map(|tab| tab.account_key.clone());
        }
        true
    }

    pub fn upsert(&mut self, session: SessionKeyId) {
        if !self.sessions.iter().any(|existing| existing == &session) {
            self.sessions.push(session.clone());
        }
        let account_key = koushi_protocol::AccountKey(session.user_id.clone());
        if !self.tabs.iter().any(|tab| tab.account_key == account_key) {
            self.tabs.push(SavedAccountTab {
                account_key,
                homeserver: session.homeserver,
            });
        }
    }

    pub fn remove(&mut self, session: &SessionKeyId) {
        self.sessions.retain(|existing| existing != session);
    }

    pub fn to_json(&self) -> Result<String, LocalSecretError> {
        serde_json::to_string(&SavedSessionIndexPayload {
            version: 1,
            sessions: self.sessions.clone(),
            tabs: self.tabs.clone(),
            selected_account: self.selected_account.clone(),
        })
        .map_err(LocalSecretError::Json)
    }

    pub fn from_json(value: &str) -> Result<Self, LocalSecretError> {
        let payload: SavedSessionIndexPayload =
            serde_json::from_str(value).map_err(LocalSecretError::Json)?;
        let mut index = Self {
            sessions: Vec::new(),
            tabs: payload.tabs,
            selected_account: payload.selected_account,
        };
        for session in payload.sessions {
            index.upsert(session);
        }
        if !index
            .tabs
            .iter()
            .any(|tab| Some(&tab.account_key) == index.selected_account.as_ref())
        {
            index.selected_account = None;
        }
        Ok(index)
    }
}

impl Default for SavedSessionIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SavedSessionIndex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SavedSessionIndex(..)")
    }
}

#[derive(Deserialize, Serialize)]
struct SavedSessionIndexPayload {
    version: u8,
    sessions: Vec<SessionKeyId>,
    #[serde(default)]
    tabs: Vec<SavedAccountTab>,
    #[serde(default)]
    selected_account: Option<koushi_protocol::AccountKey>,
}

pub struct SdkStoreKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl SdkStoreKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }

    pub fn into_bytes(self) -> Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]> {
        self.key
    }
}

impl fmt::Debug for SdkStoreKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SdkStoreKey(..)")
    }
}

pub struct SearchIndexKey {
    key: Zeroizing<String>,
}

impl SearchIndexKey {
    pub fn as_str(&self) -> &str {
        self.key.as_str()
    }

    pub fn into_string(self) -> Zeroizing<String> {
        self.key
    }
}

impl fmt::Debug for SearchIndexKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SearchIndexKey(..)")
    }
}

pub struct ComposerDraftsKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl ComposerDraftsKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for ComposerDraftsKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ComposerDraftsKey(..)")
    }
}

/// Key for the durable per-account mention log (#2110).
pub struct MentionLogKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl MentionLogKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

pub struct ScheduledSendsKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl ScheduledSendsKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for ScheduledSendsKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ScheduledSendsKey(..)")
    }
}

pub struct NavigationKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl NavigationKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for NavigationKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NavigationKey(..)")
    }
}

pub struct RoomPreferencesKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

/// #1364: per-room conversation-activity cache. Domain-separated from the
/// preference and navigation stores even though it is also account-scoped.
pub struct RoomActivityKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

pub struct AccountSettingsKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

/// #1505: when this account's own sessions were last checked.
pub struct OwnSessionCheckKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl OwnSessionCheckKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for OwnSessionCheckKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OwnSessionCheckKey(..)")
    }
}

/// When the user is next asked where the recovery key is.
pub struct RecoveryKeyQuestionKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl RecoveryKeyQuestionKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for RecoveryKeyQuestionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RecoveryKeyQuestionKey(..)")
    }
}

pub struct ReadStateOutboxKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

pub struct SearchProgressKey {
    key: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl ReadStateOutboxKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for AccountSettingsKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AccountSettingsKey(..)")
    }
}

impl fmt::Debug for ReadStateOutboxKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ReadStateOutboxKey(..)")
    }
}

impl RoomPreferencesKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl RoomActivityKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl SearchProgressKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl AccountSettingsKey {
    pub fn as_bytes(&self) -> &[u8; LOCAL_UNLOCK_SECRET_LEN] {
        &self.key
    }
}

impl fmt::Debug for RoomPreferencesKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomPreferencesKey(..)")
    }
}

impl fmt::Debug for RoomActivityKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoomActivityKey(..)")
    }
}

pub struct StoredLocalUnlockSecret {
    value: Zeroizing<String>,
}

impl StoredLocalUnlockSecret {
    pub fn as_str(&self) -> &str {
        self.value.as_str()
    }

    pub fn into_string(self) -> Zeroizing<String> {
        self.value
    }
}

impl fmt::Debug for StoredLocalUnlockSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StoredLocalUnlockSecret(..)")
    }
}

pub struct StoredMatrixSession {
    value: Zeroizing<String>,
}

impl StoredMatrixSession {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: Zeroizing::new(value.into()),
        }
    }

    pub fn as_str(&self) -> &str {
        self.value.as_str()
    }

    pub fn into_string(self) -> Zeroizing<String> {
        self.value
    }
}

impl fmt::Debug for StoredMatrixSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StoredMatrixSession(..)")
    }
}

pub struct CredentialVaultMasterKey {
    key: Zeroizing<[u8; VAULT_MASTER_KEY_LEN]>,
}

impl CredentialVaultMasterKey {
    pub fn generate() -> Self {
        Self {
            key: Zeroizing::new(rand::random()),
        }
    }

    pub fn to_storage_string(&self) -> Zeroizing<String> {
        Zeroizing::new(STANDARD.encode(&self.key[..]))
    }

    pub fn from_storage_string(value: &str) -> Result<Self, LocalSecretError> {
        let decoded = Zeroizing::new(STANDARD.decode(value)?);
        if decoded.len() != VAULT_MASTER_KEY_LEN {
            return Err(LocalSecretError::InvalidSecretLength {
                expected: VAULT_MASTER_KEY_LEN,
                actual: decoded.len(),
            });
        }
        let mut key = Zeroizing::new([0; VAULT_MASTER_KEY_LEN]);
        key.copy_from_slice(decoded.as_slice());
        Ok(Self { key })
    }

    pub fn as_bytes(&self) -> &[u8; VAULT_MASTER_KEY_LEN] {
        &self.key
    }
}

impl fmt::Debug for CredentialVaultMasterKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialVaultMasterKey(..)")
    }
}

pub struct LocalUnlockSecret {
    secret: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>,
}

impl fmt::Debug for LocalUnlockSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalUnlockSecret")
            .finish_non_exhaustive()
    }
}

impl LocalUnlockSecret {
    pub fn generate() -> Self {
        Self::from_zeroizing_bytes(Zeroizing::new(rand::random()))
    }

    fn from_zeroizing_bytes(secret: Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>) -> Self {
        Self { secret }
    }

    pub fn to_storage_string(&self) -> StoredLocalUnlockSecret {
        StoredLocalUnlockSecret {
            value: Zeroizing::new(STANDARD.encode(&self.secret[..])),
        }
    }

    pub fn from_storage_string(value: &str) -> Result<Self, LocalSecretError> {
        let decoded = Zeroizing::new(STANDARD.decode(value)?);
        if decoded.len() != LOCAL_UNLOCK_SECRET_LEN {
            return Err(LocalSecretError::InvalidSecretLength {
                expected: LOCAL_UNLOCK_SECRET_LEN,
                actual: decoded.len(),
            });
        }

        let mut bytes = Zeroizing::new([0; LOCAL_UNLOCK_SECRET_LEN]);
        bytes.copy_from_slice(decoded.as_slice());
        Ok(Self::from_zeroizing_bytes(bytes))
    }

    pub fn derive_sdk_store_key(&self) -> SdkStoreKey {
        SdkStoreKey {
            key: self
                .derive_key(SDK_STORE_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_search_index_key(&self) -> SearchIndexKey {
        let key = Zeroizing::new(
            self.derive_key(SEARCH_INDEX_INFO)
                .expect("32-byte HKDF output length is valid"),
        );
        SearchIndexKey {
            key: Zeroizing::new(STANDARD.encode(&key[..])),
        }
    }

    pub fn derive_composer_drafts_key(&self) -> ComposerDraftsKey {
        ComposerDraftsKey {
            key: self
                .derive_key(COMPOSER_DRAFTS_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_scheduled_sends_key(&self) -> ScheduledSendsKey {
        ScheduledSendsKey {
            key: self
                .derive_key(SCHEDULED_SENDS_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_mention_log_key(&self) -> MentionLogKey {
        MentionLogKey {
            key: self
                .derive_key(MENTION_LOG_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_navigation_key(&self) -> NavigationKey {
        NavigationKey {
            key: self
                .derive_key(NAVIGATION_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_search_progress_key(&self) -> SearchProgressKey {
        SearchProgressKey {
            key: self
                .derive_key(SEARCH_PROGRESS_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_room_preferences_key(&self) -> RoomPreferencesKey {
        RoomPreferencesKey {
            key: self
                .derive_key(ROOM_PREFERENCES_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_room_activity_key(&self) -> RoomActivityKey {
        RoomActivityKey {
            key: self
                .derive_key(ROOM_ACTIVITY_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_recovery_key_question_key(&self) -> RecoveryKeyQuestionKey {
        RecoveryKeyQuestionKey {
            key: self
                .derive_key(RECOVERY_KEY_QUESTION_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_own_session_check_key(&self) -> OwnSessionCheckKey {
        OwnSessionCheckKey {
            key: self
                .derive_key(OWN_SESSION_CHECK_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_account_settings_key(&self) -> AccountSettingsKey {
        AccountSettingsKey {
            key: self
                .derive_key(ACCOUNT_SETTINGS_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    pub fn derive_read_state_outbox_key(&self) -> ReadStateOutboxKey {
        ReadStateOutboxKey {
            key: self
                .derive_key(READ_STATE_OUTBOX_INFO)
                .expect("32-byte HKDF output length is valid"),
        }
    }

    fn derive_key(
        &self,
        info: &[u8],
    ) -> Result<Zeroizing<[u8; LOCAL_UNLOCK_SECRET_LEN]>, LocalSecretError> {
        let hkdf = Hkdf::<Sha256>::new(None, &self.secret[..]);
        let mut output = Zeroizing::new([0; LOCAL_UNLOCK_SECRET_LEN]);
        hkdf.expand(info, &mut output[..])
            .map_err(|_| LocalSecretError::Derivation)?;
        Ok(output)
    }
}

#[derive(Clone)]
pub struct CredentialStore<B> {
    service_name: String,
    backend: B,
}

impl<B> fmt::Debug for CredentialStore<B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CredentialStore")
            .field("service_name", &self.service_name)
            .field("backend", &"<redacted>")
            .finish()
    }
}

/// Identifier of one device-local notification sink secret (#1427).
///
/// The sink list is user data, so a fixed credential name per sink cannot be a
/// constant. The credential name is derived from the sink's own id, and the id is
/// validated to a bounded lowercase charset so that no address, room id, token, or
/// other free-form value can ever reach the credential store as a name.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NotificationSinkSecretId(String);

impl NotificationSinkSecretId {
    pub fn parse(value: &str) -> Result<Self, LocalSecretError> {
        let valid_len = !value.is_empty() && value.len() <= NOTIFICATION_SINK_SECRET_ID_MAX_BYTES;
        let valid_chars = value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        });
        if !valid_len || !valid_chars {
            return Err(LocalSecretError::InvalidNotificationSinkSecretId);
        }
        Ok(Self(value.to_owned()))
    }

    /// A namespace that no legacy unscoped ID can name (its length exceeds the
    /// public raw-ID bound). Identity components are length-delimited before hashing.
    pub fn for_account(key: &SessionKeyId, sink_id: &str) -> Result<Self, LocalSecretError> {
        Self::parse(sink_id)?;
        let mut hash = Sha256::new();
        for part in [&key.homeserver, &key.user_id, &key.device_id, sink_id] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        Ok(Self(format!("account-v1-{:x}", hash.finalize())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The credential name this sink's secret is stored under.
    pub fn account_name(&self) -> String {
        format!("{NOTIFICATION_SINK_SECRET_PREFIX}{}", self.0)
    }
}

/// One device-local notification sink secret (#1427): a mail provider API key, an
/// SMTP password or authorization code, or a relay webhook key.
///
/// The value is zeroized on drop, printing it is redacted, and it is deliberately
/// neither `Serialize` nor `Display`, so it cannot reach a settings snapshot, a
/// diagnostics export, or a log line by construction.
#[derive(Clone)]
pub struct NotificationSinkSecret(Zeroizing<String>);

impl NotificationSinkSecret {
    pub fn new(value: impl Into<String>) -> Result<Self, LocalSecretError> {
        let value = Zeroizing::new(value.into());
        let valid_len = !value.is_empty() && value.len() <= NOTIFICATION_SINK_SECRET_MAX_BYTES;
        if !valid_len || value.chars().any(char::is_control) {
            return Err(LocalSecretError::InvalidNotificationSinkSecret);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for NotificationSinkSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NotificationSinkSecret(<redacted>)")
    }
}

/// Names the credential entry of one account's kept recovery key. The Matrix ID
/// is hashed, so the store's own list does not show it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptRecoveryKeyId(String);

impl KeptRecoveryKeyId {
    pub fn for_user(user_id: &str) -> Self {
        Self(format!("{:x}", Sha256::digest(user_id.as_bytes())))
    }

    pub fn account_name(&self) -> String {
        format!("{KEPT_RECOVERY_KEY_PREFIX}{}", self.0)
    }
}

/// A recovery key or security phrase the user chose to keep on this computer.
/// Zeroized on drop, redacted in `Debug`, neither `Serialize` nor `Display`.
#[derive(Clone)]
pub struct KeptRecoveryKey(Zeroizing<String>);

impl KeptRecoveryKey {
    pub fn new(value: impl Into<String>) -> Result<Self, LocalSecretError> {
        let value = Zeroizing::new(value.into());
        if value.is_empty() || value.len() > KEPT_RECOVERY_KEY_MAX_BYTES {
            return Err(LocalSecretError::InvalidKeptRecoveryKey);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for KeptRecoveryKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeptRecoveryKey(<redacted>)")
    }
}

/// Validated app-level credential identifier for a GIF search provider (#2202).
///
/// Bounded lowercase charset so free-form strings cannot name credential entries.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GifProviderSecretId(String);

impl GifProviderSecretId {
    pub fn parse(value: &str) -> Result<Self, LocalSecretError> {
        let valid_len = !value.is_empty() && value.len() <= GIF_PROVIDER_SECRET_ID_MAX_BYTES;
        let valid_chars = value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        });
        if !valid_len || !valid_chars {
            return Err(LocalSecretError::InvalidGifProviderSecretId);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn account_name(&self) -> String {
        format!("{GIF_PROVIDER_API_KEY_PREFIX}{}", self.0)
    }
}

/// User-supplied GIF provider API key (#2202).
///
/// Zeroized on drop, redacted in `Debug`, and deliberately neither `Serialize`
/// nor `Display` so it cannot enter settings, snapshots, diagnostics, or logs.
#[derive(Clone)]
pub struct GifProviderApiKey(Zeroizing<String>);

impl GifProviderApiKey {
    pub fn new(value: impl Into<String>) -> Result<Self, LocalSecretError> {
        let raw = Zeroizing::new(value.into());
        let trimmed = raw.trim();
        let valid_len = !trimmed.is_empty() && trimmed.len() <= GIF_PROVIDER_API_KEY_MAX_BYTES;
        if !valid_len || trimmed.chars().any(char::is_control) {
            return Err(LocalSecretError::InvalidGifProviderApiKey);
        }
        Ok(Self(Zeroizing::new(trimmed.to_owned())))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for GifProviderApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GifProviderApiKey(<redacted>)")
    }
}

impl<B: CredentialBackend> CredentialStore<B> {
    pub fn with_backend(service_name: impl Into<String>, backend: B) -> Self {
        Self {
            service_name: service_name.into(),
            backend,
        }
    }

    pub fn save(
        &self,
        key_id: &SessionKeyId,
        secret: &LocalUnlockSecret,
    ) -> Result<(), LocalSecretError> {
        let storage_string = secret.to_storage_string();
        self.backend
            .set_password(
                &self.service_name,
                &key_id.local_unlock_account_name(),
                storage_string.as_str(),
            )
            .map_err(LocalSecretError::CredentialBackend)
    }

    pub fn save_vault_master_key(
        &self,
        key: &CredentialVaultMasterKey,
    ) -> Result<(), LocalSecretError> {
        let storage_string = key.to_storage_string();
        self.save_raw(CREDENTIAL_VAULT_KEY_ACCOUNT_NAME, storage_string.as_str())
    }

    pub fn load_vault_master_key(&self) -> Result<CredentialVaultMasterKey, LocalSecretError> {
        let stored_key = Zeroizing::new(self.load_raw(CREDENTIAL_VAULT_KEY_ACCOUNT_NAME)?);
        CredentialVaultMasterKey::from_storage_string(stored_key.as_str())
    }

    pub fn delete_vault_master_key(&self) -> Result<(), LocalSecretError> {
        self.delete_raw(CREDENTIAL_VAULT_KEY_ACCOUNT_NAME)
    }

    /// Persist the serialized pending-login journal under its own credential
    /// name. Callers own the schema; this API deliberately does not pretend a
    /// pending allocation is a SessionKeyId.
    pub fn save_pending_login_journal(&self, value: &str) -> Result<(), LocalSecretError> {
        self.save_raw(PENDING_LOGIN_JOURNAL_ACCOUNT_NAME, value)
    }

    pub fn load_pending_login_journal(&self) -> Result<String, LocalSecretError> {
        self.load_raw(PENDING_LOGIN_JOURNAL_ACCOUNT_NAME)
    }

    pub fn delete_pending_login_journal(&self) -> Result<(), LocalSecretError> {
        self.delete_raw(PENDING_LOGIN_JOURNAL_ACCOUNT_NAME)
    }

    pub fn save_local_store_migration(&self, value: &str) -> Result<(), LocalSecretError> {
        self.save_raw(LOCAL_STORE_MIGRATION_ACCOUNT_NAME, value)
    }

    pub fn load_local_store_migration(&self) -> Result<String, LocalSecretError> {
        self.load_raw(LOCAL_STORE_MIGRATION_ACCOUNT_NAME)
    }

    pub fn delete_local_store_migration(&self) -> Result<(), LocalSecretError> {
        self.delete_raw(LOCAL_STORE_MIGRATION_ACCOUNT_NAME)
    }

    pub fn load(&self, key_id: &SessionKeyId) -> Result<LocalUnlockSecret, LocalSecretError> {
        let stored_secret = Zeroizing::new(self.load_raw(&key_id.local_unlock_account_name())?);
        LocalUnlockSecret::from_storage_string(stored_secret.as_str())
    }

    pub fn delete(&self, key_id: &SessionKeyId) -> Result<(), LocalSecretError> {
        self.delete_raw(&key_id.local_unlock_account_name())
    }

    pub fn save_local_store_id(
        &self,
        key_id: &SessionKeyId,
        store_id: &LocalStoreId,
    ) -> Result<(), LocalSecretError> {
        self.save_raw(
            &format!("local-store|{}", key_id.local_unlock_account_name()),
            store_id.as_str(),
        )
    }

    pub fn load_local_store_id(
        &self,
        key_id: &SessionKeyId,
    ) -> Result<LocalStoreId, LocalSecretError> {
        let stored = Zeroizing::new(self.load_raw(&format!(
            "local-store|{}",
            key_id.local_unlock_account_name()
        ))?);
        LocalStoreId::parse(stored.as_str())
    }

    pub fn delete_local_store_id(&self, key_id: &SessionKeyId) -> Result<(), LocalSecretError> {
        self.delete_raw(&format!(
            "local-store|{}",
            key_id.local_unlock_account_name()
        ))
    }

    pub fn save_matrix_session(
        &self,
        key_id: &SessionKeyId,
        session: &StoredMatrixSession,
    ) -> Result<(), LocalSecretError> {
        self.save_raw(&key_id.matrix_session_account_name(), session.as_str())
    }

    pub fn load_matrix_session(
        &self,
        key_id: &SessionKeyId,
    ) -> Result<StoredMatrixSession, LocalSecretError> {
        let stored_session = Zeroizing::new(self.load_raw(&key_id.matrix_session_account_name())?);
        Ok(StoredMatrixSession {
            value: stored_session,
        })
    }

    pub fn delete_matrix_session(&self, key_id: &SessionKeyId) -> Result<(), LocalSecretError> {
        self.delete_raw(&key_id.matrix_session_account_name())
    }

    pub fn save_last_session(&self, key_id: &SessionKeyId) -> Result<(), LocalSecretError> {
        let pointer = LastSessionPointer::new(key_id.clone());
        let pointer_json = Zeroizing::new(pointer.to_json()?);
        self.save_raw(LAST_SESSION_ACCOUNT_NAME, pointer_json.as_str())
    }

    pub fn load_last_session(&self) -> Result<Option<SessionKeyId>, LocalSecretError> {
        match self.load_raw(LAST_SESSION_ACCOUNT_NAME) {
            Ok(pointer_json) => {
                let pointer_json = Zeroizing::new(pointer_json);
                Ok(Some(
                    LastSessionPointer::from_json(pointer_json.as_str())?
                        .session_key_id()
                        .clone(),
                ))
            }
            Err(err) if is_missing_credential_error(&err) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn delete_last_session(&self) -> Result<(), LocalSecretError> {
        self.delete_raw(LAST_SESSION_ACCOUNT_NAME)
    }

    pub fn load_saved_sessions(&self) -> Result<SavedSessionIndex, LocalSecretError> {
        match self.load_raw(SAVED_SESSIONS_ACCOUNT_NAME) {
            Ok(index_json) => {
                let index_json = Zeroizing::new(index_json);
                SavedSessionIndex::from_json(index_json.as_str())
            }
            Err(err) if is_missing_credential_error(&err) => Ok(SavedSessionIndex::new()),
            Err(err) => Err(err),
        }
    }

    pub fn save_saved_sessions(&self, index: &SavedSessionIndex) -> Result<(), LocalSecretError> {
        let index_json = Zeroizing::new(index.to_json()?);
        self.save_raw(SAVED_SESSIONS_ACCOUNT_NAME, index_json.as_str())
    }

    pub fn delete_saved_sessions(&self) -> Result<(), LocalSecretError> {
        self.delete_raw(SAVED_SESSIONS_ACCOUNT_NAME)
    }

    pub fn remember_saved_session(&self, key_id: &SessionKeyId) -> Result<(), LocalSecretError> {
        let mut index = self.load_saved_sessions()?;
        index.upsert(key_id.clone());
        self.save_saved_sessions(&index)
    }

    pub fn forget_saved_session(&self, key_id: &SessionKeyId) -> Result<(), LocalSecretError> {
        let mut index = self.load_saved_sessions()?;
        index.remove(key_id);
        self.save_saved_sessions(&index)
    }

    /// Persist one device-local notification sink secret.
    ///
    /// The name comes from a validated sink id and the value goes through the same
    /// backend as every other secret. Callers read this on configuration or actor
    /// start only, never on a settings or dispatch hot path.
    pub fn save_notification_sink_secret(
        &self,
        id: &NotificationSinkSecretId,
        secret: &NotificationSinkSecret,
    ) -> Result<(), LocalSecretError> {
        self.save_raw(&id.account_name(), secret.as_str())
    }

    pub fn load_notification_sink_secret(
        &self,
        id: &NotificationSinkSecretId,
    ) -> Result<NotificationSinkSecret, LocalSecretError> {
        let stored = Zeroizing::new(self.load_raw(&id.account_name())?);
        NotificationSinkSecret::new(stored.as_str())
    }

    pub fn delete_notification_sink_secret(
        &self,
        id: &NotificationSinkSecretId,
    ) -> Result<(), LocalSecretError> {
        self.delete_raw(&id.account_name())
    }

    pub fn save_recovery_key(
        &self,
        id: &KeptRecoveryKeyId,
        key: &KeptRecoveryKey,
    ) -> Result<(), LocalSecretError> {
        self.save_raw(&id.account_name(), key.as_str())
    }

    pub fn load_recovery_key(
        &self,
        id: &KeptRecoveryKeyId,
    ) -> Result<KeptRecoveryKey, LocalSecretError> {
        KeptRecoveryKey::new(self.load_raw(&id.account_name())?)
    }

    pub fn delete_recovery_key(&self, id: &KeptRecoveryKeyId) -> Result<(), LocalSecretError> {
        self.delete_raw(&id.account_name())
    }

    /// Persist an app-scoped GIF provider API key (#2202).
    pub fn save_gif_provider_api_key(
        &self,
        id: &GifProviderSecretId,
        api_key: &GifProviderApiKey,
    ) -> Result<(), LocalSecretError> {
        self.save_raw(&id.account_name(), api_key.as_str())
    }

    pub fn load_gif_provider_api_key(
        &self,
        id: &GifProviderSecretId,
    ) -> Result<GifProviderApiKey, LocalSecretError> {
        let stored = Zeroizing::new(self.load_raw(&id.account_name())?);
        GifProviderApiKey::new(stored.as_str())
    }

    pub fn delete_gif_provider_api_key(
        &self,
        id: &GifProviderSecretId,
    ) -> Result<(), LocalSecretError> {
        self.delete_raw(&id.account_name())
    }

    fn save_raw(&self, account_name: &str, value: &str) -> Result<(), LocalSecretError> {
        self.backend
            .set_password(&self.service_name, account_name, value)
            .map_err(LocalSecretError::CredentialBackend)
    }

    fn load_raw(&self, account_name: &str) -> Result<String, LocalSecretError> {
        self.backend
            .get_password(&self.service_name, account_name)
            .map_err(LocalSecretError::CredentialBackend)
    }

    fn delete_raw(&self, account_name: &str) -> Result<(), LocalSecretError> {
        match self
            .backend
            .delete_password(&self.service_name, account_name)
        {
            Ok(()) | Err(CredentialBackendErrorKind::MissingCredential) => Ok(()),
            Err(error) => Err(LocalSecretError::CredentialBackend(error)),
        }
    }
}

pub fn is_missing_credential_error(error: &LocalSecretError) -> bool {
    matches!(
        error,
        LocalSecretError::CredentialBackend(CredentialBackendErrorKind::MissingCredential)
    )
}

pub fn is_locked_or_inaccessible_error(error: &LocalSecretError) -> bool {
    matches!(
        error,
        LocalSecretError::CredentialBackend(CredentialBackendErrorKind::LockedOrInaccessible)
    )
}

#[cfg(test)]
mod tests {
    use super::{
        CredentialStore, CredentialVaultMasterKey, InMemoryCredentialBackend, LocalUnlockSecret,
        NotificationSinkSecret, NotificationSinkSecretId, credential_vault_key_account_name,
        is_missing_credential_error,
    };

    #[test]
    fn notification_sink_secret_id_rejects_free_form_names() {
        let valid = NotificationSinkSecretId::parse("resend-1").expect("valid id");
        assert_eq!(valid.as_str(), "resend-1");
        assert_eq!(
            valid.account_name(),
            "koushi-desktop:notification-sink-secret:v1:resend-1"
        );

        // A Matrix id, an address, a token, an empty value, and an over-long value
        // must never become a credential name.
        for rejected in [
            "@alice:example.org",
            "alice@example.com",
            "re_secret_KEY",
            "",
            &"a".repeat(65),
        ] {
            assert!(
                NotificationSinkSecretId::parse(rejected).is_err(),
                "expected {rejected:?} to be rejected"
            );
        }
    }

    #[test]
    fn notification_sink_secret_round_trips_without_debug_exposure() {
        let backend = InMemoryCredentialBackend::default();
        let store = CredentialStore::with_backend("service", backend.clone());
        let id = NotificationSinkSecretId::parse("qq-mail").expect("id");
        let secret = NotificationSinkSecret::new("qm-auth-code-value").expect("secret");

        assert!(!format!("{secret:?}").contains("qm-auth-code-value"));

        store
            .save_notification_sink_secret(&id, &secret)
            .expect("save");
        let restored = store.load_notification_sink_secret(&id).expect("load");
        assert_eq!(restored.as_str(), "qm-auth-code-value");
        assert!(!format!("{restored:?}").contains("qm-auth-code-value"));

        store
            .delete_notification_sink_secret(&id)
            .expect("delete on present secret");
        store
            .delete_notification_sink_secret(&id)
            .expect("delete is idempotent");
        assert!(is_missing_credential_error(
            &store
                .load_notification_sink_secret(&id)
                .expect_err("deleted secret")
        ));
    }

    #[test]
    fn notification_sink_secret_rejects_empty_long_and_control_values() {
        assert!(NotificationSinkSecret::new("").is_err());
        assert!(NotificationSinkSecret::new("a".repeat(513)).is_err());
        assert!(NotificationSinkSecret::new("line\nbreak").is_err());
        assert!(NotificationSinkSecret::new("k".repeat(512)).is_ok());
    }

    #[test]
    fn credential_vault_master_key_round_trips_without_debug_exposure() {
        let key = CredentialVaultMasterKey::generate();
        let encoded = key.to_storage_string();
        let restored =
            CredentialVaultMasterKey::from_storage_string(encoded.as_str()).expect("decode key");

        assert_eq!(restored.as_bytes(), key.as_bytes());
        assert!(!format!("{key:?}").contains(encoded.as_str()));
        assert_eq!(
            credential_vault_key_account_name(),
            "koushi-desktop:credential-vault-key:v1"
        );
    }

    #[test]
    fn credential_vault_master_key_store_counts_one_read() {
        let backend = InMemoryCredentialBackend::default();
        let store = CredentialStore::with_backend("service", backend.clone());
        let key = CredentialVaultMasterKey::generate();

        store.save_vault_master_key(&key).expect("save key");
        let restored = store.load_vault_master_key().expect("load key");

        assert_eq!(restored.as_bytes(), key.as_bytes());
        assert_eq!(backend.get_password_count(), 1);
        assert!(backend.contains_entry("service", credential_vault_key_account_name()));
    }

    #[test]
    fn credential_store_debug_redacts_backend_entries() {
        let backend = InMemoryCredentialBackend::default();
        let store = CredentialStore::with_backend("service", backend.clone());
        let key = CredentialVaultMasterKey::generate();
        let encoded = key.to_storage_string();
        store.save_vault_master_key(&key).expect("save key");

        let backend_debug = format!("{backend:?}");
        let store_debug = format!("{store:?}");
        assert!(!backend_debug.contains(encoded.as_str()));
        assert!(!store_debug.contains(encoded.as_str()));
        assert!(!backend_debug.contains(credential_vault_key_account_name()));
        assert!(!store_debug.contains(credential_vault_key_account_name()));
    }

    #[test]
    fn read_state_outbox_uses_a_dedicated_hkdf_domain() {
        let secret = LocalUnlockSecret::generate();
        let read_state = secret.derive_read_state_outbox_key();

        assert_ne!(
            read_state.as_bytes(),
            secret.derive_composer_drafts_key().as_bytes()
        );
        assert_ne!(
            read_state.as_bytes(),
            secret.derive_scheduled_sends_key().as_bytes()
        );
        assert_ne!(
            read_state.as_bytes(),
            secret.derive_navigation_key().as_bytes()
        );
    }

    #[test]
    fn own_session_check_uses_a_dedicated_hkdf_domain() {
        let secret = LocalUnlockSecret::generate();
        let check = secret.derive_own_session_check_key();

        assert_ne!(
            check.as_bytes(),
            secret.derive_room_activity_key().as_bytes()
        );
        assert_ne!(
            check.as_bytes(),
            secret.derive_account_settings_key().as_bytes()
        );
    }

    #[test]
    fn room_activity_uses_a_dedicated_hkdf_domain() {
        let secret = LocalUnlockSecret::generate();
        let activity = secret.derive_room_activity_key();

        assert_ne!(
            activity.as_bytes(),
            secret.derive_room_preferences_key().as_bytes()
        );
        assert_ne!(
            activity.as_bytes(),
            secret.derive_navigation_key().as_bytes()
        );
        assert_ne!(
            activity.as_bytes(),
            secret.derive_read_state_outbox_key().as_bytes()
        );
    }
}
