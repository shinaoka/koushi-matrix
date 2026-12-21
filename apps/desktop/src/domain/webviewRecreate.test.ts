import { afterEach, describe, expect, test, vi } from "vitest";

import {
  WEBVIEW_RECREATE_RESTORING_CLASS,
  createWebviewRecreateBoot,
  createWebviewRecreateRequester,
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
    requests: [] as WebviewRecreateHandoff[],
    deferred: [] as string[],
    completions: [] as WebviewRecreateCompletion[]
  };
  let pendingHandoff: WebviewRecreateHandoff | null = null;
  const port: WebviewRecreatePort = {
    recordDeferred: async (reason, notice) => {
      calls.deferred.push(`${reason}:${notice}`);
    },
    request: async (value) => {
      calls.requests.push(value);
      pendingHandoff = value;
      return calls.requests.length;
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

function pick(readiness: WebviewRecreateReadiness, capture: () => WebviewRecreateHandoff = () => handoff()) {
  return { readiness, captureHandoff: capture, notice: (reason: string) => `notice(${reason})`, recovery: () => RECOVERY };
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

  test("a deferral never asks Rust for a swap and is recorded once", async () => {
    const { port, calls } = fakePort();
    const request = createWebviewRecreateRequester(port);
    const capture = vi.fn(() => handoff());
    const result = await request(pick({ ...READY, draftPersistencePending: true }, capture));
    expect(result).toEqual({ kind: "deferred", reason: "draft_persistence_pending" });
    expect(capture).not.toHaveBeenCalled();
    expect(calls.requests).toHaveLength(0);
    // Rust releases the menu claim and shows the localized notice.
    expect(calls.deferred).toEqual([
      "draft_persistence_pending:notice(draft_persistence_pending)"
    ]);
  });

  test("repeated menu picks answered by one renderer send exactly one swap request", async () => {
    let release: (attempt: number) => void = () => undefined;
    const { port, calls } = fakePort({
      request: (value) => {
        calls.requests.push(value);
        return new Promise<number>((resolve) => {
          release = resolve;
        });
      }
    });
    const request = createWebviewRecreateRequester(port);
    const first = request(pick(READY));
    const second = await request(pick(READY));
    expect(second).toEqual({ kind: "busy" });
    release(1);
    expect(await first).toEqual({ kind: "accepted", attempt: 1 });
    // The accepted renderer is being retired; it never sends again.
    expect(await request(pick(READY))).toEqual({ kind: "busy" });
    expect(calls.requests).toHaveLength(1);
  });

  test("a Rust rejection leaves the old renderer usable and retryable", async () => {
    let fail = true;
    const { port, calls } = fakePort();
    const base = port.request;
    port.request = async (value, recovery) => {
      if (fail) throw "already_running";
      return base(value, recovery);
    };
    const request = createWebviewRecreateRequester(port);
    expect(await request(pick(READY))).toEqual({ kind: "rejected", reason: "already_running" });
    fail = false;
    expect(await request(pick(READY))).toEqual({ kind: "accepted", attempt: 1 });
    expect(calls.requests).toHaveLength(1);
  });
});

describe("no send replay across the swap (#2626)", () => {
  test("the handoff carries selection and viewport only, never composer or send state", async () => {
    const { port, calls } = fakePort();
    const request = createWebviewRecreateRequester(port);
    await request(pick(READY));
    expect(Object.keys(calls.requests[0]).sort()).toEqual([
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

  test("a timeline that never settles is revealed by the bounded timeout", async () => {
    vi.useFakeTimers();
    const { port, calls, seed } = fakePort();
    seed(handoff({ threadRootEventId: "$root" }));
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root, revealTimeoutMs: 100 });
    await boot.load(new Map());
    boot.snapshotApplied({ roomId: "!room:example.test", threadRootEventId: null });
    expect(classes.size).toBe(1);
    vi.advanceTimersByTime(100);
    expect(classes.size).toBe(0);
    await Promise.resolve();
    expect(calls.completions[0]).toMatchObject({ selectionMatched: false, viewportRestore: "timed_out" });
  });

  test("a failing handoff read boots normally", async () => {
    const { port } = fakePort({ takeHandoff: async () => Promise.reject(new Error("ipc")) });
    const { root, classes } = fakeRoot();
    const boot = createWebviewRecreateBoot({ port, root });
    expect(await boot.load(new Map())).toBe(false);
    expect(classes.size).toBe(0);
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
