import { FloatingLayer, floatingPlacementStyle, useFloatingPlacement } from "../floatingLayer";
import {
  Download,
  File as FileGenericIcon,
  FileArchive,
  FileAudio,
  FileCode2,
  FileImage,
  FileSpreadsheet,
  FileText,
  FileVideo,
  Presentation,
  Info,
  RefreshCw,
  XCircle
} from "lucide-react";
import { type CSSProperties, Fragment, type ReactNode, type RefObject, useCallback, useEffect, useMemo, useRef, useState } from "react";

import { t } from "../../i18n/messages";
import { ModalDialog } from "../ModalDialog";
import { Tooltip } from "../Tooltip";
import { useOutsidePressDismissal } from "../popupDismissal";
import type { MediaTransferProgress, TimelineItem } from "../../domain/coreEvents";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { useImageDecodeSupport } from "../../backend/imageDecodeSupport";
import { mediaSourceUrl, mediaStillSourceUrl, readDownloadedMarkdown, readDownloadedMediaBytes, readDownloadedPdf, readDownloadedText } from "../../backend/linkMediaRuntime";
import { mediaDownloadMimeToken, type MediaSaveNameFacts } from "../../backend/linkMediaPort";
import type { TimelineTransport } from "./TimelineTransport";
import { type FileTypeCategory, fileTypeCategory } from "./fileTypeCategory";
import {
  PDF_AUTO_THUMBNAIL_MAX_BYTES,
  PDF_PREVIEW_MAX_BYTES,
  PDF_PREVIEW_MAX_PAGES,
  TEXT_PREVIEW_LINE_COUNT,
  TEXT_PREVIEW_MAX_BYTES,
  filePreviewKind,
  isMarkdownAttachment,
  textPreviewLines
} from "./filePreview";
import {
  type MarkdownDocument,
  type MarkdownDocumentSource,
  useMarkdownDocumentDiffOpener,
  useMarkdownDocumentOpener
} from "./MarkdownDocumentContext";
import { parseMarkdownDocument, renderMarkdownDocument } from "./TimelineMessageBody";
import { usePdfViewerOpener } from "./PdfViewerContext";
import { runPdfThumbnailJob } from "./pdfThumbnailQueue";
import { ImageAttachmentPlaceholder, formatMediaBytes } from "./ImageAttachmentPlaceholder";
import { InlineMediaPlayer } from "./InlineMediaPlayer";
import { MediaTextPreviewDialog } from "./MediaTextPreviewDialog";
import { formatDimensions } from "../../app/uiShared";
import { isDownloadedMediaHoldUsable, useDownloadedMediaHold } from "../useDownloadedMediaHold";
import { saveMediaSource, type MediaViewerEntry } from "../mediaViewer";
import { AnimatedGifImage, isGifMimeType } from "../AnimatedGifImage";

/** Top-level blocks of a document the card draws before the reader opens it. */
const DOCUMENT_PREVIEW_BLOCKS = 4;

const FILE_TYPE_ICONS: Record<FileTypeCategory, typeof FileText> = {
  spreadsheet: FileSpreadsheet,
  document: FileText,
  slides: Presentation,
  pdf: FileText,
  archive: FileArchive,
  image: FileImage,
  audio: FileAudio,
  video: FileVideo,
  text: FileCode2,
  other: FileGenericIcon
};

export function TimelineMediaAttachment({
  media,
  progress,
  displayActive = true,
  downloadState,
  previewState,
  canDownload,
  onDownload,
  onOpenMediaViewer,
  onSaveMediaFile,
  onReadMediaText,
  onReadMediaMarkdown,
  onReadMediaPdf,
  onReadMediaBytes,
  saveName,
  viewerEntry,
  documentSource,
  launch
}: {
  media: NonNullable<TimelineItem["media"]>;
  progress: MediaTransferProgress | null;
  displayActive?: boolean;
  downloadState?: TimelineMediaDownloadState;
  previewState?: TimelineMediaDownloadState;
  canDownload: boolean;
  onDownload: () => void;
  onOpenMediaViewer: (entry: MediaViewerEntry) => void;
  onSaveMediaFile?: TimelineTransport["saveMediaFile"];
  /** The timeline's per-account read, so a preview never reads another tab. */
  onReadMediaText?: TimelineTransport["readMediaText"];
  onReadMediaMarkdown?: TimelineTransport["readMediaMarkdown"];
  onReadMediaPdf?: TimelineTransport["readMediaPdf"];
  onReadMediaBytes?: TimelineTransport["readMediaBytes"];
  saveName: MediaSaveNameFacts | null;
  /** The same image as the shared viewer displays it (#1810). */
  viewerEntry: MediaViewerEntry | null;
  /** #2097: message identity for quoting blocks of a `.md` document into its thread. */
  documentSource?: MarkdownDocumentSource;
  /**
   * #2317: the Images panel opens a non-image attachment through this same
   * card instead of a second dispatcher. The card, mounted in a modal, runs the
   * action a click on it would take for its kind (start the download, then play
   * it inline, open the PDF viewer, the text dialog or the right-panel document,
   * or the save dialog) and calls `onSettled` when the reader is done with it.
   */
  launch?: { onSettled: () => void };
}) {
  useImageDecodeSupport();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const detailsTrigger = useRef<HTMLButtonElement>(null);
  const isImageLike = media.kind === "Image" || media.kind === "Sticker";
  const previewTooLarge =
    previewState?.kind === "failed" && previewState.failure_kind === "tooLarge";
  const downloadTooLarge =
    downloadState?.kind === "failed" && downloadState.failure_kind === "tooLarge";
  const tooLarge = previewTooLarge || downloadTooLarge;
  const previewFailed = previewState?.kind === "failed";
  const displayDownload = tooLarge
    ? downloadTooLarge
      ? downloadState
      : previewState
    : previewFailed && downloadState && downloadState.kind !== "notRequested"
      ? downloadState
      : previewState ?? downloadState;
  const effectiveState = tooLarge
    ? displayDownload
    : downloadState?.kind === "pending" || downloadState?.kind === "failed"
      ? downloadState
      : displayDownload;
  const imageStatus = effectiveState?.kind;
  const imageFailureKind = effectiveState?.kind === "failed" ? effectiveState.failure_kind : undefined;
  // Display publications own a pin already. Players and manually opened
  // files hold the original only while they can read from it.
  const heldDownloadRef =
    displayActive &&
    displayDownload?.kind === "ready" &&
    displayDownload === downloadState &&
    (!isImageLike || previewFailed)
      ? displayDownload.source_ref
      : null;
  const retriedRef = useRef<string | null>(null);
  const holdStatus = useDownloadedMediaHold(heldDownloadRef, (missing) => {
    if (retriedRef.current === missing || !canDownload) return;
    retriedRef.current = missing;
    onDownload();
  });
  // #2605 review B4: a held original is usable only on a confirmed hold; a
  // refused or lost hold leaves no managed source mounted. Pinned display
  // publications (`heldDownloadRef === null`) are unaffected.
  const managedSourceUsable = heldDownloadRef === null || isDownloadedMediaHoldUsable(holdStatus);
  const awaitingHold = heldDownloadRef !== null && holdStatus === "pending";
  const readyImageDownload =
    !tooLarge && displayDownload?.kind === "ready" && isImageLike && displayActive && managedSourceUsable
      ? displayDownload
      : null;
  const readyImageMimeType = readyImageDownload?.mime_type ?? media.mimetype;
  const metadata = [
    isImageLike ? readyImageMimeType : media.mimetype,
    formatMediaBytes(media.size),
    formatDimensions(media.width, media.height)
  ].filter((value): value is string => Boolean(value));
  const uploadProgressPercentValue = uploadProgressPercent(progress);
  const downloadPending = !tooLarge && downloadState?.kind === "pending";
  const downloadProgress =
    !tooLarge && downloadState?.kind === "pending" ? downloadState.progress : null;
  const downloadProgressPercent = uploadProgressPercent(downloadProgress);
  const displayBox = timelineMediaDisplayBox(media.width, media.height);
  const mediaFrameStyle = {
    "--media-frame-inline-size": `${displayBox.inlineSize}px`,
    "--media-frame-aspect-ratio": `${displayBox.inlineSize} / ${displayBox.blockSize}`
  } as CSSProperties;
  // An unknown image type (or image/avif when the runtime probe says no) has no
  // renderable URL; fall back to the placeholder card instead of an <img> with
  // an empty or broken src.
  const readyImageSourceUrl =
    readyImageDownload === null
      ? null
      : mediaSourceUrl(readyImageDownload.source_ref, readyImageMimeType) || null;
  const imageAttemptKey =
    readyImageSourceUrl === null
      ? null
      : `${media.source.mxc_uri}\0${readyImageSourceUrl}`;
  const [failedImageAttemptKey, setFailedImageAttemptKey] = useState<string | null>(null);
  const imageDecodeFailed =
    imageAttemptKey !== null && failedImageAttemptKey === imageAttemptKey;
  useEffect(() => {
    setFailedImageAttemptKey(null);
  }, [imageAttemptKey]);
  const readyImagePreview =
    readyImageDownload === null || readyImageSourceUrl === null || imageDecodeFailed
      ? null
      : {
          sourceUrl: readyImageSourceUrl,
          width: readyImageDownload.width,
          height: readyImageDownload.height
        };
  const saveReadyImage = () => {
    // Re-open a cached original through Core on an explicit save. A former
    // ready entry can have aged out while only the preview was displayed.
    if (downloadState?.kind !== "ready" || (previewState && downloadState.source_ref.startsWith("download/"))) {
      return requestDownload();
    }
    if (!readyImageDownload) {
      return;
    }
    void saveMediaSource(
      downloadState.source_ref,
      mediaSourceUrl(downloadState.source_ref, downloadState.mime_type ?? media.mimetype),
      media.filename,
      saveName,
      onSaveMediaFile
    );
  };
  const showPlaceholderSave =
    canDownload && !tooLarge && readyImageDownload !== null && readyImagePreview === null;
  const progressPercent =
    uploadProgressPercentValue ?? downloadProgressPercent;
  // #2096: what this attachment can preview, decided from the category the card
  // already computes. Text and audio/video read Core's media cache; every other
  // type keeps the plain card until a later stage (PDF needs a renderer). An
  // image decides its own branch from the media kind, so it never previews here.
  const fileType = fileTypeCategory(media.filename, media.mimetype, media.kind);
  const previewKind = isImageLike ? "none" : filePreviewKind(fileType);
  const textPreviewAllowed =
    previewKind === "text" &&
    (media.size === null || media.size <= TEXT_PREVIEW_MAX_BYTES);
  // #2097: a `.md` attachment is drawn as a document instead of raw text, when
  // the shell can show it in the right panel. Every other text type, and a `.md`
  // with nowhere to open, keeps the stage-1 plain-text preview.
  const openMarkdownDocument = useMarkdownDocumentOpener();
  const openMarkdownDocumentDiff = useMarkdownDocumentDiffOpener();
  const documentVersion = media.document_version ?? null;
  const previousVersionNumber =
    documentVersion && documentVersion.version > 1 ? documentVersion.version - 1 : null;
  const markdownAllowed =
    textPreviewAllowed &&
    openMarkdownDocument !== null &&
    isMarkdownAttachment(media.filename, media.mimetype);
  const plainTextPreviewAllowed = textPreviewAllowed && !markdownAllowed;
  // #2096 stage 2: a PDF previews only inside the byte cap; above it (or above
  // the page limit, learned when it opens) the card keeps its icon and says so.
  const pdfPreviewAllowed =
    previewKind === "pdf" && media.size !== null && media.size <= PDF_AUTO_THUMBNAIL_MAX_BYTES;
  // Between the thumbnail cap and the viewer cap the card stays plain and
  // fetches on click; once downloaded a click opens the viewer.
  const pdfViewerOnly =
    previewKind === "pdf" &&
    media.size !== null &&
    media.size > PDF_AUTO_THUMBNAIL_MAX_BYTES &&
    media.size <= PDF_PREVIEW_MAX_BYTES;
  const pdfOverSize =
    previewKind === "pdf" && media.size !== null && media.size > PDF_PREVIEW_MAX_BYTES;
  const readyDownload =
    !tooLarge && displayActive && displayDownload?.kind === "ready" && managedSourceUsable
      ? displayDownload
      : null;
  const readyDownloadRef = readyDownload?.source_ref ?? null;
  const inlineMediaMimeType = readyDownload?.mime_type ?? media.mimetype;
  const playsInline =
    (previewKind === "audio" || previewKind === "video") &&
    mediaDownloadMimeToken(inlineMediaMimeType) !== null;
  const openPdfViewer = usePdfViewerOpener();
  const [previewText, setPreviewText] = useState<
    { kind: "loading" } | { kind: "ready"; text: string } | { kind: "failed" } | null
  >(null);
  const [textDialogOpen, setTextDialogOpen] = useState(false);
  const [previewDocument, setPreviewDocument] = useState<
    { kind: "loading" } | { kind: "ready"; document: MarkdownDocument } | { kind: "failed" } | null
  >(null);
  const [pdfPreview, setPdfPreview] = useState<
    | { kind: "loading" }
    | { kind: "ready"; thumbnail: string; degraded: boolean }
    | { kind: "tooManyPages" }
    | { kind: "overBudget" }
    | { kind: "failed" }
    | null
  >(null);
  // #2317: once a launched card is settled or closed it must not act again: no
  // late save dialog, no PDF/text dialog on a card the reader already left, and
  // no preview read still running for it. `launchClosedRef` answers inside
  // effects and async callbacks; `launchClosed` re-runs the read effects so
  // their in-flight reads are cancelled.
  const launchClosedRef = useRef(false);
  const [launchClosed, setLaunchClosed] = useState(false);
  useEffect(() => {
    launchClosedRef.current = false;
    return () => {
      launchClosedRef.current = true;
    };
  }, []);
  const launchSettled = launch?.onSettled;
  const settleLaunch = useCallback(() => {
    if (launchClosedRef.current) {
      return;
    }
    launchClosedRef.current = true;
    setLaunchClosed(true);
    launchSettled?.();
  }, [launchSettled]);
  const saveIntentRef = useRef(false);
  const requestDownload = useCallback(() => {
    // A launched card opens its own preview once the file lands; a save intent
    // from a retry would also write it to disk.
    saveIntentRef.current = !launch;
    onDownload();
  }, [launch, onDownload]);
  useEffect(() => {
    if (tooLarge || downloadState?.kind === "failed") {
      saveIntentRef.current = false;
      return;
    }
    if (downloadState?.kind !== "ready" || !saveIntentRef.current) {
      return;
    }
    saveIntentRef.current = false;
    void saveMediaSource(
      downloadState.source_ref,
      mediaSourceUrl(downloadState.source_ref, downloadState.mime_type ?? media.mimetype),
      media.filename,
      saveName,
      onSaveMediaFile
    );
  }, [downloadState, media.filename, media.mimetype, onSaveMediaFile, saveName, tooLarge]);
  // #2096: one read per downloaded text attachment, kept for the card and the
  // full-text dialog; the backend caps it, so a rejection is the "cannot
  // preview" answer rather than an error the reader can act on. A file above the
  // card's limit is not read at all: the reader asked to save it, and a refusal
  // would be reported as a failure it is not.
  const readText = onReadMediaText ?? readDownloadedText;
  const readMarkdown = onReadMediaMarkdown ?? readDownloadedMarkdown;
  useEffect(() => {
    if (launchClosed || !markdownAllowed || readyDownloadRef === null) {
      setPreviewDocument(null);
      return;
    }
    let cancelled = false;
    setPreviewDocument({ kind: "loading" });
    readMarkdown(readyDownloadRef).then(
      (rendered) => {
        if (!cancelled) {
          setPreviewDocument({
            kind: "ready",
            document: {
              filename: media.filename,
              formatted: {
                html: rendered.html,
                plain_text: rendered.plain_text,
                code_blocks: rendered.code_blocks
              },
              blocks: rendered.blocks
            }
          });
        }
      },
      () => {
        if (!cancelled) {
          setPreviewDocument({ kind: "failed" });
        }
      }
    );
    return () => {
      cancelled = true;
    };
  }, [launchClosed, markdownAllowed, media.filename, readMarkdown, readyDownloadRef]);
  useEffect(() => {
    if (launchClosed || !plainTextPreviewAllowed || readyDownloadRef === null) {
      setPreviewText(null);
      return;
    }
    let cancelled = false;
    setPreviewText({ kind: "loading" });
    readText(readyDownloadRef).then(
      (text) => {
        if (!cancelled) {
          setPreviewText({ kind: "ready", text });
        }
      },
      () => {
        if (!cancelled) {
          setPreviewText({ kind: "failed" });
        }
      }
    );
    return () => {
      cancelled = true;
    };
  }, [launchClosed, readText, plainTextPreviewAllowed, readyDownloadRef]);
  // #2096 stage 2: page 1 as a thumbnail, drawn offscreen from the bytes the
  // Rust command returns. pdf.js loads on demand, so a room without a PDF never
  // pays for it; the document is destroyed as soon as the thumbnail exists, and
  // the viewer reads it again when the reader opens it.
  const readPdf = onReadMediaPdf ?? readDownloadedPdf;
  const readPdfBytes = useCallback(
    () => readPdf(readyDownloadRef ?? ""),
    [readPdf, readyDownloadRef]
  );
  useEffect(() => {
    if (launchClosed || !pdfPreviewAllowed || readyDownloadRef === null) {
      setPdfPreview(null);
      return;
    }
    const controller = new AbortController();
    setPdfPreview({ kind: "loading" });
    void runPdfThumbnailJob(
      async () => {
        let opened: { destroy(): Promise<void> } | null = null;
        try {
          const [bytes, renderer] = await Promise.all([readPdfBytes(), import("./pdfRenderer")]);
          // #2545: measured before `openPdf`, which may transfer the buffer to
          // the pdf.js worker and detach it. A read above the source cap (a
          // file larger than its declared size) is never parsed automatically:
          // the card keeps its capacity placeholder and opens on click.
          if (controller.signal.aborted) return;
          const sourceBytes = bytes.byteLength;
          if (sourceBytes > PDF_AUTO_THUMBNAIL_MAX_BYTES) {
            if (!controller.signal.aborted) {
              setPdfPreview({ kind: "overBudget" });
            }
            return;
          }
          const document = await renderer.openPdf(bytes);
          opened = document;
          if (controller.signal.aborted) {
            return;
          }
          if (document.numPages > PDF_PREVIEW_MAX_PAGES) {
            setPdfPreview({ kind: "tooManyPages" });
            return;
          }
          const { dataUrl, degraded } = await renderer.renderPdfThumbnail(
            document,
            320,
            sourceBytes
          );
          if (!controller.signal.aborted) {
            setPdfPreview({ kind: "ready", thumbnail: dataUrl, degraded });
          }
        } catch {
          if (!controller.signal.aborted) {
            setPdfPreview({ kind: "failed" });
          }
        } finally {
          await opened?.destroy().catch(() => undefined);
        }
      },
      controller.signal
    );
    return () => {
      controller.abort();
    };
  }, [launchClosed, pdfPreviewAllowed, readPdfBytes, readyDownloadRef]);
  // #2317: the launched card's one-shot dispatch, decided from the same
  // facts the card's own click uses. It requests the download once, then acts
  // once the file (and, for a preview, its read) is ready.
  const launchRequestedRef = useRef(false);
  const launchDoneRef = useRef(false);
  const launchMode: "play" | "pdf" | "markdown" | "text" | "save" = playsInline
    ? "play"
    : pdfPreviewAllowed || pdfViewerOnly
      ? "pdf"
      : markdownAllowed
        ? "markdown"
        : plainTextPreviewAllowed
          ? "text"
          : "save";
  useEffect(() => {
    if (!launchSettled || launchClosedRef.current || launchDoneRef.current || !canDownload) {
      return;
    }
    if (readyDownload === null) {
      // A ready original whose hold is still being confirmed is not a reason
      // to request another download.
      if (awaitingHold) {
        return;
      }
      if (
        !tooLarge &&
        downloadState?.kind !== "pending" &&
        downloadState?.kind !== "failed" &&
        !launchRequestedRef.current
      ) {
        launchRequestedRef.current = true;
        onDownload();
      }
      return;
    }
    const done = () => {
      launchDoneRef.current = true;
    };
    const saveNow = () => {
      done();
      void saveMediaSource(
        readyDownload.source_ref,
        mediaSourceUrl(readyDownload.source_ref, readyDownload.mime_type ?? media.mimetype),
        media.filename,
        saveName,
        onSaveMediaFile
      ).finally(settleLaunch);
    };
    if (launchMode === "play") {
      done();
    } else if (launchMode === "pdf") {
      if (
        !pdfPreviewAllowed ||
        pdfPreview?.kind === "ready" ||
        pdfPreview?.kind === "overBudget"
      ) {
        if (!openPdfViewer) {
          return;
        }
        done();
        openPdfViewer({
          filename: media.filename,
          readPdf: readPdfBytes,
          onClose: settleLaunch
        });
      } else if (pdfPreview?.kind === "failed" || pdfPreview?.kind === "tooManyPages") {
        saveNow();
      }
    } else if (launchMode === "markdown") {
      if (previewDocument?.kind === "ready" && openMarkdownDocument) {
        done();
        openMarkdownDocument(
          documentSource ? { ...previewDocument.document, source: documentSource } : previewDocument.document
        );
        settleLaunch();
      } else if (previewDocument?.kind === "failed") {
        saveNow();
      }
    } else if (launchMode === "text") {
      if (previewText?.kind === "ready") {
        done();
        setTextDialogOpen(true);
      } else if (previewText?.kind === "failed") {
        saveNow();
      }
    } else {
      saveNow();
    }
  }, [
    awaitingHold,
    canDownload,
    documentSource,
    downloadState?.kind,
    launchMode,
    launchSettled,
    media.filename,
    media.mimetype,
    onDownload,
    onSaveMediaFile,
    openMarkdownDocument,
    openPdfViewer,
    pdfPreview,
    pdfPreviewAllowed,
    previewDocument,
    previewText,
    readPdfBytes,
    readyDownload,
    saveName,
    settleLaunch,
    tooLarge
  ]);
  const openPdfDialog = () => {
    openPdfViewer?.({
      filename: media.filename,
      readPdf: readPdfBytes
    });
  };
  const closeTextDialog = () => {
    setTextDialogOpen(false);
    settleLaunch();
  };
  useEffect(() => {
    if (!detailsOpen) {
      return;
    }
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape" && !event.defaultPrevented && !event.isComposing && event.keyCode !== 229) {
        event.preventDefault();
        setDetailsOpen(false);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [detailsOpen]);

  if (media.kind === "Sticker") {
    return (
      <div
        className="message-media message-media-sticker"
        data-media-kind="Sticker"
        data-media-encrypted={media.source.encrypted || undefined}
        data-download-state={tooLarge ? "failed" : displayDownload?.kind ?? "notRequested"}
      >
        {readyImagePreview && readyImageDownload ? (
          isGifMimeType(readyImageMimeType) ? (
            <AnimatedGifImage
              className="message-media-sticker-image"
              src={readyImagePreview.sourceUrl}
              stillSrc={mediaStillSourceUrl(readyImageDownload.source_ref)}
              alt={media.filename}
              title={media.filename}
              width={readyImagePreview.width ?? media.width ?? undefined}
              height={readyImagePreview.height ?? media.height ?? undefined}
              byteSize={media.size}
              detached={!displayActive}
              onError={() => {
                if (imageAttemptKey !== null) {
                  setFailedImageAttemptKey(imageAttemptKey);
                }
              }}
            />
          ) : (
            <img
              className="message-media-sticker-image"
              src={readyImagePreview.sourceUrl}
              alt={media.filename}
              title={media.filename}
              width={readyImagePreview.width ?? media.width ?? undefined}
              height={readyImagePreview.height ?? media.height ?? undefined}
              loading="lazy"
              onError={() => {
                if (imageAttemptKey !== null) {
                  setFailedImageAttemptKey(imageAttemptKey);
                }
              }}
            />
          )
        ) : (
          <ImageAttachmentPlaceholder
            filename={media.filename}
            mimetype={readyImageMimeType}
            size={media.size}
            width={media.width}
            height={media.height}
            downloadKind={imageStatus}
            failureKind={imageFailureKind}
            progressPercent={progressPercent}
            onSave={showPlaceholderSave ? saveReadyImage : undefined}
          />
        )}
        {!showPlaceholderSave && canDownload && imageStatus === "failed" && !tooLarge ? (
          <div className="message-media-hover-actions is-visible">
            <Tooltip label={t("timeline.mediaDownloadRetry")} placement="above">
              {(tooltipProps) => (
                <button
                  className="message-media-hover-action"
                  type="button"
                  aria-label={t("timeline.mediaDownloadRetry")}
                  onClick={(event) => {
                    event.stopPropagation();
                    if (previewFailed) onDownload();
                    else requestDownload();
                  }}
                  {...tooltipProps}
                >
                  <RefreshCw size={16} />
                </button>
              )}
            </Tooltip>
          </div>
        ) : null}
      </div>
    );
  }

  // #277: every image state owns the same figure box. Event metadata (or the
  // fixed fallback) determines its size before download starts; ready-state
  // metadata may describe the pixels but must never resize the timeline row.
  if (media.kind === "Image") {
    return (
      <div
        className="message-media message-media-image-ready"
        data-media-kind={media.kind}
        data-media-encrypted={media.source.encrypted || undefined}
        data-download-state={tooLarge ? "failed" : displayDownload?.kind ?? "notRequested"}
      >
        <div className="message-media-figure" style={mediaFrameStyle}>
          {readyImagePreview && readyImageDownload ? (
            <Tooltip label={t("timeline.mediaOpenFile")} placement="above">
              {(tooltipProps) => (
                <button
                  className="message-media-open"
                  type="button"
                  aria-label={t("timeline.mediaOpenFile")}
                  onClick={() => {
                    if (viewerEntry) {
                      onOpenMediaViewer(viewerEntry);
                    }
                  }}
                  {...tooltipProps}
                >
                  {/* No native `title` here: the button's explanation is the
                      action, and the attachment name stays in `alt` and in the
                      media details popover. A native filename popup would paint
                      over the styled bubble. */}
                  {isGifMimeType(readyImageMimeType) ? (
                    <AnimatedGifImage
                      className="message-media-image"
                      src={readyImagePreview.sourceUrl}
                      stillSrc={mediaStillSourceUrl(readyImageDownload.source_ref)}
                      alt={media.filename}
                      width={readyImagePreview.width ?? media.width ?? undefined}
                      height={readyImagePreview.height ?? media.height ?? undefined}
                      byteSize={media.size}
                      detached={!displayActive}
                      onError={() => {
                        if (imageAttemptKey !== null) {
                          setFailedImageAttemptKey(imageAttemptKey);
                        }
                      }}
                    />
                  ) : (
                    <img
                      className="message-media-image"
                      src={readyImagePreview.sourceUrl}
                      alt={media.filename}
                      width={readyImagePreview.width ?? undefined}
                      height={readyImagePreview.height ?? undefined}
                      loading="lazy"
                      onError={() => {
                        if (imageAttemptKey !== null) {
                          setFailedImageAttemptKey(imageAttemptKey);
                        }
                      }}
                    />
                  )}
                </button>
              )}
            </Tooltip>
          ) : (
            <ImageAttachmentPlaceholder
              filename={media.filename}
              mimetype={readyImageMimeType}
              size={media.size}
              width={media.width}
              height={media.height}
              downloadKind={imageStatus}
              failureKind={imageFailureKind}
              progressPercent={progressPercent}
              onSave={showPlaceholderSave ? saveReadyImage : undefined}
            />
          )}
          {media.source.encrypted ? (
            <span className="message-media-image-badge">{t("timeline.encryptedMedia")}</span>
          ) : null}
          <div className="message-media-hover-actions">
            <Tooltip
              label={t("timeline.mediaDetails", { filename: media.filename })}
              placement="above"
            >
              {(tooltipProps) => (
                <button
                  ref={detailsTrigger}
                  className="message-media-hover-action"
                  type="button"
                  aria-label={t("timeline.mediaDetails", { filename: media.filename })}
                  aria-expanded={detailsOpen}
                  aria-haspopup="dialog"
                  onClick={(event) => {
                    event.stopPropagation();
                    setDetailsOpen((current) => !current);
                  }}
                  {...tooltipProps}
                >
                  <Info size={16} />
                </button>
              )}
            </Tooltip>
            {showPlaceholderSave || tooLarge ? null : canDownload && imageStatus === "failed" ? (
              <Tooltip label={t("timeline.mediaDownloadRetry")} placement="above">
                {(tooltipProps) => (
                  <button
                    className="message-media-hover-action"
                    type="button"
                    aria-label={t("timeline.mediaDownloadRetry")}
                    onClick={(event) => {
                      event.stopPropagation();
                      if (previewFailed) onDownload();
                      else requestDownload();
                    }}
                    {...tooltipProps}
                  >
                    <RefreshCw size={16} />
                  </button>
                )}
              </Tooltip>
            ) : canDownload && readyImageDownload ? (
              <Tooltip
                label={t("timeline.downloadMedia", { filename: media.filename })}
                placement="above"
              >
                {(tooltipProps) => (
                  <button
                    className="message-media-hover-action"
                    type="button"
                    aria-label={t("timeline.downloadMedia", { filename: media.filename })}
                    onClick={(event) => {
                      event.stopPropagation();
                      saveReadyImage();
                    }}
                    {...tooltipProps}
                  >
                    <Download size={16} />
                  </button>
                )}
              </Tooltip>
            ) : canDownload ? (
              <Tooltip
                label={t("timeline.downloadMedia", { filename: media.filename })}
                placement="above"
              >
                {(tooltipProps) => (
                  <button
                    className="message-media-hover-action"
                    type="button"
                    disabled={downloadState?.kind === "pending"}
                    aria-label={t("timeline.downloadMedia", { filename: media.filename })}
                    onClick={(event) => {
                      event.stopPropagation();
                      requestDownload();
                    }}
                    {...tooltipProps}
                  >
                    <Download size={16} />
                  </button>
                )}
              </Tooltip>
            ) : null}
          </div>
          {detailsOpen ? (
            <MediaDetailsPopup anchor={detailsTrigger} onClose={() => setDetailsOpen(false)}>
              <div className="message-media-details-title" dir="auto">
                {media.filename}
              </div>
              <div className="message-media-details-list">
                {metadata.map((value) => (
                  <span key={value}>{value}</span>
                ))}
                {media.source.encrypted ? <span>{t("timeline.encryptedMedia")}</span> : null}
              </div>
              <Tooltip label={t("timeline.closeMediaDetails")} placement="above">
                {(tooltipProps) => (
                  <button
                    className="message-media-details-close"
                    type="button"
                    aria-label={t("timeline.closeMediaDetails")}
                    onClick={() => setDetailsOpen(false)}
                    {...tooltipProps}
                  >
                    <XCircle size={16} />
                  </button>
                )}
              </Tooltip>
            </MediaDetailsPopup>
          ) : null}
          {progressPercent !== null ? (
            <div
              className="message-media-progress-overlay"
              role="progressbar"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={progressPercent}
            >
              <span style={{ width: `${progressPercent}%` }} />
            </div>
          ) : null}
        </div>
      </div>
    );
  }

  // #1784: WeChat-style file card. The type tile carries the file type, so the
  // card never prints the raw MIME type or a per-file encryption pill; the
  // size line doubles as the transfer status line.
  const FileTypeIcon = FILE_TYPE_ICONS[fileType];
  const failed = downloadState?.kind === "failed" || tooLarge;
  const failedTooLarge = tooLarge;
  const canRetry = failed && !failedTooLarge;
  const statusParts =
    failed
      ? [t(failedTooLarge ? "timeline.mediaDownloadTooLarge" : "timeline.mediaDownloadFailed")]
      : downloadState?.kind === "pending"
        ? [
            t("timeline.mediaDownloadPending"),
            downloadProgressPercent === null
              ? null
              : t("timeline.mediaUploadProgress", { percent: downloadProgressPercent })
          ]
        : [
            formatMediaBytes(media.size),
            uploadProgressPercentValue === null
              ? null
              : t("timeline.mediaUploadProgress", { percent: uploadProgressPercentValue })
          ];
  const statusText = statusParts.filter((value): value is string => Boolean(value));
  const saveAction = (ready: Extract<TimelineMediaDownloadState, { kind: "ready" }>) => {
    void saveMediaSource(
      ready.source_ref,
      mediaSourceUrl(ready.source_ref, ready.mime_type ?? media.mimetype),
      media.filename,
      saveName,
      onSaveMediaFile
    );
  };
  // #2096/#2316: a player is its own target, so its card background does nothing
  // rather than saving by accident, and its tile's not-ready click only fetches:
  // the reader who wanted to hear the file is not asked where to write it. Only
  // types with a `koushi-media` protocol token can mount a player; anything
  // without one stays a plain download card so its first click takes #709's
  // save-intent path instead of a silent fetch. A ready text preview opens what
  // the card would otherwise save; the tile keeps saving, and nothing happens
  // while the text is still being read (a click there must not turn into a Save
  // dialog).
  const cardAction: (() => void) | null = !canDownload
    ? null
    : downloadState?.kind === "pending" || failedTooLarge
      ? null
      : downloadState?.kind === "ready"
        ? previewState && downloadState.source_ref.startsWith("download/") ? requestDownload : () => saveAction(downloadState)
        : playsInline
          ? onDownload
          : requestDownload;
  const textReady = plainTextPreviewAllowed && previewText?.kind === "ready";
  const readyDocument = markdownAllowed && previewDocument?.kind === "ready" ? previewDocument.document : null;
  // Parsed once per document; the four-block cut happens after the parse and the
  // card relies on `overflow: hidden` for its height.
  const documentNodes = useMemo(
    () => (readyDocument ? parseMarkdownDocument(readyDocument.formatted) : null),
    [readyDocument]
  );
  const openDocument = readyDocument && openMarkdownDocument
    ? () =>
        openMarkdownDocument(
          documentSource ? { ...readyDocument, source: documentSource } : readyDocument
        )
    : null;
  const pdfReady = pdfPreviewAllowed && pdfPreview?.kind === "ready";
  // #2545: the capacity outcome of a read above the automatic source cap.
  const pdfOverBudget = pdfPreviewAllowed && pdfPreview?.kind === "overBudget";
  const pdfLoading = pdfPreviewAllowed && (pdfPreview === null || pdfPreview.kind === "loading");
  const backgroundAction: (() => void) | null = playsInline
    ? null
    : pdfViewerOnly
      ? readyDownload !== null
        ? openPdfDialog
        : downloadState?.kind === "pending" || failedTooLarge || !canDownload
          ? null
          : onDownload
    : pdfPreviewAllowed
      ? pdfReady || pdfOverBudget
        ? openPdfDialog
        : pdfLoading
          ? null
          : cardAction
      : markdownAllowed
        ? openDocument
        : plainTextPreviewAllowed
          ? textReady
            ? () => setTextDialogOpen(true)
            : null
          : cardAction;
  // A type the player cannot render has no protocol token, and the empty URL
  // keeps the plain card rather than mounting a <video> that can never load.
  // #2315: the player plays a `blob:` URL built from IPC bytes (WebKitGTK
  // refuses custom schemes in media elements), so only the ref is needed here.
  const inlinePlayerRef = playsInline && readyDownload !== null ? readyDownload.source_ref : null;
  const tileLabel = canRetry
    ? t("timeline.mediaDownloadRetry")
    : t("timeline.downloadMedia", { filename: media.filename });
  const tileContent = (
    <>
      {canRetry ? (
        <RefreshCw className="message-media-type-icon" size={22} aria-hidden="true" />
      ) : (
        <FileTypeIcon
          className="message-media-type-icon"
          size={downloadPending ? 18 : 24}
          aria-hidden="true"
        />
      )}
      {canDownload && !failed && !downloadPending ? (
        <span className="message-media-type-overlay" aria-hidden="true">
          <Download size={20} />
        </span>
      ) : null}
      {downloadPending ? (
        <svg
          className="message-media-type-ring"
          data-indeterminate={downloadProgressPercent === null || undefined}
          viewBox="0 0 52 52"
          aria-hidden="true"
        >
          <circle className="message-media-type-ring-track" cx="26" cy="26" r="23" />
          <circle
            className="message-media-type-ring-value"
            cx="26"
            cy="26"
            r="23"
            pathLength={100}
            strokeDasharray={`${downloadProgressPercent ?? 25} 100`}
          />
        </svg>
      ) : null}
    </>
  );

  const card = (
    <div
      className="message-media message-media-file"
      data-media-kind={media.kind}
      data-media-encrypted={media.source.encrypted || undefined}
      data-download-state={tooLarge ? "failed" : displayDownload?.kind ?? "notRequested"}
      data-actionable={backgroundAction ? "true" : undefined}
      onClick={
        backgroundAction
          ? (event) => {
              const target = event.target;
              // The tile is its own button; only the card background acts
              // here, and never while the user is selecting the filename.
              if (target instanceof Element && target.closest("button, a")) {
                return;
              }
              const selection = window.getSelection();
              if (selection && !selection.isCollapsed && event.currentTarget.contains(selection.anchorNode)) {
                return;
              }
              backgroundAction();
            }
          : undefined
      }
    >
      <div className="message-media-main">
        <div className="message-media-title-row">
          <div className="message-media-title" dir="auto" title={media.filename}>
            {media.filename}
          </div>
          {documentVersion ? (
            <span className="message-media-version-badge">
              {t("timeline.mediaDocumentVersion", { version: documentVersion.version })}
            </span>
          ) : null}
        </div>
        <div className="message-media-meta">
          {statusText.map((part, index) => (
            <Fragment key={part}>
              {index > 0 ? " · " : null}
              <span className={failed ? "message-media-error" : undefined}>{part}</span>
            </Fragment>
          ))}
        </div>
        {documentVersion?.previous_event_id &&
        previousVersionNumber !== null &&
        documentSource &&
        openMarkdownDocumentDiff ? (
          <div className="message-media-version-actions">
            <button
              type="button"
              className="message-media-diff-button"
              onClick={(event) => {
                event.stopPropagation();
                openMarkdownDocumentDiff({
                  filename: media.filename,
                  roomId: documentSource.roomId,
                  previousEventId: documentVersion.previous_event_id!,
                  previousVersion: previousVersionNumber,
                  currentEventId: documentSource.eventId,
                  currentVersion: documentVersion.version
                });
              }}
            >
              {t("timeline.mediaDocumentDiffWithPrevious", {
                version: previousVersionNumber
              })}
            </button>
          </div>
        ) : null}
        {textReady && previewText?.kind === "ready" ? (
          // The preview is its own control so a keyboard reaches the whole file,
          // and the card's background click (the same action) covers the rest.
          <button
            className="message-media-text-preview-button"
            type="button"
            aria-label={t("timeline.mediaTextPreviewOpen", { filename: media.filename })}
            onClick={() => setTextDialogOpen(true)}
          >
            <pre
              className="message-media-text-preview"
              dir="auto"
              style={{ "--media-preview-lines": TEXT_PREVIEW_LINE_COUNT } as CSSProperties}
            >
              {textPreviewLines(previewText.text).join("\n")}
            </pre>
          </button>
        ) : null}
        {readyDocument && openDocument ? (
          // #2097: the first blocks, rendered. Its copy buttons are hidden in the
          // card, so the preview is one control that opens the whole document.
          <div
            className="message-media-doc-preview"
            role="button"
            tabIndex={0}
            dir="auto"
            aria-label={t("timeline.mediaDocumentOpen", { filename: media.filename })}
            style={{ "--media-preview-lines": TEXT_PREVIEW_LINE_COUNT } as CSSProperties}
            onClick={openDocument}
            onKeyDown={(event) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                openDocument();
              }
            }}
          >
            {renderMarkdownDocument(documentNodes ?? [], readyDocument.formatted, () => undefined, {
              maxBlocks: DOCUMENT_PREVIEW_BLOCKS,
              flattenLinks: true
            })}
          </div>
        ) : null}
        {markdownAllowed && previewDocument?.kind === "failed" ? (
          <p className="message-media-preview-note">
            {t("timeline.mediaTextPreviewFailed")}
          </p>
        ) : null}
        {plainTextPreviewAllowed && previewText?.kind === "failed" ? (
          <p className="message-media-preview-note">
            {t("timeline.mediaTextPreviewFailed")}
          </p>
        ) : null}
        {pdfReady && pdfPreview?.kind === "ready" ? (
          <button
            className="message-media-pdf-preview-button"
            type="button"
            aria-label={t("timeline.mediaPdfPreviewOpen", { filename: media.filename })}
            onClick={openPdfDialog}
          >
            <img
              className="message-media-pdf-thumbnail"
              src={pdfPreview.thumbnail}
              alt={t("timeline.pdfViewerThumbnail", { filename: media.filename })}
            />
          </button>
        ) : null}
        {pdfReady && pdfPreview?.kind === "ready" && pdfPreview.degraded ? (
          <p className="message-media-preview-note">{t("timeline.pdfContentPartial")}</p>
        ) : null}
        {pdfOverSize ||
        pdfOverBudget ||
        (pdfPreviewAllowed && pdfPreview?.kind === "tooManyPages") ? (
          <p className="message-media-preview-note" title={t("timeline.mediaPdfTooLarge")}>
            {t("timeline.mediaPdfTooLarge")}
          </p>
        ) : null}
        {pdfPreviewAllowed && pdfPreview?.kind === "failed" ? (
          <p className="message-media-preview-note">{t("timeline.mediaPdfPreviewFailed")}</p>
        ) : null}
        {inlinePlayerRef && (previewKind === "audio" || previewKind === "video") ? (
          <InlineMediaPlayer
            kind={previewKind}
            sourceRef={inlinePlayerRef}
            mimeType={inlineMediaMimeType}
            filename={media.filename}
            readBytes={onReadMediaBytes ?? readDownloadedMediaBytes}
          />
        ) : null}
      </div>
      {canDownload && !failedTooLarge ? (
        <Tooltip label={tileLabel} placement="above">
          {(tooltipProps) => (
            <button
              className={`message-media-type-tile message-media-download${canRetry ? " message-media-retry" : ""}`}
              type="button"
              data-file-type={fileType}
              disabled={downloadState?.kind === "pending"}
              aria-label={tileLabel}
              onClick={cardAction ?? undefined}
              {...tooltipProps}
            >
              {tileContent}
            </button>
          )}
        </Tooltip>
      ) : (
        <div className="message-media-type-tile" data-file-type={fileType} aria-hidden="true">
          {tileContent}
        </div>
      )}
      {downloadPending && downloadProgressPercent !== null ? (
        <span
          className="sr-only"
          role="progressbar"
          aria-label={tileLabel}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={downloadProgressPercent}
        />
      ) : null}
      {uploadProgressPercentValue !== null ? (
        <div
          className="message-media-progress"
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={uploadProgressPercentValue}
        >
          <span style={{ width: `${uploadProgressPercentValue}%` }} />
        </div>
      ) : null}
      {textDialogOpen && previewText?.kind === "ready" ? (
        <MediaTextPreviewDialog
          filename={media.filename}
          text={previewText.text}
          onClose={closeTextDialog}
        />
      ) : null}
    </div>
  );
  return launch ? (
    <ModalDialog
      className="media-launch-dialog"
      title={media.filename}
      onClose={settleLaunch}
    >
      {card}
    </ModalDialog>
  ) : (
    card
  );
}

function MediaDetailsPopup({ anchor, onClose, children }: {
  anchor: RefObject<HTMLButtonElement | null>; onClose: () => void; children: ReactNode;
}) {
  const placement = useFloatingPlacement({ anchorRef: anchor, placement: "below", align: "end", inlineSize: 260, blockSize: 180 });
  const popupRef = useRef<HTMLDivElement>(null);
  // #1368: the details panel renders in the body-level floating layer with no
  // backdrop, so the shared owner dismisses it on an outside press and keeps
  // one row's details open at a time.
  useOutsidePressDismissal({
    open: true,
    kind: "media-details",
    contentRef: popupRef,
    triggerRef: anchor,
    onDismiss: onClose
  });
  return <FloatingLayer><div className="message-media-details-popover" role="dialog"
    ref={popupRef}
    aria-label={t("timeline.mediaDetailsTitle")} style={floatingPlacementStyle(placement)}
    onKeyDown={event => {
      if (event.key === "Escape" && !event.nativeEvent.isComposing) {
        event.preventDefault(); event.stopPropagation(); onClose(); anchor.current?.focus();
      }
    }}>{children}</div></FloatingLayer>;
}

const TIMELINE_MEDIA_MAX_INLINE_PX = 420;
const TIMELINE_MEDIA_MAX_BLOCK_PX = 260;
const TIMELINE_MEDIA_FALLBACK_BOX = {
  inlineSize: 347,
  blockSize: TIMELINE_MEDIA_MAX_BLOCK_PX
} as const;

function timelineMediaDisplayBox(
  width: number | null | undefined,
  height: number | null | undefined
): { inlineSize: number; blockSize: number } {
  if (!width || !height || width <= 0 || height <= 0) {
    return TIMELINE_MEDIA_FALLBACK_BOX;
  }
  const scale = Math.min(
    TIMELINE_MEDIA_MAX_INLINE_PX / width,
    TIMELINE_MEDIA_MAX_BLOCK_PX / height,
    1
  );
  return {
    inlineSize: Math.round(width * scale),
    blockSize: Math.round(height * scale)
  };
}

export const timelineMediaDisplayBoxForTests = timelineMediaDisplayBox;

function uploadProgressPercent(progress: MediaTransferProgress | null): number | null {
  if (!progress || progress.total <= 0) {
    return null;
  }
  return Math.max(0, Math.min(100, Math.round((progress.current / progress.total) * 100)));
}
