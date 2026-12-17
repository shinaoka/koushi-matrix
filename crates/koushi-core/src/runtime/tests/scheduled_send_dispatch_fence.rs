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
const RETRY_AT_MS: u64 = ORIGINAL_SEND_AT_MS + 30_000;

fn request(sequence: u64) -> RequestId {
    RequestId {
        connection_id: RuntimeConnectionId(2535),
        sequence,
    }
}

fn local_item(handle: ScheduledSendHandle, is_dispatching: bool) -> ScheduledSendItem {
    ScheduledSendItem {
        scheduled_id: SCHEDULED_ID.to_owned(),
        room_id: ROOM.to_owned(),
        thread_root_event_id: None,
        body: ORIGINAL_BODY.to_owned(),
        document: None,
        send_at_ms: ORIGINAL_SEND_AT_MS,
        handle,
        is_dispatching,
    }
}

fn state_with(item: ScheduledSendItem) -> AppState {
    let mut state = ready_session_with_gate(true);
    state
        .scheduled_sends
        .items
        .insert(SCHEDULED_ID.to_owned(), item);
    state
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

/// Run one command and return `(dispatched, events, account messages)`.
async fn run_command(
    actor: &mut AppActor,
    events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    account: &mut mpsc::Receiver<AccountMessage>,
    command: CoreCommand,
) -> (bool, Vec<CoreEvent>, Vec<AccountMessage>) {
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
    let mut queued = Vec::new();
    while let Ok(message) = account.try_recv() {
        queued.push(message);
    }
    (dispatched, drained, queued)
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

/// The whole local case against one item: the runtime's own dispatch-start
/// action arms the fence, both mutations are refused with nothing changed or
/// queued for the account actor, and the dispatch's settle action re-opens the
/// item for editing.
#[tokio::test]
async fn a_local_send_is_fenced_until_its_dispatch_settles() {
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, mut events, ..) = app_actor_event_navigation_fixture(
        data.path(),
        state_with(local_item(ScheduledSendHandle::Local, false)),
    );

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

    for command in [cancel_command(request(1)), reschedule_command(request(2))] {
        let request_id = command.request_id();
        let (dispatched, events, queued) =
            run_command(&mut actor, &mut events, &mut account, command).await;
        assert!(!dispatched, "an in-flight item admits no mutation");
        assert_refused(&events, request_id);
        assert!(
            queued.is_empty(),
            "the refusal must not reach the account actor: {} messages",
            queued.len()
        );
        let item = actor
            .state
            .scheduled_sends
            .items
            .get(SCHEDULED_ID)
            .expect("the in-flight item stays in the store");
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

    // The dispatch settles as a retry; the item is editable again.
    actor
        .reduce_app_action(AppAction::ScheduledSendDispatchFailed {
            scheduled_id: SCHEDULED_ID.to_owned(),
            retry_at_ms: RETRY_AT_MS,
        })
        .await;
    let (dispatched, events, _queued) = run_command(
        &mut actor,
        &mut events,
        &mut account,
        reschedule_command(request(3)),
    )
    .await;
    assert!(dispatched, "a settled item is editable again: {events:?}");
    let item = actor
        .state
        .scheduled_sends
        .items
        .get(SCHEDULED_ID)
        .expect("the item stays put");
    assert_eq!(item.body, EDITED_BODY);
    assert_eq!(item.send_at_ms, EDITED_SEND_AT_MS);
    assert!(!item.is_dispatching);
}

/// The fence is `Local`-only: a server-handle item mid delivery check is still
/// cancellable through the account actor, which validates the current
/// `delay_id` itself (#2524). Without the discriminator this would start
/// refusing a cancel the server path can serve.
#[tokio::test]
async fn a_server_item_mid_check_is_not_refused_by_the_local_fence() {
    let data = tempfile::tempdir().expect("runtime data directory");
    let (mut actor, _, _, mut account, mut events, ..) = app_actor_event_navigation_fixture(
        data.path(),
        state_with(local_item(
            ScheduledSendHandle::Server {
                delay_id: "delay-2535".to_owned(),
            },
            true,
        )),
    );

    let request_id = request(1);
    let (_, events, queued) = run_command(
        &mut actor,
        &mut events,
        &mut account,
        cancel_command(request_id),
    )
    .await;

    assert!(
        !events.iter().any(|event| matches!(
            event,
            CoreEvent::OperationFailed {
                request_id: failed,
                ..
            } if *failed == request_id
        )),
        "the local fence must not answer for a server handle: {events:?}"
    );
    assert!(
        matches!(
            queued.as_slice(),
            [AccountMessage::CancelServerDelayedSend {
                request_id: queued_request,
                delay_id,
                ..
            }] if *queued_request == request_id && delay_id == "delay-2535"
        ),
        "the cancel still goes to the account actor's own validation: {} messages",
        queued.len()
    );
}
