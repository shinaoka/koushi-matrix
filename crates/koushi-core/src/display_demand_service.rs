//! #2545 stage 4: the runtime side of the display demand ledger.
//!
//! One [`DisplayDemandService`] task runs per account runtime. It owns the
//! stage-3 [`DisplayDemandLedger`], serves the typed view operations the
//! renderer sends through Tauri ([`DisplayDemandHandle`]), expires views whose
//! renewal is missing for `TIMELINE_DEMAND_VIEW_EXPIRY`, retires them on a new
//! renderer connection, on a timeline generation change and on logout, and
//! executes the ledger's effects.
//!
//! Validation (Core demand rule 1) reads a [`DisplaySourceMirror`]: the rows
//! and display sources of every timeline projection Core published, kept from
//! the same event stream the renderer consumes. Before each operation the
//! service drains that stream, so a set the renderer derived from a published
//! projection never races ahead of the mirror.
//!
//! All six display purposes enter one ledger. Quote downloads use the
//! existing timeline executor. Other workers transfer their file or image
//! lease to the service, which owns it through the last grant.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use koushi_protocol::TimelineKey;
use koushi_protocol::display_demand as wire;
use koushi_protocol::event::{
    CoreEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId,
};
use koushi_state::{AppState, ReplyQuoteMediaKind, SessionState};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::display_demand::{
    AttachmentId, ConnectionId, DemandEffect, DemandEntry, DemandError, DemandSourceValidator,
    DisplayDemandLedger, DisplayPurpose, DisplaySurface, EntryRefusal, HandleId, HandleKind, JobId,
    MediaFacts, MediaShape, OpenOutcome, PaneId, SlotKey, SourceValidity, SourceVersion,
    TaskOutcome, ViewId, ViewScope, display_source_revision,
};
use crate::executor;

#[cfg(test)]
mod tests;

/// Bits of a wire view or handle ID that carry the ledger's own ID; the bits
/// above carry the session epoch, so an ID of an ended session never names a
/// view or handle of the next one.
const SESSION_EPOCH_SHIFT: u32 = 40;
const LEDGER_ID_MASK: u64 = (1 << SESSION_EPOCH_SHIFT) - 1;

/// Timeline projections the mirror keeps; the oldest one is dropped first.
const DISPLAY_SOURCE_MIRROR_TIMELINES_MAX: usize = 64;

/// The renderer's row identity for a timeline item, the `row` of a slot key.
/// An event row is its event ID; a local echo and a synthetic row are
/// prefixed so they never collide with an event ID (which starts with `$`).
pub fn display_row_identity(id: &TimelineItemId) -> String {
    match id {
        TimelineItemId::Event { event_id } => event_id.clone(),
        TimelineItemId::Transaction { transaction_id } => format!("txn:{transaction_id}"),
        TimelineItemId::Synthetic { synthetic_id } => format!("syn:{synthetic_id}"),
    }
}

// ----- source mirror ---------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct MirrorSource {
    event_id: String,
    revision: u64,
    facts: MediaFacts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MirrorGif {
    url: String,
    provider: koushi_state::GifProviderKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MirrorRow {
    row: String,
    redacted: bool,
    sender: Option<String>,
    avatar: Option<String>,
    links: Vec<Option<String>>,
    is_file: bool,
    own: Option<MirrorSource>,
    quote: Option<MirrorSource>,
    gifs: Vec<MirrorGif>,
    /// Custom-emoji MXC URIs of the sanitized formatted body in occurrence
    /// order. Repeated uses stay repeated: each occurrence has its own slot.
    body_emojis: Vec<String>,
    /// Custom-emoji MXC URIs of the sanitized formatted quote in occurrence
    /// order.
    quote_emojis: Vec<String>,
    /// Reaction keys in projected order; only `mxc://` keys are custom emoji.
    reaction_keys: Vec<String>,
}

/// Maximum byte prefix of a formatted HTML body examined for custom emoji.
/// Aligned with Matrix's 64 KiB event ceiling so oversized bodies never trigger
/// unbounded HTML parsing or DOM allocation.
const CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES: usize = 64 * 1024;

/// Maximum custom-emoji occurrences recorded per formatted body or quote.
/// Matches `TIMELINE_DEMAND_SET_ENTRIES_MAX`, since a single view's demand set
/// cannot admit more entries than this cap.
const CUSTOM_EMOJI_OCCURRENCES_MAX: usize = crate::display_demand::TIMELINE_DEMAND_SET_ENTRIES_MAX;

/// Maximum DOM nodes visited during the custom-emoji walk, bounding wide trees
/// (many non-emoji sibling elements) within the byte scan window.
const CUSTOM_EMOJI_NODES_MAX: usize = 4_096;

/// Maximum element nesting depth descended during the custom-emoji walk,
/// bounding stack memory even if an unsanitized body reaches the mirror.
const CUSTOM_EMOJI_DEPTH_MAX: usize = 128;

/// Custom emoji nodes of a sanitized formatted body, in document order.
///
/// Work and output are explicitly bounded before demand caps apply:
/// - Only the prefix up to `CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES` (rounded down to
///   a UTF-8 character boundary) is scanned. If that prefix contains no
///   `data-mx-emoticon` marker, HTML parsing is skipped and an empty list is
///   returned. Any incomplete tag straddling the cutoff is dropped by HTML5
///   EOF rules and never yields a truncated MXC URI.
/// - An iterative pre-order walk stops once `CUSTOM_EMOJI_OCCURRENCES_MAX`
///   valid emoji occurrences are collected or `CUSTOM_EMOJI_NODES_MAX` DOM
///   nodes are visited, and does not descend deeper than
///   `CUSTOM_EMOJI_DEPTH_MAX`.
/// - Over-limit behavior: emoji appearing past the byte scan window, node
///   budget, depth bound, or occurrence cap are omitted from the mirror and
///   therefore rejected as `SourceValidity::Unauthorized`.
fn custom_emoji_sources(html: &str) -> Vec<String> {
    const EMOTICON_MARKER: &[u8] = b"data-mx-emoticon";

    let bounded = if html.len() > CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES {
        let mut end = CUSTOM_EMOJI_HTML_SCAN_MAX_BYTES;
        while end > 0 && !html.is_char_boundary(end) {
            end -= 1;
        }
        &html[..end]
    } else {
        html
    };

    if !bounded
        .as_bytes()
        .windows(EMOTICON_MARKER.len())
        .any(|window| window.eq_ignore_ascii_case(EMOTICON_MARKER))
    {
        return Vec::new();
    }

    let parsed = matrix_sdk::ruma::html::Html::parse(bounded);
    let mut out = Vec::new();
    let mut stack = vec![parsed.children()];
    let mut visited_nodes = 0usize;

    while let Some(iter) = stack.last_mut() {
        let Some(node) = iter.next() else {
            stack.pop();
            continue;
        };
        visited_nodes += 1;
        if visited_nodes > CUSTOM_EMOJI_NODES_MAX {
            break;
        }
        let Some(element) = node.as_element() else {
            continue;
        };
        if element.name.local.as_ref() == "img" {
            let attrs = element.attrs.borrow();
            if attrs
                .iter()
                .any(|attr| attr.name.local.as_ref() == "data-mx-emoticon")
                && let Some(src) = attrs
                    .iter()
                    .find(|attr| attr.name.local.as_ref() == "src")
                    .and_then(|attr| koushi_state::validate_mxc_uri(&attr.value).ok())
            {
                out.push(src);
                if out.len() >= CUSTOM_EMOJI_OCCURRENCES_MAX {
                    break;
                }
            }
            continue;
        }
        if stack.len() < CUSTOM_EMOJI_DEPTH_MAX {
            stack.push(node.children());
        }
    }

    out
}

impl MirrorRow {
    fn from_item(item: &TimelineItem) -> Self {
        let own = match (&item.id, &item.media) {
            (TimelineItemId::Event { event_id }, Some(media)) => Some(MirrorSource {
                event_id: event_id.clone(),
                revision: display_source_revision(&media.source.mxc_uri),
                facts: MediaFacts {
                    shape: match media.kind {
                        koushi_protocol::event::TimelineMediaKind::Image
                        | koushi_protocol::event::TimelineMediaKind::Sticker => {
                            image_shape(media.mimetype.as_deref())
                        }
                        _ => MediaShape::Other,
                    },
                    sticker: matches!(
                        media.kind,
                        koushi_protocol::event::TimelineMediaKind::Sticker
                    ),
                    encrypted: media.source.encrypted,
                    thumbnail_file_long_edge: media
                        .thumbnail
                        .as_ref()
                        .filter(|thumbnail| thumbnail.source.encrypted)
                        .and_then(|thumbnail| thumbnail.width.max(thumbnail.height))
                        .and_then(|edge| u32::try_from(edge).ok()),
                    declared_size: media.size,
                },
            }),
            _ => None,
        };
        let quote = item.reply_quote.as_ref().and_then(|quote| {
            let media = quote.media.as_ref()?;
            Some(MirrorSource {
                event_id: quote.event_id.clone(),
                revision: media.source_revision,
                facts: MediaFacts {
                    shape: match media.kind {
                        ReplyQuoteMediaKind::Image | ReplyQuoteMediaKind::Sticker => {
                            if media.animated {
                                MediaShape::Animated
                            } else {
                                MediaShape::StillImage
                            }
                        }
                        _ => MediaShape::Other,
                    },
                    sticker: media.kind == ReplyQuoteMediaKind::Sticker,
                    ..MediaFacts::default()
                },
            })
        });
        let gifs = item
            .remote_gifs
            .iter()
            .map(|gif| MirrorGif {
                url: gif.url.clone(),
                provider: gif.provider,
            })
            .collect();
        let body_emojis = item
            .formatted
            .as_ref()
            .map(|formatted| custom_emoji_sources(&formatted.html))
            .unwrap_or_default();
        let quote_emojis = item
            .reply_quote
            .as_ref()
            .and_then(|quote| quote.formatted.as_ref())
            .map(|formatted| custom_emoji_sources(&formatted.html))
            .unwrap_or_default();
        let reaction_keys = item
            .reactions
            .iter()
            .map(|reaction| reaction.key.clone())
            .collect();
        Self {
            row: display_row_identity(&item.id),
            redacted: item.is_redacted,
            sender: item.sender.clone(),
            avatar: item.sender_avatar.as_ref().map(|a| a.mxc_uri.clone()),
            links: item
                .link_previews
                .iter()
                .flatten()
                .map(|preview| {
                    if preview.state != koushi_protocol::event::LinkPreviewState::Ready {
                        return None;
                    }
                    preview
                        .image
                        .as_ref()
                        .map(|image| image.source.mxc_uri.clone())
                })
                .collect(),
            is_file: item.media.as_ref().is_some_and(|media| {
                matches!(media.kind, koushi_protocol::event::TimelineMediaKind::File)
            }),

            own,
            quote,
            gifs,
            body_emojis,
            quote_emojis,
            reaction_keys,
        }
    }
}

fn image_shape(mimetype: Option<&str>) -> MediaShape {
    match mimetype {
        Some("image/gif" | "image/apng") => MediaShape::Animated,
        Some("image/png") => MediaShape::LosslessStill,
        _ => MediaShape::StillImage,
    }
}

#[derive(Clone, Debug, Default)]
struct TimelineMirror {
    actor_generation: u64,
    timeline_generation: u64,
    rows: Vec<MirrorRow>,
    /// The diff stream lagged since this projection's last reset: rows may be
    /// missing, so its entries validate permissively until the next reset.
    degraded: bool,
}

/// What a generation change in the mirror means for the views of a timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MirrorGeneration {
    pub timeline: TimelineKey,
    pub actor_generation: u64,
    pub timeline_generation: u64,
}

/// The rows and display sources of the timeline projections Core published,
/// as Core demand rule 1 validates against them.
#[derive(Debug, Default)]
pub(crate) struct DisplaySourceMirror {
    snapshots: Option<watch::Receiver<koushi_protocol::state_update::VersionedAppStateSnapshot>>,
    timelines: BTreeMap<String, (TimelineKey, TimelineMirror)>,
    order: VecDeque<String>,
}

fn mirror_key(key: &TimelineKey) -> String {
    serde_json::to_string(key).unwrap_or_default()
}

impl DisplaySourceMirror {
    /// Apply one published timeline event. Returns the new generations when a
    /// projection was reset under other generations than before.
    pub(crate) fn observe(&mut self, event: &TimelineEvent) -> Option<MirrorGeneration> {
        match event {
            TimelineEvent::InitialItems {
                key,
                actor_generation,
                generation,
                items,
                ..
            } => {
                let previous = self
                    .timelines
                    .get(&mirror_key(key))
                    .map(|(_, mirror)| (mirror.actor_generation, mirror.timeline_generation));
                let mirror = TimelineMirror {
                    actor_generation: *actor_generation,
                    timeline_generation: generation.0,
                    rows: items.iter().map(MirrorRow::from_item).collect(),
                    degraded: false,
                };
                self.install(key, mirror);
                (previous.is_some_and(|previous| previous != (*actor_generation, generation.0)))
                    .then(|| MirrorGeneration {
                        timeline: key.clone(),
                        actor_generation: *actor_generation,
                        timeline_generation: generation.0,
                    })
            }
            TimelineEvent::ItemsUpdated {
                key,
                generation,
                diffs,
                ..
            } => {
                let id = mirror_key(key);
                let (_, mirror) = self.timelines.get_mut(&id)?;
                let changed = mirror.timeline_generation != generation.0;
                mirror.timeline_generation = generation.0;
                for diff in diffs {
                    apply_diff(mirror, diff);
                }
                let actor_generation = mirror.actor_generation;
                self.touch(&id);
                changed.then(|| MirrorGeneration {
                    timeline: key.clone(),
                    actor_generation,
                    timeline_generation: generation.0,
                })
            }
            _ => None,
        }
    }

    /// The event stream lagged: every projection may be missing rows.
    pub(crate) fn lagged(&mut self) {
        for (_, mirror) in self.timelines.values_mut() {
            mirror.degraded = true;
        }
    }

    fn install(&mut self, key: &TimelineKey, mirror: TimelineMirror) {
        let id = mirror_key(key);
        if self
            .timelines
            .insert(id.clone(), (key.clone(), mirror))
            .is_none()
        {
            self.order.push_back(id.clone());
            while self.order.len() > DISPLAY_SOURCE_MIRROR_TIMELINES_MAX {
                if let Some(oldest) = self.order.pop_front() {
                    self.timelines.remove(&oldest);
                }
            }
        }
        self.touch(&id);
    }

    fn touch(&mut self, id: &str) {
        if let Some(position) = self.order.iter().position(|entry| entry == id) {
            let entry = self.order.remove(position).expect("position is in range");
            self.order.push_back(entry);
        }
    }

    fn timeline(&self, key: &TimelineKey) -> Option<&TimelineMirror> {
        self.timelines
            .get(&mirror_key(key))
            .map(|(_, mirror)| mirror)
    }

    fn sources(&self) -> impl Iterator<Item = &MirrorSource> {
        self.timelines.values().flat_map(|(_, mirror)| {
            mirror
                .rows
                .iter()
                .flat_map(|row| row.own.iter().chain(row.quote.iter()))
        })
    }
}

fn apply_diff(mirror: &mut TimelineMirror, diff: &TimelineDiff) {
    let rows = &mut mirror.rows;
    match diff {
        TimelineDiff::PushFront { item } => rows.insert(0, MirrorRow::from_item(item)),
        TimelineDiff::PushBack { item } => rows.push(MirrorRow::from_item(item)),
        TimelineDiff::Insert { index, item } => {
            if *index <= rows.len() {
                rows.insert(*index, MirrorRow::from_item(item));
            } else {
                mirror.degraded = true;
            }
        }
        TimelineDiff::Set { index, item } => match rows.get_mut(*index) {
            Some(row) => *row = MirrorRow::from_item(item),
            None => mirror.degraded = true,
        },
        TimelineDiff::Remove { index } => {
            if *index < rows.len() {
                rows.remove(*index);
            } else {
                mirror.degraded = true;
            }
        }
        TimelineDiff::Truncate { length } => rows.truncate(*length),
        TimelineDiff::Clear => rows.clear(),
        TimelineDiff::Reset { items } => {
            *rows = items.iter().map(MirrorRow::from_item).collect();
            mirror.degraded = false;
        }
    }
}

mod resources;
pub(crate) use resources::DisplayPublication;
use resources::DisplayResources;
impl DemandSourceValidator for DisplaySourceMirror {
    fn validate_slot(&self, timeline: &TimelineKey, entry: &DemandEntry) -> SourceValidity {
        self.validate_display_slot(timeline, entry)
    }
    fn validate_entry(
        &self,
        timeline: &TimelineKey,
        row: &str,
        source: &SourceVersion,
    ) -> SourceValidity {
        let Some(mirror) = self.timeline(timeline) else {
            return SourceValidity::Unknown;
        };
        let Some(found) = mirror.rows.iter().find(|candidate| candidate.row == row) else {
            return if mirror.degraded {
                SourceValidity::Valid
            } else {
                SourceValidity::Unknown
            };
        };
        let displayed = found
            .own
            .iter()
            .chain(found.quote.iter())
            .find(|displayed| displayed.event_id == source.event_id);
        match displayed {
            Some(_) if found.redacted => SourceValidity::Redacted,
            Some(displayed) if displayed.revision == source.revision => SourceValidity::Valid,
            Some(_) => SourceValidity::Replaced,
            None => SourceValidity::Unknown,
        }
    }

    fn validate_open(&self, source: &SourceVersion) -> SourceValidity {
        let mut seen = false;
        for displayed in self.sources().filter(|s| s.event_id == source.event_id) {
            if displayed.revision == source.revision {
                return SourceValidity::Valid;
            }
            seen = true;
        }
        if seen {
            SourceValidity::Replaced
        } else {
            SourceValidity::Unknown
        }
    }

    fn validate_explicit_open(&self, source: &SourceVersion) -> SourceValidity {
        let row_validity = self.validate_open(source);
        if row_validity == SourceValidity::Valid {
            return SourceValidity::Valid;
        }
        let mut seen = row_validity == SourceValidity::Replaced;
        if let Some(snapshots) = &self.snapshots {
            let snapshot = snapshots.borrow();
            for items in snapshot.state.media_gallery.rooms.values() {
                for item in items.iter().filter(|item| item.event_id == source.event_id) {
                    if crate::display_demand::display_source_revision(&item.media.source.mxc_uri)
                        == source.revision
                    {
                        return SourceValidity::Valid;
                    }
                    seen = true;
                }
            }
        }
        if seen {
            SourceValidity::Replaced
        } else {
            SourceValidity::Unknown
        }
    }

    fn media_facts(&self, source: &SourceVersion) -> MediaFacts {
        self.sources()
            .find(|displayed| {
                displayed.event_id == source.event_id && displayed.revision == source.revision
            })
            .map(|displayed| displayed.facts)
            .unwrap_or_default()
    }
}

// ----- executor commands ------------------------------------------------

/// A display task's settlement, as its ticket reports it. The session epoch
/// tells a task of an ended session (carried in the shared counter) from a
/// task of the current ledger with the same job ID.
#[derive(Debug)]
pub(crate) struct JobReport {
    session_epoch: u64,
    job: JobId,
    outcome: TaskOutcome,
    publication: Option<DisplayPublication>,
}

#[cfg(test)]
impl JobReport {
    pub(crate) fn job(&self) -> JobId {
        self.job
    }

    pub(crate) fn outcome(&self) -> &TaskOutcome {
        &self.outcome
    }
}

/// Reports a display task's settlement back to the service. A task's report
/// is sent at most once; a ticket dropped unreported reports `Cancelled`, so
/// an actor that goes away never leaves a task counted as unsettled.
#[derive(Debug)]
pub(crate) struct DisplayJobTicket {
    session_epoch: u64,
    job: JobId,
    reporter: Option<mpsc::UnboundedSender<JobReport>>,
}

impl DisplayJobTicket {
    pub(crate) fn job(&self) -> JobId {
        self.job
    }

    pub(crate) fn complete(mut self, outcome: TaskOutcome) {
        self.report(outcome);
    }

    fn report(&mut self, outcome: TaskOutcome) {
        if let Some(reporter) = self.reporter.take() {
            let _ = reporter.send(JobReport {
                session_epoch: self.session_epoch,
                job: self.job,
                publication: None,
                outcome,
            });
        }
    }
}

impl Drop for DisplayJobTicket {
    fn drop(&mut self) {
        self.report(TaskOutcome::Cancelled);
    }
}

/// The account actor publishes room state and routes work to the timeline
/// actor of `key`. Debug output must never include source identities.
pub(crate) enum DisplayExecutorCommand {
    Fetch {
        key: TimelineKey,
        work: crate::display_demand::WorkKey,
        ticket: DisplayJobTicket,
    },
    Stop {
        key: TimelineKey,
        job: JobId,
    },
    ReplaceMedia {
        key: TimelineKey,
        entries: BTreeMap<String, koushi_state::TimelineMediaDownloadState>,
    },
    /// Start (or join) the quote download of `quoted_event_id` for `ticket`.
    Start {
        key: TimelineKey,
        quoted_event_id: String,
        ticket: DisplayJobTicket,
    },
    /// The ledger cancelled `job`: drop its ticket, and abort the download
    /// when no other consumer waits for it.
    Cancel {
        key: TimelineKey,
        quoted_event_id: String,
        job: JobId,
    },
    /// A validated ledger cache entry satisfied a re-added slot: publish the
    /// quote's ready state again (the actor answers from its cached file).
    Republish {
        key: TimelineKey,
        quoted_event_id: String,
    },
    /// The last grant of the quote went: drop its `reply_quote_thumbnails`
    /// entry and its file pin.
    Release {
        key: TimelineKey,
        quoted_event_id: String,
    },
}

impl std::fmt::Debug for DisplayExecutorCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Fetch { .. } => "Fetch(..)",
            Self::Stop { .. } => "Stop(..)",
            Self::ReplaceMedia { .. } => "ReplaceMedia(..)",
            Self::Start { .. } => "Start(..)",
            Self::Cancel { .. } => "Cancel(..)",
            Self::Republish { .. } => "Republish(..)",
            Self::Release { .. } => "Release(..)",
        })
    }
}

impl DisplayExecutorCommand {
    pub(crate) fn key(&self) -> &TimelineKey {
        match self {
            Self::Fetch { key, .. }
            | Self::Stop { key, .. }
            | Self::ReplaceMedia { key, .. }
            | Self::Start { key, .. }
            | Self::Cancel { key, .. }
            | Self::Republish { key, .. }
            | Self::Release { key, .. } => key,
        }
    }
}

// ----- the synchronous core ----------------------------------------------

/// The service state, kept synchronous so every transition is tested
/// headlessly. Time is a [`Duration`] since the service started.
#[derive(Debug)]
pub(crate) struct DisplayDemandCore {
    resources: DisplayResources,
    ledger: DisplayDemandLedger,
    mirror: DisplaySourceMirror,
    /// Incremented when a session ends; part of every wire view and handle ID.
    session_epoch: u64,
    next_connection: u64,
    current_connection: Option<ConnectionId>,
    view_timelines: BTreeMap<ViewId, TimelineKey>,
    /// The timeline whose actor executes a quote's next start or
    /// republish: the latest view whose accepted set granted the quote.
    quote_origin: BTreeMap<SourceVersion, TimelineKey>,
    /// Every timeline whose actor was sent a quote's start or republish in
    /// this interval of demand: each may hold the quote's state and file pin,
    /// so the quote's release goes to all of them, whichever view demanded
    /// it last.
    quote_actors: BTreeMap<SourceVersion, Vec<TimelineKey>>,
    /// Running quote jobs and the quoted source they fetch.
    jobs: BTreeMap<JobId, (TimelineKey, SourceVersion)>,
    /// Quote sources whose download failed in this session: the actor's
    /// download already tried the thumbnail and the original, so the
    /// ledger's original fallback settles as failed instead of fetching again.
    failed_quotes: BTreeSet<SourceVersion>,
    /// Quote sources the actor's download published in this interval of
    /// demand. The download already chose between the thumbnail and the
    /// original, so a ledger fallback to the original-derived rendition (a
    /// thumbnail above `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`) settles from it
    /// instead of fetching the same bytes again.
    published_quotes: BTreeMap<SourceVersion, TaskOutcome>,
    reporter: mpsc::UnboundedSender<JobReport>,
    /// Started tasks of ended sessions, still unsettled, and the counter that
    /// carries each until its report arrives.
    carried: BTreeMap<(u64, JobId), std::sync::Arc<crate::display_task_places::DisplayTaskPlaces>>,
    /// The account's shared display task counter (owner decision 4: the
    /// avatar bridge and link-preview images count only there in stage 4).
    task_places: Option<std::sync::Arc<crate::display_task_places::DisplayTaskPlaces>>,
}

impl DisplayDemandCore {
    pub(crate) fn new(reporter: mpsc::UnboundedSender<JobReport>) -> Self {
        Self {
            resources: DisplayResources::default(),
            ledger: DisplayDemandLedger::new(),
            mirror: DisplaySourceMirror::default(),
            session_epoch: 0,
            next_connection: 1,
            current_connection: None,
            view_timelines: BTreeMap::new(),
            quote_origin: BTreeMap::new(),
            quote_actors: BTreeMap::new(),
            jobs: BTreeMap::new(),
            failed_quotes: BTreeSet::new(),
            published_quotes: BTreeMap::new(),
            reporter,
            carried: BTreeMap::new(),
            task_places: None,
        }
    }

    /// Bind the shared display task counter of the session's account (`None`
    /// without a session). The counter left behind is told this ledger runs
    /// nothing there any more.
    pub(crate) fn bind_task_places(
        &mut self,
        places: Option<std::sync::Arc<crate::display_task_places::DisplayTaskPlaces>>,
    ) -> Vec<DisplayExecutorCommand> {
        if let Some(old) = &self.task_places
            && !places
                .as_ref()
                .is_some_and(|new| std::sync::Arc::ptr_eq(old, new))
        {
            old.publish_ledger(0, 0);
        }
        self.task_places.clone_from(&places);
        self.ledger.bind_task_places(places);
        self.publish_task_counts();
        self.drain()
    }

    /// An external display task settled: deferred work may now fit.
    pub(crate) fn external_tasks_changed(&mut self) -> Vec<DisplayExecutorCommand> {
        self.ledger.task_places_changed();
        self.drain()
    }

    /// Publish the ledger's task counts to the shared counter after a step,
    /// so places its settled tasks freed go to waiting external tasks.
    pub(crate) fn publish_task_counts(&self) {
        if let Some(places) = &self.task_places {
            let counts = self.ledger.counts();
            places.publish_ledger(
                counts.active_tasks,
                counts.active_tasks + counts.retiring_tasks,
            );
        }
    }

    /// The mirrored projection of `timeline` (test probe): its actor and
    /// timeline generations, and the quote source revision of `row`.
    #[cfg(test)]
    pub(crate) fn mirror_quote(
        &self,
        timeline: &TimelineKey,
        row: &str,
    ) -> Option<(u64, u64, Option<u64>)> {
        let mirror = self.mirror.timeline(timeline)?;
        let revision = mirror
            .rows
            .iter()
            .find(|candidate| candidate.row == row)
            .and_then(|found| found.quote.as_ref())
            .map(|quote| quote.revision);
        Some((
            mirror.actor_generation,
            mirror.timeline_generation,
            revision,
        ))
    }

    #[cfg(test)]
    pub(crate) fn ledger_mut(&mut self) -> &mut DisplayDemandLedger {
        &mut self.ledger
    }

    #[cfg(test)]
    pub(crate) fn ledger(&self) -> &DisplayDemandLedger {
        &self.ledger
    }

    #[cfg(test)]
    pub(crate) fn set_snapshots(
        &mut self,
        snapshots: watch::Receiver<koushi_protocol::state_update::VersionedAppStateSnapshot>,
    ) {
        self.mirror.snapshots = Some(snapshots);
    }

    fn wire_id(&self, id: u64) -> u64 {
        (self.session_epoch << SESSION_EPOCH_SHIFT) | (id & LEDGER_ID_MASK)
    }

    /// The ledger's ID for a wire ID of this session; `None` for an ID of an
    /// ended session.
    fn ledger_id(&self, wire: u64) -> Option<u64> {
        (wire >> SESSION_EPOCH_SHIFT == self.session_epoch).then_some(wire & LEDGER_ID_MASK)
    }

    fn ledger_view(&self, view: wire::DisplayViewId) -> Result<ViewId, wire::DemandError> {
        self.ledger_id(view.0)
            .map(ViewId)
            .ok_or(wire::DemandError::ViewRetired)
    }

    pub(crate) fn observe_event(&mut self, event: &TimelineEvent) -> Vec<DisplayExecutorCommand> {
        if let Some(changed) = self.mirror.observe(event) {
            let retired = self.ledger.generation_changed(
                &changed.timeline,
                changed.actor_generation,
                changed.timeline_generation,
            );
            for view in retired {
                self.view_timelines.remove(&view);
            }
        }
        self.ledger.revalidate_display(&self.mirror);
        self.drain()
    }

    pub(crate) fn event_stream_lagged(&mut self) -> Vec<DisplayExecutorCommand> {
        self.mirror.lagged();
        self.ledger.revalidate_display(&self.mirror);
        self.drain()
    }

    /// A new renderer connection (a WebView load) retires every view of the
    /// previous one: renderer reload and window replacement.
    pub(crate) fn begin_connection(
        &mut self,
    ) -> (
        wire::DisplayRendererConnectionId,
        Vec<DisplayExecutorCommand>,
    ) {
        if let Some(previous) = self.current_connection {
            for view in self.ledger.connection_lost(previous) {
                self.view_timelines.remove(&view);
            }
        }
        let id = ConnectionId(self.next_connection);
        self.next_connection += 1;
        self.current_connection = Some(id);
        (wire::DisplayRendererConnectionId(id.0), self.drain())
    }

    pub(crate) fn open_view(
        &mut self,
        request: wire::OpenDisplayView,
        now: Duration,
    ) -> Result<wire::DisplayViewId, wire::DemandError> {
        if self.current_connection != Some(ConnectionId(request.connection.0)) {
            return Err(wire::DemandError::ViewRetired);
        }
        // A timeline view opens under the generations of the projection Core
        // published last; the renderer's projection of any other one is stale
        // (its rows and sources no longer match the mirror). Gallery views
        // read from the room gallery projection independently of timeline
        // window generations (#2605).
        if request.surface == wire::DisplaySurface::Timeline
            && let Some(mirror) = self.mirror.timeline(&request.timeline)
            && (mirror.actor_generation, mirror.timeline_generation)
                != (request.actor_generation, request.timeline_generation)
        {
            return Err(wire::DemandError::StaleGeneration);
        }
        let timeline = request.timeline.clone();
        let surface = match request.surface {
            wire::DisplaySurface::Timeline => DisplaySurface::Timeline,
            wire::DisplaySurface::Gallery => DisplaySurface::Gallery,
        };
        let view = self
            .ledger
            .open_view(
                ViewScope {
                    connection: ConnectionId(request.connection.0),
                    pane: PaneId(request.pane.0),
                    surface,
                    timeline: request.timeline,
                    actor_generation: request.actor_generation,
                    timeline_generation: request.timeline_generation,
                },
                now,
            )
            .map_err(wire_error)?;
        self.view_timelines.insert(view, timeline);
        Ok(wire::DisplayViewId(self.wire_id(view.0)))
    }

    pub(crate) fn replace(
        &mut self,
        request: wire::ReplaceDisplayDemand,
        now: Duration,
    ) -> (
        Result<wire::ReplaceAck, wire::DemandError>,
        Vec<DisplayExecutorCommand>,
    ) {
        let view = match self.ledger_view(request.view) {
            Ok(view) => view,
            Err(error) => return (Err(error), Vec::new()),
        };
        // The first entry of each slot (a later one is a refused duplicate)
        // that quotes a source.
        let mut seen_slots = BTreeSet::new();
        let quoted: Vec<(SlotKey, SourceVersion)> = request
            .entries
            .iter()
            .filter(|entry| seen_slots.insert((entry.slot.row.clone(), entry.slot.slot.clone())))
            .filter(|entry| entry.purpose == wire::DisplayPurpose::QuoteThumbnail)
            .map(|entry| {
                (
                    SlotKey::new(entry.slot.row.clone(), entry.slot.slot.clone()),
                    SourceVersion::new(entry.source_event_id.clone(), entry.source_revision),
                )
            })
            .collect();
        let entries = request.entries.into_iter().map(ledger_entry).collect();
        let result = self.ledger.replace_demand(
            view,
            request.actor_generation,
            request.timeline_generation,
            request.revision,
            entries,
            &self.mirror,
            now,
        );
        // Only a granted entry of an accepted set names the timeline whose
        // actor runs a quote's work; a rejected set, a refused entry and a
        // duplicate slot leave every quote's origin as it was (and add none,
        // since nothing would release it). The set's starts are executed
        // below (in `drain`), after this update.
        if result.is_ok()
            && let Some(timeline) = self.view_timelines.get(&view).cloned()
        {
            let granted: BTreeSet<SlotKey> = self
                .ledger
                .granted(view)
                .into_iter()
                .map(|(slot, _)| slot)
                .collect();
            for (slot, source) in quoted {
                if granted.contains(&slot) {
                    self.quote_origin.insert(source, timeline.clone());
                }
            }
        }
        let result = result
            .map(|ack| wire::ReplaceAck {
                view: wire::DisplayViewId(self.wire_id(ack.view.0)),
                revision: ack.revision,
                replayed: ack.replayed,
                refused: ack
                    .refused
                    .into_iter()
                    .map(|(slot, refusal)| wire::RefusedSlot {
                        slot: wire::SlotKey {
                            row: slot.row,
                            slot: slot.slot,
                        },
                        refusal: wire_refusal(refusal),
                    })
                    .collect(),
            })
            .map_err(wire_error);
        (result, self.drain())
    }

    pub(crate) fn renew(
        &mut self,
        view: wire::DisplayViewId,
        now: Duration,
    ) -> Result<(), wire::DemandError> {
        let view = self.ledger_view(view)?;
        self.ledger.renew(view, now).map_err(wire_error)
    }

    pub(crate) fn close(
        &mut self,
        view: wire::DisplayViewId,
    ) -> (bool, Vec<DisplayExecutorCommand>) {
        let Ok(view) = self.ledger_view(view) else {
            return (false, Vec::new());
        };
        let closed = self.ledger.close_view(view);
        self.view_timelines.remove(&view);
        (closed, self.drain())
    }

    /// When the next view expires (see [`DisplayDemandLedger::next_expiry`]).
    pub(crate) fn next_expiry(&self) -> Option<Duration> {
        self.ledger.next_expiry()
    }

    pub(crate) fn expire(&mut self, now: Duration) -> Vec<DisplayExecutorCommand> {
        for view in self.ledger.expire(now) {
            self.view_timelines.remove(&view);
        }
        self.drain()
    }

    pub(crate) fn open_handle(
        &mut self,
        request: wire::OpenMediaHandle,
    ) -> (wire::OpenMediaHandleOutcome, Vec<DisplayExecutorCommand>) {
        let source = SourceVersion::new(request.source_event_id, request.source_revision);
        let outcome = match request.origin {
            wire::MediaHandleOrigin::Row { slot, .. } if slot.slot == "gallery" => {
                OpenOutcome::Unavailable(SourceValidity::Unauthorized)
            }
            wire::MediaHandleOrigin::Row {
                view,
                slot,
                attachment,
            } => match self.ledger_view(view) {
                Ok(view) => self.ledger.open_from_row(
                    view,
                    &SlotKey::new(slot.row, slot.slot),
                    AttachmentId(attachment.0),
                    &source,
                    &self.mirror,
                ),
                // The view's session ended: exit has won, so the open is
                // validated against row sources only (never gallery-only
                // projection entries).
                Err(_) => self.ledger.open_from_retired_row(&source, &self.mirror),
            },
            wire::MediaHandleOrigin::Explicit => {
                self.ledger
                    .open_explicit(HandleKind::Viewer, &source, &self.mirror)
            }
        };
        let outcome = match outcome {
            OpenOutcome::Handle {
                handle,
                preview_pinned,
            } => wire::OpenMediaHandleOutcome::Handle {
                handle: wire::MediaHandleId(self.wire_id(handle.0)),
                preview_pinned,
            },
            OpenOutcome::Unavailable(validity) => wire::OpenMediaHandleOutcome::Unavailable {
                validity: wire_validity(validity),
            },
        };
        (outcome, self.drain())
    }

    pub(crate) fn close_handle(
        &mut self,
        handle: wire::MediaHandleId,
    ) -> (bool, Vec<DisplayExecutorCommand>) {
        let Some(handle) = self.ledger_id(handle.0) else {
            return (false, Vec::new());
        };
        let closed = self.ledger.close_handle(HandleId(handle));
        (closed, self.drain())
    }

    /// A ticket reported. A task of an ended session leaves the shared
    /// counter that carried it; a task of this session settles in the ledger.
    pub(crate) fn task_reported(&mut self, report: JobReport) -> Vec<DisplayExecutorCommand> {
        if report.session_epoch == self.session_epoch {
            return self.finish_resource(report);
        }
        if let Some(places) = self.carried.remove(&(report.session_epoch, report.job)) {
            places.settle_carried();
            drop(places);
            // The freed place may start deferred work of this session.
            self.ledger.task_places_changed();
            return self.drain();
        }
        Vec::new()
    }

    /// A display task settled. A published rendition was written by the
    /// actor's download, whose post-write disk-budget pass ran just before
    /// this report; the ledger's unpinned cache index is reaped in the same
    /// pass (Media source rule 4).
    fn task_settled(&mut self, job: JobId, outcome: TaskOutcome) -> Vec<DisplayExecutorCommand> {
        let published = matches!(outcome, TaskOutcome::Published { .. });
        let source = self.jobs.remove(&job).map(|(_, source)| source);
        // A late report (its job retired, its quote released) is dropped by
        // the ledger, and its outcome is not remembered either: a later
        // demand is a new interval that fetches again. The ledger only queues
        // effects here, so a fallback start it queues (executed in `drain`
        // below) already sees the recorded outcome.
        let live = self.ledger.complete_task(job, outcome.clone());
        if live && let Some(source) = source {
            match &outcome {
                TaskOutcome::Failed => {
                    self.failed_quotes.insert(source);
                }
                TaskOutcome::Published { .. } => {
                    self.published_quotes.insert(source, outcome.clone());
                }
                TaskOutcome::Cancelled => {}
            }
        }
        if published {
            self.ledger.evict_unpinned();
        }
        self.drain()
    }

    /// Logout or session change: every view, interim consumer and handle is
    /// retired; started tasks keep retiring until they settle.
    pub(crate) fn session_ended(&mut self) -> Vec<DisplayExecutorCommand> {
        self.ledger.logout();
        let commands = self.drain();
        let reporter = self.reporter.clone();
        let next_connection = self.next_connection;
        let current_connection = self.current_connection;
        let session_epoch = self.session_epoch + 1;
        // The mirror keeps every published projection: a projection is keyed
        // by its account, and the next session's projections replace it.
        let mirror = std::mem::take(&mut self.mirror);
        let mut carried = std::mem::take(&mut self.carried);
        if let Some(places) = self.task_places.take() {
            // The ended ledger's started tasks keep their places until each
            // reports (they are retiring now): a re-login of the same account
            // shares the counter with them, so the caps hold across it.
            places.carry_ledger_tasks(self.jobs.len() + self.carry_resource_jobs().count());
            for job in self.jobs.keys().chain(self.carry_resource_jobs()) {
                carried.insert((self.session_epoch, *job), std::sync::Arc::clone(&places));
            }
        }
        *self = Self::new(reporter);
        self.carried = carried;
        self.mirror = mirror;
        self.session_epoch = session_epoch;
        // Connection ids are never reused, even across sessions.
        self.next_connection = next_connection;
        // The WebView is the same renderer connection: its panes reopen their
        // views (their old view IDs name the ended session) without a reload.
        self.current_connection = current_connection;
        commands
    }

    /// Execute the ledger's effects. Completing a job inline (for example
    /// a quote whose download already failed) produces more
    /// effects, so this loops until none are left.
    fn drain(&mut self) -> Vec<DisplayExecutorCommand> {
        let mut commands = Vec::new();
        loop {
            let effects = self.ledger.take_effects();
            if effects.is_empty() {
                self.reconcile_resources(&mut commands);
                return commands;
            }
            for effect in effects {
                self.execute(effect, &mut commands);
            }
        }
    }

    /// Remember that `key`'s actor was sent `source`'s quote work.
    fn engage_quote_actor(&mut self, source: &SourceVersion, key: &TimelineKey) {
        let actors = self.quote_actors.entry(source.clone()).or_default();
        if !actors.contains(key) {
            actors.push(key.clone());
        }
    }

    fn execute(&mut self, effect: DemandEffect, commands: &mut Vec<DisplayExecutorCommand>) {
        match effect {
            DemandEffect::StartTask { job, work } if !work.rendition.is_quote() => {
                self.start_resource(job, work, commands)
            }
            DemandEffect::StartTask { job, work } => {
                let origin = self.quote_origin.get(&work.source).cloned();
                if let Some(published) = origin
                    .as_ref()
                    .and_then(|_| self.published_quotes.get(&work.source))
                    .cloned()
                {
                    self.ledger.complete_task(job, published);
                    return;
                }
                match origin {
                    Some(key) if !self.failed_quotes.contains(&work.source) => {
                        self.engage_quote_actor(&work.source, &key);
                        self.jobs.insert(job, (key.clone(), work.source.clone()));
                        commands.push(DisplayExecutorCommand::Start {
                            key,
                            quoted_event_id: work.source.event_id,
                            ticket: DisplayJobTicket {
                                session_epoch: self.session_epoch,
                                job,
                                reporter: Some(self.reporter.clone()),
                            },
                        });
                    }
                    _ => {
                        self.ledger.complete_task(job, TaskOutcome::Failed);
                    }
                }
            }
            DemandEffect::CancelTask { job } => {
                self.cancel_resource(job, commands);
                if let Some((key, source)) = self.jobs.get(&job).cloned() {
                    commands.push(DisplayExecutorCommand::Cancel {
                        key,
                        quoted_event_id: source.event_id,
                        job,
                    });
                }
            }
            DemandEffect::ReadyPublished {
                work,
                from_cache: true,
            } if work.rendition.is_quote() => {
                if let Some(key) = self.quote_origin.get(&work.source).cloned() {
                    self.engage_quote_actor(&work.source, &key);
                    commands.push(DisplayExecutorCommand::Republish {
                        key,
                        quoted_event_id: work.source.event_id,
                    });
                }
            }
            DemandEffect::QuoteReleased { source } => {
                // A later demand is a new interval and may try again.
                self.failed_quotes.remove(&source);
                self.published_quotes.remove(&source);
                // Every actor that was sent the quote's work may hold its
                // state and pin, not only the latest origin.
                let mut actors = self.quote_actors.remove(&source).unwrap_or_default();
                if let Some(key) = self.quote_origin.remove(&source)
                    && !actors.contains(&key)
                {
                    actors.push(key);
                }
                for key in actors {
                    commands.push(DisplayExecutorCommand::Release {
                        key,
                        quoted_event_id: source.event_id.clone(),
                    });
                }
            }
            // A viewer handle's original is acquired by the renderer's own
            // file hold on the existing viewer path; the handle records the
            // authorization and is settled at once, so it never waits.
            DemandEffect::StartOriginal { handle, source } => {
                self.ledger.original_settled(handle, &source);
            }
            DemandEffect::ReadyPublished { .. }
            | DemandEffect::WithdrawReady { .. }
            | DemandEffect::WorkSettled { .. }
            | DemandEffect::RenditionFallback { .. }
            | DemandEffect::DiscardStaging { .. }
            | DemandEffect::ReclaimEntry { .. }
            | DemandEffect::GrantRevoked { .. }
            | DemandEffect::RetainOriginal { .. }
            | DemandEffect::ReleaseLateAcquisition { .. }
            | DemandEffect::CancelOriginal { .. }
            | DemandEffect::ReleaseOriginal { .. } => {}
        }
    }
}

fn ledger_entry(entry: wire::DemandEntry) -> DemandEntry {
    DemandEntry {
        slot: SlotKey::new(entry.slot.row, entry.slot.slot),
        attachment: AttachmentId(entry.attachment.0),
        source: SourceVersion::new(entry.source_event_id, entry.source_revision),
        purpose: match entry.purpose {
            wire::DisplayPurpose::InlineMedia => DisplayPurpose::InlineMedia,
            wire::DisplayPurpose::QuoteThumbnail => DisplayPurpose::QuoteThumbnail,
            wire::DisplayPurpose::Avatar => DisplayPurpose::Avatar,
            wire::DisplayPurpose::LinkPreview => DisplayPurpose::LinkPreview,
            wire::DisplayPurpose::ReceiptImage => DisplayPurpose::ReceiptImage,
            wire::DisplayPurpose::FilePreview => DisplayPurpose::FilePreview,
            wire::DisplayPurpose::ProviderGif => DisplayPurpose::ProviderGif,
            wire::DisplayPurpose::ImagePackEmoji => DisplayPurpose::ImagePackEmoji,
            wire::DisplayPurpose::GalleryPreview => DisplayPurpose::GalleryPreview,
        },
    }
}

fn wire_error(error: DemandError) -> wire::DemandError {
    match error {
        DemandError::ViewCapacity => wire::DemandError::ViewCapacity,
        DemandError::PaneViewExists => wire::DemandError::PaneViewExists,
        DemandError::ViewRetired => wire::DemandError::ViewRetired,
        DemandError::UnknownView => wire::DemandError::UnknownView,
        DemandError::StaleGeneration => wire::DemandError::StaleGeneration,
        DemandError::StaleRevision => wire::DemandError::StaleRevision,
        DemandError::ConflictingRevision => wire::DemandError::ConflictingRevision,
        DemandError::DemandSetTooLarge => wire::DemandError::DemandSetTooLarge,
        DemandError::SessionRetired => wire::DemandError::SessionRetired,
    }
}

fn wire_validity(validity: SourceValidity) -> wire::DisplaySourceValidity {
    match validity {
        SourceValidity::Valid => wire::DisplaySourceValidity::Valid,
        SourceValidity::Redacted => wire::DisplaySourceValidity::Redacted,
        SourceValidity::Replaced => wire::DisplaySourceValidity::Replaced,
        SourceValidity::Unauthorized => wire::DisplaySourceValidity::Unauthorized,
        SourceValidity::Unknown => wire::DisplaySourceValidity::Unknown,
    }
}

fn wire_refusal(refusal: EntryRefusal) -> wire::EntryRefusal {
    match refusal {
        EntryRefusal::Invalid(validity) => wire::EntryRefusal::Invalid {
            validity: wire_validity(validity),
        },
        EntryRefusal::DuplicateSlot => wire::EntryRefusal::DuplicateSlot,
    }
}

// ----- the task ------------------------------------------------------------

/// The service is gone (runtime shut down).
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("display demand service is unavailable")]
pub struct DisplayDemandUnavailable;

enum DisplayDemandRequest {
    BeginConnection(oneshot::Sender<wire::DisplayRendererConnectionId>),
    Open(
        wire::OpenDisplayView,
        oneshot::Sender<Result<wire::DisplayViewId, wire::DemandError>>,
    ),
    Replace(
        wire::ReplaceDisplayDemand,
        oneshot::Sender<Result<wire::ReplaceAck, wire::DemandError>>,
    ),
    Renew(
        wire::RenewDisplayView,
        oneshot::Sender<Result<(), wire::DemandError>>,
    ),
    Close(wire::CloseDisplayView, oneshot::Sender<bool>),
    OpenHandle(
        wire::OpenMediaHandle,
        oneshot::Sender<wire::OpenMediaHandleOutcome>,
    ),
    CloseHandle(wire::CloseMediaHandle, oneshot::Sender<bool>),
}

/// Bounded request queue of the service; operations are small and answered
/// in order, so a full queue only delays the renderer.
const DISPLAY_DEMAND_REQUEST_CAPACITY: usize = 64;

/// The typed display demand operations of one account runtime.
#[derive(Clone, Debug)]
pub struct DisplayDemandHandle {
    tx: mpsc::Sender<DisplayDemandRequest>,
}

impl std::fmt::Debug for DisplayDemandRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DisplayDemandRequest(..)")
    }
}

impl DisplayDemandHandle {
    /// A handle with no service behind it: every operation is unavailable.
    /// For connections built without a runtime.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn detached() -> Self {
        let (tx, _) = mpsc::channel(1);
        Self { tx }
    }

    async fn ask<T>(
        &self,
        request: impl FnOnce(oneshot::Sender<T>) -> DisplayDemandRequest,
    ) -> Result<T, DisplayDemandUnavailable> {
        let (response_tx, response_rx) = oneshot::channel();
        self.tx
            .send(request(response_tx))
            .await
            .map_err(|_| DisplayDemandUnavailable)?;
        response_rx.await.map_err(|_| DisplayDemandUnavailable)
    }

    pub async fn begin_renderer_connection(
        &self,
    ) -> Result<wire::DisplayRendererConnectionId, DisplayDemandUnavailable> {
        self.ask(DisplayDemandRequest::BeginConnection).await
    }

    pub async fn open_view(
        &self,
        request: wire::OpenDisplayView,
    ) -> Result<Result<wire::DisplayViewId, wire::DemandError>, DisplayDemandUnavailable> {
        self.ask(|tx| DisplayDemandRequest::Open(request, tx)).await
    }

    pub async fn replace_demand(
        &self,
        request: wire::ReplaceDisplayDemand,
    ) -> Result<Result<wire::ReplaceAck, wire::DemandError>, DisplayDemandUnavailable> {
        self.ask(|tx| DisplayDemandRequest::Replace(request, tx))
            .await
    }

    pub async fn renew_view(
        &self,
        request: wire::RenewDisplayView,
    ) -> Result<Result<(), wire::DemandError>, DisplayDemandUnavailable> {
        self.ask(|tx| DisplayDemandRequest::Renew(request, tx))
            .await
    }

    pub async fn close_view(
        &self,
        request: wire::CloseDisplayView,
    ) -> Result<bool, DisplayDemandUnavailable> {
        self.ask(|tx| DisplayDemandRequest::Close(request, tx))
            .await
    }

    pub async fn open_media_handle(
        &self,
        request: wire::OpenMediaHandle,
    ) -> Result<wire::OpenMediaHandleOutcome, DisplayDemandUnavailable> {
        self.ask(|tx| DisplayDemandRequest::OpenHandle(request, tx))
            .await
    }

    pub async fn close_media_handle(
        &self,
        request: wire::CloseMediaHandle,
    ) -> Result<bool, DisplayDemandUnavailable> {
        self.ask(|tx| DisplayDemandRequest::CloseHandle(request, tx))
            .await
    }
}

/// Where the service sends executor commands: the account actor, which
/// forwards them to the timeline manager.
pub(crate) trait DisplayExecutorPort: Send + 'static {
    fn dispatch(
        &self,
        commands: Vec<DisplayExecutorCommand>,
    ) -> impl std::future::Future<Output = ()> + Send;
}

fn session_identity(state: &AppState) -> Option<(String, String)> {
    match &state.session {
        SessionState::Ready(info) => Some((info.user_id.clone(), info.device_id.clone())),
        _ => None,
    }
}

/// Spawn the service task of one account runtime.
pub(crate) fn spawn_display_demand_service<P: DisplayExecutorPort>(
    events: broadcast::Receiver<CoreEvent>,
    snapshots: watch::Receiver<koushi_protocol::state_update::VersionedAppStateSnapshot>,
    port: P,
) -> (DisplayDemandHandle, executor::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(DISPLAY_DEMAND_REQUEST_CAPACITY);
    let task = executor::spawn(run_display_demand_service(rx, events, snapshots, port));
    (DisplayDemandHandle { tx }, task)
}

async fn run_display_demand_service<P: DisplayExecutorPort>(
    mut requests: mpsc::Receiver<DisplayDemandRequest>,
    mut events: broadcast::Receiver<CoreEvent>,
    mut snapshots: watch::Receiver<koushi_protocol::state_update::VersionedAppStateSnapshot>,
    port: P,
) {
    let (report_tx, mut reports) = mpsc::unbounded_channel();
    let mut core = DisplayDemandCore::new(report_tx);
    core.mirror.snapshots = Some(snapshots.clone());
    let origin = executor::Instant::now();
    let mut session = session_identity(&snapshots.borrow().state);
    let mut external_tasks = None;
    let initial = bind_session_task_places(&mut core, session.as_ref(), &mut external_tasks);
    if !initial.is_empty() {
        port.dispatch(initial).await;
    }
    let mut events_open = true;
    loop {
        // The expiry timer is armed for the earliest view deadline, which
        // only an open, a renewal or an accepted replacement moves; other
        // loop activity never postpones it.
        let expiry = core.next_expiry();
        let commands = tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { break };
                // Apply every projection the renderer could have seen before
                // this request, so the mirror never lags behind its sets.
                let mut commands = drain_events(&mut events, &mut events_open, &mut core);
                let now = origin.elapsed();
                commands.extend(handle_request(&mut core, request, now));
                commands
            }
            event = events.recv(), if events_open => match event {
                Ok(CoreEvent::Timeline(event)) => core.observe_event(&event),
                Ok(_) => Vec::new(),
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    core.event_stream_lagged()
                }
                Err(broadcast::error::RecvError::Closed) => {
                    events_open = false;
                    Vec::new()
                }
            },
            report = reports.recv() => match report {
                Some(report) => core.task_reported(report),
                None => Vec::new(),
            },
            changed = snapshots.changed() => {
                if changed.is_err() {
                    break;
                }
                let current = session_identity(&snapshots.borrow().state);
                if current != session {
                    session = current;
                    let mut commands = core.session_ended();
                    commands.extend(bind_session_task_places(
                        &mut core,
                        session.as_ref(),
                        &mut external_tasks,
                    ));
                    commands
                } else {
                    core.ledger.revalidate_display(&core.mirror);
                    core.drain()
                }
            }
            changed = external_task_changed(external_tasks.as_mut()) => {
                if changed {
                    core.external_tasks_changed()
                } else {
                    external_tasks = None;
                    Vec::new()
                }
            }
            () = sleep_until_expiry(origin, expiry) => core.expire(origin.elapsed()),
        };
        core.publish_task_counts();
        if !commands.is_empty() {
            port.dispatch(commands).await;
        }
    }
}

/// Resolves at the view expiry deadline `expiry` (time since `origin`);
/// never without views.
async fn sleep_until_expiry(origin: executor::Instant, expiry: Option<Duration>) {
    match expiry {
        Some(expiry) => executor::sleep_until(origin + expiry).await,
        None => std::future::pending().await,
    }
}

/// Bind the shared display task counter of the session's account and watch
/// its external task count.
fn bind_session_task_places(
    core: &mut DisplayDemandCore,
    session: Option<&(String, String)>,
    external_tasks: &mut Option<watch::Receiver<usize>>,
) -> Vec<DisplayExecutorCommand> {
    let places = session
        .map(|(user_id, _)| crate::display_task_places::DisplayTaskPlaces::for_account(user_id));
    *external_tasks = places.as_ref().map(|places| places.watch_external());
    core.bind_task_places(places)
}

/// Resolves when the external task count changed (`true`) or its sender is
/// gone (`false`); never without a counter.
async fn external_task_changed(external_tasks: Option<&mut watch::Receiver<usize>>) -> bool {
    match external_tasks {
        Some(receiver) => receiver.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

fn drain_events(
    events: &mut broadcast::Receiver<CoreEvent>,
    events_open: &mut bool,
    core: &mut DisplayDemandCore,
) -> Vec<DisplayExecutorCommand> {
    let mut commands = Vec::new();
    while *events_open {
        match events.try_recv() {
            Ok(CoreEvent::Timeline(event)) => commands.extend(core.observe_event(&event)),
            Ok(_) => {}
            Err(broadcast::error::TryRecvError::Lagged(_)) => {
                commands.extend(core.event_stream_lagged())
            }
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Closed) => *events_open = false,
        }
    }
    commands
}

fn handle_request(
    core: &mut DisplayDemandCore,
    request: DisplayDemandRequest,
    now: Duration,
) -> Vec<DisplayExecutorCommand> {
    match request {
        DisplayDemandRequest::BeginConnection(response) => {
            let (id, commands) = core.begin_connection();
            let _ = response.send(id);
            commands
        }
        DisplayDemandRequest::Open(request, response) => {
            let _ = response.send(core.open_view(request, now));
            Vec::new()
        }
        DisplayDemandRequest::Replace(request, response) => {
            let (result, commands) = core.replace(request, now);
            let _ = response.send(result);
            commands
        }
        DisplayDemandRequest::Renew(request, response) => {
            let _ = response.send(core.renew(request.view, now));
            Vec::new()
        }
        DisplayDemandRequest::Close(request, response) => {
            let (closed, commands) = core.close(request.view);
            let _ = response.send(closed);
            commands
        }
        DisplayDemandRequest::OpenHandle(request, response) => {
            let (outcome, commands) = core.open_handle(request);
            let _ = response.send(outcome);
            commands
        }
        DisplayDemandRequest::CloseHandle(request, response) => {
            let (closed, commands) = core.close_handle(request.handle);
            let _ = response.send(closed);
            commands
        }
    }
}
