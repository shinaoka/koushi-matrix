// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const readDownloadedText = vi.fn<(sourceRef: string) => Promise<string>>();
const readDownloadedMarkdown = vi.fn<
  (sourceRef: string) => Promise<TimelineFormattedBodyDto>
>();
// #2315: the inline player plays a blob: URL built from IPC bytes.
const readDownloadedMediaBytes = vi.fn(async (_sourceRef: string) => new Uint8Array([1, 2, 3]));
vi.mock("../../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../backend/linkMediaRuntime")>()),
  readDownloadedMediaBytes: (sourceRef: string) => readDownloadedMediaBytes(sourceRef),
  readDownloadedText: (sourceRef: string) => readDownloadedText(sourceRef),
  readDownloadedMarkdown: (sourceRef: string) => readDownloadedMarkdown(sourceRef)
}));

import { mediaSourceUrl } from "../../backend/linkMediaRuntime";
import { TimelineMediaAttachment } from "./TimelineMedia";
import { fileTypeCategory } from "./fileTypeCategory";
import { MarkdownDocumentOpenerContext } from "./MarkdownDocumentContext";
import type { TimelineItem } from "../../domain/coreEvents";
import type { MediaTransferProgress } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import type { TimelineFormattedBodyDto } from "../../backend/linkMediaPort";
import { t } from "../../i18n/messages";

beforeEach(() => {
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: () => "blob:koushi/test-player" });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: () => undefined });
});

afterEach(() => {
  cleanup();
  readDownloadedMarkdown.mockReset();
  readDownloadedText.mockReset();
});

const XLSX_MIME = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

const fileMedia: NonNullable<TimelineItem["media"]> = {
  kind: "File",
  filename: "synthetic_report.xlsx",
  source: { mxc_uri: "mxc://example.invalid/synthetic-file", encrypted: true, encryption_version: null },
  mimetype: XLSX_MIME,
  size: 9 * 1024,
  width: null,
  height: null,
  thumbnail: null
};

const TEXT_MIME = "text/plain";

function textMedia(size: number, filename = "notes.txt"): NonNullable<TimelineItem["media"]> {
  return {
    kind: "File",
    filename,
    source: { mxc_uri: "mxc://example.invalid/synthetic-text", encrypted: false, encryption_version: null },
    mimetype: TEXT_MIME,
    size,
    width: null,
    height: null,
    thumbnail: null
  };
}

function audioMedia(filename = "clip.mp3"): NonNullable<TimelineItem["media"]> {
  return { ...textMedia(4096, filename), mimetype: "audio/mpeg" };
}

function videoMedia(filename = "clip.mp4"): NonNullable<TimelineItem["media"]> {
  return { ...textMedia(4096, filename), mimetype: "video/mp4" };
}

function readyDownload(
  mimeType: string | null
): Extract<TimelineMediaDownloadState, { kind: "ready" }> {
  return {
    kind: "ready",
    source_ref: "download/1234567890123456/6543210987654321",
    width: null,
    height: null,
    mime_type: mimeType
  };
}

const READY_TEXT_DOWNLOAD = readyDownload(TEXT_MIME);

const viewerEntry = {
  eventId: "$synthetic-media:example.invalid",
  filename: "synthetic_photo.png",
  kind: "Image" as const,
  size: 2048,
  width: 640,
  height: 480,
  mimetype: "image/png",
  encrypted: false,
  saveName: null
};

function renderCard({
  media = fileMedia,
  progress = null,
  downloadState,
  canDownload = true,
  onDownload = vi.fn()
}: {
  media?: NonNullable<TimelineItem["media"]>;
  progress?: MediaTransferProgress | null;
  downloadState?: TimelineMediaDownloadState;
  canDownload?: boolean;
  onDownload?: () => void;
} = {}) {
  render(
    <TimelineMediaAttachment
      media={media}
      progress={progress}
      downloadState={downloadState}
      canDownload={canDownload}
      onDownload={onDownload}
      onOpenMediaViewer={vi.fn()}
      saveName={null}
      viewerEntry={viewerEntry}
    />
  );
  const card = document.querySelector<HTMLElement>(".message-media");
  if (!card) throw new Error("file card not rendered");
  return card;
}

// #1784: the file card follows the WeChat file message: filename and size on
// the left, a type tile on the right, and no raw MIME type or per-file
// encryption pill.
describe("timeline file card", () => {
  it("shows filename, size, and a spreadsheet tile instead of the raw MIME type", () => {
    const card = renderCard();

    expect(card.querySelector(".message-media-title")?.textContent).toBe("synthetic_report.xlsx");
    expect(card.querySelector(".message-media-meta")?.textContent).toBe("9 KB");
    expect(card.textContent).not.toContain(XLSX_MIME);
    expect(card.textContent).not.toContain(t("timeline.encryptedMedia"));
    expect(card.querySelector(".message-media-badge")).toBeNull();
    expect(card.querySelector(".message-media-type-tile")?.getAttribute("data-file-type")).toBe(
      "spreadsheet"
    );
  });

  it("keeps the type tile as the download button", () => {
    const onDownload = vi.fn();
    renderCard({ onDownload });

    const button = screen.getByRole("button", {
      name: t("timeline.downloadMedia", { filename: "synthetic_report.xlsx" })
    });
    expect(button.classList.contains("message-media-download")).toBe(true);
    expect(button.classList.contains("message-media-type-tile")).toBe(true);
    fireEvent.click(button);
    expect(onDownload).toHaveBeenCalledTimes(1);
  });

  it("downloads when the card background is clicked", () => {
    const onDownload = vi.fn();
    const card = renderCard({ onDownload });

    fireEvent.click(card.querySelector(".message-media-title")!);

    expect(onDownload).toHaveBeenCalledTimes(1);
  });

  it("does not download from the card when downloading is unavailable", () => {
    const onDownload = vi.fn();
    const card = renderCard({ onDownload, canDownload: false });

    fireEvent.click(card);

    expect(onDownload).not.toHaveBeenCalled();
    expect(card.querySelector("button")).toBeNull();
    expect(card.querySelector(".message-media-type-tile")).not.toBeNull();
  });

  it("replaces the size with the download status while pending", () => {
    const card = renderCard({
      downloadState: { kind: "pending", progress: { current: 45, total: 100 } }
    });

    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      `${t("timeline.mediaDownloadPending")} · ${t("timeline.mediaUploadProgress", { percent: 45 })}`
    );
    expect(card.querySelector(".message-media-type-ring")).not.toBeNull();
  });

  it("shows a failed status and retries from the card", () => {
    const onDownload = vi.fn();
    const card = renderCard({
      onDownload,
      downloadState: { kind: "failed", failure_kind: "network" }
    });

    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      t("timeline.mediaDownloadFailed")
    );
    expect(card.querySelector(".message-media-error")).not.toBeNull();
    const retry = screen.getByRole("button", { name: t("timeline.mediaDownloadRetry") });
    expect(retry.classList.contains("message-media-type-tile")).toBe(true);
    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(onDownload).toHaveBeenCalledTimes(1);
  });

  it("shows upload progress next to the size with a bottom progress bar", () => {
    const card = renderCard({ canDownload: false, progress: { current: 7, total: 10 } });

    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      `9 KB · ${t("timeline.mediaUploadProgress", { percent: 70 })}`
    );
    const bar = card.querySelector<HTMLElement>(".message-media-progress");
    expect(bar?.getAttribute("aria-valuenow")).toBe("70");
  });
});

// #2096: the card previews a text file's first lines and plays audio and video
// inline, both from Core's media cache; nothing here writes to Downloads.
describe("timeline file card previews (#2096)", () => {
  it("does not fetch or read anything before the bytes are in the cache", () => {
    // The timeline owns the auto-fetch (`TimelineView`), so a card on its own
    // never downloads and never reads.
    const onDownload = vi.fn();
    renderCard({ media: textMedia(2048), onDownload });

    expect(onDownload).not.toHaveBeenCalled();
    expect(readDownloadedText).not.toHaveBeenCalled();
  });

  it("reads a downloaded text file once and previews its first lines", async () => {
    readDownloadedText.mockResolvedValue("alpha\nbeta\ngamma\n");
    const card = renderCard({ media: textMedia(2048), downloadState: READY_TEXT_DOWNLOAD });

    await waitFor(() => expect(card.querySelector(".message-media-text-preview")).not.toBeNull());
    expect(card.querySelector(".message-media-text-preview")?.textContent).toBe("alpha\nbeta\ngamma");
    expect(readDownloadedText).toHaveBeenCalledTimes(1);
    expect(readDownloadedText).toHaveBeenCalledWith(READY_TEXT_DOWNLOAD.source_ref);
  });

  it("opens the whole text in a dialog from the card and keeps the tile for saving", async () => {
    const fullText = Array.from({ length: 40 }, (_, index) => `line ${index}`).join("\n");
    readDownloadedText.mockResolvedValue(fullText);
    const card = renderCard({ media: textMedia(2048), downloadState: READY_TEXT_DOWNLOAD });

    await waitFor(() => expect(card.querySelector(".message-media-text-preview")).not.toBeNull());
    // The card shows a few lines; the dialog is where the whole file is.
    expect(card.querySelector(".message-media-text-preview")?.textContent).not.toContain("line 30");
    fireEvent.click(card.querySelector(".message-media-title")!);

    const dialog = await screen.findByRole("dialog");
    expect(dialog.querySelector(".media-text-preview-body")?.textContent).toBe(fullText);
    expect(readDownloadedText).toHaveBeenCalledTimes(1);
    // The type tile is still the download/save control.
    expect(
      screen.getByRole("button", { name: t("timeline.downloadMedia", { filename: "notes.txt" }) })
        .classList.contains("message-media-type-tile")
    ).toBe(true);
  });

  it("neither fetches nor previews a text file above the limit", () => {
    const onDownload = vi.fn();
    const card = renderCard({ media: textMedia(256 * 1024 + 1), onDownload });

    expect(onDownload).not.toHaveBeenCalled();
    expect(readDownloadedText).not.toHaveBeenCalled();
    expect(card.querySelector(".message-media-text-preview")).toBeNull();
    expect(
      screen.getByRole("button", { name: t("timeline.downloadMedia", { filename: "notes.txt" }) })
    ).not.toBeNull();
  });

  it("does not read a downloaded text file above the limit, and shows no failure", async () => {
    // Saving a large file leaves it downloaded; reading it would only produce a
    // refusal the card would report as a failure it is not (#2096 review).
    const card = renderCard({
      media: textMedia(256 * 1024 + 1),
      downloadState: readyDownload(TEXT_MIME)
    });

    expect(readDownloadedText).not.toHaveBeenCalled();
    expect(card.querySelector(".message-media-text-preview")).toBeNull();
    expect(card.querySelector(".message-media-preview-note")).toBeNull();
  });

  it("opens the whole text from a keyboard-reachable control", async () => {
    readDownloadedText.mockResolvedValue("alpha\nbeta\n");
    renderCard({ media: textMedia(2048), downloadState: readyDownload(TEXT_MIME) });

    const trigger = await screen.findByRole("button", {
      name: t("timeline.mediaTextPreviewOpen", { filename: "notes.txt" })
    });
    // A <button> is focusable and responds to Enter through its own click.
    expect(trigger.tagName).toBe("BUTTON");
    fireEvent.click(trigger);
    expect(await screen.findByRole("dialog")).not.toBeNull();
  });

  it("does not save while the text is still being read", async () => {
    let resolveRead: (text: string) => void = () => undefined;
    readDownloadedText.mockImplementation(
      () => new Promise<string>((resolve) => (resolveRead = resolve))
    );
    const onDownload = vi.fn();
    const card = renderCard({
      media: textMedia(2048),
      downloadState: readyDownload(TEXT_MIME),
      onDownload
    });

    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(onDownload).not.toHaveBeenCalled();

    resolveRead("late text");
    await waitFor(() => expect(card.querySelector(".message-media-text-preview")).not.toBeNull());
    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(await screen.findByRole("dialog")).not.toBeNull();
  });

  it("keeps the plain card when the backend refuses the text", async () => {
    readDownloadedText.mockRejectedValue(new Error("media file is not text"));
    const card = renderCard({ media: textMedia(2048), downloadState: READY_TEXT_DOWNLOAD });

    await waitFor(() =>
      expect(card.querySelector(".message-media-preview-note")?.textContent).toBe(
        t("timeline.mediaTextPreviewFailed")
      )
    );
    expect(card.querySelector(".message-media-text-preview")).toBeNull();
  });

  it("plays a downloaded audio file inline instead of saving it", async () => {
    const onDownload = vi.fn();
    const card = renderCard({
      media: audioMedia(),
      downloadState: readyDownload("audio/mpeg"),
      onDownload
    });


    const audio = await waitFor(() => {
      const found = card.querySelector("audio");
      expect(found).not.toBeNull();
      return found;
    });
    expect(audio?.getAttribute("controls")).not.toBeNull();
    expect(audio?.getAttribute("src")).toBe("blob:koushi/test-player");
    expect(readDownloadedMediaBytes).toHaveBeenCalledWith("download/1234567890123456/6543210987654321");
    expect(audio?.getAttribute("aria-label")).toBe(
      t("timeline.mediaAudioPlayer", { filename: "clip.mp3" })
    );
    // A player type never fetches itself, and the card background does not save.
    expect(onDownload).not.toHaveBeenCalled();
    fireEvent.click(card);
    expect(onDownload).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("plays a downloaded video file inline", async () => {
    const card = renderCard({ media: videoMedia(), downloadState: readyDownload("video/mp4") });

    const video = await waitFor(() => {
      const found = card.querySelector("video");
      expect(found).not.toBeNull();
      return found;
    });
    expect(video?.getAttribute("src")).toBe("blob:koushi/test-player");
    expect(video?.getAttribute("aria-label")).toBe(
      t("timeline.mediaVideoPlayer", { filename: "clip.mp4" })
    );
  });

  it("only fetches an audio file when its tile is clicked, never saving unasked", () => {
    // #2096 review: the only path to a player used to open a Save dialog first.
    const onDownload = vi.fn();
    renderCard({ media: audioMedia(), onDownload });

    const tile = screen.getByRole("button", {
      name: t("timeline.downloadMedia", { filename: "clip.mp3" })
    });
    fireEvent.click(tile);
    expect(onDownload).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("leaves a player type without a protocol token as a plain card", () => {
    const card = renderCard({
      media: { ...audioMedia("clip.wma"), mimetype: "audio/x-ms-wma" },
      downloadState: readyDownload("audio/x-ms-wma")
    });

    expect(card.querySelector("audio")).toBeNull();
    expect(
      screen.getByRole("button", { name: t("timeline.downloadMedia", { filename: "clip.wma" }) })
    ).not.toBeNull();
  });

  // #2316: every video/audio type that fileTypeCategory routes to a media card
  // must either produce a koushi-media player URL or take the #709 save-intent
  // path on the first click instead of spending that click on a silent fetch.
  it("either serves an inline player URL or saves on first click for every video/audio type (#2316)", async () => {
    const downloadRef = "download/1234567890123456/6543210987654321";
    const urlFor = (token: string) => `koushi-media://localhost/download/${token}/1234567890123456/6543210987654321`;
    const cases: ReadonlyArray<{
      filename: string;
      mimetype: string | null;
      kind: "Audio" | "Video";
      category: "audio" | "video";
      inlineUrl: string;
    }> = [
      { filename: "clip.mp3", mimetype: "audio/mpeg", kind: "Audio", category: "audio", inlineUrl: urlFor("mp3") },
      { filename: "clip.m4a", mimetype: "audio/mp4", kind: "Audio", category: "audio", inlineUrl: urlFor("m4a") },
      { filename: "clip.m4a", mimetype: "audio/x-m4a", kind: "Audio", category: "audio", inlineUrl: urlFor("m4a") },
      { filename: "clip.aac", mimetype: "audio/aac", kind: "Audio", category: "audio", inlineUrl: urlFor("aac") },
      { filename: "clip.wav", mimetype: "audio/wav", kind: "Audio", category: "audio", inlineUrl: urlFor("wav") },
      { filename: "clip.wav", mimetype: "audio/x-wav", kind: "Audio", category: "audio", inlineUrl: urlFor("wav") },
      { filename: "clip.wav", mimetype: "audio/vnd.wave", kind: "Audio", category: "audio", inlineUrl: urlFor("wav") },
      { filename: "clip.wav", mimetype: "audio/wave", kind: "Audio", category: "audio", inlineUrl: urlFor("wav") },
      { filename: "clip.wav", mimetype: "audio/x-pn-wav", kind: "Audio", category: "audio", inlineUrl: urlFor("wav") },
      { filename: "clip.flac", mimetype: "audio/flac", kind: "Audio", category: "audio", inlineUrl: urlFor("flac") },
      { filename: "clip.ogg", mimetype: "audio/ogg", kind: "Audio", category: "audio", inlineUrl: urlFor("ogg") },
      { filename: "clip.opus", mimetype: "audio/opus", kind: "Audio", category: "audio", inlineUrl: urlFor("opus") },
      { filename: "clip.wma", mimetype: "audio/x-ms-wma", kind: "Audio", category: "audio", inlineUrl: "" },
      { filename: "clip.mp4", mimetype: "video/mp4", kind: "Video", category: "video", inlineUrl: urlFor("mp4") },
      { filename: "clip.m4v", mimetype: "video/x-m4v", kind: "Video", category: "video", inlineUrl: urlFor("m4v") },
      { filename: "clip.webm", mimetype: "video/webm", kind: "Video", category: "video", inlineUrl: urlFor("webm") },
      { filename: "clip.mov", mimetype: "video/quicktime", kind: "Video", category: "video", inlineUrl: urlFor("mov") },
      { filename: "clip.mkv", mimetype: "video/x-matroska", kind: "Video", category: "video", inlineUrl: "" },
      { filename: "clip.avi", mimetype: "video/x-msvideo", kind: "Video", category: "video", inlineUrl: "" },
      { filename: "clip.mp4", mimetype: null, kind: "Video", category: "video", inlineUrl: "" }
    ];

    for (const entry of cases) {
      expect(fileTypeCategory(entry.filename, entry.mimetype, entry.kind)).toBe(entry.category);
      const url = mediaSourceUrl(downloadRef, entry.mimetype);
      expect(url).toBe(entry.inlineUrl);

      const media: NonNullable<TimelineItem["media"]> = {
        ...textMedia(4096, entry.filename),
        kind: entry.kind,
        mimetype: entry.mimetype
      };
      const onDownload = vi.fn();
      const onSaveMediaFile = vi.fn(async () => undefined);
      const rendered = render(
        <TimelineMediaAttachment
          media={media}
          progress={null}
          downloadState={undefined}
          canDownload
          onDownload={onDownload}
          onOpenMediaViewer={vi.fn()}
          onSaveMediaFile={onSaveMediaFile}
          saveName={null}
          viewerEntry={viewerEntry}
        />
      );
      const tile = screen.getByRole("button", {
        name: t("timeline.downloadMedia", { filename: entry.filename })
      });
      fireEvent.click(tile);
      expect(onDownload).toHaveBeenCalledTimes(1);

      rendered.rerender(
        <TimelineMediaAttachment
          media={media}
          progress={null}
          downloadState={readyDownload(entry.mimetype)}
          canDownload
          onDownload={onDownload}
          onOpenMediaViewer={vi.fn()}
          onSaveMediaFile={onSaveMediaFile}
          saveName={null}
          viewerEntry={viewerEntry}
        />
      );
      const card = rendered.container.querySelector<HTMLElement>(".message-media");
      if (entry.inlineUrl !== "") {
        expect(onSaveMediaFile).not.toHaveBeenCalled();
        await waitFor(() =>
          expect(card?.querySelector(entry.category)?.getAttribute("src")).toBe("blob:koushi/test-player")
        );
      } else {
        expect(onSaveMediaFile).toHaveBeenCalledTimes(1);
        expect(onSaveMediaFile).toHaveBeenCalledWith(downloadRef, entry.filename, null);
        expect(card?.querySelector("audio, video")).toBeNull();
        expect(card?.getAttribute("data-actionable")).toBe("true");
      }
      rendered.unmount();
    }
  });
});

describe("fileTypeCategory", () => {
  it("uses the filename extension when the MIME type names no format", () => {
    expect(fileTypeCategory("slides.pptx", "application/octet-stream", "File")).toBe("slides");
    expect(fileTypeCategory("table.CSV", "text/plain", "File")).toBe("spreadsheet");
    expect(fileTypeCategory("paper.pdf", null, "File")).toBe("pdf");
    // #2119: `.markdown` is in the same table as `.md`.
    expect(fileTypeCategory("notes.markdown", "application/octet-stream", "File")).toBe("text");
    expect(fileTypeCategory("notes.markdown", null, "File")).toBe("text");
  });

  it("lets the extension decide the tile over a specific MIME type", () => {
    expect(fileTypeCategory("clip.ts", "video/mp2t", "File")).toBe("text");
    expect(fileTypeCategory("report.docx", "application/zip", "File")).toBe("document");
    expect(fileTypeCategory("book.xlsx", "application/zip", "File")).toBe("spreadsheet");
    expect(fileTypeCategory("data.tsv", "text/tab-separated-values", "File")).toBe("spreadsheet");
    expect(fileTypeCategory("letter.rtf", "text/rtf", "File")).toBe("document");
    expect(fileTypeCategory("photo.png", "application/octet-stream", "File")).toBe("image");
    expect(fileTypeCategory("plan.md", "application/pdf", "File")).toBe("text");
    expect(fileTypeCategory("huge.txt", "video/mp4", "File")).toBe("text");
  });

  it("falls back to the MIME type when there is no known extension", () => {
    expect(fileTypeCategory("report", XLSX_MIME, "File")).toBe("spreadsheet");
    expect(
      fileTypeCategory(
        "letter",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "File"
      )
    ).toBe("document");
    expect(fileTypeCategory("bundle", "application/zip", "File")).toBe("archive");
    expect(fileTypeCategory("clip", "video/mp4", "File")).toBe("video");
    expect(fileTypeCategory("notes", "text/plain", "File")).toBe("text");
  });

  it("falls back to the media kind, then to a generic file", () => {
    expect(fileTypeCategory("voice", null, "Audio")).toBe("audio");
    expect(fileTypeCategory("recording", "application/octet-stream", "Video")).toBe("video");
    expect(fileTypeCategory("blob", "application/octet-stream", "File")).toBe("other");
    expect(fileTypeCategory(".hidden", null, "File")).toBe("other");
  });
});

// #2119: a client or homeserver that sends a generic MIME type for a `.markdown`
// file must not hide the document preview the extension promises, and the same
// fallback must not invent a document for anything else.
describe("markdown document preview by extension (#2119)", () => {
  const DOCUMENT_DTO = {
    html: "<h1>Release plan</h1><p>Intro with <strong>bold</strong>.</p>",
    plain_text: "Release plan\nIntro with bold.",
    code_blocks: []
  };

  function renderWithDocumentPanel(
    media: NonNullable<TimelineItem["media"]>,
    downloadMimeType: string
  ): HTMLElement {
    render(
      <MarkdownDocumentOpenerContext.Provider value={vi.fn()}>
        <TimelineMediaAttachment
          media={media}
          progress={null}
          downloadState={readyDownload(downloadMimeType)}
          canDownload
          onDownload={vi.fn()}
          onOpenMediaViewer={vi.fn()}
          saveName={null}
          viewerEntry={viewerEntry}
        />
      </MarkdownDocumentOpenerContext.Provider>
    );
    const card = document.querySelector<HTMLElement>(".message-media");
    if (!card) throw new Error("file card not rendered");
    return card;
  }

  it("draws notes.markdown as a document with a generic MIME type", async () => {
    readDownloadedMarkdown.mockResolvedValue(DOCUMENT_DTO);
    const card = renderWithDocumentPanel(
      { ...textMedia(2048, "notes.markdown"), mimetype: "application/octet-stream" },
      "application/octet-stream"
    );

    await waitFor(() => expect(card.querySelector(".message-media-doc-preview")).not.toBeNull());
    expect(card.querySelector(".message-media-doc-preview")?.textContent).toContain("Release plan");
    expect(card.querySelector(".message-media-text-preview")).toBeNull();
    expect(readDownloadedMarkdown).toHaveBeenCalledTimes(1);
  });

  it("keeps an unknown extension with a generic MIME type off the document path", async () => {
    readDownloadedMarkdown.mockResolvedValue(DOCUMENT_DTO);
    const card = renderWithDocumentPanel(
      { ...textMedia(2048, "notes.zzz"), mimetype: "application/octet-stream" },
      "application/octet-stream"
    );

    await waitFor(() => expect(card.querySelector(".message-media-type-tile")).not.toBeNull());
    expect(card.querySelector(".message-media-doc-preview")).toBeNull();
    expect(readDownloadedMarkdown).not.toHaveBeenCalled();
  });

  it("does not let a .md name override a specific non-document type", async () => {
    readDownloadedMarkdown.mockResolvedValue(DOCUMENT_DTO);
    // The extension still picks the tile (text), so the plain-text preview path
    // is the pre-#2119 one; what must not happen is the Markdown document.
    readDownloadedText.mockResolvedValue("not a document");
    const card = renderWithDocumentPanel(
      { ...textMedia(2048, "plan.md"), mimetype: "image/png" },
      "image/png"
    );

    await waitFor(() => expect(card.querySelector(".message-media-type-tile")).not.toBeNull());
    expect(card.querySelector(".message-media-doc-preview")).toBeNull();
    expect(readDownloadedMarkdown).not.toHaveBeenCalled();
  });
});
