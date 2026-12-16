# Native cache byte budgets and temporary buffers (`#2509`)

- **Issue:** [#2509](https://github.com/shinaoka/koushi-matrix/issues/2509) (Parent tracker: [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503))
- **Evidence used:** [#2505](macos-native-heap-attribution.md) native heap attribution (macOS), [#2504](macos-webkit-graphics-attribution.md) WebKit graphics attribution (macOS), [#2506](macos-memory-regression.md) regression workloads.
- **Product policy lives in Rust.** Nothing here is decided in JavaScript/TypeScript; every budget below is a Rust constant enforced by the owning layer.

This page is the inventory `#2509` asks for: for each cache or temporary buffer, its byte cost, its peak capacity, its eviction rule and its `Arc` owners, across the account, room, search and media lifetimes. The two measured defects that this change fixes are marked **Fixed here**; the rest are bounded already, or owned upstream, and are recorded so the next measurement has a baseline.

## 1. Inventory

### 1.1 Account lifetime

| Cache / buffer | Where | Byte cost | Peak capacity | Eviction rule | `Arc` owners |
| --- | --- | ---: | ---: | --- | --- |
| Managed media download cache (`media-downloads/`) | `crates/koushi-core/src/timeline/media_cache_budget.rs` | bytes on disk, one file per requested media selection | **512 MiB per account** (`MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES`) | oldest-mtime files first, after each successful download; the entry just published is never evicted by its own pass | none: paths are opaque `source_ref` strings handed to the platform adapter, the file itself is the state |
| SDK keyed media store (avatars) | `vendor/matrix-rust-sdk` via `crates/koushi-core/src/account/profile.rs` | encrypted SQLite row per cached media request | **1 MiB per avatar source** (`AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES`); no global eviction (upstream) | a fetched avatar source larger than the cap is removed from the store immediately after the fetch; smaller sources stay for offline/restart rendering | `Arc<MatrixClientSession>` in the account actor |
| Account teardown | `crates/koushi-core/src/store.rs` (`delete_account_credentials`) | the whole account root, including `media-downloads/` | — | `remove_dir_all` of the account root on logout / account removal | none survives; `AccountCleanupIncomplete` reports a partial cleanup |
| Core event broadcast ring | `crates/koushi-core/src/runtime.rs` (`EVENT_QUEUE_CAPACITY`) | one slot per capacity entry per account, `size_of::<CoreEvent>()` asserted against a static slot budget (`#1150`) | 16,384 slots; `4,736 KiB` measured at `idle_120s` in `#2505` §4 | ring overwrite; a lagging consumer gets an explicit lag event | `Arc<Runtime>` per account connection |
| Diagnostic ring buffer | `crates/koushi-diagnostics` (`DiagnosticBuffer`) | fixed record capacity | `1.93 MiB` measured at `idle_120s` (`#2505` §4) | ring overwrite | runtime-owned |
| View budget (resident projections) | `crates/koushi-core/src/view_budget.rs` | reserved bytes per resident view | `256 MiB` total, `64` scopes (`koushi_state::VIEW_SCOPE_CAPACITY`) | reservation fails closed: a view that cannot be reserved is not kept resident | `ViewBudget` clones share one `Arc<Mutex<Usage>>` |

### 1.2 Room lifetime

| Cache / buffer | Where | Byte cost | Peak capacity | Eviction rule | `Arc` owners |
| --- | --- | ---: | ---: | --- | --- |
| Renderable thumbnail cache: avatars | `crates/koushi-core/src/renderable_thumbnail.rs` | resized WebP bytes per avatar (`120 px` long edge) | `256` entries / `8 MiB`, `256 KiB` per entry | LRU by access, oldest first, per kind; oversize entries are rejected and counted | entries are `Arc<RenderableThumbnailEntry>`; leases handed to core state are `Arc` clones that charge the budget while held |
| Renderable thumbnail cache: link previews | same | resized page image bytes | `256` entries / `32 MiB`, `32 MiB` per entry | same | same |
| Renderable thumbnail cache: image packs / remote GIFs | same | resized pack image / GIF bytes | `16 MiB` / `24 MiB` (`128` entries), `2 MiB` / `8 MiB` per entry | same | same |
| Thumbnail leases | same | `96 MiB` (`MAX_THUMBNAIL_LEASE_BYTES`) | per-session lease ceiling | a lease is released when its holder drops | the lease `Arc` |
| Timeline resident media metadata | `crates/koushi-core/src/timeline/media.rs` (`media_sources`) | one small struct per resident media event (no bytes) | bounded by the resident timeline window | `retain_resident_media_sources` drops entries outside the committed window; an in-flight download keeps its entry until it finishes | the timeline actor; downloads hold an `Arc<MatrixClientSession>` |
| In-flight download tasks | `crates/koushi-core/src/timeline/media.rs` (`media_download_tasks`) | one `AbortHandle` per in-flight event | bounded by in-flight downloads | removed in `MediaDownloadFinished` | the task, dropped on completion or abort |
| Media staging / preparation | `crates/koushi-core/src/media_staging.rs`, `media_preparation.rs` | staged bytes for composer uploads | `128 MiB` per batch, `16` items per batch (`MAX_MEDIA_STAGING_BATCH_BYTES`, `MAX_PREPARATION_BATCH_SIZE`) | the batch is dropped when it is committed or cancelled | staging registry |

### 1.3 Search lifetime

| Cache / buffer | Where | Byte cost | Peak capacity | Eviction rule | `Arc` owners |
| --- | --- | ---: | ---: | --- | --- |
| Live decrypted search index buffer | `matrix_sdk_search` via `koushi-search` | decrypted Tantivy segment bytes | `0.00 MiB` measured at every settled checkpoint after `#2434`/`#2438` (`#2505` §3.2) | readers drop after each op; `search_live_decrypted_capacity_bytes` stays at 0 | search actor |
| Cumulative search decryption | same | `114.00 MiB` cumulative over the `#2505` workload | not resident: it is a cumulative counter, not a cache | — | — |
| Event cache (SQLite) | `matrix-sdk-sqlite` via `koushi-store` | on-disk rows; page cache is the resident cost | `6.40 MiB` SQLite page cache + lookaside at `idle_120s` (`18.4%` of attributed live heap, `#2505` §4 Rank 3) | **upstream**: connection defaults owned by `matrix-sdk-sqlite`; `PRAGMA cache_size` / `shrink_memory` is not settable from this repository without an SDK change | SDK store |

### 1.4 Media lifetime

| Cache / buffer | Where | Byte cost | Peak capacity | Eviction rule | `Arc` owners |
| --- | --- | ---: | ---: | --- | --- |
| Timeline download bytes | `crates/koushi-core/src/timeline/media.rs` (`download_media_for`) | one `Vec<u8>` of the whole attachment | one attachment at a time, up to the SDK's response buffer; **`32.00 MiB` `MALLOC_LARGE (empty)` for a `16.00 MiB` MP4 before `#2505`** | dropped after the cache write; `use_cache = false` keeps a second copy out of the SDK store (`#2505` Rank 1) | the worker task |
| `koushi-media://` protocol reads | `apps/desktop/src-tauri/src/media_download.rs` | only the requested range | `128 MiB` (`MAX_PROTOCOL_BODY_BYTES`) whole-file ceiling; `Range` requests read `[start..=end]` only (`#2505` Rank 2) | per request | none |
| Managed media download cache | see §1.1 | — | — | — | — |

## 2. What changed in this PR

### 2.1 Fixed here: `media-downloads/` had no byte bound

`TimelineActor::download_media_for` writes every downloaded attachment to
`<account data dir>/media-downloads/<room hash>/<event hash>.<ext>` and reads it
back as a cache hit. Before this change nothing ever removed a file: the `#2506`
`media` phase alone leaves a `16.00 MiB` video plus six images on disk, and an
8–24 h mixed session accumulates the sum of every attachment it ever displayed.

- **Budget:** `MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES = 512 MiB` per account data
  directory. Sized from the `#2505` `media` phase (a `16.00 MiB` video and six
  images) and the `#2503` long-session rooms, which are text-and-image rooms.
- **Eviction rule:** after each successful write, scan the directory's metadata
  (no file content is read — the budget pass never allocates attachment bytes),
  and delete oldest-mtime entries until the directory fits. The file the pass
  just published is never its own victim, so a single attachment larger than the
  whole budget stays until newer media displaces it.
- **Concurrency:** budget passes are serialised by one process-wide mutex, so two
  simultaneous downloads cannot both evict against a stale scan.
- **Observability:** every pass that evicts records one
  `core.media_download_cache action=evict` diagnostic event with
  `entries`, `bytes`, `entries_evicted`, `bytes_evicted`, `bytes_after`,
  `budget_bytes`, `cache_hits`, `cache_misses`, `cache_hit_rate_percent`.
  `koushi_core::timeline::media_download_cache_stats()` exposes the same counters,
  and the `qa_control` `audit_memory` acknowledgement now carries
  `media_download_cache_hits|misses|hit_rate_percent|evictions|evicted_bytes`.

### 2.2 Fixed here: a cancelled download could publish a truncated cache entry

The write was a single `tokio::fs::write` to the entry's final name. A cancelled
or failed download left a partially written file there, and the cache-hit check
accepts any non-empty file under that name — so a half-written attachment would
be served as a hit for the rest of the account's life. Entries are now written to
a sibling `.part` file and renamed into place (`write_cache_entry_atomically`);
a `.part` file is never a cache hit and is removed when the write fails.

### 2.3 Fixed here: oversized avatar sources were pinned in the SDK media store

`download_avatar_thumbnail` fetched with `use_cache = true`, which keeps the bytes
the homeserver served in encrypted SQLite so the avatar renders offline and after
a restart. That store has no eviction. The rendered avatar is a `120 px` WebP
(this module re-encodes before storing), but the *source* is whatever the server
returned: a server that answers the `File` fallback with a multi-MiB original
would pin that original for the lifetime of the account. A source larger than
`AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES` (`1 MiB`) is now removed from the store
right after the fetch (`remove_media_content`), while the bounded thumbnail is
retained. Normal avatars (tens of KiB) keep their offline copy — the existing
`avatar_download_survives_restart_and_offline_via_keyed_sdk_media_store` test
still passes.

## 3. Headless evidence (this repository, Linux, no macOS)

`cargo test -p koushi-core --lib media_cache_budget` — 12 tests:

| Test | What it proves |
| --- | --- |
| `evicts_oldest_entries_until_the_byte_budget_fits` | exact byte accounting; oldest-first order |
| `a_cache_within_budget_is_left_untouched` | a pass under budget is a no-op |
| `never_evicts_the_entry_the_download_just_wrote` | the publishing entry survives even when it is the oldest |
| `an_entry_larger_than_the_whole_budget_survives_its_own_download` | one oversized attachment is not deleted by its own write |
| `a_missing_cache_directory_is_a_no_op` | teardown / never-created directory does not error and is not recreated |
| `bounds_a_large_directory_in_one_pass` | 400 entries / 1.6 GiB → 64 MiB in one pass |
| `the_account_budget_bounds_freshly_written_entries` | the shipped `512 MiB` budget shrinks 640 MiB of entries |
| `concurrent_downloads_share_one_budget_pass` | four concurrent passes leave one consistent directory |
| `hit_rate_reports_percent_over_requests` | hit-rate accounting and its `None` before the first request |
| `a_published_entry_is_written_through_a_part_file` | no `.part` survives a successful publish |
| `a_failed_write_publishes_nothing` | a failed/cancelled write leaves neither an entry nor a temp file |
| `reports_byte_budget_evidence` | the measurement below |

Measured on this worker (`cargo test … -- --nocapture`), 256 sparse entries of
`4 MiB` across 16 room directories, budget `128 MiB`:

```
media_cache_evidence peak_bytes=1073741824
media_cache_evidence post_eviction_bytes=134217728
media_cache_evidence entries=256
media_cache_evidence entries_evicted=224
media_cache_evidence bytes_evicted=939524096
media_cache_evidence eviction_micros=1246
```

Reading: peak footprint `1024 MiB` → post-pass `128 MiB` (`-93.75%`), 256 entries
scanned in `1.25 ms` (metadata only, `~4.9 µs` per entry). The sparse files mean
this measures the eviction pass, not the disk write latency of a real download.

Other tests run for this change:

- `cargo test -p koushi-core --lib timeline::media` — 38 tests, including
  `timeline_media_download_does_not_duplicate_bytes_into_sdk_media_store`
  (`#2505` Rank 1 guard) and `a_cached_video_original_is_not_reused_as_a_quote_thumbnail`.
- `cargo test -p koushi-core --lib account::profile` — 32 tests, including
  `avatar_download_survives_restart_and_offline_via_keyed_sdk_media_store`
  (normal source: fetched once, then served from the store),
  `oversized_avatar_sources_are_released_from_the_sdk_media_store` (a `1.4 MiB`
  BMP source: two display fetches, `expect(2)` on the media mock — the second is
  served from the network, not from the store; verified to fail when the release
  call is removed), and
  `the_avatar_store_persist_cap_is_one_mebibyte_and_excludes_only_larger_sources`
  (the cap boundary).

## 4. Not verified here / owned upstream

1. **macOS footprint, peak and post-idle deltas for the new budget.** The
   `#2505` numbers in §1 were measured on macOS with the pre-change code (the
   `media-downloads/` cache was unbounded). Re-running
   `scripts/desktop-macos-native-heap-workload.mjs` on a Mac and reading
   `media_download_cache_*` from the `audit_memory` acknowledgement is what would
   show the footprint effect of this change. No Mac worker is attached to this
   job, so those numbers are not produced here and must not be inferred from the
   Linux sparse-file measurement.
2. **SQLite page cache and allocator fragmentation (`#2505` Rank 3).** The page
   cache (`6.40 MiB` at `idle_120s`) and the `DefaultMallocZone` fragmentation
   (`18.6 MiB` dirty fragmentation, `33%`) are owned by `matrix-sdk-sqlite`
   connection defaults. Capping them needs either an SDK change
   (`PRAGMA cache_size`, idle `shrink_memory`) or a vendored patch; this
   repository has no hook for it today. Tracked upstream, not fixed here.
3. **Whole-attachment buffering inside `matrix-sdk` media download.** Even with
   `use_cache = false`, `Media::get_media_content` buffers the full HTTP response
   into a `Vec<u8>` before handing it over (`#2505` §6.2). Streaming to disk is an
   upstream change.
4. **`media-downloads/` byte total is not part of the `audit_memory`
   acknowledgement.** The ack carries the counters (hits, misses, evictions,
   evicted bytes) but not the current directory size, because that needs the
   per-account data directory in the diagnostics command. The `evict` diagnostic
   event carries `bytes_after` for every pass that evicts.
5. **Disk usage under a hostile server.** The budget bounds what Koushi caches,
   not what a single attachment may be: one `File` selection larger than `512 MiB`
   is written whole and keeps the directory above budget until newer media
   displaces it. That is deliberate (evicting a file the user just asked to open
   would break the download), and the `koushi-media://` protocol already refuses
   whole-file reads above `128 MiB`.
