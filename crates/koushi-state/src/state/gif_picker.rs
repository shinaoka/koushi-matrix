//! Opt-in GIF picker state and settings (#2202).
//!
//! All provider API keys stay outside `AppState` and `SettingsValues` (in the OS
//! credential store via `koushi-key`/`koushi-store`); this module carries only
//! non-secret preferences, a boolean configured flag, and bounded transient
//! search/remote-media state.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

/// Maximum number of remote GIF media fetch entries retained in `AppState`.
pub const MAX_GIF_PICKER_MEDIA_CACHE_ENTRIES: usize = 128;

/// Maximum number of GIF results requested per search/trending page.
pub const MAX_GIF_SEARCH_PAGE_LIMIT: u32 = 24;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GifProviderKind {
    #[default]
    Giphy,
}

impl GifProviderKind {
    pub const fn as_secret_id(self) -> &'static str {
        match self {
            Self::Giphy => "giphy",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GifContentRating {
    G,
    #[default]
    Pg,
    Pg13,
    R,
}

impl GifContentRating {
    pub const fn as_giphy_param(self) -> &'static str {
        match self {
            Self::G => "g",
            Self::Pg => "pg",
            Self::Pg13 => "pg-13",
            Self::R => "r",
        }
    }
}

/// App-wide opt-in GIF picker preferences persisted in `settings.json`.
///
/// Never stores an API key; the user's key lives in the OS credential store.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GifPickerSettings {
    /// Opt-in only: `false` by default.
    pub enabled: bool,
    pub provider: GifProviderKind,
    pub rating: GifContentRating,
}

impl Default for GifPickerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: GifProviderKind::Giphy,
            rating: GifContentRating::Pg,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GifQueryKind {
    Trending,
    Search,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GifPickerFailureKind {
    Disabled,
    MissingApiKey,
    InvalidApiKey,
    RateLimited,
    OfflineOrUnreachable,
    Timeout,
    ProviderError,
    InvalidResponse,
    DisallowedHost,
    TooLarge,
    InvalidMedia,
    StoreUnavailable,
    InvalidSecret,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GifPickerKeyMutation {
    #[default]
    Idle,
    Saving {
        request_id: u64,
    },
    Clearing {
        request_id: u64,
    },
    Failed {
        failure_kind: GifPickerFailureKind,
    },
}

/// One GIF candidate returned by the active provider.
///
/// Redacts title and URLs in `Debug` per Logging and Diagnostics rule 3.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct GifSearchResult {
    pub id: String,
    pub title: String,
    /// Canonical provider HTTPS GIF URL sent in the Matrix message.
    pub media_url: String,
    /// Compact preview GIF URL fetched by Rust for picker grid display.
    pub preview_url: String,
    pub width: u32,
    pub height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
}

impl fmt::Debug for GifSearchResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GifSearchResult")
            .field("id_len", &self.id.len())
            .field("title", &"GifTitle(..)")
            .field("media_url", &"GifUrl(..)")
            .field("preview_url", &"GifUrl(..)")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("preview_width", &self.preview_width)
            .field("preview_height", &self.preview_height)
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GifPickerSearchState {
    #[default]
    Idle,
    Loading {
        request_id: u64,
        query_kind: GifQueryKind,
    },
    /// A continuation page is in flight; the already loaded results stay
    /// visible and are replaced only by a fresh query or reset.
    LoadingMore {
        request_id: u64,
        query_kind: GifQueryKind,
        results: Vec<GifSearchResult>,
        has_more: bool,
        next_offset: u32,
        requested_offset: u32,
    },
    Ready {
        request_id: u64,
        query_kind: GifQueryKind,
        results: Vec<GifSearchResult>,
        has_more: bool,
        next_offset: u32,
    },
    Failed {
        request_id: u64,
        query_kind: GifQueryKind,
        failure_kind: GifPickerFailureKind,
    },
}

impl fmt::Debug for GifPickerSearchState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => formatter.write_str("GifPickerSearchState::Idle"),
            Self::Loading {
                request_id,
                query_kind,
            } => formatter
                .debug_struct("GifPickerSearchState::Loading")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .finish(),
            Self::LoadingMore {
                request_id,
                query_kind,
                results,
                has_more,
                next_offset,
                requested_offset,
            } => formatter
                .debug_struct("GifPickerSearchState::LoadingMore")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .field("result_count", &results.len())
                .field("has_more", has_more)
                .field("next_offset", next_offset)
                .field("requested_offset", requested_offset)
                .finish(),
            Self::Ready {
                request_id,
                query_kind,
                results,
                has_more,
                next_offset,
            } => formatter
                .debug_struct("GifPickerSearchState::Ready")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .field("result_count", &results.len())
                .field("has_more", has_more)
                .field("next_offset", next_offset)
                .finish(),
            Self::Failed {
                request_id,
                query_kind,
                failure_kind,
            } => formatter
                .debug_struct("GifPickerSearchState::Failed")
                .field("request_id", request_id)
                .field("query_kind", query_kind)
                .field("failure_kind", failure_kind)
                .finish(),
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GifRemoteMediaState {
    Pending,
    Ready {
        /// Opaque Rust thumbnail cache reference (`gif-remote/<16-hex>`).
        source_ref: String,
        width: Option<u32>,
        height: Option<u32>,
        byte_count: u64,
    },
    Failed {
        failure_kind: GifPickerFailureKind,
    },
}

impl fmt::Debug for GifRemoteMediaState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => formatter.write_str("GifRemoteMediaState::Pending"),
            Self::Ready {
                width,
                height,
                byte_count,
                ..
            } => formatter
                .debug_struct("GifRemoteMediaState::Ready")
                .field("source_ref", &"ThumbnailRef(..)")
                .field("width", width)
                .field("height", height)
                .field("byte_count", byte_count)
                .finish(),
            Self::Failed { failure_kind } => formatter
                .debug_struct("GifRemoteMediaState::Failed")
                .field("failure_kind", failure_kind)
                .finish(),
        }
    }
}

/// Rust-owned runtime state for the opt-in GIF picker and remote GIF media cache.
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GifPickerState {
    /// Whether the credential store holds an API key for the active provider.
    pub api_key_configured: bool,
    pub key_mutation: GifPickerKeyMutation,
    pub search: GifPickerSearchState,
    /// Remote GIF fetch statuses keyed by canonical provider HTTPS URL.
    pub media_cache: BTreeMap<String, GifRemoteMediaState>,
    /// Least-recently-used order of `media_cache` keys (#2605); bookkeeping,
    /// never serialized and never part of equality.
    #[serde(skip)]
    pub media_cache_recency: super::MetadataRecency,
}

impl fmt::Debug for GifPickerState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GifPickerState")
            .field("api_key_configured", &self.api_key_configured)
            .field("key_mutation", &self.key_mutation)
            .field("search", &self.search)
            .field("media_cache_count", &self.media_cache.len())
            .finish()
    }
}
