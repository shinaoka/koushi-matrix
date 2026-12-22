// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { qaRendererContextDiagnostics } from "../app/qaDiagnostics";
import { TimelineView } from "./TimelineView";
import { KEY, baseTransport } from "./timelineViewTestSupport";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("exports recent scroller lifetimes without retaining text or mutating past samples", () => {
  const transport = baseTransport({});
  const view = (key: number) => <TimelineView key={key} timelineKey={KEY}
    roomId="!room:example.invalid" transport={transport} onReply={vi.fn()} />;
  const { rerender } = render(view(1));
  const first = screen.getByTestId("timeline-view");
  first.dataset.private = "sensitive-contents";
  Object.defineProperties(first, {
    clientWidth: {value: 873}, clientHeight: {value: 522}, scrollHeight: {value: 10836}
  });
  first.scrollTop = 412;
  fireEvent.scroll(first);
  const read = () => qaRendererContextDiagnostics().memoryDetails?.scrollers;
  const before = read();
  expect(before?.at(-1)).toMatchObject({ state: "connected", unmountedMs: null, scrollEvents: 1,
    width: 873, height: 522, maxScrollHeight: 10836 });
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  fireEvent(document, new Event("visibilitychange"));
  rerender(view(2));
  fireEvent(document, new Event("visibilitychange"));
  fireEvent.scroll(first);
  const after = read();
  expect(after?.at(-2)).toMatchObject({ state: "detached", unmountedMs: expect.any(Number), hides: 1, scrollEvents: 1 });
  expect(after?.at(-1)).toMatchObject({ state: "connected", hides: 1 });
  expect(before?.at(-1)?.unmountedMs).toBeNull();
  expect(JSON.stringify(after)).not.toMatch(/example.invalid|sensitive-contents/);
  for (let key = 3; key <= 36; key++) rerender(view(key));
  expect(read()).toHaveLength(32);
  expect(read()?.at(0)?.id).toBe((before?.at(-1)?.id ?? 0) + 4);
});
