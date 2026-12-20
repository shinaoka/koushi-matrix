import {
  Fragment,
  createElement,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode
} from "react";
import { Copy } from "lucide-react";
import katex from "katex";

import { t } from "../../i18n/messages";
import { openExternalHttpUrl } from "../../backend/linkMediaRuntime";
import { toExternalHttpUrl } from "../../domain/externalLinks";
import { parseMatrixPermalink, type MatrixPermalinkTarget } from "../../domain/matrixPermalink";
import type { TimelineItem, TimelineLinkRange } from "../../domain/coreEvents";
import type { TextRange, TimelineMediaDownloadState, UserProfile } from "../../domain/types";
import type { TimelineRowActionHandlers } from "./TimelineItemRow";
import { CustomEmojiImage, displayMediaToEmojiThumbnail } from "../CustomEmojiImage";

/**
 * #2605: Display-demand ownership context for custom emoji rendered inside a
 * formatted body or formatted quote. When provided, every `<img data-mx-emoticon>`
 * renders in passive mode from its exact occurrence slot (`body:<n>` or
 * `quote:emoji:<n>`).
 */
export interface FormattedEmojiDisplayOptions {
  prefix: "body:" | "quote:emoji:";
  granted: Record<string, TimelineMediaDownloadState> | undefined;
  active: boolean;
}

interface InternalEmojiDisplayContext extends FormattedEmojiDisplayOptions {
  occurrenceIndex: { current: number };
}

export interface FormattedCustomEmojiOccurrence {
  index: number;
  mxcUri: string;
  visible: boolean;
}

/**
 * Extract `<img data-mx-emoticon src="mxc://...">` occurrences in document
 * pre-order matching Rust's `custom_emoji_sources`. Occurrences inside an
 * unrevealed `<span data-mx-spoiler>` still advance `index` so later visible
 * emoji keep canonical Rust indices, while `visible` is `false` so zero demand
 * is emitted until the spoiler is revealed (#2605 AC5).
 */
export function extractFormattedCustomEmojiOccurrences(
  html: string,
  revealedSpoilers?: ReadonlySet<string>,
  keyPrefix = ""
): FormattedCustomEmojiOccurrence[] {
  if (!html || !/data-mx-emoticon/i.test(html)) {
    return [];
  }
  const nodes = parseFormattedHtml(html);
  const out: FormattedCustomEmojiOccurrence[] = [];
  let occurrence = 0;

  function walk(
    list: FormattedNode[],
    prefix: string,
    parentTagName: string | null,
    hiddenBySpoiler: boolean
  ): void {
    const rendered =
      parentTagName === "ul" || parentTagName === "ol"
        ? list.filter((node) => node.kind !== "text" || node.value.trim().length > 0)
        : list;
    rendered.forEach((node, index) => {
      if (node.kind === "text") return;
      const key = prefix ? `${prefix}.${index}` : `${index}`;
      if (node.tagName === "img") {
        const src = node.attrs.src?.trim() ?? "";
        if (node.attrs["data-mx-emoticon"] !== undefined && src.startsWith("mxc://")) {
          out.push({
            index: occurrence,
            mxcUri: src,
            visible: !hiddenBySpoiler
          });
          occurrence += 1;
        }
        return;
      }
      const isHiddenSpoiler =
        node.tagName === "span" &&
        node.attrs["data-mx-spoiler"] !== undefined &&
        !revealedSpoilers?.has(`formatted:${key}`);
      walk(node.children, key, node.tagName, hiddenBySpoiler || isHiddenSpoiler);
    });
  }

  walk(nodes, keyPrefix, null, false);
  return out;
}

type TimelineMentionToken =
  | { token: string; userId: string }
  | { token: string; room: true };

/**
 * Issue #874/#1123: a mention pill is a property of the message, not of the
 * viewer's loaded profiles. Only ids the event's `m.mentions` named, and the
 * room-wide flag it set, are pill candidates.
 */
const NO_MENTIONED_USER_IDS: ReadonlySet<string> = new Set<string>();

export type TimelineMentionFacts = {
  userIds: ReadonlySet<string>;
  room: boolean;
};

const NO_MENTIONS: TimelineMentionFacts = { userIds: NO_MENTIONED_USER_IDS, room: false };

/** Opens a Matrix entity a rendered message links to. */
export type OpenMatrixTargetHandler = (target: MatrixPermalinkTarget) => void;

/**
 * Decide what activating a rendered message link does.
 *
 * A `matrix.to` URL names a room or user this client already owns, so it is
 * navigation rather than a web link: handing it to the browser would bounce the
 * user out of the app to reach something the app can open directly. Every other
 * URL stays an ordinary external link. Both message renderers route through
 * here so plain-text and formatted links cannot drift apart.
 */
function activateTimelineLink(
  href: string,
  onOpenMatrixTarget: OpenMatrixTargetHandler | undefined
): void {
  const target = onOpenMatrixTarget ? parseMatrixPermalink(href) : null;
  if (target && onOpenMatrixTarget) {
    onOpenMatrixTarget(target);
    return;
  }
  void openExternalHttpUrl(href);
}

export function renderTimelineMessageText(
  text: string,
  highlightRanges: TextRange[] = [],
  profileUsers: Record<string, UserProfile> = {},
  baseOffset = 0,
  mentions: TimelineMentionFacts = NO_MENTIONS
) {
  const mentionTokens = timelineMentionTokens(profileUsers, mentions);
  let offset = baseOffset;
  return text.split("\n").map((line, index) => {
    const lineOffset = offset;
    offset += line.length + 1;
    return (
      <span key={`${line}:${index}`}>
        {index > 0 ? <br /> : null}
        {renderTimelineMessageLine(line, highlightRanges, mentionTokens, lineOffset)}
      </span>
    );
  });
}

function renderTimelineMessageTextWithSpoilers(
  text: string,
  spoilerSpans: TimelineItem["spoiler_spans"] | undefined,
  highlightRanges: TextRange[],
  profileUsers: Record<string, UserProfile>,
  spoilerState: SpoilerRevealState,
  mentions: TimelineMentionFacts
): ReactNode {
  const spans = normalizeSpoilerSpans(spoilerSpans, text.length);
  if (spans.length === 0) {
    return renderTimelineMessageText(text, highlightRanges, profileUsers, 0, mentions);
  }

  const nodes: ReactNode[] = [];
  let cursor = 0;
  for (const [index, span] of spans.entries()) {
    if (span.start_utf16 > cursor) {
      const visibleText = text.slice(cursor, span.start_utf16);
      nodes.push(
        <Fragment key={`text:${cursor}`}>
          {renderTimelineMessageText(
            visibleText,
            highlightRanges,
            profileUsers,
            cursor,
            mentions
          )}
        </Fragment>
      );
    }

    const spoilerText = text.slice(span.start_utf16, span.end_utf16);
    nodes.push(
      renderSpoiler(
        `plain:${span.start_utf16}:${span.end_utf16}:${index}`,
        renderTimelineMessageText(
          spoilerText,
          highlightRanges,
          profileUsers,
          span.start_utf16,
          mentions
        ),
        span.reason,
        spoilerState
      )
    );
    cursor = span.end_utf16;
  }

  if (cursor < text.length) {
    nodes.push(
      <Fragment key={`text:${cursor}`}>
        {renderTimelineMessageText(
          text.slice(cursor),
          highlightRanges,
          profileUsers,
          cursor,
          mentions
        )}
      </Fragment>
    );
  }
  return nodes;
}

export function renderPlainTextBody(
  text: string,
  linkRanges: TimelineLinkRange[],
  spoilerSpans: TimelineItem["spoiler_spans"] | undefined,
  highlightRanges: TextRange[],
  profileUsers: Record<string, UserProfile>,
  spoilerState: SpoilerRevealState,
  onOpenMatrixTarget: OpenMatrixTargetHandler | undefined,
  mentions: TimelineMentionFacts = NO_MENTIONS
): ReactNode {
  if (linkRanges.length === 0) {
    return renderTimelineMessageTextWithSpoilers(
      text,
      spoilerSpans,
      highlightRanges,
      profileUsers,
      spoilerState,
      mentions
    );
  }
  const spans = normalizeSpoilerSpans(spoilerSpans, text.length);
  const sortedLinks = [...linkRanges].sort(
    (left, right) => left.start_utf16 - right.start_utf16
  );

  const nodes: ReactNode[] = [];
  let cursor = 0;
  for (const [index, span] of spans.entries()) {
    if (span.start_utf16 > cursor) {
      nodes.push(
        <Fragment key={`text:${cursor}`}>
          {renderPlainTextSegment(
            text,
            cursor,
            span.start_utf16,
            sortedLinks,
            highlightRanges,
            profileUsers,
            onOpenMatrixTarget,
            mentions
          )}
        </Fragment>
      );
    }

    const spoilerText = renderPlainTextSegment(
      text,
      span.start_utf16,
      span.end_utf16,
      sortedLinks,
      highlightRanges,
      profileUsers,
      onOpenMatrixTarget,
      mentions
    );
    nodes.push(
      renderSpoiler(
        `plain:${span.start_utf16}:${span.end_utf16}:${index}`,
        spoilerText,
        span.reason,
        spoilerState
      )
    );
    cursor = span.end_utf16;
  }

  if (cursor < text.length) {
    nodes.push(
      <Fragment key={`text:${cursor}`}>
        {renderPlainTextSegment(
          text,
          cursor,
          text.length,
          sortedLinks,
          highlightRanges,
          profileUsers,
          onOpenMatrixTarget,
          mentions
        )}
      </Fragment>
    );
  }
  return nodes;
}

function renderPlainTextSegment(
  text: string,
  segStart: number,
  segEnd: number,
  sortedLinks: TimelineLinkRange[],
  highlightRanges: TextRange[],
  profileUsers: Record<string, UserProfile>,
  onOpenMatrixTarget: OpenMatrixTargetHandler | undefined,
  mentions: TimelineMentionFacts
): ReactNode {
  const nodes: ReactNode[] = [];
  let cursor = segStart;
  for (const range of sortedLinks) {
    if (range.end_utf16 <= cursor || range.start_utf16 >= segEnd) {
      continue;
    }
    const linkStart = Math.max(cursor, range.start_utf16);
    if (linkStart > cursor) {
      nodes.push(
        <Fragment key={`text:${cursor}`}>
          {renderTimelineMessageText(
            text.slice(cursor, linkStart),
            highlightRanges,
            profileUsers,
            cursor,
            mentions
          )}
        </Fragment>
      );
    }
    const linkEnd = Math.min(segEnd, range.end_utf16);
    const href = toExternalHttpUrl(range.url);
    const linkContent = renderTimelineMessageText(
      text.slice(linkStart, linkEnd),
      highlightRanges,
      profileUsers,
      linkStart,
      mentions
    );
    nodes.push(
      href ? (
        <a
          key={`link:${range.start_utf16}`}
          href={href}
          rel="noopener noreferrer"
          target="_blank"
          onClick={(event) => {
            event.preventDefault();
            activateTimelineLink(href, onOpenMatrixTarget);
          }}
        >
          {linkContent}
        </a>
      ) : (
        <Fragment key={`link:${range.start_utf16}`}>{linkContent}</Fragment>
      )
    );
    cursor = linkEnd;
  }

  if (cursor < segEnd) {
    nodes.push(
      <Fragment key={`text:${cursor}`}>
        {renderTimelineMessageText(
          text.slice(cursor, segEnd),
          highlightRanges,
          profileUsers,
          cursor,
          mentions
        )}
      </Fragment>
    );
  }
  return nodes;
}

function normalizeSpoilerSpans(
  spoilerSpans: TimelineItem["spoiler_spans"] | undefined,
  textLength: number
) {
  let cursor = 0;
  return [...(spoilerSpans ?? [])]
    .sort((a, b) => a.start_utf16 - b.start_utf16 || a.end_utf16 - b.end_utf16)
    .flatMap((span) => {
      const start = Math.max(cursor, Math.min(span.start_utf16, textLength));
      const end = Math.max(start, Math.min(span.end_utf16, textLength));
      cursor = end;
      return start < end ? [{ ...span, start_utf16: start, end_utf16: end }] : [];
    });
}

function renderTimelineMessageLine(
  line: string,
  highlightRanges: TextRange[],
  mentionTokens: TimelineMentionToken[],
  baseOffset: number
): ReactNode {
  if (mentionTokens.length === 0) {
    return renderRustHighlights(line, highlightRanges, baseOffset);
  }

  const nodes: ReactNode[] = [];
  let cursor = 0;
  while (cursor < line.length) {
    const next = findNextMentionToken(line, cursor, mentionTokens);
    if (!next) {
      nodes.push(
        <Fragment key={`text:${cursor}`}>
          {renderRustHighlights(line.slice(cursor), highlightRanges, baseOffset + cursor)}
        </Fragment>
      );
      break;
    }
    if (next.start > cursor) {
      nodes.push(
        <Fragment key={`text:${cursor}`}>
          {renderRustHighlights(
            line.slice(cursor, next.start),
            highlightRanges,
            baseOffset + cursor
          )}
        </Fragment>
      );
    }
    const token = line.slice(next.start, next.end);
    nodes.push(
      mentionPill(
        next.token,
        renderRustHighlights(token, highlightRanges, baseOffset + next.start),
        `${next.token.token}:${next.start}`
      )
    );
    cursor = next.end;
  }

  return nodes.length > 0
    ? nodes
    : renderRustHighlights(line, highlightRanges, baseOffset);
}

/**
 * The mention pill shared by the plain and formatted renderers. A user mention
 * carries the id the event named (#874); a room mention carries the room-wide
 * flag instead (#1123), so the two are distinguishable in the DOM.
 */
function mentionPill(
  token: TimelineMentionToken,
  content: ReactNode,
  key: string
): ReactNode {
  const attrs =
    "room" in token
      ? { "data-mention-room": "true" }
      : { "data-mention-user-id": token.userId };
  return (
    <span className="message-mention-pill" {...attrs} dir="auto" key={key}>
      {content}
    </span>
  );
}

function renderRustHighlights(
  text: string,
  ranges: TextRange[],
  baseOffset: number
): ReactNode {
  const endOffset = baseOffset + text.length;
  const relevant = ranges
    .filter((range) => range.end_utf16 > baseOffset && range.start_utf16 < endOffset)
    .map((range) => ({
      start: Math.max(0, range.start_utf16 - baseOffset),
      end: Math.min(text.length, range.end_utf16 - baseOffset)
    }))
    .filter((range) => range.start < range.end)
    .sort((left, right) => left.start - right.start || left.end - right.end);
  if (relevant.length === 0) return text;

  const nodes: ReactNode[] = [];
  let cursor = 0;
  for (const [index, range] of relevant.entries()) {
    const start = Math.max(cursor, range.start);
    if (start >= range.end) continue;
    if (start > cursor) nodes.push(text.slice(cursor, start));
    nodes.push(<mark key={`${baseOffset + start}:${index}`}>{text.slice(start, range.end)}</mark>);
    cursor = range.end;
  }
  if (cursor < text.length) nodes.push(text.slice(cursor));
  return nodes;
}

type FormattedNode =
  | { kind: "text"; value: string }
  | {
      kind: "element";
      tagName: string;
      attrs: Record<string, string>;
      children: FormattedNode[];
    };

/** The visible text of a parsed node, for presentational decisions (#1328). */
function formattedNodeText(node: FormattedNode): string {
  return node.kind === "text" ? node.value : node.children.map(formattedNodeText).join("");
}

const FORMATTED_TAGS = new Set([
  "a",
  "b",
  "blockquote",
  "br",
  "code",
  "del",
  "div",
  "em",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "i",
  "img",
  "li",
  "ol",
  "p",
  "pre",
  "s",
  "span",
  "strong",
  "ul"
]);

const VOID_FORMATTED_TAGS = new Set(["br", "img"]);

/**
 * #1123: only the plain-text renderer draws the room pill. Mention markup inside
 * a formatted body is recognized exactly as it was before this change — user
 * mentions through their `matrix.to` anchors and nothing else — so a room token
 * in a text node is not pilled there. Pilling text nodes would also have to
 * resolve boundaries across sibling elements (`x<strong>@room</strong>y`) and
 * would otherwise pill `@room` inside inline code and link labels.
 */
export function renderFormattedBody(
  formatted: NonNullable<TimelineItem["formatted"]>,
  linkRanges: TimelineLinkRange[],
  codeBlockWrap: boolean,
  onCopyText: TimelineRowActionHandlers["onCopyText"],
  highlightRanges: TextRange[],
  spoilerState: SpoilerRevealState,
  onOpenMatrixTarget: OpenMatrixTargetHandler | undefined,
  mentions: TimelineMentionFacts = NO_MENTIONS,
  keyPrefix = "",
  trimLeadingWhitespace = false,
  emojiDisplay?: FormattedEmojiDisplayOptions
): ReactNode {
  const parsed = parseFormattedHtml(formatted.html);
  if (trimLeadingWhitespace) {
    trimLeadingFormattedWhitespace(parsed);
  }
  const nodes = markMentionAnchors(
    linkRanges.length > 0
      ? linkifyFormattedNodes(parsed, linkRanges, formatted.plain_text)
      : parsed,
    mentions
  );
  const codeBlockIndexRef = { current: 0 };
  const textOffsetRef = { current: 0 };
  const projectedHighlightRanges = formattedTextOffsetsProject(nodes, formatted.plain_text)
    ? highlightRanges
    : [];
  const emojiContext: InternalEmojiDisplayContext | undefined = emojiDisplay
    ? { ...emojiDisplay, occurrenceIndex: { current: 0 } }
    : undefined;
  return renderFormattedNodes(
    nodes,
    formatted,
    codeBlockWrap,
    codeBlockIndexRef,
    onCopyText,
    projectedHighlightRanges,
    textOffsetRef,
    spoilerState,
    onOpenMatrixTarget,
    keyPrefix,
    null,
    MESSAGE_DIALECT,
    emojiContext
  );
}

/** Drop leading whitespace before the first visible content of an emote body. */
function trimLeadingFormattedWhitespace(nodes: FormattedNode[]): boolean {
  for (const node of nodes) {
    if (node.kind === "text") {
      node.value = node.value.replace(/^\s+/, "");
      if (node.value.length > 0) {
        return true;
      }
      continue;
    }
    if (node.children.length === 0) {
      if (VOID_FORMATTED_TAGS.has(node.tagName)) {
        return true;
      }
      continue;
    }
    if (trimLeadingFormattedWhitespace(node.children)) {
      return true;
    }
  }
  return false;
}

function formattedTextOffsetsProject(nodes: FormattedNode[], plainText: string): boolean {
  const cursor = { current: 0 };
  const visit = (candidates: FormattedNode[], parentTagName: string | null): boolean => {
    const rendered =
      parentTagName === "ul" || parentTagName === "ol"
        ? candidates.filter((node) => node.kind !== "text" || node.value.trim().length > 0)
        : candidates;
    for (const node of rendered) {
      if (node.kind === "text") {
        const projectedOffset = plainText.indexOf(node.value, cursor.current);
        if (projectedOffset < 0) return false;
        cursor.current = projectedOffset + node.value.length;
      } else if (!visit(node.children, node.tagName)) {
        return false;
      }
    }
    return true;
  };
  return visit(nodes, null);
}

/**
 * Issue #874: tag the `<a>` anchors whose `matrix.to` target is a user this
 * message's `m.mentions` named. The anchor renderer then draws the pill the
 * composer uses, instead of a generic link indistinguishable from a web URL.
 */
function markMentionAnchors(
  nodes: FormattedNode[],
  mentions: TimelineMentionFacts
): FormattedNode[] {
  if (mentions.userIds.size === 0) {
    return nodes;
  }
  const visit = (candidates: FormattedNode[]): FormattedNode[] =>
    candidates.map((node) => {
      if (node.kind !== "element") {
        return node;
      }
      const children = visit(node.children);
      const target = node.tagName === "a" ? matrixPermalinkUser(node.attrs.href ?? "") : null;
      if (!target || !mentions.userIds.has(target)) {
        return children === node.children ? node : { ...node, children };
      }
      return {
        ...node,
        attrs: { ...node.attrs, "data-mention-user-id": target },
        children
      };
    });
  return visit(nodes);
}

function matrixPermalinkUser(href: string): string | null {
  const target = parseMatrixPermalink(href);
  return target?.kind === "user" ? target.userId : null;
}

function parseFormattedHtml(
  html: string,
  dialect: FormattedDialect = MESSAGE_DIALECT
): FormattedNode[] {
  const root: Extract<FormattedNode, { kind: "element" }> = {
    kind: "element",
    tagName: "fragment",
    attrs: {},
    children: []
  };
  const stack: Array<Extract<FormattedNode, { kind: "element" }>> = [root];
  // Rust owns Matrix HTML safety and emits normalized sanitized HTML. This
  // tokenizer is only a renderer adapter for that DTO, not a sanitizer.
  const tokenPattern = /<!--[\s\S]*?-->|<\/?[^>]+>|[^<]+/g;
  for (const match of html.matchAll(tokenPattern)) {
    const token = match[0];
    if (token.startsWith("<!--")) {
      continue;
    }
    if (token.startsWith("</")) {
      const closeName = token.slice(2, -1).trim().toLowerCase();
      if (!closeName) {
        continue;
      }
      for (let index = stack.length - 1; index >= 0; index -= 1) {
        if (stack[index].tagName === closeName) {
          stack.length = index;
          break;
        }
      }
      continue;
    }
    if (token.startsWith("<")) {
      const parsed = parseFormattedStartTag(token, dialect);
      if (!parsed) {
        continue;
      }
      const node: FormattedNode = {
        kind: "element",
        tagName: parsed.tagName,
        attrs: parsed.attrs,
        children: []
      };
      stack[stack.length - 1].children.push(node);
      if (!parsed.selfClosing && !VOID_FORMATTED_TAGS.has(parsed.tagName)) {
        stack.push(node);
      }
      continue;
    }
    stack[stack.length - 1].children.push({ kind: "text", value: decodeHtmlEntities(token) });
  }
  return root.children;
}

/**
 * Elements whose text must never gain a projected anchor: an authored or
 * mention `<a>` is already a link (nesting anchors is invalid), and code is
 * shown verbatim, as Element does. Their text still advances the projection.
 */
const UNLINKIFIED_FORMATTED_TAGS = new Set(["a", "code", "pre"]);

/**
 * Issue #1542: wrap Rust-projected URL ranges in anchors in the text nodes
 * outside existing links and code. Rust computes `link_ranges` on
 * `formatted.plain_text`, so each text node is located in that text by
 * forward search (as `formattedTextOffsetsProject` does) instead of assuming
 * the node lengths sum to its offsets, and a range is applied only when the
 * text it covers is exactly its URL; any misalignment drops the link rather
 * than drawing it in the wrong place.
 */
function linkifyFormattedNodes(
  nodes: FormattedNode[],
  linkRanges: TimelineLinkRange[],
  plainText: string
): FormattedNode[] {
  const sortedRanges = [...linkRanges].sort((left, right) => {
    if (left.start_utf16 !== right.start_utf16) {
      return left.start_utf16 - right.start_utf16;
    }
    return left.end_utf16 - right.end_utf16;
  });
  const cursor = { utf16: 0 };
  return linkifyFormattedNodeList(nodes, sortedRanges, plainText, cursor, true);
}

function linkifyFormattedNodeList(
  nodes: FormattedNode[],
  linkRanges: TimelineLinkRange[],
  plainText: string,
  cursor: { utf16: number },
  linkable: boolean
): FormattedNode[] {
  return nodes.flatMap((node) =>
    linkifyFormattedNode(node, linkRanges, plainText, cursor, linkable)
  );
}

function linkifyFormattedNode(
  node: FormattedNode,
  linkRanges: TimelineLinkRange[],
  plainText: string,
  cursor: { utf16: number },
  linkable: boolean
): FormattedNode[] {
  if (node.kind === "text") {
    // Whitespace-only nodes (list indentation, inter-block newlines) hold no
    // URL and may be absent from the plain text, so they do not move the
    // projection.
    if (node.value.trim().length === 0) {
      return [node];
    }
    const textStart = plainText.indexOf(node.value, cursor.utf16);
    if (textStart < 0) {
      return [node];
    }
    cursor.utf16 = textStart + node.value.length;
    return linkable
      ? linkifyFormattedTextNode(node.value, textStart, linkRanges, plainText)
      : [node];
  }

  return [
    {
      ...node,
      children: linkifyFormattedNodeList(
        node.children,
        linkRanges,
        plainText,
        cursor,
        linkable && !UNLINKIFIED_FORMATTED_TAGS.has(node.tagName)
      )
    }
  ];
}

function linkifyFormattedTextNode(
  value: string,
  textStartUtf16: number,
  linkRanges: TimelineLinkRange[],
  plainText: string
): FormattedNode[] {
  const textEndUtf16 = textStartUtf16 + value.length;
  const rangesInText = linkRanges.filter(
    (range) =>
      range.start_utf16 >= textStartUtf16 &&
      range.end_utf16 <= textEndUtf16 &&
      range.start_utf16 < range.end_utf16 &&
      plainText.slice(range.start_utf16, range.end_utf16) === range.url
  );
  if (rangesInText.length === 0) {
    return [{ kind: "text", value }];
  }

  const nodes: FormattedNode[] = [];
  let cursor = 0;
  for (const range of rangesInText) {
    const start = range.start_utf16 - textStartUtf16;
    const end = range.end_utf16 - textStartUtf16;
    if (start < cursor) {
      continue;
    }
    if (start > cursor) {
      nodes.push({ kind: "text", value: value.slice(cursor, start) });
    }
    nodes.push({
      kind: "element",
      tagName: "a",
      attrs: { href: range.url },
      children: [{ kind: "text", value: value.slice(start, end) }]
    });
    cursor = end;
  }
  if (cursor < value.length) {
    nodes.push({ kind: "text", value: value.slice(cursor) });
  }
  return nodes;
}

function parseFormattedStartTag(
  token: string,
  dialect: FormattedDialect
): { tagName: string; attrs: Record<string, string>; selfClosing: boolean } | null {
  const inner = token.slice(1, -1).trim();
  const selfClosing = inner.endsWith("/");
  const withoutSlash = selfClosing ? inner.slice(0, -1).trim() : inner;
  const tagMatch = withoutSlash.match(/^([a-z0-9-]+)/i);
  if (!tagMatch) {
    return null;
  }
  const tagName = tagMatch[1].toLowerCase();
  const attrs: Record<string, string> = {};
  if (dialect.tags.has(tagName)) {
    const attrPattern = /([^\s=/>]+)(?:\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
    for (const match of withoutSlash.slice(tagMatch[0].length).matchAll(attrPattern)) {
      const name = match[1].toLowerCase();
      const value = decodeHtmlEntities(match[3] ?? match[4] ?? match[5] ?? "");
      attrs[name] = value;
    }
  }
  return { tagName, attrs, selfClosing };
}

function renderFormattedNodes(
  nodes: FormattedNode[],
  formatted: NonNullable<TimelineItem["formatted"]>,
  codeBlockWrap: boolean,
  codeBlockIndexRef: { current: number },
  onCopyText: TimelineRowActionHandlers["onCopyText"],
  highlightRanges: TextRange[],
  textOffsetRef: { current: number },
  spoilerState: SpoilerRevealState,
  onOpenMatrixTarget: OpenMatrixTargetHandler | undefined,
  keyPrefix = "",
  parentTagName: string | null = null,
  dialect: FormattedDialect = MESSAGE_DIALECT,
  emojiContext?: InternalEmojiDisplayContext
): ReactNode {
  const renderedNodes =
    parentTagName === "ul" || parentTagName === "ol"
      ? nodes.filter((node) => node.kind !== "text" || node.value.trim().length > 0)
      : nodes;
  return renderedNodes.map((node, index) =>
    renderFormattedNode(
      node,
      keyPrefix ? `${keyPrefix}.${index}` : `${index}`,
      formatted,
      codeBlockWrap,
      codeBlockIndexRef,
      onCopyText,
      highlightRanges,
      textOffsetRef,
      spoilerState,
      onOpenMatrixTarget,
      dialect,
      emojiContext
    )
  );
}

function renderFormattedNode(
  node: FormattedNode,
  key: string,
  formatted: NonNullable<TimelineItem["formatted"]>,
  codeBlockWrap: boolean,
  codeBlockIndexRef: { current: number },
  onCopyText: TimelineRowActionHandlers["onCopyText"],
  highlightRanges: TextRange[],
  textOffsetRef: { current: number },
  spoilerState: SpoilerRevealState,
  onOpenMatrixTarget: OpenMatrixTargetHandler | undefined,
  dialect: FormattedDialect,
  emojiContext?: InternalEmojiDisplayContext
): ReactNode {
  if (node.kind === "text") {
    const projectedOffset = formatted.plain_text.indexOf(node.value, textOffsetRef.current);
    const baseOffset = projectedOffset >= 0 ? projectedOffset : textOffsetRef.current;
    textOffsetRef.current = baseOffset + node.value.length;
    return (
      <Fragment key={key}>{renderRustHighlights(node.value, highlightRanges, baseOffset)}</Fragment>
    );
  }
  const children = renderFormattedNodes(
    node.children,
    formatted,
    codeBlockWrap,
    codeBlockIndexRef,
    onCopyText,
    highlightRanges,
    textOffsetRef,
    spoilerState,
    onOpenMatrixTarget,
    key,
    node.tagName,
    dialect,
    emojiContext
  );
  const renderer = dialect.renderers[node.tagName];
  if (!renderer) {
    return <Fragment key={key}>{children}</Fragment>;
  }
  return renderer(
    node,
    key,
    children,
    formatted,
    codeBlockWrap,
    codeBlockIndexRef,
    onCopyText,
    spoilerState,
    onOpenMatrixTarget,
    emojiContext
  );
}

export type SpoilerRevealState = {
  revealed: ReadonlySet<string>;
  reveal: (spoilerKey: string) => void;
};

const NO_REVEALED_SPOILERS: ReadonlySet<string> = new Set();

/** Store the content scope in state only while spoilers are revealed. An edit
 * with nothing revealed needs neither a state reset nor a second render. */
export function useSpoilerReveal(scope?: string): SpoilerRevealState {
  const [state, setState] = useState<{
    scope: string | undefined;
    keys: ReadonlySet<string>;
  } | null>(null);
  if (state && state.scope !== scope) setState(null);
  const revealed = state && state.scope === scope ? state.keys : NO_REVEALED_SPOILERS;
  const reveal = useCallback((spoilerKey: string) => {
    setState((current) => {
      const keys = current && current.scope === scope ? current.keys : NO_REVEALED_SPOILERS;
      if (keys.has(spoilerKey)) return current;
      return { scope, keys: new Set(keys).add(spoilerKey) };
    });
  }, [scope]);
  return useMemo(() => ({ revealed, reveal }), [revealed, reveal]);
}

/**
 * The body-rendering facts a message carries, whether it is a timeline item or
 * a composer draft previewed as the message it will become (#2341).
 */
export type MessageBodyFacts = Pick<
  TimelineItem,
  | "formatted"
  | "link_ranges"
  | "spoiler_spans"
  | "message_kind"
  | "mentioned_user_ids"
  | "mentions_room"
>;

/** Attributes of the element that holds a message body. */
export function messageBodyAttributes(facts: MessageBodyFacts, codeBlockWrap: boolean) {
  const kind = facts.message_kind ?? "text";
  return {
    className: [
      "message-body",
      facts.formatted ? "message-formatted-body" : null,
      kind === "emote" ? "message-emote" : null,
      kind === "notice" ? "message-notice" : null
    ]
      .filter(Boolean)
      .join(" "),
    dir: "auto" as const,
    "data-code-block-wrap": facts.formatted && codeBlockWrap ? ("true" as const) : undefined
  };
}

/** The `* sender ` lead of an emote; without a known sender, the bare marker. */
export function renderEmotePrefix(senderLabel: string | null): ReactNode {
  return (
    <span className="message-emote-prefix" dir="auto">
      {"* "}
      {senderLabel !== null ? (
        <>
          <span className="message-emote-sender">{senderLabel}</span>{" "}
        </>
      ) : null}
    </span>
  );
}

function trimLeadingEmotePlainBody<T extends { start_utf16: number; end_utf16: number }>(
  ranges: T[] | undefined,
  removed: number
): T[] | undefined {
  return ranges?.flatMap((range) => {
    if (range.end_utf16 <= removed) {
      return [];
    }
    return [
      {
        ...range,
        start_utf16: Math.max(0, range.start_utf16 - removed),
        end_utf16: range.end_utf16 - removed
      } as T
    ];
  });
}

/**
 * A message's body: the formatted HTML when it has one, the plain text
 * otherwise. #874/#1123: the message's own `m.mentions` decides which text may
 * render as a pill, the user ids it named and whether it flagged the room.
 */
export function renderMessageBody(
  facts: MessageBodyFacts,
  plainText: string,
  options: {
    codeBlockWrap: boolean;
    onCopyText: TimelineRowActionHandlers["onCopyText"];
    spoilerState: SpoilerRevealState;
    highlightRanges?: TextRange[];
    profileUsers?: Record<string, UserProfile>;
    onOpenMatrixTarget?: OpenMatrixTargetHandler;
    emojiDisplay?: FormattedEmojiDisplayOptions;
  }
): ReactNode {
  const mentions = {
    userIds: new Set(facts.mentioned_user_ids ?? []),
    room: facts.mentions_room === true
  };
  const highlightRanges = options.highlightRanges ?? [];
  const isEmote = (facts.message_kind ?? "text") === "emote";
  if (facts.formatted) {
    return renderFormattedBody(
      facts.formatted,
      facts.link_ranges ?? [],
      options.codeBlockWrap,
      options.onCopyText,
      highlightRanges,
      options.spoilerState,
      options.onOpenMatrixTarget,
      mentions,
      "",
      isEmote,
      options.emojiDisplay
    );
  }
  const body = isEmote ? plainText.replace(/^\s+/, "") : plainText;
  const removed = plainText.length - body.length;
  return renderPlainTextBody(
    body,
    removed > 0 ? (trimLeadingEmotePlainBody(facts.link_ranges, removed) ?? []) : (facts.link_ranges ?? []),
    removed > 0 ? trimLeadingEmotePlainBody(facts.spoiler_spans, removed) : facts.spoiler_spans,
    removed > 0 ? (trimLeadingEmotePlainBody(highlightRanges, removed) ?? []) : highlightRanges,
    options.profileUsers ?? {},
    options.spoilerState,
    options.onOpenMatrixTarget,
    mentions
  );
}

function renderSpoiler(
  key: string,
  children: ReactNode,
  reason: string | null | undefined,
  spoilerState: SpoilerRevealState
): ReactNode {
  const isRevealed = spoilerState.revealed.has(key);
  const normalizedReason = reason?.trim() || null;
  return (
    <button
      key={key}
      className="message-spoiler"
      type="button"
      data-revealed={isRevealed ? "true" : "false"}
      data-spoiler-reason={normalizedReason ?? undefined}
      aria-label={t("timeline.revealSpoiler")}
      onClick={(event) => {
        if (!isRevealed) {
          // #2589: hidden reveals only; once revealed, an enclosing link activates.
          event.preventDefault();
          event.stopPropagation();
        }
        spoilerState.reveal(key);
      }}
    >
      {isRevealed ? children : <span aria-hidden="true">{t("timeline.spoiler")}</span>}
    </button>
  );
}

const MAX_MATH_SOURCE_LENGTH = 1024;
const KATEX_OPTIONS = {
  strict: false,
  throwOnError: false,
  trust: false,
  maxExpand: 1000,
  maxSize: 20
} as const;

/// One rendered formula.
///
/// #1193: KaTeX's inline layout paints a couple of pixels outside its own box, so
/// an inline wrapper with `overflow-x: auto` collected miniature scrollbars on both
/// axes even for a formula that fits (the vertical axis computes to `auto` as soon
/// as the horizontal one does). A fitting formula now paints that overflow, and only
/// a formula that is genuinely wider than the message pane opts into `is-overwide`,
/// which owns the horizontal scroll container. The pane is measured after fonts load
/// and whenever it resizes, and the comparison is against the pane width rather than
/// the formula's own box.
function MessageMathFormula({
  latex,
  renderedHtml,
  displayMode,
  dataMdBlock,
  children
}: {
  latex: string | undefined;
  renderedHtml: string | null;
  displayMode: boolean;
  dataMdBlock?: string;
  children: ReactNode;
}): ReactNode {
  const elementRef = useRef<HTMLElement | null>(null);
  const [overwide, setOverwide] = useState(false);
  const Tag = displayMode ? "div" : "span";

  useEffect(() => {
    if (displayMode || !renderedHtml) {
      setOverwide(false);
      return;
    }
    const element = elementRef.current;
    const pane = element?.parentElement;
    if (!element || !pane) {
      return;
    }
    let cancelled = false;
    const measure = () => {
      if (cancelled) return;
      const rendered = element.querySelector<HTMLElement>(".katex");
      const available = pane.clientWidth;
      if (!rendered || available <= 0) {
        setOverwide(false);
        return;
      }
      setOverwide(rendered.scrollWidth > available);
    };
    measure();
    void document.fonts?.ready.then(measure).catch(() => undefined);
    const observer =
      typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(pane);
    return () => {
      cancelled = true;
      observer?.disconnect();
    };
  }, [displayMode, renderedHtml]);

  const className = `message-math${displayMode ? " is-block" : ""}${overwide ? " is-overwide" : ""}`;
  if (!renderedHtml) {
    return (
      <Tag
        className={className}
        data-md-block={dataMdBlock}
        ref={(node) => { elementRef.current = node; }}
      >
        {children}
      </Tag>
    );
  }
  return (
    <Tag
      className={className}
      ref={(node) => {
        elementRef.current = node;
      }}
      data-mx-maths={latex}
      data-md-block={dataMdBlock}
      dangerouslySetInnerHTML={{ __html: renderedHtml }}
    />
  );
}

function renderMathFormula(
  key: string,
  latex: string | undefined,
  children: ReactNode,
  displayMode: boolean,
  dataMdBlock?: string
): ReactNode {
  const source = latex?.trim() ?? "";
  if (!source || source.length > MAX_MATH_SOURCE_LENGTH) {
    return (
      <MessageMathFormula
        key={key}
        latex={latex}
        renderedHtml={null}
        displayMode={displayMode}
        dataMdBlock={dataMdBlock}
      >
        {children}
      </MessageMathFormula>
    );
  }
  let html: string;
  try {
    html = katex.renderToString(source, {
      displayMode,
      ...KATEX_OPTIONS
    });
  } catch {
    return (
      <MessageMathFormula
        key={key}
        latex={latex}
        renderedHtml={null}
        displayMode={displayMode}
        dataMdBlock={dataMdBlock}
      >
        {children}
      </MessageMathFormula>
    );
  }
  return (
    <MessageMathFormula
      key={key}
      latex={source}
      renderedHtml={html}
      displayMode={displayMode}
      dataMdBlock={dataMdBlock}
    >
      {children}
    </MessageMathFormula>
  );
}

type FormattedTagRenderer = (
  node: Extract<FormattedNode, { kind: "element" }>,
  key: string,
  children: ReactNode,
  formatted: NonNullable<TimelineItem["formatted"]>,
  codeBlockWrap: boolean,
  codeBlockIndexRef: { current: number },
  onCopyText: TimelineRowActionHandlers["onCopyText"],
  spoilerState: SpoilerRevealState,
  onOpenMatrixTarget?: OpenMatrixTargetHandler,
  emojiContext?: InternalEmojiDisplayContext
) => ReactNode;

const formattedTagRenderers: Record<string, FormattedTagRenderer> = {
  a(
    node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"],
    _spoilerState: SpoilerRevealState,
    onOpenMatrixTarget?: OpenMatrixTargetHandler
  ) {
    const href = toExternalHttpUrl(node.attrs.href?.trim());
    if (!href) {
      return <Fragment key={key}>{children}</Fragment>;
    }
    // Issue #874: a real mention reads as the composer's pill, not as a link
    // that looks like any other URL.
    const mentionUserId = node.attrs["data-mention-user-id"];
    // Issue #1328: Element writes the anchor text without `@` (`>Alice<`), while
    // the composer's chip and the plain-body pill both read `@Alice`. Prefix the
    // pill's own text so one mention looks the same everywhere; the event's HTML
    // and the copied plain text keep the sender's spelling, and a label that
    // already carries `@` is not doubled.
    const mentionPrefix =
      mentionUserId && !formattedNodeText(node).trimStart().startsWith("@") ? "@" : null;
    return (
      <a
        key={key}
        href={href}
        rel="noopener noreferrer"
        target="_blank"
        className={mentionUserId ? "message-mention-pill" : undefined}
        data-mention-user-id={mentionUserId}
        onClick={(event) => {
          event.preventDefault();
          activateTimelineLink(href, onOpenMatrixTarget);
        }}
      >
        {mentionPrefix}
        {children}
      </a>
    );
  },
  b(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <strong key={key}>{children}</strong>;
  },
  blockquote(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <blockquote key={key}>{children}</blockquote>;
  },
  br(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    _children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <br key={key} />;
  },
  code(
    node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    const className = node.attrs.class?.trim();
    return (
      <code key={key} className={className || undefined}>
        {children}
      </code>
    );
  },
  del(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <del key={key}>{children}</del>;
  },
  div(
    node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    const math = node.attrs["data-mx-maths"];
    if (math !== undefined) {
      return renderMathFormula(key, math, children, true);
    }
    return <div key={key}>{children}</div>;
  },
  em(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <em key={key}>{children}</em>;
  },
  img(
    node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    _children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"],
    _spoilerState: SpoilerRevealState,
    _onOpenMatrixTarget?: OpenMatrixTargetHandler,
    emojiContext?: InternalEmojiDisplayContext
  ) {
    // MSC2545 (#52): only Matrix custom emoji `<img data-mx-emoticon src="mxc://...">`
    // is rendered inline; arbitrary <img> tags stay omitted.
    const src = node.attrs.src?.trim() ?? "";
    if (node.attrs["data-mx-emoticon"] === undefined || !src.startsWith("mxc://")) {
      return null;
    }
    const alt = node.attrs.alt?.trim() || node.attrs.title?.trim() || ":emoji:";
    const title = node.attrs.title?.trim() || alt;
    if (emojiContext) {
      const idx = emojiContext.occurrenceIndex.current;
      emojiContext.occurrenceIndex.current += 1;
      const slotState = emojiContext.active
        ? emojiContext.granted?.[`${emojiContext.prefix}${idx}`]
        : undefined;
      return (
        <CustomEmojiImage
          key={key}
          mxcUri={src}
          alt={alt}
          title={title}
          className="custom-emoji-inline"
          passive
          thumbnailOverride={displayMediaToEmojiThumbnail(slotState)}
          dataMxEmoticon
        />
      );
    }
    return (
      <CustomEmojiImage
        key={key}
        mxcUri={src}
        alt={alt}
        title={title}
        className="custom-emoji-inline"
        dataMxEmoticon
      />
    );
  },
  h1(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <h1 key={key}>{children}</h1>;
  },
  h2(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <h2 key={key}>{children}</h2>;
  },
  h3(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <h3 key={key}>{children}</h3>;
  },
  h4(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <h4 key={key}>{children}</h4>;
  },
  h5(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <h5 key={key}>{children}</h5>;
  },
  h6(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <h6 key={key}>{children}</h6>;
  },
  i(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <em key={key}>{children}</em>;
  },
  li(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <li key={key}>{children}</li>;
  },
  ol(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <ol key={key}>{children}</ol>;
  },
  p(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <p key={key}>{children}</p>;
  },
  pre(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    _children: ReactNode,
    formatted: NonNullable<TimelineItem["formatted"]>,
    codeBlockWrap: boolean,
    codeBlockIndexRef: { current: number },
    onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    const codeBlock = formatted.code_blocks[codeBlockIndexRef.current];
    codeBlockIndexRef.current += 1;
    if (!codeBlock) {
      return <pre key={key} />;
    }
    const languageClass = codeBlock.language ? `language-${codeBlock.language}` : null;
    return (
      <div key={key} className="message-code-block">
        <div className="message-code-block-actions">
          <button
            className="message-code-block-copy"
            type="button"
            aria-label={t("timeline.copyCode")}
            onClick={() => onCopyText(codeBlock.body)}
          >
            <Copy size={13} aria-hidden="true" />
            <span>{t("timeline.copyCode")}</span>
          </button>
        </div>
        <pre className="message-code-block-pre" data-code-block-wrap={codeBlockWrap ? "true" : "false"}>
          <code className={languageClass || undefined}>{codeBlock.body}</code>
        </pre>
      </div>
    );
  },
  s(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <del key={key}>{children}</del>;
  },
  span(
    node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"],
    spoilerState: SpoilerRevealState
  ) {
    const className = node.attrs.class?.trim();
    const spoiler = node.attrs["data-mx-spoiler"];
    const math = node.attrs["data-mx-maths"];
    const color = node.attrs["data-mx-color"];
    if (math !== undefined) {
      return renderMathFormula(key, math, children, false);
    }
    if (spoiler !== undefined) {
      return renderSpoiler(`formatted:${key}`, children, spoiler, spoilerState);
    }
    return (
      <span
        key={key}
        className={className || undefined}
        data-mx-color={color || undefined}
        data-mx-spoiler={spoiler ?? undefined}
      >
        {children}
      </span>
    );
  },
  strong(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <strong key={key}>{children}</strong>;
  },
  ul(
    _node: Extract<FormattedNode, { kind: "element" }>,
    key: string,
    children: ReactNode,
    _formatted: NonNullable<TimelineItem["formatted"]>,
    _codeBlockWrap: boolean,
    _codeBlockIndexRef: { current: number },
    _onCopyText: TimelineRowActionHandlers["onCopyText"]
  ) {
    return <ul key={key}>{children}</ul>;
  }
} as const;

function decodeHtmlEntities(text: string): string {
  return text.replace(/&(#x?[0-9a-fA-F]+|[a-zA-Z]+);/g, (match, entity: string) => {
    if (entity.startsWith("#x") || entity.startsWith("#X")) {
      const codePoint = Number.parseInt(entity.slice(2), 16);
      return isValidHtmlCodePoint(codePoint) ? String.fromCodePoint(codePoint) : match;
    }
    if (entity.startsWith("#")) {
      const codePoint = Number.parseInt(entity.slice(1), 10);
      return isValidHtmlCodePoint(codePoint) ? String.fromCodePoint(codePoint) : match;
    }
    switch (entity) {
      case "amp":
        return "&";
      case "lt":
        return "<";
      case "gt":
        return ">";
      case "quot":
        return '"';
      case "apos":
      case "nbsp":
        return entity === "nbsp" ? " " : "'";
      default:
        return match;
    }
  });
}

function isValidHtmlCodePoint(codePoint: number): boolean {
  return Number.isInteger(codePoint) && codePoint >= 0 && codePoint <= 0x10ffff;
}

function findNextMentionToken(
  line: string,
  start: number,
  mentionTokens: TimelineMentionToken[]
): { start: number; end: number; token: TimelineMentionToken } | null {
  for (let index = start; index < line.length; index += 1) {
    for (const mention of mentionTokens) {
      const end = index + mention.token.length;
      if (
        line.startsWith(mention.token, index) &&
        hasMentionTokenBoundary(line, index, end)
      ) {
        return { start: index, end, token: mention };
      }
    }
  }
  return null;
}

function timelineMentionTokens(
  profileUsers: Record<string, UserProfile>,
  mentions: TimelineMentionFacts
): TimelineMentionToken[] {
  const tokens = new Map<string, string>();
  for (const profile of Object.values(profileUsers)) {
    if (!mentions.userIds.has(profile.user_id)) {
      continue;
    }
    const terms = profile.mention_search_terms.length
      ? profile.mention_search_terms
      : [profile.display_label, profile.user_id];
    for (const term of terms) {
      const normalized = term.trim();
      if (normalized) {
        tokens.set(normalized.startsWith("@") ? normalized : `@${normalized}`, profile.user_id);
      }
    }
  }
  const userTokens: TimelineMentionToken[] = Array.from(
    tokens,
    ([token, userId]) => ({ token, userId })
  ).filter((mention) => mention.token.length > 1);
  const roomTokens: TimelineMentionToken[] = mentions.room
    ? [{ token: "@room", room: true }]
    : [];
  return [...userTokens, ...roomTokens].sort(
    (a, b) => b.token.length - a.token.length || a.token.localeCompare(b.token)
  );
}

function hasMentionTokenBoundary(line: string, start: number, end: number): boolean {
  return isMentionStartBoundary(line[start - 1]) && isMentionEndBoundary(line[end]);
}

function isMentionStartBoundary(value: string | undefined): boolean {
  return value === undefined || /\s|[([{<]/u.test(value);
}

function isMentionEndBoundary(value: string | undefined): boolean {
  return value === undefined || /\s|[.,!?;:)\]}>]/u.test(value);
}

export async function writeClipboardText(value: string): Promise<void> {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(value);
    return;
  }
  if (typeof document === "undefined") {
    return;
  }
  const textarea = document.createElement("textarea");
  textarea.value = value;
  textarea.setAttribute("readonly", "");
  textarea.style.position = "fixed";
  textarea.style.insetInlineStart = "-9999px";
  document.body.appendChild(textarea);
  textarea.select();
  document.execCommand("copy");
  document.body.removeChild(textarea);
}

/**
 * Which tags the tokenizer reads attributes for and how each tag is drawn. The
 * message path uses `MESSAGE_DIALECT` and never changes; a rendered Markdown
 * document (#2097) uses `DOCUMENT_DIALECT`, which adds tables and heading ids.
 * Rust's sanitizer allows tables on the message path too, but only the document
 * view draws them: a message with a `<table>` keeps being flattened as before.
 */
type FormattedDialect = {
  tags: ReadonlySet<string>;
  renderers: Record<string, FormattedTagRenderer>;
};

const MESSAGE_DIALECT: FormattedDialect = {
  tags: FORMATTED_TAGS,
  renderers: formattedTagRenderers
};

const DOCUMENT_TABLE_TAGS = ["table", "thead", "tbody", "tr", "th", "td"] as const;
const DOCUMENT_HEADING_TAGS = ["h1", "h2", "h3", "h4", "h5", "h6"] as const;
const DOCUMENT_LEAF_BLOCK_TAGS = new Set<string>([
  ...DOCUMENT_HEADING_TAGS,
  "p",
  "pre",
  "th",
  "td"
]);
const DOCUMENT_INNER_BLOCK_TAGS = new Set<string>([
  ...DOCUMENT_HEADING_TAGS,
  "p",
  "pre",
  "blockquote",
  "table"
]);

function hasDocumentBlockDescendant(
  children: FormattedNode[],
  ignoreNestedLists: boolean
): boolean {
  for (const child of children) {
    if (child.kind !== "element") {
      continue;
    }
    if (ignoreNestedLists && (child.tagName === "ul" || child.tagName === "ol")) {
      continue;
    }
    if (
      DOCUMENT_INNER_BLOCK_TAGS.has(child.tagName) ||
      (!ignoreNestedLists && (child.tagName === "ul" || child.tagName === "ol")) ||
      (child.tagName === "div" && child.attrs["data-mx-maths"] !== undefined)
    ) {
      return true;
    }
    if (hasDocumentBlockDescendant(child.children, ignoreNestedLists)) {
      return true;
    }
  }
  return false;
}

/**
 * Assign `data-md-block` indices in the same pre-order Core's
 * `extract_markdown_document_blocks` uses (#2097), without touching the
 * message rendering path or the card preview.
 */
function annotateDocumentQuotableBlocks(nodes: FormattedNode[]): FormattedNode[] {
  let nextIndex = 0;
  const visit = (list: FormattedNode[]): FormattedNode[] =>
    list.map((node) => {
      if (node.kind !== "element") {
        return node;
      }
      if (DOCUMENT_LEAF_BLOCK_TAGS.has(node.tagName)) {
        const index = String(nextIndex++);
        return { ...node, attrs: { ...node.attrs, "data-md-block": index } };
      }
      if (node.tagName === "div" && node.attrs["data-mx-maths"] !== undefined) {
        const index = String(nextIndex++);
        return { ...node, attrs: { ...node.attrs, "data-md-block": index } };
      }
      if (node.tagName === "li") {
        if (!hasDocumentBlockDescendant(node.children, true)) {
          const index = String(nextIndex++);
          const children = node.children.map((child) =>
            child.kind === "element" && (child.tagName === "ul" || child.tagName === "ol")
              ? { ...child, children: visit(child.children) }
              : child
          );
          return { ...node, attrs: { ...node.attrs, "data-md-block": index }, children };
        }
        return { ...node, children: visit(node.children) };
      }
      if (node.tagName === "blockquote") {
        if (!hasDocumentBlockDescendant(node.children, false)) {
          const index = String(nextIndex++);
          return { ...node, attrs: { ...node.attrs, "data-md-block": index } };
        }
        return { ...node, children: visit(node.children) };
      }
      return { ...node, children: visit(node.children) };
    });
  return visit(nodes);
}

const documentTagRenderers: Record<string, FormattedTagRenderer> = {
  ...formattedTagRenderers,
  ...Object.fromEntries(
    DOCUMENT_TABLE_TAGS.map((tag): [string, FormattedTagRenderer] => [
      tag,
      (node, key, children) =>
        createElement(
          tag,
          { key, "data-md-block": node.attrs["data-md-block"] || undefined },
          children
        )
    ])
  ),
  ...Object.fromEntries(
    DOCUMENT_HEADING_TAGS.map((tag): [string, FormattedTagRenderer] => [
      tag,
      (node, key, children) =>
        createElement(
          tag,
          {
            key,
            id: node.attrs.id || undefined,
            "data-md-block": node.attrs["data-md-block"] || undefined
          },
          children
        )
    ])
  ),
  p(node, key, children) {
    return (
      <p key={key} data-md-block={node.attrs["data-md-block"] || undefined}>
        {children}
      </p>
    );
  },
  li(node, key, children) {
    return (
      <li key={key} data-md-block={node.attrs["data-md-block"] || undefined}>
        {children}
      </li>
    );
  },
  blockquote(node, key, children) {
    return (
      <blockquote key={key} data-md-block={node.attrs["data-md-block"] || undefined}>
        {children}
      </blockquote>
    );
  },
  div(node, key, children) {
    const math = node.attrs["data-mx-maths"];
    const blockId = node.attrs["data-md-block"] || undefined;
    if (math !== undefined) {
      return renderMathFormula(key, math, children, true, blockId);
    }
    return <div key={key}>{children}</div>;
  },
  pre(node, key, _children, formatted, codeBlockWrap, codeBlockIndexRef, onCopyText) {
    const codeBlock = formatted.code_blocks[codeBlockIndexRef.current];
    codeBlockIndexRef.current += 1;
    const blockId = node.attrs["data-md-block"] || undefined;
    if (!codeBlock) {
      return <pre key={key} data-md-block={blockId} />;
    }
    const languageClass = codeBlock.language ? `language-${codeBlock.language}` : null;
    return (
      <div key={key} className="message-code-block">
        <div className="message-code-block-actions">
          <button
            className="message-code-block-copy"
            type="button"
            aria-label={t("timeline.copyCode")}
            onClick={() => onCopyText(codeBlock.body)}
          >
            <Copy size={13} aria-hidden="true" />
            <span>{t("timeline.copyCode")}</span>
          </button>
        </div>
        <pre
          className="message-code-block-pre"
          data-code-block-wrap={codeBlockWrap ? "true" : "false"}
          data-md-block={blockId}
        >
          <code className={languageClass || undefined}>{codeBlock.body}</code>
        </pre>
      </div>
    );
  }
};

const DOCUMENT_DIALECT: FormattedDialect = {
  tags: new Set([...FORMATTED_TAGS, ...DOCUMENT_TABLE_TAGS]),
  renderers: documentTagRenderers
};

/** A parsed Markdown document; parse once per `formatted` (see callers' useMemo). */
export type ParsedMarkdownDocument = FormattedNode[];

export function parseMarkdownDocument(
  formatted: NonNullable<TimelineItem["formatted"]>
): ParsedMarkdownDocument {
  return parseFormattedHtml(formatted.html, DOCUMENT_DIALECT).filter(
    (node) => node.kind !== "text" || node.value.trim().length > 0
  );
}

/**
 * #2097: a rendered Markdown document, drawn from the Rust-sanitized `formatted`
 * DTO. `maxBlocks` keeps only the first top-level blocks; that cut happens
 * after the parse, so the card relies on `overflow: hidden` for its height.
 * `flattenLinks` draws links as their text (the card is itself the click target).
 * `markQuotableBlocks` adds `data-md-block` markers for right-panel selection
 * quoting while leaving card previews and the message path unchanged.
 * No link projection, mention or highlight state: a document is not a message.
 */
export function renderMarkdownDocument(
  nodes: ParsedMarkdownDocument,
  formatted: NonNullable<TimelineItem["formatted"]>,
  onCopyText: TimelineRowActionHandlers["onCopyText"],
  options: { maxBlocks?: number; flattenLinks?: boolean; markQuotableBlocks?: boolean } = {}
): ReactNode {
  let visible = nodes;
  if (options.maxBlocks !== undefined) {
    visible = visible.slice(0, options.maxBlocks);
  }
  if (options.markQuotableBlocks) {
    visible = annotateDocumentQuotableBlocks(visible);
  }
  const dialect = options.flattenLinks
    ? {
        ...DOCUMENT_DIALECT,
        renderers: {
          ...documentTagRenderers,
          a: (_node: unknown, key: string, children: ReactNode) =>
            createElement(Fragment, { key }, children)
        } as Record<string, FormattedTagRenderer>
      }
    : DOCUMENT_DIALECT;
  return renderFormattedNodes(
    visible,
    formatted,
    false,
    { current: 0 },
    onCopyText,
    [],
    { current: 0 },
    NO_SPOILERS,
    undefined,
    "",
    null,
    dialect
  );
}

const NO_SPOILERS: SpoilerRevealState = { revealed: new Set(), reveal: () => undefined };
