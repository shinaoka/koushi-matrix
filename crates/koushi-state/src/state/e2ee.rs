use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum E2eeRecoveryState {
    Unknown,
    Enabled,
    Disabled,
    Incomplete,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct E2eeTrustState {
    pub verification: VerificationFlowState,
    pub cross_signing: CrossSigningStatus,
    pub key_backup: KeyBackupStatus,
    pub identity_reset: IdentityResetState,
    #[serde(default)]
    pub key_management: E2eeKeyManagementState,
    /// #1505: the account's sessions as of the last own-session check, the
    /// current one included. Empty until the first check of this session.
    pub devices: Vec<DeviceTrustSummary>,
    /// #1505: set by an own-session check that found other unverified sessions
    /// while the current session is verified; cleared by dismissal or by a
    /// later check that finds none.
    #[serde(default)]
    pub unverified_own_sessions_alert: Option<UnverifiedOwnSessionsAlert>,
    /// #1780: set once the server rejects this device's one-time-key upload and
    /// stays set for the session; it is a statement about this device's crypto
    /// store, not about one verification attempt.
    #[serde(default)]
    pub key_upload: KeyUploadHealth,
}

/// Health of this device's one-time-key uploads (#1780).
///
/// The server rejects an upload when it already holds a key under the same
/// identifier with a different value. Peers then claim one-time keys this
/// device's store cannot use, so the encrypted to-device messages they send —
/// verification requests among them — never decrypt here, which looks like a
/// request that never arrived. The state carries no key material.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyUploadHealth {
    #[default]
    Idle,
    DuplicateOneTimeKey,
}

/// #1505: own-session checks run at login, then only once this much time has
/// passed since the account's previous check (across restarts). Device-list
/// changes in between never trigger a check.
pub const OWN_SESSION_CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1_000;

/// #1505: delay before retrying an own-session check that failed.
pub const OWN_SESSION_CHECK_RETRY_MS: u64 = 30 * 60 * 1_000;

/// #1505: when the next own-session check is due. An account never checked
/// (a new login) is due at once.
pub fn own_session_check_due_at_ms(last_checked_at_ms: Option<u64>) -> u64 {
    last_checked_at_ms.map_or(0, |last| last.saturating_add(OWN_SESSION_CHECK_INTERVAL_MS))
}

/// #1505: the counts an own-session check reports, or `None` when there is
/// nothing to warn about. Without a verified current session the trust of the
/// others is not meaningful (the session verification gate covers that case),
/// so no alert is raised.
pub fn unverified_own_sessions_alert(
    devices: &[DeviceTrustSummary],
    current_session_verified: bool,
) -> Option<UnverifiedOwnSessionsAlert> {
    if !current_session_verified {
        return None;
    }
    let unverified = devices
        .iter()
        .filter(|device| !device.is_current && device.trust_level != DeviceTrustLevel::Verified)
        .count();
    (unverified > 0).then(|| UnverifiedOwnSessionsAlert {
        total_sessions: u32::try_from(devices.len()).unwrap_or(u32::MAX),
        unverified_sessions: u32::try_from(unverified).unwrap_or(u32::MAX),
    })
}

/// #1505: "N sessions are signed in to this account, M are not verified."
/// The counted sessions are listed in `E2eeTrustState::devices`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UnverifiedOwnSessionsAlert {
    /// All sessions of the account, the current one included.
    pub total_sessions: u32,
    /// Other sessions that are not verified; never counts the current one.
    pub unverified_sessions: u32,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct E2eeKeyManagementState {
    pub room_key_export: RoomKeyExportState,
    pub room_key_import: RoomKeyImportState,
    pub secure_backup_setup: SecureBackupSetupState,
    pub passphrase_change: SecureBackupPassphraseChangeState,
    #[serde(default, skip_serializing_if = "KeptRecoveryKeyState::is_unknown")]
    pub kept_recovery_key: KeptRecoveryKeyState,
    /// The question where the recovery key is that waits for an answer: the
    /// first, second and so on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_key_question: Option<u8>,
}

/// The user is asked this often whether the recovery key is still at hand
/// (owner decision, 2026-12-22), each time a week after the last answer.
pub const RECOVERY_KEY_QUESTIONS: u8 = 4;
pub const RECOVERY_KEY_QUESTION_INTERVAL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecoveryKeyQuestions {
    answered: u8,
    /// The start, or the last answer.
    since_ms: u64,
}

impl RecoveryKeyQuestions {
    pub fn starting(now_ms: u64) -> Self {
        Self {
            answered: 0,
            since_ms: now_ms,
        }
    }

    pub fn answered(self, now_ms: u64) -> Self {
        Self {
            answered: self.answered.saturating_add(1),
            since_ms: now_ms,
        }
    }

    /// The question to ask now, if any.
    pub fn due(self, now_ms: u64) -> Option<u8> {
        (self.answered < RECOVERY_KEY_QUESTIONS
            && now_ms
                >= self
                    .since_ms
                    .saturating_add(RECOVERY_KEY_QUESTION_INTERVAL_MS))
        .then_some(self.answered + 1)
    }
}

#[cfg(test)]
mod recovery_key_question_tests {
    use super::*;

    #[test]
    fn a_question_comes_every_week_and_four_times_at_most() {
        let week = RECOVERY_KEY_QUESTION_INTERVAL_MS;
        let mut now = 1_000;
        let mut questions = RecoveryKeyQuestions::starting(now);
        for number in 1..=4 {
            assert_eq!(questions.due(now + week - 1), None);
            // After a month away there is one question, not four.
            now += week * 5;
            assert_eq!(questions.due(now), Some(number));
            questions = questions.answered(now);
        }
        assert_eq!(questions.due(now + week * 100), None);
        // A clock that was set back asks later, never at once.
        assert_eq!(RecoveryKeyQuestions::starting(now).due(0), None);
    }
}

/// Whether this computer's credential store holds the account's recovery key.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeptRecoveryKeyState {
    /// Nobody asked.
    #[default]
    Unknown,
    NotKept,
    Kept,
    /// The store could not be read or written.
    Failed,
}

impl KeptRecoveryKeyState {
    pub fn is_unknown(&self) -> bool {
        *self == Self::Unknown
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RoomKeyExportState {
    #[default]
    Idle,
    Exporting {
        request_id: u64,
    },
    Exported {
        request_id: u64,
        exported_sessions: Option<u64>,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RoomKeyImportState {
    #[default]
    Idle,
    Importing {
        request_id: u64,
    },
    Imported {
        request_id: u64,
        imported_count: u64,
        total_count: u64,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SecureBackupSetupState {
    #[default]
    Idle,
    SettingUp {
        request_id: u64,
    },
    /// The generated recovery key is revealed on screen until the user
    /// explicitly confirms it was saved (#927). Together with
    /// `SecureBackupPassphraseChangeState::Changed`, this is the only state
    /// that carries recovery-key material.
    RecoveryKeyReady {
        request_id: u64,
        recovery_key: RecoveryKeyMaterial,
        delivery: RecoveryKeyDeliveryState,
        /// The saved confirmation could not be persisted and the reveal was
        /// restored; the user is asked to confirm again.
        #[serde(default)]
        confirmation_failed: bool,
    },
    Enabled {
        request_id: u64,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

/// Outcome of the optional "Save to file" action for a revealed key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RecoveryKeyDeliveryState {
    #[default]
    NotWritten,
    Written,
    WriteFailed,
}

/// A recovery key generated (or reset) by the SDK for on-screen reveal.
///
/// Privacy contract (#927): the value may cross to the WebView only through
/// the live `RecoveryKeyReady`/`Changed` snapshot projection so the user can
/// read or copy it. `Debug` is redacted, the allocation is zeroized on drop,
/// and it must never enter diagnostics, logs, QA tokens, or persisted state.
#[derive(Clone, Eq, PartialEq)]
pub struct RecoveryKeyMaterial(zeroize::Zeroizing<String>);

impl RecoveryKeyMaterial {
    pub fn new(value: impl Into<String>) -> Self {
        Self(zeroize::Zeroizing::new(value.into()))
    }

    pub fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Debug for RecoveryKeyMaterial {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RecoveryKeyMaterial(..)")
    }
}

impl Serialize for RecoveryKeyMaterial {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose_secret())
    }
}

impl<'de> Deserialize<'de> for RecoveryKeyMaterial {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SecureBackupPassphraseChangeState {
    #[default]
    Idle,
    Changing {
        request_id: u64,
    },
    /// The new recovery key is revealed until the user confirms it was saved.
    Changed {
        request_id: u64,
        recovery_key: RecoveryKeyMaterial,
        delivery: RecoveryKeyDeliveryState,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VerificationFlowState {
    #[default]
    Idle,
    Requested {
        request_id: u64,
        target: VerificationTarget,
        /// Who sent the request. Only an incoming request (`Them`) can be
        /// accepted; our own request waits for the other side (#1024).
        #[serde(default)]
        initiator: VerificationInitiator,
    },
    Accepted {
        request_id: u64,
        target: VerificationTarget,
        #[serde(default)]
        initiator: VerificationInitiator,
    },
    SasPresented {
        request_id: u64,
        target: VerificationTarget,
        emojis: Vec<SasEmoji>,
    },
    Confirming {
        request_id: u64,
        target: VerificationTarget,
        emojis: Vec<SasEmoji>,
    },
    Done {
        request_id: u64,
        target: VerificationTarget,
    },
    Failed {
        request_id: u64,
        target: VerificationTarget,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

impl VerificationFlowState {
    /// A flow is in progress: another request cannot start until it settles
    /// (`Done`/`Failed`) or is cancelled (`Idle`).
    pub fn is_in_progress(&self) -> bool {
        matches!(
            self,
            Self::Requested { .. }
                | Self::Accepted { .. }
                | Self::SasPresented { .. }
                | Self::Confirming { .. }
        )
    }
}

/// Which side started a verification request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerificationInitiator {
    /// This device sent the request (for example **Verify user**).
    Us,
    /// Another device or user sent the request to us.
    #[default]
    Them,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct VerificationTarget {
    pub user_id: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SasEmoji {
    pub symbol: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CrossSigningStatus {
    #[default]
    Unknown,
    Missing,
    Bootstrapping {
        request_id: u64,
    },
    Trusted,
    NotTrusted,
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum KeyBackupStatus {
    #[default]
    Unknown,
    Disabled,
    Enabling {
        request_id: u64,
    },
    Enabled {
        version: String,
    },
    Restoring {
        request_id: u64,
        version: Option<String>,
        restored_rooms: u64,
        total_rooms: Option<u64>,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IdentityResetState {
    #[default]
    Idle,
    Resetting {
        request_id: u64,
    },
    AwaitingAuth {
        request_id: u64,
        auth_type: IdentityResetAuthType,
        /// The OAuth server's page where the user approves the reset.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_url: Option<String>,
    },
    Failed {
        request_id: u64,
        #[serde(rename = "failureKind")]
        kind: TrustOperationFailureKind,
    },
}

// The approval link names the account's server.
impl fmt::Debug for IdentityResetState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => formatter.write_str("Idle"),
            Self::Resetting { request_id } => formatter
                .debug_struct("Resetting")
                .field("request_id", request_id)
                .finish(),
            Self::AwaitingAuth {
                request_id,
                auth_type,
                approval_url,
            } => formatter
                .debug_struct("AwaitingAuth")
                .field("request_id", request_id)
                .field("auth_type", auth_type)
                .field("approval_url", &approval_url.as_ref().map(|_| "Url(..)"))
                .finish(),
            Self::Failed { request_id, kind } => formatter
                .debug_struct("Failed")
                .field("request_id", request_id)
                .field("kind", kind)
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdentityResetAuthType {
    Uiaa,
    #[serde(rename = "oauth")]
    OAuth,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeviceTrustSummary {
    pub user_id: String,
    pub device_id: String,
    pub trust_level: DeviceTrustLevel,
    /// #1505: the session name the server reports.
    #[serde(default)]
    pub display_name: Option<String>,
    /// #1505: when the server last saw the session, if it reports it.
    #[serde(default)]
    pub last_seen_ts: Option<u64>,
    /// #1505: this is the session Koushi is signed in with.
    #[serde(default)]
    pub is_current: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceTrustLevel {
    Unknown,
    Unverified,
    Verified,
    Blocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustOperationFailureKind {
    Cancelled,
    Mismatch,
    InvalidPassphrase,
    Network,
    Forbidden,
    Timeout,
    Sdk,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerificationCancelReason {
    User,
    Mismatch,
}
