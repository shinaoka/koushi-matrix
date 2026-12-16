# Staged reclamation (#2510) and safe WebView recreation (#2511) — evaluation

- **Issues:** [#2510](https://github.com/shinaoka/koushi-matrix/issues/2510) and
  [#2511](https://github.com/shinaoka/koushi-matrix/issues/2511), both P2 under
  [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503).
- **Decisions:** **#2510 NO-GO** (do not ship an automatic memory-pressure
  reclaim path); **#2511 NO-GO for now** (defer, do not build the flag either
  until the reopening evidence exists). The reasoning and numbers are below.
- **Target revision:** `main` at `a714ea7d4` (the `#2509`/`#2507` work is still
  open in [#2521](https://github.com/shinaoka/koushi-matrix/pull/2521), not on
  `main`; see *Dependencies* below).
- **Produced on:** Linux `x86_64`, Ubuntu 24.04, glibc 2.39, 24 CPUs, 31 GiB
  RAM. **No macOS host was available to this worker.** Every macOS figure below
  is quoted from the committed `#2504`/`#2505` records and is marked with its
  source; none of it was re-measured here, and this worker makes **no**
  macOS-specific claim.
- **Change class:** documentation plus one `#[ignore]`d measurement test. No
  runtime behaviour changes, no new timer, no flag that is on by default.

## Dependencies

`#2510` is ordered after `#2509`, and `#2511` after `#2507` plus the
lower-impact pressure work. At the time of this evaluation:

- `#2507` and `#2509` are both open in PR
  [#2521](https://github.com/shinaoka/koushi-matrix/pull/2521) (`a895ec895`),
  not on `main`.
- `#2509`'s largest item is a **512 MiB disk** budget for
  `media-downloads/`; it bounds files on disk, not anonymous/resident memory.
  It therefore does not change the resident-memory accounting that decides
  `#2510`. The native in-memory caches measured below are already bounded on
  `main` (`crates/koushi-core/src/renderable_thumbnail.rs`,
  `crates/koushi-core/src/gif_provider.rs`).
- `#2507` is a timeline mounting/tile-area bound; its outcome (`35` mounted
  rows flat from `147` to `100,000` history rows) is exactly the precondition
  that makes `#2511`'s trigger even less likely to fire.

This evaluation is therefore a "does the evidence justify building it at all"
check, not a certification of a landed `#2509`/`#2507`.

## Evidence base

| Source | Platform | What it contributes |
| --- | --- | --- |
| `docs/qa/macos-webkit-graphics-attribution.md` (`#2504`) | macOS `26.7.2`, arm64, M5 Max, `1280x820 @2x`, real `WKWebView` | Charged vs resident WebKit graphics, reusable IOSurface pool, layer/tile area, helper purgeable-pool decay. **Quoted, not re-measured.** |
| `docs/qa/macos-native-heap-attribution.md` (`#2505`) | macOS `26`, arm64, real `koushi-desktop` | Idle native footprint/live heap, `MALLOC_LARGE (empty)`, post-idle deltas. **Quoted, not re-measured.** |
| This PR, `crates/koushi-core/tests/core/staged_reclamation.rs` | Linux `x86_64`, release build | Clear cost and rebuild cost of the native thumbnail cache, with fixed inputs. |

The macOS records are themselves already committed on `main`; this note does
not add to them. The `#2503` starting observation (`719 MiB` native footprint,
`1,506 MiB` WebContent including `1,285 MiB` graphics after about 15 h) is not
reproduced by the short `#2504` runs and remains unexplained there.

---

## #2510 — staged memory reclamation under memory pressure

### Mechanism that was proposed

React to memory pressure by dropping rebuildable state in stages instead of
waiting for the OS, roughly: (1) clear WebKit's in-memory website cache
(`WKWebsiteDataTypeMemoryCache`, already implemented in
`apps/desktop/src-tauri/src/webkit_memory_cache.rs`), (2) drop the
renderable-thumbnail LRU (`clear_renderable_thumbnail_cache`), (3) apply
supported allocator relief (`malloc_zone_pressure_relief` on macOS), in that
order, stopping when pressure clears.

### Trigger / cooldown / recovery / cancellation design that was evaluated

- **Trigger:** a memory-pressure source on the native host process
  (`DISPATCH_SOURCE_TYPE_MEMORYPRESSURE` warn/critical) **or** host RSS above a
  calibrated high-water mark. Not periodic; `#2479` already owns the periodic
  15-minute WebKit cache clear.
- **Stages:** clear WebKit memory cache → drop thumbnail LRU → allocator
  pressure relief. Each stage runs at most once per trigger and the next stage
  only runs if pressure did not clear.
- **Cooldown / recovery:** no second trigger within 10 minutes; require the
  pressure level to drop back to normal before arming again (hysteresis), so a
  flapping signal cannot loop.
- **Cancellation:** a pending stage is dropped if pressure returns to normal
  before it starts; in-flight stages are synchronous and cannot be pre-empted,
  so the cooldown, not cancellation, is the loop guard.
- **Explicitly not allowed:** periodic forced purge, private Apple SPI, and any
  trigger on the WebKit helper processes (their PIDs/footprints are not
  available through public API).

### What was measured

**Reclaimable ceiling by construction** (`main`, code constants, per kind):

| Cache kind | Byte budget | Entry cap |
| --- | ---: | ---: |
| Avatars | 8 MiB | 256 |
| Link previews | 32 MiB | 256 |
| Image packs | 16 MiB | 256 |
| Remote GIFs | 24 MiB | 128 |
| **Sum of all four** | **80 MiB** | — |

The `96 MiB` lease charge is overlapping accounting of the same entries and is
never added to retained bytes (`RenderableThumbnailCacheStats` comment); it is
not a second pool.

**Linux harness, fixed inputs** (`256` avatar entries of `24 KiB`, then one
synthetic `512x512` PNG decoded/resized to a `120 px` WebP per entry). The
command and the captured output are under *Measured output* below; the test
asserts that the clear drops every retained byte and that the refill succeeds.

**What the macOS records already say about the resident split** (`#2504`,
quoted):

- After scrolling a 3,000-row timeline and leaving the room, the *resident*
  IOSurface total stays at `384.3 MiB` at 60 s idle, but `347.5 MiB` of it is
  the **reusable purgeable** pool; only `36.8 MiB` is active/dirty.
- **Charged** (non-purgeable dirty) graphics settle to `39.9 MiB`, of which
  `16.0 MiB` is active backing layers; `+23.5 MiB` is unattributed and flat
  from 10 s to 60 s.
- The GPU helper's purgeable pool already drops from `196.0 MiB` to
  `12.8 MiB` within 10 s (static control: `141.2 MiB` → `5.2 MiB`) with no app
  action — the OS/WebKit reclaim path is already working on the purgeable part.

**Allocator relief has little left to take from large empty regions**
(`#2505`, quoted): at `idle_10s` the native `MALLOC_LARGE (empty)` +
`MALLOC_REALLOC` term is `0.00 MiB`, live heap is `39.30 MiB`, and the idle
footprint is `277.70 MiB`; at `idle_120s` the live heap is `38.95 MiB` and the
idle footprint is `277.80 MiB`. The empty large/realloc regions the proposed
stage would target are already gone by the first idle sample.

**What `#2505` hands to `#2510` beyond allocator relief** (quoted):

- **SQLite page cache:** `6.40 MiB` live at `idle_120s` (`18.4%` of attributed
  live heap), `+4.79 MiB` net live growth from `baseline` to `idle_120s`
  (`pcache1Alloc` / `pcache1InitBulk` / `setupLookaside`). The mechanism is
  explicit SQLite `PRAGMA cache_size` caps and idle `PRAGMA shrink_memory` on
  the `state`, `crypto` and `event_cache` stores (owned by `matrix-sdk-sqlite`
  connection defaults).
- **`DefaultMallocZone` small-zone fragmentation:** `18.6 MiB` dirty
  fragmentation (`33%` frag) at `idle_120s`, including `4.31 MiB`
  `MALLOC_SMALL (empty)`, while
  `malloc_zone_statistics.size_allocated` grows from `88.63 MiB` to
  `136.63 MiB` (`+48.00 MiB`) without returning during 120 s idle. Unlike
  `MALLOC_LARGE (empty)`, this is not cleared by the 10 s idle drop.

**Requested `#2510` measurements that were NOT made:** repeated pressure cycles
(no macOS memory-pressure simulation or repeated reclaim/regrowth run was
performed), and UI latency of a reclamation path against a no-op baseline (no
UI latency measurement exists; this worker has no macOS UI run). The Linux
harness below measures only the clear/refill cost of the thumbnail cache.

### Refill latency cost

Measured on this Linux worker (release build), from the harness above:
reclaiming the `6 MiB` test cache costs `0.67` ms; rebuilding those entries
costs `1,717` ms of CPU for `256` synthetic `512x512` source decodes and
`120 px` WebP encodes (`6.7 ms` per entry), plus `0.23` ms to re-insert. No
network fetch is included, so this is a **lower bound** on a real refill: a
real avatar that is not on disk must be fetched from the homeserver first. The
refill is lazy (next display), not a blocking startup path.

The trade is the point: the four renderable-thumbnail caches are capped at
`80 MiB` in total — not the whole native cache set, since `#2505` also records
`6.40 MiB` SQLite page cache and `18.6 MiB` small-zone fragmentation — against
a `277.80 MiB` `idle_120s` native footprint (and a `719 MiB` long-session
figure), while the multi-hundred-MiB resident item is the WebKit **purgeable**
pool the app cannot address with a public API.

### Decision: **NO-GO** for an automatic pressure-triggered reclamation path

Numbers behind it:

1. **Reclaimable by this mechanism ≤ 80 MiB** from the four thumbnail caches,
   by construction, and typically far less. The harness's `6 MiB` clear is a
   synthetic fixture sized to the shipped `8 MiB` avatar budget, not a
   measurement of a real session's retention. Allocator relief targets
   `MALLOC_LARGE (empty)` regions that `#2505` already measured as `0.00 MiB`
   at 10 s idle; `#2505`'s remaining `6.40 MiB` SQLite page cache and `18.6 MiB`
   `DefaultMallocZone` small-zone fragmentation are the only other native
   reclaimable candidates it recorded, and no repeated-pressure run shows the
   staged path would recover them durably.
2. **The large resident term is already reclaimable and already reclaimed.**
   `347.5 MiB` of the `384.3 MiB` surviving IOSurface bytes is purgeable, and
   the GPU helper's purgeable pool drops by `~183 MiB` within 10 s on its own.
   An app-side trigger adds no new path to it.
3. **The only public WebKit lever is already on a timer.** `#2479` clears
   `WKWebsiteDataTypeMemoryCache` every 15 minutes by default. A pressure
   trigger would call the same API earlier, not reclaim a different pool.
4. **The trigger cannot observe the process that holds the memory.** WebKit
   helper PIDs and footprints are not exposed through public API, so a
   host-process pressure event/RSS threshold cannot tell whether the pressure
   comes from WebContent graphics or from the host.
5. **No macOS pressure-simulation or repeated-pressure evidence exists**, nor
   any UI-latency measurement against a no-op baseline, and this worker cannot
   produce them. A GO would be based on an unmeasured incremental benefit.

What to do instead: keep `#2479` as the only periodic clear, keep the existing
count/byte bounds, and revisit only if a macOS long-session capture shows the
*non-purgeable* charge growing well beyond `#2504`'s `+23.5 MiB` **and** the
empty allocator regions returning. That is a measurement task, not a feature
task.

---

## #2511 — safe WebView recreation as a last resort

### Mechanism that was proposed

Destroy and recreate the main `WKWebView` when graphics growth persists after
`#2507` and lower-impact mitigation, reattach the existing Rust session state,
and repaint the UI from non-private state. The issue itself warns that
destruction may not release shared buffers immediately, so only a measurement
can justify it.

### Trigger / cooldown / recovery / cancellation design that was evaluated

- **Trigger:** sustained *non-purgeable* graphics growth over a long window
  (e.g. `> 5 MiB/h` after warm-up, above the provisional budget from `#2503`),
  surviving the `#2479` clear and 5-minute idle. Not a one-off peak.
- **Cooldown / loop prevention:** at most one recreation per session and never
  twice within the cooldown; a hard cap (for example one per hour) independent
  of the trigger; a generation id on every callback so a stale event from the
  old WebView is dropped, not applied twice.
- **Deferral (must not run):** while an IME composition is open, while the
  composer holds unsent input, during active uploads/downloads or media
  playback, while a modal/thread panel is mid-transition, and while the
  window is not focused. Deferral is re-evaluated on the next trigger; there is
  no forced run.
- **Recovery:** rebuild the mount from Rust session state, persisted drafts and
  navigation/scroll/focus targets, re-subscribe exactly once, and treat missing
  state as a normal cold start rather than replaying private content.
- **Cancellation:** if the WebView disappears or the app is closing, abort; a
  recreation failure falls back to the current WebView and reports the failure
  without retrying in a loop.

### What was measured

**Nothing on macOS** — this worker has no Mac, and WebView recreation cannot be
exercised on Linux (no `WKWebView`, no `com.apple.WebKit.*` helpers). The
following are quoted from the committed macOS record, not re-measured here:

- `#2504`: charged graphics after leaving a 3,000-row room settle to
  `39.9 MiB` at 60 s idle (`16.0 MiB` active layers, `+23.5 MiB` unattributed),
  **flat from 10 s to 60 s**; the resident surplus is `347.5 MiB` of purgeable
  reusable IOSurface. The `1,285 MiB` graphics figure from `#2503` is not
  reproduced in that short run.
- `#2504`: no evidence that graphics growth continues after the timeline
  unmounts (`414.6M px²` of tiled layer area collapses to `14.5M px²` on
  leaving the room).
- `#2507` (PR #2521, pending): mounted rows and mounted area are flat in
  history (`35` rows / `6,451,200 px²` at `147` and at `100,000` rows); only
  the scroll extent grows. There is no measured mechanism left for
  unbounded layer growth after that bound.

So the trigger condition "graphics growth persists after `#2507`" has **no
supporting measurement**. The dominant resident term is purgeable and is
reclaimed by the OS; the non-purgeable charge is a flat `+23.5 MiB`.

### Refill latency cost

Not measured and not measurable here. Recreation would cost a WebView cold
start (helper process spawn, page load, `matrix-sdk` session reattach, timeline
re-render) and is the exact path where the issue requires verifying IME,
drafts, transfers, stale callbacks and helper lifetimes. A number produced on
Linux would not describe `WKWebView`, so none is reported.

### Decision: **NO-GO for now** (defer; do not build it behind a flag either)

Numbers behind it:

1. **No sustained growth to trigger on.** `+23.5 MiB` non-purgeable graphics,
   flat 10 s → 60 s; `347.5 MiB` resident but purgeable; `#2507` removes the
   only measured growth term (scroll-extent tiling).
2. **The benefit is unproven on the platform that matters.** Whether destroying
   a `WKWebView` releases shared IOSurfaces and helper lifetime immediately is
   exactly what the issue says to verify, and it cannot be verified here.
3. **The risk is concrete**: IME/composition loss, unsent input, focus/scroll
   jumps, duplicate subscriptions and stale callbacks. A flag that is off by
   default still needs the macOS evidence the issue asks for before it is worth
   the maintenance cost.
4. **`#2479` already provides a lighter public lever** (memory-cache clear),
   and the OS already reclaims the large purgeable pool.

Reopen only when a real macOS long-session capture (the `#2506` workload,
8–24 h) shows non-purgeable graphics growth over multiple hours that survives
idle and the periodic clear, *and* a controlled comparison shows recreation
actually recovers the footprint and helper lifetimes within a bounded time.
Then implement it off by default, with the deferral/cooldown design above and
the stale-callback and duplicate-subscription tests.

---

## Measured output (this PR)

Command (Linux `x86_64`, release; `test-hooks` is needed because the shared
integration-test binary uses a non-`debug_assertions` test hook. Run from the
repository root):

```bash
cargo test --release -p koushi-core --features test-hooks \
  --test core staged_reclamation -- --ignored --nocapture
```

Captured:

```text
staged_reclamation entries=256 entry_bytes=24576 retained_before=6291456 \
  retained_after_clear=0 reclaimed_bytes=6291456 fill_ms=6.445 \
  clear_ms=0.672 refill_cpu_ms=1717.490 refill_store_ms=0.228 \
  refill_per_entry_us=6708.946 retained_after_refill=272896
```

Interpretation: clearing the `6 MiB` cache takes `0.67 ms`; rebuilding the same
`256` entries from source bytes costs `1.72 s` of CPU in a release build
(`6.7 ms` per avatar decode + `120 px` WebP encode, excluding the network
fetch). The per-entry cost is small, but the four renderable-thumbnail caches
are capped at `80 MiB` in total (not the whole native cache set), while the
dominant resident term is WebKit's purgeable pool, which this mechanism does
not touch at all.

## Unverified / limits

- Every macOS number above is quoted from `#2504`/`#2505`; **not re-measured**
  by this worker, and macOS pressure behaviour, `WKWebView` destruction and
  helper lifetime remain **unverified**.
- The `#2510` requested measurements of **repeated pressure cycles** and **UI
  latency against a no-op** were **not made**; neither was any macOS
  pressure-simulation run.
- The refill cost excludes the network fetch and the UI re-render; it is a
  lower bound for a cache miss in a real session.
- The release measurement ran on a 24-CPU shared Linux host; wall-clock values
  are single-run observations, not a calibrated benchmark.
- `apps/desktop/node_modules` is absent on this worker, so no UI/TS check was
  run. This PR changes no UI/TS code.
