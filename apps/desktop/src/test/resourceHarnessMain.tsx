/**
 * Synthetic component fixture for the React resource-ownership checks (#2508).
 *
 * Only synthetic bytes and descriptors are used. The harness mounts one real
 * component at a time over a controlled root so a Playwright spec can switch
 * drafts/media or unmount while a promise, animation frame or media element is
 * still pending. Loaded by resourceHarness.html only, never by the app.
 */

import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";

import { MediaViewer, type MediaViewerEntry } from "../components/mediaViewer";
import { Composer } from "../components/composer";
import { AnimatedGifImage } from "../components/AnimatedGifImage";
import { SpaceDescriptionPreview } from "../components/SpaceDescriptionPreview";
import { InlineMediaPlayer } from "../components/timeline/InlineMediaPlayer";
import { MediaPdfViewerDialog } from "../components/timeline/MediaPdfViewerDialog";
import { documentFromText } from "../domain/composerDocument";
import { objectUrlDiagnostics } from "../domain/objectUrlDiagnostics";

type FixtureName = "empty" | "composer" | "inline-media" | "media-viewer" | "observers" | "pdf-viewer";

type PendingRead = {
  resolve: (bytes: Uint8Array) => void;
  reject: (reason: Error) => void;
};

interface ResourceHarnessControl {
  mount(fixture: FixtureName): void;
  unmount(): void;
  composerSetDraft(draftKey: string, replyEventId: string | null): void;
  inlineSetSource(sourceRef: string): void;
  inlineResolve(bytes: number[]): void;
  inlinePendingRead(): boolean;
  viewerSetIndex(index: number): void;
  pdfReject(message?: string): void;
  objectUrlDiagnostics(): { objectUrls: number; objectUrlBlobBytes: number };
}

const VIDEO_ITEMS: MediaViewerEntry[] = [
  {
    eventId: "$resource-video-one:example.invalid",
    filename: "one.mp4",
    kind: "Video",
    size: null,
    width: null,
    height: null,
    mimetype: "video/mp4",
    encrypted: false,
    saveName: null
  },
  {
    eventId: "$resource-video-two:example.invalid",
    filename: "two.mp4",
    kind: "Video",
    size: null,
    width: null,
    height: null,
    mimetype: "video/mp4",
    encrypted: false,
    saveName: null
  }
];
const VIDEO_DOWNLOADS = {
  "$resource-video-one:example.invalid": {
    kind: "ready" as const,
    source_ref: "data:video/mp4;base64,AAAA",
    width: null,
    height: null,
    mime_type: "video/mp4"
  },
  "$resource-video-two:example.invalid": {
    kind: "ready" as const,
    source_ref: "data:video/mp4;base64,BBBB",
    width: null,
    height: null,
    mime_type: "video/mp4"
  }
};

const GIF_SRC =
  "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==";

let root: Root | null = null;
let composerDraftKey = "draft-a";
let composerReplyEventId: string | null = null;
let inlineSourceRef = "download/1/1";
let inlinePending: PendingRead | null = null;
let viewerIndex = 0;
let pdfPending: PendingRead | null = null;

function renderComposer() {
  if (!root) return;
  const document = documentFromText("");
  flushSync(() => {
    root!.render(
      <Composer
        surface="main"
        composerMode={
          composerReplyEventId === null
            ? { kind: "plain" }
            : { kind: "reply", in_reply_to_event_id: composerReplyEventId }
        }
        isSending={false}
        draftKey={composerDraftKey}
        roomName="Synthetic room"
        document={document}
        onCancelReply={() => undefined}
        onDocumentChange={() => undefined}
        onSend={() => undefined}
      />
    );
  });
}

function renderInlineMedia() {
  if (!root) return;
  const sourceRef = inlineSourceRef;
  flushSync(() => {
    root!.render(
      <InlineMediaPlayer
        kind="audio"
        sourceRef={sourceRef}
        mimeType="audio/wav"
        filename="synthetic.wav"
        readBytes={() =>
          new Promise<Uint8Array>((resolve, reject) => {
            inlinePending = { resolve, reject };
          })
        }
      />
    );
  });
}

function renderViewer() {
  if (!root) return;
  flushSync(() => {
    root!.render(
      <MediaViewer
        index={viewerIndex}
        items={VIDEO_ITEMS}
        mediaDownloads={VIDEO_DOWNLOADS}
        onClose={() => undefined}
        onSelectIndex={(next) => {
          viewerIndex = next;
          renderViewer();
        }}
      />
    );
  });
}

const control: ResourceHarnessControl = {
  mount(fixture) {
    const element = document.getElementById("root");
    if (!element) throw new Error("resource harness root missing");
    if (!root) root = createRoot(element);
    if (fixture === "empty") {
      flushSync(() => {
        root!.render(<div data-fixture="empty" />);
      });
    } else if (fixture === "composer") {
      composerDraftKey = "draft-a";
      composerReplyEventId = null;
      renderComposer();
    } else if (fixture === "inline-media") {
      inlineSourceRef = "download/1/1";
      inlinePending = null;
      renderInlineMedia();
    } else if (fixture === "media-viewer") {
      viewerIndex = 0;
      renderViewer();
    } else if (fixture === "observers") {
      flushSync(() => {
        root!.render(
          <div>
            <AnimatedGifImage src={GIF_SRC} alt="synthetic gif" width={1} height={1} />
            <SpaceDescriptionPreview text={"Synthetic space description ".repeat(30)} />
          </div>
        );
      });
    } else if (fixture === "pdf-viewer") {
      pdfPending = null;
      flushSync(() => {
        root!.render(
          <MediaPdfViewerDialog
            filename="synthetic.pdf"
            readPdf={() =>
              new Promise<Uint8Array>((resolve, reject) => {
                pdfPending = { resolve, reject };
              })
            }
            onClose={() => undefined}
          />
        );
      });
    }
  },
  unmount() {
    if (!root) return;
    flushSync(() => root!.render(null));
  },
  composerSetDraft(draftKey, replyEventId) {
    composerDraftKey = draftKey;
    composerReplyEventId = replyEventId;
    renderComposer();
  },
  inlineSetSource(sourceRef) {
    inlineSourceRef = sourceRef;
    inlinePending = null;
    renderInlineMedia();
  },
  inlineResolve(bytes) {
    const pending = inlinePending;
    inlinePending = null;
    pending?.resolve(new Uint8Array(bytes));
  },
  inlinePendingRead() {
    return inlinePending !== null;
  },
  viewerSetIndex(index) {
    viewerIndex = index;
    renderViewer();
  },
  pdfReject(message = "synthetic pdf read rejected") {
    const pending = pdfPending;
    pdfPending = null;
    pending?.reject(new Error(message));
  },
  objectUrlDiagnostics
};

declare global {
  interface Window {
    __resourceHarness: ResourceHarnessControl;
  }
}

window.__resourceHarness = control;
