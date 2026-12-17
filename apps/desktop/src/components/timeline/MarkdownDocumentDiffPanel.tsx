import { useEffect, useRef, useState } from "react";

import type { MarkdownDocumentDiffDto } from "../../backend/linkMediaPort";
import { readDownloadedMarkdownDiff } from "../../backend/linkMediaRuntime";
import type { TimelineMediaDownloadState } from "../../domain/types";
import { t } from "../../i18n/messages";
import type { MarkdownDocumentDiffRequest } from "./MarkdownDocumentContext";
import type { TimelineTransport } from "./TimelineTransport";

type DiffLoadState =
  | { kind: "loading" }
  | { kind: "ready"; diff: MarkdownDocumentDiffDto }
  | { kind: "failed" };

/**
 * #2097: right-panel line-level diff between two versions of a shared `.md`
 * attachment.
 *
 * Rust computes the diff from both managed cache refs and returns plain-text
 * lines grouped into hunks. React renders every line strictly as plain text:
 * no HTML injection and no Markdown re-render of the diff.
 */
export function MarkdownDocumentDiffPanel({
  request,
  mediaDownloads,
  onDownloadMedia,
  onReadMediaMarkdownDiff
}: {
  request: MarkdownDocumentDiffRequest;
  mediaDownloads: Record<string, TimelineMediaDownloadState>;
  onDownloadMedia?: (roomId: string, eventId: string) => Promise<void> | void;
  onReadMediaMarkdownDiff?: TimelineTransport["readMediaMarkdownDiff"];
}) {
  const previousDownload = mediaDownloads[request.previousEventId];
  const currentDownload = mediaDownloads[request.currentEventId];
  const previousRef = previousDownload?.kind === "ready" ? previousDownload.source_ref : null;
  const currentRef = currentDownload?.kind === "ready" ? currentDownload.source_ref : null;
  const downloadFailed =
    previousDownload?.kind === "failed" || currentDownload?.kind === "failed";

  const requestedDownloadsRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!onDownloadMedia) {
      return;
    }
    for (const [eventId, state] of [
      [request.previousEventId, previousDownload],
      [request.currentEventId, currentDownload]
    ] as const) {
      if (state?.kind === "ready" || state?.kind === "pending" || state?.kind === "failed") {
        continue;
      }
      const key = `${request.roomId}\0${eventId}`;
      if (requestedDownloadsRef.current.has(key)) {
        continue;
      }
      requestedDownloadsRef.current.add(key);
      void Promise.resolve(onDownloadMedia(request.roomId, eventId)).catch(() => {
        requestedDownloadsRef.current.delete(key);
      });
    }
  }, [
    currentDownload,
    onDownloadMedia,
    previousDownload,
    request.currentEventId,
    request.previousEventId,
    request.roomId
  ]);

  const readDiff = onReadMediaMarkdownDiff ?? readDownloadedMarkdownDiff;
  const [state, setState] = useState<DiffLoadState>({ kind: "loading" });

  useEffect(() => {
    if (downloadFailed) {
      setState({ kind: "failed" });
      return;
    }
    if (!previousRef || !currentRef) {
      setState({ kind: "loading" });
      return;
    }
    let cancelled = false;
    setState({ kind: "loading" });
    readDiff(previousRef, currentRef).then(
      (diff) => {
        if (!cancelled) {
          setState({ kind: "ready", diff });
        }
      },
      () => {
        if (!cancelled) {
          setState({ kind: "failed" });
        }
      }
    );
    return () => {
      cancelled = true;
    };
  }, [currentRef, downloadFailed, previousRef, readDiff]);

  return (
    <div
      className="markdown-document-diff"
      data-testid="markdown-document-diff"
      role="region"
      aria-label={t("timeline.mediaDocumentDiffRegion")}
    >
      <div className="markdown-document-diff-summary">
        <span className="markdown-document-diff-versions">
          {t("timeline.mediaDocumentDiffVersions", {
            previousVersion: request.previousVersion,
            currentVersion: request.currentVersion
          })}
        </span>
        {state.kind === "ready" ? (
          <div
            className="markdown-document-diff-stats"
            aria-label={t("timeline.mediaDocumentDiffStats", {
              added: state.diff.added_lines,
              removed: state.diff.removed_lines
            })}
          >
            <span className="markdown-diff-stat-added" aria-hidden="true">
              +{state.diff.added_lines}
            </span>
            <span className="markdown-diff-stat-removed" aria-hidden="true">
              -{state.diff.removed_lines}
            </span>
          </div>
        ) : null}
      </div>
      {state.kind === "loading" ? (
        <p className="markdown-document-diff-status" role="status">
          {t("timeline.mediaDocumentDiffLoading")}
        </p>
      ) : null}
      {state.kind === "failed" ? (
        <p className="markdown-document-diff-status markdown-document-diff-error" role="status">
          {t("timeline.mediaDocumentDiffFailed")}
        </p>
      ) : null}
      {state.kind === "ready" && state.diff.hunks.length === 0 ? (
        <p className="markdown-document-diff-status" role="status">
          {t("timeline.mediaDocumentDiffEmpty")}
        </p>
      ) : null}
      {state.kind === "ready" && state.diff.hunks.length > 0 ? (
        <div className="markdown-diff-hunks">
          {state.diff.hunks.map((hunk, hunkIndex) => (
            <section
              key={`${hunk.old_start}:${hunk.new_start}:${hunkIndex}`}
              className="markdown-diff-hunk"
            >
              <div className="markdown-diff-hunk-header">
                {`@@ -${hunk.old_start},${hunk.old_count} +${hunk.new_start},${hunk.new_count} @@`}
              </div>
              <div className="markdown-diff-lines">
                {hunk.lines.map((line, lineIndex) => {
                  const marker =
                    line.kind === "added" ? "+" : line.kind === "removed" ? "-" : " ";
                  return (
                    <div
                      key={`${hunkIndex}:${lineIndex}`}
                      className="markdown-diff-line"
                      data-diff-kind={line.kind}
                    >
                      <span className="markdown-diff-lineno" aria-hidden="true">
                        {line.old_line ?? ""}
                      </span>
                      <span className="markdown-diff-lineno" aria-hidden="true">
                        {line.new_line ?? ""}
                      </span>
                      <span className="markdown-diff-marker" aria-hidden="true">
                        {marker}
                      </span>
                      <span className="markdown-diff-text" dir="auto">
                        {line.text}
                      </span>
                    </div>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      ) : null}
    </div>
  );
}
