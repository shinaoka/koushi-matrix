import type { MessageId } from "../i18n/messages";
import type { SidebarRowLists, SidebarRowRef } from "./sidebarRow";
import { sidebarRow } from "./sidebarRow";

/**
 * #2218: which visual tone one numeric conversation badge uses.
 *
 * The tone is a rendering choice, but the fact that selects it is Rust-owned:
 * `attention` is the accent pill a regular unread count wears, and
 * `lowPriority` is the neutral pill Low priority uses because its count is
 * excluded from every aggregate total (#955). React must not classify the
 * room's tags itself.
 */
export type RoomUnreadBadgeTone = "attention" | "lowPriority";

/**
 * The tone of a conversation's own numeric badge, from the Rust-projected
 * low-priority fact (`RoomListItem.is_low_priority`).
 */
export function roomUnreadBadgeTone(
  isLowPriority: boolean | undefined
): RoomUnreadBadgeTone {
  return isLowPriority === true ? "lowPriority" : "attention";
}

/**
 * The localized breakdown a badge explains itself with. Low priority leads,
 * because its neutral tone is the new fact the reader has to place next to
 * Mute; a muted conversation keeps its existing wording.
 */
export function roomUnreadBadgeDescriptionId(
  tone: RoomUnreadBadgeTone,
  isMuted: boolean | undefined
): MessageId {
  if (tone === "lowPriority") {
    return "room.lowPriorityUnreadBreakdown";
  }
  return isMuted ? "room.mutedUnreadBreakdown" : "room.unreadBreakdown";
}

/** The only row fact the badge tone reads. */
export interface SidebarBadgeRow extends SidebarRowRef {
  /** #2218: the Rust-projected low-priority tag of this conversation. */
  is_low_priority?: boolean;
}

/**
 * Whether the open conversation is Low priority, read from the same
 * Rust-projected sidebar row the room list renders, so the header's Threads
 * count and the sidebar row cannot disagree.
 */
export function sidebarRoomLowPriority(
  sidebar: SidebarRowLists<SidebarBadgeRow>,
  roomId: string
): boolean {
  return sidebarRow(sidebar, roomId)?.is_low_priority === true;
}
