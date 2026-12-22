//! One avatar element for every place a person or room is shown.
//!
//! Core owns the thumbnails: an avatar whose bytes are not ready is requested
//! once (only while some view draws it), and until they arrive, or if they
//! never do, the element shows initials in a colour taken from the name.
//! Decoded pictures live in a small least-recently-drawn cache that hands
//! them back to the GPU atlas when it evicts or when they sit unused.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    component::{Sizable as _, Size, avatar::Avatar},
    *,
};
use koushi_gpui_bridge::{
    lookup_renderable_thumbnail,
    protocol::{AccountCommand, CoreCommand},
    state::{AppState, AvatarImage, AvatarThumbnailState},
};

use crate::store::Store;

/// Decoded pictures kept; far more than a screen shows.
const CAPACITY: usize = 96;
/// A picture nobody has drawn for this long is released.
const IDLE: Duration = Duration::from_secs(20);
/// A thumbnail Core has not delivered is asked for again no sooner than this.
const ASK_AGAIN: Duration = Duration::from_secs(4);

struct Slot {
    mxc_uri: String,
    source_ref: String,
    image: Arc<RenderImage>,
    used: Instant,
}

pub struct AvatarHub {
    store: Entity<Store>,
    /// Least recently drawn first.
    slots: Vec<Slot>,
    thumbnails: Option<(Arc<AppState>, HashMap<String, AvatarThumbnailState>)>,
    asked: HashMap<String, Instant>,
    /// Sources whose bytes did not decode; never retried.
    undecodable: HashSet<String>,
}

struct HubGlobal(Entity<AvatarHub>);

impl Global for HubGlobal {}

impl AvatarHub {
    fn shared(store: &Entity<Store>, cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<HubGlobal>() {
            return global.0.clone();
        }
        let hub = cx.new(|_| Self {
            store: store.clone(),
            slots: Vec::new(),
            thumbnails: None,
            asked: HashMap::new(),
            undecodable: HashSet::new(),
        });
        cx.set_global(HubGlobal(hub.clone()));
        hub
    }

    /// Decoded pictures currently held.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Core's current thumbnail state of `mxc_uri`, from whichever part of the
    /// snapshot carries it; timeline rows hold copies that are never updated.
    fn thumbnail(&mut self, state: &Arc<AppState>, mxc_uri: &str) -> AvatarThumbnailState {
        let fresh = self
            .thumbnails
            .as_ref()
            .is_some_and(|(seen, _)| Arc::ptr_eq(seen, state));
        if !fresh {
            self.thumbnails = Some((Arc::clone(state), collect(state)));
        }
        self.thumbnails
            .as_ref()
            .and_then(|(_, map)| map.get(mxc_uri).cloned())
            .unwrap_or_default()
    }

    fn resolve(
        &mut self,
        state: &Arc<AppState>,
        own: &AvatarImage,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let now = Instant::now();
        self.release_idle(now, cx);
        let mut thumbnail = self.thumbnail(state, &own.mxc_uri);
        if thumbnail == AvatarThumbnailState::NotRequested {
            thumbnail = own.thumbnail.clone();
        }
        let current = self.slots.iter().position(|s| s.mxc_uri == own.mxc_uri);
        match thumbnail {
            AvatarThumbnailState::Ready {
                source_ref,
                mime_type,
                ..
            } => {
                if let Some(ix) = current
                    && self.slots[ix].source_ref == source_ref
                {
                    let mut slot = self.slots.remove(ix);
                    slot.used = now;
                    let image = Arc::clone(&slot.image);
                    self.slots.push(slot);
                    return Some(image);
                }
                if !self.undecodable.contains(&source_ref)
                    && let Some(content) = lookup_renderable_thumbnail(&source_ref)
                {
                    let format = format_of(mime_type.as_deref(), &content.bytes);
                    match Image::from_bytes(format, content.bytes).to_image_data(cx.svg_renderer())
                    {
                        Ok(image) => {
                            if let Some(ix) = current {
                                let old = self.slots.remove(ix);
                                cx.drop_image(old.image, None);
                            }
                            while self.slots.len() >= CAPACITY {
                                let old = self.slots.remove(0);
                                cx.drop_image(old.image, None);
                            }
                            self.slots.push(Slot {
                                mxc_uri: own.mxc_uri.clone(),
                                source_ref,
                                image: Arc::clone(&image),
                                used: now,
                            });
                            return Some(image);
                        }
                        Err(_) => {
                            self.undecodable.insert(source_ref);
                            return None;
                        }
                    }
                }
                // Core's bytes were evicted: ask again, and meanwhile keep
                // showing the picture drawn before so nothing flickers.
                self.ask(&own.mxc_uri, now, cx);
                current.map(|ix| Arc::clone(&self.slots[ix].image))
            }
            AvatarThumbnailState::NotRequested => {
                self.ask(&own.mxc_uri, now, cx);
                current.map(|ix| Arc::clone(&self.slots[ix].image))
            }
            AvatarThumbnailState::Loading { .. } => {
                current.map(|ix| Arc::clone(&self.slots[ix].image))
            }
            AvatarThumbnailState::Failed { .. } => None,
        }
    }

    /// A decoded picture of bytes Core holds under `source_ref`, for pictures
    /// that are not avatars (link preview images). Held only while some row
    /// keeps drawing it.
    fn decode_source(
        &mut self,
        source_ref: &str,
        mime_type: Option<&str>,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        let now = Instant::now();
        self.release_idle(now, cx);
        let key = format!("source:{source_ref}");
        if let Some(ix) = self.slots.iter().position(|s| s.mxc_uri == key) {
            let mut slot = self.slots.remove(ix);
            slot.used = now;
            let image = Arc::clone(&slot.image);
            self.slots.push(slot);
            return Some(image);
        }
        if self.undecodable.contains(source_ref) {
            return None;
        }
        let content = lookup_renderable_thumbnail(source_ref)?;
        let format = format_of(mime_type, &content.bytes);
        match Image::from_bytes(format, content.bytes).to_image_data(cx.svg_renderer()) {
            Ok(image) => {
                while self.slots.len() >= CAPACITY {
                    let old = self.slots.remove(0);
                    cx.drop_image(old.image, None);
                }
                self.slots.push(Slot {
                    mxc_uri: key,
                    source_ref: source_ref.to_owned(),
                    image: Arc::clone(&image),
                    used: now,
                });
                Some(image)
            }
            Err(_) => {
                self.undecodable.insert(source_ref.to_owned());
                None
            }
        }
    }

    fn release_idle(&mut self, now: Instant, cx: &mut App) {
        let mut ix = 0;
        while ix < self.slots.len() {
            if now.duration_since(self.slots[ix].used) > IDLE {
                let old = self.slots.remove(ix);
                cx.drop_image(old.image, None);
            } else {
                ix += 1;
            }
        }
        self.asked
            .retain(|_, at| now.duration_since(*at) < ASK_AGAIN * 4);
    }

    fn ask_emoji(&mut self, mxc_uri: &str, cx: &mut App) {
        let now = Instant::now();
        let key = format!("emoji:{mxc_uri}");
        if self
            .asked
            .get(&key)
            .is_some_and(|at| now.duration_since(*at) < ASK_AGAIN)
        {
            return;
        }
        self.asked.insert(key, now);
        let mxc_uri = mxc_uri.to_owned();
        self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::Account(AccountCommand::ImagePacks {
                request_id,
                request: koushi_gpui_bridge::protocol::ImagePacksRequest::DownloadThumbnail {
                    mxc_uri,
                },
            })
        });
    }

    fn ask(&mut self, mxc_uri: &str, now: Instant, cx: &mut App) {
        if mxc_uri.is_empty()
            || self
                .asked
                .get(mxc_uri)
                .is_some_and(|at| now.duration_since(*at) < ASK_AGAIN)
        {
            return;
        }
        self.asked.insert(mxc_uri.to_owned(), now);
        let mxc_uri = mxc_uri.to_owned();
        self.store.read(cx).bridge().send(|request_id| {
            CoreCommand::Account(AccountCommand::DownloadAvatarThumbnail {
                request_id,
                mxc_uri,
            })
        });
    }
}

fn collect(state: &AppState) -> HashMap<String, AvatarThumbnailState> {
    let mut map = HashMap::new();
    let mut note = |avatar: &Option<AvatarImage>| {
        let Some(avatar) = avatar else { return };
        if avatar.thumbnail == AvatarThumbnailState::NotRequested {
            return;
        }
        let ready = matches!(avatar.thumbnail, AvatarThumbnailState::Ready { .. });
        if ready || !map.contains_key(&avatar.mxc_uri) {
            map.insert(avatar.mxc_uri.clone(), avatar.thumbnail.clone());
        }
    };
    note(&state.profile.own.avatar);
    for room in &state.rooms {
        note(&room.avatar);
    }
    for space in &state.spaces {
        note(&space.avatar);
    }
    for invite in &state.invites {
        note(&invite.avatar);
    }
    for profile in state.profile.users.values() {
        note(&profile.avatar);
    }
    for room in state.profile.room_users.values() {
        for profile in room.values() {
            note(&profile.avatar);
        }
    }
    map
}

fn format_of(mime: Option<&str>, bytes: &[u8]) -> ImageFormat {
    match mime {
        Some("image/png") => ImageFormat::Png,
        Some("image/jpeg") => ImageFormat::Jpeg,
        Some("image/webp") => ImageFormat::Webp,
        Some("image/gif") => ImageFormat::Gif,
        Some("image/bmp") => ImageFormat::Bmp,
        Some("image/svg+xml") => ImageFormat::Svg,
        _ if bytes.starts_with(&[0xff, 0xd8]) => ImageFormat::Jpeg,
        _ if bytes.starts_with(b"GIF8") => ImageFormat::Gif,
        _ if bytes.starts_with(b"RIFF") => ImageFormat::Webp,
        _ => ImageFormat::Png,
    }
}

/// The text the kit derives initials from. A Matrix id contributes its
/// localpart, and a name that starts with a CJK character contributes that one
/// character: two are cramped in a small circle.
fn initials_source(name: &str) -> String {
    let name = name.trim();
    let name = match name.strip_prefix(['@', '#', '!']) {
        Some(id) => id.split(':').next().unwrap_or(id),
        None => name,
    };
    match name.chars().next() {
        Some(first) if is_cjk(first) => first.to_string(),
        _ => name.to_owned(),
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30ff   // kana
        | 0x3400..=0x4dbf // CJK extension A
        | 0x4e00..=0x9fff // CJK ideographs
        | 0xac00..=0xd7af // hangul syllables
        | 0xf900..=0xfaff // compatibility ideographs
        | 0x20000..=0x2ffff)
}

/// An avatar of `size` points. `image` is the avatar Core knows for the
/// person or room, if any; `name` supplies the initials and colour.
pub fn avatar(
    store: &Entity<Store>,
    image: Option<&AvatarImage>,
    name: &str,
    size: f32,
    cx: &mut App,
) -> Avatar {
    let element = Avatar::new()
        .name(initials_source(name))
        .with_size(Size::Size(px(size)));
    let Some(image) = image.filter(|image| !image.mxc_uri.is_empty()) else {
        return element;
    };
    let hub = AvatarHub::shared(store, cx);
    let state = Arc::clone(store.read(cx).state());
    match hub.update(cx, |hub, cx| hub.resolve(&state, image, cx)) {
        Some(picture) => element.src(ImageSource::Render(picture)),
        None => element,
    }
}

/// The picture of a thumbnail Core has ready, if it is.
pub fn thumbnail_image(
    store: &Entity<Store>,
    thumbnail: &AvatarThumbnailState,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let AvatarThumbnailState::Ready {
        source_ref,
        mime_type,
        ..
    } = thumbnail
    else {
        return None;
    };
    let hub = AvatarHub::shared(store, cx);
    hub.update(cx, |hub, cx| {
        hub.decode_source(source_ref, mime_type.as_deref(), cx)
    })
}

/// The picture of a custom emoji (an `mxc://` reaction key or a pack image),
/// asked of Core once while some row draws it.
pub fn emoji_image(
    store: &Entity<Store>,
    mxc_uri: &str,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let state = Arc::clone(store.read(cx).state());
    let thumbnail = state
        .image_packs
        .thumbnails
        .get(mxc_uri)
        .cloned()
        .unwrap_or_default();
    match thumbnail {
        AvatarThumbnailState::Ready { .. } => thumbnail_image(store, &thumbnail, cx),
        AvatarThumbnailState::NotRequested => {
            let hub = AvatarHub::shared(store, cx);
            hub.update(cx, |hub, cx| hub.ask_emoji(mxc_uri, cx));
            None
        }
        _ => None,
    }
}

/// The avatar a user has in Core's profile cache, for rows that only carry a
/// user id.
pub fn user_avatar(state: &AppState, user_id: &str) -> Option<AvatarImage> {
    state
        .profile
        .users
        .get(user_id)
        .and_then(|profile| profile.avatar.clone())
}

#[cfg(test)]
mod tests {
    use super::initials_source;

    #[core::prelude::v1::test]
    fn initials_come_from_names_ids_and_cjk() {
        assert_eq!(initials_source("Viewer v2"), "Viewer v2");
        assert_eq!(initials_source("@member2:localhost"), "member2");
        assert_eq!(initials_source("山田 太郎"), "山");
        assert_eq!(initials_source("김민수"), "김");
        assert_eq!(initials_source(""), "");
    }
}
