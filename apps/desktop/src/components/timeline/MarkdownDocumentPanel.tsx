import { Reply } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { MarkdownDocumentBlockDto } from "../../backend/linkMediaPort";
import { t } from "../../i18n/messages";
import { parseMarkdownDocument, renderMarkdownDocument } from "./TimelineMessageBody";
import type { MarkdownDocument, MarkdownDocumentSource } from "./MarkdownDocumentContext";
import {
  formatMarkdownBlockQuote,
  resolveSelectedMarkdownBlock
} from "./markdownDocumentQuote";

interface TocEntry {
  id: string;
  level: number;
  text: string;
}

interface SelectedDocumentBlock {
  block: MarkdownDocumentBlockDto;
  topOffset: number | null;
}

/**
 * #2097: the whole Markdown document, with a table of contents and block
 * quote-reply.
 *
 * The body is the message renderer's output for Core's sanitized DTO; the table
 * of contents is read back from the rendered h1-h3 headings, so it can only list
 * what the reader can see, and a document without headings has none. Selecting
 * text inside one quotable block offers an unobtrusive, keyboard-reachable
 * Reply button that quotes the Core-extracted block text into a thread on the
 * file's message.
 */
export function MarkdownDocumentPanel({
  document: doc,
  onCopyText,
  onReplyToBlock
}: {
  document: MarkdownDocument;
  onCopyText: (text: string) => void;
  onReplyToBlock?: (
    source: MarkdownDocumentSource,
    block: MarkdownDocumentBlockDto,
    formattedQuote: string
  ) => void;
}) {
  // Tokenize once per document, not on every re-render of the panel.
  const nodes = useMemo(() => parseMarkdownDocument(doc.formatted), [doc.formatted]);
  const containerRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const replyButtonRef = useRef<HTMLButtonElement>(null);
  const [toc, setToc] = useState<TocEntry[]>([]);
  const [selected, setSelected] = useState<SelectedDocumentBlock | null>(null);
  const canReply = Boolean(doc.source && onReplyToBlock && doc.blocks?.length);

  useEffect(() => {
    const headings = bodyRef.current?.querySelectorAll<HTMLElement>("h1[id], h2[id], h3[id]");
    setToc(
      Array.from(headings ?? []).map((heading) => ({
        id: heading.id,
        level: Number(heading.tagName.slice(1)),
        text: heading.textContent ?? ""
      }))
    );
    setSelected(null);
  }, [doc]);

  const refreshSelection = useCallback(() => {
    if (!canReply) {
      setSelected(null);
      return;
    }
    const selection = window.getSelection();
    const match = resolveSelectedMarkdownBlock(bodyRef.current, selection, doc.blocks);
    if (!match) {
      // Keep the Reply button mounted while keyboard focus sits on it, even if
      // moving focus collapsed the browser's text selection.
      if (replyButtonRef.current && document.activeElement === replyButtonRef.current) {
        return;
      }
      setSelected(null);
      return;
    }
    const container = containerRef.current;
    let topOffset: number | null = null;
    if (container) {
      const containerRect = container.getBoundingClientRect();
      const elementRect = match.element.getBoundingClientRect();
      if (containerRect.height > 0 && (elementRect.height > 0 || elementRect.top > 0)) {
        topOffset = Math.max(
          8,
          elementRect.top - containerRect.top + container.scrollTop - 4
        );
      }
    }
    setSelected((prev) =>
      prev && prev.block.index === match.block.index && prev.topOffset === topOffset
        ? prev
        : { block: match.block, topOffset }
    );
  }, [canReply, doc.blocks]);

  useEffect(() => {
    if (!canReply) {
      setSelected(null);
      return;
    }
    const onSelectionChange = () => refreshSelection();
    document.addEventListener("selectionchange", onSelectionChange);
    return () => {
      document.removeEventListener("selectionchange", onSelectionChange);
    };
  }, [canReply, refreshSelection]);

  const hasSelected = selected !== null;
  useEffect(() => {
    if (!hasSelected) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !event.defaultPrevented &&
        !event.isComposing &&
        event.keyCode !== 229
      ) {
        event.preventDefault();
        const restoreFocus =
          replyButtonRef.current !== null &&
          document.activeElement === replyButtonRef.current;
        setSelected(null);
        window.getSelection()?.removeAllRanges();
        if (restoreFocus) {
          bodyRef.current?.focus({ preventScroll: true });
        }
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [hasSelected]);

  const handleReplyClick = () => {
    if (!selected || !doc.source || !onReplyToBlock) {
      return;
    }
    const formattedQuote = formatMarkdownBlockQuote(doc.filename, selected.block);
    if (!formattedQuote) {
      return;
    }
    const { block } = selected;
    setSelected(null);
    window.getSelection()?.removeAllRanges();
    onReplyToBlock(doc.source, block, formattedQuote);
  };

  const goTo = (id: string) => {
    const target = Array.from(
      bodyRef.current?.querySelectorAll<HTMLElement>("[id]") ?? []
    ).find((element) => element.id === id);
    target?.scrollIntoView?.({ block: "start" });
  };
  return (
    <div
      className="markdown-document"
      data-testid="markdown-document"
      ref={containerRef}
    >
      {toc.length > 0 ? (
        <nav className="markdown-document-toc" aria-label={t("timeline.mediaDocumentContents")}>
          <ul>
            {toc.map((entry) => (
              <li key={entry.id} data-level={entry.level}>
                <button type="button" onClick={() => goTo(entry.id)}>
                  {entry.text}
                </button>
              </li>
            ))}
          </ul>
        </nav>
      ) : null}
      <div
        className="markdown-document-body message-body"
        ref={bodyRef}
        tabIndex={-1}
        dir="auto"
        onMouseUp={refreshSelection}
        onKeyUp={refreshSelection}
      >
        {renderMarkdownDocument(nodes, doc.formatted, onCopyText, {
          markQuotableBlocks: true
        })}
      </div>
      {selected && canReply ? (
        <div
          className="markdown-document-reply-bar"
          style={selected.topOffset !== null ? { top: `${selected.topOffset}px` } : undefined}
        >
          <button
            ref={replyButtonRef}
            type="button"
            className="markdown-document-reply-button"
            aria-label={t("timeline.mediaDocumentReplyBlock")}
            onMouseDown={(event) => {
              // Keep the browser selection alive until click fires.
              event.preventDefault();
            }}
            onBlur={() => {
              const selection = window.getSelection();
              if (!resolveSelectedMarkdownBlock(bodyRef.current, selection, doc.blocks)) {
                setSelected(null);
              }
            }}
            onClick={handleReplyClick}
          >
            <Reply size={14} aria-hidden="true" />
            <span>{t("timeline.mediaDocumentReply")}</span>
          </button>
        </div>
      ) : null}
    </div>
  );
}
