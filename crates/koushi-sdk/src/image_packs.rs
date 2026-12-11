//! Matrix persistence for MSC2545 / `im.ponies` image packs and `m.sticker` (#52).
//!
//! - Account-level pack: global `account_data` event `im.ponies.user_emotes`.
//! - Per-room packs: room state events `m.image_pack` (keyed by `state_key`),
//!   with read-only fallback to legacy `im.ponies.room_emotes`.

use std::collections::BTreeMap;

use crate::MatrixClientSession;
use koushi_state::{
    ImagePack, ImagePackExportPayload, ImagePackImage, ImagePackImageInfo, ImagePackInfo,
    ImagePackScope, ImagePackUsage, ImagePacksFailureKind, apply_add_image_to_pack,
    apply_remove_image_from_pack, apply_set_shortcode_in_pack, image_pack_to_export_payload,
    normalize_image_pack, normalize_shortcode, normalize_usage, validate_image_pack_scope,
    validate_mxc_uri,
};
use matrix_sdk::ruma::{
    OwnedMxcUri, RoomId, UInt,
    api::client::state::{get_state_event_for_key, get_state_events},
    events::{
        AnyGlobalAccountDataEventContent, GlobalAccountDataEventType, StateEventType,
        room::ImageInfo, sticker::StickerEventContent,
    },
    serde::Raw,
};

/// Matrix global account-data event type for user custom emoji/sticker packs (MSC2545).
pub const USER_EMOTES_ACCOUNT_DATA_TYPE: &str = "im.ponies.user_emotes";
/// Matrix room state event type for per-room image packs (MSC2545).
pub const ROOM_IMAGE_PACK_STATE_TYPE: &str = "m.image_pack";
/// Legacy room state event type for per-room image packs (read-only fallback).
pub const LEGACY_ROOM_EMOTES_STATE_TYPE: &str = "im.ponies.room_emotes";
/// Maximum upload size in bytes for a pack image (matches renderable thumbnail cap).
pub const MAX_IMAGE_PACK_UPLOAD_BYTES: usize = 2 * 1024 * 1024;

fn user_emotes_event_type() -> GlobalAccountDataEventType {
    GlobalAccountDataEventType::from(USER_EMOTES_ACCOUNT_DATA_TYPE.to_owned())
}

/// Leniently parse MSC2545 pack content (`{ pack, images }`).
///
/// Drops malformed image entries (bad shortcode, missing/invalid `mxc://` URL,
/// non-object entry) instead of failing the whole pack read.
pub fn parse_image_pack_value(
    value: serde_json::Value,
) -> Result<ImagePackExportPayload, ImagePacksFailureKind> {
    let serde_json::Value::Object(mut obj) = value else {
        return Err(ImagePacksFailureKind::InvalidImportJson);
    };

    let pack_info = match obj.remove("pack") {
        Some(serde_json::Value::Object(pack_obj)) => {
            let display_name = pack_obj
                .get("display_name")
                .and_then(serde_json::Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let avatar_url = pack_obj
                .get("avatar_url")
                .and_then(serde_json::Value::as_str)
                .and_then(|s| validate_mxc_uri(s).ok());
            let attribution = pack_obj
                .get("attribution")
                .and_then(serde_json::Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let usage = parse_usage_field(pack_obj.get("usage"));
            ImagePackInfo {
                display_name,
                avatar_url,
                attribution,
                usage,
            }
        }
        _ => ImagePackInfo::default(),
    };

    let mut images = BTreeMap::new();
    if let Some(serde_json::Value::Object(raw_images)) = obj.remove("images") {
        for (raw_shortcode, entry) in raw_images {
            let Ok(shortcode) = normalize_shortcode(&raw_shortcode) else {
                continue;
            };
            let serde_json::Value::Object(entry_obj) = entry else {
                continue;
            };
            let Some(url) = entry_obj
                .get("url")
                .and_then(serde_json::Value::as_str)
                .and_then(|u| validate_mxc_uri(u).ok())
            else {
                continue;
            };
            let body = entry_obj
                .get("body")
                .and_then(serde_json::Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let info = entry_obj
                .get("info")
                .and_then(serde_json::Value::as_object)
                .map(|info_obj| ImagePackImageInfo {
                    mimetype: info_obj
                        .get("mimetype")
                        .and_then(serde_json::Value::as_str)
                        .map(ToOwned::to_owned),
                    w: info_obj.get("w").and_then(serde_json::Value::as_u64),
                    h: info_obj.get("h").and_then(serde_json::Value::as_u64),
                    size: info_obj.get("size").and_then(serde_json::Value::as_u64),
                });
            let usage = parse_usage_field(entry_obj.get("usage"));
            images.insert(
                shortcode,
                ImagePackImage {
                    url,
                    body,
                    info,
                    usage,
                },
            );
        }
    }

    Ok(ImagePackExportPayload {
        pack: pack_info,
        images,
    })
}

fn parse_usage_field(value: Option<&serde_json::Value>) -> Vec<ImagePackUsage> {
    let Some(serde_json::Value::Array(items)) = value else {
        return Vec::new();
    };
    let parsed = items
        .iter()
        .filter_map(|v| match v.as_str() {
            Some("emoticon") => Some(ImagePackUsage::Emoticon),
            Some("sticker") => Some(ImagePackUsage::Sticker),
            _ => None,
        })
        .collect();
    normalize_usage(parsed)
}

pub fn parse_image_pack_json(raw: &str) -> Result<ImagePackExportPayload, ImagePacksFailureKind> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| ImagePacksFailureKind::InvalidImportJson)?;
    parse_image_pack_value(value)
}

pub fn serialize_image_pack_json(pack: &ImagePack) -> Result<String, ImagePacksFailureKind> {
    let payload = image_pack_to_export_payload(pack);
    serde_json::to_string_pretty(&payload).map_err(|_| ImagePacksFailureKind::Sdk)
}

fn is_empty_pack_content(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => !map.contains_key("images") && !map.contains_key("pack"),
        _ => true,
    }
}

/// Fetch account-level `im.ponies.user_emotes` global `account_data`.
///
/// Missing or empty account data returns `Ok(None)`.
pub async fn get_user_emotes_pack(
    session: &MatrixClientSession,
) -> Result<Option<ImagePack>, ImagePacksFailureKind> {
    let raw = session
        .client()
        .account()
        .fetch_account_data(user_emotes_event_type())
        .await
        .map_err(|error| classify_image_packs_sdk_error(&error))?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let content = raw
        .deserialize_as_unchecked::<serde_json::Value>()
        .map_err(|_| ImagePacksFailureKind::Sdk)?;
    if is_empty_pack_content(&content) {
        return Ok(None);
    }
    let payload = parse_image_pack_value(content)?;
    Ok(Some(normalize_image_pack(ImagePack {
        scope: ImagePackScope::Account,
        pack: payload.pack,
        images: payload.images,
    })))
}

/// Write account-level `im.ponies.user_emotes` global `account_data`.
pub async fn set_user_emotes_pack(
    session: &MatrixClientSession,
    pack: Option<&ImagePack>,
) -> Result<Option<ImagePack>, ImagePacksFailureKind> {
    let (normalized, raw_value) = match pack {
        Some(pack) => {
            let normalized = normalize_image_pack(ImagePack {
                scope: ImagePackScope::Account,
                pack: pack.pack.clone(),
                images: pack.images.clone(),
            });
            let payload = image_pack_to_export_payload(&normalized);
            let val = serde_json::to_value(&payload).map_err(|_| ImagePacksFailureKind::Sdk)?;
            (Some(normalized), val)
        }
        None => (None, serde_json::json!({})),
    };
    let raw: Raw<AnyGlobalAccountDataEventContent> = Raw::new(&raw_value)
        .map_err(|_| ImagePacksFailureKind::Sdk)?
        .cast_unchecked();
    session
        .client()
        .account()
        .set_account_data_raw(user_emotes_event_type(), raw)
        .await
        .map_err(|error| classify_image_packs_sdk_error(&error))?;
    Ok(normalized)
}

/// Fetch all per-room `m.image_pack` (and fallback `im.ponies.room_emotes`)
/// state events for `room_id` directly from the homeserver.
pub async fn get_room_image_packs(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<Vec<ImagePack>, ImagePacksFailureKind> {
    let parsed_room_id =
        RoomId::parse(room_id).map_err(|_| ImagePacksFailureKind::InvalidRoomId)?;
    let response = session
        .client()
        .send(get_state_events::v3::Request::new(parsed_room_id))
        .await
        .map_err(|error| classify_image_packs_http_error(&error))?;

    let mut primary_by_key: BTreeMap<String, ImagePack> = BTreeMap::new();
    let mut legacy_by_key: BTreeMap<String, ImagePack> = BTreeMap::new();

    for raw_event in response.room_state {
        let Ok(value) = raw_event.deserialize_as_unchecked::<serde_json::Value>() else {
            continue;
        };
        let Some(event_type) = value.get("type").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if event_type != ROOM_IMAGE_PACK_STATE_TYPE && event_type != LEGACY_ROOM_EMOTES_STATE_TYPE {
            continue;
        }
        let state_key = value
            .get("state_key")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let Some(content) = value.get("content").cloned() else {
            continue;
        };
        if is_empty_pack_content(&content) {
            continue;
        }
        let Ok(payload) = parse_image_pack_value(content) else {
            continue;
        };
        let pack = normalize_image_pack(ImagePack {
            scope: ImagePackScope::Room {
                room_id: room_id.to_owned(),
                state_key: state_key.clone(),
            },
            pack: payload.pack,
            images: payload.images,
        });
        if event_type == ROOM_IMAGE_PACK_STATE_TYPE {
            primary_by_key.insert(state_key, pack);
        } else {
            legacy_by_key.insert(state_key, pack);
        }
    }

    for (key, pack) in legacy_by_key {
        primary_by_key.entry(key).or_insert(pack);
    }

    Ok(primary_by_key.into_values().collect())
}

/// Read per-room `m.image_pack` (and fallback `im.ponies.room_emotes`) state
/// events for `room_id` from the SDK's synced local state store without making
/// any network requests (#52).
pub async fn get_cached_room_image_packs(
    session: &MatrixClientSession,
    room_id: &str,
) -> Result<Vec<ImagePack>, ImagePacksFailureKind> {
    let parsed_room_id =
        RoomId::parse(room_id).map_err(|_| ImagePacksFailureKind::InvalidRoomId)?;
    let Some(room) = session.client().get_room(&parsed_room_id) else {
        return Ok(Vec::new());
    };

    let mut primary_by_key: BTreeMap<String, ImagePack> = BTreeMap::new();
    let mut legacy_by_key: BTreeMap<String, ImagePack> = BTreeMap::new();

    for (event_type, is_primary) in [
        (ROOM_IMAGE_PACK_STATE_TYPE, true),
        (LEGACY_ROOM_EMOTES_STATE_TYPE, false),
    ] {
        let Ok(events) = room
            .get_state_events(StateEventType::from(event_type.to_owned()))
            .await
        else {
            continue;
        };
        for raw_event in events {
            let Ok(value) = serde_json::to_value(&raw_event) else {
                continue;
            };
            let state_key = value
                .get("state_key")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_owned();
            let Some(content) = value.get("content").cloned() else {
                continue;
            };
            if is_empty_pack_content(&content) {
                continue;
            }
            let Ok(payload) = parse_image_pack_value(content) else {
                continue;
            };
            let pack = normalize_image_pack(ImagePack {
                scope: ImagePackScope::Room {
                    room_id: room_id.to_owned(),
                    state_key: state_key.clone(),
                },
                pack: payload.pack,
                images: payload.images,
            });
            if is_primary {
                primary_by_key.insert(state_key, pack);
            } else {
                legacy_by_key.insert(state_key, pack);
            }
        }
    }

    for (key, pack) in legacy_by_key {
        primary_by_key.entry(key).or_insert(pack);
    }

    Ok(primary_by_key.into_values().collect())
}

/// Fetch one specific room `m.image_pack` state event directly from the homeserver.
pub async fn get_room_image_pack_for_key(
    session: &MatrixClientSession,
    room_id: &str,
    state_key: &str,
) -> Result<Option<ImagePack>, ImagePacksFailureKind> {
    let parsed_room_id =
        RoomId::parse(room_id).map_err(|_| ImagePacksFailureKind::InvalidRoomId)?;
    let response = session
        .client()
        .send(get_state_event_for_key::v3::Request::new(
            parsed_room_id,
            StateEventType::from(ROOM_IMAGE_PACK_STATE_TYPE.to_owned()),
            state_key.to_owned(),
        ))
        .await;
    match response {
        Ok(resp) => {
            let content = resp
                .into_content()
                .deserialize_as_unchecked::<serde_json::Value>()
                .map_err(|_| ImagePacksFailureKind::Sdk)?;
            if is_empty_pack_content(&content) {
                return Ok(None);
            }
            let payload = parse_image_pack_value(content)?;
            Ok(Some(normalize_image_pack(ImagePack {
                scope: ImagePackScope::Room {
                    room_id: room_id.to_owned(),
                    state_key: state_key.to_owned(),
                },
                pack: payload.pack,
                images: payload.images,
            })))
        }
        Err(http_error) => {
            if http_error
                .as_client_api_error()
                .is_some_and(|err| err.status_code.as_u16() == 404)
            {
                Ok(None)
            } else {
                Err(classify_image_packs_http_error(&http_error))
            }
        }
    }
}

/// Write (or clear with `{}`) a room `m.image_pack` state event.
pub async fn set_room_image_pack(
    session: &MatrixClientSession,
    room_id: &str,
    state_key: &str,
    pack: Option<&ImagePack>,
) -> Result<Option<ImagePack>, ImagePacksFailureKind> {
    let parsed_room_id =
        RoomId::parse(room_id).map_err(|_| ImagePacksFailureKind::InvalidRoomId)?;
    let room = session
        .client()
        .get_room(&parsed_room_id)
        .ok_or(ImagePacksFailureKind::PackNotFound)?;
    let (normalized, raw_value) = match pack {
        Some(pack) => {
            let normalized = normalize_image_pack(ImagePack {
                scope: ImagePackScope::Room {
                    room_id: room_id.to_owned(),
                    state_key: state_key.to_owned(),
                },
                pack: pack.pack.clone(),
                images: pack.images.clone(),
            });
            let payload = image_pack_to_export_payload(&normalized);
            let val = serde_json::to_value(&payload).map_err(|_| ImagePacksFailureKind::Sdk)?;
            (Some(normalized), val)
        }
        None => (None, serde_json::json!({})),
    };
    room.send_state_event_raw(ROOM_IMAGE_PACK_STATE_TYPE, state_key, raw_value)
        .await
        .map_err(|error| classify_image_packs_sdk_error(&error))?;
    Ok(normalized)
}

/// Fetch one pack by scope (`Account` or `Room`).
pub async fn get_image_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
) -> Result<Option<ImagePack>, ImagePacksFailureKind> {
    validate_image_pack_scope(scope)?;
    match scope {
        ImagePackScope::Account => get_user_emotes_pack(session).await,
        ImagePackScope::Room { room_id, state_key } => {
            get_room_image_pack_for_key(session, room_id, state_key).await
        }
    }
}

/// Write or delete one pack by scope.
pub async fn write_image_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
    pack: Option<&ImagePack>,
) -> Result<Option<ImagePack>, ImagePacksFailureKind> {
    validate_image_pack_scope(scope)?;
    match scope {
        ImagePackScope::Account => set_user_emotes_pack(session, pack).await,
        ImagePackScope::Room { room_id, state_key } => {
            set_room_image_pack(session, room_id, state_key, pack).await
        }
    }
}

/// Error returned by image-pack mutations, optionally carrying the latest
/// boxed server pack snapshot for state reconciliation.
pub type ImagePackMutationError = (ImagePacksFailureKind, Option<Option<Box<ImagePack>>>);

/// Create a pack at `scope`. Fails with `PackAlreadyExists` if one already exists.
pub async fn create_image_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
    display_name: String,
    attribution: Option<String>,
    usage: Vec<ImagePackUsage>,
) -> Result<ImagePack, ImagePackMutationError> {
    if let Err(kind) = validate_image_pack_scope(scope) {
        return Err((kind, None));
    }
    let existing = get_image_pack(session, scope)
        .await
        .map_err(|kind| (kind, None))?;
    if let Some(existing) = existing {
        return Err((
            ImagePacksFailureKind::PackAlreadyExists,
            Some(Some(Box::new(existing))),
        ));
    }
    let effective_usage = if usage.is_empty() {
        vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker]
    } else {
        normalize_usage(usage)
    };
    let pack = normalize_image_pack(ImagePack {
        scope: scope.clone(),
        pack: ImagePackInfo {
            display_name: Some(display_name),
            avatar_url: None,
            attribution,
            usage: effective_usage,
        },
        images: BTreeMap::new(),
    });
    let written = write_image_pack(session, scope, Some(&pack))
        .await
        .map_err(|kind| (kind, Some(None)))?;
    Ok(written.unwrap_or(pack))
}

/// Delete a pack at `scope`.
pub async fn delete_image_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
) -> Result<(), ImagePackMutationError> {
    if let Err(kind) = validate_image_pack_scope(scope) {
        return Err((kind, None));
    }
    let existing = get_image_pack(session, scope)
        .await
        .map_err(|kind| (kind, None))?;
    if existing.is_none() {
        return Err((ImagePacksFailureKind::PackNotFound, Some(None)));
    }
    write_image_pack(session, scope, None)
        .await
        .map_err(|kind| (kind, Some(existing.map(Box::new))))?;
    Ok(())
}

/// Read-modify-write: add or update an image in `scope`.
pub async fn add_image_to_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
    shortcode: &str,
    image: ImagePackImage,
) -> Result<ImagePack, ImagePackMutationError> {
    if let Err(kind) = validate_image_pack_scope(scope) {
        return Err((kind, None));
    }
    if let Err(kind) = normalize_shortcode(shortcode) {
        return Err((kind, None));
    }
    if let Err(kind) = validate_mxc_uri(&image.url) {
        return Err((kind, None));
    }
    let existing = get_image_pack(session, scope)
        .await
        .map_err(|kind| (kind, None))?;
    let Some(mut pack) = existing.clone() else {
        return Err((ImagePacksFailureKind::PackNotFound, Some(None)));
    };
    if let Err(kind) = apply_add_image_to_pack(&mut pack, shortcode, image) {
        return Err((kind, Some(existing.map(Box::new))));
    }
    let written = write_image_pack(session, scope, Some(&pack))
        .await
        .map_err(|kind| (kind, Some(existing.map(Box::new))))?;
    Ok(written.unwrap_or(pack))
}

/// Read-modify-write: remove an image from `scope`.
pub async fn remove_image_from_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
    shortcode: &str,
) -> Result<ImagePack, ImagePackMutationError> {
    if let Err(kind) = validate_image_pack_scope(scope) {
        return Err((kind, None));
    }
    if let Err(kind) = normalize_shortcode(shortcode) {
        return Err((kind, None));
    }
    let existing = get_image_pack(session, scope)
        .await
        .map_err(|kind| (kind, None))?;
    let Some(mut pack) = existing.clone() else {
        return Err((ImagePacksFailureKind::PackNotFound, Some(None)));
    };
    if let Err(kind) = apply_remove_image_from_pack(&mut pack, shortcode) {
        return Err((kind, Some(existing.map(Box::new))));
    }
    let written = write_image_pack(session, scope, Some(&pack))
        .await
        .map_err(|kind| (kind, Some(existing.map(Box::new))))?;
    Ok(written.unwrap_or(pack))
}

/// Read-modify-write: rename an image shortcode inside `scope`.
pub async fn set_shortcode_in_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
    old_shortcode: &str,
    new_shortcode: &str,
) -> Result<ImagePack, ImagePackMutationError> {
    if let Err(kind) = validate_image_pack_scope(scope) {
        return Err((kind, None));
    }
    if let Err(kind) = normalize_shortcode(old_shortcode) {
        return Err((kind, None));
    }
    if let Err(kind) = normalize_shortcode(new_shortcode) {
        return Err((kind, None));
    }
    let existing = get_image_pack(session, scope)
        .await
        .map_err(|kind| (kind, None))?;
    let Some(mut pack) = existing.clone() else {
        return Err((ImagePacksFailureKind::PackNotFound, Some(None)));
    };
    if let Err(kind) = apply_set_shortcode_in_pack(&mut pack, old_shortcode, new_shortcode) {
        return Err((kind, Some(existing.map(Box::new))));
    }
    let written = write_image_pack(session, scope, Some(&pack))
        .await
        .map_err(|kind| (kind, Some(existing.map(Box::new))))?;
    Ok(written.unwrap_or(pack))
}

/// Import MSC2545 JSON into `scope` (either replacing or merging into existing pack).
pub async fn import_image_pack(
    session: &MatrixClientSession,
    scope: &ImagePackScope,
    json: &str,
    replace: bool,
) -> Result<ImagePack, ImagePackMutationError> {
    if let Err(kind) = validate_image_pack_scope(scope) {
        return Err((kind, None));
    }
    let parsed = parse_image_pack_json(json).map_err(|kind| (kind, None))?;
    let existing = get_image_pack(session, scope)
        .await
        .map_err(|kind| (kind, None))?;
    let mut target = if replace || existing.is_none() {
        ImagePack {
            scope: scope.clone(),
            pack: parsed.pack,
            images: parsed.images,
        }
    } else {
        let mut merged = existing.clone().unwrap();
        if parsed.pack.display_name.is_some() && merged.pack.display_name.is_none() {
            merged.pack.display_name = parsed.pack.display_name;
        }
        if parsed.pack.attribution.is_some() && merged.pack.attribution.is_none() {
            merged.pack.attribution = parsed.pack.attribution;
        }
        if !parsed.pack.usage.is_empty() && merged.pack.usage.is_empty() {
            merged.pack.usage = parsed.pack.usage;
        }
        for (shortcode, image) in parsed.images {
            merged.images.insert(shortcode, image);
        }
        merged
    };
    target = normalize_image_pack(target);
    let written = write_image_pack(session, scope, Some(&target))
        .await
        .map_err(|kind| (kind, Some(existing.map(Box::new))))?;
    Ok(written.unwrap_or(target))
}

/// Upload raw image bytes to the homeserver media repository and return its `mxc://` URI.
pub async fn upload_image_pack_media(
    session: &MatrixClientSession,
    mime_type: &str,
    bytes: Vec<u8>,
) -> Result<String, ImagePacksFailureKind> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_PACK_UPLOAD_BYTES {
        return Err(ImagePacksFailureKind::InvalidImage);
    }
    let content_type = mime_type
        .parse::<mime::Mime>()
        .map_err(|_| ImagePacksFailureKind::InvalidImage)?;
    if content_type.type_() != mime::IMAGE {
        return Err(ImagePacksFailureKind::InvalidImage);
    }
    let response = session
        .client()
        .media()
        .upload(&content_type, bytes, None)
        .await
        .map_err(|error| classify_image_packs_sdk_error(&error))?;
    Ok(response.content_uri.to_string())
}

/// Build a Matrix `m.sticker` event content from pack image fields.
pub fn build_sticker_event_content(
    body: String,
    url: &str,
    info: Option<&ImagePackImageInfo>,
) -> Result<StickerEventContent, ImagePacksFailureKind> {
    let body = body.trim().to_owned();
    if body.is_empty() {
        return Err(ImagePacksFailureKind::InvalidImage);
    }
    let valid_url = validate_mxc_uri(url)?;
    let mxc = OwnedMxcUri::from(valid_url);
    let mut image_info = ImageInfo::new();
    if let Some(info) = info {
        image_info.mimetype = info.mimetype.clone();
        image_info.width = info.w.and_then(|v| UInt::try_from(v).ok());
        image_info.height = info.h.and_then(|v| UInt::try_from(v).ok());
        image_info.size = info.size.and_then(|v| UInt::try_from(v).ok());
    }
    Ok(StickerEventContent::new(body, image_info, mxc))
}

fn classify_image_packs_http_error(error: &matrix_sdk::HttpError) -> ImagePacksFailureKind {
    if error
        .as_client_api_error()
        .is_some_and(|client_error| client_error.status_code.as_u16() == 403)
        || matches!(
            error.client_api_error_kind(),
            Some(matrix_sdk::ruma::api::error::ErrorKind::Forbidden)
        )
    {
        ImagePacksFailureKind::Forbidden
    } else if error
        .as_client_api_error()
        .is_some_and(|client_error| client_error.status_code.is_server_error())
    {
        ImagePacksFailureKind::Server
    } else if error.as_client_api_error().is_none() {
        ImagePacksFailureKind::Network
    } else {
        ImagePacksFailureKind::Sdk
    }
}

fn classify_image_packs_sdk_error(error: &matrix_sdk::Error) -> ImagePacksFailureKind {
    match error {
        matrix_sdk::Error::Http(http_error) => classify_image_packs_http_error(http_error),
        matrix_sdk::Error::Timeout => ImagePacksFailureKind::Network,
        _ => ImagePacksFailureKind::Sdk,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_sticker_event_content, parse_image_pack_json, parse_image_pack_value,
        serialize_image_pack_json,
    };
    use koushi_state::{
        ImagePack, ImagePackImage, ImagePackImageInfo, ImagePackInfo, ImagePackScope,
        ImagePackUsage, ImagePacksFailureKind,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn lenient_pack_parse_drops_malformed_entries_and_keeps_valid_ones() {
        let parsed = parse_image_pack_value(json!({
            "pack": {
                "display_name": "Test Pack",
                "usage": ["emoticon", "sticker", "unknown_usage"]
            },
            "images": {
                "good_one": {
                    "url": "mxc://example.invalid/good1",
                    "body": "Good one",
                    "info": { "mimetype": "image/png", "w": 64, "h": 64, "size": 512 },
                    "usage": ["emoticon"]
                },
                "bad url": { "url": "mxc://example.invalid/space" },
                "not_mxc": { "url": "https://example.invalid/http.png" },
                "not_an_object": "garbage"
            }
        }))
        .expect("parse valid pack object");

        assert_eq!(parsed.pack.display_name.as_deref(), Some("Test Pack"));
        assert_eq!(
            parsed.pack.usage,
            vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker]
        );
        assert_eq!(parsed.images.len(), 1);
        assert_eq!(parsed.images["good_one"].url, "mxc://example.invalid/good1");
    }

    #[test]
    fn json_export_and_import_round_trip() {
        let mut images = BTreeMap::new();
        images.insert(
            "cat_blob".to_owned(),
            ImagePackImage {
                url: "mxc://example.invalid/cat".to_owned(),
                body: Some("Cat blob".to_owned()),
                info: Some(ImagePackImageInfo {
                    mimetype: Some("image/png".to_owned()),
                    w: Some(128),
                    h: Some(128),
                    size: Some(1024),
                }),
                usage: vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
            },
        );
        let pack = ImagePack {
            scope: ImagePackScope::Account,
            pack: ImagePackInfo {
                display_name: Some("Cats".to_owned()),
                avatar_url: None,
                attribution: Some("CC0".to_owned()),
                usage: vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
            },
            images,
        };
        let raw = serialize_image_pack_json(&pack).expect("serialize");
        let parsed = parse_image_pack_json(&raw).expect("parse");
        assert_eq!(parsed.pack.display_name.as_deref(), Some("Cats"));
        assert_eq!(parsed.images["cat_blob"].url, "mxc://example.invalid/cat");
    }

    #[test]
    fn build_sticker_validates_body_and_mxc() {
        let info = ImagePackImageInfo {
            mimetype: Some("image/png".to_owned()),
            w: Some(128),
            h: Some(128),
            size: Some(1024),
        };
        let content = build_sticker_event_content(
            "Party".to_owned(),
            "mxc://example.invalid/s1",
            Some(&info),
        )
        .expect("valid sticker");
        assert_eq!(content.body, "Party");
        assert_eq!(
            build_sticker_event_content("   ".to_owned(), "mxc://example.invalid/s1", None)
                .unwrap_err(),
            ImagePacksFailureKind::InvalidImage
        );
        assert_eq!(
            build_sticker_event_content("Party".to_owned(), "https://example.invalid/s1", None)
                .unwrap_err(),
            ImagePacksFailureKind::InvalidMxcUri
        );
    }
}
