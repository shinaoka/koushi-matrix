# Timeline layer and tile retention budget (`#2507`)

- **Issue:** [#2507](https://github.com/shinaoka/koushi-matrix/issues/2507) (Parent tracker: [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503))
- **Evidence used:** [#2504](macos-webkit-graphics-attribution.md) WebKit graphics attribution (macOS `WKWebView`, 3,000-row fixture), [#2506](macos-memory-regression.md) regression workloads.
- **Status:** `#2507` stays **open**. This page does not establish its layer-area
  criterion or its repeated room/width churn criterion; both are **not yet
  measured** and **unverified on macOS** (§5). PR `#2521` lands only the headless
  geometry checks below.
- **What this page is:** the headless half of `#2507` — what the renderer's geometry hands to the compositor, measured as history grows, with the invariants that keep scrolling correct. The macOS numbers it is compared against come from `#2504` and are **not** reproduced on this worker (no Mac).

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
for a given history length and overscan; they are not a layer budget under
churn and say nothing about what the compositor retains while the window moves
(unverified; needs a Mac and the `#2504` harness).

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

## 3. Invariants the budget must not break (headless checks)

All four are asserted in `TimelineLayerBudget.test.ts`:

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

`TimelineViewportVirtualization.test.ts` continues to cover the 100,000-event
window (bounded to one screen of overscan each side) and the frozen height
estimate; `TimelineView.scrollback.test.tsx` covers scrollback behaviour.

## 4. Not landed, and why

The compositing candidates `#2504` lists are **not** changed by this PR:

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

1. **Layer area after this PR.** The headless numbers in §2 are geometry, not
   IOSurface bytes; nothing here proves a reduction in `summed_layer_area_px2`.
2. **Surviving surface charges after repeated width and room changes.** `#2504`
   measured one room change and one width change (`622.7 → 409.1 → 388.5 MiB`
   resident IOSurface, `563.2 → 353.1 → 340.9 MiB` reusable pool); the "repeated"
   comparison the issue asks for was not run. **Churn criterion: not yet
   measured, unverified on macOS** — no headless check in this repository stands
   in for it (the §2/§3 tests are steady-state geometry), and `#2507` stays open
   until a Mac run of the `#2504` harness records it.
3. **Stale offscreen layers**: whether the `347.5 MiB` reusable purgeable pool and
   the `+23.5 MiB` non-purgeable dirty graphics decay after 5 minutes of idle or
   across the `#2479` 15-minute memory-cache clear.
4. **Frame pacing on WebKit**: the headless check proves one commit per frame in
   jsdom, not that WebKit paints each of those frames within budget.
5. **`backdrop_filter` / `position_sticky` compositing counts** before and after
   any candidate change — the `#2504` harness reports them per checkpoint
   (`overflow_scroll`, `position_sticky`, `backdrop_filter`,
   `scrolling_tree_overflow_nodes`, `scrolling_tree_sticky_nodes`).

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
