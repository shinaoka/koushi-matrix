import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";

import type {
  CloseDisplayView,
  CloseMediaHandle,
  DemandError,
  DisplayDemandReply,
  DisplayPurpose,
  DisplaySourceValidity,
  DisplaySurface,
  OpenDisplayView,
  OpenMediaHandle,
  OpenMediaHandleOutcome,
  RenewDisplayView,
  ReplaceAck,
  ReplaceDisplayDemand,
  SlotKey
} from "./displayDemand";
import {
  TIMELINE_DEMAND_RENEW_AFTER_MS,
  TIMELINE_DEMAND_SET_ENTRIES_MAX,
  TIMELINE_DEMAND_VIEW_EXPIRY_MS
} from "./displayDemand";

/**
 * #2545 stage 4: `displayDemand.generated.json` is written from the Rust
 * serialization of `koushi_protocol::display_demand` (see
 * `display_demand_wire_tests.rs` in src-tauri). Each literal below is typed by
 * the hand-kept mirror in `displayDemand.ts`, so a key the mirror renames is a
 * type error here, and a key Rust renames makes the comparison fail.
 */
const golden: Record<string, unknown> = JSON.parse(
  readFileSync(new URL("./displayDemand.generated.json", import.meta.url), "utf8")
);

const slot: SlotKey = { row: "$row:example.invalid", slot: "quote" };

describe("display demand wire contract", () => {
  test("requests read the keys Rust writes, with lossless decimal identifiers", () => {
    expect(golden.rendererConnection).toBe("18446744073709551615");
    const open: OpenDisplayView = {
      connection: "1",
      pane: "2",
      surface: "timeline",
      timeline: {
        account_key: "@member1:example.invalid",
        kind: { Room: { room_id: "!room:example.invalid" } }
      },
      actor_generation: "3",
      timeline_generation: "4"
    };
    expect(golden.openDisplayView).toEqual(open);
    const replace: ReplaceDisplayDemand = {
      view: "5",
      actor_generation: "3",
      timeline_generation: "4",
      revision: "6",
      entries: [
        {
          slot,
          attachment: "7",
          source_event_id: "$quoted:example.invalid",
          source_revision: "9007199254740991",
          purpose: "quoteThumbnail"
        }
      ]
    };
    expect(golden.replaceDisplayDemand).toEqual(replace);
    const renew: RenewDisplayView = { view: "5" };
    const close: CloseDisplayView = { view: "5" };
    const closeHandle: CloseMediaHandle = { handle: "10" };
    expect(golden.renewDisplayView).toEqual(renew);
    expect(golden.closeDisplayView).toEqual(close);
    expect(golden.closeMediaHandle).toEqual(closeHandle);
    const fromRow: OpenMediaHandle = {
      origin: { kind: "row", view: "5", slot, attachment: "7" },
      source_event_id: "$quoted:example.invalid",
      source_revision: "8"
    };
    const explicit: OpenMediaHandle = {
      origin: { kind: "explicit" },
      source_event_id: "$quoted:example.invalid",
      source_revision: "8"
    };
    expect(golden.openMediaHandleFromRow).toEqual(fromRow);
    expect(golden.openMediaHandleExplicit).toEqual(explicit);
  });

  test("answers read the keys Rust writes", () => {
    const accepted: DisplayDemandReply<string> = { kind: "accepted", value: "5" };
    const refused: DisplayDemandReply<string> = { kind: "refused", error: "viewCapacity" };
    const replaced: DisplayDemandReply<ReplaceAck> = {
      kind: "accepted",
      value: {
        view: "5",
        revision: "6",
        replayed: false,
        refused: [
          { slot, refusal: { kind: "invalid", validity: "unknown" } },
          { slot, refusal: { kind: "duplicateSlot" } }
        ]
      }
    };
    const renewed: DisplayDemandReply<null> = { kind: "accepted", value: null };
    const opened: OpenMediaHandleOutcome = { kind: "handle", handle: "10", preview_pinned: true };
    const unavailable: OpenMediaHandleOutcome = { kind: "unavailable", validity: "redacted" };
    expect(golden.openViewAccepted).toEqual(accepted);
    expect(golden.openViewRefused).toEqual(refused);
    expect(golden.replaceAccepted).toEqual(replaced);
    expect(golden.renewAccepted).toEqual(renewed);
    expect(golden.handleOpened).toEqual(opened);
    expect(golden.handleUnavailable).toEqual(unavailable);
  });

  test("every enumeration value Rust writes is a member of the mirror", () => {
    const purposes: DisplayPurpose[] = [
      "inlineMedia",
      "quoteThumbnail",
      "avatar",
      "linkPreview",
      "receiptImage",
      "filePreview",
      "providerGif",
      "imagePackEmoji",
      "galleryPreview"
    ];
    const surfaces: DisplaySurface[] = ["timeline", "gallery"];
    const errors: DemandError[] = [
      "viewCapacity",
      "paneViewExists",
      "viewRetired",
      "unknownView",
      "staleGeneration",
      "staleRevision",
      "conflictingRevision",
      "demandSetTooLarge",
      "sessionRetired"
    ];
    const validities: DisplaySourceValidity[] = [
      "valid",
      "redacted",
      "replaced",
      "unauthorized",
      "unknown"
    ];
    expect(golden.purposes).toEqual(purposes);
    expect(golden.surfaces).toEqual(surfaces);
    expect(golden.errors).toEqual(errors);
    expect(golden.validities).toEqual(validities);
  });

  test("the mirrored bounds match Core and the renewal fits inside the expiry", () => {
    expect(golden.bounds).toEqual({
      timeline_demand_set_entries_max: TIMELINE_DEMAND_SET_ENTRIES_MAX,
      timeline_demand_view_expiry_ms: TIMELINE_DEMAND_VIEW_EXPIRY_MS
    });
    expect(TIMELINE_DEMAND_RENEW_AFTER_MS).toBe(TIMELINE_DEMAND_VIEW_EXPIRY_MS / 3);
    expect(TIMELINE_DEMAND_RENEW_AFTER_MS).toBeLessThan(TIMELINE_DEMAND_VIEW_EXPIRY_MS);
  });
});
