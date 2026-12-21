import { afterEach, describe, expect, test, vi } from "vitest";

import {
  WEBVIEW_RECREATE_RESTORING_CLASS,
  createWebviewRecreateBoot,
  createWebviewRecreateRequester,
  parseWebviewRecreateFailedBeforeTeardownAction,
  parseWebviewRecreateMenuAction,
  restoreViewportMemory,
  serializeViewportMemory,
  viewportRestorePathFromReentry,
  webviewRecreateDeferReason,
  type WebviewRecreateCompletion,
  type WebviewRecreateHandoff,
  type WebviewRecreatePort,
  type WebviewRecreateReadiness
} from "./webviewRecreate";
import { catalogs } from "../i18n/messages";

const READY: WebviewRecreateReadiness = {
  ready: true,
  draftPersistencePending: false,
  sendInFlight: false,
  attachmentStaging: false
};

const ANCHOR = {
  mode: "anchor",
  anchor: { event_id: "$synthetic", edge: "bottom", offset_px: -12, updated_at_ms: 1 }
};

function handoff(overrides: Partial<WebviewRecreateHandoff> = {}): WebviewRecreateHandoff {
  return {
    accountTabId: "tab-1",
    roomId: "!room:example.test",
    threadRootEventId: null,
    viewport: [
      ["room-key", ANCHOR],
      ["other-key", { mode: "live-edge" }]
    ],
    ...overrides
  };
}

function fakePort(overrides: Partial<WebviewRecreatePort> = {}) {
  const calls = {
    requests: [] as Array<{ attempt: number; handoff: WebviewRecreateHandoff }>,
    deferred: [] as string[],
    completions: [] as WebviewRecreateCompletion[]
  };
  let pendingHandoff: WebviewRecreateHandoff | null = null;
  const port: WebviewRecreatePort = {
    recordDeferred: async (attempt, reason, notice) => {
      calls.deferred.push(`${attempt}:${reason}:${notice}`);
    },
    request: async (attempt, value) => {
      calls.requests.push({ attempt, handoff: value });
      pendingHandoff = value;
      return attempt;
    },
    takeHandoff: async () => {
      const value = pendingHandoff;
      pendingHandoff = null;
      return value;
    },
    complete: async (completion) => {
      calls.completions.push(completion);
      return true;
    },
    ...overrides
  };
  return { port, calls, seed: (value: WebviewRecreateHandoff) => (pendingHandoff = value) };
}

const RECOVERY = { title: "t", message: "m", retry: "r", quit: "q" };

function pick(
  readiness: WebviewRecreateReadiness,
  capture: () => WebviewRecreateHandoff = () => handoff(),
  attempt = 1
) {
  return {
    attempt,
    readiness,
    captureHandoff: capture,
    notice: (reason: string) => `notice(${reason})`,
    recovery: () => RECOVERY
  };
}

function fakeRoot() {
  const classes = new Set<string>();
  return {
    classes,
    root: { classList: { add: (name: string) => classes.add(name), remove: (name: string) => classes.delete(name) } }
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("webview recreate preparation (#2626)", () => {
  test.each([
    [{ ...READY, ready: false }, "not_ready"],
    [{ ...READY, sendInFlight: true }, "send_in_flight"],
    [{ ...READY, attachmentStaging: true }, "attachment_staging"],
    [{ ...READY, draftPersistencePending: true }, "draft_persistence_pending"],
    [READY, null]
  ] as const)("defers unsafe states %#", (readiness, reason) => {
    expect(webviewRecreateDeferReason(readiness)).toBe(reason);
  });

  test("parses claimed attempt numbers from menu action payloads", () => {
    expect(parseWebviewRecreateMenuAction("recreateWebview:1")).toBe(1);
    expect(parseWebviewRecreateMenuAction("recreateWebview:42")).toBe(42);
    expect(parseWebviewRecreateMenuAction("recreateWebview")).toBeNull();
    expect(parseWebviewRecreateMenuAction("recreateWebview:0")).toBeNull();
    expect(parseWebviewRecreateMenuAction("recreateWebview:-1")).toBeNull();
    expect(parseWebviewRecreateMenuAction("recreateWebview:1a")).toBeNull();
    expect(parseWebviewRecreateMenuAction("checkForUpdates")).toBeNull();

    expect(
      parseWebviewRecreateFailedBeforeTeardownAction("recreateWebviewFailedBeforeTeardown:3")
    ).toBe(3);
    expect(
      parseWebviewRecreateFailedBeforeTeardownAction("recreateWebviewFailedBeforeTeardown:0")
    ).toBeNull();
    expect(parseWebviewRecreateFailedBeforeTeardownAction("recreateWebview:3")).toBeNull();
  });

  test("a deferral never asks Rust for a swap and is recorded once with the attempt", async () => {
    const { port, calls } = fakePort();
    const request = createWebviewRecreateRequester(port);
    const capture = vi.fn(() => handoff());
    const result = await request(pick({ ...READY, draftPersistencePending: true }, capture, 7));
    expect(result).toEqual({ kind: "deferred", reason: "draft_persistence_pending" });
    expect(capture).not.toHaveBeenCalled();
    expect(calls.requests).toHaveLength(0);
    // Rust releases the menu claim and shows the localized notice.
    expect(calls.deferred).toEqual([
      "7:draft_persistence_pending:notice(draft_persistence_pending)"
    ]);
  });

  test("repeated menu picks answered by one renderer send exactly one swap request", async () => {
    let release: (attempt: number) => void = () => undefined;
    const { port, calls } = fakePort({
      request: (attempt, value) => {
        calls.requests.push({ attempt, handoff: value });
        return new Promise<number>((resolve) => {
          release = resolve;
        });
      }
    });
    const request = createWebviewRecreateRequester(port);
    const first = request(pick(READY, undefined, 3));
    const second = await request(pick(READY, undefined, 4));
    expect(second).toEqual({ kind: "busy" });
    release(3);
    expect(await first).toEqual({ kind: "accepted", attempt: 3 });
    // The accepted renderer is being retired; it never sends again.
    expect(await request(pick(READY, undefined, 5))).toEqual({ kind: "busy" });
    expect(calls.requests).toHaveLength(1);
    expect(calls.requests[0].attempt).toBe(3);
  });

  test("a Rust rejection leaves the old renderer usable and retryable", async () => {
    let fail = true;
    const { port, calls } = fakePort();
    const base = port.request;
    port.request = async (attempt, value, recovery) => {
      if (fail) throw "stale_attempt";
      return base(attempt, value, recovery);
    };
    const request = createWebviewRecreateRequester(port);
    expect(await request(pick(READY, undefined, 1))).toEqual({
      kind: "rejected",
      reason: "stale_attempt"
    });
    fail = false;
    expect(await request(pick(READY, undefined, 2))).toEqual({ kind: "accepted", attempt: 2 });
    expect(calls.requests).toHaveLength(1);
    expect(calls.requests[0].attempt).toBe(2);
  });

  test("a late failed_before_teardown after Ok releases the surviving renderer for retry", async () => {
    const { port, calls } = fakePort();
    const request = createWebviewRecreateRequester(port);

    // First attempt is accepted by Rust, so the renderer latches busy while retiring.
    expect(await request(pick(READY, undefined, 1))).toEqual({ kind: "accepted", attempt: 1 });
    expect(await request(pick(READY, undefined, 2))).toEqual({ kind: "busy" });

    // Stale/wrong attempt resets are ignored.
    expect(request.releaseFailedBeforeTeardown(99)).toBe(false);
    expect(await request(pick(READY, undefined, 2))).toEqual({ kind: "busy" });

    // Rust reports retire_main_webview() failed for attempt 1: the surviving old
    // renderer clears its busy latch and admits the next menu pick.
    const parsed = parseWebviewRecreateFailedBeforeTeardownAction(
      "recreateWebviewFailedBeforeTeardown:1"
    );
    expect(parsed).toBe(1);
    expect(request.releaseFailedBeforeTeardown(parsed!)).toBe(true);

    expect(await request(pick(READY, undefined, 2))).toEqual({ kind: "accepted", attempt: 2 });
    expect(calls.requests.map((entry) => entry.attempt)).toEqual([1, 2]);
    // A late stale reset for attempt 1 does not unlock attempt 2.
    expect(request.releaseFailedBeforeTeardown(1)).toBe(false);
    expect(await request(pick(READY, undefined, 3))).toEqual({ kind: "busy" });
  });

  test("a failed_before_teardown arriving before request resolves still leaves retry open", async () => {
    let resolveRequest: (attempt: number) => void = () => undefined;
    let firstCall = true;
    const { port, calls } = fakePort({
      request: (attempt, value) => {
        calls.requests.push({ attempt, handoff: value });
        if (firstCall) {
          firstCall = false;
          return new Promise<number>((resolve) => {
            resolveRequest = resolve;
          });
        }
        return Promise.resolve(attempt);
      }
    });
    const request = createWebviewRecreateRequester(port);
    const first = request(pick(READY, undefined, 1));
    expect(request.releaseFailedBeforeTeardown(1)).toBe(true);
    resolveRequest(1);
    expect(await first).toEqual({ kind: "accepted", attempt: 1 });
    expect(await request(pick(READY, undefined, 2))).toEqual({ kind: "accepted", attempt: 2 });
    expect(calls.requests.map((entry) => entry.attempt)).toEqual([1, 2]);
  });
});

describe("no send replay across the swap (#2626)", () => {
  test("the handoff carries selection and viewport only, never composer or send state", async () => {
    const { port, calls } = fakePort();
    const request = createWebviewRecreateRequester(port);
    await request(pick(READY));
    expect(Object.keys(calls.requests[0].handoff).sort()).toEqual([
      "accountTabId",
      "roomId",
      "threadRootEventId",
      "viewport"
    ]);
  });

  test("the restored renderer never issues a swap request or a send on its own", async () => {
    const { port, calls, seed } = fakePort();
    const request = vi.spyOn(port, "request");
    seed(handoff());
    const { root } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root });
    await boot.load(new Map());
    boot.snapshotApplied({ roomId: "!room:example.test", threadRootEventId: null });
    boot.timelineRestored("live_edge");
    await Promise.resolve();
    expect(request).not.toHaveBeenCalled();
    expect(calls.completions).toHaveLength(1);
  });
});

describe("viewport memory handoff (#2626)", () => {
  test("round-trips live-edge and event-relative anchors and drops malformed entries", () => {
    const source = new Map<string, unknown>([
      ["room-key", ANCHOR],
      ["other-key", { mode: "live-edge" }]
    ]);
    const target = new Map<string, unknown>();
    const entries = [
      ...serializeViewportMemory(source),
      ["bad-mode", { mode: "free" }],
      ["bad-anchor", { mode: "anchor", anchor: { event_id: 3 } }],
      [42, { mode: "live-edge" }],
      "garbage"
    ];
    expect(restoreViewportMemory(target, entries)).toBe(2);
    expect([...target.entries()]).toEqual([...source.entries()]);
    expect(restoreViewportMemory(target, null)).toBe(2 - 2);
  });

  test("maps timeline re-entry paths to aggregate restore tokens", () => {
    expect(viewportRestorePathFromReentry("dom")).toBe("anchor");
    expect(viewportRestorePathFromReentry("virtual_fallback")).toBe("anchor");
    expect(viewportRestorePathFromReentry("live_edge")).toBe("live_edge");
    expect(viewportRestorePathFromReentry("cleared_to_live_edge")).toBe("live_edge");
  });
});

describe("recreated renderer boot (#2626)", () => {
  test("an ordinary boot finds no handoff and stays visible", async () => {
    const { port, calls } = fakePort();
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root });
    const memory = new Map<string, unknown>();
    expect(await boot.load(memory)).toBe(false);
    expect(boot.pending()).toBe(false);
    expect(classes.size).toBe(0);
    boot.snapshotApplied({ roomId: "!room:example.test", threadRootEventId: null });
    boot.timelineRestored("anchor");
    expect(calls.completions).toHaveLength(0);
  });

  test("seeds viewport memory, hides until restored, and reports once", async () => {
    const { port, calls, seed } = fakePort();
    seed(handoff());
    const { root, classes } = fakeRoot();
    let now = 1_000;
    const boot = createWebviewRecreateBoot({ port, root, now: () => now });
    const memory = new Map<string, unknown>();
    expect(await boot.load(memory)).toBe(true);
    expect(memory.get("room-key")).toEqual(ANCHOR);
    expect(boot.pending()).toBe(true);
    expect(classes.has(WEBVIEW_RECREATE_RESTORING_CLASS)).toBe(true);

    boot.timelineRestored("anchor");
    expect(classes.has(WEBVIEW_RECREATE_RESTORING_CLASS)).toBe(true);
    now = 1_250;
    boot.snapshotApplied({ roomId: "!room:example.test", threadRootEventId: null });
    expect(classes.has(WEBVIEW_RECREATE_RESTORING_CLASS)).toBe(false);
    expect(boot.pending()).toBe(false);
    await Promise.resolve();
    expect(calls.completions).toEqual([
      { selectionMatched: true, viewportRestore: "anchor", viewportEntries: 2, revealMs: 250 }
    ]);

    // Later room switches and a reload of this renderer report nothing more.
    boot.timelineRestored("live_edge");
    expect(await createWebviewRecreateBoot({ port, root }).load(new Map())).toBe(false);
    expect(calls.completions).toHaveLength(1);
  });

  test("no selected room reveals immediately", async () => {
    const { port, calls, seed } = fakePort();
    seed(handoff({ roomId: null, viewport: [] }));
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root });
    await boot.load(new Map());
    boot.snapshotApplied({ roomId: null, threadRootEventId: null });
    expect(classes.size).toBe(0);
    await Promise.resolve();
    expect(calls.completions[0]).toMatchObject({ selectionMatched: true, viewportRestore: "no_timeline" });
  });

  test("no reveal timeout fires while resyncSnapshot is pending; it starts on snapshotApplied", async () => {
    vi.useFakeTimers();
    const { port, calls, seed } = fakePort();
    seed(handoff({ threadRootEventId: "$root" }));
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root, revealTimeoutMs: 100 });
    await boot.load(new Map());

    // Waiting on resyncSnapshot longer than the reveal bound must not time out.
    vi.advanceTimersByTime(1_000);
    expect(boot.pending()).toBe(true);
    expect(classes.has(WEBVIEW_RECREATE_RESTORING_CLASS)).toBe(true);
    expect(calls.completions).toHaveLength(0);

    // Once the first snapshot is applied, a timeline that never reports times out.
    boot.snapshotApplied({ roomId: "!room:example.test", threadRootEventId: null });
    vi.advanceTimersByTime(99);
    expect(boot.pending()).toBe(true);
    expect(classes.size).toBe(1);
    expect(calls.completions).toHaveLength(0);

    vi.advanceTimersByTime(1);
    expect(boot.pending()).toBe(false);
    expect(classes.size).toBe(0);
    await Promise.resolve();
    expect(calls.completions).toHaveLength(1);
    expect(calls.completions[0]).toMatchObject({
      selectionMatched: false,
      viewportRestore: "timed_out"
    });
  });

  test("a failing handoff read boots normally", async () => {
    const { port } = fakePort({ takeHandoff: async () => Promise.reject(new Error("ipc")) });
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root });
    expect(await boot.load(new Map())).toBe(false);
    expect(classes.size).toBe(0);
  });

  test("no timer runs before load() and a failed initial snapshot reveals immediately", async () => {
    vi.useFakeTimers();
    const { port, calls, seed } = fakePort();
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root, revealTimeoutMs: 100 });

    // Before load(), advancing timers does nothing.
    vi.advanceTimersByTime(1_000);
    expect(boot.pending()).toBe(false);
    expect(calls.completions).toHaveLength(0);

    seed(handoff());
    expect(await boot.load(new Map())).toBe(true);
    expect(classes.has(WEBVIEW_RECREATE_RESTORING_CLASS)).toBe(true);
    boot.snapshotFailed();
    expect(boot.pending()).toBe(false);
    expect(classes.size).toBe(0);
    await Promise.resolve();
    expect(calls.completions).toHaveLength(1);
    expect(calls.completions[0]).toMatchObject({ viewportRestore: "timed_out" });
  });
});

describe("app menu label (#2626)", () => {
  test("marks the item experimental in English and Japanese", () => {
    expect(catalogs.en["menu.recreateWebview"]).toBe("Recreate WebView (Experimental)");
    expect(catalogs.ja["menu.recreateWebview"]).toBe("WebView を作り直す（実験機能）");
    // The running state is shown by disabling the item, not by relabelling it.
    for (const catalog of Object.values(catalogs)) {
      expect(catalog["menu.recreateWebview"]).not.toMatch(/running|実行中/i);
    }
  });
});
