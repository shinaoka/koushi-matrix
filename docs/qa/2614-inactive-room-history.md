# Inactive room history budget (#2614, Phase A) — verification record

- **Issue:** [#2614](https://github.com/shinaoka/koushi-matrix/issues/2614).
  The desktop control is #2615 (Phase B).
- **Contract:** [overview — Inactive room history budget](../architecture/overview.md#inactive-room-history-budget-2614);
  SDK patch rationale in
  [SDK feedback](../upstream/matrix-rust-sdk-feedback.md#2026-12-21-2614-unloading-room-history-the-embedder-does-not-retain).
- **Produced on:** Linux `x86_64`, Ubuntu 24.04, 8 CPUs, 64 GiB RAM, `dev`
  (unoptimised) test profile. No macOS host; no macOS claim is made.
- **Data:** synthetic only — `example.invalid` identifiers, generated message
  bodies, disposable temporary stores and a mock or disposable local
  homeserver. Nothing below contains identifiers, bodies, tokens or paths.

## Typed setting handed to Phase B

`SettingsValues.room_history.inactive_room_capacity` (`RoomHistorySettings`,
app scope, `koushi-state`):

| Property | Value |
| --- | --- |
| Default, and migration of a missing field or section | `20` |
| Supported range, enforced in Rust (`canonicalized`) | `0..=200`; a larger patch or stored value is clamped to `200` |
| Malformed stored value (string, negative, `null`) | migrates to `20`; never fails the settings file |
| `0` | no inactive room history in memory; the displayed room keeps its working set |
| Scope | app; an account-scoped patch never changes it |
| Reduction | evicts the least recently visited inactive rooms at once |
| Increase | loads nothing; evicted rooms stay evicted until opened |
| Persistence | `settings.json` app values; the budget itself is never persisted (restart starts empty) |
| Independence | separate from `webview.clear_memory_cache_hourly` |

Proof: `koushi-state` test
`inactive_room_history_capacity_defaults_migrates_and_clamps`.

## Acceptance map

| Acceptance item | Evidence | Status |
| --- | --- | --- |
| Failing headless repro, 100+ never-opened rooms, zero payload after settlement | `search_crawler::tests::inactive_room_history::never_opened_rooms_retain_no_history_payload_after_sync_settles` (120 rooms, encrypted SQLite stores). Without the account binding (pre-fix behaviour) it fails with `rooms=120 events=360 zero_subscriber_rooms_with_events=120`; with it, `events=0`, `unloaded_rooms=120`. The test keeps the pre-fix shape as its baseline assertion. | proven (mock homeserver) |
| … repeated with fresh traffic, background indexing and a store gap; persistence and unread correctness | same test: fresh traffic for all 120 rooms (unread `+2` each, fresh event found in the store, still `events=0`), a limited sync that persists a gap, and a network crawl page that is indexed and then unloaded | proven (mock homeserver) |
| Capacity 2: open A, B, A, C, move to D → A and C reusable; B not re-admitted by background traffic | `timeline::room_history_budget::tests::capacity_two_keeps_the_two_most_recently_departed_rooms` (budget); background traffic has no admission API, and the SDK test `test_retained_rooms_keep_their_tail_and_release_unloads` shows a released room is unloaded on its next sync | proven (unit) |
| 0, 1, default 20, more than 20, lowering and raising, multiple accounts with overlapping room IDs | `capacity_zero_…`, `capacity_one_…`, `default_capacity_is_twenty_and_more_visits_stay_bounded` (3 cycles of 45 visits), `lowering_evicts_now_and_raising_never_restores`, `accounts_share_one_budget_without_mixing_overlapping_room_ids`, `leaving_a_room_forgets_it` | proven (unit) |
| Fully local window reopens after eviction and after restart with history requests blocked | `evicted_room_restores_its_local_window_after_restart_without_history_requests`: capacity 0, eviction to `events=0`, offline reopen returns the six stored events in order; a new client on the same encrypted stores restores the same window; no `/messages` request reaches the mock server | proven (mock homeserver) |
| Genuine gaps still paginate | crawl page in the repro test goes through `/messages` across the persisted gap; existing SDK pagination suites pass unchanged | proven (mock homeserver) |
| Edits, redactions, decryption, receipts, cancellation, rapid switching, leave and logout; bounded temporary pins | Mechanism: every write path (sync, pagination, subscribe, redecryption, redaction) rehydrates first, and nothing unloads while a subscriber or pagination exists. Existing koushi-core (2599) and matrix-sdk (804) suites pass with the policy wired in. Leave/logout forget the budget entries (unit). **No dedicated end-to-end test of edits/redactions/decryption on an unloaded room, of A→B→A races against an in-flight unload, or of a stale completion after a newer selection.** | partially verified |
| Disposable local homeserver QA via the headless Core lane | see *Headless Core lane* below | see below |
| Before/after with many unvisited rooms, > 20 visits, revisits, deep history, idle sync | see *Measurements* | measured (mock homeserver) |

## Measurements

Harness: `search_crawler::tests::inactive_room_history::inactive_room_history_before_after_measurement`
(`#[ignore]`, run once per mode in its own process with
`KOUSHI_2614_POLICY=off|on cargo test -p koushi-core --lib -- --ignored --nocapture inactive_room_history_before_after`).

Workload, identical in both modes: 200 joined rooms on encrypted SQLite stores,
60 events each delivered by sync in four rounds (the first limited with a gap),
three cycles of 30 distinct room opens followed by 8 revisits of recently left
rooms, an idle sync round of one event per room after each cycle, capacity 20.
"Off" is today's behaviour (the account is never bound, so the SDK policy is
disabled); "on" binds the account as the timeline manager does.

| Metric (one run per mode) | Off (baseline) | On |
| --- | ---: | ---: |
| Rooms with a resident room-timeline cache | 200 | 200 (179 are empty unloaded sentinels) |
| Resident room-timeline events | 12,600 | 1,323 |
| Rooms not retained that still hold events | 200 | 0 |
| Retained rooms (20 inactive + displayed) | — | 21 |
| Unloads / rehydrations from the store | 0 / 0 | 806 / 627 |
| Budget admissions / hits / misses / evictions | 114 / 24 / 90 / 69 | 114 / 24 / 90 / 69 |
| `/messages` history requests | 0 | 0 |
| Process RSS at start → end | 77.8 MB → 290.7 MB | 77.3 MB → 296.2 MB |
| Time to initial items, warm revisit (n=16), p50 / p95 | 23.3 ms / 27.3 ms | 27.7 ms / 62.7 ms |
| Time to initial items, evicted revisit (n=60), p50 / p95 | 20.9 ms / 27.6 ms | 32.4 ms / 44.2 ms |

What these numbers show and do not show:

- **Resident events** are the payload owner's own count (items in resident
  linked chunks). They are bounded: after repeated cycles only the 21 retained
  rooms hold events (`63` each, one chunk), whatever the number of joined rooms.
  They are a lower bound on payload, not bytes.
- **Process RSS is not evidence of savings here and does not show any.** It is
  whole-process resident memory of a test process that also runs the mock
  homeserver (with its request log), SQLite page caches and the allocator, and
  glibc does not return freed memory to the system promptly. The ~12k events
  released are within the run-to-run noise of this number. No heap profiler
  or allocator counter was available; a native live-heap comparison (the
  issue's macOS baseline) was **not** reproduced.
- **Latency** is `RoomEventCache::subscribe` (initial items) in a debug build on
  a shared host, one run. "Warm" in the off mode means the room still held its
  last chunk as every room does today; in the on mode an evicted revisit pays one
  store read of the last chunk and its metadata (p50 +11.5 ms here). The warm
  p95 in the on mode (62.7 ms over 16 samples) is a single-run outlier that this
  record does not explain; treat both latency rows as indicative only.
- Residual memory outside this owner: thread, pinned-event and event-focused
  caches; the SDK pending-redaction side table; room-list and state stores;
  search index readers; timeline actors and projections (already retired by the
  cold-room path); diagnostic rings and event queues.

## Headless Core lane

Existing registered scenarios were run against a disposable local Tuwunel
(`tuwunel 2.0.0`, `--server=tuwunel --core`, `dev` profile) with the policy
wired in. They exercise the real Core runtime (`RoomCommand::SelectRoom`,
cold-room retirement, restart on the same encrypted stores) end to end; they
do **not** assert the new residency counters.

| Scenario | Workload | Result |
| --- | --- | --- |
| `scroll_back_cached_history` | 300 encrypted messages, restart on the same stores, walk back to the start one renderer page at a time | `scroll_back_seeded`, `scroll_back_restored`, `scroll_back_reached_start`, `scroll_back_store_served`, `scroll_back_no_runaway`, `scroll_back_cached_history` all `ok` |
| `timeline_stress` | `KOUSHI_QA_STRESS_SPACES=10`, `ROOMS_PER_SPACE=10`, `MESSAGES_PER_ROOM=5` (100 rooms), plus the scenario's edit/redaction/second-account checks | `timeline_stress`, `stress_no_blank`, `stress_space_scope`, `restore_cleanup` and every sub-token `ok`; stage total 330 s |

Missing samples, stated explicitly: no registered scenario samples the
retention counters, queue depth or heap at checkpoints against a real
homeserver, and the `--server=synapse` lane was not run. The room-count proof
above uses the SDK's real encrypted stores with a mock homeserver.
