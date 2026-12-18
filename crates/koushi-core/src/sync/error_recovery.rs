//! #2569: recovery policy for a terminal SDK `SyncService::State::Error`.
//!
//! The SDK supervisor publishes `Error` and exits when a worker fails outside
//! offline mode: in practice `M_UNKNOWN_TOKEN` without soft logout, or an
//! offline-mode check that ended with a supervisor error. After `Error` nothing
//! in the SDK retries, so the run is dead until its owner acts. This module
//! decides what the owner does; the observer in `sync.rs` executes it.
//!
//! The rules:
//!
//! - An error a restart cannot repair (store, protocol, internal supervisor)
//!   fails the run with an actionable status immediately.
//! - Anything else is restarted only after the current session is
//!   independently confirmed usable by an authenticated request made outside
//!   the sync connections (`/account/whoami`). That request goes through the
//!   SDK's normal token-refresh path, so a refreshable session is refreshed
//!   there, and a rejection there reaches the SDK's own session-change
//!   broadcast when the SDK emits one.
//! - A rejected probe never restarts: the session is handed to the account
//!   actor's existing lock/reauthentication flow, preserving the soft-logout
//!   flag. Local data is never cleared from here.
//! - An unreachable probe does not prove the session usable, so it fails the
//!   run with a restartable status rather than guessing.
//! - At most `MAX_ERROR_RECOVERY_ATTEMPTS` restarts are attempted between two
//!   proven recoveries, one at a time, each after a bounded backoff.

use std::time::Duration;

use koushi_protocol::failure::SyncFailureKind;

use crate::{SlidingSyncFailureDiagnostic, SlidingSyncFailureKind, SlidingSyncHttpErrorSource};

/// Restarts allowed between two proven recoveries of one run generation.
pub(super) const MAX_ERROR_RECOVERY_ATTEMPTS: u32 = 3;

#[cfg(not(test))]
const ERROR_RECOVERY_BACKOFF_BASE: Duration = Duration::from_secs(1);
#[cfg(test)]
const ERROR_RECOVERY_BACKOFF_BASE: Duration = Duration::from_millis(10);
const ERROR_RECOVERY_BACKOFF_CAP: Duration = Duration::from_secs(8);

/// Bounded exponential backoff before restart `attempt` (1-based).
pub(super) fn error_recovery_backoff(attempt: u32) -> Duration {
    let exponent = attempt.saturating_sub(1).min(8);
    (ERROR_RECOVERY_BACKOFF_BASE * 2_u32.pow(exponent)).min(ERROR_RECOVERY_BACKOFF_CAP)
}

/// What a terminal SDK error says about the run, by typed classification only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SyncErrorClass {
    /// The server rejected the access token on a sync connection.
    CredentialsRejected { soft_logout: bool },
    /// The SDK's own token refresh failed while handling a rejection.
    RefreshFailed,
    /// A failure the session probe can settle (transport, server, supervisor
    /// exit after offline mode).
    Recoverable,
    /// A failure a restart cannot repair.
    Permanent(SyncFailureKind),
}

impl SyncErrorClass {
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::CredentialsRejected { soft_logout: false } => "credentials_rejected",
            Self::CredentialsRejected { soft_logout: true } => "credentials_rejected_soft_logout",
            Self::RefreshFailed => "refresh_failed",
            Self::Recoverable => "recoverable",
            Self::Permanent(_) => "permanent",
        }
    }
}

/// Classify from the private-safe diagnostic already computed for the error.
pub(super) fn classify_sync_error(
    diagnostic: &SlidingSyncFailureDiagnostic,
    soft_logout: bool,
) -> SyncErrorClass {
    use crate::{SlidingSyncHttpStatus as Status, SlidingSyncMatrixErrorKind as Matrix};

    if diagnostic.http_error_source == SlidingSyncHttpErrorSource::TokenRefresh {
        return SyncErrorClass::RefreshFailed;
    }
    match diagnostic.kind {
        SlidingSyncFailureKind::Auth
            if matches!(
                diagnostic.matrix_error_kind,
                Matrix::UnknownToken | Matrix::MissingToken
            ) || diagnostic.http_status == Status::Unauthorized =>
        {
            SyncErrorClass::CredentialsRejected { soft_logout }
        }
        // 403 / M_FORBIDDEN is not a token problem: restarting cannot help and
        // the session must not be locked for it.
        SlidingSyncFailureKind::Auth => SyncErrorClass::Permanent(SyncFailureKind::Http),
        SlidingSyncFailureKind::Http => match diagnostic.retryability {
            crate::SlidingSyncFailureRetryability::Permanent => {
                SyncErrorClass::Permanent(SyncFailureKind::Http)
            }
            _ => SyncErrorClass::Recoverable,
        },
        SlidingSyncFailureKind::Store => SyncErrorClass::Permanent(SyncFailureKind::Store),
        SlidingSyncFailureKind::Protocol => SyncErrorClass::Permanent(SyncFailureKind::Http),
        SlidingSyncFailureKind::Internal | SlidingSyncFailureKind::None => {
            if diagnostic.stage == crate::SlidingSyncFailureStage::Supervisor {
                // The SDK supervisor exits with `Error::Supervisor` when its
                // offline-mode check ends abnormally: no worker failed, so the
                // session probe decides.
                SyncErrorClass::Recoverable
            } else {
                SyncErrorClass::Permanent(SyncFailureKind::Internal)
            }
        }
    }
}

/// The independent session check's outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SessionProbe {
    /// An authenticated request outside sync succeeded.
    Usable,
    /// The server rejected the session's credentials.
    Rejected { soft_logout: bool },
    /// No answer that proves either way (transport, server error, refresh
    /// request failure).
    Unavailable,
}

impl SessionProbe {
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::Usable => "usable",
            Self::Rejected { soft_logout: false } => "rejected",
            Self::Rejected { soft_logout: true } => "rejected_soft_logout",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RecoveryDecision {
    /// Probe the session before deciding.
    Probe,
    /// Restart the SDK service after `backoff`.
    Restart { attempt: u32, backoff: Duration },
    /// Hand the session to the account lock flow; the run ends as an auth
    /// failure and is never restarted from here.
    LockSession { soft_logout: bool },
    /// End the run with an actionable failure.
    Fail(SyncFailureKind),
}

impl RecoveryDecision {
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::Restart { .. } => "restart",
            Self::LockSession { .. } => "lock_session",
            Self::Fail(_) => "fail",
        }
    }
}

/// Decide the next step for one terminal error. `attempts_used` counts the
/// restarts already made since the run last proved recovery.
pub(super) fn decide_error_recovery(
    class: SyncErrorClass,
    probe: Option<SessionProbe>,
    attempts_used: u32,
) -> RecoveryDecision {
    if let SyncErrorClass::Permanent(kind) = class {
        return RecoveryDecision::Fail(kind);
    }
    // Exhaustion and an unproven session end the run as a restartable
    // failure: neither is evidence that the credentials were rejected, so the
    // session is never locked for them.
    if attempts_used >= MAX_ERROR_RECOVERY_ATTEMPTS {
        return RecoveryDecision::Fail(SyncFailureKind::Http);
    }
    match probe {
        None => RecoveryDecision::Probe,
        Some(SessionProbe::Rejected { soft_logout }) => {
            // Either signal of soft logout is preserved: the server said the
            // device may re-authenticate without losing its data.
            let soft_logout = soft_logout
                || matches!(
                    class,
                    SyncErrorClass::CredentialsRejected { soft_logout: true }
                );
            RecoveryDecision::LockSession { soft_logout }
        }
        Some(SessionProbe::Unavailable) => RecoveryDecision::Fail(SyncFailureKind::Http),
        Some(SessionProbe::Usable) => {
            let attempt = attempts_used + 1;
            RecoveryDecision::Restart {
                attempt,
                backoff: error_recovery_backoff(attempt),
            }
        }
    }
}

/// Classify the probe's SDK result by typed error kind only.
pub(super) fn classify_session_probe<T>(result: &Result<T, matrix_sdk::HttpError>) -> SessionProbe {
    use matrix_sdk::ruma::api::error::ErrorKind;

    let error = match result {
        Ok(_) => return SessionProbe::Usable,
        Err(error) => error,
    };
    if let matrix_sdk::HttpError::RefreshToken(refresh) = error {
        // A refresh the server refused is a rejection of the session; a
        // refresh request that merely failed proves nothing. This mirrors the
        // SDK's crate-private `RefreshTokenError::session_rejection` for the
        // native-auth cases. An OAuth `invalid_grant` stays `Unavailable`
        // here: the SDK broadcasts that rejection itself, and the account
        // actor's session-change observer locks the session from it.
        return match refresh {
            matrix_sdk::RefreshTokenError::RefreshTokenRequired => {
                SessionProbe::Rejected { soft_logout: false }
            }
            matrix_sdk::RefreshTokenError::MatrixAuth(inner) => match inner.client_api_error_kind()
            {
                Some(ErrorKind::UnknownToken(data))
                    if inner.as_client_api_error().map(|e| e.status_code.as_u16()) == Some(401) =>
                {
                    SessionProbe::Rejected {
                        soft_logout: data.soft_logout,
                    }
                }
                _ => SessionProbe::Unavailable,
            },
            _ => SessionProbe::Unavailable,
        };
    }
    match error.client_api_error_kind() {
        Some(ErrorKind::UnknownToken(data)) => SessionProbe::Rejected {
            soft_logout: data.soft_logout,
        },
        Some(ErrorKind::MissingToken) => SessionProbe::Rejected { soft_logout: false },
        _ => match error.as_client_api_error().map(|e| e.status_code.as_u16()) {
            Some(401) => SessionProbe::Rejected { soft_logout: false },
            _ => SessionProbe::Unavailable,
        },
    }
}
