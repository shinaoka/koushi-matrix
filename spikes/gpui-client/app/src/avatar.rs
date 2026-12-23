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

use gpui_kit::*;
use koushi_gpui_bridge::{
    lookup_renderable_thumbnail,
    protocol::{AccountCommand, CoreCommand},
    state::{AppState, AvatarImage, AvatarThumbnailState},
};
use unicode_segmentation::UnicodeSegmentation as _;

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

    /// Gives every decoded picture back.
    fn release(&mut self, cx: &mut App) {
        for slot in self.slots.drain(..) {
            cx.drop_image(slot.image, None);
        }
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
                    let format = crate::format::image(mime_type.as_deref(), &content.bytes);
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
        let format = crate::format::image(mime_type, &content.bytes);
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

/// The letter in the circle of someone without a picture: the first character
/// of the name, without the sign of a Matrix id.
fn initial(name: &str) -> SharedString {
    let name = name.trim_start();
    let name = name.strip_prefix(['@', '#', '+']).unwrap_or(name);
    match name.trim_start().chars().next() {
        Some(first) => first.to_uppercase().collect::<String>().into(),
        None => "?".into(),
    }
}

/// What the colour of a room's circle comes from. A conversation with one
/// person stands for that person (#2199).
pub fn room_seed(state: &AppState, room_id: &str) -> String {
    dm_peer(state, room_id).unwrap_or(room_id).to_owned()
}

/// The other person of a direct chat with exactly one person.
pub fn dm_peer<'a>(state: &'a AppState, room_id: &str) -> Option<&'a str> {
    let room = state.rooms.iter().find(|room| room.room_id == room_id)?;
    match room.dm_user_ids.as_slice() {
        [peer] if room.is_dm => Some(peer),
        _ => None,
    }
}

/// The circle of a person or room, `size` points wide. `image` is the avatar
/// Core knows, if any; without one it shows the first letter of `name` in the
/// colours of `id`, which are the same wherever that person or room appears.
pub fn avatar(
    store: &Entity<Store>,
    image: Option<&AvatarImage>,
    name: &str,
    id: &str,
    size: f32,
    cx: &mut App,
) -> Div {
    let colours = crate::theme::tokens(cx).avatar(id);
    let circle = div().size(px(size)).flex_none().rounded_full();
    match picture(store, image, cx) {
        Some(picture) => circle.child(filling(picture).rounded_full()),
        None => lettered(circle, initial(name), size, colours),
    }
}

/// The circle of an account whose picture, if any, is the thumbnail
/// `source_ref`. It works for accounts other than the shown one.
pub fn known(source_ref: Option<&str>, name: &str, id: &str, size: f32, cx: &mut App) -> Div {
    let hub = cx.try_global::<HubGlobal>().map(|hub| hub.0.clone());
    let picture = source_ref.zip(hub).and_then(|(source_ref, hub)| {
        hub.update(cx, |hub, cx| hub.decode_source(source_ref, None, cx))
    });
    let circle = div().size(px(size)).flex_none().rounded_full();
    match picture {
        Some(picture) => circle.child(filling(picture).rounded_full()),
        None => {
            let colours = crate::theme::tokens(cx).avatar(id);
            lettered(circle, initial(name), size, colours)
        }
    }
}

/// Forgets the pictures of the account that was shown.
pub fn reset(cx: &mut App) {
    if cx.has_global::<HubGlobal>() {
        let hub = cx.remove_global::<HubGlobal>().0;
        hub.update(cx, |hub, cx| hub.release(cx));
    }
}

/// The rounded square of a space. Without a picture it shows its short name.
pub fn space_avatar(
    store: &Entity<Store>,
    image: Option<&AvatarImage>,
    name: &str,
    id: &str,
    size: f32,
    cx: &mut App,
) -> Div {
    let colours = crate::theme::tokens(cx).space(id);
    let square = div().size(px(size)).flex_none().rounded(px(6.));
    match picture(store, image, cx) {
        Some(picture) => square.child(filling(picture).rounded(px(6.))),
        None => lettered(square, initial(name), size, colours),
    }
}

/// As [`space_avatar`], with a name or icon the user gave the space on this
/// device: that is shown whole, in small letters over up to four lines.
pub fn labelled_space_avatar(
    store: &Entity<Store>,
    image: Option<&AvatarImage>,
    label: &str,
    id: &str,
    size: f32,
    cx: &mut App,
) -> Div {
    let (back, letter) = crate::theme::tokens(cx).space(id);
    let square = div().size(px(size)).flex_none().rounded(px(6.));
    if let Some(picture) = picture(store, image, cx) {
        return square.child(filling(picture).rounded(px(6.)));
    }
    // At the top, where the access sign on the corner leaves room.
    square
        .p(px(2.))
        .overflow_hidden()
        .bg(back)
        .text_color(letter)
        .font_weight(FontWeight::BOLD)
        .text_size(px(label_size(label)))
        .line_height(relative(0.95))
        .text_center()
        .child(
            div()
                .w_full()
                .line_clamp(4)
                .child(SharedString::from(label.to_owned())),
        )
}

/// The more letters, the smaller, as in `.avatar-fallback.compact-label`.
fn label_size(label: &str) -> f32 {
    (52. / label.graphemes(true).count().max(1) as f32).clamp(5., 10.)
}

fn filling(picture: Arc<RenderImage>) -> Img {
    img(ImageSource::Render(picture))
        .size_full()
        .object_fit(ObjectFit::Cover)
}

fn lettered(shape: Div, text: SharedString, size: f32, (back, letter): (Rgba, Rgba)) -> Div {
    shape
        .flex()
        .items_center()
        .justify_center()
        .bg(back)
        .text_color(letter)
        .font_weight(FontWeight::BOLD)
        .text_size(px((size * 0.44).max(9.)))
        .line_height(relative(1.))
        .child(text)
}

fn picture(
    store: &Entity<Store>,
    image: Option<&AvatarImage>,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let image = image.filter(|image| !image.mxc_uri.is_empty())?;
    let hub = AvatarHub::shared(store, cx);
    let state = Arc::clone(store.read(cx).state());
    hub.update(cx, |hub, cx| hub.resolve(&state, image, cx))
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
pub fn emoji_image(store: &Entity<Store>, mxc_uri: &str, cx: &mut App) -> Option<Arc<RenderImage>> {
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
    use super::initial;

    #[core::prelude::v1::test]
    fn the_letter_is_the_first_of_the_name() {
        assert_eq!(initial("viewer"), "V");
        assert_eq!(initial("@member2:localhost"), "M");
        assert_eq!(initial("山田 太郎"), "山");
        assert_eq!(initial("김민수"), "김");
        assert_eq!(initial(" "), "?");
    }
}
