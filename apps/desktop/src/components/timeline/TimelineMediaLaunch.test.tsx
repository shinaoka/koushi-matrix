// @vitest-environment jsdom

import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { TimelineItem } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { TimelineMediaAttachment } from "./TimelineMedia";

// #2317: the Images panel opens a non-image tile by launching the timeline's
// own card, which runs the action a click on the card would take for its kind.

const readDownloadedText = vi.fn<(sourceRef: string) => Promise<string>>();
vi.mock("../../backend/linkMediaRuntime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../backend/linkMediaRuntime")>()),
  readDownloadedText: (sourceRef: string) => readDownloadedText(sourceRef)
}));

afterEach(() => {
  cleanup();
  readDownloadedText.mockReset();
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

const ready = (mime: string): TimelineMediaDownloadState => ({
  kind: "ready",
  source_ref: "download/1234567890123456/6543210987654321",
  width: null,
  height: null,
  mime_type: mime
});

function launchCard(
  item: NonNullable<TimelineItem["media"]>,
  downloadState: TimelineMediaDownloadState | undefined
) {
  const onDownload = vi.fn();
  const onSaveMediaFile = vi.fn(async () => undefined);
  const onSettled = vi.fn();
  const element = (state: TimelineMediaDownloadState | undefined) => (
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
      launch={{ onSettled }}
    />
  );
  const view = render(element(downloadState));
  return { onDownload, onSaveMediaFile, onSettled, rerender: (s: TimelineMediaDownloadState) => view.rerender(element(s)) };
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
});
