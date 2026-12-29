//! Catalogue copy for Secure Backup gate states, key-upload progress, and
//! structured failure diagnostics.

use gpui_kit::SharedString;
use koushi_gpui_bridge::state::{
    PendingKeyCountBucket, SecureBackupFailureDetail, SecureBackupFailureStage,
    SecureBackupFailureTransport, SecureBackupGateFailureKind, SecureBackupGateState,
    secure_backup_failure_is_retryable,
};

use crate::i18n::{t, tf};

/// Specific explanation and optional recovery guidance for a Secure Backup
/// gate failure. Uses only Core's structured, privacy-safe vocabulary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FailurePresentation {
    pub explanation: SharedString,
    pub action: Option<SharedString>,
}

/// Heading, status copy, and optional failure details for the non-setup Secure
/// Backup gate states.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GateStatusCopy {
    pub heading: SharedString,
    pub detail: Option<SharedString>,
    pub failure: Option<FailurePresentation>,
    pub spinning: bool,
}

pub(crate) fn failure_label(kind: SecureBackupGateFailureKind) -> SharedString {
    t(match kind {
        SecureBackupGateFailureKind::Network => "gate.secureBackupFailureNetwork",
        SecureBackupGateFailureKind::RateLimited => "gate.secureBackupFailureRateLimited",
        SecureBackupGateFailureKind::InvalidRecoveryKey => {
            "gate.secureBackupFailureInvalidRecoveryKey"
        }
        SecureBackupGateFailureKind::BackupKeyMismatch => {
            "gate.secureBackupFailureBackupKeyMismatch"
        }
        SecureBackupGateFailureKind::SecretStorageIncomplete => {
            "gate.secureBackupFailureSecretStorageIncomplete"
        }
        SecureBackupGateFailureKind::ArtifactDelivery => "gate.secureBackupFailureArtifactDelivery",
        SecureBackupGateFailureKind::Forbidden => "gate.secureBackupFailureForbidden",
        SecureBackupGateFailureKind::Timeout => "gate.secureBackupFailureTimeout",
        SecureBackupGateFailureKind::Sdk => "gate.secureBackupFailureSdk",
        SecureBackupGateFailureKind::ServerResponse => "gate.secureBackupFailureServerResponse",
        SecureBackupGateFailureKind::Unauthorized => "gate.secureBackupFailureUnauthorized",
    })
}

pub(crate) fn pending_label(bucket: PendingKeyCountBucket) -> SharedString {
    t(match bucket {
        PendingKeyCountBucket::Zero => "gate.secureBackupPendingZero",
        PendingKeyCountBucket::One => "gate.secureBackupPendingOne",
        PendingKeyCountBucket::TwoToTen => "gate.secureBackupPendingTwoToTen",
        PendingKeyCountBucket::ElevenToOneHundred => "gate.secureBackupPendingElevenToOneHundred",
        PendingKeyCountBucket::OverOneHundred => "gate.secureBackupPendingOverOneHundred",
        PendingKeyCountBucket::Unknown => "gate.secureBackupPendingUnknown",
    })
}

pub(crate) fn failure_presentation(
    kind: SecureBackupGateFailureKind,
    detail: Option<&SecureBackupFailureDetail>,
) -> FailurePresentation {
    let Some(detail) = detail else {
        return FailurePresentation {
            explanation: failure_label(kind),
            action: None,
        };
    };
    if detail.stage == SecureBackupFailureStage::FirstSync {
        return FailurePresentation {
            explanation: t("gate.secureBackupDetailFirstSync"),
            action: Some(t("gate.secureBackupActionRetry")),
        };
    }
    match detail.transport {
        SecureBackupFailureTransport::HttpResponse => {
            let explanation = match kind {
                SecureBackupGateFailureKind::RateLimited => {
                    t("gate.secureBackupFailureRateLimited")
                }
                SecureBackupGateFailureKind::Forbidden => t("gate.secureBackupFailureForbidden"),
                SecureBackupGateFailureKind::Unauthorized => {
                    t("gate.secureBackupFailureUnauthorized")
                }
                _ => match detail.http_status {
                    Some(status) => tf(
                        "gate.secureBackupDetailHttpStatus",
                        &[("status", &status.to_string())],
                    ),
                    None => t("gate.secureBackupDetailHttpResponse"),
                },
            };
            let action = t(match kind {
                SecureBackupGateFailureKind::Unauthorized => "gate.secureBackupActionSignInAgain",
                SecureBackupGateFailureKind::Forbidden => "gate.secureBackupActionContactAdmin",
                SecureBackupGateFailureKind::RateLimited => "gate.secureBackupActionWaitAndRetry",
                _ if detail.retryable => "gate.secureBackupActionRetryLater",
                _ => "gate.secureBackupActionContactAdmin",
            });
            FailurePresentation {
                explanation,
                action: Some(action),
            }
        }
        SecureBackupFailureTransport::Timeout => FailurePresentation {
            explanation: t("gate.secureBackupDetailTimeout"),
            action: Some(t("gate.secureBackupActionRetry")),
        },
        SecureBackupFailureTransport::NoResponse => FailurePresentation {
            explanation: t("gate.secureBackupDetailNoResponse"),
            action: Some(t("gate.secureBackupActionRetry")),
        },
        SecureBackupFailureTransport::Local => FailurePresentation {
            explanation: t("gate.secureBackupDetailLocal"),
            action: Some(t("gate.secureBackupActionLocalRetry")),
        },
    }
}

pub(crate) fn gate_status_copy(gate: &SecureBackupGateState) -> Option<GateStatusCopy> {
    match gate {
        SecureBackupGateState::Inactive => Some(GateStatusCopy {
            heading: t("gate.secureBackupTitle"),
            detail: Some(t("gate.secureBackupInactive")),
            failure: None,
            spinning: false,
        }),
        SecureBackupGateState::CreatingBackup => Some(GateStatusCopy {
            heading: t("gate.secureBackupCreating"),
            detail: None,
            failure: None,
            spinning: true,
        }),
        SecureBackupGateState::UploadingExistingKeys { pending } => Some(GateStatusCopy {
            heading: t("gate.secureBackupUploading"),
            detail: Some(pending_label(*pending)),
            failure: None,
            spinning: true,
        }),
        SecureBackupGateState::DegradedRetrying { failure, detail } => Some(GateStatusCopy {
            heading: t("gate.secureBackupRetrying"),
            detail: Some(t("gate.secureBackupRuntimeDegraded")),
            failure: Some(failure_presentation(*failure, detail.as_ref())),
            spinning: true,
        }),
        SecureBackupGateState::BlockedFailed { failure, detail } => Some(GateStatusCopy {
            heading: t("gate.secureBackupTitle"),
            detail: Some(t(
                if secure_backup_failure_is_retryable(*failure, *detail) {
                    "gate.secureBackupRuntimeDegraded"
                } else {
                    "gate.secureBackupRuntimeBlocked"
                },
            )),
            failure: Some(failure_presentation(*failure, detail.as_ref())),
            spinning: false,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::assert_in_every_catalogue;
    use core::prelude::v1::test;

    fn detail(
        stage: SecureBackupFailureStage,
        transport: SecureBackupFailureTransport,
        http_status: Option<u16>,
        retryable: bool,
    ) -> SecureBackupFailureDetail {
        SecureBackupFailureDetail {
            stage,
            transport,
            http_status,
            matrix_error_kind: None,
            retryable,
        }
    }

    #[test]
    fn every_area_one_catalogue_id_exists_in_all_languages() {
        for id in [
            "gate.secureBackupActionContactAdmin",
            "gate.secureBackupActionLocalRetry",
            "gate.secureBackupActionRetry",
            "gate.secureBackupActionRetryLater",
            "gate.secureBackupActionSignInAgain",
            "gate.secureBackupActionWaitAndRetry",
            "gate.secureBackupDetailFirstSync",
            "gate.secureBackupDetailHttpResponse",
            "gate.secureBackupDetailHttpStatus",
            "gate.secureBackupDetailLocal",
            "gate.secureBackupDetailNoResponse",
            "gate.secureBackupDetailTimeout",
            "gate.secureBackupFailureArtifactDelivery",
            "gate.secureBackupFailureBackupKeyMismatch",
            "gate.secureBackupFailureForbidden",
            "gate.secureBackupFailureRateLimited",
            "gate.secureBackupFailureSdk",
            "gate.secureBackupFailureSecretStorageIncomplete",
            "gate.secureBackupFailureUnauthorized",
            "gate.secureBackupInactive",
            "gate.secureBackupPendingElevenToOneHundred",
            "gate.secureBackupPendingOne",
            "gate.secureBackupPendingOverOneHundred",
            "gate.secureBackupPendingTwoToTen",
            "gate.secureBackupPendingUnknown",
            "gate.secureBackupPendingZero",
            "gate.secureBackupRetrying",
            "gate.secureBackupRuntimeDegraded",
            "gate.secureBackupUploading",
        ] {
            assert_in_every_catalogue(id);
        }
    }

    #[test]
    fn failure_label_maps_every_kind() {
        let cases = [
            (
                SecureBackupGateFailureKind::Network,
                "gate.secureBackupFailureNetwork",
            ),
            (
                SecureBackupGateFailureKind::RateLimited,
                "gate.secureBackupFailureRateLimited",
            ),
            (
                SecureBackupGateFailureKind::InvalidRecoveryKey,
                "gate.secureBackupFailureInvalidRecoveryKey",
            ),
            (
                SecureBackupGateFailureKind::BackupKeyMismatch,
                "gate.secureBackupFailureBackupKeyMismatch",
            ),
            (
                SecureBackupGateFailureKind::SecretStorageIncomplete,
                "gate.secureBackupFailureSecretStorageIncomplete",
            ),
            (
                SecureBackupGateFailureKind::ArtifactDelivery,
                "gate.secureBackupFailureArtifactDelivery",
            ),
            (
                SecureBackupGateFailureKind::Forbidden,
                "gate.secureBackupFailureForbidden",
            ),
            (
                SecureBackupGateFailureKind::Timeout,
                "gate.secureBackupFailureTimeout",
            ),
            (
                SecureBackupGateFailureKind::Sdk,
                "gate.secureBackupFailureSdk",
            ),
            (
                SecureBackupGateFailureKind::ServerResponse,
                "gate.secureBackupFailureServerResponse",
            ),
            (
                SecureBackupGateFailureKind::Unauthorized,
                "gate.secureBackupFailureUnauthorized",
            ),
        ];
        for (kind, id) in cases {
            assert_eq!(failure_label(kind), t(id));
        }
    }

    #[test]
    fn pending_label_maps_every_bucket() {
        let cases = [
            (PendingKeyCountBucket::Zero, "gate.secureBackupPendingZero"),
            (PendingKeyCountBucket::One, "gate.secureBackupPendingOne"),
            (
                PendingKeyCountBucket::TwoToTen,
                "gate.secureBackupPendingTwoToTen",
            ),
            (
                PendingKeyCountBucket::ElevenToOneHundred,
                "gate.secureBackupPendingElevenToOneHundred",
            ),
            (
                PendingKeyCountBucket::OverOneHundred,
                "gate.secureBackupPendingOverOneHundred",
            ),
            (
                PendingKeyCountBucket::Unknown,
                "gate.secureBackupPendingUnknown",
            ),
        ];
        for (bucket, id) in cases {
            assert_eq!(pending_label(bucket), t(id));
        }
    }

    #[test]
    fn failure_presentation_distinguishes_stage_transport_and_actions() {
        let without_detail =
            failure_presentation(SecureBackupGateFailureKind::BackupKeyMismatch, None);
        assert_eq!(
            without_detail.explanation,
            t("gate.secureBackupFailureBackupKeyMismatch")
        );
        assert_eq!(without_detail.action, None);

        let first_sync = failure_presentation(
            SecureBackupGateFailureKind::Timeout,
            Some(&detail(
                SecureBackupFailureStage::FirstSync,
                SecureBackupFailureTransport::Timeout,
                None,
                true,
            )),
        );
        assert_eq!(
            first_sync.explanation,
            t("gate.secureBackupDetailFirstSync")
        );
        assert_eq!(first_sync.action, Some(t("gate.secureBackupActionRetry")));

        let http_503 = failure_presentation(
            SecureBackupGateFailureKind::ServerResponse,
            Some(&detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::HttpResponse,
                Some(503),
                true,
            )),
        );
        assert_eq!(
            http_503.explanation,
            tf("gate.secureBackupDetailHttpStatus", &[("status", "503")])
        );
        assert_eq!(
            http_503.action,
            Some(t("gate.secureBackupActionRetryLater"))
        );

        let http_no_status = failure_presentation(
            SecureBackupGateFailureKind::ServerResponse,
            Some(&detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::HttpResponse,
                None,
                false,
            )),
        );
        assert_eq!(
            http_no_status.explanation,
            t("gate.secureBackupDetailHttpResponse")
        );
        assert_eq!(
            http_no_status.action,
            Some(t("gate.secureBackupActionContactAdmin"))
        );

        let unauthorized = failure_presentation(
            SecureBackupGateFailureKind::Unauthorized,
            Some(&detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::HttpResponse,
                Some(401),
                false,
            )),
        );
        assert_eq!(
            unauthorized.explanation,
            t("gate.secureBackupFailureUnauthorized")
        );
        assert_eq!(
            unauthorized.action,
            Some(t("gate.secureBackupActionSignInAgain"))
        );

        let forbidden = failure_presentation(
            SecureBackupGateFailureKind::Forbidden,
            Some(&detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::HttpResponse,
                Some(403),
                false,
            )),
        );
        assert_eq!(
            forbidden.explanation,
            t("gate.secureBackupFailureForbidden")
        );
        assert_eq!(
            forbidden.action,
            Some(t("gate.secureBackupActionContactAdmin"))
        );

        let rate_limited = failure_presentation(
            SecureBackupGateFailureKind::RateLimited,
            Some(&detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::HttpResponse,
                Some(429),
                true,
            )),
        );
        assert_eq!(
            rate_limited.explanation,
            t("gate.secureBackupFailureRateLimited")
        );
        assert_eq!(
            rate_limited.action,
            Some(t("gate.secureBackupActionWaitAndRetry"))
        );

        let timeout = failure_presentation(
            SecureBackupGateFailureKind::Timeout,
            Some(&detail(
                SecureBackupFailureStage::InspectionDeadline,
                SecureBackupFailureTransport::Timeout,
                None,
                true,
            )),
        );
        assert_eq!(timeout.explanation, t("gate.secureBackupDetailTimeout"));
        assert_eq!(timeout.action, Some(t("gate.secureBackupActionRetry")));

        let no_response = failure_presentation(
            SecureBackupGateFailureKind::Network,
            Some(&detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::NoResponse,
                None,
                true,
            )),
        );
        assert_eq!(
            no_response.explanation,
            t("gate.secureBackupDetailNoResponse")
        );
        assert_eq!(no_response.action, Some(t("gate.secureBackupActionRetry")));

        let local = failure_presentation(
            SecureBackupGateFailureKind::Sdk,
            Some(&detail(
                SecureBackupFailureStage::CrossSigningStatus,
                SecureBackupFailureTransport::Local,
                None,
                false,
            )),
        );
        assert_eq!(local.explanation, t("gate.secureBackupDetailLocal"));
        assert_eq!(local.action, Some(t("gate.secureBackupActionLocalRetry")));
    }

    #[test]
    fn gate_status_copy_covers_inactive_uploading_degraded_and_blocked() {
        let inactive = gate_status_copy(&SecureBackupGateState::Inactive).unwrap();
        assert_eq!(inactive.heading, t("gate.secureBackupTitle"));
        assert_eq!(inactive.detail, Some(t("gate.secureBackupInactive")));
        assert!(!inactive.spinning);

        let uploading = gate_status_copy(&SecureBackupGateState::UploadingExistingKeys {
            pending: PendingKeyCountBucket::TwoToTen,
        })
        .unwrap();
        assert_eq!(uploading.heading, t("gate.secureBackupUploading"));
        assert_eq!(
            uploading.detail,
            Some(t("gate.secureBackupPendingTwoToTen"))
        );
        assert!(uploading.spinning);

        let degraded = gate_status_copy(&SecureBackupGateState::DegradedRetrying {
            failure: SecureBackupGateFailureKind::Timeout,
            detail: Some(detail(
                SecureBackupFailureStage::InspectionDeadline,
                SecureBackupFailureTransport::Timeout,
                None,
                true,
            )),
        })
        .unwrap();
        assert_eq!(degraded.heading, t("gate.secureBackupRetrying"));
        assert_eq!(degraded.detail, Some(t("gate.secureBackupRuntimeDegraded")));
        assert!(degraded.spinning);
        assert_eq!(
            degraded.failure.as_ref().map(|f| f.explanation.clone()),
            Some(t("gate.secureBackupDetailTimeout"))
        );

        let blocked = gate_status_copy(&SecureBackupGateState::BlockedFailed {
            failure: SecureBackupGateFailureKind::Unauthorized,
            detail: Some(detail(
                SecureBackupFailureStage::InspectServerTrust,
                SecureBackupFailureTransport::HttpResponse,
                Some(401),
                false,
            )),
        })
        .unwrap();
        assert_eq!(blocked.heading, t("gate.secureBackupTitle"));
        assert_eq!(blocked.detail, Some(t("gate.secureBackupRuntimeBlocked")));
        assert!(!blocked.spinning);
        assert_eq!(
            blocked.failure.as_ref().and_then(|f| f.action.clone()),
            Some(t("gate.secureBackupActionSignInAgain"))
        );

        assert!(gate_status_copy(&SecureBackupGateState::Ready).is_none());
    }
}
