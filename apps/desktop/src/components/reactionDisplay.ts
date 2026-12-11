const EMOJI_VARIATION_SELECTORS = /[\uFE0E\uFE0F]/g;

/**
 * Bases the bundled Twemoji COLR font (#1380) carries only in their `*_fe0f`
 * form: its cmap and `unicode-range` omit the bare U+00A9, U+00AE, U+2122 and
 * U+24C2, so the bare code point falls back to the system emoji font.
 */
const TWEMOJI_FE0F_ONLY_BASES = new Set(["\u00A9", "\u00AE", "\u2122", "\u24C2"]);

/**
 * A reaction key as `--font-emoji` can paint it (#1380). Display only: the key
 * stays verbatim for matching, sending, redacting and the accessible name,
 * because Matrix treats `👍` (U+1F44D) and `👍️` (U+1F44D U+FE0F) as two
 * different reactions.
 */
export function reactionKeyDisplayText(reactionKey: string): string {
  const base = reactionKey.replace(EMOJI_VARIATION_SELECTORS, "");
  return TWEMOJI_FE0F_ONLY_BASES.has(base) ? `${base}\uFE0F` : base;
}
