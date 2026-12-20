// @vitest-environment jsdom

import { renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { holdDownloadedMedia, releaseDownloadedMedia } from "../backend/linkMediaRuntime";
import { useDownloadedMediaHold } from "./useDownloadedMediaHold";

vi.mock("../backend/linkMediaRuntime", () => ({
  holdDownloadedMedia: vi.fn(async () => 11),
  releaseDownloadedMedia: vi.fn(async () => undefined)
}));

const REF = "download/1234567890123456/6543210987654321";
const OTHER = "download/abcdefabcdefabcd/6543210987654321";

async function settle() {
  await Promise.resolve();
  await Promise.resolve();
}

afterEach(() => {
  vi.clearAllMocks();
});

describe("useDownloadedMediaHold (#2509)", () => {
  it("holds the file while shown and releases it on unmount", async () => {
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF));
    await settle();
    expect(holdDownloadedMedia).toHaveBeenCalledWith(REF);
    expect(releaseDownloadedMedia).not.toHaveBeenCalled();

    unmount();
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(11);
  });

  it("moves the hold when the shown file changes", async () => {
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(1).mockResolvedValueOnce(2);
    const { rerender, unmount } = renderHook(
      ({ sourceRef }: { sourceRef: string }) => useDownloadedMediaHold(sourceRef),
      { initialProps: { sourceRef: REF } }
    );
    await settle();
    rerender({ sourceRef: OTHER });
    await settle();
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(1);
    expect(holdDownloadedMedia).toHaveBeenLastCalledWith(OTHER);
    unmount();
    expect(releaseDownloadedMedia).toHaveBeenLastCalledWith(2);
  });

  it("releases a hold that resolves after the viewer closed", async () => {
    let resolve: (id: number | null) => void = () => undefined;
    vi.mocked(holdDownloadedMedia).mockReturnValueOnce(
      new Promise((done) => {
        resolve = done;
      })
    );
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF));
    unmount();
    expect(releaseDownloadedMedia).not.toHaveBeenCalled();
    resolve(5);
    await settle();
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(5);
  });

  it("does not request an original when cache lookup is unavailable", async () => {
    const missing = vi.fn();
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(undefined);
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF, missing));
    await settle();
    expect(missing).not.toHaveBeenCalled();
    unmount();
    expect(releaseDownloadedMedia).not.toHaveBeenCalled();
  });

  it("reacquires an evicted original only for the still active reader", async () => {
    const missing = vi.fn();
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(null).mockResolvedValueOnce(null);
    const { rerender, unmount } = renderHook(
      (ref: string) => useDownloadedMediaHold(ref, missing), { initialProps: REF }
    );
    rerender(OTHER);
    await settle();
    expect(missing).toHaveBeenCalledTimes(1);
    expect(missing).toHaveBeenCalledWith(OTHER);
    unmount();
  });

  it("holds nothing for a missing or non-cache source", async () => {
    renderHook(() => useDownloadedMediaHold(null)).unmount();
    renderHook(() => useDownloadedMediaHold("blob:abc")).unmount();
    await settle();
    expect(holdDownloadedMedia).not.toHaveBeenCalled();
    expect(releaseDownloadedMedia).not.toHaveBeenCalled();
  });
});
