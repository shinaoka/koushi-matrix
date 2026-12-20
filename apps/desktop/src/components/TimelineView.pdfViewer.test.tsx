// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { CoreEventPayload } from "../domain/coreEvents";
import { t } from "../i18n/messages";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";
import { KEY, baseTransport, fileMessage, mockMeasuredViewport } from "./timelineViewTestSupport";

vi.mock("./timeline/pdfRenderer", () => ({
  openPdf: vi.fn(async () => ({
    numPages: 3,
    renderPage: () => ({
      done: Promise.resolve({ degraded: false, scale: 1 }),
      cancel: () => undefined
    }),
    destroy: async () => undefined
  })),
  renderPdfThumbnail: vi.fn(async () => ({ dataUrl: "data:image/png;base64,AAAA", degraded: false }))
}));

beforeEach(() => {
  mockMeasuredViewport({ "$pdf:example.invalid": { top: 0, height: 72 } });
});

afterEach(() => {
  cleanup();
  clearTimelineViewportSessionMemoryForTests();
  vi.restoreAllMocks();
});

it("renders the PDF viewer outside the timeline scroller and keeps it open when its row leaves (#2586, #2587)", async () => {
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const transport = baseTransport({
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    },
    readMediaPdf: async () => new TextEncoder().encode("%PDF-1.4\n")
  });
  const sourceRef = "download/1111111111111111/2222222222222222";
  render(
    <TimelineView
      timelineKey={KEY}
      roomId="!room:example.invalid"
      transport={transport}
      mediaDownloads={{
        "$pdf:example.invalid": {
          kind: "ready",
          source_ref: sourceRef,
          width: null,
          height: null,
          mime_type: "application/pdf"
        }
      }}
      onReply={vi.fn()}
    />
  );
  const timeline = await screen.findByTestId("timeline-view");
  act(() => {
    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [fileMessage("$pdf:example.invalid")]
        }
      }
    });
  });

  const open = await screen.findByRole("button", {
    name: t("timeline.mediaPdfPreviewOpen", { filename: "notes.pdf" })
  });
  fireEvent.click(open);
  const dialog = await screen.findByRole("dialog", { name: "notes.pdf" });
  await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
  // The dialog is outside the timeline scroller, so wheel input cannot bubble into it.
  expect(timeline.contains(dialog)).toBe(false);

  fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerNext") }));
  await screen.findByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }));
  fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerZoomIn") }));
  const body = document.querySelector(".media-pdf-viewer-body") as HTMLElement;
  body.scrollTop = 120;

  // The row leaves the mounted items; the viewer keeps its page, zoom and scroll.
  act(() => {
    emit({
      kind: "Timeline",
      event: {
        ItemsUpdated: {
          key: KEY,
          generation: 1,
          batch_id: 1,
          diffs: [{ Reset: { items: [] } }]
        }
      }
    });
  });
  await waitFor(() => expect(screen.queryByText("File body")).toBeNull());
  const after = screen.getByRole("dialog", { name: "notes.pdf" });
  expect(after).toBe(dialog);
  expect(screen.getByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }))).toBeTruthy();
  expect(after.textContent).toContain("125%");
  expect((document.querySelector(".media-pdf-viewer-body") as HTMLElement).scrollTop).toBe(120);
});

it("keeps touchpad wheel input over the page and backdrop out of the timeline (#2586)", async () => {
  let emit: (payload: CoreEventPayload) => void = () => undefined;
  const transport = baseTransport({
    listenCoreEvents(listener) {
      emit = listener;
      return () => undefined;
    },
    readMediaPdf: async () => new TextEncoder().encode("%PDF-1.4\n")
  });
  render(
    <TimelineView
      timelineKey={KEY}
      roomId="!room:example.invalid"
      transport={transport}
      touchpadScrollResampling
      mediaDownloads={{
        "$pdf:example.invalid": {
          kind: "ready",
          source_ref: "download/1111111111111111/2222222222222222",
          width: null,
          height: null,
          mime_type: "application/pdf"
        }
      }}
      onReply={vi.fn()}
    />
  );
  const timeline = await screen.findByTestId("timeline-view");
  let timelineScrollTop = 0;
  Object.defineProperty(timeline, "scrollHeight", { value: 40_000, configurable: true });
  Object.defineProperty(timeline, "clientHeight", { value: 600, configurable: true });
  Object.defineProperty(timeline, "scrollTop", {
    configurable: true,
    get: () => timelineScrollTop,
    set: (value: number) => {
      timelineScrollTop = value;
    }
  });
  act(() => {
    emit({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: null,
          key: KEY,
          generation: 1,
          items: [fileMessage("$pdf:example.invalid")]
        }
      }
    });
  });
  fireEvent.click(
    await screen.findByRole("button", {
      name: t("timeline.mediaPdfPreviewOpen", { filename: "notes.pdf" })
    })
  );
  const dialog = await screen.findByRole("dialog", { name: "notes.pdf" });
  await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));

  // Model the page body at its last line, where a nested-scroller check would
  // hand the wheel to the timeline if the dialog lived inside it.
  const body = document.querySelector(".media-pdf-viewer-body") as HTMLElement;
  body.style.overflowY = "auto";
  Object.defineProperty(body, "scrollHeight", { value: 1000, configurable: true });
  Object.defineProperty(body, "clientHeight", { value: 400, configurable: true });
  Object.defineProperty(body, "scrollTop", { value: 600, writable: true, configurable: true });
  // Away from the live edge, where a timeline step is free to move it.
  timelineScrollTop = 0;

  vi.useFakeTimers({
    toFake: [
      "setTimeout",
      "clearTimeout",
      "setInterval",
      "clearInterval",
      "requestAnimationFrame",
      "cancelAnimationFrame",
      "performance",
      "Date"
    ]
  });
  try {
    const wheel = (target: EventTarget): boolean => {
      const event = new WheelEvent("wheel", { deltaY: 5.3, deltaMode: 0, bubbles: true, cancelable: true });
      Object.defineProperty(event, "wheelDeltaY", { value: -15 });
      act(() => {
        target.dispatchEvent(event);
      });
      return event.defaultPrevented;
    };
    // Precise touchpad deltas over the page at its end, then over the backdrop.
    for (let index = 0; index < 12; index += 1) {
      expect(wheel(body)).toBe(false);
      act(() => vi.advanceTimersByTime(4));
    }
    for (let index = 0; index < 12; index += 1) {
      expect(wheel(dialog)).toBe(false);
      act(() => vi.advanceTimersByTime(4));
    }
    act(() => vi.advanceTimersByTime(300));
  } finally {
    vi.useRealTimers();
  }
  expect(timelineScrollTop).toBe(0);
});
