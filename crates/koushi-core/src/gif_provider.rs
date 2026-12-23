//! Opt-in GIF search provider trait, Giphy HTTP client, and remote GIF domain
//! allowlist (#2202).
//!
//! Security and privacy invariants:
//! - Provider API keys are supplied by the user from the OS credential store,
//!   never hardcoded, never logged, and never forwarded across HTTP redirects.
//! - Remote GIF URLs are fetched and rendered inline ONLY when the opt-in GIF
//!   picker is enabled and the URL host matches the configured provider's
//!   allowed media domains.
//! - All HTTP responses enforce strict timeouts and streaming byte caps, and
//!   remote media payloads must sniff as valid `image/gif` with valid header
//!   dimensions.

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock},
    time::Duration,
};
#[cfg(any(debug_assertions, test, feature = "test-hooks"))]
use std::{net::IpAddr, sync::Mutex};

use koushi_key::GifProviderApiKey;
use koushi_media::image_kind;
pub use koushi_media::{
    count_gif_frames, extract_gif_first_frame, is_animated_gif, probe_gif_dimensions,
};
use koushi_protocol::event::TimelineRemoteGif;
use koushi_state::{
    GifContentRating, GifPickerFailureKind, GifProviderKind, GifQueryKind, GifSearchResult,
    MAX_GIF_SEARCH_PAGE_LIMIT,
};
use reqwest::redirect::Policy;
use serde::Deserialize;
use url::Url;

use crate::link_preview::extract_urls;
use crate::renderable_thumbnail::MAX_GIF_REMOTE_ENTRY_BYTES;

const GIPHY_DEFAULT_API_BASE: &str = "https://api.giphy.com/v1/gifs";
const GIF_API_TIMEOUT: Duration = Duration::from_secs(15);
const GIF_MEDIA_TIMEOUT: Duration = Duration::from_secs(20);
const GIF_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_GIF_API_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_GIF_MEDIA_REDIRECTS: usize = 3;
pub const MAX_REMOTE_GIFS_PER_MESSAGE: usize = 3;

#[cfg(any(debug_assertions, test, feature = "test-hooks"))]
pub const QA_GIF_PROVIDER_URL_ENV: &str = "KOUSHI_QA_GIF_PROVIDER_URL";

#[cfg(any(debug_assertions, test, feature = "test-hooks"))]
fn test_provider_url_override() -> &'static Mutex<Option<String>> {
    static OVERRIDE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    OVERRIDE.get_or_init(|| Mutex::new(None))
}

/// Set a loopback GIF provider URL override for in-process tests and headless QA
/// without mutating process environment variables.
#[cfg(any(debug_assertions, test, feature = "test-hooks"))]
pub fn set_test_gif_provider_url_override(url: Option<String>) {
    *test_provider_url_override()
        .lock()
        .expect("gif provider override mutex") = url;
}

#[cfg(any(debug_assertions, test, feature = "test-hooks"))]
fn active_loopback_override_url() -> Option<String> {
    if let Some(url) = test_provider_url_override()
        .lock()
        .expect("gif provider override mutex")
        .clone()
    {
        return Some(url);
    }
    std::env::var(QA_GIF_PROVIDER_URL_ENV).ok()
}

#[derive(Clone, Eq, PartialEq)]
pub struct GifQueryRequest {
    pub kind: GifQueryKind,
    pub query: String,
    pub rating: GifContentRating,
    pub limit: u32,
    pub offset: u32,
}

impl fmt::Debug for GifQueryRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GifQueryRequest")
            .field("kind", &self.kind)
            .field("query", &"GifQuery(..)")
            .field("rating", &self.rating)
            .field("limit", &self.limit)
            .field("offset", &self.offset)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GifQueryResponse {
    pub items: Vec<GifSearchResult>,
    pub has_more: bool,
    pub next_offset: u32,
}

#[derive(Clone, Eq, PartialEq)]
pub struct FetchedGifMedia {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl fmt::Debug for FetchedGifMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FetchedGifMedia")
            .field("byte_count", &self.bytes.len())
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

pub type GifProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Provider interface allowing a second GIF provider to be added without
/// changing the UI or core command contract.
pub trait GifProvider: Send + Sync {
    fn kind(&self) -> GifProviderKind;

    /// Returns `true` only when `url` belongs to this provider's allowed media
    /// hostnames and carries an allowed GIF media path.
    fn is_allowed_media_url(&self, url: &str) -> bool;

    fn query<'a>(
        &'a self,
        api_key: &'a GifProviderApiKey,
        request: &'a GifQueryRequest,
    ) -> GifProviderFuture<'a, Result<GifQueryResponse, GifPickerFailureKind>>;

    fn fetch_media<'a>(
        &'a self,
        url: &'a str,
    ) -> GifProviderFuture<'a, Result<FetchedGifMedia, GifPickerFailureKind>>;
}

/// Resolve the active provider implementation.
///
/// In debug/test/QA builds only, `KOUSHI_QA_GIF_PROVIDER_URL` may point to a
/// loopback mock HTTP server (`http://127.0.0.1:<port>`) so automated QA never
/// contacts external networks. Release builds always bind strictly to Giphy's
/// production HTTPS endpoints and media domains.
pub fn build_gif_provider(kind: GifProviderKind) -> Arc<dyn GifProvider> {
    match kind {
        GifProviderKind::Giphy => {
            #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
            if let Some(raw) = active_loopback_override_url()
                && let Some(provider) = GiphyProvider::with_loopback_base_url(&raw)
            {
                return Arc::new(provider);
            }
            Arc::new(GiphyProvider::production())
        }
    }
}

/// Extract allowlisted remote GIF URLs from a text message body.
///
/// Returns an empty list whenever the GIF picker is disabled or when a URL's
/// host is not on the configured provider's media domain allowlist.
pub fn extract_allowed_remote_gifs(
    body: &str,
    enabled: bool,
    provider: &dyn GifProvider,
) -> Vec<TimelineRemoteGif> {
    if !enabled || body.trim().is_empty() {
        return Vec::new();
    }
    let trimmed = body.trim();
    let urls = extract_urls(Some(body), None);
    let mut results = Vec::new();
    for url in urls {
        if !provider.is_allowed_media_url(&url) {
            continue;
        }
        if results
            .iter()
            .any(|existing: &TimelineRemoteGif| existing.url == url)
        {
            continue;
        }
        let standalone = trimmed == url;
        results.push(TimelineRemoteGif {
            url,
            provider: provider.kind(),
            standalone,
        });
        if results.len() >= MAX_REMOTE_GIFS_PER_MESSAGE {
            break;
        }
    }
    results
}

#[derive(Clone)]
pub struct GiphyProvider {
    api_base: String,
    /// Optional loopback host+port override compiled only for test/QA builds.
    #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
    loopback_media_origin: Option<(String, Option<u16>)>,
    api_client: reqwest::Client,
    media_client: reqwest::Client,
}

impl GiphyProvider {
    pub fn production() -> Self {
        let api_client = build_no_redirect_client(GIF_API_TIMEOUT);
        let media_client = build_allowlisted_media_client(None);
        Self {
            api_base: GIPHY_DEFAULT_API_BASE.to_owned(),
            #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
            loopback_media_origin: None,
            api_client,
            media_client,
        }
    }

    /// Construct a Giphy provider targeting a local loopback mock HTTP server
    /// (`http://127.0.0.1:<port>` or `http://localhost:<port>`). Rejects any
    /// non-loopback origin so tests/QA cannot accidentally target remote hosts.
    #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
    pub fn with_loopback_base_url(base_url: &str) -> Option<Self> {
        let parsed = Url::parse(base_url.trim()).ok()?;
        if parsed.scheme() != "http"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return None;
        }
        let host = parsed.host_str()?.to_ascii_lowercase();
        if !is_loopback_host(&host) {
            return None;
        }
        let origin = (host, parsed.port_or_known_default());
        let api_base = format!("{}/v1/gifs", base_url.trim().trim_end_matches('/'));
        let api_client = build_no_redirect_client(GIF_API_TIMEOUT);
        let media_client = build_allowlisted_media_client(Some(origin.clone()));
        Some(Self {
            api_base,
            loopback_media_origin: Some(origin),
            api_client,
            media_client,
        })
    }

    fn allowed_media_url(&self, raw: &str) -> bool {
        #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
        let loopback = self.loopback_media_origin.as_ref();
        #[cfg(not(any(debug_assertions, test, feature = "test-hooks")))]
        let loopback: Option<&(String, Option<u16>)> = None;
        is_allowed_giphy_media_url(raw, loopback)
    }
}

fn build_no_redirect_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(GIF_CONNECT_TIMEOUT)
        .timeout(timeout)
        .redirect(Policy::none())
        .build()
        .expect("default rustls reqwest client for GIF API")
}

fn build_allowlisted_media_client(
    loopback_origin: Option<(String, Option<u16>)>,
) -> reqwest::Client {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_GIF_MEDIA_REDIRECTS {
            return attempt.error("too many redirects");
        }
        if !is_allowed_giphy_media_url(attempt.url().as_str(), loopback_origin.as_ref()) {
            return attempt.error("redirect to disallowed host");
        }
        attempt.follow()
    });
    reqwest::Client::builder()
        .connect_timeout(GIF_CONNECT_TIMEOUT)
        .timeout(GIF_MEDIA_TIMEOUT)
        .redirect(policy)
        .build()
        .expect("default rustls reqwest client for GIF media")
}

#[cfg(any(debug_assertions, test, feature = "test-hooks"))]
fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let stripped = host.trim_start_matches('[').trim_end_matches(']');
    stripped.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Strictly validate a Giphy media URL.
///
/// Production accepts ONLY `https://` URLs with no userinfo, no custom port,
/// host in `{media.giphy.com, i.giphy.com, media<digits>.giphy.com}`, and a
/// path ending in `.gif`.
pub fn is_allowed_giphy_media_url(
    raw: &str,
    loopback_origin: Option<&(String, Option<u16>)>,
) -> bool {
    let Ok(parsed) = Url::parse(raw.trim()) else {
        return false;
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    let path_lower = parsed.path().to_ascii_lowercase();
    if !path_lower.ends_with(".gif") {
        return false;
    }
    if let Some((allowed_host, allowed_port)) = loopback_origin
        && parsed.scheme() == "http"
        && host == *allowed_host
        && parsed.port_or_known_default() == *allowed_port
    {
        return true;
    }
    if parsed.scheme() != "https" || parsed.port().is_some() {
        return false;
    }
    is_giphy_media_host(&host)
}

fn is_giphy_media_host(host: &str) -> bool {
    if host == "media.giphy.com" || host == "i.giphy.com" {
        return true;
    }
    if let Some(prefix) = host.strip_suffix(".giphy.com")
        && let Some(digits) = prefix.strip_prefix("media")
    {
        return !digits.is_empty()
            && digits.len() <= 2
            && digits.bytes().all(|byte| byte.is_ascii_digit());
    }
    false
}

impl GifProvider for GiphyProvider {
    fn kind(&self) -> GifProviderKind {
        GifProviderKind::Giphy
    }

    fn is_allowed_media_url(&self, url: &str) -> bool {
        self.allowed_media_url(url)
    }

    fn query<'a>(
        &'a self,
        api_key: &'a GifProviderApiKey,
        request: &'a GifQueryRequest,
    ) -> GifProviderFuture<'a, Result<GifQueryResponse, GifPickerFailureKind>> {
        Box::pin(async move {
            let limit = request.limit.clamp(1, MAX_GIF_SEARCH_PAGE_LIMIT);
            let endpoint = match request.kind {
                GifQueryKind::Trending => format!("{}/trending", self.api_base),
                GifQueryKind::Search => format!("{}/search", self.api_base),
            };
            let mut url = Url::parse(&endpoint).map_err(|_| GifPickerFailureKind::ProviderError)?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("api_key", api_key.as_str());
                pairs.append_pair("limit", &limit.to_string());
                pairs.append_pair("offset", &request.offset.to_string());
                pairs.append_pair("rating", request.rating.as_giphy_param());
                if request.kind == GifQueryKind::Search {
                    pairs.append_pair("q", request.query.trim());
                }
            }

            let response = self
                .api_client
                .get(url)
                .send()
                .await
                .map_err(classify_reqwest_error)?;

            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(GifPickerFailureKind::InvalidApiKey);
            }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Err(GifPickerFailureKind::RateLimited);
            }
            if !status.is_success() {
                return Err(GifPickerFailureKind::ProviderError);
            }

            let body = read_bounded_bytes(response, MAX_GIF_API_RESPONSE_BYTES).await?;
            let payload: GiphyApiResponse =
                serde_json::from_slice(&body).map_err(|_| GifPickerFailureKind::InvalidResponse)?;

            let mut items = Vec::with_capacity(payload.data.len());
            for entry in payload.data {
                let Some(original) = entry.images.original.as_ref() else {
                    continue;
                };
                let Some(media_url) = original.url.as_deref().map(str::trim) else {
                    continue;
                };
                if !self.allowed_media_url(media_url) {
                    continue;
                }
                let preview = entry
                    .images
                    .fixed_width
                    .as_ref()
                    .or(entry.images.fixed_width_small.as_ref())
                    .unwrap_or(original);
                let preview_url = preview
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|candidate| self.allowed_media_url(candidate))
                    .unwrap_or(media_url);

                let width = parse_dimension(original.width.as_deref()).unwrap_or(0);
                let height = parse_dimension(original.height.as_deref()).unwrap_or(0);
                let preview_width = parse_dimension(preview.width.as_deref()).unwrap_or(width);
                let preview_height = parse_dimension(preview.height.as_deref()).unwrap_or(height);

                items.push(GifSearchResult {
                    id: entry.id,
                    title: entry.title.unwrap_or_default().trim().to_owned(),
                    media_url: media_url.to_owned(),
                    preview_url: preview_url.to_owned(),
                    width,
                    height,
                    preview_width,
                    preview_height,
                });
            }

            let pagination = payload.pagination.unwrap_or_default();
            let next_offset = pagination
                .offset
                .saturating_add(pagination.count.max(items.len() as u32));
            let has_more = next_offset < pagination.total_count;

            Ok(GifQueryResponse {
                items,
                has_more,
                next_offset,
            })
        })
    }

    fn fetch_media<'a>(
        &'a self,
        url: &'a str,
    ) -> GifProviderFuture<'a, Result<FetchedGifMedia, GifPickerFailureKind>> {
        Box::pin(async move {
            let trimmed = url.trim();
            if !self.allowed_media_url(trimmed) {
                return Err(GifPickerFailureKind::DisallowedHost);
            }
            let response = self
                .media_client
                .get(trimmed)
                .send()
                .await
                .map_err(|error| {
                    if error.is_redirect() {
                        GifPickerFailureKind::DisallowedHost
                    } else {
                        classify_reqwest_error(error)
                    }
                })?;

            if !self.allowed_media_url(response.url().as_str()) {
                return Err(GifPickerFailureKind::DisallowedHost);
            }
            let status = response.status();
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                return Err(GifPickerFailureKind::RateLimited);
            }
            if !status.is_success() {
                return Err(GifPickerFailureKind::ProviderError);
            }

            let bytes = read_bounded_bytes(response, MAX_GIF_REMOTE_ENTRY_BYTES).await?;
            let Some(kind) = image_kind(&bytes) else {
                return Err(GifPickerFailureKind::InvalidMedia);
            };
            if kind.mime_type != "image/gif" {
                return Err(GifPickerFailureKind::InvalidMedia);
            }
            let Some((width, height)) = probe_gif_dimensions(&bytes) else {
                return Err(GifPickerFailureKind::InvalidMedia);
            };
            Ok(FetchedGifMedia {
                bytes,
                width,
                height,
            })
        })
    }
}

fn classify_reqwest_error(error: reqwest::Error) -> GifPickerFailureKind {
    // Deliberately drop error text so API keys in request URLs never leak.
    if error.is_timeout() {
        GifPickerFailureKind::Timeout
    } else {
        GifPickerFailureKind::OfflineOrUnreachable
    }
}

async fn read_bounded_bytes(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, GifPickerFailureKind> {
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes as u64
    {
        return Err(GifPickerFailureKind::TooLarge);
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(classify_reqwest_error)? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(GifPickerFailureKind::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn parse_dimension(raw: Option<&str>) -> Option<u32> {
    raw?.trim().parse::<u32>().ok().filter(|value| *value > 0)
}

/// Cache scope of remote provider GIF bytes. Provider GIFs are public HTTPS
/// content keyed by their canonical URL, not account media, so the picker and
/// timeline display share one bounded `GifRemote` cache class across accounts
/// (#2605); the class keeps its own 128-entry / 24 MiB / 8 MiB bounds.
pub(crate) const GIF_REMOTE_CACHE_SCOPE: &str = "app";

/// Every provider kind, so a lookup by media URL needs no hard-coded
/// provider. The exhaustive match fails to compile when a kind is added
/// without being listed here.
const ALL_GIF_PROVIDER_KINDS: [GifProviderKind; 1] = [GifProviderKind::Giphy];

const fn _all_gif_provider_kinds_listed(kind: GifProviderKind) {
    match kind {
        GifProviderKind::Giphy => {}
    }
}

/// The provider whose media-domain allowlist admits `url` (#2605). Display
/// demand has already checked that the row's provider is the enabled one.
pub(crate) fn gif_provider_for_media_url(url: &str) -> Option<Arc<dyn GifProvider>> {
    ALL_GIF_PROVIDER_KINDS
        .into_iter()
        .map(shared_gif_provider)
        .find(|provider| provider.is_allowed_media_url(url))
}

/// Process-wide cache of the default provider instance (avoids rebuilding TLS
/// pools on every timeline projection).
pub fn shared_gif_provider(kind: GifProviderKind) -> Arc<dyn GifProvider> {
    #[cfg(any(debug_assertions, test, feature = "test-hooks"))]
    if active_loopback_override_url().is_some() {
        return build_gif_provider(kind);
    }
    static DEFAULT_GIPHY: OnceLock<Arc<dyn GifProvider>> = OnceLock::new();
    match kind {
        GifProviderKind::Giphy => {
            Arc::clone(DEFAULT_GIPHY.get_or_init(|| Arc::new(GiphyProvider::production())))
        }
    }
}

#[derive(Deserialize)]
struct GiphyApiResponse {
    #[serde(default)]
    data: Vec<GiphyGifObject>,
    #[serde(default)]
    pagination: Option<GiphyPagination>,
}

#[derive(Deserialize)]
struct GiphyGifObject {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: Option<String>,
    images: GiphyImages,
}

#[derive(Deserialize)]
struct GiphyImages {
    #[serde(default)]
    original: Option<GiphyRendition>,
    #[serde(default)]
    fixed_width: Option<GiphyRendition>,
    #[serde(default)]
    fixed_width_small: Option<GiphyRendition>,
}

#[derive(Deserialize)]
struct GiphyRendition {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    width: Option<String>,
    #[serde(default)]
    height: Option<String>,
}

#[derive(Default, Deserialize)]
struct GiphyPagination {
    #[serde(default)]
    total_count: u32,
    #[serde(default)]
    count: u32,
    #[serde(default)]
    offset: u32,
}

#[cfg(test)]
#[path = "gif_provider/tests.rs"]
mod tests;
