# Live search index batching

The desktop store config gives ordinary rooms a 15 minute window and
low-priority rooms a 24 hour window. The clock starts at the first waiting
message. Subsequent messages join that window without extending it. The SDK
checks the current priority when it drains the queue.

The event-cache database records pending identifiers in the same transaction
as the cached events. The queue references the existing event records and
holds no duplicate message bodies. A drain reads the current cached events,
commits batches of at most 512 events, and acknowledges each committed prefix.
A replacement delivery gets a fresh sequence so acknowledgement cannot remove
an update that arrived after the snapshot. The worker retains the ordinary
immediate route for edits, redactions, and late decryption.

The [architecture overview](../architecture/overview.md) and
[search history crawler contract](../architecture/state-machine.md#search-history-crawler)
describe the shared boundary. Historical scans continue to fill gaps and
skip roots owned by the live queue. The history actor applies the room's
priority interval to automatic catch-up. Existing SQLite stores receive a
schema migration. Rolling back to an older client requires letting the new
client drain any pending queue first if immediate search coverage is needed.

Independent design and diff review covered transactional admission, redaction
ordering, pagination overlap, room priority changes, and bounded acknowledgement.
The overlap path refreshes the pending sequence, and the timer scans one
summary per pending room. The regression suite covers scheduling, reopen,
priority changes, immediate redaction, and acknowledgement of a stale snapshot.

## Local measurement

On the Apple silicon Mac, an optimized headless client used the production
encrypted SQLite and Tantivy ngram stores. Both runs started from cold copies
of an index with 10,000 documents in each of two rooms. Each run received the
same 180 synthetic messages and verified every document after the final drain.
The batched run used 5 and 20 second windows to exercise both deadlines within
the benchmark. The two trial pairs ran in opposite order.

| Measurement for all 180 messages | Immediate | Batched | Reduction |
| --- | ---: | ---: | ---: |
| Process CPU time | 27.86 s | 1.18 s | 95.8% |
| Process physical SSD reads | 11.20 MiB | 11.11 MiB | 0.8% |
| Process physical SSD writes | 172.54 MiB | 33.95 MiB | 80.3% |
| Decrypted index bytes read | 294.55 MiB | 3.60 MiB | 98.8% |
| Index file opens | 3,471 | 44 | 98.7% |

The physical read counters came from macOS `proc_pid_rusage`. Query caches
and the filesystem cache make their counts differ from the search reader's
logical byte counter. The physical read difference was small in this fixture.
These measurements cover the SDK indexing path in an isolated process.
Production workloads may have additional event-cache and history-crawler I/O.

The optimized regression cases passed in `client_session::live_search_tests`.
The ignored `benchmark_live_search_batching` test is the repeatable workload.
The original immediate path failed the regression that requires a newly
synced root to wait while the ordinary SDK writer processes its sync batch.

The full Core and SDK library suites passed with 2,752 and 342 tests
respectively. The SDK source change is preserved in local fork commit
`071dc787a`.

## Production queue observation

A room message entered the local queue at 15:07:17 JST. Its search index
metadata changed at 15:22:46.401, and its queue entry disappeared by
15:22:46.411. The worker acknowledged it 29.3 seconds after the ordinary
room's 15 minute delay expired, within the 30 second polling interval.
The cached event remained present both before and after the acknowledgement.

| Window | Duration | Process CPU average | Physical SSD read |
| --- | ---: | ---: | ---: |
| Before index activity | 10.003 s | 1.00% | 3.57 MiB |
| Index directory activity through acknowledgement | 0.101 s | 33.30% | 24 KiB |
| After acknowledgement | 10.005 s | 3.58% | 112 KiB |

The processing window consumed 33.6 ms of total process CPU time. Counters
are for the running app, so unrelated app work may contribute to them.
