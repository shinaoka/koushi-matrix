import { ChevronLeft, ChevronRight, MoveHorizontal, ZoomIn, ZoomOut } from "lucide-react";
import type { KeyboardEvent as ReactKeyboardEvent, ReactNode } from "react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { ICON_SIZE } from "../../app/uiShared";
import { t } from "../../i18n/messages";
import { ModalDialog } from "../ModalDialog";
import { Tooltip } from "../Tooltip";
import type { PdfDocument } from "./pdfRenderer";
import { PDF_PREVIEW_MAX_PAGES } from "./filePreview";

const ZOOM_STEPS = [0.5, 0.75, 1, 1.25, 1.5, 2, 3] as const;
/** A step this close to the current scale is the same zoom, not the next one. */
const ZOOM_STEP_EPSILON = 0.01;

/**
 * The viewer opens fitted to the body's width (#2096 follow-up): slide decks
 * are often 1000+ points wide, so one CSS pixel per point overflowed the dialog.
 * A step is an explicit scale picked with the zoom buttons.
 */
type PdfZoom = { kind: "fit" } | { kind: "step"; index: number };

/**
 * #2096 stage 2: the whole PDF, with page navigation, the page count and zoom.
 *
 * The bytes come from Core's media cache through `readPdf` and are handed to
 * pdf.js as data; this dialog never fetches a URL and never writes to the user's
 * Downloads folder (the card's tile still does that). One page is drawn at a
 * time, so a 200-page file holds one canvas.
 */
export function MediaPdfViewerDialog({
  filename,
  readPdf,
  onClose
}: {
  filename: string;
  readPdf: () => Promise<Uint8Array>;
  onClose: () => void;
}) {
  const [state, setState] = useState<
    | { kind: "loading" }
    | { kind: "ready"; document: PdfDocument }
    | { kind: "failed" }
  >({ kind: "loading" });
  const [page, setPage] = useState(1);
  const [renderNote, setRenderNote] = useState<"none" | "partial" | "failed">("none");
  const [zoom, setZoom] = useState<PdfZoom>({ kind: "fit" });
  // The width a fitted page may take, and the scale the current page drew at.
  const [fitWidth, setFitWidth] = useState(0);
  const [drawnScale, setDrawnScale] = useState<number | null>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body) {
      return;
    }
    const measure = () => {
      const style = getComputedStyle(body);
      const padding = (parseFloat(style.paddingInlineStart) || 0) + (parseFloat(style.paddingInlineEnd) || 0);
      setFitWidth(Math.max(0, Math.floor(body.clientWidth - padding)));
    };
    measure();
    if (typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(body);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    let cancelled = false;
    let opened: PdfDocument | null = null;
    void (async () => {
      try {
        const [bytes, { openPdf }] = await Promise.all([readPdf(), import("./pdfRenderer")]);
        const document = await openPdf(bytes);
        if (cancelled || document.numPages > PDF_PREVIEW_MAX_PAGES || document.numPages < 1) {
          void document.destroy();
          if (!cancelled) {
            setState({ kind: "failed" });
          }
          return;
        }
        opened = document;
        setState({ kind: "ready", document });
      } catch {
        if (!cancelled) {
          setState({ kind: "failed" });
        }
      }
    })();
    return () => {
      cancelled = true;
      void opened?.destroy();
    };
  }, [readPdf]);

  const document = state.kind === "ready" ? state.document : null;
  // Primitive render inputs, so a resize re-renders only a fitted page.
  const stepScale = zoom.kind === "step" ? ZOOM_STEPS[zoom.index] : undefined;
  const fitCssWidth = zoom.kind === "fit" && fitWidth > 0 ? fitWidth : undefined;
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!document || !canvas) {
      return;
    }
    let stale = false;
    setRenderNote("none");
    // Without a measured width (no layout yet) a fitted page falls back to 1:1.
    const options =
      stepScale !== undefined
        ? { scale: stepScale }
        : fitCssWidth !== undefined
          ? { maxCssWidth: fitCssWidth }
          : { scale: 1 };
    const render = document.renderPage(page, canvas, options);
    render.done.then(
      ({ degraded, scale }) => {
        if (stale) {
          return;
        }
        setDrawnScale(scale);
        if (degraded) {
          setRenderNote("partial");
        }
      },
      () => {
        // A superseded render rejects too; only a current one is a failure the
        // reader must see instead of a stale page.
        if (!stale) {
          setRenderNote("failed");
        }
      }
    );
    return () => {
      stale = true;
      render.cancel();
    };
  }, [document, page, stepScale, fitCssWidth]);

  // A new page starts at its top-left, not where the previous one was scrolled.
  useEffect(() => {
    bodyRef.current?.scrollTo?.({ top: 0, left: 0 });
  }, [page]);

  const pageCount = document?.numPages ?? 0;
  const currentScale = stepScale ?? drawnScale;
  const zoomInIndex =
    currentScale === null ? -1 : ZOOM_STEPS.findIndex((step) => step > currentScale + ZOOM_STEP_EPSILON);
  const zoomOutIndex =
    currentScale === null ? -1 : ZOOM_STEPS.findLastIndex((step) => step < currentScale - ZOOM_STEP_EPSILON);
  const percent = currentScale === null ? null : Math.round(currentScale * 100);
  const goPrevious = () => setPage((current) => Math.max(1, current - 1));
  const goNext = () => setPage((current) => Math.min(pageCount, current + 1));

  // Like the gallery (#1810): an arrow pages unless it can still scroll the
  // focused page body that way.
  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!document || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) {
      return;
    }
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") {
      return;
    }
    const body = bodyRef.current;
    if (body && event.target === body) {
      const canScroll =
        event.key === "ArrowLeft"
          ? body.scrollLeft > 0
          : body.scrollLeft < body.scrollWidth - body.clientWidth - 1;
      if (canScroll) {
        return;
      }
    }
    event.preventDefault();
    if (event.key === "ArrowLeft") {
      goPrevious();
    } else {
      goNext();
    }
  };

  return (
    <ModalDialog className="media-pdf-viewer-dialog" title={filename} onClose={onClose}>
      <div className="media-pdf-viewer" onKeyDown={onKeyDown}>
        <div className="media-pdf-viewer-toolbar" role="toolbar" aria-label={filename}>
          <ViewerButton
            label={t("timeline.pdfViewerPrevious")}
            disabled={!document || page <= 1}
            onClick={goPrevious}
          >
            <ChevronLeft size={ICON_SIZE.control} aria-hidden="true" />
          </ViewerButton>
          <span className="media-pdf-viewer-page" aria-live="polite">
            {document ? t("timeline.pdfViewerPage", { page, count: pageCount }) : ""}
          </span>
          <ViewerButton
            label={t("timeline.pdfViewerNext")}
            disabled={!document || page >= pageCount}
            onClick={goNext}
          >
            <ChevronRight size={ICON_SIZE.control} aria-hidden="true" />
          </ViewerButton>
          <span className="media-pdf-viewer-spacer" />
          <ViewerButton
            label={t("timeline.pdfViewerZoomOut")}
            disabled={!document || zoomOutIndex < 0}
            onClick={() => setZoom({ kind: "step", index: zoomOutIndex })}
          >
            <ZoomOut size={ICON_SIZE.control} aria-hidden="true" />
          </ViewerButton>
          <span
            className="media-pdf-viewer-zoom"
            aria-label={percent === null ? undefined : t("timeline.pdfViewerZoomLevel", { percent })}
          >
            {percent === null ? "" : `${percent}%`}
          </span>
          <ViewerButton
            label={t("timeline.pdfViewerZoomIn")}
            disabled={!document || zoomInIndex < 0}
            onClick={() => setZoom({ kind: "step", index: zoomInIndex })}
          >
            <ZoomIn size={ICON_SIZE.control} aria-hidden="true" />
          </ViewerButton>
          <ViewerButton
            label={t("timeline.pdfViewerFitWidth")}
            disabled={!document}
            pressed={zoom.kind === "fit"}
            onClick={() => setZoom({ kind: "fit" })}
          >
            <MoveHorizontal size={ICON_SIZE.control} aria-hidden="true" />
          </ViewerButton>
        </div>
        <div ref={bodyRef} className="media-pdf-viewer-body" tabIndex={0}>
          {state.kind === "loading" ? (
            <p className="media-pdf-viewer-note">{t("timeline.pdfViewerLoading")}</p>
          ) : null}
          {state.kind === "failed" ? (
            <p className="media-pdf-viewer-note">{t("timeline.mediaPdfPreviewFailed")}</p>
          ) : null}
          {renderNote === "partial" ? (
            <p className="media-pdf-viewer-note">{t("timeline.pdfContentPartial")}</p>
          ) : null}
          {renderNote === "failed" ? (
            <p className="media-pdf-viewer-note">{t("timeline.mediaPdfPreviewFailed")}</p>
          ) : null}
          {document ? <canvas ref={canvasRef} className="media-pdf-viewer-canvas" /> : null}
        </div>
      </div>
    </ModalDialog>
  );
}

/** The media gallery's footer button: a plain icon button with a tooltip. */
function ViewerButton({
  label,
  disabled,
  pressed,
  onClick,
  children
}: {
  label: string;
  disabled: boolean;
  pressed?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip label={label} placement="below">
      {(tooltipProps) => (
        <button
          type="button"
          className={pressed ? "icon-button is-active" : "icon-button"}
          aria-label={label}
          aria-pressed={pressed}
          disabled={disabled}
          onClick={onClick}
          {...tooltipProps}
        >
          {children}
        </button>
      )}
    </Tooltip>
  );
}
