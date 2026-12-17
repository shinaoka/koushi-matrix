# Timeline layer and tile retention budget (`#2507`)

- **Issue:** [#2507](https://github.com/shinaoka/koushi-matrix/issues/2507) (Parent tracker: [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503))
- **Evidence used:** [#2504](macos-webkit-graphics-attribution.md) WebKit graphics attribution (macOS `WKWebView`, 3,000-row fixture), [#2506](macos-memory-regression.md) regression workloads.
- **Status:** `#2507` production code is unchanged after `#2521`: the follow-up
  Playwright DOM-tier run below measured no renderer-side growth left to remove,
  so no speculative CSS or layout change was landed. The macOS layer-area and
  surviving IOSurface criteria remain **unverified / needs a Mac** (§5).
- **Remainder:** `#2507` closes with this DOM-tier evidence, but its macOS
  surface-charge churn item stays open in
  [#2531](https://github.com/shinaoka/koushi-matrix/issues/2531): IOSurface
  resident/reusable bytes across repeated width-and-room cycles, WebKit/Mac
  frame pacing, and upstream evidence if WebKit owns the remaining growth. No
  production change is landed here.
- **What this page is:** the headless half of `#2507` — what the renderer's geometry hands to the compositor, measured as history grows and under repeated width/room churn, with the invariants that keep scrolling correct. The macOS numbers it is compared against come from `#2504` and are **not** reproduced on this worker (no Mac).

## 1. What `#2504` measured on macOS (baseline, not reproduced here)

`1280x820` logical at `2x`, real `WKWebView`, 3,000-row virtualized timeline
(`#2504` §(b), `after_scroll`):

| Metric | Value |
| --- | ---: |
| Mounted timeline rows (`mounted_timeline_rows`) | 9–12 |
| DOM nodes | 755–897 |
| `tiled_backing_layer` count | 12 |
| `summed_layer_area_px2` | 414,597,492 |
| `contain_layout_style` (mounted rows) | 9–12 |
| `overflow_scroll` / `position_sticky` / `backdrop_filter` | 1 / 1 / 1 |
| After leaving the room: `tiled_backing_layer` / layer area | 6 / 14,536,262 px² |
| Reusable purgeable IOSurface pool, `after_idle_60s` | 347.5 MiB (151 surfaces) |
| Non-purgeable dirty graphics over the static control, `after_idle_60s` | +23.5 MiB (`13` vs `6` dirty IOSurfaces), zero decay 10 s → 60 s |

Two facts follow from that table and drive the headless measurement below:

1. **Mounted rows are already bounded.** 9–12 rows and 755–897 DOM nodes at
   3,000 rows; the window follows the viewport, not history.
2. **`summed_layer_area_px2` tracks the scroll container's layout extent, not the
   mounted window.** `414.6M px² / 216,000 px` (3,000 modelled rows of 72 px) is
   ≈ `1,919 px` of layer width, and the same metric collapses to `14.5M px²`
   exactly when the timeline stops being mounted on leaving the room. Any
   reduction in that number therefore has to change the scroll container's
   extent — which changes scroll semantics — not the mounted window.

## 2. Headless measurement (this repository, Linux, jsdom)

`npx vitest run src/components/timeline/TimelineLayerBudget.test.ts` — 7 tests,
`1280x820` viewport at `2x` (width `2,560 px`), rows at the frozen `72 px`
estimate, one screen of overscan (`TIMELINE_VIRTUAL_OVERSCAN_SCREENS = 1`),
window placed mid-history. The figures below are the fixture outputs that
`TimelineLayerBudget.test.ts` asserts exactly (mounted rows, mounted span,
mounted area, scroll extent); they are modelled geometry, not an OS report.

These are steady-state, fixed-input checks: one scroll position per case, with
no scrolling, prepends or focus jumps in sequence. They bound the mounted window
for a given history length and overscan; §2.2 adds the DOM-tier churn check,
while what the WebKit compositor retains while the window moves remains
unverified (needs a Mac and the `#2504` harness).

| History rows | Mounted rows | Mounted span | Mounted area | Scroll extent | Scroll extent area |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 147 | 35 | 2,520 px | 6,451,200 px² | 10,584 px | 27,095,040 px² |
| 3,000 | 35 | 2,520 px | 6,451,200 px² | 216,000 px | 552,960,000 px² |
| 30,000 | 35 | 2,520 px | 6,451,200 px² | 2,160,000 px | 5,529,600,000 px² |
| 100,000 | 35 | 2,520 px | 6,451,200 px² | 7,200,000 px | 18,432,000,000 px² |

Reading:

- **Mounted rows and their backing area are flat in history**: 35 rows and
  `6,451,200 px²` at 147 rows and at 100,000 rows. (The model's 35 rows at the
  72 px estimate is the geometric bound; the real fixture measured 9–12 because
  its rows are taller than 72 px. Both are bounded by the viewport.)
- **The scroll extent is the one term that grows**: ×10 from 3,000 to 30,000
  rows, ×680 from 147 rows to 100,000 rows. That is the geometry WebKit tiles,
  and it is why the `#2504` layer area is proportional to history.
- The headless model is not calibrated to the OS report: it says
  `552,960,000 px²` for the 3,000-row fixture where `#2504` reports
  `414,597,492 px²`, because the harness's summed layer width is not this
  model's `2,560 px`. Only the *direction* and the *shape* are comparable.

### 2.1 One variable at a time: overscan

Same 3,000-row history and scroll position, only `overscanScreens` changed:

| Overscan | Mounted rows | Mounted span | Mounted area | Scroll extent |
| --- | ---: | ---: | ---: | ---: |
| 1 screen (shipped) | 35 | 2,520 px | 6,451,200 px² | 216,000 px |
| 2 screens | 58 | 4,176 px | 10,690,560 px² | 216,000 px |

`+66%` mounted rows and `+66%` mounted backing area for no coverage gain: `#1890`
measured that with one screen of overscan no scroll frame showed a non-empty
spacer (`16` such frames without it), so a second screen only adds mounted rows.
`TIMELINE_VIRTUAL_OVERSCAN_SCREENS` stays at `1`, and the test now asserts the
trade-off so a future change has to argue with the number.

### 2.2 Playwright DOM tier: history growth and repeated width/room churn

`npx playwright test e2e/timeline-layer-retention.spec.ts --project=chromium`
(2 tests, Linux headless Chromium, 2026-12-16, `1280x800` viewport, real
`TimelineView` harness, `DejaVu Sans` font family pinned via
`e2e/fontconfig/fonts.conf`; the `24 px` line metric follows from it). Rows are
`layoutBudgetItem`
single-line fixtures (~67 px tall at this width); the viewport's timeline client
box is `890x502`, parked away from the live edge so both spacers are in play.
The spec asserts the bounds below and prints these figures with
`KOUSHI_TIMELINE_LAYER_REPORT=1`.

| History rows | Mounted rows | Timeline DOM nodes | Mounted area | Scroll extent |
| ---: | ---: | ---: | ---: | ---: |
| 600 | 23 | 719 | 1,368,611 px² | 40,162 px |
| 6,000 | 23 | 719 | 1,368,611 px² | 401,203 px |

- Mounted rows, mounted area and timeline DOM nodes are identical across a
  ten-times larger history; only the scroll extent grows (x9.99), the same term
  WebKit tiles on macOS.
- Explicit compositing triggers are identical at both histories and every
  mounted window: `overflow_scroll = 1`, `position_sticky = 1`,
  `backdrop_filter = 1`, `contain: layout style = mounted rows` (23),
  `will-change = 0`.
- Repeated churn: 4 cycles of width `1280 -> 1440 -> 960 -> 1120 -> 1280` plus
  room switches between a 600-row room and a 120-row room. Mounted rows stayed at
  `23-24` in room A and `15` in room B, mounted area tracked only the client
  width (`1,368,611 px²` at `890 px` wide, `1,614,654 px²` at `1050 px`,
  `876,526 px²` at `570 px`), and every mounted frame belonged to the current
  room. After the last cycle room B returned to its exact baseline (`15` rows /
  `471` nodes / `892,573 px²` / `8,064 px` extent). In room A the mounted window
  returned to its prior shape (`23` rows / `719` nodes / `1,368,611 px²`), while
  the scroll extent grew monotonically with each cycle as the bottom spacer grew
  (`2,479 → 14,451 px`); that growth is the spacer, not the renderer layer, and
  is exactly the macOS surface-charge item now tracked in `#2531`.
  Across the observed cycles the window stayed at `23-24` rows (`719-750`
  timeline nodes, `1076-1107` DOM elements) in room A and `15` rows (`471` nodes,
  `828` DOM elements) in room B; the check bounds every checkpoint against the
  first (`domElements <= baseline + 80`). Observer instances, listeners and
  detached-node listeners stayed at `2` resize observers, `33` event listeners,
  `0` detached-node listeners and `0` object URLs; the ledger counts live
  observer sets, not observer target accumulation.
- An exploratory Chromium CDP `LayerTree` read (`7` layers, `4,226,611 px²`
  summed layer bounds at `1280x800`) did not change when
  `backdrop-filter: none` or `position: static` was injected, and headless
  software compositing is not WebKit's tiling layer; no compositing CSS was
  changed from that evidence.

## 3. Invariants the budget must not break (headless checks)

The five invariants below are asserted across `TimelineLayerBudget.test.ts` and `timeline-layer-retention.spec.ts`:

1. **Scroll anchoring / accounting identity.** At five scroll positions over
   3,000 rows, `paddingTop + Σ(mounted row heights) + paddingBottom` equals the
   model's `totalHeight` exactly — no gap, no overlap, so the physical scroll
   height is always the model's.
2. **Pagination.** Prepending a page of 500 rows moves the anchored row's
   absolute offset by exactly the page height (`500 × 72 px`), and the row under
   the viewport top is still the same row.
3. **Focus.** `timelineRangeIncludingIndex` widens the window to keep a focused
   target mounted (`startIndex` → the target, `paddingTop` → its offset). This
   is an exception to the bound, not an instance of it: the fixture focuses a
   row 200 rows above the window, which mounts those 200 extra rows. The test
   asserts the widened geometry is exact, not that it stays within budget.
4. **Frame pacing.** `scheduleTimelineFrame` commits once per frame even when
   both the `requestAnimationFrame` callback and the timeout fallback reach it,
   and `cancel()` never commits.
5. **Churn.** `timeline-layer-retention.spec.ts` keeps the DOM-tier history and
   repeated width/room-change bounds above (mounted rows/area, no stale room
   rows, flat observers/listeners/DOM nodes).

`TimelineViewportVirtualization.test.ts` continues to cover the 100,000-event
window (bounded to one screen of overscan each side) and the frozen height
estimate; `TimelineView.scrollback.test.tsx` covers scrollback behaviour.

## 4. Not landed, and why

The compositing candidates `#2504` lists are **not** changed: the DOM-tier
follow-up above found no improvement in mounted rows, mounted area, trigger
counts or Chromium headless layer bounds to land, and WebKit still needs a Mac
to measure.

- **`backdrop-filter: blur(8px)` on `.timeline-navigation-bar`** (the only
  `backdrop_filter` trigger in the app). `#2504` calls it an *unproven candidate*
  and asks for it to be scoped only after a macOS measurement; the `+23.5 MiB`
  non-purgeable dirty graphics at `after_idle_60s` are unattributed by OS
  counters. Removing it here would be an unmeasured change, not a measured one.
- **Moving the sticky navigation bar out of the overflow scroll container**, which
  would remove the one `position_sticky` and one `scrolling_tree_sticky_nodes`
  entry. That is a layout change to the element that defines `listOffsetTop`, so
  it needs the `#2504` harness to show what it buys before it lands.
- **Bounding the scroll container's extent** (rebasing a windowed scroll, as
  Slack/Discord do). This is the only change that can bound
  `summed_layer_area_px2`, and it changes scroll semantics (native scrollbar
  position, `scrollTop` continuity, anchoring) — it needs its own design and a
  macOS measurement lane, not a drive-by in this PR.

## 5. Unverified: macOS-only items

These need a Mac worker and `#2504`'s harness (`scripts/desktop-macos-webkit-graphics.mjs --compare`):

1. **Layer area after this change.** The headless numbers in §2 are geometry, not
   IOSurface bytes; nothing here proves a reduction in `summed_layer_area_px2`.
2. **Surviving surface charges after repeated width and room changes.** `#2504`
   measured one room change and one width change (`622.7 → 409.1 → 388.5 MiB`
   resident IOSurface, `563.2 → 353.1 → 340.9 MiB` reusable pool); the "repeated"
   comparison the issue asks for was not run on macOS. The headless DOM-tier
   churn check in §2.2 bounds the recorded run's mounted rows/area, stale room
   rows, explicit compositing triggers and live observer-instance/listener/DOM
   counts across repeated width and room changes (it does not observe observer
   target accumulation or IOSurface charges). **IOSurface churn criterion:
   unverified / needs a Mac** with the `#2504` harness.
3. **Stale offscreen layers**: whether the `347.5 MiB` reusable purgeable pool and
   the `+23.5 MiB` non-purgeable dirty graphics decay after 5 minutes of idle or
   across the `#2479` 15-minute memory-cache clear.
4. **Frame pacing on WebKit**: the headless check proves one commit per frame in
   jsdom, not that WebKit paints each of those frames within budget.
5. **`backdrop_filter` / `position_sticky` compositing counts** before and after
   any candidate change — the `#2504` harness reports them per checkpoint
   (`overflow_scroll`, `position_sticky`, `backdrop_filter`,
   `scrolling_tree_overflow_nodes`, `scrolling_tree_sticky_nodes`).

`#2507` closes with the DOM-tier evidence in §2, but the macOS surface-charge
churn item above stays open in
[#2531](https://github.com/shinaoka/koushi-matrix/issues/2531): IOSurface
resident/reusable bytes across repeated width-and-room cycles, WebKit/Mac frame
pacing, and upstream evidence if WebKit owns the remaining growth. No production
change is landed here.

## 6. Upstream evidence for the remaining growth

The residual retention is WebKit's, not the renderer's, on the evidence `#2504`
already collected:

- The reusable tile pool (`347.5 MiB`, `151` purgeable IOSurfaces at
  `after_idle_60s`, unchanged from 10 s to 60 s) is WebKit's own reclaimable
  backing-store pool; it is not charged to the physical footprint and is purged
  under memory pressure. Koushi cannot free it from CSS or JS.
- The `+23.5 MiB` non-purgeable dirty graphics over the static control, with the
  same 6-tile active geometry as the control and no decay, cannot be mapped to a
  DOM node by kernel counters (`#2504` "Limits of Attribution"). Deciding between
  "swap-chain surfaces" and "orphaned `TileController` tiles awaiting WebKit's
  deferred reclamation" needs Instruments-style attribution that the macOS host
  could not run (CommandLineTools only; `launchctl procinfo` needs root).
- The tiled backing layer covers the overflow scroller's layout extent, which is
  why the layer area scales with history. Bounding it is the rebasing design in
  §4; it is not a CSS fix.
