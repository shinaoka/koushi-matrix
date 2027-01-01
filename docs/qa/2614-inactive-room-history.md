# Inactive room history budget (#2614, Phase A) — verification record

- **Issue:** [#2614](https://github.com/shinaoka/koushi-matrix/issues/2614).
  The desktop control is #2615 (Phase B).
- **Contract:** [overview — Inactive room history budget](../architecture/overview.md#inactive-room-history-budget-2614);
  SDK patch rationale in
  [SDK feedback](../upstream/matrix-rust-sdk-feedback.md#2026-12-21-2614-unloading-room-history-the-embedder-does-not-retain).
- **Produced on:** Linux `x86_64`, Ubuntu 24.04, 8 CPUs available to the worker (24-thread host), 61 GiB RAM, `dev`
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
| Failing headless repro, 100+ never-opened rooms, zero payload after settlement | (1) Real Core runtime on Tuwunel: `inactive_room_history` checkpoint `never_opened` (100 rooms synced by Simplified Sliding Sync, `attach_without_events()` command/snapshot connections, drained event connection). With the policy disabled locally it fails: `unretained_idle_rooms_with_events=100 unretained_events=112 unloaded_rooms=0`; with it, `unloaded_rooms=100`, idle payload `0` (the only events are the 12 of the room Core displays on its own at startup, which has a subscriber and is never admitted). (2) `search_crawler::tests::inactive_room_history::never_opened_rooms_retain_no_history_payload_after_sync_settles` (120 rooms, encrypted SQLite stores, mock homeserver): pre-fix `rooms=120 events=360 zero_subscriber_rooms_with_events=120`, fixed `events=0`, `unloaded_rooms=120`. | proven (Tuwunel and mock homeserver) |
| … repeated with fresh traffic, background indexing and a store gap; persistence and unread correctness | Tuwunel: two awaited rounds of fresh peer traffic to all 100 rooms raise every unread count by exactly one per round with idle payload `0` after each; the persisted fresh messages are what the restore checkpoints read back. This checkpoint found that an unloaded room could lose unread counts (3 became 2), fixed in the SDK (`test_unread_counts_survive_unloading_without_a_resident_receipt`, fails 3≠4 without the fix). Mock homeserver: the same test as above adds a limited sync that persists a gap and a network crawl page that is indexed and then unloaded | proven (Tuwunel and mock homeserver) |
| Capacity 2: open A, B, A, C, move to D → A and C reusable; B not re-admitted by background traffic | Tuwunel `lru` checkpoint: `RoomCommand::SelectRoom` A, B, A, C, D retains exactly C, A (`retained_rooms=3` with D displayed); a peer message to B raises its unread count and leaves the retained set and payload unchanged; capacity 0 then keeps only the displayed room (`retained_rooms=1`). Unit: `timeline::room_history_budget::tests::capacity_two_keeps_the_two_most_recently_departed_rooms` | proven (Tuwunel and unit) |
| 0, 1, default 20, more than 20, lowering and raising, multiple accounts with overlapping room IDs | `capacity_zero_…`, `capacity_one_…`, `default_capacity_is_twenty_and_more_visits_stay_bounded` (3 cycles of 45 visits), `lowering_evicts_now_and_raising_never_restores`, `accounts_share_one_budget_without_mixing_overlapping_room_ids`, `leaving_a_room_forgets_it` | proven (unit) |
| Fully local window reopens after eviction and after restart with history requests blocked | Tuwunel `local_restore`: an evicted room evicted a second time reopens with its synced messages in order and `0` forwarded `/messages` requests (the first reopen resolved a genuine gap left by the room list's one-event first sync: `1` request, reported). `restart_offline`: new runtime on the same encrypted stores, sliding-sync responses withheld and every proxy connection refused; the restored caches hold no idle payload (this found that caches created at restart kept their tail, 99 rooms/307 events, fixed in the SDK by `test_room_caches_created_after_a_restart_start_unloaded`), and an evicted room reopens from the store alone. Mock homeserver: `evicted_room_restores_its_local_window_after_restart_without_history_requests` | proven (Tuwunel and mock homeserver) |
| Genuine gaps still paginate | crawl page in the repro test goes through `/messages` across the persisted gap; existing SDK pagination suites pass unchanged | proven (mock homeserver) |
| A multi-page network crawl of an unretained room completes (review blocker) | `search_crawler::tests::inactive_room_history::network_crawl_drains_every_page_of_an_unretained_room_with_the_policy_on`: three `/messages` pages with a sync update for the crawled room between pages; requires `from=prev-0, p2, p3` in order, completion, every page indexed and nothing resident or pinned afterwards. Since #2724 the crawl holds no pin: it resolves each gap where it is stored, so an unload between pages loses no position. SDK: `stored_gap_tests`; `test_a_pinned_room_survives_sync_updates_and_the_last_unpin_unloads` for the pins that remain | proven (mock homeserver) |
| Admission wiring in the timeline manager | `timeline::navigation::tests::room_history_budget_admits_only_user_selections_and_follows_manager_lifecycle`: an internal-cause selection (startup restore, account switch) never admits nor displaces the user's foreground; user selections admit; no displayed room makes the foreground inactive; leaving forgets; manager teardown forgets the account. `a_replaced_binding_teardown_leaves_the_successor_entries`: a replaced session's late teardown keeps its successor's entries | proven (unit) |
| Room-list preview of an unloaded room whose latest event is an edit | `room_projection::tests::remote_replacement_latest_resolves_on_an_unloaded_room` (fails with the in-memory-only lookups: no preview) | proven (mock homeserver) |
| Edits, redactions, decryption, receipts, cancellation, rapid switching, leave and logout; bounded temporary pins | Mechanism: every write path (sync, pagination, subscribe, redecryption, redaction) rehydrates first, and nothing unloads while a subscriber or pagination exists. Existing koushi-core (2602) and matrix-sdk (808, including the unread-count and restart residency tests) suites pass with the policy wired in. Leave/logout forget the budget entries (unit). **No dedicated end-to-end test of edits/redactions/decryption on an unloaded room, of A→B→A races against an in-flight unload, or of a stale completion after a newer selection.** | partially verified |
| Disposable local homeserver QA via the headless Core lane | new registered scenario `inactive_room_history` (see *Headless Core lane*) plus the existing `scroll_back_cached_history` and `timeline_stress` runs | proven on Tuwunel; Synapse not run |
| Before/after with many unvisited rooms, > 20 visits, revisits, deep history, idle sync | see *Measurements* | measured (mock homeserver) |

The remaining end-to-end cases are tracked here in the acceptance map. The
unloaded-room mutation cases need a fixture that can redact, edit, or decrypt
while the payload is verifiably unloaded; the rapid-switch and stale-completion
cases need deterministic control of the unload and selection completion order.
Phase A relies on the existing SDK mutation and manager lifecycle coverage for
these paths, not on timing-based end-to-end checks.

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

Re-run after the two SDK fixes from the Tuwunel lane (fork `009059030`), two
runs per mode, each in its own process, alternating order, on a shared Linux
host (load average about 1), `dev` build:

| Metric | Off (baseline), runs 1 / 2 | On, runs 1 / 2 |
| --- | ---: | ---: |
| Rooms with a resident room-timeline cache | 200 / 200 | 200 / 200 (179 are empty unloaded sentinels) |
| Resident room-timeline events | 12,600 / 12,600 | 1,323 / 1,323 |
| Rooms not retained that still hold events | 200 / 200 | 0 / 0 |
| Retained rooms (20 inactive + displayed) | — | 21 / 21 |
| Unloads / rehydrations from the store | 0 / 0 | 806 / 627 (both runs) |
| Budget admissions / hits / misses / evictions | 114 / 24 / 90 / 69 | 114 / 24 / 90 / 69 |
| `/messages` history requests | 0 | 0 |
| Process RSS at end (start ≈ 77.5 MB) | 255.3 / 270.9 MB | 338.5 / 307.2 MB |
| Time to initial items, warm revisit (n=16), p50 / p95 | 21.1 / 34.8 ms; 21.9 / 37.0 ms | 38.3 / 57.5 ms; 30.2 / 45.1 ms |
| Time to initial items, evicted revisit (n=60), p50 / p95 | 17.7 / 27.5 ms; 16.6 / 26.8 ms | 37.3 / 49.1 ms; 32.6 / 45.8 ms |

The first version of the policy (before the fixes, one run per mode) measured
RSS 290.7 MB (off) and 296.2 MB (on) at the end, and evicted-revisit p50
20.9 ms (off) and 32.4 ms (on).

What these numbers show and do not show:

- **Resident events** are the payload owner's own count (items in resident
  linked chunks). They are bounded: after repeated cycles only the 21 retained
  rooms hold events (`63` each, one chunk), whatever the number of joined rooms.
  They are a lower bound on payload, not bytes.
- **Process RSS is not evidence of savings here, and in this harness it is
  higher with the policy on** (by 36–83 MB at the end across the four runs of
  the fixed version; within noise in the first version's single runs). It is
  whole-process resident memory, and the on mode performs 806 unloads and 627
  store reloads that the off mode does not, each allocating and freeing a
  chunk plus the full chunk metadata; SQLite page caches and allocator
  retention can easily exceed the ~11k small synthetic events released. No
  heap profiler was available, so which owner holds the difference is
  **not established**. The issue's macOS live-heap baseline was not
  reproduced.
- The harness process also runs the mock homeserver (with its request log),
  and glibc does not return freed memory to the system promptly.
- **Latency** is `RoomEventCache::subscribe` (initial items) in a debug build on
  a shared host. With the policy on, both revisit kinds are consistently slower
  (evicted p50 about +15–20 ms; warm p50 about +8–17 ms). An evicted revisit
  pays a store read of the last chunk and the chunk metadata. Retained
  ("warm") rooms are not unloaded, so their extra latency is not explained by
  rehydration; a plausible but unverified cause is contention on the event
  cache's shared state lock, which every unload and rehydration of the other
  179 rooms takes.
  Treat the latency rows as indicative: two runs per mode on a shared host.
- Residual memory outside this owner: thread, pinned-event and event-focused
  caches; the SDK pending-redaction side table; room-list and state stores;
  search index readers; timeline actors and projections (already retired by the
  cold-room path); diagnostic rings and event queues.

### Release re-measurement (cost investigation)

`--release` test binary, one run at a time, host otherwise idle (load 2.0–2.7
on 8 CPUs, the harness's own threads), modes interleaved, 2 runs each.
`inert` = policy on but every room retained (capacity 200 plus an explicit
retain of all 200 rooms): no unload or rehydration ever runs. RSS in MB;
"trimmed" is RSS right after glibc `malloc_trim(0)` at the end.

| Mode | resident events | unloads / rehydrations | RSS end | RSS end trimmed | warm revisit p50 / p95 (ms) | evicted revisit p50 / p95 (ms) |
| --- | --- | --- | --- | --- | --- | --- |
| off (run 1 / 2) | 12,600 / 12,600 | 0 / 0 | 178.2 / 266.4 | 144.1 / 154.1 | 10.0 / 13.0, 10.0 / 10.2 | 10.0 / 13.0, 10.0 / 13.0 |
| on | 1,323 / 1,323 | 804 / 625 | 180.8 / 312.1 | 149.5 / 165.3 | 16.9 / 21.0, 15.0 / 17.1 | 17.8 / 25.7, 15.0 / 18.1 |
| inert | 12,600 / 12,600 | 0 / 0 | 187.0 / 180.4 | 146.4 / 147.1 | 12.0 / 19.7, 12.1 / 19.6 (n=76) | n/a |

- Untrimmed RSS is dominated by allocator retention: `malloc_trim` returns
  34–147 MB, and off varies 178–266 MB between identical runs. The earlier
  "+36–83 MB" debug numbers are within that noise.
- After trim the policy is still **not** a memory win in this harness: on is
  +5.4 / +11.2 MB over off, although it holds 11,277 fewer resident events.
  The freed event payload is small (the harness's events are short text) and
  the extra retained heap of the store-read path (625 rehydrations, chunk
  metadata loads, SQLite page caches of 500 KB per connection) is larger.
  Which owner holds it is not established without a heap profiler.
- Latency: in `off` an "evicted" revisit is the same work as a warm one. A
  retained (warm) room in `on` is +5–7 ms p50; `inert` (same bookkeeping, no
  unloads) is +2 ms. So most of the warm-reopen cost comes from unload and
  rehydration activity on other rooms (shared state lock / concurrent unload
  work), not from the warm room's own path; the evicted reopen adds its own
  store read on top.

## Headless Core lane

Disposable local Tuwunel (`tuwunel 2.0.0`, `--server=tuwunel --core`, `dev`
profile), synthetic users and rooms created by the runner.

### `inactive_room_history` (new, registered, nightly)

100 rooms created by a peer on plain SDK clients (unencrypted rooms; the
account under test still persists them in its encrypted SQLite store), 3 seed
messages each, joined by a second plain-SDK device of the account under test,
then the Core runtime logs in and syncs. Every line is counts only; queue
depth is read before the drain that follows each checkpoint.

| Checkpoint | Payload owner (event cache) | Budget | Actors / queues |
| --- | --- | --- | --- |
| `first_sync` | rooms 101, events 12, unloaded 100, idle unretained with events 0 | capacity 20, inactive 0, admissions 0 | room actors 1, ring 2/16384, drained reader unread 2 |
| `fresh_traffic_settled` (2 rounds) | events 14, unloaded 100, idle unretained 0 | admissions 0 | ring 0, unread 0 |
| `capacity_two` (A B A C D, peer message to B) | events 20, retained 3, unretained with events 0 | capacity 2, inactive 2, hits 1, misses 4, evictions 1 | room actors 1 |
| `capacity_zero` | events 14, retained 1, unretained with events 0 | capacity 0, inactive 0, evictions 3 | room actors 1 |
| `default_capacity_round_0` (25 distinct + 5 revisits) | events 63, retained 21, unretained with events 0 | capacity 20, inactive 20, admissions 35 | room actors 1 |
| `default_capacity_round_1` | events 63, retained 21, unretained with events 0 | inactive 20, admissions 65, hits 13, misses 52, evictions 31 | room actors 1 |
| `local_restore` | events 6, retained 2, unretained with events 0 | inactive 1 | room actors 0 |
| `restart_settled` (new runtime, sync withheld, network cut) | events 3, unloaded 100, idle unretained 0 | empty (inactive 0, no foreground) | room actors 1 |
| `restart_offline` | events 3, retained 1, unretained with events 0 | foreground set | room actors 0 |

Open-to-admission wall time (`SelectRoom` submitted → room displayed and
admitted, `dev` build, one run): cold n=48 p50 182 ms / p95 243 ms; warm
(still retained) n=12 p50 155 ms / p95 192 ms. Evicted reopen: first
`1` `/messages` request (genuine gap from the one-event first sync), second
`0`. The "events" column is the event cache's own resident count; the 12 or 3
events outside the budget belong to the room Core displays at startup, which
holds a live subscriber and is never admitted.

Baseline, same lane, policy disabled locally (not committed): the run fails at
`never_opened` with `unretained_idle_rooms_with_events=100
unretained_events=112 unloaded_rooms=0`.

Found by this lane and fixed in the fork (see SDK feedback): unread counts of
unloaded rooms could fall by the events of earlier chunks, and room caches
created at restart kept their persisted tail until their next sync update.

### Existing scenarios

Run with the first version of the policy and again after the two SDK fixes
above (fork `009059030`), both times green. They exercise the real Core
runtime (`RoomCommand::SelectRoom`, cold-room retirement, restart on the same
encrypted stores) end to end and do not assert the residency counters.

| Scenario | Workload | Result |
| --- | --- | --- |
| `scroll_back_cached_history` | 300 encrypted messages, restart on the same stores, walk back to the start one renderer page at a time | `scroll_back_seeded`, `scroll_back_restored`, `scroll_back_reached_start`, `scroll_back_store_served`, `scroll_back_no_runaway`, `scroll_back_cached_history` all `ok` |
| `timeline_stress` | `KOUSHI_QA_STRESS_SPACES=10`, `ROOMS_PER_SPACE=10`, `MESSAGES_PER_ROOM=5` (100 rooms), plus the scenario's edit/redaction/second-account checks | `timeline_stress`, `stress_no_blank`, `stress_space_scope`, `restore_cleanup` and every sub-token `ok`; stage total 330 s (first version), `timeline_stress` stage 285 s (fixed version) |

Missing samples, stated explicitly: the `--server=synapse` lane was not run
for any scenario; `inactive_room_history` does not sample process heap; its
peer rooms are unencrypted, so decryption of unloaded rooms is exercised only
by the SDK and koushi-core suites, not on this lane.
