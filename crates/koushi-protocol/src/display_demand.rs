//! #2545 stage 4: the wire DTOs of the typed display demand operation.
//!
//! Names follow the stage-3 ledger types in
//! `koushi-core/src/display_demand.rs` (`DisplayPurpose`, `SlotKey`,
//! `DemandEntry`, `ReplaceAck`, `DemandError`). The renderer opens one view per
//! pane and `TimelineKey` ([`OpenDisplayView`]), sends complete replacement
//! sets ([`ReplaceDisplayDemand`]), renews the view when it has not replaced
//! for a while ([`RenewDisplayView`]) and closes it ([`CloseDisplayView`]). A
//! viewer or save opens its own handle ([`OpenMediaHandle`]) and closes it
//! ([`CloseMediaHandle`]). Identifiers and revisions travel as canonical
//! decimal strings, so all 64 bits survive a JavaScript host. The renderer
//! never sends scroll coordinates, DOM nodes, raw bytes or private paths.
//!
//! The contract is `docs/architecture/state-machine.md`, "Display media demand
//! and release (#2545)".

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::TimelineKey;

macro_rules! decimal_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        pub struct $name(#[serde(with = "crate::u64_decimal_string")] pub u64);
    };
}

decimal_id!(
    /// One renderer connection (a WebView load). A new connection retires every
    /// view of the previous one on the same account.
    DisplayRendererConnectionId
);
decimal_id!(
    /// A renderer pane; at most one live view per pane and `TimelineKey`.
    DisplayPaneId
);
decimal_id!(
    /// A Core-issued view instance. Never reused.
    DisplayViewId
);
decimal_id!(
    /// The renderer's attachment ID for one continuous interval of demand.
    DisplayAttachmentId
);
decimal_id!(
    /// A viewer or save handle. Never reused.
    MediaHandleId
);

/// What the renderer displays a source as. Core picks the rendition.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisplayPurpose {
    InlineMedia,
    QuoteThumbnail,
    Avatar,
    LinkPreview,
    ReceiptImage,
    FilePreview,
    ProviderGif,
    ImagePackEmoji,
    GalleryPreview,
}

/// Which UI surface owns a display view on a pane and `TimelineKey`.
/// Gallery and timeline views coexist on the same pane and room without
/// weakening the one-view-per-surface rule or bypassing the 8-view cap (#2605).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisplaySurface {
    #[default]
    Timeline,
    Gallery,
}

/// Stable identity of one display slot: the row identity plus a slot name
/// within the row, never a list offset.
#[derive(Clone, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct SlotKey {
    pub row: String,
    pub slot: String,
}

/// One entry of a replacement set, in the renderer's viewport order.
#[derive(Clone, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct DemandEntry {
    pub slot: SlotKey,
    pub attachment: DisplayAttachmentId,
    /// The event carrying the displayed media.
    pub source_event_id: String,
    /// The media source revision Core projected for that event.
    #[serde(with = "crate::u64_decimal_string")]
    pub source_revision: u64,
    pub purpose: DisplayPurpose,
}

/// Open a view for one pane, surface and exact timeline, under the actor and
/// timeline generations of the projection the renderer holds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OpenDisplayView {
    pub connection: DisplayRendererConnectionId,
    pub pane: DisplayPaneId,
    #[serde(default)]
    pub surface: DisplaySurface,
    pub timeline: TimelineKey,
    #[serde(with = "crate::u64_decimal_string")]
    pub actor_generation: u64,
    #[serde(with = "crate::u64_decimal_string")]
    pub timeline_generation: u64,
}

/// Install a complete demand set for `view`.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplaceDisplayDemand {
    pub view: DisplayViewId,
    #[serde(with = "crate::u64_decimal_string")]
    pub actor_generation: u64,
    #[serde(with = "crate::u64_decimal_string")]
    pub timeline_generation: u64,
    #[serde(with = "crate::u64_decimal_string")]
    pub revision: u64,
    pub entries: Vec<DemandEntry>,
}

/// Renew a view without changing its set.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenewDisplayView {
    pub view: DisplayViewId,
}

/// Close a view. A late or repeated close is a no-op.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloseDisplayView {
    pub view: DisplayViewId,
}

/// Where a handle is opened from.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum MediaHandleOrigin {
    /// From a visible row's slot (Core demand rule 2): carried on the view's
    /// serialized channel, before any later replacement.
    Row {
        view: DisplayViewId,
        slot: SlotKey,
        attachment: DisplayAttachmentId,
    },
    /// An explicit open that is not from a row (gallery, composer quote).
    Explicit,
}

/// Open a viewer handle on one source version.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct OpenMediaHandle {
    pub origin: MediaHandleOrigin,
    pub source_event_id: String,
    #[serde(with = "crate::u64_decimal_string")]
    pub source_revision: u64,
}

/// Close a viewer or save handle. A late or repeated close is a no-op.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CloseMediaHandle {
    pub handle: MediaHandleId,
}

/// Why a source did not validate against Core's projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DisplaySourceValidity {
    Valid,
    Redacted,
    Replaced,
    Unauthorized,
    Unknown,
}

/// Why an entry of an accepted set holds no grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum EntryRefusal {
    Invalid { validity: DisplaySourceValidity },
    DuplicateSlot,
}

/// One refused entry of an acknowledged set.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct RefusedSlot {
    pub slot: SlotKey,
    pub refusal: EntryRefusal,
}

/// Core installed the set: acknowledgement means installed, not admitted.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplaceAck {
    pub view: DisplayViewId,
    #[serde(with = "crate::u64_decimal_string")]
    pub revision: u64,
    /// An identical replay of the accepted revision.
    pub replayed: bool,
    pub refused: Vec<RefusedSlot>,
}

/// A typed refusal of a view operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DemandError {
    /// `TIMELINE_DEMAND_VIEWS_MAX` live views on this connection.
    ViewCapacity,
    /// The pane already has a live view of this `TimelineKey`.
    PaneViewExists,
    /// The view was closed, expired or retired (or opened from a renderer
    /// connection that is no longer current); its token never revives.
    ViewRetired,
    UnknownView,
    /// The request names generations other than the view's.
    StaleGeneration,
    /// Older than the accepted revision.
    StaleRevision,
    /// Same revision as the accepted one with a different payload.
    ConflictingRevision,
    /// More than `TIMELINE_DEMAND_SET_ENTRIES_MAX` entries; Core installed the
    /// empty set at this revision.
    DemandSetTooLarge,
    /// The account session was logged out.
    SessionRetired,
}

/// The answer to [`OpenMediaHandle`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum OpenMediaHandleOutcome {
    Handle {
        handle: MediaHandleId,
        /// The handle took its own pin on the displayed preview entry.
        preview_pinned: bool,
    },
    /// No handle was created.
    Unavailable { validity: DisplaySourceValidity },
}

/// The answer to a view operation: accepted with its value, or refused with
/// a typed [`DemandError`] the renderer acts on (renderer rule 7: an expired,
/// retired or unknown view is reopened silently with a full set).
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum DisplayDemandReply<T> {
    Accepted { value: T },
    Refused { error: DemandError },
}

impl<T> From<Result<T, DemandError>> for DisplayDemandReply<T> {
    fn from(result: Result<T, DemandError>) -> Self {
        match result {
            Ok(value) => Self::Accepted { value },
            Err(error) => Self::Refused { error },
        }
    }
}

impl fmt::Debug for SlotKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SlotKey")
            .field("row", &"RowId(..)")
            .field("slot", &self.slot)
            .finish()
    }
}

impl fmt::Debug for DemandEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DemandEntry")
            .field("slot", &self.slot)
            .field("attachment", &self.attachment)
            .field("source_event_id", &"EventId(..)")
            .field("source_revision", &self.source_revision)
            .field("purpose", &self.purpose)
            .finish()
    }
}

impl fmt::Debug for ReplaceDisplayDemand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplaceDisplayDemand")
            .field("view", &self.view)
            .field("actor_generation", &self.actor_generation)
            .field("timeline_generation", &self.timeline_generation)
            .field("revision", &self.revision)
            .field("entries", &self.entries)
            .finish()
    }
}

impl fmt::Debug for MediaHandleOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Row {
                view,
                slot,
                attachment,
            } => formatter
                .debug_struct("Row")
                .field("view", view)
                .field("slot", slot)
                .field("attachment", attachment)
                .finish(),
            Self::Explicit => formatter.write_str("Explicit"),
        }
    }
}

impl fmt::Debug for OpenMediaHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenMediaHandle")
            .field("origin", &self.origin)
            .field("source_event_id", &"EventId(..)")
            .field("source_revision", &self.source_revision)
            .finish()
    }
}

impl fmt::Debug for RefusedSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RefusedSlot")
            .field("slot", &self.slot)
            .field("refusal", &self.refusal)
            .finish()
    }
}

impl fmt::Debug for ReplaceAck {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReplaceAck")
            .field("view", &self.view)
            .field("revision", &self.revision)
            .field("replayed", &self.replayed)
            .field("refused", &self.refused)
            .finish()
    }
}

impl<T: fmt::Debug> fmt::Debug for DisplayDemandReply<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Accepted { value } => formatter
                .debug_struct("Accepted")
                .field("value", value)
                .finish(),
            Self::Refused { error } => formatter
                .debug_struct("Refused")
                .field("error", error)
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_and_revisions_are_lossless_decimal_strings() {
        let entry = DemandEntry {
            slot: SlotKey {
                row: "$row".to_owned(),
                slot: "quote".to_owned(),
            },
            attachment: DisplayAttachmentId(u64::MAX),
            source_event_id: "$quoted".to_owned(),
            source_revision: u64::MAX - 1,
            purpose: DisplayPurpose::QuoteThumbnail,
        };
        let wire = serde_json::to_value(&entry).unwrap();
        assert_eq!(wire["attachment"], serde_json::json!(u64::MAX.to_string()));
        assert_eq!(wire["purpose"], serde_json::json!("quoteThumbnail"));
        assert_eq!(serde_json::from_value::<DemandEntry>(wire).unwrap(), entry);
    }

    #[test]
    fn wire_dto_debug_redacts_row_and_event_identities() {
        let row = "$row-secret:example.invalid";
        let source = "$source-secret:example.invalid";
        let slot = SlotKey {
            row: row.to_owned(),
            slot: "quote".to_owned(),
        };
        let entry = DemandEntry {
            slot: slot.clone(),
            attachment: DisplayAttachmentId(7),
            source_event_id: source.to_owned(),
            source_revision: 9,
            purpose: DisplayPurpose::QuoteThumbnail,
        };
        let replace = ReplaceDisplayDemand {
            view: DisplayViewId(5),
            actor_generation: 3,
            timeline_generation: 4,
            revision: 6,
            entries: vec![entry],
        };
        let handle = OpenMediaHandle {
            origin: MediaHandleOrigin::Row {
                view: DisplayViewId(5),
                slot: slot.clone(),
                attachment: DisplayAttachmentId(7),
            },
            source_event_id: source.to_owned(),
            source_revision: 8,
        };
        let slot_debug = format!("{slot:?}");
        let refused = RefusedSlot {
            slot,
            refusal: EntryRefusal::DuplicateSlot,
        };
        let ack = ReplaceAck {
            view: DisplayViewId(5),
            revision: 6,
            replayed: false,
            refused: vec![refused],
        };
        let reply = DisplayDemandReply::Accepted { value: ack.clone() };

        let debug = [
            slot_debug,
            format!("{:?}", replace.entries[0]),
            format!("{replace:?}"),
            format!("{:?}", handle.origin),
            format!("{handle:?}"),
            format!("{:?}", ack.refused[0]),
            format!("{ack:?}"),
            format!("{reply:?}"),
        ];
        for text in &debug {
            assert!(!text.contains(row), "{text}");
            assert!(!text.contains(source), "{text}");
            for marker in ['$', '!', '@'] {
                assert!(!text.contains(marker), "{text}");
            }
        }
        assert_eq!(debug[0], "SlotKey { row: \"RowId(..)\", slot: \"quote\" }");
        for entry in [&debug[1], &debug[2], &debug[4]] {
            assert!(entry.contains("RowId(..)"), "{entry}");
            assert!(entry.contains("EventId(..)"), "{entry}");
        }
        assert!(debug[3].contains("RowId(..)"), "{}", debug[3]);
        assert!(debug[5].contains("RowId(..)"), "{}", debug[5]);
        assert!(debug[6].contains("RowId(..)"), "{}", debug[6]);
        assert!(debug[7].contains("RowId(..)"), "{}", debug[7]);
    }
}
