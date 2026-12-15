use std::time::Duration;

use koushi_state::{AppAction, CurrentDeviceTrustState};
use tokio::sync::{mpsc, oneshot};

use crate::account::actor::{AccountActorHandle, AccountMessage};
use crate::account::test_support::{
    acknowledge_next_verified_projection, consume_initial_unknown_trust_projection,
    inspect_session_runtime, login_gated_actor, recv_account_action_with_sliding_sync_effects,
    shutdown_and_ack,
};

async fn inspect_own_session_schedule(
    handle: &AccountActorHandle,
) -> (bool, bool, bool, Option<usize>) {
    let (response, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectOwnSessionSchedule { response })
            .await
    );
    result.await.expect("own-session schedule inspection")
}

async fn own_session_check_generation(handle: &AccountActorHandle) -> u64 {
    let (response, result) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectOwnSessionCheckGeneration { response })
            .await
    );
    result.await.expect("own-session generation inspection")
}

async fn promote(handle: &AccountActorHandle, action_rx: &mut mpsc::Receiver<Vec<AppAction>>) {
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: CurrentDeviceTrustState::Verified,
            })
            .await
    );
    acknowledge_next_verified_projection(handle, action_rx).await;
}

async fn demote_through_trust_gate(
    handle: &AccountActorHandle,
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
) {
    assert!(
        handle
            .send(AccountMessage::CurrentDeviceTrustChanged {
                generation: 2,
                trust: CurrentDeviceTrustState::Unverified,
            })
            .await
    );
    let (generation, transition_id) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let actions = recv_account_action_with_sliding_sync_effects(handle, action_rx).await;
            if let Some((generation, transition_id)) =
                actions.iter().find_map(|action| match action {
                    AppAction::AuthoritativeDeviceTrustChanged {
                        generation,
                        transition_id,
                        trust: CurrentDeviceTrustState::Unverified,
                    } => Some((*generation, *transition_id)),
                    _ => None,
                })
            {
                break (generation, transition_id);
            }
        }
    })
    .await
    .expect("demotion projection action");
    assert!(
        handle
            .send(AccountMessage::TrustProjectionApplied {
                generation,
                transition_id,
                ready: false,
                locked: false,
            })
            .await
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if inspect_session_runtime(handle).await == (true, false, false, true) {
                break;
            }
            crate::executor::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("trust-gate demotion stops the normal runtime children");
}

#[tokio::test]
async fn trust_gate_demotion_retires_the_own_session_check_and_repromotion_rearms_it() {
    let (handle, mut action_rx) = login_gated_actor().await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    let (in_flight, aborted) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: vec!["STALEINVENTORY1".to_owned()],
                in_flight: Some(in_flight),
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::SyncConnectivityChanged { proven: true })
            .await
    );
    promote(&handle, &mut action_rx).await;

    let (key, timer, task, inventory) = inspect_own_session_schedule(&handle).await;
    assert!(key, "the seeded schedule belongs to the session");
    assert!(timer || task);
    assert_eq!(inventory, Some(1));

    demote_through_trust_gate(&handle, &mut action_rx).await;
    tokio::time::timeout(Duration::from_secs(5), aborted)
        .await
        .expect("the demotion retires the in-flight check")
        .expect_err("the retired check must be dropped without settling");
    assert_eq!(
        inspect_own_session_schedule(&handle).await,
        (false, false, false, None),
        "trust-gate demotion must retire the timer, task, and stale inventory"
    );

    promote(&handle, &mut action_rx).await;
    assert!(
        handle
            .send(AccountMessage::SyncConnectivityChanged { proven: true })
            .await
    );
    let (key, timer, task, inventory) = inspect_own_session_schedule(&handle).await;
    assert!(key, "re-promotion must rearm the own-session check");
    assert!(
        timer || task,
        "the rearmed schedule must own a timer or check task"
    );
    assert!(
        matches!(inventory, None | Some(0)),
        "the stale inventory must not survive demotion: {inventory:?}"
    );
    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn a_due_check_while_unpromoted_retires_the_schedule_so_repromotion_rearms_it() {
    let (handle, mut action_rx) = login_gated_actor().await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: vec!["STALEINVENTORY2".to_owned()],
                in_flight: None,
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::SyncConnectivityChanged { proven: true })
            .await
    );
    assert_eq!(
        inspect_own_session_schedule(&handle).await,
        (true, false, false, Some(1)),
        "an unpromoted session has no timer or task"
    );
    let generation = own_session_check_generation(&handle).await;
    assert!(
        handle
            .send(AccountMessage::OwnSessionCheckDue { generation })
            .await
    );
    assert_eq!(
        inspect_own_session_schedule(&handle).await,
        (false, false, false, None),
        "a due notification while unpromoted must retire the schedule instead of stranding it"
    );

    promote(&handle, &mut action_rx).await;
    let (key, timer, task, inventory) = inspect_own_session_schedule(&handle).await;
    assert!(key, "re-promotion must rearm the retired schedule");
    assert!(timer || task);
    assert!(
        matches!(inventory, None | Some(0)),
        "the stale inventory must not survive the retired due check: {inventory:?}"
    );
    shutdown_and_ack(&handle).await;
}

#[tokio::test]
async fn a_schedule_with_a_stale_key_but_no_timer_or_task_is_rearmed() {
    let (handle, mut action_rx) = login_gated_actor().await;
    consume_initial_unknown_trust_projection(&mut action_rx).await;
    assert!(
        handle
            .send(AccountMessage::SeedOwnSessionInventory {
                other_device_ids: vec!["STALEINVENTORY3".to_owned()],
                in_flight: None,
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::SyncConnectivityChanged { proven: true })
            .await
    );
    promote(&handle, &mut action_rx).await;

    let (key, timer, task, _) = inspect_own_session_schedule(&handle).await;
    assert!(key);
    assert!(
        timer || task,
        "a matching key without a live timer or task must arm a new schedule"
    );
    shutdown_and_ack(&handle).await;
}
