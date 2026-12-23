use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use koushi_protocol::{
    command::{AccountCommand, ImagePackImageSource, ImagePacksRequest},
    event::{AccountEvent, CoreEvent},
    failure::CoreFailure,
    ids::{RequestId, RuntimeConnectionId},
};
use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, AppState, AvatarThumbnailFailureKind, AvatarThumbnailState, ImagePack,
    ImagePackImage, ImagePackInfo, ImagePackScope, ImagePackUsage, ImagePacksFailureKind,
    ImagePacksLoadState, ImagePacksOperation, SearchCrawlerSpeed, SessionAuthenticationMethod,
    SessionInfo, SessionState, reduce,
};
use matrix_sdk::{
    ruma::{events::AnySyncStateEvent, room_id, serde::Raw},
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::JoinedRoomBuilder;
use serde_json::json;
use tempfile::tempdir;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path, path_regex},
};

use super::{
    actor::AccountMessage,
    image_packs::{
        IMAGE_PACK_THUMBNAIL_CONCURRENCY, IMAGE_PACK_THUMBNAIL_QUEUE_CAPACITY,
        IMAGE_PACKS_LIST_CONCURRENCY, IMAGE_PACKS_LIST_QUEUE_CAPACITY,
        IMAGE_PACKS_ROOM_LOAD_CONCURRENCY, ImagePackFetchError, ImagePackThumbnailAdmission,
        build_media_url, download_image_pack_thumbnail_bytes, fetch_bounded_media_url,
        image_pack_thumbnail_admission, image_packs_list_admission,
        load_room_image_packs_with_timeout, validate_image_pack_thumbnail_bytes,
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

#[tokio::test]
async fn add_image_validates_shortcode_image_and_pack_before_uploading_media() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;

    // Upload endpoint must NEVER be called for any rejected AddImage request.
    Mock::given(method("POST"))
        .and(path_regex("^/_matrix/media/v3/upload"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content_uri": "mxc://example.invalid/should-not-upload"
        })))
        .expect(0)
        .mount(server.server())
        .await;

    // Account data returns 404 (pack does not exist).
    Mock::given(method("GET"))
        .and(path_regex("account_data/im\\.ponies\\.user_emotes$"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "errcode": "M_NOT_FOUND",
            "error": "Not found"
        })))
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

    let tiny_png = b"\x89PNG\r\n\x1a\nfake-png-body".to_vec();
    let cases = [
        (
            10u64,
            "bad space".to_owned(),
            "image/png".to_owned(),
            tiny_png.clone(),
            ImagePacksFailureKind::InvalidShortcode,
        ),
        (
            11u64,
            "good_code".to_owned(),
            "text/plain".to_owned(),
            tiny_png.clone(),
            ImagePacksFailureKind::InvalidImage,
        ),
        (
            12u64,
            "good_code".to_owned(),
            "image/png".to_owned(),
            vec![0u8; koushi_sdk::MAX_IMAGE_PACK_UPLOAD_BYTES + 1],
            ImagePacksFailureKind::InvalidImage,
        ),
        (
            13u64,
            "good_code".to_owned(),
            "image/png".to_owned(),
            tiny_png,
            ImagePacksFailureKind::PackNotFound,
        ),
    ];

    for (seq, shortcode, mime_type, bytes, expected_kind) in cases {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: seq,
                },
                request: ImagePacksRequest::AddImage {
                    scope: ImagePackScope::Account,
                    shortcode,
                    body: None,
                    usage: Vec::new(),
                    source: ImagePackImageSource::Upload {
                        filename: "test.png".to_owned(),
                        mime_type,
                        bytes,
                        width: Some(1),
                        height: Some(1),
                    },
                },
            }))
            .await;

        let failure_kind = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let actions = action_rx.recv().await.expect("action channel open");
                for action in actions {
                    if let AppAction::ImagePackMutationFailed {
                        request_id,
                        operation: ImagePacksOperation::AddImage,
                        failure_kind,
                        ..
                    } = action
                        && request_id == seq
                    {
                        return failure_kind;
                    }
                }
            }
        })
        .await
        .expect("AddImage failure action in time");

        assert_eq!(failure_kind, expected_kind);
    }

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn list_image_packs_runs_off_actor_without_stalling() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("account_data/im\\.ponies\\.user_emotes$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_json(json!({})),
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

    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 30,
            },
            request: ImagePacksRequest::List { room_id: None },
        }))
        .await;

    // Immediately issue another command; AccountActor must answer promptly.
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 31,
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
    .expect("AccountActor must remain responsive while List is in flight");

    assert_eq!(
        received,
        AvatarThumbnailState::Failed {
            request_id: 31,
            kind: AvatarThumbnailFailureKind::Unsupported,
        }
    );

    shutdown_and_ack(&handle).await;
}

fn sample_room_pack(room_id: &str, state_key: &str, shortcode: &str) -> ImagePack {
    let mut images = BTreeMap::new();
    images.insert(
        shortcode.to_owned(),
        ImagePackImage {
            url: format!("mxc://example.invalid/{shortcode}"),
            body: Some(shortcode.to_owned()),
            info: None,
            usage: vec![ImagePackUsage::Emoticon],
        },
    );
    ImagePack {
        scope: ImagePackScope::Room {
            room_id: room_id.to_owned(),
            state_key: state_key.to_owned(),
        },
        pack: ImagePackInfo {
            display_name: Some("Room Pack".to_owned()),
            avatar_url: None,
            attribution: None,
            usage: vec![ImagePackUsage::Emoticon],
        },
        images,
    }
}

#[tokio::test]
async fn load_room_packs_drops_stale_generation_and_mismatched_user_completions() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let first_session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(first_session))
            .await
    );
    // Installing a second session stops the previous runtime and bumps the
    // image-pack task pool generation from 0 to 1.
    let second_session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(second_session))
            .await
    );

    // Stale generation (0 != 1) must be dropped.
    handle
        .send(AccountMessage::ImagePacksRoomPacksCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 40,
            },
            generation: 0,
            user_id: "@alice:example.invalid".to_owned(),
            room_id: "!stale-gen:example.invalid".to_owned(),
            result: Ok(vec![sample_room_pack(
                "!stale-gen:example.invalid",
                "k1",
                "old",
            )]),
        })
        .await;

    // Mismatched session user id at current generation must also be dropped.
    handle
        .send(AccountMessage::ImagePacksRoomPacksCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 41,
            },
            generation: 1,
            user_id: "@bob:example.invalid".to_owned(),
            room_id: "!stale-user:example.invalid".to_owned(),
            result: Ok(vec![sample_room_pack(
                "!stale-user:example.invalid",
                "k2",
                "bob",
            )]),
        })
        .await;

    // Matching generation (1) and user id must be delivered.
    let expected_pack = sample_room_pack("!current:example.invalid", "k3", "wave");
    handle
        .send(AccountMessage::ImagePacksRoomPacksCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 42,
            },
            generation: 1,
            user_id: "@alice:example.invalid".to_owned(),
            room_id: "!current:example.invalid".to_owned(),
            result: Ok(vec![expected_pack.clone()]),
        })
        .await;

    let mut seen_rooms = Vec::new();
    let delivered = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                if let AppAction::ImagePackRoomUpdated { room_id, packs } = action {
                    seen_rooms.push(room_id.clone());
                    if room_id == "!current:example.invalid" {
                        return packs;
                    }
                }
            }
        }
    })
    .await
    .expect("current-generation room packs update in time");

    assert_eq!(seen_rooms, vec!["!current:example.invalid".to_owned()]);
    assert_eq!(delivered, vec![expected_pack]);

    // Matching failure completion emits ImagePacksOperationFailed.
    handle
        .send(AccountMessage::ImagePacksRoomPacksCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 43,
            },
            generation: 1,
            user_id: "@alice:example.invalid".to_owned(),
            room_id: "!failed:example.invalid".to_owned(),
            result: Err(ImagePacksFailureKind::Network),
        })
        .await;

    let mut seen_pack_events = Vec::new();
    let failed_kind = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match event_rx.recv().await.expect("event channel open") {
                CoreEvent::Account(AccountEvent::ImagePacksUpdated {
                    request_id,
                    account_pack,
                    room_packs,
                    ..
                }) => {
                    assert!(account_pack.is_none());
                    seen_pack_events.push((
                        request_id.sequence,
                        room_packs.keys().cloned().collect::<Vec<_>>(),
                    ));
                }
                CoreEvent::OperationFailed {
                    request_id,
                    failure: CoreFailure::ImagePacksOperationFailed { kind },
                } if request_id.sequence == 43 => return kind,
                _ => {}
            }
        }
    })
    .await
    .expect("failure event in time");

    assert_eq!(failed_kind, ImagePacksFailureKind::Network);
    assert_eq!(
        seen_pack_events,
        vec![(42, vec!["!current:example.invalid".to_owned()])]
    );

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn load_room_packs_uses_cached_room_state_without_remote_call() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;

    let client = server.client_builder().build().await;
    let cached_room_id = room_id!("!cached-packs:example.invalid");
    let raw_pack_event: Raw<AnySyncStateEvent> = serde_json::from_value(json!({
        "type": "m.image_pack",
        "state_key": "room-pack",
        "event_id": "$pack1:example.invalid",
        "sender": "@alice:example.invalid",
        "origin_server_ts": 1_000_u64,
        "content": {
            "pack": {
                "display_name": "Cached Room Pack",
                "usage": ["emoticon"]
            },
            "images": {
                "cached_wave": {
                    "url": "mxc://example.invalid/cached_wave",
                    "body": "Wave",
                    "usage": ["emoticon"]
                }
            }
        }
    }))
    .expect("valid raw state event");

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(cached_room_id).add_state_event(raw_pack_event),
        )
        .await;

    // Remote `/rooms/{roomId}/state` must NOT be called when local synced state
    // already holds image packs for the room.
    Mock::given(method("GET"))
        .and(path_regex("/rooms/.*/state$"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(server.server())
        .await;

    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: server.uri(),
            user_id: "@alice:example.invalid".to_owned(),
            device_id: "DEV1".to_owned(),
            authentication_method: SessionAuthenticationMethod::Password,
        },
    );

    let direct_packs = load_room_image_packs_with_timeout(
        &session,
        cached_room_id.as_str(),
        Duration::from_secs(5),
    )
    .await
    .expect("cached room packs load without remote fetch");
    assert_eq!(direct_packs.len(), 1);
    assert!(direct_packs[0].images.contains_key("cached_wave"));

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
                sequence: 50,
            },
            request: ImagePacksRequest::LoadRoomPacks {
                room_id: cached_room_id.to_string(),
            },
        }))
        .await;

    let packs = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                if let AppAction::ImagePackRoomUpdated { room_id, packs } = action
                    && room_id == cached_room_id.as_str()
                {
                    return packs;
                }
            }
        }
    })
    .await
    .expect("cached room packs action in time");

    assert_eq!(packs.len(), 1);
    assert!(packs[0].images.contains_key("cached_wave"));

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn load_room_packs_timeout_maps_to_network_failure_kind() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("/rooms/.*/state$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(250))
                .set_body_json(json!([])),
        )
        .mount(server.server())
        .await;

    let session = mock_session(&server).await;
    let err = load_room_image_packs_with_timeout(
        &session,
        "!slow-timeout:example.invalid",
        Duration::from_millis(40),
    )
    .await
    .expect_err("stalled room packs load must time out");
    assert_eq!(err, ImagePacksFailureKind::Network);
}

#[tokio::test]
async fn load_room_packs_runs_off_actor_without_stalling_and_dedupes_inflight_room() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("/rooms/.*/state$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_json(json!([])),
        )
        .expect(1)
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );

    // Issue two concurrent LoadRoomPacks for the same room: single-flight dedup
    // must collapse them to a single remote state request while coalescing both
    // request ids so each receives a terminal ImagePacksUpdated event.
    for seq in [60u64, 61u64] {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: seq,
                },
                request: ImagePacksRequest::LoadRoomPacks {
                    room_id: "!slow-dedup:example.invalid".to_owned(),
                },
            }))
            .await;
    }

    // Immediately issue another command; AccountActor must reply promptly
    // instead of waiting on the 300ms room-state request.
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 62,
            },
            request: ImagePacksRequest::DownloadThumbnail {
                mxc_uri: "https://not-mxc.invalid/bad".to_owned(),
            },
        }))
        .await;

    let mut saw_room_update = false;
    let prompt_reply = tokio::time::timeout(Duration::from_millis(200), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                match action {
                    AppAction::ImagePackThumbnailUpdated { mxc_uri, thumbnail }
                        if mxc_uri == "https://not-mxc.invalid/bad" =>
                    {
                        return thumbnail;
                    }
                    AppAction::ImagePackRoomUpdated { room_id, .. }
                        if room_id == "!slow-dedup:example.invalid" =>
                    {
                        saw_room_update = true;
                    }
                    _ => {}
                }
            }
        }
    })
    .await
    .expect("AccountActor must remain responsive while LoadRoomPacks is in flight");
    assert_eq!(
        prompt_reply,
        AvatarThumbnailState::Failed {
            request_id: 62,
            kind: AvatarThumbnailFailureKind::Unsupported,
        }
    );

    if !saw_room_update {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let actions = action_rx.recv().await.expect("action channel open");
                if actions.into_iter().any(|action| {
                    matches!(
                        action,
                        AppAction::ImagePackRoomUpdated { room_id, .. }
                            if room_id == "!slow-dedup:example.invalid"
                    )
                }) {
                    return;
                }
            }
        })
        .await
        .expect("offloaded LoadRoomPacks completion in time");
    }

    // Both the primary (60) and coalesced duplicate (61) request ids must settle
    // with terminal ImagePacksUpdated events.
    let mut settled_sequences = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while settled_sequences.len() < 2 {
            if let CoreEvent::Account(AccountEvent::ImagePacksUpdated { request_id, .. }) =
                event_rx.recv().await.expect("event channel open")
                && matches!(request_id.sequence, 60 | 61)
            {
                settled_sequences.push(request_id.sequence);
            }
        }
    })
    .await
    .expect("both primary and deduped LoadRoomPacks request ids settle");
    assert_eq!(settled_sequences, vec![60, 61]);

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn load_room_packs_session_mismatch_completion_drains_pending_queue() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    // Slow state responses for the 4 active rooms that fill all concurrency slots.
    Mock::given(method("GET"))
        .and(path_regex("/rooms/!slow-[0-9]+/state$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_json(json!([])),
        )
        .mount(server.server())
        .await;
    // Fast state response for the 5th queued room.
    Mock::given(method("GET"))
        .and(path_regex("/rooms/!queued-fast/state$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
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

    // Fill all IMAGE_PACKS_ROOM_LOAD_CONCURRENCY active slots.
    for idx in 0..IMAGE_PACKS_ROOM_LOAD_CONCURRENCY {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: 70 + idx as u64,
                },
                request: ImagePacksRequest::LoadRoomPacks {
                    room_id: format!("!slow-{idx}"),
                },
            }))
            .await;
    }

    // Queue one more room behind the saturated slots.
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 79,
            },
            request: ImagePacksRequest::LoadRoomPacks {
                room_id: "!queued-fast".to_owned(),
            },
        }))
        .await;

    // Deliver a current-generation (0) completion with a mismatched user id:
    // it must drop the stale payload AND still drain the queued room load.
    handle
        .send(AccountMessage::ImagePacksRoomPacksCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 70,
            },
            generation: 0,
            user_id: "@other:example.invalid".to_owned(),
            room_id: "!slow-0".to_owned(),
            result: Ok(Vec::new()),
        })
        .await;

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            if actions.into_iter().any(|action| {
                matches!(
                    action,
                    AppAction::ImagePackRoomUpdated { room_id, .. } if room_id == "!queued-fast"
                )
            }) {
                return;
            }
        }
    })
    .await
    .expect("session-mismatch completion must drain queued room-pack loads");

    shutdown_and_ack(&handle).await;
}

#[test]
fn image_packs_list_admission_enforces_concurrency_and_queue_bounds() {
    assert_eq!(
        image_packs_list_admission(0, 0),
        ImagePackThumbnailAdmission::SpawnNow
    );
    assert_eq!(
        image_packs_list_admission(IMAGE_PACKS_LIST_CONCURRENCY - 1, 0),
        ImagePackThumbnailAdmission::SpawnNow
    );
    assert_eq!(
        image_packs_list_admission(IMAGE_PACKS_LIST_CONCURRENCY, 0),
        ImagePackThumbnailAdmission::Queue
    );
    assert_eq!(
        image_packs_list_admission(
            IMAGE_PACKS_LIST_CONCURRENCY,
            IMAGE_PACKS_LIST_QUEUE_CAPACITY - 1
        ),
        ImagePackThumbnailAdmission::Queue
    );
    assert_eq!(
        image_packs_list_admission(
            IMAGE_PACKS_LIST_CONCURRENCY,
            IMAGE_PACKS_LIST_QUEUE_CAPACITY
        ),
        ImagePackThumbnailAdmission::RejectCapacity
    );
}

#[tokio::test]
async fn list_image_packs_rejects_requests_beyond_active_and_queue_capacity() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("account_data/im\\.ponies\\.user_emotes$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_json(json!({})),
        )
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );

    let overflow_seq = (IMAGE_PACKS_LIST_CONCURRENCY + IMAGE_PACKS_LIST_QUEUE_CAPACITY + 1) as u64;
    for seq in 1..=overflow_seq {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: seq,
                },
                request: ImagePacksRequest::List { room_id: None },
            }))
            .await;
    }

    let action_failure = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                if let AppAction::ImagePacksLoadFailed {
                    request_id,
                    failure_kind,
                } = action
                    && request_id == overflow_seq
                {
                    return failure_kind;
                }
            }
        }
    })
    .await
    .expect("overflow List request must emit ImagePacksLoadFailed promptly");
    assert_eq!(action_failure, ImagePacksFailureKind::Network);

    let event_failure = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::ImagePacksOperationFailed { kind },
            } = event_rx.recv().await.expect("event channel open")
                && request_id.sequence == overflow_seq
            {
                return kind;
            }
        }
    })
    .await
    .expect("overflow List request must emit OperationFailed promptly");
    assert_eq!(event_failure, ImagePacksFailureKind::Network);

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn download_image_pack_thumbnail_shares_single_deadline_and_skips_fallback_after_timeout() {
    // 1. After a thumbnail timeout, do NOT fall back to the full-file endpoint.
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    let session = mock_session(&server).await;

    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/thumb_timeout",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(250))
                .set_body_bytes(b"late-thumb".to_vec()),
        )
        .expect(1)
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/download/example.invalid/thumb_timeout",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"unexpected-full".to_vec()))
        .expect(0)
        .mount(server.server())
        .await;

    let err = download_image_pack_thumbnail_bytes(
        &session,
        "mxc://example.invalid/thumb_timeout",
        1024,
        Duration::from_millis(50),
    )
    .await
    .expect_err("thumbnail timeout must fail without full-file fallback");
    assert_eq!(err, AvatarThumbnailFailureKind::Network);

    // 2. Single deadline is shared across supported_versions(), thumbnail fetch,
    //    and full-file fallback (sequential steps exceeding the total budget fail
    //    within the shared deadline instead of getting a fresh timeout each).
    let slow_server = MatrixMockServer::new().await;
    Mock::given(method("GET"))
        .and(path("/_matrix/client/versions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(60))
                .set_body_json(json!({ "versions": ["v1.11"] })),
        )
        .mount(slow_server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/thumbnail/example.invalid/shared_budget",
        ))
        .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_millis(40)))
        .mount(slow_server.server())
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/_matrix/client/v1/media/download/example.invalid/shared_budget",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(80))
                .set_body_bytes(b"too-late-full".to_vec()),
        )
        .mount(slow_server.server())
        .await;

    let slow_session = mock_session(&slow_server).await;
    let started = Instant::now();
    let err = download_image_pack_thumbnail_bytes(
        &slow_session,
        "mxc://example.invalid/shared_budget",
        1024,
        Duration::from_millis(120),
    )
    .await
    .expect_err("shared deadline must expire across versions + thumbnail + fallback");
    assert_eq!(err, AvatarThumbnailFailureKind::Network);
    assert!(
        started.elapsed() < Duration::from_millis(220),
        "elapsed {:?} should stay near the single 120ms deadline rather than multiplying per step",
        started.elapsed()
    );
}

#[tokio::test]
async fn list_image_packs_settles_promptly_when_search_crawler_is_paused() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("account_data/im\\.ponies\\.user_emotes$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "pack": { "display_name": "Paused Pack" },
            "images": {}
        })))
        .expect(1)
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    let session_info = session.info.clone();
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );
    // Pausing background search crawling must not block user-triggered
    // ImagePacksRequest::List refreshes.
    handle.set_search_crawler_speed(SearchCrawlerSpeed::Paused);

    let mut state = AppState {
        session: SessionState::Ready(session_info),
        ..AppState::default()
    };
    reduce(
        &mut state,
        AppAction::ImagePacksLoadRequested { request_id: 91 },
    );
    assert_eq!(
        state.image_packs.load,
        ImagePacksLoadState::Loading { request_id: 91 }
    );

    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 91,
            },
            request: ImagePacksRequest::List { room_id: None },
        }))
        .await;

    let settled_action = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            for action in actions {
                if matches!(
                    &action,
                    AppAction::ImagePacksLoaded { request_id: 91, .. }
                        | AppAction::ImagePacksLoadFailed { request_id: 91, .. }
                ) {
                    return action;
                }
            }
        }
    })
    .await
    .expect("List must settle promptly even while SearchCrawlerSpeed::Paused is active");

    assert!(
        matches!(
            &settled_action,
            AppAction::ImagePacksLoaded {
                request_id: 91,
                account_pack: Some(pack),
                ..
            } if pack.pack.display_name.as_deref() == Some("Paused Pack")
        ),
        "expected ImagePacksLoaded for paused-crawler List, got {settled_action:?}"
    );
    reduce(&mut state, settled_action);
    assert_eq!(state.image_packs.load, ImagePacksLoadState::Loaded);

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Account(AccountEvent::ImagePacksUpdated { request_id, .. }) =
                event_rx.recv().await.expect("event channel open")
                && request_id.sequence == 91
            {
                return;
            }
        }
    })
    .await
    .expect("List must emit terminal ImagePacksUpdated while SearchCrawlerSpeed::Paused is active");

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn load_room_packs_coalesced_waiters_all_settle_on_error() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("/rooms/!err-dedup:example\\.invalid/state$"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_delay(Duration::from_millis(200))
                .set_body_json(json!({
                    "errcode": "M_FORBIDDEN",
                    "error": "forbidden"
                })),
        )
        .expect(1)
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, _action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );

    for seq in [100u64, 101u64] {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: seq,
                },
                request: ImagePacksRequest::LoadRoomPacks {
                    room_id: "!err-dedup:example.invalid".to_owned(),
                },
            }))
            .await;
    }

    let mut settled_failures = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while settled_failures.len() < 2 {
            if let CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::ImagePacksOperationFailed { kind },
            } = event_rx.recv().await.expect("event channel open")
                && matches!(request_id.sequence, 100 | 101)
            {
                settled_failures.push((request_id.sequence, kind));
            }
        }
    })
    .await
    .expect("both primary and coalesced LoadRoomPacks waiters must receive error settlement");
    assert_eq!(
        settled_failures,
        vec![
            (100, ImagePacksFailureKind::Forbidden),
            (101, ImagePacksFailureKind::Forbidden),
        ]
    );

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn load_room_packs_coalesced_waiters_all_settle_on_missing_session_drain() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("/rooms/!slow-miss-[0-9]+/state$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_json(json!([])),
        )
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, _action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );

    // Fill all active slots so the next room queues in `room_packs_pending`.
    for idx in 0..IMAGE_PACKS_ROOM_LOAD_CONCURRENCY {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: 105 + idx as u64,
                },
                request: ImagePacksRequest::LoadRoomPacks {
                    room_id: format!("!slow-miss-{idx}"),
                },
            }))
            .await;
    }

    // Queue a room with two coalesced waiters behind the saturated slots.
    for seq in [110u64, 111u64] {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: seq,
                },
                request: ImagePacksRequest::LoadRoomPacks {
                    room_id: "!queued-missing-session".to_owned(),
                },
            }))
            .await;
    }

    // Clear the session without bumping generation, then trigger a completion
    // so `start_pending_room_pack_loads` drains `!queued-missing-session` into
    // `spawn_load_room_packs`'s missing-session branch.
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    handle
        .send(AccountMessage::ClearSessionForTesting {
            acknowledged: ack_tx,
        })
        .await;
    ack_rx.await.expect("session cleared for test");

    handle
        .send(AccountMessage::ImagePacksRoomPacksCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 105,
            },
            generation: 0,
            user_id: "@alice:example.invalid".to_owned(),
            room_id: "!slow-miss-0".to_owned(),
            result: Ok(Vec::new()),
        })
        .await;

    let mut settled_sequences = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), async {
        while settled_sequences.len() < 2 {
            if let CoreEvent::OperationFailed {
                request_id,
                failure: CoreFailure::SessionRequired,
            } = event_rx.recv().await.expect("event channel open")
                && matches!(request_id.sequence, 110 | 111)
            {
                settled_sequences.push(request_id.sequence);
            }
        }
    })
    .await
    .expect(
        "all coalesced waiters must receive SessionRequired when session disappears before spawn",
    );
    assert_eq!(settled_sequences, vec![110, 111]);

    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn list_image_packs_session_mismatch_completion_drains_pending_queue() {
    let server = MatrixMockServer::new().await;
    server.mock_versions().ok().mount().await;
    Mock::given(method("GET"))
        .and(path_regex("account_data/im\\.ponies\\.user_emotes$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/rooms/!slow-list-[0-9]+/state$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_json(json!([])),
        )
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/rooms/!queued-list-fast/state$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(server.server())
        .await;

    let data_dir = tempdir().expect("tempdir");
    let (handle, mut action_rx, mut event_rx) =
        spawn_actor_with_dirs(data_dir.path(), data_dir.path());
    let session = mock_session(&server).await;
    assert!(
        handle
            .install_residency_test_session(Arc::new(session))
            .await
    );

    // Fill all IMAGE_PACKS_LIST_CONCURRENCY active slots.
    for idx in 0..IMAGE_PACKS_LIST_CONCURRENCY {
        handle
            .send(AccountMessage::Command(AccountCommand::ImagePacks {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(1),
                    sequence: 120 + idx as u64,
                },
                request: ImagePacksRequest::List {
                    room_id: Some(format!("!slow-list-{idx}")),
                },
            }))
            .await;
    }

    // Queue a fast room-scoped List refresh behind the saturated slots.
    handle
        .send(AccountMessage::Command(AccountCommand::ImagePacks {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 129,
            },
            request: ImagePacksRequest::List {
                room_id: Some("!queued-list-fast".to_owned()),
            },
        }))
        .await;

    // Deliver a current-generation (0) List completion with a mismatched user
    // id: it must drop the stale payload AND drain `list_pending`.
    handle
        .send(AccountMessage::ImagePacksListCompleted {
            request_id: RequestId {
                connection_id: RuntimeConnectionId(1),
                sequence: 120,
            },
            generation: 0,
            user_id: "@other:example.invalid".to_owned(),
            result: Ok((None, BTreeMap::new())),
        })
        .await;

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let actions = action_rx.recv().await.expect("action channel open");
            if actions.into_iter().any(|action| {
                matches!(
                    action,
                    AppAction::ImagePacksLoaded {
                        request_id: 129,
                        ..
                    }
                )
            }) {
                return;
            }
        }
    })
    .await
    .expect("session-mismatch List completion must drain list_pending");

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let CoreEvent::Account(AccountEvent::ImagePacksUpdated { request_id, .. }) =
                event_rx.recv().await.expect("event channel open")
                && request_id.sequence == 129
            {
                return;
            }
        }
    })
    .await
    .expect("drained List request must emit terminal ImagePacksUpdated");

    shutdown_and_ack(&handle).await;
}

#[test]
fn build_media_url_preserves_homeserver_path_prefix() {
    for base in ["https://example.org/matrix", "https://example.org/matrix/"] {
        let homeserver = url::Url::parse(base).expect("valid base url");
        let file = build_media_url(&homeserver, true, "media.example.org", "abc123", None)
            .expect("file url");
        assert_eq!(
            file.as_str(),
            "https://example.org/matrix/_matrix/client/v1/media/download/media.example.org/abc123"
        );
        let thumb = build_media_url(&homeserver, false, "media.example.org", "abc123", Some(256))
            .expect("thumbnail url");
        assert_eq!(
            thumb.as_str(),
            "https://example.org/matrix/_matrix/media/v3/thumbnail/media.example.org/abc123?width=256&height=256&method=scale"
        );
    }

    for base in ["https://example.org", "https://example.org/"] {
        let homeserver = url::Url::parse(base).expect("valid base url");
        let file = build_media_url(&homeserver, true, "media.example.org", "abc123", None)
            .expect("file url");
        assert_eq!(
            file.as_str(),
            "https://example.org/_matrix/client/v1/media/download/media.example.org/abc123"
        );
        let thumb = build_media_url(&homeserver, false, "media.example.org", "abc123", Some(256))
            .expect("thumbnail url");
        assert_eq!(
            thumb.as_str(),
            "https://example.org/_matrix/media/v3/thumbnail/media.example.org/abc123?width=256&height=256&method=scale"
        );
    }
}
