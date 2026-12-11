use std::sync::Arc;
use std::time::Duration;

use koushi_protocol::{
    command::{AccountCommand, ImagePacksRequest},
    ids::{RequestId, RuntimeConnectionId},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, AvatarThumbnailFailureKind, AvatarThumbnailState, SessionAuthenticationMethod,
    SessionInfo,
};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use tempfile::tempdir;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path},
};

use super::{
    actor::AccountMessage,
    image_packs::{
        IMAGE_PACK_THUMBNAIL_CONCURRENCY, IMAGE_PACK_THUMBNAIL_QUEUE_CAPACITY, ImagePackFetchError,
        ImagePackThumbnailAdmission, download_image_pack_thumbnail_bytes, fetch_bounded_media_url,
        image_pack_thumbnail_admission, validate_image_pack_thumbnail_bytes,
    },
    test_support::{shutdown_and_ack, spawn_actor_with_dirs},
};

async fn mock_session(server: &MatrixMockServer) -> MatrixClientSession {
    let client = server.client_builder().build().await;
    MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: server.uri(),
            user_id: "@alice:example.invalid".to_owned(),
            device_id: "DEV1".to_owned(),
            authentication_method: SessionAuthenticationMethod::Password,
        },
    )
}

#[test]
fn thumbnail_admission_enforces_concurrency_and_queue_bounds() {
    assert_eq!(
        image_pack_thumbnail_admission(0, 0),
        ImagePackThumbnailAdmission::SpawnNow
    );
    assert_eq!(
        image_pack_thumbnail_admission(IMAGE_PACK_THUMBNAIL_CONCURRENCY - 1, 0),
        ImagePackThumbnailAdmission::SpawnNow
    );
    assert_eq!(
        image_pack_thumbnail_admission(IMAGE_PACK_THUMBNAIL_CONCURRENCY, 0),
        ImagePackThumbnailAdmission::Queue
    );
    assert_eq!(
        image_pack_thumbnail_admission(
            IMAGE_PACK_THUMBNAIL_CONCURRENCY,
            IMAGE_PACK_THUMBNAIL_QUEUE_CAPACITY - 1,
        ),
        ImagePackThumbnailAdmission::Queue
    );
    assert_eq!(
        image_pack_thumbnail_admission(
            IMAGE_PACK_THUMBNAIL_CONCURRENCY,
            IMAGE_PACK_THUMBNAIL_QUEUE_CAPACITY,
        ),
        ImagePackThumbnailAdmission::RejectCapacity
    );
}

#[tokio::test]
async fn fetch_bounded_media_url_rejects_oversized_response_and_timeout() {
    let server = MatrixMockServer::new().await;
    let session = mock_session(&server).await;

    Mock::given(method("GET"))
        .and(path("/oversize"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 2048]))
        .mount(server.server())
        .await;

    let oversize_url = url::Url::parse(&format!("{}/oversize", server.uri())).expect("url");
    let err = fetch_bounded_media_url(
        &session.client(),
        oversize_url,
        1024,
        Duration::from_secs(5),
    )
    .await
    .expect_err("oversized body must be rejected");
    assert_eq!(err, ImagePackFetchError::TooLarge);

    Mock::given(method("GET"))
        .and(path("/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(250))
                .set_body_bytes(b"ok".to_vec()),
        )
        .mount(server.server())
        .await;

    let slow_url = url::Url::parse(&format!("{}/slow", server.uri())).expect("url");
    let err = fetch_bounded_media_url(&session.client(), slow_url, 1024, Duration::from_millis(40))
        .await
        .expect_err("stalled download must time out");
    assert_eq!(err, ImagePackFetchError::Timeout);
}

#[tokio::test]
async fn download_image_pack_thumbnail_prefers_thumbnail_endpoint_and_falls_back_to_file() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    let session = mock_session(&server).await;

    // 1. Thumbnail endpoint succeeds -> full file endpoint is never requested.
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/thumb_ok",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"thumb-bytes".to_vec()))
        .expect(1)
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/download/example.invalid/thumb_ok",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"unexpected-full".to_vec()))
        .expect(0)
        .mount(server.server())
        .await;

    let bytes = download_image_pack_thumbnail_bytes(
        &session,
        "mxc://example.invalid/thumb_ok",
        1024,
        Duration::from_secs(5),
    )
    .await
    .expect("thumbnail fetch succeeds");
    assert_eq!(bytes, b"thumb-bytes");

    // 2. Thumbnail endpoint 404s -> falls back to download endpoint with cap.
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/media/v3/thumbnail/example.invalid/fallback_ok",
        ))
        .respond_with(ResponseTemplate::new(404))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/media/v3/download/example.invalid/fallback_ok",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"file-bytes".to_vec()))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/fallback_ok",
        ))
        .respond_with(ResponseTemplate::new(404))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/download/example.invalid/fallback_ok",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"file-bytes".to_vec()))
        .mount(server.server())
        .await;

    let bytes = download_image_pack_thumbnail_bytes(
        &session,
        "mxc://example.invalid/fallback_ok",
        1024,
        Duration::from_secs(5),
    )
    .await
    .expect("fallback download succeeds");
    assert_eq!(bytes, b"file-bytes");

    // 3. Oversized thumbnail fails closed with Unsupported and does not buffer past cap.
    Mock::given(method("GET"))
        .and(path("/_matrix/media/v3/thumbnail/example.invalid/too_big"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 4096]))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/too_big",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 4096]))
        .mount(server.server())
        .await;

    let err = download_image_pack_thumbnail_bytes(
        &session,
        "mxc://example.invalid/too_big",
        512,
        Duration::from_secs(5),
    )
    .await
    .expect_err("oversized thumbnail must fail");
    assert_eq!(err, AvatarThumbnailFailureKind::Unsupported);
}

#[tokio::test]
async fn slow_thumbnail_download_does_not_stall_account_actor() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path("/_matrix/media/v3/thumbnail/example.invalid/stalled"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_bytes(b"slow".to_vec()),
        )
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/stalled",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_bytes(b"slow".to_vec()),
        )
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, _event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );

    // Kick off a slow remote thumbnail download.
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 1,
            },
            request: ImagePacksRequest::DownloadThumbnail {
                mxc_uri: "mxc://example.invalid/stalled".to_owned(),
            },
        }))
        .await;

    // Immediately issue another command; AccountActor must answer promptly
    // rather than waiting on the 5s slow thumbnail request.
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 2,
            },
            request: ImagePacksRequest::DownloadThumbnail {
                mxc_uri: "https://not-mxc.invalid/bad".to_owned(),
            },
        }))
        .await;

    let received = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                if let AppAction::ImagePackThumbnailUpdated { mxc_uri, thumbnail } = action
                    && mxc_uri == "https://not-mxc.invalid/bad"
                {
                    return thumbnail;
                }
            }
        }
    })
    .await
    .expect("AccountActor must not stall while a remote thumbnail download is in flight");

    assert_eq!(
        received,
        AvatarThumbnailState::Failed {
            request_id: 2,
            kind: AvatarThumbnailFailureKind::Unsupported,
        }
    );

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn non_image_thumbnail_response_is_rejected_and_not_cached_as_ready() {
    assert_eq!(
        validate_image_pack_thumbnail_bytes(b"<html>not an image</html>"),
        Err(AvatarThumbnailFailureKind::Unsupported)
    );
    assert_eq!(
        validate_image_pack_thumbnail_bytes(b"\x89PNG\r\n\x1a\npayload"),
        Ok("image/png")
    );

    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/html_error",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(b"<html>oops</html>".to_vec()),
        )
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/corrupt_bytes",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(b"not-a-real-png-header".to_vec()),
        )
        .mount(server.server())
        .await;

    let session = mock_session(&server).await;
    assert_eq!(
        download_image_pack_thumbnail_bytes(
            &session,
            "mxc://example.invalid/html_error",
            1024,
            Duration::from_secs(5),
        )
        .await,
        Err(AvatarThumbnailFailureKind::Unsupported)
    );

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, _event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 9,
            },
            request: ImagePacksRequest::DownloadThumbnail {
                mxc_uri: "mxc://example.invalid/corrupt_bytes".to_owned(),
            },
        }))
        .await;

    let received = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                if let AppAction::ImagePackThumbnailUpdated { mxc_uri, thumbnail } = action
                    && mxc_uri == "mxc://example.invalid/corrupt_bytes"
                {
                    return thumbnail;
                }
            }
        }
    })
    .await
    .expect("thumbnail rejection action in time");

    assert_eq!(
        received,
        AvatarThumbnailState::Failed {
            request_id: 9,
            kind: AvatarThumbnailFailureKind::Unsupported,
        }
    );

    shutdown_and_ack(&handle).await;
}
