// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { setRendererSelectedAccountTabId } from "../backend/client";
import {
  MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS,
  MEDIA_LEASE_CAPACITY_ERROR
} from "../backend/linkMediaPort";
import {
  holdDownloadedMedia,
  managesMediaLeases,
  releaseDownloadedMedia,
  renewDownloadedMediaLease
} from "../backend/linkMediaRuntime";
import { isDownloadedMediaHoldUsable, useDownloadedMediaHold } from "./useDownloadedMediaHold";

vi.mock("../backend/linkMediaRuntime", () => ({
  holdDownloadedMedia: vi.fn(async () => 11),
  managesMediaLeases: vi.fn(() => true),
  releaseDownloadedMedia: vi.fn(async () => undefined),
  renewDownloadedMediaLease: vi.fn(async () => true)
}));

const REF = "download/1234567890123456/6543210987654321";
const OTHER = "download/abcdefabcdefabcd/6543210987654321";

async function settle() {
  await Promise.resolve();
  await Promise.resolve();
}

afterEach(() => {
  vi.clearAllMocks();
  vi.useRealTimers();
  setRendererSelectedAccountTabId(null);
});

describe("useDownloadedMediaHold (#2509)", () => {
  it("holds the file while shown and releases it on unmount", async () => {
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF));
    await settle();
    expect(holdDownloadedMedia).toHaveBeenCalledWith(REF, undefined);
    expect(releaseDownloadedMedia).not.toHaveBeenCalled();

    unmount();
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(11, undefined);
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
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(1, undefined);
    expect(holdDownloadedMedia).toHaveBeenLastCalledWith(OTHER, undefined);
    unmount();
    expect(releaseDownloadedMedia).toHaveBeenLastCalledWith(2, undefined);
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
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(5, undefined);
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

  it("holds, renews and releases under the account tab shown when it was taken (#2605)", async () => {
    vi.useFakeTimers();
    setRendererSelectedAccountTabId("account:@a:example.invalid");
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF));
    await settle();
    expect(holdDownloadedMedia).toHaveBeenCalledWith(REF, "account:@a:example.invalid");
    setRendererSelectedAccountTabId("account:@b:example.invalid");
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(renewDownloadedMediaLease).toHaveBeenCalledWith(11, "account:@a:example.invalid");
    unmount();
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(11, "account:@a:example.invalid");
  });

  it("holds again when a renewal is refused instead of failing open (#2605)", async () => {
    vi.useFakeTimers();
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(11).mockResolvedValueOnce(12);
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF));
    await settle();
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(holdDownloadedMedia).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(renewDownloadedMediaLease).toHaveBeenLastCalledWith(12, undefined);
    unmount();
    // #2605 review B3: the refused lease is released before the re-hold, the
    // replacement on unmount.
    expect(vi.mocked(releaseDownloadedMedia).mock.calls).toEqual([
      [11, undefined],
      [12, undefined]
    ]);
    expect(vi.mocked(releaseDownloadedMedia).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(holdDownloadedMedia).mock.invocationCallOrder[1]
    );
  });

  it("reports the file missing when a lost lease cannot be held again (#2605)", async () => {
    vi.useFakeTimers();
    const missing = vi.fn();
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(11).mockResolvedValueOnce(null);
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF, missing));
    await settle();
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(missing).toHaveBeenCalledWith(REF);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(renewDownloadedMediaLease).toHaveBeenCalledTimes(1);
    unmount();
    // #2605 review B3: only the lost lease, released before the re-hold.
    expect(vi.mocked(releaseDownloadedMedia).mock.calls).toEqual([[11, undefined]]);
  });

  it("reports the file missing when re-hold is refused with lease_capacity (#2605 F2)", async () => {
    vi.useFakeTimers();
    const missing = vi.fn();
    vi.mocked(holdDownloadedMedia)
      .mockResolvedValueOnce(11)
      .mockRejectedValueOnce(MEDIA_LEASE_CAPACITY_ERROR);
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF, missing));
    await settle();
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(missing).toHaveBeenCalledTimes(1);
    expect(missing).toHaveBeenCalledWith(REF);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(renewDownloadedMediaLease).toHaveBeenCalledTimes(1);
    unmount();
    // #2605 review B3: only the lost lease, released before the re-hold.
    expect(vi.mocked(releaseDownloadedMedia).mock.calls).toEqual([[11, undefined]]);
  });

  it("reports the file missing when re-hold rejects with an IPC error or resolves undefined (#2605 F2)", async () => {
    vi.useFakeTimers();
    const missingOnIpcError = vi.fn();
    vi.mocked(holdDownloadedMedia)
      .mockResolvedValueOnce(11)
      .mockRejectedValueOnce(new Error("ipc channel closed"));
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    const first = renderHook(() => useDownloadedMediaHold(REF, missingOnIpcError));
    await settle();
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(missingOnIpcError).toHaveBeenCalledTimes(1);
    expect(missingOnIpcError).toHaveBeenCalledWith(REF);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(renewDownloadedMediaLease).toHaveBeenCalledTimes(1);
    first.unmount();
    expect(vi.mocked(releaseDownloadedMedia).mock.calls).toEqual([[11, undefined]]);

    vi.clearAllMocks();
    const missingOnUndefined = vi.fn();
    vi.mocked(holdDownloadedMedia)
      .mockResolvedValueOnce(21)
      .mockResolvedValueOnce(undefined);
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    const second = renderHook(() => useDownloadedMediaHold(REF, missingOnUndefined));
    await settle();
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(missingOnUndefined).toHaveBeenCalledTimes(1);
    expect(missingOnUndefined).toHaveBeenCalledWith(REF);
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    expect(renewDownloadedMediaLease).toHaveBeenCalledTimes(1);
    second.unmount();
    expect(vi.mocked(releaseDownloadedMedia).mock.calls).toEqual([[21, undefined]]);
  });

  it("releases the old lease before re-holding when renewal fails over IPC (#2605 review B3)", async () => {
    vi.useFakeTimers();
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(11).mockResolvedValueOnce(12);
    // The renewal IPC failed: Core may still hold lease 11.
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    vi.mocked(releaseDownloadedMedia).mockRejectedValueOnce(new Error("ipc channel closed"));
    const { unmount } = renderHook(() => useDownloadedMediaHold(REF));
    await settle();
    await vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
    // Best effort: a failing release does not block the re-hold.
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(11, undefined);
    expect(holdDownloadedMedia).toHaveBeenCalledTimes(2);
    unmount();
    expect(releaseDownloadedMedia).toHaveBeenLastCalledWith(12, undefined);
  });

  it("reports pending until Core confirms, held on a lease, and lost on refusal (#2605 review B4)", async () => {
    vi.useFakeTimers();
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(11).mockResolvedValueOnce(null);
    vi.mocked(renewDownloadedMediaLease).mockResolvedValueOnce(false);
    const { result, unmount } = renderHook(() => useDownloadedMediaHold(REF));
    expect(result.current).toBe("pending");
    await act(settle);
    expect(result.current).toBe("held");
    await act(() => vi.advanceTimersByTimeAsync(MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS));
    expect(result.current).toBe("lost");
    unmount();
  });

  it("reports a refused first hold as lost and a non-managed ref as unmanaged (#2605 review B4)", async () => {
    vi.mocked(holdDownloadedMedia).mockRejectedValueOnce(MEDIA_LEASE_CAPACITY_ERROR);
    const refused = renderHook(() => useDownloadedMediaHold(REF));
    await act(settle);
    expect(refused.result.current).toBe("lost");
    refused.unmount();
    expect(renderHook(() => useDownloadedMediaHold(null)).result.current).toBe("unmanaged");
    expect(renderHook(() => useDownloadedMediaHold("blob:abc")).result.current).toBe("unmanaged");
  });

  it("reports unmanaged in the browser shell, which has no lease port (#2605 review B4)", async () => {
    vi.mocked(managesMediaLeases).mockReturnValue(false);
    vi.mocked(holdDownloadedMedia).mockResolvedValueOnce(undefined);
    const { result, unmount } = renderHook(() => useDownloadedMediaHold(REF));
    expect(result.current).toBe("unmanaged");
    await act(settle);
    expect(result.current).toBe("unmanaged");
    unmount();
    vi.mocked(managesMediaLeases).mockReturnValue(true);
  });

  it("does not confirm a returning ref with the released lease's status (#2605 review)", async () => {
    let resolveSecond: (id: number | null) => void = () => undefined;
    vi.mocked(holdDownloadedMedia)
      .mockResolvedValueOnce(11)
      .mockReturnValueOnce(
        new Promise((done) => {
          resolveSecond = done;
        })
      );
    // A consumer like the timeline/viewer: mounts the managed URL and starts a
    // read only on a usable status.
    const mounted: (string | null)[] = [];
    const read = vi.fn();
    const { result, rerender, unmount } = renderHook(
      ({ sourceRef }: { sourceRef: string | null }) => {
        const status = useDownloadedMediaHold(sourceRef);
        const usable = sourceRef !== null && isDownloadedMediaHoldUsable(status);
        mounted.push(usable ? sourceRef : null);
        useEffect(() => {
          if (usable) read(sourceRef);
        }, [usable, sourceRef]);
        return status;
      },
      { initialProps: { sourceRef: REF as string | null } }
    );
    await act(settle);
    expect(result.current).toBe("held");
    expect(read).toHaveBeenCalledTimes(1);

    // The attachment leaves the active range: its lease is released.
    rerender({ sourceRef: null });
    expect(releaseDownloadedMedia).toHaveBeenCalledWith(11, undefined);

    // It returns while the second hold is deferred.
    mounted.length = 0;
    read.mockClear();
    rerender({ sourceRef: REF });
    await act(settle);
    expect(holdDownloadedMedia).toHaveBeenCalledTimes(2);
    expect(result.current).toBe("pending");
    expect(mounted.every((src) => src === null)).toBe(true);
    expect(read).not.toHaveBeenCalled();

    await act(async () => {
      resolveSecond(12);
      await settle();
    });
    expect(result.current).toBe("held");
    expect(mounted.at(-1)).toBe(REF);
    expect(read).toHaveBeenCalledTimes(1);
    unmount();
    expect(releaseDownloadedMedia).toHaveBeenLastCalledWith(12, undefined);
  });
});
