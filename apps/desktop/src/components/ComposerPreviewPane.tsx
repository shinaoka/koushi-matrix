import {
  type KeyboardEvent,
  type MouseEvent,
  createContext,
  useEffect,
  useRef,
  useState
} from "react";

import { isComposerCommandModifier } from "../domain/composerKeyEvents";
import type { ComposerPreview } from "../domain/coreEvents";
import type { ComposerDocument } from "../domain/types";
import { t } from "../i18n/messages";
import {
  type OpenMatrixTargetHandler,
  messageBodyAttributes,
  renderEmotePrefix,
  renderMessageBody,
  useSpoilerReveal,
  writeClipboardText
} from "./timeline/TimelineMessageBody";

/** #2341 / #2474: Core renders a draft the way its sent message will appear. */
export type RenderComposerPreview = (
  document: ComposerDocument,
  roomId?: string | null
) => Promise<ComposerPreview>;

/**
 * #2341: the host's renderer for every composer below it. A composer with no
 * provider (or an edit-only surface) offers no Preview. The value must keep
 * one identity: a new function re-requests the open preview.
 */
export const ComposerPreviewRendererContext = createContext<RenderComposerPreview | null>(null);

/**
 * #2341: Cmd/Ctrl+Shift+P switches between writing and previewing, as on
 * GitHub, with the formatting shortcuts' modifier; a composition owns the
 * keyboard.
 */
export function isComposerPreviewToggleKey(event: KeyboardEvent<HTMLElement>): boolean {
  return (
    !event.nativeEvent.isComposing &&
    isComposerCommandModifier(event) &&
    event.shiftKey &&
    event.key.toLowerCase() === "p"
  );
}

/** Core's answer, or the request failing before Core could give one. */
type PreviewAnswer = ComposerPreview | { kind: "failed" };

/** Content of the preview that acts on its own click instead of returning to writing. */
const INTERACTIVE_PREVIEW_CONTENT =
  "a, button, summary, input, select, textarea, [role='button'], [role='link'], .message-spoiler";

/**
 * #2341: the draft as the timeline will draw it once sent.
 *
 * Core owns the result (the send path's content, projected by the timeline's
 * own projection); this pane only asks for it and draws it with the timeline's
 * message renderer. The newest request wins: an answer for an older draft or
 * an older formatting setting is never shown.
 */
export function ComposerPreviewPane({
  document,
  roomId,
  renderKey,
  renderPreview,
  codeBlockWrap = true,
  onOpenMatrixTarget,
  onExit
}: {
  document: ComposerDocument;
  /** Room whose image packs and own display name apply to this preview (#2474). */
  roomId?: string | null;
  /** Anything besides the draft that changes the answer (math mode). */
  renderKey: string;
  renderPreview: RenderComposerPreview;
  /** #2475: mirrors the timeline's `display.code_block_wrap` setting. */
  codeBlockWrap?: boolean;
  /** #2476: routes `matrix.to` permalinks through the timeline's in-app handler. */
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
  onExit: () => void;
}) {
  // Each answer gets its own sequence number, the body's identity. The shown
  // answer stays up while a newer request is out, so a re-render (math mode)
  // does not blank the pane; `pending` marks it busy meanwhile.
  const [answer, setAnswer] = useState<{ seq: number; preview: PreviewAnswer } | null>(null);
  const [pending, setPending] = useState(true);
  const answerSeqRef = useRef(0);
  const paneRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    paneRef.current?.focus();
  }, []);

  useEffect(() => {
    let current = true;
    setPending(true);
    const settle = (preview: PreviewAnswer) => {
      if (!current) return;
      setAnswer({ seq: ++answerSeqRef.current, preview });
      setPending(false);
    };
    const request =
      roomId !== undefined ? renderPreview(document, roomId) : renderPreview(document);
    request.then(settle, () => settle({ kind: "failed" }));
    return () => {
      current = false;
    };
  }, [document, renderKey, renderPreview, roomId]);

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (
      (event.key === "Escape" && !event.nativeEvent.isComposing) ||
      isComposerPreviewToggleKey(event)
    ) {
      event.preventDefault();
      event.stopPropagation();
      onExit();
    }
  }

  // A click on the rendered text means "edit this": back to the draft, unless
  // the click was meant for a link, a code block's copy button or a spoiler, or
  // ended a text selection the reader wants to copy.
  function onClick(event: MouseEvent<HTMLDivElement>) {
    const target = event.target;
    if (target instanceof Element && target.closest(INTERACTIVE_PREVIEW_CONTENT)) return;
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && paneRef.current?.contains(selection.anchorNode)) {
      return;
    }
    onExit();
  }

  return (
    <div
      ref={paneRef}
      className="composer-preview"
      role="region"
      aria-label={t("composer.preview")}
      aria-busy={pending}
      tabIndex={-1}
      data-testid="composer-preview"
      onKeyDown={onKeyDown}
      onClick={onClick}
    >
      {answer ? (
        <PreviewBody
          key={answer.seq}
          preview={answer.preview}
          codeBlockWrap={codeBlockWrap}
          onOpenMatrixTarget={onOpenMatrixTarget}
        />
      ) : null}
    </div>
  );
}

/**
 * One answer, drawn the way the timeline draws the sent message. Mounted per
 * answer, so a spoiler revealed in an older preview is hidden again.
 */
function PreviewBody({
  preview,
  codeBlockWrap,
  onOpenMatrixTarget
}: {
  preview: PreviewAnswer;
  codeBlockWrap: boolean;
  onOpenMatrixTarget?: OpenMatrixTargetHandler;
}) {
  const spoilerState = useSpoilerReveal();
  if (preview.kind === "failed") {
    return <p className="composer-preview-note">{t("composer.previewFailed")}</p>;
  }
  if (preview.kind === "empty") {
    return <p className="composer-preview-note">{t("composer.previewEmpty")}</p>;
  }
  if (preview.kind === "notPreviewable") {
    return <p className="composer-preview-note">{t("composer.previewNotAvailable")}</p>;
  }
  const senderLabel = preview.sender_label?.trim() || null;
  return (
    <div {...messageBodyAttributes(preview, codeBlockWrap)}>
      {preview.message_kind === "emote" ? renderEmotePrefix(senderLabel) : null}
      {renderMessageBody(preview, preview.body ?? "", {
        codeBlockWrap,
        onCopyText: copyText,
        spoilerState,
        onOpenMatrixTarget
      })}
    </div>
  );
}

function copyText(text: string): void {
  void writeClipboardText(text).catch(() => undefined);
}
