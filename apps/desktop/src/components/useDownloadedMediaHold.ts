import { useEffect, useRef } from "react";

import { holdDownloadedMedia, releaseDownloadedMedia } from "../backend/linkMediaRuntime";

/**
 * #2509: keep `sourceRef` in Core's byte-budgeted media cache for as long as
 * the calling component shows it. Core releases the handoff pin after
 * publication. A consumer such as the media
 * viewer player that issues range requests holds its own lease,
 * released when the source changes or the component unmounts. A hold that
 * resolves after the release point is released immediately.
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
      }
    });
    return () => {
      released = true;
      if (leaseId !== null) {
        void releaseDownloadedMedia(leaseId);
      }
    };
  }, [sourceRef]);
}
