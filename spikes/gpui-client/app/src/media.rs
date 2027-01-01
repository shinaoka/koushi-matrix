//! Attachments shown in timelines: fetched through Core, bounded in number,
//! and decoded images held in a cache that really frees them.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::*;
use koushi_gpui_bridge::{
    AttachmentFetchFailure, FetchedAttachment,
    accounts::private_dir,
    documents::{MAX_TEXT_PREVIEW_BYTES, read_text_preview},
};

use crate::{
    i18n::t,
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

const GENERIC_IMAGE_STEMS: [&str; 4] = ["", "download", "image", "screenshot"];
const GENERIC_IMAGE_STEM_PREFIXES: [&str; 2] = ["clipboard", "pasted image"];

fn safe_save_filename(input: &str) -> String {
    let trimmed = input.trim();
    let candidate = if trimmed.is_empty() {
        "download"
    } else {
        trimmed
    };
    candidate
        .chars()
        .map(|character| match character {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        })
        .collect()
}

fn split_filename(filename: &str) -> (&str, &str) {
    match filename.rfind('.') {
        Some(index) if index > 0 => (&filename[..index], &filename[index..]),
        _ => (filename, ""),
    }
}

fn is_generic_image_stem(stem: &str) -> bool {
    let normalized = stem.trim().to_lowercase();
    GENERIC_IMAGE_STEMS.contains(&normalized.as_str())
        || GENERIC_IMAGE_STEM_PREFIXES
            .iter()
            .any(|prefix| normalized.starts_with(prefix))
}

/// Proposes the default save filename for a downloaded attachment, matching
/// Core's naming policy: meaningful names stay as-is, while generic image
/// upload names (`image.png`, `screenshot.png`, `Pasted image 1.png`,
/// `clipboard.png`, etc.) receive a timestamped name prefixed with the
/// catalogue's `timeline.downloadDefaultImageName`.
pub fn default_save_filename(
    filename: &str,
    is_image: bool,
    timestamp_ms: Option<u64>,
    utc_offset_minutes: i32,
) -> String {
    let sanitized = safe_save_filename(filename);
    if !is_image {
        return sanitized;
    }
    let (stem, extension) = split_filename(&sanitized);
    if !is_generic_image_stem(stem) {
        return sanitized;
    }
    let Some(timestamp_ms) = timestamp_ms else {
        return sanitized;
    };
    let Some(shifted) = i64::try_from(timestamp_ms)
        .ok()
        .and_then(|ms| ms.checked_add(i64::from(utc_offset_minutes).checked_mul(60_000)?))
    else {
        return sanitized;
    };
    let Ok(stamp) = jiff::Timestamp::from_millisecond(shifted) else {
        return sanitized;
    };
    let formatted = stamp
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .strftime("%Y%m%d_%H%M%S")
        .to_string();
    let prefix = safe_save_filename(&t("timeline.downloadDefaultImageName"));
    format!("{prefix}_{formatted}{extension}")
}

fn local_utc_offset_minutes(timestamp_ms: u64) -> i32 {
    i64::try_from(timestamp_ms)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map(|ts| jiff::tz::TimeZone::system().to_offset(ts).seconds() / 60)
        .unwrap_or(0)
}

/// Files the system may be asked to open: ones an application shows and that
/// run nothing. Anything else a member of a room can send (a program, a script,
/// a shortcut, a web page, an office file with macros) can only be saved.
const OPENS: &[&str] = &[
    "pdf", "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "tif", "tiff", "mp3", "m4a",
    "aac", "wav", "flac", "ogg", "oga", "opus", "mp4", "m4v", "mov", "mkv", "webm", "avi", "txt",
    "md", "markdown", "log", "csv", "tsv", "docx", "xlsx", "pptx", "odt", "ods", "odp",
];

/// Whether the system may be asked to open a file of this name. The name
/// decides, because the system goes by it too.
pub fn may_open(filename: &str) -> bool {
    file_text::extension(filename).is_some_and(|ext| OPENS.contains(&ext.as_str()))
}

/// A copy of `source` in a fresh directory under `root`, with the real file
/// name.
fn named_copy(root: &Path, source: &Path, filename: &str) -> Option<PathBuf> {
    let name = Path::new(filename).file_name()?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let dir = root.join(format!("{nanos:x}"));
    private_dir(&dir).ok()?;
    let target = dir.join(name);
    std::fs::copy(source, &target).ok()?;
    // What a browser puts on a download, so that the opening application is as
    // careful with it. The type of the file is checked already, so one that
    // cannot be marked still opens.
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/xattr")
        .args([
            "-w",
            "com.apple.quarantine",
            &format!("0081;{:x};Koushi;", nanos / 1_000_000_000),
        ])
        .arg(&target)
        .status();
    // The copy goes away again: an application must not save changes into it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o400)).ok()?;
    }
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
    TooLarge,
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MediaState {
    Loading,
    Ready(PathBuf),
    TooLarge,
    Failed,
}

impl MediaState {
    pub fn from_fetch_failure(failure: AttachmentFetchFailure) -> Self {
        match failure {
            AttachmentFetchFailure::TooLarge => Self::TooLarge,
            _ => Self::Failed,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenFailure {
    TooLarge,
    Other,
}

impl OpenFailure {
    pub fn from_fetch(failure: AttachmentFetchFailure) -> Self {
        match failure {
            AttachmentFetchFailure::TooLarge => Self::TooLarge,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveState {
    Saving,
    Saved,
    TooLarge,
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

#[cfg(test)]
type FetchHook = Arc<
    dyn Fn(&str, &str, bool) -> Result<FetchedAttachment, AttachmentFetchFailure> + Send + Sync,
>;

/// Least recently drawn entries come first.
pub struct MediaCache {
    store: Entity<Store>,
    entries: Vec<Entry>,
    images: Option<Entity<ImageStore>>,
    /// Decoded remote GIFs of the rows on screen.
    gifs: Option<Entity<crate::gif_media::GifImages>>,
    /// Originals Core refused as too large; never evicted by `entries` LRU and
    /// shared by preview/playback (`get`), `save`, and `open_external`.
    too_large: HashSet<String>,
    saves: HashMap<String, SaveState>,
    /// Attachments being fetched to open in the system's app, and those that
    /// failed to.
    opening: HashSet<String>,
    open_failed: HashMap<String, OpenFailure>,
    /// Copies of the last few files handed to the system's app, in their own
    /// directories. The app reads them after we return, so they stay on disk
    /// until newer ones push them out.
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
    /// The players that rows own; see `player::Players`.
    pub players: crate::player::Players,
    #[cfg(test)]
    fetch_hook: Option<FetchHook>,
}

impl MediaCache {
    pub fn new(store: Entity<Store>) -> Self {
        Self {
            store,
            entries: Vec::new(),
            images: None,
            gifs: None,
            too_large: HashSet::new(),
            saves: HashMap::new(),
            opening: HashSet::new(),
            open_failed: HashMap::new(),
            copies: Vec::new(),
            no_thumbnail: HashSet::new(),
            texts: Vec::new(),
            pdfs: Vec::new(),
            drawing_pdf: false,
            release: None,
            players: crate::player::Players::default(),
            #[cfg(test)]
            fetch_hook: None,
        }
    }

    fn record_too_large(&mut self, event_id: &str) {
        self.too_large.insert(event_id.to_owned());
        self.entries
            .retain(|e| !(e.key.0 == event_id && e.key.1 == Variant::Original));
        self.saves.remove(event_id);
        self.open_failed.remove(event_id);
    }

    fn fetch_attachment(
        &self,
        room_id: String,
        event_id: String,
        thumbnail: bool,
        cx: &App,
        done: impl FnOnce(Result<FetchedAttachment, AttachmentFetchFailure>) + Send + 'static,
    ) {
        #[cfg(test)]
        if let Some(hook) = &self.fetch_hook {
            done(hook(&room_id, &event_id, thumbnail));
            return;
        }
        self.store
            .read(cx)
            .bridge()
            .fetch_attachment(room_id, event_id, thumbnail, done);
    }

    /// The decoded-image cache that rows draw their pictures through.
    pub fn images(&mut self, cx: &mut App) -> Entity<ImageStore> {
        self.images
            .get_or_insert_with(|| ImageStore::new(DECODED_CAPACITY, cx))
            .clone()
    }

    /// The cache of decoded remote GIFs; a few, as many as rows in view.
    pub fn gif_images(&mut self, cx: &mut App) -> Entity<crate::gif_media::GifImages> {
        self.gifs
            .get_or_insert_with(|| crate::gif_media::GifImages::new(16, cx))
            .clone()
    }

    pub fn save_state(&self, event_id: &str) -> Option<SaveState> {
        if self.too_large.contains(event_id) {
            return Some(SaveState::TooLarge);
        }
        self.saves.get(event_id).copied()
    }

    pub fn is_opening(&self, event_id: &str) -> bool {
        self.opening.contains(event_id)
    }

    pub fn open_failure(&self, event_id: &str) -> Option<OpenFailure> {
        if self.too_large.contains(event_id) {
            return Some(OpenFailure::TooLarge);
        }
        self.open_failed.get(event_id).copied()
    }

    /// Downloads the original and opens it with the system's default app.
    pub fn open_external(
        &mut self,
        room_id: &str,
        event_id: &str,
        filename: &str,
        cx: &mut Context<Self>,
    ) {
        if !may_open(filename)
            || self.too_large.contains(event_id)
            || !self.opening.insert(event_id.to_owned())
        {
            return;
        }
        self.open_failed.remove(event_id);
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        self.fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            false,
            cx,
            move |result| {
                let _ = tx.send(result);
            },
        );
        let (event_id, filename) = (event_id.to_owned(), filename.to_owned());
        let root = self.store.read(cx).bridge().opened_dir().to_owned();
        // Core's file has no extension, and the system picks an app by it: hand
        // over a copy under the real name.
        let copied = cx.background_spawn(async move {
            match rx.await {
                Ok(Ok(file)) => named_copy(&root, &file.path, &filename).ok_or(OpenFailure::Other),
                Ok(Err(failure)) => Err(OpenFailure::from_fetch(failure)),
                Err(_) => Err(OpenFailure::Other),
            }
        });
        cx.spawn(async move |this, cx| {
            let copied = copied.await;
            let _ = this.update(cx, |this, cx| {
                this.opening.remove(&event_id);
                match copied {
                    Ok(path) => {
                        // A QA run names a file to receive the path instead of
                        // starting an application.
                        #[cfg(feature = "driver")]
                        let stub = std::env::var_os("KOUSHI_GPUI_OPEN_STUB");
                        #[cfg(not(feature = "driver"))]
                        let stub: Option<std::ffi::OsString> = None;
                        match stub {
                            Some(stub) => {
                                let _ = std::fs::write(stub, path.to_string_lossy().as_bytes());
                            }
                            None => cx.open_with_system(&path),
                        }
                        this.copies.push(path);
                        if this.copies.len() > OPENED_KEPT
                            && let Some(dir) = this.copies.remove(0).parent()
                        {
                            let _ = std::fs::remove_dir_all(dir);
                        }
                    }
                    Err(OpenFailure::TooLarge) => {
                        this.record_too_large(&event_id);
                    }
                    Err(failure) => {
                        if !this.too_large.contains(&event_id) {
                            this.open_failed.insert(event_id, failure);
                        }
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
        if variant == Variant::Original && self.too_large.contains(event_id) {
            return MediaState::TooLarge;
        }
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
        self.fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            variant == Variant::Thumbnail,
            cx,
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
                if key.1 == Variant::Original
                    && matches!(result, Ok(Err(AttachmentFetchFailure::TooLarge)))
                {
                    this.record_too_large(&key.0);
                    cx.notify();
                    return;
                }
                if key.1 == Variant::Original && this.too_large.contains(&key.0) {
                    this.entries.retain(|e| e.key != key);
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
                    Ok(Err(failure)) => {
                        entry.state = MediaState::from_fetch_failure(failure);
                    }
                    Err(_) => entry.state = MediaState::Failed,
                }
                cx.notify();
            });
        })
        .detach();
        MediaState::Loading
    }

    /// The file of an attachment that is ready, without fetching or touching
    /// the order of use.
    pub fn ready_path(&self, event_id: &str, variant: Variant) -> Option<PathBuf> {
        self.entries
            .iter()
            .find(|e| e.key.0 == event_id && e.key.1 == variant)
            .and_then(|e| match &e.state {
                MediaState::Ready(path) => Some(path.clone()),
                _ => None,
            })
    }

    /// What keeps the file of an attachment on disk, for a consumer that reads
    /// it after the cache entry is gone (a player).
    pub fn hold(&self, event_id: &str, variant: Variant) -> Option<Arc<FetchedAttachment>> {
        self.entries
            .iter()
            .find(|e| e.key.0 == event_id && e.key.1 == variant)
            .and_then(|e| e._file.clone())
    }

    /// Sets what an attachment shows, as if Core had answered; for tests.
    #[cfg(feature = "local-qa")]
    pub fn answer(
        &mut self,
        event_id: &str,
        variant: Variant,
        state: MediaState,
        cx: &mut Context<Self>,
    ) {
        self.entries
            .retain(|e| !(e.key.0 == event_id && e.key.1 == variant));
        if variant == Variant::Original {
            if state == MediaState::TooLarge {
                self.record_too_large(event_id);
                cx.notify();
                return;
            }
            self.too_large.remove(event_id);
        }
        self.entries.push(Entry {
            key: (event_id.to_owned(), variant),
            state,
            _file: None,
        });
        cx.notify();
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
        if self.too_large.contains(event_id) {
            return TextState::TooLarge;
        }
        if let Some(ix) = self.texts.iter().position(|(id, _)| id == event_id) {
            let entry = self.texts.remove(ix);
            let state = entry.1.clone().map_or(TextState::Failed, TextState::Ready);
            self.texts.push(entry);
            return state;
        }
        match self.get(room_id, event_id, Variant::Original, cx) {
            MediaState::Loading => TextState::Loading,
            MediaState::TooLarge => TextState::TooLarge,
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
        if self.too_large.contains(event_id) {
            return PdfState::Failed(PdfFailure::TooLarge);
        }
        if let Some(ix) = self.pdfs.iter().position(|(id, _)| id == event_id) {
            let entry = self.pdfs.remove(ix);
            let state = entry.1.clone();
            self.pdfs.push(entry);
            return state;
        }
        let path = match self.get(room_id, event_id, Variant::Original, cx) {
            MediaState::Loading => return PdfState::Loading,
            MediaState::TooLarge => return PdfState::Failed(PdfFailure::TooLarge),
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

    /// Forgets a retryable failure so the next `get` asks Core again.
    pub fn retry(&mut self, event_id: &str, cx: &mut Context<Self>) {
        self.entries
            .retain(|e| !(e.key.0 == event_id && matches!(e.state, MediaState::Failed)));
        cx.notify();
    }

    /// Downloads the original, asks where to keep it, and copies it there.
    pub fn save(&mut self, room_id: &str, event_id: &str, filename: &str, cx: &mut Context<Self>) {
        self.save_with_meta(room_id, event_id, filename, false, None, cx);
    }

    /// Downloads the original and suggests a default save filename using
    /// `timeline.downloadDefaultImageName` for generic image upload names.
    pub fn save_with_meta(
        &mut self,
        room_id: &str,
        event_id: &str,
        filename: &str,
        is_image: bool,
        timestamp_ms: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.too_large.contains(event_id) || self.saves.get(event_id) == Some(&SaveState::Saving)
        {
            return;
        }
        self.saves.insert(event_id.to_owned(), SaveState::Saving);
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        self.fetch_attachment(
            room_id.to_owned(),
            event_id.to_owned(),
            false,
            cx,
            move |result| {
                let _ = tx.send(result);
            },
        );
        let offset = timestamp_ms.map(local_utc_offset_minutes).unwrap_or(0);
        let suggested = default_save_filename(filename, is_image, timestamp_ms, offset);
        let event_id = event_id.to_owned();
        cx.spawn(async move |this, cx| {
            enum SaveOutcome {
                Saved,
                Cancelled,
                TooLarge,
                Failed,
            }
            let outcome = match rx.await {
                Ok(Err(AttachmentFetchFailure::TooLarge)) => SaveOutcome::TooLarge,
                Ok(Ok(file)) => {
                    let directory = std::env::var_os("HOME")
                        .map(|home| PathBuf::from(home).join("Downloads"))
                        .unwrap_or_default();
                    match this.update(cx, |_, cx| {
                        cx.prompt_for_new_path(&directory, Some(&suggested))
                    }) {
                        Ok(prompt) => match prompt.await {
                            // Leaving the picker is not a failure.
                            Ok(Ok(None)) => SaveOutcome::Cancelled,
                            Ok(Ok(Some(target))) => {
                                let source = file.path.clone();
                                let copied = cx
                                    .background_spawn(async move { std::fs::copy(source, target) })
                                    .await;
                                drop(file);
                                if copied.is_ok() {
                                    SaveOutcome::Saved
                                } else {
                                    SaveOutcome::Failed
                                }
                            }
                            _ => SaveOutcome::Failed,
                        },
                        Err(_) => SaveOutcome::Failed,
                    }
                }
                _ => SaveOutcome::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    SaveOutcome::TooLarge => {
                        this.record_too_large(&event_id);
                    }
                    _ if this.too_large.contains(&event_id) => {}
                    SaveOutcome::Saved => {
                        this.saves.insert(event_id, SaveState::Saved);
                    }
                    SaveOutcome::Cancelled => {
                        this.saves.remove(&event_id);
                    }
                    SaveOutcome::Failed => {
                        this.saves.insert(event_id, SaveState::Failed);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Copies the original picture of `event_id` to the clipboard as an image.
    /// Only the click that asks for it calls this; the file is read as bytes and
    /// goes straight to the clipboard, with no temporary copy.
    pub fn copy_image(
        &mut self,
        room_id: &str,
        event_id: &str,
        mimetype: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.too_large.contains(event_id) {
            return;
        }
        let declared = mimetype.map(str::to_owned);
        let ready = self
            .entries
            .iter()
            .find(|e| e.key.0 == event_id && e.key.1 == Variant::Original)
            .and_then(|e| match &e.state {
                MediaState::Ready(path) => Some((path.clone(), e._file.clone())),
                _ => None,
            });
        let bytes = if let Some((path, file)) = ready {
            cx.background_spawn(async move {
                let bytes = std::fs::read(&path).ok();
                drop(file);
                bytes
            })
        } else {
            let (tx, rx) = futures::channel::oneshot::channel();
            self.fetch_attachment(
                room_id.to_owned(),
                event_id.to_owned(),
                false,
                cx,
                move |result| {
                    let _ = tx.send(result);
                },
            );
            cx.background_spawn(async move {
                match rx.await {
                    Ok(Ok(file)) => {
                        let bytes = std::fs::read(&file.path).ok();
                        drop(file);
                        bytes
                    }
                    _ => None,
                }
            })
        };
        cx.spawn(async move |this, cx| {
            let Some(bytes) = bytes.await else {
                return;
            };
            let format = crate::format::image(declared.as_deref(), &bytes);
            let _ = this.update(cx, |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(format, bytes)));
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use koushi_gpui_bridge::{AttachmentFetchFailure, Bridge};

    use super::{
        CAPACITY, MediaCache, MediaState, OpenFailure, SaveState, Variant, may_open, named_copy,
    };
    use crate::store::Store;

    fn cache_with_fetches(
        cx: &mut TestAppContext,
        tag: &str,
        too_large_events: &'static [&'static str],
    ) -> (Entity<MediaCache>, Arc<Mutex<Vec<(String, bool)>>>) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!(
            "koushi-gpui-media-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let (bridge, rx) = Bridge::start(dir).unwrap();
        drop(rx);
        let store = cx.new(|cx| Store::new(bridge, futures::stream::pending(), cx));
        let fetches = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&fetches);
        let cache = cx.new(|_| {
            let mut cache = MediaCache::new(store);
            cache.fetch_hook = Some(Arc::new(move |_room_id, event_id, thumbnail| {
                recorded
                    .lock()
                    .unwrap()
                    .push((event_id.to_owned(), thumbnail));
                if !thumbnail && too_large_events.contains(&event_id) {
                    Err(AttachmentFetchFailure::TooLarge)
                } else {
                    Err(AttachmentFetchFailure::DownloadFailed)
                }
            }));
            cache
        });
        (cache, fetches)
    }

    #[gpui_kit::test]
    fn too_large_refusal_is_shared_across_preview_save_and_open_and_survives_lru_eviction(
        cx: &mut TestAppContext,
    ) {
        const ROOM: &str = "!room:example.invalid";
        let (cache, fetches) = cache_with_fetches(
            cx,
            "shared-refusal",
            &["$from-get", "$from-save", "$from-open"],
        );

        let count_for = |event_id: &str| {
            fetches
                .lock()
                .unwrap()
                .iter()
                .filter(|(id, thumbnail)| id == event_id && !*thumbnail)
                .count()
        };

        // 1. Refusal via preview/playback (`get`) blocks `save`, `open_external`,
        // `retry`, and survives full LRU eviction on revisit.
        let initial = cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                cache.get(ROOM, "$from-get", Variant::Original, cx)
            })
        });
        assert_eq!(initial, MediaState::Loading);
        cx.run_until_parked();
        assert_eq!(count_for("$from-get"), 1);

        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                assert_eq!(
                    cache.get(ROOM, "$from-get", Variant::Original, cx),
                    MediaState::TooLarge
                );
                assert_eq!(cache.save_state("$from-get"), Some(SaveState::TooLarge));
                assert_eq!(cache.open_failure("$from-get"), Some(OpenFailure::TooLarge));
                cache.save(ROOM, "$from-get", "huge.pdf", cx);
                cache.open_external(ROOM, "$from-get", "huge.pdf", cx);
                cache.retry("$from-get", cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(count_for("$from-get"), 1);

        // Fill the media LRU beyond CAPACITY so any cache-backed entry would be evicted.
        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                for n in 0..(CAPACITY + 8) {
                    let _ = cache.get(ROOM, &format!("$filler-{n}"), Variant::Original, cx);
                }
            });
        });
        cx.run_until_parked();

        // Revisiting the row after LRU eviction still returns TooLarge with no new fetch.
        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                assert_eq!(
                    cache.get(ROOM, "$from-get", Variant::Original, cx),
                    MediaState::TooLarge
                );
                cache.save(ROOM, "$from-get", "huge.pdf", cx);
                cache.open_external(ROOM, "$from-get", "huge.pdf", cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(count_for("$from-get"), 1);

        // 2. Refusal via Save blocks preview/playback (`get`) and `open_external`.
        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                cache.save(ROOM, "$from-save", "huge.pdf", cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(count_for("$from-save"), 1);

        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                assert_eq!(cache.save_state("$from-save"), Some(SaveState::TooLarge));
                assert_eq!(
                    cache.open_failure("$from-save"),
                    Some(OpenFailure::TooLarge)
                );
                assert_eq!(
                    cache.get(ROOM, "$from-save", Variant::Original, cx),
                    MediaState::TooLarge
                );
                cache.open_external(ROOM, "$from-save", "huge.pdf", cx);
                cache.save(ROOM, "$from-save", "huge.pdf", cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(count_for("$from-save"), 1);

        // 3. Refusal via Open blocks preview/playback (`get`) and `save`.
        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                cache.open_external(ROOM, "$from-open", "huge.pdf", cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(count_for("$from-open"), 1);

        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                assert_eq!(
                    cache.open_failure("$from-open"),
                    Some(OpenFailure::TooLarge)
                );
                assert_eq!(cache.save_state("$from-open"), Some(SaveState::TooLarge));
                assert_eq!(
                    cache.get(ROOM, "$from-open", Variant::Original, cx),
                    MediaState::TooLarge
                );
                cache.save(ROOM, "$from-open", "huge.pdf", cx);
                cache.open_external(ROOM, "$from-open", "huge.pdf", cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(count_for("$from-open"), 1);
    }

    #[test]
    fn attachment_fetch_too_large_maps_to_media_state_too_large() {
        assert_eq!(
            MediaState::from_fetch_failure(AttachmentFetchFailure::TooLarge),
            MediaState::TooLarge
        );
        assert_eq!(
            OpenFailure::from_fetch(AttachmentFetchFailure::TooLarge),
            OpenFailure::TooLarge
        );
        for other in [
            AttachmentFetchFailure::AccountInactive,
            AttachmentFetchFailure::RoomNotFound,
            AttachmentFetchFailure::EventNotFound,
            AttachmentFetchFailure::Unsupported,
            AttachmentFetchFailure::DownloadFailed,
        ] {
            assert_eq!(MediaState::from_fetch_failure(other), MediaState::Failed);
            assert_eq!(OpenFailure::from_fetch(other), OpenFailure::Other);
        }
    }

    #[test]
    fn only_files_that_run_nothing_are_opened() {
        for name in [
            "Plan.PDF",
            "photo.heic",
            "talk.mp4",
            "notes.txt",
            "table.xlsx",
        ] {
            assert!(may_open(name), "{name}");
        }
        for name in [
            "report.terminal",
            "report.command",
            "report.app",
            "report.exe",
            "report.lnk",
            "report.js",
            "report.html",
            "report.svg",
            "report.docm",
            "report.pdf.exe",
            "report.pdf ",
            "report.pdf.",
            "report",
            ".pdf",
            "report.zip",
            "report.webloc",
        ] {
            assert!(!may_open(name), "{name}");
        }
    }

    #[test]
    fn a_copy_for_another_application_is_private_and_not_to_be_edited() {
        let root = std::env::temp_dir().join(format!("koushi-gpui-copy-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("source");
        std::fs::write(&source, b"synthetic").unwrap();
        let opened = root.join("opened");
        let copy = named_copy(&opened, &source, "../../notes.txt").unwrap();
        assert!(copy.starts_with(&opened) && copy.ends_with("notes.txt"));
        assert_eq!(std::fs::read(&copy).unwrap(), b"synthetic");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path: &std::path::Path| {
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777
            };
            assert_eq!(mode(&copy), 0o400);
            assert_eq!(mode(copy.parent().unwrap()), 0o700);
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }
}
