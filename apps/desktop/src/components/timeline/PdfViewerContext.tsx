import { createContext, useCallback, useContext, useRef, useState, type ReactNode } from "react";

import { MediaPdfViewerDialog } from "./MediaPdfViewerDialog";

/**
 * A PDF viewer opened by an attachment card. The host owns the dialog, not the
 * card, so a row leaving the timeline's virtual window cannot unmount the open
 * viewer or reset its page, zoom and scroll position (#2587).
 */
export type PdfViewerRequest = {
  filename: string;
  readPdf: () => Promise<Uint8Array>;
  /** Called once after the viewer closes, e.g. for the gallery's launch card. */
  onClose?: () => void;
};

type OpenPdfViewer = (request: PdfViewerRequest) => void;

const PdfViewerOpenerContext = createContext<OpenPdfViewer | null>(null);

export function usePdfViewerOpener(): OpenPdfViewer | null {
  return useContext(PdfViewerOpenerContext);
}

/** Keeps the open viewer mounted outside the timeline's scroll container. */
export function PdfViewerHost({ children }: { children: ReactNode }) {
  const [request, setRequest] = useState<PdfViewerRequest | null>(null);
  const requestRef = useRef<PdfViewerRequest | null>(null);
  const open = useCallback((next: PdfViewerRequest) => {
    requestRef.current = next;
    setRequest(next);
  }, []);
  const close = useCallback(() => {
    const current = requestRef.current;
    if (!current) {
      return;
    }
    requestRef.current = null;
    setRequest(null);
    current.onClose?.();
  }, []);

  return (
    <PdfViewerOpenerContext.Provider value={open}>
      {children}
      {request ? (
        <MediaPdfViewerDialog
          filename={request.filename}
          readPdf={request.readPdf}
          onClose={close}
        />
      ) : null}
    </PdfViewerOpenerContext.Provider>
  );
}
