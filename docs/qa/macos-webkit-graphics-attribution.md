# macOS WebKit graphics memory attribution (#2504)

Status: measured on one Mac on 2026-12-15, CLI tools only (no Instruments).
Parent: [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503).
Related: [baseline protocol](macos-memory-baseline-protocol.md),
[regression harness](macos-memory-regression.md) (#2506). Native heap
attribution (#2505) is a separate document.

## Answer in brief

- **Where the WebContent graphics charge lives on macOS 26.** WebKit's layer
  backing stores are IOSurfaces *owned* by `com.apple.WebKit.WebContent` and
  *mapped* by `com.apple.WebKit.GPU` and the UI process (the app). `vmmap`
  shows them in WebContent only as `owned unmapped (graphics)`, and `footprint`
  shows them as `Owned physical footprint (unmapped) (graphics)`. WebContent
  has no `IOSurface` mappings of its own. Neither the GPU process nor the UI
  process is charged for them (GPU footprint 15–33 MiB, UI 22–28 MiB throughout).
- **The repo's sampler misread this.** `scripts/lib/macos-memory-parser.mjs`
  did not know either category, so it reported a WebContent graphics charge of
  `0` and put the whole charge under "non-graphics". This PR fixes that and
  adds tests (see [Sampler fix](#sampler-fix)).
- **After idle, every MiB charged to graphics is explained by live layers.**
  The charged graphics (non-volatile surfaces) equals the CALayer contents
  estimate within 1–4 % in the app harness: 28–29 MiB charged against
  27.4–28.5 MiB for 11 layers with contents, in every idle sample, across
  scrolling, room changes, width changes and after leaving the room.
- **What stays resident is a volatile, reusable pool, and it is not charged.**
  After scrolling or resizing, about 390 MiB of volatile IOSurfaces (owned by
  WebContent, mapped by GPU) stays resident for at least 300 s with 93 % of
  system memory free. Up to about 945 MiB is resident at peak. Volatile
  surfaces are excluded from physical footprint, and the kernel can purge them
  under memory pressure.
- **The transient spike is real but short.** Right after a workload, before
  WebKit marks back buffers volatile, `vmmap` shows WebContent physical
  footprint up to 784 MiB, with 374 MiB of non-volatile graphics. It is back
  at baseline in the next sample, 10 s later or less.
- **The virtualized 3,000-row timeline does not retain more than a static
  control.** It retains less: 29 MiB charged against 47 MiB for a static
  3,000-row document. Leaving the room changes nothing in the app, because its
  layer count and backed area stay the same. Only the static control showed retention that
  live layers do not explain: 31 MiB after its content shrank (85 MiB charged
  against 53.7 MiB estimated).
- **No app fix.** These runs name no code-level or region-level cause in
  Koushi. They do not reproduce the #2503 historical observation (1,285 MiB
  graphics after about 15 h). What would have to be true for that figure is
  listed under [Limits](#limits-of-the-attribution).

## Host and constraints

| Item | Value |
| --- | --- |
| OS / WebKit | macOS 26.7.2 (25G332), arm64; system WebKit 21624.5.1.11.3 (the same framework Koushi's Tauri/wry window loads) |
| Display scale | 2 (backing scale factor recorded on every sample, fixed for every run) |
| Window | 1280×820 pt, full-size content view with a transparent title bar (Koushi's `titleBarStyle: Overlay`), visible and not occluded in every sample (`NSWindow.occlusionState`), `document.visibilityState = visible` |
| Memory pressure | 93 % free system-wide (`memory_pressure -Q`), so the kernel had no reason to purge volatile surfaces |
| Not available | Xcode / Instruments / `xctrace` (Command Line Tools only), `sudo`, accessibility permission (System Events scripting does not return), so the shipped app's UI cannot be driven from the CLI |

### Which CLI tools worked

| Tool | Target | Result |
| --- | --- | --- |
| `vmmap --summary <pid>` | WebContent, GPU, Networking, UI | Worked without root. Gives the per-region `DIRTY`, `SWAPPED`, `VOLATILE`, `NONVOL`, `EMPTY` and `owned unmapped (graphics)` rows. |
| `vmmap <pid>` (full) | GPU, UI, WebContent | Worked. Lists each IOSurface mapping with `PURGE=N/V/E` (non-volatile / volatile / emptied). Used for counts, purgeability and survival. Addresses stay in memory and are never written. |
| `footprint <pid>` | all | Worked. `Owned physical footprint (unmapped) (graphics)` gives dirty and reclaimable bytes. |
| `footprint --unmapped` | WebContent | **Unavailable**: "Must run as root". It would name every process that maps WebContent-owned memory. |
| `heap -s` | WebContent | Worked (malloc zones only, no graphics). |
| `leaks` | WebContent | **Unavailable**: "Process is not debuggable" (no `get-task-allow`). |
| `launchctl procinfo` | helpers | **Unavailable** without root (as the baseline protocol already notes). |
| `ps`, `memory_pressure` | — | Worked. `log show` / `log stream` were not needed. `sample` was not used (no CPU question here). |
| Layer tree / compositing reasons (`layerTreeAsText`, Web Inspector Layers tab, Instruments Core Animation) | — | **Unavailable** from the CLI. Replaced by a CALayer census in the UI process and a computed-style scan in the page (see below). |

## Method

### Why a probe host instead of the shipped binary

The issue asks for layer counts, layer areas and controlled scroll, room and
width workloads. On this host the shipped app's WebKit layer tree cannot be
read, and its window cannot be scrolled or resized, without Instruments or
accessibility permission. So the measurement loads Koushi's **real frontend**
(`apps/desktop/appHarness.html`, the full `<App />` over the recording mock
Tauri IPC that the Playwright suite uses, built in production mode) into a
minimal AppKit host,
[`scripts/macos-webkit-graphics/WebKitGraphicsProbe.swift`](../../scripts/macos-webkit-graphics/WebKitGraphicsProbe.swift).
The host uses the same system `WKWebView` and the same window style. It is
driven by JSON commands on stdin, and the driver is
[`run-probe.mjs`](../../scripts/macos-webkit-graphics/run-probe.mjs).
What differs from the shipped app is listed under [Limits](#limits-of-the-attribution).

### Matching helpers to the app; process replacement

The probe reads its own helpers' PIDs through WKWebView SPI:
`_webProcessIdentifier`, `_gpuProcessIdentifier` and the data store's
`_networkProcessIdentifier`. It does this at every sample, so attribution is
exact, needs no `sudo`, and catches a replaced helper (the driver records
`pids_stable` and `webViewWebContentProcessDidTerminate`). In both runs all
three helpers kept the same PID and WebContent was never terminated. An
unattributed role would be recorded as `unattributed` and never guessed. For
the shipped app, the baseline protocol's `sudo launchctl procinfo` path is
still the only proof-grade attribution. A non-root heuristic, which was not run
here, is described under [Shipped app cross-check](#shipped-app-cross-check).

### What a sample records

Every sample is an aggregate, and the private-data rules of the baseline
protocol apply:

1. **Layer census (UI process).** A recursive walk of the window's CALayer
   tree. Under WebKit's remote layer tree, the UI process holds one CALayer per
   composited web layer (`WKCompositingLayer`, plus `CABackdropLayer` and
   `CATransformLayer` where used). It counts layers, layers with contents
   (`CAIOSurface` backing stores) and bounds areas, and computes an
   active-backing estimate: contents area × `contentsScale`² × 4 bytes
   (RGBA8).
2. **Compositing candidates (page).** A computed-style scan for the usual
   compositing reasons (`position: fixed/sticky`, `will-change`, transforms,
   `backdrop-filter`, `filter`, animations, blend modes, overflowing scrollers,
   video/canvas/iframe, images), with counts and total/visible areas. WebKit's
   actual compositing reasons are not exposed, so this is a proxy.
3. **Per process** (WebContent, GPU, Networking, UI): the `vmmap --summary`
   physical footprint and graphics rows, full-`vmmap` IOSurface mappings split
   by `PURGE=` state, and `footprint` categories.
4. **IOSurface survival.** The set of GPU-mapped surfaces at a peak mark,
   intersected with every later sample.

### Scenario

There are two pages, each with its own fresh probe and helpers, and the same
schedule. "Before" is taken 5 s after the first open. Each workload is followed
by samples **immediately** (the sample starts when the workload ends and takes
4–15 s, WebContent first), **after 10 s idle** and **after 120 s idle**.

- **Static control:** `static-control.html`, 3,000 timeline-shaped rows (avatar,
  two lines, a reaction chip on every fifth row) in one `overflow: auto`
  scroller, with no virtualization and no React. "Room change" replaces the
  3,000 rows with another 3,000. "Leave" replaces them with 30.
- **App:** two 3,000-row rooms and a 30-row DM, seeded into the harness with the
  row shape of `e2e/support/rendererBudgetFixtures.ts`. The timeline
  virtualizes, so 12 rows are mounted out of 3,000.
- **Scroll:** 120 steps (top and back), three frames per step.
  **Room change:** six alternations between the two 3,000-row rooms, each with
  a 10-step scroll. **Width change:** three cycles of 1024 → 760 → 1440 →
  1280 pt at a fixed height, with scrolls around them. The sample right after
  this is the **high-usage peak mark**. **Leave:** open the 30-row DM, then
  sample immediately and after 10, 120 and 300 s idle.

## Results

Columns: *CA layers* comes from the UI-process census. *Active backing est.* is
the contents area × scale² × 4 bytes. *WC footprint* is `vmmap` → `footprint`,
taken a few seconds apart within the sample. *Owned-unmapped gfx* is the
graphics charge. *GPU-mapped IOSurfaces* is the count plus non-volatile
(`PURGE=N`) and volatile (`PURGE=V`) virtual bytes. *Kept since peak mark*
counts the peak-mark surfaces that are still mapped.

### Virtualized 3,000-row timeline (app)

| Sample | t (s) | CA layers / with contents | Active backing est. (MiB) | Rendered rows / DOM nodes | WC footprint vmmap → footprint (MiB) | WC owned-unmapped gfx: vmmap dirty / footprint dirty / reclaimable (MiB) | GPU-mapped IOSurfaces: count, non-volatile, volatile (MiB) | Kept since peak mark | GPU / UI footprint (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| baseline.before | 5 | 41 / 11 | 28.3 | 12 / 925 | 107.4 → 107.0 | 29.0 / 29.0 / 33.0 | 38, 29.2, 32.7 | – | 20.9 / 22.0 |
| scroll.immediate | 16 | 41 / 11 | 28.5 | 12 / 925 | 784.2 → 146.0 | 373.9 / 53.0 / 2013.0 | 437, 29.7, 1271.4 | – | 29.8 / 26.9 |
| scroll.idle_10s | 30 | 41 / 11 | 28.4 | 12 / 925 | 116.1 → 116.0 | 29.1 / 29.0 / 391.0 | 148, 29.7, 390.9 | – | 17.5 / 26.8 |
| scroll.idle_120s | 154 | 41 / 11 | 28.4 | 12 / 925 | 115.7 → 116.0 | 29.1 / 29.0 / 391.0 | 148, 29.7, 390.9 | – | 17.5 / 26.8 |
| room_change.immediate | 170 | 41 / 11 | 28.2 | 12 / 925 | 446.2 → 124.0 | 318.2 / 39.0 / 443.0 | 180, 39.9, 442.6 | – | 25.2 / 25.9 |
| room_change.idle_10s | 185 | 41 / 11 | 28.1 | 12 / 925 | 112.7 → 113.0 | 28.9 / 29.0 / 393.0 | 162, 29.4, 392.5 | – | 16.5 / 25.9 |
| room_change.idle_120s | 309 | 41 / 11 | 28.1 | 12 / 925 | 112.6 → 113.0 | 28.9 / 29.0 / 393.0 | 162, 29.4, 392.5 | – | 16.5 / 25.9 |
| high_usage.peak_mark | 325 | 41 / 11 | 27.4 | 12 / 925 | 639.3 → 115.0 | 410.7 / 28.0 / 917.0 | 321, 28.7, 917.3 | – | 33.3 / 24.8 |
| width_change.idle_10s | 339 | 41 / 11 | 27.4 | 12 / 925 | 114.5 → 115.0 | 28.1 / 28.0 / 388.0 | 175, 28.7, 387.9 | 175/321 | 16.4 / 24.8 |
| width_change.idle_120s | 464 | 41 / 11 | 27.4 | 12 / 925 | 114.4 → 114.0 | 28.1 / 28.0 / 388.0 | 175, 28.7, 387.9 | 175/321 | 16.4 / 24.8 |
| pre_leave | 471 | 41 / 11 | 27.4 | 12 / 925 | 679.0 → 117.0 | 303.3 / 28.0 / 872.0 | 295, 28.7, 871.5 | 259/321 | 24.1 / 24.8 |
| leave.immediate | 475 | 41 / 11 | 27.6 | 12 / 926 | 178.2 → 122.0 | 91.7 / 35.0 / 508.0 | 193, 28.9, 454.6 | 184/295 | 24.4 / 24.8 |
| leave.idle_10s | 491 | 41 / 11 | 27.6 | 12 / 926 | 114.0 → 114.0 | 28.3 / 28.0 / 390.0 | 176, 28.9, 389.8 | 167/295 | 16.4 / 24.8 |
| leave.idle_120s | 615 | 41 / 11 | 27.6 | 12 / 926 | 114.0 → 114.0 | 28.3 / 28.0 / 390.0 | 176, 28.9, 389.8 | 167/295 | 16.4 / 24.8 |
| leave.idle_300s | 800 | 41 / 11 | 27.6 | 12 / 926 | 114.0 → 114.0 | 28.3 / 28.0 / 390.0 | 176, 28.9, 389.8 | 167/295 | 16.4 / 24.8 |

### Static control (3,000 static rows)

| Sample | t (s) | CA layers / with contents | Active backing est. (MiB) | Rendered rows / DOM nodes | WC footprint vmmap → footprint (MiB) | WC owned-unmapped gfx: vmmap dirty / footprint dirty / reclaimable (MiB) | GPU-mapped IOSurfaces: count, non-volatile, volatile (MiB) | Kept since peak mark | GPU / UI footprint (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| baseline.before | 5 | 34 / 16 | 46.2 | 3000 / 18608 | 124.1 → 115.0 | 47.0 / 47.0 / 47.0 | 48, 47.3, 46.7 | – | 19.8 / 21.9 |
| scroll.immediate | 16 | 34 / 16 | 46.2 | 3000 / 18608 | 631.9 → 109.0 | 300.2 / 47.0 / 2281.0 | 499, 47.7, 1184.0 | – | 28.8 / 27.9 |
| scroll.idle_10s | 31 | 34 / 16 | 46.2 | 3000 / 18608 | 105.3 → 105.0 | 47.0 / 47.0 / 2281.0 | 131, 47.7, 303.5 | – | 17.2 / 27.8 |
| scroll.idle_120s | 155 | 34 / 16 | 46.2 | 3000 / 18608 | 105.2 → 105.0 | 47.0 / 47.0 / 2281.0 | 131, 47.7, 303.5 | – | 17.2 / 27.9 |
| room_change.immediate | 171 | 34 / 16 | 46.2 | 3000 / 18608 | 353.6 → 110.0 | 281.9 / 47.0 / 739.0 | 275, 47.7, 739.1 | – | 23.0 / 26.1 |
| room_change.idle_10s | 186 | 34 / 16 | 46.2 | 3000 / 18608 | 109.7 → 110.0 | 47.0 / 47.0 / 739.0 | 187, 47.7, 383.0 | – | 15.4 / 26.0 |
| room_change.idle_120s | 310 | 34 / 16 | 46.2 | 3000 / 18608 | 109.6 → 110.0 | 47.0 / 47.0 / 739.0 | 187, 47.7, 383.0 | – | 15.3 / 25.6 |
| high_usage.peak_mark | 326 | 34 / 16 | 46.2 | 3000 / 18608 | 591.3 → 110.0 | 294.1 / 47.0 / 920.0 | 357, 47.7, 920.3 | – | 23.1 / 25.7 |
| width_change.idle_10s | 341 | 34 / 16 | 46.2 | 3000 / 18608 | 110.0 → 110.0 | 47.0 / 47.0 / 892.0 | 216, 47.7, 378.3 | 216/357 | 15.4 / 25.6 |
| width_change.idle_120s | 466 | 34 / 16 | 46.2 | 3000 / 18608 | 110.0 → 110.0 | 47.0 / 47.0 / 892.0 | 216, 47.7, 378.3 | 216/357 | 15.4 / 27.3 |
| pre_leave | 473 | 34 / 16 | 46.2 | 3000 / 18608 | 498.8 → 110.0 | 241.4 / 47.0 / 888.0 | 342, 47.7, 888.2 | 288/357 | 23.0 / 27.3 |
| leave.immediate | 478 | 34 / 16 | 46.2 | 30 / 194 | 148.0 → 123.0 | 85.0 / 85.0 / 394.0 | 186, 67.4, 365.8 | 185/342 | 32.8 / 27.2 |
| leave.idle_10s | 493 | 24 / 8 | 53.7 | 30 / 194 | 121.1 → 121.0 | 85.0 / 85.0 / 346.0 | 181, 67.4, 345.6 | 180/342 | 19.1 / 27.2 |
| leave.idle_120s | 618 | 24 / 8 | 53.7 | 30 / 194 | 121.1 → 121.0 | 85.0 / 85.0 / 346.0 | 181, 67.4, 345.6 | 180/342 | 19.1 / 27.3 |
| leave.idle_300s | 803 | 24 / 8 | 53.7 | 30 / 194 | 121.1 → 121.0 | 85.0 / 85.0 / 346.0 | 181, 67.4, 345.6 | 180/342 | 19.1 / 27.3 |

A short smoke run of each page, with 1–3 s idles, gave the same idle values
to within 0.1 MiB (app 28.1–29.3 MiB charged; control 47.0 MiB, and 85.0 MiB
after leaving), so the shape is reproducible on this host.

### Physical footprint, graphics charge, mappings and purgeability, separated

These are four different quantities, and on macOS 26 they diverge sharply:

| Quantity (app, after high usage + 120 s idle) | Value | Source |
| --- | ---: | --- |
| WebContent physical footprint | 114 MiB | `vmmap` / `footprint` (agree within 1 MiB at idle) |
| … of which graphics charge (owned, non-volatile) | 28 MiB | `owned unmapped (graphics)` DIRTY = `footprint` dirty |
| … of which `WebKit Malloc` (non-graphics) | 69 MiB | `footprint` |
| Owned graphics **resident** (charged + volatile) | 416 MiB | `owned unmapped (graphics)` RESIDENT |
| GPU-process IOSurface mappings | 175 surfaces / 417 MiB virtual (28.7 MiB non-volatile, 387.9 MiB volatile) | full `vmmap`, `PURGE=` |
| UI-process IOSurface mappings | 91 surfaces / 160.6 MiB (28.7 MiB non-volatile) | full `vmmap` |
| GPU / UI physical footprint | 16 / 25 MiB | mapping another task's IOSurface is not charged to the mapper |

At idle, `vmmap`'s DIRTY and `footprint`'s dirty for the owned graphics agree
(28.1 vs 28.0 MiB) while RESIDENT is 416 MiB. Both footprint figures therefore
exclude volatile pages. `footprint`'s "reclaimable" column for the category
tracks the volatile bytes (388 MiB here). It also keeps a high-water value for
a while after a burst (2,281 MiB in the control), so it is not a snapshot of
current purgeable bytes.

The large gap between `vmmap` and `footprint` in the *immediate* rows is a
matter of timing, not of method. WebContent is sampled first, and by the time
`footprint` runs a few seconds later, WebKit has already marked the back
buffers volatile.

### High usage vs after leaving the room (aggregates only)

| | App: peak mark | App: leave + 300 s | Control: peak mark | Control: leave + 300 s |
| --- | ---: | ---: | ---: | ---: |
| CA layers (WKCompositingLayer) | 41 (35) | 41 (35) | 34 (30) | 24 (20) |
| Layers with contents / total layer bounds area¹ | 11 / 267.6 Mpt² | 11 / 16.6 Mpt² | 16 / 259.3 Mpt² | 8 / 14.0 Mpt² |
| Active backing estimate | 27.4 MiB | 27.6 MiB | 46.2 MiB | 53.7 MiB |
| Compositing candidates (computed style) | 1 scroller (465 kpt² visible), 1 sticky + 1 backdrop-filter (15 kpt² each), 3 2-D transforms (1 kpt²) | unchanged | 1 scroller (1,050 kpt²) | unchanged |
| GPU-mapped surfaces | 321 (917 MiB volatile) | 176, 167 of them from the peak mark set | 357 (920 MiB volatile) | 181, 180 from the peak mark set |
| Non-volatile surfaces (GPU / UI) | 28.7 / 28.7 MiB | 28.9 / 28.9 MiB | 47.7 / 47.7 MiB | 67.4 / 85.7 MiB |
| Charged graphics (WebContent) | 28 MiB | 28 MiB | 47 MiB | 85 MiB |

¹ Bounds area is dominated by the scrolled-contents layer, which is as tall as
the whole scroll height (about 285,000 pt for 3,000 rows) but is backed only
by visible tiles. That is why it falls on leaving while the backing estimate
does not.

The `CABackdropLayer` comes from the one `backdrop-filter` element (the sticky
header). The `CATransformLayer` comes from a 2-D-transformed element. Neither
grows with rows, rooms or width. The virtualized timeline mounts 12 rows,
whatever the room or scroll position, so its layer count and backed area are
the same before and after leaving.

### Active layers, reusable buffers, unexplained retention

| Class | App (leave + 300 s) | Control (leave + 300 s) | How it is identified |
| --- | ---: | ---: | --- |
| **Active layers** (charged) | 27.6 MiB estimated; 28 MiB charged | 53.7 MiB estimated | CALayer contents in the UI process; matches the non-volatile surfaces |
| **Reusable buffers** (resident, volatile, not charged) | ≈ 390 MiB | ≈ 345 MiB | `PURGE=V` GPU-mapped surfaces owned by WebContent; survive ≥ 300 s without memory pressure |
| **Unexplained retention** (charged − active) | ≈ 0.4 MiB (1 %) | ≈ 31 MiB | charged non-volatile bytes with no live layer contents to match |

The control's 31 MiB is two window-sized RGBA8 buffers (2 × 2560 × 1640 × 4 B
≈ 32 MiB). They appeared when the content shrank to 30 rows (layers with
contents went from 16 tiles to 8) and are mapped non-volatile by the UI
process (85.7 MiB) but not by the GPU process (67.4 MiB). The probable
explanation is a front/back buffer pair for a newly untiled layer that WebKit
keeps non-volatile. That cannot be confirmed without WebKit's internal layer
dump or Instruments. It happens in plain WebKit with no app code, and the app
page does not show it.

## Shipped app cross-check

**This was not measured.** A debug `koushi-desktop` built from `main`,
launched from a throwaway profile and `.app` bundle, exits within 2 s. On
macOS, `tauri-plugin-single-instance` keys on the app identifier, and a
regular Koushi install was already running on this host. The new process
handed its launch to that instance (whose only action is to show its main
window) and quit. `main` has no QA switch to disable single-instance, and
closing someone else's running app was out of scope. The shipped binary's
helpers were therefore never sampled here.

The probe's accounting applies to the shipped app as far as it uses the same
system WebKit (it does: wry hosts a plain `WKWebView`). The numbers above have
not been confirmed for the shipped binary. To repeat this on a host with no
other Koushi instance running, without `sudo`:

1. Record the PIDs of all `com.apple.WebKit.{WebContent,GPU,Networking}`
   processes.
2. Launch Koushi.
3. After about 15 s, take the helpers that were not there before. Accept
   exactly one per role, and treat any other count as unattributed.

This launch-window diff is a heuristic. A helper started by another WebKit app
in the same window would be misattributed, so `sudo launchctl procinfo` stays
the proof-grade path. Then read `owned unmapped (graphics)` DIRTY vs RESIDENT
from WebContent and the `PURGE=` split from GPU, as in the tables above.

## Sampler fix

The baseline sampler (`scripts/desktop-macos-memory-sampler.mjs`) and the
regression harness both use `scripts/lib/macos-memory-parser.mjs`. Before this
PR, a real WebContent `vmmap --summary` on this host parsed as `graphics = 0`,
`non-graphics = 52.9 MiB`, when 43 MiB of it was `owned unmapped (graphics)`.
Both the `vmmap` row and the `footprint -j` category now count as "other
graphics". Two parser tests use the macOS 26 output shape.

The single-charge IOSurface deduction is unchanged. On this host it is
harmless, because the GPU process's IOSurface mappings have zero
dirty/resident charge. Note, however, that its premise ("shared IOSurface
counted in both WebContent and GPU") does not describe macOS 26, where the
owner is charged and the mappers are not.

## Limits of the attribution

- **A probe host, not the shipped binary.** The shipped binary could not be
  sampled on this host (see [Shipped app cross-check](#shipped-app-cross-check)).
  The page is Koushi's real frontend
  over mock IPC, in the same system WebKit and window style. Not exercised:
  wry/Tauri `WKWebViewConfiguration` details, the native 15-minute
  `WKWebsiteDataTypeMemoryCache` clear (#2479, which in any case targets the
  resource cache, not layer buffers), real Matrix sync traffic, media decode,
  multiple windows, and minimize/occlusion transitions.
- **No WebKit-internal truth.** Compositing reasons come from a computed-style
  proxy, and the active-backing estimate assumes RGBA8 at the layer's
  `contentsScale`. Wide-colour (RGBA16F) or padded buffers would make the
  estimate low. It matched within 1–4 % here, which suggests RGBA8.
- **Timing granularity.** A sample takes 4–15 s, so the "immediate" rows mix
  pre- and post-volatility states. The volatility transition lands somewhere
  inside the first sample after a workload.
- **Owner/mapper proof needs root.** `footprint --unmapped` would list every
  mapper of WebContent-owned memory but requires root. The GPU/UI mapping
  correspondence here was established by matching byte totals.
- **An unrelated WKWebView host was running during the windows.** An earlier
  attempt left behind a small test host with one static page. It had its own
  UI, WebContent and GPU processes and was stopped after the runs. Every figure
  here is per PID, taken from helpers matched to the probe through SPI, so its
  helpers are not counted. It did use part of system memory and the shared
  compositor (WindowServer).
- **One host, short runs.** About 13 minutes per page with 93 % free memory:
  the kernel never purged the volatile pool. Behaviour under memory pressure,
  and over 8–24 h, was not measured. That belongs to the #2506 long-session
  lane, which can now read the graphics charge correctly.
- **The #2503 historical figure (1,285 MiB graphics) is not explained.** In
  these runs the *charged* graphics returns to the live-layer size within
  10 s, while the *resident* volatile pool reaches about 0.4–0.9 GiB. A
  1.3 GiB figure therefore means one of two things. Either it counted the
  resident or volatile pool (for example a RESIDENT column, or a reading taken
  mid-activity), or something kept a large set of surfaces non-volatile for
  hours. Candidates for the latter that these runs did not cover: continuously
  animating or updating layers (typing indicators, spinners, GIF/video), media
  rows, many simultaneously composited elements, or a second web view. With
  the sampler fixed, a long-session capture that records the
  `owned unmapped (graphics)` DIRTY vs RESIDENT split is the next measurement.
  It needs no Instruments.

## Reproduce

macOS with Command Line Tools. No `sudo`, Xcode or accessibility permission is
needed.

```bash
npm --prefix apps/desktop ci
NODE_ENV=production node scripts/macos-webkit-graphics/build-harness.mjs /tmp/koushi-2504-harness
swiftc -O -o /tmp/wkgfx-probe scripts/macos-webkit-graphics/WebKitGraphicsProbe.swift \
  -framework AppKit -framework WebKit -framework IOSurface
node scripts/macos-webkit-graphics/run-probe.mjs --page=control --out=/tmp/run-control.json
node scripts/macos-webkit-graphics/run-probe.mjs --page=app --out=/tmp/run-app.json
node scripts/macos-webkit-graphics/summarize.mjs /tmp/run-app.json /tmp/run-control.json
```

The probe opens a visible 1280×820 window without activating itself. Keep it
unobscured: an occluded window changes WebKit's visibility state, and the
summary prints whether every sample was visible. Each run takes about
13.5 minutes with the default idles (`--idle-short=10 --idle-long=120
--idle-leave=300`).
