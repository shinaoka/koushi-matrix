//! #2545 stage 4: the display demand operations cross the Tauri boundary as
//! the `koushi_protocol::display_demand` DTOs, mirrored by hand in
//! `apps/desktop/src/domain/displayDemand.ts`. This test pins every request
//! and answer shape in a checked-in artifact that `displayDemandWire.test.ts`
//! compares with literals of the TypeScript mirror, so a key renamed on either
//! side fails a test instead of reaching the renderer as `undefined`.
//!
//! The regeneration procedure is in `docs/agents/state-ownership.md`.

use koushi_protocol::display_demand::{
    CloseDisplayView, CloseMediaHandle, DemandEntry, DemandError, DisplayAttachmentId,
    DisplayDemandReply, DisplayPaneId, DisplayPurpose, DisplayRendererConnectionId,
    DisplaySourceValidity, DisplaySurface, DisplayViewId, EntryRefusal, MediaHandleId,
    MediaHandleOrigin, OpenDisplayView, OpenMediaHandle, OpenMediaHandleOutcome, RefusedSlot,
    RenewDisplayView, ReplaceAck, ReplaceDisplayDemand, SlotKey,
};
use koushi_protocol::{AccountKey, TimelineKey};

fn slot() -> SlotKey {
    SlotKey {
        row: "$row:example.invalid".to_owned(),
        slot: "quote".to_owned(),
    }
}

fn contract() -> serde_json::Value {
    let value = |value: serde_json::Result<serde_json::Value>| value.expect("serialize");
    let purposes = [
        DisplayPurpose::InlineMedia,
        DisplayPurpose::QuoteThumbnail,
        DisplayPurpose::Avatar,
        DisplayPurpose::LinkPreview,
        DisplayPurpose::ReceiptImage,
        DisplayPurpose::FilePreview,
        DisplayPurpose::ProviderGif,
        DisplayPurpose::ImagePackEmoji,
        DisplayPurpose::GalleryPreview,
    ];
    let surfaces = [DisplaySurface::Timeline, DisplaySurface::Gallery];
    let errors = [
        DemandError::ViewCapacity,
        DemandError::PaneViewExists,
        DemandError::ViewRetired,
        DemandError::UnknownView,
        DemandError::StaleGeneration,
        DemandError::StaleRevision,
        DemandError::ConflictingRevision,
        DemandError::DemandSetTooLarge,
        DemandError::SessionRetired,
    ];
    let validities = [
        DisplaySourceValidity::Valid,
        DisplaySourceValidity::Redacted,
        DisplaySourceValidity::Replaced,
        DisplaySourceValidity::Unauthorized,
        DisplaySourceValidity::Unknown,
    ];
    serde_json::json!({
        "rendererConnection": value(serde_json::to_value(DisplayRendererConnectionId(18_446_744_073_709_551_615))),
        "openDisplayView": value(serde_json::to_value(OpenDisplayView {
            connection: DisplayRendererConnectionId(1),
            pane: DisplayPaneId(2),
            surface: DisplaySurface::Timeline,
            timeline: TimelineKey::room(
                AccountKey("@member1:example.invalid".to_owned()),
                "!room:example.invalid",
            ),
            actor_generation: 3,
            timeline_generation: 4,
        })),
        "replaceDisplayDemand": value(serde_json::to_value(ReplaceDisplayDemand {
            view: DisplayViewId(5),
            actor_generation: 3,
            timeline_generation: 4,
            revision: 6,
            entries: vec![DemandEntry {
                slot: slot(),
                attachment: DisplayAttachmentId(7),
                source_event_id: "$quoted:example.invalid".to_owned(),
                source_revision: 9_007_199_254_740_991,
                purpose: DisplayPurpose::QuoteThumbnail,
            }],
        })),
        "renewDisplayView": value(serde_json::to_value(RenewDisplayView { view: DisplayViewId(5) })),
        "closeDisplayView": value(serde_json::to_value(CloseDisplayView { view: DisplayViewId(5) })),
        "openMediaHandleFromRow": value(serde_json::to_value(OpenMediaHandle {
            origin: MediaHandleOrigin::Row {
                view: DisplayViewId(5),
                slot: slot(),
                attachment: DisplayAttachmentId(7),
            },
            source_event_id: "$quoted:example.invalid".to_owned(),
            source_revision: 8,
        })),
        "openMediaHandleExplicit": value(serde_json::to_value(OpenMediaHandle {
            origin: MediaHandleOrigin::Explicit,
            source_event_id: "$quoted:example.invalid".to_owned(),
            source_revision: 8,
        })),
        "closeMediaHandle": value(serde_json::to_value(CloseMediaHandle { handle: MediaHandleId(10) })),
        "openViewAccepted": value(serde_json::to_value(DisplayDemandReply::Accepted { value: DisplayViewId(5) })),
        "openViewRefused": value(serde_json::to_value(DisplayDemandReply::<DisplayViewId>::Refused {
            error: DemandError::ViewCapacity,
        })),
        "replaceAccepted": value(serde_json::to_value(DisplayDemandReply::Accepted {
            value: ReplaceAck {
                view: DisplayViewId(5),
                revision: 6,
                replayed: false,
                refused: vec![
                    RefusedSlot {
                        slot: slot(),
                        refusal: EntryRefusal::Invalid { validity: DisplaySourceValidity::Unknown },
                    },
                    RefusedSlot { slot: slot(), refusal: EntryRefusal::DuplicateSlot },
                ],
            },
        })),
        "renewAccepted": value(serde_json::to_value(DisplayDemandReply::Accepted { value: () })),
        "handleOpened": value(serde_json::to_value(OpenMediaHandleOutcome::Handle {
            handle: MediaHandleId(10),
            preview_pinned: true,
        })),
        "handleUnavailable": value(serde_json::to_value(OpenMediaHandleOutcome::Unavailable {
            validity: DisplaySourceValidity::Redacted,
        })),
        // The Core bounds the renderer mirrors: the view client derives its
        // renewal interval from the expiry (owner decision 1).
        "bounds": serde_json::json!({
            "timeline_demand_view_expiry_ms": u64::try_from(
                koushi_core::display_demand::TIMELINE_DEMAND_VIEW_EXPIRY.as_millis()
            ).expect("expiry fits in u64"),
            "timeline_demand_set_entries_max":
                koushi_core::display_demand::TIMELINE_DEMAND_SET_ENTRIES_MAX,
        }),
        "purposes": value(serde_json::to_value(purposes)),
        "surfaces": value(serde_json::to_value(surfaces)),
        "errors": value(serde_json::to_value(errors)),
        "validities": value(serde_json::to_value(validities)),
    })
}

#[test]
fn display_demand_wire_format_matches_checked_in_contract_artifact() {
    let actual = contract();
    // Run-time path: `env!` would bake the absolute checkout path into dep-info (#1937).
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo test sets CARGO_MANIFEST_DIR");
    let contract_path =
        std::path::Path::new(&manifest_dir).join("../src/domain/displayDemand.generated.json");
    if std::env::var("UPDATE_DISPLAY_DEMAND_GOLDEN").as_deref() == Ok("1") {
        let mut text = serde_json::to_string_pretty(&actual).expect("format contract");
        text.push('\n');
        std::fs::write(contract_path, text).expect("write display demand contract");
        return;
    }
    let checked_in: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(contract_path).expect("read display demand contract"),
    )
    .expect("checked-in display demand contract must be valid JSON");
    assert_eq!(actual, checked_in);
}
