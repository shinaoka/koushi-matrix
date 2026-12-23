use std::fmt;

use crate::ids::{AccountKey, RequestId};
use koushi_state::{
    DisplayPlatform, IdentityResetAuthRequest, LoginRequest, PresenceKind, RecoveryRequest,
    VerificationCancelReason, VerificationTarget,
};

#[derive(Clone, Eq, PartialEq)]
pub struct RoomKeyExportRequest {
    pub passphrase: koushi_state::AuthSecret,
}

impl fmt::Debug for RoomKeyExportRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomKeyExportRequest")
            .field("passphrase", &"AuthSecret(..)")
            .finish()
    }
}

/// Catalog-resolved text for the pages of a history export.
///
/// React resolves these from the message catalog in the app locale; Core only
/// interpolates the named placeholders listed on each field and HTML-escapes
/// the result. Templates carry no private data.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistoryExportLabels {
    /// BCP 47 language of the strings, for `<html lang>`.
    pub lang: String,
    pub edited: String,
    /// `{name}`
    pub in_reply_to: String,
    pub reply_unavailable: String,
    pub thread_reply: String,
    pub thread_root_link: String,
    pub redacted: String,
    pub undecryptable: String,
    pub not_retrieved: String,
    pub too_large: String,
    pub reactions: String,
    /// `{timeZone}`
    pub times_in_zone: String,
    /// `{date}`
    pub exported_at: String,
    pub range_all: String,
    /// `{start}`, `{end}`
    pub range_period: String,
    pub rooms_heading: String,
    pub status_completed: String,
    pub status_skipped: String,
    pub status_failed: String,
    pub status_pending: String,
    /// `{count}`
    pub events_count: String,
    /// `{count}`
    pub attachments_count: String,
    /// `{count}`
    pub failed_attachments_count: String,
    /// `{name}`
    pub state_joined: String,
    /// `{name}`
    pub state_left: String,
    /// `{name}`, `{target}`
    pub state_invited: String,
    /// `{name}`, `{target}`
    pub state_removed: String,
    /// `{name}`, `{target}`
    pub state_banned: String,
    /// `{name}`, `{value}`
    pub state_renamed: String,
    /// `{name}`, `{value}`
    pub state_topic: String,
    /// `{name}`
    pub state_avatar: String,
    /// `{name}`, `{type}`
    pub state_other: String,
}

/// Export a room, or every joined non-DM room of a Space, into an archive
/// folder (HTML pages, the Element-compatible `messages.json`, the lossless
/// `events.jsonl`, and attachments).
///
/// The directory never travels in this command: the platform adapter
/// registers it as a native artifact for the same request. When it holds a
/// `koushi-export.json` it is resumed, otherwise a folder named from
/// `folder_name_stem` is created inside it.
#[derive(Clone, Eq, PartialEq)]
pub struct HistoryExportRequest {
    pub scope: koushi_state::HistoryExportScope,
    pub range: koushi_state::HistoryExportRange,
    /// IANA zone the pages show dates and times in.
    pub display_time_zone: String,
    /// The platform's current UTC offset, for Element's `export_date` and the
    /// new folder's date.
    pub export_date_utc_offset_minutes: i32,
    /// Catalog-resolved folder name stem; Core sanitizes it.
    pub folder_name_stem: String,
    pub labels: HistoryExportLabels,
}

impl fmt::Debug for HistoryExportRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HistoryExportRequest")
            .field("scope", &self.scope)
            .field("range", &self.range)
            .field("display_time_zone", &"TimeZone(..)")
            .field(
                "export_date_utc_offset_minutes",
                &self.export_date_utc_offset_minutes,
            )
            .field("folder_name_stem", &"FolderName(..)")
            .field("labels", &"HistoryExportLabels(..)")
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct RoomKeyImportRequest {
    pub passphrase: koushi_state::AuthSecret,
}

impl fmt::Debug for RoomKeyImportRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoomKeyImportRequest")
            .field("passphrase", &"AuthSecret(..)")
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct SecureBackupSetupRequest {
    pub passphrase: Option<koushi_state::AuthSecret>,
    /// Session bootstrap only: whether a native destination was registered.
    /// `BootstrapSecureBackup` reveals the key on screen instead (#927) and
    /// never consumes a destination; it saves through
    /// `SaveSecureBackupRecoveryKey`.
    pub recovery_key_destination_requested: bool,
    pub intent: koushi_state::SecureBackupSetupIntent,
}

impl fmt::Debug for SecureBackupSetupRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecureBackupSetupRequest")
            .field("has_passphrase", &self.passphrase.is_some())
            .field(
                "has_recovery_key_destination",
                &self.recovery_key_destination_requested,
            )
            .field("intent", &self.intent)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct SecureBackupPassphraseChangeRequest {
    pub old_secret: koushi_state::AuthSecret,
    pub new_passphrase: koushi_state::AuthSecret,
}

impl fmt::Debug for SecureBackupPassphraseChangeRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecureBackupPassphraseChangeRequest")
            .field("old_secret", &"AuthSecret(..)")
            .field("new_passphrase", &"AuthSecret(..)")
            .finish()
    }
}

/// Personal saved-messages / bookmark requests (`app.koushi.saved_messages`, #60).
///
/// Carries only Matrix `(room_id, event_id)` targets; both are redacted in `Debug`.
#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SavedMessagesRequest {
    /// Read-only refresh of `app.koushi.saved_messages` from the homeserver.
    List,
    /// Save a message reference by `(room_id, event_id)`. Duplicate save is idempotent.
    Save { room_id: String, event_id: String },
    /// Remove a saved message reference by `(room_id, event_id)`.
    /// Fails with `SavedMessagesFailureKind::NotSaved` when the item is not saved.
    Unsave { room_id: String, event_id: String },
}

/// Source image payload when adding an image to a custom emoji/sticker pack (#52).
#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImagePackImageSource {
    /// Reference an existing Matrix content URI (`mxc://...`).
    Mxc {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        info: Option<koushi_state::ImagePackImageInfo>,
    },
    /// Upload image bytes to the homeserver media repository first.
    Upload {
        filename: String,
        mime_type: String,
        bytes: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u64>,
    },
}

impl fmt::Debug for ImagePackImageSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mxc { info, .. } => formatter
                .debug_struct("Mxc")
                .field("url", &"MxcUri(..)")
                .field("info", info)
                .finish(),
            Self::Upload {
                mime_type,
                bytes,
                width,
                height,
                ..
            } => formatter
                .debug_struct("Upload")
                .field("filename", &"Filename(..)")
                .field("mime_type", mime_type)
                .field("bytes_len", &bytes.len())
                .field("width", width)
                .field("height", height)
                .finish(),
        }
    }
}

/// Custom emoji and sticker image-pack requests (`im.ponies.user_emotes` +
/// `m.image_pack`, #52). All user/room identifiers, URLs, shortcodes, JSON, and
/// image bytes are redacted in `Debug`.
#[derive(Clone, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImagePacksRequest {
    /// Read account-level `im.ponies.user_emotes` and per-room `m.image_pack`
    /// state (either for `room_id` or across joined rooms when `None`).
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        room_id: Option<String>,
    },
    /// Load per-room `m.image_pack` state events for a specific room.
    LoadRoomPacks { room_id: String },
    /// Create a new pack at `scope`.
    CreatePack {
        scope: koushi_state::ImagePackScope,
        display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribution: Option<String>,
        #[serde(default)]
        usage: Vec<koushi_state::ImagePackUsage>,
    },
    /// Delete an existing pack at `scope`.
    DeletePack { scope: koushi_state::ImagePackScope },
    /// Add or replace an image entry in `scope`.
    AddImage {
        scope: koushi_state::ImagePackScope,
        shortcode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default)]
        usage: Vec<koushi_state::ImagePackUsage>,
        source: ImagePackImageSource,
    },
    /// Remove an image entry from `scope`.
    RemoveImage {
        scope: koushi_state::ImagePackScope,
        shortcode: String,
    },
    /// Rename an image entry's shortcode inside `scope`.
    SetShortcode {
        scope: koushi_state::ImagePackScope,
        old_shortcode: String,
        new_shortcode: String,
    },
    /// Import an MSC2545 JSON payload into `scope`.
    ImportPack {
        scope: koushi_state::ImagePackScope,
        json: String,
        #[serde(default)]
        replace: bool,
    },
    /// Export an existing pack at `scope` as canonical MSC2545 JSON.
    ExportPack { scope: koushi_state::ImagePackScope },
    /// Download and cache a renderable thumbnail for a pack image `mxc://` URI.
    DownloadThumbnail { mxc_uri: String },
}

impl fmt::Debug for ImagePacksRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::List { room_id } => formatter
                .debug_struct("List")
                .field("has_room_id", &room_id.is_some())
                .finish(),
            Self::LoadRoomPacks { .. } => formatter
                .debug_struct("LoadRoomPacks")
                .field("room_id", &"RoomId(..)")
                .finish(),
            Self::CreatePack { scope, usage, .. } => formatter
                .debug_struct("CreatePack")
                .field("scope", scope)
                .field("display_name", &"DisplayName(..)")
                .field("usage", usage)
                .finish(),
            Self::DeletePack { scope } => formatter
                .debug_struct("DeletePack")
                .field("scope", scope)
                .finish(),
            Self::AddImage {
                scope,
                usage,
                source,
                ..
            } => formatter
                .debug_struct("AddImage")
                .field("scope", scope)
                .field("shortcode", &"Shortcode(..)")
                .field("usage", usage)
                .field("source", source)
                .finish(),
            Self::RemoveImage { scope, .. } => formatter
                .debug_struct("RemoveImage")
                .field("scope", scope)
                .field("shortcode", &"Shortcode(..)")
                .finish(),
            Self::SetShortcode { scope, .. } => formatter
                .debug_struct("SetShortcode")
                .field("scope", scope)
                .field("old_shortcode", &"Shortcode(..)")
                .field("new_shortcode", &"Shortcode(..)")
                .finish(),
            Self::ImportPack {
                scope,
                json,
                replace,
            } => formatter
                .debug_struct("ImportPack")
                .field("scope", scope)
                .field("json_bytes", &json.len())
                .field("replace", replace)
                .finish(),
            Self::ExportPack { scope } => formatter
                .debug_struct("ExportPack")
                .field("scope", scope)
                .finish(),
            Self::DownloadThumbnail { .. } => formatter
                .debug_struct("DownloadThumbnail")
                .field("mxc_uri", &"MxcUri(..)")
                .finish(),
        }
    }
}

impl fmt::Debug for SavedMessagesRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::List => formatter.write_str("List"),
            Self::Save { .. } => formatter
                .debug_struct("Save")
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
            Self::Unsave { .. } => formatter
                .debug_struct("Unsave")
                .field("room_id", &"RoomId(..)")
                .field("event_id", &"EventId(..)")
                .finish(),
        }
    }
}

/// Account notification settings requests (#981).
///
/// `RequestEmailToken` carries the address being verified and
/// `SubmitUia` carries the account password; both are redacted in `Debug`.
#[derive(Clone, Eq, PartialEq)]
pub enum AccountNotificationsRequest {
    /// Read-only server load; never writes rules or pushers.
    Load,
    SetCategory {
        category: koushi_state::NotificationCategory,
        enabled: bool,
    },
    /// `.m.rule.master` (account-wide). Only offered to recover an account
    /// silenced by another client.
    SetAccountPush {
        enabled: bool,
    },
    /// Start verification of a new notification email.
    /// `lang` is the app catalog locale, reused for the digest language if a
    /// verified address takes over an active email target.
    RequestEmailToken {
        address: String,
        lang: String,
    },
    ResendEmailToken,
    /// The user reports having opened the verification link.
    ConfirmEmail,
    SubmitUia {
        flow_id: u64,
        auth: IdentityResetAuthRequest,
    },
    CancelPendingEmail,
    /// Make this validated address the only email notification target.
    /// `lang` is the app catalog locale used for the digest language.
    EnableEmailNotifications {
        address: String,
        lang: String,
    },
    DisableEmailNotifications,
    /// Add one keyword as a `content` push rule whose action notifies and sets
    /// the highlight tweak, so a hit reaches the mention-kind authority (#1427).
    /// The pattern is trimmed and validated locally first; the homeserver stays
    /// the authority for the write.
    AddKeyword {
        pattern: String,
    },
    /// Remove one keyword by the `content` rule id the server scoped it by
    /// (#1427). The id must name a rule in the loaded list.
    RemoveKeyword {
        rule_id: String,
    },
}

impl fmt::Debug for AccountNotificationsRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load => formatter.write_str("Load"),
            Self::SetCategory { category, enabled } => formatter
                .debug_struct("SetCategory")
                .field("category", category)
                .field("enabled", enabled)
                .finish(),
            Self::SetAccountPush { enabled } => formatter
                .debug_struct("SetAccountPush")
                .field("enabled", enabled)
                .finish(),
            Self::RequestEmailToken { .. } => formatter
                .debug_struct("RequestEmailToken")
                .field("address", &"<redacted>")
                .finish(),
            Self::ResendEmailToken => formatter.write_str("ResendEmailToken"),
            Self::ConfirmEmail => formatter.write_str("ConfirmEmail"),
            Self::SubmitUia { flow_id, auth } => formatter
                .debug_struct("SubmitUia")
                .field("flow_id", flow_id)
                .field("auth", auth)
                .finish(),
            Self::CancelPendingEmail => formatter.write_str("CancelPendingEmail"),
            Self::EnableEmailNotifications { lang, .. } => formatter
                .debug_struct("EnableEmailNotifications")
                .field("address", &"<redacted>")
                .field("lang", lang)
                .finish(),
            Self::DisableEmailNotifications => formatter.write_str("DisableEmailNotifications"),
            Self::AddKeyword { pattern } => formatter
                .debug_struct("AddKeyword")
                .field("pattern", pattern)
                .finish(),
            Self::RemoveKeyword { rule_id } => formatter
                .debug_struct("RemoveKeyword")
                .field("rule_id", rule_id)
                .finish(),
        }
    }
}

/// Contact security details for User info (#1024). Read-only: neither
/// request pins, verifies, or changes trust. `Debug` omits the contact.
#[derive(Clone, Eq, PartialEq)]
pub enum ContactSecurityRequest {
    /// Fresh `/keys/query` for the contact, then keep the details current
    /// from the SDK's key store until `Close` or another `Load`.
    Load {
        user_id: String,
    },
    /// **Verify user**: send an interactive SAS request to the contact in
    /// the direct chat with them (created, encrypted, when none exists).
    /// Progress is `E2eeTrustState.verification` with initiator `Us`.
    RequestVerification {
        user_id: String,
    },
    Close,
}

impl fmt::Debug for ContactSecurityRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load { .. } => formatter
                .debug_struct("Load")
                .field("user_id", &"<redacted>")
                .finish(),
            Self::RequestVerification { .. } => formatter
                .debug_struct("RequestVerification")
                .field("user_id", &"<redacted>")
                .finish(),
            Self::Close => formatter.write_str("Close"),
        }
    }
}

/// A step in asking the user where the recovery key is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryKeyQuestionStep {
    /// Say in state whether a question is due. The first check starts the count.
    Check,
    /// The user has the key.
    Answered,
    /// The key is new, so all questions are ahead again.
    StartOver,
}

/// What to do with the recovery key kept on this computer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeptRecoveryKeyOperation {
    /// Say in state whether one is kept.
    Inspect,
    /// Keep the key that `reveal_request_id` revealed; before its confirmation.
    KeepRevealed {
        reveal_request_id: u64,
    },
    /// `SubmitRecovery` (or, once signed in, `RecoverSecureBackup`) that keeps
    /// the key if it is the right one.
    RecoverAndKeep {
        request: RecoveryRequest,
    },
    /// The same with the kept key.
    RecoverWithKept,
    Forget,
}

// LoginRequest and RecoveryRequest redact their own Debug in
// koushi-state (username, password, device name, recovery secret).
#[expect(
    clippy::large_enum_variant,
    reason = "public protocol enum: boxing its largest variant changes every producer and consumer across crates (follow-up)"
)]
pub enum AccountCommand {
    DiscoverLogin {
        request_id: RequestId,
        homeserver: String,
    },
    StartOidcLogin {
        request_id: RequestId,
        homeserver: String,
        /// The user's bounded chosen delegated method (#1267). Core maps this
        /// choice plus validated discovery onto the SDK start selection.
        method: koushi_state::DelegatedAuthMethod,
        /// Where the browser returns to. Each desktop app registers a scheme of
        /// its own, so that two of them on one computer never receive each
        /// other's callback.
        redirect_uri: String,
        /// Start with the server's page for a new account. Only for servers
        /// whose discovery reports `can_create_account`.
        create_account: bool,
        /// Optional device display name chosen by the person signing in (#2158).
        /// When `None` (or blank), Core keeps the platform default.
        device_display_name: Option<String>,
    },
    /// Retire the pending browser (OAuth/SSO) attempt without starting a new
    /// one (#1267). Idempotent: cancelling when nothing is pending succeeds
    /// quietly.
    CancelOidcLogin {
        request_id: RequestId,
    },
    CompleteOidcLogin {
        request_id: RequestId,
        callback_url: String,
        platform: DisplayPlatform,
    },
    LoginPassword {
        request_id: RequestId,
        request: LoginRequest,
        platform: DisplayPlatform,
    },
    RestoreSession {
        request_id: RequestId,
        account_key: AccountKey,
    },
    /// Restore whichever account the last-session pointer designates. The
    /// pointer is resolved inside the StoreActor/AccountActor — the transport
    /// adapter never reads the credential store. A missing pointer (or
    /// missing session data) is a NORMAL outcome reported as
    /// `CoreFailure::SessionNotFound`; the UI goes to login quietly.
    RestoreLastSession {
        request_id: RequestId,
    },
    /// Retry the required Simplified Sliding Sync capability check for the
    /// currently blocked stored-session restore.
    RetrySlidingSyncCapability {
        request_id: RequestId,
    },
    /// Leave the current local admission and return to homeserver selection
    /// without contacting the old server or deleting its saved session/store.
    ChangeHomeserver {
        request_id: RequestId,
    },
    /// List saved sessions (homeserver / user_id / device_id only — never
    /// secrets). Answered by `AccountEvent::SavedSessionsListed`.
    QuerySavedSessions {
        request_id: RequestId,
    },
    RefreshCurrentSessionStatus {
        request_id: RequestId,
        trigger: koushi_state::SessionStatusRefreshTrigger,
    },
    LoadAccountManagementCapabilities {
        request_id: RequestId,
    },
    ChangePassword {
        request_id: RequestId,
        new_password: koushi_state::AuthSecret,
    },
    DeactivateAccount {
        request_id: RequestId,
        erase_data: bool,
        /// Password collected up front by the deactivation dialog. When the
        /// homeserver answers with a UIA challenge, the core retries once with
        /// this password instead of asking for it again.
        password: Option<koushi_state::AuthSecret>,
    },
    /// #2304: sign out other sessions of the active native Matrix account.
    /// The core rejects an empty list and the active session's own Device ID.
    SignOutOtherSessions {
        request_id: RequestId,
        device_ids: Vec<String>,
        /// Password collected up front by the confirmation dialog, answering
        /// one UIA challenge as deactivation does.
        password: Option<koushi_state::AuthSecret>,
    },
    SubmitAccountManagementUia {
        request_id: RequestId,
        flow_id: u64,
        auth: IdentityResetAuthRequest,
    },
    AccountNotifications {
        request_id: RequestId,
        request: AccountNotificationsRequest,
    },
    SavedMessages {
        request_id: RequestId,
        request: SavedMessagesRequest,
    },
    ImagePacks {
        request_id: RequestId,
        request: ImagePacksRequest,
    },
    ContactSecurity {
        request_id: RequestId,
        request: ContactSecurityRequest,
    },
    SoftLogoutReauth {
        request_id: RequestId,
        password: koushi_state::AuthSecret,
    },
    ExportRoomKeys {
        request_id: RequestId,
        request: RoomKeyExportRequest,
    },
    ExportHistory {
        request_id: RequestId,
        request: HistoryExportRequest,
    },
    /// Ask the export started by `target_request_id` to stop after its
    /// current step. Completed rooms are kept.
    StopHistoryExport {
        request_id: RequestId,
        target_request_id: RequestId,
    },
    /// Resume the folder of the settled export `target_request_id`, redoing
    /// every room that did not complete.
    RetryHistoryExport {
        request_id: RequestId,
        target_request_id: RequestId,
    },
    ImportRoomKeys {
        request_id: RequestId,
        request: RoomKeyImportRequest,
    },
    /// Import room keys the desktop adapter extracted from another local Matrix
    /// app into a `0600` staging file (#1871). The adapter hands over the
    /// private path together with the command; Core reads, imports, and deletes
    /// it.
    ImportMigratedRoomKeys {
        request_id: RequestId,
    },
    BootstrapSecureBackup {
        request_id: RequestId,
        request: SecureBackupSetupRequest,
    },
    RecoverSecureBackup {
        request_id: RequestId,
        request: RecoveryRequest,
    },
    RetrySecureBackupInspection {
        request_id: RequestId,
    },
    ChangeSecureBackupPassphrase {
        request_id: RequestId,
        request: SecureBackupPassphraseChangeRequest,
    },
    /// Optional "Save to file" for the revealed recovery key of the setup or
    /// passphrase-change request `reveal_request_id`. Consumes one
    /// `RecoveryKeyDestination` native artifact; never advances the gate.
    SaveSecureBackupRecoveryKey {
        request_id: RequestId,
        reveal_request_id: u64,
    },
    /// Explicit "I saved the recovery key" confirmation for the revealed key
    /// of `reveal_request_id`; the only way out of the reveal state.
    ConfirmSecureBackupRecoveryKeySaved {
        request_id: RequestId,
        reveal_request_id: u64,
    },
    /// The recovery key in this computer's credential store. A client that
    /// never sends this leaves the store alone.
    KeptRecoveryKey {
        request_id: RequestId,
        operation: KeptRecoveryKeyOperation,
    },
    /// The client decides when to check; without it nobody is asked.
    RecoveryKeyQuestion {
        request_id: RequestId,
        step: RecoveryKeyQuestionStep,
    },
    ProbeLocalEncryptionHealth {
        request_id: RequestId,
    },
    ResetLocalData {
        request_id: RequestId,
    },
    StartDeviceCleanup {
        request_id: RequestId,
    },
    SubmitDeviceCleanupUia {
        request_id: RequestId,
        flow_id: u64,
        password: koushi_state::AuthSecret,
    },
    EraseDeviceCleanupLocalDataAnyway {
        request_id: RequestId,
    },
    SubmitRecovery {
        request_id: RequestId,
        request: RecoveryRequest,
    },
    /// Verification-gate identity bootstrap (#1049). The created recovery
    /// key is revealed on screen; saving it to a file is the optional
    /// `SaveSecureBackupRecoveryKey { reveal_request_id: flow_id }`.
    StartSessionBootstrap {
        request_id: RequestId,
        flow_id: u64,
        auth: Option<koushi_state::AuthSecret>,
        passphrase: Option<koushi_state::AuthSecret>,
    },
    ConfirmSessionBootstrapSaved {
        request_id: RequestId,
        flow_id: u64,
    },
    StartOwnUserSas {
        request_id: RequestId,
        flow_id: u64,
    },
    RetryCurrentDeviceTrustDiscovery {
        request_id: RequestId,
    },
    RequestVerification {
        request_id: RequestId,
        target: VerificationTarget,
    },
    AcceptVerification {
        request_id: RequestId,
        flow_id: u64,
    },
    ConfirmSasVerification {
        request_id: RequestId,
        flow_id: u64,
    },
    CancelVerification {
        request_id: RequestId,
        flow_id: u64,
        reason: VerificationCancelReason,
    },
    BootstrapCrossSigning {
        request_id: RequestId,
        auth: Option<koushi_state::AuthSecret>,
    },
    EnableKeyBackup {
        request_id: RequestId,
        passphrase: Option<koushi_state::AuthSecret>,
    },
    RestoreKeyBackup {
        request_id: RequestId,
        version: Option<String>,
        request: RecoveryRequest,
    },
    ResetIdentity {
        request_id: RequestId,
    },
    CancelIdentityReset {
        request_id: RequestId,
        flow_id: u64,
    },
    SubmitIdentityResetAuth {
        request_id: RequestId,
        flow_id: u64,
        request: IdentityResetAuthRequest,
    },
    SetPresence {
        request_id: RequestId,
        presence: PresenceKind,
    },
    SetDisplayName {
        request_id: RequestId,
        display_name: Option<String>,
    },
    SetLocalUserAlias {
        request_id: RequestId,
        user_id: String,
        alias: Option<String>,
    },
    SetAvatar {
        request_id: RequestId,
        request: SetAvatarRequest,
    },
    /// Take the own avatar off the account.
    RemoveAvatar {
        request_id: RequestId,
    },
    DownloadAvatarThumbnail {
        request_id: RequestId,
        mxc_uri: String,
    },
    /// Cancel one renderer-owned avatar demand. The target request identifies
    /// the waiter, while the command request remains the current connection's
    /// normal command identity.
    CancelAvatarThumbnail {
        request_id: RequestId,
        target_request_id: RequestId,
        mxc_uri: String,
    },
    IgnoreUser {
        request_id: RequestId,
        user_id: String,
    },
    UnignoreUser {
        request_id: RequestId,
        user_id: String,
    },
    ReportUser {
        request_id: RequestId,
        user_id: String,
        reason: String,
    },
    Logout {
        request_id: RequestId,
    },
    SwitchAccount {
        request_id: RequestId,
        account_key: AccountKey,
    },
}

#[derive(Clone, Eq, PartialEq)]
pub struct SetAvatarRequest {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for SetAvatarRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SetAvatarRequest")
            .field("mime_type", &self.mime_type)
            .field("bytes", &"AvatarBytes(..)")
            .field("bytes_len", &self.bytes.len())
            .finish()
    }
}

impl fmt::Debug for AccountCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DiscoverLogin { request_id, .. } => formatter
                .debug_struct("DiscoverLogin")
                .field("request_id", request_id)
                .field("homeserver", &"Homeserver(..)")
                .finish(),
            Self::StartOidcLogin {
                request_id,
                method,
                create_account,
                device_display_name,
                ..
            } => formatter
                .debug_struct("StartOidcLogin")
                .field("request_id", request_id)
                .field("homeserver", &"Homeserver(..)")
                .field("method", method)
                .field("create_account", create_account)
                .field(
                    "device_display_name",
                    &device_display_name.as_ref().map(|_| "DeviceName(..)"),
                )
                .finish(),
            Self::CancelOidcLogin { request_id } => formatter
                .debug_struct("CancelOidcLogin")
                .field("request_id", request_id)
                .finish(),
            Self::CompleteOidcLogin { request_id, .. } => formatter
                .debug_struct("CompleteOidcLogin")
                .field("request_id", request_id)
                .field("homeserver", &"Homeserver(..)")
                .field("callback_url", &"CallbackUrl(..)")
                .finish(),
            Self::LoginPassword {
                request_id,
                request,
                platform,
            } => formatter
                .debug_struct("LoginPassword")
                .field("request_id", request_id)
                .field("request", request)
                .field("platform", platform)
                .finish(),
            Self::RestoreSession {
                request_id,
                account_key,
            } => formatter
                .debug_struct("RestoreSession")
                .field("request_id", request_id)
                .field("account_key", account_key)
                .finish(),
            Self::RestoreLastSession { request_id } => formatter
                .debug_struct("RestoreLastSession")
                .field("request_id", request_id)
                .finish(),
            Self::RetrySlidingSyncCapability { request_id } => formatter
                .debug_struct("RetrySlidingSyncCapability")
                .field("request_id", request_id)
                .finish(),
            Self::ChangeHomeserver { request_id } => formatter
                .debug_struct("ChangeHomeserver")
                .field("request_id", request_id)
                .finish(),
            Self::QuerySavedSessions { request_id } => formatter
                .debug_struct("QuerySavedSessions")
                .field("request_id", request_id)
                .finish(),
            Self::RefreshCurrentSessionStatus {
                request_id,
                trigger,
            } => formatter
                .debug_struct("RefreshCurrentSessionStatus")
                .field("request_id", request_id)
                .field("trigger", trigger)
                .finish(),
            Self::LoadAccountManagementCapabilities { request_id } => formatter
                .debug_struct("LoadAccountManagementCapabilities")
                .field("request_id", request_id)
                .finish(),
            Self::ChangePassword { request_id, .. } => formatter
                .debug_struct("ChangePassword")
                .field("request_id", request_id)
                .field("new_password", &"AuthSecret(..)")
                .finish(),
            Self::DeactivateAccount {
                request_id,
                erase_data,
                password,
            } => formatter
                .debug_struct("DeactivateAccount")
                .field("request_id", request_id)
                .field("erase_data", erase_data)
                .field("password", &password.as_ref().map(|_| "AuthSecret(..)"))
                .finish(),
            Self::SignOutOtherSessions {
                request_id,
                device_ids,
                password,
            } => formatter
                .debug_struct("SignOutOtherSessions")
                .field("request_id", request_id)
                .field("device_count", &device_ids.len())
                .field("password", &password.as_ref().map(|_| "AuthSecret(..)"))
                .finish(),
            Self::SubmitAccountManagementUia {
                request_id,
                flow_id,
                auth,
            } => formatter
                .debug_struct("SubmitAccountManagementUia")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .field("auth", auth)
                .finish(),
            Self::AccountNotifications {
                request_id,
                request,
            } => formatter
                .debug_struct("AccountNotifications")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::SavedMessages {
                request_id,
                request,
            } => formatter
                .debug_struct("SavedMessages")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::ImagePacks {
                request_id,
                request,
            } => formatter
                .debug_struct("ImagePacks")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::ContactSecurity {
                request_id,
                request,
            } => formatter
                .debug_struct("ContactSecurity")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::SoftLogoutReauth { request_id, .. } => formatter
                .debug_struct("SoftLogoutReauth")
                .field("request_id", request_id)
                .field("password", &"AuthSecret(..)")
                .finish(),
            Self::ExportRoomKeys {
                request_id,
                request,
            } => formatter
                .debug_struct("ExportRoomKeys")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::ExportHistory {
                request_id,
                request,
            } => formatter
                .debug_struct("ExportHistory")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::StopHistoryExport {
                request_id,
                target_request_id,
            } => formatter
                .debug_struct("StopHistoryExport")
                .field("request_id", request_id)
                .field("target_request_id", target_request_id)
                .finish(),
            Self::RetryHistoryExport {
                request_id,
                target_request_id,
            } => formatter
                .debug_struct("RetryHistoryExport")
                .field("request_id", request_id)
                .field("target_request_id", target_request_id)
                .finish(),
            Self::ImportRoomKeys {
                request_id,
                request,
            } => formatter
                .debug_struct("ImportRoomKeys")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::ImportMigratedRoomKeys { request_id } => formatter
                .debug_struct("ImportMigratedRoomKeys")
                .field("request_id", request_id)
                .finish(),
            Self::BootstrapSecureBackup {
                request_id,
                request,
            } => formatter
                .debug_struct("BootstrapSecureBackup")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::RecoverSecureBackup {
                request_id,
                request,
            } => formatter
                .debug_struct("RecoverSecureBackup")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::RetrySecureBackupInspection { request_id } => formatter
                .debug_struct("RetrySecureBackupInspection")
                .field("request_id", request_id)
                .finish(),
            Self::ChangeSecureBackupPassphrase {
                request_id,
                request,
            } => formatter
                .debug_struct("ChangeSecureBackupPassphrase")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::SaveSecureBackupRecoveryKey {
                request_id,
                reveal_request_id,
            } => formatter
                .debug_struct("SaveSecureBackupRecoveryKey")
                .field("request_id", request_id)
                .field("reveal_request_id", reveal_request_id)
                .finish(),
            Self::ConfirmSecureBackupRecoveryKeySaved {
                request_id,
                reveal_request_id,
            } => formatter
                .debug_struct("ConfirmSecureBackupRecoveryKeySaved")
                .field("request_id", request_id)
                .field("reveal_request_id", reveal_request_id)
                .finish(),
            Self::KeptRecoveryKey {
                request_id,
                operation,
            } => formatter
                .debug_struct("KeptRecoveryKey")
                .field("request_id", request_id)
                .field("operation", operation)
                .finish(),
            Self::RecoveryKeyQuestion { request_id, step } => formatter
                .debug_struct("RecoveryKeyQuestion")
                .field("request_id", request_id)
                .field("step", step)
                .finish(),
            Self::ProbeLocalEncryptionHealth { request_id } => formatter
                .debug_struct("ProbeLocalEncryptionHealth")
                .field("request_id", request_id)
                .finish(),
            Self::ResetLocalData { request_id } => formatter
                .debug_struct("ResetLocalData")
                .field("request_id", request_id)
                .finish(),
            Self::StartDeviceCleanup { request_id } => formatter
                .debug_struct("StartDeviceCleanup")
                .field("request_id", request_id)
                .finish(),
            Self::SubmitDeviceCleanupUia {
                request_id,
                flow_id,
                ..
            } => formatter
                .debug_struct("SubmitDeviceCleanupUia")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .field("password", &"AuthSecret(..)")
                .finish(),
            Self::EraseDeviceCleanupLocalDataAnyway { request_id } => formatter
                .debug_struct("EraseDeviceCleanupLocalDataAnyway")
                .field("request_id", request_id)
                .finish(),
            Self::SubmitRecovery {
                request_id,
                request,
            } => formatter
                .debug_struct("SubmitRecovery")
                .field("request_id", request_id)
                .field("request", request)
                .finish(),
            Self::StartSessionBootstrap {
                request_id,
                flow_id,
                auth,
                passphrase,
            } => formatter
                .debug_struct("StartSessionBootstrap")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .field("has_auth", &auth.is_some())
                .field("has_passphrase", &passphrase.is_some())
                .finish(),
            Self::ConfirmSessionBootstrapSaved {
                request_id,
                flow_id,
            } => formatter
                .debug_struct("ConfirmSessionBootstrapSaved")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .finish(),
            Self::StartOwnUserSas {
                request_id,
                flow_id,
            } => formatter
                .debug_struct("StartOwnUserSas")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .finish(),
            Self::RetryCurrentDeviceTrustDiscovery { request_id } => formatter
                .debug_struct("RetryCurrentDeviceTrustDiscovery")
                .field("request_id", request_id)
                .finish(),
            Self::RequestVerification { request_id, .. } => formatter
                .debug_struct("RequestVerification")
                .field("request_id", request_id)
                .field("target", &"VerificationTarget(..)")
                .finish(),
            Self::AcceptVerification {
                request_id,
                flow_id,
            } => formatter
                .debug_struct("AcceptVerification")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .finish(),
            Self::ConfirmSasVerification {
                request_id,
                flow_id,
            } => formatter
                .debug_struct("ConfirmSasVerification")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .finish(),
            Self::CancelVerification {
                request_id,
                flow_id,
                reason,
            } => formatter
                .debug_struct("CancelVerification")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .field("reason", reason)
                .finish(),
            Self::BootstrapCrossSigning { request_id, auth } => formatter
                .debug_struct("BootstrapCrossSigning")
                .field("request_id", request_id)
                .field("auth", auth)
                .finish(),
            Self::EnableKeyBackup {
                request_id,
                passphrase,
            } => formatter
                .debug_struct("EnableKeyBackup")
                .field("request_id", request_id)
                .field("passphrase", passphrase)
                .finish(),
            Self::RestoreKeyBackup {
                request_id,
                version,
                request,
            } => formatter
                .debug_struct("RestoreKeyBackup")
                .field("request_id", request_id)
                .field("version", &version.as_ref().map(|_| "BackupVersion(..)"))
                .field("request", request)
                .finish(),
            Self::ResetIdentity { request_id } => formatter
                .debug_struct("ResetIdentity")
                .field("request_id", request_id)
                .finish(),
            Self::CancelIdentityReset {
                request_id,
                flow_id,
            } => formatter
                .debug_struct("CancelIdentityReset")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .finish(),
            Self::SubmitIdentityResetAuth {
                request_id,
                flow_id,
                request,
            } => formatter
                .debug_struct("SubmitIdentityResetAuth")
                .field("request_id", request_id)
                .field("flow_id", flow_id)
                .field("request", request)
                .finish(),
            Self::SetPresence {
                request_id,
                presence,
            } => formatter
                .debug_struct("SetPresence")
                .field("request_id", request_id)
                .field("presence", presence)
                .finish(),
            Self::SetDisplayName { request_id, .. } => formatter
                .debug_struct("SetDisplayName")
                .field("request_id", request_id)
                .field("display_name", &"ProfileDisplayName(..)")
                .finish(),
            Self::SetLocalUserAlias { request_id, .. } => formatter
                .debug_struct("SetLocalUserAlias")
                .field("request_id", request_id)
                .field("user_id", &"UserId(..)")
                .field("alias", &"LocalUserAlias(..)")
                .finish(),
            Self::RemoveAvatar { request_id } => formatter
                .debug_struct("RemoveAvatar")
                .field("request_id", request_id)
                .finish(),
            Self::SetAvatar {
                request_id,
                request,
            } => formatter
                .debug_struct("SetAvatar")
                .field("request_id", request_id)
                .field("mime_type", &request.mime_type)
                .field("bytes", &"AvatarBytes(..)")
                .field("bytes_len", &request.bytes.len())
                .finish(),
            Self::DownloadAvatarThumbnail { request_id, .. } => formatter
                .debug_struct("DownloadAvatarThumbnail")
                .field("request_id", request_id)
                .field("mxc_uri", &"MxcUri(..)")
                .finish(),
            Self::CancelAvatarThumbnail {
                request_id,
                target_request_id,
                ..
            } => formatter
                .debug_struct("CancelAvatarThumbnail")
                .field("request_id", request_id)
                .field("target_request_id", target_request_id)
                .field("mxc_uri", &"MxcUri(..)")
                .finish(),
            Self::IgnoreUser { request_id, .. } => formatter
                .debug_struct("IgnoreUser")
                .field("request_id", request_id)
                .field("user_id", &"UserId(..)")
                .finish(),
            Self::UnignoreUser { request_id, .. } => formatter
                .debug_struct("UnignoreUser")
                .field("request_id", request_id)
                .field("user_id", &"UserId(..)")
                .finish(),
            Self::ReportUser { request_id, .. } => formatter
                .debug_struct("ReportUser")
                .field("request_id", request_id)
                .field("user_id", &"UserId(..)")
                .field("reason", &"ReportReason(..)")
                .finish(),
            Self::Logout { request_id } => formatter
                .debug_struct("Logout")
                .field("request_id", request_id)
                .finish(),
            Self::SwitchAccount {
                request_id,
                account_key,
            } => formatter
                .debug_struct("SwitchAccount")
                .field("request_id", request_id)
                .field("account_key", account_key)
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CoreCommand, test_support::fake_rid};
    use super::*;

    #[test]
    fn capability_recovery_commands_are_correlated_and_redacted() {
        let retry = CoreCommand::Account(AccountCommand::RetrySlidingSyncCapability {
            request_id: fake_rid(74),
        });
        let reset = CoreCommand::Account(AccountCommand::ResetLocalData {
            request_id: fake_rid(75),
        });
        let change_homeserver = CoreCommand::Account(AccountCommand::ChangeHomeserver {
            request_id: fake_rid(76),
        });

        assert_eq!(retry.request_id(), fake_rid(74));
        assert_eq!(reset.request_id(), fake_rid(75));
        assert_eq!(change_homeserver.request_id(), fake_rid(76));
        assert!(format!("{retry:?}").contains("RetrySlidingSyncCapability"));
        assert!(format!("{change_homeserver:?}").contains("ChangeHomeserver"));
    }

    #[test]
    fn sign_out_other_sessions_debug_redacts_device_ids_and_password() {
        let command = AccountCommand::SignOutOtherSessions {
            request_id: RequestId {
                connection_id: crate::ids::RuntimeConnectionId(1),
                sequence: 1,
            },
            device_ids: vec!["SYNTHETICDEVICE".to_owned()],
            password: Some(koushi_state::AuthSecret::new("synthetic-secret")),
        };
        let debug = format!("{command:?}");
        assert!(debug.contains("device_count: 1"), "{debug}");
        assert!(!debug.contains("SYNTHETICDEVICE"), "{debug}");
        assert!(!debug.contains("synthetic-secret"), "{debug}");
    }

    #[test]
    fn deactivate_account_debug_redacts_the_password() {
        let command = AccountCommand::DeactivateAccount {
            request_id: fake_rid(12),
            erase_data: true,
            password: Some(koushi_state::AuthSecret::new(
                "synthetic-deactivate-password".to_owned(),
            )),
        };

        let debug = format!("{command:?}");
        assert!(debug.contains("DeactivateAccount"), "{debug}");
        assert!(debug.contains("AuthSecret(..)"), "{debug}");
        assert!(!debug.contains("synthetic-deactivate-password"), "{debug}");
    }

    #[test]
    fn profile_command_debug_redacts_display_name_and_avatar_bytes() {
        let display_name = AccountCommand::SetDisplayName {
            request_id: fake_rid(9),
            display_name: Some("Private Display".to_owned()),
        };
        let alias = AccountCommand::SetLocalUserAlias {
            request_id: fake_rid(11),
            user_id: "@private:example.invalid".to_owned(),
            alias: Some("Private Alias".to_owned()),
        };
        let avatar = AccountCommand::SetAvatar {
            request_id: fake_rid(10),
            request: SetAvatarRequest {
                mime_type: "image/png".to_owned(),
                bytes: vec![9, 8, 7, 6],
            },
        };

        let display_debug = format!("{display_name:?}");
        assert!(display_debug.contains("SetDisplayName"), "{display_debug}");
        assert!(
            !display_debug.contains("Private Display"),
            "{display_debug}"
        );

        let alias_debug = format!("{alias:?}");
        assert!(alias_debug.contains("SetLocalUserAlias"), "{alias_debug}");
        assert!(
            !alias_debug.contains("@private:example.invalid"),
            "{alias_debug}"
        );
        assert!(!alias_debug.contains("Private Alias"), "{alias_debug}");

        let avatar_debug = format!("{avatar:?}");
        assert!(avatar_debug.contains("SetAvatar"), "{avatar_debug}");
        assert!(avatar_debug.contains("image/png"), "{avatar_debug}");
        assert!(avatar_debug.contains("bytes_len"), "{avatar_debug}");
        assert!(!avatar_debug.contains("9, 8, 7, 6"), "{avatar_debug}");
    }

    #[test]
    fn device_cleanup_commands_are_provisional_safe_and_redact_passwords() {
        let start = AccountCommand::StartDeviceCleanup {
            request_id: fake_rid(41),
        };
        let submit = AccountCommand::SubmitDeviceCleanupUia {
            request_id: fake_rid(42),
            flow_id: 41,
            password: koushi_state::AuthSecret::new("private-cleanup-password"),
        };
        let erase = AccountCommand::EraseDeviceCleanupLocalDataAnyway {
            request_id: fake_rid(43),
        };

        let _ = (start, erase);
        let debug = format!("{submit:?}");
        assert!(debug.contains("AuthSecret(..)"), "{debug}");
        assert!(!debug.contains("private-cleanup-password"), "{debug}");
    }

    #[test]
    fn saved_messages_commands_and_events_redact_room_and_event_ids() {
        let save = CoreCommand::Account(AccountCommand::SavedMessages {
            request_id: fake_rid(51),
            request: SavedMessagesRequest::Save {
                room_id: "!private-room:example.invalid".to_owned(),
                event_id: "$private-event:example.invalid".to_owned(),
            },
        });
        let unsave = CoreCommand::Account(AccountCommand::SavedMessages {
            request_id: fake_rid(52),
            request: SavedMessagesRequest::Unsave {
                room_id: "!private-room:example.invalid".to_owned(),
                event_id: "$private-event:example.invalid".to_owned(),
            },
        });
        let list = CoreCommand::Account(AccountCommand::SavedMessages {
            request_id: fake_rid(53),
            request: SavedMessagesRequest::List,
        });
        let updated = crate::event::AccountEvent::SavedMessagesUpdated {
            request_id: fake_rid(51),
            account_key: AccountKey("@private-user:example.invalid".to_owned()),
            items: vec![koushi_state::SavedMessageItem {
                room_id: "!private-room:example.invalid".to_owned(),
                event_id: "$private-event:example.invalid".to_owned(),
                ts: 1_700_000_000_000,
            }],
        };

        assert_eq!(save.request_id(), fake_rid(51));
        assert_eq!(unsave.request_id(), fake_rid(52));
        assert_eq!(list.request_id(), fake_rid(53));

        for debug in [
            format!("{save:?}"),
            format!("{unsave:?}"),
            format!("{list:?}"),
            format!("{updated:?}"),
        ] {
            assert!(!debug.contains("!private-room:example.invalid"), "{debug}");
            assert!(!debug.contains("$private-event:example.invalid"), "{debug}");
            assert!(!debug.contains("@private-user:example.invalid"), "{debug}");
        }
    }
}
