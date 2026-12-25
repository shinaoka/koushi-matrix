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
});
