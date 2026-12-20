import { useEffect, useRef } from "react";

import { rendererSelectedAccountTabId } from "../backend/client";
import { MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS } from "../backend/linkMediaPort";
import {
  holdDownloadedMedia,
  releaseDownloadedMedia,
  renewDownloadedMediaLease
} from "../backend/linkMediaRuntime";

/**
 * #2509/#2605: keep `sourceRef` in Core's byte-budgeted media cache for as long
 * as the calling external reader shows it. Renews on the frozen 10-minute
 * heartbeat before the 30-minute inactivity expiry, stops renewal immediately
 * on local release, and releases late acquisitions immediately.
 *
 * The lease belongs to the account tab shown when it was taken; renewal and
 * release name that tab, so an account switch cannot strand it. A refused
 * renewal (expired, another session's, or Core unreachable) fails closed: the
 * reader holds the file again, and a file that is gone is reported through
 * `onMissing` exactly like a first-hold miss.
 */
export function useDownloadedMediaHold(
  sourceRef: string | null,
  onMissing?: (sourceRef: string) => void
): void {
  const missing = useRef(onMissing);
  missing.current = onMissing;
  useEffect(() => {
    if (!sourceRef || !sourceRef.startsWith("download/")) {
      return;
    }
    const ref = sourceRef;
    const accountTabId = rendererSelectedAccountTabId() ?? undefined;
    let released = false;
    let leaseId: number | null = null;
    let renewTimer: ReturnType<typeof setInterval> | null = null;

    function stopRenewal(): void {
      if (renewTimer !== null) {
        globalThis.clearInterval(renewTimer);
        renewTimer = null;
      }
    }

    function adopt(id: number | null | undefined, reholding: boolean): void {
      if (id === undefined && !reholding) {
        // The browser QA shell has no managed cache: nothing is protected,
        // nothing to renew.
        stopRenewal();
        return;
      }
      if (id === null || id === undefined) {
        stopRenewal();
        if (!released) missing.current?.(ref);
        return;
      }
      if (released) {
        void releaseDownloadedMedia(id, accountTabId);
        return;
      }
      leaseId = id;
      if (renewTimer === null) {
        renewTimer = globalThis.setInterval(renew, MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
      }
    }

    function renew(): void {
      const current = leaseId;
      if (released || current === null) return;
      void renewDownloadedMediaLease(current, accountTabId).then(async (renewed) => {
        if (renewed || released || leaseId !== current) return;
        // Lost renewal: the old lease no longer protects the file.
        leaseId = null;
        // #2605 review B3: an IPC error does not prove Core dropped the old
        // lease. Release it first (an expired id is a no-op) so it cannot pin
        // one of the 64 lease slots until expiry after the reader closes.
        await releaseDownloadedMedia(current, accountTabId).catch(() => undefined);
        if (released) return;
        void holdDownloadedMedia(ref, accountTabId)
          .catch(() => null)
          .then((id) => adopt(id, true));
      });
    }

    void holdDownloadedMedia(ref, accountTabId)
      .catch(() => null)
      .then((id) => adopt(id, false));
    return () => {
      released = true;
      stopRenewal();
      if (leaseId !== null) {
        void releaseDownloadedMedia(leaseId, accountTabId);
        leaseId = null;
      }
    };
  }, [sourceRef]);
}
