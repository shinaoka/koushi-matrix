import { readFileSync } from "node:fs";

import { describe, expect, test } from "vitest";

import {
  EMOJI_PICKER_BLOCK_SIZE_PX,
  EMOJI_PICKER_CELL_SIZE_PX,
  EMOJI_PICKER_GRID_COLUMNS,
  EMOJI_PICKER_INLINE_SIZE_PX
} from "./components/EmojiPicker";

const css = readFileSync(new URL("./styles.css", import.meta.url), "utf8");
const appSource = readFileSync(new URL("./App.tsx", import.meta.url), "utf8");
const shellSource = readFileSync(new URL("./components/Shell.tsx", import.meta.url), "utf8");
const uiSharedSource = readFileSync(new URL("./app/uiShared.ts", import.meta.url), "utf8");

// Sources that render Lucide icons: App.tsx plus the per-component modules the #87
// Phase 2d split moved icon usages into. Fixed icon sizes must stay centralized in
// ICON_SIZE, so the contract scan must cover all of them, not just App.tsx.
const iconRenderingSources: ReadonlyArray<readonly [string, string]> = [
  ["App.tsx", appSource],
  ["app/uiShared.ts", uiSharedSource],
  ...["dialogs", "Shell", "panes", "auth", "mediaLists", "composer", "rightPanel"].map(
    (name) =>
      [
        `components/${name}.tsx`,
        readFileSync(new URL(`./components/${name}.tsx`, import.meta.url), "utf8")
      ] as const
  )
];

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function blockFor(pattern: RegExp, label: string): string {
  const match = css.match(pattern);
  expect(match, `Expected CSS block for ${label}`).not.toBeNull();
  return match?.groups?.body ?? match?.[1] ?? "";
}

function selectorBlock(selector: string): string {
  return blockFor(new RegExp(`${escapeRegExp(selector)}\\s*\\{(?<body>[^}]*)\\}`), selector);
}

function lastSelectorBlock(selector: string): string {
  const pattern = new RegExp(`${escapeRegExp(selector)}\\s*\\{(?<body>[^}]*)\\}`, "g");
  const matches = [...css.matchAll(pattern)];
  expect(matches.length, `Expected CSS block for ${selector}`).toBeGreaterThan(0);
  return matches.at(-1)?.groups?.body ?? "";
}

function groupedSelectorBlock(selectorPattern: RegExp, label: string): string {
  return blockFor(new RegExp(`${selectorPattern.source}\\s*\\{(?<body>[^}]*)\\}`), label);
}

function expectTokens(tokens: string[]) {
  for (const token of tokens) {
    expect(css).toMatch(new RegExp(`(?:^|\\n)\\s*${escapeRegExp(token)}\\s*:`));
  }
}

function expectBlockUses(block: string, tokens: string[]) {
  for (const token of tokens) {
    expect(block).toContain(`var(${token}`);
  }
}

describe("styles.css token system", () => {
  test("defines the blue brand token in light and dark", () => {
    expect(css).toContain("--brand: #2d6fef;");
    expect(css).toMatch(/:root\[data-theme="dark"\]/);
    expect(css).toContain("--brand: #5c8df6;");
  });

  test("supports OS dark mode and a color-scheme", () => {
    expect(css).toContain("@media (prefers-color-scheme: dark)");
    expect(css).toContain("color-scheme: light dark;");
  });

  test("ships the full semantic token set in :root", () => {
    for (const token of [
      "--brand-hover",
      "--brand-weak",
      "--brand-contrast",
      "--rail",
      "--rail-item",
      "--sidebar",
      "--surface",
      "--surface-hover",
      "--selected",
      "--text",
      "--text-muted",
      "--text-faint",
      "--line",
      "--unread",
      "--mention",
      "--danger",
      "--success",
      "--warning"
    ]) {
      expect(css).toContain(`${token}:`);
    }
  });

  test("uses a neutral light shell with blue reserved for brand accents", () => {
    expect(css).toContain("--rail: #f7f8fa;");
    expect(css).toContain("--rail-item: #e9ecf1;");
    expect(css).toContain("--sidebar: #fafbfc;");
    expect(css).toContain("--surface-hover: #f2f4f6;");
    expect(css).toContain("--selected: #e9ecf0;");
    expect(css).toContain("--text: #171b21;");
    expect(css).toContain("--line: #e5e8ec;");
  });

  test("no per-surface rule colours a person's initials avatar (#2199)", () => {
    // EntityAvatar's fallback decides the circle (avatar-cN) and the letter
    // (--avatar-contrast); these sites only own size and shape.
    for (const selector of [
      ".profile-settings-avatar",
      ".settings-account-owner-avatar",
      ".pinned-event-avatar"
    ]) {
      const block = selectorBlock(selector);
      expect(block, selector).not.toMatch(/(^|[\s;])background:/);
      expect(block, selector).not.toMatch(/(^|[\s;])color:/);
    }
  });

  test("the PDF viewer does not chain touchpad scroll to the timeline behind it (#2586)", () => {
    const dialog = selectorBlock(".media-pdf-viewer-dialog");
    expect(dialog).toMatch(/overflow:\s*hidden/);
    const body = selectorBlock(".media-pdf-viewer-body");
    expect(body).toMatch(/overscroll-behavior:\s*contain/);
  });

  test("the pinned list scrolls inside a clipped panel like Threads and Files (#2207)", () => {
    // Same pattern as .threads-list-panel / .threads-list: a clipped, bounded
    // panel and an overflow-y: auto list. The clip also keeps focus from
    // scrolling the window's overflow-hidden ancestors.
    const panel = lastSelectorBlock(".pinned-events");
    expect(panel).toMatch(/overflow:\s*hidden/);
    expect(panel).toMatch(/min-height:\s*0/);
    expect(panel).toMatch(/grid-template-rows:\s*auto minmax\(0, 1fr\)/);
    const list = selectorBlock(".pinned-events-list");
    expect(list).toMatch(/overflow-y:\s*auto/);
    expect(list).toMatch(/min-height:\s*0/);
    expect(selectorBlock(".threads-list-panel")).toMatch(/overflow:\s*hidden/);
  });

  test("defines the eight-color avatar palette and fallback classes", () => {
    for (const token of [
      "--avatar-1",
      "--avatar-2",
      "--avatar-3",
      "--avatar-4",
      "--avatar-5",
      "--avatar-6",
      "--avatar-7",
      "--avatar-8"
    ]) {
      expect(css).toContain(`${token}:`);
    }
    for (let index = 1; index <= 8; index += 1) {
      expect(css).toContain(`--avatar-${index}-text:`);
      const block = selectorBlock(`.avatar-c${index}`);
      expect(block).toContain(`background: var(--avatar-${index});`);
      // The class carries its initial colour, so an initial never sits white
      // on a pale tint.
      expect(block).toContain(`--avatar-contrast: var(--avatar-${index}-text);`);
    }
    const dotBlock = selectorBlock(".composer-sending-as-dot");
    expect(dotBlock).toContain("background: var(--avatar-contrast);");
    expect(css.indexOf(".composer-sending-as-dot {")).toBeGreaterThan(css.indexOf(".avatar-c8 {"));
  });

  test("sizes every avatar initial as one fraction of its circle", () => {
    // A literal per-site font size let the letter drift between 31% and 50% of
    // the circle, so the same person's initial looked heavier in one place than
    // another. Each site states only its circle size; the initial follows it.
    for (const selector of [
      ".account-tab-avatar",
      ".workspace-button-avatar",
      ".rail-account-avatar",
      ".room-avatar",
      ".channel-avatar",
      ".activity-row-avatar",
      ".pinned-event-avatar",
      ".directory-result-avatar",
      ".avatar",
      ".people-list-avatar",
      ".space-members-avatar",
      ".profile-large-avatar",
      ".profile-settings-avatar",
      ".settings-account-owner-avatar",
      ".settings-property-avatar",
      ".account-switcher-avatar",
      ".mention-option-avatar"
    ]) {
      const blocks = [...css.matchAll(new RegExp(`${escapeRegExp(selector)}\\s*\\{(?<body>[^}]*)\\}`, "g"))];
      expect(blocks.length, selector).toBeGreaterThan(0);
      for (const match of blocks) {
        const block = match.groups?.body ?? "";
        expect(block, selector).not.toMatch(/font-size:\s*\d+px;/);
        expect(block, selector).not.toMatch(/font-weight:\s*\d+;/);
      }
      expect(blocks[0].groups?.body ?? "", selector).toMatch(/font-size:\s*(?:max|calc|var)\(/);
      expect(blocks[0].groups?.body ?? "", selector).toContain("font-weight: var(--avatar-initial-weight);");
    }
    for (const [pattern, label] of [
      [/\.invite-row-icon,\s*\.invite-preview-icon/, "invite avatars"],
      [/\.receipt-reader-avatar,\s*\.receipt-overflow/, "receipt avatars"]
    ] as const) {
      const block = groupedSelectorBlock(pattern, label);
      expect(block, label).not.toMatch(/font-size:\s*\d+px;/);
      expect(block, label).not.toMatch(/font-weight:\s*\d+;/);
      expect(block, label).toContain("font-weight: var(--avatar-initial-weight);");
    }
    const compactLabelBlock = selectorBlock(".avatar-fallback.compact-label");
    expect(compactLabelBlock).not.toMatch(/font-weight:\s*\d+;/);
    expect(compactLabelBlock).toContain("font-weight: var(--avatar-initial-weight);");
    for (const token of [
      "--room-avatar-font-size",
      "--message-avatar-font-size",
      "--avatar-compact-font-size",
      "--directory-avatar-font-size",
      "--directory-avatar-compact-font-size",
      "--receipt-avatar-font-size"
    ]) {
      expect(css, token).toMatch(
        new RegExp(`${escapeRegExp(token)}:[^;]*var\\(--avatar-initial-scale\\)`)
      );
      expect(css, token).not.toMatch(new RegExp(`${escapeRegExp(token)}:\\s*\\d+px;`));
    }
  });

  test("draws the avatar circle once, with no colour behind an image (#2006)", () => {
    const avatar = selectorBlock(".avatar");
    // One mechanism: the circle is the clip, so the rim is uniform. A border or
    // an inset shadow is a second edge to antialias, and a measured inset shadow
    // still leaves the ring (239-249 against a uniform 250).
    expect(avatar).toContain("overflow: hidden;");
    expect(avatar).toContain("border-radius: 50%;");
    expect(avatar).not.toMatch(/\bborder(?:-width|-style|-color)?\s*:/);
    expect(avatar).not.toContain("box-shadow:");
    // An image is clipped once: a nested rounded clip squares its coverage under
    // the first, which is what opened the gaps at the cardinal points.
    expect(selectorBlock(".avatar-content")).not.toContain("overflow: hidden;");
    // Nothing opaque may outlive the image's antialiased rim. Initials keep the
    // fallback colour because `:has(img)` does not match them.
    expect(selectorBlock(".avatar:has(img)")).toContain("background: transparent;");
  });

  test("contains no legacy purple or green literals", () => {
    for (const legacy of [
      "#34123d",
      "#4a1858",
      "#5b236a",
      "#1f6fb2",
      "#2f9d68",
      "--accent",
      "--brand-2",
      "--muted:",
      "--faint:"
    ]) {
      if (legacy.startsWith("--") && !legacy.endsWith(":")) {
        const escapedLegacy = legacy.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        expect(css).not.toMatch(new RegExp(`${escapedLegacy}(?=\\s*[:),])`));
      } else {
        expect(css).not.toContain(legacy);
      }
    }
  });

  test("attachment layout separates fitted staging from actual-size scrolling", () => {
    const dialog = selectorBlock(".upload-staging-dialog");
    expect(dialog).toMatch(/grid-template-rows:\s*auto\s+minmax\(0,\s*1fr\)\s+auto/);
    // #1234: the dialog sizes to its content unless a preview is staged.
    expect(dialog).toMatch(/block-size:\s*auto/);
    expect(dialog).toMatch(/max-block-size:\s*100%/);
    // #1665: likewise the width is compact unless a preview is staged.
    expect(dialog).toMatch(/max-inline-size:\s*min\(560px,\s*100%\)/);
    expect(css).toMatch(
      /\.upload-staging-dialog:has\(\.upload-staging-item\.has-preview\)\s*\{\s*max-inline-size:\s*100%;\s*block-size:\s*100%/
    );
    expect(dialog).toMatch(/overflow:\s*hidden/);
    const list = selectorBlock(".upload-staging-list");
    expect(list).toMatch(/overflow-y:\s*auto/);
    expect(list).toMatch(/overscroll-behavior:\s*contain/);
    const image = selectorBlock(".upload-staging-preview");
    expect(image).toMatch(/max-inline-size:\s*100%/);
    expect(image).toMatch(/max-block-size:\s*100%/);
    const actual = selectorBlock(".upload-actual-size-viewport img");
    expect(actual).toMatch(/max-inline-size:\s*none/);
    expect(actual).toMatch(/max-block-size:\s*none/);
  });

  test("scheduled-message destination metadata isolates, truncates and separates", () => {
    const context = selectorBlock(".scheduled-message-context");
    expect(context).toContain("display: flex;");
    expect(context).toContain("min-width: 0;");
    const room = selectorBlock(".scheduled-message-room");
    expect(room).toContain("min-width: 0;");
    expect(room).toContain("overflow: hidden;");
    expect(room).toContain("text-overflow: ellipsis;");
    expect(room).toContain("white-space: nowrap;");
    expect(selectorBlock(".scheduled-message-separator")).toContain("flex: 0 0 auto;");
    expect(selectorBlock(".scheduled-message-thread")).toContain("white-space: nowrap;");
  });

  // #1993: the delivery path is per entry text beside the time, so it must stay a
  // readable label rather than an icon and must not wrap the timestamp away.
  test("scheduled-message delivery label reads as text beside the time", () => {
    const time = selectorBlock(".scheduled-message-time");
    expect(time).toContain("display: flex;");
    expect(time).toContain("align-items: baseline;");
    const delivery = selectorBlock(".scheduled-message-delivery");
    expect(delivery).toContain("white-space: nowrap;");
    expect(delivery).toMatch(/color:\s*var\(--text-muted\)/);
  });

  test("selected room row uses a logical brand start bar", () => {
    expect(css).toMatch(/border-inline-start-color:\s*var\(--brand\)/);
    expect(css).not.toContain("box-shadow: inset 3px 0 0 0 var(--brand)");
  });

  test("macOS titlebar overlay reserves native traffic light space in the app top bar", () => {
    expect(css).toContain("--macos-traffic-light-inline-space: 96px;");
    expect(appSource).toContain("platform={snapshot.state.domain.locale_profile.platform}");
    const block = selectorBlock('.titlebar[data-platform="macos"]');
    expect(block).toContain("padding-inline-start: var(--macos-traffic-light-inline-space);");
  });

  test("titlebar owns window dragging without a covering overlay element", () => {
    const titlebarBlock = selectorBlock(".titlebar");
    expect(titlebarBlock).toContain("position: relative;");
    expect(css).not.toContain(".titlebar-drag-strip");
    expect(shellSource).toContain('data-tauri-drag-region=""');
    expect(shellSource).toContain("shouldStartTitlebarDrag(event)");
    expect(shellSource).toContain('target.closest("button, input, select, textarea, a, label")');
  });

  test("titlebar allocates room for account tabs and account-scoped search", () => {
    const titlebarBlock = selectorBlock(".titlebar");
    expect(titlebarBlock).toContain(
      "grid-template-columns: minmax(0, 1.35fr) minmax(160px, 1fr) var(--search-scope-column) minmax(132px, max-content);"
    );
    expect(titlebarBlock).not.toContain(" 84px;");
    expect(shellSource).toContain('className="account-tab-strip"');
  });

  // #2088: the rail's bottom button is the signed-in account's avatar, not a
  // painted presence shape. The green circle and its dot reported nothing about
  // the account or the connection, and they read as a status light because the
  // same green is the ready dot elsewhere, so they must not come back.
  test("the Account Settings button draws the account avatar, not a presence dot", () => {
    expect(css).not.toContain(".user-presence::before");
    expect(css).not.toMatch(/\.user-presence\s*\{[^}]*var\(--success\)/);
    expect(css).not.toContain("box-shadow: 15px 13px 0 -8px");

    const avatar = selectorBlock(".rail-account-avatar");
    expect(avatar).toContain("overflow: hidden;");
    expect(avatar).toContain("border-radius: 50%;");
    expect(avatar).toContain("color: var(--avatar-contrast);");
    expect(selectorBlock(".rail-account-avatar img")).toContain("object-fit: cover;");
    // The button zeroes its own padding, so the avatar's percentages resolve
    // against the control size instead of the UA's padding box.
    expect(css).toMatch(/\.user-presence\s*\{[^}]*padding: 0;/);
    expect(avatar).toContain("inline-size: calc(100% - 8px);");
    expect(shellSource).toContain("rail-account-avatar");
  });

  test("narrow account tabs keep their avatar and status badge visible", () => {
    expect(css).toMatch(
      /@media\s+\(max-width:\s*760px\)[\s\S]*?\.account-tab-label\s*\{[^}]*display:\s*none/
    );
    expect(shellSource).toContain('className={`account-tab-avatar');
    expect(shellSource).toContain('className="account-tab-unread"');
  });

  test("locale-sensitive layout uses logical properties instead of physical left/right declarations", () => {
    expect(css).not.toMatch(
      /\b(?:left|right|margin-left|margin-right|padding-left|padding-right|border-left|border-right|inset-left|inset-right)\s*:/
    );
    expect(css).not.toMatch(/text-align:\s*(?:left|right)\b/);
  });

  test("the row's \"…\" menu is a bounded scroll box in the floating layer (#2212)", () => {
    const block = selectorBlock(".message-action-menu");
    // Viewport-fixed: a row is `contain: layout`, so a menu positioned from inside
    // it is painted under every later row.
    expect(block).toContain("position: fixed;");
    expect(block).toContain("overflow-y: auto;");
    expect(block).toContain("overscroll-behavior: contain;");
    // One owner for the box: the layer writes the position and the size.
    expect(block).not.toContain("inline-size");
    expect(block).not.toContain("inset-");
    expect(css).not.toContain(".message-action-menu.is-above");
    expect(css).not.toContain(".message-action-menu.is-below");
  });

  test("timeline message action menus no longer lift the message list", () => {
    // The "…" menu, the reaction emoji picker and the Forward destination list
    // render in the body-level floating layer, so none needs the message list
    // lifted above the sticky timeline navigation.
    expect(css).not.toContain(".timeline-scroll:has(.message-action-menu)");
    expect(css).not.toContain(":has(.message-action-menu, .message-forward-menu, .timeline-reaction-emoji-picker)");
  });

  test("the image viewer's Forward list is a bounded scroll box in the floating layer (#2209)", () => {
    const block = lastSelectorBlock(".media-viewer-forward-menu");
    expect(block).toContain("position: fixed;");
    expect(block).toContain("overflow-y: auto;");
    expect(block).toContain("overscroll-behavior: contain;");
    expect(block).not.toContain("inset-");
  });

  test("the composer owns its height so the mention list cannot push it off the window (#2210)", () => {
    expect(css).toMatch(/\n\.composer \{[^}]*display: flex;[^}]*min-block-size: 0;[^}]*\}/);
    // Every part keeps its height; only the list gives way, and it scrolls.
    expect(selectorBlock(".composer > *")).toContain("flex: 0 0 auto;");
    expect(selectorBlock(".composer > .composer-autocomplete")).toContain("flex: 0 1 auto;");
    expect(selectorBlock(".composer > .composer-inline-editor")).toContain("flex: 0 1 auto;");
    expect(lastSelectorBlock(".composer-autocomplete")).toContain("overflow: auto;");
  });

  test("the Forward destination list is a bounded scroll box (#2078)", () => {
    const block = selectorBlock(".message-forward-menu");
    // Viewport-fixed in the body-level layer, so the timeline cannot clip it.
    expect(block).toContain("position: fixed;");
    // The layer writes the available block size inline; the list itself must
    // scroll past it instead of growing under the window edge.
    expect(block).toContain("overflow-y: auto;");
    expect(block).toContain("overscroll-behavior: contain;");
    // One owner for the box: the layer writes the size and the position.
    expect(block).not.toContain("inline-size");
    expect(block).not.toContain("inset-");
  });

  test("an open popover keeps the message actions bar it came from visible (#2078)", () => {
    // The Forward list renders in the body-level layer, so the row loses the
    // hover and focus that hold the bar; its own trigger still reports open.
    const block = selectorBlock(
      '.timeline-view .message:has(.message-actions [aria-expanded="true"]) .message-actions'
    );
    expect(block).toContain("opacity: 1;");
    // Scoped to the bar's own triggers: a row's media details disclosure is also
    // `aria-expanded` and must not hold the bar lit.
    expect(block).not.toContain(':has([aria-expanded="true"])');
  });

  test("emoji picker floats over clipped panes with a compact fixed-format layout", () => {
    const pickerBlock = selectorBlock(".emoji-picker");
    // Viewport-fixed so an overflow-clipped pane cannot cut the panel off; the
    // exact rectangle is measured by resolveEmojiPickerPlacement.
    expect(pickerBlock).toContain("position: fixed;");
    expect(pickerBlock).toContain(
      `inline-size: min(${EMOJI_PICKER_INLINE_SIZE_PX}px, calc(100vw - 32px));`
    );
    expect(pickerBlock).toContain(
      `block-size: min(${EMOJI_PICKER_BLOCK_SIZE_PX}px, calc(100vh - 32px));`
    );
    expect(pickerBlock).not.toContain("--emoji-picker-max-block-size");

    // The grid column count has a single owner in EmojiPicker.tsx, and cells
    // keep a fixed pitch instead of stretching with the panel.
    const gridBlock = selectorBlock(".emoji-picker-grid");
    expect(gridBlock).toContain(
      `grid-template-columns: repeat(var(--emoji-picker-columns, ${EMOJI_PICKER_GRID_COLUMNS}), var(--emoji-picker-cell-size, ${EMOJI_PICKER_CELL_SIZE_PX}px));`
    );
    expect(gridBlock).toContain(`grid-auto-rows: var(--emoji-picker-cell-size, ${EMOJI_PICKER_CELL_SIZE_PX}px);`);
    expect(gridBlock).not.toContain("1fr");

    const tabsBlock = selectorBlock(".emoji-picker-tabs");
    expect(tabsBlock).toContain("justify-content: space-between;");
    expect(tabsBlock).not.toContain("overflow-x");

    const bodyBlock = selectorBlock(".emoji-picker-body");
    expect(bodyBlock).toContain("overflow-x: hidden;");
  });

  test("sticker picker floats in a viewport-fixed body-level overlay above clipped panes (#2464)", () => {
    const pickerBlock = selectorBlock(".sticker-picker");
    expect(pickerBlock).toContain("position: fixed;");
    expect(pickerBlock).toContain("z-index: 80;");
    expect(pickerBlock).toContain("min-block-size: 0;");
    expect(pickerBlock).toContain("overflow: hidden;");

    const bodyBlock = selectorBlock(".sticker-picker-body");
    expect(bodyBlock).toContain("overflow-y: auto;");
    expect(bodyBlock).toContain("min-block-size: 0;");
    expect(bodyBlock).toContain("overscroll-behavior: contain;");
  });

  test("poll creator renders in the shared modal overlay as a bounded scrolling dialog box (#2468)", () => {
    const overlayBlock = selectorBlock(".dialog-overlay");
    expect(overlayBlock).toContain("position: fixed;");
    expect(overlayBlock).toContain("inset: 0;");
    expect(overlayBlock).toContain("z-index: 80;");

    const dialogBlock = selectorBlock(".dialog-box.poll-creator-dialog");
    expect(dialogBlock).toContain("grid-template-rows: auto minmax(0, 1fr) auto;");
    expect(dialogBlock).toContain(
      "max-block-size: calc(100dvh - 32px - var(--native-titlebar-safe-block));"
    );
    expect(dialogBlock).toContain("overflow: hidden;");

    const bodyBlock = selectorBlock(".poll-creator-body");
    expect(bodyBlock).toContain("overflow-y: auto;");
    expect(bodyBlock).toContain("min-block-size: 0;");
    expect(bodyBlock).toContain("overscroll-behavior: contain;");
  });

  test("timeline uses Koushi-owned event anchoring rather than browser scroll anchoring", () => {
    const timelineBlock = selectorBlock(".timeline-view");
    const spacerBlock = selectorBlock(".timeline-virtual-spacer");

    expect(timelineBlock).toContain("overflow-anchor: none;");
    expect(spacerBlock).toContain("overflow-anchor: none;");
  });

  test("composer mentions stay slightly smaller without changing editor text size", () => {
    const mentionBlock = selectorBlock(".composer-inline-mention");
    expect(mentionBlock).toContain("font-size: 0.92em;");
    expect(mentionBlock).toContain("line-height: 1.2;");
  });

  test("a tooltip bubble hugs its label instead of a fixed minimum width", () => {
    const bubble = selectorBlock(".tooltip-bubble");
    expect(bubble).toContain("inline-size: max-content;");
    expect(bubble).toContain("max-width: min(");
    // A minimum width turns a two-word explanation into a mostly empty panel;
    // long labels grow only up to the tokenized maximum.
    expect(bubble).not.toMatch(/\bmin-(?:inline-)?size\s*:/);
  });

  test("defines fixed-format sizing tokens for shared GUI controls", () => {
    expectTokens([
      "--icon-button-size",
      "--icon-button-radius",
      "--activity-row-action-size",
      "--activity-row-action-radius",
      "--nav-badge-size",
      "--nav-badge-padding-inline",
      "--nav-badge-font-size",
      "--nav-dot-size",
      "--nav-dot-margin-inline-start",
      "--avatar-label-ratio",
      "--room-count-min-inline-size",
      "--room-count-block-size",
      "--room-count-padding-inline",
      "--room-count-font-size",
      "--room-font-size",
      "--room-row-min-height",
      "--room-avatar-size",
      "--room-avatar-font-size",
      "--message-avatar-column-inline-size",
      "--message-avatar-size",
      "--message-avatar-font-size",
      "--channel-title-font-size",
      "--header-avatar-size",
      "--avatar-compact-size",
      "--avatar-compact-radius",
      "--avatar-compact-font-size",
      "--thread-reply-avatar-column-inline-size",
      "--directory-avatar-size",
      "--directory-avatar-font-size",
      "--directory-avatar-compact-size",
      "--directory-avatar-compact-font-size",
      "--receipt-row-gap",
      "--receipt-row-min-block-size",
      "--receipt-row-margin-block-start",
      "--receipt-row-font-size",
      "--receipt-focus-outline-width",
      "--receipt-focus-outline-offset",
      "--receipt-avatar-stack-min-inline-size",
      "--receipt-avatar-size",
      "--receipt-avatar-overlap",
      "--receipt-avatar-border-width",
      "--receipt-avatar-font-size",
      "--receipt-overflow-min-inline-size",
      "--receipt-overflow-padding-inline",
      "--receipt-tooltip-z-index",
      "--receipt-tooltip-offset-block",
      "--receipt-tooltip-gap",
      "--receipt-tooltip-min-inline-size",
      "--receipt-tooltip-max-inline-size",
      "--receipt-tooltip-max-viewport-inline-size",
      "--receipt-tooltip-padding-block",
      "--receipt-tooltip-padding-inline",
      "--receipt-tooltip-font-size",
      "--receipt-tooltip-translate-block",
      "--motion-tooltip-duration"
    ]);
  });

  test("sidebar counters and icon buttons use fixed-format tokens", () => {
    expectBlockUses(selectorBlock(".icon-button"), ["--icon-button-size", "--icon-button-radius"]);
    expectBlockUses(selectorBlock(".activity-row-action"), [
      "--activity-row-action-size",
      "--activity-row-action-radius"
    ]);
    expectBlockUses(selectorBlock(".workspace-button[data-count]::after"), ["--nav-badge-font-size"]);
    expectBlockUses(selectorBlock(".workspace-header-badge"), [
      "--nav-badge-size",
      "--nav-badge-padding-inline",
      "--nav-badge-font-size"
    ]);
    expectBlockUses(selectorBlock(".room-mention-dot"), ["--nav-dot-size"]);
    expectBlockUses(selectorBlock(".room-count"), ["--room-count-min-inline-size", "--room-count-font-size"]);
    expectBlockUses(selectorBlock(".room-count:not(:empty)"), [
      "--room-count-min-inline-size",
      "--room-count-block-size",
      "--room-count-padding-inline"
    ]);
  });

  // #2195 / #2197: a glyph drawn on a coloured surface takes that surface's own
  // content colour. Two mechanisms broke it: a later shared rule overriding the
  // bell pill's colour (#2195), and an avatar that sets none and inherits the
  // tab's name colour (#2197).
  test("glyphs on a coloured surface use that surface's content colour", () => {
    const colorsOn = (selector: string) => {
      const rules = [...css.matchAll(/(?<sel>[^{}]+)\{(?<body>[^}]*)\}/g)].filter((m) =>
        (m.groups?.sel ?? "")
          .split(",")
          .some((part) => part.trim() === selector)
      );
      return rules.flatMap((m) => [...(m.groups?.body ?? "").matchAll(/(?:^|[;\s])color:\s*([^;]+);/g)].map((c) => c[1]));
    };
    // Every rule that reaches the bell pill and sets a colour must set the pill's own.
    expect(colorsOn(".workspace-header-badge").length).toBeGreaterThan(0);
    expect(new Set(colorsOn(".workspace-header-badge"))).toEqual(new Set(["var(--brand-contrast)"]));
    expect(selectorBlock(".workspace-header-badge")).toContain("background: var(--unread);");
    expect(new Set(colorsOn(".account-tab-avatar"))).toEqual(new Set(["var(--avatar-contrast)"]));
  });

  test("the bell pill and account tab initials clear 4.5:1 in both themes", () => {
    const lum = (hex: string) => {
      const [r, g, b] = [1, 3, 5].map((i) => {
        const c = parseInt(hex.slice(i, i + 2), 16) / 255;
        return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const ratio = (a: string, b: string) => {
      const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x);
      return (hi + 0.05) / (lo + 0.05);
    };
    const themes = [
      css.slice(css.indexOf(":root {"), css.indexOf(":root {") + 4000),
      css.slice(css.indexOf(':root[data-theme="dark"] {'), css.indexOf(':root[data-theme="dark"] {') + 4000)
    ];
    for (const theme of themes) {
      const token = (name: string) => {
        const m = theme.match(new RegExp(`${escapeRegExp(name)}:\\s*(#[0-9a-fA-F]{6});`));
        expect(m, name).not.toBeNull();
        return m![1];
      };
      expect(ratio(token("--brand-contrast"), token("--unread"))).toBeGreaterThanOrEqual(4.5);
      // Each tinted letter avatar pairs its pale fill with its own dark initial.
      // The composer's sending-as dot uses --avatar-contrast directly against --surface.
      for (let i = 1; i <= 8; i += 1) {
        expect(ratio(token(`--avatar-${i}-text`), token(`--avatar-${i}`)), `--avatar-${i}`).toBeGreaterThanOrEqual(4.5);
        expect(ratio(token(`--avatar-${i}-text`), token("--surface")), `dot --avatar-${i}-text`).toBeGreaterThanOrEqual(4.5);
      }
      expect(ratio(token("--avatar-contrast"), token("--avatar-8"))).toBeGreaterThanOrEqual(4.5);
      expect(ratio(token("--avatar-contrast"), token("--surface"))).toBeGreaterThanOrEqual(4.5);
    }
  });

  // #2371: the badge, resting hover controls, details popover and its close
  // control draw on a dark pill over an arbitrary picture, so they consume the
  // dedicated overlay pair while hover/focus keeps the brand pair.
  test("media overlay surfaces consume the overlay token pair and keep the hover brand pair (#2371)", () => {
    const badgeBlock = selectorBlock(".message-media-image-badge");
    expectBlockUses(badgeBlock, ["--media-overlay-foreground", "--media-overlay-background"]);
    expect(badgeBlock).toContain("color: var(--media-overlay-foreground);");
    expect(badgeBlock).toContain("background: var(--media-overlay-background);");

    const statusBlock = selectorBlock(".message-media-image-status");
    expectBlockUses(statusBlock, ["--media-overlay-foreground", "--media-overlay-background"]);
    expect(statusBlock).toContain("color: var(--media-overlay-foreground);");
    expect(statusBlock).toContain("background: var(--media-overlay-background);");

    const restingActionBlock = selectorBlock(".message-media-hover-action");
    expectBlockUses(restingActionBlock, ["--media-overlay-foreground", "--media-overlay-background"]);
    expect(restingActionBlock).toContain("color: var(--media-overlay-foreground);");
    expect(restingActionBlock).toContain("background: var(--media-overlay-background);");

    const popoverBlock = selectorBlock(".message-media-details-popover");
    expectBlockUses(popoverBlock, [
      "--media-overlay-foreground",
      "--media-overlay-background-strong"
    ]);
    expect(popoverBlock).toContain("color: var(--media-overlay-foreground);");
    expect(popoverBlock).toContain("background: var(--media-overlay-background-strong);");

    const closeBlock = selectorBlock(".message-media-details-close");
    expectBlockUses(closeBlock, ["--media-overlay-foreground"]);
    expect(closeBlock).toContain("color: var(--media-overlay-foreground);");
    expect(closeBlock).toContain("background: transparent;");

    const hoverActionBlock = groupedSelectorBlock(
      /\.message-media-hover-action:hover,\s*\.message-media-hover-action:focus-visible/,
      "media hover action hover/focus"
    );
    expectBlockUses(hoverActionBlock, ["--brand-contrast", "--brand"]);
    expect(hoverActionBlock).toContain("color: var(--brand-contrast);");
    expect(hoverActionBlock).toContain("background: var(--brand);");

    expectTokens([
      "--media-overlay-background",
      "--media-overlay-background-strong",
      "--media-overlay-foreground"
    ]);

    // Every rule reaching these selectors must keep the same foreground token.
    const colorsOn = (selector: string) => {
      const rules = [...css.matchAll(/(?<sel>[^{}]+)\{(?<body>[^}]*)\}/g)].filter((m) =>
        (m.groups?.sel ?? "")
          .split(",")
          .some((part) => part.trim() === selector)
      );
      return rules.flatMap((m) =>
        [...(m.groups?.body ?? "").matchAll(/(?:^|[;\s])color:\s*([^;]+);/g)].map((c) => c[1])
      );
    };
    for (const selector of [
      ".message-media-image-badge",
      ".message-media-image-status",
      ".message-media-hover-action",
      ".message-media-details-popover",
      ".message-media-details-close"
    ]) {
      expect(new Set(colorsOn(selector)), selector).toEqual(
        new Set(["var(--media-overlay-foreground)"])
      );
    }
    for (const selector of [
      ".message-media-hover-action:hover",
      ".message-media-hover-action:focus-visible"
    ]) {
      expect(new Set(colorsOn(selector)), selector).toEqual(new Set(["var(--brand-contrast)"]));
    }
  });

  // #2371: the badge, resting hover controls, details popover and its close
  // control draw on a dark pill over an arbitrary picture. `--brand-contrast`
  // is the colour for `--brand`, not for that pill, so each pair is resolved
  // per theme and composited over the same seven pictures the report measured.
  test("the image card's badge, hover controls and details popover clear 4.5:1 in both themes (#2371)", () => {
    const themeBlock = (selector: string) =>
      blockFor(
        new RegExp(`${escapeRegExp(selector)}\\s*\\{(?<body>[^}]*)\\}`),
        selector
      );
    const tokensOf = (body: string) =>
      new Map(
        [...body.matchAll(/--([\w-]+):\s*([^;]+);/g)].map((match) => [
          `--${match[1]!}`,
          match[2]!.trim()
        ])
      );
    const rootTokens = tokensOf(themeBlock(":root"));
    const resolve = (value: string, tokens: Map<string, string>): string => {
      const variable = /^var\(\s*(--[\w-]+)\s*(?:,\s*(.+))?\)$/.exec(value);
      if (!variable) {
        return value;
      }
      const resolved = tokens.get(variable[1]!) ?? rootTokens.get(variable[1]!);
      expect(resolved, variable[1]).toBeDefined();
      return resolve(resolved!, tokens);
    };
    type Rgba = readonly [number, number, number, number];
    const parseColor = (value: string): Rgba => {
      if (value === "transparent") {
        return [0, 0, 0, 0];
      }
      const hex = /^#([0-9a-f]{6})$/i.exec(value);
      if (hex) {
        const digits = hex[1]!;
        return [
          parseInt(digits.slice(0, 2), 16),
          parseInt(digits.slice(2, 4), 16),
          parseInt(digits.slice(4, 6), 16),
          1
        ];
      }
      const rgb = /^rgba?\(([^)]*)\)$/i.exec(value);
      expect(rgb, value).not.toBeNull();
      const parts = rgb![1]!.split(/[\s,/]+/).filter(Boolean);
      expect(parts.length, value).toBe(4);
      const channel = (part: string) =>
        part.endsWith("%") ? (Number(part.slice(0, -1)) / 100) * 255 : Number(part);
      const alpha = parts[3]!.endsWith("%")
        ? Number(parts[3]!.slice(0, -1)) / 100
        : Number(parts[3]);
      return [channel(parts[0]!), channel(parts[1]!), channel(parts[2]!), alpha];
    };
    const over = (foreground: Rgba, background: Rgba): Rgba => {
      const alpha = foreground[3];
      return [
        foreground[0] * alpha + background[0] * (1 - alpha),
        foreground[1] * alpha + background[1] * (1 - alpha),
        foreground[2] * alpha + background[2] * (1 - alpha),
        1
      ];
    };
    const luminance = (color: Rgba) => {
      const [r, g, b] = color.slice(0, 3).map((channel) => {
        const value = channel / 255;
        return value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    const contrast = (left: Rgba, right: Rgba) => {
      const [high, low] = [luminance(left), luminance(right)].sort((a, b) => b - a);
      return (high! + 0.05) / (low! + 0.05);
    };
    const declarationOf = (block: string, property: "color" | "background") =>
      new RegExp(`(?:^|[;\\s])${property}:\\s*([^;]+);`).exec(block)?.[1]?.trim();
    const colorOf = (block: string, property: "color" | "background") => {
      const declaration = declarationOf(block, property);
      expect(declaration, `${property} in ${block}`).toBeDefined();
      return declaration!;
    };
    const themes: ReadonlyArray<readonly [string, Map<string, string>]> = [
      ["light", rootTokens],
      [
        "dark",
        new Map([...rootTokens, ...tokensOf(themeBlock(':root[data-theme="dark"]'))])
      ],
      [
        "OS dark",
        new Map([
          ...rootTokens,
          ...tokensOf(themeBlock(':root:not([data-theme="light"])'))
        ])
      ]
    ];
    const pictures = [
      "#000000",
      "#0f1b2d",
      "#2d6fef",
      "#e5484d",
      "#808080",
      "#ffd700",
      "#ffffff"
    ];
    for (const [theme, tokens] of themes) {
      for (const selector of [
        ".message-media-image-badge",
        ".message-media-image-status",
        ".message-media-hover-action",
        ".message-media-details-popover"
      ]) {
        const block = selectorBlock(selector);
        const foreground = parseColor(resolve(colorOf(block, "color"), tokens));
        const pill = parseColor(resolve(colorOf(block, "background"), tokens));
        for (const picture of pictures) {
          const background = over(pill, parseColor(picture));
          const paintedText = over(foreground, background);
          expect(
            contrast(paintedText, background),
            `${theme} ${selector} over ${picture}`
          ).toBeGreaterThanOrEqual(4.5);
        }
      }

      const popoverBlock = selectorBlock(".message-media-details-popover");
      const closeBlock = selectorBlock(".message-media-details-close");
      const popoverPill = parseColor(resolve(colorOf(popoverBlock, "background"), tokens));
      const closeForeground = parseColor(resolve(colorOf(closeBlock, "color"), tokens));
      const closeBackground = parseColor(resolve(colorOf(closeBlock, "background"), tokens));
      for (const picture of pictures) {
        const background = over(closeBackground, over(popoverPill, parseColor(picture)));
        const paintedClose = over(closeForeground, background);
        expect(
          contrast(paintedClose, background),
          `${theme} .message-media-details-close over ${picture}`
        ).toBeGreaterThanOrEqual(4.5);
      }
    }

    // The pointing/focused button declares its own brand pair explicitly; the
    // light overlay foreground must not leak onto the brand fill.
    const hoverBlock = groupedSelectorBlock(
      /\.message-media-hover-action:hover,\s*\.message-media-hover-action:focus-visible/,
      "media hover action hover/focus"
    );
    const hoverForegroundToken = colorOf(hoverBlock, "color");
    const hoverBackgroundToken = colorOf(hoverBlock, "background");
    for (const [theme, tokens] of themes) {
      const hoverForeground = parseColor(resolve(hoverForegroundToken, tokens));
      const hoverBackground = parseColor(resolve(hoverBackgroundToken, tokens));
      expect(contrast(hoverForeground, hoverBackground), `${theme} hover action`).toBeGreaterThanOrEqual(
        4.5
      );
    }
  });

  test("keeps avatar circle sizes proportional to adjacent label text across densities", () => {
    const ratioMatch = css.match(/--avatar-label-ratio:\s*([\d.]+);/);
    expect(ratioMatch, "Expected --avatar-label-ratio").not.toBeNull();
    const ratio = Number(ratioMatch![1]);
    expect(ratio).toBeGreaterThanOrEqual(1.5);
    expect(ratio).toBeLessThanOrEqual(2.0);

    const fontSizes = new Map<string, number>();
    for (const match of css.matchAll(/(--font-size-[0-9a-z]+):\s*(\d+)px;/g)) {
      fontSizes.set(match[1], Number(match[2]));
    }
    const resolveFontSize = (tokenOrExpr: string): number => {
      const tokenMatch = tokenOrExpr.match(/var\((--font-size-[0-9a-z]+)\)/);
      expect(tokenMatch, `Expected --font-size-* token in ${tokenOrExpr}`).not.toBeNull();
      const px = fontSizes.get(tokenMatch![1]);
      expect(px, `Unknown font-size token ${tokenMatch![1]}`).toBeDefined();
      return px!;
    };
    const roundNearestEven = (px: number): number => Math.ceil((px - 1) / 2) * 2;

    expect(css).toContain(
      "--room-avatar-size: round(nearest, calc(var(--room-font-size) * var(--avatar-label-ratio)), 2px);"
    );
    expect(css).toContain(
      "--header-avatar-size: round(nearest, calc(var(--channel-title-font-size) * var(--avatar-label-ratio)), 2px);"
    );

    const roomItem = lastSelectorBlock(".room-item");
    expect(roomItem).toContain("font-size: var(--room-font-size);");
    expect(roomItem).toContain("min-height: var(--room-row-min-height);");
    expect(roomItem).toContain("var(--room-avatar-size)");
    expect(selectorBlock(".channel-title")).toContain("font-size: var(--channel-title-font-size);");
    expect(selectorBlock(".channel-avatar")).toContain("var(--header-avatar-size)");

    const densityOrder: number[] = [];
    for (const density of ["compact", "default", "comfortable"] as const) {
      const block = selectorBlock(`.desktop[data-density="${density}"]`);
      const roomFontMatch = block.match(/--room-font-size:\s*([^;]+);/);
      expect(roomFontMatch, `${density} --room-font-size`).not.toBeNull();
      const roomFontPx = resolveFontSize(roomFontMatch![1]);
      densityOrder.push(roomFontPx);
      const roomAvatarPx = roundNearestEven(roomFontPx * ratio);
      expect(roomAvatarPx / roomFontPx, `room-item (${density})`).toBeGreaterThanOrEqual(1.5);
      expect(roomAvatarPx / roomFontPx, `room-item (${density})`).toBeLessThanOrEqual(2.5);

      const messageAvatarMatch = block.match(/--message-avatar-size:\s*(\d+)px;/);
      expect(messageAvatarMatch, `${density} --message-avatar-size`).not.toBeNull();
      const messageAvatarPx = Number(messageAvatarMatch![1]);
      const bodyPx = fontSizes.get("--font-size-md")!;
      expect(messageAvatarPx / bodyPx, `message (${density})`).toBeGreaterThanOrEqual(1.5);
      expect(messageAvatarPx / bodyPx, `message (${density})`).toBeLessThanOrEqual(2.5);
    }
    expect(densityOrder[0]).toBeLessThan(densityOrder[1]);
    expect(densityOrder[1]).toBeLessThan(densityOrder[2]);

    const rootTitleMatch = css.match(/--channel-title-font-size:\s*([^;]+);/);
    expect(rootTitleMatch).not.toBeNull();
    const headerFontPx = resolveFontSize(rootTitleMatch![1]);
    const headerAvatarPx = roundNearestEven(headerFontPx * ratio);
    expect(headerAvatarPx / headerFontPx, "channel-title").toBeGreaterThanOrEqual(1.5);
    expect(headerAvatarPx / headerFontPx, "channel-title").toBeLessThanOrEqual(2.5);

    const narrowChannelTitle = blockFor(
      /@media\s+\(max-width:\s*760px\)\s*\{[\s\S]*?\.channel-title\s*\{(?<body>[^}]*)\}/,
      "narrow channel-title"
    );
    const narrowTitleMatch = narrowChannelTitle.match(/--channel-title-font-size:\s*([^;]+);/);
    expect(narrowTitleMatch).not.toBeNull();
    expect(narrowChannelTitle).toContain(
      "--header-avatar-size: round(nearest, calc(var(--channel-title-font-size) * var(--avatar-label-ratio)), 2px);"
    );
    const narrowHeaderFontPx = resolveFontSize(narrowTitleMatch![1]);
    const narrowHeaderAvatarPx = roundNearestEven(narrowHeaderFontPx * ratio);
    expect(narrowHeaderAvatarPx / narrowHeaderFontPx, "channel-title (<=760px)").toBeGreaterThanOrEqual(1.5);
    expect(narrowHeaderAvatarPx / narrowHeaderFontPx, "channel-title (<=760px)").toBeLessThanOrEqual(2.5);

    for (const [label, labelSelector, avatarSelector, explicitSizePx] of [
      ["account-tab", ".account-tab-label", ".account-tab-avatar", 22],
      ["pinned-event", ".pinned-event-main", ".pinned-event-avatar", 24],
      ["people-list", null, ".people-list-avatar", 32],
      ["space-members", null, ".space-members-avatar", 32],
      ["mention-option", null, ".mention-option-avatar", 28]
    ] as const) {
      const labelPx = labelSelector
        ? resolveFontSize(selectorBlock(labelSelector).match(/font-size:\s*([^;]+);/)![1])
        : fontSizes.get("--font-size-md")!;
      const avatarBlock = selectorBlock(avatarSelector);
      expect(avatarBlock, avatarSelector).toMatch(new RegExp(`${explicitSizePx}px`));
      const surfaceRatio = explicitSizePx / labelPx;
      expect(surfaceRatio, label).toBeGreaterThanOrEqual(1.5);
      expect(surfaceRatio, label).toBeLessThanOrEqual(2.5);
    }
  });

  test("text sizes and weights come from the type scale", () => {
    // 42 font sizes and 11 weights (up to 850) had grown one rule at a time,
    // so neighbouring labels differed by a pixel or by 50 units of weight and
    // nothing read as a clear step. Chrome text now takes one of seven sizes
    // and four weights. Exempt: avatar initials (sized from their circle),
    // emoji and SAS glyphs (picture sizes, not text), em sizes relative to
    // their own text, and the density overrides.
    const scale = new Map([
      ["--font-size-2xs", "11px"],
      ["--font-size-xs", "12px"],
      ["--font-size-sm", "13px"],
      ["--font-size-md", "16px"],
      ["--font-size-lg", "18px"],
      ["--font-size-xl", "20px"],
      ["--font-size-2xl", "24px"]
    ]);
    for (const [token, value] of scale) {
      expect(css).toContain(`${token}: ${value};`);
    }
    for (const [token, value] of [
      ["--font-weight-regular", "400"],
      ["--font-weight-medium", "500"],
      ["--font-weight-semibold", "600"],
      ["--font-weight-bold", "700"]
    ]) {
      expect(css).toContain(`${token}: ${value};`);
    }
    const exempt = /avatar|invite-row-icon|invite-preview-icon|emoji-picker-item|trust-sas-item|data-density/;
    const textSizeTokens = [
      "--nav-badge-font-size",
      "--room-count-font-size",
      "--room-font-size",
      "--channel-title-font-size",
      "--tooltip-font-size",
      "--receipt-row-font-size",
      "--receipt-tooltip-font-size"
    ];
    for (const token of textSizeTokens) {
      expect(css, token).toMatch(new RegExp(`${escapeRegExp(token)}: var\\(--font-size-[0-9a-z]+\\);`));
      for (const match of css.matchAll(new RegExp(`${escapeRegExp(token)}:\\s*([^;]+);`, "g"))) {
        expect(match[1], token).toMatch(/^var\(--font-size-[0-9a-z]+\)$/);
      }
    }
    const offScale: string[] = [];
    for (const match of css.matchAll(/(?<sel>[^{}]+)\{(?<body>[^{}]*)\}/g)) {
      const selector = (match.groups?.sel ?? "").replace(/\/\*[\s\S]*?\*\//g, "").trim();
      if (exempt.test(selector) || selector.startsWith(":root")) {
        continue;
      }
      const body = match.groups?.body ?? "";
      for (const [, value] of body.matchAll(/(?:^|[\s;])font-size:\s*([^;]+);/g)) {
        const ok =
          /^var\(--font-size-[0-9a-z]+\)$/.test(value) ||
          textSizeTokens.some((token) => value === `var(${token})`) ||
          /^[\d.]+em$/.test(value) ||
          value === "inherit";
        if (!ok) offScale.push(`${selector}: font-size ${value}`);
      }
      for (const [, value] of body.matchAll(/(?:^|[\s;])font:\s*([^;]+);/g)) {
        if (value !== "inherit") {
          offScale.push(`${selector}: font ${value}`);
        }
      }
      for (const [, value] of body.matchAll(/(?:^|[\s;])font-weight:\s*([^;]+);/g)) {
        if (!/^var\(--font-weight-[a-z]+\)$/.test(value) && value !== "inherit") {
          offScale.push(`${selector}: font-weight ${value}`);
        }
      }
    }
    expect(offScale).toEqual([]);
  });

  test("sidebar sort controls read as a compact secondary control row", () => {
    const categoryBlock = selectorBlock(".room-list-category");
    const sortBlock = selectorBlock(".room-list-sort");
    const sortLabelBlock = selectorBlock(".room-list-sort-label");
    const sortButtonBlock = selectorBlock(".room-list-sort-button");
    const selectedSortButtonBlock = selectorBlock(".room-list-sort-button.is-selected");

    expect(categoryBlock).toContain("grid-template-columns: repeat(2, minmax(0, 1fr));");
    expect(categoryBlock).toContain("padding: 3px;");
    expect(sortBlock).toContain("grid-template-columns: auto minmax(0, 1fr) minmax(0, 1fr);");
    expect(sortBlock).toContain("padding: 2px;");
    expect(sortBlock).toContain("background: transparent;");
    expect(sortLabelBlock).toContain("font-size: var(--font-size-2xs);");
    expect(sortLabelBlock).toContain("font-weight: var(--font-weight-bold);");
    expect(sortButtonBlock).toContain("min-height: 24px;");
    expect(sortButtonBlock).toContain("font-size: var(--font-size-2xs);");
    expect(sortButtonBlock).toContain("font-weight: var(--font-weight-bold);");
    expect(selectedSortButtonBlock).toContain("color: var(--brand);");
    expect(selectedSortButtonBlock).toContain("background: var(--brand-weak);");
    expect(selectedSortButtonBlock).not.toContain("var(--brand-contrast)");
  });

  test("formatted message lists use compact chat-message spacing", () => {
    const formattedBodyBlock = selectorBlock(".message-body.message-formatted-body");
    const listBlock = groupedSelectorBlock(
      /\.message-body\.message-formatted-body > ul,\s*\.message-body\.message-formatted-body > ol/,
      "formatted list block"
    );
    const listItemBlock = selectorBlock(".message-body.message-formatted-body li");

    expect(formattedBodyBlock).toContain("display: block;");
    expect(formattedBodyBlock).not.toContain("display: grid;");
    expect(formattedBodyBlock).not.toContain("gap:");
    expect(listBlock).toContain("margin-block: 2px;");
    expect(listBlock).toContain("padding-inline-start: 18px;");
    expect(listItemBlock).toContain("margin-block: 1px;");
    expect(listItemBlock).toContain("line-height: 1.42;");
  });

  test("read marker stays a compact timeline divider", () => {
    const markerBlock = selectorBlock(".read-marker");

    expect(markerBlock).toContain("min-height: 18px;");
    expect(markerBlock).toContain("margin: 4px 0;");
    expect(markerBlock).toContain("gap: 8px;");
    expect(markerBlock).toContain("font-size: var(--font-size-2xs);");
  });

  test("compact continuation styling stays density-scoped and accessible", () => {
    const compactMessageBlock = selectorBlock('.desktop[data-density="compact"] .message');
    const continuationBlock = selectorBlock(
      '.desktop[data-density="compact"] .message.is-continuation'
    );
    const avatarBlock = selectorBlock(
      '.desktop[data-density="compact"] .message.is-continuation > .avatar'
    );
    const senderBlock = selectorBlock(
      '.desktop[data-density="compact"] .message.is-continuation .sender'
    );
    const srOnlyBlock = selectorBlock(".sr-only");

    expect(compactMessageBlock).toContain("padding-block: 6px;");
    expect(continuationBlock).toContain("padding-block-start: 2px;");
    expect(avatarBlock).toContain("visibility: hidden;");
    expect(senderBlock.replace(/\\s+/g, " ").trim()).toBe(
      srOnlyBlock.replace(/\\s+/g, " ").trim()
    );
    expect(css).not.toContain('.desktop[data-density="default"] .message.is-continuation');
    expect(css).not.toContain(
      '.desktop[data-density="comfortable"] .message.is-continuation'
    );
  });

  test("activity row time is a fixed flush-right non-wrapping column (#2582)", () => {
    expect(selectorBlock(".activity-row-body")).toContain("flex: 1 1 auto;");
    const timeBlock = selectorBlock(".activity-row-time");
    expect(timeBlock).toContain("flex: 0 0 auto;");
    expect(timeBlock).toContain("margin-inline-start: auto;");
    expect(timeBlock).toContain("font-variant-numeric: tabular-nums;");
    expect(timeBlock).toContain("white-space: nowrap;");
  });

  test("avatar and receipt fixed geometry use named tokens", () => {
    expectBlockUses(selectorBlock(".room-avatar"), ["--room-avatar-size", "--room-avatar-font-size"]);
    const activityAvatarImageBlock = selectorBlock(".activity-row-avatar img");
    expect(activityAvatarImageBlock).toContain("width: 100%");
    expect(activityAvatarImageBlock).toContain("height: 100%");
    expect(activityAvatarImageBlock).toContain("object-fit: cover");
    expectBlockUses(selectorBlock(".message"), ["--message-avatar-column-inline-size"]);
    expectBlockUses(selectorBlock(".avatar"), ["--message-avatar-size", "--message-avatar-font-size"]);
    expectBlockUses(selectorBlock(".directory-result"), ["--directory-avatar-size"]);
    expectBlockUses(selectorBlock(".directory-result-avatar"), [
      "--directory-avatar-size",
      "--directory-avatar-font-size"
    ]);
    expectBlockUses(selectorBlock(".thread-reply"), ["--thread-reply-avatar-column-inline-size"]);
    expect(css).toContain("--thread-reply-avatar-column-inline-size: var(--avatar-compact-size);");
    expect(selectorBlock(".invite-row")).toContain("grid-template-columns: 32px minmax(0, 1fr);");
    expectBlockUses(selectorBlock(".thread-reply .avatar"), [
      "--avatar-compact-size",
      "--avatar-compact-radius",
      "--avatar-compact-font-size"
    ]);
    expectBlockUses(
      blockFor(
        /@media\s+\(max-width:\s*760px\)\s*\{[\s\S]*?\.avatar\s*\{(?<body>[^}]*)\}/,
        "compact avatar"
      ),
      ["--avatar-compact-size", "--avatar-compact-radius", "--avatar-compact-font-size"]
    );
    expectBlockUses(
      blockFor(
        /@media\s+\(max-width:\s*760px\)\s*\{[\s\S]*?\.directory-result-avatar\s*\{(?<body>[^}]*)\}/,
        "compact directory avatar"
      ),
      ["--directory-avatar-compact-size", "--directory-avatar-compact-font-size"]
    );
  });

  test("receipt row and tooltip sizing use fixed-format tokens", () => {
    const timelineViewBlock = selectorBlock(".timeline-view");
    expect(timelineViewBlock).toContain("overflow-x: hidden");
    const receiptBlock = selectorBlock(".message-receipts");
    expectBlockUses(receiptBlock, [
      "--receipt-row-gap",
      "--receipt-row-min-block-size",
      "--receipt-row-font-size"
    ]);
    expect(receiptBlock).toContain("max-inline-size: 100%");
    expect(receiptBlock).toContain("inline-size: fit-content");
    expect(receiptBlock).toContain("margin-inline-start: auto");
    expectBlockUses(selectorBlock(".message-receipts:focus-visible"), [
      "--receipt-focus-outline-width",
      "--receipt-focus-outline-offset"
    ]);
    expectBlockUses(selectorBlock(".receipt-avatars"), ["--receipt-avatar-stack-min-inline-size"]);
    expectBlockUses(
      groupedSelectorBlock(/\.receipt-reader-avatar,\s*\.receipt-overflow/, "receipt avatars"),
      [
        "--receipt-avatar-size",
        "--receipt-avatar-overlap",
        "--receipt-avatar-border-width",
        "--receipt-avatar-font-size"
      ]
    );
    expectBlockUses(lastSelectorBlock(".receipt-overflow"), [
      "--receipt-overflow-min-inline-size",
      "--receipt-overflow-padding-inline"
    ]);
    // #314: the reader popup is a viewport-fixed floating panel, so offset and
    // the hover transition tokens no longer belong to this block. The tokens
    // stay defined; the who-reacted list is the same popup (#2249).
    // #2098: the width cap is this block's own now — the popup is sized from
    // its content (`inline-size: max-content`) up to these two tokens.
    const readerPopupBlock = selectorBlock(".receipt-tooltip");
    expect(readerPopupBlock).toContain("position: fixed");
    expectBlockUses(readerPopupBlock, [
      "--receipt-tooltip-z-index",
      "--receipt-tooltip-gap",
      "--receipt-tooltip-max-inline-size",
      "--receipt-tooltip-max-viewport-inline-size",
      "--receipt-tooltip-padding-block",
      "--receipt-tooltip-padding-inline",
      "--receipt-tooltip-font-size"
    ]);
    for (const rowLocalOnly of [
      "--receipt-tooltip-offset-block",
      "--receipt-tooltip-translate-block",
      "--motion-tooltip-duration"
    ]) {
      expect(readerPopupBlock).not.toContain(rowLocalOnly);
    }
  });

  test("hover actions float over the row instead of the timestamp flow", () => {
    const block = selectorBlock(".message > .message-actions-floating");
    expect(block).toContain("position: absolute");
    expectBlockUses(block, [
      "--message-actions-z-index",
      "--message-actions-inset-block",
      "--message-actions-inset-inline",
      "--message-actions-gap",
      "--message-actions-padding"
    ]);
    // The row is the positioning context, so the pill stays inside the pane.
    expect(selectorBlock(".message")).toContain("position: relative");
  });

  test("a notice row is one muted inline line, not a message box (#2041)", () => {
    const row = selectorBlock(".message.message-notice-row");
    expect(row).toContain("font-size: var(--font-size-xs)");
    expect(row).toContain("line-height: 1.45");
    // Tighter than a message row's 6 / 10 / 14, and ordered the same way, so a
    // notice follows the density scale instead of adding a fourth one.
    const padding = (density: string | null) => {
      const block =
        density === null
          ? selectorBlock(".message.message-notice-row")
          : selectorBlock(`.desktop[data-density="${density}"] .message.message-notice-row`);
      const match = block.match(/padding-block:\s*(\d+)px/);
      expect(match, `padding-block for ${density ?? "default"}`).not.toBeNull();
      return Number(match![1]);
    };
    const [compactNotice, standardNotice, comfortableNotice] = [
      padding("compact"),
      padding(null),
      padding("comfortable")
    ];
    expect(compactNotice).toBeLessThan(standardNotice);
    expect(standardNotice).toBeLessThan(comfortableNotice);
    expect(comfortableNotice).toBeLessThan(14);
    // The heading and the body share one line, so neither may be a block box.
    expect(selectorBlock(".message-notice-row .message-heading")).toContain("display: inline-flex");
    const body = selectorBlock(".message-notice-row > .message-main > .message-body");
    expect(body).toContain("display: inline");
    expect(body).toContain("margin: 0");
    expect(body).toContain("font-size: var(--font-size-xs)");
    for (const box of ["border", "background", "box-shadow"]) {
      expect(body).not.toContain(`${box}:`);
    }
    // The two controls a notice keeps sit on the line, not in a hover bar.
    const controls = selectorBlock(".message-notice-controls");
    expect(controls).toContain("display: inline-flex");
    expect(controls).toContain("vertical-align: text-bottom");
    const control = selectorBlock(".message-notice-controls .message-action");
    // Visible without hover, so it has to clear the 3:1 non-text contrast floor
    // and the 24px target size.
    expect(control).toContain("opacity: 0.75");
    expect(control).toContain("width: 24px");
    expect(control).toContain("height: 24px");
    expect(css).not.toContain(".message-actions-notice");
    // No fourth density scale: the notice row only reads the shared attributes.
    expect(css).not.toContain('data-density="notice"');
  });

  test("message source dialog stays above other overlays and exposes labeled copy buttons", () => {
    const dialogBlock = selectorBlock(".message-source-dialog");
    expect(dialogBlock).toContain("position: fixed");
    expect(dialogBlock).toContain("z-index: 120");
    expect(selectorBlock(".message-source-copy")).toContain("inline-size: auto");
  });

  test("the shared image viewer keeps one top-level layer and its action menu above it", () => {
    // #1810: the timeline lightbox and the gallery dialog converged on the
    // gallery viewer, so its backdrop is the only image-viewer layer left.
    const overlayBlock = selectorBlock(".media-viewer-backdrop");
    expect(overlayBlock).toContain("position: fixed");
    expect(
      groupedSelectorBlock(
        /\.media-viewer-menu,\s*\.media-viewer-forward-menu/,
        "media viewer menus"
      )
    ).toContain("position: absolute");
    expect(selectorBlock(".media-viewer-menu-item")).toContain(
      "grid-template-columns: 22px minmax(0, 1fr);"
    );
    expect(css).not.toContain(".timeline-media-viewer");
  });

  test("app grid exposes separate resize handles for the room list and right panel", () => {
    expect(selectorBlock(".app-grid")).toContain("--right-panel-width");
    expect(css).toContain(".app-grid-resizer");
    expect(css).toContain(".app-grid-right-resizer");
    expect(appSource).toContain("beginSidebarResize");
    expect(appSource).toContain("beginRightPanelResize");
    expect(appSource).toContain('aria-label={t("workspace.resizeRightPanel")}');
  });

  test("account content inherits its containing block beneath the persistent shell", () => {
    const root = groupedSelectorBlock(/\.desktop,\s*\.account-tab-shell/, "desktop roots");
    expect(root).toContain("block-size: 100%;");
    expect(root).toContain("min-block-size: 0;");
    expect(root).not.toMatch(/(?:height|min-height|block-size):\s*100(?:d)?vh/);
    expect(lastSelectorBlock(".account-tab-shell")).toContain("block-size: 100vh;");
  });

  test("the composer math switch never renders hover as the ON state", () => {
    // #453: hover, :focus-visible and the checked state all shared one brand-fill
    // rule, so pointing at an OFF switch made it look ON and the control read as
    // an insert-LaTeX action instead of a toggle. Keep the two treatments apart.
    const hoverBlock = selectorBlock(".composer-math-toggle:hover");
    const checkedBlock = selectorBlock('.composer-math-toggle[aria-checked="true"]');
    expect(hoverBlock).toBeTruthy();
    expect(checkedBlock).toBeTruthy();
    expect(hoverBlock).not.toEqual(checkedBlock);
    // Only the checked state may claim the brand fill.
    expect(hoverBlock).not.toContain("var(--brand-weak)");
    expect(checkedBlock).toContain("var(--brand-weak)");
    // The state must be visible at rest, not only through colour.
    expect(css).toContain(".composer-math-switch-track");
    expect(css).toContain(".composer-math-switch-thumb");
    expect(css).toContain(
      '.composer-math-toggle[aria-checked="true"] .composer-math-switch-thumb'
    );
  });

  test("the Profile picture fills its avatar circle (#1540)", () => {
    const rule = /\.profile-large-avatar img\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(rule).toContain("inline-size: 100%");
    expect(rule).toContain("block-size: 100%");
    expect(rule).toContain("object-fit: cover");
  });

  test("a mention pill has no underline in a message or in a reply quote (#1960)", () => {
    // #1960: a pill is an `<a>`, so the browser's own link rule underlines it
    // wherever no author rule removes the decoration. Only the message body had
    // one (#1328), so the same pill was plain in its message and underlined in
    // the quote below it. The pill owns that now, and the formatted-body link
    // rule excludes the pill so its higher specificity cannot put it back.
    expect(selectorBlock(".message-mention-pill")).toContain("text-decoration: none");
    const bodyLink = selectorBlock(
      ".message-body.message-formatted-body a:not(.message-mention-pill)"
    );
    expect(bodyLink).toContain("text-decoration: underline");
  });

  test("only an openable reply quote gains pointer, hover, active, and focus states (#1592)", () => {
    const openable = selectorBlock(".reply-quote.is-openable");
    expect(openable).toContain("cursor: pointer");
    expect(selectorBlock(".reply-quote.is-openable:hover")).toContain("background:");
    expect(selectorBlock(".reply-quote.is-openable:active")).toContain("background:");
    expect(
      selectorBlock(".reply-quote.is-openable:has(.reply-quote-link:focus-visible)")
    ).toContain("outline:");
    // The sender line is the single link; the preview body is never wrapped.
    expect(selectorBlock(".reply-quote-link")).toContain("text-decoration: none");
  });

  test("secondary, primary, and toggle controls share one interaction contract (#1599)", () => {
    // Neutral controls darken their own surface; hover never turns a secondary
    // button into a brand-filled primary action.
    const neutralHover = selectorBlock(
      ".room-share-link-button:hover,\n.room-status-badge-link:hover"
    );
    expect(neutralHover).toContain("var(--surface-hover)");
    expect(neutralHover).not.toContain("var(--brand)");
    expect(selectorBlock(".message-send-action:hover")).toContain("var(--surface-hover)");

    // A press darkens the same surface one step further; it never jumps to a
    // different fill than the control's own idle/hover treatment.
    expect(
      selectorBlock(".room-share-link-button:active,\n.room-status-badge-link:active")
    ).toContain("background:");
    expect(selectorBlock(".message-send-action:active")).toContain("background:");
    expect(selectorBlock(".settings-toggle-row:active")).toContain("background:");
    expect(selectorBlock(".access-choice-item:active")).toContain("background:");
    expect(selectorBlock(".profile-settings-action:active:not(:disabled)")).toContain(
      "background:"
    );

    // A primary action is the only neutral-sized control that fills with brand,
    // and its hover has its own darker brand step.
    expect(selectorBlock(".profile-settings-action.is-primary")).toContain("var(--brand)");
    expect(
      lastSelectorBlock(".profile-settings-action.is-primary:hover:not(:disabled)")
    ).toContain("var(--brand-hover)");

    // A selected toggle and a selected radio card both use the same weak brand
    // fill; hover on an unselected control stays neutral.
    expect(lastSelectorBlock('.settings-toggle-row[aria-checked="true"]')).toContain(
      "var(--brand-weak)"
    );
    expect(lastSelectorBlock(".composer-math-toggle:hover")).not.toContain("var(--brand-weak)");
    expect(lastSelectorBlock('.composer-math-toggle[aria-checked="true"]')).toContain(
      "var(--brand-weak)"
    );
    expect(lastSelectorBlock('.access-choice-item[data-selected="true"]')).toContain(
      "var(--brand-weak)"
    );

    // A static status summary must not paint a button chip around itself.
    expect(selectorBlock(".room-status-badge")).toContain("background: transparent");
    expect(selectorBlock(".room-status-badge.room-status-badge-link")).toContain(
      "var(--surface)"
    );
  });

  test("a timeline reply-quote preview fits the whole image, centered (#1874)", () => {
    // The preview box clamps an extreme panorama to 3:1, so a wide formula
    // or screenshot must scale down inside it rather than lose its sides.
    const image = lastSelectorBlock(".reply-quote-thumbnail.is-timeline .reply-quote-thumbnail-image");
    expect(image).toContain("object-fit: contain");
    expect(image).toContain("object-position: center");
  });

  test("the Send icon carries a sub-pixel optical correction (#2014)", () => {
    // #2014: the Lucide paper plane's mass sits ~1.3px right and up of its box
    // centre, so a box the grid centres still reads as an up-right icon. The
    // correction moves the icon only, so the button's own centring must stay:
    // nudging the frame instead is the regression this pins.
    expect(selectorBlock(".send-button")).toContain("place-items: center;");
    expect(selectorBlock(".send-button")).not.toContain("transform:");

    expect(selectorBlock(".send-button svg")).toContain("transform: translate(-1px, 1px);");
  });

  test("fixed Lucide icon sizes stay centralized in ICON_SIZE", () => {
    expect(uiSharedSource).toContain("const ICON_SIZE");
    // No icon-rendering module may hard-code a numeric `size={N}`; all fixed sizes
    // must come from ICON_SIZE. After the Phase 2d split this scans the moved
    // component modules too, not only App.tsx.
    for (const [name, source] of iconRenderingSources) {
      expect(source, `${name} should not hard-code Lucide icon sizes`).not.toMatch(
        /size=\{\d+\}/
      );
    }
  });

  test("the diagnostics status keeps a fixed slot and only the preview scrolls (#2038)", () => {
    // #2038: the status row used to be inserted on copy/save, growing the modal
    // past its height cap and adding an outer scrollbar that clipped the buttons.
    const dialogSource = readFileSync(new URL("./components/dialogs.tsx", import.meta.url), "utf8");
    expect(dialogSource).toMatch(/<p className="diagnostics-status" role="status">/);
    expect(dialogSource).not.toMatch(/statusMessageId \? \(\s*<p className="diagnostics-status"/);

    const dialog = selectorBlock(".diagnostics-dialog");
    expect(dialog).toContain("overflow: hidden;");
    expect(dialog).toContain("grid-template-rows: auto auto minmax(0, 1fr) auto auto;");

    expect(selectorBlock(".diagnostics-status")).toMatch(/block-size: \d+px;/);
    const output = selectorBlock(".diagnostics-output");
    expect(output).toContain("min-block-size: 0;");
    expect(output).toContain("overflow: auto;");
  });

  test("mention pills unify timeline and composer geometry and clear 4.5:1 in both themes", () => {
    const timelinePill = selectorBlock(".message-mention-pill");
    const composerPill = selectorBlock(".composer-inline-mention");
    for (const shared of [
      "font-size: 0.92em;",
      "font-weight: var(--font-weight-semibold);",
      "border: 0;",
      "border-radius: var(--r-pill);",
      "color: var(--mention-pill-text);",
      "background: var(--mention-pill-bg);",
      "vertical-align: text-top;"
    ]) {
      expect(timelinePill, `.message-mention-pill missing ${shared}`).toContain(shared);
      expect(composerPill, `.composer-inline-mention missing ${shared}`).toContain(shared);
    }

    const linkHover = selectorBlock("a.message-mention-pill:hover");
    expect(linkHover).toContain("background: var(--mention-pill-bg-hover);");
    expect(selectorBlock("a.message-mention-pill:focus-visible")).toContain("outline:");
    const roomPill = selectorBlock('.message-mention-pill[data-mention-room="true"]');
    expectBlockUses(roomPill, ["--room-mention-pill-text", "--room-mention-pill-bg"]);

    const lum = (hex: string) => {
      const [r, g, b] = [1, 3, 5].map((i) => {
        const c = parseInt(hex.slice(i, i + 2), 16) / 255;
        return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    const ratio = (a: string, b: string) => {
      const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x);
      return (hi! + 0.05) / (lo! + 0.05);
    };
    const themeBlocks = [
      ["light", blockFor(/:root\s*\{(?<body>[^}]*)\}/, ":root")],
      ["dark", blockFor(/:root\[data-theme="dark"\]\s*\{(?<body>[^}]*)\}/, "dark")],
      ["OS dark", blockFor(/:root:not\(\[data-theme="light"\]\)\s*\{(?<body>[^}]*)\}/, "OS dark")]
    ] as const;
    for (const [themeName, block] of themeBlocks) {
      const token = (name: string) => {
        const match = block.match(new RegExp(`${escapeRegExp(name)}:\\s*(#[0-9a-fA-F]{6});`));
        expect(match, `${themeName} ${name}`).not.toBeNull();
        return match![1]!;
      };
      expect(
        ratio(token("--mention-pill-text"), token("--mention-pill-bg")),
        `${themeName} mention pill rest`
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        ratio(token("--mention-pill-text"), token("--mention-pill-bg-hover")),
        `${themeName} mention pill hover`
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        ratio(token("--room-mention-pill-text"), token("--room-mention-pill-bg")),
        `${themeName} @room pill rest`
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        ratio(token("--room-mention-pill-text"), token("--room-mention-pill-bg-hover")),
        `${themeName} @room pill hover`
      ).toBeGreaterThanOrEqual(4.5);
    }
  });

  test("bubbles, reaction pills, and floating tooltips share consistent surface and elevation tokens", () => {
    const reaction = selectorBlock(".reaction-pill");
    expect(reaction).toContain("background: var(--surface);");
    expect(reaction).toContain("border-radius: var(--r-pill);");
    expect(selectorBlock(".reaction-pill:hover:not(:disabled)")).toContain(
      "background: var(--surface-hover);"
    );
    const activeReaction = selectorBlock('.reaction-pill[data-reacted-by-me="true"]');
    expect(activeReaction).toContain("background: var(--mention-pill-bg);");
    expect(activeReaction).toContain("color: var(--mention-pill-text);");
    expect(selectorBlock('.reaction-pill[data-reacted-by-me="true"]:hover:not(:disabled)')).toContain(
      "background: var(--mention-pill-bg-hover);"
    );

    const threadChip = selectorBlock(".thread-summary-chip");
    expect(threadChip).toContain("background: var(--surface);");
    expect(threadChip).toContain("border-radius: var(--r-pill);");
    expect(selectorBlock(".thread-summary-chip:hover")).toContain("background: var(--surface-hover);");

    const tooltip = selectorBlock(".tooltip-bubble");
    expect(tooltip).toContain("background: var(--surface-raised);");
    expect(tooltip).toContain("border-radius: var(--r-md);");
    expect(tooltip).toContain("box-shadow: var(--bubble-shadow);");
    expect(tooltip).toContain("font-weight: var(--font-weight-medium);");

    const receiptTooltip = selectorBlock(".receipt-tooltip");
    expect(receiptTooltip).toContain("background: var(--surface-raised);");
    expect(receiptTooltip).toContain("border-radius: var(--r-md);");
    expect(receiptTooltip).toContain("box-shadow: var(--bubble-shadow);");

    expect(css).not.toMatch(/var\(--(?:radius-|surface-muted|bg\b)/);
  });

  test("numeric unread and invite badges keep circular single-digit proportions without breaking existing color semantics", () => {
    expect(css).toMatch(/\*\s*,\s*\*::before\s*,\s*\*::after\s*\{\s*box-sizing:\s*border-box;\s*\}/);

    for (const selector of [
      ".workspace-button[data-count]::after",
      ".workspace-home-button[data-invite-count]::before",
      ".workspace-header-badge",
      ".channel-actions .icon-button[data-count]::after"
    ]) {
      const block = selectorBlock(selector);
      expect(block, selector).toContain("display: inline-grid;");
      expect(block, selector).toContain("place-items: center;");
      expect(block, selector).toContain("font-variant-numeric: tabular-nums;");
      expect(block, selector).toContain("line-height: 1;");
    }

    expect(selectorBlock(".workspace-button[data-count]::after")).toContain("background: var(--danger);");
    expect(selectorBlock(".channel-actions .icon-button[data-count]::after")).toContain("background: var(--danger);");
    expect(selectorBlock(".account-tab-unread")).toContain("background: var(--danger);");
    expect(selectorBlock(".thread-summary-chip .thread-summary-unread-badge")).toContain(
      "background: var(--danger);"
    );

    const roomCount = selectorBlock(".room-count:not(:empty)");
    expect(roomCount).toContain("display: inline-flex;");
    expect(roomCount).toContain("font-variant-numeric: tabular-nums;");
    expect(roomCount).toContain("line-height: 1;");
    expect(roomCount).toContain("background: var(--danger);");

    const sectionCount = selectorBlock(".section-unread-count");
    expect(sectionCount).toContain("display: inline-flex;");
    expect(sectionCount).toContain("line-height: 1;");
    expect(sectionCount).toContain("background: var(--danger);");

    expect(css).not.toMatch(/\.workspace-access-badge\s*,\s*\.workspace-header-badge\s*\{[^}]*border:\s*1px solid var\(--line\)/);
  });
});
