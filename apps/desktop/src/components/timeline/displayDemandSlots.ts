import type { ReplyQuote, TimelineItem, TimelineItemId } from "../../domain/coreEvents";
import type { LiveEventReceiptSummary, UserProfile } from "../../domain/types";
import type { DisplayDemandSlot } from "./displayDemandClient";
import { canAutoFetchPreview, filePreviewKind } from "./filePreview";
import { fileTypeCategory } from "./fileTypeCategory";
import { replyQuoteHasThumbnail } from "./ReplyQuoteThumbnail";
import { extractFormattedCustomEmojiOccurrences } from "./TimelineMessageBody";

/**
 * The row identity of a slot key, mirroring `display_row_identity` in
 * `koushi-core/src/display_demand_service.rs`: an event row is its event ID; a
 * local echo and a synthetic row are prefixed so they never collide with an
 * event ID.
 */
export function displayRowIdentity(id: TimelineItemId): string {
  if ("Event" in id) return id.Event.event_id;
  if ("Transaction" in id) return `txn:${id.Transaction.transaction_id}`;
  return `syn:${id.Synthetic.synthetic_id}`;
}

export type SpoilerRevealRegion = "body" | "quote";

/**
 * Revealed spoiler keys for one row, bound to the exact content scopes in
 * which the reader revealed them (#2617).
 */
export interface ScopedRevealedSpoilers {
  bodyScope?: string;
  bodyKeys?: ReadonlySet<string>;
  quoteScope?: string;
  quoteKeys?: ReadonlySet<string>;
}

/**
 * Content scope for a row's body spoiler reveals (#2577, #2617).
 * Shared between `TimelineItemRow` and `TimelineView` / `collectDisplaySlots`
 * so an edit or formatted-body replacement resets both rendered state and
 * display-demand eligibility in lockstep.
 */
export function bodySpoilerRevealScope(
  item: Pick<TimelineItem, "is_edited" | "body" | "formatted" | "spoiler_spans">
): string | undefined {
  if (item.is_edited) {
    return `\0edited:${JSON.stringify([item.body, item.formatted?.html, item.spoiler_spans])}`;
  }
  return item.formatted?.html ?? undefined;
}

/**
 * Content scope for a row's reply-quote spoiler reveals (#2574, #2617).
 * Kept separate from body scope so loading or editing a quote never collapses
 * an unrelated body spoiler and a quote edit resets quote reveals.
 */
export function quoteSpoilerRevealScope(
  item: Pick<TimelineItem, "reply_quote">
): string | undefined {
  return item.reply_quote?.formatted?.html ?? undefined;
}

/**
 * Record one spoiler reveal for `rowIdentity` under its current content scope.
 * Replaces any stale keys held for an earlier scope in the same region.
 */
export function recordRevealedSpoiler(
  prev: ReadonlyMap<string, ScopedRevealedSpoilers>,
  rowIdentity: string,
  region: SpoilerRevealRegion,
  spoilerKey: string,
  scope: string | undefined
): ReadonlyMap<string, ScopedRevealedSpoilers> {
  const existing = prev.get(rowIdentity);
  if (region === "body") {
    const sameScope = existing?.bodyScope === scope;
    if (sameScope && existing?.bodyKeys?.has(spoilerKey)) return prev;
    const nextKeys = new Set(sameScope ? existing?.bodyKeys : undefined);
    nextKeys.add(spoilerKey);
    const next = new Map(prev);
    next.set(rowIdentity, { ...existing, bodyScope: scope, bodyKeys: nextKeys });
    return next;
  }
  const sameScope = existing?.quoteScope === scope;
  if (sameScope && existing?.quoteKeys?.has(spoilerKey)) return prev;
  const nextKeys = new Set(sameScope ? existing?.quoteKeys : undefined);
  nextKeys.add(spoilerKey);
  const next = new Map(prev);
  next.set(rowIdentity, { ...existing, quoteScope: scope, quoteKeys: nextKeys });
  return next;
}

/**
 * Drop revealed spoiler keys for rows that left the mounted window, were
 * redacted, or whose body/quote content scope changed (#2617).
 * Returns `prev` unchanged when nothing is stale.
 */
export function pruneRevealedSpoilers(
  prev: ReadonlyMap<string, ScopedRevealedSpoilers>,
  mountedRows: readonly { kind?: string; item: TimelineItem }[]
): ReadonlyMap<string, ScopedRevealedSpoilers> {
  if (prev.size === 0) return prev;
  const byRow = new Map<string, TimelineItem>();
  for (const row of mountedRows) {
    if (row.kind === "timelineGap" || row.item.is_redacted) continue;
    byRow.set(displayRowIdentity(row.item.id), row.item);
  }
  let next: Map<string, ScopedRevealedSpoilers> | null = null;
  const ensureNext = () => {
    if (!next) next = new Map(prev);
    return next;
  };
  for (const [rowId, entry] of prev) {
    const item = byRow.get(rowId);
    if (!item) {
      ensureNext().delete(rowId);
      continue;
    }
    const keepBody =
      entry.bodyKeys !== undefined &&
      entry.bodyKeys.size > 0 &&
      entry.bodyScope === bodySpoilerRevealScope(item);
    const keepQuote =
      entry.quoteKeys !== undefined &&
      entry.quoteKeys.size > 0 &&
      entry.quoteScope === quoteSpoilerRevealScope(item);
    if (!keepBody && !keepQuote) {
      ensureNext().delete(rowId);
    } else if (
      keepBody !== (entry.bodyKeys !== undefined) ||
      keepQuote !== (entry.quoteKeys !== undefined)
    ) {
      ensureNext().set(rowId, {
        bodyScope: keepBody ? entry.bodyScope : undefined,
        bodyKeys: keepBody ? entry.bodyKeys : undefined,
        quoteScope: keepQuote ? entry.quoteScope : undefined,
        quoteKeys: keepQuote ? entry.quoteKeys : undefined
      });
    }
  }
  return next ?? prev;
}

export interface CollectDisplaySlotsOptions {
  /** Whether opt-in provider GIF rendering is enabled. Defaults to true. */
  gifPickerEnabled?: boolean;
  /** Content-scoped revealed spoiler keys per row identity, so hidden spoiler emoji have zero demand (#2605 AC5, #2617). */
  revealedSpoilersByRow?: ReadonlyMap<string, ScopedRevealedSpoilers>;
  /** Rows currently in inline-edit mode (their rendered message body is replaced by the editor). */
  editingRowIds?: ReadonlySet<string>;
}

/**
 * One ordered set for the banner and all mounted, measured rows (#2545, #2605).
 * Keeps the banner first, then measured visible rows in viewport order. Within
 * each row retains existing slot order (`quote`, `inline`/`file`, `avatar`,
 * `receipt:<n>`, `link:<n>`) and appends eligible provider GIFs, body emoji,
 * quote emoji and custom-emoji reactions in occurrence order.
 */
export function collectDisplaySlots(
  displayRows: readonly { item: TimelineItem }[],
  composerQuote: ReplyQuote | null | undefined,
  enableAvatarThumbnailDownloads: boolean,
  profileUsers: Record<string, UserProfile>,
  scopedReceiptsByEvent: Record<string, LiveEventReceiptSummary> | null | undefined,
  options?: CollectDisplaySlotsOptions
): DisplayDemandSlot[] {
  const gifPickerEnabled = options?.gifPickerEnabled ?? true;
  const revealedSpoilersByRow = options?.revealedSpoilersByRow;
  const editingRowIds = options?.editingRowIds;
  const slots: DisplayDemandSlot[] = [];
  if (composerQuote && replyQuoteHasThumbnail(composerQuote)) {
    slots.push({ row: composerQuote.event_id, slot: "composer", purpose: "quoteThumbnail",
      sourceEventId: composerQuote.event_id, sourceRevision: composerQuote.media?.source_revision ?? 0 });
  }
  for (const { item } of displayRows) {
    if (item.is_redacted) continue;
    const row = displayRowIdentity(item.id);
    const isEditing = editingRowIds?.has(row) ?? false;
    const rowRevealedSpoilers = revealedSpoilersByRow?.get(row);
    const add = (slot: string, purpose: DisplayDemandSlot["purpose"],
      sourceEventId: string, sourceRevision = 0) => {
      slots.push({ row, slot, purpose, sourceEventId, sourceRevision });
    };
    const quote = item.reply_quote;
    if (quote && replyQuoteHasThumbnail(quote)) {
      add("quote", "quoteThumbnail", quote.event_id, quote.media?.source_revision);
    }
    const media = item.media;
    if (media && "Event" in item.id) {
      if (media.kind === "Image" || media.kind === "Sticker") {
        add("inline", "inlineMedia", row, media.source_revision);
      } else if (canAutoFetchPreview(
        filePreviewKind(fileTypeCategory(media.filename, media.mimetype, media.kind)), media.size
      )) {
        add("file", "filePreview", row, media.source_revision);
      }
    }
    if (enableAvatarThumbnailDownloads) {
      const avatar = item.sender_avatar ?? (item.sender ? profileUsers[item.sender]?.avatar : null);
      if (avatar && item.message_kind !== "notice") add("avatar", "avatar", `avatar:${avatar.mxc_uri}`);
      scopedReceiptsByEvent?.[row]?.readers.forEach(({ avatar }, index) => {
        if (avatar) add(`receipt:${index}`, "receiptImage", `avatar:${avatar.mxc_uri}`);
      });
    }
    item.link_previews?.forEach(({ image, state }, index) => {
      if (image && state === "ready") add(`link:${index}`, "linkPreview", `link:${image.source.mxc_uri}`);
    });
    if (gifPickerEnabled && !isEditing) {
      item.remote_gifs?.forEach((gif, index) => {
        add(`gif:${index}`, "providerGif", `gif:${gif.url}`);
      });
    }
    if (!isEditing && item.formatted?.html) {
      const revealedBodySpoilers =
        rowRevealedSpoilers?.bodyKeys &&
        rowRevealedSpoilers.bodyScope === bodySpoilerRevealScope(item)
          ? rowRevealedSpoilers.bodyKeys
          : undefined;
      for (const occurrence of extractFormattedCustomEmojiOccurrences(
        item.formatted.html,
        revealedBodySpoilers,
        ""
      )) {
        if (occurrence.visible) {
          add(`body:${occurrence.index}`, "imagePackEmoji", `emoji:${occurrence.mxcUri}`);
        }
      }
    }
    if (quote?.formatted?.html) {
      const revealedQuoteSpoilers =
        rowRevealedSpoilers?.quoteKeys &&
        rowRevealedSpoilers.quoteScope === quoteSpoilerRevealScope(item)
          ? rowRevealedSpoilers.quoteKeys
          : undefined;
      for (const occurrence of extractFormattedCustomEmojiOccurrences(
        quote.formatted.html,
        revealedQuoteSpoilers,
        "quote"
      )) {
        if (occurrence.visible) {
          add(`quote:emoji:${occurrence.index}`, "imagePackEmoji", `emoji:${occurrence.mxcUri}`);
        }
      }
    }
    if (!isEditing && item.reactions?.length) {
      for (const reaction of item.reactions) {
        if (reaction.key.startsWith("mxc://")) {
          add(`reaction:${reaction.key}`, "imagePackEmoji", `emoji:${reaction.key}`);
        }
      }
    }
  }
  return slots;
}
