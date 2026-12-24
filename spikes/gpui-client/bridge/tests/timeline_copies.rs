//! #2701: a small update copies the rows it changes, not the whole list.
//!
//! Every row carries a body of one unusual size, so the number of allocations
//! of that size is the number of rows whose payload was copied.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

use koushi_gpui_bridge::timeline::{ListOp, TimelineModel};
use koushi_protocol::{TimelineEvent, TimelineItem, TimelineItemId, TimelineKey};
use serde_json::json;

const BODY_LEN: usize = 4099;

thread_local! {
    static BODIES: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() == BODY_LEN {
            BODIES.set(BODIES.get() + 1);
        }
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn row(id: usize, fill: &str) -> TimelineItem {
    serde_json::from_value(json!({
        "id": TimelineItemId::Event { event_id: format!("$event-{id}") },
        "sender": null, "body": fill.repeat(BODY_LEN), "timestamp_ms": null,
        "in_reply_to_event_id": null,
    }))
    .unwrap()
}

fn copied(model: &mut TimelineModel, diffs: serde_json::Value) -> (usize, Vec<ListOp>) {
    let event: TimelineEvent = serde_json::from_value(json!({"ItemsUpdated": {
        "key": model.key, "generation": 1, "batch_id": 1, "diffs": diffs,
    }}))
    .unwrap();
    BODIES.set(0);
    let ops = model.apply(&event);
    (BODIES.get(), ops)
}

#[test]
fn a_small_update_copies_only_the_rows_it_changes() {
    for history in [10, 1000] {
        let key: TimelineKey = serde_json::from_value(json!({
            "account_key": "@member1:example.invalid",
            "kind": {"Room": {"room_id": "!room:example.invalid"}},
        }))
        .unwrap();
        let mut model = TimelineModel::new(key.clone());
        let rows: Vec<_> = (0..history).map(|id| row(id, "a")).collect();
        let initial: TimelineEvent = serde_json::from_value(json!({"InitialItems": {
            "key": key, "request_id": null, "generation": 1, "items": rows,
        }}))
        .unwrap();
        model.apply(&initial);
        assert_eq!(model.items.len(), history);

        let append = json!([{"PushBack": {"item": row(history, "a")}}]);
        let (copies, ops) = copied(&mut model, append);
        assert_eq!(copies, 1, "append to {history} rows");
        let end = history..history;
        assert_eq!(ops, [ListOp::Splice { old: end, new: 1 }]);

        let edit = json!([{"Set": {"index": 3, "item": row(3, "b")}}]);
        let (copies, ops) = copied(&mut model, edit);
        assert_eq!(copies, 1, "edit in {history} rows");
        assert_eq!(ops, [ListOp::Remeasure(3..4)]);

        let (copies, _) = copied(&mut model, json!([{"Remove": {"index": 0}}]));
        assert_eq!(copies, 0, "removal from {history} rows");
    }
}
