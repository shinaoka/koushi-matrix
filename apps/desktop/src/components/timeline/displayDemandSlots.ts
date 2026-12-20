import type { ReplyQuote, TimelineItem, TimelineItemId } from "../../domain/coreEvents";
import type { LiveEventReceiptSummary, UserProfile } from "../../domain/types";
import type { DisplayDemandSlot } from "./displayDemandClient";
import { canAutoFetchPreview, filePreviewKind } from "./filePreview";
import { fileTypeCategory } from "./fileTypeCategory";
import { replyQuoteHasThumbnail } from "./ReplyQuoteThumbnail";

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

/** One ordered set for the banner and all mounted, measured rows. */
export function collectDisplaySlots(
  displayRows: readonly { item: TimelineItem }[],
  composerQuote: ReplyQuote | null | undefined,
  enableAvatarThumbnailDownloads: boolean,
  profileUsers: Record<string, UserProfile>,
  scopedReceiptsByEvent: Record<string, LiveEventReceiptSummary> | null | undefined
): DisplayDemandSlot[] {
  const slots: DisplayDemandSlot[] = [];
  if (composerQuote && replyQuoteHasThumbnail(composerQuote)) {
    slots.push({ row: composerQuote.event_id, slot: "composer", purpose: "quoteThumbnail",
      sourceEventId: composerQuote.event_id, sourceRevision: composerQuote.media?.source_revision ?? 0 });
  }
  for (const { item } of displayRows) {
    if (item.is_redacted) continue;
    const row = displayRowIdentity(item.id);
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
  }
  return slots;
}
