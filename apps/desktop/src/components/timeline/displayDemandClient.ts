/**
 * #2545 stage 4: the renderer side of the typed display demand operation, for
 * one pane's view of one exact timeline.
 *
 * The view client owns the renderer rules of
 * `docs/architecture/state-machine.md#display-media-demand-and-release-2545`
 * that sit between React and Core:
 *
 * - Attachment IDs (renderer rule 2): a slot takes a fresh ID when it enters
 *   the demanded set and keeps it while it stays with the same source; a slot
 *   that leaves loses its ID, so `A → empty → A` sends a new attachment.
 * - Serialization (Core demand rule 5): at most one operation in flight and
 *   one latest pending set. A newer set overwrites the pending one.
 * - Lifetime (owner decision 1): Core expires a view after 60 s without a
 *   renewal; an accepted replace renews it, and after 20 s without one the
 *   client sends `renew` (an empty or hidden pane too). When Core answers that
 *   the view expired, retired or is unknown, the client silently reopens a
 *   fresh view and sends the full set under fresh attachment IDs (renderer
 *   rule 7); nothing is surfaced to the user.
 * - The set is capped at `TIMELINE_DEMAND_SET_ENTRIES_MAX` in viewport order
 *   (renderer rule 1), so Core never sees an oversized set.
 *
 * Tauri only transports these operations; Core decides admission and retry.
 */
import type { TimelineKey } from "../../domain/coreEvents";
import {
  TIMELINE_DEMAND_RENEW_AFTER_MS,
  TIMELINE_DEMAND_SET_ENTRIES_MAX,
  type DecimalId,
  type DemandEntry,
  type ReplaceAck,
  type DemandError,
  type DisplayDemandPort,
  type DisplayDemandReply,
  type DisplayPurpose,
  type DisplaySurface
} from "../../domain/displayDemand";

/** One visible slot the renderer wants displayed, in viewport order. */
export interface DisplayDemandSlot {
  row: string;
  slot: string;
  sourceEventId: string;
  sourceRevision: number;
  purpose: DisplayPurpose;
}

export interface DisplayDemandTimers {
  setTimeout(callback: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

const DEFAULT_TIMERS: DisplayDemandTimers = {
  setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>)
};

/**
 * Immediate re-sends allowed without an accepted answer before the client
 * waits for the renew timer, so a port that keeps refusing never spins.
 */
const IMMEDIATE_RETRIES_MAX = 4;

function isReply(value: unknown): value is DisplayDemandReply<unknown> {
  return (
    typeof value === "object" &&
    value !== null &&
    ((value as { kind?: unknown }).kind === "accepted" ||
      (value as { kind?: unknown }).kind === "refused")
  );
}

/** Errors after which the view is gone and a fresh one is opened silently. */
const REOPEN_ERRORS: ReadonlySet<DemandError> = new Set([
  "viewRetired",
  "unknownView",
  "sessionRetired",
  "staleGeneration"
]);

// One renderer connection per port and page load: a WebView reload begins a
// new connection, which retires the previous load's views in Core.
const rendererConnections = new WeakMap<DisplayDemandPort, Promise<DecimalId>>();

function rendererConnection(port: DisplayDemandPort): Promise<DecimalId> {
  let connection = rendererConnections.get(port);
  if (!connection) {
    connection = port.beginRendererConnection();
    rendererConnections.set(port, connection);
    connection.catch(() => {
      if (rendererConnections.get(port) === connection) rendererConnections.delete(port);
    });
  }
  return connection;
}

/** Forget a connection Core no longer accepts, unless another pane already replaced it. */
function forgetRendererConnection(port: DisplayDemandPort, connection: Promise<DecimalId>): void {
  if (rendererConnections.get(port) === connection) rendererConnections.delete(port);
}

let nextPane = 1;
let nextAttachment = 1;

/** A pane identity unique within this page load. */
export function allocateDisplayDemandPane(): DecimalId {
  const pane = nextPane;
  nextPane += 1;
  return String(pane);
}

function slotId(slot: { row: string; slot: string }): string {
  return `${slot.row}\u0000${slot.slot}`;
}

interface Attachment {
  attachment: DecimalId;
  sourceEventId: string;
  sourceRevision: number;
}

export interface DisplayDemandViewOptions {
  port: DisplayDemandPort;
  pane: DecimalId;
  surface?: DisplaySurface;
  timelineKey: TimelineKey;
  actorGeneration: number;
  timelineGeneration: number;
  timers?: DisplayDemandTimers;
  onGrantsChanged?: () => void;
}

export class DisplayDemandViewClient {
  private readonly port: DisplayDemandPort;
  private readonly pane: DecimalId;
  private readonly surface: DisplaySurface;
  private readonly timelineKey: TimelineKey;
  private readonly actorGeneration: DecimalId;
  private readonly timelineGeneration: DecimalId;
  private readonly timers: DisplayDemandTimers;

  private view: DecimalId | null = null;
  private revision = 0;
  private busy = false;
  private dirty = false;
  private disposed = false;
  private renewTimer: unknown = null;
  /** A failed open or send waits for the renew timer before trying again. */
  private waitingForRetry = false;
  /** Immediate re-sends since the last accepted answer. */
  private immediateRetries = 0;
  /** Consecutive opens refused for a stale renderer connection. */
  private staleConnectionOpens = 0;
  private slots: DisplayDemandSlot[] = [];
  private readonly onGrantsChanged?: () => void;
  private granted = new Set<DecimalId>();
  private attachments = new Map<string, Attachment>();

  constructor(options: DisplayDemandViewOptions) {
    this.onGrantsChanged = options.onGrantsChanged;
    this.port = options.port;
    this.pane = options.pane;
    this.surface = options.surface ?? "timeline";
    this.timelineKey = options.timelineKey;
    this.actorGeneration = String(options.actorGeneration);
    this.timelineGeneration = String(options.timelineGeneration);
    this.timers = options.timers ?? DEFAULT_TIMERS;
  }

  /** The complete demanded set, in viewport order. */
  setSlots(slots: readonly DisplayDemandSlot[]): void {
    if (this.disposed) return;
    this.slots = slots.slice(0, TIMELINE_DEMAND_SET_ENTRIES_MAX);
    this.reassignAttachments();
    this.dirty = true;
    this.pump();
  }

  /** Close the view. Late answers are ignored; a view opened late is closed. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.slots = [];
    this.clearRenewTimer();
    this.attachments.clear();
    this.granted.clear();
    const view = this.view;
    this.view = null;
    if (view !== null) void this.port.close({ view }).catch(() => undefined);
  }

  /** The current attachment of a demanded slot (for an open from a row). */
  attachmentOf(row: string, slot: string): DecimalId | null {
    return this.attachments.get(slotId({ row, slot }))?.attachment ?? null;
  }

  permits(slot: DisplayDemandSlot): boolean {
    const current = this.attachments.get(slotId(slot));
    return !!current && current.sourceEventId === slot.sourceEventId &&
      current.sourceRevision === slot.sourceRevision && this.granted.has(current.attachment);
  }

  private replaceGrants(next: Set<DecimalId>): void {
    if (next.size === this.granted.size && [...next].every((id) => this.granted.has(id))) return;
    this.granted = next;
    this.onGrantsChanged?.();
  }

  currentView(): DecimalId | null {
    return this.view;
  }

  private reassignAttachments(): void {
    const next = new Map<string, Attachment>();
    for (const slot of this.slots) {
      const id = slotId(slot);
      const current = this.attachments.get(id);
      next.set(
        id,
        current &&
          current.sourceEventId === slot.sourceEventId &&
          current.sourceRevision === slot.sourceRevision
          ? current
          : {
              attachment: String(nextAttachment++),
              sourceEventId: slot.sourceEventId,
              sourceRevision: slot.sourceRevision
            }
      );
    }
    this.attachments = next;
  }

  /** Every attachment ID is invalidated: the view's grants are gone. */
  private invalidateAttachments(): void {
    this.replaceGrants(new Set());
    this.attachments.clear();
    this.reassignAttachments();
  }

  private entries(): DemandEntry[] {
    return this.slots.map((slot) => ({
      slot: { row: slot.row, slot: slot.slot },
      attachment: this.attachments.get(slotId(slot))!.attachment,
      source_event_id: slot.sourceEventId,
      source_revision: String(slot.sourceRevision),
      purpose: slot.purpose
    }));
  }

  private pump(): void {
    if (this.disposed || this.busy) return;
    if (this.view === null) {
      this.busy = true;
      void this.open().finally(() => this.settle());
      return;
    }
    if (this.dirty) {
      this.dirty = false;
      this.busy = true;
      void this.sendReplace(this.view).finally(() => this.settle());
    }
  }

  private settle(): void {
    this.busy = false;
    if (this.disposed || this.waitingForRetry) return;
    if (this.view === null || this.dirty) {
      this.immediateRetries += 1;
      if (this.immediateRetries > IMMEDIATE_RETRIES_MAX) {
        this.retryLater();
        return;
      }
    }
    this.pump();
  }

  private retryLater(): void {
    this.replaceGrants(new Set());
    this.dirty = true;
    this.immediateRetries = 0;
    this.waitingForRetry = true;
    this.scheduleRenew();
  }

  private async open(): Promise<void> {
    const connectionPromise = rendererConnection(this.port);
    let reply: DisplayDemandReply<DecimalId>;
    try {
      const connection = await connectionPromise;
      reply = await this.port.openView({
        connection,
        pane: this.pane,
        surface: this.surface,
        timeline: this.timelineKey,
        actor_generation: this.actorGeneration,
        timeline_generation: this.timelineGeneration
      });
    } catch {
      // Transport failure: the pane keeps empty demand and retries later.
      this.retryLater();
      return;
    }
    if (!isReply(reply)) {
      this.retryLater();
      return;
    }
    if (this.disposed) {
      if (reply.kind === "accepted") void this.port.close({ view: reply.value }).catch(() => undefined);
      return;
    }
    if (reply.kind === "refused") {
      if (reply.error === "viewRetired" && this.staleConnectionOpens === 0) {
        // The connection is no longer the account's current one (another
        // load began a newer one): begin again once, then open.
        this.staleConnectionOpens += 1;
        forgetRendererConnection(this.port, connectionPromise);
        this.dirty = true;
        return;
      }
      // At capacity (or refused again): empty demand, retried on the timer.
      this.staleConnectionOpens = 0;
      this.retryLater();
      return;
    }
    this.staleConnectionOpens = 0;
    this.immediateRetries = 0;
    this.view = reply.value;
    this.revision = 0;
    this.invalidateAttachments();
    // A fresh view always receives the full set, even an empty one, so Core
    // holds the pane's current demand and renews it.
    this.dirty = true;
    this.scheduleRenew();
  }

  private async sendReplace(view: DecimalId): Promise<void> {
    this.revision += 1;
    const entries = this.entries();
    let reply: DisplayDemandReply<ReplaceAck>;
    try {
      reply = await this.port.replace({
        view,
        actor_generation: this.actorGeneration,
        timeline_generation: this.timelineGeneration,
        revision: String(this.revision),
        entries
      });
    } catch {
      // A lost acknowledgement: the current set is sent again as the next
      // revision once the renew timer fires.
      this.dirty = true;
      this.retryLater();
      return;
    }
    if (this.disposed || this.view !== view) return;
    if (!isReply(reply)) {
      this.dirty = true;
      this.retryLater();
      return;
    }
    if (reply.kind === "accepted") {
      const refused = new Set(reply.value.refused.map(({ slot }) => slotId(slot)));
      this.replaceGrants(new Set(entries.filter(({ slot, attachment }) =>
        !refused.has(slotId(slot)) && this.attachmentOf(slot.row, slot.slot) === attachment
      ).map(({ attachment }) => attachment)));
      this.immediateRetries = 0;
      this.scheduleRenew();
      return;
    }
    this.handleRefusal(reply.error);
  }

  private handleRefusal(error: DemandError): void {
    if (REOPEN_ERRORS.has(error)) {
      this.view = null;
      this.invalidateAttachments();
      this.dirty = true;
      return;
    }
    if (error === "demandSetTooLarge") {
      // Core installed the empty set; every attachment is released.
      this.invalidateAttachments();
    }
    // A stale or conflicting revision, or an oversized set: send the current
    // set as the next revision.
    this.dirty = true;
  }

  private scheduleRenew(): void {
    this.clearRenewTimer();
    if (this.disposed) return;
    this.renewTimer = this.timers.setTimeout(() => {
      this.renewTimer = null;
      this.renewNow();
    }, TIMELINE_DEMAND_RENEW_AFTER_MS);
  }

  private clearRenewTimer(): void {
    if (this.renewTimer !== null) {
      this.timers.clearTimeout(this.renewTimer);
      this.renewTimer = null;
    }
  }

  private renewNow(): void {
    if (this.disposed) return;
    this.waitingForRetry = false;
    if (this.busy) {
      this.scheduleRenew();
      return;
    }
    const view = this.view;
    if (view === null || this.dirty) {
      this.dirty = true;
      this.pump();
      return;
    }
    this.busy = true;
    void this.port
      .renew({ view })
      .then(
        (reply) => {
          if (this.disposed || this.view !== view) return;
          if (!isReply(reply)) {
            this.retryLater();
          } else if (reply.kind === "accepted") {
            this.scheduleRenew();
          } else {
            this.handleRefusal(reply.error);
          }
        },
        () => this.retryLater()
      )
      .finally(() => this.settle());
  }
}

/** Test support: forget every renderer connection (a page reload). */
export function resetDisplayDemandConnectionsForTests(): void {
  nextPane = 1;
  nextAttachment = 1;
}
