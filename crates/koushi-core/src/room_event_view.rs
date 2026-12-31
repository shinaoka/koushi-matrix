//! Cheap per-account joined-room latest-event facts for sampled consumers.
//!
//! The MCP `wait_for_events` feed only needs each joined room's latest-event
//! facts, not the whole account state. Core owns that projection here so a
//! tick can read it without cloning `AppState` or rescanning an unchanged room
//! collection.

/// Test-only work counters for the room-event view path.
#[cfg(any(test, feature = "test-hooks"))]
pub mod counters {
    use std::cell::Cell;

    thread_local! {
        static WHOLE_STATE_SNAPSHOT_CLONES: Cell<u64> = const { Cell::new(0) };
        static ROOM_FACT_VISITS: Cell<u64> = const { Cell::new(0) };
    }

    pub fn reset() {
        WHOLE_STATE_SNAPSHOT_CLONES.with(|value| value.set(0));
        ROOM_FACT_VISITS.with(|value| value.set(0));
    }

    pub fn record_whole_state_snapshot_clone() {
        WHOLE_STATE_SNAPSHOT_CLONES.with(|value| value.set(value.get() + 1));
    }

    pub fn whole_state_snapshot_clones() -> u64 {
        WHOLE_STATE_SNAPSHOT_CLONES.with(Cell::get)
    }

    pub fn record_room_fact_visit() {
        ROOM_FACT_VISITS.with(|value| value.set(value.get() + 1));
    }

    pub fn room_fact_visits() -> u64 {
        ROOM_FACT_VISITS.with(Cell::get)
    }
}
