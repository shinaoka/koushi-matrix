// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { operationFailureLabel } from "../../app/uiShared";
import type {
  OperationFailureKind as CoreEventOperationFailureKind,
  TimelineFailureKind,
  TimelineItem
} from "../../domain/coreEvents";
import type { OperationFailureKind, TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { PDF_AUTO_THUMBNAIL_MAX_BYTES } from "./filePreview";
import { TimelineMediaAttachment } from "./TimelineMedia";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeMedia(
  overrides: Partial<NonNullable<TimelineItem["media"]>> = {}
): NonNullable<TimelineItem["media"]> {
  return {
    kind: "File",
    filename: "archive.tar.gz",
    source: {
      mxc_uri: "mxc://example.invalid/huge-attachment",
      encrypted: false,
      encryption_version: null
    },
    mimetype: "application/gzip",
    size: 300 * 1024 * 1024,
    width: null,
    height: null,
    thumbnail: null,
    ...overrides
  };
}

const TOO_LARGE_DOWNLOAD: TimelineMediaDownloadState = {
  kind: "failed",
  failure_kind: "tooLarge"
};

function readyPreview(mimeType: string): TimelineMediaDownloadState {
  return {
    kind: "ready",
    source_ref: "display/1234567890123456/6543210987654321",
    width: 320,
    height: 240,
    mime_type: mimeType
  };
}

describe("timeline attachment TooLarge failure (#2712)", () => {
  it("mirrors tooLarge in TypeScript failure unions and operationFailureLabel", () => {
    const stateFailure: OperationFailureKind = "tooLarge";
    const eventFailure: CoreEventOperationFailureKind = "tooLarge";
    const timelineFailure: TimelineFailureKind = "TooLarge";

    expect(stateFailure).toBe("tooLarge");
    expect(eventFailure).toBe("tooLarge");
    expect(timelineFailure).toBe("TooLarge");
    expect(operationFailureLabel(stateFailure)).toBe(t("directory.failureTooLarge"));
  });

  it("shows a too-large file status without Retry or click-to-download", () => {
    const onDownload = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia()}
        progress={null}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "file", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const card = container.querySelector<HTMLElement>(".message-media-file")!;
    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(card.querySelector(".message-media-error")).not.toBeNull();
    expect(card.textContent).not.toContain(t("timeline.mediaDownloadFailed"));
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "archive.tar.gz" })
      })
    ).toBeNull();
    expect(card.getAttribute("data-actionable")).toBeNull();

    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("shows a too-large image placeholder without Retry or Download hover actions", () => {
    const onDownload = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "huge-photo.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const placeholder = container.querySelector(".message-media-image-placeholder");
    expect(placeholder?.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(placeholder?.textContent).not.toContain(t("timeline.mediaDownloadFailed"));
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "huge-photo.png" })
      })
    ).toBeNull();
    expect(
      screen.getByRole("button", {
        name: t("timeline.mediaDetails", { filename: "huge-photo.png" })
      })
    ).toBeTruthy();
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("shows a too-large image placeholder when previewState reports tooLarge", () => {
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "huge-preview.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={{ kind: "notRequested" }}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "huge-preview.png" })
      })
    ).toBeNull();
  });

  it("shows a too-large sticker placeholder without Retry", () => {
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Sticker",
          filename: "huge-sticker.webp",
          mimetype: "image/webp",
          width: 512,
          height: 512
        })}
        progress={null}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
  });

  it("keeps generic failure text and Retry for non-TooLarge image failures", () => {
    const onDownload = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "retry-photo.png",
          mimetype: "image/png",
          size: 48 * 1024,
          width: 640,
          height: 480
        })}
        progress={null}
        downloadState={{ kind: "failed", failure_kind: "network" }}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadFailed")
    );
    fireEvent.click(screen.getByRole("button", { name: t("timeline.mediaDownloadRetry") }));
    expect(onDownload).toHaveBeenCalledTimes(1);
  });

  it("shows the too-large placeholder without Open, Save, or Retry when an image preview is ready but the original is tooLarge", () => {
    const onDownload = vi.fn();
    const onOpenMediaViewer = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "preview-ready-huge.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={readyPreview("image/png")}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={onOpenMediaViewer}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={{
          eventId: "$huge-img:example.invalid",
          filename: "preview-ready-huge.png",
          kind: "Image",
          size: 300 * 1024 * 1024,
          width: 4000,
          height: 3000,
          mimetype: "image/png",
          encrypted: false,
          saveName: null
        }}
      />
    );

    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector(".message-media-image-placeholder")).not.toBeNull();
    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(screen.queryByRole("button", { name: t("timeline.mediaOpenFile") })).toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "preview-ready-huge.png" })
      })
    ).toBeNull();
    expect(container.querySelector(".message-media-placeholder-save")).toBeNull();
    expect(onDownload).not.toHaveBeenCalled();
    expect(onOpenMediaViewer).not.toHaveBeenCalled();
  });

  it("hides placeholder Save when an undecodable ready preview coexists with a tooLarge original", () => {
    const onDownload = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "huge-photo.heif",
          mimetype: "image/heif",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={readyPreview("image/heif")}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(container.querySelector(".message-media-placeholder-save")).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "huge-photo.heif" })
      })
    ).toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("shows the too-large placeholder without Retry when a sticker preview is ready but the original is tooLarge", () => {
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Sticker",
          filename: "preview-ready-huge-sticker.webp",
          mimetype: "image/webp",
          width: 512,
          height: 512
        })}
        progress={null}
        previewState={readyPreview("image/webp")}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={vi.fn()}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector(".message-media-image-placeholder")).not.toBeNull();
    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(container.querySelector(".message-media-placeholder-save")).toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
  });

  it("shows a too-large file status and blocks actions when only previewState failed as tooLarge", () => {
    const onDownload = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({ filename: "preview-only-huge.bin", mimetype: "application/octet-stream" })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={{ kind: "notRequested" }}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "file", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const card = container.querySelector<HTMLElement>(".message-media-file")!;
    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(card.querySelector(".message-media-error")).not.toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "preview-only-huge.bin" })
      })
    ).toBeNull();
    expect(card.getAttribute("data-actionable")).toBeNull();

    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("blocks viewer-only PDF click-to-download and Download tile when previewState failed as tooLarge", () => {
    const onDownload = vi.fn();
    const { container } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          filename: "viewer-only.pdf",
          mimetype: "application/pdf",
          size: PDF_AUTO_THUMBNAIL_MAX_BYTES + 1
        })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={{ kind: "notRequested" }}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "file", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const card = container.querySelector<HTMLElement>(".message-media-file")!;
    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(card.querySelector(".message-media-error")).not.toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "viewer-only.pdf" })
      })
    ).toBeNull();
    expect(card.getAttribute("data-actionable")).toBeNull();

    fireEvent.click(card);
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("lets previewState tooLarge win over a generic-failed original and hides Retry (image and file)", () => {
    const onDownload = vi.fn();
    const genericFailure: TimelineMediaDownloadState = {
      kind: "failed",
      failure_kind: "network"
    };
    const { container, unmount } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "mixed-preview-too-large.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={genericFailure}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(container.textContent).not.toContain(t("timeline.mediaDownloadFailed"));
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "mixed-preview-too-large.png" })
      })
    ).toBeNull();
    unmount();

    const fileRender = render(
      <TimelineMediaAttachment
        media={makeMedia({
          filename: "mixed-preview-too-large.bin",
          mimetype: "application/octet-stream"
        })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={genericFailure}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "file", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const card = fileRender.container.querySelector<HTMLElement>(".message-media-file")!;
    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(card.textContent).not.toContain(t("timeline.mediaDownloadFailed"));
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(card.getAttribute("data-actionable")).toBeNull();
    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("lets original tooLarge win over a generic-failed preview and hides Retry (image and file)", () => {
    const onDownload = vi.fn();
    const genericFailure: TimelineMediaDownloadState = {
      kind: "failed",
      failure_kind: "network"
    };
    const { container, unmount } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "mixed-original-too-large.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={genericFailure}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(container.textContent).not.toContain(t("timeline.mediaDownloadFailed"));
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "mixed-original-too-large.png" })
      })
    ).toBeNull();
    unmount();

    const fileRender = render(
      <TimelineMediaAttachment
        media={makeMedia({
          filename: "mixed-original-too-large.bin",
          mimetype: "application/octet-stream"
        })}
        progress={null}
        previewState={genericFailure}
        downloadState={TOO_LARGE_DOWNLOAD}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "file", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    const card = fileRender.container.querySelector<HTMLElement>(".message-media-file")!;
    expect(card.querySelector(".message-media-meta")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(card.textContent).not.toContain(t("timeline.mediaDownloadFailed"));
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(card.getAttribute("data-actionable")).toBeNull();
    fireEvent.click(card.querySelector(".message-media-title")!);
    expect(onDownload).not.toHaveBeenCalled();
  });

  it("lets previewState tooLarge win over a pending or ready original", () => {
    const onDownload = vi.fn();
    const { container, unmount } = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "preview-too-large-pending.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={{ kind: "pending", progress: { current: 50, total: 100 } }}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(container.querySelector('[role="progressbar"]')).toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "preview-too-large-pending.png" })
      })
    ).toBeNull();
    unmount();

    const readyRender = render(
      <TimelineMediaAttachment
        media={makeMedia({
          kind: "Image",
          filename: "preview-too-large-ready.png",
          mimetype: "image/png",
          width: 4000,
          height: 3000
        })}
        progress={null}
        previewState={TOO_LARGE_DOWNLOAD}
        downloadState={readyPreview("image/png")}
        canDownload
        onDownload={onDownload}
        onOpenMediaViewer={vi.fn()}
        onSaveMediaFile={vi.fn(async () => undefined)}
        saveName={{ kind: "image", timestampMs: 1_800_000_000_000 }}
        viewerEntry={null}
      />
    );

    expect(readyRender.container.querySelector("img")).toBeNull();
    expect(readyRender.container.querySelector(".message-media-error")?.textContent).toBe(
      t("timeline.mediaDownloadTooLarge")
    );
    expect(screen.queryByRole("button", { name: t("timeline.mediaOpenFile") })).toBeNull();
    expect(screen.queryByRole("button", { name: t("timeline.mediaDownloadRetry") })).toBeNull();
    expect(
      screen.queryByRole("button", {
        name: t("timeline.downloadMedia", { filename: "preview-too-large-ready.png" })
      })
    ).toBeNull();
    expect(onDownload).not.toHaveBeenCalled();
  });
});
