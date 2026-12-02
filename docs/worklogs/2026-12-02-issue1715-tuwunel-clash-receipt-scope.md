# #1715 Tuwunel clash receipts: attribution and the projection behind the badge (2026-12-02, #1715)

`thread_receipt_fresh_session` is red on Tuwunel and green on Synapse. The
reported symptom — the clash room ending at `chip=0 thread_unread=0 badge=2` at
fresh open, after a threaded read and after restart — has been attributed to the
homeserver twice before ([#1696](2026-10-31-thread-receipt-coverage.md),
[#1708](https://github.com/shinaoka/koushi-matrix/issues/1708)). This record
re-measures it on the current baseline and on the current nightly pin, and names
the exact projection that produces the 2, because #1715 asked for that evidence
("which projection keeps the badge at 2 for a fully read thread") before any
client-side change.

Canon consulted: `docs/architecture/overview.md` (Rust owns Matrix semantics,
React renders DTOs), `docs/agents/state-ownership.md` (**unread authority stays
in the Matrix SDK**; thread unread per root is mirrored from the SDK thread
cache; a thread count never enters the main-only `RoomSummary.unread_count`),
`docs/agents/qa-lanes.md` (headless core lane tokens), and
`REPOSITORY_RULES.md` "GitHub Issue Closure" (a `nightly-qa` issue closes only
through the workflow, after a fix on `main` plus three consecutive nightly
passes).

## Measured on this baseline

Tree: `8e37f1e3d` (`main`), SDK gitlink `66df7d0`, Tuwunel **2.0.0** (the
nightly pin in `.github/workflows/nightly-qa.yml`), dev profile.

```bash
node scripts/desktop-headless-local-qa.mjs --run --server=tuwunel --core \
  --scenario=thread_receipt_fresh_session --cargo-profile=dev --timeout-ms=600000
# exit 1
node scripts/desktop-headless-local-qa.mjs --run --server=synapse --core \
  --scenario=thread_receipt_fresh_session --cargo-profile=dev --timeout-ms=600000
# exit 0
```

Tuwunel, tokens from the run (counts only):

```
thread_receipt_fresh_initial room=clash unthreaded=false threaded=true
thread_receipt_fresh_server  room=clash unthreaded=true  threaded=true
thread_receipt_fresh_detail  room=clash phase=fresh_open      chip_max=0 thread_unread_max=0 badge_max=2
thread_receipt_fresh_detail  room=clash phase=after_thread_read chip_max=0 thread_unread_max=0 badge_max=2
thread_receipt_fresh_detail  room=clash phase=after_restart   chip_max=0 thread_unread_max=0 badge_max=2
```

Synapse, same fixture, both rooms and all three phases: `chip=0
thread_unread=0 badge=0`, all tokens `=ok`.

`_initial` is the initial Simplified Sliding Sync receipts extension of a fresh
device; `_server` is a plain `/sync` of the same account. So the server keeps
both scopes, while the transport a Koushi session uses delivers only the
root-scoped row. The unthreaded-only control room keeps its unthreaded receipt
and is green on both servers, which isolates the difference to the clashing pair.

## What the core actually receives

A temporary, uncommitted probe printed the SDK's own receipt state per room
(flags and counts only) from `crates/koushi-sdk/src/room_projection.rs`. For the
clash room, for the whole run including the restart:

```
unread_messages=2  latest_active=true  pending=0  unthreaded_receipt=false
```

For the unthreaded-only control room:

```
unread_messages=0  latest_active=true  pending=0  unthreaded_receipt=true
```

`unthreaded_receipt` is `Room::load_user_receipt(Read, ReceiptThread::Unthreaded,
own user)`; `pending=0` rules out "the receipt arrived but the target was not on
screen yet". The threaded receipt did arrive and was applied: five remote replies
and `thread_unread=0`, `chip=0` throughout. So the client stores exactly one
scope for that event — the root-scoped one — and no room-wide boundary.

## Which projection produces badge = 2

1. `crates/koushi-sdk/src/room_projection.rs:2676` —
   `let unread_messages = room.num_unread_messages();` reads the SDK's
   main-timeline client-side counter. With no room-wide boundary it counts the
   main message and the thread root: 2.
2. `vendor/matrix-rust-sdk/crates/matrix-sdk/src/event_cache/caches/read_receipts.rs:423-425`
   — the room-scope filter accepts only `ReceiptThread::Unthreaded` or
   `ReceiptThread::Main`. A `ReceiptThread::Thread(root)` receipt can never
   become the room boundary, by design (`:487-493` is the thread-scope
   counterpart, which is why the chip and thread unread are 0).
3. `crates/koushi-state/src/state/room.rs:462-463` — the badge is
   `room_activity_unread_count = unread_count + thread_unread_count`, so
   `2 + 0 = 2`. No other projection adds to it; the server notification and
   highlight counters are 0 for that room.

## Why there is no Core fix

The covering unthreaded receipt is absent from the payload the session receives,
and there is no client-server API that returns a user's receipt scopes
(`Room::load_user_receipt` reads local storage only). Any change that turns 2
into 0 has to assume a receipt the client never saw, keep a second unread owner,
or special-case one scenario — all three are excluded by #1708 and by the
state-ownership note above. Synapse goes green through the same projection after
MSC4102-style merging on the server, which is the proof that the client side is
not the missing piece.

Upstream, at Tuwunel `v2.0.0` (the current pin):

- `src/service/rooms/read_receipt/mod.rs:497-533` — `pack_receipts_fallible`
  folds the per-row receipt events with `merge_receipts`, which does
  `merged.entry(receipt_type).or_default().extend(users)`. 2.0.0 already fixed
  the case that used to drop *other users* (`docs/agents/troubleshooting.md`,
  `avatar_demand`); a same-user pair is still one slot in
  `BTreeMap<event, BTreeMap<receipt type, BTreeMap<user, Receipt>>>`, so
  `extend` overwrites the earlier scope.
- `src/api/client/sync/v5/range.rs:312-320` — `assemble` chains the public and
  private rows into that single packer. Ascending row order means the row
  written last survives, which is the root-scoped one for the scenario's write
  order (unthreaded, then threaded). Plain `/sync` never packs them, which is
  why it keeps both.

The fix therefore belongs upstream: when two scopes of one user target the same
event, keep the unthreaded row (as Synapse's MSC4102 merge does), instead of
letting row order decide. Koushi's assertions are unchanged.

## Not done here

- No Core/SDK behaviour change, no relaxed or scenario-specific assertion, no
  synthesized receipt, no legacy-sync fallback.
- No Tuwunel fork, pin bump or upstream issue: the pin comes from a release
  download in `.github/workflows/nightly-qa.yml`, not from a checkout in this
  repository.
- #1715 stays open on the nightly lane; per `REPOSITORY_RULES.md` it closes only
  through the workflow after the upstream fix lands and the scenario passes
  three consecutive nightly runs on `main`.
