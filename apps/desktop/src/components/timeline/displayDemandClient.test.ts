import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { roomTimelineKey } from "../../domain/coreEvents";
import {
  TIMELINE_DEMAND_RENEW_AFTER_MS,
  TIMELINE_DEMAND_SET_ENTRIES_MAX,
  type DisplayDemandPort,
  type ReplaceDisplayDemand
} from "../../domain/displayDemand";
import { FakeDisplayDemandCore } from "../../test/fakeDisplayDemandCore";
import {
  DisplayDemandViewClient,
  allocateDisplayDemandPane,
  resetDisplayDemandConnectionsForTests,
  type DisplayDemandSlot
} from "./displayDemandClient";

const KEY = roomTimelineKey("@user:example.invalid", "!room:example.invalid");

function slot(row: string, sourceEventId = `$quoted-${row}:example.invalid`): DisplayDemandSlot {
  return { row, slot: "quote", sourceEventId, sourceRevision: 7, purpose: "quoteThumbnail" };
}

/** A port backed by the headless Core stand-in, with call recording. */
function fakePort() {
  const demanded: string[] = [];
  const released: string[] = [];
  const core = new FakeDisplayDemandCore({
    quoteDemanded: (_room, id) => demanded.push(id),
    quoteReleased: (id) => released.push(id)
  });
  const calls = { open: 0, renew: 0, close: 0, replaces: [] as ReplaceDisplayDemand[] };
  const port: DisplayDemandPort = {
    beginRendererConnection: async () => core.handle("begin_display_renderer_connection", {}) as string,
    openView: async (request) => {
      calls.open += 1;
      return core.handle("open_display_view", { request }) as never;
    },
    replace: async (request) => {
      calls.replaces.push(request);
      return core.handle("replace_display_demand", { request }) as never;
    },
    renew: async (request) => {
      calls.renew += 1;
      return core.handle("renew_display_view", { request }) as never;
    },
    close: async (request) => {
      calls.close += 1;
      return core.handle("close_display_view", { request }) as boolean;
    },
    openMediaHandle: async () => ({ kind: "unavailable", validity: "unknown" }),
    closeMediaHandle: async () => false
  };
  return { port, core, calls, demanded, released };
}

function client(port: DisplayDemandPort) {
  return new DisplayDemandViewClient({
    port,
    pane: allocateDisplayDemandPane(),
    timelineKey: KEY,
    actorGeneration: 1,
    timelineGeneration: 1
  });
}

async function flush() {
  for (let index = 0; index < 20; index += 1) await Promise.resolve();
}

beforeEach(() => {
  vi.useFakeTimers();
  resetDisplayDemandConnectionsForTests();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("display demand view client (#2545)", () => {
  it("opens a view, sends the full set, and renews after 20 s without a replace", async () => {
    const { port, calls, demanded } = fakePort();
    const view = client(port);
    view.setSlots([slot("a"), slot("b")]);
    await flush();
    expect(calls.open).toBe(1);
    expect(calls.replaces.at(-1)?.entries.map((entry) => entry.slot.row)).toEqual(["a", "b"]);
    expect(demanded).toEqual(["$quoted-a:example.invalid", "$quoted-b:example.invalid"]);

    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS - 1);
    await flush();
    expect(calls.renew).toBe(0);
    vi.advanceTimersByTime(1);
    await flush();
    expect(calls.renew).toBe(1);
    // An accepted replace restarts the 20 s.
    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS / 2);
    view.setSlots([slot("a")]);
    await flush();
    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS - 1);
    await flush();
    expect(calls.renew).toBe(1);
    view.dispose();
  });

  it("an empty pane still holds its view and renews it", async () => {
    const { port, calls } = fakePort();
    const view = client(port);
    view.setSlots([]);
    await flush();
    expect(calls.replaces).toHaveLength(1);
    expect(calls.replaces[0]?.entries).toEqual([]);
    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS);
    await flush();
    expect(calls.renew).toBe(1);
    view.dispose();
  });

  it("silently reopens an expired view and resends the set under fresh attachments", async () => {
    const { port, core, calls, demanded } = fakePort();
    const view = client(port);
    view.setSlots([slot("a")]);
    await flush();
    const firstView = view.currentView();
    const firstAttachment = view.attachmentOf("a", "quote");
    // Core expired the view (for example after a sleep).
    core.reset();
    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS);
    await flush();
    expect(view.currentView()).not.toBeNull();
    expect(view.currentView()).not.toBe(firstView);
    expect(view.attachmentOf("a", "quote")).not.toBe(firstAttachment);
    expect(calls.replaces.at(-1)?.entries.map((entry) => entry.slot.row)).toEqual(["a"]);
    expect(demanded).toEqual(["$quoted-a:example.invalid", "$quoted-a:example.invalid"]);
    view.dispose();
  });

  it("keeps one operation in flight and sends only the latest pending set", async () => {
    const { port } = fakePort();
    const sent: ReplaceDisplayDemand[] = [];
    let release: () => void = () => undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const replace = port.replace;
    let gated = true;
    port.replace = async (request) => {
      sent.push(request);
      if (gated) {
        gated = false;
        await gate;
      }
      return replace(request);
    };
    const view = client(port);
    view.setSlots([slot("a")]);
    await flush();
    view.setSlots([slot("b")]);
    view.setSlots([slot("c")]);
    await flush();
    expect(sent.map((request) => request.entries.map((entry) => entry.slot.row))).toEqual([
      ["a"]
    ]);
    release();
    await flush();
    expect(sent.map((request) => request.entries.map((entry) => entry.slot.row))).toEqual([
      ["a"],
      ["c"]
    ]);
    expect(sent.map((request) => request.revision)).toEqual(["1", "2"]);
    view.dispose();
  });

  it("caps the set in viewport order", async () => {
    const { port, calls } = fakePort();
    const view = client(port);
    view.setSlots(
      Array.from({ length: TIMELINE_DEMAND_SET_ENTRIES_MAX + 10 }, (_, index) => slot(`r${index}`))
    );
    await flush();
    const entries = calls.replaces.at(-1)?.entries ?? [];
    expect(entries).toHaveLength(TIMELINE_DEMAND_SET_ENTRIES_MAX);
    expect(entries[0]?.slot.row).toBe("r0");
    expect(entries.at(-1)?.slot.row).toBe(`r${TIMELINE_DEMAND_SET_ENTRIES_MAX - 1}`);
    view.dispose();
  });

  it("gives a slot that leaves and returns a fresh attachment, and keeps it while it stays", async () => {
    const { port, released } = fakePort();
    const view = client(port);
    view.setSlots([slot("a")]);
    await flush();
    const first = view.attachmentOf("a", "quote");
    view.setSlots([slot("a"), slot("b")]);
    await flush();
    expect(view.attachmentOf("a", "quote")).toBe(first);
    view.setSlots([]);
    await flush();
    expect(view.attachmentOf("a", "quote")).toBeNull();
    expect(released).toEqual(["$quoted-a:example.invalid", "$quoted-b:example.invalid"]);
    view.setSlots([slot("a")]);
    await flush();
    expect(view.attachmentOf("a", "quote")).not.toBeNull();
    expect(view.attachmentOf("a", "quote")).not.toBe(first);
    // A changed source on the same slot is a new attachment too.
    const before = view.attachmentOf("a", "quote");
    view.setSlots([slot("a", "$other:example.invalid")]);
    await flush();
    expect(view.attachmentOf("a", "quote")).not.toBe(before);
    view.dispose();
  });

  it("does not spin on a port that answers with something other than a reply", async () => {
    const { port, calls } = fakePort();
    port.openView = async () => {
      calls.open += 1;
      return undefined as never;
    };
    const view = client(port);
    view.setSlots([slot("a")]);
    await flush();
    await flush();
    expect(calls.open).toBe(1);
    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS);
    await flush();
    expect(calls.open).toBe(2);
    view.dispose();
  });

  it("backs off when Core keeps refusing the open", async () => {
    const { port, calls } = fakePort();
    port.openView = async () => {
      calls.open += 1;
      return { kind: "refused", error: "viewCapacity" };
    };
    const view = client(port);
    view.setSlots([slot("a")]);
    await flush();
    await flush();
    expect(calls.open).toBe(1);
    view.dispose();
  });

  it("closes its view on dispose, releasing the grants", async () => {
    const { port, calls, released } = fakePort();
    const view = client(port);
    view.setSlots([slot("a")]);
    await flush();
    view.dispose();
    await flush();
    expect(calls.close).toBe(1);
    expect(released).toEqual(["$quoted-a:example.invalid"]);
    vi.advanceTimersByTime(TIMELINE_DEMAND_RENEW_AFTER_MS * 3);
    await flush();
    expect(calls.renew).toBe(0);
  });
});
