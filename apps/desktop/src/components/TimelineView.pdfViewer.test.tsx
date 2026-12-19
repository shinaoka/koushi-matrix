// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

import type { CoreEventPayload } from "../domain/coreEvents";
import { t } from "../i18n/messages";
import { TimelineView, clearTimelineViewportSessionMemoryForTests } from "./TimelineView";
import { KEY, baseTransport, fileMessage } from "./timelineViewTestSupport";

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
  // The scroller cannot see wheel events from the top-layer dialog or its backdrop.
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
