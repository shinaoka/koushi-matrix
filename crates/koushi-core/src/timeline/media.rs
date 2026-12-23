use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
use koushi_sdk::MatrixClientSession;
use koushi_state::{
    AppAction, MediaTransferProgress, OperationFailureKind, TimelineMediaDownloadState,
    TimelineMediaGalleryItem, TimelineMediaGalleryMedia, TimelineMediaGallerySource,
    TimelineMediaGalleryThumbnail, TimelineMediaKind as GalleryTimelineMediaKind,
};

use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk_ui::timeline::TimelineItem as SdkTimelineItem;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use crate::executor;
use crate::media_download::{
    MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES, MediaDownloadError, download_bounded_media_to_staged_file,
    media_download_limit_for_selection,
};
use crate::media_download_ref::{
    media_download_cache_path, media_download_ref, media_download_thumbnail_ref,
};
use koushi_protocol::command::MediaDownloadSelection;
use koushi_protocol::event::{
    CoreEvent, TimelineEvent, TimelineItem, TimelineItemId, TimelineMediaKind, TimelineMediaSource,
    TimelineMediaThumbnail,
};
use koushi_protocol::failure::TimelineFailureKind;
use koushi_protocol::ids::{RequestId, TimelineKey, TimelineKind};

// BEGIN GENERATED SIBLING IMPORTS
use super::actor::{TimelineActor, TimelineActorMessage};
use super::item_projection::{
    cache_sdk_item_media_source, media_request_for_download, sanitize_matrix_id_for_path,
};
use super::media_cache_budget;
// END GENERATED SIBLING IMPORTS

mod display;

const MEDIA_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone)]
pub(super) struct PrivateMediaEntry {
    pub(super) source: MediaSource,
    pub(super) thumbnail_source: Option<MediaSource>,
    pub(super) mimetype: Option<String>,
    pub(super) size: u64,
    pub(super) width: Option<u64>,
    pub(super) height: Option<u64>,
    pub(super) thumbnail_mimetype: Option<String>,
    pub(super) thumbnail_width: Option<u64>,
    pub(super) thumbnail_height: Option<u64>,
}

impl std::fmt::Debug for PrivateMediaEntry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrivateMediaEntry")
            .field("source", &"MediaSource(..)")
            .field(
                "thumbnail_source",
                &self.thumbnail_source.as_ref().map(|_| "MediaSource(..)"),
            )
            .field("mimetype", &self.mimetype)
            .field("size", &self.size)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("thumbnail_mimetype", &self.thumbnail_mimetype)
            .field("thumbnail_width", &self.thumbnail_width)
            .field("thumbnail_height", &self.thumbnail_height)
            .finish()
    }
}

/// Consumer pins this actor holds on managed cache entries, by event id
/// (#2509). One pin per handed-out path: a thumbnail and the file of one event
/// are separate entries.
#[derive(Default)]
pub(super) struct MediaCachePins {
    by_event: HashMap<String, Vec<media_cache_budget::MediaCachePin>>,
}

impl MediaCachePins {
    /// Hold `pin` for `event_id`, replacing an older hold on the same path.
    pub(super) fn hold(&mut self, event_id: &str, pin: media_cache_budget::MediaCachePin) {
        let pins = self.by_event.entry(event_id.to_owned()).or_default();
        pins.retain(|held| held.path() != pin.path());
        pins.push(pin);
    }

    /// Release every reply-quote hold whose quoted event has no resident row
    /// and no live consumer (#2509 review round 2, #2567): a quote preview is
    /// consumed by resident rows that quote it, a resident original media row,
    /// an interim consumer, or a waiting display demand job, so quote churn
    /// cannot grow the protected set while live consumers keep their pin.
    pub(super) fn retain_for_consumers<V>(
        &mut self,
        resident_items: &[TimelineItem],
        interim_consumers: &HashSet<String>,
        display_jobs: &HashMap<String, V>,
    ) {
        if self.by_event.is_empty() {
            return;
        }
        let consumers = ReplyQuoteConsumers::new(resident_items, interim_consumers, display_jobs);
        self.by_event
            .retain(|event_id, _| consumers.has_consumer(event_id));
    }

    #[cfg(test)]
    pub(super) fn retain_quoted_by(&mut self, resident_items: &[TimelineItem]) {
        self.retain_for_consumers::<()>(resident_items, &HashSet::new(), &HashMap::new());
    }

    pub(super) fn release_event(&mut self, event_id: &str) {
        self.by_event.remove(event_id);
    }

    #[cfg(test)]
    pub(super) fn is_holding(&self, event_id: &str) -> bool {
        self.by_event.contains_key(event_id)
    }

    /// The paths held for `event_id` (test probe).
    #[cfg(test)]
    pub(super) fn held_paths(&self, event_id: &str) -> Vec<PathBuf> {
        self.by_event.get(event_id).map_or_else(Vec::new, |pins| {
            pins.iter().map(|pin| pin.path().to_path_buf()).collect()
        })
    }
}

/// The actor's reply-quote bookkeeping for one quoted event (test probe).
#[cfg(test)]
#[derive(Debug)]
pub(super) struct ReplyQuoteProbe {
    /// The identity of the quote's current worker.
    pub(super) task: Option<u64>,
    /// Display demand tickets waiting for that worker.
    pub(super) waiting_tickets: usize,
    pub(super) interim_registered: bool,
    pub(super) kept_for_interim: bool,
    pub(super) released_while_running: bool,
    /// Managed cache paths the actor pins for the quote.
    pub(super) pinned_paths: Vec<PathBuf>,
    /// A resident row quotes the event.
    pub(super) quoted_by_resident_row: bool,
    /// The quoted original media row is resident.
    pub(super) resident_media_row: bool,
    /// The quote's current private source.
    pub(super) source: Option<PrivateMediaEntry>,
}

/// Every quoted event id consumed by a single resident row: the event it
/// quotes (by reply relation or projected quote), plus the event itself when
/// the row carries media (a composer can quote the target directly without a
/// reply row).
fn resident_row_quote_consumers(item: &TimelineItem) -> impl Iterator<Item = &str> {
    let original_media = match &item.id {
        TimelineItemId::Event { event_id } if item.media.is_some() => Some(event_id.as_str()),
        _ => None,
    };
    item.in_reply_to_event_id
        .as_deref()
        .into_iter()
        .chain(
            item.reply_quote
                .as_ref()
                .map(|quote| quote.event_id.as_str()),
        )
        .chain(original_media)
}

/// Snapshot of live reply-quote consumers shared by kept-quote cleanup and pin
/// retention (#2567): resident quoting rows, resident original media rows,
/// interim registrations, and waiting display demand jobs.
struct ReplyQuoteConsumers<'a, V> {
    resident: HashSet<&'a str>,
    interim_consumers: &'a HashSet<String>,
    display_jobs: &'a HashMap<String, V>,
}

impl<'a, V> ReplyQuoteConsumers<'a, V> {
    fn new(
        resident_items: &'a [TimelineItem],
        interim_consumers: &'a HashSet<String>,
        display_jobs: &'a HashMap<String, V>,
    ) -> Self {
        let resident = resident_items
            .iter()
            .flat_map(resident_row_quote_consumers)
            .collect();
        Self {
            resident,
            interim_consumers,
            display_jobs,
        }
    }

    fn has_consumer(&self, quoted_event_id: &str) -> bool {
        self.resident.contains(quoted_event_id)
            || self.interim_consumers.contains(quoted_event_id)
            || self.display_jobs.contains_key(quoted_event_id)
    }
}

/// Whether `quoted_event_id` has a resident row consumer (a resident row
/// quoting it, or its own resident original media row).
fn has_resident_quote_consumer(resident_items: &[TimelineItem], quoted_event_id: &str) -> bool {
    resident_items
        .iter()
        .flat_map(resident_row_quote_consumers)
        .any(|event_id| event_id == quoted_event_id)
}

/// Whether any resident row quotes `quoted_event_id`, by either the reply
/// relation or the projected quote (test probe).
#[cfg(test)]
fn is_quoted_by_resident_row(resident_items: &[TimelineItem], quoted_event_id: &str) -> bool {
    resident_items.iter().any(|item| {
        item.in_reply_to_event_id.as_deref() == Some(quoted_event_id)
            || item
                .reply_quote
                .as_ref()
                .is_some_and(|quote| quote.event_id == quoted_event_id)
    })
}

pub(super) struct MediaDownloadReady {
    download_state: TimelineMediaDownloadState,
    /// Opaque cache handle for Core state/events; the local path stays private.
    source_ref: String,
    /// Managed cache file, kept actor-private for save/open callers.
    path: PathBuf,
    /// Hold on `path` taken before the cache check: no budget pass evicts the
    /// file while the consumer of this handoff keeps the pin (#2509).
    pin: media_cache_budget::MediaCachePin,
    byte_count: u64,
    mimetype: Option<String>,
    width: Option<u64>,
    height: Option<u64>,
}

pub(super) enum MediaDownloadOutcome {
    /// Boxed: the handoff (paths, metadata and its `MediaCachePin`) is far
    /// larger than a failure kind, and outcomes travel through actor messages.
    Ready(Box<MediaDownloadReady>),
    Failed(TimelineFailureKind),
}

/// The image sniffers need at most 12 bytes; 32 leaves room for a future kind.
const MEDIA_DOWNLOAD_MIME_SNIFF_BYTES: usize = 32;

/// #1874: the timeline renders an image reply quote as a preview of at most
/// 240x160 CSS px, so the quote thumbnail is fetched at 2x that box for HiDPI
/// screens (server `Scale` semantics keep the aspect ratio inside it).
pub(super) const REPLY_QUOTE_PREVIEW_SELECTION: MediaDownloadSelection =
    MediaDownloadSelection::Thumbnail {
        width: 480,
        height: 360,
    };

/// A cached download has no event metadata to copy a mime type from, so read
/// just the header. Renderable images must carry their type for the platform
/// protocol that serves them (#1619).
async fn sniff_image_mime(path: &Path) -> Option<String> {
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let mut header = [0u8; MEDIA_DOWNLOAD_MIME_SNIFF_BYTES];
    let read = file.read(&mut header).await.ok()?;
    koushi_media::image_kind(&header[..read]).map(|kind| kind.mime_type.to_owned())
}

/// The bytes of the file at an original's path, when they look like a thumbnail
/// (#2674). Both the byte count and the pixel size must contradict the event:
/// event metadata is sender-declared, so one wrong value alone never discards a
/// real original. An event that declares neither keeps its hit.
async fn thumbnail_shaped_bytes(entry: &PrivateMediaEntry, path: &Path) -> Option<Vec<u8>> {
    let (width, height) = (entry.width?, entry.height?);
    if entry.size == 0 {
        return None;
    }
    // Thumbnails are bounded, so a larger file is never one.
    let bytes = read_at_most(path, MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES).await?;
    if bytes.len() as u64 == entry.size {
        return None;
    }
    let (stored_width, stored_height) = koushi_media::probe_image_dimensions(&bytes)?;
    let (stored_width, stored_height) = (u64::from(stored_width), u64::from(stored_height));
    // Long and short edges, because EXIF rotation can swap the declared pair.
    (stored_width.max(stored_height) < width.max(height)
        && stored_width.min(stored_height) < width.min(height))
    .then_some(bytes)
}

/// The whole file, or `None` when it holds more than `cap` bytes. The bound is
/// on the read itself, so a file replaced meanwhile cannot widen it.
async fn read_at_most(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let file = tokio::fs::File::open(path).await.ok()?;
    read_at_most_from(file, cap).await
}

async fn read_at_most_from(reader: impl tokio::io::AsyncRead + Unpin, cap: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    (bytes.len() as u64 <= cap).then_some(bytes)
}

/// Whether the file at an original's path is a thumbnail a pre-#1771 build
/// wrote there (#2674): it looks like one and no original fetch produced it.
async fn is_thumbnail_left_at_original_path(entry: &PrivateMediaEntry, path: &Path) -> bool {
    let Some(bytes) = thumbnail_shaped_bytes(entry, path).await else {
        return false;
    };
    tokio::fs::read(media_cache_budget::confirmation_path(path))
        .await
        .map_or(true, |recorded| {
            recorded != Sha256::digest(&bytes).as_slice()
        })
}

/// After an original fetch: when the fetched bytes still look like a thumbnail,
/// the event's metadata is what is wrong. Record their hash so the next request
/// hits, offline too. The hash ties the record to these bytes, so it never
/// vouches for a file that replaced them.
async fn record_fetched_original(entry: &PrivateMediaEntry, path: &Path) {
    let confirmation = media_cache_budget::confirmation_path(path);
    // A failed write or removal costs one more fetch, never a wrong file.
    let _ = match thumbnail_shaped_bytes(entry, path).await {
        Some(bytes) => tokio::fs::write(confirmation, Sha256::digest(&bytes).as_slice()).await,
        None => tokio::fs::remove_file(confirmation).await,
    };
}

fn media_download_selection_token(selection: &MediaDownloadSelection) -> &'static str {
    match selection {
        MediaDownloadSelection::File => "file",
        MediaDownloadSelection::Thumbnail { .. } => "thumbnail",
    }
}

fn media_download_failure_token(kind: TimelineFailureKind) -> &'static str {
    match kind {
        TimelineFailureKind::InvalidDirection => "invalid_direction",
        TimelineFailureKind::InvalidReactionTarget => "invalid_reaction_target",
        TimelineFailureKind::InvalidReactionState => "invalid_reaction_state",
        TimelineFailureKind::InvalidPollInput => "invalid_poll_input",
        TimelineFailureKind::InvalidPollTarget => "invalid_poll_target",
        TimelineFailureKind::PollAlreadyEnded => "poll_already_ended",
        TimelineFailureKind::InvalidSendTarget => "invalid_send_target",
        TimelineFailureKind::InvalidSendState => "invalid_send_state",
        TimelineFailureKind::SecureBackupRequired => "secure_backup_required",
        TimelineFailureKind::ComposerRevisionExhausted => "composer_revision_exhausted",
        TimelineFailureKind::UnsupportedSlashCommand => "unsupported_slash_command",
        TimelineFailureKind::NotSubscribed => "not_subscribed",
        TimelineFailureKind::Forbidden => "forbidden",
        TimelineFailureKind::NotFound => "not_found",
        TimelineFailureKind::Network => "network",
        TimelineFailureKind::Timeout => "timeout",
        TimelineFailureKind::TooLarge => "too_large",
        TimelineFailureKind::Sdk => "sdk",
        TimelineFailureKind::QueueOverflow => "queue_overflow",
    }
}

fn media_source_token(source: &MediaSource) -> &'static str {
    match source {
        MediaSource::Plain(_) => "plain",
        MediaSource::Encrypted(_) => "encrypted",
    }
}

fn media_format_token(format: &MediaFormat) -> &'static str {
    match format {
        MediaFormat::File => "file",
        MediaFormat::Thumbnail(_) => "thumbnail",
    }
}

fn trace_media_download_request(
    stage: &'static str,
    request_id: RequestId,
    selection: &MediaDownloadSelection,
    entry: Option<&PrivateMediaEntry>,
    outcome: Option<&'static str>,
) {
    let mut event = DiagnosticEvent::new(DiagnosticLevel::Info, "core.media_download", stage)
        .field(DiagnosticField::request_id(
            "request_id",
            request_id.connection_id.0,
            request_id.sequence,
        ))
        .field(DiagnosticField::token(
            "selection",
            media_download_selection_token(selection),
        ));
    if let Some(entry) = entry {
        event = event
            .field(DiagnosticField::token(
                "source",
                media_source_token(&entry.source),
            ))
            .field(DiagnosticField::boolean(
                "source_encrypted",
                matches!(entry.source, MediaSource::Encrypted(_)),
            ))
            .field(DiagnosticField::boolean(
                "thumbnail_source_present",
                entry.thumbnail_source.is_some(),
            ))
            .field(DiagnosticField::count("declared_size", entry.size));
    }
    if let Some(outcome) = outcome {
        event = event.field(DiagnosticField::token("outcome", outcome));
    }
    koushi_diagnostics::record(event);
}

fn trace_media_download_worker(
    stage: &'static str,
    request: &MediaRequestParameters,
    byte_count: Option<u64>,
    failure: Option<&'static str>,
    sdk_error: Option<&'static str>,
) {
    let mut event = DiagnosticEvent::new(DiagnosticLevel::Info, "core.media_download", stage)
        .field(DiagnosticField::token(
            "source",
            media_source_token(&request.source),
        ))
        .field(DiagnosticField::boolean(
            "source_encrypted",
            matches!(request.source, MediaSource::Encrypted(_)),
        ))
        .field(DiagnosticField::token(
            "format",
            media_format_token(&request.format),
        ));
    if let Some(byte_count) = byte_count {
        event = event.field(DiagnosticField::count("byte_count", byte_count));
    }
    if let Some(failure) = failure {
        event = event.field(DiagnosticField::token("failure", failure));
    }
    if let Some(sdk_error) = sdk_error {
        event = event.field(DiagnosticField::token("sdk_error", sdk_error));
    }
    koushi_diagnostics::record(event);
}

fn trace_media_download_file_write_failed(
    request: &MediaRequestParameters,
    byte_count: u64,
    failure: &'static str,
    error: Option<&std::io::Error>,
    data_dir_present: bool,
    target_dir: Option<&Path>,
    target_path: Option<&Path>,
) {
    let mut event = DiagnosticEvent::new(
        DiagnosticLevel::Info,
        "core.media_download",
        "file_write_failed",
    )
    .field(DiagnosticField::token(
        "source",
        media_source_token(&request.source),
    ))
    .field(DiagnosticField::boolean(
        "source_encrypted",
        matches!(request.source, MediaSource::Encrypted(_)),
    ))
    .field(DiagnosticField::token(
        "format",
        media_format_token(&request.format),
    ))
    .field(DiagnosticField::count("byte_count", byte_count))
    .field(DiagnosticField::token("failure", failure))
    .field(DiagnosticField::boolean(
        "data_dir_present",
        data_dir_present,
    ))
    .field(DiagnosticField::boolean(
        "target_dir_exists",
        target_dir.is_some_and(Path::exists),
    ))
    .field(DiagnosticField::boolean(
        "target_path_exists",
        target_path.is_some_and(Path::exists),
    ))
    .field(DiagnosticField::boolean(
        "target_path_is_file",
        target_path.is_some_and(Path::is_file),
    ))
    .field(DiagnosticField::boolean(
        "target_path_is_dir",
        target_path.is_some_and(Path::is_dir),
    ));
    if let Some(error) = error {
        event = event.field(DiagnosticField::token(
            "io_error_kind",
            io_error_kind_token(error.kind()),
        ));
        if let Some(raw_os_error) = error.raw_os_error()
            && let Ok(raw_os_error) = u64::try_from(raw_os_error)
        {
            event = event.field(DiagnosticField::count("raw_os_error", raw_os_error));
        }
    }
    koushi_diagnostics::record(event);
}

fn io_error_kind_token(kind: std::io::ErrorKind) -> &'static str {
    match kind {
        std::io::ErrorKind::NotFound => "not_found",
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        std::io::ErrorKind::AlreadyExists => "already_exists",
        std::io::ErrorKind::InvalidInput => "invalid_input",
        std::io::ErrorKind::InvalidData => "invalid_data",
        std::io::ErrorKind::TimedOut => "timed_out",
        std::io::ErrorKind::WriteZero => "write_zero",
        std::io::ErrorKind::Interrupted => "interrupted",
        std::io::ErrorKind::UnexpectedEof => "unexpected_eof",
        std::io::ErrorKind::OutOfMemory => "out_of_memory",
        std::io::ErrorKind::Other => "other",
        _ => "unknown",
    }
}

fn reply_quote_thumbnail_fetch_is_pending(
    tasks: &HashMap<String, (u64, executor::JoinHandle<()>)>,
    quoted_event_id: &str,
) -> bool {
    tasks.contains_key(quoted_event_id)
}

/// #2545 stage 4: whether a reply-quote worker's completion is current: the
/// map still holds the worker `task` for the quote. A worker removed by a
/// `Cancel`, `Release` or invalidation (or replaced by a later one) while its
/// completion was queued is stale.
fn reply_quote_thumbnail_completion_is_current(
    tasks: &HashMap<String, (u64, executor::JoinHandle<()>)>,
    quoted_event_id: &str,
    task: u64,
) -> bool {
    tasks
        .get(quoted_event_id)
        .is_some_and(|(current, _)| *current == task)
}

/// #2545 stage 5: what a ledger `Release` of a quote does in the actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReplyQuoteReleaseAction {
    /// A retiring job's ticket still waits for the worker: the release is
    /// recorded, and the worker's completion (or the `Cancel` that removes
    /// it) clears the quote. Independent of whether the job is cancellable.
    AwaitWorker,
    /// An interim consumer (composer, thread panel) asked for the quote: its
    /// state is kept through this release and its registration consumed.
    /// The kept state is cleared once no resident row quotes the event and
    /// nothing asked for it again (`sweep_kept_for_interim`).
    KeepForInterim,
    /// Nothing else needs the quote: drop its worker, pin and state now.
    Clear,
}

/// #2545 stage 5: the release marks of the actor's reply-quote bookkeeping.
/// Each mark names a quote whose last ledger grant is gone but whose state
/// is still held for a reason that ends at a known point, so no quote state
/// or pin outlives every consumer.
#[derive(Debug, Default)]
pub(super) struct ReplyQuoteReleaseMarks {
    /// Released while a ticket of a retiring job still waited: the running
    /// worker's output is dropped when it completes.
    released_while_running: HashSet<String>,
    /// Kept through a release for an interim consumer whose registration
    /// that release consumed.
    kept_for_interim: HashSet<String>,
}

impl ReplyQuoteReleaseMarks {
    /// Decide a ledger `Release`. `jobs_waiting`: a display job ticket of the
    /// quote still waits for its worker. `resident_items`: the actor's current
    /// resident timeline rows. `interim_consumers` is the actor's interim
    /// registration set; a consumed registration leaves it.
    pub(super) fn on_release(
        &mut self,
        quoted_event_id: &str,
        jobs_waiting: bool,
        resident_items: &[TimelineItem],
        interim_consumers: &mut HashSet<String>,
    ) -> ReplyQuoteReleaseAction {
        if jobs_waiting {
            // An interim consumer that waits for the same worker has its
            // registration consumed here, as on the path without a worker.
            // While a resident consumer row (a quoting row or the original
            // media row) still lives, the quote is kept for it: the worker's
            // completion publishes only while a resident consumer row remains
            // or the consumer registered again (`take_completion_to_drop`),
            // and the post-batch sweep sees the kept quote. Without an interim
            // consumer — or once no resident consumer row remains — the
            // worker's output is dropped.
            if interim_consumers.remove(quoted_event_id)
                && has_resident_quote_consumer(resident_items, quoted_event_id)
            {
                self.kept_for_interim.insert(quoted_event_id.to_owned());
            } else {
                self.released_while_running
                    .insert(quoted_event_id.to_owned());
            }
            return ReplyQuoteReleaseAction::AwaitWorker;
        }
        if interim_consumers.remove(quoted_event_id)
            && has_resident_quote_consumer(resident_items, quoted_event_id)
        {
            self.kept_for_interim.insert(quoted_event_id.to_owned());
            return ReplyQuoteReleaseAction::KeepForInterim;
        }
        self.forget(quoted_event_id);
        ReplyQuoteReleaseAction::Clear
    }

    /// The ledger demands the quote again (a `Start`), or an interim consumer
    /// requests it: the new owner keeps the state, and a running worker's
    /// output is wanted again.
    pub(super) fn on_demand(&mut self, quoted_event_id: &str) {
        self.forget(quoted_event_id);
    }

    /// The quote's worker, state and pin were dropped by another path (a
    /// `Cancel` that aborted the worker, an invalidation). Returns `true` if
    /// any release mark was present.
    pub(super) fn forget(&mut self, quoted_event_id: &str) -> bool {
        let released = self.released_while_running.remove(quoted_event_id);
        let kept = self.kept_for_interim.remove(quoted_event_id);
        released || kept
    }

    /// A current worker of the quote completed: `true` when the quote was
    /// released while it ran, so its output must not be published.
    #[cfg(test)]
    pub(super) fn take_released_completion(&mut self, quoted_event_id: &str) -> bool {
        self.released_while_running.remove(quoted_event_id)
    }

    /// A current worker of the quote completed: `true` when its output must
    /// be dropped, because the ledger released the quote while it ran and
    /// either no interim consumer was registered, or the one that was had its
    /// registration consumed and nothing needs the quote any more (no
    /// resident consumer row remains and the consumer did not register again).
    /// A dropped completion unmarks the quote.
    pub(super) fn take_completion_to_drop(
        &mut self,
        quoted_event_id: &str,
        resident_items: &[TimelineItem],
        interim_consumers: &HashSet<String>,
    ) -> bool {
        if self.released_while_running.remove(quoted_event_id) {
            return true;
        }
        if !self.kept_for_interim.contains(quoted_event_id) {
            return false;
        }
        let needed = has_resident_quote_consumer(resident_items, quoted_event_id)
            || interim_consumers.contains(quoted_event_id);
        if !needed {
            self.kept_for_interim.remove(quoted_event_id);
        }
        !needed
    }

    /// The quote is kept through a release for a consumed interim
    /// registration (test probe).
    #[cfg(test)]
    pub(super) fn is_kept_for_interim(&self, quoted_event_id: &str) -> bool {
        self.kept_for_interim.contains(quoted_event_id)
    }

    /// The quote's running worker's output is to be dropped (test probe).
    #[cfg(test)]
    pub(super) fn is_released_while_running(&self, quoted_event_id: &str) -> bool {
        self.released_while_running.contains(quoted_event_id)
    }

    /// The quotes kept for a consumed interim registration that are no longer
    /// needed: no resident consumer row (quoting row or original media row),
    /// no renewed interim registration, and no waiting display job. They are
    /// unmarked and returned for the caller to clear.
    pub(super) fn sweep_kept_for_interim<V>(
        &mut self,
        resident_items: &[TimelineItem],
        interim_consumers: &HashSet<String>,
        display_jobs: &HashMap<String, V>,
    ) -> Vec<String> {
        if self.kept_for_interim.is_empty() {
            return Vec::new();
        }
        let consumers = ReplyQuoteConsumers::new(resident_items, interim_consumers, display_jobs);
        let mut released = Vec::new();
        self.kept_for_interim.retain(|event_id| {
            let needed = consumers.has_consumer(event_id);
            if !needed {
                released.push(event_id.clone());
            }
            needed
        });
        released.sort();
        released
    }

    /// Live marks, for the bounds tests.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.released_while_running.len() + self.kept_for_interim.len()
    }
}

/// Resolve a quoted original's private source: resident rows use
/// `media_sources`, an off-window original uses the hydration ledger.
pub(super) fn reply_quote_media_source(
    media_sources: &HashMap<String, PrivateMediaEntry>,
    hydration: &super::reply_quote_hydration::ReplyQuoteHydration,
    quoted_event_id: &str,
) -> Option<PrivateMediaEntry> {
    media_sources
        .get(quoted_event_id)
        .cloned()
        .or_else(|| hydration.settled_media_source(quoted_event_id).cloned())
}

impl PrivateMediaEntry {
    /// Whether two entries name the same bytes, for stale-worker guards.
    pub(super) fn has_same_source(&self, other: &Self) -> bool {
        fn identity(source: &MediaSource) -> (&str, bool) {
            match source {
                MediaSource::Plain(uri) => (uri.as_str(), false),
                MediaSource::Encrypted(file) => (file.url.as_str(), true),
            }
        }
        identity(&self.source) == identity(&other.source)
    }
}

/// The safe metadata a selection's bytes carry. A thumbnail with an explicit
/// source uses the thumbnail's own type and dimensions; a server-generated
/// thumbnail has no reliable dimensions, so they stay unknown (#1769).
fn media_download_selection_metadata(
    entry: &PrivateMediaEntry,
    selection: &MediaDownloadSelection,
) -> (Option<String>, Option<u64>, Option<u64>) {
    match selection {
        MediaDownloadSelection::File => (entry.mimetype.clone(), entry.width, entry.height),
        MediaDownloadSelection::Thumbnail { .. } => (
            entry.thumbnail_mimetype.clone(),
            entry.thumbnail_width,
            entry.thumbnail_height,
        ),
    }
}

/// Remove every cache entry a reply-quote thumbnail can be answered from, so
/// an edit that swaps the quoted media cannot leave the old picture behind.
async fn remove_reply_quote_cached_media(data_dir: &Path, room_id: &str, quoted_event_id: &str) {
    let room_hash = sanitize_matrix_id_for_path(room_id);
    let event_hash = sanitize_matrix_id_for_path(quoted_event_id);
    for selection in [MediaDownloadSelection::File, REPLY_QUOTE_PREVIEW_SELECTION] {
        if let Some((_, path)) =
            managed_media_download_entry(data_dir, &room_hash, &event_hash, &selection)
        {
            let _ = tokio::fs::remove_file(media_cache_budget::confirmation_path(&path)).await;
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

/// A full file already cached for this event is a usable quote thumbnail,
/// provided it fits within the automatic thumbnail size cap (#2667).
async fn reply_quote_thumbnail_from_cached_file(
    entry: &PrivateMediaEntry,
    data_dir: &Path,
    room_id: &str,
    quoted_event_id: &str,
) -> Option<MediaDownloadReady> {
    let room_hash = sanitize_matrix_id_for_path(room_id);
    let event_hash = sanitize_matrix_id_for_path(quoted_event_id);
    let (source_ref, path) = managed_media_download_entry(
        data_dir,
        &room_hash,
        &event_hash,
        &MediaDownloadSelection::File,
    )?;
    // Pin before the existence check, so a pass either sees the hold or has
    // already removed the file (then this is a miss).
    let pin = media_cache_budget::MediaCachePin::acquire(&path);
    let metadata = tokio::fs::metadata(&path).await.ok()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return None;
    }
    let byte_count = metadata.len();
    if byte_count > MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES {
        return None;
    }
    let mimetype = match entry.mimetype.clone() {
        Some(mimetype) => Some(mimetype),
        None => sniff_image_mime(&path).await,
    };
    // A cached video or audio original is not a renderable quote thumbnail;
    // only a still image may stand in for the preview box. An animated GIF or
    // WebP must go through the thumbnail selection so the quote stays static.
    if !mimetype.as_deref().is_some_and(|mimetype| {
        mimetype.starts_with("image/") && !matches!(mimetype, "image/gif" | "image/webp")
    }) {
        return None;
    }
    Some(MediaDownloadReady {
        download_state: TimelineMediaDownloadState::Ready {
            source_ref: source_ref.clone(),
            width: entry.width,
            height: entry.height,
            mime_type: mimetype.clone(),
        },
        source_ref,
        path,
        pin,
        byte_count,
        mimetype,
        width: entry.width,
        height: entry.height,
    })
}

impl TimelineActor {
    pub(super) fn sdk_room_for_key(&self) -> Option<matrix_sdk::Room> {
        let room_id_str = match &self.key.kind {
            TimelineKind::Room { room_id }
            | TimelineKind::Thread { room_id, .. }
            | TimelineKind::Focused { room_id, .. } => room_id,
        };
        let room_id = matrix_sdk::ruma::RoomId::parse(room_id_str).ok()?;
        self.session.client().get_room(&room_id)
    }
    pub(super) async fn handle_download_media(
        &mut self,
        request_id: RequestId,
        event_id: String,
        selection: MediaDownloadSelection,
    ) {
        trace_media_download_request(
            "request_received",
            request_id,
            &selection,
            self.media_sources.get(&event_id),
            None,
        );
        if self.media_downloads_in_progress.contains(&event_id) {
            trace_media_download_request(
                "request_rejected",
                request_id,
                &selection,
                self.media_sources.get(&event_id),
                Some("already_in_progress"),
            );
            self.emit_media_download_current_state(request_id, &event_id)
                .await;
            return;
        }

        // An off-window quoted original is not in `media_sources`; the
        // hydration ledger keeps its private source so the viewer can open it
        // (#1769).
        // A gallery item older than the window resolves through the media
        // browser's rows (#1969).
        let Some(entry) = self
            .reply_quote_media_source(&event_id)
            .or_else(|| self.media_browser_source(&event_id))
        else {
            trace_media_download_request(
                "request_rejected",
                request_id,
                &selection,
                None,
                Some("missing_media_source"),
            );
            self.emit_download_failed(request_id, &event_id, TimelineFailureKind::Sdk)
                .await;
            return;
        };

        let Some(request) = media_request_for_download(&entry, &selection) else {
            trace_media_download_request(
                "request_rejected",
                request_id,
                &selection,
                Some(&entry),
                Some("unsupported_request"),
            );
            self.emit_download_failed(request_id, &event_id, TimelineFailureKind::Sdk)
                .await;
            return;
        };

        self.media_downloads_in_progress.insert(event_id.clone());
        self.emit_media_download_current_state(request_id, &event_id)
            .await;

        let session = self.session.clone();
        let room_id = self.key.room_id().to_owned();
        let data_dir = self.data_dir.clone();
        let actor_tx = self.msg_tx.clone();
        let event_id_for_task = event_id.clone();
        let task = executor::spawn(async move {
            let outcome = Self::download_media_for(
                session,
                data_dir,
                room_id,
                event_id_for_task.clone(),
                entry,
                &selection,
                request,
            )
            .await;
            let _ = actor_tx
                .send(TimelineActorMessage::MediaDownloadFinished {
                    request_id,
                    event_id: event_id_for_task,
                    outcome,
                })
                .await;
        });
        self.media_download_tasks.insert(event_id, task);
    }
    async fn download_media_for(
        session: Arc<MatrixClientSession>,
        data_dir: Option<PathBuf>,
        room_id: String,
        event_id: String,
        entry: PrivateMediaEntry,
        selection: &MediaDownloadSelection,
        request: MediaRequestParameters,
    ) -> MediaDownloadOutcome {
        let max_bytes = media_download_limit_for_selection(selection);
        Self::download_media_for_with_limits(
            session,
            data_dir,
            room_id,
            event_id,
            entry,
            selection,
            request,
            max_bytes,
            MEDIA_DOWNLOAD_TIMEOUT,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_media_for_with_limits(
        session: Arc<MatrixClientSession>,
        data_dir: Option<PathBuf>,
        room_id: String,
        event_id: String,
        entry: PrivateMediaEntry,
        selection: &MediaDownloadSelection,
        request: MediaRequestParameters,
        max_bytes: u64,
        timeout: Duration,
    ) -> MediaDownloadOutcome {
        let Some(data_dir) = data_dir else {
            trace_media_download_file_write_failed(
                &request,
                0,
                "missing_data_dir",
                None,
                false,
                None,
                None,
            );
            return MediaDownloadOutcome::Failed(TimelineFailureKind::Sdk);
        };

        // Matrix IDs contain ':' which is not valid in Windows path components.
        // Use hashed path components so the local path is portable and private.
        let room_hash = sanitize_matrix_id_for_path(&room_id);
        let event_hash = sanitize_matrix_id_for_path(&event_id);
        // The ref names the managed entry but carries no path: only the hashed
        // components are visible to React and the platform adapter (#1619).
        let Some((source_ref, path)) =
            managed_media_download_entry(&data_dir, &room_hash, &event_hash, selection)
        else {
            return MediaDownloadOutcome::Failed(TimelineFailureKind::Sdk);
        };
        let dir = data_dir.join("media-downloads").join(&room_hash);
        // #2509: the consumer's hold on the entry is taken before the cache
        // check and travels with the handoff. A budget pass run by another
        // download either sees this pin or has already removed the file, in
        // which case the check below misses and the entry is re-downloaded; a
        // handed-out entry — even one older than the residency window — is
        // never evicted before its consumer is done.
        let pin = media_cache_budget::MediaCachePin::acquire(&path);
        // A hit means this selection was requested before, so a thumbnail no
        // longer answers a `File` request (#1770). The `File` name is unchanged,
        // so existing caches keep hitting — except an entry a pre-#1771 build
        // filled with a thumbnail, which is fetched again (#2674).
        if let Ok(metadata) = tokio::fs::metadata(&path).await
            && metadata.is_file()
            && metadata.len() > 0
            && !(matches!(selection, MediaDownloadSelection::File)
                && is_thumbnail_left_at_original_path(&entry, &path).await)
        {
            let byte_count = metadata.len();
            if byte_count > max_bytes {
                trace_media_download_worker(
                    "cache_hit",
                    &request,
                    Some(byte_count),
                    Some(media_download_failure_token(TimelineFailureKind::TooLarge)),
                    Some(MediaDownloadError::TooLarge.diagnostic_token()),
                );
                return MediaDownloadOutcome::Failed(TimelineFailureKind::TooLarge);
            }
            let (declared_mimetype, width, height) =
                media_download_selection_metadata(&entry, selection);
            let mimetype = match declared_mimetype {
                Some(mimetype) => Some(mimetype),
                None => sniff_image_mime(&path).await,
            };
            media_cache_budget::record_cache_hit();
            // #2509: a hit is also a budget touch. If an earlier burst left the
            // cache above its target, the pass runs now (this entry is pinned)
            // in a blocking job: the scan and eviction lock must not block a
            // Tokio worker thread.
            let touch_data_dir = data_dir.clone();
            let touch_path = path.clone();
            let _ = crate::executor::spawn_blocking(move || {
                media_cache_budget::enforce_budget_on_touch(&touch_data_dir, &touch_path);
            })
            .await;
            trace_media_download_worker("cache_hit", &request, Some(byte_count), None, None);
            return MediaDownloadOutcome::Ready(Box::new(MediaDownloadReady {
                download_state: TimelineMediaDownloadState::Ready {
                    source_ref: source_ref.clone(),
                    width,
                    height,
                    mime_type: mimetype.clone(),
                },
                source_ref,
                path,
                pin,
                byte_count,
                mimetype,
                width,
                height,
            }));
        }

        media_cache_budget::record_cache_miss();
        trace_media_download_worker("sdk_fetch_started", &request, None, None, None);
        // #2505, #2667: stream directly into a staged `.part` file under
        // `media-downloads/` without duplicating into the SDK SQLite media
        // store and while enforcing `max_bytes` (header + actual received
        // bytes) and `timeout`. Encrypted files are decrypted and SHA-256
        // verified before the staged file is returned.
        let downloaded = match download_bounded_media_to_staged_file(
            &session.client(),
            &request,
            &path,
            max_bytes,
            timeout,
        )
        .await
        {
            Ok(downloaded) => downloaded,
            Err(MediaDownloadError::Io(error)) => {
                trace_media_download_file_write_failed(
                    &request,
                    0,
                    "stage_file",
                    Some(&error),
                    true,
                    Some(&dir),
                    Some(&path),
                );
                return MediaDownloadOutcome::Failed(TimelineFailureKind::Sdk);
            }
            Err(error) => {
                let kind = classify_media_download_error(&error);
                trace_media_download_worker(
                    "sdk_fetch_failed",
                    &request,
                    None,
                    Some(media_download_failure_token(kind)),
                    Some(error.diagnostic_token()),
                );
                return MediaDownloadOutcome::Failed(kind);
            }
        };

        let byte_count = downloaded.byte_count;
        let (declared_mimetype, width, height) =
            media_download_selection_metadata(&entry, selection);
        // Sniffed from the 32-byte header captured during streaming — no extra
        // disk read or whole-file buffer in RAM (#2509, #2667).
        let mimetype = match declared_mimetype {
            Some(mimetype) => Some(mimetype),
            None => koushi_media::image_kind(downloaded.header_bytes())
                .map(|kind| kind.mime_type.to_owned()),
        };
        // #2509: publish the verified staging file atomically and enforce the
        // account cache budget in one blocking job.
        if let Err(error) = downloaded
            .staged
            .publish_and_enforce(
                data_dir.join("media-downloads"),
                media_cache_budget::BudgetPolicy::PRODUCTION,
            )
            .await
        {
            trace_media_download_file_write_failed(
                &request,
                byte_count,
                "write_file",
                Some(&error),
                true,
                Some(&dir),
                Some(&path),
            );
            return MediaDownloadOutcome::Failed(TimelineFailureKind::Sdk);
        }
        if matches!(selection, MediaDownloadSelection::File) {
            record_fetched_original(&entry, &path).await;
        }

        trace_media_download_worker("completed", &request, Some(byte_count), None, None);
        MediaDownloadOutcome::Ready(Box::new(MediaDownloadReady {
            download_state: TimelineMediaDownloadState::Ready {
                source_ref: source_ref.clone(),
                width,
                height,
                mime_type: mimetype.clone(),
            },
            source_ref,
            path,
            pin,
            byte_count,
            mimetype,
            width,
            height,
        }))
    }
    /// #1769: the private source for a quoted original. A resident original
    /// uses `media_sources`; an off-window one uses the hydration ledger.
    fn reply_quote_media_source(&self, quoted_event_id: &str) -> Option<PrivateMediaEntry> {
        reply_quote_media_source(
            &self.media_sources,
            &self.reply_quote_hydration,
            quoted_event_id,
        )
    }

    pub(super) async fn handle_request_reply_quote_thumbnail(
        &mut self,
        request_id: RequestId,
        quoted_event_id: String,
    ) {
        if reply_quote_thumbnail_fetch_is_pending(
            &self.reply_quote_thumbnail_tasks,
            &quoted_event_id,
        ) {
            self.emit_reply_quote_thumbnail_current_state(request_id, &quoted_event_id)
                .await;
            return;
        }

        let Some(entry) = self.reply_quote_media_source(&quoted_event_id) else {
            self.emit_reply_quote_thumbnail_failed(
                request_id,
                &quoted_event_id,
                TimelineFailureKind::Sdk,
            )
            .await;
            return;
        };

        // A full file already cached for this event is a usable preview and
        // must not cost another fetch.
        if let Some(data_dir) = self.data_dir.clone()
            && let Some(ready) = reply_quote_thumbnail_from_cached_file(
                &entry,
                &data_dir,
                self.key.room_id(),
                &quoted_event_id,
            )
            .await
        {
            self.emit_reply_quote_thumbnail_ready(request_id, &quoted_event_id, ready)
                .await;
            return;
        }

        let selection = REPLY_QUOTE_PREVIEW_SELECTION;
        let Some(request) = media_request_for_download(&entry, &selection) else {
            self.emit_reply_quote_thumbnail_failed(
                request_id,
                &quoted_event_id,
                TimelineFailureKind::Sdk,
            )
            .await;
            return;
        };

        self.emit_reply_quote_thumbnail_current_state(request_id, &quoted_event_id)
            .await;

        let session = self.session.clone();
        let room_id = self.key.room_id().to_owned();
        let data_dir = self.data_dir.clone();
        let actor_tx = self.msg_tx.clone();
        let quoted_event_id_for_task = quoted_event_id.clone();
        let source = entry.clone();
        let task_id = self.next_reply_quote_thumbnail_task;
        self.next_reply_quote_thumbnail_task += 1;
        let task = executor::spawn(async move {
            let outcome = Self::download_media_for_with_limits(
                session,
                data_dir,
                room_id,
                quoted_event_id_for_task.clone(),
                entry,
                &selection,
                request,
                MEDIA_DOWNLOAD_THUMBNAIL_MAX_BYTES,
                MEDIA_DOWNLOAD_TIMEOUT,
            )
            .await;
            let _ = actor_tx
                .send(TimelineActorMessage::ReplyQuoteThumbnailFinished {
                    request_id,
                    quoted_event_id: quoted_event_id_for_task,
                    task: task_id,
                    source,
                    outcome,
                })
                .await;
        });
        self.reply_quote_thumbnail_tasks
            .insert(quoted_event_id, (task_id, task));
    }

    /// #2545 stage 4: report every display demand job waiting for this
    /// quote's download.
    fn settle_reply_quote_display_jobs(
        &mut self,
        quoted_event_id: &str,
        outcome: crate::display_demand::TaskOutcome,
    ) {
        for ticket in self
            .reply_quote_display_jobs
            .remove(quoted_event_id)
            .unwrap_or_default()
        {
            ticket.complete(outcome.clone());
        }
    }

    /// #2545 stage 4: a reply-quote task of the display demand ledger. The
    /// task is this actor's existing quote download; the ledger decides when
    /// it starts, is cancelled and when the quote's state is released.
    pub(super) async fn handle_display_executor(
        &mut self,
        command: crate::display_demand_service::DisplayExecutorCommand,
    ) {
        use crate::display_demand_service::DisplayExecutorCommand;
        // Internal requests carry no renderer request identity.
        let request_id = RequestId {
            connection_id: koushi_protocol::ids::RuntimeConnectionId(0),
            sequence: 0,
        };
        match command {
            DisplayExecutorCommand::Fetch { work, ticket, .. } => {
                self.start_display_job(work, ticket)
            }
            DisplayExecutorCommand::Stop { job, .. } => {
                if let Some(task) = self.display_jobs.remove(&job) {
                    task.abort();
                    let _ = task.await;
                }
            }
            DisplayExecutorCommand::ReplaceMedia { .. } => {
                unreachable!("the account publishes display state")
            }
            DisplayExecutorCommand::Start {
                quoted_event_id,
                ticket,
                ..
            } => {
                self.reply_quote_release_marks.on_demand(&quoted_event_id);
                self.reply_quote_display_jobs
                    .entry(quoted_event_id.clone())
                    .or_default()
                    .push(ticket);
                // Settles the ticket on every path: a cached file, a failure,
                // a running download it joins, or a new download.
                self.handle_request_reply_quote_thumbnail(request_id, quoted_event_id)
                    .await;
            }
            DisplayExecutorCommand::Cancel {
                quoted_event_id,
                job,
                ..
            } => {
                let Some(tickets) = self.reply_quote_display_jobs.get_mut(&quoted_event_id) else {
                    return;
                };
                let Some(position) = tickets.iter().position(|ticket| ticket.job() == job) else {
                    return;
                };
                let ticket = tickets.remove(position);
                let tickets_emptied = tickets.is_empty();
                let others_wait = !tickets_emptied
                    || self
                        .reply_quote_interim_consumers
                        .contains(&quoted_event_id);
                if tickets_emptied {
                    self.reply_quote_display_jobs.remove(&quoted_event_id);
                }
                if !others_wait
                    && let Some((_, task)) =
                        self.reply_quote_thumbnail_tasks.remove(&quoted_event_id)
                {
                    task.abort();
                    // A release recorded while this worker ran ends here.
                    if self.reply_quote_release_marks.forget(&quoted_event_id) {
                        self.reply_quote_media_pins.release_event(&quoted_event_id);
                    }
                    self.emit_reply_quote_thumbnail_cleared(&quoted_event_id)
                        .await;
                } else if tickets_emptied {
                    self.clear_reply_quotes_kept_past_their_consumers().await;
                }
                ticket.complete(crate::display_demand::TaskOutcome::Cancelled);
            }
            DisplayExecutorCommand::Republish {
                quoted_event_id, ..
            } => {
                self.handle_request_reply_quote_thumbnail(request_id, quoted_event_id)
                    .await;
            }
            DisplayExecutorCommand::Release {
                quoted_event_id, ..
            } => {
                // The ledger sends a retiring job's `Cancel` before its
                // quote's `Release`, and a later `Start` after it, so a
                // ticket still waiting here belongs to a retiring job that
                // was not cancelled (it could not be, or its cancel is still
                // queued). The release is recorded and ends at that worker's
                // completion or at the `Cancel` that removes it, so the fence
                // does not depend on cancellability (#2545 stage 5).
                //
                // A compatibility transport without a display port keeps the state it requested through this
                // release only while a resident row still quotes the event.
                // Its request is consumed here: if no resident row quotes the
                // event right now (e.g. the projection batch evicted the last
                // quoting row before this `Release` arrived), the quote clears
                // immediately without waiting for another committed batch;
                // otherwise the post-batch sweep (`relay.rs`) clears it once
                // the last quoting row leaves. A consumer still showing the
                // quote then requests it again (the renderer re-requests a
                // cleared quote).
                match self.reply_quote_release_marks.on_release(
                    &quoted_event_id,
                    self.reply_quote_display_jobs.contains_key(&quoted_event_id),
                    &self.navigation_items,
                    &mut self.reply_quote_interim_consumers,
                ) {
                    ReplyQuoteReleaseAction::AwaitWorker
                    | ReplyQuoteReleaseAction::KeepForInterim => return,
                    ReplyQuoteReleaseAction::Clear => {}
                }
                if let Some((_, task)) = self.reply_quote_thumbnail_tasks.remove(&quoted_event_id) {
                    task.abort();
                }
                self.reply_quote_media_pins.release_event(&quoted_event_id);
                self.emit_reply_quote_thumbnail_cleared(&quoted_event_id)
                    .await;
            }
        }
    }

    /// #1769: an edit that replaces the quoted media must not leave an old
    /// cached file or published thumbnail answering the new source.
    pub(super) async fn invalidate_reply_quote_thumbnail(&mut self, quoted_event_id: &str) {
        // The cleared state makes an interim consumer request the new source
        // again, which registers it again.
        self.reply_quote_interim_consumers.remove(quoted_event_id);
        self.reply_quote_release_marks.forget(quoted_event_id);
        if let Some((_, task)) = self.reply_quote_thumbnail_tasks.remove(quoted_event_id) {
            task.abort();
        }
        self.settle_reply_quote_display_jobs(
            quoted_event_id,
            crate::display_demand::TaskOutcome::Cancelled,
        );
        self.emit_reply_quote_thumbnail_cleared(quoted_event_id)
            .await;
        if let Some(data_dir) = self.data_dir.clone() {
            remove_reply_quote_cached_media(&data_dir, self.key.room_id(), quoted_event_id).await;
        }
    }

    #[cfg(test)]
    pub(super) fn reply_quote_probe(&self, quoted_event_id: &str) -> ReplyQuoteProbe {
        ReplyQuoteProbe {
            task: self
                .reply_quote_thumbnail_tasks
                .get(quoted_event_id)
                .map(|(task, _)| *task),
            waiting_tickets: self
                .reply_quote_display_jobs
                .get(quoted_event_id)
                .map_or(0, Vec::len),
            interim_registered: self.reply_quote_interim_consumers.contains(quoted_event_id),
            kept_for_interim: self
                .reply_quote_release_marks
                .is_kept_for_interim(quoted_event_id),
            released_while_running: self
                .reply_quote_release_marks
                .is_released_while_running(quoted_event_id),
            pinned_paths: self.reply_quote_media_pins.held_paths(quoted_event_id),
            quoted_by_resident_row: is_quoted_by_resident_row(
                &self.navigation_items,
                quoted_event_id,
            ),
            resident_media_row: self.navigation_items.iter().any(|item| {
                matches!(
                    &item.id,
                    TimelineItemId::Event { event_id }
                        if event_id == quoted_event_id && item.media.is_some()
                )
            }),
            source: self.reply_quote_media_source(quoted_event_id),
        }
    }

    /// Reconcile reply quotes against the committed resident window.
    pub(super) async fn sweep_reply_quotes_after_projection(&mut self) {
        self.clear_reply_quotes_kept_past_their_consumers().await;
        self.reply_quote_media_pins.retain_for_consumers(
            &self.navigation_items,
            &self.reply_quote_interim_consumers,
            &self.reply_quote_display_jobs,
        );
    }

    pub(super) async fn clear_reply_quotes_kept_past_their_consumers(&mut self) {
        let released = self.reply_quote_release_marks.sweep_kept_for_interim(
            &self.navigation_items,
            &self.reply_quote_interim_consumers,
            &self.reply_quote_display_jobs,
        );
        for quoted_event_id in released {
            if let Some((_, task)) = self.reply_quote_thumbnail_tasks.remove(&quoted_event_id) {
                task.abort();
            }
            self.reply_quote_media_pins.release_event(&quoted_event_id);
            self.emit_reply_quote_thumbnail_cleared(&quoted_event_id)
                .await;
        }
    }

    async fn emit_reply_quote_thumbnail_current_state(
        &self,
        request_id: RequestId,
        quoted_event_id: &str,
    ) {
        let total = self
            .reply_quote_media_source(quoted_event_id)
            .map(|entry| entry.size)
            .unwrap_or(0);
        let progress = MediaTransferProgress { current: 0, total };
        self.emit(CoreEvent::Timeline(TimelineEvent::MediaDownloadProgress {
            request_id,
            key: self.key.clone(),
            event_id: quoted_event_id.to_owned(),
            progress,
        }));
        self.emit_action_reliable(AppAction::ReplyQuoteThumbnailUpdated {
            room_id: self.key.room_id().to_owned(),
            quoted_event_id: quoted_event_id.to_owned(),
            state: TimelineMediaDownloadState::Pending {
                progress: Some(progress),
            },
        })
        .await;
    }

    pub(super) async fn handle_reply_quote_thumbnail_finished(
        &mut self,
        request_id: RequestId,
        quoted_event_id: String,
        task: u64,
        source: PrivateMediaEntry,
        outcome: MediaDownloadOutcome,
    ) {
        // A completion queued before a `Cancel`, `Release` or invalidation
        // removed (and aborted) its worker is stale: the one that removed it
        // already cleared the quote's state and settled its tickets, and a
        // later worker of the same quote (with its own tickets) may be
        // running. It neither publishes, holds a pin nor settles a ticket.
        if !reply_quote_thumbnail_completion_is_current(
            &self.reply_quote_thumbnail_tasks,
            &quoted_event_id,
            task,
        ) {
            return;
        }
        self.reply_quote_thumbnail_tasks.remove(&quoted_event_id);
        // The ledger released the quote while this worker ran and no `Cancel`
        // removed it (a job that could not be cancelled, or a lost cancel),
        // and nothing else needs it now (an interim consumer's registration
        // was consumed by that release and its last quoting row left): its
        // output is dropped, the tickets of the retiring jobs settle and
        // nothing is published or pinned (#2545 stage 5).
        if self.reply_quote_release_marks.take_completion_to_drop(
            &quoted_event_id,
            &self.navigation_items,
            &self.reply_quote_interim_consumers,
        ) {
            self.settle_reply_quote_display_jobs(
                &quoted_event_id,
                crate::display_demand::TaskOutcome::Cancelled,
            );
            self.reply_quote_media_pins.release_event(&quoted_event_id);
            self.emit_reply_quote_thumbnail_cleared(&quoted_event_id)
                .await;
            return;
        }
        let still_current = self
            .reply_quote_media_source(&quoted_event_id)
            .is_some_and(|current| current.has_same_source(&source));
        if !still_current {
            self.reply_quote_release_marks.forget(&quoted_event_id);
            self.reply_quote_media_pins.release_event(&quoted_event_id);
            self.emit_reply_quote_thumbnail_cleared(&quoted_event_id)
                .await;
            self.settle_reply_quote_display_jobs(
                &quoted_event_id,
                crate::display_demand::TaskOutcome::Cancelled,
            );
            return;
        }
        match outcome {
            MediaDownloadOutcome::Ready(ready) => {
                self.emit_reply_quote_thumbnail_ready(request_id, &quoted_event_id, *ready)
                    .await;
            }
            MediaDownloadOutcome::Failed(kind) => {
                self.emit_reply_quote_thumbnail_failed(request_id, &quoted_event_id, kind)
                    .await;
            }
        }
    }

    async fn emit_reply_quote_thumbnail_cleared(&self, quoted_event_id: &str) {
        self.emit_action_reliable(AppAction::ReplyQuoteThumbnailUpdated {
            room_id: self.key.room_id().to_owned(),
            quoted_event_id: quoted_event_id.to_owned(),
            state: TimelineMediaDownloadState::NotRequested,
        })
        .await;
    }

    async fn emit_reply_quote_thumbnail_ready(
        &mut self,
        request_id: RequestId,
        quoted_event_id: &str,
        ready: MediaDownloadReady,
    ) {
        self.reply_quote_media_pins.hold(quoted_event_id, ready.pin);
        self.settle_reply_quote_display_jobs(
            quoted_event_id,
            crate::display_demand::TaskOutcome::Published {
                bytes: ready.byte_count,
                digest: crate::display_demand::display_source_revision(&ready.source_ref),
            },
        );
        self.emit(CoreEvent::Timeline(TimelineEvent::MediaDownloadCompleted {
            request_id,
            key: self.key.clone(),
            event_id: quoted_event_id.to_owned(),
            source_ref: ready.source_ref,
            byte_count: ready.byte_count,
            mimetype: ready.mimetype,
            width: ready.width,
            height: ready.height,
        }));
        self.emit_action_reliable(AppAction::ReplyQuoteThumbnailUpdated {
            room_id: self.key.room_id().to_owned(),
            quoted_event_id: quoted_event_id.to_owned(),
            state: ready.download_state,
        })
        .await;
    }

    async fn emit_reply_quote_thumbnail_failed(
        &mut self,
        request_id: RequestId,
        quoted_event_id: &str,
        kind: TimelineFailureKind,
    ) {
        self.settle_reply_quote_display_jobs(
            quoted_event_id,
            crate::display_demand::TaskOutcome::Failed,
        );
        self.emit(CoreEvent::Timeline(TimelineEvent::MediaDownloadFailed {
            request_id,
            key: self.key.clone(),
            event_id: quoted_event_id.to_owned(),
            kind,
        }));
        self.emit_action_reliable(AppAction::ReplyQuoteThumbnailUpdated {
            room_id: self.key.room_id().to_owned(),
            quoted_event_id: quoted_event_id.to_owned(),
            state: TimelineMediaDownloadState::Failed {
                failure_kind: match kind {
                    TimelineFailureKind::Network => OperationFailureKind::Network,
                    TimelineFailureKind::Sdk => OperationFailureKind::Sdk,
                    TimelineFailureKind::Forbidden => OperationFailureKind::Forbidden,
                    TimelineFailureKind::Timeout => OperationFailureKind::Timeout,
                    TimelineFailureKind::TooLarge => OperationFailureKind::TooLarge,
                    _ => OperationFailureKind::Sdk,
                },
            },
        })
        .await;
    }

    pub(super) async fn handle_media_download_finished(
        &mut self,
        request_id: RequestId,
        event_id: String,
        outcome: MediaDownloadOutcome,
    ) {
        self.media_downloads_in_progress.remove(&event_id);
        self.media_download_tasks.remove(&event_id);
        match outcome {
            MediaDownloadOutcome::Ready(ready) => {
                // Only the IPC handoff needs a new residency window. Display
                // grants and direct readers keep the worker's pin instead.
                let path = ready.path.clone();
                let _ = crate::executor::spawn_blocking(move || {
                    if let Ok(file) = std::fs::File::open(path) {
                        let _ = file.set_modified(std::time::SystemTime::now());
                    }
                })
                .await;
                self.emit(CoreEvent::Timeline(TimelineEvent::MediaDownloadCompleted {
                    request_id,
                    key: self.key.clone(),
                    event_id: event_id.clone(),
                    source_ref: ready.source_ref,
                    byte_count: ready.byte_count,
                    mimetype: ready.mimetype,
                    width: ready.width,
                    height: ready.height,
                }));
                // Keep the handoff pin through publication. Players, viewers
                // and saves own independent leases from here.
                let _handoff = ready.pin;
                self.emit_action_reliable(AppAction::MediaDownloadUpdated {
                    room_id: self.key.room_id().to_owned(),
                    event_id: event_id.clone(),
                    state: ready.download_state,
                })
                .await;
            }
            MediaDownloadOutcome::Failed(kind) => {
                self.emit_download_failed(request_id, &event_id, kind).await;
            }
        }
        // A download can outlive its timeline item: the removal-batch
        // reconciliation keeps in-flight entries, so completion releases the
        // metadata once nothing needs it anymore.
        release_removed_media_source(&mut self.media_sources, &self.navigation_items, &event_id);
    }
    async fn emit_media_download_current_state(&self, request_id: RequestId, event_id: &str) {
        let total = self
            .reply_quote_media_source(event_id)
            .map(|entry| entry.size)
            .unwrap_or(0);
        let progress = MediaTransferProgress { current: 0, total };
        self.emit(CoreEvent::Timeline(TimelineEvent::MediaDownloadProgress {
            request_id,
            key: self.key.clone(),
            event_id: event_id.to_owned(),
            progress,
        }));
        self.emit_action_reliable(AppAction::MediaDownloadUpdated {
            room_id: self.key.room_id().to_owned(),
            event_id: event_id.to_owned(),
            state: TimelineMediaDownloadState::Pending {
                progress: Some(progress),
            },
        })
        .await;
    }
    async fn emit_download_failed(
        &self,
        request_id: RequestId,
        event_id: &str,
        kind: TimelineFailureKind,
    ) {
        trace_media_download_request(
            "failed_projected",
            request_id,
            &MediaDownloadSelection::File,
            self.media_sources.get(event_id),
            Some(media_download_failure_token(kind)),
        );
        self.emit(CoreEvent::Timeline(TimelineEvent::MediaDownloadFailed {
            request_id,
            key: self.key.clone(),
            event_id: event_id.to_owned(),
            kind,
        }));
        // Use reliable delivery — a dropped failure action leaves the UI stuck
        // in a pending download state (REPOSITORY_RULES State-Machine Discipline).
        self.emit_action_reliable(AppAction::MediaDownloadUpdated {
            room_id: self.key.room_id().to_owned(),
            event_id: event_id.to_owned(),
            state: TimelineMediaDownloadState::Failed {
                failure_kind: match kind {
                    TimelineFailureKind::Network => OperationFailureKind::Network,
                    TimelineFailureKind::Sdk => OperationFailureKind::Sdk,
                    TimelineFailureKind::Forbidden => OperationFailureKind::Forbidden,
                    TimelineFailureKind::Timeout => OperationFailureKind::Timeout,
                    TimelineFailureKind::TooLarge => OperationFailureKind::TooLarge,
                    _ => OperationFailureKind::Sdk,
                },
            },
        })
        .await;
    }
    /// The gallery to publish: resident window media, plus the media
    /// browser's rows once it runs (#1969).
    pub(super) fn current_media_gallery_items(
        &self,
        window_items: &[TimelineItem],
    ) -> Vec<TimelineMediaGalleryItem> {
        super::media_browser::merge_media_gallery_items(
            media_gallery_items_from_timeline_items(&self.key, window_items),
            self.media_browser_gallery_items(),
        )
    }

    pub(super) async fn emit_media_gallery_if_changed(&mut self) {
        let items = self.current_media_gallery_items(&self.navigation_items);
        let pagination = self.media_gallery_pagination;
        if items == self.media_gallery_items
            && pagination == self.media_gallery_published_pagination
        {
            return;
        }
        if let Some(action) = media_gallery_updated_action(&self.key, items.clone(), pagination)
            && !self.emit_action_reliable(action).await
        {
            return;
        }
        self.media_gallery_items = items;
        self.media_gallery_published_pagination = pagination;
    }
    pub(super) fn apply_sdk_media_cache_diff(
        media_sources: &mut HashMap<String, PrivateMediaEntry>,
        diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>,
    ) {
        use eyeball_im::VectorDiff;

        match diff {
            VectorDiff::PushFront { value }
            | VectorDiff::PushBack { value }
            | VectorDiff::Insert { value, .. }
            | VectorDiff::Set { value, .. } => {
                cache_sdk_item_media_source(media_sources, value);
            }
            VectorDiff::Append { values } => {
                for item in values {
                    cache_sdk_item_media_source(media_sources, item);
                }
            }
            VectorDiff::Reset { values } => {
                media_sources.clear();
                for item in values {
                    cache_sdk_item_media_source(media_sources, item);
                }
            }
            VectorDiff::Clear => {
                media_sources.clear();
            }
            VectorDiff::Remove { .. }
            | VectorDiff::Truncate { .. }
            | VectorDiff::PopFront
            | VectorDiff::PopBack => {
                // The diff does not carry the removed values, so the caller
                // reconciles the map against the resident window after the
                // batch; see `retain_resident_media_sources`.
            }
        }
    }
}

/// Collect the quote media a batch names in one traversal: each event's own
/// private source and public descriptor, plus any media embedded in a reply to
/// it (#1769). `Some(None)` records that the event was observed without media.
pub(super) fn apply_sdk_reply_quote_media_diff(
    sources: &mut HashMap<String, Option<PrivateMediaEntry>>,
    descriptors: &mut HashMap<String, Option<koushi_state::ReplyQuoteMedia>>,
    diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>,
) {
    use eyeball_im::VectorDiff;

    fn observe(
        sources: &mut HashMap<String, Option<PrivateMediaEntry>>,
        descriptors: &mut HashMap<String, Option<koushi_state::ReplyQuoteMedia>>,
        event_id: String,
        content: &matrix_sdk_ui::timeline::TimelineItemContent,
    ) {
        sources.insert(
            event_id.clone(),
            super::item_projection::private_media_entry_from_content(content),
        );
        descriptors.insert(
            event_id,
            super::item_projection::reply_quote_media_from_content(content),
        );
    }

    fn observe_item(
        sources: &mut HashMap<String, Option<PrivateMediaEntry>>,
        descriptors: &mut HashMap<String, Option<koushi_state::ReplyQuoteMedia>>,
        item: &Arc<SdkTimelineItem>,
    ) {
        let Some(event_item) = item.as_event() else {
            return;
        };
        let content = event_item.content();
        if let Some(event_id) = event_item.event_id() {
            observe(sources, descriptors, event_id.to_string(), content);
        }
        let Some(details) = content.in_reply_to() else {
            return;
        };
        let matrix_sdk_ui::timeline::TimelineDetails::Ready(embedded) = &details.event else {
            return;
        };
        observe(
            sources,
            descriptors,
            details.event_id.to_string(),
            &embedded.content,
        );
    }

    match diff {
        VectorDiff::PushFront { value }
        | VectorDiff::PushBack { value }
        | VectorDiff::Insert { value, .. }
        | VectorDiff::Set { value, .. } => observe_item(sources, descriptors, value),
        VectorDiff::Append { values } => {
            for item in values {
                observe_item(sources, descriptors, item);
            }
        }
        VectorDiff::Reset { values } => {
            sources.clear();
            descriptors.clear();
            for item in values {
                observe_item(sources, descriptors, item);
            }
        }
        VectorDiff::Clear => {
            sources.clear();
            descriptors.clear();
        }
        VectorDiff::Remove { .. }
        | VectorDiff::Truncate { .. }
        | VectorDiff::PopFront
        | VectorDiff::PopBack => {}
    }
}

/// Whether this diff can leave a media entry without a resident item.
pub(super) fn sdk_media_diff_removes_items(
    diff: &eyeball_im::VectorDiff<Arc<SdkTimelineItem>>,
) -> bool {
    use eyeball_im::VectorDiff;

    matches!(
        diff,
        VectorDiff::Remove { .. }
            | VectorDiff::Truncate { .. }
            | VectorDiff::PopFront
            | VectorDiff::PopBack
    )
}

/// Drop media metadata for events that are no longer resident.
///
/// `media_sources` mirrors the resident projection, and SDK removal diffs do
/// not name the removed events, so the caller passes the committed window.
/// An entry whose download is still in flight is kept: the worker and the
/// progress events still read it after the item has left the window.
pub(super) fn retain_resident_media_sources(
    media_sources: &mut HashMap<String, PrivateMediaEntry>,
    resident_event_ids: &HashSet<String>,
    downloads_in_progress: &HashSet<String>,
) {
    media_sources.retain(|event_id, _| {
        resident_event_ids.contains(event_id) || downloads_in_progress.contains(event_id)
    });
}

/// Release `event_id`'s media metadata when its event is no longer resident.
///
/// Completion-time counterpart of `retain_resident_media_sources`: a download
/// that outlived its timeline item was kept while in flight, so the finished
/// worker must release it once the item is gone.
pub(super) fn release_removed_media_source(
    media_sources: &mut HashMap<String, PrivateMediaEntry>,
    resident_items: &[TimelineItem],
    event_id: &str,
) {
    let resident = resident_items.iter().any(|item| {
        matches!(&item.id, TimelineItemId::Event { event_id: resident } if resident == event_id)
    });
    if !resident {
        media_sources.remove(event_id);
    }
}

/// The managed cache entry for one download selection: its opaque ref plus the
/// file the platform adapter resolves that same ref to (#1770).
///
/// `None` when the requested size cannot be named in the ref grammar; only a
/// caller bug reaches it, and it fails closed like an unsupported request.
fn managed_media_download_entry(
    data_dir: &Path,
    room_hash: &str,
    event_hash: &str,
    selection: &MediaDownloadSelection,
) -> Option<(String, PathBuf)> {
    let source_ref = match selection {
        MediaDownloadSelection::File => media_download_ref(room_hash, event_hash),
        MediaDownloadSelection::Thumbnail { width, height } => {
            media_download_thumbnail_ref(room_hash, event_hash, *width, *height)?
        }
    };
    // One rule names the file: the resolver the adapter uses, so a written entry
    // is always one an adapter can find again.
    let path = media_download_cache_path(&data_dir.join("media-downloads"), &source_ref)?;
    Some((source_ref, path))
}

/// Download one media event into the account's managed cache, without a
/// resident timeline (#1524). Returns the cache path of the written file and
/// the caller's [`MediaCachePin`](media_cache_budget::MediaCachePin) on it.
pub(super) async fn download_media_to_cache(
    session: Arc<MatrixClientSession>,
    data_dir: std::path::PathBuf,
    room_id: String,
    event_id: String,
    entry: PrivateMediaEntry,
    selection: &MediaDownloadSelection,
) -> Result<
    (
        std::path::PathBuf,
        u64,
        Option<String>,
        media_cache_budget::MediaCachePin,
    ),
    TimelineFailureKind,
> {
    let Some(request) = super::item_projection::media_request_for_download(&entry, selection)
    else {
        return Err(TimelineFailureKind::Sdk);
    };
    let outcome = TimelineActor::download_media_for(
        session,
        Some(data_dir),
        room_id,
        event_id,
        entry,
        selection,
        request,
    )
    .await;
    match outcome {
        MediaDownloadOutcome::Ready(ready) => {
            Ok((ready.path, ready.byte_count, ready.mimetype, ready.pin))
        }
        MediaDownloadOutcome::Failed(kind) => Err(kind),
    }
}

pub(super) fn media_gallery_updated_action(
    key: &TimelineKey,
    items: Vec<TimelineMediaGalleryItem>,
    pagination: koushi_state::MediaGalleryPagination,
) -> Option<AppAction> {
    let TimelineKind::Room { room_id } = &key.kind else {
        return None;
    };

    Some(AppAction::MediaGalleryUpdated {
        room_id: room_id.clone(),
        items,
        pagination,
    })
}

pub(super) struct AuthoritativeMediaGalleryReplacement {
    pub(super) items: Vec<TimelineMediaGalleryItem>,
    pub(super) action: AppAction,
}

pub(super) fn authoritative_media_gallery_replacement(
    key: &TimelineKey,
    current: &[TimelineMediaGalleryItem],
    browser_items: Vec<TimelineMediaGalleryItem>,
    pagination: koushi_state::MediaGalleryPagination,
    authoritative_items: &[TimelineItem],
) -> Option<AuthoritativeMediaGalleryReplacement> {
    let items = super::media_browser::merge_media_gallery_items(
        media_gallery_items_from_timeline_items(key, authoritative_items),
        browser_items,
    );
    if items == current {
        return None;
    }
    let action = media_gallery_updated_action(key, items.clone(), pagination)?;
    Some(AuthoritativeMediaGalleryReplacement { items, action })
}

pub(super) fn media_gallery_items_from_timeline_items(
    key: &TimelineKey,
    items: &[TimelineItem],
) -> Vec<TimelineMediaGalleryItem> {
    let TimelineKind::Room { room_id } = &key.kind else {
        return Vec::new();
    };

    let mut gallery_items = items
        .iter()
        .filter_map(|item| media_gallery_item_from_timeline_item(room_id, item))
        .collect::<Vec<_>>();
    gallery_items.sort_by(|left, right| {
        right
            .timestamp_ms
            .cmp(&left.timestamp_ms)
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
    gallery_items
}

pub(super) fn media_gallery_item_from_timeline_item(
    room_id: &str,
    item: &TimelineItem,
) -> Option<TimelineMediaGalleryItem> {
    if item.is_hidden || item.is_redacted {
        return None;
    }
    let TimelineItemId::Event { event_id } = &item.id else {
        return None;
    };
    let media = item.media.as_ref()?;

    Some(TimelineMediaGalleryItem {
        event_id: event_id.clone(),
        room_id: room_id.to_owned(),
        sender: item.sender.clone(),
        sender_label: item.sender_label.clone(),
        timestamp_ms: item.timestamp_ms.unwrap_or_default(),
        media: TimelineMediaGalleryMedia {
            kind: media_gallery_kind_from_timeline_kind(media.kind),
            filename: media.filename.clone(),
            source: media_gallery_source_from_timeline_source(&media.source),
            mimetype: media.mimetype.clone(),
            size: media.size,
            width: media.width,
            height: media.height,
            thumbnail: media.thumbnail.as_ref().map(media_gallery_thumbnail),
        },
    })
}

fn media_gallery_kind_from_timeline_kind(kind: TimelineMediaKind) -> GalleryTimelineMediaKind {
    match kind {
        TimelineMediaKind::Image => GalleryTimelineMediaKind::Image,
        TimelineMediaKind::File => GalleryTimelineMediaKind::File,
        TimelineMediaKind::Audio => GalleryTimelineMediaKind::Audio,
        TimelineMediaKind::Video => GalleryTimelineMediaKind::Video,
        TimelineMediaKind::Sticker => GalleryTimelineMediaKind::Sticker,
    }
}

fn media_gallery_source_from_timeline_source(
    source: &TimelineMediaSource,
) -> TimelineMediaGallerySource {
    TimelineMediaGallerySource {
        mxc_uri: source.mxc_uri.clone(),
        encrypted: source.encrypted,
        encryption_version: source.encryption_version.clone(),
    }
}

fn media_gallery_thumbnail(thumbnail: &TimelineMediaThumbnail) -> TimelineMediaGalleryThumbnail {
    TimelineMediaGalleryThumbnail {
        source: media_gallery_source_from_timeline_source(&thumbnail.source),
        mimetype: thumbnail.mimetype.clone(),
        size: thumbnail.size,
        width: thumbnail.width,
        height: thumbnail.height,
    }
}

fn classify_media_download_error(error: &MediaDownloadError) -> TimelineFailureKind {
    match error {
        MediaDownloadError::TooLarge => TimelineFailureKind::TooLarge,
        MediaDownloadError::Timeout => TimelineFailureKind::Timeout,
        MediaDownloadError::Forbidden => TimelineFailureKind::Forbidden,
        MediaDownloadError::Network
        | MediaDownloadError::HttpClientStatus
        | MediaDownloadError::HttpServerStatus => TimelineFailureKind::Network,
        MediaDownloadError::InvalidRequest
        | MediaDownloadError::Decryption
        | MediaDownloadError::Io(_)
        | MediaDownloadError::Sdk => TimelineFailureKind::Sdk,
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GallerySourceProbe {
    pub(super) in_resident_media_sources: bool,
    pub(super) in_media_browser: bool,
    pub(super) in_media_gallery: bool,
    pub(super) gallery_job_resolves: bool,
    pub(super) inline_job_resolves: bool,
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub(super) enum TestQuoteRecovery {
    Overflow,
    SendQueue,
    Replay,
}

#[cfg(test)]
mod release_actor_tests;
#[cfg(test)]
mod size_bound_tests;
#[cfg(test)]
mod tests;
