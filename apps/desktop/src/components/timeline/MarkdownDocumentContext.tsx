import { createContext, useContext } from "react";

import type { MarkdownDocumentBlockDto } from "../../backend/linkMediaPort";
import type { TimelineItem } from "../../domain/coreEvents";

/** Message identity of the `.md` attachment handed to the right panel (#2097). */
export interface MarkdownDocumentSource {
  roomId: string;
  eventId: string;
  /** Set when the file attachment itself was posted inside an existing thread. */
  threadRootEventId?: string | null;
  /** Canonical matrix.to permalink for the file's message, when known. */
  permalink?: string | null;
  /** Whether the file's message already has a thread. */
  hasThread?: boolean;
}

/** A rendered Markdown attachment handed to the right panel (#2097). */
export interface MarkdownDocument {
  filename: string;
  formatted: NonNullable<TimelineItem["formatted"]>;
  /** Quotable rendered blocks extracted by Core (absent only on legacy fixtures). */
  blocks?: MarkdownDocumentBlockDto[];
  /** Message that carried this file attachment, enabling block quote replies. */
  source?: MarkdownDocumentSource;
}

/** A request from a versioned `.md` file card to compare two versions in the right panel (#2097). */
export interface MarkdownDocumentDiffRequest {
  filename: string;
  roomId: string;
  previousEventId: string;
  previousVersion: number;
  currentEventId: string;
  currentVersion: number;
}

/**
 * Where a file card opens its document. The shell provides it and shows the
 * document in the right panel; without a provider (a standalone timeline) the
 * card has nowhere to open it and keeps the plain card.
 */
export const MarkdownDocumentOpenerContext = createContext<
  ((document: MarkdownDocument) => void) | null
>(null);

export function useMarkdownDocumentOpener(): ((document: MarkdownDocument) => void) | null {
  return useContext(MarkdownDocumentOpenerContext);
}

/**
 * Where a versioned `.md` file card opens its diff against the previous version
 * in the right panel (#2097).
 */
export const MarkdownDocumentDiffOpenerContext = createContext<
  ((request: MarkdownDocumentDiffRequest) => void) | null
>(null);

export function useMarkdownDocumentDiffOpener():
  | ((request: MarkdownDocumentDiffRequest) => void)
  | null {
  return useContext(MarkdownDocumentDiffOpenerContext);
}
