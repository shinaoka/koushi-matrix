import { useEffect } from "react";

import { holdDownloadedMedia, releaseDownloadedMedia } from "../backend/linkMediaRuntime";

/**
 * #2509: keep `sourceRef` in Core's byte-budgeted media cache for as long as
 * the calling component shows it. Core pins a downloaded file only while its
 * timeline row is resident; a consumer that outlives the row — the media
 * viewer's player, which keeps issuing range requests — holds its own lease,
 * released when the source changes or the component unmounts. A hold that
 * resolves after the release point is released immediately.
 */
export function useDownloadedMediaHold(sourceRef: string | null): void {
  useEffect(() => {
    if (!sourceRef || !sourceRef.startsWith("download/")) {
      return;
    }
    let released = false;
    let leaseId: number | null = null;
    void holdDownloadedMedia(sourceRef).then((id) => {
      if (id === null) {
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
