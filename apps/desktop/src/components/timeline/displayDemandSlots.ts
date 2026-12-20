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

export interface CollectDisplaySlotsOptions {
  /** Whether opt-in provider GIF rendering is enabled. Defaults to true. */
  gifPickerEnabled?: boolean;
  /** Revealed spoiler keys per row identity, so hidden spoiler emoji have zero demand (#2605 AC5). */
  revealedSpoilersByRow?: ReadonlyMap<string, ReadonlySet<string>>;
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
    const revealedSpoilers = revealedSpoilersByRow?.get(row);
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
      for (const occurrence of extractFormattedCustomEmojiOccurrences(
        item.formatted.html,
        revealedSpoilers,
        ""
      )) {
        if (occurrence.visible) {
          add(`body:${occurrence.index}`, "imagePackEmoji", `emoji:${occurrence.mxcUri}`);
        }
      }
    }
    if (quote?.formatted?.html) {
      for (const occurrence of extractFormattedCustomEmojiOccurrences(
        quote.formatted.html,
        revealedSpoilers,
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
