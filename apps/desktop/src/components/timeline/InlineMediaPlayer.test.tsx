// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { MediaPlayerTooLargeError } from "../../backend/linkMediaPort";
import { t } from "../../i18n/messages";
import { InlineMediaPlayer } from "./InlineMediaPlayer";

const createObjectURL = vi.fn<(blob: Blob) => string>();
const revokeObjectURL = vi.fn<(url: string) => void>();

beforeEach(() => {
  createObjectURL.mockReset();
  revokeObjectURL.mockReset();
  Object.defineProperty(URL, "createObjectURL", { configurable: true, value: createObjectURL });
  Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: revokeObjectURL });
});

afterEach(() => cleanup());

/** Render a video player whose bytes are already available. */
async function renderVideo() {
  createObjectURL.mockReturnValue("blob:koushi/video-1");
  const readBytes = vi.fn(async () => new Uint8Array([1, 2, 3]));
  const view = render(
    <InlineMediaPlayer kind="video" sourceRef="download/a/b" mimeType="video/mp4" filename="clip.mp4" readBytes={readBytes} />
  );
  const player = await screen.findByLabelText(t("timeline.mediaVideoPlayer", { filename: "clip.mp4" }));
  return { ...view, player, readBytes };
}

/** Report a `MediaError` the way the media stack does for a failed source. */
function failMedia(player: HTMLElement, code: number): void {
  Object.defineProperty(player, "error", { configurable: true, value: { code, message: "" } });
  fireEvent.error(player);
}

describe("InlineMediaPlayer (#2315)", () => {
  it("plays a blob: URL built from the IPC bytes and revokes it on unmount", async () => {
    createObjectURL.mockReturnValue("blob:koushi/video-1");
    const readBytes = vi.fn(async () => new Uint8Array([1, 2, 3]));
    const view = render(
      <InlineMediaPlayer kind="video" sourceRef="download/a/b" mimeType="video/mp4" filename="clip.mp4" readBytes={readBytes} />
    );
    const player = await screen.findByLabelText(t("timeline.mediaVideoPlayer", { filename: "clip.mp4" }));
    expect(player.getAttribute("src")).toBe("blob:koushi/video-1");
    expect(readBytes).toHaveBeenCalledWith("download/a/b");
    const blob = createObjectURL.mock.calls[0][0];
    expect(blob.type).toBe("video/mp4");
    expect(blob.size).toBe(3);
    expect(revokeObjectURL).not.toHaveBeenCalled();
    const pause = vi.spyOn(HTMLMediaElement.prototype, "pause");
    view.unmount();
    expect(pause).toHaveBeenCalled();
    expect(player.hasAttribute("src")).toBe(false);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:koushi/video-1");
    expect(revokeObjectURL).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["audio", "audio/ogg", "tone.ogg", "timeline.mediaAudioPlayer", "auto"],
    ["video", "video/webm", "clip.webm", "timeline.mediaVideoPlayer", "metadata"]
  ] as const)("preloads the %s blob as needed to know its duration at once", async (kind, mimeType, filename, label, preload) => {
    // WebKitGTK reads only the head of a blob: source under preload="metadata". An
    // Ogg duration lives in its last page, so audio needs "auto"; WebM and MP4
    // report theirs from the head, and "auto" would buffer a whole video.
    createObjectURL.mockReturnValue(`blob:koushi/${kind}`);
    const readBytes = vi.fn(async () => new Uint8Array([1]));
    render(
      <InlineMediaPlayer kind={kind} sourceRef="download/a/b" mimeType={mimeType} filename={filename} readBytes={readBytes} />
    );
    const player = await screen.findByLabelText(t(label, { filename }));
    expect(player.getAttribute("preload")).toBe(preload);
  });

  it("revokes the previous URL when the source changes", async () => {
    createObjectURL.mockReturnValueOnce("blob:koushi/one").mockReturnValueOnce("blob:koushi/two");
    const readBytes = vi.fn(async () => new Uint8Array([1]));
    const props = { kind: "audio" as const, mimeType: "audio/mpeg", filename: "a.mp3", readBytes };
    const view = render(<InlineMediaPlayer {...props} sourceRef="download/a/1" />);
    await waitFor(() => expect(createObjectURL).toHaveBeenCalledTimes(1));
    view.rerender(<InlineMediaPlayer {...props} sourceRef="download/a/2" />);
    await waitFor(() => expect(createObjectURL).toHaveBeenCalledTimes(2));
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:koushi/one");
    expect(revokeObjectURL).not.toHaveBeenCalledWith("blob:koushi/two");
  });

  it("loads no player for a file over the cap and says so", async () => {
    const readBytes = vi.fn(async () => {
      throw new MediaPlayerTooLargeError();
    });
    const { container } = render(
      <InlineMediaPlayer kind="video" sourceRef="download/a/b" mimeType="video/mp4" filename="big.mp4" readBytes={readBytes} />
    );
    expect(await screen.findByText(t("timeline.mediaPlayerTooLarge"))).toBeTruthy();
    expect(container.querySelector("video, audio")).toBeNull();
    expect(createObjectURL).not.toHaveBeenCalled();
  });

  it("says the format cannot be played when the media element reports MEDIA_ERR_SRC_NOT_SUPPORTED (#2350)", async () => {
    const { container, player, unmount } = await renderVideo();
    failMedia(player, 4);
    expect(await screen.findByText(t("timeline.mediaPlayerUnsupportedFormat"))).toBeTruthy();
    expect(container.querySelector("video, audio")).toBeNull();
    expect(revokeObjectURL).toHaveBeenCalledTimes(1);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:koushi/video-1");
    unmount();
    expect(revokeObjectURL).toHaveBeenCalledTimes(1);
  });

  it("says the format cannot be played when the media element reports MEDIA_ERR_DECODE (#2350)", async () => {
    const { container, player, rerender, unmount, readBytes } = await renderVideo();
    failMedia(player, 3);
    expect(await screen.findByText(t("timeline.mediaPlayerUnsupportedFormat"))).toBeTruthy();
    expect(container.querySelector("video, audio")).toBeNull();
    expect(revokeObjectURL).toHaveBeenCalledTimes(1);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:koushi/video-1");
    createObjectURL.mockReturnValueOnce("blob:koushi/video-2");
    rerender(
      <InlineMediaPlayer kind="video" sourceRef="download/a/c" mimeType="video/mp4" filename="clip2.mp4" readBytes={readBytes} />
    );
    await screen.findByLabelText(t("timeline.mediaVideoPlayer", { filename: "clip2.mp4" }));
    expect(revokeObjectURL).toHaveBeenCalledTimes(1);
    unmount();
    expect(revokeObjectURL).toHaveBeenCalledTimes(2);
    expect(revokeObjectURL).toHaveBeenNthCalledWith(2, "blob:koushi/video-2");
  });

  it("keeps the player for a network error (#2350)", async () => {
    const { container, player } = await renderVideo();
    failMedia(player, 2);
    await Promise.resolve();
    expect(screen.queryByText(t("timeline.mediaPlayerUnsupportedFormat"))).toBeNull();
    expect(container.querySelector("video")).toBe(player);
    expect(revokeObjectURL).not.toHaveBeenCalled();
  });

  it("creates no URL when unmounted before the bytes arrive", async () => {
    let resolve: (bytes: Uint8Array) => void = () => undefined;
    const readBytes = vi.fn(() => new Promise<Uint8Array>((r) => { resolve = r; }));
    const view = render(
      <InlineMediaPlayer kind="audio" sourceRef="download/a/b" mimeType="audio/mpeg" filename="a.mp3" readBytes={readBytes} />
    );
    view.unmount();
    resolve(new Uint8Array([1]));
    await Promise.resolve();
    expect(createObjectURL).not.toHaveBeenCalled();
  });
});
