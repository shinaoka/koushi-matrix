//! `saved_messages`: Rust-owned personal saved messages (#60) against a
//! disposable local homeserver.
//!
//! Proves the Phase A headless contract end to end:
//! - Initial `List` against absent `app.koushi.saved_messages` returns empty.
//! - `Save` persists `{ room_id, event_id, ts }` in private global
//!   `account_data` in deterministic newest-save-first order.
//! - Duplicate `Save` is idempotent and preserves the original timestamp.
//! - Raw homeserver account_data contains ONLY `items[*].{room_id, event_id, ts}`
//!   (no bodies, snippets, senders, or room names).
//! - `Unsave` removes the target; unsaving a non-saved item fails with
//!   `SavedMessagesFailureKind::NotSaved`.
//! - Restarting `CoreRuntime` on the same stores and restoring the session
//!   automatically hydrates the persisted list (saved item still present,
//!   unsaved item still gone).
//! - An out-of-band account_data update from a second session reconciles on
//!   `List`.
//!
//! Every printed token and failure message is strictly private-data-free.

use std::path::Path;

use koushi_core::CoreRuntime;
use koushi_protocol::{
    command::{AccountCommand, CoreCommand, SavedMessagesRequest, SyncCommand, TimelineCommand},
    event::{AccountEvent, CoreEvent},
    failure::CoreFailure,
    ids::{AccountKey, RequestId, TimelineKey, TimelineKind},
};
use koushi_state::{
    AuthSecret, ComposerDocument, LoginRequest, SavedMessageItem, SavedMessagesFailureKind,
    SavedMessagesLoadState, SavedMessagesOperation, SavedMessagesOperationState,
    normalize_saved_messages,
};
use matrix_sdk::ruma::events::GlobalAccountDataEventType;

use super::CoreConnection;
use super::cleanup::cleanup_logged_in_runtime;
use super::event_wait::{
    QaEventDeadline, subscribe_timeline_for_qa, wait_for_ready_snapshot,
    wait_for_send_flow_completion, wait_for_session_restored, wait_for_sync_stopped,
};
use super::fixtures::create_room_for_qa;
use super::participants::{
    QaParticipantLoginGate, QaParticipantLoginOutcome, login_synced_participant_for_qa,
    qa_data_dir, start_qa_runtime,
};
use super::registry::{EVENT_TIMEOUT, QaConfig};

const SYNTHETIC_ROOM_NAME: &str = "Synthetic Saved Messages Room";
const SYNTHETIC_BODY_1: &str = "Synthetic saved messages probe 1";
const SYNTHETIC_BODY_2: &str = "Synthetic saved messages probe 2";

pub(super) async fn run_saved_messages_scenario(config: &QaConfig) -> Result<(), String> {
    let data_dir = qa_data_dir("saved-messages-a");
    let QaParticipantLoginOutcome {
        runtime,
        conn,
        account_key,
        ..
    } = login_synced_participant_for_qa(
        &config.homeserver,
        data_dir.clone(),
        &config.user_a,
        &config.password_a,
        "Koushi Saved Messages QA A",
        "saved messages login A",
        "saved messages gate A",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await?;

    let mut active_runtime = Some((runtime, conn));
    let raw_session = match koushi_sdk::login_with_password(&LoginRequest {
        homeserver: config.homeserver.clone(),
        username: config.user_a.clone(),
        password: AuthSecret::new(config.password_a.clone()),
        device_display_name: Some("Koushi Saved Messages Audit".to_owned()),
    })
    .await
    {
        Ok(session) => session,
        Err(_) => {
            if let Some((runtime, conn)) = active_runtime.take() {
                let _ = cleanup_logged_in_runtime(
                    conn,
                    runtime,
                    account_key,
                    "saved messages cleanup after audit login failure",
                )
                .await;
            }
            return Err("saved_messages: audit fixture login failed".to_owned());
        }
    };

    let flow =
        run_saved_messages_flow(&mut active_runtime, &data_dir, &account_key, &raw_session).await;

    let _ = koushi_sdk::logout(&raw_session).await;
    let _ = koushi_sdk::close_session_stores(&raw_session).await;
    drop(raw_session);

    let cleanup = if let Some((runtime, conn)) = active_runtime.take() {
        cleanup_logged_in_runtime(conn, runtime, account_key, "saved messages cleanup A").await
    } else {
        Ok(())
    };

    flow?;
    cleanup?;
    println!("saved_messages=ok");
    Ok(())
}

async fn run_saved_messages_flow(
    active_runtime: &mut Option<(CoreRuntime, CoreConnection)>,
    data_dir: &Path,
    account_key: &AccountKey,
    raw: &koushi_sdk::MatrixClientSession,
) -> Result<(), String> {
    let (room_id, event_id_1, event_id_2) = {
        let (_, conn) = active_runtime
            .as_mut()
            .ok_or_else(|| "saved_messages: missing initial runtime".to_owned())?;

        // 1. Seed a disposable room with two synthetic messages.
        let room_id =
            create_room_for_qa(conn, SYNTHETIC_ROOM_NAME, false, "saved messages room").await?;
        let room_key = TimelineKey {
            account_key: account_key.clone(),
            kind: TimelineKind::Room {
                room_id: room_id.clone(),
            },
        };
        subscribe_timeline_for_qa(conn, &room_key, "saved messages subscribe room").await?;

        let event_id_1 = send_synthetic_text(
            conn,
            &room_key,
            "saved-messages-probe-1",
            SYNTHETIC_BODY_1,
            "saved messages send 1",
        )
        .await?;
        let event_id_2 = send_synthetic_text(
            conn,
            &room_key,
            "saved-messages-probe-2",
            SYNTHETIC_BODY_2,
            "saved messages send 2",
        )
        .await?;

        // 2. Initial List -> empty.
        let initial = run_list(conn, "initial list").await?;
        if !initial.is_empty() {
            return Err(format!(
                "saved_messages: expected empty initial list, got count={}",
                initial.len()
            ));
        }
        println!("saved_messages_initial_empty=ok");

        // 3. Save message 1, then message 2 -> canonical newest-first order.
        let after_save_1 = run_save(conn, &room_id, &event_id_1, "save first").await?;
        if after_save_1.len() != 1
            || after_save_1[0].room_id != room_id
            || after_save_1[0].event_id != event_id_1
        {
            return Err(format!(
                "saved_messages: unexpected list after first save (count={})",
                after_save_1.len()
            ));
        }
        let ts_1 = after_save_1[0].ts;

        let after_save_2 = run_save(conn, &room_id, &event_id_2, "save second").await?;
        if after_save_2.len() != 2
            || after_save_2 != normalize_saved_messages(after_save_2.clone())
            || after_save_2[0].ts < after_save_2[1].ts
            || !after_save_2
                .iter()
                .any(|item| item.room_id == room_id && item.event_id == event_id_1)
            || !after_save_2
                .iter()
                .any(|item| item.room_id == room_id && item.event_id == event_id_2)
        {
            return Err(format!(
                "saved_messages: unexpected ordering after second save (count={})",
                after_save_2.len()
            ));
        }
        println!("saved_messages_save_order=ok");

        // 4. Duplicate save is idempotent and preserves original ts.
        let after_dup = run_save(conn, &room_id, &event_id_1, "duplicate save").await?;
        let dup_ts_1 = after_dup
            .iter()
            .find(|item| item.room_id == room_id && item.event_id == event_id_1)
            .map(|item| item.ts);
        if after_dup.len() != 2 || dup_ts_1 != Some(ts_1) {
            return Err(format!(
                "saved_messages: duplicate save was not idempotent (count={})",
                after_dup.len()
            ));
        }
        println!("saved_messages_duplicate_idempotent=ok");

        // 5. Inspect raw server account_data JSON: strictly { items: [{ room_id, event_id, ts }] }.
        verify_raw_account_data_minimal(raw, 2).await?;
        println!("saved_messages_payload_minimal=ok");

        // 6. Unsave message 1 -> only message 2 remains.
        let after_unsave = run_unsave_ok(conn, &room_id, &event_id_1, "unsave first").await?;
        if after_unsave.len() != 1
            || after_unsave[0].room_id != room_id
            || after_unsave[0].event_id != event_id_2
        {
            return Err(format!(
                "saved_messages: unexpected list after unsave (count={})",
                after_unsave.len()
            ));
        }
        println!("saved_messages_unsave=ok");

        // 7. Unsave message 1 again -> explicit NotSaved failure, list intact.
        run_unsave_not_saved(conn, &room_id, &event_id_1, "unsave already removed").await?;
        let remaining = conn.snapshot().saved_messages.items.clone();
        if remaining.len() != 1
            || remaining[0].room_id != room_id
            || remaining[0].event_id != event_id_2
        {
            return Err(format!(
                "saved_messages: NotSaved failure disturbed list (count={})",
                remaining.len()
            ));
        }
        println!("saved_messages_unsave_not_saved=ok");

        (room_id, event_id_1, event_id_2)
    };

    // 8. Reload the session (shutdown runtime, reopen from same stores, restore session)
    // and verify session-start hydration restores message 2 while message 1 stays gone.
    let (runtime, mut conn) = active_runtime
        .take()
        .ok_or_else(|| "saved_messages: missing runtime before reload".to_owned())?;
    let stop_id = conn.next_request_id();
    tokio::time::timeout(
        EVENT_TIMEOUT,
        conn.command(CoreCommand::Sync(SyncCommand::Stop {
            request_id: stop_id,
        })),
    )
    .await
    .map_err(|_| "saved_messages: sync-stop submit timed out".to_owned())?
    .map_err(|_| "saved_messages: sync-stop submit failed".to_owned())?;
    wait_for_sync_stopped(&mut conn, stop_id, "saved messages reload sync stop").await?;
    drop(conn);
    tokio::time::timeout(EVENT_TIMEOUT, runtime.shutdown())
        .await
        .map_err(|_| "saved_messages: runtime shutdown before reload timed out".to_owned())?;

    let reopened = start_qa_runtime(data_dir.to_path_buf());
    let reopened_conn = reopened.attach();
    let restore_id = reopened_conn.next_request_id();
    tokio::time::timeout(
        EVENT_TIMEOUT,
        reopened_conn.command(CoreCommand::Account(AccountCommand::RestoreSession {
            request_id: restore_id,
            account_key: account_key.clone(),
        })),
    )
    .await
    .map_err(|_| "saved_messages: restore submit timed out".to_owned())?
    .map_err(|_| "saved_messages: restore submit failed".to_owned())?;
    *active_runtime = Some((reopened, reopened_conn));

    let (_, conn) = active_runtime
        .as_mut()
        .ok_or_else(|| "saved_messages: missing reopened runtime".to_owned())?;
    wait_for_session_restored(conn, restore_id, account_key, "saved messages reload").await?;
    wait_for_ready_snapshot(conn, "saved messages reload Ready").await?;

    let hydrated = wait_for_hydration(conn, "reload hydration").await?;
    if hydrated.len() != 1
        || hydrated[0].room_id != room_id
        || hydrated[0].event_id != event_id_2
        || hydrated
            .iter()
            .any(|item| item.room_id == room_id && item.event_id == event_id_1)
    {
        return Err(format!(
            "saved_messages: reload hydration mismatch (count={})",
            hydrated.len()
        ));
    }
    println!("saved_messages_reload_persisted=ok");

    // 9. Out-of-band account_data update from a second session reconciles on List.
    koushi_sdk::set_saved_messages(raw, Vec::new())
        .await
        .map_err(|kind| format!("saved_messages: remote account_data clear failed ({kind:?})"))?;
    let refreshed = run_list(conn, "remote sync refresh").await?;
    if !refreshed.is_empty() {
        return Err(format!(
            "saved_messages: remote clear did not reconcile (count={})",
            refreshed.len()
        ));
    }
    println!("saved_messages_remote_sync=ok");

    Ok(())
}

async fn send_synthetic_text(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    transaction_id: &str,
    body: &str,
    label: &str,
) -> Result<String, String> {
    let request_id = conn.next_request_id();
    tokio::time::timeout(
        EVENT_TIMEOUT,
        conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
            request_id,
            key: key.clone(),
            transaction_id: transaction_id.to_owned(),
            document: ComposerDocument::from_plain_text(body.to_owned()),
        })),
    )
    .await
    .map_err(|_| format!("saved_messages: {label} submit timed out"))?
    .map_err(|_| format!("saved_messages: {label} submit failed"))?;
    Ok(
        wait_for_send_flow_completion(conn, request_id, key, transaction_id, body, label)
            .await?
            .event_id,
    )
}

async fn submit_saved_messages(
    conn: &mut CoreConnection,
    request: SavedMessagesRequest,
    label: &str,
) -> Result<RequestId, String> {
    let request_id = conn.next_request_id();
    tokio::time::timeout(
        EVENT_TIMEOUT,
        conn.command(CoreCommand::Account(AccountCommand::SavedMessages {
            request_id,
            request,
        })),
    )
    .await
    .map_err(|_| format!("saved_messages: {label} submit timed out"))?
    .map_err(|_| format!("saved_messages: {label} submit rejected"))?;
    Ok(request_id)
}

async fn run_list(conn: &mut CoreConnection, label: &str) -> Result<Vec<SavedMessageItem>, String> {
    let request_id = submit_saved_messages(conn, SavedMessagesRequest::List, label).await?;
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    let mut saw_event = false;
    loop {
        let state = conn.snapshot().saved_messages.clone();
        if saw_event && state.load == SavedMessagesLoadState::Loaded {
            return Ok(state.items);
        }
        if let SavedMessagesLoadState::Failed {
            request_id: failed_id,
            failure_kind,
        } = state.load
            && failed_id == request_id.sequence
        {
            return Err(format!("saved_messages: {label} failed ({failure_kind:?})"));
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("saved_messages: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "saved_messages: event stream lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
                request_id: event_request_id,
                ..
            }) if event_request_id == request_id => {
                saw_event = true;
            }
            CoreEvent::OperationFailed {
                request_id: failed_id,
                failure,
            } if failed_id == request_id => {
                return Err(format!("saved_messages: {label} failed ({failure:?})"));
            }
            _ => {}
        }
    }
}

async fn run_save(
    conn: &mut CoreConnection,
    room_id: &str,
    event_id: &str,
    label: &str,
) -> Result<Vec<SavedMessageItem>, String> {
    let request_id = submit_saved_messages(
        conn,
        SavedMessagesRequest::Save {
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
        },
        label,
    )
    .await?;
    wait_for_mutation_succeeded(conn, request_id, SavedMessagesOperation::Save, label).await
}

async fn run_unsave_ok(
    conn: &mut CoreConnection,
    room_id: &str,
    event_id: &str,
    label: &str,
) -> Result<Vec<SavedMessageItem>, String> {
    let request_id = submit_saved_messages(
        conn,
        SavedMessagesRequest::Unsave {
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
        },
        label,
    )
    .await?;
    wait_for_mutation_succeeded(conn, request_id, SavedMessagesOperation::Unsave, label).await
}

async fn wait_for_mutation_succeeded(
    conn: &mut CoreConnection,
    request_id: RequestId,
    expected_op: SavedMessagesOperation,
    label: &str,
) -> Result<Vec<SavedMessageItem>, String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    let mut saw_event = false;
    loop {
        let state = conn.snapshot().saved_messages.clone();
        match state.operation {
            SavedMessagesOperationState::Succeeded {
                request_id: settled_id,
                operation,
            } if saw_event && settled_id == request_id.sequence && operation == expected_op => {
                return Ok(state.items);
            }
            SavedMessagesOperationState::Failed {
                request_id: failed_id,
                failure_kind,
                ..
            } if failed_id == request_id.sequence => {
                return Err(format!("saved_messages: {label} failed ({failure_kind:?})"));
            }
            _ => {}
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("saved_messages: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "saved_messages: event stream lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::Account(AccountEvent::SavedMessagesUpdated {
                request_id: event_request_id,
                ..
            }) if event_request_id == request_id => {
                saw_event = true;
            }
            CoreEvent::OperationFailed {
                request_id: failed_id,
                failure,
            } if failed_id == request_id => {
                return Err(format!("saved_messages: {label} failed ({failure:?})"));
            }
            _ => {}
        }
    }
}

async fn run_unsave_not_saved(
    conn: &mut CoreConnection,
    room_id: &str,
    event_id: &str,
    label: &str,
) -> Result<(), String> {
    let request_id = submit_saved_messages(
        conn,
        SavedMessagesRequest::Unsave {
            room_id: room_id.to_owned(),
            event_id: event_id.to_owned(),
        },
        label,
    )
    .await?;
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    let mut saw_failure_event = false;
    loop {
        let state = conn.snapshot().saved_messages.clone();
        match state.operation {
            SavedMessagesOperationState::Failed {
                request_id: failed_id,
                operation: SavedMessagesOperation::Unsave,
                failure_kind: SavedMessagesFailureKind::NotSaved,
            } if saw_failure_event && failed_id == request_id.sequence => {
                return Ok(());
            }
            SavedMessagesOperationState::Failed {
                request_id: failed_id,
                failure_kind,
                ..
            } if failed_id == request_id.sequence
                && failure_kind != SavedMessagesFailureKind::NotSaved =>
            {
                return Err(format!(
                    "saved_messages: {label} returned unexpected failure ({failure_kind:?})"
                ));
            }
            SavedMessagesOperationState::Succeeded {
                request_id: settled_id,
                ..
            } if settled_id == request_id.sequence => {
                return Err(format!("saved_messages: {label} unexpectedly succeeded"));
            }
            _ => {}
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("saved_messages: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "saved_messages: event stream lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::OperationFailed {
                request_id: failed_id,
                failure:
                    CoreFailure::SavedMessagesOperationFailed {
                        kind: SavedMessagesFailureKind::NotSaved,
                    },
            } if failed_id == request_id => {
                saw_failure_event = true;
            }
            CoreEvent::OperationFailed {
                request_id: failed_id,
                failure,
            } if failed_id == request_id => {
                return Err(format!(
                    "saved_messages: {label} emitted unexpected failure ({failure:?})"
                ));
            }
            _ => {}
        }
    }
}

async fn wait_for_hydration(
    conn: &mut CoreConnection,
    label: &str,
) -> Result<Vec<SavedMessageItem>, String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let state = conn.snapshot().saved_messages.clone();
        if state.load == SavedMessagesLoadState::Loaded {
            return Ok(state.items);
        }
        let _ = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("saved_messages: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "saved_messages: event stream lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
    }
}

async fn verify_raw_account_data_minimal(
    raw: &koushi_sdk::MatrixClientSession,
    expected_count: usize,
) -> Result<(), String> {
    let event_type =
        GlobalAccountDataEventType::from(koushi_sdk::SAVED_MESSAGES_ACCOUNT_DATA_TYPE.to_owned());
    let raw_event = raw
        .client()
        .account()
        .fetch_account_data(event_type)
        .await
        .map_err(|_| "saved_messages: raw account_data fetch failed".to_owned())?
        .ok_or_else(|| "saved_messages: raw account_data missing on homeserver".to_owned())?;
    let value: serde_json::Value = raw_event
        .deserialize_as_unchecked()
        .map_err(|_| "saved_messages: raw account_data JSON parse failed".to_owned())?;
    let top = value
        .as_object()
        .ok_or_else(|| "saved_messages: raw account_data is not a JSON object".to_owned())?;
    if top.len() != 1 || !top.contains_key("items") {
        return Err(format!(
            "saved_messages: raw account_data carried unexpected top-level key count={}",
            top.len()
        ));
    }
    let items = top["items"]
        .as_array()
        .ok_or_else(|| "saved_messages: raw account_data items is not an array".to_owned())?;
    if items.len() != expected_count {
        return Err(format!(
            "saved_messages: raw account_data item count={} expected={expected_count}",
            items.len()
        ));
    }
    for entry in items {
        let obj = entry
            .as_object()
            .ok_or_else(|| "saved_messages: raw account_data entry is not an object".to_owned())?;
        if obj.len() != 3
            || !obj.get("room_id").is_some_and(serde_json::Value::is_string)
            || !obj
                .get("event_id")
                .is_some_and(serde_json::Value::is_string)
            || !obj.get("ts").is_some_and(serde_json::Value::is_u64)
        {
            return Err(format!(
                "saved_messages: raw account_data entry violated minimal schema (keys={})",
                obj.len()
            ));
        }
    }
    Ok(())
}
