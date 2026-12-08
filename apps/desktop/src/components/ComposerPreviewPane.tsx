import {
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  createContext,
  useEffect,
  useRef,
  useState
} from "react";

import { IS_MAC_PLATFORM } from "../domain/composerKeyEvents";
import type { ComposerPreview } from "../domain/coreEvents";
import type { ComposerDocument } from "../domain/types";
import { t } from "../i18n/messages";
import {
  renderFormattedBody,
  renderPlainTextBody,
  writeClipboardText
} from "./timeline/TimelineMessageBody";

/** #2341: Core renders a draft the way its sent message will appear. */
export type RenderComposerPreview = (document: ComposerDocument) => Promise<ComposerPreview>;

/**
 * #2341: the host's renderer for every composer below it. A composer with no
 * provider (or an edit-only surface) offers no Preview. The value must keep
 * one identity: a new function re-requests the open preview.
 */
export const ComposerPreviewRendererContext = createContext<RenderComposerPreview | null>(null);

const NO_PROFILE_USERS = {};

/**
 * #2341: Cmd/Ctrl+Shift+P switches between writing and previewing, as on
 * GitHub. Cmd on macOS, where Ctrl is AppKit's text-editing modifier; a
 * composition owns the keyboard.
 */
export function isComposerPreviewToggleKey(event: KeyboardEvent<HTMLElement>): boolean {
  return (
    !event.nativeEvent.isComposing &&
    !event.altKey &&
    event.shiftKey &&
    (IS_MAC_PLATFORM ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey) &&
    event.key.toLowerCase() === "p"
  );
}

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
  renderKey,
  renderPreview,
  onExit
}: {
  document: ComposerDocument;
  /** Anything besides the draft that changes the answer (math mode). */
  renderKey: string;
  renderPreview: RenderComposerPreview;
  onExit: () => void;
}) {
  const [preview, setPreview] = useState<ComposerPreview | null>(null);
  const [revealedSpoilers, setRevealedSpoilers] = useState<ReadonlySet<string>>(() => new Set());
  const paneRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    paneRef.current?.focus();
  }, []);

  useEffect(() => {
    let current = true;
    setPreview(null);
    setRevealedSpoilers(new Set());
    renderPreview(document).then(
      (answer) => {
        if (current) setPreview(answer);
      },
      () => {
        if (current) setPreview(null);
      }
    );
    return () => {
      current = false;
    };
  }, [document, renderKey, renderPreview]);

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
      aria-busy={preview === null}
      tabIndex={-1}
      data-testid="composer-preview"
      onKeyDown={onKeyDown}
      onClick={onClick}
    >
      {preview ? previewContent(preview, revealedSpoilers, (key) =>
        setRevealedSpoilers((revealed) => new Set(revealed).add(key))
      ) : null}
    </div>
  );
}

function previewContent(
  preview: ComposerPreview,
  revealed: ReadonlySet<string>,
  reveal: (key: string) => void
): ReactNode {
  if (preview.kind === "empty") {
    return <p className="composer-preview-note">{t("composer.previewEmpty")}</p>;
  }
  if (preview.kind === "notPreviewable") {
    return <p className="composer-preview-note">{t("composer.previewNotAvailable")}</p>;
  }
  const spoilerState = { revealed, reveal };
  const mentions = {
    userIds: new Set(preview.mentioned_user_ids),
    room: preview.mentions_room
  };
  const onCopyText = (text: string) => void writeClipboardText(text);
  const className = [
    "message-body",
    preview.formatted ? "message-formatted-body" : null,
    preview.message_kind === "emote" ? "message-emote" : null,
    preview.message_kind === "notice" ? "message-notice" : null
  ]
    .filter(Boolean)
    .join(" ");
  return (
    <div className={className} dir="auto">
      {preview.message_kind === "emote" ? (
        <span className="message-emote-prefix" dir="auto">
          *{" "}
        </span>
      ) : null}
      {preview.formatted
        ? renderFormattedBody(
            preview.formatted,
            preview.link_ranges,
            true,
            onCopyText,
            [],
            spoilerState,
            undefined,
            mentions
          )
        : renderPlainTextBody(
            preview.body ?? "",
            preview.link_ranges,
            preview.spoiler_spans,
            [],
            NO_PROFILE_USERS,
            spoilerState,
            undefined,
            mentions
          )}
    </div>
  );
}
