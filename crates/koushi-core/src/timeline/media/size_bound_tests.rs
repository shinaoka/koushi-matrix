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
