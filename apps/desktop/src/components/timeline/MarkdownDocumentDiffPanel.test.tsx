// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import type { MarkdownDocumentDiffDto } from "../../backend/linkMediaPort";
import { t } from "../../i18n/messages";
import { MarkdownDocumentDiffPanel } from "./MarkdownDocumentDiffPanel";

const REQUEST = {
  filename: "plan.md",
  roomId: "!room:example.invalid",
  previousEventId: "$v1:example.invalid",
  previousVersion: 1,
  currentEventId: "$v2:example.invalid",
  currentVersion: 2
};

describe("MarkdownDocumentDiffPanel (#2097)", () => {
  afterEach(() => {
    cleanup();
  });

  test("requests missing downloads and renders loading status until both versions are ready", async () => {
    const onDownloadMedia = vi.fn();
    render(
      <MarkdownDocumentDiffPanel
        request={REQUEST}
        mediaDownloads={{
          "$v2:example.invalid": {
            kind: "ready",
            source_ref: "download/1/2",
            width: null,
            height: null,
            mime_type: "text/markdown"
          }
        }}
        onDownloadMedia={onDownloadMedia}
      />
    );

    expect(screen.getByRole("status").textContent).toBe(t("timeline.mediaDocumentDiffLoading"));
    await waitFor(() => {
      expect(onDownloadMedia).toHaveBeenCalledTimes(1);
      expect(onDownloadMedia).toHaveBeenCalledWith("!room:example.invalid", "$v1:example.invalid");
    });
  });

  test("renders grouped plain-text hunks with ± counts and no HTML injection", async () => {
    const diff: MarkdownDocumentDiffDto = {
      added_lines: 2,
      removed_lines: 1,
      hunks: [
        {
          old_start: 1,
          old_count: 2,
          new_start: 1,
          new_count: 3,
          lines: [
            { kind: "context", old_line: 1, new_line: 1, text: "# Plan" },
            { kind: "removed", old_line: 2, new_line: null, text: "Old *line*" },
            { kind: "added", old_line: null, new_line: 2, text: "New **line**" },
            { kind: "added", old_line: null, new_line: 3, text: "<img src=x onerror=alert(1)>" }
          ]
        }
      ]
    };
    const readDiff = vi.fn().mockResolvedValue(diff);
    const { container } = render(
      <MarkdownDocumentDiffPanel
        request={REQUEST}
        mediaDownloads={{
          "$v1:example.invalid": {
            kind: "ready",
            source_ref: "download/1/1",
            width: null,
            height: null,
            mime_type: "text/markdown"
          },
          "$v2:example.invalid": {
            kind: "ready",
            source_ref: "download/1/2",
            width: null,
            height: null,
            mime_type: "text/markdown"
          }
        }}
        onReadMediaMarkdownDiff={readDiff}
      />
    );

    await waitFor(() => {
      expect(screen.getByText("+2")).toBeTruthy();
      expect(screen.getByText("-1")).toBeTruthy();
    });
    expect(readDiff).toHaveBeenCalledWith("download/1/1", "download/1/2");
    expect(screen.getByText("@@ -1,2 +1,3 @@")).toBeTruthy();
    expect(screen.getByText("Old *line*")).toBeTruthy();
    expect(screen.getByText("New **line**")).toBeTruthy();
    expect(screen.getByText("<img src=x onerror=alert(1)>")).toBeTruthy();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("strong")).toBeNull();
    expect(container.querySelector("em")).toBeNull();
  });

  test("shows empty-diff state when hunks are empty and error state on rejection", async () => {
    const emptyRead = vi.fn().mockResolvedValue({
      added_lines: 0,
      removed_lines: 0,
      hunks: []
    });
    const { rerender } = render(
      <MarkdownDocumentDiffPanel
        request={REQUEST}
        mediaDownloads={{
          "$v1:example.invalid": {
            kind: "ready",
            source_ref: "download/1/1",
            width: null,
            height: null,
            mime_type: "text/markdown"
          },
          "$v2:example.invalid": {
            kind: "ready",
            source_ref: "download/1/2",
            width: null,
            height: null,
            mime_type: "text/markdown"
          }
        }}
        onReadMediaMarkdownDiff={emptyRead}
      />
    );

    await waitFor(() => {
      expect(screen.getByRole("status").textContent).toBe(t("timeline.mediaDocumentDiffEmpty"));
    });

    const failingRead = vi.fn().mockRejectedValue(new Error("too large"));
    rerender(
      <MarkdownDocumentDiffPanel
        request={REQUEST}
        mediaDownloads={{
          "$v1:example.invalid": {
            kind: "ready",
            source_ref: "download/1/1",
            width: null,
            height: null,
            mime_type: "text/markdown"
          },
          "$v2:example.invalid": {
            kind: "ready",
            source_ref: "download/1/2",
            width: null,
            height: null,
            mime_type: "text/markdown"
          }
        }}
        onReadMediaMarkdownDiff={failingRead}
      />
    );

    await waitFor(() => {
      expect(screen.getByRole("status").textContent).toBe(t("timeline.mediaDocumentDiffFailed"));
    });
  });
});
