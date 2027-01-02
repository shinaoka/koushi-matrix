# SDK fork delta: inventory and removals (#2903)

Measured on 2027-01-02. Nothing here is posted upstream.

The removals below are in the pin since this change. They were prepared on
`f34a33d29` (fork branch `sdk/2903-reduce-fork-delta`) and re-applied, without a
conflict and with unchanged patches, to the pin that #2898 and #2904 left. No
removal had to be dropped, and nothing those two added is touched.

| Name | Revision |
| --- | --- |
| Upstream `main` | `760b18645c2f97d95d2c878ecf7e2cdea8ce04bc` |
| Old pin | `cce4ab7fd5cd089f4c08bca4a676f2aa53255866` |
| New pin | `318128ce5b688fa1a1a6938485452b3f573c22d8` (fork branch `koushi/2903-remove-redundant`) |
| Merge bases | `055c87000efdc164df188bed3395ac65df9819f9` (0.20.1) and `0063d318286423a61cad28ac7839bb617a0e8006` |

Both pins have the same merge bases: the new one contains **no upstream sync**,
so no difference below is due to one. The sync (181 upstream commits) is #1677.

## Reproduce

```bash
git -C vendor/matrix-rust-sdk fetch https://github.com/matrix-org/matrix-rust-sdk.git main
git -C vendor/matrix-rust-sdk fetch origin koushi/2903-remove-redundant
node scripts/sdk-fork-delta.mjs --pin cce4ab7fd --candidate 318128ce5 \
  --upstream 760b18645 --paths --public-api /tmp/sdk-public-api
```

The script calls the old pin "current pin" and the new one "candidate". The
counts take seconds.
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
| Single | old | 282 | +45,177 −2,880 | 47 | 151 | 84 |
| Single | new | 276 | +44,982 −2,870 | 47 | 144 | 85 |
| Recursive | old | 195 | +42,255 −2,202 | 0 | 140 | 55 |
| Recursive | new | 189 | +42,060 −2,192 | 0 | 133 | 56 |

87 of the 282 paths are unmodified upstream content. That includes all 47 paths
that are byte-identical at both tips. A `git merge` resolves them without help:
exclude them from any manual port. Use the recursive rows from here on.

| Recursive base | Old pin | New pin |
| --- | --- | --- |
| Shipped code | +20,824 −2,006 | +20,669 −1,985 |
| Inline tests | +8,866 −82 | +8,825 −82 |
| Test files | +12,476 −96 | +12,512 −107 |
| CI, lock file, changelog, examples | +95 −24 | +60 −24 |
| Public API items upstream does not have | 847 | 827 |

Between the first inventory (`f34a33d29`: 191 paths, +19,740 −1,963 shipped, 783
API items) and the old pin, #2898 and #2904 added 4 paths and 1,084 shipped
lines. That growth is not part of the before/after comparison.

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

## Removed or narrowed

No item has a production caller in Koushi, in the GPUI client or in the SDK
outside its crate. This was searched again after #2898 and #2904.

| What | Evidence | Shipped code? |
| --- | --- | --- |
| 8 changelog fragments | Upstream release commit `bc1c5da3f` folded them into the changelogs and deleted them. Fork merge `daeb92176` kept copies that differ in whitespace only. | no |
| `RoomListService::sliding_sync_for_testing` | Its only callers were two session-expiry integration tests. They are now crate tests in `room_list_service/session_expiry_tests.rs`, with the same assertions and the existing `#[cfg(test)]` accessor. The other room-list integration tests stay. | yes |
| `SearchIndexStoreKind::{UnencryptedDirectoryWithConfig, InMemoryWithConfig}` | No caller but one test. It now takes the configuration from `encrypted_directory_ngram`, the constructor Koushi uses, and builds the index in memory with `RoomIndexBuilder`, because the on-disk directory name is not valid on Windows. | yes |
| Serde code of `SearchIndexConfig`; public `SearchTokenizer` and `NgramConfig` | The configuration is never serialized, and is only built with `SearchIndexConfig::ngram`. `serde` is no longer a dependency of `matrix-sdk-search`. | yes |
| `EncryptedMmapDirectory::{open, change_passphrase}` | No caller. The reopen and wrong-passphrase tests now use `open_or_create`, the production path. The on-disk format did not change. | yes |
| `reset_incoming_verification_request_protection_counters` | No caller. | no (test support) |
| `SearchIndexingPolicy::{is_block_all, mark_blocked_work, record_skipped_live_batch}` | Only called inside the crate: now `pub(crate)`. | visibility |
| `EventCache::unload_unretained_room_histories` | Only called by tests, here and in `koushi-core` (`search_crawler/tests/history_batching.rs`): now behind the `testing` feature, which those tests enable. | visibility |
| Comment wrapping and equivalent rewrites | Restored to upstream's text, which removes merge conflicts. | no change |

No removal has upstream code as its replacement: each item was unused, or used
by tests only.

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

These were run on `f34a33d29` and not repeated; the removals do not change this
code. The sync (#1677) must bring these commits with their tests. The fork's
changes in `caches/room/state.rs` will conflict.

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

Line counts are shipped / tests of the new pin; the script prints both. A file is counted in one
group, so files such as `event_cache/caches/room/state.rs` hold code of several,
and `stored_gap.rs` (275 / 524) counts as event cache although it is gap repair.

| Group | Lines added | Why it is needed, and its consumer | Guarding tests | Retire when |
| --- | --- | --- | --- | --- |
| Event cache | 6,881 / 6,580 | Bounded memory for long rooms, stored redactions for thread copies, focused windows. `timeline/history_cap.rs`, `timeline/room_history_budget.rs`, `search_crawler.rs` in `koushi-core`; `retention.rs` in `koushi-sdk`. | `history_trim_tests`, `history_residency_tests`, `event_cache::event_focused` | Upstream unloads history of a subscribed room, and replays redactions into thread caches. |
| Gap inspection and repair | 1,069 / 107 | Finds and fills a persisted gap next to visible messages, and resolves a stored gap in place for the search catch-up (#2724). `koushi-sdk/src/timeline.rs`, `koushi-core/src/timeline/gap_repair.rs`, `koushi-sdk/src/search.rs`, `koushi-core/src/search/gap_catch_up.rs`. | gap tests in `event_cache/mod.rs`, `stored_gap_tests`, `targeted_gap_repair_projection_survives_the_ui_timeline_item` | Upstream exposes stored gaps and can paginate from a chosen one. |
| Live tail | 336 / 50 | Refreshes the newest messages of a room without waiting for sync. `koushi-sdk/src/timeline.rs`. | `event_cache` live-tail integration tests | Upstream offers an authoritative refresh of a room's newest events. |
| Unread counts and receipts | 1,453 / 1,786 | Correct counts across unloaded history, threads and unthreaded receipts (#1696, #1714, #2724, #2901). `timeline/receipt_index.rs`, `timeline/receipt_endpoints.rs`. | `unread_index_tests`, `threads::unthreaded_receipts`, `event_cache::read_receipts` | Those tests pass on upstream without the fork code. |
| Room-list subscriptions and sync readiness | 1,300 / 2,241 | Tells which subscriptions a response has applied, when the list is complete, and whether the sync position moves (`position_advances`, #2894). `koushi-core/src/sync.rs`, `room/list_observer.rs`, `timeline/residency.rs`. | `room_list_service` integration and `session_expiry_tests`, `required_state_repair` | Upstream reports per-response subscription state and range completeness. |
| Search configuration and index | 2,208 / 1,818 | CJK substring search, resumable literal search, merges, deferred batches. `koushi-sdk/src/search.rs`, `koushi-sdk/src/search/index_write.rs`. | `test_ngram_search_matches_japanese_substring`, `root_refresh_tests`, `range_tests` | Upstream accepts a tokenizer configuration and a paged literal query. The key format is a separate decision, see above. |
| Diagnostics | 311 / 149 | Content-free reasons for member reloads and key rotation; `EventCache::history_activity` counts (#2900, 423 lines counted as event cache). `koushi-sdk/src/e2ee.rs`, `koushi-sdk/src/retention.rs`, `timeline/item_projection.rs`. | `member_reload_diagnostic_tests`, `receipt_activity_tests`, `initial_share_diagnostics`, `room_key_receive_diagnostics` | Koushi's diagnostic report stops using the field. Remove field by field. |
| Crypto | 6,251 / 7,359 | Verification delivery, key requests and their diagnostics, history key bundles, backup admission. `koushi-sdk/src/e2ee.rs`, `koushi-core/src/room/history_keys.rs`, `koushi-core/src/account/`. | `interactive_verification`, `in_room_verification*`, `history_recovery_tests`, `pending_work_index_tests` | Each fix on its own, when upstream passes its test. |
| Timeline and threads | 454 / 1,135 | Thread relation aggregates, aggregation fixes. `threads_list.rs`, `timeline/thread_projection.rs`. | `thread_list_service` tests | Upstream's thread list resolves edits and redactions of the latest reply. |
| Client, room and send queue | 397 / 74 | Sends that require a backed-up session; search policy on the client. `timeline/direct_message.rs`, `client_session.rs`. | send queue and backup integration tests | Upstream can hold a send until its session is backed up. |
| Call sites and fork CI | 9 / 38 | Follow from the changes above. | compile | With the API they call. |

The crypto group was only inventoried. The removals change nothing there but the
unused counter reset, and keep all its tests. Existing-data diagnostics stay in
#2900. The index of the fork's SDK bug fixes is #2853.

## Two stale unread assertions

Fork commit `88d53d8a0` (#1714) keeps unread events in the counts when a limited
sync unloads them. Two tests still expect the old behaviour and fail on the
old pin. The new pin corrects them. Both pass on `f34a33d29` with their old
values if that commit's line is removed, which shows the cause.

- `test_gappy_sync_keeps_then_next_sync_resets_unread_count`: expected 1,
  observed 3. Three messages are unread and none was read, so 3 is right;
  upstream's own comment calls the 1 "incorrect". The test now expects 3
  and is called `test_gappy_sync_then_next_sync_keep_unread_count`.
- `test_a_target_enters_and_leaves_memory` (not in the issue): it takes the
  carried-over message for a new one when its chunk is loaded again. The
  test now states the expected counts.

## Checks

Debug builds on Linux, same feature set for the two pins. Upstream is the same
revision as in the first inventory and its column is from there. Passed / failed:

| Suite | Upstream | Old pin | New pin |
| --- | --- | --- | --- |
| `matrix-sdk` lib | 775 / 0 | 890 / 1 | 891 / 0 |
| `matrix-sdk` integration | 477 / 0 | 525 / 1 | 526 / 0 |
| `matrix-sdk-ui` lib | 367 / 0 | 404 / 0 | 406 / 0 |
| `matrix-sdk-ui` integration | 234 / 0 | 242 / 1 | 241 / 0 |
| `matrix-sdk-crypto` lib | 487 / 0 | 591 / 0 | 591 / 0 |
| `matrix-sdk-sqlite` lib | 319 / 0 | 329 / 0 | 329 / 0 |
| `matrix-sdk-base` lib | 313 / 0 | 319 / 0 | 319 / 0 |
| `matrix-sdk-common` lib and integration | 162 / 0 | 171 / 0 | 171 / 0 |
| `matrix-sdk-search` lib | 27 / 0 | 63 / 0 | 59 / 0 |

- Two of the three failures of the old pin are the stale assertions above.
- The new pin has four search tests fewer: three serde tests and one
  passphrase-change test of removed code. Two UI tests moved from integration
  to lib.
- The receipt checks of #1696 and #2901 pass on both pins: the five
  `threads::unthreaded_receipts` tests, among them
  `test_receipt_only_updates_preserve_thread_gaps`. So do the tests that #2898
  and #2904 added (`stored_gap_tests`, `receipt_activity_tests`,
  `position_advances`).
- `sync_service::test_sync_service_state` is unreliable on a busy machine, on
  both pins: it compares request counts of two loops. It is the third failure
  of the old pin. Repeated under load it passed 52 of 60 runs on the old pin
  and 52 of 60 on the new one.
- `cargo clippy --all-targets -- -D warnings` on these crates, new pin: clean.
- `koushi-sdk`, `koushi-core`, `koushi-core-testkit` and `koushi-state` built
  against the new pin, lib and integration tests: 5,412 passed, none failed.
- Not run: Windows, and the WebAssembly/IndexedDB and FFI builds of the SDK.

## Next

1. The upstream sync, with the remote-echo and directory-name commits (#1677).
2. The encrypted index key format, which needs a re-indexing decision.
3. `find_event_local_window` could become private if its four integration tests
   move into the crate.
4. Fork `main` contains the old pin. The new pin is reachable through
   `koushi/2903-remove-redundant` until the owner merges it into `main`, so that
   branch must not be deleted.
