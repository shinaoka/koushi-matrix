# SDK fork delta: inventory (#2903)

Measured on 2027-01-02. Nothing here is posted upstream.

**This is an inventory. No SDK code is removed and the pin does not move.** The
removals below are prepared and tested on a fork branch, called the *candidate*
here. They wait until #2898 and #2904 are merged and the owner agrees, and need
a new check against the pin of that day.

| Name | Revision |
| --- | --- |
| Upstream `main` | `760b18645c2f97d95d2c878ecf7e2cdea8ce04bc` |
| Current pin | `f34a33d29ef7bfc734d1622bd5874335b5ad40a0` |
| Candidate, not pinned | `31d8afe757618c9888579c8044419ce13fee643e` (fork branch `sdk/2903-reduce-fork-delta`) |
| Merge bases | `055c87000efdc164df188bed3395ac65df9819f9` (0.20.1) and `0063d318286423a61cad28ac7839bb617a0e8006` |

Pin and candidate have the same merge bases: the candidate contains **no upstream
sync**, so no difference below is due to one. The sync (181 upstream commits) is #1677.

## Reproduce

```bash
git -C vendor/matrix-rust-sdk fetch https://github.com/matrix-org/matrix-rust-sdk.git main
git -C vendor/matrix-rust-sdk fetch origin sdk/2903-reduce-fork-delta
node scripts/sdk-fork-delta.mjs --pin f34a33d29 --candidate 31d8afe75 \
  --upstream 760b18645 --paths --public-api /tmp/sdk-public-api
```

The counts take seconds.
`--public-api` needs `cargo public-api` and a nightly toolchain, and documents
seven crates at four revisions.

## The fork delta is smaller than the merge-base diff says

The fork and upstream have two merge bases: fork merge `1efb8b8b4` took in
upstream `main` at `0063d3182`, and a later merge took in the 0.20.1 release
branch. `git merge-base` prints only the second, so the diff in the issue also
counts upstream commits that came in through the first. The recursive merge of
both bases (tree `7adba52b89d04ab488801eecfcbc92fdf3b8a23d`, what `git merge`
itself uses) leaves only what the fork changed. The two bases merge without a
conflict: the tree has the 56 paths the release changed and the 103 that `main`
changed since their common ancestor `bc1c5da3f`.

| Base | Pin | Paths | Lines | Same as upstream | Fork only | Changed by both |
| --- | --- | --- | --- | --- | --- | --- |
| Single | current | 278 | +43,235 −2,837 | 47 | 147 | 84 |
| Single | candidate | 272 | +43,034 −2,827 | 47 | 140 | 85 |
| Recursive | current | 191 | +40,313 −2,159 | 0 | 136 | 55 |
| Recursive | candidate | 185 | +40,112 −2,149 | 0 | 129 | 56 |

87 of the 278 paths are unmodified upstream content. That includes all 47 paths
that are byte-identical at both tips. A `git merge` resolves them without help:
exclude them from any manual port. Use the recursive rows from here on.

| Recursive base | Current pin | Candidate |
| --- | --- | --- |
| Shipped code | +19,740 −1,963 | +19,585 −1,942 |
| Inline tests | +8,807 −82 | +8,760 −82 |
| Test files | +11,677 −96 | +11,713 −107 |
| CI, lock file, changelog, examples | +95 −24 | +60 −24 |
| Public API items upstream does not have | 783 | 763 |

API items are `cargo public-api` lines. The script takes the features of each
SDK crate from `cargo tree` on this workspace, so they are the ones a normal
Koushi build enables:

| Crate | Features |
| --- | --- |
| `matrix-sdk` | `automatic-room-key-forwarding`, `bundled-sqlite`, `e2e-encryption`, `experimental-search`, `experimental-send-custom-to-device`, `matrix-sdk-search`, `sqlite` |
| `matrix-sdk-base` | `automatic-room-key-forwarding`, `default`, `e2e-encryption`, `experimental-send-custom-to-device` |
| `matrix-sdk-crypto` | `automatic-room-key-forwarding`, `default`, `experimental-send-custom-to-device` |
| `matrix-sdk-sqlite` | `bundled`, `crypto-store`, `event-cache-store`, `media-store`, `state-store` |
| `matrix-sdk-common`, `matrix-sdk-search`, `matrix-sdk-ui` | none |

`cargo public-api` does not list `#[doc(hidden)]` items, so `sliding_sync_for_testing` is not
in the count.

## Removal candidates

Done on the candidate branch only. The current pin still has all of them.

| What | Evidence | Shipped code? |
| --- | --- | --- |
| 8 changelog fragments | Upstream release commit `bc1c5da3f` folded them into the changelogs and deleted them. Fork merge `daeb92176` kept copies that differ in whitespace only. | no |
| `RoomListService::sliding_sync_for_testing` | Its only callers were two session-expiry integration tests. They are now crate tests in `room_list_service/session_expiry_tests.rs`, with the same assertions and the existing `#[cfg(test)]` accessor. The other room-list integration tests stay. | yes |
| `SearchIndexStoreKind::{UnencryptedDirectoryWithConfig, InMemoryWithConfig}` | No caller but one test, which now uses `encrypted_directory_ngram`, the kind Koushi uses. | yes |
| Serde code of `SearchIndexConfig`; public `SearchTokenizer` and `NgramConfig` | The configuration is never serialized, and is only built with `SearchIndexConfig::ngram`. `serde` is no longer a dependency of `matrix-sdk-search`. | yes |
| `EncryptedMmapDirectory::{open, change_passphrase}` | No caller. The reopen and wrong-passphrase tests now use `open_or_create`, the production path. The on-disk format did not change. | yes |
| `reset_incoming_verification_request_protection_counters` | No caller. | no (test support) |
| `SearchIndexingPolicy::{is_block_all, mark_blocked_work, record_skipped_live_batch}` | Only called inside the crate: now `pub(crate)`. | visibility |
| `EventCache::unload_unretained_room_histories` | Only called by tests: now behind the `testing` feature. | visibility |
| Comment wrapping and equivalent rewrites | Restored to upstream's text, which removes merge conflicts. | no change |

No candidate has upstream code as its replacement: each is unused, or used by
tests only.

## Compared with upstream, nothing to remove

**Remote echo ordering** (`7bc39924d..9d1a09c79`). The fork has no change of its
own to this code, so there is nothing to retire. The pin lacks the improvement.
Upstream's four tests, replayed with only their helper names adapted:

| Test | Upstream | Pin |
| --- | --- | --- |
| `test_sync_of_sent_events_keeps_them_in_place` | ok | fails: 2 diffs instead of 1 |
| `test_sync_inserts_new_events_before_unsynced_sent_events` | ok | fails: `$d` is before `$l` |
| `test_gappy_sync_ignores_unsynced_sent_events_before_the_gap` | ok | fails: `$b` is before `$v` |
| `test_reload_forgets_unsynced_sent_events` | ok | ok |

These were run on the current pin; the candidate does not change this code. The
sync (#1677) must bring these commits with their tests. The fork's changes in
`caches/room/state.rs` will conflict.

**Search directory names** (`a31fe0aea`, `e4e293f52`). Not a replacement for
fork code: the pin names an index directory after the raw room ID, which is not
a valid file name on Windows when it contains `:`. Upstream percent-encodes it
there and keeps the raw ID elsewhere, so by reading the code:

| | Existing store | Fresh store |
| --- | --- | --- |
| Unix | name unchanged, index still found | name unchanged |
| Windows | an ID without `:` keeps its name; for one with `:` Windows refuses the raw name, so there is no old index to find | valid name |

Upstream's two naming tests pass on Linux. **No Windows run was made.** At the
sync, check on Windows that `SearchIndex::clear` removes the encoded
directories: it selects them by parsing the directory name as a room ID.

**Encrypted index key.** Upstream derives the key with HKDF, has no key file,
and deletes and recreates an index it cannot open. The fork keeps PBKDF2 with
`seshat-index.key` and refuses a wrong passphrase without deleting. Adopting
upstream's format makes every existing index unreadable, so it needs a decision
about re-indexing and was not done here.

## Retained groups

Every remaining fork-only API was matched by name against `crates/`, `apps/` and
the GPUI client. Apart from return types of used functions, one item has no user
outside its crate: `RoomEventCache::find_event_local_window`. The event-focused
cache uses it internally, and four integration tests call it directly.

Line counts are shipped / tests of the candidate; the script prints both. A file is counted in one
group, so files such as `event_cache/caches/room/state.rs` hold code of several.

| Group | Lines added | Why it is needed, and its consumer | Guarding tests | Retire when |
| --- | --- | --- | --- | --- |
| Event cache | 5,908 / 5,747 | Bounded memory for long rooms, stored redactions for thread copies, focused windows. `timeline/history_cap.rs`, `timeline/room_history_budget.rs`, `search_crawler.rs` in `koushi-core`; `retention.rs` in `koushi-sdk`. | `history_trim_tests`, `history_residency_tests`, `event_cache::event_focused` | Upstream unloads history of a subscribed room, and replays redactions into thread caches. |
| Gap inspection and repair | 1,010 / 107 | Finds and fills a persisted gap next to visible messages. `koushi-sdk/src/timeline.rs`, `koushi-core/src/timeline/gap_repair.rs`. | gap tests in `event_cache/mod.rs`, `targeted_gap_repair_projection_survives_the_ui_timeline_item` | Upstream exposes stored gaps and can paginate from a chosen one. |
| Live tail | 336 / 50 | Refreshes the newest messages of a room without waiting for sync. `koushi-sdk/src/timeline.rs`. | `event_cache` live-tail integration tests | Upstream offers an authoritative refresh of a room's newest events. |
| Unread counts and receipts | 1,453 / 1,786 | Correct counts across unloaded history, threads and unthreaded receipts (#1696, #1714, #2724, #2901). `timeline/receipt_index.rs`, `timeline/receipt_endpoints.rs`. | `unread_index_tests`, `threads::unthreaded_receipts`, `event_cache::read_receipts` | Those tests pass on upstream without the fork code. |
| Room-list subscriptions and sync readiness | 1,248 / 2,216 | Tells which subscriptions a response has applied, and when the list is complete. `koushi-core/src/sync.rs`, `room/list_observer.rs`, `timeline/residency.rs`. | `room_list_service` integration and `session_expiry_tests`, `required_state_repair` | Upstream reports per-response subscription state and range completeness. |
| Search configuration and index | 2,208 / 1,812 | CJK substring search, resumable literal search, merges, deferred batches. `koushi-sdk/src/search.rs`, `koushi-sdk/src/search/index_write.rs`. | `test_ngram_search_matches_japanese_substring`, `root_refresh_tests`, `range_tests` | Upstream accepts a tokenizer configuration and a paged literal query. The key format is a separate decision, see above. |
| Diagnostics | 311 / 149 | Content-free reasons for member reloads and key rotation. `koushi-sdk/src/e2ee.rs`, `timeline/item_projection.rs`. | `member_reload_diagnostic_tests`, `initial_share_diagnostics`, `room_key_receive_diagnostics` | Koushi's diagnostic report stops using the field. Remove field by field. |
| Crypto | 6,251 / 7,359 | Verification delivery, key requests and their diagnostics, history key bundles, backup admission. `koushi-sdk/src/e2ee.rs`, `koushi-core/src/room/history_keys.rs`, `koushi-core/src/account/`. | `interactive_verification`, `in_room_verification*`, `history_recovery_tests`, `pending_work_index_tests` | Each fix on its own, when upstream passes its test. |
| Timeline and threads | 454 / 1,135 | Thread relation aggregates, aggregation fixes. `threads_list.rs`, `timeline/thread_projection.rs`. | `thread_list_service` tests | Upstream's thread list resolves edits and redactions of the latest reply. |
| Client, room and send queue | 397 / 74 | Sends that require a backed-up session; search policy on the client. `timeline/direct_message.rs`, `client_session.rs`. | send queue and backup integration tests | Upstream can hold a send until its session is backed up. |
| Call sites and fork CI | 9 / 38 | Follow from the changes above. | compile | With the API they call. |

The crypto group was only inventoried. The candidate changes nothing there but
the unused counter reset, and keeps all its tests. Existing-data diagnostics stay in
#2900. The index of the fork's SDK bug fixes is #2853.

## Two stale unread assertions

Fork commit `88d53d8a0` (#1714) keeps unread events in the counts when a limited
sync unloads them. Two tests still expect the old behaviour and fail on the
current pin `f34a33d29`. The candidate corrects them. Both pass on the pin with their old values if that commit's line is
removed, which shows the cause.

- `test_gappy_sync_keeps_then_next_sync_resets_unread_count`: expected 1,
  observed 3. Three messages are unread and none was read, so 3 is right;
  upstream's own comment calls the 1 "incorrect". The candidate's test expects 3
  and is called `test_gappy_sync_then_next_sync_keep_unread_count`.
- `test_a_target_enters_and_leaves_memory` (not in the issue): it takes the
  carried-over message for a new one when its chunk is loaded again. The
  candidate states the expected counts.

## Checks

Debug builds on Linux, same feature set for the three revisions. Passed / failed:

| Suite | Upstream | Current pin | Candidate |
| --- | --- | --- | --- |
| `matrix-sdk` lib | 775 / 0 | 875 / 1 | 876 / 0 |
| `matrix-sdk` integration | 477 / 0 | 525 / 1 | 526 / 0 |
| `matrix-sdk-ui` lib | 367 / 0 | 404 / 0 | 406 / 0 |
| `matrix-sdk-ui` integration | 234 / 0 | 243 / 0 | 241 / 0 |
| `matrix-sdk-crypto` lib | 487 / 0 | 591 / 0 | 591 / 0 |
| `matrix-sdk-sqlite` lib | 319 / 0 | 329 / 0 | 329 / 0 |
| `matrix-sdk-base` lib | 313 / 0 | 319 / 0 | 319 / 0 |
| `matrix-sdk-common` lib and integration | 162 / 0 | 170 / 0 | 170 / 0 |
| `matrix-sdk-search` lib | 27 / 0 | 63 / 0 | 59 / 0 |

- The candidate has four search tests fewer: three serde tests and one passphrase-change test
  of removed code. Two UI tests moved from integration to lib.
- In one of the two candidate runs `sync_service::test_sync_service_state`
  failed. It compares request counts of two loops under load. It then passed
  50 of 50 runs on each revision.
- The 31 thread integration tests pass on both, including
  `test_receipt_only_updates_preserve_thread_gaps` (#2901).
- `cargo clippy --all-targets` on these crates, candidate: no warning.
- `koushi-sdk`, `koushi-core` and `koushi-core-testkit` built against the
  candidate: 3,899 passed, none failed. Product CI was not evaluated with it.
- Not run: Windows, and the WebAssembly/IndexedDB and FFI builds of the SDK.

## Next

1. The removals above, after #2898 and #2904 and with the owner's agreement.
2. The upstream sync, with the remote-echo and directory-name commits (#1677).
3. The encrypted index key format, which needs a re-indexing decision.
4. `find_event_local_window` could become private if its four integration tests
   move into the crate.
5. Fork `main` (`dbbbdf722`) does not contain the pinned commits. The pin is
   reachable only through fork branches (`codex/receipt-only-gap`, and the
   candidate built on it), so those must not be deleted. Whether to merge them
   into `main` is the owner's decision.
