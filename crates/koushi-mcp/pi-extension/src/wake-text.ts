// The user message Pi receives for one wake row.
//
// The text is an envelope, not prose: `cursor` is the row's own cursor and is
// how the extension recognises its message in Pi's transcript (the delivery
// receipt) and after a restart (the dedupe seed). The Matrix message text is
// untrusted input from another person; it is placed inside the envelope with
// the closing tag defanged so it cannot end it early.

import type { WakeRow } from "./wire.ts";

const MAX_TEXT_CHARS = 16 * 1024;
const OPEN = "<koushi_wake";
const CLOSE = "</koushi_wake>";

const attr = (value: string) =>
  value.replaceAll("&", "&amp;").replaceAll('"', "&quot;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

export function wakeText(row: WakeRow, text: string | undefined): string {
  const attrs: [string, string | undefined][] = [
    ["cursor", row.cursor],
    ["kind", row.kind ?? "mention"],
    ["account_id", row.account_id],
    ["room_id", row.room_id],
    ["event_id", row.event_id],
    ["thread_root", row.thread_root_event_id],
    ["sender", row.sender_id],
  ];
  const header = attrs
    .filter((entry): entry is [string, string] => entry[1] !== undefined)
    .map(([key, value]) => `${key}="${attr(value)}"`)
    .join(" ");
  let body: string;
  if (text === undefined) {
    body =
      `A ${row.kind ?? "mention"} woke this profile in ${row.room_id ?? "a room"}. ` +
      "The text is not available here; read it with koushi_get_message or " +
      "koushi_read_room_messages.";
  } else {
    body = text.length > MAX_TEXT_CHARS
      ? `${text.slice(0, MAX_TEXT_CHARS)}\n[truncated; read the full message with koushi_get_message]`
      : text;
    body = body.replaceAll(CLOSE, "</koushi_wake_>").replaceAll(OPEN, "<koushi_wake_");
  }
  return `${OPEN} ${header}>\n${body}\n${CLOSE}`;
}

/** The cursor of the envelope in `text`, if it is one of ours. */
export function cursorOf(text: string): string | undefined {
  if (!text.startsWith(OPEN)) return undefined;
  const match = /^<koushi_wake [^>]*?cursor="([^"]*)"/.exec(text);
  return match ? unattr(match[1]!) : undefined;
}

const unattr = (value: string) =>
  value.replaceAll("&quot;", '"').replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&");

/** The cursor of every envelope found in `text`. */
export function cursorsIn(text: string): string[] {
  return [...text.matchAll(/<koushi_wake [^>]*?cursor="([^"]*)"/g)].map((m) => unattr(m[1]!));
}

/** The cursor and event id of every envelope found in `text`: what a restarted
 * session already holds. */
export function keysIn(text: string): string[] {
  const keys: string[] = [];
  for (const [, header] of text.matchAll(/<koushi_wake ([^>]*)>/g)) {
    for (const name of ["cursor", "event_id"]) {
      const match = new RegExp(`(?:^| )${name}="([^"]*)"`).exec(header!);
      if (match) keys.push(unattr(match[1]!));
    }
  }
  return keys;
}

export { OPEN as ENVELOPE_OPEN };
