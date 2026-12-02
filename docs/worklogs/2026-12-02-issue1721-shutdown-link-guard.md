# #1721: assert the cached link where shutdown leaves it

## What was still wrong

The persisted-link loss behind #1721 was product-side and is already fixed in
the vendored SDK (#2011, moved in by #2027 and #2037). The contract still only
observed the result indirectly: after a restore, `cached_delivery` waited for the
room timeline to publish the persisted event, and a lost link could only end
that wait as a 30 s silence or the 180 s backstop. The failure therefore still
looked like a load-sensitive timeout even though the damaged store was already
written by the first runtime's `CoreRuntime::shutdown()`.

The post-timeout reader also pinned the event-cache schema at version 18. The
vendored SDK now migrates to version 20 (`#2244` and its SDK bump), so the old
payload always degraded to `Err("unsupported cache schema")` instead of naming
the link state.

## What changed

`crates/koushi-core-testkit/tests/contracts/event_cache_lifecycle.rs` only:

- Immediately after the ordered shutdown, read the persisted store and assert
  that `$cache-first:localhost` is still `PersistedCacheEvent::Linked`. This is
  the observable the shutdown owns; a regression now fails there, before the
  restore and before any wait budget.
- Rename the reader from `persisted_event_after_timeout` to `persisted_event`,
  since it now also reads at the shutdown boundary.
- Pin the reader to event-cache schema 20 and build the unit-test fixture from
  that constant. A vendor bump must update the constant deliberately instead of
  silently reading an unknown layout.

No accepted-delivery assertion was removed or relaxed. The cached event still
has to arrive in the room's initial timeline window with phase 1 carrying an
empty server timeline.

## RED and GREEN

RED uses the same Koushi tree as the last commit before #2027 (`77c7ab2fd`), with
`vendor/matrix-rust-sdk` at `bf89d541d` (the pre-fix pointer) and only the new
assertion applied. 24 concurrent copies of the focused test plus 18 CPU burners,
20 rounds:

```text
17 / 480 attempts failed, every one at the new assertion:
left: Ok(Unlinked)
right: Ok(Linked)
```

A loaded run that stops at the first failing attempt exits 101. GREEN is the
current tree (`fab0387a8` plus this change) under the same 24 + 18 harness:
480 / 480 attempts passed, exit 0.

Focused suite: `event_cache_lifecycle::` passed 7 / 7.

## Why this closes the issue rather than moving the bound

The root cause is the SDK's shutdown write ordering, and its owner fixed it. No
test wait could prevent that transition because it happens inside shutdown. The
new assertion makes that same transition fail deterministically, at the point
the store is written, so the issue's known failure no longer depends on how
loaded the machine is. The remaining 30 s window is only the general silence
watchdog for a different, unknown stall; it is not part of this issue's path.
