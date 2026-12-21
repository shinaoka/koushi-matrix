// @vitest-environment jsdom

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { webviewRecreateBoot } from "../backend/tauri/webviewRecreatePort";
import { focusedTimelineKey, roomTimelineKey } from "../domain/coreEvents";
import {
  applyTimelineEvent,
  createTimelineStore,
  timelineStoreKeyId
} from "../domain/timelineStore";
import { restoreViewportMemory } from "../domain/webviewRecreate";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";
import { timelineViewportSessionMemory } from "./timeline/TimelineViewportAnchors";
import { baseTransport, message } from "./timelineViewTestSupport";

const ROOM_ID = "!room:example.invalid";
const KEY = roomTimelineKey("@reader:example.invalid", ROOM_ID);
const FIRST_EVENT = "$first:example.invalid";
const SECOND_EVENT = "$second:example.invalid";

function timelineStoreWithMessages() {
  return applyTimelineEvent(createTimelineStore(), {
    InitialItems: {
      key: KEY,
      generation: 1,
      actor_generation: 1,
      request_id: null,
      items: [
        message(FIRST_EVENT, "Synthetic first message"),
        message(SECOND_EVENT, "Synthetic latest message")
      ]
    }
  });
}

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  vi.restoreAllMocks();
});

describe("TimelineView webview-recreate restore handoff (#2626)", () => {
  it("reports live_edge on a fresh mount without a saved anchor", () => {
    const timelineRestored = vi.spyOn(webviewRecreateBoot, "timelineRestored");
    restoreViewportMemory(timelineViewportSessionMemory, [
      [timelineStoreKeyId(KEY), { mode: "live-edge" }]
    ]);

    render(
      <TimelineView
        timelineKey={KEY}
        roomId={ROOM_ID}
        transport={baseTransport({})}
        timelineStore={timelineStoreWithMessages()}
        onReply={vi.fn()}
      />
    );

    expect(timelineRestored).toHaveBeenCalledWith("live_edge");
    expect(timelineRestored.mock.calls.every(([path]) => path === "live_edge")).toBe(true);
  });

  it("reports anchor on a fresh mount when a seeded anchor matches a rendered row", () => {
    const timelineRestored = vi.spyOn(webviewRecreateBoot, "timelineRestored");
    restoreViewportMemory(timelineViewportSessionMemory, [
      [
        timelineStoreKeyId(KEY),
        {
          mode: "anchor",
          anchor: {
            event_id: FIRST_EVENT,
            edge: "bottom",
            offset_px: 0,
            updated_at_ms: Date.now()
          }
        }
      ]
    ]);

    render(
      <TimelineView
        timelineKey={KEY}
        roomId={ROOM_ID}
        transport={baseTransport({})}
        timelineStore={timelineStoreWithMessages()}
        onReply={vi.fn()}
      />
    );

    expect(timelineRestored).toHaveBeenCalledWith("anchor");
    expect(timelineRestored.mock.calls.every(([path]) => path === "anchor")).toBe(true);
  });

  it("reports anchor on a fresh mount of a focused timeline", () => {
    const timelineRestored = vi.spyOn(webviewRecreateBoot, "timelineRestored");
    const focusedKey = focusedTimelineKey("@reader:example.invalid", ROOM_ID, FIRST_EVENT);
    const store = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        key: focusedKey,
        generation: 1,
        actor_generation: 1,
        request_id: null,
        items: [
          message(FIRST_EVENT, "Synthetic focused target"),
          message(SECOND_EVENT, "Synthetic newer message")
        ]
      }
    });
    const scrollIntoView = vi.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView
    });

    render(
      <TimelineView
        timelineKey={focusedKey}
        roomId={ROOM_ID}
        transport={baseTransport({})}
        timelineStore={store}
        onReply={vi.fn()}
      />
    );

    expect(timelineRestored).toHaveBeenCalledWith("anchor");
    expect(timelineRestored.mock.calls.every(([path]) => path === "anchor")).toBe(true);
  });

  it("reports live_edge on a fresh mount of an initialized empty room", () => {
    const timelineRestored = vi.spyOn(webviewRecreateBoot, "timelineRestored");
    const emptyStore = applyTimelineEvent(createTimelineStore(), {
      InitialItems: {
        key: KEY,
        generation: 1,
        actor_generation: 1,
        request_id: null,
        items: []
      }
    });

    render(
      <TimelineView
        timelineKey={KEY}
        roomId={ROOM_ID}
        transport={baseTransport({})}
        timelineStore={emptyStore}
        onReply={vi.fn()}
      />
    );

    expect(timelineRestored).toHaveBeenCalledWith("live_edge");
    expect(timelineRestored.mock.calls.every(([path]) => path === "live_edge")).toBe(true);
  });
});
