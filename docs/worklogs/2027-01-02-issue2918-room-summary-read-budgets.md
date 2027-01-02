# Room summaries without history reads

Issue #2918. The contract is in the
[architecture overview](../architecture/overview.md#room-summaries-and-history-reads-2918),
the SDK part in the
[feedback packet](../upstream/matrix-rust-sdk-feedback.md).

## What was wrong

Any change of a room rebuilt its whole entry, and a rebuild asked the history
for the newest conversation event. A room without an open timeline keeps nothing
in memory (#2614), so a receipt, a rename or a repeated list request each opened
a stored chunk. The counters could not show it: a caller's share was the
difference of counters that every reader used.

## Measurement

`cargo test -p koushi-core --lib read_budget_tests -- --nocapture`: 1,000
synthetic rooms with three stored chunks of two events each, half of them
encrypted, all timelines out of memory, real syncs through the observer's
invalidation, SQLite. "Before" is the projection of `c53e24a20` under the same
test. The crawler does not run. CPU is that of the process in a debug build,
with the syncs; three runs each.

| Window | Reads before | Reads after | Bytes before | CPU before (ms) | CPU after (ms) |
| --- | --- | --- | --- | --- | --- |
| 100 receipts, one sync each | 100 | 0 | 45,148 | 5,160 to 5,380 | 5,100 to 5,330 |
| A rename, an avatar, a tag, a Space relation | 1 each | 0 | 456 each | 50 to 70 each | 60 to 80 each |
| Three repeated requests for 1,000 rooms | 3,000 | 0 | 1,366,644 | 3,400 to 4,730 | 710 to 1,600 |
| One new message | 1 | 0 | 710 | 90 to 100 | 100 |
| First projection of the next session | 1,000 | 500 | | | |

The receipts cost the same CPU: the sync and copying the snapshot of 1,000 rooms
outweigh a small read. The chunks here are tiny; a real one holds more events.

The same ten receipts, renames and messages with and without a room list give
equal counts for every origin but two. Latest events and live indexing follow a
message on their own tasks, and read it from memory or from the store depending
on whether the room was unloaded in between; both stay within one and three
reads per message. No read has an unknown origin.

Recovery, in reads of the projection: one or two for each redaction of the
newest remembered event, at most one per room after missed syncs, none (the limit
is two)
after a late decryption, none for edits, echoes, late timestamps, thread replies
and a gap that a sync announces. Repeating the request adds none.

Twenty summaries retain about 28 kB, and 31 kB after fifty more events in every
room. One open timeline stays the only one with a subscriber, and no event stays
resident after eviction. Without rooms, as after logout, nothing is retained.

## Found on the way

- `listen_to_updates` in the SDK's `latest_events` takes a lagged broadcast for
  a closed one and stops. After one sync that changes more rooms than the
  channel holds, no latest event is computed for the rest of the session. It
  happened in about one of twelve runs with 1,000 rooms in one sync
  (`room_info_updates`, `Lagged(131)`), before the first projection. Not changed
  here; the test delivers 50 rooms per sync.
- Dropping a wiremock server inside a tokio task can spin (#2879); these tests
  use `with_mock_servers`.

## Limits

- An encrypted room still reads once per session, because its newest message may
  be one that cannot be decrypted, which the SDK's latest event leaves out.
- After a gap is filled with nothing but undecrypted messages, the room keeps
  its old position until its next message.
- A late decryption that changes only the order of the list, and not a preview,
  shows with the next update of the list, as before.
