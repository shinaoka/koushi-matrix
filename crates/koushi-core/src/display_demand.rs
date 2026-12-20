//! #2545 stage 3: the Core side of timeline display media demand and release.
//!
//! This is the state and task transition layer of
//! `docs/architecture/state-machine.md#display-media-demand-and-release-2545`,
//! kept synchronous and free of I/O so every transition is proved headlessly.
//! One [`DisplayDemandLedger`] belongs to one account session. It owns the
//! renderer views, the replace-demand sets and their grants, the shared display
//! work deduplicated by source version and rendition, the task and pinned-byte
//! accounting of Bounds item 3, completion fencing, viewer and save handles and
//! the immutable version-specific cache entries those pin.
//!
//! The ledger never performs work itself. Each transition records
//! [`DemandEffect`]s (start or cancel a task, publish or withdraw a ready
//! reference, discard a writer's own staging files, reclaim an entry, start an
//! original acquisition, release a late acquisition) that the runtime executes;
//! completions come back through [`DisplayDemandLedger::complete_task`] and
//! [`DisplayDemandLedger::original_settled`]. Time is passed in as a
//! [`Duration`] since an arbitrary origin, so expiry is deterministic.
//!
//! Wiring this ledger to the typed IPC operation, the reducer's download and
//! quote projections and the on-disk cache is stage 4.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use koushi_protocol::TimelineKey;

/// Live views per renderer connection (and at most one per pane `TimelineKey`).
pub const TIMELINE_DEMAND_VIEWS_MAX: usize = 8;
/// Entries per replacement set.
pub const TIMELINE_DEMAND_SET_ENTRIES_MAX: usize = 256;
/// Running display tasks per account (not cancelled, not settled).
pub const DISPLAY_TASKS_ACTIVE_MAX: usize = 6;
/// Started and not yet settled display tasks per account, active and retiring
/// together; this is the retiring cap.
pub const DISPLAY_TASKS_UNSETTLED_MAX: usize = 16;
/// One automatic preview rendition (disk entry, or in-memory read of it).
pub const DISPLAY_PREVIEW_ENTRY_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// One provider-GIF rendition. Provider GIFs keep their own `GifRemote` cache
/// class (128 entries / 24 MiB / 8 MiB per entry); they do not inherit the
/// 4 MiB automatic-preview rule (#2605 stage 0).
pub const PROVIDER_GIF_ENTRY_MAX_BYTES: u64 =
    crate::renderable_thumbnail::MAX_GIF_REMOTE_ENTRY_BYTES as u64;
/// Disk bytes per account pinned by live display grants and by reservations of
/// active tasks.
pub const DISPLAY_PINNED_BYTES_MAX: u64 = 256 * 1024 * 1024;
/// Renderer payload reserved by one PDF thumbnail job: the source plus the
/// thumbnail canvas backing store, whose size the job caps to the remainder.
/// Mirrored by `PDF_THUMBNAIL_JOB_RESERVED_BYTES` in
/// `apps/desktop/src/components/timeline/pdfRenderer.ts`.
pub const PDF_THUMBNAIL_JOB_RESERVED_BYTES: u64 = 16 * 1024 * 1024;
/// The existing automatic PDF thumbnail source cap, mirrored from
/// `PDF_AUTO_THUMBNAIL_MAX_BYTES` in
/// `apps/desktop/src/components/timeline/filePreview.ts`.
pub const PDF_AUTO_THUMBNAIL_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Missing renewal before Core expires a view.
pub const TIMELINE_DEMAND_VIEW_EXPIRY: Duration = Duration::from_secs(60);

/// Bytes per canvas pixel of an RGBA backing store.
pub const CANVAS_BYTES_PER_PIXEL: u64 = 4;

/// Canvas pixels a PDF thumbnail job may allocate for a source of
/// `source_bytes`, or `None` when the source is not loaded automatically (it
/// exceeds `PDF_AUTO_THUMBNAIL_MAX_BYTES`; the slot settles to `Empty` with the
/// capacity placeholder and an explicit open). The canvas backing store is
/// capped to what the reservation leaves after the source.
pub fn pdf_thumbnail_canvas_pixel_budget(source_bytes: u64) -> Option<u64> {
    if source_bytes > PDF_AUTO_THUMBNAIL_MAX_BYTES {
        return None;
    }
    Some((PDF_THUMBNAIL_JOB_RESERVED_BYTES - source_bytes) / CANVAS_BYTES_PER_PIXEL)
}

/// Largest integer a JavaScript number holds exactly (2^53 - 1).
const JS_SAFE_INTEGER_MASK: u64 = (1 << 53) - 1;

/// #2545 stage 4: the source revision Core projects for a media source, a
/// stable digest (FNV-1a, 64-bit, masked to 53 bits so a JavaScript number
/// holds it exactly) of the source identity (its MXC URI). An edit that
/// replaces the media changes the identity and so the revision; the digest is
/// independent of the Rust version, unlike `DefaultHasher`.
pub fn display_source_revision(identity: &str) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for byte in identity.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash & JS_SAFE_INTEGER_MASK
}

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u64);
    };
}

id_type!(
    /// One renderer connection (a WebView load); a reload is a new connection.
    ConnectionId
);
id_type!(
    /// A pane of the renderer; it holds at most one live view per `TimelineKey`.
    PaneId
);
id_type!(
    /// A Core-issued view instance. Ids are never reused.
    ViewId
);
id_type!(
    /// The renderer's attachment ID for one continuous interval of demand.
    AttachmentId
);
id_type!(
    /// One started display task. Ids are never reused.
    JobId
);
id_type!(
    /// A viewer, player or save handle. Ids are never reused.
    HandleId
);
id_type!(
    /// One consumer on an interim (not yet migrated) demand path.
    InterimId
);

/// Stable identity of one display slot: the row identity plus a slot name
/// within the row, never a list offset.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlotKey {
    pub row: String,
    pub slot: String,
}

impl SlotKey {
    pub fn new(row: impl Into<String>, slot: impl Into<String>) -> Self {
        Self {
            row: row.into(),
            slot: slot.into(),
        }
    }
}

/// The media source a slot displays: the event carrying the media and its
/// source revision (an edit that replaces the media bumps the revision).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceVersion {
    pub event_id: String,
    pub revision: u64,
}

impl SourceVersion {
    pub fn new(event_id: impl Into<String>, revision: u64) -> Self {
        Self {
            event_id: event_id.into(),
            revision,
        }
    }
}

/// What the renderer displays the source as. Core picks the rendition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DisplayPurpose {
    InlineMedia,
    QuoteThumbnail,
    Avatar,
    LinkPreview,
    ReceiptImage,
    FilePreview,
    /// An allowlisted provider GIF projected onto a row. Source identity is
    /// `gif:<url>` at revision 0; the slot is `gif:<occurrence>` within the
    /// row's projected `remote_gifs`.
    ProviderGif,
    /// A custom emoji occurrence in a formatted body, formatted quote or
    /// reaction. Source identity is `emoji:<mxc>` at revision 0; the slot is
    /// `body:<n>` or `quote:emoji:<n>` in occurrence order, or
    /// `reaction:<key>`.
    ImagePackEmoji,
    /// A preview tile of the room media gallery. Source identity is the
    /// gallery item's event id and the digest of its projected media source;
    /// the slot is `gallery`.
    GalleryPreview,
}

/// An automatic display rendition, chosen by Core ([`select_rendition`]).
///
/// The original-derived variants (`InlineOriginal`, `QuoteOriginal`) are the
/// original's bytes used as the inline or quote rendition. Core uses one only
/// when no thumbnail rendition exists for that purpose (animated or lossless
/// image, sticker, encrypted source without an adequate `thumbnail_file`) or
/// after the thumbnail rendition failed or exceeded
/// `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`; a cached original never replaces a
/// thumbnail rendition that exists (Media source rule 1). Their cache entries
/// are rendition-scoped, so the original kept for a save handle is never
/// reused or overwritten by them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rendition {
    /// Avatar, link-preview and receipt image thumbnails.
    Thumbnail,
    /// File preview (bounded text read, PDF thumbnail).
    BoundedPreview,
    /// Inline image: server `Thumbnail { 800, 600 }`, or for an encrypted
    /// source its `thumbnail_file`.
    InlineThumbnail,
    /// Reply quote: server `Thumbnail { 480, 360 }`, or for an encrypted
    /// source its `thumbnail_file`.
    QuoteThumbnail,
    /// The original used as the inline rendition.
    InlineOriginal,
    /// The original used as the quote rendition.
    QuoteOriginal,
    /// A provider GIF in its own `GifRemote` cache class.
    GifRemote,
}

impl Rendition {
    /// Original-derived: no `TooLarge` cap; reserves the declared size.
    pub fn is_original(self) -> bool {
        matches!(self, Self::InlineOriginal | Self::QuoteOriginal)
    }

    /// The original-derived rendition this thumbnail rendition falls back to
    /// when it fails or exceeds `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`.
    pub fn original_fallback(self) -> Option<Self> {
        match self {
            Self::InlineThumbnail => Some(Self::InlineOriginal),
            Self::QuoteThumbnail => Some(Self::QuoteOriginal),
            _ => None,
        }
    }

    pub fn is_quote(self) -> bool {
        matches!(self, Self::QuoteThumbnail | Self::QuoteOriginal)
    }

    /// A thumbnail-only rendition: it never authorizes an original open.
    pub fn is_thumbnail_only(self) -> bool {
        matches!(self, Self::Thumbnail | Self::GifRemote)
    }
}

/// Server thumbnail size of an inline image (plaintext source).
pub const INLINE_THUMBNAIL_SIZE: (u32, u32) = (800, 600);
/// Server thumbnail size of a reply quote (plaintext source): 2x the
/// 240x160 CSS preview box.
pub const QUOTE_THUMBNAIL_SIZE: (u32, u32) = (480, 360);
/// Shortest long edge of an encrypted `thumbnail_file` used inline; a smaller
/// one would degrade the image, so the original is used instead.
pub const INLINE_THUMBNAIL_FILE_MIN_LONG_EDGE: u32 = 800;
/// Shortest long edge of an encrypted `thumbnail_file` used for a quote.
pub const QUOTE_THUMBNAIL_FILE_MIN_LONG_EDGE: u32 = 480;
/// Reservation of an original-derived entry whose `info.size` is unknown.
pub const ORIGINAL_UNKNOWN_SIZE_RESERVED_BYTES: u64 = 4 * 1024 * 1024;

/// The image shape that decides whether a thumbnail rendition exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaShape {
    /// A lossy still image (JPEG, lossy WebP, ...).
    #[default]
    StillImage,
    /// PNG or lossless WebP: kept original inline so text screenshots are
    /// not degraded.
    LosslessStill,
    /// GIF, animated WebP or APNG.
    Animated,
    /// Not an image (video poster, file): no original-derived rendition.
    Other,
}

/// What Core's projection knows about a source's media, as rendition
/// selection needs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaFacts {
    pub shape: MediaShape,
    pub sticker: bool,
    /// The media is an encrypted file (no server thumbnail).
    pub encrypted: bool,
    /// Long edge of the encrypted source's `thumbnail_file`, if it has one.
    pub thumbnail_file_long_edge: Option<u32>,
    /// The original's declared `info.size`.
    pub declared_size: Option<u64>,
}

/// Core's rendition choice for `purpose` (Media source rule 1).
///
/// - Inline, plaintext still image: `InlineThumbnail` (server
///   `Thumbnail { 800, 600 }`), except PNG and lossless WebP, which stay
///   original.
/// - Inline, encrypted still image (lossless or not): `InlineThumbnail` (its
///   `thumbnail_file`) when that file's long edge is at least 800 px, else
///   the original.
/// - Animated images and stickers: the original.
/// - Quotes follow the same rules at 480x360 (`QUOTE_THUMBNAIL_FILE_MIN_LONG_EDGE`
///   for an encrypted `thumbnail_file`); a lossless still image is quoted
///   through the thumbnail, because the quote box is small.
/// - A thumbnail that fails or exceeds `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`
///   falls back to the original at completion
///   ([`Rendition::original_fallback`]).
pub fn select_rendition(purpose: DisplayPurpose, facts: &MediaFacts) -> Rendition {
    match purpose {
        DisplayPurpose::InlineMedia => {
            if uses_original(facts, INLINE_THUMBNAIL_FILE_MIN_LONG_EDGE, true) {
                Rendition::InlineOriginal
            } else {
                Rendition::InlineThumbnail
            }
        }
        DisplayPurpose::QuoteThumbnail => {
            if uses_original(facts, QUOTE_THUMBNAIL_FILE_MIN_LONG_EDGE, false) {
                Rendition::QuoteOriginal
            } else {
                Rendition::QuoteThumbnail
            }
        }
        other => other.rendition(),
    }
}

fn uses_original(facts: &MediaFacts, min_long_edge: u32, lossless_stays_original: bool) -> bool {
    match facts.shape {
        MediaShape::Other => false,
        MediaShape::Animated => true,
        _ if facts.sticker => true,
        // The lossless exception is for the server thumbnail of a plaintext
        // source; an encrypted source is decided by its `thumbnail_file`.
        MediaShape::LosslessStill if lossless_stays_original && !facts.encrypted => true,
        _ if facts.encrypted => facts
            .thumbnail_file_long_edge
            .is_none_or(|edge| edge < min_long_edge),
        _ => false,
    }
}

impl DisplayPurpose {
    /// The thumbnail rendition of `purpose`, before media facts are known
    /// (a lossy plaintext still image). Core picks with [`select_rendition`].
    pub fn rendition(self) -> Rendition {
        match self {
            Self::Avatar
            | Self::LinkPreview
            | Self::ReceiptImage
            | Self::ImagePackEmoji
            | Self::GalleryPreview => Rendition::Thumbnail,
            Self::QuoteThumbnail => Rendition::QuoteThumbnail,
            Self::InlineMedia => Rendition::InlineThumbnail,
            Self::FilePreview => Rendition::BoundedPreview,
            Self::ProviderGif => Rendition::GifRemote,
        }
    }
}

/// Deduplication key of shared display work and of its cache entry: source
/// version and rendition, within this account.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkKey {
    pub source: SourceVersion,
    pub rendition: Rendition,
}

/// One entry of a replacement set, in the renderer's viewport order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DemandEntry {
    pub slot: SlotKey,
    pub attachment: AttachmentId,
    pub source: SourceVersion,
    pub purpose: DisplayPurpose,
}

impl DemandEntry {
    fn work_key(&self, facts: &MediaFacts) -> WorkKey {
        WorkKey {
            source: self.source.clone(),
            rendition: select_rendition(self.purpose, facts),
        }
    }
}

/// Surface of a display view on one pane and timeline (#2605).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DisplaySurface {
    #[default]
    Timeline,
    Gallery,
}

/// Scope of a view: renderer connection, pane, surface, exact timeline and the
/// actor and timeline generations it was opened under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewScope {
    pub connection: ConnectionId,
    pub pane: PaneId,
    pub surface: DisplaySurface,
    pub timeline: TimelineKey,
    pub actor_generation: u64,
    pub timeline_generation: u64,
}

/// Result of validating a source against Core's projection or quote ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceValidity {
    Valid,
    Redacted,
    /// The source revision is no longer current (edited media).
    Replaced,
    Unauthorized,
    /// The row or event is outside every projection and ledger.
    Unknown,
}

/// Core's projection, as the ledger needs it. Production implements it over
/// the timeline projection and the quote ledger; tests use fixed fakes.
pub trait DemandSourceValidator {
    /// Validate one replace-demand entry: the row must be in the projection
    /// of `timeline` and display `source`.
    fn validate_entry(
        &self,
        timeline: &TimelineKey,
        row: &str,
        source: &SourceVersion,
    ) -> SourceValidity;
    fn validate_slot(&self, timeline: &TimelineKey, entry: &DemandEntry) -> SourceValidity {
        self.validate_entry(timeline, &entry.slot.row, &entry.source)
    }
    /// Validate an independent original acquisition from a row-origin open
    /// (Core demand rule 2, the exit-wins order). Does not authorize sources
    /// that exist only on non-row surfaces such as the room media gallery.
    fn validate_open(&self, source: &SourceVersion) -> SourceValidity;
    /// Validate an explicit original acquisition (gallery launch, composer
    /// quote, or explicit viewer/save handle). Defaults to [`Self::validate_open`].
    fn validate_explicit_open(&self, source: &SourceVersion) -> SourceValidity {
        self.validate_open(source)
    }
    /// The media facts rendition selection needs ([`select_rendition`]).
    fn media_facts(&self, source: &SourceVersion) -> MediaFacts;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemandError {
    /// `TIMELINE_DEMAND_VIEWS_MAX` live views on this connection.
    ViewCapacity,
    /// The pane already has a live view of this `TimelineKey`.
    PaneViewExists,
    /// The view was closed, expired or retired; its token never revives.
    ViewRetired,
    UnknownView,
    /// The request names generations other than the view's.
    StaleGeneration,
    /// Older than the accepted revision.
    StaleRevision,
    /// Same revision as the accepted one with a different payload.
    ConflictingRevision,
    /// More than `TIMELINE_DEMAND_SET_ENTRIES_MAX` entries. Core installed
    /// the empty set at this revision.
    DemandSetTooLarge,
    /// The account session was logged out.
    SessionRetired,
}

/// Why an entry of an accepted set holds no grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryRefusal {
    Invalid(SourceValidity),
    DuplicateSlot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaceAck {
    pub view: ViewId,
    pub revision: u64,
    /// An identical replay of the accepted revision.
    pub replayed: bool,
    pub refused: Vec<(SlotKey, EntryRefusal)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskOutcome {
    /// The writer staged a rendition of `bytes` bytes whose content identity
    /// is `digest`.
    Published {
        bytes: u64,
        digest: u64,
    },
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalidation {
    /// The media was replaced under the same event ID.
    Edited,
    Redacted,
    AuthorizationLost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleKind {
    Viewer,
    Save,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenOutcome {
    Handle {
        handle: HandleId,
        /// The handle took its own pin on the displayed preview entry.
        preview_pinned: bool,
    },
    /// No handle was created.
    Unavailable(SourceValidity),
}

/// Why a slot's work settled without a ready reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettledReason {
    Failed,
    /// Larger than `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`: capacity placeholder and
    /// an explicit open.
    TooLarge,
    /// The source was edited or redacted; demand must change.
    Invalidated,
}

/// Instructions for the runtime, in the order the transitions produced them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DemandEffect {
    StartTask {
        job: JobId,
        work: WorkKey,
    },
    /// Signal cancellation. The task stays counted as retiring until it
    /// settles; nothing waits for it.
    CancelTask {
        job: JobId,
    },
    ReadyPublished {
        work: WorkKey,
        from_cache: bool,
    },
    WithdrawReady {
        work: WorkKey,
    },
    WorkSettled {
        work: WorkKey,
        reason: SettledReason,
    },
    /// The thumbnail rendition `from` failed or exceeded
    /// `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`: its consumers now demand the
    /// original-derived rendition `to` (the slot stays `Pending`, no
    /// placeholder). `to` starts in the account-wide order like any work.
    RenditionFallback {
        from: WorkKey,
        to: WorkKey,
        reason: SettledReason,
    },
    /// The last consumer of a quote rendition of `source` is gone: drop the
    /// quote's per-pane fetch state (`reply_quote_thumbnails`), so it never
    /// outlives its grants and never becomes a history key.
    QuoteReleased {
        source: SourceVersion,
    },
    /// The settled job's output is dropped: discard its own staging files.
    DiscardStaging {
        job: JobId,
    },
    ReclaimEntry {
        work: WorkKey,
    },
    GrantRevoked {
        view: ViewId,
        slot: SlotKey,
    },
    StartOriginal {
        handle: HandleId,
        source: SourceVersion,
    },
    /// Retained access, not a new acquisition: `handle` (a save accepted from
    /// `from`) takes its own hold on the original `from` already acquired.
    /// Nothing is fetched; `ReleaseOriginal { handle }` later releases exactly
    /// this hold, and closing `from` leaves it in place.
    RetainOriginal {
        handle: HandleId,
        from: HandleId,
        source: SourceVersion,
    },
    /// An original arrived for a handle that is already closed, or for a
    /// version other than the one the handle was authorized for: release it on
    /// arrival.
    ReleaseLateAcquisition {
        handle: HandleId,
    },
    /// The handle closed while its original acquisition was still pending:
    /// cancel it (a late arrival is then released on arrival).
    CancelOriginal {
        handle: HandleId,
    },
    /// The handle closed after its original was acquired: release exactly the
    /// hold acquired on its behalf. Other handles keep their own holds.
    ReleaseOriginal {
        handle: HandleId,
    },
}

/// Counts at a settled checkpoint, for the Observable invariants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DemandCounts {
    pub views: usize,
    pub live_grants: usize,
    pub interim_consumers: usize,
    pub works: usize,
    pub deferred_works: usize,
    pub ready_works: usize,
    pub active_tasks: usize,
    pub retiring_tasks: usize,
    pub pinned_bytes: u64,
    pub handles: usize,
    pub cache_entries: usize,
    pub retired_cache_entries: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Consumer {
    Grant(ViewId, u64),
    Interim(InterimId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WorkState {
    Deferred,
    Running(JobId),
    Ready { bytes: u64 },
    Settled(SettledReason),
}

/// A queue of the account-wide order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Queue {
    View(ViewId),
    Interim,
}

#[derive(Debug)]
struct Work {
    consumers: BTreeSet<Consumer>,
    state: WorkState,
    facts: WorkFacts,
}

impl Work {
    fn new(state: WorkState, facts: WorkFacts) -> Self {
        Self {
            consumers: BTreeSet::new(),
            state,
            facts,
        }
    }
}

/// What shared work keeps from the media facts it was selected from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WorkFacts {
    /// The original's declared `info.size`, reserved by an original-derived
    /// task (and by a fallback to one).
    declared_size: Option<u64>,
    /// The media is an image, so a failed or too-large thumbnail may fall
    /// back to its original-derived rendition. A video poster or file
    /// thumbnail never does: its original is not an image.
    original_fallback: bool,
}

impl From<&MediaFacts> for WorkFacts {
    fn from(facts: &MediaFacts) -> Self {
        Self {
            declared_size: facts.declared_size,
            original_fallback: facts.shape != MediaShape::Other,
        }
    }
}

/// Pinned bytes a task for `work` reserves until it publishes or settles: a
/// generated thumbnail reserves `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`, an
/// original-derived rendition its declared `info.size`
/// (`ORIGINAL_UNKNOWN_SIZE_RESERVED_BYTES` when unknown).
fn task_reservation(rendition: Rendition, declared_size: Option<u64>) -> u64 {
    if rendition == Rendition::GifRemote {
        PROVIDER_GIF_ENTRY_MAX_BYTES
    } else if rendition == Rendition::BoundedPreview {
        // A bounded PDF source may be larger than its generated preview.
        declared_size.unwrap_or_default().clamp(
            DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
            PDF_AUTO_THUMBNAIL_MAX_BYTES,
        )
    } else if rendition.is_original() {
        declared_size.unwrap_or(ORIGINAL_UNKNOWN_SIZE_RESERVED_BYTES)
    } else {
        DISPLAY_PREVIEW_ENTRY_MAX_BYTES
    }
}

#[derive(Debug)]
struct Job {
    work: WorkKey,
    retiring: bool,
    cancellable: bool,
    /// Pinned bytes reserved from start until the job settles.
    reserved: u64,
}

#[derive(Clone, Debug)]
struct Grant {
    id: u64,
    attachment: AttachmentId,
    work: WorkKey,
}

#[derive(Debug)]
enum AcceptedPayload {
    Entries(Vec<DemandEntry>),
    /// An oversized set is kept as its length and digest, never as entries.
    Oversized {
        len: usize,
        digest: u64,
    },
}

#[derive(Debug)]
struct View {
    scope: ViewScope,
    accepted_revision: Option<u64>,
    accepted: AcceptedPayload,
    accepted_seq: u64,
    last_renewal: Duration,
    /// Granted slots, in the entry order of the accepted revision.
    order: Vec<SlotKey>,
    grants: BTreeMap<SlotKey, Grant>,
    /// Why each first occurrence of a slot of the accepted set holds no
    /// grant: refused when installed, or revoked since.
    refused: BTreeMap<SlotKey, EntryRefusal>,
}

#[derive(Debug)]
struct CacheEntry {
    bytes: u64,
    digest: u64,
    retired: bool,
    handle_pins: BTreeSet<HandleId>,
}

#[derive(Debug)]
struct Handle {
    kind: HandleKind,
    source: SourceVersion,
    preview: Option<WorkKey>,
    acquired: bool,
}

/// Core's display demand state for one account session.
#[derive(Debug, Default)]
pub struct DisplayDemandLedger {
    retired: bool,
    next_view: u64,
    next_job: u64,
    next_handle: u64,
    next_interim: u64,
    next_grant: u64,
    next_seq: u64,
    /// Queues that had their turn in the current pass of the account-wide
    /// order. A pass ends when no other queue with deferred work is left.
    served: BTreeSet<Queue>,
    views: BTreeMap<ViewId, View>,
    interim: BTreeMap<InterimId, WorkKey>,
    works: BTreeMap<WorkKey, Work>,
    jobs: BTreeMap<JobId, Job>,
    cache: BTreeMap<WorkKey, CacheEntry>,
    handles: BTreeMap<HandleId, Handle>,
    /// Source versions invalidated in this session. They are never admitted
    /// again, so a retired entry a holder still reads is never replaced.
    invalidated: BTreeSet<SourceVersion>,
    /// Quoted events whose last quote work went, judged by
    /// `flush_quote_releases` (after a whole replacement when batching).
    quote_release_pending: BTreeSet<SourceVersion>,
    quote_release_batch: bool,
    effects: Vec<DemandEffect>,
    /// The account's shared display task counter (#2545 stage 4), when the
    /// runtime binds one: the interim avatar bridge and link-preview images
    /// take their places there, so a ledger start is admitted against it too.
    task_places: Option<std::sync::Arc<crate::display_task_places::DisplayTaskPlaces>>,
}

impl DisplayDemandLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Share the task caps with the account's other display tasks. Deferred
    /// work is started again if the counter has room.
    pub fn bind_task_places(
        &mut self,
        places: Option<std::sync::Arc<crate::display_task_places::DisplayTaskPlaces>>,
    ) {
        self.task_places = places;
        self.pump();
    }

    /// The shared counter changed (an external task settled): start deferred
    /// work that now fits.
    pub fn task_places_changed(&mut self) {
        self.pump();
    }

    /// Drain the effects recorded since the last call.
    pub fn take_effects(&mut self) -> Vec<DemandEffect> {
        std::mem::take(&mut self.effects)
    }

    // ----- views -------------------------------------------------------

    pub fn open_view(&mut self, scope: ViewScope, now: Duration) -> Result<ViewId, DemandError> {
        if self.retired {
            return Err(DemandError::SessionRetired);
        }
        let on_connection = self
            .views
            .values()
            .filter(|view| view.scope.connection == scope.connection);
        let mut live = 0;
        for view in on_connection {
            if view.scope.pane == scope.pane
                && view.scope.surface == scope.surface
                && view.scope.timeline == scope.timeline
            {
                return Err(DemandError::PaneViewExists);
            }
            live += 1;
        }
        if live >= TIMELINE_DEMAND_VIEWS_MAX {
            return Err(DemandError::ViewCapacity);
        }
        let id = ViewId(self.next_view);
        self.next_view += 1;
        self.views.insert(
            id,
            View {
                scope,
                accepted_revision: None,
                accepted: AcceptedPayload::Entries(Vec::new()),
                accepted_seq: 0,
                last_renewal: now,
                order: Vec::new(),
                grants: BTreeMap::new(),
                refused: BTreeMap::new(),
            },
        );
        Ok(id)
    }

    fn live_view(&mut self, view: ViewId) -> Result<&mut View, DemandError> {
        if self.retired {
            return Err(DemandError::SessionRetired);
        }
        if view.0 >= self.next_view {
            return Err(DemandError::UnknownView);
        }
        self.views.get_mut(&view).ok_or(DemandError::ViewRetired)
    }

    /// Renew a view without changing its set.
    pub fn renew(&mut self, view: ViewId, now: Duration) -> Result<(), DemandError> {
        self.live_view(view)?.last_renewal = now;
        Ok(())
    }

    /// Close a view: its token is retired permanently and its grants are
    /// released. A late or repeated close is a no-op and returns `false`; it
    /// never touches a replacement view or a handle.
    pub fn close_view(&mut self, view: ViewId) -> bool {
        if !self.views.contains_key(&view) {
            return false;
        }
        self.retire_view(view);
        self.pump();
        true
    }

    /// Expire every view whose renewal is missing for
    /// `TIMELINE_DEMAND_VIEW_EXPIRY` (this also covers a lost close).
    pub fn expire(&mut self, now: Duration) -> Vec<ViewId> {
        let expired: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| {
                now.saturating_sub(view.last_renewal) >= TIMELINE_DEMAND_VIEW_EXPIRY
            })
            .map(|(id, _)| *id)
            .collect();
        self.retire_views(&expired);
        expired
    }

    /// When the next view expires: the oldest renewal (an open, a renewal or
    /// an accepted replacement) plus `TIMELINE_DEMAND_VIEW_EXPIRY`. `None`
    /// without views.
    pub fn next_expiry(&self) -> Option<Duration> {
        if self.retired {
            return None;
        }
        self.views
            .values()
            .map(|view| view.last_renewal)
            .min()
            .map(|renewal| renewal + TIMELINE_DEMAND_VIEW_EXPIRY)
    }

    /// Renderer reload, window destruction or terminal transport failure.
    pub fn connection_lost(&mut self, connection: ConnectionId) -> Vec<ViewId> {
        let lost: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| view.scope.connection == connection)
            .map(|(id, _)| *id)
            .collect();
        self.retire_views(&lost);
        lost
    }

    /// A timeline's actor or timeline generation changed: retire its views
    /// opened under any other generation.
    pub fn generation_changed(
        &mut self,
        timeline: &TimelineKey,
        actor_generation: u64,
        timeline_generation: u64,
    ) -> Vec<ViewId> {
        let stale: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(_, view)| {
                // A gallery view reads the room gallery projection, not the
                // timeline window, so a window generation change does not
                // make its sources stale (#2605); its entries are still
                // revalidated one by one.
                view.scope.surface == DisplaySurface::Timeline
                    && view.scope.timeline == *timeline
                    && (view.scope.actor_generation != actor_generation
                        || view.scope.timeline_generation != timeline_generation)
            })
            .map(|(id, _)| *id)
            .collect();
        self.retire_views(&stale);
        stale
    }

    /// Logout or session change: retire every view, interim consumer and
    /// handle. Started tasks keep retiring until they settle, fenced.
    pub fn logout(&mut self) {
        let views: Vec<ViewId> = self.views.keys().copied().collect();
        for view in views {
            self.retire_view(view);
        }
        let interim: Vec<InterimId> = self.interim.keys().copied().collect();
        for id in interim {
            self.release_interim_inner(id);
        }
        let handles: Vec<HandleId> = self.handles.keys().copied().collect();
        for handle in handles {
            self.close_handle(handle);
        }
        for entry in self.cache.values_mut() {
            entry.retired = true;
        }
        self.reclaim_unpinned_retired();
        self.retired = true;
    }

    fn retire_views(&mut self, views: &[ViewId]) {
        for view in views {
            self.retire_view(*view);
        }
        self.pump();
    }

    fn retire_view(&mut self, view: ViewId) {
        self.served.remove(&Queue::View(view));
        if let Some(state) = self.views.remove(&view) {
            for (_, grant) in state.grants {
                self.release_consumer(&grant.work, Consumer::Grant(view, grant.id));
            }
        }
    }

    // ----- replace demand ----------------------------------------------

    /// Install a complete demand set for `view` (Core demand rules 1, 3 to 5).
    #[allow(clippy::too_many_arguments)]
    pub fn replace_demand(
        &mut self,
        view: ViewId,
        actor_generation: u64,
        timeline_generation: u64,
        revision: u64,
        entries: Vec<DemandEntry>,
        validator: &dyn DemandSourceValidator,
        now: Duration,
    ) -> Result<ReplaceAck, DemandError> {
        let seq = self.next_seq;
        let state = self.live_view(view)?;
        if state.scope.actor_generation != actor_generation
            || state.scope.timeline_generation != timeline_generation
        {
            return Err(DemandError::StaleGeneration);
        }
        let timeline = state.scope.timeline.clone();
        if let Some(accepted) = state.accepted_revision {
            if revision < accepted {
                return Err(DemandError::StaleRevision);
            }
            if revision == accepted {
                let (identical, oversized) = match &state.accepted {
                    AcceptedPayload::Entries(accepted) => (*accepted == entries, false),
                    AcceptedPayload::Oversized { len, digest } => (
                        *len == entries.len() && *digest == digest_of(&entries),
                        true,
                    ),
                };
                if !identical {
                    return Err(DemandError::ConflictingRevision);
                }
                // An identical replay restates the accepted set: it renews.
                state.last_renewal = now;
                return if oversized {
                    Err(DemandError::DemandSetTooLarge)
                } else {
                    Ok(self.replay(view, &timeline, &entries, validator))
                };
            }
        }
        // Only an accepted replacement renews the view: a rejected one (stale
        // generation, stale or conflicting revision) never extends it.
        state.last_renewal = now;
        self.next_seq += 1;
        if entries.len() > TIMELINE_DEMAND_SET_ENTRIES_MAX {
            let payload = AcceptedPayload::Oversized {
                len: entries.len(),
                digest: digest_of(&entries),
            };
            self.install(view, revision, seq, payload, Vec::new());
            self.pump();
            return Err(DemandError::DemandSetTooLarge);
        }
        let refused = refusals(&timeline, &entries, validator);
        let refused_slots: BTreeMap<SlotKey, EntryRefusal> = refused
            .iter()
            .filter(|(_, refusal)| matches!(refusal, EntryRefusal::Invalid(_)))
            .cloned()
            .collect();
        let mut seen = BTreeSet::new();
        let granted: Vec<Granted> = entries
            .iter()
            .filter(|entry| {
                !refused_slots.contains_key(&entry.slot) && seen.insert(entry.slot.clone())
            })
            .map(|entry| {
                let facts = validator.media_facts(&entry.source);
                Granted {
                    work: entry.work_key(&facts),
                    facts: WorkFacts::from(&facts),
                    entry: entry.clone(),
                }
            })
            .collect();
        self.install(
            view,
            revision,
            seq,
            AcceptedPayload::Entries(entries),
            granted,
        );
        if let Some(state) = self.views.get_mut(&view) {
            state.refused = refused_slots;
        }
        self.pump();
        Ok(ReplaceAck {
            view,
            revision,
            replayed: false,
            refused,
        })
    }

    /// An identical replay of the accepted revision. The acknowledgement
    /// describes the installed set: an entry refused at installation (or
    /// revoked since) is reported with that refusal, and an entry whose grant
    /// no longer validates loses the grant in this step before it is reported
    /// as refused. A replay never grants an entry the installed set refused.
    fn replay(
        &mut self,
        view: ViewId,
        timeline: &TimelineKey,
        entries: &[DemandEntry],
        validator: &dyn DemandSourceValidator,
    ) -> ReplaceAck {
        let revision = self
            .views
            .get(&view)
            .and_then(|state| state.accepted_revision)
            .unwrap_or_default();
        let mut seen = BTreeSet::new();
        let mut refused = Vec::new();
        for entry in entries {
            if !seen.insert(&entry.slot) {
                refused.push((entry.slot.clone(), EntryRefusal::DuplicateSlot));
                continue;
            }
            let Some(state) = self.views.get_mut(&view) else {
                break;
            };
            if let Some(refusal) = state.refused.get(&entry.slot) {
                refused.push((entry.slot.clone(), *refusal));
                continue;
            }
            let validity = validator.validate_slot(timeline, entry);
            if validity == SourceValidity::Valid {
                continue;
            }
            let refusal = EntryRefusal::Invalid(validity);
            state.refused.insert(entry.slot.clone(), refusal);
            if let Some(grant) = state.grants.remove(&entry.slot) {
                state.order.retain(|key| *key != entry.slot);
                self.release_consumer(&grant.work, Consumer::Grant(view, grant.id));
                self.effects.push(DemandEffect::GrantRevoked {
                    view,
                    slot: entry.slot.clone(),
                });
            }
            refused.push((entry.slot.clone(), refusal));
        }
        self.pump();
        ReplaceAck {
            view,
            revision,
            replayed: true,
            refused,
        }
    }

    /// Apply additions and removals of one accepted set in a single step.
    fn install(
        &mut self,
        view: ViewId,
        revision: u64,
        seq: u64,
        payload: AcceptedPayload,
        granted: Vec<Granted>,
    ) {
        let Some(state) = self.views.get_mut(&view) else {
            return;
        };
        state.accepted_revision = Some(revision);
        state.accepted = payload;
        state.accepted_seq = seq;
        state.refused.clear();
        let mut old = std::mem::take(&mut state.grants);
        let mut new_grants = BTreeMap::new();
        let mut order = Vec::with_capacity(granted.len());
        let mut added = Vec::new();
        let mut released = Vec::new();
        for Granted { entry, work, facts } in granted {
            let kept = match old.remove(&entry.slot) {
                // A grant whose thumbnail fell back to the original keeps
                // its (original-derived) work.
                Some(grant)
                    if grant.attachment == entry.attachment
                        && (grant.work == work || is_fallback_of(&grant.work, &work)) =>
                {
                    Some(grant)
                }
                Some(departing) => {
                    released.push(departing);
                    None
                }
                None => None,
            };
            let grant = match kept {
                Some(grant) => grant,
                None => {
                    let id = self.next_grant;
                    self.next_grant += 1;
                    added.push((
                        entry.slot.clone(),
                        work.clone(),
                        facts,
                        Consumer::Grant(view, id),
                    ));
                    Grant {
                        id,
                        attachment: entry.attachment,
                        work,
                    }
                }
            };
            order.push(entry.slot.clone());
            new_grants.insert(entry.slot, grant);
        }
        state.grants = new_grants;
        state.order = order;
        // Removals first, so a slot re-added under a new attachment never
        // revives the departing grant's job. The last-quote-consumer
        // transition is judged only once the whole replacement is applied:
        // a quote leaving one slot while another slot of the same set
        // enters is not a release of the quoted event.
        released.extend(old.into_values());
        self.quote_release_batch = true;
        for grant in released {
            self.release_consumer(&grant.work, Consumer::Grant(view, grant.id));
        }
        for (slot, work, facts, consumer) in added {
            let joined = self.add_consumer(work, facts, consumer);
            if let Some(grant) = self
                .views
                .get_mut(&view)
                .and_then(|state| state.grants.get_mut(&slot))
            {
                grant.work = joined;
            }
        }
        self.quote_release_batch = false;
        self.flush_quote_releases();
    }

    // ----- interim paths -----------------------------------------------

    /// A consumer on an interim path (`DownloadMedia` for an inline slot,
    /// `RequestReplyQuoteThumbnail`, the avatar bridge, a link-preview image).
    /// It shares the task and byte accounting with replace demand.
    /// `facts` are the projection's media facts of `source`; Core selects the
    /// rendition from them as for replace demand.
    pub fn request_interim(
        &mut self,
        source: SourceVersion,
        purpose: DisplayPurpose,
        facts: &MediaFacts,
    ) -> Result<InterimId, DemandError> {
        if self.retired {
            return Err(DemandError::SessionRetired);
        }
        let id = InterimId(self.next_interim);
        self.next_interim += 1;
        let work = WorkKey {
            source,
            rendition: select_rendition(purpose, facts),
        };
        let work = self.add_consumer(work, WorkFacts::from(facts), Consumer::Interim(id));
        self.interim.insert(id, work);
        self.pump();
        Ok(id)
    }

    /// Release an interim consumer; its deferred entry goes with it.
    pub fn release_interim(&mut self, id: InterimId) -> bool {
        let released = self.release_interim_inner(id);
        self.pump();
        released
    }

    fn release_interim_inner(&mut self, id: InterimId) -> bool {
        match self.interim.remove(&id) {
            Some(work) => {
                self.release_consumer(&work, Consumer::Interim(id));
                true
            }
            None => false,
        }
    }

    // ----- shared work -------------------------------------------------

    /// Add a consumer. New work for an invalidated version is never
    /// admitted: it settles `Invalidated` at once, so it can neither start a
    /// writer nor be served by the retired entry of that version.
    ///
    /// A new consumer of a thumbnail rendition joins live work that already
    /// fell back to the original for the same version instead of retrying
    /// the thumbnail. Returns the work the consumer joined.
    fn add_consumer(&mut self, work: WorkKey, facts: WorkFacts, consumer: Consumer) -> WorkKey {
        let work = match work.rendition.original_fallback() {
            Some(rendition) if facts.original_fallback && !self.works.contains_key(&work) => {
                let fallback = WorkKey {
                    source: work.source.clone(),
                    rendition,
                };
                let fell_back = self
                    .works
                    .get(&fallback)
                    .is_some_and(|state| !matches!(state.state, WorkState::Settled(_)));
                if fell_back { fallback } else { work }
            }
            _ => work,
        };
        if !self.works.contains_key(&work) && self.invalidated.contains(&work.source) {
            self.effects.push(DemandEffect::WorkSettled {
                work: work.clone(),
                reason: SettledReason::Invalidated,
            });
            self.works.insert(
                work.clone(),
                Work::new(WorkState::Settled(SettledReason::Invalidated), facts),
            );
        }
        self.works
            .entry(work.clone())
            .or_insert_with(|| Work::new(WorkState::Deferred, facts))
            .consumers
            .insert(consumer);
        work
    }

    /// Deferred work whose version turned out to be invalidated settles
    /// without a writer.
    fn settle_invalidated(&mut self, work: &WorkKey) {
        if let Some(state) = self.works.get_mut(work) {
            state.state = WorkState::Settled(SettledReason::Invalidated);
        }
        self.effects.push(DemandEffect::WorkSettled {
            work: work.clone(),
            reason: SettledReason::Invalidated,
        });
    }

    /// Core release (Core demand rule 4): drop one consumer; with the last
    /// one gone withdraw the ready reference, drop deferred work and signal
    /// cancellation without waiting.
    fn release_consumer(&mut self, work: &WorkKey, consumer: Consumer) {
        let Some(state) = self.works.get_mut(work) else {
            return;
        };
        state.consumers.remove(&consumer);
        if !state.consumers.is_empty() {
            return;
        }
        let state = self.works.remove(work).map(|work| work.state);
        if work.rendition.is_quote() {
            self.quote_release_pending.insert(work.source.clone());
            if !self.quote_release_batch {
                self.flush_quote_releases();
            }
        }
        match state {
            Some(WorkState::Running(job)) => self.retire_job(job),
            Some(WorkState::Ready { .. }) => {
                self.effects
                    .push(DemandEffect::WithdrawReady { work: work.clone() });
                self.reclaim_unpinned_retired();
            }
            _ => {}
        }
    }

    /// Report `QuoteReleased` for each pending quoted event that no quote
    /// work demands any more.
    fn flush_quote_releases(&mut self) {
        for source in std::mem::take(&mut self.quote_release_pending) {
            let demanded = self
                .works
                .keys()
                .any(|other| other.rendition.is_quote() && other.source == source);
            if !demanded {
                self.effects.push(DemandEffect::QuoteReleased { source });
            }
        }
    }

    fn retire_job(&mut self, job: JobId) {
        if let Some(state) = self.jobs.get_mut(&job)
            && !state.retiring
        {
            state.retiring = true;
            if state.cancellable {
                self.effects.push(DemandEffect::CancelTask { job });
            }
        }
    }

    /// The executor reports that `job` entered a phase that cannot be
    /// cancelled (for example a disk publication). It still retires, holding
    /// its reservation until it settles.
    pub fn set_job_cancellable(&mut self, job: JobId, cancellable: bool) {
        if let Some(state) = self.jobs.get_mut(&job) {
            state.cancellable = cancellable;
        }
    }

    /// A task settled. Its output is applied only if a live consumer still
    /// names this job; otherwise it is dropped and its staging discarded.
    pub fn complete_task(&mut self, job: JobId, outcome: TaskOutcome) -> bool {
        let Some(state) = self.jobs.remove(&job) else {
            return false;
        };
        let live = !state.retiring
            && self
                .works
                .get(&state.work)
                .is_some_and(|work| work.state == WorkState::Running(job));
        if !live {
            if matches!(outcome, TaskOutcome::Published { .. }) {
                self.effects.push(DemandEffect::DiscardStaging { job });
            }
            self.pump();
            return false;
        }
        let work_key = state.work;
        let fallback = work_key.rendition.original_fallback().filter(|_| {
            self.works
                .get(&work_key)
                .is_some_and(|work| work.facts.original_fallback)
        });
        let next = match outcome {
            // The `TooLarge` cap applies only to generated thumbnails; an
            // original-derived rendition is accepted at its real size.
            TaskOutcome::Published { bytes, .. }
                if !work_key.rendition.is_original() && bytes > state.reserved =>
            {
                self.effects.push(DemandEffect::DiscardStaging { job });
                if let Some(rendition) = fallback {
                    self.fall_back_to_original(work_key, rendition, SettledReason::TooLarge);
                    self.pump();
                    return true;
                }
                WorkState::Settled(SettledReason::TooLarge)
            }
            TaskOutcome::Failed if fallback.is_some() => {
                if let Some(rendition) = fallback {
                    self.fall_back_to_original(work_key, rendition, SettledReason::Failed);
                }
                self.pump();
                return true;
            }
            TaskOutcome::Published { bytes, digest } => {
                match self.cache.get(&work_key) {
                    // Entries are immutable: a concurrent publication of the
                    // same version keeps the first entry.
                    Some(entry) if !entry.retired => {
                        self.effects.push(DemandEffect::DiscardStaging { job });
                        WorkState::Ready { bytes: entry.bytes }
                    }
                    // A retired entry is an invalidated version a holder may
                    // still read: it is never replaced, and its version is
                    // never served again.
                    Some(_) => {
                        self.effects.push(DemandEffect::DiscardStaging { job });
                        WorkState::Settled(SettledReason::Invalidated)
                    }
                    None if self.invalidated.contains(&work_key.source) => {
                        self.effects.push(DemandEffect::DiscardStaging { job });
                        WorkState::Settled(SettledReason::Invalidated)
                    }
                    None => {
                        self.cache.insert(
                            work_key.clone(),
                            CacheEntry {
                                bytes,
                                digest,
                                retired: false,
                                handle_pins: BTreeSet::new(),
                            },
                        );
                        WorkState::Ready { bytes }
                    }
                }
            }
            TaskOutcome::Failed | TaskOutcome::Cancelled => {
                WorkState::Settled(SettledReason::Failed)
            }
        };
        // Publication settles the reservation to the real size, which is
        // admitted like a cache hit: if it does not fit beside what is
        // pinned (and something else is pinned), the slot stays pending and
        // the published entry is pinned in its turn of the account-wide
        // order. Never a rejection or a placeholder.
        let next = match next {
            WorkState::Ready { bytes } if !self.fits_pinned(bytes) => WorkState::Deferred,
            other => other,
        };
        match &next {
            WorkState::Ready { .. } => self.effects.push(DemandEffect::ReadyPublished {
                work: work_key.clone(),
                from_cache: false,
            }),
            WorkState::Settled(reason) => self.effects.push(DemandEffect::WorkSettled {
                work: work_key.clone(),
                reason: *reason,
            }),
            _ => {}
        }
        if let Some(work) = self.works.get_mut(&work_key) {
            work.state = next;
        }
        self.pump();
        true
    }

    /// The thumbnail work `from` failed or was too large: move its consumers
    /// (grants and interim) to the original-derived rendition of the same
    /// version, which is then admitted in the account-wide order with the
    /// declared size reserved.
    fn fall_back_to_original(
        &mut self,
        from: WorkKey,
        rendition: Rendition,
        reason: SettledReason,
    ) {
        let Some(old) = self.works.remove(&from) else {
            return;
        };
        let to = WorkKey {
            source: from.source.clone(),
            rendition,
        };
        for grant in self
            .views
            .values_mut()
            .flat_map(|view| view.grants.values_mut())
            .filter(|grant| grant.work == from)
        {
            grant.work = to.clone();
        }
        for work in self.interim.values_mut().filter(|work| **work == from) {
            *work = to.clone();
        }
        self.effects.push(DemandEffect::RenditionFallback {
            from,
            to: to.clone(),
            reason,
        });
        self.works
            .entry(to)
            .or_insert_with(|| Work::new(WorkState::Deferred, old.facts))
            .consumers
            .extend(old.consumers);
    }

    fn active_tasks(&self) -> usize {
        self.jobs.values().filter(|job| !job.retiring).count()
    }

    fn pinned_bytes(&self) -> u64 {
        let ready: u64 = self
            .works
            .values()
            .map(|work| match work.state {
                WorkState::Ready { bytes } => bytes,
                _ => 0,
            })
            .fold(0u64, u64::saturating_add);
        self.jobs
            .values()
            .map(|job| job.reserved)
            .fold(ready, u64::saturating_add)
    }

    /// Pinned-byte admission: `bytes` fit under `DISPLAY_PINNED_BYTES_MAX`,
    /// or nothing else is pinned (a single entry larger than the cap still
    /// goes in alone).
    fn fits_pinned(&self, bytes: u64) -> bool {
        let pinned = self.pinned_bytes();
        pinned == 0
            || pinned
                .checked_add(bytes)
                .is_some_and(|total| total <= DISPLAY_PINNED_BYTES_MAX)
    }

    /// The admission queues in the account-wide order (Bounds item 3): views
    /// by descending acceptance of their latest revision (ties by view id),
    /// then the interim queue. Each queue lists its deferred work in entry
    /// (request) order.
    fn queues(&self) -> Vec<(Queue, Vec<WorkKey>)> {
        let mut views: Vec<(&ViewId, &View)> = self.views.iter().collect();
        views.sort_by(|(a_id, a), (b_id, b)| {
            b.accepted_seq.cmp(&a.accepted_seq).then(a_id.cmp(b_id))
        });
        let is_deferred = |work: &WorkKey| {
            self.works
                .get(work)
                .is_some_and(|work| work.state == WorkState::Deferred)
        };
        let mut queues: Vec<(Queue, Vec<WorkKey>)> = views
            .iter()
            .map(|(id, view)| {
                let works = view
                    .order
                    .iter()
                    .filter_map(|slot| view.grants.get(slot).map(|grant| grant.work.clone()))
                    .filter(is_deferred)
                    .collect();
                (Queue::View(**id), works)
            })
            .collect();
        queues.push((
            Queue::Interim,
            self.interim
                .values()
                .filter(|work| is_deferred(work))
                .cloned()
                .collect(),
        ));
        queues
    }

    /// Deferred work in the account-wide order, each item with the queue
    /// whose turn admits it and the pass it belongs to. Pass 0 finishes the
    /// current pass: the queues that have not had their turn in it, in the
    /// current queue order, so a queue that moved (a new revision) neither
    /// loses its turn nor takes a second one. Every later pass visits every
    /// queue in queue order. In its turn a queue takes its first deferred
    /// work not already taken by an earlier turn: work shared with an earlier
    /// queue never costs a queue its turn, so the order is the same whether
    /// places free one at a time or several at once.
    fn deferred_order(&self) -> Vec<(WorkKey, Queue, usize)> {
        let queues = self.queues();
        let mut cursors = vec![0usize; queues.len()];
        let mut taken = BTreeSet::new();
        let mut order = Vec::new();
        let mut pass = 0;
        loop {
            let mut progressed = false;
            for (index, (queue, works)) in queues.iter().enumerate() {
                if pass == 0 && self.served.contains(queue) {
                    continue;
                }
                let cursor = &mut cursors[index];
                while let Some(work) = works.get(*cursor) {
                    *cursor += 1;
                    if taken.insert(work.clone()) {
                        order.push((work.clone(), *queue, pass));
                        progressed = true;
                        break;
                    }
                }
            }
            if !progressed && pass > 0 {
                return order;
            }
            pass += 1;
        }
    }

    /// Record that `queue` had its turn; end the pass when no queue that has
    /// not had its turn still has deferred work.
    fn mark_served(&mut self, queue: Queue) {
        self.served.insert(queue);
        let pass_open = self
            .queues()
            .iter()
            .any(|(queue, works)| !works.is_empty() && !self.served.contains(queue));
        if !pass_open {
            self.served.clear();
        }
    }

    /// Start deferred work in the account-wide order while a task place or
    /// pinned-byte headroom allows. The order is strict: when the next entry
    /// cannot be admitted (a task without a place or headroom, a cache hit
    /// without headroom) nothing behind it is admitted either, so a later
    /// entry, cached or not, never takes a place or headroom ahead of it. A
    /// cache hit is looked up when its turn comes, so an entry evicted while
    /// its work was deferred is a miss and starts a task.
    fn pump(&mut self) {
        let mut current_pass = 0;
        for (work, queue, pass) in self.deferred_order() {
            if pass > current_pass {
                // Every queue with deferred work had its turn: a new pass.
                self.served.clear();
                current_pass = pass;
            }
            let hit = self
                .cache
                .get(&work)
                .map(|entry| (entry.bytes, entry.retired));
            if let Some((bytes, retired)) = hit {
                if retired {
                    // A retired entry belongs to an invalidated version that
                    // a holder may still read: never re-admitted, never
                    // overwritten.
                    self.settle_invalidated(&work);
                    continue;
                }
                if self.fits_pinned(bytes) {
                    if let Some(state) = self.works.get_mut(&work) {
                        state.state = WorkState::Ready { bytes };
                    }
                    self.effects.push(DemandEffect::ReadyPublished {
                        work,
                        from_cache: true,
                    });
                    self.mark_served(queue);
                    continue;
                }
                break;
            }
            let reserved = task_reservation(
                work.rendition,
                self.works
                    .get(&work)
                    .and_then(|state| state.facts.declared_size),
            );
            if self.active_tasks() >= DISPLAY_TASKS_ACTIVE_MAX
                || self.jobs.len() >= DISPLAY_TASKS_UNSETTLED_MAX
                || !self.fits_pinned(reserved)
            {
                break;
            }
            // Checked last: a successful admission records the start in the
            // shared counter.
            if let Some(places) = &self.task_places
                && !places.try_admit_ledger(self.active_tasks(), self.jobs.len())
            {
                break;
            }
            let job = JobId(self.next_job);
            self.next_job += 1;
            self.jobs.insert(
                job,
                Job {
                    work: work.clone(),
                    retiring: false,
                    cancellable: true,
                    reserved,
                },
            );
            if let Some(state) = self.works.get_mut(&work) {
                state.state = WorkState::Running(job);
            }
            self.effects.push(DemandEffect::StartTask { job, work });
            self.mark_served(queue);
        }
    }

    // ----- handles -----------------------------------------------------

    /// An open from a row (Core demand rule 2), processed in channel order
    /// with the view's replacements.
    pub fn open_from_row(
        &mut self,
        view: ViewId,
        slot: &SlotKey,
        attachment: AttachmentId,
        source: &SourceVersion,
        validator: &dyn DemandSourceValidator,
    ) -> OpenOutcome {
        if self.retired {
            return OpenOutcome::Unavailable(SourceValidity::Unauthorized);
        }
        let slot_grant = self.views.get(&view).and_then(|view| view.grants.get(slot));
        if slot_grant.is_some_and(|grant| grant.work.rendition.is_thumbnail_only()) {
            return OpenOutcome::Unavailable(SourceValidity::Unauthorized);
        }
        let live_work = slot_grant
            .filter(|grant| grant.attachment == attachment && grant.work.source == *source)
            .map(|grant| grant.work.clone());
        let live_grant = live_work.is_some();
        let preview = live_work.filter(|work| {
            self.works
                .get(work)
                .is_some_and(|state| matches!(state.state, WorkState::Ready { .. }))
                && self.cache.get(work).is_some_and(|entry| !entry.retired)
        });
        // An `Edited` invalidation leaves the grant installed until the
        // replacement arrives, but the grant no longer vouches for its
        // version: a fresh open of an invalidated version is always
        // validated, and is refused even when the projection still lags.
        // Holders that opened before the invalidation keep reading; a new
        // acquisition of the old version never starts.
        if let Some(refused) = self.refuse_invalidated_open(source, validator, false) {
            return refused;
        }
        if !live_grant {
            let validity = validator.validate_open(source);
            if validity != SourceValidity::Valid {
                return OpenOutcome::Unavailable(validity);
            }
        }
        let handle = self.new_handle(HandleKind::Viewer, source.clone(), preview.clone());
        OpenOutcome::Handle {
            handle,
            preview_pinned: preview.is_some(),
        }
    }

    /// A row-origin open whose view belongs to an ended session: exit has won,
    /// so it validates against the row projection (`validate_open`) without
    /// inheriting explicit-only surfaces such as the media gallery.
    pub fn open_from_retired_row(
        &mut self,
        source: &SourceVersion,
        validator: &dyn DemandSourceValidator,
    ) -> OpenOutcome {
        if self.retired {
            return OpenOutcome::Unavailable(SourceValidity::Unauthorized);
        }
        if let Some(refused) = self.refuse_invalidated_open(source, validator, false) {
            return refused;
        }
        let validity = validator.validate_open(source);
        if validity != SourceValidity::Valid {
            return OpenOutcome::Unavailable(validity);
        }
        let handle = self.new_handle(HandleKind::Viewer, source.clone(), None);
        OpenOutcome::Handle {
            handle,
            preview_pinned: false,
        }
    }

    /// An explicit open that is not from a row (gallery, composer quote).
    pub fn open_explicit(
        &mut self,
        kind: HandleKind,
        source: &SourceVersion,
        validator: &dyn DemandSourceValidator,
    ) -> OpenOutcome {
        if self.retired {
            return OpenOutcome::Unavailable(SourceValidity::Unauthorized);
        }
        // Same fence as the row path: a stale projection that still calls an
        // invalidated version `Valid` never starts a new acquisition of it.
        if let Some(refused) = self.refuse_invalidated_open(source, validator, true) {
            return refused;
        }
        let validity = validator.validate_explicit_open(source);
        if validity != SourceValidity::Valid {
            return OpenOutcome::Unavailable(validity);
        }
        let handle = self.new_handle(kind, source.clone(), None);
        OpenOutcome::Handle {
            handle,
            preview_pinned: false,
        }
    }

    /// A fresh open (row or explicit) of a version an invalidation already
    /// named is refused: validated afresh, and `Replaced` even when the
    /// projection still lags and answers `Valid`. No handle is created and no
    /// original acquisition starts; handles opened before the invalidation
    /// keep reading, and the saves they accept retain access to the bytes
    /// already acquired (`retain_invalidated_save`).
    fn refuse_invalidated_open(
        &self,
        source: &SourceVersion,
        validator: &dyn DemandSourceValidator,
        explicit: bool,
    ) -> Option<OpenOutcome> {
        if !self.invalidated.contains(source) {
            return None;
        }
        let current = if explicit {
            validator.validate_explicit_open(source)
        } else {
            validator.validate_open(source)
        };
        let validity = match current {
            SourceValidity::Valid => SourceValidity::Replaced,
            other => other,
        };
        Some(OpenOutcome::Unavailable(validity))
    }

    /// Accept a save from an open handle: the save is its own consumer with
    /// its own pin on the bytes the handle reads, and outlives the handle.
    ///
    /// A save of a version an invalidation already named is retained access,
    /// never a new acquisition (see [`Self::retain_invalidated_save`]).
    pub fn accept_save(&mut self, from: HandleId) -> Option<HandleId> {
        let (source, preview, acquired) = {
            let handle = self.handles.get(&from)?;
            (
                handle.source.clone(),
                handle.preview.clone(),
                handle.acquired,
            )
        };
        if let Some(retained) = self.retain_invalidated_save(from, &source, &preview, acquired) {
            return retained;
        }
        Some(self.new_handle(HandleKind::Save, source, preview))
    }

    /// The `StartOriginal` fence for saves, as [`Self::refuse_invalidated_open`]
    /// is for opens. `None` when `source` is not invalidated (the save starts
    /// its own acquisition). Otherwise no `StartOriginal` is emitted: the save
    /// takes a hold on the original `from` already acquired (`RetainOriginal`)
    /// and is acquired from the start; a later arrival for it is released as
    /// late. A pre-edit handle whose acquisition is still pending holds no
    /// bytes to retain, so its save is refused (`Some(None)`) until the
    /// original settles.
    fn retain_invalidated_save(
        &mut self,
        from: HandleId,
        source: &SourceVersion,
        preview: &Option<WorkKey>,
        from_acquired: bool,
    ) -> Option<Option<HandleId>> {
        if !self.invalidated.contains(source) {
            return None;
        }
        if !from_acquired {
            return Some(None);
        }
        let id = self.insert_handle(HandleKind::Save, source.clone(), preview.clone(), true);
        self.effects.push(DemandEffect::RetainOriginal {
            handle: id,
            from,
            source: source.clone(),
        });
        Some(Some(id))
    }

    /// A handle with its own new acquisition. Every caller is fenced against
    /// invalidated versions (`refuse_invalidated_open`,
    /// `retain_invalidated_save`).
    fn new_handle(
        &mut self,
        kind: HandleKind,
        source: SourceVersion,
        preview: Option<WorkKey>,
    ) -> HandleId {
        let id = self.insert_handle(kind, source.clone(), preview, false);
        self.effects
            .push(DemandEffect::StartOriginal { handle: id, source });
        id
    }

    fn insert_handle(
        &mut self,
        kind: HandleKind,
        source: SourceVersion,
        preview: Option<WorkKey>,
        acquired: bool,
    ) -> HandleId {
        let id = HandleId(self.next_handle);
        self.next_handle += 1;
        if let Some(work) = &preview
            && let Some(entry) = self.cache.get_mut(work)
        {
            entry.handle_pins.insert(id);
        }
        self.handles.insert(
            id,
            Handle {
                kind,
                source,
                preview,
                acquired,
            },
        );
        id
    }

    /// The original acquisition for `handle` settled with the bytes of
    /// `source`. It is kept only by a live handle authorized for exactly that
    /// version; a late acquisition for a closed handle, or one of another
    /// version, is released on arrival.
    pub fn original_settled(&mut self, handle: HandleId, source: &SourceVersion) -> bool {
        match self.handles.get_mut(&handle) {
            Some(state) if state.source == *source && !state.acquired => {
                state.acquired = true;
                true
            }
            _ => {
                self.effects
                    .push(DemandEffect::ReleaseLateAcquisition { handle });
                false
            }
        }
    }

    pub fn handle_kind(&self, handle: HandleId) -> Option<HandleKind> {
        self.handles.get(&handle).map(|state| state.kind)
    }

    pub fn handle_acquired(&self, handle: HandleId) -> bool {
        self.handles
            .get(&handle)
            .is_some_and(|state| state.acquired)
    }

    /// Content identity of the preview bytes a handle reads, if it pins one.
    pub fn handle_preview_digest(&self, handle: HandleId) -> Option<u64> {
        let work = self.handles.get(&handle)?.preview.as_ref()?;
        self.cache.get(work).map(|entry| entry.digest)
    }

    /// Close a handle (selection change, close, completion, failure or
    /// cancellation). A repeated close returns `false`.
    pub fn close_handle(&mut self, handle: HandleId) -> bool {
        let Some(state) = self.handles.remove(&handle) else {
            return false;
        };
        self.effects.push(if state.acquired {
            DemandEffect::ReleaseOriginal { handle }
        } else {
            DemandEffect::CancelOriginal { handle }
        });
        if let Some(work) = state.preview
            && let Some(entry) = self.cache.get_mut(&work)
        {
            entry.handle_pins.remove(&handle);
        }
        self.reclaim_unpinned_retired();
        true
    }

    // ----- sources and cache -------------------------------------------

    /// The media of `event_id` was edited, redacted or lost authorization.
    /// Every version's ready reference is withdrawn, running work is retired
    /// (fenced), and entries are retired: new readers miss, already
    /// authorized handles keep reading until their last hold goes. Redaction
    /// and loss of authorization also revoke the grants.
    pub fn invalidate_source(&mut self, event_id: &str, reason: Invalidation) {
        let of_event = |source: &SourceVersion| source.event_id == event_id;
        let versions: Vec<SourceVersion> = self
            .cache
            .keys()
            .chain(self.works.keys())
            .chain(self.interim.values())
            // A retiring job outlives its work entry (the last consumer went
            // before it settled); its version is still outstanding.
            .chain(self.jobs.values().map(|job| &job.work))
            .map(|work| &work.source)
            .chain(self.handles.values().map(|handle| &handle.source))
            .chain(
                self.views
                    .values()
                    .flat_map(|view| view.grants.values().map(|grant| &grant.work.source)),
            )
            .filter(|source| of_event(source))
            .cloned()
            .collect();
        self.invalidated.extend(versions);
        for entry in self
            .cache
            .iter_mut()
            .filter(|(work, _)| work.source.event_id == event_id)
            .map(|(_, entry)| entry)
        {
            entry.retired = true;
        }
        let affected: Vec<WorkKey> = self
            .works
            .keys()
            .filter(|work| work.source.event_id == event_id)
            .cloned()
            .collect();
        for work in &affected {
            let previous = self.works.get_mut(work).map(|state| {
                std::mem::replace(
                    &mut state.state,
                    WorkState::Settled(SettledReason::Invalidated),
                )
            });
            match previous {
                Some(WorkState::Running(job)) => self.retire_job(job),
                Some(WorkState::Ready { .. }) => self
                    .effects
                    .push(DemandEffect::WithdrawReady { work: work.clone() }),
                _ => {}
            }
            self.effects.push(DemandEffect::WorkSettled {
                work: work.clone(),
                reason: SettledReason::Invalidated,
            });
        }
        if reason != Invalidation::Edited {
            let revoked: Vec<(ViewId, SlotKey)> = self
                .views
                .iter()
                .flat_map(|(id, view)| {
                    view.grants
                        .iter()
                        .filter(|(_, grant)| grant.work.source.event_id == event_id)
                        .map(move |(slot, _)| (*id, slot.clone()))
                })
                .collect();
            for (view, slot) in revoked {
                if let Some(state) = self.views.get_mut(&view)
                    && let Some(grant) = state.grants.remove(&slot)
                {
                    state.order.retain(|key| *key != slot);
                    state.refused.insert(
                        slot.clone(),
                        EntryRefusal::Invalid(match reason {
                            Invalidation::Redacted => SourceValidity::Redacted,
                            _ => SourceValidity::Unauthorized,
                        }),
                    );
                    self.release_consumer(&grant.work, Consumer::Grant(view, grant.id));
                    self.effects.push(DemandEffect::GrantRevoked { view, slot });
                }
            }
        }
        self.reclaim_unpinned_retired();
        self.pump();
    }

    fn entry_pinned(&self, work: &WorkKey, entry: &CacheEntry) -> bool {
        !entry.handle_pins.is_empty()
            || self
                .works
                .get(work)
                .is_some_and(|state| matches!(state.state, WorkState::Ready { .. }))
    }

    fn reclaim_unpinned_retired(&mut self) {
        let reclaim: Vec<WorkKey> = self
            .cache
            .iter()
            .filter(|(work, entry)| entry.retired && !self.entry_pinned(work, entry))
            .map(|(work, _)| work.clone())
            .collect();
        for work in reclaim {
            self.cache.remove(&work);
            self.effects.push(DemandEffect::ReclaimEntry { work });
        }
    }

    /// Eviction under cache pressure: reclaim every entry no live grant or
    /// handle pins. Returns the reclaimed keys.
    ///
    /// The post-write disk-budget pass calls this, so the ledger's cache
    /// index (thumbnail and original-derived entries alike) never keeps
    /// unpinned entries over the session's history.
    pub fn evict_unpinned(&mut self) -> Vec<WorkKey> {
        let reclaim: Vec<WorkKey> = self
            .cache
            .iter()
            .filter(|(work, entry)| !self.entry_pinned(work, entry))
            .map(|(work, _)| work.clone())
            .collect();
        for work in &reclaim {
            self.cache.remove(work);
            self.effects
                .push(DemandEffect::ReclaimEntry { work: work.clone() });
        }
        reclaim
    }

    /// Content identity of the entry a new reader of `work` would get, or
    /// `None` on a miss (absent or retired).
    pub fn cache_digest(&self, work: &WorkKey) -> Option<u64> {
        self.cache
            .get(work)
            .filter(|entry| !entry.retired)
            .map(|entry| entry.digest)
    }

    // ----- inspection --------------------------------------------------

    /// Bytes of the cache entries the ledger indexes, retired ones included.
    pub fn cache_bytes(&self) -> u64 {
        self.cache
            .values()
            .map(|entry| entry.bytes)
            .fold(0u64, u64::saturating_add)
    }

    pub fn counts(&self) -> DemandCounts {
        let active = self.active_tasks();
        DemandCounts {
            views: self.views.len(),
            live_grants: self.views.values().map(|view| view.grants.len()).sum(),
            interim_consumers: self.interim.len(),
            works: self.works.len(),
            deferred_works: self
                .works
                .values()
                .filter(|work| work.state == WorkState::Deferred)
                .count(),
            ready_works: self
                .works
                .values()
                .filter(|work| matches!(work.state, WorkState::Ready { .. }))
                .count(),
            active_tasks: active,
            retiring_tasks: self.jobs.len() - active,
            pinned_bytes: self.pinned_bytes(),
            handles: self.handles.len(),
            cache_entries: self.cache.len(),
            retired_cache_entries: self.cache.values().filter(|entry| entry.retired).count(),
        }
    }

    /// Consumers sharing `work` (grants and interim consumers).
    pub fn consumers_of(&self, work: &WorkKey) -> usize {
        self.works.get(work).map_or(0, |work| work.consumers.len())
    }

    /// The job running `work`, if any.
    pub fn job_of(&self, work: &WorkKey) -> Option<JobId> {
        match self.works.get(work)?.state {
            WorkState::Running(job) => Some(job),
            _ => None,
        }
    }

    pub fn is_ready(&self, work: &WorkKey) -> bool {
        self.works
            .get(work)
            .is_some_and(|work| matches!(work.state, WorkState::Ready { .. }))
    }

    pub fn is_deferred(&self, work: &WorkKey) -> bool {
        self.works
            .get(work)
            .is_some_and(|work| work.state == WorkState::Deferred)
    }

    /// Granted slots of a live view with their attachment IDs, in entry order.
    pub fn granted(&self, view: ViewId) -> Vec<(SlotKey, AttachmentId)> {
        self.views.get(&view).map_or_else(Vec::new, |view| {
            view.order
                .iter()
                .filter_map(|slot| {
                    view.grants
                        .get(slot)
                        .map(|grant| (slot.clone(), grant.attachment))
                })
                .collect()
        })
    }

    pub(crate) fn display_grants(&self) -> impl Iterator<Item = (&TimelineKey, &WorkKey)> {
        self.views.values().flat_map(|view| {
            view.grants
                .values()
                .map(|g| (&view.scope.timeline, &g.work))
        })
    }

    /// A change of profile, membership, row source or authorization can revoke
    /// an attachment even when the renderer has yet to replace its set.
    pub(crate) fn revalidate_display(&mut self, validator: &dyn DemandSourceValidator) {
        let mut revoked = Vec::new();
        for (id, view) in &self.views {
            let AcceptedPayload::Entries(entries) = &view.accepted else {
                continue;
            };
            for entry in entries {
                let Some(grant) = view.grants.get(&entry.slot) else {
                    continue;
                };
                if grant.attachment != entry.attachment || grant.work.rendition.is_quote() {
                    continue;
                }
                let validity = validator.validate_slot(&view.scope.timeline, entry);
                if validity != SourceValidity::Valid {
                    revoked.push((*id, entry.slot.clone(), validity));
                }
            }
        }
        for (id, slot, validity) in revoked {
            let Some(view) = self.views.get_mut(&id) else {
                continue;
            };
            let Some(grant) = view.grants.remove(&slot) else {
                continue;
            };
            view.order.retain(|s| s != &slot);
            view.refused
                .insert(slot.clone(), EntryRefusal::Invalid(validity));
            self.release_consumer(&grant.work, Consumer::Grant(id, grant.id));
            self.effects
                .push(DemandEffect::GrantRevoked { view: id, slot });
        }
        self.pump();
    }

    /// Display files are re-opened through the file cache, which revalidates
    /// the backing file and acquires a new pin before another publication.
    pub(crate) fn forget_unused_display_entries(&mut self) {
        self.cache.retain(|key, entry| {
            key.rendition.is_quote()
                || self.works.contains_key(key)
                || !entry.handle_pins.is_empty()
        });
    }

    pub fn view_live(&self, view: ViewId) -> bool {
        self.views.contains_key(&view)
    }
}

/// One granted entry of an accepted set with the work Core selected for it.
struct Granted {
    entry: DemandEntry,
    work: WorkKey,
    facts: WorkFacts,
}

/// `held` is the original-derived fallback of the thumbnail work `selected`.
fn is_fallback_of(held: &WorkKey, selected: &WorkKey) -> bool {
    held.source == selected.source && selected.rendition.original_fallback() == Some(held.rendition)
}

fn refusals(
    timeline: &TimelineKey,
    entries: &[DemandEntry],
    validator: &dyn DemandSourceValidator,
) -> Vec<(SlotKey, EntryRefusal)> {
    let mut seen = BTreeSet::new();
    let mut refused = Vec::new();
    for entry in entries {
        if !seen.insert(&entry.slot) {
            refused.push((entry.slot.clone(), EntryRefusal::DuplicateSlot));
            continue;
        }
        let validity = validator.validate_slot(timeline, entry);
        if validity != SourceValidity::Valid {
            refused.push((entry.slot.clone(), EntryRefusal::Invalid(validity)));
        }
    }
    refused
}

fn digest_of(entries: &[DemandEntry]) -> u64 {
    let mut hasher = DefaultHasher::new();
    entries.hash(&mut hasher);
    hasher.finish()
}
