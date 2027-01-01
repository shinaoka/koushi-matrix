//! #2894: name the SDK error behind a sync failure with a fixed token.
//!
//! Only variants are read. The errors' text and payloads can carry room, event
//! and user identifiers, so they never leave this module.

use matrix_sdk::{event_cache::EventCacheError, sliding_sync::Error as SlidingSyncError};

use crate::SlidingSyncFailureVariant as Variant;

pub(super) fn sdk_error_variant(error: &matrix_sdk::Error) -> Variant {
    use matrix_sdk::Error;

    match error {
        Error::Http(_) => Variant::Http,
        Error::Timeout => Variant::Timeout,
        Error::AuthenticationRequired => Variant::AuthenticationRequired,
        Error::InsufficientData => Variant::InsufficientData,
        Error::StateStore(_) => Variant::StateStore,
        Error::EventCacheStore(_) => Variant::EventCacheStore,
        Error::MediaStore(_) => Variant::MediaStore,
        Error::BadCryptoStoreState | Error::CryptoStoreError(_) => Variant::CryptoStore,
        Error::NoOlmMachine => Variant::NoOlmMachine,
        Error::OlmError(_) => Variant::Olm,
        Error::MegolmError(_) => Variant::Megolm,
        Error::CrossProcessLockError(_) => Variant::CrossProcessLock,
        Error::SerdeJson(_) => Variant::Serialization,
        Error::Identifier(_) => Variant::Identifier,
        Error::Url(_) => Variant::Url,
        Error::Io(_) => Variant::Io,
        Error::WrongRoomState(_) => Variant::WrongRoomState,
        Error::ConcurrentRequestFailed => Variant::ConcurrentRequestFailed,
        // The SDK also uses this for base-crate errors it has no variant for.
        Error::UnknownError(_) => Variant::Unknown,
        Error::EventCache(error) => event_cache_error_variant(error),
        Error::SlidingSync(error) => sliding_sync_error_variant(error),
        _ => Variant::Other,
    }
}

pub(super) fn event_cache_error_variant(error: &EventCacheError) -> Variant {
    match error {
        EventCacheError::RoomNotFound { .. } => Variant::EventCacheRoomNotFound,
        EventCacheError::Storage(_) => Variant::EventCacheStorage,
        EventCacheError::LockingStorage(_) => Variant::EventCacheLock,
        EventCacheError::ClientDropped => Variant::EventCacheClientDropped,
        EventCacheError::CacheStateAlreadyExists => Variant::EventCacheStateConflict,
        EventCacheError::LinkedChunkLoader(_)
        | EventCacheError::InvalidLinkedChunkMetadata { .. } => Variant::EventCacheLinkedChunk,
        EventCacheError::InvalidCachedEvent => Variant::EventCacheInvalidEvent,
        _ => Variant::EventCacheOther,
    }
}

fn sliding_sync_error_variant(error: &SlidingSyncError) -> Variant {
    match error {
        SlidingSyncError::BadResponse(_) => Variant::SlidingSyncBadResponse,
        // The SDK joins two tasks per request and names them with constants.
        SlidingSyncError::JoinError {
            task_description,
            error,
        } if task_description == "handle_response" => {
            if error.is_panic() {
                Variant::SlidingSyncResponseTaskPanicked
            } else {
                Variant::SlidingSyncResponseTaskCancelled
            }
        }
        SlidingSyncError::JoinError { .. } => Variant::SlidingSyncUploadTaskFailed,
        SlidingSyncError::NoOlmMachine => Variant::NoOlmMachine,
        SlidingSyncError::CryptoStoreError(_) => Variant::CryptoStore,
        _ => Variant::SlidingSyncOther,
    }
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::owned_room_id;

    use super::*;
    use crate::{SlidingSyncFailureKind, SlidingSyncFailureOrigin, SlidingSyncFailureStage};

    fn room_list_failure(error: matrix_sdk::Error) -> crate::SlidingSyncFailureDiagnostic {
        super::super::classify_sync_service_error(&matrix_sdk_ui::sync_service::Error::RoomList(
            matrix_sdk_ui::room_list_service::Error::SlidingSync(error),
        ))
    }

    /// The triple in the #2894 report, with the variant it did not carry.
    #[test]
    fn unknown_room_in_the_event_cache_is_the_reported_internal_failure() {
        let failure = room_list_failure(
            EventCacheError::RoomNotFound {
                room_id: owned_room_id!("!private:example.invalid"),
            }
            .into(),
        );
        assert_eq!(failure.origin, SlidingSyncFailureOrigin::RoomList);
        assert_eq!(failure.stage, SlidingSyncFailureStage::RoomListSlidingSync);
        assert_eq!(failure.kind, SlidingSyncFailureKind::Internal);
        assert_eq!(failure.variant, Variant::EventCacheRoomNotFound);
    }

    #[tokio::test]
    async fn response_task_join_failures_are_told_apart() {
        let panicked = tokio::spawn(async { panic!("synthetic") })
            .await
            .expect_err("panicked");
        let pending = tokio::spawn(std::future::pending::<()>());
        pending.abort();
        let cancelled = pending.await.expect_err("cancelled");
        let upload = tokio::spawn(async { panic!("synthetic") })
            .await
            .expect_err("panicked");
        for (task, error, variant) in [
            (
                "handle_response",
                panicked,
                Variant::SlidingSyncResponseTaskPanicked,
            ),
            (
                "handle_response",
                cancelled,
                Variant::SlidingSyncResponseTaskCancelled,
            ),
            ("e2ee_uploads", upload, Variant::SlidingSyncUploadTaskFailed),
        ] {
            let failure = room_list_failure(
                SlidingSyncError::JoinError {
                    task_description: task.to_owned(),
                    error,
                }
                .into(),
            );
            // A join failure is reported as a protocol failure, so it is not
            // what the #2894 report recorded.
            assert_eq!(failure.kind, SlidingSyncFailureKind::Protocol);
            assert_eq!(failure.variant, variant);
        }
    }

    #[test]
    fn serialized_tokens_match_the_trace_tokens() {
        for variant in [
            Variant::None,
            Variant::EventCacheRoomNotFound,
            Variant::SlidingSyncResponseTaskPanicked,
            Variant::Other,
        ] {
            assert_eq!(
                serde_json::to_value(variant).expect("token"),
                serde_json::json!(variant.as_str())
            );
        }
    }
}
