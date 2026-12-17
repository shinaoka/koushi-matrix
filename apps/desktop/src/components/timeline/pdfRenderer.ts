import * as pdfjs from "pdfjs-dist";
import type { PDFDocumentProxy, PDFPageProxy, RenderTask } from "pdfjs-dist";
import pdfWorkerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";

import { PDF_AUTO_THUMBNAIL_MAX_BYTES } from "./filePreview";

/**
 * #2096 stage 2: the only module that imports pdf.js. Callers load it with a
 * dynamic `import()` so the library stays out of the timeline's first chunk.
 *
 * The document is parsed from bytes the Rust command returned: nothing here
 * fetches a URL, so the page's `connect-src` stays closed and no third party
 * sees the file. The worker is bundled by Vite and runs under `worker-src
 * 'self' blob:`.
 */

/** Largest image pdf.js may decode, in pixels; a small file can inflate far past this. */
export const PDF_MAX_IMAGE_PIXELS = 16 * 1024 * 1024;
/** Largest canvas the viewer may allocate, in device pixels (64 MiB of RGBA). */
export const PDF_MAX_CANVAS_PIXELS = 16 * 1024 * 1024;
/**
 * #2545: renderer payload one PDF thumbnail job reserves before it loads the
 * document and holds until it settles (state-machine.md, Bounds): the source
 * bytes (at most `PDF_AUTO_THUMBNAIL_MAX_BYTES`) plus the thumbnail canvas
 * backing store, which is capped to the remainder. Bytes, not pixels.
 */
export const PDF_THUMBNAIL_JOB_RESERVED_BYTES = 16 * 1024 * 1024;
/** RGBA backing store of one canvas pixel. */
const CANVAS_BYTES_PER_PIXEL = 4;

/** A PDF too large for the automatic thumbnail's source cap; it is never parsed. */
export class PdfThumbnailOverBudget extends Error {
  constructor() {
    super("pdf exceeds the thumbnail reservation");
  }
}

/**
 * Canvas pixels a thumbnail job may allocate once `sourceBytes` of the
 * reservation hold the document. A source above the cap has no budget.
 */
export function pdfThumbnailCanvasMaxPixels(sourceBytes: number): number {
  if (!(Number.isFinite(sourceBytes) && sourceBytes >= 0) || sourceBytes > PDF_AUTO_THUMBNAIL_MAX_BYTES) {
    throw new PdfThumbnailOverBudget();
  }
  return Math.floor((PDF_THUMBNAIL_JOB_RESERVED_BYTES - sourceBytes) / CANVAS_BYTES_PER_PIXEL);
}
/** How long a parse may take before the document is destroyed and reported failed. */
export const PDF_PARSE_TIMEOUT_MS = 15_000;

export interface PdfDocument {
  readonly numPages: number;
  /**
   * Draw one page, 1-based, onto `canvas`. `scale` is CSS pixels per PDF point;
   * `maxCssWidth` shrinks it so the page is no wider than that. The page's own
   * size is untrusted, so the result is also clamped to a fixed pixel budget.
   */
  renderPage(
    pageNumber: number,
    canvas: HTMLCanvasElement,
    options: PdfRenderOptions
  ): PdfRender;
  destroy(): Promise<void>;
}

export interface PdfRenderOptions {
  scale?: number;
  maxCssWidth?: number;
  /** A tighter canvas budget than `PDF_MAX_CANVAS_PIXELS`, in device pixels. */
  maxCanvasPixels?: number;
}

export interface PdfRender {
  /** Resolves when the page is drawn; rejects with `cancelled: true` when superseded. */
  done: Promise<PdfRenderResult>;
  cancel(): void;
}

export interface PdfRenderResult {
  /** The page drew, but part of it (a font the file does not embed) could not be. */
  degraded: boolean;
  /** CSS pixels per PDF point the page was drawn at, after fitting and the pixel budget. */
  scale: number;
}

export class PdfRenderCancelled extends Error {
  constructor() {
    super("pdf render cancelled");
  }
}

export class PdfWorkerError extends Error {
  constructor(message: string) {
    super(message);
  }
}

/**
 * The worker is built here, not by pdf.js: a webview that refuses it (CSP,
 * missing asset) must surface as a failure. Left to itself pdf.js would fall
 * back to parsing the untrusted file on the main thread.
 */
function createWorker(): Worker {
  try {
    return new Worker(pdfWorkerUrl, { type: "module" });
  } catch (error) {
    throw new PdfWorkerError(error instanceof Error ? error.message : "worker unavailable");
  }
}

export async function openPdf(bytes: Uint8Array): Promise<PdfDocument> {
  const worker = createWorker();
  let failWorker: (error: Error) => void = () => undefined;
  const workerFailed = new Promise<never>((_resolve, reject) => {
    failWorker = reject;
  });
  worker.addEventListener("error", () => failWorker(new PdfWorkerError("worker failed")));
  pdfjs.GlobalWorkerOptions.workerPort = worker;
  let task: ReturnType<typeof pdfjs.getDocument>;
  try {
    task = pdfjs.getDocument({
      data: bytes,
      // The document is untrusted: no XFA, no network fetches for resources the
      // file does not embed, and a decode ceiling. pdf.js 6 has no eval path
      // (`isEvalSupported` is gone) and scripting lives in its viewer layer,
      // which this renderer does not use, so the CSP needs no `unsafe-eval`.
      enableXfa: false,
      useWorkerFetch: false,
      disableAutoFetch: true,
      disableStream: true,
      disableRange: true,
      maxImageSize: PDF_MAX_IMAGE_PIXELS
    });
  } catch (error) {
    worker.terminate();
    throw error;
  } finally {
    pdfjs.GlobalWorkerOptions.workerPort = null;
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timedOut = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => reject(new PdfWorkerError("parse timed out")), PDF_PARSE_TIMEOUT_MS);
  });
  const release = async () => {
    try {
      await task.destroy();
    } finally {
      worker.terminate();
    }
  };
  let document: PDFDocumentProxy;
  try {
    document = await Promise.race([task.promise, timedOut, workerFailed]);
  } catch (error) {
    // A corrupt, encrypted or hung file must not leak its worker.
    await release().catch(() => undefined);
    throw error;
  } finally {
    clearTimeout(timer);
  }
  // One RenderTask may hold a canvas at a time; the next render waits for it.
  const canvasBusy = new WeakMap<HTMLCanvasElement, Promise<unknown>>();
  return {
    numPages: document.numPages,
    renderPage(pageNumber, canvas, options) {
      let renderTask: RenderTask | null = null;
      let cancelled = false;
      const previous = canvasBusy.get(canvas);
      const done = (async () => {
        await previous;
        if (cancelled) {
          throw new PdfRenderCancelled();
        }
        const page = await document.getPage(pageNumber);
        try {
          if (cancelled) {
            throw new PdfRenderCancelled();
          }
          const base = page.getViewport({ scale: 1 });
          if (!(base.width > 0 && base.height > 0)) {
            throw new Error("page has no size");
          }
          const ratio = Math.max(1, globalThis.devicePixelRatio || 1);
          const scale = fitScale(base.width, base.height, ratio, options);
          const viewport = page.getViewport({ scale });
          const maxPixels = canvasPixelBudget(options);
          let width = Math.max(1, Math.ceil(viewport.width * ratio));
          let height = Math.max(1, Math.ceil(viewport.height * ratio));
          if (width * height > maxPixels) {
            // Rounding up may cross the budget by a row and a column; rounding
            // down cannot, because the scale already fits it.
            width = Math.max(1, Math.floor(viewport.width * ratio));
            height = Math.max(1, Math.floor(viewport.height * ratio));
          }
          canvas.width = width;
          canvas.height = height;
          canvas.style.inlineSize = `${Math.ceil(viewport.width)}px`;
          canvas.style.blockSize = `${Math.ceil(viewport.height)}px`;
          renderTask = page.render({
            canvas,
            viewport: page.getViewport({ scale: scale * ratio }),
            background: "#ffffff"
          });
          try {
            await renderTask.promise;
          } catch (error) {
            if (cancelled) {
              throw new PdfRenderCancelled();
            }
            throw error;
          }
          return { degraded: await hasMissingFonts(page), scale };
        } finally {
          page.cleanup();
        }
      })();
      canvasBusy.set(
        canvas,
        done.then(
          () => undefined,
          () => undefined
        )
      );
      return {
        done,
        cancel() {
          cancelled = true;
          renderTask?.cancel();
        }
      };
    },
    destroy: release
  };
}

function canvasPixelBudget(options: PdfRenderOptions): number {
  return Math.min(PDF_MAX_CANVAS_PIXELS, options.maxCanvasPixels ?? PDF_MAX_CANVAS_PIXELS);
}

/** CSS pixels per PDF point, within the requested width and the canvas pixel budget. */
function fitScale(
  width: number,
  height: number,
  ratio: number,
  options: PdfRenderOptions
): number {
  let scale = options.scale ?? Number.POSITIVE_INFINITY;
  if (options.maxCssWidth !== undefined) {
    scale = Math.min(scale, options.maxCssWidth / width);
  }
  if (!Number.isFinite(scale)) {
    scale = 1;
  }
  const budgetScale = Math.sqrt(canvasPixelBudget(options) / (width * height)) / ratio;
  return Math.max(Math.min(scale, budgetScale), Number.MIN_VALUE);
}

/**
 * pdf.js reports no "unsupported feature" event any more, and with `connect-src`
 * closed it cannot fetch CMaps or standard-font data. A font that fails to load
 * (a CJK font without an embedded CMap) or that the system cannot stand in for
 * is the visible case: its text draws wrongly or not at all while the render
 * still resolves. Images (JPX, JBIG2) fail inside the worker and are not
 * reported by pdf.js to the main thread, so they are not detected here.
 */
async function hasMissingFonts(page: PDFPageProxy): Promise<boolean> {
  try {
    const list = await page.getOperatorList();
    for (let index = 0; index < list.fnArray.length; index += 1) {
      if (list.fnArray[index] !== pdfjs.OPS.setFont) {
        continue;
      }
      const fontId = (list.argsArray[index] as unknown[] | null)?.[0];
      if (typeof fontId !== "string" || !page.commonObjs.has(fontId)) {
        continue;
      }
      const font = page.commonObjs.get(fontId) as
        | { missingFile?: boolean; systemFontInfo?: unknown }
        | string
        | undefined;
      // A font that failed to load resolves to its error text, not an object.
      if (typeof font !== "object" || font === null) {
        return true;
      }
      if (font.missingFile && !font.systemFontInfo) {
        return true;
      }
    }
  } catch {
    // The page drew; a failed inspection must not turn that into an error.
  }
  return false;
}

/**
 * Page 1 as a data URL no wider than `maxWidth` CSS pixels (times the pixel
 * ratio), its canvas held within the job reservation left after the
 * `sourceBytes` of the document.
 */
export async function renderPdfThumbnail(
  document: PdfDocument,
  maxWidth: number,
  sourceBytes: number
): Promise<{ dataUrl: string; degraded: boolean }> {
  const maxCanvasPixels = pdfThumbnailCanvasMaxPixels(sourceBytes);
  const canvas = globalThis.document.createElement("canvas");
  try {
    const { degraded } = await document.renderPage(1, canvas, {
      maxCssWidth: maxWidth,
      scale: 2,
      maxCanvasPixels
    }).done;
    return { dataUrl: canvas.toDataURL("image/png"), degraded };
  } finally {
    // Release the backing store now rather than when the canvas is collected.
    canvas.width = 0;
    canvas.height = 0;
  }
}
