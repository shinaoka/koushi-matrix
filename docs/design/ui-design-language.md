# Koushi — UI/UX Design Language (v1)

Status: design reference for implementers. Date: 2026-07-09.

This document defines the visual + interaction design language for
Koushi, the Element-like Matrix desktop client: a **white-first shell** with
blue reserved for meaningful accents, **light + dark** themes, and an
**Element-aligned navigation/menu structure**. It is the design source other
implementation agents follow so the UI is consistent and they do not have to
re-derive look-and-feel per surface.

Mockups (open in a browser or any SVG viewer):
- `docs/design/palette.svg` — semantic tokens, light + dark.
- `docs/design/ui-shell-light.svg` — full shell, light. This artifact predates
  the 2026-07-09 white-shell recolor and is stale until regenerated.
- `docs/design/ui-shell-dark.svg` — full shell, dark. This artifact predates
  the 2026-07-09 neutral dark recolor and is stale until regenerated.

Proposal mockups for open issues sit beside them and are not design language:
- `docs/design/sidebar-section-fold-mock.svg` (`.png` beside it) — current vs
  proposed sidebar section fold control for #1387; #1486 later moved that control
  from between create and options to next to the heading's collapse chevron.
  Synthetic data only.
- `docs/design/sidebar-section-fold-placement-mock.svg` (`.png` beside it) —
  where that fold control sits in the heading for #1486: between create and
  options (current) vs next to the heading's collapse chevron (proposed).
  Synthetic data only.

## 0. Relationship to canon (binding)

This is a *design* document; it does not override the rule book.
- Headless-first, Rust-owned product state still holds (REPOSITORY_RULES,
  `docs/architecture/*`, Issue #1). This doc governs **presentation only**:
  CSS tokens, layout, component look, and ephemeral interaction affordances.
  Selection/unread/thread/composer **semantics** remain Rust-owned state, not
  re-invented in CSS/React.
- **No Element assets.** Do not copy Element CSS, icons, sounds, fonts, brand,
  or its green palette. Behaviors may be reimplemented independently; note in
  code when a behavior is inspired by Element UX.
- User-visible text goes through the i18n catalog (`src/i18n/messages.ts`), not
  literals. New labels add catalog entries.

## 1. Principles

1. **White shell, limited blue.** The app chrome is white to pale neutral gray
   in light mode. Blue (`--brand`) remains the product accent for primary
   buttons, links, unread badges, focus rings, toggles, and the selected-space
   indicator; it is not the default rail, row selection, hover, or avatar color.
2. **Hash-distributed avatars.** Fallback avatars use eight stable colors
   derived from a Matrix room/user/space ID where available, otherwise the
   display label. Blue is one avatar color, not the whole avatar system.
3. **Calm chrome, legible content.** Rail/sidebar are quiet; the timeline is the
   brightest surface. Content (messages) has the highest contrast.
4. **Token-driven theming.** Every color is a CSS custom property; light/dark
   differ only in token values, never in component markup.
5. **Element-aligned IA, original identity.** Match Element's menu *structure*
   and information architecture; do not match its colors or assets.
6. **Direction-agnostic, translation-tolerant.** Logical CSS properties, `dir`
   aware, no fixed-width labels.

## 2. Design tokens

Tokens live in `apps/desktop/src/styles.css` as CSS custom properties on
`:root` (light) and `:root[data-theme="dark"]` (dark). See `palette.svg`.

| token | role | light | dark |
| --- | --- | --- | --- |
| `--brand` | primary action / active / link | `#2D6FEF` | `#5C8DF6` |
| `--brand-hover` | hover/pressed brand | `#1F59D0` | `#79A2F8` |
| `--brand-weak` | subtle brand chip bg | `#E7F0FE` | `#1B2942` |
| `--brand-contrast` | text/icon on `--brand` | `#FFFFFF` | `#0A111F` |
| `--rail` | space rail bg | `#F7F8FA` | `#151719` |
| `--rail-item` | inactive rail tile | `#E9ECF1` | `#23262B` |
| `--sidebar` | room-list bg | `#FAFBFC` | `#191C20` |
| `--surface` | timeline / main bg | `#FFFFFF` | `#1E2126` |
| `--surface-hover` | row hover | `#F2F4F6` | `#26292F` |
| `--selected` | selected-row bg | `#E9ECF0` | `#2A2E34` |
| `--text` | primary text | `#171B21` | `#E6ECF5` |
| `--text-muted` | secondary text | `#5F6B7A` | `#93A0B4` |
| `--text-faint` | tertiary / placeholder | `#8A94A3` | `#5B6B82` |
| `--line` | borders / dividers | `#E5E8EC` | `#2E3238` |
| `--unread` | unread count badge | `#2D6FEF` | `#5C8DF6` |
| `--mention` / `--danger` | mention dot / destructive | `#E5484D` | `#F2575C` |
| `--success` | presence online / success | `#1A9E6C` | `#34B988` |
| `--warning` | warning | `#C98A1B` | `#E0A53A` |
| `--avatar-1` | avatar blue tint | `#E5EEFF` | `#0B2350` |
| `--avatar-1-text` | avatar blue initial | `#1F4FBF` | `#8DB3FF` |
| `--avatar-2` | avatar teal tint | `#D9F3EE` | `#00302B` |
| `--avatar-2-text` | avatar teal initial | `#0A6158` | `#4FC7B6` |
| `--avatar-3` | avatar violet tint | `#F1EFFF` | `#22006A` |
| `--avatar-3-text` | avatar violet initial | `#5D26CD` | `#AD9CFE` |
| `--avatar-4` | avatar magenta tint | `#FFECF0` | `#450018` |
| `--avatar-4-text` | avatar magenta initial | `#9F0850` | `#FE84A2` |
| `--avatar-5` | avatar coral tint | `#FFEFE4` | `#470000` |
| `--avatar-5-text` | avatar coral initial | `#9B2200` | `#F6913D` |
| `--avatar-6` | avatar green tint | `#E0F8D9` | `#002600` |
| `--avatar-6-text` | avatar green initial | `#005F00` | `#56C02C` |
| `--avatar-7` | avatar amber tint | `#FBF0D6` | `#3A2800` |
| `--avatar-7-text` | avatar amber initial | `#7A5200` | `#E0B45A` |
| `--avatar-8` | avatar slate tint | `#E3E7ED` | `#262C36` |
| `--avatar-8-text` | avatar slate initial | `#46505E` | `#A7B2C2` |
| `--avatar-contrast` | fallback avatar initial | `#46505E` | `#A7B2C2` |
| `--mention-pill-bg` | `@` mention pill fill | `#D4E4FE` | `#22365C` |
| `--mention-pill-text` | `@` mention pill ink | `#1741A6` | `#A6C4FF` |
| `--room-mention-pill-bg` | `@room` pill fill | `#FDF1DA` | `#362810` |
| `--room-mention-pill-text` | `@room` pill ink | `#7A4F00` | `#EBB85E` |

Non-color tokens (theme-independent):
- Radii: `--r-sm 6px`, `--r-md 8px`, `--r-lg 12px`, `--r-pill 999px`.
- Spacing scale (px): 4 / 8 / 12 / 16 / 20 / 24.
- Elevation (dialogs/menus): light `0 12px 40px rgb(15 27 45 / 18%)`,
  dark `0 12px 40px rgb(0 0 0 / 50%)`.
- Floating bubbles (`--bubble-shadow` on `--surface-raised`, `--r-md`): light
  `0 6px 20px rgb(15 27 45 / 12%), 0 1px 3px rgb(15 27 45 / 6%)`, dark
  `0 10px 28px rgb(0 0 0 / 48%), 0 0 0 1px rgb(255 255 255 / 6%)`.
- Type: Inter, bundled and the default UI font (System stays selectable).
  Sizes `--font-size-2xs` … `--font-size-2xl`: 11 / 12 / 13 for chrome
  (badges, metadata, secondary UI), 16 / 18 / 20 / 24 from body text up (about
  1.125–1.2 per step). Weights `--font-weight-regular` / `-medium` /
  `-semibold` / `-bold`: 400 / 500 / 600 / 700, the four bundled Inter faces.
  Reading text is regular, names and labels semibold, titles bold; nothing is
  heavier than bold. Chrome avatars pair with their adjacent label size via
  `--avatar-label-ratio` (`1.62`, rounded to `2px`), so room rows (`12 / 13 / 16`
  by density -> `20 / 22 / 26` avatars) and the room header (`20` -> `32`, `18` -> `30`
  narrow) scale together. `styles.contract.test.ts` rejects literal sizes,
  weights, or out-of-range avatar-to-label ratios outside the exempt rules.

## 3. Theming mechanism

- Default light. Dark via `:root[data-theme="dark"]` token overrides.
- Honor system: when no explicit user choice, follow
  `@media (prefers-color-scheme: dark)` by mirroring the dark token set.
- Theme choice is **Rust-owned settings state** (`system | light | dark`)
  surfaced in the snapshot; React applies it by setting `data-theme` on the
  root and `color-scheme`. (Settings persistence is Issue #1 Track 4.)
- `color-scheme: light dark` so native form controls/scrollbars match.

## 4. Layout system

Keep the existing CSS-grid shell (`.app-grid`), four columns:

```
[ rail 72px ] [ room list 318px ] [ timeline minmax(420px,1fr) ] [ right panel 390px ]
```
- Right panel collapses to `0` when closed (`.app-grid.thread-closed`),
  driven by `snapshot.state.thread` / right-panel mode (Rust-owned).
- Min app width target ~1024px; below that the right panel overlays instead of
  splitting (future responsive pass — not v1-blocking).
- Vertical rhythm: 62px header band shared by sidebar/timeline/right panel.

### 4.1 Scroll ownership and edge placement

Two rules. Each came from reports that were one defect in several places
(#2207, #2209, #2210, #2212): a panel, a menu or the composer slid out of the
window, and a blank band was left behind.

1. **An element that holds a variable-length list owns its own height and
   overflow.** It is a clipped box (`min-height: 0`, a `minmax(0, 1fr)` row, or
   `max-block-size`) around a list with `overflow-y: auto`. If it does not,
   the document scrolls instead: the nearest overflow ancestor takes the wheel
   and the focus, and `body`/`.desktop` (`overflow: hidden`) hide the result
   without stopping it. A box that sits beside content (the composer next to the
   timeline) gives way in one named part, the list, and keeps every other part
   at its height.
2. **An element placed relative to a row flips at the edge of its scroll port.**
   A popup anchored to a row is drawn in the body-level `FloatingLayer` and
   placed by `useFloatingPlacement`: on the preferred side when it fits there,
   on the other side when it fits there, otherwise on the roomier side at a
   reduced `max-block-size` with its own `overflow-y: auto`. Never position it
   from inside the row: a row is `contain: layout`, so a popup inside it is
   painted under every later row. `anchoredListStyle` writes the box.

## 5. Navigation & menu structure (Element-aligned)

Mirror Element's left-panel structure; map onto existing components.

**Space rail** (`WorkspaceRail`, col 1):
1. Home (all rooms) — active state = neutral `--selected` tile with the
   brand indicator reserved for selected-space emphasis.
2. Space tiles — rounded squares, unread→count badge, mention→red dot.
3. `+` create space (dashed tile).
4. Bottom: account avatar + Settings.

**Room list** (`Sidebar`, col 2), top→bottom:
1. Header: workspace/space name + account avatar (→ account menu/settings).
2. Search field (filter people & rooms).
3. Sections, in this order, each with a section header + count + `+`:
   **Favourites → People → Rooms → Low priority (collapsed)**. DMs live under
   People. (This replaces the current `Rooms` / `People` only split.)
4. Row affordances: unread = `--unread` count badge; mention = `--mention`
   dot; selected = `--selected` bg + 3px `--brand` left bar; hover =
   `--surface-hover` + trailing 3-dot menu (leave / low priority / settings).
5. Footer: Explore public rooms (compass) + Settings.

**Timeline** (col 3): room header (name, topic, members/search/right-panel
toggle) · message list · composer.

**Right panel** (col 4, collapsible): hosts Room info / Members / Thread /
Search results / Settings as modes (Rust-owned `thread` + right-panel mode).

## 6. Components & states

- **Buttons**: `primary` (filled `--brand`, `--brand-contrast` text, hover
  `--brand-hover`), `secondary` (1px `--line`, `--surface`), `ghost`/icon
  (transparent, hover `--surface-hover`), `danger` (`--danger`). 32–36px height,
  `--r-md`. Focus: 2px `--brand` outline offset 2px.
- **Inputs / search**: `--surface`, 1px `--line`, focus border `--brand`;
  placeholder `--text-faint`; logical padding.
- **Room-list item**: hash-colored avatar (`--room-avatar-size`, `22` default / `20` compact / `26` comfortable derived from `--room-font-size`) · name (`600`) + optional preview/time
  (`--text-muted`) · trailing badge/dot. States: default / hover / selected /
  muted (low-priority = `--text-muted`, no count, mention still shows).
- **Message row**: hash-colored avatar (32) · sender (`600`) + time (`--text-muted`) · body
  (`--text`); hover reveals action bar (reply/react/edit/redact/more) and
  `--surface-hover`; `@` mention pills share one proportional `0.92em` / `1.2`
  lozenge across timeline, quotes, threads, and composer (`--mention-pill-bg` +
  `--mention-pill-text`, `@room` in warm amber `--room-mention-pill-*`);
  reactions = pill chips (`--surface` at rest, `--mention-pill-*` when reacted,
  distinct hover); thread summary chip (`--surface` + speech-bubble unread
  badge); edited tag muted (`1px` `--line`, `--surface`); pending/failed send
  states use `--text-muted` / `--danger`.
- **Composer**: card (`--surface`, 1px `--line`, `--r-lg`); formatting toolbar
  (B/I/link/list/code); textarea (placeholder = `Message {roomName}` via i18n);
  attach/mention/emoji; primary Send. Reply banner above input shows target +
  Cancel (reply mode is Rust-owned; see state-machine.md).
- **Dialogs** (create room/space): centered card, elevation token, overlay
  `rgb(15 27 45 / 45%)`; primary/secondary footer buttons.
- **Menus / context menus**: `--surface`, `--line`, elevation; item hover
  `--surface-hover`; destructive item `--danger`.
- **Badges**: unread = pill, `--unread`, `--brand-contrast` text; mention = 6px
  `--mention` dot; rail count badge bordered by `--rail`.
- **Tabs / segmented** (right panel Info/Members): active = `--brand-weak` bg +
  `--brand` text.

## 7. Iconography, fonts, assets

- Icons: `lucide-react` (already used). No Element icons. Stroke 1.75, 18–20px,
  `currentColor`.
- Font: Inter, bundled (`@fontsource/inter`, weights 400–700) and the default
  `typography.font` on every platform, as in Element; System remains a
  setting. On Linux `system-ui` is whatever face the distribution or user
  installed, often with only regular and bold, so it cannot show the weight
  steps. Tabular numerals for counts/timestamps.
- App identity is blue + the `#`/home glyph; no Element logo/brand.

## 8. Accessibility

- WCAG AA contrast for text on `--surface`/`--sidebar` (tokens chosen for this).
- Preserve landmark roles & keyboard focus order already covered by
  `e2e/desktop-shell-a11y.spec.ts`; every interactive element keyboard-reachable
  with a visible `--brand` focus ring.
- Color is never the sole signal: unread has a count, mention has a dot +
  (later) aria, presence has a label.

## 9. i18n / RTL

- Logical CSS (`margin-inline`, `padding-inline`, `inset-inline`, `border-start`)
  — no left/right physical assumptions.
- `lang`/`dir` from the locale profile at the root; `dir="auto"` on
  user/remote text (message bodies, room/display names, reaction keys).
- Labels tolerate ~1.5× expansion; no fixed-width text buttons.

## 10. Implementation map (where this lands)

- Tokens + theme: `apps/desktop/src/styles.css` (`:root` + `[data-theme="dark"]`).
  Keep rail/sidebar/hover/selection neutral, restrict blue to the accent roles
  in §1, and use `--avatar-1` through `--avatar-8` through the `avatar-c*`
  fallback classes.
- Avatar hashing: `EntityAvatar` in `apps/desktop/src/components/Shell.tsx`
  applies `avatar-c1` through `avatar-c8` using stable Matrix IDs before
  display labels. Image avatars still win; the palette is visible only for
  fallback text avatars.
- A fallback avatar is the person: every surface that shows a person (Account
  Settings, pinned list, one-to-one DM row and header included) draws it through
  `EntityAvatar` seeded with the person's user id, so the circle is that
  person's `avatar-c*` colour and the letter is `--avatar-contrast`. A DM whose
  partner cannot be resolved (`dmPeerUserId` is null) keeps the room id seed.
- Rail: `WorkspaceRail` (in `App.tsx`); room list: `Sidebar` sections →
  Favourites/People/Rooms/Low-priority; right panel: `ContextualRightPanel` +
  panels in `src/components/`.
- All labels via `src/i18n/messages.ts` (extend catalog for new section names).
- Theme setting: add to Rust settings state + snapshot (Issue #1 Track 4);
  React sets `data-theme`/`color-scheme`.

## 11. Phasing (suggested, not blocking)

1. Token swap + dark mode (`styles.css` + theme application) — highest value,
   lowest risk; everything else inherits it.
2. Room-list sections to Favourites/People/Rooms/Low-priority.
3. Component state polish (message hover bar, reactions, badges).
4. Right-panel modes unification; font/emoji bundling (Track 3).

## Out of scope (v1)

Reactions backend, notifications visual (see Issue #2), responsive/mobile,
density toggle, custom theme editor. These reuse these tokens when built.
