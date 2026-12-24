//! Headless size-bound tests for attachment downloads (#2667).
//!
//! Uses a real local TCP HTTP server so we can send:
//! - an oversized `Content-Length` header,
//! - a chunked response with no `Content-Length` that streams indefinitely,
//! - a response sending more bytes than the event declared (and no `Content-Length`),
//! - a stalled response that never ends,
//! - valid and tampered encrypted attachments.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use koushi_protocol::command::MediaDownloadSelection;
use koushi_protocol::failure::TimelineFailureKind;
use koushi_sdk::MatrixClientSession;
use koushi_state::{AvatarThumbnailFailureKind, SessionAuthenticationMethod, SessionInfo};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use matrix_sdk::ruma::{OwnedDeviceId, OwnedMxcUri, UserId};
use matrix_sdk::{AuthSession, SessionMeta, SessionTokens};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::{MediaDownloadOutcome, PrivateMediaEntry, TimelineActor, media_request_for_download};

#[derive(Clone)]
enum ServerBehavior {
    /// Advertises `declared_len` in `Content-Length` and tries to stream until the
    /// peer closes or `declared_len` bytes are written.
    OversizedContentLength { declared_len: u64 },
    /// Uses `Transfer-Encoding: chunked` (no `Content-Length`) and writes chunks
    /// forever until the peer closes the socket.
    InfiniteChunked { chunk_size: usize },
    /// Uses HTTP/1.0 close-delimited body (no `Content-Length`) of `total_bytes`.
    CloseDelimited { total_bytes: usize },
    /// Sends 200 headers + a small prefix, then holds the socket open forever.
    Stalled,
    /// Sends `bytes` with an exact `Content-Length`.
    ExactBytes(Vec<u8>),
}

struct LocalMediaServer {
    base_url: String,
    bytes_written: Arc<AtomicU64>,
    media_requests: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl LocalMediaServer {
    async fn start(behavior: ServerBehavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test server");
        let addr = listener.local_addr().expect("local addr");
        let bytes_written = Arc::new(AtomicU64::new(0));
        let media_requests = Arc::new(AtomicUsize::new(0));

        let written_clone = Arc::clone(&bytes_written);
        let requests_clone = Arc::clone(&media_requests);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let behavior = behavior.clone();
                let written = Arc::clone(&written_clone);
                let requests = Arc::clone(&requests_clone);
                tokio::spawn(async move {
                    let mut req_buf = vec![0u8; 4096];
                    let Ok(n) = socket.read(&mut req_buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

                    if path.starts_with("/_matrix/client/versions") {
                        let body = br#"{"versions":["v1.11"]}"#;
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    if !path.starts_with("/_matrix/client/v1/media/")
                        && !path.starts_with("/_matrix/media/v3/")
                    {
                        let body = b"{}";
                        let header = format!(
                            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    requests.fetch_add(1, Ordering::SeqCst);
                    match behavior {
                        ServerBehavior::OversizedContentLength { declared_len } => {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {declared_len}\r\nConnection: close\r\n\r\n"
                            );
                            if socket.write_all(header.as_bytes()).await.is_err() {
                                return;
                            }
                            let chunk = vec![b'A'; 32 * 1024];
                            let mut sent = 0u64;
                            while sent < declared_len {
                                let remaining = (declared_len - sent) as usize;
                                let to_send = remaining.min(chunk.len());
                                if socket.write_all(&chunk[..to_send]).await.is_err() {
                                    break;
                                }
                                sent += to_send as u64;
                                written.fetch_add(to_send as u64, Ordering::SeqCst);
                                tokio::task::yield_now().await;
                            }
                        }
                        ServerBehavior::InfiniteChunked { chunk_size } => {
                            let header = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                            if socket.write_all(header.as_bytes()).await.is_err() {
                                return;
                            }
                            let chunk = vec![b'B'; chunk_size];
                            let chunk_prefix = format!("{chunk_size:x}\r\n");
                            let mut chunks_sent = 0usize;
                            loop {
                                if socket.write_all(chunk_prefix.as_bytes()).await.is_err() {
                                    break;
                                }
                                if socket.write_all(&chunk).await.is_err() {
                                    break;
                                }
                                if socket.write_all(b"\r\n").await.is_err() {
                                    break;
                                }
                                written.fetch_add(chunk_size as u64, Ordering::SeqCst);
                                chunks_sent += 1;
                                // Pace slightly so loopback TCP kernel send/recv buffers
                                // do not race tens of MiB ahead of the reader closing.
                                if chunks_sent.is_multiple_of(8) {
                                    tokio::time::sleep(Duration::from_millis(1)).await;
                                } else {
                                    tokio::task::yield_now().await;
                                }
                            }
                        }
                        ServerBehavior::CloseDelimited { total_bytes } => {
                            let header =
                                "HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\n\r\n";
                            if socket.write_all(header.as_bytes()).await.is_err() {
                                return;
                            }
                            let chunk = vec![b'C'; 32 * 1024];
                            let mut sent = 0usize;
                            while sent < total_bytes {
                                let to_send = (total_bytes - sent).min(chunk.len());
                                if socket.write_all(&chunk[..to_send]).await.is_err() {
                                    break;
                                }
                                sent += to_send;
                                written.fetch_add(to_send as u64, Ordering::SeqCst);
                                tokio::task::yield_now().await;
                            }
                            let _ = socket.shutdown().await;
                        }
                        ServerBehavior::Stalled => {
                            let header = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n0123456789abcdef\r\n";
                            let _ = socket.write_all(header.as_bytes()).await;
                            written.fetch_add(16, Ordering::SeqCst);
                            // Never end: keep the connection open until client drops it.
                            let mut sink = [0u8; 64];
                            let _ = socket.read(&mut sink).await;
                        }
                        ServerBehavior::ExactBytes(bytes) => {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                bytes.len()
                            );
                            if socket.write_all(header.as_bytes()).await.is_err() {
                                return;
                            }
                            if socket.write_all(&bytes).await.is_ok() {
                                written.fetch_add(bytes.len() as u64, Ordering::SeqCst);
                            }
                            let _ = socket.shutdown().await;
                        }
                    }
                });
            }
        });

        Self {
            base_url: format!("http://{addr}"),
            bytes_written,
            media_requests,
            task,
        }
    }

    fn bytes_written(&self) -> u64 {
        self.bytes_written.load(Ordering::SeqCst)
    }

    fn media_requests(&self) -> usize {
        self.media_requests.load(Ordering::SeqCst)
    }
}

impl Drop for LocalMediaServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn local_session(base_url: &str) -> Arc<MatrixClientSession> {
    let client = matrix_sdk::Client::builder()
        .homeserver_url(base_url)
        .build()
        .await
        .expect("build test client");
    let user_id = UserId::parse("@alice:example.invalid").expect("user id");
    let device_id = OwnedDeviceId::from("DEV1");
    client
        .restore_session(AuthSession::Matrix(MatrixSession {
            meta: SessionMeta {
                user_id: user_id.clone(),
                device_id: device_id.clone(),
            },
            tokens: SessionTokens {
                access_token: "test-token".to_owned(), // secret-scan: allow (synthetic test credential)
                refresh_token: None,
            },
        }))
        .await
        .expect("restore synthetic session");
    Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: base_url.to_owned(),
            user_id: user_id.to_string(),
            device_id: device_id.to_string(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    ))
}

fn plain_media_entry(mxc: &str, declared_size: u64) -> PrivateMediaEntry {
    PrivateMediaEntry {
        source: MediaSource::Plain(OwnedMxcUri::from(mxc)),
        thumbnail_source: None,
        mimetype: Some("application/octet-stream".to_owned()),
        size: declared_size,
        width: None,
        height: None,
        thumbnail_mimetype: Some("image/jpeg".to_owned()),
        thumbnail_width: None,
        thumbnail_height: None,
    }
}

fn collect_files(root: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(collect_files(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn assert_no_files_left(data_dir: &Path) {
    let leftover = collect_files(&data_dir.join("media-downloads"));
    assert!(
        leftover.is_empty(),
        "no destination or .part staging files may remain after failure, found: {leftover:?}"
    );
}

#[tokio::test]
async fn oversized_content_length_fails_with_too_large_and_leaves_no_partial_file() {
    let server = LocalMediaServer::start(ServerBehavior::OversizedContentLength {
        declared_len: 300 * 1024 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = plain_media_entry("mxc://example.invalid/huge-file", 128);
    let selection = MediaDownloadSelection::File;
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        TimelineActor::download_media_for(
            session,
            Some(data_dir.path().to_path_buf()),
            "!room:example.invalid".to_owned(),
            "$huge:example.invalid".to_owned(),
            entry,
            &selection,
            request,
        ),
    )
    .await
    .expect("download must abort promptly on oversized Content-Length");

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge)
        ),
        "expected TooLarge failure kind"
    );
    assert!(
        server.bytes_written() < 16 * 1024 * 1024,
        "client must stop before consuming the 300 MiB body (server wrote {} bytes)",
        server.bytes_written()
    );
    assert_no_files_left(data_dir.path());
}

#[tokio::test]
async fn infinite_chunked_thumbnail_stops_mid_stream_with_too_large_and_leaves_no_partial_file() {
    let server = LocalMediaServer::start(ServerBehavior::InfiniteChunked {
        chunk_size: 32 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    // Event lies and claims only 64 bytes, server omits Content-Length and streams forever.
    let entry = plain_media_entry("mxc://example.invalid/infinite-thumb", 64);
    let selection = MediaDownloadSelection::Thumbnail {
        width: 480,
        height: 360,
    };
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        TimelineActor::download_media_for(
            session,
            Some(data_dir.path().to_path_buf()),
            "!room:example.invalid".to_owned(),
            "$inf:example.invalid".to_owned(),
            entry,
            &selection,
            request,
        ),
    )
    .await
    .expect("chunked infinite stream must stop promptly once thumbnail limit is exceeded");

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge)
        ),
        "expected TooLarge failure kind"
    );
    // Thumbnail limit is 4 MiB; allow modest socket-buffer slack on loopback.
    assert!(
        server.bytes_written() < 16 * 1024 * 1024,
        "streaming download must stop near the limit (server wrote {} bytes)",
        server.bytes_written()
    );
    assert_no_files_left(data_dir.path());
}

#[tokio::test]
async fn close_delimited_response_exceeding_stated_size_and_limit_is_rejected() {
    // 4 MiB + 64 KiB exceeds the 4 MiB thumbnail cap even though event claims 64 bytes
    // and server sends no Content-Length.
    let server = LocalMediaServer::start(ServerBehavior::CloseDelimited {
        total_bytes: 4 * 1024 * 1024 + 64 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = plain_media_entry("mxc://example.invalid/over-stated", 64);
    let selection = MediaDownloadSelection::Thumbnail {
        width: 320,
        height: 240,
    };
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        TimelineActor::download_media_for(
            session,
            Some(data_dir.path().to_path_buf()),
            "!room:example.invalid".to_owned(),
            "$over:example.invalid".to_owned(),
            entry,
            &selection,
            request,
        ),
    )
    .await
    .expect("over-limit close-delimited response must finish promptly");

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge)
        ),
        "expected TooLarge failure kind"
    );
    assert_no_files_left(data_dir.path());
}

#[tokio::test]
async fn avatar_download_rejects_oversized_stream_with_too_large() {
    let _cache_guard = crate::renderable_thumbnail::test_cache_lock_async().await;
    let server = LocalMediaServer::start(ServerBehavior::InfiniteChunked {
        chunk_size: 64 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;

    let result = tokio::time::timeout(
        Duration::from_secs(5),
        crate::account::download_avatar_thumbnail(&session, "mxc://example.invalid/huge-avatar"),
    )
    .await
    .expect("oversized avatar stream must stop promptly");

    assert_eq!(result, Err(AvatarThumbnailFailureKind::TooLarge));
    assert!(
        server.bytes_written() < 32 * 1024 * 1024,
        "avatar stream must abort near limit (server wrote {} bytes)",
        server.bytes_written()
    );
}

#[tokio::test]
async fn link_preview_image_rejects_oversized_stream_with_too_large() {
    let _cache_guard = crate::renderable_thumbnail::test_cache_lock_async().await;
    let server = LocalMediaServer::start(ServerBehavior::InfiniteChunked {
        chunk_size: 64 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;
    let uri = OwnedMxcUri::from("mxc://example.invalid/huge-preview");

    let result = tokio::time::timeout(
        Duration::from_secs(5),
        crate::link_preview::download_preview_image(&session, &uri, "https://example.invalid/page"),
    )
    .await
    .expect("oversized preview image stream must stop promptly");

    assert_eq!(
        result,
        Err(crate::link_preview::PreviewImageDownloadError::TooLarge)
    );
    assert!(
        server.bytes_written() < 32 * 1024 * 1024,
        "preview image stream must abort near limit (server wrote {} bytes)",
        server.bytes_written()
    );
}

#[tokio::test]
async fn link_preview_metadata_rejects_oversized_response_with_too_large() {
    let server = LocalMediaServer::start(ServerBehavior::InfiniteChunked {
        chunk_size: 64 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;

    let result = tokio::time::timeout(
        Duration::from_secs(5),
        crate::link_preview::fetch_link_preview(&session, "https://example.invalid/page"),
    )
    .await
    .expect("oversized preview metadata stream must stop promptly");

    assert_eq!(
        result,
        Err(crate::link_preview::LinkPreviewFetchError::TooLarge)
    );
    assert!(
        server.bytes_written() < 16 * 1024 * 1024,
        "preview metadata stream must abort near limit (server wrote {} bytes)",
        server.bytes_written()
    );
}

#[tokio::test]
async fn history_export_fetcher_rejects_oversized_content_length_as_too_large() {
    use crate::room_history_export::attachments::{AttachmentFetcher, FetchError};

    let server = LocalMediaServer::start(ServerBehavior::OversizedContentLength {
        declared_len: 300 * 1024 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;
    let fetcher = crate::room_history_export::SdkAttachmentFetcher::new(
        session.client(),
        crate::account_work::AccountWorkScheduler::default(),
    );
    let source = MediaSource::Plain(OwnedMxcUri::from("mxc://example.invalid/export-huge"));

    let result = tokio::time::timeout(Duration::from_secs(5), fetcher.fetch(&source))
        .await
        .expect("oversized export download must abort promptly");

    assert_eq!(result, Err(FetchError::TooLarge));
    assert_eq!(server.media_requests(), 1);
}

fn encrypt_for_test(plaintext: &[u8], mxc_uri: &str) -> (Vec<u8>, Box<EncryptedFile>) {
    use std::io::Read;
    let mut cursor = std::io::Cursor::new(plaintext);
    let mut encryptor = matrix_sdk_base::crypto::AttachmentEncryptor::new(&mut cursor);
    let mut ciphertext = Vec::new();
    encryptor
        .read_to_end(&mut ciphertext)
        .expect("encrypt attachment");
    let info = encryptor.finish();
    let mut value = serde_json::to_value(info).expect("serialize encryption info");
    value.as_object_mut().expect("object").insert(
        "url".to_owned(),
        serde_json::Value::String(mxc_uri.to_owned()),
    );
    let encrypted_file: EncryptedFile =
        serde_json::from_value(value).expect("deserialize encrypted file");
    (ciphertext, Box::new(encrypted_file))
}

#[tokio::test]
async fn encrypted_attachment_below_limit_verifies_hash_and_publishes_and_tampered_is_rejected() {
    let plaintext = b"secret attachment payload under the size limit";
    let (ciphertext, encrypted_file) = encrypt_for_test(plaintext, "mxc://example.invalid/enc-ok");

    // 1. Valid encrypted file succeeds and leaves no .part files.
    let server = LocalMediaServer::start(ServerBehavior::ExactBytes(ciphertext.clone())).await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = PrivateMediaEntry {
        source: MediaSource::Encrypted(encrypted_file.clone()),
        thumbnail_source: None,
        mimetype: Some("text/plain".to_owned()),
        size: plaintext.len() as u64,
        width: None,
        height: None,
        thumbnail_mimetype: None,
        thumbnail_width: None,
        thumbnail_height: None,
    };
    let selection = MediaDownloadSelection::File;
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = TimelineActor::download_media_for(
        session,
        Some(data_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$enc-ok:example.invalid".to_owned(),
        entry.clone(),
        &selection,
        request.clone(),
    )
    .await;

    let MediaDownloadOutcome::Ready(ready) = outcome else {
        panic!("valid encrypted attachment must succeed");
    };
    assert_eq!(
        std::fs::read(&ready.path).expect("read decrypted cache file"),
        plaintext
    );
    let staging_leftover: Vec<_> = collect_files(&data_dir.path().join("media-downloads"))
        .into_iter()
        .filter(|path| path.to_string_lossy().ends_with(".part"))
        .collect();
    assert!(
        staging_leftover.is_empty(),
        "no .part files may remain after encrypted publish: {staging_leftover:?}"
    );

    // 2. Tampered ciphertext (hash mismatch) is rejected and leaves no file behind.
    let mut tampered = ciphertext;
    tampered[0] ^= 0xff;
    let bad_server = LocalMediaServer::start(ServerBehavior::ExactBytes(tampered)).await;
    let bad_session = local_session(&bad_server.base_url).await;
    let bad_dir = tempfile::tempdir().expect("bad data dir");
    let outcome = TimelineActor::download_media_for(
        bad_session,
        Some(bad_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$enc-bad:example.invalid".to_owned(),
        entry,
        &selection,
        request,
    )
    .await;

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::Sdk)
        ),
        "tampered encrypted attachment must be rejected before publication"
    );
    assert_no_files_left(bad_dir.path());
}

#[tokio::test]
async fn stalled_never_ending_server_times_out_and_leaves_no_partial_file() {
    let server = LocalMediaServer::start(ServerBehavior::Stalled).await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = plain_media_entry("mxc://example.invalid/stalled", 128);
    let selection = MediaDownloadSelection::File;
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = TimelineActor::download_media_for_with_limits(
        session,
        Some(data_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$stalled:example.invalid".to_owned(),
        entry,
        &selection,
        request,
        1024 * 1024,
        Duration::from_millis(150),
    )
    .await;

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::Timeout)
        ),
        "stalled server must time out"
    );
    assert_no_files_left(data_dir.path());
}

#[tokio::test]
async fn exact_boundary_at_limit_succeeds_and_one_byte_over_fails_with_too_large() {
    let limit = 4096u64;

    // Exactly at the limit succeeds.
    let at_limit = vec![0x42u8; limit as usize];
    let ok_server = LocalMediaServer::start(ServerBehavior::ExactBytes(at_limit.clone())).await;
    let ok_session = local_session(&ok_server.base_url).await;
    let ok_dir = tempfile::tempdir().expect("ok data dir");
    let entry = plain_media_entry("mxc://example.invalid/at-limit", limit);
    let selection = MediaDownloadSelection::File;
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = TimelineActor::download_media_for_with_limits(
        ok_session,
        Some(ok_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$at-limit:example.invalid".to_owned(),
        entry.clone(),
        &selection,
        request.clone(),
        limit,
        Duration::from_secs(5),
    )
    .await;

    let MediaDownloadOutcome::Ready(ready) = outcome else {
        panic!("file exactly at limit must succeed");
    };
    assert_eq!(ready.byte_count, limit);
    assert_eq!(
        std::fs::read(&ready.path).expect("read cached file"),
        at_limit
    );

    // One byte over the limit fails with TooLarge and leaves no file behind.
    let over_server = LocalMediaServer::start(ServerBehavior::CloseDelimited {
        total_bytes: (limit + 1) as usize,
    })
    .await;
    let over_session = local_session(&over_server.base_url).await;
    let over_dir = tempfile::tempdir().expect("over data dir");

    let outcome = TimelineActor::download_media_for_with_limits(
        over_session,
        Some(over_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$over-limit:example.invalid".to_owned(),
        entry,
        &selection,
        request,
        limit,
        Duration::from_secs(5),
    )
    .await;

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge)
        ),
        "file one byte over limit must fail with TooLarge"
    );
    assert_no_files_left(over_dir.path());
}

#[tokio::test]
async fn oversized_encrypted_stream_aborts_mid_stream_and_leaves_no_partial_file() {
    let (_, encrypted_file) = encrypt_for_test(b"small", "mxc://example.invalid/enc-inf");
    let server = LocalMediaServer::start(ServerBehavior::InfiniteChunked {
        chunk_size: 16 * 1024,
    })
    .await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = PrivateMediaEntry {
        source: MediaSource::Encrypted(encrypted_file),
        thumbnail_source: None,
        mimetype: Some("application/octet-stream".to_owned()),
        size: 5,
        width: None,
        height: None,
        thumbnail_mimetype: None,
        thumbnail_width: None,
        thumbnail_height: None,
    };
    let selection = MediaDownloadSelection::File;
    let request = media_request_for_download(&entry, &selection).expect("request");

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        TimelineActor::download_media_for_with_limits(
            session,
            Some(data_dir.path().to_path_buf()),
            "!room:example.invalid".to_owned(),
            "$enc-inf:example.invalid".to_owned(),
            entry,
            &selection,
            request,
            64 * 1024,
            Duration::from_secs(5),
        ),
    )
    .await
    .expect("oversized encrypted stream must stop promptly");

    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge)
        ),
        "oversized encrypted stream must fail with TooLarge"
    );
    assert!(
        server.bytes_written() < 4 * 1024 * 1024,
        "encrypted download must abort early (server wrote {} bytes)",
        server.bytes_written()
    );
    assert_no_files_left(data_dir.path());
}

#[tokio::test]
async fn cached_entry_exceeding_purpose_limit_is_rejected_with_too_large() {
    let payload = vec![0x55u8; 4096];
    let server = LocalMediaServer::start(ServerBehavior::ExactBytes(payload.clone())).await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let entry = plain_media_entry("mxc://example.invalid/cached-entry", payload.len() as u64);
    let selection = MediaDownloadSelection::File;
    let request = media_request_for_download(&entry, &selection).expect("request");

    // Populate the cache with a limit that admits the 4096-byte entry.
    let populated = TimelineActor::download_media_for_with_limits(
        Arc::clone(&session),
        Some(data_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$cached:example.invalid".to_owned(),
        entry.clone(),
        &selection,
        request.clone(),
        4096,
        Duration::from_secs(5),
    )
    .await;
    assert!(matches!(populated, MediaDownloadOutcome::Ready(_)));
    assert_eq!(server.media_requests(), 1);

    // A caller with a stricter purpose limit must not receive the oversized
    // cached entry and must fail with TooLarge without re-fetching.
    let outcome = TimelineActor::download_media_for_with_limits(
        session,
        Some(data_dir.path().to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$cached:example.invalid".to_owned(),
        entry,
        &selection,
        request,
        2048,
        Duration::from_secs(5),
    )
    .await;
    assert!(
        matches!(
            outcome,
            MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge)
        ),
        "cached entry above current purpose limit must fail with TooLarge"
    );
    assert_eq!(server.media_requests(), 1);
}

#[tokio::test]
async fn reply_quote_cached_original_respects_thumbnail_size_boundary() {
    use crate::media_download::MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES;

    let data_dir = tempfile::tempdir().expect("data dir");
    let room_id = "!room:example.invalid";
    let event_id = "$quote-boundary:example.invalid";
    let room_hash = super::sanitize_matrix_id_for_path(room_id);
    let event_hash = super::sanitize_matrix_id_for_path(event_id);
    let (source_ref, path) = super::managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &event_hash,
        &MediaDownloadSelection::File,
    )
    .expect("cache entry");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("cache dir");

    let mut entry = plain_media_entry(
        "mxc://example.invalid/quote-boundary",
        MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES,
    );
    entry.mimetype = Some("image/png".to_owned());
    entry.width = Some(1024);
    entry.height = Some(768);

    // Exactly at the 4 MiB thumbnail cap: cached original is accepted.
    let mut at_limit = vec![0u8; MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES as usize];
    at_limit[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    std::fs::write(&path, &at_limit).expect("write at-limit cached original");

    let ready =
        super::reply_quote_thumbnail_from_cached_file(&entry, data_dir.path(), room_id, event_id)
            .await
            .expect("cached original exactly at 4 MiB cap must be reused");
    assert_eq!(ready.source_ref, source_ref);
    assert_eq!(ready.byte_count, MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES);

    // One byte over the 4 MiB thumbnail cap: treated as a cache miss so the
    // caller falls back to the bounded thumbnail fetch path.
    let mut over_limit = vec![0u8; (MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES + 1) as usize];
    over_limit[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    std::fs::write(&path, &over_limit).expect("write oversized cached original");

    let miss =
        super::reply_quote_thumbnail_from_cached_file(&entry, data_dir.path(), room_id, event_id)
            .await;
    assert!(
        miss.is_none(),
        "cached original above 4 MiB thumbnail cap must be treated as a cache miss"
    );
}

#[tokio::test]
async fn reply_quote_oversized_cached_original_falls_back_to_bounded_thumbnail_fetch() {
    use koushi_protocol::event::{CoreEvent, TimelineEvent};
    use koushi_protocol::ids::{AccountKey, TimelineKey};
    use matrix_sdk::ruma::{event_id, room_id};
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
    use matrix_sdk_ui::timeline::TimelineFocus;
    use tokio::sync::{broadcast, mpsc};
    use wiremock::{
        Mock, ResponseTemplate,
        matchers::{method, path_regex},
    };

    use super::super::actor::TimelineActorMessage;
    use super::super::relay::koushi_timeline_builder;
    use super::super::test_support::{fake_rid, live_tail_test_manager};
    use crate::link_preview::LinkPreviewContext;
    use crate::media_download::MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES;

    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .logged_in_with_token("synthetic".into(), User::Alice.into(), "SYNTHETIC".into())
        .build()
        .await;
    let room_id = room_id!("!quote-oversized:example.invalid");
    let room = server.sync_joined_room(&client, room_id).await;
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    let quoted_event_id = "$quoted-huge:example.invalid";

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_timeline_event(
                    factory
                        .image(
                            "huge.png".to_owned(),
                            OwnedMxcUri::from("mxc://example.invalid/huge-original"),
                        )
                        .event_id(event_id!("$quoted-huge:example.invalid")),
                )
                .add_timeline_event(
                    factory
                        .text_msg("quoting the oversized cached original")
                        .reply_to(event_id!("$quoted-huge:example.invalid"))
                        .event_id(event_id!("$quoting-huge:example.invalid")),
                ),
        )
        .await;

    let thumbnail_bytes = b"\x89PNG\r\n\x1a\nboundedthumb".to_vec();
    Mock::given(method("GET"))
        .and(path_regex(r"/thumbnail/example\.invalid/huge-original$"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(thumbnail_bytes.clone(), "image/png"))
        .expect(1)
        .mount(server.server())
        .await;

    let timeline = Arc::new(
        koushi_timeline_builder(
            &room,
            TimelineFocus::Live {
                hide_threaded_events: false,
            },
        )
        .build()
        .await
        .expect("live timeline"),
    );
    let session = Arc::new(MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: server.uri(),
            user_id: User::Alice.to_string(),
            device_id: "SYNTHETIC".into(),
            authentication_method: SessionAuthenticationMethod::Unknown,
        },
    ));
    let key = TimelineKey::room(AccountKey(User::Alice.to_string()), room_id.to_string());
    let data_dir = tempfile::tempdir().expect("data dir");

    // Pre-populate the explicit File cache with an oversized (> 4 MiB) still image.
    let room_hash = super::sanitize_matrix_id_for_path(room_id.as_str());
    let event_hash = super::sanitize_matrix_id_for_path(quoted_event_id);
    let (file_source_ref, file_path) = super::managed_media_download_entry(
        data_dir.path(),
        &room_hash,
        &event_hash,
        &MediaDownloadSelection::File,
    )
    .expect("file cache entry");
    std::fs::create_dir_all(file_path.parent().expect("parent")).expect("cache dir");
    let mut oversized_original = vec![0u8; (MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES + 1) as usize];
    oversized_original[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    std::fs::write(&file_path, &oversized_original).expect("write oversized cached file");

    let mut manager = live_tail_test_manager(Default::default());
    let (action_tx, _actions) = mpsc::channel(256);
    manager.action_tx = action_tx;
    manager.event_tx = broadcast::channel(256).0;
    let mut events = manager.event_tx.subscribe();
    let actor_generation = manager
        .timeline_actor_generations
        .activate_after_quiescence(&key)
        .await
        .generation;
    let actor = TimelineActor::spawn_unclaimed(
        key.clone(),
        Arc::clone(&timeline),
        session,
        fake_rid(1),
        false,
        manager.action_tx.clone(),
        manager.event_tx.clone(),
        None,
        Default::default(),
        Some(data_dir.path().to_path_buf()),
        LinkPreviewContext::default(),
        manager.account_work.clone(),
        manager.thread_root_projection_service.clone(),
        false,
        true,
        manager.timeline_actor_generations.clone(),
        actor_generation,
        None,
        Default::default(),
        manager.terminal_ingress.clone(),
        manager.msg_tx.clone(),
        None,
        Default::default(),
    )
    .await;

    let mut manager_rx = std::mem::replace(&mut manager.msg_rx, mpsc::channel(1).1);
    let drain = crate::executor::spawn(async move {
        let _manager = manager;
        while manager_rx.recv().await.is_some() {}
    });

    // Wait for initial projection so media_sources has the quoted event.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(CoreEvent::Timeline(TimelineEvent::InitialItems { .. })) = events.recv().await
            {
                break;
            }
        }
    })
    .await
    .expect("initial items published");

    actor
        .tx
        .send(TimelineActorMessage::RequestReplyQuoteThumbnail {
            request_id: fake_rid(2),
            quoted_event_id: quoted_event_id.to_owned(),
        })
        .await
        .expect("send RequestReplyQuoteThumbnail");

    let (source_ref, byte_count) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let Ok(CoreEvent::Timeline(TimelineEvent::MediaDownloadCompleted {
                event_id,
                source_ref,
                byte_count,
                ..
            })) = events.recv().await
            else {
                continue;
            };
            if event_id == quoted_event_id {
                return (source_ref, byte_count);
            }
        }
    })
    .await
    .expect("bounded thumbnail completion event");

    drain.abort();

    assert_ne!(
        source_ref, file_source_ref,
        "oversized cached original must not be handed out as a quote thumbnail"
    );
    assert!(
        source_ref.contains("480x360"),
        "expected bounded 480x360 thumbnail ref, got {source_ref}"
    );
    assert_eq!(
        byte_count,
        thumbnail_bytes.len() as u64,
        "quote thumbnail byte_count ({byte_count}) must match the bounded thumbnail response"
    );
}

fn synthetic_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode synthetic png");
    bytes.into_inner()
}

async fn download_selection(
    session: &Arc<MatrixClientSession>,
    data_dir: &Path,
    entry: &PrivateMediaEntry,
    selection: &MediaDownloadSelection,
) -> std::path::PathBuf {
    let request = media_request_for_download(entry, selection).expect("request");
    let outcome = TimelineActor::download_media_for(
        Arc::clone(session),
        Some(data_dir.to_path_buf()),
        "!room:example.invalid".to_owned(),
        "$image:example.invalid".to_owned(),
        entry.clone(),
        selection,
        request,
    )
    .await;
    match outcome {
        MediaDownloadOutcome::Ready(ready) => ready.path,
        MediaDownloadOutcome::Failed(kind) => panic!("download failed: {kind:?}"),
    }
}

/// #2674: a pre-#1771 build could leave a thumbnail at the original's path. It
/// must not answer a `File` request, and the two selections keep separate files.
#[tokio::test]
async fn a_thumbnail_left_at_the_original_path_is_fetched_again() {
    let original = synthetic_png(64, 48);
    let stale = synthetic_png(16, 12);
    let server = LocalMediaServer::start(ServerBehavior::ExactBytes(original.clone())).await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let mut entry = plain_media_entry("mxc://example.invalid/image", original.len() as u64);
    entry.mimetype = Some("image/png".to_owned());
    entry.width = Some(64);
    entry.height = Some(48);
    let file = MediaDownloadSelection::File;
    let thumbnail = MediaDownloadSelection::Thumbnail {
        width: 800,
        height: 800,
    };
    let (_, original_path) = super::managed_media_download_entry(
        data_dir.path(),
        &super::sanitize_matrix_id_for_path("!room:example.invalid"),
        &super::sanitize_matrix_id_for_path("$image:example.invalid"),
        &file,
    )
    .expect("original entry");
    std::fs::create_dir_all(original_path.parent().expect("room dir")).expect("room dir");
    std::fs::write(&original_path, &stale).expect("plant stale thumbnail");

    let thumbnail_path = download_selection(&session, data_dir.path(), &entry, &thumbnail).await;
    assert_ne!(thumbnail_path, original_path);
    assert_eq!(server.media_requests(), 1);

    let served = download_selection(&session, data_dir.path(), &entry, &file).await;
    assert_eq!(served, original_path);
    assert_eq!(std::fs::read(&served).expect("original"), original);
    assert_eq!(server.media_requests(), 2);

    // The fresh original is a cache hit, and the thumbnail keeps its own file.
    download_selection(&session, data_dir.path(), &entry, &file).await;
    assert_eq!(server.media_requests(), 2);
    assert!(thumbnail_path.is_file());
}

/// #2674: one wrong sender-declared value alone never discards a cached file.
#[tokio::test]
async fn a_cached_original_survives_one_wrong_declared_value() {
    let cached = synthetic_png(64, 48);
    let server = LocalMediaServer::start(ServerBehavior::ExactBytes(cached.clone())).await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let file = MediaDownloadSelection::File;
    let mut entry = plain_media_entry("mxc://example.invalid/image", cached.len() as u64);
    // First fetch fills the cache; the declared dimensions are too large.
    entry.width = Some(640);
    entry.height = Some(480);
    download_selection(&session, data_dir.path(), &entry, &file).await;
    download_selection(&session, data_dir.path(), &entry, &file).await;
    // The declared size is wrong and the dimensions are swapped (EXIF rotation).
    entry.size += 1;
    entry.width = Some(48);
    entry.height = Some(64);
    download_selection(&session, data_dir.path(), &entry, &file).await;
    assert_eq!(server.media_requests(), 1);
}

/// #2674: a real original whose event overstates its dimensions and size is
/// fetched once more, then stays a hit without the server.
#[tokio::test]
async fn a_refetched_original_with_wrong_metadata_hits_offline() {
    let original = synthetic_png(64, 48);
    let server = LocalMediaServer::start(ServerBehavior::ExactBytes(original.clone())).await;
    let session = local_session(&server.base_url).await;
    let data_dir = tempfile::tempdir().expect("data dir");
    let file = MediaDownloadSelection::File;
    let mut entry = plain_media_entry("mxc://example.invalid/image", original.len() as u64 + 1);
    entry.width = Some(640);
    entry.height = Some(480);
    let path = download_selection(&session, data_dir.path(), &entry, &file).await;
    download_selection(&session, data_dir.path(), &entry, &file).await;
    assert_eq!(server.media_requests(), 1);

    // Other bytes at the path are not vouched for by the earlier fetch.
    std::fs::write(&path, synthetic_png(16, 12)).expect("replace with a thumbnail");
    download_selection(&session, data_dir.path(), &entry, &file).await;
    assert_eq!(server.media_requests(), 2);

    server.task.abort();
    download_selection(&session, data_dir.path(), &entry, &file).await;
    assert_eq!(std::fs::read(&path).expect("original"), original);
}

#[tokio::test]
async fn the_thumbnail_probe_read_is_bounded() {
    const CAP: u64 = 8;
    let exact = std::io::Cursor::new([0_u8; 8]);
    assert_eq!(super::read_at_most_from(exact, CAP).await, Some(vec![0; 8]));

    // Leave bytes beyond the sentinel so a read to EOF advances too far.
    let mut oversized = std::io::Cursor::new([0_u8; 16]);
    assert_eq!(super::read_at_most_from(&mut oversized, CAP).await, None);
    assert_eq!(oversized.position(), CAP + 1);
}
