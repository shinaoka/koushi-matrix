//! Bounded, streaming Matrix media downloads (#2667).
//!
//! Every download path in `koushi-core` enforces a byte limit based on its
//! purpose — checking both `Content-Length` before reading any body and the
//! actual received bytes on every streamed chunk — without modifying the
//! vendored `matrix-sdk`.
//!
//! Timeline attachments stream directly into a staged `.part` file on disk
//! (`StagedCacheEntry`), keeping peak RAM at O(chunk size). Encrypted media is
//! verified by `AttachmentDecryptor` (SHA-256 over ciphertext) before any
//! plaintext is published or handed to a caller.

use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use koushi_protocol::command::MediaDownloadSelection;
use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::api::{Metadata, client::authenticated_media};
use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use tokio::io::AsyncWriteExt;

use crate::executor;
use crate::timeline::media_cache_budget::StagedCacheEntry;

/// Explicit user-requested attachment download cap (timeline file download,
/// direct attachment fetch, room history export).
///
/// Rationale: half of `MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES` (512 MiB), 4x the
/// native client's 64 MiB in-window audio/video playback limit (#2656), and
/// more than 5x Synapse's default 50 MiB upload limit. Ordinary large videos,
/// archives, and documents remain downloadable and saveable, while a single
/// hostile response cannot exhaust disk or the account cache budget.
pub const MEDIA_DOWNLOAD_FILE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Automatic inline original cap (when display-demand fetches an original
/// without an explicit user download — e.g. animated GIF, lossless PNG,
/// sticker, or encrypted image lacking a `thumbnail_file`).
///
/// Rationale: large enough for high-resolution screenshots, stickers, and
/// animated GIFs, yet bounded well below the 64 MiB playback limit so opening
/// a room never pulls an unbounded file automatically.
pub const MEDIA_DOWNLOAD_INLINE_ORIGINAL_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Automatic bounded file preview cap (PDF thumbnail / text preview source).
///
/// Rationale: matches `PDF_AUTO_THUMBNAIL_MAX_BYTES` (8 MiB) in
/// `display_demand.rs`.
pub const MEDIA_DOWNLOAD_BOUNDED_PREVIEW_MAX_BYTES: u64 =
    crate::display_demand::PDF_AUTO_THUMBNAIL_MAX_BYTES;

/// Thumbnail download cap (inline thumbnails, reply-quote thumbnails, gallery
/// preview tiles, explicit thumbnail requests).
///
/// Rationale: matches `DISPLAY_PREVIEW_ENTRY_MAX_BYTES` (4 MiB) in
/// `display_demand.rs`.
pub const MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES: u64 =
    crate::display_demand::DISPLAY_PREVIEW_ENTRY_MAX_BYTES;

/// Avatar download cap (homeserver thumbnail or original fallback before local
/// resize to 120 px WebP).
///
/// Rationale: avatars are fetched automatically without user interaction.
/// 8 MiB allows unresized phone-photo originals on servers without thumbnailing
/// to be locally resized into the <= 256 KiB renderable cache and <= 1 MiB SDK
/// store copy, while cutting off oversized payloads on the wire.
pub const MEDIA_DOWNLOAD_AVATAR_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Link preview image download cap (automatic `og:image` fetch).
///
/// Rationale: link previews are fetched automatically on room view. 8 MiB
/// covers web OpenGraph images while staying well below the 32 MiB aggregate
/// link-preview pool (`MAX_LINK_PREVIEW_THUMBNAIL_BYTES`).
pub const MEDIA_DOWNLOAD_LINK_PREVIEW_IMAGE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Link preview metadata JSON response cap (`/_matrix/media/v3/preview_url`).
///
/// Rationale: OpenGraph metadata JSON is a few KiB; 1 MiB leaves ample
/// headroom while preventing an unbounded JSON body from exhausting memory.
pub const MEDIA_DOWNLOAD_LINK_PREVIEW_METADATA_MAX_BYTES: u64 = 1024 * 1024;

/// Default timeout for automatic preview and avatar downloads.
pub const MEDIA_DOWNLOAD_PREVIEW_TIMEOUT: Duration = Duration::from_secs(30);

/// Local send-queue MXC server name used by `matrix-sdk`'s media store.
const LOCAL_MXC_SERVER_NAME: &str = "send-queue.localhost";

/// Cap upfront `Vec::with_capacity` hints from untrusted `Content-Length`.
const INITIAL_BUFFER_CAPACITY_CAP: usize = 64 * 1024;

/// Chunk size for streaming decryption from disk to disk.
const DECRYPT_CHUNK_BYTES: usize = 64 * 1024;

/// Maximum error response body read when inspecting a 4xx status for
/// `M_FORBIDDEN`.
const ERROR_BODY_SNIFF_BYTES: u64 = 4 * 1024;

/// Bytes captured from the start of a downloaded file for image MIME sniffing.
pub(crate) const MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES: usize = 32;

/// Default byte limit for an explicit or selection-scoped timeline download.
pub(crate) fn media_download_limit_for_selection(selection: &MediaDownloadSelection) -> u64 {
    match selection {
        MediaDownloadSelection::File => MEDIA_DOWNLOAD_FILE_MAX_BYTES,
        MediaDownloadSelection::Thumbnail { .. } => MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES,
    }
}

/// Typed failure of a bounded media download.
#[derive(Debug)]
pub(crate) enum MediaDownloadError {
    /// Either `Content-Length` or the actual streamed byte count exceeded the
    /// configured limit.
    TooLarge,
    /// The download exceeded its timeout before finishing.
    Timeout,
    /// The homeserver refused access (HTTP 403 / `M_FORBIDDEN` or missing token).
    Forbidden,
    /// Non-403 HTTP 4xx response from the homeserver.
    HttpClientStatus,
    /// HTTP 5xx response from the homeserver.
    HttpServerStatus,
    /// Transport / connection error.
    Network,
    /// Invalid MXC URI or unbuildable media URL.
    InvalidRequest,
    /// Encrypted attachment decryption or SHA-256 hash check failed.
    Decryption,
    /// Local filesystem error while staging or reading a file.
    Io(io::Error),
    /// SDK store / version query error.
    Sdk,
}

impl MediaDownloadError {
    pub(crate) fn diagnostic_token(&self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Timeout => "timeout",
            Self::Forbidden => "forbidden",
            Self::HttpClientStatus => "http_client_status",
            Self::HttpServerStatus => "http_server_status",
            Self::Network => "network",
            Self::InvalidRequest => "invalid_request",
            Self::Decryption => "decryption",
            Self::Io(_) => "io",
            Self::Sdk => "sdk",
        }
    }
}

/// A verified, bounded download sitting in its `.part` staging file, ready to
/// be published atomically into the managed cache.
pub(crate) struct StagedMediaDownload {
    pub(crate) staged: StagedCacheEntry,
    pub(crate) byte_count: u64,
    pub(crate) header: [u8; MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES],
    pub(crate) header_len: usize,
}

impl StagedMediaDownload {
    pub(crate) fn header_bytes(&self) -> &[u8] {
        &self.header[..self.header_len]
    }
}

fn is_local_uri(source: &MediaSource) -> bool {
    let uri = match source {
        MediaSource::Plain(uri) => uri,
        MediaSource::Encrypted(file) => &file.url,
    };
    uri.server_name()
        .is_ok_and(|server_name| server_name == LOCAL_MXC_SERVER_NAME)
}

/// Clone `homeserver`, strip any query or fragment, and append Matrix endpoint
/// path `segments` onto its configured base path.
///
/// Matches `ruma`'s trailing-slash handling: both `https://example.org/matrix`
/// and `https://example.org/matrix/` join to `https://example.org/matrix/...`,
/// while unprefixed `https://example.org` and `https://example.org/` join to
/// `https://example.org/...`.
pub(crate) fn join_homeserver_path<'a>(
    homeserver: &url::Url,
    segments: impl IntoIterator<Item = &'a str>,
) -> Option<url::Url> {
    let mut url = homeserver.clone();
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut path_segments = url.path_segments_mut().ok()?;
        path_segments.pop_if_empty();
        path_segments.extend(segments);
    }
    Some(url)
}

fn build_media_request_url(
    homeserver: &url::Url,
    use_auth: bool,
    request: &MediaRequestParameters,
) -> Option<url::Url> {
    let (uri, thumbnail) = match &request.source {
        MediaSource::Encrypted(file) => (&file.url, None),
        MediaSource::Plain(uri) => match &request.format {
            MediaFormat::Thumbnail(settings) => (uri, Some(settings)),
            MediaFormat::File => (uri, None),
        },
    };
    let (server_name, media_id) = uri.parts().ok()?;
    let prefix: &[&str] = if use_auth {
        &["_matrix", "client", "v1", "media"]
    } else {
        &["_matrix", "media", "v3"]
    };
    let kind = if thumbnail.is_some() {
        "thumbnail"
    } else {
        "download"
    };
    let mut url = join_homeserver_path(
        homeserver,
        prefix
            .iter()
            .copied()
            .chain([kind, server_name.as_str(), media_id]),
    )?;
    if let Some(settings) = thumbnail {
        let width = settings.width.to_string();
        let height = settings.height.to_string();
        let animated = if settings.animated { "true" } else { "false" };
        url.query_pairs_mut()
            .append_pair("method", settings.method.as_str())
            .append_pair("width", &width)
            .append_pair("height", &height)
            .append_pair("animated", animated);
    }
    Some(url)
}

async fn send_media_request(
    client: &Client,
    request: &MediaRequestParameters,
) -> Result<reqwest::Response, MediaDownloadError> {
    let supported_versions = client.supported_versions().await.map_err(|error| {
        if error.as_client_api_error().is_some_and(|api| {
            api.error_kind() == Some(&matrix_sdk::ruma::api::error::ErrorKind::Forbidden)
        }) {
            MediaDownloadError::Forbidden
        } else {
            MediaDownloadError::Network
        }
    })?;
    let use_auth = authenticated_media::get_content::v1::Request::PATH_BUILDER
        .is_supported(&supported_versions);
    let url = build_media_request_url(&client.homeserver(), use_auth, request)
        .ok_or(MediaDownloadError::InvalidRequest)?;

    let mut response = send_once(client, &url, use_auth).await?;
    if use_auth
        && response.status() == reqwest::StatusCode::UNAUTHORIZED
        && client.refresh_access_token().await.is_ok()
    {
        response = send_once(client, &url, use_auth).await?;
    }

    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        return Err(MediaDownloadError::Forbidden);
    }
    if status.is_client_error() {
        // Inspect a small Matrix error JSON body for `M_FORBIDDEN` without
        // buffering an unbounded error page.
        if let Ok(body) = read_bounded_response_bytes(response, ERROR_BODY_SNIFF_BYTES).await
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&body)
            && json.get("errcode").and_then(serde_json::Value::as_str) == Some("M_FORBIDDEN")
        {
            return Err(MediaDownloadError::Forbidden);
        }
        return Err(MediaDownloadError::HttpClientStatus);
    }
    if status.is_server_error() {
        return Err(MediaDownloadError::HttpServerStatus);
    }
    Err(MediaDownloadError::Network)
}

async fn send_once(
    client: &Client,
    url: &url::Url,
    use_auth: bool,
) -> Result<reqwest::Response, MediaDownloadError> {
    let mut req = client.http_client().raw().get(url.clone());
    if use_auth {
        let token = client.access_token().ok_or(MediaDownloadError::Forbidden)?;
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    req.send().await.map_err(|_| MediaDownloadError::Network)
}

/// Read an HTTP response body into memory while enforcing `max_bytes` on both
/// `Content-Length` and the streamed chunks.
pub(crate) async fn read_bounded_response_bytes(
    mut response: reqwest::Response,
    max_bytes: u64,
) -> Result<Vec<u8>, MediaDownloadError> {
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes
    {
        return Err(MediaDownloadError::TooLarge);
    }

    let initial_cap = response
        .content_length()
        .and_then(|len| usize::try_from(len.min(max_bytes)).ok())
        .map_or(0, |len| len.min(INITIAL_BUFFER_CAPACITY_CAP));
    let mut bytes = Vec::with_capacity(initial_cap);
    let mut received: u64 = 0;

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| MediaDownloadError::Network)?
    {
        let Some(next) = received.checked_add(chunk.len() as u64) else {
            return Err(MediaDownloadError::TooLarge);
        };
        if next > max_bytes {
            return Err(MediaDownloadError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
        received = next;
    }

    Ok(bytes)
}

fn decrypt_bytes_bounded(
    ciphertext: Vec<u8>,
    file: &EncryptedFile,
    max_bytes: u64,
) -> Result<Vec<u8>, MediaDownloadError> {
    let mut cursor = io::Cursor::new(ciphertext);
    let mut reader =
        matrix_sdk_base::crypto::AttachmentDecryptor::new(&mut cursor, file.clone().into())
            .map_err(|_| MediaDownloadError::Decryption)?;
    let mut decrypted = Vec::new();
    let mut buf = [0u8; DECRYPT_CHUNK_BYTES];
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|_| MediaDownloadError::Decryption)?;
        if read == 0 {
            break;
        }
        let next = (decrypted.len() as u64)
            .checked_add(read as u64)
            .ok_or(MediaDownloadError::TooLarge)?;
        if next > max_bytes {
            return Err(MediaDownloadError::TooLarge);
        }
        decrypted.extend_from_slice(&buf[..read]);
    }
    Ok(decrypted)
}

/// Fetch media content into memory with a strict byte cap (`max_bytes`) and
/// `timeout`. Suitable for bounded small downloads (avatars, link preview
/// images) and in-memory attachment fetchers.
pub(crate) async fn fetch_bounded_media_bytes(
    client: &Client,
    request: &MediaRequestParameters,
    max_bytes: u64,
    timeout: Duration,
) -> Result<Vec<u8>, MediaDownloadError> {
    if is_local_uri(&request.source) {
        let cached = client
            .media()
            .get_cached_media_content(request)
            .await
            .map_err(|_| MediaDownloadError::Sdk)?
            .ok_or(MediaDownloadError::Sdk)?;
        if cached.len() as u64 > max_bytes {
            return Err(MediaDownloadError::TooLarge);
        }
        return Ok(cached);
    }

    let fut = async move {
        let response = send_media_request(client, request).await?;
        let raw = read_bounded_response_bytes(response, max_bytes).await?;
        match &request.source {
            MediaSource::Encrypted(file) => {
                let file = file.clone();
                executor::spawn_blocking(move || decrypt_bytes_bounded(raw, &file, max_bytes))
                    .await
                    .map_err(|_| MediaDownloadError::Sdk)?
            }
            MediaSource::Plain(_) => Ok(raw),
        }
    };

    match executor::timeout(timeout, fut).await {
        Ok(result) => result,
        Err(_) => Err(MediaDownloadError::Timeout),
    }
}

/// Holds an open file handle paired with its `StagedCacheEntry` cleanup guard.
/// Field order guarantees `file` is dropped (closing the OS descriptor) before
/// `staged` removes the `.part` file on error or cancellation.
struct ActiveStagingWriter {
    file: Option<tokio::fs::File>,
    staged: StagedCacheEntry,
}

impl ActiveStagingWriter {
    async fn create(destination: &Path) -> Result<Self, MediaDownloadError> {
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(MediaDownloadError::Io)?;
        }
        let dest = destination.to_path_buf();
        let (staged, std_file) =
            executor::spawn_blocking(move || StagedCacheEntry::create_for_streaming_blocking(dest))
                .await
                .map_err(|_| MediaDownloadError::Sdk)?
                .map_err(MediaDownloadError::Io)?;
        Ok(Self {
            file: Some(tokio::fs::File::from_std(std_file)),
            staged,
        })
    }

    async fn finish(mut self) -> Result<StagedCacheEntry, MediaDownloadError> {
        if let Some(mut file) = self.file.take() {
            file.flush().await.map_err(MediaDownloadError::Io)?;
        }
        Ok(self.staged)
    }
}

/// Stream `response` directly into a staged `.part` file for `destination`,
/// enforcing both `Content-Length` and received bytes against `max_bytes`.
async fn stream_response_to_staged_file(
    mut response: reqwest::Response,
    destination: &Path,
    max_bytes: u64,
) -> Result<StagedMediaDownload, MediaDownloadError> {
    // Reject oversized Content-Length before touching the filesystem.
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes
    {
        return Err(MediaDownloadError::TooLarge);
    }

    let mut writer = ActiveStagingWriter::create(destination).await?;
    let mut received: u64 = 0;
    let mut header = [0u8; MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES];
    let mut header_len = 0usize;

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| MediaDownloadError::Network)?
    {
        let Some(next) = received.checked_add(chunk.len() as u64) else {
            return Err(MediaDownloadError::TooLarge);
        };
        if next > max_bytes {
            return Err(MediaDownloadError::TooLarge);
        }
        if header_len < MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES {
            let take = (MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES - header_len).min(chunk.len());
            header[header_len..header_len + take].copy_from_slice(&chunk[..take]);
            header_len += take;
        }
        if let Some(file) = writer.file.as_mut() {
            file.write_all(&chunk)
                .await
                .map_err(MediaDownloadError::Io)?;
        }
        received = next;
    }

    let staged = writer.finish().await?;
    Ok(StagedMediaDownload {
        staged,
        byte_count: received,
        header,
        header_len,
    })
}

fn decrypt_staged_file_blocking(
    cipher_staged: StagedCacheEntry,
    destination: PathBuf,
    file: EncryptedFile,
    max_bytes: u64,
) -> Result<StagedMediaDownload, MediaDownloadError> {
    let cipher_file =
        std::fs::File::open(cipher_staged.staging_path_ref()).map_err(MediaDownloadError::Io)?;
    let mut cipher_reader = BufReader::new(cipher_file);
    let mut decryptor =
        matrix_sdk_base::crypto::AttachmentDecryptor::new(&mut cipher_reader, file.into())
            .map_err(|_| MediaDownloadError::Decryption)?;

    let (plaintext_staged, mut plaintext_file) =
        StagedCacheEntry::create_for_streaming_blocking(destination)
            .map_err(MediaDownloadError::Io)?;

    let mut buf = [0u8; DECRYPT_CHUNK_BYTES];
    let mut header = [0u8; MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES];
    let mut header_len = 0usize;
    let mut byte_count: u64 = 0;

    let decrypt_result: Result<(), MediaDownloadError> = (|| {
        loop {
            let read = decryptor
                .read(&mut buf)
                .map_err(|_| MediaDownloadError::Decryption)?;
            if read == 0 {
                // `AttachmentDecryptor` verifies the SHA-256 hash at EOF before
                // returning `Ok(0)`.
                break;
            }
            let next = byte_count
                .checked_add(read as u64)
                .ok_or(MediaDownloadError::TooLarge)?;
            if next > max_bytes {
                return Err(MediaDownloadError::TooLarge);
            }
            if header_len < MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES {
                let take = (MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES - header_len).min(read);
                header[header_len..header_len + take].copy_from_slice(&buf[..take]);
                header_len += take;
            }
            plaintext_file
                .write_all(&buf[..read])
                .map_err(MediaDownloadError::Io)?;
            byte_count = next;
        }
        plaintext_file.flush().map_err(MediaDownloadError::Io)?;
        Ok(())
    })();

    // Close handles before guards drop so Windows can unlink `.part` files.
    drop(plaintext_file);
    drop(decryptor);
    drop(cipher_reader);
    drop(cipher_staged);

    decrypt_result?;
    Ok(StagedMediaDownload {
        staged: plaintext_staged,
        byte_count,
        header,
        header_len,
    })
}

/// Download media into a staged `.part` file for `destination` with O(chunk)
/// memory, strict `max_bytes` enforcement (header + stream), and `timeout`.
///
/// On any failure or cancellation, every `.part` staging file is removed and
/// `destination` is untouched. Encrypted attachments are decrypted and their
/// SHA-256 hash verified before the plaintext staging guard is returned.
pub(crate) async fn download_bounded_media_to_staged_file(
    client: &Client,
    request: &MediaRequestParameters,
    destination: &Path,
    max_bytes: u64,
    timeout: Duration,
) -> Result<StagedMediaDownload, MediaDownloadError> {
    if is_local_uri(&request.source) {
        let cached = client
            .media()
            .get_cached_media_content(request)
            .await
            .map_err(|_| MediaDownloadError::Sdk)?
            .ok_or(MediaDownloadError::Sdk)?;
        let byte_count = cached.len() as u64;
        if byte_count > max_bytes {
            return Err(MediaDownloadError::TooLarge);
        }
        let mut header = [0u8; MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES];
        let header_len = cached.len().min(MEDIA_DOWNLOAD_HEADER_SNIFF_BYTES);
        header[..header_len].copy_from_slice(&cached[..header_len]);
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(MediaDownloadError::Io)?;
        }
        let staged = StagedCacheEntry::stage(destination, cached)
            .await
            .map_err(MediaDownloadError::Io)?;
        return Ok(StagedMediaDownload {
            staged,
            byte_count,
            header,
            header_len,
        });
    }

    let destination = destination.to_path_buf();
    let fut = async move {
        let response = send_media_request(client, request).await?;
        let downloaded = stream_response_to_staged_file(response, &destination, max_bytes).await?;
        match &request.source {
            MediaSource::Plain(_) => Ok(downloaded),
            MediaSource::Encrypted(file) => {
                let file = (**file).clone();
                let cipher_staged = downloaded.staged;
                executor::spawn_blocking(move || {
                    decrypt_staged_file_blocking(cipher_staged, destination, file, max_bytes)
                })
                .await
                .map_err(|_| MediaDownloadError::Sdk)?
            }
        }
    };

    match executor::timeout(timeout, fut).await {
        Ok(result) => result,
        Err(_) => Err(MediaDownloadError::Timeout),
    }
}

#[cfg(test)]
mod tests {
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
    use matrix_sdk::ruma::events::room::MediaSource;
    use matrix_sdk::ruma::{OwnedMxcUri, UInt};

    use super::build_media_request_url;

    fn file_request() -> MediaRequestParameters {
        MediaRequestParameters {
            source: MediaSource::Plain(OwnedMxcUri::from("mxc://media.example.org/abc123")),
            format: MediaFormat::File,
        }
    }

    fn thumbnail_request() -> MediaRequestParameters {
        MediaRequestParameters {
            source: MediaSource::Plain(OwnedMxcUri::from("mxc://media.example.org/abc123")),
            format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(
                UInt::from(320u32),
                UInt::from(240u32),
            )),
        }
    }

    #[test]
    fn build_media_request_url_preserves_homeserver_path_prefix() {
        let file_req = file_request();
        let thumb_req = thumbnail_request();

        for base in [
            "https://example.org/matrix",
            "https://example.org/matrix/",
            "https://example.org/matrix/?stale=1#frag",
        ] {
            let homeserver = url::Url::parse(base).expect("valid base url");

            let authed_file =
                build_media_request_url(&homeserver, true, &file_req).expect("authed file url");
            assert_eq!(
                authed_file.as_str(),
                "https://example.org/matrix/_matrix/client/v1/media/download/media.example.org/abc123"
            );

            let legacy_file =
                build_media_request_url(&homeserver, false, &file_req).expect("legacy file url");
            assert_eq!(
                legacy_file.as_str(),
                "https://example.org/matrix/_matrix/media/v3/download/media.example.org/abc123"
            );

            let authed_thumb = build_media_request_url(&homeserver, true, &thumb_req)
                .expect("authed thumbnail url");
            assert_eq!(
                authed_thumb.as_str(),
                "https://example.org/matrix/_matrix/client/v1/media/thumbnail/media.example.org/abc123?method=scale&width=320&height=240&animated=false"
            );

            let legacy_thumb = build_media_request_url(&homeserver, false, &thumb_req)
                .expect("legacy thumbnail url");
            assert_eq!(
                legacy_thumb.as_str(),
                "https://example.org/matrix/_matrix/media/v3/thumbnail/media.example.org/abc123?method=scale&width=320&height=240&animated=false"
            );
        }

        let nested = url::Url::parse("https://example.org/sub/matrix/").expect("valid nested url");
        let nested_file =
            build_media_request_url(&nested, true, &file_req).expect("nested file url");
        assert_eq!(
            nested_file.as_str(),
            "https://example.org/sub/matrix/_matrix/client/v1/media/download/media.example.org/abc123"
        );
    }

    #[test]
    fn build_media_request_url_keeps_unprefixed_homeserver_urls_unchanged() {
        let file_req = file_request();
        let thumb_req = thumbnail_request();

        for base in ["https://example.org", "https://example.org/"] {
            let homeserver = url::Url::parse(base).expect("valid base url");

            let authed_file =
                build_media_request_url(&homeserver, true, &file_req).expect("authed file url");
            assert_eq!(
                authed_file.as_str(),
                "https://example.org/_matrix/client/v1/media/download/media.example.org/abc123"
            );

            let legacy_file =
                build_media_request_url(&homeserver, false, &file_req).expect("legacy file url");
            assert_eq!(
                legacy_file.as_str(),
                "https://example.org/_matrix/media/v3/download/media.example.org/abc123"
            );

            let authed_thumb = build_media_request_url(&homeserver, true, &thumb_req)
                .expect("authed thumbnail url");
            assert_eq!(
                authed_thumb.as_str(),
                "https://example.org/_matrix/client/v1/media/thumbnail/media.example.org/abc123?method=scale&width=320&height=240&animated=false"
            );

            let legacy_thumb = build_media_request_url(&homeserver, false, &thumb_req)
                .expect("legacy thumbnail url");
            assert_eq!(
                legacy_thumb.as_str(),
                "https://example.org/_matrix/media/v3/thumbnail/media.example.org/abc123?method=scale&width=320&height=240&animated=false"
            );
        }
    }
}
