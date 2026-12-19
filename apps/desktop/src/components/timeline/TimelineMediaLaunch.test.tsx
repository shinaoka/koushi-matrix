// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { TimelineItem } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { TimelineMediaAttachment } from "./TimelineMedia";
import { PdfViewerHost } from "./PdfViewerContext";
import {
  MarkdownDocumentOpenerContext,
  type MarkdownDocumentSource
} from "./MarkdownDocumentContext";

// #2317: the Images panel opens a non-image tile by launching the timeline's
// own card, which runs the action a click on the card would take for its kind.

const readDownloadedText = vi.fn<(sourceRef: string) => Promise<string>>();

const readDownloadedMarkdown = vi.fn<(sourceRef: string) => Promise<unknown>>();
const readDownloadedPdf = vi.fn<(sourceRef: string) => Promise<Uint8Array>>();
const readDownloadedMediaBytes = vi.fn(async (_sourceRef: string) => new Uint8Array([1]));
vi.mock("../../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../backend/linkMediaRuntime")>()),
  readDownloadedText: (sourceRef: string) => readDownloadedText(sourceRef),
  readDownloadedMarkdown: (sourceRef: string) => readDownloadedMarkdown(sourceRef),
  readDownloadedPdf: (sourceRef: string) => readDownloadedPdf(sourceRef),
  readDownloadedMediaBytes: (sourceRef: string) => readDownloadedMediaBytes(sourceRef)
}));

// Same pdf.js stand-in as TimelineFilePdf.test.tsx: jsdom has no canvas.
vi.mock("./pdfRenderer", () => ({
  openPdf: vi.fn(async () => ({
    numPages: 1,
    renderPage: () => ({
      done: Promise.resolve({ degraded: false, scale: 1 }),
      cancel: () => undefined
    }),
    destroy: async () => undefined
  })),
  renderPdfThumbnail: vi.fn(async () => ({ dataUrl: "data:image/png;base64,AAAA", degraded: false }))
}));

beforeEach(() => {
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: () => "blob:koushi/test-player" });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: () => undefined });
});

afterEach(() => {
  cleanup();
  readDownloadedText.mockReset();
  readDownloadedMarkdown.mockReset();
  readDownloadedPdf.mockReset();
});

function media(
  filename: string,
  mimetype: string,
  kind: "File" | "Video" | "Audio" = "File"
): NonNullable<TimelineItem["media"]> {
  return {
    kind,
    filename,
    source: { mxc_uri: "mxc://example.invalid/x", encrypted: false, encryption_version: null },
    mimetype,
    size: 100,
    width: null,
    height: null,
    thumbnail: null
  };
}

const READY_REF = "download/1234567890123456/6543210987654321";
const ready = (mime: string): TimelineMediaDownloadState => ({
  kind: "ready",
  source_ref: READY_REF,
  width: null,
  height: null,
  mime_type: mime
});

function launchCard(
  item: NonNullable<TimelineItem["media"]>,
  downloadState: TimelineMediaDownloadState | undefined,
  openMarkdown: ((document: unknown) => void) | null = null,
  documentSource?: MarkdownDocumentSource
) {
  const onDownload = vi.fn();
  const onSaveMediaFile = vi.fn(async () => undefined);
  const onSettled = vi.fn();
  const element = (
    state: TimelineMediaDownloadState | undefined,
    source: MarkdownDocumentSource | undefined = documentSource
  ) => (
    <PdfViewerHost>
    <MarkdownDocumentOpenerContext.Provider value={openMarkdown as never}>
    <TimelineMediaAttachment
      media={item}
      progress={null}
      downloadState={state}
      canDownload
      onDownload={onDownload}
      onOpenMediaViewer={vi.fn()}
      onSaveMediaFile={onSaveMediaFile}
      saveName={null}
      viewerEntry={null}
      documentSource={source}
      launch={{ onSettled }}
    />
    </MarkdownDocumentOpenerContext.Provider>
    </PdfViewerHost>
  );
  const view = render(element(downloadState, documentSource));
  return {
    onDownload,
    onSaveMediaFile,
    onSettled,
    rerender: (
      s: TimelineMediaDownloadState,
      source: MarkdownDocumentSource | undefined = documentSource
    ) => view.rerender(element(s, source))
  };
}

describe("launched attachment card", () => {
  it("starts the download of a video and shows the player once it lands", async () => {
    const card = launchCard(media("clip.mp4", "video/mp4", "Video"), { kind: "notRequested" });
    expect(card.onDownload).toHaveBeenCalledTimes(1);
    card.rerender({ kind: "pending", progress: null });
    expect(card.onDownload).toHaveBeenCalledTimes(1);
    card.rerender(ready("video/mp4"));
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
    expect(await screen.findByLabelText(t("timeline.mediaVideoPlayer", { filename: "clip.mp4" }))).toBeTruthy();
    expect(card.onSettled).not.toHaveBeenCalled();
  });

  it("opens the save dialog for another file once it is downloaded", async () => {
    const card = launchCard(media("a.zip", "application/zip"), { kind: "notRequested" });
    expect(card.onDownload).toHaveBeenCalledTimes(1);
    card.rerender(ready("application/zip"));
    await waitFor(() => expect(card.onSaveMediaFile).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(card.onSettled).toHaveBeenCalledTimes(1));
  });

  it("opens the text dialog from an already downloaded text file without saving", async () => {
    readDownloadedText.mockResolvedValue("hello world");
    const card = launchCard(media("notes.txt", "text/plain"), ready("text/plain"));
    expect(card.onDownload).not.toHaveBeenCalled();
    expect(await screen.findAllByText("hello world")).not.toHaveLength(0);
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
  });

  it("does not request a download again after a failure", () => {
    const card = launchCard(media("a.zip", "application/zip"), { kind: "failed", failure_kind: "network" as never });
    expect(card.onDownload).not.toHaveBeenCalled();
  });

  it("calls onSettled exactly once on the zip path", async () => {
    const card = launchCard(media("a.zip", "application/zip"), { kind: "notRequested" });
    card.rerender(ready("application/zip"));
    await waitFor(() => expect(card.onSettled).toHaveBeenCalledTimes(1));
    // Closing afterwards must not settle a second time.
    fireEvent.click(screen.getByRole("button", { name: t("action.close", { title: "a.zip" }) }));
    expect(card.onSaveMediaFile).toHaveBeenCalledTimes(1);
    expect(card.onSettled).toHaveBeenCalledTimes(1);
  });

  it("closing mid-download opens no save dialog when the file lands later", async () => {
    const card = launchCard(media("a.zip", "application/zip"), { kind: "notRequested" });
    card.rerender({ kind: "pending", progress: null });
    fireEvent.click(screen.getByRole("button", { name: t("action.close", { title: "a.zip" }) }));
    expect(card.onSettled).toHaveBeenCalledTimes(1);
    card.rerender(ready("application/zip"));
    await Promise.resolve();
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
    expect(card.onSettled).toHaveBeenCalledTimes(1);
  });

  it("closing mid-download opens no PDF dialog when the file lands later", async () => {
    readDownloadedPdf.mockResolvedValue(new TextEncoder().encode("%PDF-1.4\n"));
    const card = launchCard(media("r.pdf", "application/pdf"), { kind: "notRequested" });
    card.rerender({ kind: "pending", progress: null });
    fireEvent.click(screen.getByRole("button", { name: t("action.close", { title: "r.pdf" }) }));
    card.rerender(ready("application/pdf"));
    await Promise.resolve();
    expect(document.querySelector(".media-pdf-viewer-dialog")).toBeNull();
    expect(readDownloadedPdf).not.toHaveBeenCalled();
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
    expect(card.onSettled).toHaveBeenCalledTimes(1);
  });

  it("closing while the text read is in flight opens no dialog when it resolves", async () => {
    let resolveText: (text: string) => void = () => undefined;
    readDownloadedText.mockReturnValue(new Promise<string>((resolve) => { resolveText = resolve; }));
    const card = launchCard(media("notes.txt", "text/plain"), ready("text/plain"));
    await waitFor(() => expect(readDownloadedText).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: t("action.close", { title: "notes.txt" }) }));
    await act(async () => {
      resolveText("late text");
    });
    expect(screen.queryAllByText("late text")).toHaveLength(0);
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
    expect(card.onSettled).toHaveBeenCalledTimes(1);
  });

  it("opens the PDF viewer for a PDF under the size limit and settles when it closes", async () => {
    readDownloadedPdf.mockResolvedValue(new TextEncoder().encode("%PDF-1.4\n"));
    const card = launchCard(media("r.pdf", "application/pdf"), ready("application/pdf"));
    const dialog = await waitFor(() => {
      const found = document.querySelector<HTMLElement>(".media-pdf-viewer-dialog");
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
    expect(card.onSettled).not.toHaveBeenCalled();
    const close = dialog.querySelector<HTMLButtonElement>(
      `button[aria-label="${t("action.close", { title: "r.pdf" })}"]`
    );
    expect(close).not.toBeNull();
    fireEvent.click(close as HTMLButtonElement);
    expect(card.onSettled).toHaveBeenCalledTimes(1);
  });

  it("hands a Markdown document to the right panel with its documentSource, then settles once", async () => {
    let resolveMarkdown: (doc: unknown) => void = () => undefined;
    readDownloadedMarkdown.mockReturnValue(
      new Promise((resolve) => {
        resolveMarkdown = resolve;
      })
    );
    const openMarkdown = vi.fn();
    const initialSource: MarkdownDocumentSource = {
      roomId: "!room:example.invalid",
      eventId: "$initial:example.invalid"
    };
    const updatedSource: MarkdownDocumentSource = {
      roomId: "!room:example.invalid",
      eventId: "$updated:example.invalid"
    };
    const card = launchCard(
      media("plan.md", "text/markdown"),
      ready("text/markdown"),
      openMarkdown,
      initialSource
    );
    await waitFor(() => expect(readDownloadedMarkdown).toHaveBeenCalledWith(READY_REF));
    card.rerender(ready("text/markdown"), updatedSource);
    await act(async () => {
      resolveMarkdown({
        html: "<h1>Plan</h1>",
        plain_text: "Plan",
        code_blocks: []
      });
    });
    await waitFor(() => expect(card.onSettled).toHaveBeenCalledTimes(1));
    expect(openMarkdown).toHaveBeenCalledTimes(1);
    expect(openMarkdown.mock.calls[0]?.[0]).toMatchObject({
      filename: "plan.md",
      source: updatedSource
    });
    expect(card.onSaveMediaFile).not.toHaveBeenCalled();
  });
});
