# macOS Native Heap Attribution & Regression Record (`#2505`)

- **Issue:** [#2505](https://github.com/shinaoka/koushi-matrix/issues/2505) (Parent tracker: [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503))
- **Scope:** Native `koushi-desktop` process only (unsigned debug bundle with `get-task-allow` / no hardened runtime). WebKit XPC helper processes (`WebContent`, `GPU`, `Networking`) are explicitly marked `unattributed` / out of scope here (`#2504` owns WebKit graphics attribution).
- **Host measured:** `macOS 26` (`arm64`), real `koushi-desktop` against a disposable local `tuwunel` homeserver.
- **Target revision:** `main` at `7703080ef` (`vendor/matrix-rust-sdk` `62752c89a`, post-[#2434](https://github.com/shinaoka/koushi-matrix/pull/2434) and post-[#2438](https://github.com/shinaoka/koushi-matrix/pull/2438)).
- **Fixture:** [`scripts/fixtures/macos-native-heap-workload.json`](../../scripts/fixtures/macos-native-heap-workload.json) (`synthetic-native-heap-2505-v1`, deterministic seed `25052026`).
- **Runner & parser:** [`scripts/desktop-macos-native-heap-workload.mjs`](../../scripts/desktop-macos-native-heap-workload.mjs) + [`scripts/lib/macos-native-heap-attribution.mjs`](../../scripts/lib/macos-native-heap-attribution.mjs), reusing `parseVmmapSummary`, `parseHeapSummary`, `parseFootprintJson`, `parseMacSizeToBytes`, and `assertPrivateDataFree` from [`scripts/lib/macos-memory-parser.mjs`](../../scripts/lib/macos-memory-parser.mjs).

---

## 1. CLI Substitution and Limits of Attribution

Full `Xcode.app` / `Instruments.app` is not installed on this macOS host (`xcode-select -p` → `/Library/Developer/CommandLineTools`; `xcrun xctrace list templates` exits `72`; `/usr/bin/xctrace version` exits `1`). In addition, `launchctl procinfo` requires root privileges (`sudo` is unavailable in unattended worker slots). Per the `#2505` scope decision, this investigation uses Apple's CommandLineTools native memory attribution equivalents scoped strictly to the native `koushi-desktop` process:

| Instruments Capability | CLI Substitution Used Here | What It Captures |
| --- | --- | --- |
| Allocations (call sites & lifetimes) | `MallocStackLoggingNoCompact=1` + `malloc_history <memgraph> -callTree -invert` / `-allBySize` / `-highWaterMark` | Exact allocation-site call stacks for both surviving live allocations and peak high-water-mark allocations. |
| Allocations Generations | `leaks --outputGraph=<path> --fullStackHistory <pid>` at every phase checkpoint + `heap -s --diffFrom=<prev.memgraph> <curr.memgraph>` | Live allocations created in phase $N$ that survive to phase $N$'s checkpoint (or from `baseline` through `idle_120s`). |
| VM Tracker | `vmmap --summary <pid>` + full `vmmap -wide <pid>` | Independent VM region split: `MALLOC_TINY`, `MALLOC_SMALL`, `MALLOC_SMALL (empty)`, `MALLOC_LARGE`, `MALLOC_LARGE (empty)`, `MALLOC_LARGE_REUSABLE`, `MALLOC_REALLOC`, `SQLite page cache`, `Stack`, `Performance tool data`, `mapped file`. |
| Live heap & allocator statistics | `heap -s <pid>`, `heap -z <pid>`, and in-process `malloc_zone_statistics` (`desktop.process_memory`) | Live allocated bytes, live node count, per-zone fragmentation (`DIRTY+SWAP FRAG SIZE` and `% FRAG`), and `size_in_use` vs `size_allocated`. |
| Physical footprint & peak | `footprint -j --swapped -p <pid>` and `vmmap --summary` (`Physical footprint` / `Physical footprint (peak)`) | Kernel physical footprint and process-lifetime OS peak footprint. |

### Explicit Limits of Attribution

1. **No Instruments GUI/xctrace timelines:** `Allocations` and `VM Tracker` `.trace` templates could not be recorded on this CommandLineTools-only host. Sub-second transient allocation spikes between phase checkpoints are visible via `malloc_history -highWaterMark` (which captures the exact allocation set live at the single global high-water-mark record), not as a continuous time-series graph.
2. **Post-free dirty/compressed empty regions cannot be attributed to a single freed call site:** Once `libmalloc` frees large/small blocks into `MALLOC_LARGE (empty)`, `MALLOC_LARGE_REUSABLE`, `MALLOC_REALLOC`, or `MALLOC_SMALL (empty)`, kernel-managed dirty or compressed/swapped residency of those empty pages is observable by VM region type (`vmmap`) and correlated by phase deltas + `-highWaterMark`, not by per-page backtraces after free.
3. **`MallocStackLoggingNoCompact=1` VM overhead:** On macOS 26, `MallocStackLoggingNoCompact=1` adds a `Performance tool data` VM region (`193.6–193.7 MiB` dirty across this run). `vmmap --summary` excludes `Performance tool data` from its `TOTAL DIRTY` row while including it in `Physical footprint` and `Physical footprint (peak)`. Both raw `Physical footprint` and stack-log-excluded app dirty (`TOTAL DIRTY`) are reported independently below.
4. **WebKit helpers unattributed:** Because `launchctl procinfo` requires `sudo`, `WebContent`, `GPU`, and `Networking` helper roles fail closed as `unattributed` and are excluded from every total here.
5. **Process-level `IOSurface` virtual mappings in native host:** `WKWebView` maps `IOSurface` mach ports into the native host's virtual address space (`288.3 MiB` virtual, `0 KiB` dirty/resident in `koushi-desktop`'s `vmmap --summary`). In `malloc_history -allBySize`, VM-backed `IOSurfaceClientLookupFromMachPort` entries reflect virtual address space rather than native heap dirty bytes and are separated from heap allocations.

---

## 2. Reproducible Synthetic Workload

One command drives all six isolated phases in turn against a disposable local `tuwunel` homeserver using fixed inputs from [`scripts/fixtures/macos-native-heap-workload.json`](../../scripts/fixtures/macos-native-heap-workload.json):

```bash
node scripts/desktop-macos-native-heap-workload.mjs \
  --run \
  --binary=target/debug/koushi-desktop \
  --label=main-baseline \
  --stack-logging=full \
  --idle-checkpoints=10,60,120 \
  --capture-dir="$HOME/work/koushi-2503/2505/main-full" \
  --out-json="$HOME/work/koushi-2503/2505/main-full/aggregate.json"
```

### Phase Isolation

1. **`baseline`:** Disposable profile (`KOUSHI_DATA_DIR`), debug-only `KOUSHI_QA_DISABLE_SINGLE_INSTANCE=1` (avoids touching any running Koushi app), fresh synthetic `viewer2505` account with `NewIdentity` bootstrap, `SelectRoom` into the synthetic room, settle.
2. **`sync`:** Synthetic `driver2505` sends `400` deterministic mixed English + Japanese CJK messages (seeded Mulberry32 PRNG, marker every 25th message); Sliding Sync ingests, persists in SQLite `EventCache`, projects into `TimelineActor`, and indexes in encrypted Tantivy (`matrix-sdk-search`).
3. **`index_replay`:** Triggers `RebuildSearchIndex` + fast `StartHistoryCrawl` (`SearchCrawler`) over the already-synced room so persisted event chunks replay through `matrix-sdk-search::RoomIndex::bulk_execute`, followed by `3` deterministic literal search queries (`marker-0025`, `日本語検索テスト`, `synthetic-sync`).
4. **`edits`:** Sends `120` deterministic `m.replace` edits targeting previously synced messages, exercising `RoomIndexOperation::Edit`, `TimelineActor` replacement, and `SearchDocumentStore`.
5. **`merges`:** Sends `5` spaced bursts of `100` messages (`500` total, `2.5 s` between bursts) so Tantivy flushes separate encrypted segments and executes `LogMergePolicy(min_num_segments=2)` segment merges, followed by `2` post-merge literal search queries.
6. **`media`:** Uploads and sends `3` deterministic `256x256` room avatars, `3` deterministic `1280x720` PNG images, and `1` deterministic `16.00 MiB` (`16,777,216` bytes) MP4 attachment; invokes `TimelineCommand::DownloadMedia` into Koushi's managed `media-downloads/` cache; exercises the media protocol handler in-process via the QA control pipe's `ProbeMediaProtocol` (`24` direct calls to `protocol_response` with `Range: bytes=0-1`; neither `WKWebView` nor `AVFoundation` is involved — the real `WKWebView` path is covered by the app-level workload only).
7. **`idle`:** Hands-off idle with checkpoints at `10 s`, `60 s`, and `120 s` to separate transient peaks and reclaimable empty regions from retained live heap and allocator fragmentation.

Raw captures (`.memgraph`, `vmmap`, `heap -s`/`-z`, `footprint -j`, `malloc_history`, logs) are stored exclusively under `~/work/koushi-2503/2505/` and never committed. Every emitted aggregate JSON is validated through `assertPrivateDataFree()`.

---

## 3. Measured Native Heap & VM Results (`main`, post-`#2434`/`#2438`)

### 3.1 Phase-by-Phase Native Metrics (`main` `7703080ef`, SDK `62752c89a`, `MallocStackLoggingNoCompact=1`)

All values below are direct macOS measurements from the native `koushi-desktop` process (`main-full-v3`). `App Dirty` is `vmmap --summary` `TOTAL DIRTY` (which excludes the `193.6–193.7 MiB` `Performance tool data` stack-logging VM region); `Peak (excl. perf)` is `Physical footprint (peak) - Performance tool data`. `Swapped` was `0 KiB` across all phases on this host (no swap pressure during the 7-minute run).

| Checkpoint | Phase | Elapsed (s) | Physical Footprint (MiB) | Perf Tool Data (MiB) | App Dirty (MiB) | OS Peak (MiB) | Peak excl. Perf (MiB) | Live Heap `heap -s` (MiB) | Live Allocs | Alloc In-Use (MiB) | Alloc Allocated (MiB) | Empty Large+Realloc (MiB) | All Empty MALLOC (MiB) | Phase Gen Diff (MiB) | Search Decrypted Cumul. (MiB) | Search Live Decrypted (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `01_baseline` | `baseline` | 19.3 | 265.60 | 193.6 | 72.0 | 266.40 | 72.8 | 26.76 | 94,953 | 26.61 | 88.63 | 10.70 | 14.09 | — | 0.02 | 0.00 |
| `02_after_sync` | `sync` | 43.3 | 292.90 | 193.7 | 99.2 | 293.20 | 99.5 | 34.23 | 114,884 | 39.58 | 112.63 | 12.30 | 15.24 | +6.95 | 6.87 | 0.00 |
| `03_after_index_replay` | `index_replay` | 73.5 | 299.80 | 193.7 | 106.2 | 299.80 | 106.1 | 33.14 | 114,788 | 32.96 | 112.63 | 12.30 | 17.75 | +0.41 | 14.91 | 0.00 |
| `04_after_edits` | `edits` | 98.0 | 303.60 | 193.7 | 110.0 | 304.00 | 110.3 | 32.67 | 103,893 | 32.52 | 116.63 | 12.30 | 16.50 | +3.26 | 25.55 | 0.00 |
| `05_after_merges` | `merges` | 136.6 | 293.30 | 193.7 | 99.6 | 304.00 | 110.3 | 43.77 | 137,561 | 40.40 | 127.09 | 8.75 | 12.38 | +10.66 | *(lock busy)* | *(lock busy)* |
| `06_after_media` | `media` | 201.6 | 314.90 | 193.7 | 121.3 | **367.90** | **174.2** | 39.31 | 123,948 | 39.27 | 136.63 | **32.00** | **40.31** | +5.35 | 114.00 | 0.00 |
| `07_idle_10s` | `idle` | 239.2 | 277.70 | 193.7 | 84.1 | 367.90 | 174.2 | 39.30 | 123,676 | 39.27 | 136.63 | 0.00 | 4.31 | +0.35 | 114.00 | 0.00 |
| `07_idle_60s` | `idle` | 316.3 | 277.80 | 193.7 | 84.2 | 367.90 | 174.2 | 38.92 | 123,885 | 38.83 | 136.63 | 0.00 | 4.31 | +0.31 | 114.00 | 0.00 |
| `07_idle_120s` | `idle` | 403.4 | 277.80 | 193.7 | 84.1 | 367.90 | 174.2 | 38.95 | 124,099 | 38.90 | 136.63 | 0.00 | 4.31 | +0.32 | 114.00 | 0.00 |

> [!NOTE]
> At `05_after_merges`, `SearchActor::RetentionDiagnostics` hit its 2 s bounded timeout while the final background Tantivy merge held the index lock, so its SDK search counters settled at `06_after_media` (`114.00 MiB` cumulative decrypted, `0.00 MiB` live decrypted). In the initial `main-full-v3` run, `findCachedMediaRef` did not yet recurse into `<profile>/accounts/<hash>/media-downloads`, so the `+63.90 MiB` peak jump and `32.00 MiB` `MALLOC_LARGE (empty)` at `06_after_media` came purely from `DownloadMedia` (`use_cache = true`, Defect #1) before `probe_media_protocol` ran. `findCachedMediaRef` has since been fixed in the harness.

### 3.2 Post-Idle Deltas (`07_idle_120s` minus Phase Checkpoint)

| Reference Phase | Footprint Delta (MiB) | Live Heap Delta (MiB) | Empty Large+Realloc Delta (MiB) | All Empty MALLOC Delta (MiB) | `malloc_zone` Allocated Delta (MiB) |
| --- | ---: | ---: | ---: | ---: | ---: |
| vs `01_baseline` | **+12.20** | **+12.20** | -10.70 | -9.78 | **+48.00** |
| vs `02_after_sync` | -15.10 | +4.73 | -12.30 | -10.93 | +24.00 |
| vs `03_after_index_replay` | -22.00 | +5.81 | -12.30 | -13.44 | +24.00 |
| vs `04_after_edits` | -25.80 | +6.28 | -12.30 | -12.19 | +20.00 |
| vs `05_after_merges` | -15.50 | -4.82 | -8.75 | -8.06 | +9.53 |
| vs `06_after_media` | **-37.10** | -0.35 | **-32.00** | **-36.00** | 0.00 |
| vs `07_idle_10s` | +0.10 | -0.35 | 0.00 | 0.00 | 0.00 |
| vs `07_idle_60s` | 0.00 | +0.04 | 0.00 | 0.00 | 0.00 |

Key observations from the post-idle deltas:
- **After `idle_10s`, footprint and live heap are flat through `idle_120s`** (`+0.10 MiB` footprint, `-0.35 MiB` live heap between the 10 s and 120 s idle checkpoints) — no continuous background leak during hands-off idle on `main`.
- **Clean `MALLOC_LARGE (empty)` regions (`32.00 MiB` immediately after `media`) are reclaimed to `0.00 MiB` within 10 s of idle** on an unconstrained host, whereas **`DefaultMallocZone` small-zone fragmentation persists** (`57.2 MiB` dirty for `38.6 MiB` live = `18.6 MiB` / `33%` dirty fragmentation, including `4.31 MiB` `MALLOC_SMALL (empty)`), and `malloc_zone_statistics.size_allocated` grows monotonically from `88.63 MiB` to `136.63 MiB` (`+48.00 MiB`) without returning during 120 s idle.

### 3.3 Three-Way Non-Logged A/B Comparison (`--stack-logging=off`, `pre-#2434/#2438` vs `main` vs `post-fix`)

To measure true native footprint/peak without the `193.7 MiB` `Performance tool data` stack-logging VM region — and with all `24` in-process `ProbeMediaProtocol` (`Range: bytes=0-1`) calls to `protocol_response` active against the `16.00 MiB` MP4 (`206`, `2`-byte body, `4` cached files) — three identical unsigned debug binaries were executed sequentially under `~/work/koushi-2503/sample.lock` (`--stack-logging=off --idle-checkpoints=10,60`):

1. **`pre2434`** (`vendor/matrix-rust-sdk` `373c1d3ea`, before `#2434` and `#2438`, before `#2505` fixes)
2. **`main`** (`7703080ef`, SDK `62752c89a`, post-`#2434`/`#2438`, before `#2505` fixes)
3. **`post-fix`** (same `main` + SDK `62752c89a`, with both `#2505` fixes applied)

| Checkpoint | Phase | `pre2434` Footprint / Peak (MiB) | `main` Footprint / Peak (MiB) | `post-fix` Footprint / Peak (MiB) | `pre2434` Empty Large (MiB) | `main` Empty Large (MiB) | `post-fix` Empty Large (MiB) | `pre2434` Decrypted Cumul. (MiB) | `main` Decrypted Cumul. (MiB) | `post-fix` Decrypted Cumul. (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `01_baseline` | `baseline` | 75.10 / 76.50 | 74.80 / 75.90 | 75.30 / 76.40 | 10.70 | 10.70 | 10.70 | 0.02 | 0.02 | 0.02 |
| `02_after_sync` | `sync` | 132.00 / 132.20 | 101.90 / 105.00 | 107.50 / 107.80 | 16.30 | 10.40 | 14.00 | 10.68 | 10.20 | 9.96 |
| `03_after_index_replay` | `index_replay` | 122.00 / **139.20** | 101.70 / **105.00** | 104.60 / **107.80** | 12.00 | 10.40 | 12.00 | 34.66 | 16.90 | 16.67 |
| `04_after_edits` | `edits` | 118.10 / 139.20 | 99.10 / 105.00 | 90.30 / 107.80 | 20.00 | 8.75 | 12.00 | 51.78 | 29.89 | 29.85 |
| `05_after_merges` | `merges` | 107.30 / 139.20 | 95.20 / 105.00 | 95.20 / 107.80 | 16.00 | 8.75 | 10.40 | 94.56 | 70.72 | 70.62 |
| `06_after_media` | `media` | 171.00 / **174.40** | 165.40 / **167.80** | **131.70** / **133.90** | **80.00** | **64.00** | **38.40** | *(lock busy)* | 84.19 | 96.87 |
| `07_idle_10s` | `idle` | 152.20 / 174.40 | 111.00 / 167.80 | **86.70** / 133.90 | **64.00** | **22.40** | **2.38** | *(lock busy)* | 101.72 | 101.52 |
| `07_idle_60s` | `idle` | 80.20 / 174.40 | 89.90 / 167.80 | **80.70** / 133.90 | 0.00 | 4.00 | **0.00** | **170.16** | **101.72** | **101.52** |

Additional raw-capture values cited in §3.4 come from the same three §3.3 runs (not separate table columns): at `04_after_edits`, `all_empty_malloc` was `42.20 MiB` (`20.00 MiB` `MALLOC_LARGE (empty)` + `22.20 MiB` `MALLOC_SMALL (empty)`) in `pre2434` vs `13.48 MiB` in `main`; at `07_idle_60s`, live heap (`heap -s`) was `41.08 → 39.89 MiB` (`-1.19 MiB`, `404` fewer SQLite 5 KiB page-cache buffers) and `DefaultMallocZone` dirty fragmentation (`heap -z`) was `15.1 MiB (28%) → 12.0 MiB (24%)` in `main` → `post-fix`.

### 3.4 Key Measured Effects (`#2434`/`#2438` and `#2505`)

1. **Impact of `#2434` + `#2438` (`pre2434` → `main`, SDK `373c1d3ea` → `62752c89a`):**
   - On this real `koushi-desktop` workload, pre-media search/sync peak footprint dropped **`-34.20 MiB`** (`139.20 → 105.00 MiB`, `-24.6%`), cumulative search decryption dropped **`-68.44 MiB`** (`170.16 → 101.72 MiB`, `-40.2%`), and `all_empty_malloc` during `edits` dropped from `42.20 MiB` (`20.00 MiB` large + `22.20 MiB` small empty) down to `13.48 MiB`.
   - At million-event scale in [`docs/upstream/matrix-rust-sdk-feedback.md`](../upstream/matrix-rust-sdk-feedback.md), `#2434`/`#2438` reduced encrypted search peaks from `547–666 MiB` down to `13.64–67.58 MiB`. On `main`, `search_live_decrypted_capacity_bytes = 0.00 MiB` at every settled checkpoint and only `0.21 MiB` (`0.6%`) of live native heap is attributed to `matrix_sdk_search`/`tantivy` at `idle_120s`.
2. **Impact of `#2505` Fixes (`main` → `post-fix`, same SDK `62752c89a`):**
   - **`06_after_media` Physical Footprint:** `165.40 → 131.70 MiB` (**`-33.70 MiB`**, `-20.4%`; media-phase delta cut nearly in half from `+70.20 MiB` → `+36.50 MiB`).
   - **Process-Lifetime OS Peak Footprint:** `167.80 → 133.90 MiB` (**`-33.90 MiB`**, `-20.2%`; `-40.50 MiB` vs `pre2434`; media peak jump cut more than in half from `+62.80 MiB` → `+26.10 MiB`).
   - **`06_after_media` `MALLOC_LARGE (empty)`:** `64.00 → 38.40 MiB` (**`-25.60 MiB`**, `-40.0%`; `-41.60 MiB` vs `pre2434`).
   - **`07_idle_10s` Footprint & `MALLOC_LARGE (empty)`:** `111.00 → 86.70 MiB` (**`-24.30 MiB`**, `-21.9%`) and `22.40 → 2.38 MiB` (**`-20.02 MiB`**, `-89.4%`).
   - **`07_idle_60s` Footprint, `MALLOC_LARGE (empty)`, & `DefaultMallocZone` Fragmentation:** `89.90 → 80.70 MiB` (**`-9.20 MiB`**), `4.00 → 0.00 MiB` (`MALLOC_LARGE (empty)` region completely gone), live heap `41.08 → 39.89 MiB` (`-1.19 MiB`, `404` fewer SQLite 5 KiB page-cache buffers), and `DefaultMallocZone` dirty fragmentation `15.1 MiB (28%) → 12.0 MiB (24%)`.

---

## 4. Ranked Causes (Stack- and VM-Attributed)

Every cause below is backed by direct `malloc_history` call stacks, `heap -s --diffFrom` generation diffs, and `vmmap` region breakdowns — never inferred from allocation size alone.

### Rank 1 (Confirmed Defect — Fixed in This PR): SDK Media-Store Duplication in `TimelineActor::download_media_for`

- **Code site:** [`crates/koushi-core/src/timeline/media.rs`](../../crates/koushi-core/src/timeline/media.rs) (`session.client().media().get_media_content(&request, true)` → changed to `false`).
- **Stack evidence (`06_after_media.memgraph -allBySize -highWaterMark`):**
  1. `32.00 MiB` (`_realloc`) in `rmp_serde::encode::FallibleWriter` → `matrix_sdk_store_encryption` (msgpack serialization buffer doubling a `16 MiB` media blob for encrypted SQLite storage)
  2. `16.00 MiB` (`malloc`) in `sqlite3Malloc` → `dbMallocRawFinish` (SQLite blob allocation writing the duplicate into `event_cache.sqlite3`)
  3. `16.00 MiB` (`malloc`) in `matrix_sdk::http_client::native::HttpClient::send_request` → `ruma_client_api::authenticated_media::get_content::v1::Response` (the actual HTTP download; `matrix_sdk::media::Media::get_media_content` additionally executes `content.clone()` before passing to `media_store().add_media_content`)
- **VM region evidence (`06_after_media.vmmap-summary.txt`):**
  - `Physical footprint (peak)` jumped `+63.90 MiB` (`304.0 -> 367.9 MiB`; `110.3 -> 174.2 MiB` excl. `Performance tool data`) for a single `16.00 MiB` MP4 download (**~4× peak amplification**).
  - `MALLOC_LARGE (empty)` spiked from `8.75 MiB` to `32.00 MiB` dirty immediately after `media`.
- **Root cause:** `download_media_for` already owns Koushi's managed disk cache (`data_dir/media-downloads/<room_hash>/<event_hash>.bin`, checked before every fetch). Unlike `room_history_export/attachments.rs` and `link_preview.rs` (which already pass `use_cache = false`), `timeline/media.rs` passed `use_cache = true`, causing 4× peak memory amplification and permanent SQLite media-store bloat for blobs Koushi never reads back from the SDK store.
- **Fix & regression check:** Pass `use_cache = false` (local URIs still resolve from the SDK store inside `Media::get_media_content`). Covered by headless Rust regression test `timeline::media::tests::timeline_media_download_does_not_duplicate_bytes_into_sdk_media_store` (verified **RED** before fix, **GREEN** after fix). Combined with Rank #2 in the non-logged A/B comparison (§3.3), `06_after_media` footprint fell `165.40 → 131.70 MiB` (`-33.70 MiB`), OS peak fell `167.80 → 133.90 MiB` (`-33.90 MiB`), and `MALLOC_LARGE (empty)` fell `64.00 → 38.40 MiB` at `media`, `22.40 → 2.38 MiB` at `idle_10s`, and `4.00 → 0.00 MiB` at `idle_60s`.

### Rank 2 (Confirmed Defect — Fixed in This PR): Full-File Buffering Before HTTP `Range` Slicing in `koushi-media://`

- **Code site:** [`apps/desktop/src-tauri/src/media_download.rs`](../../apps/desktop/src-tauri/src/media_download.rs) (`protocol_response`).
- **VM region evidence (estimated from `main-nolog` vs `main-full-v3`, plus combined `post-fix` A/B):** Comparing `main-full-v3` (`32.00 MiB` `MALLOC_LARGE (empty)` at `media`) against `main-nolog` (`64.00 MiB` at `media`, `22.40 MiB` still dirty at `idle_10s`) provides an **estimate** of roughly `+32 MiB` (about 2×) attributable to Defect #2 when the `24` in-process `ProbeMediaProtocol` (`Range: bytes=0-1`) calls run against the `16.00 MiB` MP4. This Defect #2-only figure is an estimate rather than an isolated A/B because the comparison is confounded: `main-full-v3` ran with stack logging enabled (`MallocStackLoggingNoCompact=1`) and without the probes (due to the `findCachedMediaRef` harness bug), whereas `main-nolog` ran with stack logging off and with the probes active. §3.3's clean A/B (`main` vs `post-fix`) measures both fixes together, reducing `MALLOC_LARGE (empty)` from `64.00 → 38.40 MiB` at `media`, `22.40 → 2.38 MiB` at `idle_10s`, and `4.00 → 0.00 MiB` at `idle_60s`.
- **Root cause:** `protocol_response` previously called `std::fs::read(&file)` (buffering up to `128 MiB` into a `MALLOC_LARGE` `Vec<u8>`) *before* calling `requested_range(request, total)`. On macOS, `AVFoundation` / `WKWebView` `<video>` and `<audio>` playback issues repeated `Range: bytes=0-1` probes and partial seeks against `koushi-media://`, causing up to `128 MiB` of `MALLOC_LARGE` allocation churn per seek probe (and rejecting bounded ranges on >`128 MiB` files with `413`).
- **Fix & regression check:** For non-`gif-still` requests, evaluate `requested_range(request, metadata.len())` before reading the file: return `416` reading `0` bytes for unsatisfiable ranges, enforce `range_len <= MAX_PROTOCOL_BODY_BYTES`, and seek+read only `[start..=end]` via `read_file_range` (`File::open` + `seek` + `take(range_len)`). Whole-file requests >`128 MiB` still fail closed with `413`. Covered by headless Rust regression test `media_download::tests::ranged_protocol_request_reads_only_requested_slice_without_buffering_whole_file` (verified **RED** before fix, **GREEN** after fix).

### Rank 3 (Outside Immediate Defect Fix — Tracked for `#2509` / `#2510`): SQLite Page Cache Growth & `DefaultMallocZone` Small-Zone Fragmentation

- **SQLite page cache & lookaside (`6.40 MiB` live at `idle_120s`, `18.4%` of attributed live heap; `+4.79 MiB` net live growth from `baseline` to `idle_120s`):**
  - **Stack evidence (`07_idle_120s.memgraph` + `idle_vs_base` diff):** `pcache1Alloc` + `pcache1InitBulk` + `setupLookaside` via `sqlite3Malloc` / `mallocWithAlarm` is the single largest net live-heap growth source from `baseline` to `idle_120s` (`1,165` allocations, `+4.79 MiB` surviving).
  - **Recommendation:** Owned by `matrix-sdk-sqlite` connection defaults across `state`, `crypto`, and `event_cache` stores. Evaluate explicit SQLite `PRAGMA cache_size` caps and idle `PRAGMA shrink_memory` in `#2509` / `#2510` rather than papering over it here.
- **`libmalloc` `DefaultMallocZone` fragmentation (`18.6 MiB` dirty fragmentation / `33%` frag at `idle_120s`, `size_allocated = 136.63 MiB`):**
  - **VM & zone evidence (`07_idle_120s.vmmap-summary.txt`):** `DefaultMallocZone` holds `57.2 MiB` dirty (`47.8 MiB` `MALLOC_SMALL` + `4.31 MiB` `MALLOC_SMALL (empty)` + `4.63 MiB` `MALLOC_LARGE` + `0.46 MiB` `MALLOC_TINY`) for `38.6 MiB` live bytes, while `malloc_zone_statistics.size_allocated` climbs monotonically across phases (`88.63 → 112.63 → 116.63 → 127.09 → 136.63 MiB`).
  - **Recommendation:** Eliminating `MALLOC_LARGE` / `MALLOC_REALLOC` spikes (Ranks #1 and #2) prevents large-region churn; evaluating staged allocator/cache reclamation (`malloc_zone_pressure_relief` / SQLite `shrink_memory`) under long-session memory pressure belongs to `#2510`.

### Rank 4 (Bounded Steady-State Residents at `idle_120s` — Attributed for Complete Accounting)

Full subsystem attribution of `07_idle_120s.memgraph` live heap (`34.77 MiB` stack-attributed out of `38.95 MiB` `heap -s` total; the remaining `~4.18 MiB` comprises `270 KiB` pre-logging bootstrap blocks plus allocator rounding / untracked runtime metadata):

| Subsystem (Stack-Attributed) | Live at `idle_120s` (MiB) | Share of Attributed Live Heap | Primary Attribution Sites / Notes |
| --- | ---: | ---: | --- |
| `regex_automata` / `tauri_utils::UrlPattern` | ~7.30 | ~21.0% | One-time startup compiled regex NFAs/DFAs/pools and Tauri ACL URL patterns (flat across phases). |
| SQLite page cache & lookaside | 6.40 | 18.4% | `pcache1Alloc`, `pcache1InitBulk`, `setupLookaside` (`+4.79 MiB` baseline → idle; Rank #3). |
| `TimelineActor` + `display_projection` + `matrix_sdk_ui::TimelineItem` | 5.30 | 15.2% | Resident timeline items (`507` items at `idle_120s`; `0.83 MiB` single `display_projection` Vec + `0.78 MiB` `TimelineItem` Arcs). |
| Tauri / `tao` / `wry` / `AppKit` / `WKWebView` host | ~5.10 | ~14.7% | `NSWindow`, `InnerWebView`, menus, tray, `CoreFoundation` / `QuartzCore` host-side objects (plus `13.4 MiB` thread stacks in VM). |
| `CoreEvent` broadcast ring buffer | 4.63 | 13.3% | Single `4,736 KiB` allocation (`tokio::sync::broadcast::channel::<CoreEvent>`, `EVENT_QUEUE_CAPACITY = 16384`, `#1150` budgeted) — **100% of idle `MALLOC_LARGE`**. |
| `koushi_diagnostics::DiagnosticBuffer` | 1.93 | 5.6% | Bounded in-memory diagnostic ring buffer. |
| Other `koushi_core` / `koushi_state` / `serde_json` / `tokio` | ~3.67 | ~10.6% | Actor mailboxes, `ActivityRow`, room/account state, HTTP/TLS pools. |
| `matrix_sdk_search` / Tantivy | 0.21 | 0.6% | Readers drop after each op (`search_live_decrypted_capacity_bytes = 0.00 MiB`); transient worker/compressor/rayon thread stacks tear down after commits. |
| `matrix_sdk_crypto` / `vodozemac` / other system | 0.20 | 0.6% | Olm/Megolm session state and small system allocations. |

---

## 5. Headless Regression Coverage

The regression guard for the `#2505` performance claims is the two headless Rust tests below (both verified **RED** before their respective fixes on this branch and **GREEN** after). The Node test suite covers the attribution harness's fixture, parser, and diff computation rather than running a live workload regression check:

1. **Defect #1 performance regression guard (`crates/koushi-core`):**
   - Test: `cargo test -p koushi-core --lib timeline::media::tests::timeline_media_download_does_not_duplicate_bytes_into_sdk_media_store`
   - **RED:** Failed with `timeline media download must not duplicate bytes into the SDK media store` while `use_cache = true`.
   - **GREEN:** `18/18` `timeline::media::tests` pass with `use_cache = false`.
2. **Defect #2 performance regression guard (`apps/desktop/src-tauri`):**
   - Test: `cargo test -p koushi-desktop --lib media_download::tests::ranged_protocol_request_reads_only_requested_slice_without_buffering_whole_file`
   - **RED:** Failed with `assertion left == right failed: left: 413, right: 206` on a `130 MiB` sparse file with `Range: bytes=0-1` (proving `std::fs::read` attempted whole-file buffering before parsing `Range`).
   - **GREEN:** `17/17` `media_download::tests` pass; bounded ranges return `206` reading only the requested slice, unsatisfiable ranges return `416` with an empty body and 0 file reads (verified via a read-counting helper), and whole-file or >`128 MiB` ranges still return `413` with 0 file reads.
3. **Attribution parser & diff tests (`scripts/`):**
   - Test: `node --test scripts/desktop-macos-native-heap-workload.test.mjs` (wired into `.github/workflows/ci.yml` alongside `#2506`'s sampler/regression tests) — covers deterministic fixture/message generation, `vmmap`/`heap -z`/`--diffFrom`/`malloc_history` parsing, phase and post-idle diff computation, fail-closed unattributed helper-role enforcement, and `assertPrivateDataFree()`. These Node tests cover the parser and diff computation only and are not a workload performance regression check; the regression guard for the performance claim is the two Rust tests above.

---

## 6. Residual Risks

1. **Long-session compressed empty regions under memory pressure:** In a 3–7 minute run on an idle Mac with ample RAM, `Swapped = 0 KiB` and `MALLOC_LARGE (empty)` dropped to `0.00 MiB` by `idle_60s` (`post-fix`). Under 8–24 h multi-room workloads with host memory pressure (`#2503` starting evidence: `419 MiB` dirty + compressed/swapped in empty large/realloc regions), compressed empty regions and SQLite page-cache growth require follow-up validation in `#2509` and `#2510`.
2. **HTTP body buffering inside `reqwest` / `matrix-sdk` media download:** Even with `use_cache = false` and ranged `koushi-media://` reads, downloading a `16.00 MiB` MP4 via `get_media_content(&request, false)` still allocates `~26 MiB` peak (`38.40 MiB` transient `MALLOC_LARGE (empty)` before `idle_10s` drops it to `2.38 MiB`) because `matrix_sdk::media::Media::get_media_content` buffers the full HTTP response into a `Vec<u8>` rather than streaming to disk. Streaming large attachments to disk is an upstream SDK / `#2509` follow-up.
3. **Avatars in `account/profile.rs`:** `account/profile.rs` still passes `use_cache = true` to `get_media_content` for avatar fetches (typically 10–50 KiB, `0.01 MiB` in this workload). If a server serves multi-MiB uncompressed avatars on thumbnail fallback, switching `profile.rs` to `use_cache = false` (since `RenderableThumbnailCache` already caches resized 120 px WebP avatars) should be evaluated in `#2509`.
4. **Tantivy per-writer thread creation churn:** `RoomIndex::writer()` constructs a new `IndexWriter` per commit batch, spawning a worker thread, `DedicatedThreadBlockCompressorImpl`, and `rayon` pool threads that tear down after commit. While live idle search heap is tiny (`0.21 MiB`), high-frequency commit bursts create transient stack/TLS churn.
