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
/** Largest canvas the viewer or thumbnail may allocate, in device pixels. */
export const PDF_MAX_CANVAS_PIXELS = 16 * 1024 * 1024;
/**
 * #2545: renderer payload one PDF thumbnail job reserves: the source (at most
 * `PDF_AUTO_THUMBNAIL_MAX_BYTES`) plus the thumbnail canvas backing store,
 * which is capped to the remainder. Mirrors
 * `koushi_core::display_demand::PDF_THUMBNAIL_JOB_RESERVED_BYTES`.
 */
export const PDF_THUMBNAIL_JOB_RESERVED_BYTES = 16 * 1024 * 1024;
/** Bytes per device pixel of an RGBA canvas backing store. */
export const CANVAS_BYTES_PER_PIXEL = 4;

/**
 * Canvas pixels a thumbnail of a `sourceBytes` PDF may allocate, or `null`
 * when the source is above the automatic cap and is not loaded at all.
 * Mirrors `koushi_core::display_demand::pdf_thumbnail_canvas_pixel_budget`.
 */
export function pdfThumbnailCanvasPixelBudget(sourceBytes: number): number | null {
  if (!(sourceBytes >= 0) || sourceBytes > PDF_AUTO_THUMBNAIL_MAX_BYTES) {
    return null;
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
  /** A tighter device-pixel cap than `PDF_MAX_CANVAS_PIXELS` (the thumbnail reservation). */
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
          const fit = fitCanvas(base.width, base.height, ratio, options);
          const scale = fit.scale;
          canvas.width = fit.canvasWidth;
          canvas.height = fit.canvasHeight;
          canvas.style.inlineSize = `${Math.max(1, Math.ceil(base.width * scale))}px`;
          canvas.style.blockSize = `${Math.max(1, Math.ceil(base.height * scale))}px`;
          renderTask = page.render({
            canvas,
            viewport: page.getViewport({ scale: fit.deviceScale }),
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

export interface CanvasFit {
  /** CSS pixels per PDF point. */
  scale: number;
  /** Device pixels per PDF point used for drawing; the page fits the canvas. */
  deviceScale: number;
  canvasWidth: number;
  canvasHeight: number;
}

/**
 * The canvas for a `width` × `height` point page: integer device-pixel sides
 * of at least 1 whose product never exceeds the budget (`maxCanvasPixels`,
 * at most `PDF_MAX_CANVAS_PIXELS`). The budget is enforced on the final
 * integers: when an axis is below one device pixel and is raised to 1, the
 * other side is cut to fit and the drawing scale shrinks with it (#2545).
 */
export function fitCanvas(
  width: number,
  height: number,
  ratio: number,
  options: PdfRenderOptions
): CanvasFit {
  const pixels = Math.max(
    1,
    Math.floor(Math.min(PDF_MAX_CANVAS_PIXELS, options.maxCanvasPixels ?? PDF_MAX_CANVAS_PIXELS))
  );
  let scale = fitScale(width, height, ratio, options, pixels);
  let deviceScale = scale * ratio;
  let canvasWidth = Math.max(1, Math.ceil(width * deviceScale));
  let canvasHeight = Math.max(1, Math.ceil(height * deviceScale));
  if (canvasWidth * canvasHeight > pixels) {
    if (canvasWidth <= canvasHeight) {
      canvasHeight = Math.max(1, Math.floor(pixels / canvasWidth));
    } else {
      canvasWidth = Math.max(1, Math.floor(pixels / canvasHeight));
    }
    deviceScale = Math.min(deviceScale, canvasWidth / width, canvasHeight / height);
    scale = deviceScale / ratio;
  }
  return { scale, deviceScale, canvasWidth, canvasHeight };
}

/** CSS pixels per PDF point, within the requested width and the canvas pixel budget. */
function fitScale(
  width: number,
  height: number,
  ratio: number,
  options: PdfRenderOptions,
  pixels: number
): number {
  let scale = options.scale ?? Number.POSITIVE_INFINITY;
  if (options.maxCssWidth !== undefined) {
    scale = Math.min(scale, options.maxCssWidth / width);
  }
  if (!Number.isFinite(scale)) {
    scale = 1;
  }
  // The canvas rounds each side up by under one pixel, so fit the sides one
  // pixel short of the budget to keep the rounded area within it.
  const side = (length: number, other: number) =>
    Math.max(Math.sqrt((pixels * length) / other) - 1, 1) / (length * ratio);
  const budgetScale = Math.min(side(width, height), side(height, width));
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
 * ratio), with its backing store within what the job's reservation leaves
 * after the `sourceBytes` source (#2545).
 */
export async function renderPdfThumbnail(
  document: PdfDocument,
  maxWidth: number,
  sourceBytes: number
): Promise<{ dataUrl: string; degraded: boolean }> {
  const maxCanvasPixels = pdfThumbnailCanvasPixelBudget(sourceBytes);
  if (maxCanvasPixels === null) {
    throw new Error("pdf source exceeds the automatic thumbnail cap");
  }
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
