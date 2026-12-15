# macOS Desktop Memory Baseline Record (`main`)

- **Schema version:** 1
- **Status:** `pending_macos_host` (no measurements collected on Linux; **zero numbers fabricated**)
- **Target revision:** `53df60925c4e` (`v0.42.1`, on `main` after [#2434](https://github.com/shinaoka/koushi-matrix/pull/2434) `99ad60ade`, [#2438](https://github.com/shinaoka/koushi-matrix/pull/2438) `c48045ca9`, and [#2479](https://github.com/shinaoka/koushi-matrix/pull/2479) `09cf9f656`)
- **Protocol:** [macos-memory-baseline-protocol.md](macos-memory-baseline-protocol.md) (`warmup_seconds=300`, `idle_seconds=1800`, `interval_seconds=60`)
- **Platform:** `pending (macOS arm64/x86_64 host required — PR authored on Ubuntu 24.04 x86_64)`
- **Fixture / server:** `synthetic-idle-room` / `tuwunel` (disposable local server only)
- **WebKit 15-minute memory cache clear (#2479):** `pending (record enabled|disabled on run)`
- **Window size / display scale:** `1280x820` / `pending (record 1 or 2 on run)`
- **IOSurface deduplication method(s):** `pending (macOS required)`
- **WebKit helper PID changes:** `pending (macOS required)`

> [!IMPORTANT]
> This PR was produced on a Linux worker (`ubuntu` / `x86_64`). macOS
> `WKWebView` XPC helpers (`WebContent`, `GPU`, `Networking`), `IOSurface`
> mappings, `vmmap`, `heap -s`, `footprint`, and `launchctl procinfo` do not
> exist on Linux. Every current-`main` measurement cell below is intentionally
> left unpopulated (`pending (macOS required)`) until captured on a real Mac.

## Per-process idle baseline (current `main` — pending real Mac run)

Provisional targets from [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503)
are shown for informational comparison only; no pass/fail threshold is enforced
here.

| Metric | Idle start | Idle median | Idle p95 | Idle max | Run peak (OS peak) | Idle growth (OLS, R²) | Endpoint delta | Provisional ref |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Native host footprint | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | 300 MiB (provisional) |
| Native live heap (`heap -s`) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| Native dirty + compressed (all) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| Native empty large + realloc (dirty + compressed) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| WebContent total footprint | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | 400 MiB (provisional) |
| WebContent graphics (IOSurface + other) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| WebContent IOSurface | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| WebContent non-graphics (derived: total − graphics) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| GPU + Networking (raw combined) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | 100 MiB (provisional) |
| GPU + Networking (excl. IOSurface) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| Overall (IOSurface charged once) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | 800 MiB (provisional) |
| Overall raw sum (may double-count IOSurface) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |
| IOSurface overlap deducted | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | pending (macOS required) | — |

## Numbers still requiring a real Mac

All of the following must be measured on a real macOS host running Koushi
against a disposable local server (`tuwunel` or `synapse`) on `main`
(`53df60925c4e` or later):

1. Native host `Physical footprint`, `Physical footprint (peak)`, `heap -s` live
   heap, total `DIRTY + SWAPPED`, and `MALLOC_LARGE (empty)` + `MALLOC_REALLOC`
   dirty + compressed bytes across the 5-minute warm-up and 30-minute idle window.
2. Attributed `com.apple.WebKit.WebContent` total footprint, peak, graphics
   charge (`IOSurface` + other graphics), and derived non-graphics footprint.
3. Attributed `com.apple.WebKit.GPU` and `com.apple.WebKit.Networking` combined
   footprint (both raw and excluding `IOSurface`).
4. Cross-process `overall` footprint with shared `IOSurface` mappings charged
   once only (`footprint -j` VM-object dedup preferred; `vmmap` single-charge
   fallback if `footprint` lacks permission).
5. Post-warm-up idle OLS growth rate (`MiB/h`, `R²`) and endpoint delta
   (`MiB/h`) for each series above, plus observed WebKit helper PID turnover.

## Command to populate this record on macOS

Build a standalone debug binary (`cargo build -p koushi-desktop --features tauri/custom-protocol`
after `npm --prefix apps/desktop run build`, or `npm --prefix apps/desktop run tauri build -- --debug --no-bundle`),
start the disposable local Tuwunel sandbox (`node scripts/desktop-manual-sandbox.mjs serve`),
launch Koushi into the synthetic room (`node scripts/desktop-manual-sandbox.mjs launch --binary=target/debug/koushi-desktop`),
and wait for initial sync to settle at `1280x820`. See
[macos-memory-baseline-protocol.md](macos-memory-baseline-protocol.md) for the full
end-to-end setup and display-scale / `#2479` cache-clear checks.

Write the generated capture to its own file (the sampler refuses to overwrite
this curated document so the target-revision line, checklist, and historical
`#2503` context are preserved). Run under `sudo` so `launchctl procinfo` can
attribute Koushi's `PPID = 1` WebKit helpers automatically (or pass
`--webcontent-pid`, `--gpu-pid`, and `--networking-pid` explicitly):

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

Before updating this record or committing the capture, confirm the sampler
exited `0`, `metadata.status === "completed"`, `summary.counts.complete_idle_samples >= 31`,
`summary.counts.failed_samples === 0`, `summary.counts.partial_samples === 0`,
`summary.counts.observed_idle_duration_seconds >= 1800`,
`summary.incomplete_role_details.length === 0`, and
`summary.metrics.webcontent_footprint.status === "available"`.

## Historical pre-rebaseline context (from #2503, not a current-`main` measurement)

Issue #2503 recorded an earlier ad-hoc `v0.42.0` observation (~15 h session,
before #2434, #2438, and #2479): `719 MiB` native footprint (`3 GiB` peak),
`~167 MiB` live heap, `419 MiB` dirty + compressed/swapped in empty large and
realloc regions, and `1,506 MiB` WebContent including `1,285 MiB` charged to
graphics. That observation is historical starting evidence only and is **not**
valid as the post-#2434/#2438 baseline for `main`.
