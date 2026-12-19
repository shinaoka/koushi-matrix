// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { TimelineItem } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { TimelineMediaAttachment } from "./TimelineMedia";
import { PdfViewerHost } from "./PdfViewerContext";
import {
  PDF_AUTO_THUMBNAIL_MAX_BYTES,
  PDF_PREVIEW_MAX_BYTES,
  PDF_PREVIEW_MAX_PAGES
} from "./filePreview";

const readDownloadedPdf = vi.fn<(sourceRef: string) => Promise<Uint8Array>>();
vi.mock("../../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../backend/linkMediaRuntime")>()),
  readDownloadedPdf: (sourceRef: string) => readDownloadedPdf(sourceRef)
}));

// pdf.js needs a real canvas; the card and viewer logic is what these tests pin.
// The drawing itself is exercised in the browser by e2e/media-attachments.spec.ts.
const fakePdf = { numPages: 3, degraded: false, pageWidth: 612 };
const renderedPages: number[] = [];
const renderOptions: { scale?: number; maxCssWidth?: number }[] = [];
const destroyed = vi.fn();
vi.mock("./pdfRenderer", () => ({
  openPdf: vi.fn(async () => ({
    numPages: fakePdf.numPages,
    renderPage: (
      page: number,
      _canvas: HTMLCanvasElement,
      options: { scale?: number; maxCssWidth?: number }
    ) => {
      renderedPages.push(page);
      renderOptions.push(options);
      const scale = Math.min(
        options.scale ?? Number.POSITIVE_INFINITY,
        options.maxCssWidth === undefined ? Number.POSITIVE_INFINITY : options.maxCssWidth / fakePdf.pageWidth
      );
      return {
        done: Promise.resolve({ degraded: fakePdf.degraded, scale: Number.isFinite(scale) ? scale : 1 }),
        cancel: () => undefined
      };
    },
    destroy: async () => {
      destroyed();
    }
  })),
  renderPdfThumbnail: vi.fn(async () => ({
    dataUrl: "data:image/png;base64,AAAA",
    degraded: fakePdf.degraded
  }))
}));

const pdfBytes = new TextEncoder().encode("%PDF-1.4\n");

beforeEach(() => {
  fakePdf.numPages = 3;
  fakePdf.degraded = false;
  fakePdf.pageWidth = 612;
  renderedPages.length = 0;
  renderOptions.length = 0;
  readDownloadedPdf.mockResolvedValue(pdfBytes);
});

afterEach(() => {
  cleanup();
  readDownloadedPdf.mockReset();
  destroyed.mockReset();
});

function pdfMedia(size: number): NonNullable<TimelineItem["media"]> {
  return {
    kind: "File",
    filename: "report.pdf",
    source: { mxc_uri: "mxc://example.invalid/pdf", encrypted: false, encryption_version: null },
    mimetype: "application/pdf",
    size,
    width: null,
    height: null,
    thumbnail: null
  };
}

const READY: Extract<TimelineMediaDownloadState, { kind: "ready" }> = {
  kind: "ready",
  source_ref: "download/1234567890123456/6543210987654321",
  width: null,
  height: null,
  mime_type: "application/pdf"
};

function renderCard(size: number, downloadState?: TimelineMediaDownloadState) {
  const onSaveMediaFile = vi.fn(async () => undefined);
  const onDownload = vi.fn();
  const view = render(
    <PdfViewerHost>
      <div data-testid="pdf-row">
      <TimelineMediaAttachment
        media={pdfMedia(size)}
        progress={null}
        downloadState={downloadState}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={onSaveMediaFile}
        saveName={null}
        viewerEntry={{
          eventId: "$pdf:example.invalid",
          filename: "report.pdf",
          kind: "File" as never,
          size,
          width: null,
          height: null,
          mimetype: "application/pdf",
          encrypted: false,
          saveName: null
        } as never}
      />
      </div>
    </PdfViewerHost>
  );
  return { onSaveMediaFile, onDownload, view };
}

describe("PDF attachment card (#2096)", () => {
  it("pins the limits the backend enforces", () => {
    // Mirrors `MAX_PDF_PREVIEW_BYTES` in apps/desktop/src-tauri/src/media_download.rs.
    expect(PDF_PREVIEW_MAX_BYTES).toBe(32 * 1024 * 1024);
    expect(PDF_AUTO_THUMBNAIL_MAX_BYTES).toBe(8 * 1024 * 1024);
    expect(PDF_PREVIEW_MAX_PAGES).toBe(200);
  });

  it("shows page 1 as a thumbnail for a downloaded PDF inside the cap", async () => {
    renderCard(PDF_AUTO_THUMBNAIL_MAX_BYTES, READY);
    const thumbnail = await screen.findByAltText(
      t("timeline.pdfViewerThumbnail", { filename: "report.pdf" })
    );
    expect(thumbnail.getAttribute("src")).toBe("data:image/png;base64,AAAA");
    expect(readDownloadedPdf).toHaveBeenCalledTimes(1);
    expect(readDownloadedPdf).toHaveBeenCalledWith(READY.source_ref);
    // The thumbnail's document is released as soon as the image exists.
    expect(destroyed).toHaveBeenCalledTimes(1);
  });

  it("opens the viewer on click, pages, and never saves", async () => {
    const { onSaveMediaFile, onDownload } = renderCard(2048, READY);
    const open = await screen.findByRole("button", {
      name: t("timeline.mediaPdfPreviewOpen", { filename: "report.pdf" })
    });
    fireEvent.click(open);

    const dialog = await screen.findByRole("dialog", { name: "report.pdf" });
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
    const previous = screen.getByRole("button", { name: t("timeline.pdfViewerPrevious") });
    const next = screen.getByRole("button", { name: t("timeline.pdfViewerNext") });
    expect((previous as HTMLButtonElement).disabled).toBe(true);
    await waitFor(() => expect(renderedPages).toContain(1));

    fireEvent.click(next);
    await screen.findByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }));
    await waitFor(() => expect(renderedPages).toContain(2));
    fireEvent.click(next);
    await screen.findByText(t("timeline.pdfViewerPage", { page: 3, count: 3 }));
    expect((next as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerZoomIn") }));
    expect(dialog.textContent).toContain("125%");

    // No save/download call from the card, the thumbnail or the viewer.
    expect(onSaveMediaFile).not.toHaveBeenCalled();
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("keeps the viewer open on the same page, zoom and scroll position when its row unmounts (#2587)", async () => {
    const card = renderCard(2048, READY);
    fireEvent.click(
      await screen.findByRole("button", {
        name: t("timeline.mediaPdfPreviewOpen", { filename: "report.pdf" })
      })
    );
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
    fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerNext") }));
    await screen.findByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }));
    fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerZoomIn") }));
    const body = document.querySelector(".media-pdf-viewer-body") as HTMLElement;
    body.scrollTop = 120;
    const row = screen.getByTestId("pdf-row");
    const dialogBefore = screen.getByRole("dialog", { name: "report.pdf" });
    expect(row.contains(dialogBefore)).toBe(false);

    // The timeline's virtual window drops the message row. The host keeps the
    // open dialog and its own state alive outside the row.
    card.view.rerender(<PdfViewerHost>{null}</PdfViewerHost>);

    const dialog = await screen.findByRole("dialog", { name: "report.pdf" });
    expect(screen.getByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }))).toBeTruthy();
    expect(dialog.textContent).toContain("125%");
    expect((document.querySelector(".media-pdf-viewer-body") as HTMLElement).scrollTop).toBe(120);
    expect(dialog).toBe(dialogBefore);
  });

  it("opens a page wider than the dialog fitted to its width, not at 1:1", async () => {
    // A 16:9 slide deck is far wider than the dialog at one CSS pixel per point.
    fakePdf.pageWidth = 1000;
    const clientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get(this: HTMLElement) {
        return this.classList.contains("media-pdf-viewer-body") ? 900 : 0;
      }
    });
    try {
      renderCard(2048, READY);
      fireEvent.click(
        await screen.findByRole("button", {
          name: t("timeline.mediaPdfPreviewOpen", { filename: "report.pdf" })
        })
      );
      const dialog = await screen.findByRole("dialog", { name: "report.pdf" });
      await waitFor(() => expect(dialog.textContent).toContain("90%"));
      expect(renderOptions.at(-1)).toEqual({ maxCssWidth: 900 });

      // Zoom steps continue from the fitted scale, and fitting is one click back.
      fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerZoomIn") }));
      await waitFor(() => expect(dialog.textContent).toContain("100%"));
      expect(renderOptions.at(-1)).toEqual({ scale: 1 });
      fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerFitWidth") }));
      await waitFor(() => expect(dialog.textContent).toContain("90%"));
      expect(renderOptions.at(-1)).toEqual({ maxCssWidth: 900 });
      fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerZoomOut") }));
      await waitFor(() => expect(dialog.textContent).toContain("75%"));
    } finally {
      if (clientWidth) {
        Object.defineProperty(HTMLElement.prototype, "clientWidth", clientWidth);
      }
    }
  });

  it("pages with gallery-style buttons and the arrow keys", async () => {
    renderCard(2048, READY);
    fireEvent.click(
      await screen.findByRole("button", {
        name: t("timeline.mediaPdfPreviewOpen", { filename: "report.pdf" })
      })
    );
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
    const next = screen.getByRole("button", { name: t("timeline.pdfViewerNext") });
    expect(next.classList.contains("icon-button")).toBe(true);
    expect(next.querySelector("svg")).not.toBeNull();

    const body = document.querySelector(".media-pdf-viewer-body") as HTMLElement;
    fireEvent.keyDown(body, { key: "ArrowRight" });
    await screen.findByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }));
    fireEvent.keyDown(next, { key: "ArrowLeft" });
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
  });

  it("scrolls a zoomed page before paging in a right-to-left layout too", async () => {
    renderCard(2048, READY);
    fireEvent.click(
      await screen.findByRole("button", {
        name: t("timeline.mediaPdfPreviewOpen", { filename: "report.pdf" })
      })
    );
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
    fireEvent.click(screen.getByRole("button", { name: t("timeline.pdfViewerNext") }));
    await screen.findByText(t("timeline.pdfViewerPage", { page: 2, count: 3 }));

    // A page twice the body's width. In RTL, scrollLeft runs from 0 at the
    // start (right edge) down to -900 at the left edge.
    const body = document.querySelector(".media-pdf-viewer-body") as HTMLElement;
    body.style.direction = "rtl";
    Object.defineProperty(body, "scrollWidth", { configurable: true, value: 1800 });
    Object.defineProperty(body, "clientWidth", { configurable: true, value: 900 });
    body.scrollLeft = 0;
    const page = (n: number) => t("timeline.pdfViewerPage", { page: n, count: 3 });

    // At the right edge, Left still has page to reveal; Right has none and pages.
    fireEvent.keyDown(body, { key: "ArrowLeft" });
    expect(screen.queryByText(page(2))).not.toBeNull();
    fireEvent.keyDown(body, { key: "ArrowRight" });
    await screen.findByText(page(3));

    // At the left edge, Left pages back.
    body.scrollLeft = -900;
    fireEvent.keyDown(body, { key: "ArrowLeft" });
    await screen.findByText(page(2));
  });

  it("neither reads nor previews a PDF above the cap, and says so", () => {
    const { onSaveMediaFile } = renderCard(PDF_PREVIEW_MAX_BYTES + 1, READY);
    expect(readDownloadedPdf).not.toHaveBeenCalled();
    expect(screen.queryByRole("img")).toBeNull();
    expect(screen.getByText(t("timeline.mediaPdfTooLarge"))).toBeTruthy();
    expect(onSaveMediaFile).not.toHaveBeenCalled();
  });

  it("keeps the icon and says so when the file has more pages than the limit", async () => {
    fakePdf.numPages = PDF_PREVIEW_MAX_PAGES + 1;
    renderCard(2048, READY);
    await screen.findByText(t("timeline.mediaPdfTooLarge"));
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("keeps the plain card when the backend refuses the file", async () => {
    readDownloadedPdf.mockRejectedValue(new Error("media file is not a PDF"));
    renderCard(2048, READY);
    await screen.findByText(t("timeline.mediaPdfPreviewFailed"));
    expect(screen.queryByRole("img")).toBeNull();
  });

  it("does not read anything before the file is downloaded", () => {
    renderCard(2048);
    expect(readDownloadedPdf).not.toHaveBeenCalled();
  });

  it("leaves a PDF above the thumbnail cap plain, then opens the viewer once fetched", async () => {
    const size = PDF_AUTO_THUMBNAIL_MAX_BYTES + 1;
    // Not downloaded: a click on the card fetches (no save intent) and reads nothing.
    const first = renderCard(size);
    fireEvent.click(document.querySelector(".message-media-file") as HTMLElement);
    expect(first.onDownload).toHaveBeenCalledTimes(1);
    expect(readDownloadedPdf).not.toHaveBeenCalled();
    cleanup();
    // Downloaded: no automatic thumbnail, and the card opens the viewer.
    const second = renderCard(size, READY);
    expect(screen.queryByRole("img")).toBeNull();
    expect(readDownloadedPdf).not.toHaveBeenCalled();
    fireEvent.click(document.querySelector(".message-media-file") as HTMLElement);
    await screen.findByRole("dialog", { name: "report.pdf" });
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
    expect(second.onSaveMediaFile).not.toHaveBeenCalled();
  });

  it("never parses a read above the source cap and shows the capacity outcome (#2545)", async () => {
    const { openPdf, renderPdfThumbnail } = await import("./pdfRenderer");
    vi.mocked(openPdf).mockClear();
    vi.mocked(renderPdfThumbnail).mockClear();
    // The event declares a size inside the cap; the file read is one byte over.
    readDownloadedPdf.mockResolvedValue(new Uint8Array(PDF_AUTO_THUMBNAIL_MAX_BYTES + 1));
    renderCard(PDF_AUTO_THUMBNAIL_MAX_BYTES, READY);
    expect(await screen.findByText(t("timeline.mediaPdfTooLarge"))).toBeTruthy();
    expect(readDownloadedPdf).toHaveBeenCalledTimes(1);
    expect(openPdf).not.toHaveBeenCalled();
    expect(renderPdfThumbnail).not.toHaveBeenCalled();
    expect(screen.queryByText(t("timeline.mediaPdfPreviewFailed"))).toBeNull();
    expect(
      screen.queryByAltText(t("timeline.pdfViewerThumbnail", { filename: "report.pdf" }))
    ).toBeNull();
  });

  it("opens the explicit viewer on click after an oversized read (#2545)", async () => {
    // The event declares a size inside the cap; the file read is one byte over.
    readDownloadedPdf.mockResolvedValue(new Uint8Array(PDF_AUTO_THUMBNAIL_MAX_BYTES + 1));
    const card = renderCard(PDF_AUTO_THUMBNAIL_MAX_BYTES, READY);
    expect(await screen.findByText(t("timeline.mediaPdfTooLarge"))).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(document.querySelector(".message-media-file") as HTMLElement);
    await screen.findByRole("dialog", { name: "report.pdf" });
    await screen.findByText(t("timeline.pdfViewerPage", { page: 1, count: 3 }));
    expect(card.onDownload).not.toHaveBeenCalled();
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
  });

  it("budgets the thumbnail from the length measured before pdf.js takes the buffer (#2545)", async () => {
    const { openPdf, renderPdfThumbnail } = await import("./pdfRenderer");
    vi.mocked(renderPdfThumbnail).mockClear();
    const source = new Uint8Array(PDF_AUTO_THUMBNAIL_MAX_BYTES);
    readDownloadedPdf.mockResolvedValue(source);
    const original = vi.mocked(openPdf).getMockImplementation();
    vi.mocked(openPdf).mockImplementationOnce(async (bytes: Uint8Array) => {
      // A real worker transfers the buffer and detaches it.
      structuredClone(bytes.buffer, { transfer: [bytes.buffer as ArrayBuffer] });
      expect(bytes.byteLength).toBe(0);
      return original!(bytes);
    });
    renderCard(PDF_AUTO_THUMBNAIL_MAX_BYTES, READY);
    await screen.findByAltText(t("timeline.pdfViewerThumbnail", { filename: "report.pdf" }));
    expect(renderPdfThumbnail).toHaveBeenCalledWith(
      expect.anything(),
      320,
      PDF_AUTO_THUMBNAIL_MAX_BYTES
    );
  });

  it("says some content could not be displayed when the page drew partially", async () => {
    fakePdf.degraded = true;
    renderCard(2048, READY);
    await screen.findByText(t("timeline.pdfContentPartial"));
  });
});
