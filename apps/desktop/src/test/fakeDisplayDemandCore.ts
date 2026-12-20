/**
 * Headless stand-in for Core's display demand service (#2545) behind the mock
 * Tauri IPC. It keeps the protocol shape the renderer depends on — a renderer
 * connection, one view per pane, revisioned full-set replaces, renew and close —
 * and the one effect the harness specs observe: a quote source's first grant
 * starts its thumbnail work (recorded as the `request_reply_quote_thumbnail`
 * command the Core executor runs), and its last grant releases it.
 *
 * It does not re-implement Core's validation, budgets or expiry; the Rust
 * service tests own those rules.
 */

import type { TimelineKey } from "../domain/coreEvents";
import type {
  CloseDisplayView,
  DecimalId,
  DemandEntry,
  DisplayDemandReply,
  DisplayPurpose,
  DisplaySurface,
  OpenDisplayView,
  ReplaceAck,
  ReplaceDisplayDemand,
  RenewDisplayView,
} from "../domain/displayDemand";

export const DISPLAY_DEMAND_COMMANDS = new Set([
  "begin_display_renderer_connection",
  "open_display_view",
  "replace_display_demand",
  "renew_display_view",
  "close_display_view",
  "open_media_handle",
  "close_media_handle",
]);

interface FakeView {
  connection: DecimalId;
  pane: DecimalId;
  surface: DisplaySurface;
  timeline: TimelineKey;
  revision: bigint;
  /** Quote sources this view grants. */
  quotes: Set<string>;
  /** All demanded entries currently held by this view (for AC1/AC9 introspection). */
  entries: DemandEntry[];
}

export interface FakeDisplayDemandHooks {
  /** A quote source gained its first grant: Core starts its thumbnail work. */
  quoteDemanded(
    roomId: string,
    quotedEventId: string,
    timelineKey: TimelineKey,
  ): void;
  /** A quote source lost its last grant: Core drops its thumbnail state. */
  quoteReleased(quotedEventId: string): void;
}

function roomIdOf(key: TimelineKey): string {
  const variant = Object.values(key.kind)[0] as
    { room_id?: string } | undefined;
  return variant?.room_id ?? "";
}

export class FakeDisplayDemandCore {
  private nextId = 1;
  private currentConnection: DecimalId | null = null;
  private readonly views = new Map<DecimalId, FakeView>();
  private readonly grants = new Map<string, number>();

  constructor(private readonly hooks: FakeDisplayDemandHooks) {}

  handle(command: string, args: Record<string, unknown>): unknown {
    const request = args.request as Record<string, unknown> | undefined;
    switch (command) {
      case "begin_display_renderer_connection":
        return this.beginConnection();
      case "open_display_view":
        return this.open(request as unknown as OpenDisplayView);
      case "replace_display_demand":
        return this.replace(request as unknown as ReplaceDisplayDemand);
      case "renew_display_view":
        return this.renew(request as unknown as RenewDisplayView);
      case "close_display_view":
        return this.close(request as unknown as CloseDisplayView);
      case "open_media_handle":
        return { kind: "unavailable", validity: "unknown" };
      case "close_media_handle":
        return false;
      default:
        throw new Error(`not a display demand command: ${command}`);
    }
  }

  /**
   * #2545 stage 5: live demand for the bounds specs: open views, grants
   * summed over views and the distinct quote sources they name.
   */
  counts(): {
    views: number;
    liveGrants: number;
    grantedSources: string[];
    totalEntries: number;
    entriesByPurpose: Partial<Record<DisplayPurpose, number>>;
    viewsBySurface: Partial<Record<DisplaySurface, number>>;
    entries: Array<{
      surface: DisplaySurface;
      row: string;
      slot: string;
      purpose: DisplayPurpose;
      source_event_id: string;
    }>;
  } {
    let liveGrants = 0;
    for (const count of this.grants.values()) liveGrants += count;
    let totalEntries = 0;
    const entriesByPurpose: Partial<Record<DisplayPurpose, number>> = {};
    const viewsBySurface: Partial<Record<DisplaySurface, number>> = {};
    const entries: Array<{
      surface: DisplaySurface;
      row: string;
      slot: string;
      purpose: DisplayPurpose;
      source_event_id: string;
    }> = [];
    for (const view of this.views.values()) {
      viewsBySurface[view.surface] = (viewsBySurface[view.surface] ?? 0) + 1;
      for (const entry of view.entries) {
        totalEntries += 1;
        entriesByPurpose[entry.purpose] = (entriesByPurpose[entry.purpose] ?? 0) + 1;
        entries.push({
          surface: view.surface,
          row: entry.slot.row,
          slot: entry.slot.slot,
          purpose: entry.purpose,
          source_event_id: entry.source_event_id,
        });
      }
    }
    return {
      views: this.views.size,
      liveGrants,
      grantedSources: [...this.grants.keys()].sort(),
      totalEntries,
      entriesByPurpose,
      viewsBySurface,
      entries,
    };
  }

  /** Every view's grants go, as on a page reload or teardown. */
  reset(): void {
    for (const view of [...this.views.keys()]) this.dropView(view);
    this.currentConnection = null;
  }

  private id(): DecimalId {
    return String(this.nextId++);
  }

  private beginConnection(): DecimalId {
    for (const [id, view] of [...this.views]) {
      if (view.connection === this.currentConnection) this.dropView(id);
    }
    this.currentConnection = this.id();
    return this.currentConnection;
  }

  private open(request: OpenDisplayView): DisplayDemandReply<DecimalId> {
    if (request.connection !== this.currentConnection) {
      return { kind: "refused", error: "viewRetired" };
    }
    const surface = request.surface ?? "timeline";
    const timelineKey = JSON.stringify(request.timeline);
    let liveOnConnection = 0;
    for (const view of this.views.values()) {
      if (view.connection !== request.connection) continue;
      liveOnConnection += 1;
      if (
        view.pane === request.pane &&
        view.surface === surface &&
        JSON.stringify(view.timeline) === timelineKey
      ) {
        return { kind: "refused", error: "paneViewExists" };
      }
    }
    if (liveOnConnection >= 8) {
      return { kind: "refused", error: "viewCapacity" };
    }
    const id = this.id();
    this.views.set(id, {
      connection: request.connection,
      pane: request.pane,
      surface,
      timeline: request.timeline,
      revision: 0n,
      quotes: new Set(),
      entries: [],
    });
    return { kind: "accepted", value: id };
  }

  private replace(
    request: ReplaceDisplayDemand,
  ): DisplayDemandReply<ReplaceAck> {
    const view = this.views.get(request.view);
    if (!view) return { kind: "refused", error: "unknownView" };
    const revision = BigInt(request.revision);
    if (revision <= view.revision)
      return { kind: "refused", error: "staleRevision" };
    view.revision = revision;
    const next = new Set(
      request.entries
        .filter((entry: DemandEntry) => entry.purpose === "quoteThumbnail")
        .map((entry: DemandEntry) => entry.source_event_id),
    );
    for (const source of next) {
      if (!view.quotes.has(source)) this.grant(view.timeline, source);
    }
    for (const source of view.quotes) {
      if (!next.has(source)) this.ungrant(source);
    }
    view.quotes = next;
    view.entries = [...request.entries];
    return {
      kind: "accepted",
      value: {
        view: request.view,
        revision: request.revision,
        replayed: false,
        refused: [],
      },
    };
  }

  private renew(request: RenewDisplayView): DisplayDemandReply<null> {
    return this.views.has(request.view)
      ? { kind: "accepted", value: null }
      : { kind: "refused", error: "unknownView" };
  }

  private close(request: CloseDisplayView): boolean {
    return this.dropView(request.view);
  }

  private dropView(id: DecimalId): boolean {
    const view = this.views.get(id);
    if (!view) return false;
    this.views.delete(id);
    for (const source of view.quotes) this.ungrant(source);
    return true;
  }

  private grant(timeline: TimelineKey, source: string): void {
    const count = this.grants.get(source) ?? 0;
    this.grants.set(source, count + 1);
    if (count === 0)
      this.hooks.quoteDemanded(roomIdOf(timeline), source, timeline);
  }

  private ungrant(source: string): void {
    const count = (this.grants.get(source) ?? 0) - 1;
    if (count > 0) {
      this.grants.set(source, count);
      return;
    }
    this.grants.delete(source);
    this.hooks.quoteReleased(source);
  }
}
