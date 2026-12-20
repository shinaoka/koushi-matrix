// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { observeSettledReplyEnds } from "./settledReplyVisibility";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, "elementFromPoint");
  document.body.replaceChildren();
});

it("reports only the reply still visible after scrolling settles, and stops on disposal", () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const root = document.createElement("div");
  root.innerHTML = '<article><i data-thread-reply-end="old"></i></article><article><i data-thread-reply-end="new"></i></article>';
  document.body.append(root);
  const [oldReply, newReply] = root.querySelectorAll<HTMLElement>("i");
  let notify!: (entries: Partial<IntersectionObserverEntry>[]) => void;
  vi.stubGlobal("IntersectionObserver", class {
    constructor(callback: typeof notify) { notify = callback; }
    observe() {}
    disconnect() {}
    takeRecords() { return []; }
  });
  let hit: Element = document.body;
  Object.defineProperty(document, "elementFromPoint", { configurable: true, value: () => hit });
  const report = vi.fn().mockReturnValue(true);
  const stop = observeSettledReplyEnds(root, report);
  notify([{ target: oldReply, intersectionRatio: 1, isIntersecting: true }]);
  root.dispatchEvent(new Event("scroll"));
  notify([{ target: oldReply, intersectionRatio: 0, isIntersecting: false },
    { target: newReply, intersectionRatio: 1, isIntersecting: true }]);
  vi.advanceTimersByTime(100);
  expect(report).not.toHaveBeenCalled();
  // A dialog covers the content. Exposure starts when the dialog closes.
  vi.advanceTimersByTime(1000);
  expect(report).not.toHaveBeenCalled();
  hit = newReply;
  vi.advanceTimersByTime(300);
  expect(report).not.toHaveBeenCalled();
  // A room revision and unrelated exit must not reset this reply's dwell.
  stop.refresh();
  notify([{ target: oldReply, intersectionRatio: 0, isIntersecting: false }]);
  vi.advanceTimersByTime(300);
  expect(report.mock.calls).toEqual([[["new"]]]);
  stop.dispose();
  // A notification already queued before disconnect must not re-arm sampling.
  notify([{ target: newReply, intersectionRatio: 1, isIntersecting: true }]);
  stop.refresh();
  vi.advanceTimersByTime(1000);
  expect(report).toHaveBeenCalledTimes(1);
});
