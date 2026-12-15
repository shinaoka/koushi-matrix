# macOS Desktop Memory Baseline Protocol

Status: observation-only measurement protocol for [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503).
This protocol defines how to capture repeatable per-process memory baselines for
Koushi on macOS without enforcing thresholds or changing product behavior.
Threshold calibration and automated regression gating belong to #2506; deep
WebKit graphics attribution belongs to #2504; Instruments/heap attribution belongs
to #2505.

## Fixture and server discipline

- Use **synthetic fixtures and disposable local homeservers only** (`--server=tuwunel`,
  `--server=synapse`, or `--server=dummy` for an offline/fixture-only harness).
- Never run this protocol against a real account or external homeserver.
- Run against a debug or locally signed macOS build where `vmmap` and `heap` can
  attach to the user's own process (Apple hardened runtime without
  `com.apple.security.get-task-allow` blocks `heap -s` and `vmmap`, causing
  those fields to report `failed` / `unavailable` rather than fabricating zeros).
- Keep the main window at a fixed logical size (`1280x820` by default) and
  record the display backing scale factor (`--display-scale=1` or `2`) and
  whether the #2479 15-minute `WKWebsiteDataTypeMemoryCache` clear is enabled.

## Process attribution

On macOS, `WKWebView` XPC helper processes (`com.apple.WebKit.WebContent`,
`com.apple.WebKit.GPU`, `com.apple.WebKit.Networking`) are `launchd`-parented
(`PPID = 1`), so parent-PID inspection alone cannot distinguish Koushi's helpers
from Safari or other WebKit apps.

[`scripts/desktop-macos-memory-sampler.mjs`](../../scripts/desktop-macos-memory-sampler.mjs)
resolves the app's process set conservatively:

1. **Native host (`native`):** explicit `--pid <pid>`, or automatic match only
   when exactly one `koushi-desktop` / `Koushi` process is running. Fails closed
   if zero or multiple native instances exist.
2. **WebKit helpers (`webcontent`, `gpu`, `networking`):** attributed only by
   explicit proof, in order:
   - CLI override (`--webcontent-pid`, `--gpu-pid`, `--networking-pid`),
   - `launchctl procinfo <helper_pid>` matching `responsible pid = <native_pid>`,
     `domain = pid/<native_pid>`, or `parent pid = <native_pid>`,
   - Direct PPID ancestry under `<native_pid>`, or
   - `-ClientIdentifier chat.koushi.desktop` in argv.
3. Any WebKit helper lacking attribution proof is skipped and counted in
   `warnings` rather than guessed. PID turnover across samples is counted in
   `pid_changes_by_role`.

## What is sampled

Each sampling tick runs bounded macOS CLI probes (`vmmap --summary`, `heap -s`
on `native`, optional `footprint -j` across all attributed PIDs, and optional
full `vmmap <pid>` when `--vmmap-regions` is enabled) and records:

| Process role | Metrics sampled | Source |
| --- | --- | --- |
| `native` | Physical footprint, OS-reported physical footprint peak | `vmmap --summary` (`footprint -j` fallback) |
| `native` | Live heap bytes and live allocation count | `heap -s` |
| `native` | Total dirty + compressed/swapped (`DIRTY + SWAPPED`) | `vmmap --summary` |
| `native` | Empty large & realloc dirty + compressed/swapped (`MALLOC_LARGE (empty)`, `MALLOC_LARGE_REUSABLE`, `MALLOC_REALLOC`, `MALLOC_REALLOC (empty)`), plus all empty MALLOC regions | `vmmap --summary` |
| `webcontent` | Total physical footprint and OS peak | `vmmap --summary` |
| `webcontent` | Graphics charge split into `IOSurface` vs. other graphics (`CoreAnimation`, `IOAccelerator`, `CG backing stores`, `CG raster data`, `CG image`, `CG data`, `CoreGraphics`, `CoreImage`, `CoreUI image data`, `Image IO`/`ImageIO`, `Metal`, `AGX`, `OpenGL GLSL`, `SkyLight`) | `vmmap --summary` |
| `webcontent` | Derived non-graphics footprint (`max(0, total_footprint - graphics_total)`) and `WebKit Malloc` | Derived from `vmmap --summary` |
| `gpu`, `networking` | Per-role and combined (`gpu_and_networking`) raw footprint, plus `gpu_and_networking` excluding `IOSurface` | `vmmap --summary` |
| `overall` | Deduplicated total footprint (**IOSurface charged once only**), raw un-deduplicated sum, and deducted `IOSurface` overlap | `footprint -j` or `vmmap` single-charge rule |

### Avoiding IOSurface double counting (measurement vs. assumption)

Shared `IOSurface` backing buffers are commonly mapped into both
`com.apple.WebKit.WebContent` and `com.apple.WebKit.GPU` simultaneously. Summing
individual process footprints counts those buffers twice. The sampler records
both the un-deduplicated raw sum (`overall.raw_sum_footprint_bytes`, for audit)
and the single-charge `overall.footprint_bytes`, tagging every sample with the
exact method used:

1. **`footprint_vm_object_dedup` (direct measurement, preferred):** when
   multi-PID `footprint -j --swapped -p <pid1> -p <pid2> ...` succeeds, Apple's
   `footprint` deduplicates shared VM objects across the passed PIDs using
   kernel object identities.
2. **`vmmap_shm_single_charge` (measured sharing mode + overlap assumption):**
   when `--vmmap-regions` is passed and `footprint` is unavailable, full
   `vmmap <pid>` splits `IOSurface` regions into shared (`SM=SHM`, `SM=S/A`,
   `SM=ALI`) and private (`SM=PRV`, `SM=COW`). Private `IOSurface` stays
   per-process; shared `IOSurface` is charged once as
   `max(p.iosurface_shared_bytes)` across processes, deducting
   `sum(shared) - max(shared)`.
3. **`vmmap_summary_single_charge_bound` (summary-only assumption):** when only
   `vmmap --summary` is available, `IOSurface` is charged once across the
   attributed process group as `max(p.iosurface_bytes)`, deducting
   `sum(iosurface) - max(iosurface)`. This assumes inter-process `IOSurface`
   mappings overlap up to the smaller process's `IOSurface` charge.

## Fixed idle protocol

1. **Setup:** start a disposable local server (`tuwunel` or `synapse`), launch
   Koushi against a fresh synthetic profile/fixture, wait for initial sync and
   room timeline rendering to settle, and leave the window visible and
   unobscured at `1280x820`.
2. **Warm-up window — 300 s (5 minutes):** start the sampler immediately after
   setup settles. Samples during `elapsed_s < 300` are tagged `phase: "warmup"`.
   They contribute to `run_observed_peak_bytes` and `os_reported_peak_bytes`,
   but are **excluded** from steady-state percentiles and growth-per-hour slope.
3. **Idle window — 1,800 s (30 minutes):** hands-off idle with no user input,
   scrolling, resizing, or room switching. Samples at `elapsed_s >= 300` are
   tagged `phase: "idle"` and collected every **60 s** (31 idle samples from
   `t = 300 s` through `t = 2,100 s`).
   - Note: with the default #2479 15-minute WebKit memory cache clear enabled,
     two cache clears occur during a 30-minute idle window; their sawtooth
     effect is smoothed by OLS regression and visible in per-tick samples.
   - Optional extended runs (e.g. 8–24 hours) use the same command with
     `--idle-seconds=28800` (or `86400`).

## Growth-per-hour derivation

Over the `n` numeric idle-window samples `{(t_i, y_i)}` (seconds, bytes):

- **OLS linear regression slope (primary):**
  $$\text{slope}_{\text{B/s}} = \frac{\sum (t_i - \bar{t})(y_i - \bar{y})}{\sum (t_i - \bar{t})^2}, \qquad \text{growth}_{\text{MiB/h}} = \frac{\text{slope}_{\text{B/s}} \times 3600}{1024^2}$$
  Reported together with $R^2$ (`null` when the series is constant) so readers
  can distinguish steady monotonic drift from transient variance.
- **Endpoint delta (companion check):**
  $$\text{delta}_{\text{MiB/h}} = \frac{(y_{\text{last}} - y_{\text{first}}) / 1024^2}{(t_{\text{last}} - t_{\text{first}}) / 3600}$$
- When fewer than 2 valid idle samples exist or elapsed idle time is `0`, both
  slopes report `unavailable` (`null` in JSON) — never a fabricated `0`.

## Provisional reference targets (informational only)

Issue #2503 lists provisional steady-state targets for later calibration:
`300 MiB` native, `400 MiB` WebContent, `100 MiB` GPU + Networking combined,
`800 MiB` overall, and at most `5 MiB/hour` sustained growth after warm-up.
This protocol displays them for reference only and **never** gates or fails a
run on them.

## Private-data-free artifact contract

Committed or shared baseline artifacts contain **aggregates and metadata only**:

- Allowed: schema version, git SHA, app version, OS/arch/macOS version,
  synthetic fixture/server token, protocol timings, per-role numeric byte
  aggregates, PID turnover counts, deduplication method tokens, and closed
  warnings.
- Prohibited: raw `vmmap`/`heap`/`footprint` text dumps, memory addresses,
  command-line arguments, home-directory paths (`/Users/...`, `/home/...`),
  Matrix user/room/event IDs, room names, message bodies, access tokens, or
  external homeserver URLs.
- Before writing any JSON or Markdown output, `assertPrivateDataFree()` scans
  the full payload and aborts on any forbidden pattern.

## Running the sampler

Check tool availability on macOS:

```bash
node scripts/desktop-macos-memory-sampler.mjs --check-tools
```

Run the standard fixed idle baseline (5 min warm-up + 30 min idle at 60 s cadence):

```bash
node scripts/desktop-macos-memory-sampler.mjs \
  --server=tuwunel \
  --fixture=synthetic-idle-room \
  --window-size=1280x820 \
  --display-scale=2 \
  --warmup-seconds=300 \
  --idle-seconds=1800 \
  --interval-seconds=60 \
  --out-json=/tmp/koushi-macos-baseline.json \
  --out-md=docs/qa/macos-memory-baseline-main.md
```

Re-render Markdown from a saved aggregate JSON on any OS:

```bash
node scripts/desktop-macos-memory-sampler.mjs \
  --render-md=/tmp/koushi-macos-baseline.json \
  --out-md=docs/qa/macos-memory-baseline-main.md
```
