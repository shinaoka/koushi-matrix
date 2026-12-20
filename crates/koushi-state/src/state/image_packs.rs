//! Custom emoji and sticker image packs state (MSC2545 / `im.ponies`, #52).
//!
//! Models account-level `im.ponies.user_emotes` global `account_data` and
//! per-room `m.image_pack` (with read-only fallback to `im.ponies.room_emotes`)
//! room state events, plus MSC2545 shortcode resolution for the composer and
//! reactions.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

use super::profile::AvatarThumbnailState;

/// Maximum length of a canonical custom-emoji / sticker shortcode.
pub const MAX_IMAGE_PACK_SHORTCODE_LEN: usize = 64;

/// Usage flags for an image pack or image entry (MSC2545).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImagePackUsage {
    Emoticon,
    Sticker,
}

/// Ownership scope of an image pack.
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImagePackScope {
    /// Global account-data pack (`im.ponies.user_emotes`).
    Account,
    /// Per-room state event pack (`m.image_pack`, keyed by `state_key`).
    Room {
        room_id: String,
        #[serde(default)]
        state_key: String,
    },
}

impl fmt::Debug for ImagePackScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Account => formatter.write_str("Account"),
            Self::Room { .. } => formatter
                .debug_struct("Room")
                .field("room_id", &"RoomId(..)")
                .field("state_key", &"StateKey(..)")
                .finish(),
        }
    }
}

/// Optional pack-level metadata (`pack` object in MSC2545).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePackInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<ImagePackUsage>,
}

impl fmt::Debug for ImagePackInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImagePackInfo")
            .field("has_display_name", &self.display_name.is_some())
            .field("has_avatar_url", &self.avatar_url.is_some())
            .field("has_attribution", &self.attribution.is_some())
            .field("usage", &self.usage)
            .finish()
    }
}

/// Optional image metadata (`info` object in MSC2545 / `m.sticker`).
#[derive(Clone, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePackImageInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mimetype: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// One image entry inside an image pack (`images.<shortcode>` in MSC2545).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePackImage {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<ImagePackImageInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<ImagePackUsage>,
}

impl fmt::Debug for ImagePackImage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImagePackImage")
            .field("url", &"MxcUri(..)")
            .field("has_body", &self.body.is_some())
            .field("info", &self.info)
            .field("usage", &self.usage)
            .finish()
    }
}

/// A complete MSC2545 image pack owned by Rust state.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePack {
    pub scope: ImagePackScope,
    #[serde(default)]
    pub pack: ImagePackInfo,
    #[serde(default)]
    pub images: BTreeMap<String, ImagePackImage>,
}

impl fmt::Debug for ImagePack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImagePack")
            .field("scope", &self.scope)
            .field("pack", &self.pack)
            .field("image_count", &self.images.len())
            .finish()
    }
}

/// Standard MSC2545 wire / import-export JSON payload (`{ pack, images }`).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePackExportPayload {
    #[serde(default)]
    pub pack: ImagePackInfo,
    #[serde(default)]
    pub images: BTreeMap<String, ImagePackImage>,
}

impl fmt::Debug for ImagePackExportPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImagePackExportPayload")
            .field("pack", &self.pack)
            .field("image_count", &self.images.len())
            .finish()
    }
}

/// A custom emoji resolved from Rust-owned image packs.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolvedCustomEmoji {
    pub shortcode: String,
    pub url: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<ImagePackImageInfo>,
    pub pack_scope: ImagePackScope,
}

impl fmt::Debug for ResolvedCustomEmoji {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedCustomEmoji")
            .field("shortcode", &"Shortcode(..)")
            .field("url", &"MxcUri(..)")
            .field("body", &"Body(..)")
            .field("info", &self.info)
            .field("pack_scope", &self.pack_scope)
            .finish()
    }
}

/// One picker-ready image entry projected by Rust (`effective_image_usage` and
/// `body` fallback already resolved by Rust).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolvedImagePackEntry {
    pub shortcode: String,
    pub body: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<ImagePackImageInfo>,
    pub effective_usage: Vec<ImagePackUsage>,
}

impl fmt::Debug for ResolvedImagePackEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedImagePackEntry")
            .field("shortcode", &"Shortcode(..)")
            .field("body", &"Body(..)")
            .field("url", &"MxcUri(..)")
            .field("info", &self.info)
            .field("effective_usage", &self.effective_usage)
            .finish()
    }
}

/// One picker-ready pack section resolved by Rust in MSC2545 pack order.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolvedImagePackSection {
    pub id: String,
    pub scope: ImagePackScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub items: Vec<ResolvedImagePackEntry>,
}

impl fmt::Debug for ResolvedImagePackSection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedImagePackSection")
            .field("id", &"PackId(..)")
            .field("scope", &self.scope)
            .field("has_display_name", &self.display_name.is_some())
            .field("item_count", &self.items.len())
            .finish()
    }
}

/// Reverse-lookup result for a custom-emoji `mxc://` URI resolved by Rust.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolvedMxcEmoji {
    pub shortcode: String,
    pub body: String,
}

impl fmt::Debug for ResolvedMxcEmoji {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedMxcEmoji")
            .field("shortcode", &"Shortcode(..)")
            .field("body", &"Body(..)")
            .finish()
    }
}

/// Rust-resolved picker sections and `mxc://` lookup map for one room context
/// (or the account-only default when a room has no room-level packs).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ResolvedRoomImagePacks {
    #[serde(default)]
    pub emoticon_sections: Vec<ResolvedImagePackSection>,
    #[serde(default)]
    pub sticker_sections: Vec<ResolvedImagePackSection>,
    #[serde(default)]
    pub mxc_lookup: BTreeMap<String, ResolvedMxcEmoji>,
}

impl fmt::Debug for ResolvedRoomImagePacks {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedRoomImagePacks")
            .field("emoticon_section_count", &self.emoticon_sections.len())
            .field("sticker_section_count", &self.sticker_sections.len())
            .field("mxc_lookup_count", &self.mxc_lookup.len())
            .finish()
    }
}

/// Rust-owned resolved view of `ImagePacksState` consumed directly by UI
/// pickers and reaction renderers so React never re-implements MSC2545
/// usage defaults or room/account precedence (#52).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePacksResolvedView {
    #[serde(default)]
    pub default: ResolvedRoomImagePacks,
    #[serde(default)]
    pub by_room: BTreeMap<String, ResolvedRoomImagePacks>,
}

impl fmt::Debug for ImagePacksResolvedView {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ImagePacksResolvedView")
            .field("default", &self.default)
            .field("room_count", &self.by_room.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImagePacksFailureKind {
    SessionRequired,
    InvalidRoomId,
    InvalidShortcode,
    InvalidMxcUri,
    InvalidImportJson,
    PackNotFound,
    PackAlreadyExists,
    ImageNotFound,
    ShortcodeAlreadyExists,
    InvalidImage,
    Forbidden,
    Network,
    Server,
    Sdk,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImagePacksLoadState {
    #[default]
    Idle,
    Loading {
        request_id: u64,
    },
    Loaded,
    Failed {
        request_id: u64,
        failure_kind: ImagePacksFailureKind,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImagePacksOperation {
    CreatePack,
    DeletePack,
    AddImage,
    RemoveImage,
    SetShortcode,
    ImportPack,
    ExportPack,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImagePacksOperationState {
    #[default]
    Idle,
    Working {
        request_id: u64,
        operation: ImagePacksOperation,
    },
    Succeeded {
        request_id: u64,
        operation: ImagePacksOperation,
    },
    Failed {
        request_id: u64,
        operation: ImagePacksOperation,
        failure_kind: ImagePacksFailureKind,
    },
}

/// One in-flight image-pack mutation awaiting settlement.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePacksPendingMutation {
    pub request_id: u64,
    pub operation: ImagePacksOperation,
}

/// Rust-owned state slice for custom emoji and sticker image packs (#52).
#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImagePacksState {
    #[serde(default)]
    pub load: ImagePacksLoadState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_pack: Option<ImagePack>,
    /// Per-room `m.image_pack` packs keyed by `room_id`, sorted by `state_key`.
    #[serde(default)]
    pub room_packs: BTreeMap<String, Vec<ImagePack>>,
    /// Renderable thumbnail state per `mxc://` URI for pack images, custom
    /// emoji, and reactions.
    #[serde(default)]
    pub thumbnails: BTreeMap<String, AvatarThumbnailState>,
    /// Least-recently-used order of `thumbnails` keys (#2605); bookkeeping,
    /// never serialized and never part of equality.
    #[serde(skip)]
    pub thumbnail_recency: super::MetadataRecency,
    #[serde(default)]
    pub operation: ImagePacksOperationState,
    #[serde(default)]
    pub pending_mutations: Vec<ImagePacksPendingMutation>,
}

impl ImagePacksState {
    /// Return packs visible in `room_id` in MSC2545 resolution order:
    /// active room packs -> account pack -> other loaded room packs.
    pub fn packs_in_resolution_order(&self, room_id: Option<&str>) -> Vec<&ImagePack> {
        let mut ordered = Vec::new();
        if let Some(active_room) = room_id
            && let Some(packs) = self.room_packs.get(active_room)
        {
            ordered.extend(packs.iter());
        }
        if let Some(account_pack) = &self.account_pack {
            ordered.push(account_pack);
        }
        for (rid, packs) in &self.room_packs {
            if Some(rid.as_str()) == room_id {
                continue;
            }
            ordered.extend(packs.iter());
        }
        ordered
    }
}

impl fmt::Debug for ImagePacksState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let room_pack_count: usize = self.room_packs.values().map(Vec::len).sum();
        formatter
            .debug_struct("ImagePacksState")
            .field("load", &self.load)
            .field("has_account_pack", &self.account_pack.is_some())
            .field("room_count", &self.room_packs.len())
            .field("room_pack_count", &room_pack_count)
            .field("thumbnail_count", &self.thumbnails.len())
            .field("operation", &self.operation)
            .field("pending_mutation_count", &self.pending_mutations.len())
            .finish()
    }
}

pub fn validate_image_pack_scope(scope: &ImagePackScope) -> Result<(), ImagePacksFailureKind> {
    match scope {
        ImagePackScope::Account => Ok(()),
        ImagePackScope::Room { room_id, state_key } => {
            if !room_id.starts_with('!')
                || room_id.len() <= 1
                || room_id
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control())
            {
                return Err(ImagePacksFailureKind::InvalidRoomId);
            }
            if state_key.chars().any(char::is_control) {
                return Err(ImagePacksFailureKind::InvalidShortcode);
            }
            Ok(())
        }
    }
}

fn is_valid_shortcode_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+')
}

/// Normalize and validate a custom-emoji / sticker shortcode.
///
/// Strips surrounding whitespace and one optional pair of enclosing `:`
/// characters (so both `party_blob` and `:party_blob:` canonicalize to
/// `party_blob`), then enforces `1..=64` ASCII `[A-Za-z0-9_+-]` characters.
pub fn normalize_shortcode(raw: &str) -> Result<String, ImagePacksFailureKind> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix(':')
        .and_then(|rest| rest.strip_suffix(':'))
        .unwrap_or(trimmed);
    if stripped.is_empty()
        || stripped.len() > MAX_IMAGE_PACK_SHORTCODE_LEN
        || !stripped.chars().all(is_valid_shortcode_char)
    {
        return Err(ImagePacksFailureKind::InvalidShortcode);
    }
    Ok(stripped.to_owned())
}

/// Validate a Matrix content URI (`mxc://<server>/<media_id>`).
pub fn validate_mxc_uri(raw: &str) -> Result<String, ImagePacksFailureKind> {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("mxc://") else {
        return Err(ImagePacksFailureKind::InvalidMxcUri);
    };
    let Some((server, media_id)) = rest.split_once('/') else {
        return Err(ImagePacksFailureKind::InvalidMxcUri);
    };
    if server.is_empty()
        || media_id.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(ImagePacksFailureKind::InvalidMxcUri);
    }
    Ok(trimmed.to_owned())
}

pub fn normalize_usage(usage: Vec<ImagePackUsage>) -> Vec<ImagePackUsage> {
    let mut normalized = usage;
    normalized.sort();
    normalized.dedup();
    normalized
}

/// MSC2545 effective usage: image `usage` if non-empty, else pack `usage` if
/// non-empty, else `[ImagePackUsage::Emoticon]`.
pub fn effective_image_usage(pack: &ImagePack, image: &ImagePackImage) -> Vec<ImagePackUsage> {
    if !image.usage.is_empty() {
        return normalize_usage(image.usage.clone());
    }
    if !pack.pack.usage.is_empty() {
        return normalize_usage(pack.pack.usage.clone());
    }
    vec![ImagePackUsage::Emoticon]
}

fn image_pack_section_id(scope: &ImagePackScope) -> String {
    match scope {
        ImagePackScope::Account => "account".to_owned(),
        ImagePackScope::Room { room_id, state_key } => format!("room:{room_id}:{state_key}"),
    }
}

fn resolved_image_body(shortcode: &str, image: &ImagePackImage) -> String {
    image
        .body
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(shortcode)
        .to_owned()
}

fn build_resolved_sections(
    packs: &[&ImagePack],
    usage: ImagePackUsage,
) -> Vec<ResolvedImagePackSection> {
    let mut sections = Vec::new();
    for pack in packs {
        let mut items = Vec::new();
        for (shortcode, image) in &pack.images {
            let effective_usage = effective_image_usage(pack, image);
            if !effective_usage.contains(&usage) {
                continue;
            }
            items.push(ResolvedImagePackEntry {
                shortcode: shortcode.clone(),
                body: resolved_image_body(shortcode, image),
                url: image.url.clone(),
                info: image.info.clone(),
                effective_usage,
            });
        }
        if !items.is_empty() {
            sections.push(ResolvedImagePackSection {
                id: image_pack_section_id(&pack.scope),
                scope: pack.scope.clone(),
                display_name: pack
                    .pack
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
                items,
            });
        }
    }
    sections
}

fn build_mxc_lookup(
    state: &ImagePacksState,
    room_id: Option<&str>,
) -> BTreeMap<String, ResolvedMxcEmoji> {
    let mut lookup = BTreeMap::new();
    for pack in state.packs_in_resolution_order(room_id) {
        for (shortcode, image) in &pack.images {
            lookup
                .entry(image.url.clone())
                .or_insert_with(|| ResolvedMxcEmoji {
                    shortcode: shortcode.clone(),
                    body: resolved_image_body(shortcode, image),
                });
        }
    }
    lookup
}

fn resolve_room_image_packs(
    state: &ImagePacksState,
    room_id: Option<&str>,
) -> ResolvedRoomImagePacks {
    let mut picker_packs = Vec::new();
    if let Some(active_room) = room_id
        && let Some(packs) = state.room_packs.get(active_room)
    {
        picker_packs.extend(packs.iter());
    }
    if let Some(account_pack) = &state.account_pack {
        picker_packs.push(account_pack);
    }
    ResolvedRoomImagePacks {
        emoticon_sections: build_resolved_sections(&picker_packs, ImagePackUsage::Emoticon),
        sticker_sections: build_resolved_sections(&picker_packs, ImagePackUsage::Sticker),
        mxc_lookup: build_mxc_lookup(state, room_id),
    }
}

/// Build the Rust-owned resolved picker and `mxc://` lookup projection for
/// `ImagePacksState` (#52).
///
/// Picker sections follow active-room packs -> account pack and filter by
/// `effective_image_usage`; `mxc_lookup` follows `packs_in_resolution_order`
/// (active room -> account -> other loaded rooms). Rooms without entries in
/// `by_room` use `default`, which is identical because they have no room packs.
pub fn resolve_image_packs_view(state: &ImagePacksState) -> ImagePacksResolvedView {
    let default = resolve_room_image_packs(state, None);
    let by_room = state
        .room_packs
        .keys()
        .map(|room_id| {
            (
                room_id.clone(),
                resolve_room_image_packs(state, Some(room_id)),
            )
        })
        .collect();
    ImagePacksResolvedView { default, by_room }
}

pub fn normalize_image_pack(mut pack: ImagePack) -> ImagePack {
    pack.pack.display_name = pack
        .pack
        .display_name
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    pack.pack.attribution = pack
        .pack
        .attribution
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    pack.pack.avatar_url = pack
        .pack
        .avatar_url
        .and_then(|url| validate_mxc_uri(&url).ok());
    pack.pack.usage = normalize_usage(pack.pack.usage);

    let mut clean_images = BTreeMap::new();
    for (raw_shortcode, mut image) in pack.images {
        let Ok(shortcode) = normalize_shortcode(&raw_shortcode) else {
            continue;
        };
        let Ok(url) = validate_mxc_uri(&image.url) else {
            continue;
        };
        image.url = url;
        image.body = image
            .body
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        image.usage = normalize_usage(image.usage);
        clean_images.insert(shortcode, image);
    }
    pack.images = clean_images;
    pack
}

/// Convert an `ImagePack` into its canonical MSC2545 export payload.
pub fn image_pack_to_export_payload(pack: &ImagePack) -> ImagePackExportPayload {
    let normalized = normalize_image_pack(pack.clone());
    ImagePackExportPayload {
        pack: normalized.pack,
        images: normalized.images,
    }
}

/// Canonicalize an `ImagePackExportPayload`, dropping invalid shortcodes or URLs.
pub fn normalize_image_pack_export_payload(
    payload: ImagePackExportPayload,
) -> ImagePackExportPayload {
    image_pack_to_export_payload(&ImagePack {
        scope: ImagePackScope::Account,
        pack: payload.pack,
        images: payload.images,
    })
}

/// Build a normalized `ImagePack` for `scope` from a parsed export payload.
pub fn image_pack_from_export_payload(
    scope: ImagePackScope,
    payload: ImagePackExportPayload,
) -> Result<ImagePack, ImagePacksFailureKind> {
    validate_image_pack_scope(&scope)?;
    Ok(normalize_image_pack(ImagePack {
        scope,
        pack: payload.pack,
        images: payload.images,
    }))
}

pub fn apply_add_image_to_pack(
    pack: &mut ImagePack,
    shortcode: &str,
    mut image: ImagePackImage,
) -> Result<(), ImagePacksFailureKind> {
    let shortcode = normalize_shortcode(shortcode)?;
    image.url = validate_mxc_uri(&image.url)?;
    image.body = image
        .body
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    image.usage = normalize_usage(image.usage);
    pack.images.insert(shortcode, image);
    Ok(())
}

pub fn apply_remove_image_from_pack(
    pack: &mut ImagePack,
    shortcode: &str,
) -> Result<(), ImagePacksFailureKind> {
    let shortcode = normalize_shortcode(shortcode)?;
    if pack.images.remove(&shortcode).is_none() {
        return Err(ImagePacksFailureKind::ImageNotFound);
    }
    Ok(())
}

pub fn apply_set_shortcode_in_pack(
    pack: &mut ImagePack,
    old_shortcode: &str,
    new_shortcode: &str,
) -> Result<(), ImagePacksFailureKind> {
    let old_key = normalize_shortcode(old_shortcode)?;
    let new_key = normalize_shortcode(new_shortcode)?;
    if old_key == new_key {
        if !pack.images.contains_key(&old_key) {
            return Err(ImagePacksFailureKind::ImageNotFound);
        }
        return Ok(());
    }
    if pack.images.contains_key(&new_key) {
        return Err(ImagePacksFailureKind::ShortcodeAlreadyExists);
    }
    let Some(entry) = pack.images.remove(&old_key) else {
        return Err(ImagePacksFailureKind::ImageNotFound);
    };
    pack.images.insert(new_key, entry);
    Ok(())
}

/// Resolve `:shortcode:` (or bare `shortcode`) to an `Emoticon`-eligible pack
/// image following MSC2545 precedence.
pub fn resolve_custom_emoji_shortcode(
    state: &ImagePacksState,
    room_id: Option<&str>,
    raw_shortcode: &str,
) -> Option<ResolvedCustomEmoji> {
    let shortcode = normalize_shortcode(raw_shortcode).ok()?;
    for pack in state.packs_in_resolution_order(room_id) {
        if let Some(image) = pack.images.get(&shortcode)
            && effective_image_usage(pack, image).contains(&ImagePackUsage::Emoticon)
        {
            return Some(ResolvedCustomEmoji {
                body: image.body.clone().unwrap_or_else(|| shortcode.clone()),
                shortcode,
                url: image.url.clone(),
                info: image.info.clone(),
                pack_scope: pack.scope.clone(),
            });
        }
    }
    None
}

/// Reverse lookup a custom emoji by `mxc://` URI (for reaction display and
/// preview enrichment).
pub fn resolve_custom_emoji_by_mxc(
    state: &ImagePacksState,
    room_id: Option<&str>,
    mxc_uri: &str,
) -> Option<ResolvedCustomEmoji> {
    let mxc_uri = validate_mxc_uri(mxc_uri).ok()?;
    for pack in state.packs_in_resolution_order(room_id) {
        for (shortcode, image) in &pack.images {
            if image.url == mxc_uri {
                return Some(ResolvedCustomEmoji {
                    body: image.body.clone().unwrap_or_else(|| shortcode.clone()),
                    shortcode: shortcode.clone(),
                    url: image.url.clone(),
                    info: image.info.clone(),
                    pack_scope: pack.scope.clone(),
                });
            }
        }
    }
    None
}

/// Resolve a reaction key before sending `m.reaction`.
///
/// If `raw_key` is a `:shortcode:` token matching an `Emoticon`-eligible pack
/// image, returns its `mxc://` URI (per MSC2545). Otherwise returns `raw_key`
/// unchanged (preserving Unicode emoji and arbitrary keys).
pub fn resolve_reaction_key_for_send(
    state: &ImagePacksState,
    room_id: Option<&str>,
    raw_key: &str,
) -> String {
    let trimmed = raw_key.trim();
    if trimmed.len() >= 3
        && trimmed.starts_with(':')
        && trimmed.ends_with(':')
        && let Some(resolved) = resolve_custom_emoji_shortcode(state, room_id, trimmed)
    {
        return resolved.url;
    }
    raw_key.to_owned()
}

fn escape_html_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_plain_text_to_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("<br>"),
            _ => out.push(ch),
        }
    }
    out
}

fn custom_emoji_img_html(resolved: &ResolvedCustomEmoji) -> String {
    let src = escape_html_attr(&resolved.url);
    let alt = escape_html_attr(&format!(":{}:", resolved.shortcode));
    format!("<img data-mx-emoticon=\"\" src=\"{src}\" alt=\"{alt}\" title=\"{alt}\" height=\"32\">")
}

/// Rewrite `:shortcode:` tokens inside HTML text nodes (skipping tags,
/// attributes, and `<code>`/`<pre>` subtrees) into MSC2545 `<img
/// data-mx-emoticon>` tags.
pub fn resolve_composer_shortcodes_in_html(
    html: &str,
    state: &ImagePacksState,
    room_id: Option<&str>,
) -> (String, Vec<ResolvedCustomEmoji>) {
    let mut out = String::with_capacity(html.len());
    let mut resolved = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0usize;
    let mut code_depth = 0usize;
    let mut pre_depth = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Find end of HTML tag and copy verbatim.
            if let Some(rel_end) = html[i..].find('>') {
                let tag = &html[i..=i + rel_end];
                out.push_str(tag);
                update_code_pre_depth(tag, &mut code_depth, &mut pre_depth);
                i += rel_end + 1;
                continue;
            }
            out.push_str(&html[i..]);
            break;
        }

        let next_tag = html[i..].find('<').map_or(bytes.len(), |off| i + off);
        let text_slice = &html[i..next_tag];
        if code_depth > 0 || pre_depth > 0 {
            out.push_str(text_slice);
        } else {
            rewrite_text_shortcodes(text_slice, state, room_id, &mut out, &mut resolved);
        }
        i = next_tag;
    }

    (out, resolved)
}

fn update_code_pre_depth(tag: &str, code_depth: &mut usize, pre_depth: &mut usize) {
    let inner = tag
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or("")
        .trim();
    if inner.is_empty() || inner.starts_with('!') || inner.starts_with('?') {
        return;
    }
    let self_closing = inner.ends_with('/');
    let (closing, rest) = match inner.strip_prefix('/') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, inner),
    };
    let name: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if self_closing {
        return;
    }
    match (name.as_str(), closing) {
        ("code", false) => *code_depth += 1,
        ("code", true) => *code_depth = code_depth.saturating_sub(1),
        ("pre", false) => *pre_depth += 1,
        ("pre", true) => *pre_depth = pre_depth.saturating_sub(1),
        _ => {}
    }
}

fn rewrite_text_shortcodes(
    text: &str,
    state: &ImagePacksState,
    room_id: Option<&str>,
    out: &mut String,
    resolved: &mut Vec<ResolvedCustomEmoji>,
) {
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel_colon) = text[pos..].find(':') else {
            out.push_str(&text[pos..]);
            break;
        };
        let colon_pos = pos + rel_colon;
        out.push_str(&text[pos..colon_pos]);

        let candidate_start = colon_pos + 1;
        let mut scan = candidate_start;
        while scan < bytes.len()
            && scan - candidate_start < MAX_IMAGE_PACK_SHORTCODE_LEN
            && is_valid_shortcode_char(bytes[scan] as char)
        {
            scan += 1;
        }

        if scan > candidate_start
            && scan < bytes.len()
            && bytes[scan] == b':'
            && let Some(emoji) =
                resolve_custom_emoji_shortcode(state, room_id, &text[candidate_start..scan])
        {
            out.push_str(&custom_emoji_img_html(&emoji));
            resolved.push(emoji);
            pos = scan + 1;
            continue;
        }

        out.push(':');
        pos = colon_pos + 1;
    }
}

/// Resolve custom emoji shortcodes in a composer document's plain/formatted
/// representation.
///
/// Returns `(formatted_body, resolved_custom_emojis)`:
/// - If `formatted_html` is `Some(html)`, rewrites `:shortcode:` outside tags
///   and `<code>`/`<pre>`.
/// - If `formatted_html` is `None`, generates MSC2545 formatted HTML only when
///   at least one `:shortcode:` resolves.
pub fn resolve_composer_document_custom_emojis(
    plain_body: &str,
    formatted_html: Option<String>,
    state: &ImagePacksState,
    room_id: Option<&str>,
) -> (Option<String>, Vec<ResolvedCustomEmoji>) {
    match formatted_html {
        Some(html) => {
            let (rewritten, resolved) = resolve_composer_shortcodes_in_html(&html, state, room_id);
            (Some(rewritten), resolved)
        }
        None => {
            if !plain_body.contains(':') {
                return (None, Vec::new());
            }
            let escaped = escape_plain_text_to_html(plain_body);
            let (rewritten, resolved) =
                resolve_composer_shortcodes_in_html(&escaped, state, room_id);
            if resolved.is_empty() {
                (None, Vec::new())
            } else {
                (Some(rewritten), resolved)
            }
        }
    }
}

/// Resolve custom emoji shortcodes in raw composer text using the same
/// Markdown and slash-command formatting pipeline as the send path so
/// `:shortcode:` inside inline code or fenced code blocks is never advertised
/// as a resolved chip (#52).
pub fn resolve_composer_text_custom_emojis(
    text: &str,
    formatting_options: crate::ComposerFormattingOptions,
    state: &ImagePacksState,
    room_id: Option<&str>,
) -> Vec<ResolvedCustomEmoji> {
    if !text.contains(':') {
        return Vec::new();
    }
    match crate::resolve_composer_send_intent_with_options(
        text,
        crate::MentionIntent::default(),
        formatting_options,
    ) {
        crate::ComposerSendIntent::Message { draft } => {
            resolve_composer_document_custom_emojis(
                &draft.plain_body,
                draft.formatted_body,
                state,
                room_id,
            )
            .1
        }
        crate::ComposerSendIntent::SlashCommand {
            command: crate::SlashCommandIntent::Me { body },
        } => {
            let draft = crate::build_formatted_message_draft_with_options(
                body,
                crate::MentionIntent::default(),
                formatting_options,
            );
            resolve_composer_document_custom_emojis(
                &draft.plain_body,
                draft.formatted_body,
                state,
                room_id,
            )
            .1
        }
        crate::ComposerSendIntent::SlashCommand { .. }
        | crate::ComposerSendIntent::LocalFailure { .. } => Vec::new(),
    }
}
