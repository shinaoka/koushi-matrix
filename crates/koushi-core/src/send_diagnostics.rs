use koushi_protocol::failure::TimelineFailureKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SendFailureDiagnostic {
    pub(crate) reason: &'static str,
    pub(crate) recoverable: bool,
    /// The typed refusal a waiting caller is told (#2194). Only an
    /// unrecoverable failure is delivered as one; a recoverable failure keeps
    /// retrying and is not an answer yet.
    pub(crate) kind: koushi_protocol::failure::TimelineFailureKind,
}

pub(crate) fn classify_send_failure(
    error: &matrix_sdk::Error,
    recoverable: bool,
) -> SendFailureDiagnostic {
    use matrix_sdk::Error;

    let reason = match error {
        Error::SecureBackupRequired | Error::SecureBackupSendAdmissionClosed => {
            "secure_backup_required"
        }
        Error::Http(error) => classify_http_failure(error),
        Error::ConcurrentRequestFailed => "concurrent_request_failed",
        Error::BadCryptoStoreState
        | Error::NoOlmMachine
        | Error::CryptoStoreError(_)
        | Error::OlmError(_)
        | Error::MegolmError(_)
        | Error::DecryptorError(_)
        | Error::BackupNotEnabled => "crypto",
        Error::StateStore(_)
        | Error::EventCacheStore(_)
        | Error::MediaStore(_)
        | Error::CrossProcessLockError(_) => "store",
        _ => "other",
    };

    SendFailureDiagnostic {
        reason,
        recoverable,
        kind: classify_send_failure_kind(error),
    }
}

/// The homeserver's own refusal (HTTP 403 or `M_FORBIDDEN`, for example a room
/// whose power levels forbid the account from posting) is `Forbidden`; any
/// other failure keeps the coarse kind.
fn classify_send_failure_kind(error: &matrix_sdk::Error) -> TimelineFailureKind {
    use matrix_sdk::Error;
    use matrix_sdk::ruma::api::error::ErrorKind;
    if matches!(
        error,
        Error::SecureBackupRequired | Error::SecureBackupSendAdmissionClosed
    ) {
        return TimelineFailureKind::SecureBackupRequired;
    }
    if let Some(api_error) = error.as_client_api_error()
        && (matches!(api_error.error_kind(), Some(ErrorKind::Forbidden))
            || api_error.status_code.as_u16() == 403)
    {
        return TimelineFailureKind::Forbidden;
    }
    match error {
        Error::Http(error) if http_error_is_timeout(error) => TimelineFailureKind::Timeout,
        Error::Http(_) => TimelineFailureKind::Network,
        _ => TimelineFailureKind::Sdk,
    }
}

fn classify_http_failure(error: &matrix_sdk::HttpError) -> &'static str {
    http_failure_token(http_error_is_timeout(error))
}

fn http_error_is_timeout(error: &matrix_sdk::HttpError) -> bool {
    match error {
        matrix_sdk::HttpError::Reqwest(error) => error.is_timeout(),
        matrix_sdk::HttpError::Cached(error) => http_error_is_timeout(error),
        _ => false,
    }
}

fn http_failure_token(is_timeout: bool) -> &'static str {
    if is_timeout { "timeout" } else { "http" }
}

#[cfg(test)]
mod tests {
    use super::{classify_send_failure, http_failure_token};

    #[test]
    fn classifies_secure_backup_without_exposing_raw_error() {
        let diagnostic = classify_send_failure(&matrix_sdk::Error::SecureBackupRequired, true);
        assert_eq!(diagnostic.reason, "secure_backup_required");
        assert!(diagnostic.recoverable);
    }

    #[test]
    fn classifies_concurrent_and_fallback_errors() {
        let concurrent = classify_send_failure(&matrix_sdk::Error::ConcurrentRequestFailed, true);
        assert_eq!(concurrent.reason, "concurrent_request_failed");

        let fallback = classify_send_failure(&matrix_sdk::Error::InsufficientData, false);
        assert_eq!(fallback.reason, "other");
        assert!(!fallback.recoverable);
    }

    #[test]
    fn distinguishes_http_timeouts_without_exposing_transport_details() {
        assert_eq!(http_failure_token(true), "timeout");
        assert_eq!(http_failure_token(false), "http");
    }
}
