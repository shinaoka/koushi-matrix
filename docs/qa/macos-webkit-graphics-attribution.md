# macOS WebKit Graphics Memory Attribution Protocol and Results

Status: diagnostic attribution harness and controlled macOS `WKWebView` comparison
for [#2504](https://github.com/shinaoka/koushi-matrix/issues/2504) (parent
[#2503](https://github.com/shinaoka/koushi-matrix/issues/2503)).

Built on top of the observation-only sampler and regression library in
[macos-memory-baseline-protocol.md](macos-memory-baseline-protocol.md) and
[macos-memory-regression.md](macos-memory-regression.md)
(`scripts/lib/macos-memory-parser.mjs` and
`scripts/lib/macos-memory-regression.mjs`).

## Purpose

Correlate `com.apple.WebKit.WebContent` graphics memory charge on macOS with
live/active CoreAnimation layers, summed layer area, DOM/WebKit compositing
reasons, and deduplicated `IOSurface` lifetimes across:

1. **(a) Static control page** (baseline fixed layout with no virtualized
   timeline, scrolling, or sticky `backdrop-filter`).
2. **(b) Virtualized 3,000-row Koushi timeline** (Koushi's production React
   `<App />`, `TimelineView`, and `styles.css` driven through scrolling, room
   switching, window width changes at fixed display scale, leaving the room, and
   post-idle settling).

All committed outputs are **aggregates only** (no raw `vmmap`/`footprint`/layer
dumps, no private data, no local home paths, no screenshots of real rooms).

## Protocol

### Environment and fixture discipline

- **macOS only:** real macOS `WKWebView` + `com.apple.WebKit.WebContent` +
  `com.apple.WebKit.GPU` + `com.apple.WebKit.Networking`. Never fabricated or
  proxied on Linux.
- **Synthetic fixtures & disposable local servers only:** the controlled
  comparison serves a synthetic static page and Koushi's local Vite app harness
  (`apps/desktop/appHarness.html`) strictly on `127.0.0.1` ephemeral ports with
  synthetic Matrix IDs under `example.invalid` and non-persistent
  `WKWebsiteDataStore`. External homeservers and real accounts are never used.
- **Fixed window geometry & display scale:** logical window size `1280x820`
  (temporarily stepped through `1440 -> 960 -> 1120 -> 1280` during the
  width-change phase) at a fixed host display backing scale (`2x` Retina on the
  measurement Mac).
- **Process attribution and replacement safety:**
  - In the controlled `WKWebView` runner
    ([`scripts/macos/wkwebview-graphics-runner.swift`](../../scripts/macos/wkwebview-graphics-runner.swift)),
    helper PIDs are queried directly from the owned `WKWebView`
    (`_webProcessIdentifier`, `_gpuProcessIdentifier`,
    `_networkProcessIdentifier`).
  - In external app sampling (`--sample-app`),
    [`scripts/macos/macos-responsible-pids.swift`](../../scripts/macos/macos-responsible-pids.swift)
    attributes `launchd`-parented (`PPID = 1`) WebKit helpers to the target
    native PID via `responsibility_get_pid_responsible_for_pid` without
    requiring `sudo` (falling back to `launchctl procinfo`, PPID ancestry, or
    explicit CLI overrides).
  - Every sample records `process_identity = { pid, start_time, identity_key }`
    from `vmmap --summary` (`Launch Time:`) and `ps -axwwo pid=,ppid=,lstart=,comm=`.
    If either `pid` or `start_time` changes (including OS PID reuse), samples
    are split into separate `generations[]` and recorded in
    `process_replacements[]` rather than silently merged into one continuous
    series.

### Per-sample metrics collected

| Group | Fields | Source |
| --- | --- | --- |
| Process identity | `pid`, `start_time`, `identity_key` (`pid@start_time`) | `vmmap --summary` `Launch Time` + `ps -o lstart=` |
| WebContent memory | `physical_footprint_bytes`, `physical_footprint_peak_bytes`, `dirty_bytes` (non-compressed), `swapped_bytes`, `purgeable_bytes` (`reclaimable` / `VOLATILE+EMPTY`), `graphics_charge_bytes`, `graphics_purgeable_bytes`, `non_graphics_footprint_bytes` | Multi-PID `footprint -j --swapped` (primary), `vmmap --summary` (fallback/cross-check) |
| GPU helper sidecar | `gpu_graphics_dirty_bytes`, `gpu_graphics_purgeable_bytes` (reported separately, never summed into WebContent charge) | Multi-PID `footprint -j --swapped` |
| Deduplicated IOSurface | `count`, `bytes`, `active_dirty_count`, `active_dirty_bytes`, `reusable_purgeable_count`, `reusable_purgeable_bytes`, `shared_overlap_deducted_count`, `shared_overlap_deducted_bytes`, `raw_sum_count`, `raw_sum_bytes`, `dedup_method` | Multi-PID `footprint -j` `shared[]` canonical `pids` group dedup (`vmmap` fallback) |
| CoreAnimation layers | `live_layer_count`, `active_layer_count` (`w*h > 0 && opacity > 0`), `backing_tile_layer_count` (leaf tiles `<= 512x512`), `summed_layer_area_px2`, `summed_backing_tile_area_px2`, `estimated_backing_bytes_at_scale` (`tile_area * scale^2 * 4`) | `WKWebView` `_caLayerTreeAsText` (parsed in-memory to aggregates only) |
| Compositing reasons | Closed aggregate counts: `overflow_scroll`, `position_sticky`, `position_fixed`, `backdrop_filter`, `contain_layout_style`, `3d_transform`, `will_change`, `filter_or_mask`, `opacity_or_isolation`, `media_or_canvas`, `tiled_backing_layer`, `scrolling_tree_overflow_nodes`, `scrolling_tree_sticky_nodes`, plus `dom_node_count` and `mounted_timeline_rows` | `_scrollingTreeAsText` + in-page computed-style probe |
| Retention breakdown | `active_layers_bytes`, `reusable_buffers_bytes`, `unexplained_retention_bytes` | Derived from dirty graphics charge, purgeable graphics pools, active tile backing estimate, and static baseline |
| Display-link callback cadence | `callback_count`, `interval_count`, `duration_ms`, interval percentiles, `long_interval_count`, `long_interval_threshold_ms`, `estimated_callbacks_per_second` | Successive `CADisplayLink` timestamps from the runner on macOS 14+; not WebKit presentations |

### Commands

```bash
# Headless cross-platform regression checks (PR CI gate)
node --test scripts/desktop-macos-webkit-graphics.test.mjs

# Verify macOS tools (vmmap, footprint, ps, swiftc)
node scripts/desktop-macos-webkit-graphics.mjs --check-tools --json

# Run controlled macOS WKWebView comparison (raw captures kept outside repo)
node scripts/desktop-macos-webkit-graphics.mjs \
  --compare \
  --cycles=3 \
  --idle-seconds=10,60 \
  --width=1280 \
  --height=820 \
  --row-count=3000 \
  --scratch-dir=/tmp/koushi-wk-graphics-scratch \
  --out-json=/tmp/koushi-wk-graphics-report.json \
  --out-md=/tmp/koushi-wk-graphics-report.md

# Sample a live koushi-desktop instance without sudo (external OS counters only)
node scripts/desktop-macos-webkit-graphics.mjs \
  --sample-app \
  --pid="$KOUSHI_PID" \
  --samples=3 \
  --interval-seconds=10 \
  --out-json=/tmp/koushi-wk-live-app.json
```

### Repeated width/room cycles and display-link callback cadence (`--cycles`, Refs #2531)

`--compare` repeats the width-change and room-change steps `N` times
(`--cycles=N` or `--cycles N`). `N` defaults to `3`; values below `3` are
rejected as an argument error. Each cycle emits two checkpoints
(`cycle_<k>_width`, `cycle_<k>_room`) recording:

| Column | Source |
| --- | --- |
| IOSurface resident bytes | `iosurface.bytes` (deduplicated active + reusable) |
| IOSurface reusable bytes | `iosurface.reusable_purgeable_bytes` |
| WebContent graphics bytes | `memory.graphics_charge_bytes` |
| Display-link callback cadence | `display_link_callback_cadence` aggregate (`p50` / `p95` / `max` ms, long-interval count) |

The generated Markdown report includes the run conditions (`N`, width sequence
per cycle, room sequence per cycle, commit) and a cycle-by-cycle table suitable
for `docs/qa/`. WebKit frame pacing (`webkit_frame_pacing`) is unavailable because the runner does not observe frame presentations. When callback cadence or OS counters are unavailable (for example on
Linux/CI synthetic runs), the value is rendered as `unavailable` instead of
failing. No measured cycle results are committed yet; the #2531 measurement is
run by the owner on macOS.

## Controlled Comparison Results (macOS 26.7.2, Apple M5 Max, 2x Retina)

> Historical capture from the #2504 harness before the #2531 cycle extension.
> The runner now emits `cycle_<k>_width` / `cycle_<k>_room` checkpoints instead
> of `after_room_change` / `after_width_change` and defaults to `--cycles=3`.

Captured on a real macOS host (`darwin` / `arm64`, macOS `26.7.2`, `1280x820`
logical window at `2x` Retina display scale, zero WebContent process
replacements in either run). Note: a sibling P0 worker (`#2505`) shared this
Mac; no other app was touched or inspected, and every harness-launched process
was terminated immediately on completion.

### (a) Static Control Page (`1280x820`, `2x`)

| Checkpoint | WebContent Footprint | Graphics Charge (Dirty) | Dirty / Purgeable | IOSurface (cnt / bytes) | Active vs Reusable IOSurface | Shared Deducted (cnt / bytes) | Layers (live / active / tiles) | Summed Layer Area | Active / Reusable / Unexplained |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `before` | 26.9 MiB | 16.3 MiB | 26.9 / 19.6 MiB | 12 / 32.7 MiB | 6 (16.3 MiB) / 6 (16.3 MiB) | 18 / 49.0 MiB | 17 / 13 / 6 | 8,396,800 px² | 16.0 / 16.3 / 0.3 MiB |
| `after_immediate` | 27.0 MiB | 16.3 MiB | 27.0 / 19.8 MiB | 12 / 32.7 MiB | 6 (16.3 MiB) / 6 (16.3 MiB) | 18 / 49.0 MiB | 17 / 13 / 6 | 8,396,800 px² | 16.0 / 16.3 / 0.3 MiB |
| `after_idle_10s` | 26.7 MiB | 16.3 MiB | 26.7 / 20.0 MiB | 12 / 32.7 MiB | 6 (16.3 MiB) / 6 (16.3 MiB) | 18 / 49.0 MiB | 17 / 13 / 6 | 8,396,800 px² | 16.0 / 16.3 / 0.3 MiB |
| `after_idle_60s` | 26.4 MiB | 16.3 MiB | 26.4 / 20.2 MiB | 12 / 32.7 MiB | 6 (16.3 MiB) / 6 (16.3 MiB) | 18 / 49.0 MiB | 17 / 13 / 6 | 8,396,800 px² | 16.0 / 16.3 / 0.3 MiB |

Static control compositing triggers: `0` overflow scroll, `0` sticky, `0`
`backdrop-filter`, `6` tiled backing layers (`9` DOM nodes). GPU helper dirty
graphics remained `4.8 MiB`; GPU purgeable pool shrank from `141.2 MiB` to
`5.2 MiB` by `after_idle_10s`.

### (b) Virtualized 3,000-Row Koushi Timeline (`1280x820`, `2x`)

Room A was seeded with 3,000 synthetic timeline rows (`scrollHeight = 449,738 px`,
virtualized to `9–12` mounted `.timeline-item-frame` rows); Room B had 12 rows
(`scrollHeight = 1,457 px`). Workload sequence: 6 full scroll sweeps across
`422,927 px`, 6 room switches (`Room A <-> Room B`), 4 window width resize
cycles (`1280 -> 1440 -> 960 -> 1120 -> 1280` at fixed `2x` scale), then
leaving Room A for Room B and sampling immediately, after 10 s idle, and after
60 s idle.

| Checkpoint | WebContent Footprint | Graphics Charge (Dirty) | Dirty / Purgeable | IOSurface (cnt / bytes) | Active vs Reusable IOSurface | Shared Deducted (cnt / bytes) | Layers (live / active / tiles) | Summed Layer Area | GPU Dirty / Purgeable | Active / Reusable / Unexplained |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `before` | 157.5 MiB | 34.9 MiB | 157.5 / 85.8 MiB | 26 / 66.3 MiB | 13 (33.6 MiB) / 13 (32.7 MiB) | 45 / 116.3 MiB | 43 / 34 / 12 | 414,597,492 px² | 12.1 / 152.8 MiB | 32.7 / 32.7 / 2.2 MiB |
| `after_scroll` | 186.0 MiB | 62.5 MiB | 186.0 / 911.7 MiB | 273 / 622.7 MiB | 25 (59.5 MiB) / 248 (563.2 MiB) | 464 / 1,039.7 MiB | 43 / 34 / 12 | 390,569,272 px² | 14.4 / 187.8 MiB | 30.1 / 563.2 / 32.4 MiB |
| `after_room_change` | 187.4 MiB | 59.0 MiB | 187.4 / 723.7 MiB | 177 / 409.1 MiB | 23 (56.0 MiB) / 154 (353.1 MiB) | 228 / 560.7 MiB | 41 / 32 / 10 | 326,414,512 px² | 204.5 / 2.7 MiB | 27.4 / 353.1 / 31.7 MiB |
| `after_width_change` | 178.3 MiB | 48.7 MiB | 178.3 / 719.9 MiB | 168 / 388.5 MiB | 20 (47.7 MiB) / 148 (340.9 MiB) | 228 / 546.7 MiB | 41 / 32 / 10 | 326,414,512 px² | 10.5 / 196.8 MiB | 27.4 / 340.9 / 21.3 MiB |
| `after_leave_room_immediate` | 182.6 MiB | 51.8 MiB | 182.6 / 719.2 MiB | 168 / 388.5 MiB | 19 (48.7 MiB) / 149 (339.8 MiB) | 225 / 551.9 MiB | 36 / 28 / 6 | 14,536,262 px² | 11.2 / 196.0 MiB | 16.0 / 339.9 / 35.4 MiB |
| `after_idle_10s` | 160.0 MiB | 39.9 MiB | 160.0 / 737.2 MiB | 164 / 384.3 MiB | 13 (36.8 MiB) / 151 (347.4 MiB) | 209 / 511.1 MiB | 36 / 28 / 6 | 14,536,262 px² | 10.5 / 12.8 MiB | 16.0 / 347.5 / 23.5 MiB |
| `after_idle_60s` | 159.3 MiB | 39.9 MiB | 159.3 / 737.9 MiB | 164 / 384.3 MiB | 13 (36.8 MiB) / 151 (347.4 MiB) | 209 / 511.1 MiB | 36 / 28 / 6 | 14,536,262 px² | 10.5 / 12.8 MiB | 16.0 / 347.5 / 23.5 MiB |

Repeatability check: an independent back-to-back run on the same Mac produced
closely matching results (`273` / `622.7 MiB` IOSurfaces at `after_scroll`,
`51.8 MiB` graphics charge at `after_leave_room_immediate`, and `37.8 MiB`
dirty graphics / `163` IOSurfaces / `345.8 MiB` reusable / `21.5 MiB`
unexplained retention flat from `10 s` to `60 s` idle).

Observed compositing triggers in Koushi's `<App />` across all timeline
checkpoints:

- `overflow_scroll`: `1` (`.timeline-view`, matching `scrolling_tree_overflow_nodes: 1`)
- `position_sticky`: `1` (`.timeline-navigation-bar`, matching `scrolling_tree_sticky_nodes: 1`)
- `backdrop_filter`: `1` (`.timeline-navigation-bar` uses `backdrop-filter: blur(8px)`)
- `contain_layout_style`: `9`–`12` (`.timeline-item-frame` mounted rows; virtualized DOM stays bounded at `755`–`897` nodes)
- `tiled_backing_layer`: `12` in Room A (`414.6M px²` virtual scroll layer area) dropping to `6` (`14.5M px²`) immediately upon leaving Room A for Room B.

### Surviving Surfaces and Retention Breakdown After Leaving the Room

| Category | Static Control (`after_idle_60s`) | Timeline Peak (`after_scroll`) | Timeline Leave (`immediate`) | Timeline Idle (`after_idle_60s`) | Interpretation |
| --- | ---: | ---: | ---: | ---: | --- |
| Active backing layers | 16.0 MiB (6 tiles) | 30.1 MiB (12 tiles) | 16.0 MiB (6 tiles) | 16.0 MiB (6 tiles) | Live viewport backing tiles drop immediately on leaving Room A. |
| Reusable buffers (purgeable IOSurface) | 16.3 MiB (6 surfaces) | 563.2 MiB (248 surfaces) | 339.9 MiB (149 surfaces) | **347.5 MiB (151 surfaces)** | Dominant driver of surviving surface count & total IOSurface bytes: WebKit retains a large reclaimable/purgeable tile pool in WebContent long after leaving the room (while GPU helper purgeable drops from `196.0 MiB` to `12.8 MiB` within 10 s). |
| Unexplained retention (non-purgeable dirty) | 0.3 MiB | 32.4 MiB | 35.4 MiB | **23.5 MiB** (`13` dirty IOSurfaces vs `6` on control) | Non-purgeable dirty graphics charge settles from `51.8 MiB` to `39.9 MiB` in the first 10 s, then shows **zero decay from 10 s to 60 s**, remaining `+23.5 MiB` (`+7` dirty IOSurfaces) above static control despite identical 6-tile active geometry. |

### Reading the surviving totals against the charged graphics

The `622.7 MiB` (`after_scroll`) and `384.3 MiB` (`after_idle_60s`) IOSurface totals are resident sizes that include the reusable volatile pool (`563.2 MiB` and `347.5 MiB`, leaving `59.5 MiB` and `36.8 MiB` of active/dirty IOSurface bytes respectively). Because that volatile pool is not charged to the physical footprint and can be purged under pressure, those headline totals do not establish `backdrop-filter` retention. At the same time, this harness run still shows `39.9 MiB` of charged (non-purgeable dirty) graphics against `16.0 MiB` of active backing layers at `after_idle_60s` (~2.5×): `+23.5 MiB` of non-purgeable dirty graphics over the static control (`0.3 MiB` on the static control vs `23.5 MiB` on the timeline, `13` vs `6` dirty IOSurfaces, with zero decay from `10 s` to `60 s`, and `21.5 MiB` in the repeatability run) with no attribution. The closed `#2518` per-PID run used a different measurement and definition, so its reported low idle delta and no-excess-over-control numbers are not comparable with this harness run, and the two runs have not been reconciled. Because OS counters cannot attribute the remaining `+23.5 MiB` dirty graphics to any specific CSS trigger, the `.timeline-navigation-bar` sticky `backdrop-filter` stays an unproven candidate, not an identified cause.

### Non-root external process attribution verification (`--sample-app`)

Running `scripts/desktop-macos-webkit-graphics.mjs --sample-app` without `sudo`
against an owned `WKWebView` host process confirmed:

- `macos-responsible-pids.swift` (`responsibility_get_pid_responsible_for_pid`)
  accurately matched `com.apple.WebKit.WebContent`, `com.apple.WebKit.GPU`, and
  `com.apple.WebKit.Networking` to the exact host PID.
- `process_identity` recorded `pid@LaunchTime` (`status: "available"`),
  `footprint_shared_dedup` deducted `18` shared IOSurface references (`49.0 MiB`),
  and `layers.status` / `compositing_reasons.status` reported `"unavailable"`
  honestly (never fabricating `0`).

## Limits of Attribution

### What the counters cannot separate

1. **No per-IOSurface → DOM node / React component provenance:** macOS kernel
   memory tools (`footprint -j`, `vmmap`) aggregate by VM region category
   (`IOSurface`, `Owned physical footprint (unmapped) (graphics)`,
   `IOAccelerator (graphics)`, `CoreAnimation`). They cannot map an individual
   surviving `IOSurface` ID back to a specific DOM element or React subtree.
2. **Swap-chain buffers vs. deferred `TileController` tiles inside dirty
   `IOSurface`:** within WebContent's non-purgeable dirty `IOSurface` bytes, OS
   counters cannot separate active CoreAnimation front/back swap-chain surfaces
   from recently orphaned backing tiles awaiting WebKit's deferred reclamation
   or memory-pressure signal.
3. **GPU process internal pools:** inside `com.apple.WebKit.GPU`,
   `Owned physical footprint (unmapped) (graphics)` and `IOAccelerator (graphics)`
   combine reusable IOSurface backing pools, Metal/AGX texture heaps, and driver
   command buffers. These are tracked separately from WebContent's graphics
   charge and cannot be assigned to individual DOM elements.
4. **Implicit WebKit compositing promotions:** DOM computed-style inspection
   captures explicit CSS triggers (`position: sticky`, `backdrop-filter`,
   `overflow: auto/scroll`, `contain`, 3D `transform`, `will-change`), while
   `_caLayerTreeAsText` captures the resulting `CALayer` tree and tile geometry.
   Shipping macOS `WKWebView` does not expose per-layer WebCore compositing
   reason strings (such as overlap-testing promotion), so implicit promotions
   are inferred from active-layer deltas rather than read directly.
5. **External uninstrumented process sampling:** when `--sample-app` attaches to
   an external `koushi-desktop` binary without in-process `WKWebView` layer
   introspection, OS counters (`physical_footprint_bytes`, `dirty_bytes`,
   `purgeable_bytes`, `graphics_charge_bytes`, deduplicated `iosurface`, and
   `process_identity`) are measured directly, while `layers` and
   `compositing_reasons` report `status: "unavailable"`.

### How shared IOSurface mappings are kept from being counted twice

On macOS 26, a single WebKit `IOSurface` tile is routinely mapped into
`com.apple.WebKit.WebContent`, `com.apple.WebKit.GPU`, and the host app process
simultaneously. Naive summation across processes overcounts both bytes and
surface counts by 2×–3× (for example, `1,039.7 MiB` and `464` duplicate region
references at `after_scroll` above).

1. **Primary (`footprint_shared_dedup`):** multi-PID
   `footprint -j --swapped -p <host> -p <web> -p <gpu> -p <net>` records each
   shared VM object group in `shared[]` once per participating PID with a
   `specific_to_pid` owner (`dirty` / `reclaimable` charged only to the owning
   PID; co-mapping PIDs see `clean` mirrors or `0`-byte handles). Our parser
   groups `shared[]` by canonical sorted `pids` tuple and counts each shared
   IOSurface group's unique `regions` count and bytes **once**, recording
   `raw_sum_bytes`, `raw_sum_count`, `shared_overlap_deducted_bytes`, and
   `shared_overlap_deducted_count` for audit.
2. **Fallback 1 (`vmmap_shm_single_charge`):** when `footprint -j` is
   unavailable and full `vmmap <pid>` regions are available, shared
   (`SM=SHM`/`S/A`/`ALI`) IOSurface bytes are charged once across the process
   group (`max` across processes) while private (`SM=PRV`/`COW`) bytes stay
   per-process.
3. **Fallback 2 (`vmmap_summary_single_charge_bound`):** when only
   `vmmap --summary` is available, cross-process IOSurface is bounded to
   `max(p.iosurface_bytes)` across attributed processes.
4. **Automated regression guard:** `scripts/desktop-macos-webkit-graphics.test.mjs`
   fails if any required sample field disappears, if a replaced WebContent
   process (`pid` change or reused `pid` with changed `start_time`) is silently
   merged or mis-attributed, or if shared IOSurface bytes or region counts are
   double-counted.

## Sampler fix: macOS 26 `owned unmapped (graphics)`

The baseline sampler (`scripts/desktop-macos-memory-sampler.mjs`) and the
regression harness both use `scripts/lib/macos-memory-parser.mjs`. On macOS 26
the WebContent graphics charge appears only as the `vmmap --summary` row
`owned unmapped (graphics)` (and the `footprint -j` category
`Owned physical footprint (unmapped) (graphics)`): layer backing stores that
WebContent owns while the GPU process maps them. The parser did not know that
row, so a real WebContent capture on this host parsed as `graphics = 0`,
`non-graphics = 52.9 MiB`, when 43 MiB of it was `owned unmapped (graphics)`.
Both the row and the category now count as "other graphics"; three parser tests
in `scripts/desktop-macos-memory-sampler.test.mjs` use the macOS 26 output
shape. Earlier sampler output on macOS 26 under-reports WebContent graphics
and over-reports its non-graphics footprint by the same amount.

## Residual Risks and Unmeasured Scope

- **Single-instance collision on a shared Mac:** `koushi-desktop` enables
  `tauri-plugin-single-instance` unconditionally
  (`apps/desktop/src-tauri/src/lib.rs`), which exits a second launched
  `koushi-desktop` instance if another Koushi session is already active on the
  same Mac. Because worker rules prohibit touching or attaching to another
  session's Koushi app, the controlled comparison ran Koushi's real `<App />` +
  `TimelineView` + `styles.css` inside a dedicated real macOS `WKWebView` host,
  and `--sample-app` was verified against an owned `WKWebView` host process.
  Running `--sample-app` directly against a standalone `koushi-desktop` +
  disposable local `tuwunel` session requires a macOS desktop session with no
  other Koushi instance running.
- **60 s idle window vs. 15-minute `#2479` cache clear:** this controlled
  comparison sampled through `60 s` idle to keep worker slot runs short and
  respect the shared Mac (`#2505`). Whether the `+23.5 MiB` non-purgeable
  dirty graphics retention or the `347.5 MiB` reusable purgeable pool drops
  after 5 minutes or across the `#2479` 15-minute `WKWebsiteDataTypeMemoryCache`
  clear remains for an extended idle run (coordinated with the lead when the
  Mac is quiet).
- **Text-only synthetic rows vs. media-heavy rooms:** the 3,000-row fixture
  exercises virtualized text/reaction layout, `.timeline-view` overflow
  scrolling, and `.timeline-navigation-bar` sticky `backdrop-filter: blur(8px)`.
  Decoded image/GIF/video surfaces (`CGImage` / `ImageIO` / `IOSurface` media
  textures) will add a distinct graphics retention class and should be measured
  as a follow-up scenario under `#2503`.
- **Unproven candidate, not a cause:** `.timeline-navigation-bar`
  combines `position: sticky` with `backdrop-filter: blur(8px)` directly over
  the 449k-px `.timeline-view` overflow scroll container, and scrolling
  generates `273` IOSurface backing tiles (`622.7 MiB` total, `164` / `384.3 MiB`
  surviving 60 s after leaving the room, including `+23.5 MiB` non-purgeable
  dirty graphics). Most of those bytes are the reusable volatile pool (see
  [Reading the surviving totals](#reading-the-surviving-totals-against-the-charged-graphics)),
  so this does not establish `backdrop-filter` retention. Scoping
  `backdrop-filter` or reducing the virtualized backing-layer span remains a
  candidate to test under `#2503` before any reduction PR.
- **The #2503 historical figure (1,285 MiB graphics after about 15 h) is not
  reproduced or explained.** In this short harness run the *charged*
  (non-purgeable dirty) graphics settle to `39.9 MiB` after 60 s idle
  (`+23.5 MiB` unattributed over the static control, against `16.0 MiB` of
  active backing layers) — well below `1,285 MiB` — while the *resident*
  reusable volatile pool remains at `347.5 MiB` (`384.3 MiB` total IOSurface,
  peaking at `622.7 MiB`). A 1.3 GiB figure therefore either counted resident
  or volatile surfaces (or was read mid-activity), or something kept a large
  set of surfaces non-volatile for hours (continuously animating layers, media
  rows, a second web view, or slow accumulation of the unattributed dirty
  charge). With the sampler fix above, a long-session capture that records the
  `owned unmapped (graphics)` DIRTY vs RESIDENT split is the next measurement;
  it needs no Instruments.
