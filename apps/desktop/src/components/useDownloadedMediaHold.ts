import { useEffect, useRef, useState } from "react";

import { rendererSelectedAccountTabId } from "../backend/client";
import { MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS } from "../backend/linkMediaPort";
import {
  holdDownloadedMedia,
  managesMediaLeases,
  releaseDownloadedMedia,
  renewDownloadedMediaLease
} from "../backend/linkMediaRuntime";

/**
 * #2605 review B4: whether a managed source may be mounted.
 * - `unmanaged`: no managed cache file (no ref, not a `download/` ref, or the
 *   browser QA shell, which has no lease port); nothing to protect.
 * - `pending`: the first hold or a re-hold after a lost renewal is in flight.
 * - `held`: Core confirmed a lease that protects the file.
 * - `lost`: the hold was refused or failed; the file is not protected.
 */
export type DownloadedMediaHoldStatus = "unmanaged" | "pending" | "held" | "lost";

/** A managed source may be mounted only on a confirmed hold. */
export function isDownloadedMediaHoldUsable(status: DownloadedMediaHoldStatus): boolean {
  return status === "unmanaged" || status === "held";
}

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
 *
 * Returns the hold status for `sourceRef`; callers gate the managed source on
 * [`isDownloadedMediaHoldUsable`] so a refused or lost hold leaves no managed
 * URL mounted (#2605 review B4).
 */
export function useDownloadedMediaHold(
  sourceRef: string | null,
  onMissing?: (sourceRef: string) => void
): DownloadedMediaHoldStatus {
  const missing = useRef(onMissing);
  missing.current = onMissing;
  // #2605 review: a reported status belongs to one acquisition, not just to
  // a ref string. Each effect run takes a fresh token and its cleanup retires
  // it, so a status reported for a released acquisition (A -> null -> A
  // without unmounting) never confirms the next acquisition of the same ref.
  const activeAcquisition = useRef<{ ref: string } | null>(null);
  const [hold, setHold] = useState<{
    acquisition: { ref: string };
    status: DownloadedMediaHoldStatus;
  } | null>(null);
  const managed = sourceRef !== null && sourceRef.startsWith("download/");
  useEffect(() => {
    if (!sourceRef || !sourceRef.startsWith("download/")) {
      return;
    }
    const ref = sourceRef;
    const accountTabId = rendererSelectedAccountTabId() ?? undefined;
    const acquisition = { ref };
    activeAcquisition.current = acquisition;
    let released = false;
    function report(status: DownloadedMediaHoldStatus): void {
      if (!released) setHold({ acquisition, status });
    }
    // Required for correctness: this update forces the re-render in which the
    // render-time read of activeAcquisition.current sees the new acquisition.
    report("pending");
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
        report("unmanaged");
        return;
      }
      if (id === null || id === undefined) {
        stopRenewal();
        report("lost");
        if (!released) missing.current?.(ref);
        return;
      }
      if (released) {
        void releaseDownloadedMedia(id, accountTabId);
        return;
      }
      leaseId = id;
      report("held");
      if (renewTimer === null) {
        renewTimer = globalThis.setInterval(renew, MEDIA_CACHE_LEASE_RENEW_INTERVAL_MS);
      }
    }

    function renew(): void {
      const current = leaseId;
      if (released || current === null) return;
      void renewDownloadedMediaLease(current, accountTabId).then(async (renewed) => {
        if (renewed || released || leaseId !== current) return;
        // Lost renewal: the old lease no longer protects the file, so the
        // managed source is unmounted until a replacement is confirmed.
        leaseId = null;
        report("pending");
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
      if (activeAcquisition.current === acquisition) activeAcquisition.current = null;
      stopRenewal();
      if (leaseId !== null) {
        void releaseDownloadedMedia(leaseId, accountTabId);
        leaseId = null;
      }
    };
  }, [sourceRef]);
  // The browser shell has no lease port: its sources mount as before.
  if (!managed || !managesMediaLeases()) return "unmanaged";
  // Until the current acquisition's own hold reports, nothing is confirmed:
  // a render before its effect ran (a new or returning ref) sees no active
  // acquisition, or a stale one, and stays pending.
  // A render for a new ref before the old cleanup ran still sees the old
  // acquisition active, so the ref is checked as well.
  return hold !== null &&
    hold.acquisition === activeAcquisition.current &&
    hold.acquisition.ref === sourceRef
    ? hold.status
    : "pending";
}
