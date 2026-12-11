import type { MarkdownDocumentBlockDto } from "../../backend/linkMediaPort";

/** Maximum number of Unicode scalar values kept in a quoted document block (#2097). */
const MARKDOWN_QUOTE_MAX_CHARS = 400;

function normalizeWhitespace(raw: string): string {
  return raw.trim().replace(/\s+/gu, " ");
}

function capQuoteText(raw: string): string | null {
  const collapsed = normalizeWhitespace(raw);
  if (!collapsed) {
    return null;
  }
  const chars = Array.from(collapsed);
  if (chars.length <= MARKDOWN_QUOTE_MAX_CHARS) {
    return collapsed;
  }
  return `${chars.slice(0, MARKDOWN_QUOTE_MAX_CHARS - 1).join("").trimEnd()}…`;
}

/**
 * Format a Core-extracted Markdown document block as a reply blockquote (#2097):
 * a header line naming the document and (when non-empty) its enclosing heading(s),
 * then the block's plain text. Sent through Koushi's existing rich-reply path
 * (`m.relates_to` -> `m.in_reply_to` + `m.thread`), which supplies the reply
 * banner's file title and permalink without adding any custom event or protocol.
 */
export function formatMarkdownBlockQuote(
  documentName: string,
  block: Pick<MarkdownDocumentBlockDto, "heading_path" | "quote_text">
): string | null {
  const body = capQuoteText(block.quote_text);
  if (!body) {
    return null;
  }
  const doc = normalizeWhitespace(documentName);
  const headings = block.heading_path
    .map((heading) => capQuoteText(heading))
    .filter((heading): heading is string => heading !== null);
  const path = headings.join(" › ");
  const header =
    doc && path ? `${doc} — ${path}` : doc || path;
  return header ? `> ${header}\n> ${body}\n\n` : `> ${body}\n\n`;
}

/**
 * Merge a prefilled document quote into an existing composer draft without
 * discarding text the user already typed.
 */
export function mergeDocumentQuoteIntoDraft(
  existingText: string,
  formattedQuote: string
): string {
  if (!existingText.trim()) {
    return formattedQuote;
  }
  return `${existingText.trimEnd()}\n\n${formattedQuote}`;
}

function closestQuotableBlock(node: Node | null, bodyRoot: HTMLElement): HTMLElement | null {
  if (!node || !bodyRoot.contains(node)) {
    return null;
  }
  let current: Node | null = node.nodeType === Node.ELEMENT_NODE ? node : node.parentNode;
  while (current && current !== bodyRoot) {
    if (current instanceof HTMLElement) {
      if (current.hasAttribute("data-md-block")) {
        return current;
      }
      // A nested list inside a tight `li[data-md-block]` holds its own child
      // blocks and is excluded from the parent `li`'s quote text; never walk
      // out of `ul`/`ol` into an enclosing `li`.
      if (current.tagName === "UL" || current.tagName === "OL") {
        return null;
      }
    }
    current = current.parentNode;
  }
  return null;
}

/**
 * Resolve the single rendered block enclosing a non-empty DOM selection inside
 * `.markdown-document-body`. Selecting across two blocks, selecting whitespace
 * only, or selecting outside a quotable block returns `null`.
 */
export function resolveSelectedMarkdownBlock(
  bodyRoot: HTMLElement | null,
  selection: Selection | null,
  blocks: readonly MarkdownDocumentBlockDto[] | undefined
): { block: MarkdownDocumentBlockDto; element: HTMLElement } | null {
  if (!bodyRoot || !selection || selection.isCollapsed || selection.rangeCount === 0) {
    return null;
  }
  if (!blocks || blocks.length === 0) {
    return null;
  }
  if (!selection.toString().trim()) {
    return null;
  }
  const anchorBlock = closestQuotableBlock(selection.anchorNode, bodyRoot);
  const focusBlock = closestQuotableBlock(selection.focusNode, bodyRoot);
  if (!anchorBlock || anchorBlock !== focusBlock) {
    return null;
  }
  const range = selection.getRangeAt(0);
  if (typeof range.intersectsNode === "function") {
    for (const nested of anchorBlock.querySelectorAll("[data-md-block]")) {
      if (range.intersectsNode(nested)) {
        return null;
      }
    }
  }
  const rawIndex = anchorBlock.dataset.mdBlock;
  if (rawIndex === undefined) {
    return null;
  }
  const index = Number.parseInt(rawIndex, 10);
  if (!Number.isInteger(index)) {
    return null;
  }
  const block = blocks.find((candidate) => candidate.index === index);
  if (!block || !block.quote_text.trim()) {
    return null;
  }
  return { block, element: anchorBlock };
}
