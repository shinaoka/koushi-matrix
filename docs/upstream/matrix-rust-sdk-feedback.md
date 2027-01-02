# Matrix Rust SDK Feedback Packet

**Nothing is posted upstream from this file.** The Matrix Rust SDK's
`CONTRIBUTING.md` AI policy does not allow issues, comments, commit messages or
pull requests written by AI. The entries and the drafts below are notes for the
maintainer only, not texts to post. The index of the fork's SDK bug fixes lives
in [issue #2853](https://github.com/shinaoka/koushi-matrix/issues/2853).

Date: 2026-08-03

This note separates SDK-upstreamable material from desktop-product decisions. Element Desktop/Web compatibility work in this repository is UX-only and is intentionally out of scope for the SDK feedback.

## Fork Maintenance Snapshot

As of 2026-09-12, the checked-in SDK gitlink follows the maintained
`shinaoka/matrix-rust-sdk-work` fork at commit `a3754f6be` on `main`, which is
upstream `matrix-org/matrix-rust-sdk` `6602de58e` (2026-09-11) merged into the
previous pin `a04792c7a` plus the retained Koushi customizations. The
2026-07-27 snapshot below described the state before that upgrade. The fork is expected to be managed and
maintained for a while; local SDK patches should therefore stay as small topic
commits with clear upstream intent instead of being squashed into an opaque
vendor snapshot. The gitlink has moved since; see the 2026-10-09 and 2026-10-10
(#1188) sections and the [2026-10-31 reconciliation](#2026-10-31-1677-upstream-main-reconciliation).
The size of the fork delta, its groups and their retirement checks are in
[evidence/2903-sdk-fork-delta.md](evidence/2903-sdk-fork-delta.md).

The Koushi-required SDK topic stack at that snapshot was:

- `feat(event-cache): publish committed response fence`
- `fix(event-cache): classify committed room membership`
- `test(event-cache): exercise joined update failure fence`
- `fix(event-cache): refresh authoritative room live tail`
- `fix(event-cache): retain targeted persisted gap work`
- `fix(event-cache): reconcile live tail from older anchor`
- `test(event-cache): require stable live-tail anchors`
- `fix(timeline): publish gap barrier in visible suffix`
- `fix(crypto): ignore replayed SAS starts`
- `fix(room-list): expand own-member state key`
- `feat(room-list): expose committed all-rooms response`
- `feat(room-list): expose authoritative all-rooms readiness`
- `feat(room-list): correlate response checkpoints`
- `fix(crypto): harden async delivery ownership`
- `fix: avoid identity query Olm lock deadlock`
- `Handle stale order tracker readers`
- `fix(ui): keep the reaction's own event id on the timeline item`

These are retained because Koushi currently depends on their public or
behavioral contracts for verification delivery, restricted verification sync,
legacy room/timeline catch-up, and room-list request compatibility. The first
upstreaming unit should be the smallest self-contained crypto verification
patches; event-cache/live-tail work can remain fork-maintained until the
desktop production evidence is easier to summarize.

Matrix Rust SDK PR #6753 (`sliding_sync: eagerly send verification responses
after a sync response`) was still open when this snapshot was taken and is not
part of the pinned SDK revision. Koushi therefore keeps its own wait-state
diagnostics around `to_device_delivery`, `sas_start`, `mac`, and
`normal_sync_resume` so a verification stall can still be assigned to a product
or SDK boundary without logging private Matrix payloads.

## Upstreamable Patch Material

- Room-wide receipts in thread caches (#1696, 2026-10-31): the SDK's
  thread-cache receipt filter only recognized root-specific receipts, so a
  fresh or restored thread counted replies already covered by the user's
  public/private unthreaded receipt. The internal patch excludes the root
  from thread counting, accepts same-thread unthreaded targets, and projects
  other loaded room targets onto the thread using validated persisted
  linked-chunk order. Unknown targets remain unresolved. Receipt-only sync
  updates wake existing thread caches; stored covering receipts are considered
  even when a root-specific receipt is already active. The generic receipt
  selector still chooses the newest effective boundary, preserving later
  unseen replies. No public API, schema, local receipt injection, legacy-sync
  fallback or Core counter override is added. Independently written SDK
  integration tests cover public/private receipts, main/other-thread targets,
  unknown targets, newer threaded boundaries and root ownership. Synapse
  headless QA additionally covers history loading, duplicate read confirmation
  and restart. Tuwunel's initial Simplified Sliding Sync can omit the
  unthreaded receipt when a threaded receipt has the same target. The separate
  main-counter mismatch was reproduced on the unmodified SDK pin as well as
  the correction and is tracked in [Koushi #1708](https://github.com/shinaoka/koushi-matrix/issues/1708),
  with unchanged assertions and no acceptance waiver. The SDK correction is
  submitted as [SDK PR #34](https://github.com/shinaoka/matrix-rust-sdk-work/pull/34).
  On 2027-01-01, upstream main `760b18645` still counted six unread events
  instead of zero on a fresh session with five replies and only a room-wide
  receipt on the last reply. Keep the receipt correction until upstream can
  resolve this inside the event cache. For #2900, reuse the existing receipt
  refresh path for empty thread timelines. The room's pagination token must
  not create a gap in every inactive thread. A wrapper cannot intercept this
  internal dispatch before it persists the gap. Include this case in the
  upstream regression suite. Existing stored gaps are left intact.
  The post-review room-history
  refresh gap is covered by a pagination-only regression: after normal
  backwards pagination or targeted gap repair persists an outside target, the
  existing per-room cache owner refreshes its pending thread receipts outside
  the room write guard. Public/private cases preserve a later unread reply and
  publish only the existing `ThreadInfo` change, not a fake receipt. Upstream
  intent: propose this
  internal receipt-cache correction independently of that server problem and
  remove the fork delta when an equivalent upstream fix is pinned.

- Explicit historical-key recovery primitives (2026-10-17): the product's
  custom request protocol, authorization, retries and UI remain in Koushi Core.
  The SDK fork adds generic access to application metadata in the encrypted
  crypto store, bounded shared-history bundle export, and room-scoped import
  from an owner-cross-signed, unblocked forwarder without a verification
  violation. As amended on 2026-10-20, manual peer verification is optional;
  current device/master pins must still match. Import derives actual verified
  or unverified forwarding provenance inside the SDK and retains its normal
  merge behavior;
  it does not treat file import as authenticated sharing. The public wrappers
  are gated by the existing experimental custom-to-device feature. The generic
  bounded store accessor defaults to unsupported, never an unbounded fallback;
  MemoryStore checks the count under its read lock and SQLite applies SQL
  LIMIT before decrypting/unpickling rows. Other custom stores can opt in.
  Count/byte overflow, unsigned/blocked or verification-violating forwarders,
  cross-room rejection,
  idempotence and encrypted SQLite retrieval have focused coverage. Import
  diagnostics now log counts instead of the imported room/session map.
  Upstream intent: propose these small generic primitives separately from
  Koushi's application-specific wire protocol and remove equivalent fork APIs
  when public upstream replacements become available.

- Bundled thread-reply timestamp ceiling (#1626, 2026-10-27): Koushi's thread
  summary chip showed a thread's *root* time as the latest reply time for a
  session whose first sync already contained the replies. `TimelineEvent::
  bundled_latest_thread_event` derived the server-bundled latest reply with the
  root's own `origin_server_ts` as the anti-future clamp ceiling, and the room
  event cache persists that derived event, overwriting the correctly dated copy
  of the same reply from the same batch. A reply is always posted after its
  root, so the ceiling dated every bundled reply at the root; the thread list
  aggregate, and the `ThreadSummaryDto.latest_timestamp_ms` Koushi projects from
  it, then carried the wrong value. The patch is one expression: the ceiling is
  now `MilliSecondsSinceUnixEpoch::now()`, the same guard
  `bundled_replacement` already uses, so a forged future timestamp is still
  capped while a real reply keeps its own time. Fixed-clock unit tests in
  `matrix-sdk-common` cover a reply dated after its root and a reply dated in
  the future, and a Koushi headless test covers the persisted copy. The fork
  change is `3fec6d3bc` (merge of `shinaoka/matrix-rust-sdk-work` PR #30) on
  `main`. Upstream intent: report this to `matrix-org/matrix-rust-sdk` as a
  one-line correctness fix; remove the local patch when the upstream version is
  pinned.

- Invited-room historical-key recovery window (2026-10-17): Koushi retains
  pending inviter bundles for 30 days after invitation acceptance instead of
  the SDK default of 24 hours. Users may restart well after accepting an invite
  before the bundle import has completed. The SDK owns both live acceptance
  and startup expiry cleanup and exposes no public window configuration, so a
  small patch to their common predicate is necessary. Matching the recorded
  inviter, joined-room state, room scope, SDK trust checks and future-timestamp
  rejection are preserved. Fixed-clock tests cover acceptance at 24 hours,
  29 days and just before 30 days, with rejection at/after 30 days and for
  future timestamps. Upstream intent: propose a configurable acceptance window
  rather than require all SDK clients to adopt Koushi's default; remove the
  local patch when an equivalent public setting is available. The change does
  not resend bundles or reconstruct already-expired pending records.

- Cancellation-safe event-focused initialization (#1146, 2026-10-07, fork
  topic `8c861d4` on `fix/1146-transactional-focused-cache`) changes only `event_cache/caches/event_focused/mod.rs` and its constructor caller in
  `event_cache/caches/mod.rs`. Initial context loading now completes on local,
  unpublished state inside `StateLock::try_insert_once_with`; only success
  registers the state and publishes the reusable handle, without another await
  between those steps. Previously an HTTP error or cancelled `/context` left
  registered state without a handle, so retry failed with
  `CacheStateAlreadyExists`. No public API can remove that orphaned selector,
  and dropping the whole room cache is not a targeted cancellation substitute.
  The existing lock ordering and context errors are preserved. Core's
  `sdk_focused_cache_context_error_does_not_poison_retry` reproduces the orphan
  against the old SDK and passes with this patch; the real-SDK
  `sdk_focused_build_waiting_on_context_is_cancelled_and_retry_starts_fresh`
  proves a second request succeeds without releasing the original delayed
  response. Upstream intent: submit this transactional-construction correction
  with standalone SDK regressions; remove the fork topic once incorporated.
  No upstream PR has been submitted by this session.
- Cancellation-safe room-cache publication (#1146, 2026-10-07, fork topic
  `1d3df6d8` on `fix/1146-transactional-focused-cache`) follows the focused-state
  patch in the same file (`event_cache/caches/mod.rs`). `Caches::new` registered
  the room state through `try_insert_once_with` and then awaited
  `room_state.read()` for its emptiness probe; the enclosing `Caches` handle is
  published only after `Caches::new` returns, so an aborted or failed caller in
  that window left the room state registered without a handle, and every later
  construction for that room failed with `CacheStateAlreadyExists`. The probe now
  runs on the freshly constructed value inside the constructor, so no await
  remains between registration and publication. Core cancels focused SDK
  construction deliberately (#1146), which is what made that window reachable.
  Upstream intent: submit together with the focused-state correction as one
  transactional-construction change.

The [2026-09-14 thread unread evidence packet](2026-09-14-thread-unread-regressions.md) records exact historical revisions, separate reproduction cases, sanitized RED/GREEN results, and patch export instructions. It distinguishes fork test evidence from still-pending clean upstream verification.

- Absent `unread_notifications` must not clear a room's counts (#1176, 2026-10-08,
  local SDK topic `fix/1176-unread-count-updates`). MSC4186 and v3 sync responses
  carry `unread_notifications` flattened with `#[serde(default)]`, so the pair is
  empty when the server sent no count update, and ruma's `is_empty()` documents
  exactly that meaning. Both response processors converted the empty pair with
  `UnreadNotificationsCount::from`, which maps the missing fields to `0`, and then
  replaced the room's stored counts, so one room response without those fields
  silently cleared a room's unread badge (and, combined with the Koushi room-list
  top-up, reverted the top-up to the client's cold-start lower bound). The
  processors now keep the counts already known for the room when the pair is
  empty. No SDK-level regression test was added: `matrix-sdk-test`'s sync builders
  cannot express an empty pair, and the simplified-sliding-sync processor has no
  mock seam; verified by source and by the Koushi projection tests instead.
- Thread-related edit notification ownership (2026-09-14, local SDK topic
  `9aac22df2`) follows the receipt-boundary fix below. A read main message
  followed by a thread reply and a notifying edit of that reply reproduced
  `num_unread=0` with `num_notifications=1`: the Room filter excluded the reply
  but admitted its `m.replace`. The filter now resolves one-hop relation targets
  with the same ownership convention as the thread aggregator. It scans loaded
  events once, checks each unique missing target in the already-locked event
  store, and retains unknown/main targets. No network or additional outer lock
  is introduced. Explicit receipts still match excluded event boundaries;
  implicit own-event receipts use the scoped filter. A client wrapper cannot
  correct these authoritative SDK counters without hiding valid notifications.
  Tests cover loaded/stored reply targets, Thread notifications, main/unknown
  edit notifications, own thread edits, threading disabled, and explicit edit
  boundaries. The original reproducer failed before the fix; the focused
  receipt suite passes 22 tests. Independent review approved the change.
  Upstream intent: submit the ownership fix with regressions and remove the
  topic once upstream includes it. No upstream PR has been submitted here.

- Unthreaded receipt boundaries on thread replies (2026-09-14, local SDK
  topic commit `b65d72ba8`, based on `f9d55baf7`) fixes
  `crates/matrix-sdk/src/event_cache/caches/read_receipts.rs`. With threading
  enabled, filtering replies before receipt matching loses explicit room
  receipts whose event ID is a reply. Match active, incoming and persisted
  receipts against all event IDs, and pass the selected boundary through count
  reset; keep replies excluded from room counts and implicit own-message read
  advancement. This cannot be repaired through a public client wrapper because
  SDK event-cache recomputation owns receipt selection and local notification
  counts. Sending a newer receipt merely hides the failure and can incorrectly
  read unseen messages. Upstream intent: submit this minimal matching fix and
  synthetic regressions as one SDK bugfix, then drop the topic patch when
  incorporated upstream. The focused read-receipt suite passes all 20 tests;
  the new boundary regression failed before the fix. Independent review found
  no blockers. No upstream PR has been opened by this local installation task.

- Element X Megolm send parity cleanup (issue #795, 2026-09-05) removes the
  Koushi-only readiness fence, repeated/duplicate pre-share, initial-share
  repair, manual force-new/discard/share-index-0/resend-index-0 APIs, and their
  original-recipient ledger. The retained send flow is the stock sequence:
  member sync, dirty/untracked key query, one `preshare_room_key`, then encrypt.
  Receive-side key requests, gossip, backup lookup, decrypt retry, member-reload
  rotation, and read-only diagnostics remain. Upstream intent: no new upstream
  feature; this shrinks the fork back toward upstream and leaves only separately
  justified diagnostic deltas.

- Persisted outbound Megolm rotation attribution (issue #794, 2026-09-05)
  stores one versioned, 128-entry exact room/session-to-closed-reason ledger in
  the existing encrypted crypto-store custom-value mechanism. The crypto
  machine restores it on construction, updates it only after successful new
  outbound-session creation, replaces exact duplicate keys without growth, and
  evicts oldest-first. Missing, malformed, unknown-version, oversized, or
  unwritable data fails closed to unavailable without blocking encryption or
  sending. Raw identifiers remain internal store keys and never enter exported
  diagnostics or public return values. Upstreaming intent: propose the generic
  bounded crypto-store attribution primitive and exact closed-reason accessor;
  keep Koushi UI wording and product diagnostic projection outside the SDK.

- Issue #541 manual current-session index-0 recovery (SDK topic commit
  `cb164845`, 2026-08-17) adds an immutable initial-share proof ledger,
  request ownership tags with legacy-pickle fail-closed migration, and the
  standard `m.forwarded_room_key` transport path for a bounded one-shot resend.
  Upstream intent: propose the smallest generic persisted initial-share
  ledger/request-ownership and forwarded-key/session-persistence primitives;
  keep Koushi's dangerous UI, actor fence, diagnostics, and temporary manual
  enablement out of the SDK. No periodic or activity-triggered replay is
  included. Verification evidence: 21 focused resend tests pass at
  `cb164845`; the full crypto suite passes with 580 tests and 1 ignored at
  that exact revision. The local encrypted-room QA lane is currently blocked
  before this operation by its existing A2 SAS proof-method prerequisite.

- Initial outbound Megolm Olm-claim repair (issue #523, 2026-08-14) remains
  upstreamable patch material, retained in the vendored SDK behind an
  independent default-off builder option. The vendored crypto layer retains
  only the exact still-eligible devices that failed the initial index-0 share;
  the matrix-sdk layer serializes one targeted `/keys/claim` through the
  existing claim lock, and one sync-driven wake is fenced by the existing short
  first-event deadline. The repair reuses standard signed one-time/fallback-key
  verification and the normal encrypted `m.room_key` path; homeserver
  acceptance still does not imply recipient decryption. Closed diagnostics
  expose only runtime aliases, buckets, counts, and elapsed time. Upstreaming
  intent: propose the smallest generic targeted claim/retry API and keep the
  product-specific fence/diagnostic projection in Koushi; no custom Matrix event
  or persistence should be upstreamed. Production enablement requires new
  measured evidence and an explicit canon/product decision; passing tests alone
  is not sufficient.

- `matrix-sdk-search` now has a `SearchIndexConfig` surface with a validated ngram tokenizer configuration.
- Invalid ngram bounds are rejected before index construction.
- The tokenizer name includes the ngram bounds, so a future schema/version check can distinguish index layouts.
- `matrix-sdk` search index store selection can pass custom search config for in-memory, unencrypted directory, and encrypted directory stores.
- `SearchIndexStoreKind::encrypted_directory_ngram(path, password, min_gram, max_gram)` is a convenience constructor for encrypted ngram search.
- SDK tests cover default tokenizer behavior, invalid ngram config, schema tokenizer selection, Japanese substring search, encrypted directory open/reopen and wrong-passphrase failure, edit ordering, redaction handling, and `matrix-sdk` search index wiring for an in-memory ngram index.

- `SendHandle::transaction_id()` accessor (2026-06-13, headless core Phase 5):
  `matrix-sdk/src/send_queue/mod.rs` gains a public getter for the private
  `SendHandle.transaction_id` field. Why: `RoomSendQueue::send()` generates
  its own transaction id internally; a caller that must correlate a queued
  send with the later `RoomSendQueueUpdate::SentEvent { transaction_id, .. }`
  (e.g. to map a client-supplied request/txn id to the SDK's txn id) has no
  way to learn the id at enqueue time — `LocalEcho.transaction_id` is only
  observable on the update stream, racing the caller. Upstreaming intent:
  small, additive, no behavior change — good candidate for an upstream PR
  alongside (or independent of) the search-index patch.

- Historical/superseded committed per-room sync-response provenance
  (2026-07-17, issue #275):
  `EventCache` retains a private-safe `CommittedRoomTimelineObservation` for
  each joined room after timeline topology persistence. It distinguishes a
  response with no timeline mutation from one that inserted an exact opaque
  gap, and late subscribers receive the latest observation. Ancillary
  post-processing failures cannot erase already-committed provenance. Why:
  this was introduced so clients using legacy `/sync` could obtain the same
  exact, generation-fenced live-catchup anchor that SyncService exposes through room-subscription
  checkpoints; otherwise a newly received live event can coexist with an
  unrepaired offline interval. Upstreaming intent: propose the retained
  backend-neutral observation API upstream after the #275 production proof,
  keeping room IDs, event IDs, pagination tokens, and raw errors out of Debug
  output. Issue #412 removed the desktop Legacy Sync adapter and no production
  Koushi path consumes this API now.

- Historical/superseded committed sync-response fence (2026-07-17, issue
  #275): `EventCache` also
  retains one `CommittedRoomUpdatesResponse` only after all joined/left room
  topology work for that response has completed. Its monotonic response
  sequence and aggregate room counts let consumers distinguish an unchanged,
  omitted room from a response that has not committed yet. This closes the
  legacy `/sync` ambiguity without exposing room IDs, event IDs, pagination
  tokens, message bodies, or raw errors. The former desktop adapter used an
  omitted room only as a bounded signal to inspect and repair its newest
  persisted live-edge gap after restart. Issue #412 removed that adapter.
  Current omission repair uses the exact response-correlated
  `RoomListService` room checkpoint plus its matching global committed
  all-rooms sequence.

- Idempotent remote SAS-start replay (2026-07-20, issue #285 hardening): a
  repeated `m.key.verification.start` from the same peer, device, and flow no
  longer replaces the already-adopted responder SAS continuation. Replacement
  previously discarded accepted state and could end a valid exchange with a
  commitment/key mismatch when overlapping sync delivery replayed the start.
  Locally initiated simultaneous starts and QR-to-SAS transitions retain their
  existing origin-specific tie-break paths. SDK tests cover exact remote replay
  through successful identical emoji/key completion and separately preserve
  simultaneous-start behavior. Upstreaming intent: submit this minimal crypto
  state-machine patch with the replay regression after the desktop live E2EE
  proof; keep protocol identifiers and raw cancellation text out of evidence.

- Exact own-member required-state key (2026-07-20, issue #285 hardening):
  `RoomListService` expands the MSC4186 `m.room.member` `$ME` placeholder to the
  authenticated user's exact state key when building the all-rooms list and
  room subscriptions, while retaining `$ME` when no authenticated user exists.
  Other placeholders and event types are unchanged. This improves compatibility
  with servers that advertise MSC4186 but do not expand `$ME`; it is not treated
  as proof that their invite-list semantics are otherwise complete. Unit and
  integration requests assert the exact expansion. Upstreaming intent: submit
  the helper and request-shape regressions independently of Koushi's backend
  capability preflight.

- Element X all-rooms request parity guard (2026-08-03, issue #412 PR1):
  a direct source comparison to the Issue #412 and Element X 26.07.28 SDK pin
  `ccd225e58eb900e321411397d1c13c2d9b312bb6` found the same request contract:
  the `room-list` connection, sole `all_rooms` list, unset invite filter,
  timeline limit `1`, ordered
  `DEFAULT_REQUIRED_STATE`, and enabled account-data, all-subscribed receipts,
  typing, and capability-gated thread subscriptions with limit `10`. Koushi's
  existing narrow own-member patch expands only `$ME` to
  `@example:localhost` in the authenticated test request. Local SDK commit
  `1e70c6661c6f14fe8760c76cb8022fa12bc43861` adds
  `all_rooms_request_matches_element_x_26_07_28`, which drives the real first
  `RoomListService` request through `MatrixMockServer`/wiremock and asserts the
  serialized URL, query, connection ID, list, required state, filter, timeline,
  and extension contract. For durable TDD RED evidence, the real request-capture
  test was first run with an intentionally wrong sentinel endpoint expectation
  using
  `(cd vendor/matrix-rust-sdk && cargo test -p matrix-sdk-ui all_rooms_request_matches_element_x_26_07_28)`;
  the single test failed on the endpoint mismatch with exit `101`. After the
  expectation was changed to the authoritative Element X endpoint, the same
  command passed `1/1` with exit `0`. No request-builder production change was
  necessary, and this test-only guard does not justify a wholesale SDK rebase
  or upgrade.

- Committed all-rooms response and projection readiness (2026-08-04, issue #412
  runtime):
  `RoomListService` exposes a read-only latest-value observable that advances
  only after a successful `all_rooms` Sliding Sync response has completed
  client processing, including the event-cache commit. Its public payload is
  limited to a process-local monotonic sequence, `pos_present`, and coarse
  complete-range readiness; it contains no room IDs and never exposes the
  position value. The SDK separately retains the top-level response room IDs
  behind `RoomList`, excluding extension-only updates, so its public
  `current_entries_snapshot()` can correlate filtered entries with the same
  response sequence without exposing the ID set. Active-room subscription
  checkpoints carry that exact response sequence as token-free provenance,
  including responses with no timeline update, and are published before the
  matching global latest value. This lets callers distinguish an included room
  from a room omitted by that exact incremental response without treating
  omission as leave. Before the first response of
  a sync/recovery cycle the snapshot remains provisional cache data; afterwards
  dynamic entries reset to the observed response set, so a cache-only omitted
  room cannot survive an authoritative full-range projection. Failed requests
  leave the committed value unchanged, while a later successful reconnect
  advances it. Why: callers need to distinguish `SyncService::State::Running`
  from a complete response and must reconcile that exact SDK-owned projection
  before declaring connectivity. Upstreaming intent: propose the lifecycle
  observable, range readiness, and response-correlated snapshot as additive
  room-list APIs independently of Koushi product state; they add no second sync
  loop or application policy to the SDK.

- Shared encryption-sync permit injection (2026-08-04, issue #412 runtime):
  `EncryptionSyncPermit` has a production constructor and `SyncServiceBuilder`
  accepts an application-owned permit. Koushi uses one permit across the
  provisional verification owner and the normal `SyncService`, stopping and
  joining the former before starting the latter. Why: the previous public API
  could not express a lifecycle handoff without using a test-only constructor
  or creating unrelated permits. Upstreaming intent: propose the additive
  constructor and builder injection as an explicit single-owner contract.

- Non-blocking own-user identity query (2026-07-30, issue #375):
  `Encryption::request_user_identity` clones the current `OlmMachine` and
  releases the client's read guard before awaiting `/keys/query`. Previously
  the response path reacquired the same Tokio `RwLock`; if Olm regeneration
  queued a writer while the request was in flight, the original read guard
  blocked the writer and writer preference blocked the nested read forever.
  The regression delays the key query, queues regeneration, and requires both
  operations to settle. Why: Koushi's authoritative current-device trust
  recheck exposed this as an intermittent login stall in
  `Provisional { RecheckingTrust }`. Upstreaming intent: submit the minimal
  lock-scope change and deterministic concurrency regression independently;
  it changes no identity or trust policy.

- Deferred unknown-device verification request (2026-07-20, issue #285
  hardening): a valid to-device `m.key.verification.request` is retained when
  sender `DeviceData` has not arrived yet, instead of being irreversibly
  discarded. The queue is FIFO-bounded, timestamp-gated, and deduplicated by
  sender/transaction flow. It uses the existing device-key query manager and
  replays only after matching key data has been committed, re-running normal
  timestamp/self/device validation and materializing one stable cached handle. Tests
  cover recovery, duplicate/query coalescing, a still-missing response followed
  by a later successful response, expiry, and the capacity boundary. The
  pending slot is preserved across scheduling/store errors and still-missing
  responses; duplicates retry only a previously failed schedule. Because the
  recovered handle can be created after the original raw-event callback, so
  normal and recovered materialization publish into one typed incoming-request
  lease stream. One owner lock contains pending entries, stable publications,
  subscriber generation, and active head claim, with a combined maximum of 32.
  Replay converts its pending slot to a publication under that lock. An active
  lease retains its slot; commit pops it and drop releases the claim in place.
  Subscriber generation check and claim are one linearization point. An absent
  subscriber does not fail key-response processing, and a post-commit replay or
  cache/reschedule failure returns the already-applied key changes while leaving
  retry state schedulable. Capacity is strict FIFO and never evicts an existing
  obligation to admit a newcomer. At capacity a new materialized request is
  explicitly terminally cancelled and queues an outgoing cancel rather than
  being silently lost after sync cursor advancement; a newest unknown-device
  request is not retained and does not schedule a query. Cache insertion returns an atomic
  existing-versus-inserted result and never upgrades unrelated same-flow cached
  provenance. Query ownership is an explicit state machine rather than one
  scheduling boolean. A response RAII claim is acquired before identity-manager
  processing and spans durable commit plus its later awaits; cancellation or
  error returns claimed entries to `NeedsQuery`, while normal still-missing
  completion enters `WaitingForExternalUpdate`. Both the crypto delivery and client wrapper use
  constant redacted `Debug` output rather than delegating to request/store/client
  internals.
  Generic raw handlers are deliberately independent compatibility fanout; a
  partially cancelled handler set can repeat on redelivery. The typed stream is
  the product-delivery API, while transport semantics remain at-least-once with
  stable sender/flow identity. This preserves downstream exhaustive matches by
  leaving `ProcessedToDeviceEvent` unchanged.
  Replay failure after device keys are applied is isolated from that successful
  key response and leaves the pending request retryable.
  Element X and the current FFI raw-event
  observation shape were useful comparisons, but do not yet provide this
  no-loss notification. Upstreaming intent: propose the bounded crypto recovery
  and unified typed incoming-request handle stream together; neither proposal
  contains desktop UI policy.

- Non-persisting sync token option (2026-07-20, issue #285 hardening):
  `SyncSettings::save_sync_token(false)` processes and persists ordinary sync,
  crypto, device, account-data, and to-device changes and calls application
  handlers, but does not replace the client's global persisted sync token with
  that response's `next_batch`. The default remains `true`. Koushi uses the
  option with `NoToken` only for its verification-only room-suppressed sync, so
  a restored canonical room cursor survives process exit/account switching and
  a fresh store remains tokenless. Upstreaming intent: expose this as a generic
  opt-in for purpose-filtered one-shot sync consumers, with SQLite-reopen and
  handler-delivery tests.

Current SDK-only patch area:

- `vendor/matrix-rust-sdk/crates/matrix-sdk-search`
- `vendor/matrix-rust-sdk/crates/matrix-sdk/src/search_index`
- `vendor/matrix-rust-sdk/crates/matrix-sdk/src/send_queue/mod.rs`
  (`SendHandle::transaction_id()` accessor only)
- `vendor/matrix-rust-sdk/crates/matrix-sdk/src/event_cache/mod.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk/tests/integration/event_cache/mod.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/src/verification/requests.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/src/verification/machine.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/src/verification/mod.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/src/machine/mod.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/src/identities/manager.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/src/machine/tests/interactive_verification.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk/src/encryption/mod.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-ui/src/room_list_service/mod.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-ui/src/room_list_service/all_rooms.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-ui/src/encryption_sync_service.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-ui/src/sync_service.rs`
- `vendor/matrix-rust-sdk/crates/matrix-sdk-ui/tests/integration/room_list_service.rs`

## API Questions

- Should `SearchIndexStoreKind` grow config variants, or should search index config be passed separately from the store kind?
- Should encrypted search index config include tokenizer/schema metadata in the index directory and force an explicit rebuild when config changes?
- Should `SearchIndexStoreKind::EncryptedDirectory*` have an SDK-boundary test for wrong-secret open failure, in addition to the lower-level encrypted directory tests in `matrix-sdk-search`?
- Should the public SDK API expose ngram presets for CJK use cases rather than only raw `min_gram` / `max_gram` bounds?
- Should SDK search return candidate event IDs only, leaving snippet/highlight verification to apps, or should it expose a first-class verified-result mode?
- Should key-backup restore expose a public backup-wide room-key download API
  with private-data-free progress/counter semantics, or should apps continue to
  hydrate keys room-by-room for currently joined rooms?
- Should login discovery expose MAS / delegated-auth metadata, especially
  delegated registration and account-management URLs, through a stable public
  SDK DTO? The desktop app can parse Matrix login flows and delegated OIDC
  compatibility today, but keeps `DelegatedAuthLinks::default()` until the SDK
  has a reviewed public path for these non-secret capabilities.

## Desktop Integration Findings

- Ngram works well as a candidate generator for CJK substring search, but desktop UI still needs exact verification against canonical visible message text or attachment filename before showing a result.
- Redactions and replacement events must be reflected in both the visible timeline model and search index. The desktop backend now removes redacted SDK timeline events from the visible timeline and local search candidates.
- Late decryption still needs a durable SDK hook. The current desktop plan needs an event-cache or decryption-complete notification that can enqueue search reindex work without polling every room.
- Thread timeline stability still needs validation with `matrix-sdk-ui::Timeline` focused on thread roots before enabling deeper thread subscriptions.
- Recovery state timing is observable through the SDK recovery state stream, but the desktop flow still needs a clear contract for when `Unknown` should become actionable after sync/account-data observation.
- Unread counts are a server/SDK observation, not a command-success signal.
  Matrix Rust SDK issue
  [#6211](https://github.com/matrix-org/matrix-rust-sdk/issues/6211)
  described unread notification counts that could disagree with other clients
  or fail to update after another session marked a room read; upstream
  [#6406](https://github.com/matrix-org/matrix-rust-sdk/pull/6406)
  fixed one read-receipt convergence path. Koushi's vendored SDK currently
  includes that fix, but desktop mark-read flows still must wait for explicit
  RoomActor/SDK success before treating a local Activity action as persistent
  unread clearance.
- `matrix-sdk-ui::Timeline::send_multiple_receipts` can intentionally drop
  fully-read/read-receipt fields when its timeline metadata believes an older
  receipt is already covered. For desktop unread clearance, Koushi sends the
  combined fully-read marker and private read receipt through
  `Room::send_multiple_receipts` so the homeserver receives a fresh read-marker
  request even while the room-list unread snapshot is stale. This is a desktop
  integration choice, not an SDK patch request.

## Non-Upstream Desktop Decisions

- Local-only member profile adapter (2026-08-01, diagnostics/privacy milestone):
  `crates/koushi-sdk` exposes `room_member_profiles_no_sync`, which validates
  requested user IDs and reads only already-populated room-store entries through
  `get_member_no_sync`; it performs no member sync or homeserver request.
  `TimelineActor` now uses that adapter when building live and authoritative
  receipt-observation actions, and sends the resulting profile/receipt actions
  through the existing actor-generation fence so late observations cannot
  update a replaced timeline. This local-only, generation-fenced integration is
  complete; it is an application adapter, not a vendored SDK patch.
- Tauri native menu accelerators, Element-like right-panel modes, settings placement, and keyboard shortcut parity are app-shell behavior only.
- Element Desktop/Web was used as a UX reference. No Element Web/Desktop source code, assets, or icons have been copied into this repository.
- Search results in the desktop app remain exact-verified before display; raw ngram candidates are not a user-facing result type.
- MVP key-backup restore in matrix-desktop uses public SDK APIs only: import the
  recovery secret, then hydrate currently joined rooms. The desktop app will not
  add a vendored SDK accessor for private backup-wide internals merely for
  convenience; its restore summary scope is `JoinedRooms`. Broader restore
  requires a public SDK API or a separately reviewed minimal upstreamable patch.

## Verified SDK Checks

- `cargo test --manifest-path vendor/matrix-rust-sdk/crates/matrix-sdk-search/Cargo.toml`
- `cargo test --manifest-path vendor/matrix-rust-sdk/crates/matrix-sdk/Cargo.toml search_index --features experimental-search,sqlite,e2e-encryption`
- `cargo test --manifest-path vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/Cargo.toml test_replayed_sas_start_keeps_adopted_responder_sas`
- `cargo test --manifest-path vendor/matrix-rust-sdk/crates/matrix-sdk-crypto/Cargo.toml test_simultaneous_sas_starts_keep_lexicographically_smaller_start`
- `cargo test -p matrix-sdk --lib test_request_user_identity_does_not_deadlock_with_olm_regeneration`
- `cargo test -p matrix-sdk --lib`
- `cargo test --manifest-path vendor/matrix-rust-sdk/crates/matrix-sdk-ui/Cargo.toml room_list_service`
- `(cd vendor/matrix-rust-sdk && cargo test -p matrix-sdk-ui all_rooms_request_matches_element_x_26_07_28)`
- `(cd vendor/matrix-rust-sdk && cargo test -p matrix-sdk-ui test_all_rooms_are_declared)`
- `(cd vendor/matrix-rust-sdk && cargo test -p matrix-sdk-ui committed_all_rooms_response_observable)`
- `git -C vendor/matrix-rust-sdk diff --check`

## Remaining Before Upstream PR

- Decide whether to add a `matrix-sdk` store-kind boundary test for encrypted index open failure with the wrong secret, or rely on the `matrix-sdk-search` encrypted directory coverage.
- Add an SDK late-decryption reindex hook or keep the current documented gap as an API feedback item.
- Prepare the upstream patch with only the remaining SDK search-index diff under `vendor/matrix-rust-sdk`.

## 2026-08-10 (#460): withheld-code feedback accessors

Added two doc-hidden `Encryption` accessors for the GUI phase of room-key
request feedback (issue #460):

- `room_keys_withheld_received_stream()` — surfaces the crypto store's
  withheld stream. Only `blacklisted`, `unverified`, `unauthorised`, and
  `unavailable` codes are retained by `add_withheld_info`; `no_olm`,
  `history_not_shared`, and custom codes are not correlatable from this stream.
- `room_key_withheld_codes(room_id)` — maps stored withheld entries to
  `(session, closed code)` via `get_withheld_sessions_by_room_id`.

## 2026-08-14: full-member-reload rotation correlation diagnostics

Koushi needs to distinguish normal first-use Megolm creation from replacement
sessions caused by a full member-list reload. The vendored SDK therefore adds a
minimal observation-only diagnostic seam across `matrix-sdk`,
`matrix-sdk-base`, and `matrix-sdk-crypto`:

- process-local member-invalidation provenance is retained until the next
  successful full `/members` reload;
- the reload emits a typed event containing a closed reason, bounded count
  buckets, request/processing timing, and the discard outcome;
- the reload and later rotation reuse the existing anonymous room alias; and
- an explicit discard retains its timestamp so replacement-session creation
  can report `discard_elapsed_ms`.

No Matrix identifiers, device identifiers, session identifiers, keys, event
content, URLs, or raw errors cross the observer boundary. The patch does not
change when member lists are fetched or when outbound Megolm sessions are
discarded. Upstreaming intent: propose the typed observer as an optional debug
contract if other SDK consumers need to diagnose unexpected rotation churn;
otherwise keep it as a narrow downstream patch.

## 2026-08-21 (#591): exact retained rotation-reason lookup

Local Encryption details need to correlate an event's full Megolm session
identity with the already-classified rotation reason without exposing that
identity through exported diagnostics. The vendored SDK therefore retains the
128 most recent successfully created `(room, session) -> closed reason`
boundaries inside the owning `RoomKeyDiagnosticHub` and adds one additive query
through `OlmMachine` / `Encryption`:

- callers provide the full room/session only inside the existing trusted Rust
  crypto boundary;
- the result is only `Option<RoomKeyRotationReason>`;
- failed creation adds no attribution, exact duplicate keys update in place,
  and oldest entries are evicted deterministically; and
- storage is process-local and resets with the crypto machine.

The accessor returns no room/session value, alias, key material, content, or raw
error and does not change rotation, sharing, recipient, retry, or persistence
behavior. Upstreaming intent: propose this bounded diagnostic lookup alongside
the typed rotation observer; remove the downstream accessor if upstream offers
an equivalent closed correlation API.

## 2026-08-21 (#577): generation-scoped encryption readiness

A tracked, locally clean user can gain a new device before the sender processes
`device_lists.changed`. Standard pre-share then sees the stale local device set.
The downstream SDK patch adds an opt-in first-event readiness contract while
leaving upstream defaults unchanged:

- `EncryptionSyncService` publishes monotonic `Pending`, `Received`, `Failed`,
  and `Cancelled` generations through a client-owned watch; stale guards cannot
  settle a replacement generation;
- a bounded 128-entry exact outbound-session registry retains
  `Unfenced|Fencing|Ready`, so cancellation/failure and registry eviction cannot
  turn a resident index-0 session into a false ready bypass;
- an unfenced index-0 session waits under one 10-second deadline for the current
  encryption generation, performs an out-of-band full active-member
  `/keys/query`, commits it through the standard crypto path, and repeats normal
  pre-share before event encryption;
- the send queue treats the closed `EncryptionReadinessError` as recoverable and
  leaves the local echo pending; and
- the existing room-key diagnostic observer receives only anonymous aliases,
  closed states/outcomes, count/index buckets, generation/eviction counts, and a
  retryable flag.

The option defaults off and does not enable #510 or #523, alter #541's original
recipient ledger, introduce a new Matrix event, query before unchanged ready
sessions, fall back to plaintext, or infer historical entitlement for a device
first visible after the authoritative response. Underlying HTTP/crypto failures,
identifiers, sync positions, key material, URLs, content, and raw errors do not
cross the typed failure or diagnostic boundary. Upstreaming intent: propose the
generation watch and retryable new-session fence as separate opt-in APIs; retain
only the smallest downstream layer if upstream adopts equivalent lifecycle and
full-query/pre-share primitives.

## 2026-09-11: removed the superseded committed room-updates fence

Fork branch `chore/drop-superseded-committed-fence`, merged to the fork's
`main` as `a04792c7a` (based on the previously pinned `e85bc9e76`; the gitlink
now tracks fork `main`).

The committed room-updates response fence was introduced for the legacy `/sync`
adapter that issue #412 removed. It had no production consumer left:

- Koushi reads the `RoomListService` room-subscription checkpoint plus the
  committed all-rooms sequence, not `EventCache`'s committed response fence.
- The event cache only needs its own `latest_sync_observation`, which is
  retained.

Removed from the vendored SDK: `CommittedRoomUpdatesResponse`,
`CommittedRoomTimelineObservation`, `CommittedRoomUpdateMembership`,
`EventCache::subscribe_to_committed_room_updates_responses`,
`EventCache::subscribe_to_committed_room_timeline_observations`,
`Client::latest_room_updates_response_sequence`, the
`SequencedRoomUpdates`/`RoomUpdatesPublicationSequence` wrapper, and the
retained observation map with its senders and publish block. The event cache is
fed again by the upstream `Client::subscribe_to_all_room_updates` broadcast, and
`handle_room_updates` no longer takes an unused `response_sequence`.
`Room::reshare_room_key`, an unused wrapper left over from the removed manual
index-0 resend work, is also dropped. `SyncSettings::save_sync_token` and its
non-persisting sync plumbing are dropped as well: issue #412 removed the
verification-only filtered sync that used them, and no Koushi path sets the
option.

Net diff against the pinned revision: 10 files, +32 / -713 (of which 169 lines
are fork tests that only exercised the removed fence, plus three
`save_sync_token` tests). Upstreaming intent: none; this is removal of
downstream-only APIs, not a new upstream proposal.

Verified: `cargo check -p matrix-sdk -p matrix-sdk-ui --all-targets` passes;
`matrix-sdk-ui` `committed_all_rooms_response` tests pass; the
`event_cache::live_tail_refresh` integration tests pass (7/7). The pre-existing
flaky `event_cache::threads::test_multiple_valid_edits_update_thread_summary`
fails nondeterministically both with and without this change (1/6 failures at
the pinned revision), so it is not a regression from this removal.

Not yet done in this pass: the remaining test-only fork API (`repair_timeline_gap`
has no production caller) and the 825-commit upstream rebase. A trial merge of
`upstream/main` into the pinned revision conflicts in 24 files, concentrated in
`event_cache`, `room_list_service`, `timeline`, and `matrix-sdk-base`/crypto
identity handling.

## 2026-09-12: upstream SDK upgrade to 6602de58e

The gitlink moved from the 2026-06-10 base `a04792c7a` to upstream
`6602de58e` (825 upstream commits). The fork merge is
`shinaoka/matrix-rust-sdk-work` PR #8 (merge commit `fc780574d`), followed by
`a3754f6be` for test-target adaptations.

### Retained customizations (ported onto the new upstream structures)

Each entry lists its rationale, the concrete call sites (SDK and Koushi), and the
regression tests that guard it, so later stages can judge a removal without
re-deriving the usage.

- **ngram / CJK search** (explicitly excluded from removal):
  `SearchIndexStoreKind::{UnencryptedDirectoryWithConfig,
  EncryptedDirectoryWithConfig, InMemoryWithConfig}`, `encrypted_directory_ngram`,
  the ngram tokenizer registration in `search_index`, and the CJK search
  candidates API. (#2903 removed the unencrypted and in-memory `WithConfig`
  kinds on 2027-01-02: nothing built them.)
  Call sites: `crates/koushi-sdk/src/search.rs` (builds the encrypted index store
  with `encrypted_directory_ngram`); SDK
  `crates/matrix-sdk/src/search_index/mod.rs` (store kinds, `room_message_body`)
  and `crates/matrix-sdk-search/src/{config.rs,schema.rs,index/mod.rs}`.
  Regression tests: `test_search_index_store_kind_can_configure_ngram_tokenizer`
  (matrix-sdk), `test_ngram_search_matches_japanese_substring` and
  `ngram_schema_uses_named_body_tokenizer` (matrix-sdk-search), plus the
  Koushi `search_crawler` and `edit_redact_search` QA scenarios.
- **Event cache**: persisted gap inspection/repair (`RoomTimelineGapHandle`,
  `RoomTimelineGapRepair*`, `inspect_timeline_gaps`), live-tail refresh
  (`RoomLiveTailRefresh*`) and `RoomTimelineSyncObservation`. Ported onto
  upstream's `StateLockReadGuard`/`StateLockWriteGuard` and
  `states::selectors`; `latest_sync_observation` feeds the room-subscription
  checkpoints. Cache-only back pagination (`run_backwards_cache_only`,
  `live_restore_from_cache`) was removed on 2026-10-14 by #1395; see the
  reachability audit below.
  Call sites: `crates/koushi-sdk/src/timeline.rs`
  (`inspect_room_timeline_gaps`, `repair_room_timeline_gap`,
  `refresh_room_live_tail`, `MatrixCommittedRoomTimelineCheckpoint::from_room_subscription`),
  `crates/koushi-core/src/timeline/gap_repair.rs`; SDK
  `crates/matrix-sdk/src/event_cache/caches/room/{pagination.rs,live_tail.rs,state.rs,mod.rs}`
  and `crates/matrix-sdk-ui/src/room_list_service/mod.rs` (checkpoint capture).
  Regression tests: the `event_cache` integration targets plus Koushi's
  `timeline`, `timeline_nav` and gap-repair tests. At the old fork head the
  committed per-room response fence was already removed as unused; the sync
  observation itself is still consumed by Koushi's
  `MatrixCommittedRoomTimelineCheckpoint`.
- **Redaction replay**: `pending_redactions` re-applies a persisted redaction
  when its target only arrives later (or is delivered again). Since 2026-09-13 the
  registry lives in the per-room cache internals (`CachesInternals`) and is shared
  by the room cache and every per-thread cache: both redact pending targets before
  inserting an event into a chunk, and entries stay in the registry after they are
  applied, because a target already seen in the room chunk can still be written
  into a thread chunk afterwards (see the Stage 3 section below).
  Call sites: SDK-internal in `crates/matrix-sdk/src/event_cache/caches/{mod.rs,room/state.rs,thread/{mod.rs,state.rs}}`
  (`pending_redactions`, `rebuild_pending_redactions_with_store`,
  `apply_pending_redaction_to_event`, `redact_pending_events`, hooked from `new`,
  the sync insertion paths and `post_process_upserted_events`); consumers are the
  search index (`crates/matrix-sdk/src/search_index/mod.rs`) and Koushi's thread
  aggregates read through the store
  (`crates/matrix-sdk-ui/src/timeline/thread_list_service.rs`).
  Regression tests: `test_search_index_redaction_preserves_edit_aware_cache_hit`,
  `test_search_index_redaction_removes_redacted_event_when_cache_misses` and
  `test_relation_aggregate_matches_after_persistent_reopen` (restored to an active
  test by the Stage 3 fix).
- **Room subscriptions**: `reconcile_room_subscriptions_with_generation` and the
  per-room `RoomSubscriptionCheckpoint`, now implemented on top of the standard
  `SlidingSync::set_room_subscriptions` plus `subscribed_rooms()`. Generation
  tracking stays application-level.
  Call sites: `crates/koushi-core/src/timeline/manager.rs`
  (`reconcile_room_subscriptions_with_generation`, `actual_subscribed_rooms`,
  `subscription_generation`), `crates/koushi-core/src/timeline/actor.rs`
  (checkpoint messages), `crates/koushi-sdk/src/timeline.rs`
  (`MatrixRoomSubscriptionCheckpoint`, `MatrixCommittedRoomTimelineCheckpoint`);
  SDK `crates/matrix-sdk-ui/src/room_list_service/mod.rs` and
  `crates/matrix-sdk/src/sliding_sync/mod.rs` (`subscribed_rooms`).
  Regression tests: `koushi-core-testkit` room-subscription residency plus the
  Koushi `room_space`/`invites_dm` QA scenarios.
- **Encryption sync readiness**: `EncryptionSyncGenerationGuard` and the
  `begin_encryption_sync_generation` wiring in `run_iterations`/`sync`,
  adapted to upstream's stream API.
  Call sites: SDK producer `crates/matrix-sdk-ui/src/encryption_sync_service.rs`
  with the state in `crates/matrix-sdk/src/encryption/readiness.rs`; Koushi
  consumers `crates/koushi-core/src/sync.rs`,
  `crates/koushi-core/src/sync/observer.rs`,
  `crates/koushi-core/src/account/trust_gate.rs`, `crates/koushi-sdk/src/sync.rs`.
- **Crypto**: key-query response leases (`acquire_key_query_response_lease`,
  `covered_users`, multi-in-flight request metadata), the deferred
  unknown-device verification replay, rotation-reason diagnostics and the
  X.509 signature-upload field.
  Call sites: SDK
  `crates/matrix-sdk-crypto/src/{identities/manager.rs,machine/mod.rs,verification/{machine.rs,requests.rs},room_key_diagnostics.rs}`;
  Koushi consumers `crates/koushi-sdk/src/e2ee.rs`,
  `crates/koushi-core/src/room_key_receive.rs`,
  `crates/koushi-core/src/timeline/room_key_recovery.rs`.
  Regression tests: `machine::tests::interactive_verification` (32 tests),
  `room_key_receive_diagnostics` (5), `persisted_rotation_reason` (4),
  `sas_start` replay (2).
- **Timeline**: lazy-reveal live pagination
  (`live_lazy_paginate_backwards_with_reveal`) and gap-repair projection
  settlement (`complete_gap_repair_projection`,
  `wait_for_gap_repair_projection`, `GapRepairProjectionSettlement`).
  Call sites: SDK `crates/matrix-sdk-ui/src/timeline/{controller/mod.rs,tasks.rs,pagination.rs}`;
  Koushi `crates/koushi-core/src/timeline/gap_repair.rs`
  (`wait_for_gap_repair_projection`). Regression tests:
  `timeline::tests::event_filter`'s gap-repair cases and Koushi's gap-repair
  tests.

### Removed (upstream supersedes them, or they were unused)

- `RoomEventCacheSubscriber` (upstream's generic
  `event_cache::Subscriber`), and the fork's `room/subscriber.rs`.
- Search-index redaction/replacement hardening in `matrix-sdk`: upstream's
  `IndexableEvent`, media caption/filename and poll indexing, and
  `check_validity_of_replacement_events` cross-sender validation are strictly
  stronger. Replacement: upstream's `handle_room_message`/`handle_room_redaction`
  and media/poll handlers.
- `Room::subscribe_to_rooms` and the fork's private
  `SlidingSync::subscribe_to_rooms` helper → `SlidingSync::set_room_subscriptions`
  (+ `RoomListService::set_room_subscriptions`).
- `refresh_event_focused_cache` / `get_or_create_event_focused_cache` on
  `RoomEventCache` → `EventCache::event_focused` (upstream now owns the
  focused-cache lifecycle). Koushi had no production caller.
- Encrypted-room reply/thread-root extraction in the timeline controller
  metadata → upstream's `extract_reply_and_thread_root`.
- `subscribe_to_thread` / `subscribe_to_pinned_events` / `thread_pagination`
  wrappers on `RoomEventCache` → `EventCache::thread`/`pinned_events`. Koushi
  had no caller.
- `RoomPagination::repair_timeline_gap` (the outcome-only wrapper) and
  `RoomListService::subscribe_to_rooms_with_generation`: both were public but
  had no production caller, so PR #12 removed them. Tests use
  `repair_timeline_gap_with_projection` (the path Koushi's
  `koushi-sdk::repair_room_timeline_gap` calls) and
  `reconcile_room_subscriptions_with_generation` instead.
- `SlidingSync::reconcile_subscriptions` and `SlidingSyncSubscriptionDelta`
  (the fork's differential reconciliation from #518): with room subscriptions on
  the standard `set_room_subscriptions` plus `subscribed_rooms()` they had no
  production caller left, so PR #11 removed them and drove the remaining
  sliding-sync cache tests through the standard API.

### Follow-up: behaviors restored after running the SDK suites (PR #9)

Running the SDK's own suites against the merged revision exposed fork behaviors
that the merge had silently dropped and one regression introduced by the port.
All are fixed in `shinaoka/matrix-rust-sdk-work` PRs #9 (`5ba0c4790`), #10
(`f622e82db`), #11 (`bec5f680b`) and #12 (`526be0aa2`):

- Room-subscription settings expand the `$ME` member placeholder again (the fork
  hardening from issue #285), with the upstream request-shape expectations
  updated. Regression: `room_list_service` integration tests plus
  `all_rooms_request_matches_element_x_26_07_28`.
- The targeted gap repair flushes linked-chunk updates to the store before
  post-processing; without it a joined gap was reported as `Progress` instead of
  `BoundariesJoined`. Regression: the five `event_cache::test_*gap*`
  integration tests.
- `RoomEventCache::clear()` (test-only) is back for the persisted gap-repair
  tests.
- The classic-sync token guard only drops tokens shaped like `s<stream>_...`
  instead of every non-numeric token, which had discarded valid opaque Sliding
  Sync tokens and broken the to-device token reload.
- `ReadReceiptSnapshot::changes_since` compares receipts explicitly; imbl 7's
  `OrdMap::diff` skips shared subtrees before comparing values, so a
  timestamp-only receipt update was reported as unchanged.
- `RoomEventCacheState::new` no longer performs a store write while rebuilding
  the pending-redaction map unless the replay actually changed an in-memory
  event, which is what made the SDK lib suite hang.

### Fixed in the same pass (PR #10)

- `cargo test -p matrix-sdk --lib` used to hang in the fork-added
  `event_cache::redecryptor::tests::test_event_is_redecrypted_even_if_key_arrives_while_event_processing`.
  `RoomEventCacheState::new` drained and flushed the linked chunk's pending store
  updates unconditionally after rebuilding the pending-redaction map, so creating
  a cache performed a store write that upstream's `new` never does; with a
  delayable store (the test's `DelayingStore`) that blocked cache creation.
  The flush now runs only when the replay actually replaced an in-memory event.
  The SDK lib suite completes again (663 passed).

### Known gaps discovered in the same pass

- ~~Upstream serializes every cache kind (room, thread, pinned, event-focused) on
  one event-cache state lock (`states::StateLock`), so an in-flight
  event-focused pagination blocks room-cache reads for its whole network
  request.~~ **Evaluated on 2026-09-13 and corrected** (Stage 3 below): the lock
  is one `RwLock` per client shared by every room and cache kind
  (`EventCacheInner::state`), and network waits are **not** taken under it —
  pagination holds the write guard only to persist results, and the live-tail
  commit holds it across store I/O and post-processing. A write therefore
  delays reads of other rooms for the duration of that bounded work, not for a
  network request.
- ~~A redaction replayed from `pending_redactions` reaches only the room cache's
  copy of an event.~~ **Fixed on 2026-09-13** (Stage 3): this was a parity loss
  from the Stage 1 upgrade, not an upstream gap — the pre-upgrade pin
  `a04792c7a` carried
  `timeline::thread_list_service::tests::test_relation_aggregate_matches_after_persistent_reopen`
  *without* `#[ignore]` and with a byte-identical body, and upstream has no
  `pending_redactions` at all. See the 2026-09-13 Stage 3 section below.

### Still open for stages 2-4

- Stage 3 read-receipt structures: evaluated on 2026-09-13 and kept, with
  measurements and rationale (see the Stage 3 sections below).
- Stage 3 gap repair/cache restoration, thread aggregates and the event-cache
  state lock: evaluated on 2026-09-13 and kept, with the per-item verification
  recorded below.
- Stage 2 is complete (2026-09-13): the duplicated room-range-readiness
  publisher was removed, and the remaining readiness surfaces were evaluated
  and kept because each serves a distinct, tested purpose (committed-response
  event stream with handoff evidence, authoritative entries snapshot, upstream
  loading state). See below.
- Stage 3 is evaluated and complete on the automated side (2026-09-13):
  read-receipt structures measured and kept; gap-repair/cache-restoration and
  thread-aggregate patches verified as having no upstream equivalent; the
  pending-redaction parity loss from Stage 1 fixed; the single event-cache state
  lock evaluated and corrected. See the Stage 3 sections below.
- Stage 4 is implemented on the automated side (2026-09-13): the deferred
  verification-request delivery and the repeated-SAS-start protection are
  verified as still needed, no migration is possible, and private-data-free
  activation counters are now observable in the product. See the Stage 4 section
  below.
- Stages 3 and 4 real-world validation: performed once at the end, per the
  user's decision of 2026-09-13, instead of after each stage.
- Stage 1 real-world validation was confirmed by the user on 2026-09-13
  (startup, login, restart with room-list restore, send/receive, Japanese ngram
  search).

## 2026-09-13: Stage 2 — one publisher for room-range readiness

The fork published room-range readiness twice from the same predicate
(`RoomListRangeLoadingState::from_states(list_state, service_state)` equals
`FullyLoaded`):

- a standalone `RoomList::range_loading_state` observable, refreshed by a
  dedicated background task over `SlidingSyncList::state_stream()` and
  `RoomListService` state, with its own public accessor, and
- the authoritative `RoomListEntriesSnapshot::range_fully_loaded()`, backed by
  the observed committed all-rooms response (`AllRoomsObservedIds`) — the same
  response that carries the room-subscription checkpoints.

Removed the first: the observable, its background task and the
`range_loading_state()` accessor. `RoomListRangeLoadingState` remains the shared
predicate and is now crate-internal. Connection state (`RoomListService`/
`SyncService`), room-list data readiness (committed all-rooms response plus the
entries snapshot) and completion of UI updates stay distinct, and
application-level generation tracking (`RoomSubscriptionReconcile`,
`RoomSubscriptionGeneration`) is unchanged.

Call sites after the change: SDK
`crates/matrix-sdk-ui/src/room_list_service/{room_list.rs,all_rooms.rs}`
(snapshot assembly and response tracker); Koushi
`crates/koushi-core/src/room/list_observer.rs` seeds and refreshes readiness
from `all_rooms.current_entries_snapshot().range_fully_loaded()`. The
`RoomListObservationCommand::Refresh` wake sent from
`crates/koushi-core/src/room/actor.rs` on sync responses already re-read that
snapshot, so no readiness transition lost its trigger.

Regression tests: `all_rooms_range_loading_state_becomes_full_only_after_final_growing_range`
and `fully_loaded_all_rooms_entries_preserve_persisted_joined_room`
(`matrix-sdk-ui`; they keep their invariants and now assert the committed
response observable and the entries snapshot), plus the `room_list_service`
integration target. Also removed an unused `use std::fmt`
(`matrix-sdk/src/sliding_sync/mod.rs`) and an unused test binding left over from
the previous fork work.

Verification: SDK `cargo test -p matrix-sdk-ui` (lib 386 passed / 1 ignored,
integration 213 passed / 1 ignored and 10 passed) and
`cargo test -p matrix-sdk --lib` (649 passed); Koushi workspace gate,
`koushi-core` (1065 passed / 9 ignored), `koushi-core-testkit`,
`koushi-desktop --lib` (140); headless core QA `--scenario=all` on `tuwunel`
and `synapse` (199 checks each); native Linux GUI lane `local-login`
(rebuilt), `local-send`, `local-activity`.

Real-world checks for the stage on this revision: room switching (GUI lane),
invite receive/accept (`rooms` 2 to 3, `No pending invites`), disconnect then
reconnect (`reconnecting` within 2 s, `running` 2 s after the server returned,
live message rendered 1 s later), and room-list restore after restart (ready
with 2 rooms in 2 s, no login). The user confirmed the stage works in practice.

### Why the committed all-rooms response observable stays

Evaluated for the same Stage 2 bullet: `RoomListService::committed_all_rooms_response()`
and the authoritative `RoomListEntriesSnapshot` are not interchangeable, so both
remain.

- `CommittedAllRoomsResponse` is a per-response *event stream* carrying
  `pos_present()` and `sequence()`. Koushi's sync observer
  (`crates/koushi-core/src/sync.rs`, `crates/koushi-core/src/sync/observer.rs`)
  uses each response to advance `last_committed_sequence` and to decide startup
  handoff evidence (`committed_response_is_handoff_evidence`: `pos_present &&
  sequence > last_committed_sequence`), which feeds `ReplacementRecoveryProof`.
  A poll of the current projection cannot express "this response, with a
  position, was committed after the previous one".
- `pos_present` does not exist on the entries snapshot at all
  (`crates/matrix-sdk-ui/src/room_list_service/all_rooms.rs`), so folding would
  add a field rather than remove one.
- Covered by `sync::tests::any_new_positioned_commit_is_startup_handoff_evidence`
  and the room-list integration tests for the committed observable
  (`committed_all_rooms_response_observable_waits_for_committed_response`,
  `committed_all_rooms_response_observable_ignores_failure_then_advances`).
- The remaining readiness surfaces keep the three concerns the Stage 2 bullet
  requires separate: connection state (`sync_service::State`), room-list data
  readiness (the committed all-rooms response plus the authoritative entries
  snapshot), and completion of the UI projection
  (`RoomListReconcileResult` and
  `project_live_entries_and_ack_if_reconciled` in
  `crates/koushi-core/src/room/list_observer.rs`). Application-level generation
  tracking (`ReplacementRecoveryProof` sequences,
  `RoomSubscriptionReconcile.generation`) is unchanged.
- `RoomListService::sliding_sync_for_testing()` stays as well: it is a test
  seam, not an unused API — the room-list integration tests need it to force a
  session expiry (`expire_session`), and this crate has no `testing` feature to
  gate it behind. (Removed by #2903 on 2027-01-02: the two tests became crate
  tests.)

## 2026-09-13: Stage 3 — shared pending redactions (restores a Stage 1 parity loss)

**What was lost:** the Stage 1 upgrade merge stopped replaying a
"redaction that arrived before its target" into the copy that upstream's
separate per-thread cache writes. `pending_redactions` does not exist upstream
at all (`git show 6602de58e:.../room/state.rs | grep -c pending_redactions` → 0);
the mechanism and its regression test were added together by fork commit
`873cbf497 fix(threads): converge aggregates across redactions`; at the
pre-upgrade pin `a04792c7a` that test carried no `#[ignore]` and its body is
byte-identical to the current one. The upgrade therefore filed a live
regression as a "known gap", which this section corrects.

**Root cause (probe-verified):** the room cache's replay replaced only the copy
`find_event` located, and `persistence.rs::find_event_relations` resolves
relations **from the store**. The per-thread cache later wrote its own
`LinkedChunkId::Thread(room, root)` copy of the target with the raw event, so a
thread/relation aggregate counted a redacted reply after a store reopen.

**Fix:** the registry moved from the room cache state to the per-room cache
internals (`CachesInternals::pending_redactions`, shared `Arc<Mutex<HashMap<OwnedEventId, Event>>>`)
so the room cache and every per-thread cache of that room see the same entries.
Both caches now redact pending targets *before* an event is inserted into a chunk
(`redact_pending_events`, sharing `RoomEventCacheState::apply_redaction_to_event`),
so the chunk item, the queued store updates and the store copy all carry the
redacted form whichever cache writes that copy. Entries are **kept** after being
applied, because a target already present in the room chunk can still be written
into a thread chunk later; the registry is bounded by the room's stored
redactions. `test_relation_aggregate_matches_after_persistent_reopen` no longer
carries `#[ignore]`.

**Verification:** `cargo test -p matrix-sdk --lib` 649 passed;
`cargo test -p matrix-sdk --features testing --test integration` 443 passed;
`cargo test -p matrix-sdk-ui` lib 387 passed / 0 ignored (was 386 + 1 ignored),
integration 213 passed / 1 ignored, plus 10. Details in the Koushi PR that bumps
the gitlink.

**Upstreaming intent:** propose as a small self-contained patch — the shared
pending-redaction registry, the pre-insertion redaction in both caches, and the
restored regression test. It follows upstream's cache layout (no re-forking of
the cache structure) and keeps all identifiers out of `Debug` output, so it
should be reviewable as an ordinary bug fix.

## 2026-09-13: Stage 3 — read-receipt structures evaluated (kept, with measurements)

Stage 3 asks for the custom read-receipt structures and incremental
notifications to be evaluated, including performance in large rooms, before
anything is replaced.

**What exists today (fork-only).** Upstream has no `ReadReceiptSnapshot` (0
occurrences at `6602de58e`) and exposes only
`EventTimelineItem::read_receipts() -> &IndexMap<OwnedUserId, Receipt>`. The fork
adds `ReadReceiptSnapshot` — a persistent `OrdMap<OwnedUserId, IndexedReceipt>`,
an insertion-order `Vector<OwnedUserId>` for the compatibility order, and a
lazily materialized `IndexMap` behind upstream's accessor — plus
`changes_since(previous)`, which reports exactly the changed, removed and added
readers (an explicit value comparison, because imbl's `OrdMap::diff` skips
shared subtrees before comparing values and therefore misses a timestamp-only
update). Consumers: `crates/koushi-core/src/timeline/receipt_index.rs`
(`ReceiptReaderIndex::update` walks only the diff, keeps a sorted reader order
with binary-search insert/remove, and invalidates/renews a `ReceiptEpoch` only
when the set actually changed) and
`crates/koushi-core/src/timeline/receipt_endpoints.rs` (endpoint projection).

**Measurements** (release build, worst case: one event with an extreme number of
readers; the per-update cost is bounded by that event's readers, which is exactly
the incrementality the index relies on):

| operation | time |
| --- | --- |
| snapshot build, 50,000 readers | 28.6 ms |
| `clone` x 1,000 | 192 us total (~0.19 us each, persistent maps) |
| `changes_since` with 1 change over 50,000 readers | 14.6 ms (O(readers)) |
| 1,000 `insert`s, then `clone` | 2.6 ms |

**Decision: keep.** Upstream offers no snapshot/diff API, so a replacement would
mean materializing and cloning the full `IndexMap` on every receipt update (the
cost the lazily built compatibility map exists to avoid) plus a full re-sort per
update in Koushi. The linear scan in `changes_since` is a correctness
requirement, not an accident, and its cost is bounded by that event's readers
(tens in practice).

**Regression test:** `large_receipt_set_reports_only_changed_readers`
(`matrix-sdk-ui`) pins the 10,000-reader diff contract, including the documented
ordering, so a cheaper-but-wrong diff fails.

**Upstreaming intent:** propose `ReadReceiptSnapshot` + `changes_since` upstream
together with this incrementality evidence; the fork patch can then be deleted at
the next SDK upgrade.

## 2026-09-13: Stage 4 — verification protections verified and made observable

Stage 4 asks to establish whether the deferred replay of verification requests
from unknown devices and the protection against repeated SAS start events are
still needed, to migrate the incoming request path if the custom subscription API
is removed, to simplify the send-delay conditions and the custom observation of
key/backup/verification state, and to add counters free of personal data that
show when these protections activate — treating "did not activate during ordinary
use" as insufficient evidence on its own.

**Findings.**

- **Deferred delivery and the SAS replay protection are still needed.** Upstream
  `6602de58e` has no `subscribe_to_incoming_verification_requests` and no
  `IncomingVerificationRequestDelivery`: it emits verification requests once, so a
  request that arrives while the sender's device keys are unknown, or that the
  application cannot yet hand to its UI, is lost. The fork's subscription is a
  single-owner, bounded lease queue: `commit()` acknowledges application and
  `Drop` returns an uncommitted request to the queue. Koushi consumes it
  (`crates/koushi-sdk/src/e2ee.rs`'s incoming-request observer drives
  `crates/koushi-core/src/account/verification.rs`). The repeated-SAS-start guard
  (`RequestState::receive_start` keeps the adopted remote SAS for the same peer,
  device and flow) likewise has no upstream counterpart.
- **No migration is possible**: there is no standard API for the incoming request
  path at this revision, so nothing is removed and the "migrate if removed"
  clause does not apply.
- **Send-delay and observation surface**: the remaining fork-added crypto items
  are load-bearing. `discard_room_key_after_member_reload`,
  `discard_room_key_for_membership_change` and `discard_room_key_with_reason` are
  called by the SDK itself (`matrix-sdk-base/src/client.rs`,
  `matrix-sdk/src/encryption/mod.rs`) and pinned by the
  `persisted_rotation_reason` tests; `current_outbound_group_session_id`,
  `receive_any_event` and `get_own_user_identity_data` are used internally or by
  the crypto tests. The private-data-free observation surface
  (`room_key_receive_counters`, `room_key_rotation_reason`,
  `set_room_key_diagnostic_observer`) stays.
- **Activation counters added.**
  `IncomingVerificationRequestProtectionCounters` counts unknown-sender
  deferrals, key-query replays, deliveries released without a commit, and
  suppressed repeated SAS starts — counts only, with no user, device, room or
  event identifiers and no content. It is exposed as
  `OlmMachine::incoming_verification_request_protection_counters` and
  `Encryption::incoming_verification_request_protection_counters`, and Koushi
  records it as the `core.verification_protection_summary` diagnostic on session
  restore (`crates/koushi-core/src/account/verification.rs`), with a test that
  the event carries no private identifiers.
- **Rare-condition reproduction tests are preserved** and now also assert that
  the protection they exercise is counted:
  `test_unknown_sender_verification_request_is_recovered_after_key_query`, the
  uncommitted-lease delivery test, and
  `test_replayed_sas_start_keeps_adopted_responder_sas`, alongside
  `test_unknown_sender_scheduling_failure_remains_retryable`,
  `test_unknown_sender_verification_request_queue_is_fifo_bounded`,
  `test_unknown_sender_verification_request_expires_before_key_query_replay`,
  `test_applied_key_query_response_is_not_failed_by_pending_replay_and_reschedules_retry`
  and `test_cancelled_post_commit_key_query_replay_remains_schedulable`.

**Upstreaming intent:** propose the bounded lease-queue subscription, the SAS
replay guard and the activation counters upstream together with these
reproduction tests; until then they stay fork-maintained and are observable in
the product through the diagnostic summary.

## 2026-09-13: Stage 3 — gap repair, thread aggregates and the event-cache state lock (evaluated)

Stage 3's remaining bullets ask for simplification/removal work that is only
allowed once upstream equivalence is established. This section records that
verification.

**Gap repair and cache restoration (bullet 1).** Compared the fork's
`crates/matrix-sdk/src/event_cache` delta against upstream `6602de58e`:
`live_tail.rs` is fork-only (380 lines, no upstream file), `pagination.rs` adds
`inspect_timeline_gaps`, `repair_timeline_gap_inner`/`_task`/`_with_projection`,
`run_backwards_once_serialized`, `pagination_operation_lock`
and the `RoomTimelineGap*` types, and `room/mod.rs` adds
`RoomTimelineSyncObservation`/`latest_sync_observation`. Upstream has no gap
inspection or repair API and no live-tail or sync-observation surface at all;
the fork's machinery is built on the standard pagination primitives rather than
duplicating them, and every added item had a consumer — Koushi through
`crates/koushi-sdk/src/timeline.rs` (`inspect_room_timeline_gaps`,
`repair_room_timeline_gap`, `refresh_room_live_tail`,
`MatrixCommittedRoomTimelineCheckpoint`). Decision: **keep** the
gap-inspection/repair and live-tail machinery — there is no upstream equivalent
to converge on, and re-expressing it on the standard focus APIs would be a
rewrite without an upstream counterpart, not a simplification.

> Superseded in part (2026-10-14, #1395). This section originally also counted
> cache-only back pagination (`run_backwards_cache_only`,
> `CacheOnlyBackOutcome`, and the SDK timeline path that called
> `run_backwards_cache_only`) as present and consumed, claimed that no dead or
> ungated test-only surface remained, and recorded `Decision: keep` for it. The
> reachability audit below found the path dead — the `cache_restore` QA lane was
> its only driver — and removed the SDK surface and the app side
> (protocol command/event, Tauri command, Core state machine, QA scenario).
> `scripts/check-retained-reachability.mjs` now fails if those symbols reappear
> in a product crate; re-entry needs a live consumer and a fresh verdict, which
> this paragraph cannot supply.

**Thread aggregates after edits, redactions and duplicate delivery (bullet 3).**
Function-set comparison of
`crates/matrix-sdk-ui/src/timeline/thread_list_service.rs` shows additions only
and no `resolve_thread_relation_aggregate` upstream, so upstream provides no
equivalent correctness and nothing may be removed:

| Risk area | Fork-only code | Regression tests |
| --- | --- | --- |
| edits | `latest_valid_replacement` | `test_relation_aggregate_preserves_original_identity_and_new_content`, `test_edit_before_original_replay_matches_in_order_aggregate` |
| redactions | `is_redaction_event`, `is_redacted_raw_event` | `test_redaction_of_latest_reply_reconciles_exact_aggregate`, `test_redaction_reconciles_all_tracked_roots`, `test_relation_aggregate_matches_after_persistent_reopen` (restored by #899) |
| duplicate delivery / batch order | `requires_full_reconciliation`, `collect_affected_roots`, `tracked_roots`, `apply_aggregate`, `aggregate_projection`, resolver gates | `test_bundled_proof_keeps_latest_and_count_until_local_count_is_proven`, `test_queued_newer_batch_wins_after_first_resolver_is_released`, `test_serial_batches_leave_the_latest_final_aggregate` |

Decision: **keep**, consumed by `crates/koushi-core/src/timeline/thread_projection.rs`
and `crates/koushi-core/src/threads_list.rs`.

**Event-cache state lock (known gap).** `EventCacheInner` owns one
`states::StateLock` (`RwLock<State>`), shared by every room and every cache kind;
each room's `Caches` receives the same lock. The write guard is taken to persist
pagination results (`pagination.rs`: read guard to build the request, network
outside the lock, write guard to store the outcome) and, for the fork's
live-tail commit, across the store writes and post-processing
(`live_tail.rs`). No network wait is performed while holding it. So the real
effect is that a cache write briefly delays reads of other rooms for the
duration of that bounded store work — not, as the earlier note in this file
claimed, for the duration of a network request. Decision: **no change** (it is
upstream's design, the effect is bounded, and a fork-side per-cache lock would
diverge from upstream); the earlier note is corrected above.

## 2026-09-15: Redacted entries retain cached notification actions

`ReadReceipts::process_event` now excludes redacted events from all counters,
while retaining their receipt-boundary identity. Cached push actions can
survive `replace_raw`; filtering only `marks_as_unread` left notifications and
mentions behind. A wrapper cannot correct SDK-owned aggregate counts without
duplicating cache ownership. This minimal fork fix is intended for upstream
submission with its production-redaction and cache-restoration regression.
See [reproduction and historical limits](2026-09-15-redacted-notifications.md).

## 2026-10-10 (#1188): upstream base moves to `matrix-sdk-0.19.1`

The vendored fork's upstream base moved from `6602de58e` (upstream `main`,
2026-09-11, crates at 0.18.0) to the `matrix-sdk-0.19.1` tag
(`b18166c68`, 2026-09-18). The merge is `6cb0a85c1` on the fork branch
`chore/upstream-0.19.1`; the pinned tip is `6b420b8b4`. Every fork topic listed
in the snapshot above survives. Eight files conflicted and were resolved to keep
the Koushi contract (search, event-cache gap repair/live tail, validated edit
selection, receipt counting, secret-storage helpers); the full list and each
resolution are in the merge commit message.

One upstream change did not preserve a Koushi requirement, so this adds a new
topic to the stack:

- `fix(ui): keep the reaction's own event id on the timeline item` (`66a32c747`,
  marker-aligned by `6b420b8b4`). Upstream 0.19.0 deleted `ReactionStatus`;
  `ReactionInfo::status` became `ReactionInfo::send_state`, and the reaction
  event's own ID — previously `ReactionStatus::RemoteToRemote(event_id)` — is no
  longer exposed anywhere public. Koushi's timeline projection publishes
  `my_reaction_event_id` so the UI can redact the user's own reaction, and the
  `RedactReaction` command validates the ID it displayed against the one it
  would redact; Element X does not need the ID because its FFI
  `toggle_reaction` adds or removes by key. `ReactionInfo` therefore gains an
  additive `event_id: Option<OwnedEventId>`, populated from the aggregation's own
  ID (`Some` for a server event, `None` for a local echo that has no ID yet) and
  included in the "already applied" identity check so a server echo replaces the
  local echo even when timestamp and send state match. No upstream behaviour
  changes. Upstreaming intent: submit as an additive accessor; the downstream
  patch retires if upstream exposes the aggregation's own ID.

Two dependency declarations in `crates/koushi-sdk/Cargo.toml` followed upstream
away from its git forks: `ruma` moved from the pinned `ruma/ruma` revision to
`0.17` and the `vodozemac` dev-dependency from the pinned
`matrix-org/vodozemac` revision to `0.11`, matching the versions the 0.19.1
crates require. Keeping the old git pins left two `ruma-common`/`vodozemac`
crates in the graph and broke koushi type compatibility.

## 2026-10-10: Redaction events retain cached notification actions

The earlier guard excluded the redacted target but still admitted the
`m.room.redaction` event itself when cached push actions requested notify or
highlight. `ReadReceipts::process_event` now excludes both from counters while
keeping their receipt-ordering identities. This SDK-owned cache aggregate cannot
be corrected through the public wrapper without duplicating receipt accounting.
The minimal fork patch is `1298b0c07` on
`codex/ignore-redaction-notifications`, intended for upstream submission alongside
the earlier redacted-target fix. A RED-then-GREEN regression checks notification
and mention removal, preservation of a subsequent unread message, and a receipt
on the redaction itself. This independently reproduced defect does not establish
the cause of an intermittent application badge that cleared after restart.

## 2026-10-09: the #1150 search/index revision lands on the fork's `main`

Fork PR #19 (`feat/1150-literal-bounded-search`) was the SDK half of #1150 and
#1157: literal bounded-cursor search over raw and normalized text, and the
cache-only resolved reader. It had never been merged to the fork's `main`; the
client pinned it through the throwaway integration branch
`integration/1157-burndown` at `55e51ffe8`, which also carried the clippy
follow-up that #19's own head (`7ad7ee4e8`) lacked plus the #1146 and #1176
topic branches.

Fork PR #20 merged `integration/1157-burndown` into `main`. Fork `main`'s tree
equalled the merge base (`669834a55`), so the merge was purely additive:

| revision | tree |
| --- | --- |
| fork `main` before (`be17c637`) | `f64897ea` |
| merge base (`669834a55`) | `f64897ea` |
| previous client pin (`55e51ffe8`) | `f91ad0b6` |
| fork `main` after (`f5d8028e0`) | `f91ad0b6` |

Local verification of the merged revision, in a `/tmp` target directory:
`matrix-sdk-search --lib` 41 passed; `matrix-sdk --lib --features
experimental-search search_index::tests` 20 passed; `matrix-sdk-ui --lib` 391
passed; `clippy -p matrix-sdk-search -p matrix-sdk -p matrix-sdk-ui --features
experimental-search --all-targets` exit 0 with warnings only. Fork CI is not a
usable gate: `main` before the merge already failed the same check names
(`cargo-deny`, `Lint`, `msrv`, `All crates`, several benchmarks, coverage), and
the merge introduced no new failing check name.

The client's `vendor/matrix-rust-sdk` gitlink and `THIRD_PARTY_NOTICES.md` now
name `f5d8028e0`, so the vendored revision is once more a commit on the fork's
maintained `main` rather than a scratch integration branch.

## 2026-10-07: Explicit redaction proof for Files metadata (#1150)

This section and the ones that follow share one governing invariant: **what
search verification reads must equal what the SDK timeline actually renders.**
Every fork change below is retained only because it closes a concrete breach of
that invariant (or because an undecryptable event must mean unknown rather than
invalid); anything that does not serve it is not part of the patch.

The existing shared pending-redaction registry (Stage 3 above) was reconstructed
from storage but not updated by live room redaction processing. A redaction for
an absent target was therefore forgotten until a reopen; a later cached replay
could remain unredacted. The actual room `handle_sync` regression test reproduces
this without a reopen. Live processing now remembers the committed redaction
before the absent-target return, reusing the same encrypted-store-backed registry.
A separate reconstruction test verifies proof after reopening with an absent
target. No second registry or first-party body store is added.

Files mutation admission needs positive redaction evidence even when an edit
exists only in a focused timeline or bundled relation. Public `find_event` cannot
provide that (and suppresses some storage errors). The minimal fork accessor
`RoomEventCache::redacted_event_ids` checks requested IDs under one room-state
guard, using a single pending-registry snapshot and fallible cached-event reads.
Missing events are not proof; malformed cached events and storage errors remain
errors. Existing `find_event`/`find_event_with_relations` and cached-content
resolution now propagate backend read errors instead of reporting absence. The
regression closes an encrypted SQLite backend while holding the store lease:
the loaded root and its redaction proof still succeed, but the relation read and
content resolver fail, then recover after reopen. Index deletion now removes
both primary and deletion-key terms, including a committed edit redacted by its
own ID; committed and same-batch regressions cover it. Core/adapters, not the
SDK, own Files policy, retry bounds and failure settlement. SDK resident registry/index allocations are distinct from the
first-party zero-history-body budget; entries remain necessary for later thread
copies as explained above.

Acknowledged indexing likewise propagates cache-preparation failures through
`IndexError::EventPreparationFailed`, without copying raw cache errors into its
public error. Bulk preparation collects every fallible result before executing
any index operation, so a failed relation lookup cannot become a successful
empty acknowledgement or a partially committed page. The encrypted SQLite
regression exercises single and bulk acknowledgements, a separately preparable
sticker in the failing batch, and recovery after reopening.

SDK timeline edit selection also used arrival positions (or the bundled root's
position), then validated only its chosen edit. The indispensable correction
validates each remote candidate before choosing the greatest raw
`(origin_server_ts, event_id)`, preserving local-echo priority and existing edit
application. Display timestamp clamping remains unchanged; it must not collapse
distinct future edit timestamps into an event-ID tie. Production timeline tests
cover older bundles, both equal-timestamp arrival orders, and invalid newest
sender/type/plain-over-encrypted edits queued before their target, checking both
content and edit identity. Obsolete bundle-owner/position bookkeeping is removed.
The thread-list selector still uses bounded timestamps; this inherited ordering
defect is flagged for upstream follow-up, not silently fixed in this slice.

Bundled-only replacements were also lost by ordinary sync persistence and could
publish an unresolvable child-primary search candidate. The narrow correction
retains only `unsigned.m.relations.m.replace` and its child-specific encryption
metadata in the existing SDK root envelope, still discarding mutable thread and
other relation summaries. A shared bundled-event constructor exposes that
candidate without borrowing root encryption proof. The cached resolver compares
it with ordinary replacements using full validity and raw timestamp ordering,
excluding UTD and positively redacted children. It prefers the loaded root's
latest envelope over the storage-only relation lookup's root.

Index preparation uses child-primary identity only when the decoded cached child
can route resolution to its canonical root; missing/UTD/redacted/malformed or
wrong-target children use a root-primary document. Both preparation paths reuse
`Edit(root, document)`, including ordinary root refreshes: `Add` would silently
retain old terms when a root-primary edited document reverted after a positively
redacted edit. Production regressions resolve the actual literal cursor ID,
replace existing root documents, and cover same-ID UTD children, absent-child
redaction and encrypted SQLite envelope save/reopen. Synthetic encryption
metadata fixtures do not establish real key exchange or decryption. This does
not add a schema, history store, child materialization or atomicity guarantee.

Duplicate syncs are handled by the same invariant rather than by new storage. A
same-ID re-delivery may not replace decodable content, nor a decodable bundled
replacement, with something undecodable; a positively redacted root is never
revived by its unredacted re-delivery; and only a strictly newer, valid bundled
replacement is admitted. Refresh goes through the existing sanitizing,
index-notifying update path, so it neither bypasses the relation narrowing nor
leaves the search index unaware. Three production regressions (redacted root,
bundleless mixed-batch duplicate, invalid newer replacement) fail without these
guards.

Known boundaries of this slice, stated rather than assumed:
- When the last applicable edit is redacted, the cache resolver reverts to the
  original content (the specification's outcome) while the timeline keeps the
  edited item, which is an explicit upstream `TODO` in the un-edit path. Search
  therefore follows the specification rather than the stale render; the two are
  not equal in that one case and this fork does not implement the upstream TODO.
  Approved for M2: reverting to the timeline's stale edited render would index
  content the current edit resolution no longer selects, and the engineering
  rules require redacted edits to stay out of the index.
- Applying an edit overwrites the timeline item's encryption proof with the
  edit's, so the selector's validity gate can reject a plaintext replacement
  after a plaintext root already received an encrypted edit. The cache validator
  uses the original root's proof and accepts it. This needs an original-root
  encryption provenance tracked by the timeline item; it is left as an upstream
  follow-up instead of widening this slice.
  Approved for M2: search verification reads `resolve_cached_message`, i.e. the
  SDK store's resolved content, which this cache validator resolves against the
  original root's proof and with the specification's sender/type checks. The
  mismatch therefore surfaces as an upstream timeline *rendering* defect (a valid
  newer plaintext edit is not applied to the item), not as search publishing
  unverified or redacted text. Adding original-root provenance to the timeline
  item is a public-contract change in the vendored fork and stays out of this
  slice.

Upstreaming intent: submit the absent-target regression/fix, positive-evidence
accessor, acknowledged-preparation failure propagation, bundled-candidate
retention/addressability and timeline edit selection correction alongside the
existing shared-redaction patch. The checked-out fork is
pinned by the app gitlink; fork PR #19 remains a separate, unmerged decision.

## 2026-10-01: Reject partial `/keys/query` results for user identity

A successful HTTP response may list the contact's homeserver under
`get_keys::v3::Response::failures`. The SDK applies that same response to the
OlmMachine, but `request_user_identity` previously ignored the partial failure
and returned the cached identity as if fresh. It now returns
`Error::UserKeyQueryFailure` when the queried user's server appears in that
response. This keeps the freshness decision attached to the response that
updates the store, avoids a second racy query, and matches the method's
up-to-date guarantee.

Koushi maps the error to a network failure for contact-security reads and
verification, own-user SAS requests, and current-device trust rechecks; other
identity-query consumers fail closed as `Unknown` or `IdentityRequest`. It no
longer issues an independent freshness probe in
`crates/koushi-sdk/src/contact_security.rs`. Regressions:
`partial_key_query_failure_does_not_project_stale_verified_identity`,
`keys_query_failure_for_the_contact_server_is_not_a_fresh_retrieval`, and
`partial_keys_query_failure_is_network_for_own_user_sas`, plus the current
trust-recheck classifier test and AccountActor delayed-query
responsiveness/cancellation tests in
`crates/koushi-core/src/account/contact_security_tests.rs`.

**Upstreaming intent:** submit the small SDK behavior fix and regression to
matrix-rust-sdk; keep the downstream patch only until the upstream API has the
same failure semantics.

## 2026-10-11: #1344 owner-side retention counters

Koushi issue #1344 (resident-memory audit) needs to attribute live bytes to
owners before ratifying retention budgets. This fork patch adds content-free,
observation-only owner-side counters; no eviction, no writer budget change, no
reclamation.

- `matrix-sdk-common::linked_chunk`: `LinkedChunk::memory_stats()` counts
  resident chunks/items/gaps **without initializing the lazily created
  sentinel chunk** (`chunks()`/`rchunks()` do initialize it). Diagnostic
  sampling never mutates the structure.
- `matrix-sdk-search::encrypted::EncryptedMmapDirectory`: optional shared
  `DecryptedFileAccounting` (live len/capacity tracked through a
  `StableDeref` owner stored inside `OwnedBytes`, so readers that convert to
  `OwnedBytes`, such as a Delete file read into an `AliveBitSet`, keep the
  allocation charged; lifetime transfer totals for `open_read`/`atomic_read`;
  `atomic_read` bytes are caller-owned and transient). Threaded by
  `EncryptedPhysicalRoomIndexBuilder`; `open_or_create_with_accounting` is
  additive, existing callers keep the plain path.
- `matrix-sdk-search::index::RoomIndex::has_active_reader()` observes the
  cached `IndexReader` without initializing it.
- `matrix-sdk::search_index::SearchIndex::diagnostics()` →
  `SearchIndexDiagnostics` (rooms / rooms with an active reader / opened and
  decrypted totals / live decrypted len and capacity).
- `matrix-sdk::event_cache::EventCache::memory_diagnostics()` →
  `EventCacheMemoryDiagnostics`: an in-memory-only aggregate of resident
  room-timeline linked chunks (rooms / chunks / events / gap chunks /
  zero-subscriber rooms, incl. those with resident events). It reads the
  process-local state lock directly and never acquires the cross-process
  store lock, so a dirty store cannot trigger a reload that unloads and
  re-hydrates history while sampling. Scope is room-timeline linked chunks
  only; thread/pinned/event-focused caches are separate owners.

Fork branch `fix/1344-owner-counters` (commit `81ae185f5`). Delivered through
the app's #1344 diagnostic export as `core.search_retention` records.

## 2026-10-14 (#1395): retained-customization reachability audit

The inventory above was written so "later stages can judge a removal without
re-deriving the usage", but the cache-only anchor-restore entry still named a
call site (`navigation.rs` `live_restore_from_cache`) that no longer had a
product consumer: the renderer transport that invoked `restore_timeline_anchor`
was deleted on 2026-06-30, and only a headless QA scenario kept the chain
compiling. A name-level scan had rated it `prod=1` because the unreachable
handler still existed. Every other entry was therefore re-derived from the
public surface it exposes to its consumer, not from the recorded call site.

| Entry | Public surface checked | Verdict | Evidence |
| --- | --- | --- | --- |
| ngram / CJK search | `encrypted_directory_ngram`, store kinds, CJK candidates | used | `crates/koushi-sdk/src/search.rs`; `search_crawler` / `edit_redact_search` QA |
| Event cache: gap inspection / repair | `inspect_room_timeline_gaps`, `repair_room_timeline_gap` | used | `crates/koushi-sdk/src/timeline.rs`; `#1392` idle-sync gap-inspection lane |
| Event cache: live-tail refresh | `refresh_room_live_tail` | used | `crates/koushi-sdk/src/timeline.rs`; timeline QA lanes |
| Event cache: sync observation | `MatrixCommittedRoomTimelineCheckpoint` | used | `crates/koushi-sdk/src/timeline.rs`, `crates/koushi-core/src/timeline/manager.rs` |
| Event cache: cache-only back pagination | `run_backwards_cache_only`, `live_restore_from_cache` | **dead → removed** | no renderer or Core caller; `cache_restore` QA was its only driver. Fork PR [#24](https://github.com/shinaoka/matrix-rust-sdk-work/pull/24) removed the SDK surface; #1395 removed the app side (protocol command/event, Tauri command, Core state machine, QA scenario). |
| Redaction replay | `pending_redactions` | used (SDK-internal consumers) | search index and thread aggregates read through the store |
| Room subscriptions | `reconcile_room_subscriptions_with_generation`, `RoomSubscriptionCheckpoint` | used | `crates/koushi-core/src/timeline/residency.rs`; `room_space` / `invites_dm` QA |
| Encryption sync readiness | `EncryptionSyncReadiness` (the guard is SDK-internal plumbing) | used | `crates/koushi-core/src/sync.rs`, `crates/koushi-sdk/src/sync.rs` |
| Timeline lazy reveal | `live_lazy_paginate_backwards_with_reveal` | used | shared `paginate_backwards` reveal path; ordinary pagination depends on it |

Fork patch surfaces: the marker grep (`Matrix desktop fork patch surface`) and
this inventory were cross-checked. `CacheOnlyBackOutcome`,
`RestoreFromCacheOutcome`, `run_backwards_cache_only`, `live_restore_from_cache`
and the internal `reveal_lazy_items` helper existed only for the removed path
and are gone; the retained markers all name a surface with a live consumer.

Tauri commands: all 236 commands registered at the time of the audit in
`apps/desktop/src-tauri/src/lib.rs` were checked against `apps/desktop/src`.
Two had no renderer caller; both were recorded as verdicts and removed by
#1409, leaving 234:

| Command | Verdict | Note |
| --- | --- | --- |
| `refresh_pinned_events` | **dead → removed by #1409** | no `apps/desktop/src` reference; the pinned-event projection refreshes itself. `RoomCommand::RefreshPinnedEvents` and its Core handler went with it; the sync-driven `RoomMessage::PinnedEventsChanged` refresh stays. |
| `toggle_reaction` | **dead → removed by #1409** | the renderer uses `send_reaction` / `redact_reaction`. `TimelineCommand::ToggleReaction`, its Core handler and the manager route went with it; the SDK's `Timeline::toggle_reaction` stays as the delegation behind send/redact. |

Re-entry point for offline deep-anchor restore: if the product later wants
"open a Room at a months-old event, offline and fast", the removed path was
`Timeline::live_restore_from_cache` (live lazy reveal, then
`RoomPagination::run_backwards_cache_only` chunk-by-chunk with
`anchor_present`, `reached_start` and `hit_gap` in the outcome), driven by
`TimelineCommand::RestoreTimelineAnchor` with `max_batches` / `event_count` and
settled by `TimelineEvent::AnchorRestoreFinished(status)`. The
`cache_restore` QA scenario and its `CACHE_RESTORE_*` constants recorded the
fixture shape (deep warmed rooms, blocked network, bounded backward-paginate
cycles, shallow room proving the lazy in-memory reveal). This removal is a
deliberate deferral, not an oversight.

Mechanical guard: `scripts/check-retained-reachability.mjs` fails CI when a
manifest entry's recorded consumer disappears, when a registered Tauri command
has neither a renderer caller nor a recorded renderer-less verdict, or when a
removed surface reappears in `crates/` or `apps/`.

## 2026-10-16 (#1462): late-decrypted in-room verification events

Upstreamable bug fix, no new public surface. Sync feeds an in-room
verification event to the verification machine only when it decrypts on the
first attempt (`response_processors::verification::process_if_relevant`). If
the room key arrives later, R2D2 resolves the UTD for display and nothing else
sees the event, so the recipient never gets an actionable request. With
Simplified Sliding Sync the room key (on the `encryption` connection) and the
room event (on the room-list connection) race on independent long-polls, so
this happens in practice.

`event_cache::redecryptor::retry_decryption_for_events` now feeds resolved
in-room verification events (the same selection as `process_if_relevant`,
honouring `handle_verification_events`) to `receive_verification_event` before
it publishes `RedecryptorReport::ResolvedUtds`. The machine's timestamp check
still drops requests resolved long after they were sent. Covered by
`test_redecryptor_feeds_late_decrypted_verification_request`.

Fork branch `fix/1462-late-decrypted-verification` (commit `5b6c8738d`).
Koushi surfaces the request from the `ResolvedUtds` report because SDK event
handlers do not fire for redecrypted events.

## 2026-10-27: tantivy 0.27 dependency bump for RUSTSEC-2026-0391

Dependency-maintenance delta, no SDK source change. `matrix-sdk-search` pinned
`tantivy 0.26.2`, which pulls `tantivy-sstable 0.7` and therefore `zstd 0.13.3`.
RUSTSEC-2026-0391 ("Data from an abandoned stream leaks into the next stream on a
reused context") covers `zstd 0.13.2..0.14.2`, and the only fixed release is
`0.14.3`; `tantivy-sstable 0.7` requires `zstd ^0.13`, so no lockfile update in a
consuming workspace can clear it. `tantivy 0.27` pulls the 0.27 family
(`-sstable`, `-columnar`, `-bitpacker`, `-common`, `-stacker`), which requires
`zstd ^0.14` and resolves to 0.14.3.

Fork branch `chore/tantivy-0.27` (PR shinaoka/matrix-rust-sdk-work#29, commit
`8d05a4a7f`). The change is one requirement line in
`crates/matrix-sdk-search/Cargo.toml`; the crate compiles unchanged against 0.27.

- On-disk index compatibility: `INDEX_FORMAT_VERSION` is 7 in both 0.26.2 and
  0.27.0 and `INDEX_FORMAT_OLDEST_SUPPORTED_VERSION` is 4 in both, and
  `tantivy-sstable`'s `SSTABLE_VERSION` is 3 in both. An index written by
  tantivy 0.26.2 (footer `index_format_version: 7`) opens, searches, and returns
  stored fields under 0.27.0.
- Tokenizer semantics: 0.27 replaces `rust-stemmers` with `frostem`. This crate
  registers only the `default` and `matrix_ngram_1_*` tokenizers and no stemmer
  filter, so the swap cannot change its terms or queries.
- Upstream `matrix-org/matrix-rust-sdk` `main` still pins `tantivy = "0.26.2"` and
  has no issue or PR for this advisory, so this is an explicit fork delta.
  Upstreaming intent: drop it as soon as upstream moves to 0.27; it is a
  one-line requirement bump and rebases trivially.

## Focused navigation build diagnostics (2026-10-28)

The public timeline builder exposes only total build latency. It cannot separate
waiting for the per-room focused-cache lock, the shared state/store lock, and
fetching/preparing `/context`. Add an opt-in task-scoped observer in the SDK;
Koushi scopes it around each focused build and records the actor generation.
Stages emit start and terminal outcome (success, failure, cancellation) plus
elapsed milliseconds. No Matrix identifiers, content, URLs or errors are exposed.
`context` measures the paginator operation, including SDK response processing;
it is not a pure HTTP wire-time measurement. `cache_initialization` includes
state-lock and context time; nested durations must not be added together.
The observer is synchronous and must not block or panic. It does not propagate
to spawned tasks or change cache ownership, requests, or cancellation behavior.
Upstream intent: propose opt-in construction timing hooks once useful stage
boundaries have been confirmed. Existing public APIs cannot observe these waits.

## 2026-10-30 (#1637): invite acceptance survives a join seen by sync first

Upstreamable bug fix, reported upstream as matrix-org/matrix-rust-sdk#7385.
`Client::join_room_by_id` reads the inviter before `/join`, but
`BaseClient::room_joined` stored the MSC4268 pending key-bundle acceptance only
while the room was still `Invited`. When the sync response carrying our own join
is processed between the `/join` request and `room_joined`, which is common on a
slow client with Simplified Sliding Sync, the room is already `Joined`. The
acceptance is then dropped, and a deferred history bundle is never imported. The
`history_key_recovery_window` nightly scenario failed on every hosted-runner run
because of this.

- `BaseClient::room_joined` is unchanged.
- New `BaseClient::room_joined_after_invite(room_id, inviter)`. The caller
  asserts it saw the invite before joining. Under the state-store lock, it
  records the acceptance when the room is `Invited`, or when it was already known
  and has since been marked `Joined`. It records nothing for a room unknown
  before the call.
- `PreJoinRoomInfo` records the room the inviter was read from.
  `finish_join_room` uses that inviter, for the acceptance and for
  `maybe_accept_key_bundle`, only when the join response names the same room.

Fork PR shinaoka/matrix-rust-sdk-work#32. The gitlink points at the fix branch
head `d46fdfb2c`, which is based on the previous pin `0939d9d69` and is reachable
from the fork's `main` through merge `ddbb33352`. Fork PR #31 is already
included: its head is the previous pin `0939d9d69`, so its merge adds no files.
Tests: sync v2 and Sliding Sync race tests and a
negative test in `matrix-sdk-base`, plus mock-server race and room-mismatch tests
in `matrix-sdk`. Drop the delta when upstream ships an equivalent fix for #7385.

## 2026-10-30 (#1636): a left room revived by an in-flight sync response

`Room::leave` marks the room `Left` (`BaseClient::room_left`) once `/leave`
returns. A Simplified Sliding Sync response that was already in flight can list
the room without our membership. The MSC4186 processor defaulted every
non-invite room to joined, so it revived the room. The server does not send the
leave again, so it stayed joined. On Synapse, a Space left together with chosen
child rooms kept the Space or a child in the room list for over 90 s
(`space_leave_children`). A local probe confirmed the path: in the failing run,
a `Left` room arrived with no own-membership state event and ended `Joined`.
Passing runs only showed left rooms arriving with their own leave event.

Fork PR shinaoka/matrix-rust-sdk-work#33 (merge `401be3df7`) adds a
non-persisted `RoomInfo::left_locally`, set by `room_left` and cleared by any
state change or by our membership in `required_state`. `membership()` keeps such
a room left when the request asked for our membership (`$ME`, our user id or
`*`). A rejoin always arrives as our join membership in such a request. Without
that request, the old default applies.

Known limits, unchanged by the patch: a stale response that carries our *old*
join event still re-joins the room, because membership presence cannot tell it
from a genuine rejoin; and forgetting the room drops the marker. Upstream
intent: report it as the leave-side twin of matrix-org/matrix-rust-sdk#7385,
where the ordering question (event identity or request generation) belongs.

## 2026-10-31 (#1677): upstream main reconciliation

The SDK update preserves both parents and their history:

- Original integration base: `401be3df774170499be743de26bdd88c1cb58f56`.
- Koushi main's fork pin at that time: `292b89c4500cff6bdbcaac4770cff36a14714076`.
- Upstream `matrix-org/matrix-rust-sdk` main: `d477953d60c7aaddfd5d10c181f9d47c661290cd`.
- History-preserving upstream merge: `daeb92176671a2f14c090ce048a9997936abb867`.
- New gitlink: `1c669ef107eba11b395efa275ed4f615a94c7c3b`, which also merges
  the current fork's covering-thread-receipt correction. Its public/private
  receipt, later-reply and pagination-only assertions are retained; only the
  automatic-cache and test-user APIs needed mechanical adaptation. All 25 SDK
  thread-cache integration tests pass on the combined revision. The unused
  search dependency and its lockfile entry remain removed.
- The merge brings 486 upstream-only commits into the fork, whose previous
  head had 214 fork-only commits; 40 paths initially conflicted.

The merge adopts upstream's automatic Client event-cache construction and
session-activation redecryptor startup. Koushi's existing availability adapter
checks for a cache rather than starting it. Required cache operations propagate
existing failures; optional room-summary enrichment remains optional. Room,
thread and event-focused cache creation and their subscriptions remain separate
from Client startup. See the [SDK Event Cache Lifecycle contract](../architecture/overview.md#sdk-event-cache-lifecycle).

Retained behavior includes committed-response/checkpoint ordering, restoring
Sliding Sync positions with subscriptions, cancellation-safe room/focused-cache
publication, late-decryption counters/reports and verification delivery,
pending redactions, bundled replacements, receipt boundaries, membership
provenance, stock outbound pre-share with secure-backup admission, bounded
search opening/batching/literal cursors, and the encrypted-index format and
passphrase behavior. Wrong-password opening remains non-destructive.

Superseded deltas are removed rather than reintroduced as compatibility paths:
manual Client-cache startup/subscription state, the local `left_locally` guard
(upstream preserves known membership without explicit own-membership evidence),
and duplicate constructor bookkeeping covered by upstream initialization. A
disabled cache now makes cached-message hydration return an existing cache
error, not `Ok(None)` that could silently discard a search candidate. No new
public DTO, cache-startup shim or notification owner is introduced.

SDK validation is scoped to the eight Koushi-used crates: `matrix-sdk`,
`matrix-sdk-base`, `matrix-sdk-common`, `matrix-sdk-crypto`, `matrix-sdk-search`,
`matrix-sdk-sqlite`, `matrix-sdk-store-encryption` and `matrix-sdk-ui`, with
Koushi's encryption/search/SQLite/testing feature set. The initial combined
lib/integration run passed 3,349 tests (4 ignored), and doctests passed 284
(4 ignored); strict clippy, rustdoc warnings, scoped fmt and staged whitespace
checks passed. Independent review found one disabled-cache hydration issue;
its compiled regression failed before the fix, then the affected SDK suites
passed 791 unit and 488 integration tests with strict clippy/rustdoc/fmt green.
Unused FFI/labs/IndexedDB targets were not built or claimed as validated.
The repository's dependency audit also found upstream's now-unused `once_cell`
search dependency; removing it passed 50 search tests, 2 doctests, strict
clippy/rustdoc and the dependency audit, without a dependency addition.

First-party integration is not publishable yet. Cache availability/persistence
(4 tests), session-bound password/OAuth reset authentication (2 tests), and Core
cache admission/restore (2 tests) pass. Avatar owner tests (19) and mutation-lane
tests (13) retain their existing assertions: fixtures now explicitly consume the
cache-admission diagnostic and match their actual synthetic access token.
SDK-only aggregate QA passes on both disposable Tuwunel and Synapse; each run
creates one room and one Space, joins two rooms, and sends/receives two messages.
Workspace/QA-bin strict lint, release and stack-budget lint, the three 512 KiB
worker-stack tests, the leaf wasm build, and license/dependency audits pass.

The earlier fresh-account admission failure is resolved by the existing
missing-identity bootstrap exception, not a new admission policy. The existing
authoritative identity request now returns identity classification separately
from the unchanged SDK trust verdict. Successful genuine absence can enter
mandatory bootstrap only after the current-generation restricted-sync fence;
existing identity, query failure and stale results do not authorize bootstrap.
The stale projection-acknowledgement correction also preserves a newer pending
trust transition. No `Unknown`-to-`Unverified` shim, weakened admission assertion
or upstream safety-logic rollback is included.

After integrating Koushi main through `ce25e243`, the CI-excluded workspace
tests, all documented strict clippy groups, stack-budget tests, formatting,
desktop tests (2,362), typecheck, lint and secret scan passed with the intermediate
SDK pin `b25e9df403aa76425703b3fa7806530eacaec2f0`. A fresh feature-unified
workspace run passed 4,616 tests (16 ignored). Affected gates must finish again
on the combined SDK revision before publication. Tuwunel aggregate and both SDK smoke lanes pass. Synapse Core
aggregate still fails waiting for the room-people structured mention receiver:
`undecryptable_seen=false sync=reconnecting session=ready`. Its server log has
no `AssertionError`, so the earlier Synapse assertion is not an established
cause of this attempt. Both-server Core QA is not green.

SDK reconciliation now preserves both the receipt fix and the upstream merge
as ancestors of the combined gitlink above. Publication remains blocked on
Synapse Core QA, the final combined-state gates and integrated post-review;
no final PR or merge is claimed. Cold-room retirement and child-task teardown
remain parked; this merge does not claim to solve those ownership boundaries.

## 2026-11-12 (#1871): Element Desktop key import is renderer-less until Phase B

No SDK customization: the work is a Koushi desktop adapter plus a reuse of the
public `import_room_keys` path. It does add two Tauri commands that no renderer
calls yet, so they are recorded here instead of being silently registered — the
exact shape the reachability guard exists to catch.

| Command | Verdict | Note |
| --- | --- | --- |
| `migration_detect_sources` | **renderer-less in Phase A** | Reports local Element Desktop / Element X sources. Phase A is engine and IPC only; the settings surface that asks "move keys from another app?" is Phase B and becomes its caller. |
| `migration_import_element_desktop` | **renderer-less in Phase A** | Drives Element Desktop's own `exportRoomKeys()` over a loopback Chrome DevTools port and hands the staged keys to `AccountCommand::ImportMigratedRoomKeys`. Same Phase B caller. |

Both are exercised by `koushi-migration` tests and by the
`koushi-sdk` staging-import test in this change, so they are live code with a
missing UI, not dead code. Removal condition: the Phase B settings surface calls
them (then delete these two entries from
`scripts/check-retained-reachability.mjs`), or Phase B is abandoned (then delete
the commands and the adapter module).

Element X's `matrix-sdk-crypto.sqlite3` is not read at all: every value in it is
encrypted under a passphrase the app keeps in its own keychain, so it is
detected and reported as unimportable. See
[element-key-import.md](../architecture/element-key-import.md).

## 2026-12-02 (#2226): a rate-limited login no longer retries to a timeout

Upstreamable API addition. `LoginBuilder::send()` hard-codes
`RequestConfig::short_retry()`, and the retry loop honours
`RetryKind::Transient { retry_after }`. A homeserver that refuses a password
login with `M_LIMIT_EXCEEDED` and a long `retry_after_ms` therefore kept the
caller asleep for minutes; Koushi's login attempt only ever surfaced a
transport timeout instead of the typed refusal.

`LoginBuilder::request_config()` is additive: callers that treat login as one
interactive attempt pass `RequestConfig::new().disable_retry()` and receive the
`FromHttpResponseError` immediately. The default remains
`RequestConfig::short_retry()`, so no existing behavior changes. Koushi also
carries the server's `retry_after` to the UI as whole seconds
(`AuthFailureDetail::retry_after_secs`), so a rate-limited login is reported as
`RateLimited` with the wait, not as a timeout.

Fork PR shinaoka/matrix-rust-sdk-work#40 (commit `e976e423d`, merged as
`5fc8788c2`). Regression: `login_rate_limit` in `crates/koushi-sdk/tests/sdk`
forces a 429 `M_LIMIT_EXCEEDED` with `retry_after_ms` and asserts one login
request and a typed `PasswordLoginError::Auth` detail. Upstreaming intent:
propose the setter as-is; it is a one-method API addition with no behavior
change for existing callers.

## 2026-12-09 — Search reads on live messages and catch-up

The SDK live indexer can commit a message before Koushi's history crawler
acknowledges the same root. The search fork now writes canonical root
replacements directly with Tantivy's primary and deletion terms. A bounded
per-room record of recent root fingerprints lets a replay acknowledge an
identical document after verifying an opaque commit nonce under the writer
lock. Child edits and mixed operations retain their existing reconciliation
path. This change preserves the encrypted index format and existing stores.

In a single-room encrypted 2–4-gram index seeded with 32,768 synthetic
documents, a standalone SDK probe submitted four arrivals twice each to
reproduce the write pattern. It required four commits instead of eight. On copies of the same index the writes decrypted
277,095,885 bytes, down from 1,108,125,149. The maximum tracked capacity
of live decrypted component buffers fell from 186,390,528 to 93,192,192
bytes. Read traffic for queries was excluded.

The Core regression exercises a real catch-up page after the SDK has already
made its new event searchable. The SDK tests cover ordered changes to a root
and invalidation by a second writer. The optimization can be proposed upstream
at the room-index layer independently of Koushi's crawler. [SDK PR 41](https://github.com/shinaoka/matrix-rust-sdk-work/pull/41)

## 2026-12-13 — Encrypted search merge memory

The room writer now uses one Tantivy indexing worker per writer with the
existing 50,000,000-byte budget. Multiple workers can flush multiple segments
from one batch, which adds work under the two-segment merge policy. This
does not serialize different rooms or disable background merges. After MAC
verification, encrypted reads also allocate the exact CTR plaintext length
instead of growing a vector through EOF. The file format is unchanged.

A macOS standalone probe linked the CI-profile search SDK and copied the
same encrypted, single-segment 10,000-event room for each run. It submitted
1,000 synthetic RoomIndexOperation::Add entries through bulk_execute with 2–4-grams.
The table shows two runs per variant. The probe sampled process footprint
and the number of .store files every 10 ms through the write and merge wait,
excluding the subsequent query. It sampled live decrypted capacity every 2 ms.

| Variant | Peak footprint (MiB) | Peak live capacity (MiB) | Max .store files |
| --- | --- | --- | --- |
| Original | 60.94 / 62.69 | 25.50 / 25.75 | 8 |
| Exact allocation | 65.30 / 61.44 | 22.19 / 22.12 | 8 |
| Exact allocation and one worker | 43.78 / 42.56 | 21.78 / 21.78 | 3 |

All runs ended with one .store file, zero tracked live bytes and 11 expected
search hits spanning both batches. File counts include transient outputs.
The allocation change alone did not reliably lower physical footprint.
These samples cover a single isolated SDK process. Larger initial imports
may trade indexing parallelism for fewer merges.

### Scaling to one million events

The follow-up used an optimized macOS SDK probe with one encrypted room,
2–4-grams, sequential unique IDs and mixed Japanese, English and synthetic
hex strings. Each operation started a fresh process. The figures below are
single-run per-process lifetime peak physical footprints from proc_pid_rusage
and sampled live decrypted capacities (2 ms). Queries ran separately.
Some probes ran concurrently. Timings and peak values depend on the host,
text distribution, batch size and segment layout.

For explicit compaction, the probe opened a copy of the room and asked
Tantivy to merge all searchable segment IDs, without inserting new events.

| Events | Input segments | Peak footprint (MiB) | Peak decrypted (MiB) |
| ---: | ---: | ---: | ---: |
| 100,000 | 2 | 92.70 | 83.52 |
| 501,000 | 4 | 358.88 | 338.20 |
| 1,000,000 | 4 | 666.66 | 629.94 |

Each merge left one segment and zero tracked live decrypted bytes.
A marker every 1,000 events produced 100, 501 and 1,000 hits respectively.
During initial loading via Add in 100,000-event increments after the first
100,000, the highest observed write peak was 850.52 MiB at 600,000 events,
when all segments coalesced. The last write to one million peaked at 760.80 MiB.

The earlier small probe used Add, which opens an index reader in bulk_execute.
Ordinary message roots use Edit with both IDs equal to the root. The second
probe submitted 1,000 fresh IDs via this path at each checkpoint.

| Existing events | Peak footprint (MiB) | Peak decrypted (MiB) | Automatic merge |
| ---: | ---: | ---: | --- |
| 10,000 | 37.88 | 11.79 | 10,000 + 1,000 |
| 100,000 | 107.16 | 58.47 | 13,298 + 1,000 |
| 1,000,000 | 494.45 | 346.23 | None |
| 1,001,000 | 590.20 | 346.23 | 1,000 + 1,000 |

On a compacted one-million-event snapshot, inserting 1,000 unique roots
without a merge peaked at 586.06 MiB. Omitting the pre-add remove in a
disposable control build reduced this to 24.05 MiB. Both returned 1,001
marker hits. The removal is required for replacement and replay semantics.
Any fast path needs proof of absence or an equivalent deduplication mechanism.

### Proving fresh IDs before appending

Under the Tantivy writer lock, check primary and original event IDs against
the two STRING dictionaries in each segment's Terms component. A negative
lookup across all segments permits skipping the replacement delete once.
A repeated root in the batch, retry, dictionary error or existing term falls
back to replacement. A pure Add batch can also bypass its reader when all
IDs are distinct, self-rooted and absent. Mixed operations retain the normal
reader path. No persistent cache, migration or new index format is needed.

A second optimized SDK probe built one million synthetic events in ten
100,000-event batches. It cloned the same four-segment snapshot and a
compacted version for each comparison. Both versions included the earlier
single-worker and exact-size changes. Each row is a single macOS process
peak in MiB. Queries ran in fresh processes. No merge occurred in these writes.

| Operation | Existing segments | Before | After |
| --- | ---: | ---: | ---: |
| execute, one canonical message | 1 | 570.50 | 13.64 |
| bulk_execute, 1,000 canonical messages | 1 | 586.20 | 26.78 |
| bulk_execute, 1,000 canonical messages | 4 | 541.30 | 24.63 |
| bulk_execute, 1,000 Add operations | 1 | 587.72 | 25.42 |
| bulk_execute, 1,000 Add operations | 4 | 649.49 | 26.45 |

The single write decrypted 4,204,711 bytes, down from 590,303,688.
After reopening and replaying the 1,000 canonical messages, the index
retained 1,001,000 live documents. Replacing the first marker twice across
reopens yielded exactly 1,000 original markers and one updated marker.
Replay and replacement still peaked at 468.52 and up to 600.52 MiB respectively.
Merges and searches can still open full segments.

[SDK PR 43](https://github.com/shinaoka/matrix-rust-sdk-work/pull/43)

### Reading authenticated ranges for edits and replay

[SDK PR 44](https://github.com/shinaoka/matrix-rust-sdk-work/pull/44)
opens encrypted postings and positions of at least 1 MiB as range readers.
The existing ciphertext MAC is verified in full. In-memory SHA-256 hashes
cover 4 KiB blocks from that same pass. Later reads check the copied blocks
before decrypting the requested bytes. No migration is needed.

Optimized SDK probes used fresh processes on cloned encrypted macOS room
snapshots. One million synthetic events produced four segments. Replay and
edit runs started after adding another 1,000 events. The table reports single
runs of peak physical footprint in MiB, excluding subsequent search checks.

| Operation | Before | After |
| --- | ---: | ---: |
| Replay the most recent 1,000 roots after reopening | 547.31 | 37.78 |
| Edit the first message after replay | 612.24 | 30.58 |
| Merge all four original segments | 666.50 | 67.58 |

Replay took 2.65 s before and 2.23 s after. Decryption fell from 635.45 to
31.64 MiB. The full merge took 25.03 s before and 32.58 s after and still
decrypted about 630 MiB cumulatively. Its sampled RSS reached 668 MiB with
the change, since the complete encrypted mapping is still scanned.
Reopening after edit returned 1,001,000 live documents, 1,000 original
markers and one updated marker. The separate full merge preserved 1,000
markers. These figures describe the SDK process, not total desktop memory.

## 2026-12-21 (#2614): unloading room history the embedder does not retain

Patch surface: `crates/matrix-sdk/src/event_cache/{mod.rs,tasks.rs,states/,caches/room/state.rs}`
on the fork branch `koushi/2614-unload-unretained-room-history`.

Gap in the public API. The event cache keeps the last chunk of every room that
received sync resident for the life of the client. Auto-shrink runs only when a
last subscriber drops, so a room that never had a subscriber keeps its tail,
and later sync traffic repopulates it. The only public ways to drop a room's
resident chunk (`forget_room`, `clear_all_rooms`, a cache reset) delete stored
events. Removing the `by_room` entry while clones of the room cache live would
create competing owners. A desktop client with hundreds of joined rooms
therefore keeps history for rooms the user never opened.

Change, opt-in and disabled by default (upstream behaviour unchanged):

- `EventCache::set_unload_unretained_room_history(bool)` enables the policy and
  unloads every eligible room at once.
- `EventCache::set_room_history_retained(&RoomId, bool)` lets the embedder keep
  a room's tail (its recently opened set); releasing a room unloads it now.
- `EventCache::unload_unretained_room_histories()` is a sweep for embedder work
  that settled without a subscriber drop or sync update.
- `EventCache::pin_room_history(&RoomId)` / `unpin_room_history` hold a counted
  pin on a room's resident history (background back-pagination whose position
  lives in the resident chunk: a Koushi search crawl). A pinned room is never
  unloaded and is excluded from the unretained counters; the last unpin
  unloads it if it is otherwise eligible. Found in review: without it, an
  unload between crawl pages restarted back-pagination at the stored tail and
  re-requested the first `/messages` page forever.
- `RoomEventCache::rfind_map_event_with_store_by(max_stored_chunks, predicate)`
  exposes the bounded store-aware reverse scan for embedder lookups (a room
  list's cached activity) on unloaded rooms.
- Robustness: the unload hint is checked before any lock, a failed unload
  after a sync update is logged and the sync response continues, and a
  reload or reset of the room clears the unloaded flag.
- Unloading replaces the in-memory linked chunk with an empty one (no store
  update, no diff) when the room is unretained, has no subscriber, no running
  pagination and no queued store-only updates; queued linked-chunk updates are
  flushed first. A per-room flag records the unloaded state.
- `CacheStateLock::write` reloads the last persisted chunk of an unloaded room
  (exactly the auto-shrink reload, diffs discarded because no subscriber
  exists) before handing out any write access, so sync, pagination, subscribe
  and redecryption all start from the persisted tail.
- Sync handling unloads each unretained room after its update, the auto-shrink
  task unloads after shrinking, and `rfind_map_event_until_gap_by` walks the
  persisted tail of an unloaded room so latest-event computation is unchanged.
- `EventCacheMemoryDiagnostics` gains residency counters (unloaded, retained,
  unretained rooms with events, lifetime unloads and rehydrations).
- A room cache created while the policy is enabled (the room list and
  latest-event lookups after a restart) starts as an unloaded sentinel when it
  is unretained, unobserved and its load holds events (`RoomStateSelector`
  insertion), instead of keeping that tail until its next sync update. Found
  by the headless Tuwunel lane: an offline restart left 99 rooms with 307
  resident events.
- Unread counts. Without a resident read receipt, `compute_unread_counts`
  resets and recounts the resident events. After an unload only the last
  stored chunk is rehydrated, so a recount forgot the unread events of earlier
  chunks and a room's count could fall when a message arrived (seen on the
  Tuwunel lane: a room with three unread messages reported two). While a
  room's counts may cover non-resident events (set on unload or an unloaded
  start), a recount that finds no resident receipt keeps the previous counts
  and adds only the live sync events of the batch
  (`compute_unread_counts_with_carry_over`); a resident receipt makes the
  counts exact again and clears the state. Upstream has the same lower-bound
  behaviour after an auto-shrink or a limited sync; the patch only changes
  rooms the policy unloaded.

Tests: `event_cache::caches::room::history_residency_tests` (120 rooms that
never had a subscriber hold zero resident events after sync and after fresh
traffic; a later subscriber sees the persisted tail; latest-event scan of an
unloaded room; retained rooms keep their tail; enabling the policy spares
subscribed rooms; disabling it lets rooms load again; a redaction synced to an
unloaded room persists; unread counts survive unloading across chunks and a
resident receipt still resets them; room caches created after a restart start
unloaded and still restore on subscription; a pinned room survives sync
updates and the last unpin unloads it). The unread and restart tests fail without their
fixes (unread 3 instead of 4; 18 resident events instead of 0). The full
`matrix-sdk` lib suite passes (808 tests).

Known limits: thread, pinned-event and event-focused caches and the
pending-redaction side table are not unloaded. In-memory-only reads
(`RoomEventCache::events()`, `rfind_map_event_in_memory_by`,
`find_event_local_window`) return nothing for an unloaded room; callers that
must see persisted history use `find_event`, the store-aware rfind, a
subscriber or back-pagination. A sync update for a cold room
reloads its last chunk and the full chunk metadata transiently, so cold-room
sync costs one extra store read per update. Upstreaming intent: propose an
embedder-controlled residency hook (retain/unload) next to auto-shrink; the
policy belongs to the embedder, the mechanism to the event cache.

## 2026-12-22: the first pagination of a thread no longer waits for a sync token

A thread the event cache knows nothing about has no gap to resolve, so
`ThreadEventCacheWrapper::load_more_events_backwards` answers with a gap
without a token. It also reported `waited_for_initial_prev_token` from the
state, which starts as false, so the shared pagination code waited up to three
seconds (`DEFAULT_WAIT_FOR_TOKEN_DURATION`) for sync to provide a token. The
wait is right for a room, where `/messages` from the end may miss a limited
sync's gap. It is not needed for a thread: `/relations` starts from the end
without a token, sync may never provide one for that thread, and events that
are already known are deduplicated. Opening such a thread therefore always
took about three seconds longer than the request.

The patch reports the wait as already done in that one branch. A thread that
holds a gap with a token is unchanged.

Test: `event_cache::threads::test_first_pagination_of_an_empty_thread_does_not_wait_for_a_token`
(integration; fails with a timeout after one second without the change).
Upstreaming intent: propose as is; it adds no API.

## 2026-12-23: indexing a room's history no longer rewrites it for every page

`RoomIndex` merged as soon as two segments were in one layer, and the smallest
layer holds 10,000 documents, so every page of history was merged with
everything indexed before it (Koushi #2645). The patch returns to Tantivy's
default of eight segments and adds `RoomIndex::merge_segments` and
`SearchIndexGuard::merge_segments`, which the embedder calls once when a room's
history is indexed. A global search therefore still opens one segment per
settled room; an interrupted crawl leaves at most eight.

The receipts that recognise an event delivered by two indexers covered 32
messages and only batches without an edit, a redaction, a sticker or a poll,
which is rare for a whole page. They now cover 256 events and all of these
operations, and keep short hashes instead of identifiers.

Synthetic benchmark (encrypted, ngram 2-4, pages of 100 delivered twice, 6 %
edits and redactions; one run each, not a controlled comparison):

| Index | CPU before | CPU after | Segments per room | Search before/after |
|---|---|---|---|---|
| 1 room, 3,000 events | 3.2 s | 0.8 s | 1 / 1 | 3.6 / 3.7 ms |
| 1 room, 10,000 events | 33.4 s | 4.2 s | 1 / 1 | 6.5 / 6.4 ms |
| 200 rooms, 700 events each | 115.6 s | 31.4 s | 1 / 1 | 473 / 448 ms |
| the same, crawls interrupted | 115.6 s | 18.5 s | 1 / 7 | 473 / 765 ms |

Peak memory of the process did not grow (54 MB before, 41 MB after for 200
rooms). Upstreaming intent: propose the merge policy with an explicit final
merge; the receipts belong to the fork's own indexing path.

## 2026-12-25: a failed chunk read no longer clears the stored chunks

When the event cache could not read a stored chunk, it cleared the whole linked
chunk of that room or thread, whatever the error (Koushi #2705). One unreadable
row or one transient SQLite error therefore removed the saved backlog, and the
next back-pagination reported the start of the conversation. This happened on
back-pagination and wherever the last chunk is loaded, which with the #2614
unload policy includes every sync for a room that is not open.

The patch, in the room and thread caches:

- Back-pagination returns the read error and keeps the stored chunks, so the
  same request can be retried.
- `persistence::load_last_chunk_and_metadata` replaces the four copies of
  "load the last chunk, clear on error". If only the last chunk cannot be read,
  it stores a new empty chunk after it. Returning the error there would fail
  every sync response containing the room for as long as the chunk is
  unreadable, and new events could not be stored.
- Describing the gap of a limited sync no longer fails the sync response when an
  older chunk cannot be read; the gap itself is already stored.
- Rebuilding the pending redactions of a room skips and logs a redaction, or a
  redacted event, that cannot be decoded, and keeps it stored. It used to fail
  the creation of the room's cache, and so every sync for that room. The SQLite
  `get_room_events` skips undecodable rows only when asked for
  `m.room.redaction`; it still reports them for any other request. Query errors
  are still returned. SQLite JSON and MessagePack decoding errors now map to the
  existing `Serialization` and `InvalidData` store errors, so that they can be
  told apart from query errors.

Unchanged: chunks that were read but whose links are malformed are still
cleared (`test_load_from_storage_resilient_to_failure`), as is a chunk that does
not fit the linked chunk in memory. Known limit: history older than a
permanently unreadable chunk stays stored but cannot be reached by
back-pagination.

Tests: `event_cache_read_error` in `koushi-core-testkit`. Upstreaming intent:
propose as is; it adds no public API.

## 2026-12-25 (#2713): unloading the oldest events of a displayed room

The event cache only releases history when the last subscriber of a room drops,
so a room that stays open keeps everything the reader ever scrolled to. The
patch is on the fork branches `koushi/2713-trim-front` and
`koushi/2713-trim-review`:

- `RoomEventCache::trim_history(&RoomHistoryTrimOptions)` unloads whole chunks
  from the front of the loaded history when it is above a number of events or an
  estimated size. The limits, and the oldest event still needed, come from the
  embedder. Whichever limit starts it, a trim goes down to the number of events
  to keep. The answer says what was unloaded or why nothing was. The method
  never waits for a pagination or a gap repair. It writes the queued changes,
  then checks each chunk against `load_all_chunks_metadata` before dropping it.
- `lazy_loader::unload_chunks_before` keeps the link of the new first chunk to
  the last dropped one. `Chunk::unlink` would make the chunk look like the start
  of the room. The order tracker keeps the positions of the unloaded events.
- `EventsOrigin::Evicted` marks the diffs, which are plain `Remove`s. The UI
  timeline removes its `TimelineStart` item and does not retry decryption.
- `find_event_local_window` reads the store when the event, or the older end of
  its loaded run, isn't loaded. `EventFocusedCache` then pages through the
  stored chunks before it uses a gap token. If the stored chunk has gone, it
  asks `/context` for a token and continues from the same event. Later edits,
  reactions and poll events of the messages it read come with them.
- An `EventFocusedCache` on a thread reply starts from the same window, because
  the reply names its root. It keeps the root, the replies and what changes
  their display, passes over stored chunks without any of them, and stops at the
  root. At a gap it goes on with `/relations`, as it did after `/context`.
  `EventFocusThreadMode::ForceThread` still starts with `/context`.

Tests: `event_cache::caches::room::history_trim_tests`,
`test_unload_chunks_before_keeps_the_lazy_link`,
`test_event_focused_opens_a_local_thread_reply_without_context`, which used to
expect a `/context` request,
`timeline::history_trim` in the UI integration tests, and
`test_event_focused_reads_the_gap_before_the_local_window_from_the_store`, which
used to expect a `/context` request.

Known limits: thread caches are not trimmed. The UI timeline keeps its
aggregations of unloaded events. Upstreaming intent: propose the mechanism next
to auto-shrink, and the store-backed focus separately; it needs no embedder
policy.

## 2026-12-26: Transactional search indexing batches

The SDK event-cache worker currently commits new room messages as they arrive.
A client wrapper cannot defer this internal writer or mark pending work in the
same transaction as the event cache update. The fork adds opt-in batch
intervals, an SQLite queue that refers to event-cache rows, and bounded drains
on the existing worker. The client supplies the intervals. The worker reads
the room's current tag before choosing an interval and preserves the timely
edit and redaction paths. The SQLite store acknowledges only the generation
that completed.

The generic change covers searchable messages according to room priority.
Scope exclusion: Agent Swarm support.

Upstreaming intent: propose a durable, opt-in indexing schedule for clients
using persisted event caches, with intervals and room selection owned by
the embedding client. The queue and commit acknowledgement are candidates
for a store contract shared by persistent backends.

## 2026-12-28: Position-bounded persisted chunk reads (#2783)

Resuming a history crawl inside a persisted chunk used to load and decode the
whole chunk and truncate afterward. The fork adds an additive store read,
`EventCacheStore::load_chunk_events_before_position`, which returns one chunk
with only items whose persisted position is strictly less than an exclusive
anchor position. SQLite seeks the `(linked_chunk_id, chunk_id, position)`
primary key before decoding event bodies; gap chunks are returned unchanged and
a missing chunk returns `None`. MemoryStore and IndexedDB filter by their stored
positions with the same semantics; every store implementation provides the
method, so there is no dense-index fallback. A companion
`chunk_has_events_after_position` check keeps tail-advancement detection correct
for sparse stored positions without assuming the chunk item count equals its
maximum position. Aggregate persisted body-read counters are exposed for
diagnostics and tests without room, chunk, event or content identities.
Upstreaming intent: propose these as generic bounded persisted-chunk helpers
for caches that need to resume paging inside a chunk; remove the fork accessors
when equivalent upstream APIs are available.

## 2026-12-29 (#2724): unread counts from an index of the resident events

Each update of the unread counts of a room parsed every resident event, and
looked up in the store every relation target that is not resident. A sync
without a new event, or a receipt, therefore cost as much as the whole loaded
window. The patch is on the fork branch `koushi/2724-unread-facts`:

- `RoomUnreadIndex` (`caches/read_receipts/room_index.rs`) keeps for each
  resident event what the counts need (relation, own event, in a thread, unread,
  notification, mention), with totals per chunk. The receipt search and the
  counts use the totals of whole chunks, and visit events only in the chunk of
  the receipt.
- It has its own reader of the updates of the linked chunk
  (`LinkedChunk::update_reader`). These include the chunks loaded, unloaded,
  trimmed and cleared, which the store is never told. If the index and the
  linked chunk ever disagree on a position, the index is rebuilt from the
  resident events, and `rebuilds` counts it.
- A relation target that is not resident is looked up once.
  `EventCacheStoreLockGuard::watch_events` returns a `StoredEventWatch`, and
  every write through the guard reports the events it wrote, so a target that
  changes only in the store is looked up again. A write that may remove events
  reports all of them. Writes of another process make the lock dirty, which
  already reloads the caches and so clears the index.
- `EventCacheMemoryDiagnostics::unread_work` counts the events parsed, the
  events visited, the target lookups and the rebuilds, without identities.

Stored data, the counts and when they are updated do not change. The partial
counts kept across an unload (#2614) work as before.

Tests: `caches::room::unread_index_tests` runs random scenarios on a SQLite
store, and counts the work for windows of 100 to 10,000 events. In the unit
tests of `matrix-sdk`, every update of the counts of a room is also compared
with the full computation.

Known limits: thread caches still read all their resident events. When a target
of many events changes, the chunks of these events are visited once, without
parsing.

Upstreaming intent: propose the index with the store watch, since the full scan
is also upstream's. The update reader is a small addition on its own.

## 2026-12-30 (#2807): ReplaceItem in RelationalLinkedChunk ignores the linked chunk id

`Update::ReplaceItem` in `RelationalLinkedChunk`
(`crates/matrix-sdk-common/src/linked_chunk/relational.rs`) found its row with
`items_chunks.iter_mut().find(|item| item.position == at)`, without checking
`linked_chunk_id`, unlike `RemoveItem`, `RemoveChunk` and `DetachLastItems` in
the same `match`. A `MemoryStore` holding several linked chunks (for example a
room and one of its threads) could therefore replace the row of a different
linked chunk that happened to occupy the same position, leaving the requested
chunk's row unchanged and corrupting the other chunk. SQLite keys rows by
`(linked_chunk_id, chunk_id, position)` and was not affected.

The fix adds `row.linked_chunk_id == linked_chunk_id` to the lookup. Regression
test: `linked_chunk::relational::tests::test_replace_item_only_in_the_requested_linked_chunk`
pushes a thread chunk first and then a room chunk with the same chunk id and
positions, replaces an item in the room chunk, and asserts the room row changed
while the thread row stayed intact. It failed before the fix (room row remained
`'b'`). `cargo test -p matrix-sdk-common --lib` passes (168 tests, including 99
linked-chunk tests).

Fork branch `koushi/2807-replace-item-chunk-id` (commit `7ad1811a2`).
Upstreaming intent: report upstream as a bug fix with the regression test; drop
the fork delta once it lands.

### Upstream draft (not posted)

Title: `RelationalLinkedChunk: Update::ReplaceItem ignores linked_chunk_id`

Body:

```markdown
`Update::ReplaceItem` in `RelationalLinkedChunk`
(`crates/matrix-sdk-common/src/linked_chunk/relational.rs`) finds the row to
replace with:

    self.items_chunks.iter_mut().find(|item| item.position == at)

It does not check `linked_chunk_id`, unlike `RemoveItem`, `RemoveChunk` and
`DetachLastItems` in the same `match`. When a `MemoryStore` contains more than
one linked chunk (for example a room and its threads), applying `ReplaceItem`
to one linked chunk can match a row belonging to another linked chunk at the
same position. The other chunk's row is overwritten, while the intended chunk's
row is left unchanged.

Reproduction: create two linked chunks (a room and a thread) that use the same
chunk id and positions; push the thread chunk first, then push items into the
room chunk and apply `Update::ReplaceItem` to the room at a shared position.
Before the fix, the thread's row is replaced and the room's row keeps the old
item. A unit test reproducing this is
`linked_chunk::relational::tests::test_replace_item_only_in_the_requested_linked_chunk`.

Proposed fix: match both fields:

    .find(|row| row.linked_chunk_id == linked_chunk_id && row.position == at)

Fork branch with the fix and test:
https://github.com/shinaoka/matrix-rust-sdk-work/tree/koushi/2807-replace-item-chunk-id
(commit `7ad1811a2`).
```

## 2026-12-30 (#2808): OrderTracker removes its reader token on drop

`OrderTracker` registered a `ReaderToken` in `UpdatesInner::last_index_per_reader`
when it was created, but had no `Drop` implementation to remove it. When a
tracker was dropped, its token stayed in the map at its last read index. A dead
token at index 0 (or any index older than the current tail) pinned `min_index`
to that index in `UpdatesInner::garbage_collect()`, so `UpdatesInner::updates`
kept copies of every later `Update<Event, Gap>` until `clear_pending()`.
`EventLinkedChunk::shrink_to_last_reloaded_chunk` replaces `self.order_tracker`
on every unload, rehydration, auto-shrink, limited sync and reload, so those
dead tokens accumulated and retained updates.

The fork branch `koushi/2808-ordertracker-drop` (commit `194c2bb01`, based on the
pinned `597f2b56d`) adds `Drop for OrderTracker` to remove its token. The removal
is a new `UpdatesInner::remove_reader_token` helper, also used by the existing
`UpdateReader` and `UpdatesSubscriber` drops. The regression test
`linked_chunk::updates::tests::test_dropped_order_tracker_does_not_retain_updates`
fails before the fix (the dead token stays at index 0 and the update remains in
memory) and passes after it. `cargo test -p matrix-sdk-common --lib` passes all
168 tests.

Upstreaming intent: propose this as a small correctness fix with the regression
test to `matrix-org/matrix-rust-sdk`, and remove the fork commit once an
equivalent upstream fix is pinned. The upstream issue/PR has not been opened;
the draft below is held for the owner.

Upstream draft (not posted):

Title: `OrderTracker` never removes its reader token on drop, retaining updates

Body:

`OrderTracker` registers a `ReaderToken` in `UpdatesInner::last_index_per_reader`
via `LinkedChunk::order_tracker` / `OrderTracker::new`, but unlike
`UpdateReader` and `UpdatesSubscriber` it has no `Drop` implementation that
removes the token. The dead entry stays at its last read index; if that index is
0 (or older than the current tail), `UpdatesInner::garbage_collect()` computes
`min_index` from it and `UpdatesInner::updates` retains every later
`Update<Item, Gap>` until `clear_pending()`. In `matrix-sdk`,
`EventLinkedChunk::shrink_to_last_reloaded_chunk` replaces `self.order_tracker`
on every unload, rehydration, auto-shrink, limited sync and reload, so dead
tokens accumulate and retain updates.

Reproduction: create a `LinkedChunk` with update history, get an
`OrderTracker`, push an item, let the main reader `take()` the update, then drop
the tracker and call `take()` again. `garbage_collect()` leaves the update in
`UpdatesInner::updates` and the dead token in `last_index_per_reader`. The
regression test
`linked_chunk::updates::tests::test_dropped_order_tracker_does_not_retain_updates`
reproduces this and passes with the fix.

Proposed fix: implement `Drop for OrderTracker` to remove its token from
`UpdatesInner::last_index_per_reader` (shared with the existing reader drops via
a small helper). No public API or behavior changes.

Fork branch:
https://github.com/shinaoka/matrix-rust-sdk-work/tree/koushi/2808-ordertracker-drop
(commit `194c2bb01`).

## 2026-12-30 (#2724): an unloaded room ignores non-history sync updates without reloading

A typing-only, account-data-only or other-user-receipt update for an unloaded
room created a `JoinedRoomUpdate` with no timeline events and no own receipt.
`RoomEventCacheInner::handle_timeline` still acquired the room state write
guard, whose selector rehydrates an unloaded room (#2614), and only then
returned because the update was empty. The outer sync loop unloaded the room
again, so repeated typing notifications reloaded the last chunk every time. The
patch is on the fork branch `koushi/2724-finding7-typing-reload`:

- `RoomEventCacheInner::needs_writable_history` makes one decision before the
  guard: timeline events, a pagination token, own receipts, ambiguity changes
  or avatar changes need writable history; account data and other users'
  receipts do not.
- `handle_timeline` returns before `state.write()` when nothing needs history,
  so typing, account data and other users' receipt broadcasts are still
  delivered without rehydration or chunk body reads. `handle_timeline_inner` no
  longer repeats the check.
- The existing #2614 memory bound and unload policy are unchanged; appends and
  own receipts still rehydrate and recompute unread counts.

Tests: `caches::room::history_residency_tests::test_ignored_updates_do_not_rehydrate_an_unloaded_room`
and the encrypted SQLite headless test
`typing_only_sliding_sync_updates_do_not_reload_unloaded_room_history` in
`koushi-core`, which replays 100 typing-only Simplified Sliding Sync updates
with account-data-only and other-user receipt updates, interleaves an append and
an own receipt, checks unread counts and durable order after reopening, and
keeps a retained room as control.

Upstreaming intent: propose the pre-lock history decision with the regression
tests; it adds no public API.

## 2026-12-30 (#2724): indexes of the pending backups and secret requests

The backup task asks the crypto store for the next sessions to back up, and each
sync asks it for the secret requests to send. Both queries filter on a flag
without an index, so they read every completed row even if nothing is pending.
The patch is on the fork branch `koushi/2724-pending-work-indexes`:

- One partial index for each query holds only the pending rows
  (`migrations/crypto_store/pending_work_indexes.sql`). The queries, their
  results and the order of a batch do not change.
- The indexes are created whenever a store is opened, and the schema version
  stays the same. A fork migration with its own number would make a store skip
  the upstream migration that gets this number later.
- Koushi 0.42.6 has the same schema version and the same bundled SQLite. It opens
  a store with these indexes and keeps them up to date.

Tests: `crypto_store::pending_work_index_tests` in `matrix-sdk-sqlite`, with a
measurement of the costs that is ignored by default, and
`crypto_pending_work` in the integration tests of `koushi-sdk`.

Upstreaming intent: propose the indexes as a regular numbered migration. Once it
is in the fork, remove the unnumbered file; the migration must use the same
index names with `IF NOT EXISTS`, or drop these indexes first.

## 2027-01-01 (#2879): MemoryStore takes its key request locks in one order

`MemoryStore::get_secret_request_by_info` held the `key_requests_by_info` read
guard while it waited for `outgoing_key_requests`. `MemoryStore::save_changes`
takes the write guards of the same two locks in the opposite order. They are
blocking `std` locks, so when the two calls overlapped, both runtime workers
stopped for good. In `koushi-core` this hung the test
`same_event_rerequest_aborts_held_outbound_send_and_completes_replacement`: its
60 s timeout fired, but dropping the runtime then waited for the deadlocked
workers. Koushi stores its crypto state in SQLite, so the app does not run this
code.

The fork branch `koushi/2879-memorystore-lock-order` (commit `58f088b97`, based on
the pinned `a17b41d92`) makes the lookup take `outgoing_key_requests` first, as
`save_changes` does. No other function in `memorystore.rs` holds one of its
blocking locks while it takes another. The regression test
`store::memorystore::tests::test_secret_request_lookup_does_not_deadlock_with_save_changes`
makes both calls wait for `outgoing_key_requests` and then releases it. It
fails at its 10 s deadline before the fix and passes after it.
`cargo test -p matrix-sdk-crypto --lib` passes (579 passed, 1 ignored).

Upstreaming intent: propose this as a small correctness fix with the regression
test to `matrix-org/matrix-rust-sdk`, and remove the fork commit once an
equivalent upstream fix is pinned. The upstream issue/PR has not been opened;
the draft below is held for the owner.

Upstream draft (not posted):

Title: `MemoryStore` can deadlock between `get_secret_request_by_info` and `save_changes`

Body:

`MemoryStore::get_secret_request_by_info` takes `key_requests_by_info.read()`
and, inside the `and_then` closure, `outgoing_key_requests.read()` while the
first guard is still alive. `MemoryStore::save_changes` takes
`outgoing_key_requests.write()` and then `key_requests_by_info.write()`. If the
calls overlap on two threads, each waits for the lock the other holds. The locks
are blocking, so async timeouts cannot recover the threads and dropping a
multi-threaded tokio runtime waits forever.

Reproduction: save a key request, then run `save_changes` with a new request for
the same info concurrently with `get_secret_request_by_info`. The regression test
`test_secret_request_lookup_does_not_deadlock_with_save_changes` holds
`outgoing_key_requests` until both calls wait for it, which reproduces the
deadlock on Linux.

Proposed fix: take `outgoing_key_requests` before `key_requests_by_info` in
`get_secret_request_by_info`. No public API or behavior changes.

Fork branch:
https://github.com/shinaoka/matrix-rust-sdk-work/tree/koushi/2879-memorystore-lock-order
(commit `58f088b97`).

### wiremock: destructors spin when the tokio coop budget is exhausted

The other hang in #2879 is in `wiremock` 0.6.5, which only tests use.
`MockServer::drop` and `MockGuard::drop` lock a `tokio::sync::RwLock` inside
`futures::executor::block_on`. If the surrounding tokio task has used up its
coop budget, the lock returns `Pending` and wakes itself at once. The task cannot
yield from a destructor, so the budget is never refilled and the destructor
spins forever at full CPU. `koushi-core` works around it with
`wiremock_test_support::with_mock_servers`, which runs a test body in
`tokio::task::unconstrained`; the test
`mock_servers_drop_after_the_coop_budget_is_exhausted` spins without it. Only the
two tests that hung use the helper so far.

Upstream report for `LukeMathWalker/wiremock-rs` (not posted): the destructors
should not poll tokio's budgeted locks under a foreign executor. Wrapping the
future in `tokio::task::unconstrained` before `block_on` is enough.

## 2026-12-31 (#1714): limited-sync shrink drops unread counts of unloaded events

On Tuwunel every sync response arrives with `timeline.limited = true` and a
gap, so `RoomEventCacheState::handle_sync` calls
`shrink_to_last_reloaded_chunk` after each batch. That unloads every resident
chunk before the last one, without marking the unread counts partial as the
#2614 trim/unload paths do. The next sync recomputes the counts from the smaller
resident window, so an unread message pushed out of the last chunk (for example
by the 125 hidden `m.room.server_acl` updates in `hidden_state_acl`) silently
turns an unread count of 1 into 0.

The fork branch `koushi/1714-limited-sync-unread-partial` (commit `88d53d8a0`,
based on the pinned `80e3489e0`) sets `unread_counts_partial = true` before the
limited-sync shrink, so the next sync carries the previous counts over instead
of recomputing them without the unloaded events. Local `hidden_state_acl` on
Tuwunel then passes repeatedly where it failed intermittently before.

Upstreaming intent: propose the one-line state fix upstream and drop the fork
commit once an equivalent fix lands. The upstream report has not been opened.

## 2027-01-01 (#2894): a receipt or typing notice for an unknown room stops sync

The receipts and typing extensions of sliding sync are independent of the rooms
of a response, so a server can name a room there that the client has never been
told about. The base client turns such an entry into a joined-room update, and
`EventCache::handle_room_updates` then fails with `RoomNotFound` because the
room does not exist locally. That error fails the whole response: the updates of
the rooms after it are skipped, event handlers do not run, and `pos` is not
updated. The next request resumes from the same position and gets the same
answer. With offline mode enabled, `SyncService` enters `Offline`, its
`/versions` check succeeds at once, and it returns to `Running`, without end.

The fork branch `koushi/2894-unknown-room-extension` (based on the pinned
`88d53d8a0`) skips the update of a room the client does not know and logs a
warning. Every other error still fails the response, including a missing cache
for a room the client does know, so no update of a known room is dropped while
the position advances. Koushi cannot do this from outside: the response is
processed entirely inside the SDK before any public hook sees it.

Upstreaming intent: propose the same change upstream and drop the fork commit
once an equivalent fix lands. The upstream report has not been opened.

## 2027-01-01 (#2894): tell an answered sync from one that makes progress

Koushi bounds sync restarts that make no progress. The public signals, a
committed `all_rooms` response and the `Received` readiness of the encryption
sync, fire for every handled response, also for one that repeats the current
`pos`. A server that answers the first request of each run without moving the
position and then fails the next one therefore looked like progress, and the
restarts never ended.

The fork branch `koushi/2894-position-advance` (based on the #2894 commit above)
adds `SlidingSync::position_advances`, a count of handled responses that moved
`pos`, and `SyncService::position_advances` for its two connections. Only the
counts are exposed, never a position. No sync behaviour changes. Koushi cannot
derive this from outside: `pos` is private to the SDK.

Upstreaming intent: none planned. The count serves Koushi's restart policy.

## 2027-01-01 (#2724, #2900): resolving a stored gap in place, and counts

`RoomPagination::run_backwards_once` reaches a gap only after every stored chunk
above it is resident, one chunk per call. For a room that is not displayed this
work is lost when the room is unloaded, so each retry at a gap the server does
not fill walks the same chunks again. A stored chunk that deduplication emptied
also looks like an empty answer of the server to a caller that counts events.

The fork branch `koushi/2724-2900-stored-gap` (based on the pinned `c3105f77e`)
adds:

- `RoomPagination::resolve_stored_gap`: one `/messages` request for a gap named
  by its chunk identifier and token, and the answer stored in its place. The
  chunks above it are not read. The room's pagination lock is held throughout;
  a caller that goes away cancels the request, but not a store write that has
  begun. An answer of known events only closes the gap only if one of them is
  stored below it.
- `LinkedChunk::insert_gap_before`. A targeted repair panicked when the server
  answered a gap that is directly followed by another gap with no event and a
  new token, because `insert_gap_at` accepts only a position in an items chunk.
  This is a bug in the fork's own repair path; ordinary pagination never has a
  second gap resident.
- `EventCache::history_activity`: content-free counts per room of what
  paginations read from the store, asked the server and changed, for at most 64
  rooms. It also counts the sync updates that selected a thread for a receipt
  only while the room had a token, and the gaps they stored, per room and for
  the first 32 threads of a room.

The branch contains `f34a33d29` (#2901) as a merge. The pin is the merge commit
`cce4ab7fd` on `koushi/2724-2900-pin-combined`, which joins it with `eb4157751`,
the pin of #2894 above. The two change different files.

Upstreaming intent: none for the counts. Resolving a gap in place could be
proposed upstream once it has proved itself here. Nothing has been opened.

## 2027-01-02 (#2903): fork delta inventory and removals

[evidence/2903-sdk-fork-delta.md](evidence/2903-sdk-fork-delta.md) has the
revisions, the numbers, and the consumer, tests and retirement check of each
group. `scripts/sdk-fork-delta.mjs` reproduces the numbers. The pin is the tip
`318128ce5` of the fork branch `koushi/2903-remove-redundant`, nine commits on
top of `cce4ab7fd`, with no upstream sync and no behaviour change.

- **Measure against both merge bases.** The fork and upstream have two, and
  `git merge-base` prints one. The fork changes 189 paths, not 276.
- **The #1395 audit still holds.** Each of its retained entries has the consumer
  it records (`scripts/check-retained-reachability.mjs`), and every other
  fork-only API was matched against `crates/`, `apps/` and the GPUI client.
- **Removed, because nothing used them:** two search store kinds, the serde code
  of the search configuration, `EncryptedMmapDirectory::{open,
  change_passphrase}`, and `sliding_sync_for_testing()`, whose two callers
  became crate tests. Items that only their crate or tests use are no longer
  public.
- **Missing from the pin:** upstream's remote-echo ordering fix
  (`7bc39924d..9d1a09c79`; the pin fails three of its four tests) and its
  Windows names for search directories (`a31fe0aea`, `e4e293f52`). Both come
  with the next sync (#1677).
- **Two SDK tests failed on the earlier pins** because they contradict the #1714
  fix above. The counts are right; the stale expected values are corrected.

## 2027-01-02 (#2918): each read of the event store counts for who asked

The event store had three counters for all its readers together. A caller that
wanted its own share took the difference around its work, and got the reads of
every task that ran at the same time as well.

The fork branch `koushi/2918-read-origins` (one commit, `42cd24092`, on top of
`318128ce5`, the pin of #2903) adds:

- `matrix_sdk_base::event_cache::store::read_attribution`: a task-local origin,
  captured when the store is called and carried into the SQLite closure. Each
  read is recorded once, when it ends, also if it found nothing, failed or was
  cancelled. The snapshot has the calls per origin and operation, rows, bytes,
  event bodies opened, chunks read again, and time. It has a fixed size and
  knows no identifier; repeated chunks are told apart by a hash with a random
  key per store.
- `EventCacheStoreLock::persisted_read_attribution()` reads the snapshot without
  the store lock, and `set_persisted_read_observer` passes each record to the
  embedder.
- Origins for the SDK's own work: sync, latest event, receipts, late decryption,
  live indexing, pinned events, shrinking, pagination and gap repair.
- `RoomEventCache::rfind_map_event_until_gap_by` and `RFindMapOutcome` are
  public. They say whether a walk found an event or met a gap, the start of the
  room or its limit. The fork-only `rfind_map_event_with_store_by` of #2614,
  which answered `None` for the last three, is gone.

What is stored, and when, does not change. Consumer:
`crates/koushi-sdk/src/history_reads.rs` and the room summaries. Retire it when
upstream counts the reads of its stores by caller.

Upstreaming intent: none for the counts. The distinction of `RFindMapOutcome`
already exists upstream as a private type. Nothing has been opened.

**Found on the way, not changed:** `listen_to_updates` in
`crates/matrix-sdk/src/latest_events/mod.rs` treats every `recv` error of its
three broadcast channels as a closed channel, `Lagged` included, and its task
stops. The room-info channel holds 500 updates. A sync that changes more rooms
than that can therefore end the computation of latest events for the rest of the
session. The #2918 budget test delivers its 1,000 rooms in parts of 50 for this
reason.
