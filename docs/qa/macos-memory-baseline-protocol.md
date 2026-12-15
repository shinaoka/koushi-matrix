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
  record the host display backing scale factor (`--display-scale=1` or `2`,
  matching the actual display) and whether the #2479 15-minute
  `WKWebsiteDataTypeMemoryCache` clear is enabled (`--webkit-cache-clear=enabled`
  or `disabled`; omitting the flag records `unknown` rather than asserting an
  unchecked state).

## Process attribution

On macOS, `WKWebView` XPC helper processes (`com.apple.WebKit.WebContent`,
`com.apple.WebKit.GPU`, `com.apple.WebKit.Networking`) are `launchd`-parented
(`PPID = 1`) and carry no `-ClientIdentifier` flag in `argv`, so parent-PID
and command-line inspection alone cannot distinguish Koushi's helpers from
Safari or other WebKit apps.

> [!IMPORTANT]
> On macOS (verified on macOS 26), `launchctl procinfo <pid>` **requires root
> privileges** (`This subcommand requires root privileges: procinfo`). Without
> `sudo`, automatic helper attribution cannot inspect `responsible pid` or
> `domain = pid/<native_pid>`, so zero WebKit helpers are attributed unless
> their PIDs are passed explicitly. Run full baseline captures under `sudo`, or
> pass `--webcontent-pid`, `--gpu-pid`, and `--networking-pid` explicitly.

[`scripts/desktop-macos-memory-sampler.mjs`](../../scripts/desktop-macos-memory-sampler.mjs)
resolves the app's process set conservatively:

1. **Native host (`native`):** explicit `--pid <pid>`, or automatic match only
   when exactly one `koushi-desktop` / `Koushi` process is running. Fails closed
   if zero or multiple native instances exist.
2. **WebKit helpers (`webcontent`, `gpu`, `networking`):** attributed only by
   explicit proof, in order:
   - CLI override (`--webcontent-pid`, `--gpu-pid`, `--networking-pid`),
   - `launchctl procinfo <helper_pid>` (requires `sudo` on macOS) matching
     `responsible pid = <native_pid>`, `domain = pid/<native_pid>`, or
     `parent pid = <native_pid>`,
   - Direct PPID ancestry under `<native_pid>`, or
   - `-ClientIdentifier chat.koushi.desktop` in argv.
3. Any WebKit helper lacking attribution proof is skipped and counted in
   `warnings` rather than guessed. PID turnover across samples is counted in
   `pid_changes_by_role`.
4. In any non-one-shot baseline run, a tick with zero attributed `webcontent`
   processes is marked incomplete (`incomplete_roles: ["webcontent: not attributed"]`)
   with `overall.status = "partial"` and `overall.footprint_bytes = null`, so a
   native-only run without `sudo` or explicit helper PIDs fails closed as
   `stopped_partial` with exit code `1` instead of reporting `completed`.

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
| `webcontent` | Graphics charge split into `IOSurface` vs. other graphics (`CoreAnimation`, `IOAccelerator`, `CG backing stores`, `CG raster data`, `CG image`, `CG data`, `CoreGraphics`, `CoreImage`, `CoreUI image data`, `Image IO`/`ImageIO`, `Metal`, `AGX`, `OpenGL GLSL`, `SkyLight`, and macOS 26 `owned unmapped (graphics)` — layer backing stores WebContent owns while the GPU process maps them, see [#2504](macos-webkit-graphics-attribution.md)) | `vmmap --summary` |
| `webcontent` | Derived non-graphics footprint (`max(0, total_footprint - graphics_total)`) and `WebKit Malloc` | Derived from `vmmap --summary` |
| `gpu`, `networking` | Per-role and combined (`gpu_and_networking`) raw footprint, plus `gpu_and_networking` excluding `IOSurface` | `vmmap --summary` |
| `overall` | Deduplicated total footprint (**IOSurface charged once only**), raw un-deduplicated sum, and deducted `IOSurface` overlap | `footprint -j` or `vmmap` single-charge rule |

- Fail-closed sampling contract:
  - If any attributed process lacks a valid footprint measurement on a tick — or
    if a non-one-shot tick has zero attributed `webcontent` processes
    (`webcontent: not attributed`) — that tick and `overall` are marked
    `partial` (with the measured/total process count or missing-attribution
    detail) or `failed`, with `null` totals rather than dropping the missing
    process and reporting `available`.
  - Any unparseable numeric cell in a known `vmmap` or `footprint` column marks
    that probe `failed` rather than substituting `0`.
  - A tick where every probe fails is marked `failed`; a run that stops early,
    is interrupted, lacks attributed WebContent helpers, has a shorter complete
    idle window than requested, or ends with zero complete idle samples records
    `stopped_partial` / `interrupted_partial` / `failed` with a `stop_reason`,
    preserves any existing `--out-md` capture by writing to `<out-md>.partial`,
    and exits non-zero.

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

### 1. Build a debug (or ad-hoc locally signed) macOS binary

Ensure the vendored Matrix SDK submodule is initialized and build an unsigned
debug binary (no Apple hardened runtime, so `vmmap` and `heap -s` can attach):

```bash
git submodule update --init vendor/matrix-rust-sdk
npm --prefix apps/desktop ci
npm --prefix apps/desktop run build
cargo build -p koushi-desktop --features tauri/custom-protocol
```

This produces `target/debug/koushi-desktop` serving the built `apps/desktop/dist`
assets (without `--features tauri/custom-protocol`, a debug build expects a
Vite dev server at `http://127.0.0.1:5173`; equivalently, run
`npm --prefix apps/desktop run tauri build -- --debug --no-bundle`). If you
instead need an `.app` bundle without Developer ID hardened runtime, build an
ad-hoc locally signed bundle with `npm --prefix apps/desktop run build:dmg`.

### 2. Start the disposable local Tuwunel server and synthetic fixture

Requires a local `tuwunel` binary on `PATH` (and `ffmpeg` unless `--no-media` is
passed).

Terminal 1 — start a disposable local Tuwunel server seeded with synthetic
users, a room, text, and generated media:

```bash
node scripts/desktop-manual-sandbox.mjs serve
```

Terminal 2 — register a fresh synthetic user on a throwaway profile and launch
Koushi signed into the synthetic room:

```bash
node scripts/desktop-manual-sandbox.mjs launch --binary=target/debug/koushi-desktop
```

Confirm the window is at its default `1280x820` logical size, wait for initial
sync and room timeline rendering to settle, and leave the window visible and
unobscured.

### 3. Check macOS sampling tools and host settings

Check tool availability on macOS:

```bash
node scripts/desktop-macos-memory-sampler.mjs --check-tools
```

Check your display backing scale factor (`1` for standard/non-Retina, `2` for
Retina/HiDPI):

```bash
system_profiler SPDisplaysDataType | grep -E "Resolution|Retina"
```

Verify whether the #2479 15-minute WebKit memory cache clear is enabled in the
build you launched (enabled by default on `main` since `09cf9f656`). Pass
`--webkit-cache-clear=enabled` or `--webkit-cache-clear=disabled` explicitly
once checked; omitting the flag records `unknown`.

### 4. Capture the fixed idle baseline to a dedicated capture file

The sampler refuses to overwrite hand-authored Markdown files (such as
`docs/qa/macos-memory-baseline-main.md`) that do not carry its generated marker.
Always write generated Markdown to a separate capture file (and if a run exits
non-zero, the sampler preserves any existing `--out-md` file and writes the
partial summary to `<out-md>.partial` instead).

Because `launchctl procinfo` requires root privileges on macOS to attribute
`PPID = 1` WebKit helpers (`WebContent`, `GPU`, `Networking`) to Koushi, run
the baseline capture under `sudo`:

```bash
DISPLAY_SCALE=2 # set to 1 for non-Retina or 2 for Retina/HiDPI
sudo node scripts/desktop-macos-memory-sampler.mjs \
  --server=tuwunel \
  --fixture=synthetic-idle-room \
  --webkit-cache-clear=enabled \
  --window-size=1280x820 \
  --display-scale="$DISPLAY_SCALE" \
  --warmup-seconds=300 \
  --idle-seconds=1800 \
  --interval-seconds=60 \
  --out-json=/tmp/koushi-macos-baseline-main.json \
  --out-md=docs/qa/macos-memory-baseline-main-capture.md
```

If you cannot run the sampler under `sudo`, pass the helper PIDs explicitly
(for example after identifying them with Activity Monitor or a one-off
`sudo launchctl procinfo <pid>` check):

```bash
DISPLAY_SCALE=2 # set to 1 for non-Retina or 2 for Retina/HiDPI
node scripts/desktop-macos-memory-sampler.mjs \
  --pid="$KOUSHI_PID" \
  --webcontent-pid="$WEBCONTENT_PIDS" \
  --gpu-pid="$GPU_PIDS" \
  --networking-pid="$NETWORKING_PIDS" \
  --server=tuwunel \
  --fixture=synthetic-idle-room \
  --webkit-cache-clear=enabled \
  --window-size=1280x820 \
  --display-scale="$DISPLAY_SCALE" \
  --warmup-seconds=300 \
  --idle-seconds=1800 \
  --interval-seconds=60 \
  --out-json=/tmp/koushi-macos-baseline-main.json \
  --out-md=docs/qa/macos-memory-baseline-main-capture.md
```

Note: explicit helper PID overrides do not follow WebKit helper restarts during
a long run; running under `sudo` is preferred so `launchctl procinfo` can
re-attribute restarted helpers automatically on every tick.

### 5. Verify completion before committing

Confirm the sampler exited `0`, then verify `metadata.status`, attributed
WebContent availability, and the complete idle sample count in the saved JSON
before updating `docs/qa/macos-memory-baseline-main.md` or committing
`docs/qa/macos-memory-baseline-main-capture.md`:

```bash
node -e '
  const fs = require("node:fs");
  const r = JSON.parse(fs.readFileSync("/tmp/koushi-macos-baseline-main.json", "utf8"));
  console.log({
    status: r.metadata.status,
    stop_reason: r.metadata.stop_reason ?? null,
    incomplete_role_details: r.summary.incomplete_role_details ?? [],
    webcontent_status: r.summary.metrics?.webcontent_footprint?.status ?? null,
    counts: r.summary.counts
  });
  if (
    r.metadata.status !== "completed" ||
    r.summary.counts.complete_idle_samples < 31 ||
    r.summary.counts.failed_samples !== 0 ||
    r.summary.counts.partial_samples !== 0 ||
    r.summary.counts.observed_idle_duration_seconds < 1800 ||
    (r.summary.incomplete_role_details ?? []).length !== 0 ||
    r.summary.metrics?.webcontent_footprint?.status !== "available"
  ) process.exit(1);
'
```

Re-render Markdown from a saved aggregate JSON on any OS (into a generated
capture file, never over a curated doc):

```bash
node scripts/desktop-macos-memory-sampler.mjs \
  --render-md=/tmp/koushi-macos-baseline-main.json \
  --out-md=docs/qa/macos-memory-baseline-main-capture.md
```
