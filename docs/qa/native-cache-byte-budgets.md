# Native cache byte budgets and temporary buffers (`#2509`)

- **Issue:** [#2509](https://github.com/shinaoka/koushi-matrix/issues/2509) (Parent tracker: [#2503](https://github.com/shinaoka/koushi-matrix/issues/2503))
- **Evidence used:** [#2505](macos-native-heap-attribution.md) native heap attribution (macOS), [#2504](macos-webkit-graphics-attribution.md) WebKit graphics attribution (macOS), [#2506](macos-memory-regression.md) regression workloads.
- **Product policy lives in Rust.** Nothing here is decided in JavaScript/TypeScript; every budget below is a Rust constant enforced by the owning layer.

This page is the inventory `#2509` asks for: for each cache or temporary buffer, its byte cost, its peak capacity, its eviction rule and its `Arc` owners, across the account, room, search and media lifetimes. The two measured defects that this change fixes are marked **Fixed here**; the rest are bounded already, or owned upstream, and are recorded so the next measurement has a baseline.

## 1. Inventory

### 1.1 Account lifetime

| Cache / buffer | Where | Byte cost | Peak capacity | Eviction rule | `Arc` owners |
| --- | --- | ---: | ---: | --- | --- |
| Managed media download cache (`media-downloads/`) | `crates/koushi-core/src/timeline/media_cache_budget.rs` | bytes on disk, one file per requested media selection | **512 MiB per account, best-effort post-write target** (`MEDIA_DOWNLOAD_CACHE_BUDGET_BYTES`) — not a peak or allocated-byte guarantee | oldest-mtime files first, after each successful download, over **directory metadata only** | none: paths are opaque `source_ref` strings handed to the platform adapter, the file itself is the state |
| SDK keyed media store (avatars) | `vendor/matrix-rust-sdk` via `crates/koushi-core/src/account/profile.rs` | encrypted SQLite row per cached media request | **1 MiB per avatar source** (`AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES`); no global eviction (upstream) | a fetched avatar source larger than the cap is **replaced in place** by the bounded `120 px` WebP the account already retains; smaller sources stay as served, for offline/restart rendering | `Arc<MatrixClientSession>` in the account actor |
| Account teardown | `crates/koushi-core/src/store.rs` (`delete_account_credentials`) | the whole account root, including `media-downloads/` | — | `remove_dir_all` of the account root on logout / account removal | none survives; `AccountCleanupIncomplete` reports a partial cleanup |
| Core event broadcast ring | `crates/koushi-core/src/runtime.rs` (`EVENT_QUEUE_CAPACITY`) | one slot per capacity entry per account, `size_of::<CoreEvent>()` asserted against a static slot budget (`#1150`) | 16,384 slots; `4,736 KiB` measured at `idle_120s` in `#2505` §4 | ring overwrite; a lagging consumer gets an explicit lag event | `Arc<Runtime>` per account connection |
| Diagnostic ring buffer | `crates/koushi-diagnostics` (`DiagnosticBuffer`) | fixed record capacity | `1.93 MiB` measured at `idle_120s` (`#2505` §4) | ring overwrite | runtime-owned |
| View budget (resident projections) | `crates/koushi-core/src/view_budget.rs` | reserved bytes per resident view | `256 MiB` total, `64` scopes (`koushi_state::VIEW_SCOPE_CAPACITY`) | reservation fails closed: a view that cannot be reserved is not kept resident | `ViewBudget` clones share one `Arc<Mutex<Usage>>` |

The media cache budget is a target the pass tries to reach, not a ceiling it can
always hold, because two classes of entry are exempt:

- **Protected entries**: the entry a download just published, and any entry
  younger than `MEDIA_DOWNLOAD_CACHE_MIN_RESIDENCY` (`300 s`). A `source_ref`
  handed to the renderer has to keep resolving while the row, a player or a
  `Save` dialog holds it — holding the session `Arc` does not pin the file — so
  the pass never unlinks a fresh entry. A burst of downloads can therefore leave
  the directory above budget, and the pass reports `entries_protected` and the
  over-budget `bytes_after` instead of claiming the budget was met. Expiry of the
  window (or release of a pin or lease) only makes a file **eligible**; nothing
  is removed until a pass runs. A pass runs after every successful download
  write, and — only while the cache root's last pass ended over budget — also on
  a cache hit, at the earliest residency or lease expiry (one deferred pass per
  root) and when the last pin on an entry is released. A root that is within
  budget is not rescanned by hits or idle time, and an over-budget root whose
  deferred pass found every remaining entry pinned or leased stays over budget
  until one of those holds ends or another write runs. A lease reaching its age
  cap only becomes eligible then: the expiry sweep drops it and records a
  `lease_expired` diagnostic, and the deferred pass removes the file.
- **Held entries**: any entry a consumer holds a `MediaCachePin` on. A download
  takes the pin *before* its cache-hit check and hands it out with the
  `source_ref`; the pass decides and removes each candidate under the pin
  registry lock, so a cache hit on an entry older than the residency window is
  never evicted between handoff and the consumer opening it. The timeline actor
  holds the pin while the event's media metadata is kept (resident, or still
  downloading) and drops it when the event leaves the window or the actor
  stops; a reply-quote preview is held while a resident row quotes its event
  (by reply relation or projected quote) and released after the batch in which
  the last such row leaves the window; a direct attachment fetch carries the pin
  inside `FetchedAttachment`.
- **Leased entries**: a platform consumer that reads the file after an
  interaction core cannot see holds a lease (`acquire_media_cache_lease`, a
  `MediaCachePin` kept in a core registry). The desktop `Save` takes one through
  `hold_downloaded_media` *before* its destination dialog opens and releases it
  (`release_downloaded_media`) after the copy, on cancel and on failure, so the
  entry stays resolvable even if its row leaves the window while the dialog is
  open. The media viewer holds one for the file it shows
  (`useDownloadedMediaHold`) until the source changes or the viewer closes, so
  its player's range requests keep resolving after the row is gone; the inline
  player reads the file once into a `blob:` URL and needs no hold afterwards. Leases are bounded: at most `MEDIA_CACHE_LEASE_MAX_COUNT` (`64`, the
  oldest is released first) and `MEDIA_CACHE_LEASE_MAX_AGE` (`30 min`) each.

Every one of these protections ends, and each end re-runs the pass on a cache
root whose last pass finished over budget, so a burst converges back to the
target without waiting for another successful download: a cache hit runs the
pass (one map lookup when the root is within budget), the earliest residency or
lease expiry runs a deferred pass (one timer per root), and releasing the last
pin on an entry runs a pass.
- **Staging files** (`*.part`): never budget entries, never budgeted bytes. Each
  write attempt owns a unique staging name, and the pass only removes an orphan
  older than `MEDIA_DOWNLOAD_STAGING_STALE_AFTER` (`3600 s`).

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
- **Eviction rule:** after each successful write — and, while the root is over
  budget, on a cache hit, at the next residency expiry and when a pin is
  released — scan the directory's metadata
  (no file content is read — the budget pass never allocates attachment bytes),
  and delete oldest-mtime entries until the directory fits. The file the pass
  just published is never its own victim, and neither is any entry inside the
  `300 s` residency window, so a single attachment larger than the whole budget
  stays until newer media displaces it, and a `source_ref` that was just handed
  out keeps resolving. An entry a consumer holds (`MediaCachePin`, pinned before
  the cache-hit check and released when the consumer is done) is skipped as
  well, whatever its age. When only protected entries are left, the pass reports the
  over-budget `bytes_after` and stops: the budget is a best-effort post-write
  target, not a hard ceiling.
- **Commit and pass in one job:** the rename and the budget pass for the entry
  it published run in one blocking job that owns the staging guard, so aborting
  a download during its commit can neither race the guard's cleanup against the
  rename nor publish an entry that skipped the pass
  (`cancellation_at_publication_still_runs_the_budget_pass`).
- **Staging:** the fetched buffer is moved into the blocking staging job, not
  cloned, so a cache miss holds one copy of the attachment. Each attempt stages
  into its own `<entry>.<pid>-<sequence>.part`,
  created with `create_new` (a leftover under a reused PID name is skipped, never
  truncated), and publishes with a rename. The create, the write and the failure
  cleanup run in one blocking job that owns the file until it returns, so a task
  cancelled while that job is still queued cannot clean up before the file
  exists. Two attempts for one destination therefore never
  share a file, an attempt that is cancelled removes its own staging file, and
  the pass never evicts a staging file as a budget entry (an orphan older than
  the staging window is collected). The rename is the commit point: before it
  returns `Ok` nothing is published, and when it fails (or the task is cancelled
  while it is pending) the unpublished guard removes the staging file.
- **Concurrency:** budget passes are serialised by one process-wide mutex, so two
  simultaneous downloads cannot both evict against a stale scan, and publications
  are protected by the residency window rather than by the mutex.
- **Observability:** every pass that evicts, or that ends over budget because
  only protected entries are left (`over_budget=1`), records one
  `core.media_download_cache action=evict` diagnostic event with
  `entries`, `bytes`, `entries_evicted`, `bytes_evicted`, `bytes_after`,
  `over_budget`, `budget_bytes`, `entries_protected`, `staging_removed`,
  `min_residency_seconds`, `cache_hits`, `cache_misses`,
  `cache_hit_rate_percent`.
  `koushi_core::timeline::media_download_cache_stats()` exposes the same counters,
  and the `qa_control` `audit_memory` acknowledgement now carries
  `media_download_cache_hits|misses|hit_rate_percent|evictions|evicted_bytes`.

### 2.2 Fixed here: a cancelled download could publish a truncated cache entry

The write was a single `tokio::fs::write` to the entry's final name. A cancelled
or failed download left a partially written file there, and the cache-hit check
accepts any non-empty file under that name — so a half-written attachment would
be served as a hit for the rest of the account's life. Entries are now written to
a sibling `.part` file and renamed into place (`write_cache_entry_atomically`);
a `.part` file is never a cache hit and is removed when the write fails or the
task is cancelled after staging started. The staging name is unique per attempt,
so two concurrent downloads of the same selection cannot truncate one another,
and it is created exclusively inside the blocking job that writes it, which also
owns its cleanup until the write has finished (a cancellation that lands while
the write is still queued drops the job's result after it completes, and that
drop removes the file).

### 2.3 Fixed here: oversized avatar sources were pinned in the SDK media store

`download_avatar_thumbnail` fetched with `use_cache = true`, which keeps the bytes
the homeserver served in encrypted SQLite so the avatar renders offline and after
a restart. That store has no eviction. The rendered avatar is a `120 px` WebP
(this module re-encodes before storing), but the *source* is whatever the server
returned: a server that answers the `File` fallback with a multi-MiB original
would pin that original for the lifetime of the account. A source larger than
`AVATAR_MEDIA_STORE_PERSIST_MAX_BYTES` (`1 MiB`) is now **replaced in the store**
by the bounded `120 px` WebP this module already retains
(`media_store().lock().add_media_content(..., IgnoreMediaRetentionPolicy::Yes)`),
after the bounded thumbnail has been accepted by the avatar cache,
not deleted: deleting the only persistent copy would regress offline rendering
after a restart or once the in-memory thumbnail cache is evicted. The avatar
still renders offline; what is stored is bounded instead of server-sized. Normal
avatars (tens of KiB) are untouched — the existing
`avatar_download_survives_restart_and_offline_via_keyed_sdk_media_store` test
still passes.

**Ordering (review round 2).** The fetch no longer lets the SDK write the store
before preparation: the store is read first (offline/restart), a network fetch
uses `use_cache = false`, and the store is written only after the avatar cache
accepted the prepared entry — with the source itself when it is within the cap,
or the bounded thumbnail otherwise. A source that fails preparation, or a fetch
cancelled before that final write, therefore leaves no row. A rejected row an
older build already stored is **removed** (`Media::remove_media_content`) the
first time it is read (`a_rejected_row_left_by_an_older_build_is_removed_on_read`);
before, every retry was served the same rejected bytes from the store, bypassing
the cap. `a_rejected_avatar_source_is_removed_from_the_sdk_media_store`
(an oversized undecodable blob and a small corrupt PNG, two attempts each) fails
without the removal.

## 3. Headless evidence (this repository, Linux, no macOS)

`cargo test -p koushi-core --lib media_cache_budget` — 27 tests:

| Test | What it proves |
| --- | --- |
| `evicts_oldest_entries_until_the_byte_budget_fits` | exact byte accounting; oldest-first order |
| `never_evicts_an_entry_inside_the_residency_window` | a young entry (or the publishing entry) is never evicted; the pass reports `entries_protected` and the over-budget `bytes_after` |
| `staging_files_are_never_budget_entries_and_only_orphans_are_collected` | staging bytes are not budgeted; a live staging file is untouched; a staging orphan past the window is removed |
| `a_cache_within_budget_is_left_untouched` | a pass under budget is a no-op |
| `never_evicts_the_entry_the_download_just_wrote` | the publishing entry survives even when it is the oldest |
| `an_entry_larger_than_the_whole_budget_survives_its_own_download` | one oversized attachment is not deleted by its own write |
| `a_missing_cache_directory_is_a_no_op` | teardown / never-created directory does not error and is not recreated |
| `bounds_a_large_directory_in_one_pass` | 400 entries / 1.6 GiB → 64 MiB in one pass |
| `the_account_budget_bounds_freshly_written_entries` | the shipped `512 MiB` budget shrinks 640 MiB of entries |
| `concurrent_publications_over_budget_only_evict_aged_entries` | four concurrent publish+evict workers over budget: every published entry survives complete, aged filler pays for the budget, no staging is left |
| `overlapping_writers_to_one_destination_never_share_a_staging_file` | two attempts for one entry stage into different files and each publishes a complete payload |
| `hit_rate_reports_percent_over_requests` | hit-rate arithmetic on a local value (and its `None` before the first request); the shared process counters are only checked to increase, so parallel tests cannot flake it |
| `a_published_entry_is_written_through_a_part_file` | no staging file survives a successful publish |
| `a_failed_write_publishes_nothing` | a failed write leaves neither an entry nor a staging file |
| `cancellation_after_staging_started_leaves_no_staging_file` | a cancelled attempt publishes nothing and removes the staging it had started |
| `cancellation_while_the_staging_write_is_pending_leaves_no_orphan` | the single blocking thread is proven busy (it signals), the staging job is proven submitted (a hook fires after `spawn_blocking`) and only then is the task aborted; after the write runs, no `.part` orphan remains |
| `staging_never_truncates_a_leftover_file_with_a_reused_name` | with a staging-sequence source local to the test, eight leftovers seeded at exactly the names the attempt will try are all tried, skipped and left byte-identical (the ninth name is used) |
| `a_failed_commit_rename_leaves_neither_an_entry_nor_a_staging_file` | the commit rename fails (a directory occupies the destination): nothing is published and the staging file is removed |
| `a_cache_hit_converges_a_cache_left_over_budget_by_a_burst` | a burst inside the residency window leaves the root over budget; once the window ends, a cache hit alone evicts down to budget |
| `residency_expiry_converges_a_cache_left_over_budget` | with no hit and no download, the deferred residency-expiry pass brings the root within budget |
| `releasing_the_last_pin_converges_a_cache_held_over_budget` | a root held over budget by a pin converges when the last clone of the pin is dropped |
| `a_consumer_lease_keeps_an_aged_entry_until_released` | a leased aged entry survives the pass; after release it is evicted; a gone file yields no lease |
| `an_unreleased_lease_expires_after_its_age_cap` | a lease whose release never arrives is denied protection at `MEDIA_CACHE_LEASE_MAX_AGE`; expiry only makes the file **eligible** for eviction (the expiry sweep drops the lease and records a `lease_expired` diagnostic, then a pass removes the file) |
| `an_expired_lease_converges_a_cache_without_another_hit_or_download` | an over-budget root protected only by a lease converges at the age cap without a hit or download, drops the lease, and records the `lease_expired` diagnostic |
| `the_pass_reports_when_the_residency_window_next_frees_an_entry` | the pass reports the time left on the youngest-protected entry |
| `reports_byte_budget_evidence` | the measurement below |

`timeline::media` adds the consumer-pin tests:
`an_aged_cache_hit_is_not_evicted_while_its_consumer_holds_it` (an entry aged past
the residency window is handed out as a real `download_media_for` cache hit; a
pass under budget pressure leaves it intact, and after the handoff is dropped the
same pass evicts it — failed before the fix) and
`the_actor_releases_a_consumer_pin_when_its_event_is_no_longer_resident`, and
`reply_quote_pins_are_released_with_the_rows_that_quote_them` (a quote preview's
pin is kept while a resident row quotes the event and released when the last
quoting row leaves; the released preview is then evictable).

Measured on this worker (`cargo test … -- --nocapture`), 256 sparse entries of
`4 MiB` across 16 room directories, budget `128 MiB`:

```
media_cache_evidence peak_bytes=1073741824
media_cache_evidence post_eviction_bytes=134217728
media_cache_evidence entries=256
media_cache_evidence entries_evicted=224
media_cache_evidence bytes_evicted=939524096
media_cache_evidence eviction_micros=1609
```

Reading: peak footprint `1024 MiB` → post-pass `128 MiB` (`-93.75%`), 256 entries
scanned in `1.61 ms` (metadata only, `~6.3 µs` per entry). The sparse files mean
this measures the eviction pass, not the disk write latency of a real download.

Other tests run for this change:

- `cargo test -p koushi-core --lib timeline::media` — 38 tests, including
  `timeline_media_download_does_not_duplicate_bytes_into_sdk_media_store`
  (`#2505` Rank 1 guard) and `a_cached_video_original_is_not_reused_as_a_quote_thumbnail`.
- `cargo test -p koushi-core --lib account::profile` — 32 tests, including
  `avatar_download_survives_restart_and_offline_via_keyed_sdk_media_store`
  (normal source: fetched once, then served from the store),
  `an_oversized_avatar_source_is_stored_bounded_and_still_renders_offline` (a
  `1.4 MiB` BMP source: the store row is re-read and asserted to be within the
  `1 MiB` cap, then a restarted session with `expect(1)` on the media mock renders
  the avatar with no second network request — verified to fail when the
  replacement is skipped), and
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
6. **A `source_ref` held after its event left the timeline.** A handed-out
   entry is pinned while its event is resident in the timeline actor (and a
   direct attachment while its `FetchedAttachment` lives), so a cache hit — even
   an aged one — is not evicted before the row or its inline player opens it.
   The desktop `Save` holds its own lease from before the dialog until the copy
   is done, and the media viewer holds one while it shows the file. The
   end-to-end macOS playback/Save path under eviction pressure is unverified
   here (needs a Mac). An
   open file survives unlink on macOS/Linux; on Windows the removal fails while
   the file is open. A later request is a cache miss and re-downloads. The
   end-to-end read under budget pressure on macOS or Windows is unverified here.
