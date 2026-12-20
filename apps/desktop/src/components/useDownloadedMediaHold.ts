import { useEffect, useRef } from "react";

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
    let released = false;
    let leaseId: number | null = null;
    let renewTimer: ReturnType<typeof setInterval> | null = null;

    void holdDownloadedMedia(sourceRef).then((id) => {
      if (id === undefined) return;
      if (id === null) {
        if (!released) missing.current?.(sourceRef);
        return;
      }
      if (released) {
        void releaseDownloadedMedia(id);
      } else {
        leaseId = id;
        renewTimer = globalThis.setInterval(() => {
          if (released || leaseId === null) return;
          void renewDownloadedMediaLease(leaseId);
        }, MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
      }
    });
    return () => {
      released = true;
      if (renewTimer !== null) {
        globalThis.clearInterval(renewTimer);
        renewTimer = null;
      }
      if (leaseId !== null) {
        void releaseDownloadedMedia(leaseId);
      }
    };
  }, [sourceRef]);
}
