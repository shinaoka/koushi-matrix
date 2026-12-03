# Cold Room history release

The Desktop performance report measured a Room with zero unread events and
11,602 canonical timeline items with only 120 display items. Across 14
resident Room actors, the canonical structs and text accounted for at least
70.7 MB. This reopens the measured retention work parked under #1230. The
headline process footprint is not a measurement of the savings from retirement.

## Contract

- The manager uses committed Room projection demand to make the previous
  foreground Room a retirement candidate. Thread and Focused actors and Sliding
  Sync room intent maintain their own lifetimes. A late Ready signal for a
  reselected room or a replaced actor generation has no effect.
- Use an ordinary actor mailbox fence, ordered behind the Room commands already
  accepted at that actor. The actor reports readiness on the same manager
  mailbox it uses for its read-boundary observations. The manager therefore
  processes those observations before the fence report. A second, bounded
  admission serial rejects readiness if new actor work is accepted after the
  fence. Scoped reads racing the end of their source use their existing
  generation-fenced unavailable outcome.
- The actor defers Ready while accepted actor-bound work still owns the
  timeline. Manager-owned read candidates, active operations, applies, retries,
  waiters, mutations, and enqueue workers are independent retirement guards.
  These guards are checked at the manager, regardless of whether the room has
  a local read correlation. A captured Ready is reconsidered on settlement;
  later navigation is not needed to release a now-idle room.
- Preserve acknowledged Room read IDs in lightweight manager-owned state
  across retirement. Re-entry combines that evidence with the SDK's observed
  marker before the initial projection. Only order evidence in the replacement
  window may prove that the SDK marker supersedes the retained acknowledgement.
  Both RoomActor actions and TimelineManager read completions record an
  acknowledgement there before publishing their success.
- The manager invalidates the exact retiring generation before transferring
  the closed handle to a bounded cleanup owner. Intentional shutdown cancels
  and joins the actor loop, actor-owned tasks, and handle-owned auxiliary
  tasks. The single cleanup slot does not block selection of another Room.
  Re-entry into its retiring Room waits for that slot before installing the
  replacement. Its cleared Activity and device-advisory projections are
  separate from the durable SDK cache and shared thread-summary service.
  The SDK can shrink the loaded cache when its last subscriber is released.

## Implementation and verification

1. In `timeline/actor.rs` and `timeline/media_browser.rs`, add a cooperative
   shutdown selection outside the actor loop and aggregate ownership of child
   task settlement on stop. Test that a blocked loop and its child have both
   stopped before the shutdown acknowledgement.
2. In `timeline/manager.rs`, `timeline/navigation.rs`, and a dedicated
   `timeline/cold_room.rs`, connect committed Room selection, ordered readiness,
   and settlement wake-up. Write the real Room switch/re-entry check first and
   require a resident actor's removal, a new InitialItems generation on return,
   and unchanged sync-room intent.
3. In `timeline/read_state.rs`, preserve acknowledged Room boundaries and
   prove the queued viewport report, explicit read without local correlation,
   delayed SDK marker, and rapid A→B→A cases. Prove admitted actor-bound work
   settles before the old actor goes away.
4. Run the focused Core timeline suites, desktop diagnostics tests, type/lint
   checks and architecture gates. The PR does not claim an RSS reduction until
   measured on a matching workload.

Independent review approved the ordered mailbox contract and integrated source
after generation fencing, per-Room operation leases, owned teardown, and
acknowledgement ordering were addressed. The headless regressions verify both
the retired actor and eviction of loaded SDK chunks. The existing read
operation and the event read back from storage use only synthetic data.
