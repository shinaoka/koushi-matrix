//! Attachments shown in timelines: fetched through Core, bounded in number,
//! and decoded images held in a cache that really frees them.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::*;
use koushi_gpui_bridge::{
    FetchedAttachment,
    documents::{MAX_TEXT_PREVIEW_BYTES, read_text_preview},
};

use crate::{
    pdf::{self, PdfFailure},
    row::file_text,
    store::Store,
};

/// Attachments kept ready beyond the ones on screen.
const CAPACITY: usize = 64;
/// Decoded images kept in memory. More than a screenful, so the ones being
/// drawn are never the ones evicted.
const DECODED_CAPACITY: usize = 48;
/// Files kept on disk for the system's app after it was asked to open them.
const OPENED_KEPT: usize = 4;
/// Text previews kept; one is dropped as the card that showed it scrolls far away.
const TEXTS_KEPT: usize = 24;
/// First pages of PDFs kept, by the same rule.
const PDFS_KEPT: usize = 24;
/// The box a first page is shown in, in points, as in the shipped client.
pub const PDF_THUMBNAIL: (f32, f32) = (160., 200.);

/// A copy of `source` in a fresh directory under the real file name.
fn named_copy(source: &std::path::Path, filename: &str) -> Option<std::path::PathBuf> {
    let name = std::path::Path::new(filename).file_name()?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("koushi-gpui-open-{}-{nanos:x}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let target = dir.join(name);
    std::fs::copy(source, &target).ok()?;
    Some(target)
}

/// Which file of an attachment: the small preview, or the original.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Variant {
    Thumbnail,
    Original,
}

/// What a text card shows.
#[derive(Clone)]
pub enum TextState {
    Loading,
    Ready(Arc<str>),
    Failed,
}

/// What a PDF card shows under its name.
#[derive(Clone)]
pub enum PdfState {
    Loading,
    Ready {
        page: pdf::Page,
        /// In points.
        size: (f32, f32),
    },
    Failed(PdfFailure),
}

#[derive(Clone)]
pub enum MediaState {
    Loading,
    Ready(PathBuf),
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveState {
    Saving,
    Saved,
    Failed,
}

struct Entry {
    key: (String, Variant),
    state: MediaState,
    /// Pins the cache file on disk while it can be drawn.
    _file: Option<Arc<FetchedAttachment>>,
}

/// Decoded images, least recently drawn first. GPUI's own caches never give a
/// decoded picture back to the GPU atlas on their own; this one does when it
/// evicts, and when it is dropped.
pub struct ImageStore {
    items: Vec<(u64, ImageCacheItem)>,
    capacity: usize,
}

impl ImageStore {
    pub fn new(capacity: usize, cx: &mut App) -> Entity<Self> {
        let store = cx.new(|_| Self {
            items: Vec::new(),
            capacity,
        });
        cx.observe_release(&store, |store, cx| {
            for (_, item) in std::mem::take(&mut store.items) {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        store
    }

    /// Frees the decoded picture of a file, if it is held.
    pub fn forget(&mut self, path: &Path, cx: &mut App) {
        let key = gpui::hash(&Resource::Path(path.into()));
        if let Some(ix) = self.items.iter().position(|(k, _)| *k == key) {
            let (_, item) = self.items.remove(ix);
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, None);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl ImageCache for ImageStore {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = gpui::hash(resource);
        let ix = match self.items.iter().position(|(k, _)| *k == key) {
            Some(ix) => {
                let entry = self.items.remove(ix);
                self.items.push(entry);
                self.items.len() - 1
            }
            None => {
                while self.items.len() >= self.capacity {
                    let (_, evicted) = self.items.remove(0);
                    if let Some(Ok(image)) = evicted.get() {
                        cx.drop_image(image, Some(window));
                    }
                }
                self.items.push((key, ImageCacheItem::new(resource, cx)));
                self.items.len() - 1
            }
        };
        self.items[ix].1.use_image(window)
    }
}

/// Least recently drawn entries come first.
pub struct MediaCache {
    store: Entity<Store>,
    entries: Vec<Entry>,
    images: Option<Entity<ImageStore>>,
    saves: HashMap<String, SaveState>,
    /// Attachments being fetched to open in the system's app, and those that
    /// failed to.
    opening: HashSet<String>,
    open_failed: HashSet<String>,
    /// The last few files handed to the system's app. The app reads them after
    /// we return, so they stay on disk until newer ones push them out.
    opened: Vec<Arc<FetchedAttachment>>,
    /// The named copies of those files, in their own directories.
    copies: Vec<std::path::PathBuf>,
    /// Attachments whose thumbnail Core could not provide.
    no_thumbnail: HashSet<String>,
    /// The first lines of text attachments, least recently drawn first;
    /// `None` for a file that is not shown as text.
    texts: Vec<(String, Option<Arc<str>>)>,
    /// First pages of PDFs, least recently drawn first.
    pdfs: Vec<(String, PdfState)>,
    /// One is drawn at a time, whichever visible card asks first.
    drawing_pdf: bool,
    /// Gives the pictures of `pdfs` back when this goes.
    release: Option<Subscription>,
}

impl MediaCache {
    pub fn new(store: Entity<Store>) -> Self {
        Self {
            store,
            entries: Vec::new(),
            images: None,
            saves: HashMap::new(),
            opening: HashSet::new(),
            open_failed: HashSet::new(),
            opened: Vec::new(),
            copies: Vec::new(),
            no_thumbnail: HashSet::new(),
            texts: Vec::new(),
            pdfs: Vec::new(),
            drawing_pdf: false,
            release: None,
        }
    }

    /// The decoded-image cache that rows draw their pictures through.
    pub fn images(&mut self, cx: &mut App) -> Entity<ImageStore> {
        self.images
            .get_or_insert_with(|| ImageStore::new(DECODED_CAPACITY, cx))
            .clone()
    }

    pub fn save_state(&self, event_id: &str) -> Option<SaveState> {
        self.saves.get(event_id).copied()
    }

    pub fn is_opening(&self, event_id: &str) -> bool {
        self.opening.contains(event_id)
    }

    pub fn open_failed(&self, event_id: &str) -> bool {
        self.open_failed.contains(event_id)
    }

    /// Downloads the original and opens it with the system's default app.
    pub fn open_external(
        &mut self,
        room_id: &str,
        event_id: &str,
        filename: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.opening.insert(event_id.to_owned()) {
            return;
        }
        self.open_failed.remove(event_id);
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        self.store.read(cx).bridge().fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            false,
            move |result| {
                let _ = tx.send(result);
            },
        );
        let (event_id, filename) = (event_id.to_owned(), filename.to_owned());
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.opening.remove(&event_id);
                match result {
                    Ok(Ok(file)) => {
                        // Core's file has no extension, and the system picks an
                        // app by it: hand over a copy under the real name.
                        let path = named_copy(&file.path, &filename).unwrap_or(file.path.clone());
                        // A QA run names a file to receive the path instead of
                        // starting an application.
                        match std::env::var_os("KOUSHI_GPUI_OPEN_STUB") {
                            Some(stub) => {
                                let _ = std::fs::write(stub, path.to_string_lossy().as_bytes());
                            }
                            None => cx.open_with_system(&path),
                        }
                        this.opened.push(Arc::new(file));
                        if this.opened.len() > OPENED_KEPT {
                            this.opened.remove(0);
                        }
                        if path
                            != this
                                .opened
                                .last()
                                .map(|f| f.path.clone())
                                .unwrap_or_default()
                        {
                            this.copies.push(path);
                            if this.copies.len() > OPENED_KEPT {
                                let old = this.copies.remove(0);
                                if let Some(dir) = old.parent() {
                                    let _ = std::fs::remove_dir_all(dir);
                                }
                            }
                        }
                    }
                    _ => {
                        this.open_failed.insert(event_id);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The current state of an attachment, starting its download on first use.
    pub fn get(
        &mut self,
        room_id: &str,
        event_id: &str,
        variant: Variant,
        cx: &mut Context<Self>,
    ) -> MediaState {
        let variant = if self.no_thumbnail.contains(event_id) {
            Variant::Original
        } else {
            variant
        };
        if let Some(ix) = self
            .entries
            .iter()
            .position(|e| e.key.0 == event_id && e.key.1 == variant)
        {
            let entry = self.entries.remove(ix);
            let state = entry.state.clone();
            self.entries.push(entry);
            return state;
        }
        if self.entries.len() >= CAPACITY {
            let evicted = self.entries.remove(0);
            if let (MediaState::Ready(path), Some(images)) = (evicted.state, &self.images) {
                images.update(cx, |images, cx| images.forget(&path, cx));
            }
        }
        self.entries.push(Entry {
            key: (event_id.to_owned(), variant),
            state: MediaState::Loading,
            _file: None,
        });
        let (tx, rx) = futures::channel::oneshot::channel();
        self.store.read(cx).bridge().fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            variant == Variant::Thumbnail,
            move |result| {
                let _ = tx.send(result);
            },
        );
        let key = (event_id.to_owned(), variant);
        cx.spawn(async move |this, cx| {
            let result = rx.await;
            let _ = this.update(cx, |this, cx| {
                // A thumbnail Core cannot provide falls back to the original.
                if matches!(result, Ok(Err(_))) && key.1 == Variant::Thumbnail {
                    this.entries.retain(|e| e.key != key);
                    this.no_thumbnail.insert(key.0.clone());
                    cx.notify();
                    return;
                }
                let Some(entry) = this.entries.iter_mut().find(|e| e.key == key) else {
                    return;
                };
                match result {
                    Ok(Ok(file)) => {
                        entry.state = MediaState::Ready(file.path.clone());
                        entry._file = Some(Arc::new(file));
                    }
                    _ => entry.state = MediaState::Failed,
                }
                cx.notify();
            });
        })
        .detach();
        MediaState::Loading
    }

    /// The first lines of a text attachment, fetching it when the card that
    /// shows them is drawn. `Loading` until the file is there; `Failed` when it
    /// cannot be shown as text.
    pub fn text_preview(
        &mut self,
        room_id: &str,
        event_id: &str,
        cx: &mut Context<Self>,
    ) -> TextState {
        if let Some(ix) = self.texts.iter().position(|(id, _)| id == event_id) {
            let entry = self.texts.remove(ix);
            let state = entry.1.clone().map_or(TextState::Failed, TextState::Ready);
            self.texts.push(entry);
            return state;
        }
        match self.get(room_id, event_id, Variant::Original, cx) {
            MediaState::Loading => TextState::Loading,
            MediaState::Failed => TextState::Failed,
            MediaState::Ready(path) => {
                let lines = read_text_preview(&path, MAX_TEXT_PREVIEW_BYTES)
                    .ok()
                    .map(|text| Arc::from(file_text::first_lines(&text)));
                if self.texts.len() >= TEXTS_KEPT {
                    self.texts.remove(0);
                }
                self.texts.push((event_id.to_owned(), lines.clone()));
                lines.map_or(TextState::Failed, TextState::Ready)
            }
        }
    }

    /// The first page of a PDF, fetching and drawing it when its card is drawn.
    pub fn pdf_preview(
        &mut self,
        room_id: &str,
        event_id: &str,
        cx: &mut Context<Self>,
    ) -> PdfState {
        if let Some(ix) = self.pdfs.iter().position(|(id, _)| id == event_id) {
            let entry = self.pdfs.remove(ix);
            let state = entry.1.clone();
            self.pdfs.push(entry);
            return state;
        }
        let path = match self.get(room_id, event_id, Variant::Original, cx) {
            MediaState::Loading => return PdfState::Loading,
            MediaState::Failed => return PdfState::Failed(PdfFailure::Unreadable),
            MediaState::Ready(path) => path,
        };
        // The end of the current one redraws the cards, and the next one asks.
        if std::mem::replace(&mut self.drawing_pdf, true) {
            return PdfState::Loading;
        }
        self.release.get_or_insert_with(|| {
            cx.on_release(|this, cx| {
                for (_, state) in this.pdfs.drain(..) {
                    if let PdfState::Ready { page, .. } = state {
                        cx.drop_image(page.image, None);
                    }
                }
            })
        });
        let file = self
            .entries
            .iter()
            .find(|e| e.key.0 == event_id && e.key.1 == Variant::Original)
            .and_then(|e| e._file.clone());
        let drawn = cx.background_spawn(async move {
            let document = pdf::Document::open(&path)?;
            // Until here the file must stay on disk.
            drop(file);
            let (w, h) = document.pages[0];
            let scale = (PDF_THUMBNAIL.0 / w).min(PDF_THUMBNAIL.1 / h);
            let size = (w * scale, h * scale);
            // Twice as fine, for a dense screen.
            let page = document.draw(0, size.0 * 2.)?;
            Ok((page, size))
        });
        let event_id = event_id.to_owned();
        cx.spawn(async move |this, cx| {
            let state = match drawn.await {
                Ok((page, size)) => PdfState::Ready { page, size },
                Err(failure) => PdfState::Failed(failure),
            };
            let _ = this.update(cx, |this, cx| {
                this.drawing_pdf = false;
                if this.pdfs.len() >= PDFS_KEPT
                    && let (_, PdfState::Ready { page, .. }) = this.pdfs.remove(0)
                {
                    cx.drop_image(page.image, None);
                }
                this.pdfs.push((event_id, state));
                cx.notify();
            });
        })
        .detach();
        PdfState::Loading
    }

    /// Forgets a failure so the next `get` asks Core again.
    pub fn retry(&mut self, event_id: &str, cx: &mut Context<Self>) {
        self.entries
            .retain(|e| !(e.key.0 == event_id && matches!(e.state, MediaState::Failed)));
        cx.notify();
    }

    /// Downloads the original, asks where to keep it, and copies it there.
    pub fn save(&mut self, room_id: &str, event_id: &str, filename: &str, cx: &mut Context<Self>) {
        if self.saves.get(event_id) == Some(&SaveState::Saving) {
            return;
        }
        self.saves.insert(event_id.to_owned(), SaveState::Saving);
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        self.store.read(cx).bridge().fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            false,
            move |result| {
                let _ = tx.send(result);
            },
        );
        let (event_id, filename) = (event_id.to_owned(), filename.to_owned());
        cx.spawn(async move |this, cx| {
            let outcome = async {
                let file = rx.await.ok()?.ok()?;
                let directory = std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join("Downloads"))
                    .unwrap_or_default();
                let chosen = this
                    .update(cx, |_, cx| {
                        cx.prompt_for_new_path(&directory, Some(&filename))
                    })
                    .ok()?
                    .await
                    .ok()?;
                match chosen {
                    // Leaving the picker is not a failure.
                    Ok(None) => Some(None),
                    Ok(Some(target)) => {
                        let source = file.path.clone();
                        let copied = cx
                            .background_spawn(async move { std::fs::copy(source, target) })
                            .await;
                        drop(file);
                        copied.ok().map(|_| Some(()))
                    }
                    Err(_) => None,
                }
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Some(Some(())) => this.saves.insert(event_id, SaveState::Saved),
                    Some(None) => this.saves.remove(&event_id),
                    None => this.saves.insert(event_id, SaveState::Failed),
                };
                cx.notify();
            });
        })
        .detach();
    }
}
