/**
 * #2626: renderer side of the experimental Recreate WebView action (macOS).
 * Rust claims one attempt when the user picks the app-menu item and disables
 * the item until the attempt ends; this renderer then prepares or defers it.
 *
 * Core keeps the account, selected room/thread, composer drafts, staged uploads
 * and the outbox across the swap. The renderer only has to:
 *
 * - prepare: refuse while a draft persist, a send, or attachment staging is in
 *   flight (deferral is recorded as an aggregate outcome; the old UI stays);
 * - hand over the in-memory viewport memory (live edge or event-relative
 *   anchor per timeline), which otherwise lives only in JavaScript;
 * - in the new renderer: take the handoff once, seed the viewport memory before
 *   the timeline mounts, catch up through the snapshot/replay path, keep the
 *   app hidden until the timeline has restored, then report aggregate timing.
 *
 * Nothing here carries message content; room and event ids stay in process
 * memory and never reach diagnostics.
 */

export type WebviewRecreatePhase =
  | "idle"
  | "preparing"
  | "tearing_down"
  | "creating"
  | "awaiting_renderer"
  | "failed_after_teardown";

export type WebviewRecreateDeferReason =
  | "draft_persistence_pending"
  | "send_in_flight"
  | "attachment_staging"
  | "not_ready";

export type WebviewRecreateRejection =
  | "unsupported"
  | "not_requested"
  | "already_running"
  | "stale_attempt"
  | "handoff_too_large";

export type ViewportRestorePath = "anchor" | "live_edge" | "no_timeline" | "timed_out";

/** Serialized `timelineViewportSessionMemory` entries. */
export type ViewportMemoryEntries = Array<[string, unknown]>;

export interface WebviewRecreateHandoff {
  accountTabId: string | null;
  roomId: string | null;
  threadRootEventId: string | null;
  viewport: ViewportMemoryEntries;
}

export interface WebviewRecreateCompletion {
  selectionMatched: boolean;
  viewportRestore: ViewportRestorePath;
  viewportEntries: number;
  revealMs: number;
}

/** Localized text for the native dialog shown if no new view can be created. */
export interface WebviewRecreateRecoveryLabels {
  title: string;
  message: string;
  retry: string;
  quit: string;
}

export interface WebviewRecreatePort {
  /** Release the menu claim; Rust shows `notice` natively. */
  recordDeferred(
    attempt: number,
    reason: WebviewRecreateDeferReason,
    notice: string
  ): Promise<void>;
  request(
    attempt: number,
    handoff: WebviewRecreateHandoff,
    recovery: WebviewRecreateRecoveryLabels
  ): Promise<number>;
  takeHandoff(): Promise<WebviewRecreateHandoff | null>;
  complete(completion: WebviewRecreateCompletion): Promise<boolean>;
}

export interface WebviewRecreateReadiness {
  /** Snapshot and account are ready for a renderer handoff. */
  ready: boolean;
  draftPersistencePending: boolean;
  sendInFlight: boolean;
  attachmentStaging: boolean;
}

/** The first reason that makes a swap unsafe right now, or null. */
export function webviewRecreateDeferReason(
  readiness: WebviewRecreateReadiness
): WebviewRecreateDeferReason | null {
  if (!readiness.ready) return "not_ready";
  if (readiness.sendInFlight) return "send_in_flight";
  if (readiness.attachmentStaging) return "attachment_staging";
  if (readiness.draftPersistencePending) return "draft_persistence_pending";
  return null;
}

export type WebviewRecreateRequestResult =
  | { kind: "accepted"; attempt: number }
  | { kind: "deferred"; reason: WebviewRecreateDeferReason }
  | { kind: "rejected"; reason: WebviewRecreateRejection | "failed" }
  | { kind: "busy" };

const REJECTIONS: readonly WebviewRecreateRejection[] = [
  "unsupported",
  "not_requested",
  "already_running",
  "stale_attempt",
  "handoff_too_large"
];

const RECREATE_MENU_ACTION_PREFIX = "recreateWebview:";
const RECREATE_FAILED_BEFORE_TEARDOWN_PREFIX = "recreateWebviewFailedBeforeTeardown:";

function parseAttemptPayload(payload: string, prefix: string): number | null {
  if (!payload.startsWith(prefix)) return null;
  const raw = payload.slice(prefix.length);
  if (!/^[1-9]\d*$/.test(raw)) return null;
  const attempt = Number(raw);
  return Number.isSafeInteger(attempt) ? attempt : null;
}

/** Parse a `"recreateWebview:<attempt>"` menu action payload, or null. */
export function parseWebviewRecreateMenuAction(payload: string): number | null {
  return parseAttemptPayload(payload, RECREATE_MENU_ACTION_PREFIX);
}

/** Parse a `"recreateWebviewFailedBeforeTeardown:<attempt>"` payload, or null. */
export function parseWebviewRecreateFailedBeforeTeardownAction(payload: string): number | null {
  return parseAttemptPayload(payload, RECREATE_FAILED_BEFORE_TEARDOWN_PREFIX);
}

export interface WebviewRecreateMenuPick {
  attempt: number;
  readiness: WebviewRecreateReadiness;
  captureHandoff: () => WebviewRecreateHandoff;
  notice: (reason: WebviewRecreateDeferReason) => string;
  recovery: () => WebviewRecreateRecoveryLabels;
}

/**
 * Answer one menu pick. Rust already refuses a second pick while an attempt
 * runs; the latch here additionally keeps this renderer from answering twice
 * while it is retiring, and is cleared if Rust reports `failed_before_teardown`.
 */
export function createWebviewRecreateRequester(port: WebviewRecreatePort) {
  let pendingAttempt: number | null = null;
  let acceptedAttempt: number | null = null;
  let releasedBeforeResolve: number | null = null;

  async function answerMenuPick(
    pick: WebviewRecreateMenuPick
  ): Promise<WebviewRecreateRequestResult> {
    if (pendingAttempt !== null || acceptedAttempt !== null) return { kind: "busy" };
    const deferral = webviewRecreateDeferReason(pick.readiness);
    if (deferral !== null) {
      await port
        .recordDeferred(pick.attempt, deferral, pick.notice(deferral))
        .catch(() => undefined);
      return { kind: "deferred", reason: deferral };
    }
    pendingAttempt = pick.attempt;
    releasedBeforeResolve = null;
    try {
      const attempt = await port.request(
        pick.attempt,
        pick.captureHandoff(),
        pick.recovery()
      );
      if (releasedBeforeResolve !== attempt) {
        // Stay busy while this renderer is retiring; Rust clears this if
        // teardown fails before closing the webview.
        acceptedAttempt = attempt;
      }
      return { kind: "accepted", attempt };
    } catch (error) {
      const reason = REJECTIONS.find((candidate) => candidate === error) ?? "failed";
      return { kind: "rejected", reason };
    } finally {
      pendingAttempt = null;
      releasedBeforeResolve = null;
    }
  }

  /** Clear the retiring latch when Rust reports `failed_before_teardown` for `attempt`. */
  function releaseFailedBeforeTeardown(attempt: number): boolean {
    if (acceptedAttempt === attempt) {
      acceptedAttempt = null;
      return true;
    }
    if (pendingAttempt === attempt) {
      releasedBeforeResolve = attempt;
      return true;
    }
    return false;
  }

  return Object.assign(answerMenuPick, { releaseFailedBeforeTeardown });
}

export function serializeViewportMemory(
  memory: ReadonlyMap<string, unknown>
): ViewportMemoryEntries {
  return [...memory.entries()];
}

function isViewportMemoryValue(value: unknown): boolean {
  if (typeof value !== "object" || value === null) return false;
  const mode = (value as { mode?: unknown }).mode;
  if (mode === "live-edge") return true;
  if (mode !== "anchor") return false;
  const anchor = (value as { anchor?: unknown }).anchor;
  if (typeof anchor !== "object" || anchor === null) return false;
  const { event_id, offset_px, updated_at_ms } = anchor as Record<string, unknown>;
  return (
    typeof event_id === "string" &&
    typeof offset_px === "number" &&
    Number.isFinite(offset_px) &&
    typeof updated_at_ms === "number"
  );
}

/** Seed `memory` from a handoff; malformed entries are dropped. */
export function restoreViewportMemory<T>(
  memory: Map<string, T>,
  entries: unknown
): number {
  if (!Array.isArray(entries)) return 0;
  let restored = 0;
  for (const entry of entries) {
    if (!Array.isArray(entry) || entry.length !== 2) continue;
    const [key, value] = entry as [unknown, unknown];
    if (typeof key !== "string" || !isViewportMemoryValue(value)) continue;
    memory.set(key, value as T);
    restored += 1;
  }
  return restored;
}

export function viewportRestorePathFromReentry(
  path: "dom" | "virtual_fallback" | "cleared_to_live_edge" | "live_edge"
): ViewportRestorePath {
  return path === "dom" || path === "virtual_fallback" ? "anchor" : "live_edge";
}

export const WEBVIEW_RECREATE_RESTORING_CLASS = "webview-recreate-restoring";
/** Upper bound for keeping the new renderer hidden while it restores. */
export const WEBVIEW_RECREATE_REVEAL_TIMEOUT_MS = 4_000;

interface BootState {
  handoff: WebviewRecreateHandoff;
  viewportEntries: number;
  startedAt: number;
  selection: { roomId: string | null; threadRootEventId: string | null } | null;
  reentry: ViewportRestorePath | null;
  finished: boolean;
  timer: ReturnType<typeof setTimeout> | null;
}

/**
 * The one boot of a recreated renderer. Module state on purpose: it is decided
 * before React renders and read by the snapshot loader and the timeline.
 */
export function createWebviewRecreateBoot(options: {
  port: WebviewRecreatePort;
  root: { classList: { add(name: string): void; remove(name: string): void } };
  now?: () => number;
  revealTimeoutMs?: number;
}) {
  const now = options.now ?? (() => Date.now());
  let state: BootState | null = null;

  function finish(viewportRestore: ViewportRestorePath): void {
    if (!state || state.finished) return;
    state.finished = true;
    if (state.timer !== null) {
      clearTimeout(state.timer);
      state.timer = null;
    }
    options.root.classList.remove(WEBVIEW_RECREATE_RESTORING_CLASS);
    const handoff = state.handoff;
    const selection = state.selection;
    const completion: WebviewRecreateCompletion = {
      selectionMatched:
        selection !== null &&
        selection.roomId === handoff.roomId &&
        selection.threadRootEventId === handoff.threadRootEventId,
      viewportRestore,
      viewportEntries: state.viewportEntries,
      revealMs: Math.max(0, Math.round(now() - state.startedAt))
    };
    void options.port.complete(completion).catch(() => undefined);
  }

  function maybeFinish(): void {
    if (!state || state.finished || state.selection === null) return;
    if (state.selection.roomId === null) {
      finish("no_timeline");
      return;
    }
    if (state.reentry !== null) finish(state.reentry);
  }

  return {
    /** Take the handoff (once) and seed viewport memory. Never throws. */
    async load<T>(viewportMemory: Map<string, T>): Promise<boolean> {
      let handoff: WebviewRecreateHandoff | null = null;
      try {
        handoff = await options.port.takeHandoff();
      } catch {
        handoff = null;
      }
      if (!handoff) return false;
      const viewportEntries = restoreViewportMemory(viewportMemory, handoff.viewport);
      options.root.classList.add(WEBVIEW_RECREATE_RESTORING_CLASS);
      state = {
        handoff,
        viewportEntries,
        startedAt: now(),
        selection: null,
        reentry: null,
        finished: false,
        timer: null
      };
      return true;
    },
    /** True until the recreated renderer has been revealed. */
    pending(): boolean {
      return state !== null && !state.finished;
    },
    /** The caught-up snapshot was applied with this selection. */
    snapshotApplied(selection: { roomId: string | null; threadRootEventId: string | null }): void {
      if (!state || state.finished || state.selection !== null) return;
      state.selection = selection;
      maybeFinish();
      if (!state.finished && state.timer === null) {
        state.timer = setTimeout(
          () => finish("timed_out"),
          options.revealTimeoutMs ?? WEBVIEW_RECREATE_REVEAL_TIMEOUT_MS
        );
      }
    },
    /** The initial resync snapshot failed; reveal immediately so the UI is not stuck hidden. */
    snapshotFailed(): void {
      if (!state || state.finished) return;
      finish("timed_out");
    },
    /** The timeline decided its first viewport (anchor or live edge). */
    timelineRestored(path: ViewportRestorePath): void {
      if (!state || state.finished || state.reentry !== null) return;
      state.reentry = path;
      maybeFinish();
    }
  };
}

export type WebviewRecreateBoot = ReturnType<typeof createWebviewRecreateBoot>;
