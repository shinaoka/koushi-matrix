//! Pictures of remote GIFs, which Core fetches and keeps in its bounded
//! thumbnail cache. GPUI animates a decoded GIF by itself (and holds it still
//! when the system asks for reduced motion); this cache decodes the bytes off
//! the UI thread, keeps a few, and gives each one back when it is evicted, when
//! it is cleared, and when the cache goes.

use std::sync::Arc;

use gpui_kit::*;
use koushi_gpui_bridge::{
    gif::{count_gif_frames, extract_gif_first_frame, probe_gif_dimensions},
    lookup_renderable_thumbnail,
};

/// The bounds of the shipped client for a GIF that plays inside a message. One
/// with more bytes shows its first frame; one with longer edges is a link.
pub const MAX_INLINE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_INLINE_EDGE: u32 = 2048;
/// What the frames of one decoded GIF may take together.
const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;

/// Whether a GIF is too large to be drawn at all, from what Core knows of it.
pub fn is_oversize(width: Option<u32>, height: Option<u32>) -> bool {
    width.is_some_and(|w| w > MAX_INLINE_EDGE) || height.is_some_and(|h| h > MAX_INLINE_EDGE)
}

/// Whether every frame may be decoded. Told from the framing alone, before
/// anything is decoded: a small file can hold thousands of large frames.
fn may_play(bytes: &[u8], width: u32, height: u32) -> bool {
    let frame = width as usize * height as usize * 4;
    let allowed = MAX_DECODED_BYTES / frame.max(1);
    bytes.len() as u64 <= MAX_INLINE_BYTES
        && count_gif_frames(bytes, allowed + 1).is_some_and(|frames| frames <= allowed)
}

/// What a view can draw for one GIF.
#[derive(Clone)]
pub enum GifPicture {
    /// Core no longer holds the bytes: ask it for the GIF again.
    Missing,
    Decoding,
    Ready(Arc<RenderImage>),
    /// Not a GIF, or one with too long edges.
    Failed,
}

enum Slot {
    /// Dropping the task cancels the decoding.
    Decoding(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed,
}

/// Decoded GIFs, least recently asked for first.
pub struct GifImages {
    capacity: usize,
    slots: Vec<(String, Slot)>,
    /// GIFs Core was asked for and has not answered.
    asked: std::collections::HashSet<String>,
}

impl GifImages {
    pub fn new(capacity: usize, cx: &mut App) -> Entity<Self> {
        let images = cx.new(|_| Self {
            capacity: capacity.max(1),
            slots: Vec::new(),
            asked: Default::default(),
        });
        cx.observe_release(&images, |images, cx| images.release(cx))
            .detach();
        images
    }

    /// The picture of the thumbnail-cache entry `source_ref`.
    pub fn get(&mut self, source_ref: &str, cx: &mut Context<Self>) -> GifPicture {
        self.load(
            source_ref,
            || lookup_renderable_thumbnail(source_ref).map(|c| c.bytes),
            cx,
        )
    }

    /// As [`get`](Self::get), with the bytes from `bytes` when the picture is
    /// not held yet.
    pub fn load(
        &mut self,
        key: &str,
        bytes: impl FnOnce() -> Option<Vec<u8>>,
        cx: &mut Context<Self>,
    ) -> GifPicture {
        if let Some(ix) = self.slots.iter().position(|(k, _)| k == key) {
            let entry = self.slots.remove(ix);
            self.slots.push(entry);
            return match &self.slots.last().expect("just pushed").1 {
                Slot::Decoding(_) => GifPicture::Decoding,
                Slot::Ready(image) => GifPicture::Ready(image.clone()),
                Slot::Failed => GifPicture::Failed,
            };
        }
        let Some(bytes) = bytes() else {
            return GifPicture::Missing;
        };
        while self.slots.len() >= self.capacity {
            let (_, evicted) = self.slots.remove(0);
            Self::give_back(evicted, cx);
        }
        let renderer = cx.svg_renderer();
        let owned = key.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let decoded = cx
                .background_spawn(async move { decode(bytes, renderer) })
                .await;
            this.update(cx, |this, cx| {
                if let Some((_, slot)) = this.slots.iter_mut().find(|(k, _)| *k == owned) {
                    *slot = match decoded {
                        Some(image) => Slot::Ready(image),
                        None => Slot::Failed,
                    };
                    cx.notify();
                    // Rows hold no subscription: the windows draw again.
                    cx.refresh_windows();
                }
            })
            .ok();
        });
        self.slots.push((key.to_owned(), Slot::Decoding(task)));
        GifPicture::Decoding
    }

    /// Gives every held picture back.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.release(cx);
        cx.notify();
    }

    /// Gives one picture back, for a view that no longer shows it.
    pub fn forget(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(ix) = self.slots.iter().position(|(k, _)| k == key) {
            let (_, slot) = self.slots.remove(ix);
            Self::give_back(slot, cx);
        }
    }

    /// Whether the bytes could not become a picture.
    pub fn failed(&self, key: &str) -> bool {
        self.slots
            .iter()
            .any(|(k, slot)| k == key && matches!(slot, Slot::Failed))
    }

    /// True the first time `url` is asked for, until [`answered`](Self::answered).
    pub fn ask_once(&mut self, url: &str) -> bool {
        self.asked.insert(url.to_owned())
    }

    pub fn answered(&mut self, url: &str) {
        self.asked.remove(url);
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    fn release(&mut self, cx: &mut App) {
        for (_, slot) in std::mem::take(&mut self.slots) {
            Self::give_back(slot, cx);
        }
    }

    fn give_back(slot: Slot, cx: &mut App) {
        if let Slot::Ready(image) = slot {
            cx.drop_image(image, None);
        }
    }
}

/// Decodes every frame, or only the first when all of them would take too much.
fn decode(bytes: Vec<u8>, renderer: SvgRenderer) -> Option<Arc<RenderImage>> {
    let (width, height) = probe_gif_dimensions(&bytes)?;
    if is_oversize(Some(width), Some(height)) {
        return None;
    }
    let bytes = if may_play(&bytes, width, height) {
        bytes
    } else {
        extract_gif_first_frame(&bytes)?
    };
    Image::from_bytes(ImageFormat::Gif, bytes)
        .to_image_data(renderer)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_gif_with_long_edges_is_not_drawn() {
        assert!(!is_oversize(Some(MAX_INLINE_EDGE), Some(MAX_INLINE_EDGE)));
        assert!(is_oversize(Some(MAX_INLINE_EDGE + 1), Some(10)));
        assert!(is_oversize(Some(10), Some(MAX_INLINE_EDGE + 1)));
        assert!(!is_oversize(None, None));
    }
}
