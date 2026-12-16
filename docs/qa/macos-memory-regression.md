# macOS Desktop Memory Regression and Long-Session Harness

Automated regression analysis, deterministic synthetic workloads, repeated-run
calibration, and real macOS `WKWebView` measurement lane for
[#2506](https://github.com/shinaoka/koushi-matrix/issues/2506) (parent
[#2503](https://github.com/shinaoka/koushi-matrix/issues/2503)).

Built on top of the observation-only sampler in
[macos-memory-baseline-protocol.md](macos-memory-baseline-protocol.md)
(`scripts/desktop-macos-memory-sampler.mjs` and
`scripts/lib/macos-memory-parser.mjs`).

## How to read the numbers

Every report records aggregate per-process metrics at six mandatory checkpoints
(`after_warmup`, `peak`, `on_completion`, `idle_10s`, `idle_60s`, `idle_5m`)
plus post-warm-up trend classification and lifecycle annotations:

| Column / Field | Meaning |
| --- | --- |
| **Native footprint (RSS)** | macOS `Physical footprint` from `vmmap --summary` (`footprint -j` fallback) for `koushi-desktop` / `Koushi`, paired with resident size (`RESIDENT` / RSS). Compare with `Native live heap` (`heap -s`) and `empty_large_realloc` dirty+compressed bytes to separate live Rust allocations from retained empty allocator pages. |
| **WebContent footprint (graphics)** | Attributed `com.apple.WebKit.WebContent` total footprint, with the graphics share (`IOSurface` + `CoreAnimation` + `IOAccelerator` + CG/ImageIO/Metal/SkyLight) shown beside it. Non-graphics memory is derived as `max(0, total - graphics)`. |
| **GPU + Networking** | Combined footprint of attributed `com.apple.WebKit.GPU` and `com.apple.WebKit.Networking` helpers. |
| **Overall (IOSurface once)** | Cross-process total with shared `IOSurface` mappings counted **once only** (`footprint -j` kernel VM-object dedup preferred; `vmmap` single-charge fallback). Never add raw per-process totals by hand when comparing against budgets. |
| **DOM nodes / rows** | Optional renderer DOM and resource counts (`dom_node_count`, `mounted_timeline_rows`, listeners, observers, media/canvas/object-URL counts, JS heap) when supplied by renderer instrumentation. External macOS process-only sampling reports `unavailable` rather than fabricating `0`. |
| **Trend (`plateau` vs `sustained_growth` vs `missing_data`)** | Post-warm-up OLS linear slope (`MiB/h`, `R²`), split into 1st-half and 2nd-half slopes. A temporary active-workload peak that levels off or recovers across `idle_10s -> idle_60s -> idle_5m` (or a flat `#2479` 15-minute cache-clear sawtooth) classifies as `plateau`. Continuous upward drift above the growth threshold classifies as `sustained_growth` **even when absolute footprints stay below the provisional steady-state ceilings**. Missing checkpoints, partial ticks, or unattributed WebContent fail closed as `missing_data`. |
| **Lifecycle annotations** | Records `cache_clear` events (`#2479` `WKWebsiteDataTypeMemoryCache` clears with outcome and observed delta) and automatic `process_restart` events detected from per-role PID turnover (`native`, `webcontent`, `gpu`, `networking`). |

Provisional reference targets from #2503 (`300 MiB` native, `400 MiB`
WebContent, `100 MiB` GPU + Networking, `800 MiB` overall, `<= 5 MiB/h`
sustained growth) are displayed for informational comparison only in the default
`--mode=observe` lane. **Do not enable `--mode=gate` until thresholds are
calibrated across at least three repeated complete runs (`--calibrate`).**

## Deterministic synthetic workload catalog

Run `node scripts/desktop-macos-memory-regression.mjs --list` for the
authoritative list.

| Workload | Kind | Execution environment | Covers |
| --- | --- | --- | --- |
| `smoke` | `smoke` | Unattended on `macos-15` CI or local Mac | Short repeatable pure-idle smoke run (`after_warmup`, 30s hands-off observation window, `on_completion`, `idle_10s`, `idle_60s`, `idle_5m`). |
| `idle` | `focused` | Unattended on `macos-15` CI or local Mac | Hands-off steady-state idle after 5 min warm-up. |
| `timeline_scroll` | `focused` | Interactive local macOS session | Repeated virtualized timeline scrolling up and back to live edge. |
| `room_switch` | `focused` | Interactive local macOS session | Repeated room switching across synthetic rooms and spaces. |
| `window_sidebar_resize` | `focused` | Interactive local macOS session | Repeated main window and sidebar width/height resize cycles. |
| `media` | `focused` | Interactive local macOS session | Synthetic image/video/audio load, media gallery, and viewer cycling. |
| `threads` | `focused` | Interactive local macOS session | Repeated thread pane open, scroll, switch, and close cycles. |
| `search` | `focused` | Interactive local macOS session | Repeated search query execution, result jump, and clear cycles. |
| `minimize_restore` | `focused` | Interactive local macOS session | Repeated window minimize/hide and restore cycles. |
| `mixed_long_session` | `long_session` (opt-in) | Interactive local / dedicated macOS host | Opt-in 8–24 hour mixed soak (`--opt-in-long-session --duration-hours=8..24`) rotating across all interactive workloads and idle settle windows. |

## Commands

### 1. Cross-platform synthetic trace verification (PR CI & local)

Verifies plateau, `#2479` cache-clear sawtooth, sustained growth below budget,
process restart annotation, threshold ceiling breach, missing data / incomplete
checkpoints, and repeated-run calibration on any OS:

```bash
node --test scripts/desktop-macos-memory-regression.test.mjs
node scripts/desktop-macos-memory-regression.mjs --verify-synthetic
```

### 2. Short repeatable macOS WKWebView smoke run (GitHub Actions or local Mac)

GitHub Actions workflow: `.github/workflows/macos-memory-regression.yml`
(`workflow_dispatch` with `lane=smoke|calibration|synthetic-only`, plus weekly
observation-only schedule on `main`). It builds an unsigned debug
`koushi-desktop` binary on `macos-15`, launches it as the normal desktop user in
a fresh isolated temp profile (`--server=dummy`, zero accounts), samples it
under `sudo` so `launchctl procinfo` attributes `PPID=1` WebKit helpers, and
uploads private-data-free JSON/Markdown artifacts.

To run the same smoke lane locally on macOS against a disposable local Tuwunel
sandbox:

```bash
# Terminal 1: disposable local Tuwunel server with synthetic fixture
node scripts/desktop-manual-sandbox.mjs serve

# Terminal 2: launch unsigned debug binary as the desktop user (never under sudo)
node scripts/desktop-manual-sandbox.mjs launch --binary=target/debug/koushi-desktop

# Terminal 3: run the repeatable smoke capture under sudo (observation-only)
sudo node scripts/desktop-macos-memory-regression.mjs \
  --run \
  --workload=smoke \
  --server=tuwunel \
  --webkit-cache-clear=enabled \
  --window-size=1280x820 \
  --display-scale=2 \
  --mode=observe \
  --out-trace-json=/tmp/koushi-mem-smoke-trace.json \
  --out-json=/tmp/koushi-mem-smoke-report.json \
  --out-md=/tmp/koushi-mem-smoke-report.md
```

### 3. Manual interactive macOS recipes (focused workloads & opt-in 8–24 h soak)

Interactive UI workloads (`timeline_scroll`, `room_switch`,
`window_sidebar_resize`, `media`, `threads`, `search`, `minimize_restore`) and
8–24 hour mixed soak runs are **never** driven on unattended worker slots or
against real accounts. Run `node scripts/desktop-macos-memory-regression.mjs --list`
to print the exact `deterministic_steps` (cycles, dwell, and sequence parameters)
for each workload, then execute them in a local macOS session against the
disposable sandbox above:

```bash
# Example: focused interactive workload
sudo node scripts/desktop-macos-memory-regression.mjs \
  --run \
  --workload=timeline_scroll \
  --server=tuwunel \
  --webkit-cache-clear=enabled \
  --window-size=1280x820 \
  --display-scale=2 \
  --mode=observe \
  --out-trace-json=/tmp/koushi-mem-scroll-trace.json \
  --out-json=/tmp/koushi-mem-scroll-report.json \
  --out-md=/tmp/koushi-mem-scroll-report.md

# Example: opt-in 8-24 hour mixed soak (requires explicit --opt-in-long-session)
sudo node scripts/desktop-macos-memory-regression.mjs \
  --run \
  --workload=mixed_long_session \
  --opt-in-long-session \
  --duration-hours=8 \
  --server=tuwunel \
  --webkit-cache-clear=enabled \
  --window-size=1280x820 \
  --display-scale=2 \
  --mode=observe \
  --out-trace-json=/tmp/koushi-mem-long-trace.json \
  --out-json=/tmp/koushi-mem-long-report.json \
  --out-md=/tmp/koushi-mem-long-report.md
```

### 4. Calibrate across repeated runs before gating

Collect at least three completed traces for the same workload and hardware
configuration, then calibrate:

```bash
node scripts/desktop-macos-memory-regression.mjs \
  --calibrate /tmp/run-1-trace.json /tmp/run-2-trace.json /tmp/run-3-trace.json \
  --min-runs=3 \
  --out-json=/tmp/calibrated-thresholds.json \
  --out-md=/tmp/calibrated-thresholds.md
```

Only when `ready_for_gating: true` (acceptable cross-run CV and no sustained
growth in baseline runs) should a trace be evaluated in gate mode:

```bash
node scripts/desktop-macos-memory-regression.mjs \
  --analyze /tmp/candidate-trace.json \
  --mode=gate \
  --thresholds=/tmp/calibrated-thresholds.json \
  --out-json=/tmp/candidate-report.json \
  --out-md=/tmp/candidate-report.md
```

For synthetic testing, `--allow-uncalibrated` waives only `calibrated: true`;
the threshold profile must still provide `ready_for_gating: true`, non-empty
`workloads` including the target workload, a `thresholds` object, and at least
one finite positive footprint ceiling.

## Closed QA evidence tokens

Every run prints only closed, private-data-free `key=value` tokens to stdout
(unless `--json` is passed), matching `node scripts/desktop-macos-memory-regression.mjs --list`:

- `macos_memory_workload=<id>`
- `macos_memory_mode=<observe|gate|calibrate|synthetic_verify>`
- `macos_memory_checkpoints=<ok|incomplete>`
- `macos_memory_trend=<plateau|sustained_growth|missing_data>`
- `macos_memory_annotations=cache_clears:<n>,process_restarts:<n>`
- `macos_memory_privacy=ok`
- `macos_memory_cleanup=<ok|fail>`
- `macos_memory_regression=<ok|fail|observe_only>`
- `macos_memory_calibration_runs=<n>`
- `macos_memory_calibration_ready=<ok|noisy>`
- `macos_memory_synthetic_cases=<passed>/<total>`
- `macos_memory_synthetic_verify=<ok|fail>`

## Cleanup and private-data-free reporting

- **Disposable environments only:** `--server` accepts only `tuwunel`,
  `synapse`, or `dummy`. External homeservers and real accounts are rejected.
- **Process and profile cleanup:** When `--binary` launches Koushi (or in the
  GitHub Actions workflow), the child runs with a stripped environment
  (`KOUSHI_RESTORE_SESSION=0`, `KOUSHI_SKIP_SAVED_SESSIONS=1`,
  `KOUSHI_SKIP_KEYCHAIN_PERSISTENCE=1`) inside a fresh temporary profile
  directory; `finally` / `trap` blocks terminate the process group (`SIGTERM`
  then `SIGKILL`) and delete the temporary profile directory on success,
  failure, or signal interruption.
- **Private-data-free guard:** Every JSON artifact, Markdown report, and token
  block passes `assertPrivateDataFree()` before being written or printed,
  rejecting home paths (`/Users/...`, `/home/...`), Matrix user/room/event
  IDs, bearer/access tokens, and external homeserver URLs. Raw `vmmap`, `heap`,
  and `footprint` text dumps are never persisted.
- **Safe Markdown writes:** Generated Markdown files begin with
  `<!-- generated-by: scripts/desktop-macos-memory-regression.mjs -->`; the CLI
  refuses to overwrite hand-authored Markdown files that lack this marker.
