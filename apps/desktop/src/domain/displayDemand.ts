/**
 * #2545 stage 4: TypeScript mirror of `koushi_protocol::display_demand`, the
 * typed display demand operation. Identifiers and revisions are canonical
 * decimal strings so all 64 bits survive. `displayDemand.generated.json` is the
 * Rust-serialized contract; `displayDemandWire.test.ts` compares it with
 * literals of these types.
 */
import type { TimelineKey } from "./coreEvents";

/** A canonical unsigned decimal string (u64 on the Rust side). */
export type DecimalId = string;

export type DisplayPurpose =
  | "inlineMedia"
  | "quoteThumbnail"
  | "avatar"
  | "linkPreview"
  | "receiptImage"
  | "filePreview"
  | "providerGif"
  | "imagePackEmoji"
  | "galleryPreview";

export type DisplaySurface = "timeline" | "gallery";

export interface SlotKey {
  row: string;
  slot: string;
}

export interface DemandEntry {
  slot: SlotKey;
  attachment: DecimalId;
  source_event_id: string;
  source_revision: DecimalId;
  purpose: DisplayPurpose;
}

export interface OpenDisplayView {
  connection: DecimalId;
  pane: DecimalId;
  surface: DisplaySurface;
  timeline: TimelineKey;
  actor_generation: DecimalId;
  timeline_generation: DecimalId;
}

export interface ReplaceDisplayDemand {
  view: DecimalId;
  actor_generation: DecimalId;
  timeline_generation: DecimalId;
  revision: DecimalId;
  entries: DemandEntry[];
}

export interface RenewDisplayView {
  view: DecimalId;
}

export interface CloseDisplayView {
  view: DecimalId;
}

export type MediaHandleOrigin =
  | { kind: "row"; view: DecimalId; slot: SlotKey; attachment: DecimalId }
  | { kind: "explicit" };

export interface OpenMediaHandle {
  origin: MediaHandleOrigin;
  source_event_id: string;
  source_revision: DecimalId;
}

export interface CloseMediaHandle {
  handle: DecimalId;
}

export type DisplaySourceValidity = "valid" | "redacted" | "replaced" | "unauthorized" | "unknown";

export type EntryRefusal =
  | { kind: "invalid"; validity: DisplaySourceValidity }
  | { kind: "duplicateSlot" };

export interface RefusedSlot {
  slot: SlotKey;
  refusal: EntryRefusal;
}

export interface ReplaceAck {
  view: DecimalId;
  revision: DecimalId;
  replayed: boolean;
  refused: RefusedSlot[];
}

export type DemandError =
  | "viewCapacity"
  | "paneViewExists"
  | "viewRetired"
  | "unknownView"
  | "staleGeneration"
  | "staleRevision"
  | "conflictingRevision"
  | "demandSetTooLarge"
  | "sessionRetired";

export type DisplayDemandReply<T> =
  | { kind: "accepted"; value: T }
  | { kind: "refused"; error: DemandError };

export type OpenMediaHandleOutcome =
  | { kind: "handle"; handle: DecimalId; preview_pinned: boolean }
  | { kind: "unavailable"; validity: DisplaySourceValidity };

/** The display demand operations a timeline transport carries to Core. */
export interface DisplayDemandPort {
  beginRendererConnection(): Promise<DecimalId>;
  openView(request: OpenDisplayView): Promise<DisplayDemandReply<DecimalId>>;
  replace(request: ReplaceDisplayDemand): Promise<DisplayDemandReply<ReplaceAck>>;
  renew(request: RenewDisplayView): Promise<DisplayDemandReply<null>>;
  close(request: CloseDisplayView): Promise<boolean>;
  openMediaHandle(request: OpenMediaHandle): Promise<OpenMediaHandleOutcome>;
  closeMediaHandle(request: CloseMediaHandle): Promise<boolean>;
}

/** Mirrors `TIMELINE_DEMAND_SET_ENTRIES_MAX` in `koushi-core/src/display_demand.rs`. */
export const TIMELINE_DEMAND_SET_ENTRIES_MAX = 256;
/** Mirrors `TIMELINE_DEMAND_VIEW_EXPIRY` (60 s) in `koushi-core/src/display_demand.rs`. */
export const TIMELINE_DEMAND_VIEW_EXPIRY_MS = 60_000;
/**
 * The renderer renews a view that has not replaced for this long (owner
 * decision 1): a third of the expiry, so two renewals may be lost before
 * Core expires the view.
 */
export const TIMELINE_DEMAND_RENEW_AFTER_MS = TIMELINE_DEMAND_VIEW_EXPIRY_MS / 3;

const FNV_OFFSET_BASIS = 0xcbf29ce484222325n;
const FNV_PRIME = 0x00000100000001b3n;
const MASK_64 = (1n << 64n) - 1n;
const JS_SAFE_INTEGER_MASK = (1n << 53n) - 1n;

/**
 * Mirrors `display_source_revision` in `koushi-core/src/display_demand.rs`:
 * FNV-1a 64-bit digest over UTF-8 bytes, masked to 53 bits.
 */
export function displaySourceRevision(identity: string): number {
  const bytes = new TextEncoder().encode(identity);
  let hash = FNV_OFFSET_BASIS;
  for (const byte of bytes) {
    hash ^= BigInt(byte);
    hash = (hash * FNV_PRIME) & MASK_64;
  }
  return Number(hash & JS_SAFE_INTEGER_MASK);
}
