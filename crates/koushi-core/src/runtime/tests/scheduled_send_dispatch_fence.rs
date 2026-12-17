//! #2535: a local scheduled send that is already dispatching owns its row.
//!
//! `ScheduledSendDispatchStarted` sets `is_dispatching` before the captured
//! document leaves for the account actor, and only the dispatch's own settle
//! action clears it. Cancel and reschedule therefore have to refuse while that
//! flag is set: otherwise the in-flight send still delivers its captured
//! document while the row is removed or replaced, and a stale completion lands
//! on the replacement because both share the `scheduled_id`.

use super::*;
use koushi_state::{ComposerDocument, ScheduledSendHandle, ScheduledSendItem};

const ROOM: &str = "!scheduled-dispatch-fence-room:example.invalid";
const SCHEDULED_ID: &str = "scheduled-dispatch-fence-1";
const ORIGINAL_BODY: &str = "body already being sent";
const ORIGINAL_SEND_AT_MS: u64 = 1_900_000_000_000;
const EDITED_BODY: &str = "replacement body";
const EDITED_SEND_AT_MS: u64 = 1_900_000_600_000;

fn request(sequence: u64) -> RequestId {
    RequestId {
        connection_id: RuntimeConnectionId(2535),
        sequence,
    }
}

/// A ready session holding one local scheduled send with `is_dispatching` set
/// as the runtime sets it when the dispatch starts.
fn state_with_dispatching_local_item() -> AppState {
    let mut state = ready_session_with_gate(true);
    state.scheduled_sends.items.insert(
        SCHEDULED_ID.to_owned(),
        ScheduledSendItem {
            scheduled_id: SCHEDULED_ID.to_owned(),
            room_id: ROOM.to_owned(),
            thread_root_event_id: None,
            body: ORIGINAL_BODY.to_owned(),
            document: None,
            send_at_ms: ORIGINAL_SEND_AT_MS,
            handle: ScheduledSendHandle::Local,
            is_dispatching: true,
        },
    );
    state
}

/// Runs one command against a fresh fixture and returns `(dispatched, events)`.
async fn dispatch(command: CoreCommand) -> (bool, Vec<CoreEvent>) {
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, mut events, ..) =
        app_actor_event_navigation_fixture(data.path(), state_with_dispatching_local_item());
    let dispatched = actor
        .handle_public_command(CoreCommandEnvelope::Public {
            command,
            composer_permit: None,
            admission: None,
        })
        .await;
    let mut drained = Vec::new();
    while let Ok(event) = events.try_recv() {
        drained.push(event);
    }
    // Drained unconditionally: a queued message would make teardown wait.
    while account.try_recv().is_ok() {}
    (dispatched, drained)
}

fn cancel_command(request_id: RequestId) -> CoreCommand {
    CoreCommand::App(AppCommand::CancelScheduledSend {
        request_id,
        scheduled_id: SCHEDULED_ID.to_owned(),
    })
}

fn reschedule_command(request_id: RequestId) -> CoreCommand {
    CoreCommand::App(AppCommand::RescheduleScheduledSend {
        request_id,
        scheduled_id: SCHEDULED_ID.to_owned(),
        document: ComposerDocument::from_plain_text(EDITED_BODY.to_owned()),
        send_at_ms: EDITED_SEND_AT_MS,
    })
}

fn assert_refused(events: &[CoreEvent], request_id: RequestId) {
    assert!(
        events.iter().any(|event| matches!(
            event,
            CoreEvent::OperationFailed {
                request_id: failed,
                failure: CoreFailure::TimelineOperationFailed {
                    kind: TimelineFailureKind::InvalidSendState,
                },
            } if *failed == request_id
        )),
        "the refusal must be reported for the request, not silently accepted: {events:?}"
    );
}

fn assert_item_untouched(actor: &AppActor) {
    let item = actor
        .state
        .scheduled_sends
        .items
        .get(SCHEDULED_ID)
        .expect("the in-flight item must stay in the store");
    assert_eq!(item.body, ORIGINAL_BODY, "a refused edit changes no text");
    assert_eq!(
        item.send_at_ms, ORIGINAL_SEND_AT_MS,
        "a refused edit changes no time"
    );
    assert!(
        item.is_dispatching,
        "only the dispatch's own settle action may clear the flag"
    );
}

/// The runtime, not the test, arms the fence: `ScheduledSendDispatchStarted`
/// marks the item dispatching, and the very next cancel is refused. This pins
/// the premise the other cases hand-build, so a runtime that stopped setting
/// the flag would fail here instead of quietly losing the fence.
#[tokio::test]
async fn a_started_dispatch_arms_the_fence() {
    let mut state = state_with_dispatching_local_item();
    state
        .scheduled_sends
        .items
        .get_mut(SCHEDULED_ID)
        .expect("fixture item")
        .is_dispatching = false;
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, mut events, ..) =
        app_actor_event_navigation_fixture(data.path(), state);

    actor
        .reduce_app_action(AppAction::ScheduledSendDispatchStarted {
            scheduled_id: SCHEDULED_ID.to_owned(),
        })
        .await;
    assert!(
        actor
            .state
            .scheduled_sends
            .items
            .get(SCHEDULED_ID)
            .expect("fixture item")
            .is_dispatching,
        "the dispatch-start action is what arms the fence"
    );

    let request_id = request(1);
    let dispatched = actor
        .handle_public_command(CoreCommandEnvelope::Public {
            command: cancel_command(request_id),
            composer_permit: None,
            admission: None,
        })
        .await;
    let mut drained = Vec::new();
    while let Ok(event) = events.try_recv() {
        drained.push(event);
    }
    while account.try_recv().is_ok() {}

    assert!(!dispatched);
    assert_refused(&drained, request_id);
}

/// The fence is `Local`-only: a server-handle item mid delivery check is still
/// cancellable through the account actor, which validates the current
/// `delay_id` itself (#2524). Without the discriminator this case would start
/// refusing a cancel that the server path can serve.
#[tokio::test]
async fn a_server_item_mid_check_is_not_refused_by_the_local_fence() {
    let mut state = ready_session_with_gate(true);
    state.scheduled_sends.items.insert(
        SCHEDULED_ID.to_owned(),
        ScheduledSendItem {
            scheduled_id: SCHEDULED_ID.to_owned(),
            room_id: ROOM.to_owned(),
            thread_root_event_id: None,
            body: ORIGINAL_BODY.to_owned(),
            document: None,
            send_at_ms: ORIGINAL_SEND_AT_MS,
            handle: ScheduledSendHandle::Server {
                delay_id: "delay-2535".to_owned(),
            },
            is_dispatching: true,
        },
    );
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, mut events, ..) =
        app_actor_event_navigation_fixture(data.path(), state);

    let request_id = request(2);
    actor
        .handle_public_command(CoreCommandEnvelope::Public {
            command: cancel_command(request_id),
            composer_permit: None,
            admission: None,
        })
        .await;

    let mut drained = Vec::new();
    while let Ok(event) = events.try_recv() {
        drained.push(event);
    }
    assert!(
        !drained.iter().any(|event| matches!(
            event,
            CoreEvent::OperationFailed {
                request_id: failed,
                ..
            } if *failed == request_id
        )),
        "the local fence must not answer for a server handle: {drained:?}"
    );
    assert!(
        matches!(
            account.try_recv(),
            Ok(AccountMessage::CancelServerDelayedSend {
                request_id: queued,
                delay_id,
                ..
            }) if queued == request_id && delay_id == "delay-2535"
        ),
        "the cancel is still handed to the account actor's own validation"
    );
}

#[tokio::test]
async fn cancelling_a_local_scheduled_send_while_it_dispatches_is_refused() {
    let request_id = request(1);
    let (dispatched, events) = dispatch(cancel_command(request_id)).await;

    assert!(!dispatched, "the runtime must not dispatch the cancel");
    assert_refused(&events, request_id);
}

#[tokio::test]
async fn rescheduling_a_local_scheduled_send_while_it_dispatches_is_refused() {
    let request_id = request(2);
    let (dispatched, events) = dispatch(reschedule_command(request_id)).await;

    assert!(!dispatched, "the runtime must not dispatch the reschedule");
    assert_refused(&events, request_id);
}

/// The state half of the same fence: the refused command leaves the in-flight
/// item exactly as the dispatch captured it, so the stale completion still
/// settles the item it actually sent.
#[tokio::test]
async fn a_refused_cancel_and_reschedule_leave_the_in_flight_item_untouched() {
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, _events, ..) =
        app_actor_event_navigation_fixture(data.path(), state_with_dispatching_local_item());

    for command in [cancel_command(request(3)), reschedule_command(request(4))] {
        actor
            .handle_public_command(CoreCommandEnvelope::Public {
                command,
                composer_permit: None,
                admission: None,
            })
            .await;
        assert_item_untouched(&actor);
    }
    while account.try_recv().is_ok() {}
}

/// The fence is the flag, not the item: a settled local item still accepts an
/// edit, so the refusal does not outlive the dispatch.
#[tokio::test]
async fn a_settled_local_scheduled_send_is_still_reschedulable() {
    let mut state = state_with_dispatching_local_item();
    state
        .scheduled_sends
        .items
        .get_mut(SCHEDULED_ID)
        .expect("fixture item")
        .is_dispatching = false;
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, mut events, ..) =
        app_actor_event_navigation_fixture(data.path(), state);

    let dispatched = actor
        .handle_public_command(CoreCommandEnvelope::Public {
            command: reschedule_command(request(5)),
            composer_permit: None,
            admission: None,
        })
        .await;

    assert!(dispatched, "a settled item is editable again");
    let item = actor
        .state
        .scheduled_sends
        .items
        .get(SCHEDULED_ID)
        .expect("the item stays put");
    assert_eq!(item.body, EDITED_BODY);
    assert_eq!(item.send_at_ms, EDITED_SEND_AT_MS);
    assert!(!item.is_dispatching);
    while events.try_recv().is_ok() {}
    while account.try_recv().is_ok() {}
}
