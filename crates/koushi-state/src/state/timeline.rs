use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
};

use serde::{Deserialize, Deserializer, Serialize};

use crate::submission::{ComposerSubmissionTarget, ComposerTarget, SubmissionId};
use crate::{ComposerDocument, ComposerDraftRevision, ComposerDraftRevisionError};

use super::composer_draft::{
    ComposerDraftProtection, MAX_LIVE_COMPOSER_ROOM_TOMBSTONES, MAX_LIVE_COMPOSER_THREAD_TOMBSTONES,
};
use super::media_download::TimelineMediaDownloadState;
use super::settings::ImageUploadCompressionMode;

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelinePaneState {
    pub room_id: Option<String>,
    pub is_subscribed: bool,
    pub is_paginating_backwards: bool,
    pub composer: ComposerState,
    #[serde(default)]
    pub submission_registry: ComposerSubmissionRegistry,
    pub scheduled_send_capability: ScheduledSendCapability,
    pub scheduled_sends: Vec<ScheduledSendItem>,
    pub staged_uploads: Vec<StagedUploadItem>,
    pub media_gallery: Vec<TimelineMediaGalleryItem>,
    /// Whether the selected room's media browser can page further back.
    #[serde(default)]
    pub media_gallery_pagination: MediaGalleryPagination,
    #[serde(default)]
    pub display_media: std::collections::BTreeMap<String, TimelineMediaDownloadState>,
    #[serde(default)]
    pub media_downloads: std::collections::BTreeMap<String, TimelineMediaDownloadState>,
    /// #1769: thumbnails for quoted originals, keyed by the quoted event so
    /// several replies to one picture share one fetch and one state.
    #[serde(default)]
    pub reply_quote_thumbnails: std::collections::BTreeMap<String, TimelineMediaDownloadState>,
    #[serde(default)]
    pub continuity: TimelineContinuityState,
}

// #1985: the pane reaches the room, the composer's draft, scheduled message
// bodies and staged upload names, so a diagnostic dump reports its shape.
impl fmt::Debug for TimelinePaneState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelinePaneState")
            .field("room_id", &self.room_id.as_ref().map(|_| "RoomId(..)"))
            .field("is_subscribed", &self.is_subscribed)
            .field("is_paginating_backwards", &self.is_paginating_backwards)
            .field("composer", &self.composer)
            .field("scheduled_send_capability", &self.scheduled_send_capability)
            .field("scheduled_sends", &self.scheduled_sends.len())
            .field("staged_uploads", &self.staged_uploads.len())
            .field("media_gallery", &self.media_gallery.len())
            .field("media_gallery_pagination", &self.media_gallery_pagination)
            .field("display_media", &self.display_media.len())
            .field("media_downloads", &self.media_downloads.len())
            .field("reply_quote_thumbnails", &self.reply_quote_thumbnails.len())
            .field("continuity", &self.continuity)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineGapRepairFailureKind {
    Network,
    Timeout,
    Sdk,
    Cancelled,
    UnsupportedAnchor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimelineContinuityInspection {
    Unknown,
    Gapped { gap_count: u32 },
    Complete,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TimelineContinuityState {
    #[default]
    Unknown,
    Inspecting {
        generation: u64,
        known_gap_count: u32,
    },
    Healthy {
        generation: u64,
        authoritative_start: bool,
    },
    Incomplete {
        generation: u64,
        gap_count: u32,
    },
    Repairing {
        generation: u64,
        gap_count: u32,
        batches_processed: u32,
        minimum_batch_id: Option<u64>,
    },
    FailedIncomplete {
        generation: u64,
        gap_count: u32,
        batches_processed: u32,
        failure_kind: TimelineGapRepairFailureKind,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ComposerSubmissionRegistry {
    pub accepted_submission_ids: VecDeque<SubmissionId>,
    #[serde(default)]
    pub queued_submission_ids: VecDeque<SubmissionId>,
    pub settled_submission_ids: VecDeque<SubmissionId>,
    #[serde(skip)]
    pub active_submissions: VecDeque<ComposerSubmissionRecord>,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ComposerSubmissionRecord {
    pub submission_id: SubmissionId,
    pub transaction_id: String,
    pub target: ComposerSubmissionTarget,
}

impl fmt::Debug for ComposerSubmissionRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ComposerSubmissionRecord(..)")
    }
}

impl ComposerSubmissionRegistry {
    pub(crate) fn remember_queued(&mut self, id: SubmissionId) {
        remember_bounded_id(&mut self.queued_submission_ids, id);
    }

    pub(crate) fn remember_accepted(
        &mut self,
        id: SubmissionId,
        transaction_id: String,
        target: ComposerSubmissionTarget,
    ) {
        if !self.accepted_submission_ids.contains(&id) {
            self.accepted_submission_ids.push_back(id.clone());
            self.active_submissions.push_back(ComposerSubmissionRecord {
                submission_id: id,
                transaction_id,
                target,
            });
        }
    }

    pub(crate) fn active_matches(
        &self,
        id: &SubmissionId,
        transaction_id: &str,
        target: &ComposerSubmissionTarget,
    ) -> bool {
        self.active_submissions.iter().any(|active| {
            &active.submission_id == id
                && active.transaction_id == transaction_id
                && &active.target == target
        })
    }

    pub(crate) fn remember_settled(&mut self, id: SubmissionId) {
        self.accepted_submission_ids.retain(|active| active != &id);
        self.queued_submission_ids.retain(|queued| queued != &id);
        self.active_submissions
            .retain(|active| active.submission_id != id);
        remember_bounded_id(&mut self.settled_submission_ids, id);
    }
}

fn remember_bounded_id(ids: &mut VecDeque<SubmissionId>, id: SubmissionId) {
    if ids.contains(&id) {
        return;
    }
    while ids.len() >= MAX_ACCEPTED_SUBMISSION_TOMBSTONES {
        ids.pop_front();
    }
    ids.push_back(id);
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct StagedUploadItem {
    pub staged_id: String,
    pub room_id: String,
    pub position: u64,
    pub filename: String,
    pub mime_type: String,
    pub byte_count: u64,
    pub kind: StagedUploadKind,
    pub caption: Option<ComposerDocument>,
    pub compression_choice: StagedUploadCompressionChoice,
    #[serde(default)]
    pub preparation: StagedUploadPreparation,
}

impl fmt::Debug for StagedUploadItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StagedUploadItem")
            .field("staged_id", &self.staged_id)
            .field("room_id", &"RoomId(..)")
            .field("position", &self.position)
            .field("filename", &"MediaFilename(..)")
            .field("mime_type", &self.mime_type)
            .field("byte_count", &self.byte_count)
            .field("kind", &self.kind)
            .field(
                "caption",
                &self.caption.as_ref().map(|_| "MediaCaption(..)"),
            )
            .field("compression_choice", &self.compression_choice)
            .field("preparation", &self.preparation)
            .finish()
    }
}

/// Attachments may be sent once every item has a prepared output and none is
/// still recompressing (#500): the bytes that upload are the ones the UI shows.
/// The empty list is vacuously sendable; callers reject an empty staging list
/// separately when that matters.
/// Whether a prepared-upload send moves the composer draft into the message (#1204).
///
/// True when the send submits exactly one attachment whose caption *is* the submitted
/// draft document: that caption was seeded from the text, so the send carries it as the
/// message caption and the composer must not keep a copy. Content identity is the
/// policy — an edited caption, a newer draft, a whitespace-only document or any other
/// item count leaves the draft alone (#1130).
pub fn staged_upload_send_consumes_composer_draft(
    items: &[StagedUploadItem],
    draft_document: Option<&ComposerDocument>,
) -> bool {
    let [item] = items else {
        return false;
    };
    let Some(draft_document) =
        draft_document.filter(|document| !document.plain_body().trim().is_empty())
    else {
        return false;
    };
    item.caption.as_ref() == Some(draft_document)
}

pub fn staged_uploads_are_sendable(items: &[StagedUploadItem]) -> bool {
    items.iter().all(|item| {
        matches!(
            item.preparation,
            StagedUploadPreparation::Ready { pending: None, .. }
        )
    })
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StagedUploadKind {
    Image {
        width: Option<u64>,
        height: Option<u64>,
    },
    File,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StagedUploadCompressionChoice {
    NotApplicable,
    Ask,
    Original,
    Compressed { mode: ImageUploadCompressionMode },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StagedUploadPreparation {
    #[default]
    Preparing,
    Ready {
        /// Completed combinations, reused immediately when re-selected.
        variants: Vec<PreparedUploadVariant>,
        /// The single owner of "which output will be uploaded".
        selected: StagedUploadOutputSelection,
        /// Set while `selected` has no prepared output yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pending: Option<StagedUploadOutputSelection>,
        /// Fences stale encode results so the latest selection wins.
        #[serde(default)]
        generation: u64,
    },
    Failed {
        failure_kind: MediaPreparationFailureKind,
        can_use_original: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaPreparationFailureKind {
    Empty,
    Unsupported,
    Decode,
    Encode,
    MissingPreparedBytes,
}

/// Actual encoding of a prepared output.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreparedUploadFormat {
    Original,
    Png,
    Jpeg,
    Webp,
}

/// Linear scale the user chose for the upload, applied to both dimensions.
///
/// Independent of the encoding: `Original` preserves the source dimensions,
/// while [`StagedUploadFormatChoice::Keep`] preserves the source encoding.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StagedUploadResizeChoice {
    #[default]
    Original,
    Half,
    Quarter,
    Eighth,
}

/// Encoding the user chose for the upload. `Keep` preserves the source format;
/// for decode-only HEIF, only the unscaled Original/Keep pair is exact and a
/// resized Keep request is prepared as a compatible JPEG.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StagedUploadFormatChoice {
    #[default]
    Keep,
    Png,
    Jpeg,
    Webp,
}

/// The two independent axes that identify one prepared output.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedUploadOutputSelection {
    pub resize: StagedUploadResizeChoice,
    pub format: StagedUploadFormatChoice,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct PreparedUploadVariant {
    pub variant_id: String,
    /// Resize axis this output was prepared for.
    #[serde(default)]
    pub resize: StagedUploadResizeChoice,
    /// Format axis this output was prepared for, as chosen (not as resolved).
    #[serde(default)]
    pub format_choice: StagedUploadFormatChoice,
    pub filename: String,
    pub mime_type: String,
    pub byte_count: u64,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub format: PreparedUploadFormat,
    pub savings_percent: i64,
    pub metadata_stripped: bool,
    pub thumbnail_refreshed: bool,
}

impl fmt::Debug for PreparedUploadVariant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedUploadVariant")
            .field("variant_id", &"PreparedVariantId(..)")
            .field("resize", &self.resize)
            .field("format_choice", &self.format_choice)
            .field("filename", &"MediaFilename(..)")
            .field("mime_type", &self.mime_type)
            .field("byte_count", &self.byte_count)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("savings_percent", &self.savings_percent)
            .field("metadata_stripped", &self.metadata_stripped)
            .field("thumbnail_refreshed", &self.thumbnail_refreshed)
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UploadStagingStore {
    pub items: std::collections::BTreeMap<(ComposerTarget, String), StagedUploadItem>,
}

/// Build the item that adopts a completed encode, or `None` when the result is
/// stale.
///
/// The fence lives here, not in the transport layer: a caller that ran the
/// encode outside the store still cannot let a slow result overwrite the output
/// the user is currently waiting for.
pub fn staged_upload_item_with_completed_output(
    item: &StagedUploadItem,
    prepared: PreparedUploadVariant,
    completed_generation: u64,
) -> Option<StagedUploadItem> {
    let StagedUploadPreparation::Ready {
        variants,
        selected,
        generation,
        ..
    } = &item.preparation
    else {
        return None;
    };
    if completed_generation != *generation
        || prepared.resize != selected.resize
        || prepared.format_choice != selected.format
    {
        return None;
    }
    let mut variants = variants.clone();
    variants.retain(|variant| {
        variant.resize != prepared.resize || variant.format_choice != prepared.format_choice
    });
    variants.push(prepared.clone());
    let mut next = item.clone();
    next.filename = prepared.filename.clone();
    next.mime_type = prepared.mime_type.clone();
    next.byte_count = prepared.byte_count;
    next.kind = StagedUploadKind::Image {
        width: prepared.width,
        height: prepared.height,
    };
    next.preparation = StagedUploadPreparation::Ready {
        variants,
        selected: *selected,
        pending: None,
        generation: *generation,
    };
    Some(next)
}

impl UploadStagingStore {
    pub fn items_for_target(&self, target: &ComposerTarget) -> Vec<StagedUploadItem> {
        let mut items = self
            .items
            .iter()
            .filter(|((item_target, _), _)| item_target == target)
            .map(|(_, item)| item.clone())
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            left.position
                .cmp(&right.position)
                .then_with(|| left.staged_id.cmp(&right.staged_id))
        });
        items
    }

    pub fn items_for_room(&self, room_id: &str) -> Vec<StagedUploadItem> {
        self.items_for_target(&ComposerTarget::Main {
            room_id: room_id.to_owned(),
        })
    }

    pub fn replace_target_items(&mut self, target: ComposerTarget, items: Vec<StagedUploadItem>) {
        self.items
            .retain(|(item_target, _), _| item_target != &target);
        let target_room_id = target.room_id();
        for item in items
            .into_iter()
            .filter(|item| item.room_id == target_room_id)
        {
            self.items
                .insert((target.clone(), item.staged_id.clone()), item);
        }
    }

    pub fn replace_room_items(&mut self, room_id: &str, items: Vec<StagedUploadItem>) {
        self.replace_target_items(
            ComposerTarget::Main {
                room_id: room_id.to_owned(),
            },
            items,
        );
    }

    pub fn update_caption(
        &mut self,
        target: &ComposerTarget,
        staged_id: &str,
        caption: Option<ComposerDocument>,
    ) -> Option<StagedUploadItem> {
        let item = self
            .items
            .get_mut(&(target.clone(), staged_id.to_owned()))?;
        item.caption = caption;
        Some(item.clone())
    }

    pub fn update_compression_choice(
        &mut self,
        target: &ComposerTarget,
        staged_id: &str,
        compression_choice: StagedUploadCompressionChoice,
    ) -> Option<StagedUploadItem> {
        let item = self
            .items
            .get_mut(&(target.clone(), staged_id.to_owned()))?;
        item.compression_choice = compression_choice;
        Some(item.clone())
    }

    /// Choose one output by its resize/format pair.
    ///
    /// A pair that is already prepared is adopted immediately and describes the
    /// bytes that will be uploaded. A pair that is not prepared becomes
    /// `pending` under a fresh generation, so the last completed output keeps
    /// describing the upload until the new one lands and the latest selection
    /// wins over any encode still in flight.
    pub fn select_output(
        &mut self,
        target: &ComposerTarget,
        staged_id: &str,
        selection: StagedUploadOutputSelection,
    ) -> Option<StagedUploadItem> {
        let item = self
            .items
            .get_mut(&(target.clone(), staged_id.to_owned()))?;
        let StagedUploadPreparation::Ready {
            variants,
            selected,
            pending,
            generation,
        } = &mut item.preparation
        else {
            return None;
        };
        *selected = selection;
        match variants
            .iter()
            .find(|variant| {
                variant.resize == selection.resize && variant.format_choice == selection.format
            })
            .cloned()
        {
            Some(prepared) => {
                *pending = None;
                item.filename = prepared.filename;
                item.mime_type = prepared.mime_type;
                item.byte_count = prepared.byte_count;
                item.kind = StagedUploadKind::Image {
                    width: prepared.width,
                    height: prepared.height,
                };
            }
            None => {
                *pending = Some(selection);
                *generation = generation.saturating_add(1);
            }
        }
        Some(item.clone())
    }

    /// Adopt a completed encode, unless a newer selection superseded it.
    ///
    /// Returns `None` for a stale generation so a slow encode can never
    /// overwrite the output the user is currently waiting for.
    pub fn complete_output(
        &mut self,
        target: &ComposerTarget,
        staged_id: &str,
        prepared: PreparedUploadVariant,
        completed_generation: u64,
    ) -> Option<StagedUploadItem> {
        let item = self
            .items
            .get_mut(&(target.clone(), staged_id.to_owned()))?;
        let StagedUploadPreparation::Ready {
            variants,
            selected,
            pending,
            generation,
        } = &mut item.preparation
        else {
            return None;
        };
        if completed_generation != *generation {
            return None;
        }
        let matches_selection =
            prepared.resize == selected.resize && prepared.format_choice == selected.format;
        if !matches_selection {
            return None;
        }
        variants.retain(|variant| {
            variant.resize != prepared.resize || variant.format_choice != prepared.format_choice
        });
        variants.push(prepared.clone());
        *pending = None;
        item.filename = prepared.filename;
        item.mime_type = prepared.mime_type;
        item.byte_count = prepared.byte_count;
        item.kind = StagedUploadKind::Image {
            width: prepared.width,
            height: prepared.height,
        };
        Some(item.clone())
    }

    pub fn clear_target(&mut self, target: &ComposerTarget) -> bool {
        let before = self.items.len();
        self.items
            .retain(|(item_target, _), _| item_target != target);
        self.items.len() != before
    }

    pub fn clear_room(&mut self, room_id: &str) -> bool {
        self.clear_target(&ComposerTarget::Main {
            room_id: room_id.to_owned(),
        })
    }

    pub fn clear_thread_targets_for_room(&mut self, room_id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|(target, _), _| {
            !matches!(
                target,
                ComposerTarget::Thread {
                    room_id: target_room_id,
                    ..
                } if target_room_id == room_id
            )
        });
        self.items.len() != before
    }

    pub fn retain_rooms(&mut self, room_ids: &BTreeSet<String>) {
        self.items
            .retain(|(target, _), _| room_ids.contains(target.room_id()));
    }
}

impl fmt::Debug for UploadStagingStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UploadStagingStore")
            .field(
                "items",
                &format_args!("{} staged upload(s)", self.items.len()),
            )
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMediaGalleryItem {
    pub event_id: String,
    pub room_id: String,
    pub sender: Option<String>,
    #[serde(default)]
    pub sender_label: Option<String>,
    pub timestamp_ms: u64,
    pub media: TimelineMediaGalleryMedia,
}

impl fmt::Debug for TimelineMediaGalleryItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMediaGalleryItem")
            .field("event_id", &"EventId(..)")
            .field("room_id", &"RoomId(..)")
            .field("sender", &self.sender.as_ref().map(|_| "UserId(..)"))
            .field(
                "sender_label",
                &self.sender_label.as_ref().map(|_| "SenderLabel(..)"),
            )
            .field("timestamp_ms", &"Timestamp(..)")
            .field("media", &self.media)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMediaGalleryMedia {
    pub kind: TimelineMediaKind,
    pub filename: String,
    pub source: TimelineMediaGallerySource,
    pub mimetype: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub thumbnail: Option<TimelineMediaGalleryThumbnail>,
}

impl fmt::Debug for TimelineMediaGalleryMedia {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMediaGalleryMedia")
            .field("kind", &self.kind)
            .field("filename", &"MediaFilename(..)")
            .field("source", &self.source)
            .field("mimetype", &self.mimetype)
            .field("size", &self.size)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("thumbnail", &self.thumbnail)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TimelineMediaKind {
    Image,
    File,
    Audio,
    Video,
    Sticker,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMediaGallerySource {
    pub mxc_uri: String,
    pub encrypted: bool,
    pub encryption_version: Option<String>,
}

impl fmt::Debug for TimelineMediaGallerySource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TimelineMediaGallerySource")
            .field("mxc_uri", &"MxcUri(..)")
            .field("encrypted", &self.encrypted)
            .field("encryption_version", &self.encryption_version)
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TimelineMediaGalleryThumbnail {
    pub source: TimelineMediaGallerySource,
    pub mimetype: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
}

/// Backward pagination of a room's media browser: the media-only timeline
/// that lets the gallery reach media older than the loaded message window.
/// The timeline actor owns the transitions; the reducer only mirrors them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaGalleryPagination {
    /// Older media may exist; a `PaginateMediaGallery` command loads more.
    #[default]
    Idle,
    /// A media-browser page is in flight; further requests coalesce into it.
    Loading,
    /// The media browser reached the room's first event: the gallery is complete.
    ReachedStart,
    /// The last page failed; a new request retries it.
    Failed,
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MediaGalleryStore {
    pub rooms: std::collections::BTreeMap<String, Vec<TimelineMediaGalleryItem>>,
    #[serde(default)]
    pub pagination: std::collections::BTreeMap<String, MediaGalleryPagination>,
}

impl MediaGalleryStore {
    pub fn items_for_room(&self, room_id: &str) -> Vec<TimelineMediaGalleryItem> {
        let mut items = self.rooms.get(room_id).cloned().unwrap_or_default();
        items.sort_by(|left, right| {
            right
                .timestamp_ms
                .cmp(&left.timestamp_ms)
                .then_with(|| left.event_id.cmp(&right.event_id))
        });
        items
    }

    pub fn pagination_for_room(&self, room_id: &str) -> MediaGalleryPagination {
        self.pagination.get(room_id).copied().unwrap_or_default()
    }

    pub fn replace_room_pagination(&mut self, room_id: &str, pagination: MediaGalleryPagination) {
        if pagination == MediaGalleryPagination::Idle {
            self.pagination.remove(room_id);
        } else {
            self.pagination.insert(room_id.to_owned(), pagination);
        }
    }

    pub fn replace_room_items(&mut self, room_id: &str, items: Vec<TimelineMediaGalleryItem>) {
        let mut items = items
            .into_iter()
            .filter(|item| item.room_id == room_id)
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            right
                .timestamp_ms
                .cmp(&left.timestamp_ms)
                .then_with(|| left.event_id.cmp(&right.event_id))
        });
        if items.is_empty() {
            self.rooms.remove(room_id);
        } else {
            self.rooms.insert(room_id.to_owned(), items);
        }
    }

    pub fn retain_rooms(&mut self, room_ids: &BTreeSet<String>) {
        self.rooms.retain(|room_id, _| room_ids.contains(room_id));
        self.pagination
            .retain(|room_id, _| room_ids.contains(room_id));
    }
}

impl fmt::Debug for MediaGalleryStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let item_count = self.rooms.values().map(Vec::len).sum::<usize>();
        formatter
            .debug_struct("MediaGalleryStore")
            .field("rooms", &format_args!("{} room(s)", self.rooms.len()))
            .field("items", &format_args!("{item_count} media gallery item(s)"))
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScheduledSendItem {
    pub scheduled_id: String,
    pub room_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root_event_id: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<crate::ComposerDocument>,
    pub send_at_ms: u64,
    pub handle: ScheduledSendHandle,
    /// #2541: projected to the desktop so the scheduled-send list can disable
    /// Edit/Cancel while a Local dispatch is in flight. Transient: the
    /// scheduled-send store clears it on load, so it is never restored across
    /// restarts.
    #[serde(default)]
    pub is_dispatching: bool,
}

impl ScheduledSendItem {
    /// Returns the composer document to deliver, falling back to plain text for
    /// legacy persisted items written before `#2473`.
    pub fn composer_document(&self) -> crate::ComposerDocument {
        self.document
            .clone()
            .unwrap_or_else(|| crate::ComposerDocument::from_plain_text(self.body.clone()))
    }
}

impl fmt::Debug for ScheduledSendItem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScheduledSendItem")
            .field("scheduled_id", &self.scheduled_id)
            .field("room_id", &"RoomId(..)")
            .field(
                "thread_root_event_id",
                &self.thread_root_event_id.as_ref().map(|_| "EventId(..)"),
            )
            .field("body", &"MessageBody(..)")
            .field("document", &self.document)
            .field("send_at_ms", &"Timestamp(..)")
            .field("handle", &self.handle)
            .finish()
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduledSendHandle {
    Local,
    Server { delay_id: String },
}

impl fmt::Debug for ScheduledSendHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local => formatter.write_str("Local"),
            Self::Server { .. } => formatter
                .debug_struct("Server")
                .field("delay_id", &"DelayedEventHandle(..)")
                .finish(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScheduledSendCapability {
    #[default]
    Unknown,
    ServerDelayedEvents,
    LocalFallback,
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScheduledSendStore {
    pub capability: ScheduledSendCapability,
    pub items: std::collections::BTreeMap<String, ScheduledSendItem>,
}

impl ScheduledSendStore {
    pub fn items_for_room(&self, room_id: &str) -> Vec<ScheduledSendItem> {
        let mut items = self
            .items
            .values()
            .filter(|item| item.room_id == room_id)
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(scheduled_send_order);
        items
    }

    /// The #1160 scoped-panel projection: every item when `room_ids` is `None`
    /// (Home), otherwise the items whose room is in the derived membership set.
    pub(crate) fn items_for_rooms(
        &self,
        room_ids: Option<&BTreeSet<String>>,
    ) -> Vec<ScheduledSendItem> {
        let mut items = self
            .items
            .values()
            .filter(|item| room_ids.is_none_or(|ids| ids.contains(item.room_id.as_str())))
            .cloned()
            .collect::<Vec<_>>();
        items.sort_by(scheduled_send_order);
        items
    }

    pub fn insert(&mut self, item: ScheduledSendItem) {
        self.items.insert(item.scheduled_id.clone(), item);
    }

    pub fn remove(&mut self, scheduled_id: &str) -> Option<ScheduledSendItem> {
        self.items.remove(scheduled_id)
    }

    /// Retire a cancelled item only when the cancellation targets its current
    /// handle: `Some(delay_id)` matches the server handle that was cancelled,
    /// `None` matches a local item. A result for a handle a reschedule has
    /// since replaced is ignored.
    pub fn remove_cancelled(
        &mut self,
        scheduled_id: &str,
        delay_id: Option<&str>,
    ) -> Option<ScheduledSendItem> {
        match delay_id {
            Some(delay_id) => {
                self.server_item_mut(scheduled_id, delay_id)?;
            }
            None => {
                let item = self.items.get(scheduled_id)?;
                if !matches!(item.handle, ScheduledSendHandle::Local) {
                    return None;
                }
            }
        }
        self.items.remove(scheduled_id)
    }

    pub fn reschedule(
        &mut self,
        scheduled_id: &str,
        body: String,
        document: Option<ComposerDocument>,
        send_at_ms: u64,
        handle: ScheduledSendHandle,
    ) -> Option<ScheduledSendItem> {
        let item = self.items.get_mut(scheduled_id)?;
        if item.body != body {
            item.document = None;
        }
        item.body = body;
        if let Some(document) = document {
            item.document = Some(document);
        }
        item.send_at_ms = send_at_ms;
        item.handle = handle;
        item.is_dispatching = false;
        Some(item.clone())
    }

    pub fn start_local_dispatch(&mut self, scheduled_id: &str) -> Option<ScheduledSendItem> {
        let item = self.items.get_mut(scheduled_id)?;
        if !matches!(item.handle, ScheduledSendHandle::Local) {
            return None;
        }
        item.is_dispatching = true;
        Some(item.clone())
    }

    pub fn retry_local_dispatch(
        &mut self,
        scheduled_id: &str,
        retry_at_ms: u64,
    ) -> Option<ScheduledSendItem> {
        let item = self.items.get_mut(scheduled_id)?;
        if !matches!(item.handle, ScheduledSendHandle::Local) {
            return None;
        }
        item.is_dispatching = false;
        item.send_at_ms = retry_at_ms;
        Some(item.clone())
    }

    /// The server-handle item whose due time is at or before `cutoff_ms` and
    /// whose delivery is not already being checked (#1973). The homeserver
    /// fires these; Core only confirms delivery and retires them.
    pub fn next_server_check_due(&self, cutoff_ms: u64) -> Option<ScheduledSendItem> {
        self.items
            .values()
            .filter(|item| matches!(item.handle, ScheduledSendHandle::Server { .. }))
            .filter(|item| !item.is_dispatching)
            .filter(|item| item.send_at_ms <= cutoff_ms)
            .min_by(|left, right| scheduled_send_order(left, right))
            .cloned()
    }

    pub fn next_server_send_at_ms(&self) -> Option<u64> {
        self.items
            .values()
            .filter(|item| matches!(item.handle, ScheduledSendHandle::Server { .. }))
            .filter(|item| !item.is_dispatching)
            .map(|item| item.send_at_ms)
            .min()
    }

    /// Mark a delivery check in flight, only while the item still carries the
    /// server handle being checked.
    pub fn start_server_check(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
    ) -> Option<ScheduledSendItem> {
        let item = self.server_item_mut(scheduled_id, delay_id)?;
        item.is_dispatching = true;
        Some(item.clone())
    }

    /// The server still holds the event as scheduled (or could not be asked):
    /// check again at `recheck_at_ms`.
    pub fn defer_server_check(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
        recheck_at_ms: u64,
    ) -> Option<ScheduledSendItem> {
        let item = self.server_item_mut(scheduled_id, delay_id)?;
        item.is_dispatching = false;
        // #1973 review: this overwrites the time the user chose. It is deliberate
        // and harmless: a server item is only deferred once it is past due and
        // merely awaiting confirmation, so the stored time has no send left to
        // schedule; it drifts by the recheck delay until the server finalises the
        // event, and a confirmation on restart retires the item instead of sending.
        item.send_at_ms = recheck_at_ms;
        Some(item.clone())
    }

    /// Clear an in-flight check whose result never reached a reducer (#1973
    /// review): the session stopped being ready before the reply arrived, so the
    /// reply is dropped and nothing would ever clear the flag, leaving the item
    /// unchecked until the app restarts. The item stays due, so the next wake
    /// after the session is Ready checks it again.
    pub fn abandon_server_check(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
    ) -> Option<ScheduledSendItem> {
        let item = self.server_item_mut(scheduled_id, delay_id)?;
        item.is_dispatching = false;
        Some(item.clone())
    }

    /// The server no longer holds `delay_id` as scheduled: retire the item. A
    /// result for a handle that a reschedule has since replaced is ignored.
    pub fn remove_delivered_server(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
    ) -> Option<ScheduledSendItem> {
        self.server_item_mut(scheduled_id, delay_id)?;
        self.items.remove(scheduled_id)
    }

    /// The server finalised `delay_id` as cancelled from another device: retire
    /// the item. A result for a replaced handle is ignored.
    pub fn remove_cancelled_elsewhere_server(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
    ) -> Option<ScheduledSendItem> {
        self.server_item_mut(scheduled_id, delay_id)?;
        self.items.remove(scheduled_id)
    }

    fn server_item_mut(
        &mut self,
        scheduled_id: &str,
        delay_id: &str,
    ) -> Option<&mut ScheduledSendItem> {
        self.items.get_mut(scheduled_id).filter(|item| {
            matches!(&item.handle, ScheduledSendHandle::Server { delay_id: held } if held == delay_id)
        })
    }

    pub fn next_due(&self, now_ms: u64) -> Option<ScheduledSendItem> {
        self.items
            .values()
            .filter(|item| item.send_at_ms <= now_ms)
            .min_by(|left, right| {
                left.send_at_ms
                    .cmp(&right.send_at_ms)
                    .then_with(|| left.scheduled_id.cmp(&right.scheduled_id))
            })
            .cloned()
    }

    pub fn next_local_due(&self, now_ms: u64) -> Option<ScheduledSendItem> {
        self.items
            .values()
            .filter(|item| matches!(item.handle, ScheduledSendHandle::Local))
            .filter(|item| !item.is_dispatching)
            .filter(|item| item.send_at_ms <= now_ms)
            .min_by(|left, right| {
                left.send_at_ms
                    .cmp(&right.send_at_ms)
                    .then_with(|| left.scheduled_id.cmp(&right.scheduled_id))
            })
            .cloned()
    }

    pub fn next_send_at_ms(&self) -> Option<u64> {
        self.items.values().map(|item| item.send_at_ms).min()
    }

    pub fn next_local_send_at_ms(&self) -> Option<u64> {
        self.items
            .values()
            .filter(|item| matches!(item.handle, ScheduledSendHandle::Local))
            .filter(|item| !item.is_dispatching)
            .map(|item| item.send_at_ms)
            .min()
    }

    pub fn retain_rooms(&mut self, room_ids: &BTreeSet<String>) {
        self.items
            .retain(|_, item| room_ids.contains(item.room_id.as_str()));
    }
}

impl fmt::Debug for ScheduledSendStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ScheduledSendStore")
            .field("capability", &self.capability)
            .field(
                "items",
                &format_args!("{} scheduled send(s)", self.items.len()),
            )
            .finish()
    }
}

/// The shared scheduled-send ordering: `send_at_ms`, then `scheduled_id`.
fn scheduled_send_order(left: &ScheduledSendItem, right: &ScheduledSendItem) -> std::cmp::Ordering {
    left.send_at_ms
        .cmp(&right.send_at_ms)
        .then_with(|| left.scheduled_id.cmp(&right.scheduled_id))
}

/// The account (Home) or Space scope the scheduled-sends panel captured when it
/// opened (#1160). Narrower than [`crate::ThreadsListScope`]:
/// no `Room` variant and no scope-key encoding, because the projection is
/// derived synchronously in the reducer with no asynchronous completion to
/// correlate.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduledSendsScope {
    Home,
    Space { space_id: String },
}

impl fmt::Debug for ScheduledSendsScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Home => formatter.write_str("Home"),
            Self::Space { .. } => formatter
                .debug_struct("Space")
                .field("space_id", &"SpaceId(..)")
                .finish(),
        }
    }
}

/// The explicitly opened scheduled-sends projection (#1160).
///
/// This is the one surface allowed to carry future message bodies for rooms the
/// webview is not currently showing, and only while a Ready session keeps it
/// open. `Open` reuses [`ScheduledSendItem`] so the renderer resolves the
/// destination label from the room summaries it already has, and `capability`
/// is copied from the account-level store because the room pane's capability
/// comes from a selected-room timeline that is not refreshed with no room.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScheduledSendsListState {
    #[default]
    Closed,
    Open {
        scope: ScheduledSendsScope,
        capability: ScheduledSendCapability,
        items: Vec<ScheduledSendItem>,
    },
}

#[derive(Clone, Eq, PartialEq)]
pub struct ComposerDraftPersistenceEntry {
    pub content: Option<ComposerDocument>,
    pub revision: ComposerDraftRevision,
    pub last_accepted_clear_revision: ComposerDraftRevision,
    /// #1644: only meaningful with `content`; import drops it otherwise.
    pub assistant: Option<AssistantDraftMarker>,
    /// #1906: the event this draft replies to, only meaningful with `content`.
    pub reply_to_event_id: Option<String>,
}

#[derive(Clone, Default, Eq, PartialEq)]
pub struct ComposerDraftPersistenceProjection {
    pub rooms: BTreeMap<String, ComposerDraftPersistenceEntry>,
    pub threads: BTreeMap<String, BTreeMap<String, ComposerDraftPersistenceEntry>>,
    pub quiescent_room_order: Vec<String>,
    pub quiescent_thread_order: Vec<(String, String)>,
    pub protected_empty_rooms: Vec<String>,
    pub protected_empty_threads: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComposerDraftPersistenceImportError {
    InvalidProjection,
}

/// #1644: a draft an MCP assistant staged with `draft_message`. Rust-owned
/// metadata kept beside the target's content; the composer renders it as a
/// marker naming the assistant. It exists only while the target has content.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AssistantDraftMarker {
    /// The assistant's self-declared, validated MCP client name.
    pub client_name: String,
    /// The revision the staged draft was written at. The renderer keys its
    /// composer synchronization on it, so a newly staged draft is adopted.
    pub revision: ComposerDraftRevision,
}

static NEXT_DRAFT_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn next_draft_revision() -> u64 {
    NEXT_DRAFT_REVISION
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .wrapping_add(1)
}

#[derive(Default, Serialize, Deserialize)]
pub struct ComposerDraftStore {
    #[serde(
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty",
        deserialize_with = "deserialize_room_documents"
    )]
    pub rooms: std::collections::BTreeMap<String, ComposerDocument>,
    #[serde(
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty",
        deserialize_with = "deserialize_thread_documents"
    )]
    pub threads:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, ComposerDocument>>,
    /// Monotonic causal fences. Empty-draft entries are retained so an accepted
    /// send remains newer than a delayed pre-acceptance write.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub room_revisions: std::collections::BTreeMap<String, ComposerDraftRevision>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub thread_revisions: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, ComposerDraftRevision>,
    >,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub room_last_accepted_clear_revisions:
        std::collections::BTreeMap<String, ComposerDraftRevision>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub thread_last_accepted_clear_revisions: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, ComposerDraftRevision>,
    >,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    quiescent_room_lru: VecDeque<String>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    quiescent_thread_lru: VecDeque<(String, String)>,
    /// #1644: assistant markers, keyed like `rooms` / `threads`. A key is
    /// present only while the matching content is.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub room_assistant_markers: std::collections::BTreeMap<String, AssistantDraftMarker>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub thread_assistant_markers: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, AssistantDraftMarker>,
    >,
    /// #1906: the event each target's draft replies to, keyed like `rooms` /
    /// `threads`. A key is present only while the matching content is, so an
    /// empty composer never carries a reply relation.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub room_reply_targets: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub thread_reply_targets:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// Unique local revision token for change detection without cloning or
    /// comparing the whole draft store. Clones share the token; a mutation
    /// mints a new one. Not persisted and not part of equality unless the
    /// tokens are equal and nonzero.
    #[serde(skip)]
    revision: u64,
}

impl Clone for ComposerDraftStore {
    fn clone(&self) -> Self {
        #[cfg(any(test, feature = "test-hooks"))]
        super::shared::counters::record_draft_clone();
        Self {
            rooms: self.rooms.clone(),
            threads: self.threads.clone(),
            room_revisions: self.room_revisions.clone(),
            thread_revisions: self.thread_revisions.clone(),
            room_last_accepted_clear_revisions: self.room_last_accepted_clear_revisions.clone(),
            thread_last_accepted_clear_revisions: self.thread_last_accepted_clear_revisions.clone(),
            quiescent_room_lru: self.quiescent_room_lru.clone(),
            quiescent_thread_lru: self.quiescent_thread_lru.clone(),
            room_assistant_markers: self.room_assistant_markers.clone(),
            thread_assistant_markers: self.thread_assistant_markers.clone(),
            room_reply_targets: self.room_reply_targets.clone(),
            thread_reply_targets: self.thread_reply_targets.clone(),
            revision: self.revision,
        }
    }
}

impl PartialEq for ComposerDraftStore {
    fn eq(&self, other: &Self) -> bool {
        if self.revision != 0 && self.revision == other.revision {
            return true;
        }
        #[cfg(any(test, feature = "test-hooks"))]
        {
            let entries = self.rooms.len()
                + self.rooms.values().map(|_| 1).sum::<usize>()
                + self.threads.len()
                + self.threads.values().map(BTreeMap::len).sum::<usize>()
                + self.room_revisions.len()
                + self.thread_revisions.len()
                + self.room_last_accepted_clear_revisions.len()
                + self.thread_last_accepted_clear_revisions.len()
                + self.quiescent_room_lru.len()
                + self.quiescent_thread_lru.len()
                + self.room_assistant_markers.len()
                + self.thread_assistant_markers.len()
                + self.room_reply_targets.len()
                + self.thread_reply_targets.len()
                + other.rooms.len()
                + other.threads.len()
                + other.room_revisions.len()
                + other.thread_revisions.len();
            for _ in 0..entries {
                super::shared::counters::record_draft_entry_visit();
            }
        }
        self.rooms == other.rooms
            && self.threads == other.threads
            && self.room_revisions == other.room_revisions
            && self.thread_revisions == other.thread_revisions
            && self.room_last_accepted_clear_revisions == other.room_last_accepted_clear_revisions
            && self.thread_last_accepted_clear_revisions
                == other.thread_last_accepted_clear_revisions
            && self.quiescent_room_lru == other.quiescent_room_lru
            && self.quiescent_thread_lru == other.quiescent_thread_lru
            && self.room_assistant_markers == other.room_assistant_markers
            && self.thread_assistant_markers == other.thread_assistant_markers
            && self.room_reply_targets == other.room_reply_targets
            && self.thread_reply_targets == other.thread_reply_targets
    }
}

impl Eq for ComposerDraftStore {}

#[derive(Deserialize)]
#[serde(untagged)]
enum ComposerDocumentWire {
    Plain(String),
    Structured(ComposerDocument),
}

impl ComposerDocumentWire {
    fn into_document(self) -> ComposerDocument {
        match self {
            Self::Plain(text) => ComposerDocument::from_plain_text(text),
            Self::Structured(document) => document,
        }
    }
}

fn deserialize_room_documents<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, ComposerDocument>, D::Error>
where
    D: Deserializer<'de>,
{
    BTreeMap::<String, ComposerDocumentWire>::deserialize(deserializer).map(|rooms| {
        rooms
            .into_iter()
            .map(|(room_id, document)| (room_id, document.into_document()))
            .collect()
    })
}

fn deserialize_thread_documents<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, BTreeMap<String, ComposerDocument>>, D::Error>
where
    D: Deserializer<'de>,
{
    BTreeMap::<String, BTreeMap<String, ComposerDocumentWire>>::deserialize(deserializer).map(
        |rooms| {
            rooms
                .into_iter()
                .map(|(room_id, threads)| {
                    (
                        room_id,
                        threads
                            .into_iter()
                            .map(|(root_event_id, document)| {
                                (root_event_id, document.into_document())
                            })
                            .collect(),
                    )
                })
                .collect()
        },
    )
}

pub const MAX_PERSISTED_COMPOSER_DRAFT_BYTES: usize = 16 * 1024;
pub const MAX_PERSISTED_COMPOSER_DRAFT_ROOM_COUNT: usize = 128;
pub const MAX_PERSISTED_COMPOSER_DRAFT_THREAD_COUNT: usize = 256;

impl ComposerDraftStore {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn mark_changed(&mut self) {
        self.revision = next_draft_revision();
    }

    /// Replace the whole store (loaded drafts or a reset) while advancing the
    /// local revision so a caller can observe the change without comparing.
    pub fn replace_with(&mut self, store: Self) {
        *self = store;
        self.revision = next_draft_revision();
    }

    pub fn reset(&mut self) {
        *self = Self::default();
        self.revision = next_draft_revision();
    }

    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty()
            && self.threads.is_empty()
            && self.room_revisions.is_empty()
            && self.thread_revisions.is_empty()
            && self.room_last_accepted_clear_revisions.is_empty()
            && self.thread_last_accepted_clear_revisions.is_empty()
            && self.quiescent_room_lru.is_empty()
            && self.quiescent_thread_lru.is_empty()
            && self.room_assistant_markers.is_empty()
            && self.thread_assistant_markers.is_empty()
            && self.room_reply_targets.is_empty()
            && self.thread_reply_targets.is_empty()
    }

    pub fn composer_for_room(&self, room_id: &str) -> ComposerState {
        let mut composer = ComposerState::default();
        if let Some(document) = self.rooms.get(room_id) {
            composer.document = document.clone();
            composer.draft = document.plain_body();
        }
        composer.draft_revision = self.room_revision(room_id);
        composer.last_accepted_clear_revision = self
            .room_last_accepted_clear_revisions
            .get(room_id)
            .copied()
            .unwrap_or_default();
        composer.assistant_draft = self.room_assistant_marker(room_id).cloned();
        composer.mode = self.reply_mode(&ComposerTarget::Main {
            room_id: room_id.to_owned(),
        });
        composer
    }

    /// #1906: the event a room's main-composer draft replies to, if any.
    pub fn room_reply_target(&self, room_id: &str) -> Option<&str> {
        self.room_reply_targets.get(room_id).map(String::as_str)
    }

    /// #1906: thread-target counterpart of [`Self::room_reply_target`].
    pub fn thread_reply_target(&self, room_id: &str, root_event_id: &str) -> Option<&str> {
        self.thread_reply_targets
            .get(room_id)
            .and_then(|targets| targets.get(root_event_id))
            .map(String::as_str)
    }

    /// #1906: set or clear `target`'s reply relation. The relation belongs to
    /// the stored draft, so reopening that composer restores it; a target
    /// without content keeps none, exactly as the assistant marker.
    pub fn set_reply_target(&mut self, target: &ComposerTarget, reply_to_event_id: Option<String>) {
        if self.target_is_empty(target) {
            return;
        }
        self.mark_changed();
        match target {
            ComposerTarget::Main { room_id } => match reply_to_event_id {
                Some(event_id) => {
                    self.room_reply_targets.insert(room_id.clone(), event_id);
                }
                None => {
                    self.room_reply_targets.remove(room_id);
                }
            },
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => match reply_to_event_id {
                Some(event_id) => {
                    self.thread_reply_targets
                        .entry(room_id.clone())
                        .or_default()
                        .insert(root_event_id.clone(), event_id);
                }
                None => {
                    self.remove_thread_reply_target(room_id, root_event_id);
                }
            },
        }
    }

    fn remove_thread_reply_target(&mut self, room_id: &str, root_event_id: &str) {
        let Some(targets) = self.thread_reply_targets.get_mut(room_id) else {
            return;
        };
        targets.remove(root_event_id);
        if targets.is_empty() {
            self.thread_reply_targets.remove(room_id);
        }
    }

    /// #1644: the marker of a room's main-composer draft, if an assistant
    /// staged it and the content is still there.
    pub fn room_assistant_marker(&self, room_id: &str) -> Option<&AssistantDraftMarker> {
        self.rooms.contains_key(room_id).then_some(())?;
        self.room_assistant_markers.get(room_id)
    }

    /// #1644: thread-target counterpart of [`Self::room_assistant_marker`].
    pub fn thread_assistant_marker(
        &self,
        room_id: &str,
        root_event_id: &str,
    ) -> Option<&AssistantDraftMarker> {
        self.threads
            .get(room_id)
            .is_some_and(|threads| threads.contains_key(root_event_id))
            .then_some(())?;
        self.thread_assistant_markers
            .get(room_id)
            .and_then(|markers| markers.get(root_event_id))
    }

    /// #1644: the stored document of `target`, empty when it has none.
    pub fn target_is_empty(&self, target: &ComposerTarget) -> bool {
        match target {
            ComposerTarget::Main { room_id } => !self.rooms.contains_key(room_id),
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => !self
                .threads
                .get(room_id)
                .is_some_and(|threads| threads.contains_key(root_event_id)),
        }
    }

    /// #1905: whether `target` still holds exactly the draft an assistant
    /// staged there, so `replace` may overwrite it: the content exists and the
    /// marker names the stored revision.
    pub fn assistant_draft_is_untouched(&self, target: &ComposerTarget) -> bool {
        let (marker, revision) = match target {
            ComposerTarget::Main { room_id } => (
                self.room_assistant_marker(room_id),
                self.room_revision(room_id),
            ),
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => (
                self.thread_assistant_marker(room_id, root_event_id),
                self.thread_revision(room_id, root_event_id),
            ),
        };
        marker.is_some_and(|marker| marker.revision == revision)
    }

    /// #1644: write an assistant-staged draft into an empty target at the
    /// successor of its stored revision and mark it. With #1905 `replace`, the
    /// same write replaces a target that still holds only the assistant's
    /// untouched draft. Returns the revision, or `None` when the target holds
    /// anything else or the revision space is exhausted; nothing changes then.
    pub fn stage_assistant_draft(
        &mut self,
        target: &ComposerTarget,
        document: ComposerDocument,
        client_name: String,
        replace: bool,
        reply_to_event_id: Option<String>,
    ) -> Option<ComposerDraftRevision> {
        if document.is_empty() {
            return None;
        }
        // #1905: a replacement is the one write into a non-empty target, and
        // only while it still holds an assistant's untouched draft.
        let writable =
            self.target_is_empty(target) || (replace && self.assistant_draft_is_untouched(target));
        if !writable {
            return None;
        }
        let current = match target {
            ComposerTarget::Main { room_id } => self.room_revision(room_id),
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => self.thread_revision(room_id, root_event_id),
        };
        let revision =
            ComposerDraftRevision::checked_successor(current, ComposerDraftRevision::ZERO).ok()?;
        let marker = AssistantDraftMarker {
            client_name,
            revision,
        };
        match target {
            ComposerTarget::Main { room_id } => {
                if !matches!(
                    self.apply_room_draft(room_id.clone(), document, revision),
                    Ok(true)
                ) {
                    return None;
                }
                self.room_assistant_markers.insert(room_id.clone(), marker);
            }
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => {
                if !matches!(
                    self.apply_thread_draft(
                        room_id.clone(),
                        root_event_id.clone(),
                        document,
                        revision
                    ),
                    Ok(true)
                ) {
                    return None;
                }
                self.thread_assistant_markers
                    .entry(room_id.clone())
                    .or_default()
                    .insert(root_event_id.clone(), marker);
            }
        }
        // #1906: the relation belongs to the content just written, so a
        // replacement that carries none drops the previous one.
        self.set_reply_target(target, reply_to_event_id);
        Some(revision)
    }

    /// #1644: drop the marker of `target` and nothing else. Returns whether a
    /// marker was removed.
    pub fn dismiss_assistant_marker(&mut self, target: &ComposerTarget) -> bool {
        let changed = match target {
            ComposerTarget::Main { room_id } => {
                self.room_assistant_markers.remove(room_id).is_some()
            }
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => self.remove_thread_assistant_marker(room_id, root_event_id),
        };
        if changed {
            self.mark_changed();
        }
        changed
    }

    fn remove_thread_assistant_marker(&mut self, room_id: &str, root_event_id: &str) -> bool {
        let Some(markers) = self.thread_assistant_markers.get_mut(room_id) else {
            return false;
        };
        let removed = markers.remove(root_event_id).is_some();
        if markers.is_empty() {
            self.thread_assistant_markers.remove(room_id);
        }
        removed
    }

    pub fn set_room_draft(&mut self, room_id: String, document: impl Into<ComposerDocument>) {
        let document = document.into();
        let Ok(revision) = ComposerDraftRevision::checked_successor(
            self.room_revision(&room_id),
            ComposerDraftRevision::ZERO,
        ) else {
            return;
        };
        let _ = self.apply_room_draft(room_id, document, revision);
    }

    /// #1906: the reply mode of `target`'s stored draft, as its composer shows
    /// it.
    pub fn reply_mode(&self, target: &ComposerTarget) -> ComposerMode {
        let reply_to_event_id = match target {
            ComposerTarget::Main { room_id } => self.room_reply_target(room_id),
            ComposerTarget::Thread {
                room_id,
                root_event_id,
            } => self.thread_reply_target(room_id, root_event_id),
        };
        match reply_to_event_id {
            Some(in_reply_to_event_id) => ComposerMode::Reply {
                in_reply_to_event_id: in_reply_to_event_id.to_owned(),
            },
            None => ComposerMode::Plain,
        }
    }

    pub fn room_revision(&self, room_id: &str) -> ComposerDraftRevision {
        self.room_revisions
            .get(room_id)
            .copied()
            .unwrap_or_default()
    }

    pub fn apply_room_draft(
        &mut self,
        room_id: String,
        document: impl Into<ComposerDocument>,
        revision: ComposerDraftRevision,
    ) -> Result<bool, ComposerDraftRevisionError> {
        let document = document.into();
        if revision <= self.room_revision(&room_id) {
            return Ok(false);
        }
        self.room_revisions.insert(room_id.clone(), revision);
        if document.is_empty() {
            self.rooms.remove(&room_id);
            self.room_assistant_markers.remove(&room_id);
            self.room_reply_targets.remove(&room_id);
            self.touch_quiescent_room(&room_id);
        } else {
            self.rooms.insert(room_id.clone(), document);
            self.remove_room_from_lru(&room_id);
        }
        self.mark_changed();
        Ok(true)
    }

    pub fn advance_room_revision(
        &mut self,
        room_id: &str,
        submitted_revision: ComposerDraftRevision,
    ) -> Result<ComposerDraftRevision, ComposerDraftRevisionError> {
        let current_revision = self.room_revision(room_id);
        let revision =
            ComposerDraftRevision::checked_successor(current_revision, submitted_revision)?;
        if current_revision <= submitted_revision {
            self.rooms.remove(room_id);
            self.room_assistant_markers.remove(room_id);
            self.room_reply_targets.remove(room_id);
            self.room_last_accepted_clear_revisions
                .insert(room_id.to_owned(), revision);
        }
        self.room_revisions.insert(room_id.to_owned(), revision);
        if self.rooms.contains_key(room_id) {
            self.remove_room_from_lru(room_id);
        } else {
            self.touch_quiescent_room(room_id);
        }
        self.mark_changed();
        Ok(revision)
    }

    /// #1130: settle a room's composer draft revision without clearing its
    /// content. A staged-attachment send settles the draft it never consumed, so
    /// text the user still has to send stays available while the revision,
    /// tombstones and LRU accounting stay exactly as an accepted send leaves
    /// them.
    pub fn settle_room_revision(
        &mut self,
        room_id: &str,
        submitted_revision: ComposerDraftRevision,
    ) -> Result<ComposerDraftRevision, ComposerDraftRevisionError> {
        let revision = ComposerDraftRevision::checked_successor(
            self.room_revision(room_id),
            submitted_revision,
        )?;
        self.room_revisions.insert(room_id.to_owned(), revision);
        if self.rooms.contains_key(room_id) {
            self.remove_room_from_lru(room_id);
        } else {
            self.touch_quiescent_room(room_id);
        }
        self.mark_changed();
        Ok(revision)
    }

    /// #1130: thread-target counterpart of [`Self::settle_room_revision`].
    pub fn settle_thread_revision(
        &mut self,
        room_id: &str,
        root_event_id: &str,
        submitted_revision: ComposerDraftRevision,
    ) -> Result<ComposerDraftRevision, ComposerDraftRevisionError> {
        let revision = ComposerDraftRevision::checked_successor(
            self.thread_revision(room_id, root_event_id),
            submitted_revision,
        )?;
        self.thread_revisions
            .entry(room_id.to_owned())
            .or_default()
            .insert(root_event_id.to_owned(), revision);
        if self
            .threads
            .get(room_id)
            .is_some_and(|threads| threads.contains_key(root_event_id))
        {
            self.remove_thread_from_lru(room_id, root_event_id);
        } else {
            self.touch_quiescent_thread(room_id, root_event_id);
        }
        self.mark_changed();
        Ok(revision)
    }

    pub fn clear_room_draft(&mut self, room_id: &str) {
        self.rooms.remove(room_id);
        self.room_assistant_markers.remove(room_id);
        self.room_reply_targets.remove(room_id);
        self.room_revisions.remove(room_id);
        self.room_last_accepted_clear_revisions.remove(room_id);
        self.remove_room_from_lru(room_id);
        self.mark_changed();
    }

    pub fn composer_for_thread(&self, room_id: &str, root_event_id: &str) -> ComposerState {
        let mut composer = ComposerState::default();
        if let Some(document) = self
            .threads
            .get(room_id)
            .and_then(|room_threads| room_threads.get(root_event_id))
        {
            composer.document = document.clone();
            composer.draft = document.plain_body();
        }
        composer.draft_revision = self.thread_revision(room_id, root_event_id);
        composer.last_accepted_clear_revision = self
            .thread_last_accepted_clear_revisions
            .get(room_id)
            .and_then(|room_threads| room_threads.get(root_event_id))
            .copied()
            .unwrap_or_default();
        composer.assistant_draft = self
            .thread_assistant_marker(room_id, root_event_id)
            .cloned();
        composer.mode = self.reply_mode(&ComposerTarget::Thread {
            room_id: room_id.to_owned(),
            root_event_id: root_event_id.to_owned(),
        });
        composer
    }

    pub fn set_thread_draft(
        &mut self,
        room_id: String,
        root_event_id: String,
        document: impl Into<ComposerDocument>,
    ) {
        let document = document.into();
        let Ok(revision) = ComposerDraftRevision::checked_successor(
            self.thread_revision(&room_id, &root_event_id),
            ComposerDraftRevision::ZERO,
        ) else {
            return;
        };
        let _ = self.apply_thread_draft(room_id, root_event_id, document, revision);
    }

    pub fn thread_revision(&self, room_id: &str, root_event_id: &str) -> ComposerDraftRevision {
        self.thread_revisions
            .get(room_id)
            .and_then(|room_threads| room_threads.get(root_event_id))
            .copied()
            .unwrap_or_default()
    }

    pub fn apply_thread_draft(
        &mut self,
        room_id: String,
        root_event_id: String,
        document: impl Into<ComposerDocument>,
        revision: ComposerDraftRevision,
    ) -> Result<bool, ComposerDraftRevisionError> {
        let document = document.into();
        if revision <= self.thread_revision(&room_id, &root_event_id) {
            return Ok(false);
        }
        self.thread_revisions
            .entry(room_id.clone())
            .or_default()
            .insert(root_event_id.clone(), revision);
        if document.is_empty() {
            self.remove_thread_content(&room_id, &root_event_id);
            self.touch_quiescent_thread(&room_id, &root_event_id);
        } else {
            self.threads
                .entry(room_id.clone())
                .or_default()
                .insert(root_event_id.clone(), document);
            self.remove_thread_from_lru(&room_id, &root_event_id);
        }
        self.mark_changed();
        Ok(true)
    }

    pub fn advance_thread_revision(
        &mut self,
        room_id: &str,
        root_event_id: &str,
        submitted_revision: ComposerDraftRevision,
    ) -> Result<ComposerDraftRevision, ComposerDraftRevisionError> {
        let current_revision = self.thread_revision(room_id, root_event_id);
        let revision =
            ComposerDraftRevision::checked_successor(current_revision, submitted_revision)?;
        if current_revision <= submitted_revision {
            self.remove_thread_content(room_id, root_event_id);
            self.thread_last_accepted_clear_revisions
                .entry(room_id.to_owned())
                .or_default()
                .insert(root_event_id.to_owned(), revision);
        }
        self.thread_revisions
            .entry(room_id.to_owned())
            .or_default()
            .insert(root_event_id.to_owned(), revision);
        if self
            .threads
            .get(room_id)
            .is_some_and(|threads| threads.contains_key(root_event_id))
        {
            self.remove_thread_from_lru(room_id, root_event_id);
        } else {
            self.touch_quiescent_thread(room_id, root_event_id);
        }
        self.mark_changed();
        Ok(revision)
    }

    pub fn clear_thread_draft(&mut self, room_id: &str, root_event_id: &str) {
        self.remove_thread_content(room_id, root_event_id);
        let should_remove_room = if let Some(room_threads) = self.thread_revisions.get_mut(room_id)
        {
            room_threads.remove(root_event_id);
            room_threads.is_empty()
        } else {
            false
        };
        if should_remove_room {
            self.thread_revisions.remove(room_id);
        }
        let should_remove_clear_room = if let Some(room_threads) =
            self.thread_last_accepted_clear_revisions.get_mut(room_id)
        {
            room_threads.remove(root_event_id);
            room_threads.is_empty()
        } else {
            false
        };
        if should_remove_clear_room {
            self.thread_last_accepted_clear_revisions.remove(room_id);
        }
        self.remove_thread_from_lru(room_id, root_event_id);
        self.mark_changed();
    }

    fn remove_thread_content(&mut self, room_id: &str, root_event_id: &str) {
        self.remove_thread_assistant_marker(room_id, root_event_id);
        self.remove_thread_reply_target(room_id, root_event_id);
        let should_remove_room = if let Some(room_threads) = self.threads.get_mut(room_id) {
            room_threads.remove(root_event_id);
            room_threads.is_empty()
        } else {
            false
        };
        if should_remove_room {
            self.threads.remove(room_id);
        }
    }

    pub fn reconcile_lifecycle(&mut self, protection: &ComposerDraftProtection) {
        let before_room_lru = self.quiescent_room_lru.clone();
        let before_thread_lru = self.quiescent_thread_lru.clone();
        let before_room_revisions = self.room_revisions.len();
        let before_thread_revisions = self.thread_revisions.len();
        let before_room_clear = self.room_last_accepted_clear_revisions.len();
        let before_thread_clear = self.thread_last_accepted_clear_revisions.len();
        self.quiescent_room_lru.retain(|room_id| {
            self.room_revisions.contains_key(room_id)
                && !self.rooms.contains_key(room_id)
                && !target_is_touch_protected(
                    protection,
                    &ComposerTarget::Main {
                        room_id: room_id.clone(),
                    },
                )
        });
        self.quiescent_thread_lru
            .retain(|(room_id, root_event_id)| {
                self.thread_revisions
                    .get(room_id)
                    .is_some_and(|revisions| revisions.contains_key(root_event_id))
                    && !self
                        .threads
                        .get(room_id)
                        .is_some_and(|threads| threads.contains_key(root_event_id))
                    && !target_is_touch_protected(
                        protection,
                        &ComposerTarget::Thread {
                            room_id: room_id.clone(),
                            root_event_id: root_event_id.clone(),
                        },
                    )
            });

        let missing_rooms = self
            .room_revisions
            .keys()
            .filter(|room_id| {
                !self.rooms.contains_key(*room_id)
                    && !self.quiescent_room_lru.contains(*room_id)
                    && !target_is_touch_protected(
                        protection,
                        &ComposerTarget::Main {
                            room_id: (*room_id).clone(),
                        },
                    )
            })
            .cloned()
            .collect::<Vec<_>>();
        self.quiescent_room_lru.extend(missing_rooms);

        let missing_threads = self
            .thread_revisions
            .iter()
            .flat_map(|(room_id, revisions)| {
                revisions
                    .keys()
                    .map(|root_event_id| (room_id.clone(), root_event_id.clone()))
            })
            .filter(|(room_id, root_event_id)| {
                !self
                    .threads
                    .get(room_id)
                    .is_some_and(|threads| threads.contains_key(root_event_id))
                    && !self
                        .quiescent_thread_lru
                        .contains(&(room_id.clone(), root_event_id.clone()))
                    && !target_is_touch_protected(
                        protection,
                        &ComposerTarget::Thread {
                            room_id: room_id.clone(),
                            root_event_id: root_event_id.clone(),
                        },
                    )
            })
            .collect::<Vec<_>>();
        self.quiescent_thread_lru.extend(missing_threads);

        while self
            .quiescent_room_lru
            .iter()
            .filter(|room_id| {
                !target_is_protected(
                    protection,
                    &ComposerTarget::Main {
                        room_id: (*room_id).clone(),
                    },
                )
            })
            .count()
            > MAX_LIVE_COMPOSER_ROOM_TOMBSTONES
        {
            let Some(index) = self.quiescent_room_lru.iter().position(|room_id| {
                !target_is_protected(
                    protection,
                    &ComposerTarget::Main {
                        room_id: room_id.clone(),
                    },
                )
            }) else {
                break;
            };
            let Some(room_id) = self.quiescent_room_lru.remove(index) else {
                break;
            };
            if !self.rooms.contains_key(&room_id) {
                self.room_revisions.remove(&room_id);
                self.room_last_accepted_clear_revisions.remove(&room_id);
            }
        }
        while self
            .quiescent_thread_lru
            .iter()
            .filter(|(room_id, root_event_id)| {
                !target_is_protected(
                    protection,
                    &ComposerTarget::Thread {
                        room_id: room_id.clone(),
                        root_event_id: root_event_id.clone(),
                    },
                )
            })
            .count()
            > MAX_LIVE_COMPOSER_THREAD_TOMBSTONES
        {
            let Some(index) =
                self.quiescent_thread_lru
                    .iter()
                    .position(|(room_id, root_event_id)| {
                        !target_is_protected(
                            protection,
                            &ComposerTarget::Thread {
                                room_id: room_id.clone(),
                                root_event_id: root_event_id.clone(),
                            },
                        )
                    })
            else {
                break;
            };
            let Some((room_id, root_event_id)) = self.quiescent_thread_lru.remove(index) else {
                break;
            };
            if !self
                .threads
                .get(&room_id)
                .is_some_and(|threads| threads.contains_key(&root_event_id))
            {
                remove_nested_entry(&mut self.thread_revisions, &room_id, &root_event_id);
                remove_nested_entry(
                    &mut self.thread_last_accepted_clear_revisions,
                    &room_id,
                    &root_event_id,
                );
            }
        }
        if self.quiescent_room_lru != before_room_lru
            || self.quiescent_thread_lru != before_thread_lru
            || self.room_revisions.len() != before_room_revisions
            || self.thread_revisions.len() != before_thread_revisions
            || self.room_last_accepted_clear_revisions.len() != before_room_clear
            || self.thread_last_accepted_clear_revisions.len() != before_thread_clear
        {
            self.mark_changed();
        }
    }

    pub fn quiescent_room_tombstone_count(&self) -> usize {
        self.room_revisions
            .keys()
            .filter(|room_id| !self.rooms.contains_key(*room_id))
            .count()
    }

    pub fn quiescent_thread_tombstone_count(&self) -> usize {
        self.thread_revisions
            .iter()
            .map(|(room_id, revisions)| {
                revisions
                    .keys()
                    .filter(|root_event_id| {
                        !self
                            .threads
                            .get(room_id)
                            .is_some_and(|threads| threads.contains_key(*root_event_id))
                    })
                    .count()
            })
            .sum()
    }

    fn touch_quiescent_room(&mut self, room_id: &str) {
        self.remove_room_from_lru(room_id);
        self.quiescent_room_lru.push_back(room_id.to_owned());
    }

    fn remove_room_from_lru(&mut self, room_id: &str) {
        self.quiescent_room_lru
            .retain(|candidate| candidate != room_id);
    }

    fn touch_quiescent_thread(&mut self, room_id: &str, root_event_id: &str) {
        self.remove_thread_from_lru(room_id, root_event_id);
        self.quiescent_thread_lru
            .push_back((room_id.to_owned(), root_event_id.to_owned()));
    }

    fn remove_thread_from_lru(&mut self, room_id: &str, root_event_id: &str) {
        self.quiescent_thread_lru
            .retain(|candidate| candidate != &(room_id.to_owned(), root_event_id.to_owned()));
    }

    pub fn retain_rooms(&mut self, room_ids: &BTreeSet<String>) {
        let before = (
            self.rooms.len(),
            self.threads.len(),
            self.room_revisions.len(),
            self.thread_revisions.len(),
            self.room_last_accepted_clear_revisions.len(),
            self.thread_last_accepted_clear_revisions.len(),
            self.quiescent_room_lru.len(),
            self.quiescent_thread_lru.len(),
            self.room_assistant_markers.len(),
            self.thread_assistant_markers.len(),
            self.room_reply_targets.len(),
            self.thread_reply_targets.len(),
        );
        self.rooms.retain(|room_id, _| room_ids.contains(room_id));
        self.threads
            .retain(|room_id, room_threads| room_ids.contains(room_id) && !room_threads.is_empty());
        self.room_revisions
            .retain(|room_id, _| room_ids.contains(room_id));
        self.thread_revisions
            .retain(|room_id, revisions| room_ids.contains(room_id) && !revisions.is_empty());
        self.room_last_accepted_clear_revisions
            .retain(|room_id, _| room_ids.contains(room_id));
        self.thread_last_accepted_clear_revisions
            .retain(|room_id, revisions| room_ids.contains(room_id) && !revisions.is_empty());
        self.quiescent_room_lru
            .retain(|room_id| room_ids.contains(room_id));
        self.quiescent_thread_lru
            .retain(|(room_id, _)| room_ids.contains(room_id));
        self.room_assistant_markers
            .retain(|room_id, _| room_ids.contains(room_id));
        self.thread_assistant_markers
            .retain(|room_id, markers| room_ids.contains(room_id) && !markers.is_empty());
        self.room_reply_targets
            .retain(|room_id, _| room_ids.contains(room_id));
        self.thread_reply_targets
            .retain(|room_id, targets| room_ids.contains(room_id) && !targets.is_empty());
        let after = (
            self.rooms.len(),
            self.threads.len(),
            self.room_revisions.len(),
            self.thread_revisions.len(),
            self.room_last_accepted_clear_revisions.len(),
            self.thread_last_accepted_clear_revisions.len(),
            self.quiescent_room_lru.len(),
            self.quiescent_thread_lru.len(),
            self.room_assistant_markers.len(),
            self.thread_assistant_markers.len(),
            self.room_reply_targets.len(),
            self.thread_reply_targets.len(),
        );
        if after != before {
            self.mark_changed();
        }
    }

    pub fn persisted_projection(
        &self,
        protection: &ComposerDraftProtection,
    ) -> ComposerDraftPersistenceProjection {
        let touch_protected_targets = protection
            .active
            .iter()
            .chain(&protection.leased)
            .cloned()
            .collect::<BTreeSet<_>>();
        let protected_rooms = touch_protected_targets
            .iter()
            .filter_map(|target| match target {
                ComposerTarget::Main { room_id } => Some(room_id.clone()),
                ComposerTarget::Thread { .. } => None,
            })
            .collect::<BTreeSet<_>>();
        let protected_threads = touch_protected_targets
            .iter()
            .filter_map(|target| match target {
                ComposerTarget::Main { .. } => None,
                ComposerTarget::Thread {
                    room_id,
                    root_event_id,
                } => Some((room_id.clone(), root_event_id.clone())),
            })
            .collect::<BTreeSet<_>>();
        let store_pending_rooms = protection
            .store_pending
            .iter()
            .filter_map(|target| match target {
                ComposerTarget::Main { room_id } => Some(room_id.clone()),
                ComposerTarget::Thread { .. } => None,
            })
            .collect::<BTreeSet<_>>();
        let store_pending_threads = protection
            .store_pending
            .iter()
            .filter_map(|target| match target {
                ComposerTarget::Main { .. } => None,
                ComposerTarget::Thread {
                    room_id,
                    root_event_id,
                } => Some((room_id.clone(), root_event_id.clone())),
            })
            .collect::<BTreeSet<_>>();

        let all_room_ids = self
            .rooms
            .keys()
            .chain(self.room_revisions.keys())
            .chain(self.room_last_accepted_clear_revisions.keys())
            .cloned()
            .chain(protected_rooms.iter().cloned())
            .chain(store_pending_rooms.iter().cloned())
            .collect::<BTreeSet<_>>();
        let room_entry = |room_id: &str| ComposerDraftPersistenceEntry {
            content: self
                .rooms
                .get(room_id)
                .filter(|content| !content.is_empty())
                .map(|content| {
                    content.truncated_to_plain_bytes(MAX_PERSISTED_COMPOSER_DRAFT_BYTES)
                }),
            revision: self.room_revision(room_id),
            last_accepted_clear_revision: self
                .room_last_accepted_clear_revisions
                .get(room_id)
                .copied()
                .unwrap_or_default(),
            assistant: self.room_assistant_marker(room_id).cloned(),
            reply_to_event_id: self.room_reply_target(room_id).map(str::to_owned),
        };
        let room_has_content = |room_id: &str| {
            self.rooms
                .get(room_id)
                .is_some_and(|content| !content.is_empty())
        };
        let mut quiescent_room_order = Vec::new();
        let mut seen_rooms = BTreeSet::new();
        for room_id in &self.quiescent_room_lru {
            if all_room_ids.contains(room_id)
                && !room_has_content(room_id)
                && !protected_rooms.contains(room_id)
                && seen_rooms.insert(room_id.clone())
            {
                quiescent_room_order.push(room_id.clone());
            }
        }
        for room_id in &all_room_ids {
            if !room_has_content(room_id)
                && !protected_rooms.contains(room_id)
                && seen_rooms.insert(room_id.clone())
            {
                quiescent_room_order.push(room_id.clone());
            }
        }
        retain_newest_eligible(
            &mut quiescent_room_order,
            MAX_PERSISTED_COMPOSER_DRAFT_ROOM_COUNT,
            |room_id| store_pending_rooms.contains(room_id),
        );
        let protected_empty_rooms = protected_rooms
            .iter()
            .filter(|room_id| !room_has_content(room_id))
            .cloned()
            .collect::<Vec<_>>();
        let retained_rooms = self
            .rooms
            .iter()
            .filter(|&(_room_id, content)| !content.is_empty())
            .map(|(room_id, _content)| room_id.clone())
            .chain(quiescent_room_order.iter().cloned())
            .chain(protected_empty_rooms.iter().cloned())
            .collect::<BTreeSet<_>>();
        let rooms = retained_rooms
            .into_iter()
            .map(|room_id| {
                let entry = room_entry(&room_id);
                (room_id, entry)
            })
            .collect();

        let all_thread_targets = self
            .threads
            .iter()
            .flat_map(|(room_id, threads)| {
                threads
                    .keys()
                    .map(|root_event_id| (room_id.clone(), root_event_id.clone()))
            })
            .chain(
                self.thread_revisions
                    .iter()
                    .flat_map(|(room_id, revisions)| {
                        revisions
                            .keys()
                            .map(|root_event_id| (room_id.clone(), root_event_id.clone()))
                    }),
            )
            .chain(self.thread_last_accepted_clear_revisions.iter().flat_map(
                |(room_id, revisions)| {
                    revisions
                        .keys()
                        .map(|root_event_id| (room_id.clone(), root_event_id.clone()))
                },
            ))
            .chain(protected_threads.iter().cloned())
            .chain(store_pending_threads.iter().cloned())
            .collect::<BTreeSet<_>>();
        let thread_has_content = |room_id: &str, root_event_id: &str| {
            self.threads
                .get(room_id)
                .and_then(|threads| threads.get(root_event_id))
                .is_some_and(|content| !content.is_empty())
        };
        let thread_entry = |room_id: &str, root_event_id: &str| ComposerDraftPersistenceEntry {
            content: self
                .threads
                .get(room_id)
                .and_then(|threads| threads.get(root_event_id))
                .filter(|content| !content.is_empty())
                .map(|content| {
                    content.truncated_to_plain_bytes(MAX_PERSISTED_COMPOSER_DRAFT_BYTES)
                }),
            revision: self.thread_revision(room_id, root_event_id),
            last_accepted_clear_revision: self
                .thread_last_accepted_clear_revisions
                .get(room_id)
                .and_then(|threads| threads.get(root_event_id))
                .copied()
                .unwrap_or_default(),
            assistant: self
                .thread_assistant_marker(room_id, root_event_id)
                .cloned(),
            reply_to_event_id: self
                .thread_reply_target(room_id, root_event_id)
                .map(str::to_owned),
        };
        let mut quiescent_thread_order = Vec::new();
        let mut seen_threads = BTreeSet::new();
        for target @ (room_id, root_event_id) in &self.quiescent_thread_lru {
            if all_thread_targets.contains(target)
                && !thread_has_content(room_id, root_event_id)
                && !protected_threads.contains(target)
                && seen_threads.insert(target.clone())
            {
                quiescent_thread_order.push(target.clone());
            }
        }
        for target @ (room_id, root_event_id) in &all_thread_targets {
            if !thread_has_content(room_id, root_event_id)
                && !protected_threads.contains(target)
                && seen_threads.insert(target.clone())
            {
                quiescent_thread_order.push(target.clone());
            }
        }
        retain_newest_eligible(
            &mut quiescent_thread_order,
            MAX_PERSISTED_COMPOSER_DRAFT_THREAD_COUNT,
            |target| store_pending_threads.contains(target),
        );
        let protected_empty_threads = protected_threads
            .iter()
            .filter(|(room_id, root_event_id)| !thread_has_content(room_id, root_event_id))
            .cloned()
            .collect::<Vec<_>>();
        let retained_threads = self
            .threads
            .iter()
            .flat_map(|(room_id, threads)| {
                threads
                    .iter()
                    .filter(|(_, content)| !content.is_empty())
                    .map(|(root_event_id, _)| (room_id.clone(), root_event_id.clone()))
            })
            .chain(quiescent_thread_order.iter().cloned())
            .chain(protected_empty_threads.iter().cloned())
            .collect::<BTreeSet<_>>();
        let mut threads = BTreeMap::<String, BTreeMap<String, _>>::new();
        for (room_id, root_event_id) in retained_threads {
            threads.entry(room_id.clone()).or_default().insert(
                root_event_id.clone(),
                thread_entry(&room_id, &root_event_id),
            );
        }

        ComposerDraftPersistenceProjection {
            rooms,
            threads,
            quiescent_room_order,
            quiescent_thread_order,
            protected_empty_rooms,
            protected_empty_threads,
        }
    }

    pub fn from_persisted_projection(
        mut projection: ComposerDraftPersistenceProjection,
    ) -> Result<Self, ComposerDraftPersistenceImportError> {
        validate_persisted_projection(&projection)?;

        projection.protected_empty_rooms.sort();
        projection.protected_empty_threads.sort();
        projection
            .quiescent_room_order
            .extend(projection.protected_empty_rooms);
        projection
            .quiescent_thread_order
            .extend(projection.protected_empty_threads);
        retain_newest(
            &mut projection.quiescent_room_order,
            MAX_PERSISTED_COMPOSER_DRAFT_ROOM_COUNT,
        );
        retain_newest(
            &mut projection.quiescent_thread_order,
            MAX_PERSISTED_COMPOSER_DRAFT_THREAD_COUNT,
        );
        let retained_empty_rooms = projection
            .quiescent_room_order
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let retained_empty_threads = projection
            .quiescent_thread_order
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();

        let mut drafts = Self::default();
        for (room_id, entry) in projection.rooms {
            if let Some(content) = entry.content {
                drafts.rooms.insert(
                    room_id.clone(),
                    content.truncated_to_plain_bytes(MAX_PERSISTED_COMPOSER_DRAFT_BYTES),
                );
                if let Some(marker) = entry.assistant {
                    drafts
                        .room_assistant_markers
                        .insert(room_id.clone(), marker);
                }
                if let Some(reply_to_event_id) = entry.reply_to_event_id {
                    drafts
                        .room_reply_targets
                        .insert(room_id.clone(), reply_to_event_id);
                }
            } else if !retained_empty_rooms.contains(&room_id) {
                continue;
            }
            drafts
                .room_revisions
                .insert(room_id.clone(), entry.revision);
            if !entry.last_accepted_clear_revision.is_zero() {
                drafts
                    .room_last_accepted_clear_revisions
                    .insert(room_id, entry.last_accepted_clear_revision);
            }
        }
        for (room_id, room_threads) in projection.threads {
            for (root_event_id, entry) in room_threads {
                let target = (room_id.clone(), root_event_id.clone());
                if let Some(content) = entry.content {
                    drafts.threads.entry(room_id.clone()).or_default().insert(
                        root_event_id.clone(),
                        content.truncated_to_plain_bytes(MAX_PERSISTED_COMPOSER_DRAFT_BYTES),
                    );
                    if let Some(marker) = entry.assistant {
                        drafts
                            .thread_assistant_markers
                            .entry(room_id.clone())
                            .or_default()
                            .insert(root_event_id.clone(), marker);
                    }
                    if let Some(reply_to_event_id) = entry.reply_to_event_id {
                        drafts
                            .thread_reply_targets
                            .entry(room_id.clone())
                            .or_default()
                            .insert(root_event_id.clone(), reply_to_event_id);
                    }
                } else if !retained_empty_threads.contains(&target) {
                    continue;
                }
                drafts
                    .thread_revisions
                    .entry(room_id.clone())
                    .or_default()
                    .insert(root_event_id.clone(), entry.revision);
                if !entry.last_accepted_clear_revision.is_zero() {
                    drafts
                        .thread_last_accepted_clear_revisions
                        .entry(room_id.clone())
                        .or_default()
                        .insert(root_event_id, entry.last_accepted_clear_revision);
                }
            }
        }
        drafts.quiescent_room_lru = projection.quiescent_room_order.into();
        drafts.quiescent_thread_lru = projection.quiescent_thread_order.into();
        Ok(drafts)
    }
}

fn retain_newest<T>(items: &mut Vec<T>, maximum: usize) {
    if items.len() > maximum {
        items.drain(..items.len() - maximum);
    }
}

fn retain_newest_eligible<T>(
    items: &mut Vec<T>,
    maximum: usize,
    is_protected: impl Fn(&T) -> bool,
) {
    while items.iter().filter(|item| !is_protected(item)).count() > maximum {
        let Some(index) = items.iter().position(|item| !is_protected(item)) else {
            break;
        };
        items.remove(index);
    }
}

fn validate_persisted_projection(
    projection: &ComposerDraftPersistenceProjection,
) -> Result<(), ComposerDraftPersistenceImportError> {
    let invalid = || ComposerDraftPersistenceImportError::InvalidProjection;
    let empty_rooms = projection
        .rooms
        .iter()
        .filter_map(|(room_id, entry)| {
            if entry.last_accepted_clear_revision > entry.revision
                || entry
                    .content
                    .as_ref()
                    .is_some_and(ComposerDocument::is_empty)
            {
                return None;
            }
            entry.content.is_none().then(|| room_id.clone())
        })
        .collect::<BTreeSet<_>>();
    if projection.rooms.values().any(|entry| {
        entry.last_accepted_clear_revision > entry.revision
            || entry
                .content
                .as_ref()
                .is_some_and(ComposerDocument::is_empty)
            || (entry.content.is_none() && entry.reply_to_event_id.is_some())
    }) {
        return Err(invalid());
    }
    let quiescent_rooms = projection
        .quiescent_room_order
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let protected_rooms = projection
        .protected_empty_rooms
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if quiescent_rooms.len() != projection.quiescent_room_order.len()
        || protected_rooms.len() != projection.protected_empty_rooms.len()
        || !quiescent_rooms.is_disjoint(&protected_rooms)
        || quiescent_rooms
            .union(&protected_rooms)
            .cloned()
            .collect::<BTreeSet<_>>()
            != empty_rooms
    {
        return Err(invalid());
    }

    let mut empty_threads = BTreeSet::new();
    for (room_id, room_threads) in &projection.threads {
        if room_threads.is_empty() {
            return Err(invalid());
        }
        for (root_event_id, entry) in room_threads {
            if entry.last_accepted_clear_revision > entry.revision
                || entry
                    .content
                    .as_ref()
                    .is_some_and(ComposerDocument::is_empty)
                || (entry.content.is_none() && entry.reply_to_event_id.is_some())
            {
                return Err(invalid());
            }
            if entry.content.is_none() {
                empty_threads.insert((room_id.clone(), root_event_id.clone()));
            }
        }
    }
    let quiescent_threads = projection
        .quiescent_thread_order
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let protected_threads = projection
        .protected_empty_threads
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if quiescent_threads.len() != projection.quiescent_thread_order.len()
        || protected_threads.len() != projection.protected_empty_threads.len()
        || !quiescent_threads.is_disjoint(&protected_threads)
        || quiescent_threads
            .union(&protected_threads)
            .cloned()
            .collect::<BTreeSet<_>>()
            != empty_threads
    {
        return Err(invalid());
    }
    Ok(())
}

fn target_is_protected(protection: &ComposerDraftProtection, target: &ComposerTarget) -> bool {
    target_is_touch_protected(protection, target) || protection.store_pending.contains(target)
}

fn target_is_touch_protected(
    protection: &ComposerDraftProtection,
    target: &ComposerTarget,
) -> bool {
    protection.active.contains(target) || protection.leased.contains(target)
}

fn remove_nested_entry<T>(
    values: &mut std::collections::BTreeMap<String, std::collections::BTreeMap<String, T>>,
    room_id: &str,
    root_event_id: &str,
) {
    let remove_room = if let Some(room_values) = values.get_mut(room_id) {
        room_values.remove(root_event_id);
        room_values.is_empty()
    } else {
        false
    };
    if remove_room {
        values.remove(room_id);
    }
}

impl fmt::Debug for ComposerDraftStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let thread_count: usize = self
            .threads
            .values()
            .map(std::collections::BTreeMap::len)
            .sum();
        formatter
            .debug_struct("ComposerDraftStore")
            .field("rooms", &format_args!("{} room draft(s)", self.rooms.len()))
            .field("threads", &format_args!("{thread_count} thread draft(s)"))
            .finish()
    }
}

#[derive(Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ComposerState {
    #[serde(default)]
    pub accepted_submission_ids: VecDeque<SubmissionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_submission_id: Option<SubmissionId>,
    pub pending_transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_send_kind: Option<PendingComposerSendKind>,
    #[serde(default)]
    pub draft_revision: ComposerDraftRevision,
    #[serde(default)]
    pub last_accepted_clear_revision: ComposerDraftRevision,
    pub draft: String,
    #[serde(default)]
    pub document: ComposerDocument,
    pub mode: ComposerMode,
    /// #1644: set while the hydrated draft is one an assistant staged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_draft: Option<AssistantDraftMarker>,
}

// #1985: the draft and its document are the reader's own text.
impl fmt::Debug for ComposerState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ComposerState")
            .field(
                "accepted_submission_count",
                &self.accepted_submission_ids.len(),
            )
            .field(
                "pending_submission",
                &self
                    .pending_submission_id
                    .as_ref()
                    .map(|_| "SubmissionId(..)"),
            )
            .field(
                "pending_transaction",
                &self
                    .pending_transaction_id
                    .as_ref()
                    .map(|_| "TransactionId(..)"),
            )
            .field(
                "pending_send_kind",
                &self.pending_send_kind.as_ref().map(send_kind_name),
            )
            .field("draft_revision", &self.draft_revision)
            .field(
                "last_accepted_clear_revision",
                &self.last_accepted_clear_revision,
            )
            .field("draft_len", &self.draft.chars().count())
            .field("document", &self.document)
            .field("mode", &composer_mode_name(&self.mode))
            .field(
                "assistant_draft",
                &self.assistant_draft.as_ref().map(|_| "AssistantDraft(..)"),
            )
            .finish()
    }
}

pub(crate) const MAX_ACCEPTED_SUBMISSION_TOMBSTONES: usize = 128;

impl ComposerState {
    pub(crate) fn remember_accepted_submission(&mut self, submission_id: SubmissionId) {
        while self.accepted_submission_ids.len() >= MAX_ACCEPTED_SUBMISSION_TOMBSTONES {
            self.accepted_submission_ids.pop_front();
        }
        self.accepted_submission_ids.push_back(submission_id);
    }
}

// #1985: `Reply` carries the event being replied to.
fn send_kind_name(kind: &PendingComposerSendKind) -> &'static str {
    match kind {
        PendingComposerSendKind::Plain => "Plain",
        PendingComposerSendKind::Reply { .. } => "Reply",
    }
}

fn composer_mode_name(mode: &ComposerMode) -> &'static str {
    match mode {
        ComposerMode::Plain => "Plain",
        ComposerMode::Reply { .. } => "Reply",
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PendingComposerSendKind {
    Plain,
    Reply { in_reply_to_event_id: String },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum ComposerMode {
    #[default]
    Plain,
    Reply {
        in_reply_to_event_id: String,
    },
}

#[cfg(test)]
mod staged_upload_tests {
    use super::*;

    fn item(preparation: StagedUploadPreparation) -> StagedUploadItem {
        StagedUploadItem {
            staged_id: "s1".to_owned(),
            room_id: "!room:example.test".to_owned(),
            position: 0,
            filename: "fixture.png".to_owned(),
            mime_type: "image/png".to_owned(),
            byte_count: 10,
            kind: StagedUploadKind::File,
            caption: None,
            compression_choice: StagedUploadCompressionChoice::NotApplicable,
            preparation,
        }
    }

    fn ready(pending: Option<StagedUploadOutputSelection>) -> StagedUploadPreparation {
        StagedUploadPreparation::Ready {
            variants: Vec::new(),
            selected: StagedUploadOutputSelection {
                resize: StagedUploadResizeChoice::Original,
                format: StagedUploadFormatChoice::Keep,
            },
            pending,
            generation: 0,
        }
    }

    #[test]
    fn staged_uploads_are_sendable_requires_ready_without_pending() {
        assert!(staged_uploads_are_sendable(&[item(ready(None))]));
        assert!(!staged_uploads_are_sendable(&[item(ready(Some(
            StagedUploadOutputSelection {
                resize: StagedUploadResizeChoice::Half,
                format: StagedUploadFormatChoice::Keep,
            }
        )))]));
        assert!(!staged_uploads_are_sendable(&[item(
            StagedUploadPreparation::Preparing
        )]));
        assert!(!staged_uploads_are_sendable(&[item(
            StagedUploadPreparation::Failed {
                failure_kind: MediaPreparationFailureKind::Empty,
                can_use_original: false,
            }
        )]));
        // One non-sendable item blocks the whole list.
        assert!(!staged_uploads_are_sendable(&[
            item(ready(None)),
            item(StagedUploadPreparation::Preparing)
        ]));
    }

    #[test]
    fn empty_staging_list_is_vacuously_sendable() {
        assert!(staged_uploads_are_sendable(&[]));
    }
}
