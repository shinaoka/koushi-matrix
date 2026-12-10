use super::room_reply::settled_room_reply_targets;
use super::*;
use crate::timeline::test_support::live_tail_test_manager;

#[tokio::test]
async fn background_thread_receipt_settles_without_opening_a_thread_actor() {
    let mut manager = live_tail_test_manager(HashMap::new());
    let (tx, mut rx) = mpsc::unbounded_channel();
    manager.read_workers = ReadWorkerSupervisor::synthetic(tx, Duration::from_secs(30));
    let key = ReadStateKey::ThreadRead {
        room_id: "!room:example.invalid".into(),
        root_event_id: "$root".into(),
    };
    manager.read_workers.state.admit_background(
        manager.read_workers.state.session_generation(),
        key.clone(),
        ReadTarget::new("$reply".into()),
    );
    manager.wake_read_operation(&key).await;
    use futures_util::StreamExt;
    let (completion, ()) = tokio::join!(manager.read_workers.tasks.next(), async {
        rx.recv().await.unwrap().response.send(Ok(())).unwrap();
    });
    let completion = completion.unwrap();
    manager.handle_read_worker_completion(completion).await;
    assert_eq!(manager.read_workers.state.candidate_count(&key), 0);
    assert!(manager.timelines.is_empty());
}

use crate::timeline::test_support::timeline_item;
use koushi_protocol::event::TimelineViewportObservation;
use koushi_protocol::ids::TimelineGeneration;

fn reply(id: &str, root: &str) -> TimelineItem {
    let mut row = timeline_item(
        id,
        Some("Synthetic reply"),
        "@member:example.invalid",
        false,
    );
    row.thread_root = Some(root.to_owned());
    row
}

#[test]
fn settled_rows_require_current_visible_event_backed_thread_replies() {
    let mut hidden = reply("$hidden", "$a");
    hidden.is_hidden = true;
    let mut redacted = reply("$redacted", "$a");
    redacted.is_redacted = true;
    let mut encrypted = reply("$encrypted", "$a");
    encrypted.unable_to_decrypt = Some(koushi_protocol::event::TimelineUnableToDecrypt {
        session_id: None, reason: koushi_protocol::event::TimelineUnableToDecryptReason::MissingRoomKey,
        can_request_keys: false, recovery_stage: None, recovery_guidance: None,
    });
    let rows = vec![
        reply("$outside", "$a"),
        reply("$visible", "$b"),
        hidden,
        redacted,
        encrypted,
        timeline_item(
            "$ordinary",
            Some("Synthetic post"),
            "@member:example.invalid",
            false,
        ),
    ];
    let index = TimelinePositionIndex::from_items(7, TimelineGeneration(3), &rows);
    let observation = TimelineViewportObservation {
        display_window_revision: Some(5),
        settled_thread_reply_actor_generation: Some(7),
        settled_thread_reply_generation: Some(3),
        first_visible_event_id: Some("$visible".into()),
        last_visible_event_id: Some("$ordinary".into()),
        settled_thread_reply_event_ids: rows
            .iter()
            .filter_map(timeline_item_event_id)
            .map(str::to_owned)
            .collect(),
        ..Default::default()
    };
    let targets = |observation: &TimelineViewportObservation| {
        settled_room_reply_targets(&rows, 5, TimelineGeneration(3), &index, observation)
    };
    let eligible = targets(&observation);
    assert_eq!(eligible.len(), 1);
    assert_eq!(eligible[0].0, "$b");
    assert_eq!(eligible[0].1.event_id(), "$visible");
    for stale in [
        TimelineViewportObservation { visible_gap_ids: vec![koushi_protocol::event::TimelineGapId {topology_revision: 1, ordinal: 0}], ..observation.clone() },
        TimelineViewportObservation {
            display_window_revision: Some(4),
            ..observation.clone()
        },
        TimelineViewportObservation {
            settled_thread_reply_actor_generation: Some(6),
            ..observation.clone()
        },
        TimelineViewportObservation {
            settled_thread_reply_generation: Some(2),
            ..observation.clone()
        },
        TimelineViewportObservation {
            last_visible_event_id: None,
            ..observation.clone()
        },
        TimelineViewportObservation {
            first_visible_event_id: Some("$ordinary".into()),
            last_visible_event_id: Some("$visible".into()),
            ..observation.clone()
        },
    ] {
        assert!(targets(&stale).is_empty());
    }
}

#[tokio::test]
async fn room_reply_admission_requires_latest_sdk_evidence_and_writes_only_the_thread() {
    use crate::timeline::test_support::{room_key, test_timeline_actor_handle};
    use koushi_protocol::event::ThreadSummaryDto;
    let key = room_key();
    let rows = [reply("$prev", "$root"), reply("$latest", "$root")];
    let index = Arc::new(TimelinePositionIndex::from_items(
        7,
        TimelineGeneration(3),
        &rows,
    ));
    let target = |id: &str| {
        vec![(
            "$root".to_owned(),
            ReadTarget::with_position(id.to_owned(), index.evidence(id).unwrap()),
        )]
    };
    let mut handle = test_timeline_actor_handle();
    handle.position_rx = Some(watch::channel(index.clone()).1);
    let mut manager = live_tail_test_manager(HashMap::from([(key.clone(), handle)]));
    let (tx, mut rx) = mpsc::unbounded_channel();
    manager.read_workers = ReadWorkerSupervisor::synthetic(tx, Duration::from_secs(30));
    let read_key = ReadStateKey::ThreadRead {
        room_id: key.room_id().to_owned(),
        root_event_id: "$root".to_owned(),
    };

    manager
        .handle_settled_room_replies(&key, 7, target("$prev"))
        .await;
    assert!(manager.read_workers.state.persistence_snapshot().is_empty());
    let mut root = timeline_item(
        "$root",
        Some("Synthetic post"),
        "@member:example.invalid",
        false,
    );
    root.thread_summary = Some(ThreadSummaryDto {
        latest_event_id: Some("$latest".to_owned()),
        latest_timestamp_ms: Some(3),
        reply_count: 2,
        latest_sender: None,
        latest_sender_label: None,
        latest_body_preview: None,
        unread_count: 2,
    });
    manager
        .thread_root_projection_service
        .lock()
        .unwrap()
        .seed_canonical_root(key.room_id(), &root);
    manager
        .handle_settled_room_replies(&key, 7, target("$prev"))
        .await;
    manager
        .handle_settled_room_replies(&key, 6, target("$latest"))
        .await;
    manager.read_workers.send_read_receipts = false;
    manager
        .handle_settled_room_replies(&key, 7, target("$latest"))
        .await;
    assert!(manager.read_workers.state.persistence_snapshot().is_empty());

    manager.read_workers.send_read_receipts = true;
    manager
        .handle_settled_room_replies(&key, 7, target("$latest"))
        .await;
    manager
        .handle_settled_room_replies(&key, 7, target("$latest"))
        .await;
    let pending = manager.read_workers.state.persistence_snapshot();
    assert_eq!(pending.entries().len(), 1);
    assert!(
        manager
            .read_workers
            .state
            .has_candidate(&read_key, "$latest")
    );
    use futures_util::StreamExt;
    let (completion, ()) = tokio::join!(manager.read_workers.tasks.next(), async {
        let request = rx.recv().await.unwrap();
        assert_eq!(request.operation.key(), &read_key);
        assert_eq!(request.operation.target().event_id(), "$latest");
        request.response.send(Ok(())).unwrap();
    });
    manager
        .handle_read_worker_completion(completion.unwrap())
        .await;
    manager
        .handle_settled_room_replies(&key, 7, target("$latest"))
        .await;
    assert!(manager.read_workers.state.persistence_snapshot().is_empty());
    assert_eq!(manager.timelines.len(), 1);
}

#[test]
fn provisional_thread_activity_alone_cannot_acknowledge_the_latest_reply() {
    use crate::threads_list::{ThreadRootProjectionActivity, ThreadRootProjectionService};
    let mut service = ThreadRootProjectionService::default();
    let room = "!room:example.invalid";
    let root = "$root";
    let reply_id = "$historical";
    service.observe(ThreadRootProjectionActivity {
        room_id: room.into(),
        root_event_id: root.into(),
        activity_event_id: reply_id.into(),
        activity_timestamp_ms: Some(1),
        activity_sender: None,
        activity_sender_label: None,
        activity_body_preview: None,
    });
    // An old reply in a paginated window supplies a display floor. The SDK
    // has not identified the thread's latest event in this room.
    assert_eq!(
        service
            .current_aggregate(room, root)
            .unwrap()
            .latest_event_id
            .as_deref(),
        Some(reply_id)
    );
    assert!(!service.can_observe_latest_reply(room, root, reply_id));
}
