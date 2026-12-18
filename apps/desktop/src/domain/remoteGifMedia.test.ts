import { describe, expect, test, vi } from "vitest";

import { requestRemoteGifMedia } from "./remoteGifMedia";

function forward(url: string) {
  const dispatch = vi.fn(async () => ({ protocolVersion: 1 as const, admittedGeneration: 1 }));
  const requestedUrls = new Map<string, Promise<void>>();
  const run = requestRemoteGifMedia(url, { requestedUrls, dispatch });
  return { dispatch, requestedUrls, run };
}

describe("remote GIF media request (#2572)", () => {
  test("forwards an allowlisted loopback http provider URL to Core", async () => {
    const { dispatch, requestedUrls, run } = forward("http://127.0.0.1:43123/x.gif");
    await run;
    expect(dispatch).toHaveBeenCalledWith("http://127.0.0.1:43123/x.gif");
    expect(requestedUrls.size).toBe(0);
  });

  test("forwards non-loopback http so Core remains the rejection authority", async () => {
    const { dispatch, run } = forward("http://example.com/x.gif");
    await run;
    expect(dispatch).toHaveBeenCalledWith("http://example.com/x.gif");
  });

  test("forwards https URLs so Core remains the host allowlist authority", async () => {
    const { dispatch, run } = forward("https://example.com/x.gif");
    await run;
    expect(dispatch).toHaveBeenCalledWith("https://example.com/x.gif");
  });

  test("rejects non-http(s) schemes in the renderer", async () => {
    const { dispatch, run } = forward("file:///tmp/x.gif");
    await run;
    expect(dispatch).not.toHaveBeenCalled();
  });
});
