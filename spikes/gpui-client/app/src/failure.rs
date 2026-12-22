//! One place that words a Core failure for the user.
//!
//! The shipped client has no single toast text for failures, so each kind
//! maps to the nearest existing catalogue text; a debug value never reaches
//! the screen.

use gpui::SharedString;
use koushi_gpui_bridge::protocol::{
    CoreFailure, LoginFailureKind, ProfileFailureKind, RecoveryFailureKind, ReportFailureKind,
    RoomFailureKind, TimelineFailureKind,
};

use crate::{i18n::t, settings::uia};

pub(crate) fn failure_text(failure: &CoreFailure) -> SharedString {
    t(match failure {
        CoreFailure::LoginFailed { kind } => match kind {
            LoginFailureKind::InvalidCredentials => "auth.failureInvalidCredentials",
            LoginFailureKind::Network => "auth.failureNetwork",
            LoginFailureKind::RateLimited => "auth.failureRateLimited",
            LoginFailureKind::Timeout => "auth.failureTimeout",
            LoginFailureKind::Unsupported => "auth.passwordSignInUnavailable",
            LoginFailureKind::Store => "auth.failureStore",
            LoginFailureKind::Server => "room.operationFailed",
        },
        CoreFailure::RecoveryFailed { kind } => match kind {
            RecoveryFailureKind::InvalidRecoveryKey => "gate.secureBackupFailureInvalidRecoveryKey",
            RecoveryFailureKind::Network => "gate.secureBackupFailureNetwork",
            RecoveryFailureKind::Timeout => "gate.secureBackupFailureTimeout",
            RecoveryFailureKind::Server => "gate.secureBackupFailureServerResponse",
        },
        CoreFailure::AccountOperationFailed { kind } => return uia::failure_text(*kind),
        CoreFailure::SessionRequired | CoreFailure::SessionNotFound => "gate.sessionExpired",
        CoreFailure::StoreUnavailable | CoreFailure::LocalEncryptionUnavailable => {
            "auth.failureStore"
        }
        CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Forbidden,
        }
        | CoreFailure::ProfileOperationFailed {
            kind: ProfileFailureKind::Forbidden,
        }
        | CoreFailure::ReportOperationFailed {
            kind: ReportFailureKind::Forbidden,
        }
        | CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::Forbidden,
        } => "directory.failureForbidden",
        CoreFailure::RoomOperationFailed {
            kind: RoomFailureKind::Network,
        }
        | CoreFailure::ProfileOperationFailed {
            kind: ProfileFailureKind::Network,
        }
        | CoreFailure::ReportOperationFailed {
            kind: ReportFailureKind::Network,
        } => "auth.failureNetwork",
        CoreFailure::TimelineOperationFailed {
            kind: TimelineFailureKind::SecureBackupRequired,
        } => "gate.secureBackupTitle",
        _ => "room.operationFailed",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_use_catalogue_text_never_a_debug_value() {
        let cases = [
            CoreFailure::StoreUnavailable,
            CoreFailure::ShutdownFailed,
            CoreFailure::LoginFailed {
                kind: LoginFailureKind::Server,
            },
            CoreFailure::RoomOperationFailed {
                kind: RoomFailureKind::Forbidden,
            },
            CoreFailure::RoomOperationFailed {
                kind: RoomFailureKind::Network,
            },
        ];
        for failure in cases {
            let text = failure_text(&failure);
            assert!(!text.is_empty());
            assert!(
                !text.contains("Failed {") && !text.contains("Failure"),
                "{text}"
            );
        }
        assert_eq!(
            failure_text(&CoreFailure::ShutdownFailed),
            t("room.operationFailed")
        );
        assert_eq!(
            failure_text(&CoreFailure::RoomOperationFailed {
                kind: RoomFailureKind::Network
            }),
            t("auth.failureNetwork")
        );
    }
}
