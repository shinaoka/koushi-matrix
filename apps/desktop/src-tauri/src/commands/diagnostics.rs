use std::path::Path;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

use crate::{
    CoreRuntimeState,
    process_memory::{MemoryAuditSample, process_memory_audit_event, sample_process_memory_audit},
    viewport_sync::{
        ViewportSyncObservation, ViewportSyncReceipt, record_diagnostic, synchronize_now,
        validate_observation,
    },
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendDiagnosticLogEntry {
    timestamp_ms: u64,
    source: &'static str,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendDiagnosticLogSnapshot {
    entries: Vec<FrontendDiagnosticLogEntry>,
    dropped_entries: u64,
    navigation: koushi_diagnostics::NavigationDiagnosticSnapshot,
    sliding_sync: koushi_core::SlidingSyncDiagnosticsSnapshot,
}

fn map_snapshot(
    snapshot: koushi_diagnostics::DiagnosticSnapshot,
    sliding_sync: koushi_core::SlidingSyncDiagnosticsSnapshot,
) -> FrontendDiagnosticLogSnapshot {
    FrontendDiagnosticLogSnapshot {
        entries: snapshot
            .records
            .into_iter()
            .map(|record| FrontendDiagnosticLogEntry {
                timestamp_ms: record.timestamp_ms,
                source: record.event.source,
                message: koushi_diagnostics::format_event(&record.event),
            })
            .collect(),
        dropped_entries: snapshot.dropped_records,
        navigation: snapshot.navigation,
        sliding_sync,
    }
}

fn record_search_retention_summaries(
    rows: &[(
        usize,
        Option<koushi_core::search::AccountRetentionDiagnostics>,
    )],
) {
    use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Info, "core.search_retention", "summary")
            .field(DiagnosticField::count("account_total", rows.len() as u64))
            .field(DiagnosticField::count(
                "account_available",
                rows.iter()
                    .filter(|(_, diagnostics)| diagnostics.is_some())
                    .count() as u64,
            )),
    );
    for (account_index, diagnostics) in rows {
        let Some(diagnostics) = diagnostics else {
            continue;
        };
        // Export-time sample; the record timestamp is the recording time, which
        // can lag an early account's sample behind later timeout-bound waits.
        koushi_diagnostics::record(
            DiagnosticEvent::new(DiagnosticLevel::Info, "core.search_retention", "summary")
                .field(DiagnosticField::count(
                    "account_index",
                    *account_index as u64,
                ))
                .field(DiagnosticField::token("status", "available"))
                .field(DiagnosticField::token(
                    "search_scope",
                    "decrypted_index_allocations",
                ))
                .field(DiagnosticField::count(
                    "search_rooms_total",
                    diagnostics.search.rooms_total,
                ))
                .field(DiagnosticField::count(
                    "search_opened_files_total",
                    diagnostics.search.opened_files_total,
                ))
                .field(DiagnosticField::count(
                    "search_decrypted_bytes_total",
                    diagnostics.search.decrypted_bytes_total,
                ))
                .field(DiagnosticField::count(
                    "search_live_decrypted_len_bytes",
                    diagnostics.search.live_decrypted_len_bytes,
                ))
                .field(DiagnosticField::count(
                    "search_live_decrypted_capacity_bytes",
                    diagnostics.search.live_decrypted_capacity_bytes,
                ))
                .field(DiagnosticField::token(
                    "event_cache_scope",
                    "room_timeline_linked_chunk_only",
                ))
                .field(DiagnosticField::count(
                    "event_cache_rooms",
                    diagnostics.event_cache.rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_chunks",
                    diagnostics.event_cache.chunks,
                ))
                .field(DiagnosticField::count(
                    "event_cache_gap_chunks",
                    diagnostics.event_cache.gap_chunks,
                ))
                .field(DiagnosticField::count(
                    "event_cache_events",
                    diagnostics.event_cache.events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_zero_subscriber_rooms",
                    diagnostics.event_cache.zero_subscriber_rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_zero_subscriber_rooms_with_events",
                    diagnostics.event_cache.zero_subscriber_rooms_with_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unloaded_rooms",
                    diagnostics.event_cache.unloaded_rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_retained_rooms",
                    diagnostics.event_cache.retained_rooms,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unretained_rooms_with_events",
                    diagnostics.event_cache.unretained_rooms_with_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unretained_idle_rooms_with_events",
                    diagnostics.event_cache.unretained_idle_rooms_with_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_unretained_events",
                    diagnostics.event_cache.unretained_events,
                ))
                .field(DiagnosticField::count(
                    "event_cache_history_unloads",
                    diagnostics.event_cache.history_unloads,
                ))
                .field(DiagnosticField::count(
                    "event_cache_history_rehydrations",
                    diagnostics.event_cache.history_rehydrations,
                )),
        );
    }
}

/// #1394: export the resident timeline set of every live account tab. Counts
/// only; the same per-account rows as the search-retention sample, so the
/// resident Room/actor set can be read from one export instead of inferred
/// from allocator samples.
fn record_timeline_residency_summaries(
    rows: &[(
        usize,
        Option<koushi_core::timeline::TimelineResidencyDiagnostics>,
    )],
) {
    use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};

    koushi_diagnostics::record(
        DiagnosticEvent::new(DiagnosticLevel::Info, "core.timeline_residency", "summary")
            .field(DiagnosticField::count("account_total", rows.len() as u64))
            .field(DiagnosticField::count(
                "account_available",
                rows.iter()
                    .filter(|(_, diagnostics)| diagnostics.is_some())
                    .count() as u64,
            )),
    );
    for (account_index, diagnostics) in rows {
        let Some(diagnostics) = diagnostics else {
            continue;
        };
        koushi_diagnostics::record(
            DiagnosticEvent::new(DiagnosticLevel::Info, "core.timeline_residency", "summary")
                .field(DiagnosticField::count(
                    "account_index",
                    *account_index as u64,
                ))
                .field(DiagnosticField::token("status", "available"))
                .field(DiagnosticField::count(
                    "session_resident_rooms",
                    diagnostics.session_resident_rooms,
                ))
                .field(DiagnosticField::count(
                    "actual_room_subscriptions",
                    diagnostics.actual_room_subscriptions,
                ))
                .field(DiagnosticField::count(
                    "resident_actors",
                    diagnostics.resident_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_room_actors",
                    diagnostics.resident_room_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_thread_actors",
                    diagnostics.resident_thread_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_focused_actors",
                    diagnostics.resident_focused_actors,
                ))
                .field(DiagnosticField::count(
                    "resident_event_items",
                    diagnostics.resident_event_items,
                ))
                .field(DiagnosticField::count(
                    "deepest_actor_event_items",
                    diagnostics.deepest_actor_event_items,
                ))
                .field(DiagnosticField::count(
                    "resident_item_struct_bytes",
                    diagnostics.resident_item_struct_bytes,
                ))
                .field(DiagnosticField::count(
                    "resident_item_text_bytes",
                    diagnostics.resident_item_text_bytes,
                )),
        );
    }
}

fn record_event_queue_summaries(
    queues: &[(usize, koushi_core::runtime::EventQueueDiagnostics)],
    receivers: &[(
        usize,
        Option<koushi_core::runtime::EventReceiverDiagnostics>,
    )],
) {
    use koushi_diagnostics::{DiagnosticEvent, DiagnosticField, DiagnosticLevel};
    for (account_index, queue) in queues {
        let mut event = DiagnosticEvent::new(DiagnosticLevel::Info, "core.event_queue", "summary")
            .field(DiagnosticField::count(
                "account_index",
                *account_index as u64,
            ))
            .field(DiagnosticField::token(
                "sample_scope",
                "non_atomic_observation",
            ))
            .field(DiagnosticField::count(
                "capacity_events",
                queue.capacity_events as u64,
            ))
            .field(DiagnosticField::count(
                "retained_events",
                queue.retained_events as u64,
            ))
            .field(DiagnosticField::count(
                "receiver_count",
                queue.receiver_count as u64,
            ))
            .field(DiagnosticField::count(
                "inline_slot_bytes_lower_bound",
                queue.inline_slot_bytes_lower_bound,
            ))
            .field(DiagnosticField::token(
                "slot_scope",
                "inline_event_values_excludes_nested_heap_and_slot_overhead",
            ))
            .field(DiagnosticField::token("payload_heap_bytes", "unavailable"));
        let receiver = receivers
            .iter()
            .find(|(index, _)| index == account_index)
            .and_then(|(_, sample)| *sample);
        if let Some(receiver) = receiver {
            let distance = receiver.unread_position_distance_events;
            event = event
                .field(DiagnosticField::token(
                    "cached_command_receiver_status",
                    if receiver.subscribed {
                        "available"
                    } else {
                        "not_subscribed"
                    },
                ))
                .field(DiagnosticField::count(
                    "cached_command_unread_position_distance_events",
                    distance as u64,
                ))
                .field(DiagnosticField::count(
                    "cached_command_pending_events",
                    distance.min(queue.capacity_events) as u64,
                ))
                .field(DiagnosticField::count(
                    "cached_command_overwritten_positions",
                    distance.saturating_sub(queue.capacity_events) as u64,
                ));
        } else {
            event = event.field(DiagnosticField::token(
                "cached_command_receiver_status",
                "not_cached_or_busy",
            ));
        }
        koushi_diagnostics::record(event);
    }
}

fn append_export_summary_event(
    snapshot: &mut koushi_diagnostics::DiagnosticSnapshot,
    event: koushi_diagnostics::DiagnosticEvent,
) {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    snapshot.records.push(koushi_diagnostics::DiagnosticRecord {
        timestamp_ms,
        event,
    });
}

#[cfg(test)]
fn snapshot_with_media_memory_summaries(
    thumbnail_stats: koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats,
    media_stats: koushi_core::media_preparation::MediaPreparationStats,
    memory_audit: &MemoryAuditSample,
    retention_rows: &[(
        usize,
        Option<koushi_core::search::AccountRetentionDiagnostics>,
    )],
    timeline_rows: &[(
        usize,
        Option<koushi_core::timeline::TimelineResidencyDiagnostics>,
    )],
    sliding_sync: koushi_core::SlidingSyncDiagnosticsSnapshot,
) -> FrontendDiagnosticLogSnapshot {
    snapshot_with_media_memory_summaries_and_extra(
        thumbnail_stats,
        media_stats,
        memory_audit,
        retention_rows,
        timeline_rows,
        sliding_sync,
        None,
    )
}

fn snapshot_with_media_memory_summaries_and_extra(
    thumbnail_stats: koushi_core::renderable_thumbnail::RenderableThumbnailCacheStats,
    media_stats: koushi_core::media_preparation::MediaPreparationStats,
    memory_audit: &MemoryAuditSample,
    retention_rows: &[(
        usize,
        Option<koushi_core::search::AccountRetentionDiagnostics>,
    )],
    timeline_rows: &[(
        usize,
        Option<koushi_core::timeline::TimelineResidencyDiagnostics>,
    )],
    sliding_sync: koushi_core::SlidingSyncDiagnosticsSnapshot,
    extra_summary: Option<koushi_diagnostics::DiagnosticEvent>,
) -> FrontendDiagnosticLogSnapshot {
    // #1344: the native process/allocator audit observes only. It never trims,
    // purges, evicts, or forces a collection while sampling.
    koushi_diagnostics::record(process_memory_audit_event(memory_audit));
    record_search_retention_summaries(retention_rows);
    record_timeline_residency_summaries(timeline_rows);
    koushi_core::renderable_thumbnail::record_renderable_thumbnail_summary(thumbnail_stats);
    koushi_core::media_preparation::record_media_preparation_summary(media_stats);
    koushi_core::session_check_diagnostics::record_session_check_summary();
    let mut snapshot = koushi_diagnostics::snapshot();
    // Append eviction-independent export summaries after reading the bounded
    // detail ring so cumulative counters survive full ring eviction (#2466).
    if let Some(event) = extra_summary {
        append_export_summary_event(&mut snapshot, event);
    }
    map_snapshot(snapshot, sliding_sync)
}

#[tauri::command]
pub async fn get_diagnostic_snapshot(
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
) -> Result<FrontendDiagnosticLogSnapshot, String> {
    for (index, (_, connection)) in state
        .runtime
        .tab_connections_without_events()
        .iter()
        .enumerate()
    {
        connection.record_own_avatar_diagnostics(index as u64);
    }
    let queues = state.runtime.event_queue_diagnostics();
    let receivers = state.connection.cached_event_receiver_diagnostics().await;
    record_event_queue_summaries(&queues, &receivers);
    #[cfg(target_os = "macos")]
    let webkit_memory_cache_summary = app
        .try_state::<crate::webkit_memory_cache::WebKitMemoryCacheManager>()
        .map(|manager| {
            crate::webkit_memory_cache::summary_diagnostic_event(&manager.diagnostics_snapshot())
        });
    #[cfg(not(target_os = "macos"))]
    let webkit_memory_cache_summary: Option<koushi_diagnostics::DiagnosticEvent> = {
        let _ = &app;
        None
    };
    Ok(snapshot_with_media_memory_summaries_and_extra(
        koushi_core::renderable_thumbnail::renderable_thumbnail_cache_stats(),
        state.runtime.media_preparation().stats().await,
        &sample_process_memory_audit(),
        &state.runtime.search_retention_diagnostics().await,
        &state.runtime.timeline_residency_diagnostics().await,
        state.runtime.sliding_sync_diagnostics(),
        webkit_memory_cache_summary,
    ))
}

/// The default file name offered by the native save dialog (#1383).
const DIAGNOSTICS_FILE_NAME: &str = "koushi-diagnostics.txt";

/// Ask for a destination and write the renderer-built diagnostics report there
/// (#1383).
///
/// The report is private-data-free by construction: structured kinds, counts,
/// and lengths only. It is written verbatim and never logged, and a dismissed
/// dialog writes nothing. The adapter owns the native dialog, so the renderer
/// supplies text and localized dialog labels and receives the chosen path or
/// `None`.
#[tauri::command]
pub async fn save_diagnostics_report(
    report: String,
    dialog_title: String,
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> Result<Option<String>, String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(dialog_title.clone())
        .set_file_name(DIAGNOSTICS_FILE_NAME)
        .add_filter(dialog_title, &["txt"]);
    // Save next to the user's other downloads unless they choose elsewhere.
    if let Ok(downloads) = app.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    dialog.save_file(move |selected| {
        let _ = sender.send(selected);
    });
    let Some(selected) = receiver.await.ok().flatten() else {
        return Ok(None);
    };
    let path = selected
        .into_path()
        .map_err(|_| "diagnostics destination is not a local path".to_owned())?;
    write_diagnostics_report(&path, &report)?;
    path.into_os_string()
        .into_string()
        .map(Some)
        .map_err(|_| "diagnostics destination is not valid UTF-8".to_owned())
}

fn write_diagnostics_report(path: &Path, report: &str) -> Result<(), String> {
    std::fs::write(path, report).map_err(|_| "could not write the diagnostics report".to_owned())
}

#[tauri::command]
pub async fn observe_viewport_sync(
    app: AppHandle,
    state: State<'_, CoreRuntimeState>,
    observation: ViewportSyncObservation,
) -> Result<ViewportSyncReceipt, String> {
    validate_observation(&observation).map_err(|error| error.to_string())?;
    let Some(window) = app.get_webview_window("main") else {
        return Err("main webview is unavailable".to_owned());
    };
    let receipt =
        synchronize_now(window, &state.viewport_sync_generation, observation.trigger).await?;
    let receipt = receipt.with_dom_observation(&observation);
    record_diagnostic(&receipt, Some(&observation));
    super::update_qa_window_title_from_viewport_receipt(&app, state.inner(), &receipt).await;
    Ok(receipt)
}

#[cfg(any(debug_assertions, test))]
use koushi_state::{AuthSecret, DisplayPlatform, LoginRequest};
#[cfg(any(debug_assertions, test))]
use std::path::PathBuf;
#[cfg(any(debug_assertions, test))]
use tauri::Emitter;

// ---- QA login pipe (debug/test only) ----

#[cfg(any(debug_assertions, test))]
#[derive(serde::Deserialize)]
struct QaLoginPipePayload {
    homeserver: String,
    username: String,
    password: String,
    device_display_name: Option<String>,
    recovery_secret: Option<String>,
    #[serde(default)]
    bootstrap_new_identity: bool,
}

#[cfg(any(debug_assertions, test))]
#[derive(Debug)]
pub(crate) struct QaLoginPipeRequest {
    pub login: LoginRequest,
    pub recovery_secret: Option<AuthSecret>,
    pub bootstrap_new_identity: bool,
}

#[cfg(any(debug_assertions, test))]
pub(crate) fn parse_qa_login_pipe_payload(payload: &str) -> Result<QaLoginPipeRequest, String> {
    let payload: QaLoginPipePayload =
        serde_json::from_str(payload).map_err(|_| "QA login payload was invalid".to_owned())?;
    if payload.homeserver.trim().is_empty()
        || payload.username.trim().is_empty()
        || payload.password.is_empty()
    {
        return Err("QA login payload was incomplete".to_owned());
    }

    Ok(QaLoginPipeRequest {
        login: LoginRequest {
            homeserver: payload.homeserver,
            username: payload.username,
            password: AuthSecret::new(payload.password),
            device_display_name: payload.device_display_name,
        },
        recovery_secret: payload
            .recovery_secret
            .filter(|secret| !secret.trim().is_empty())
            .map(AuthSecret::new),
        bootstrap_new_identity: payload.bootstrap_new_identity,
    })
}

#[cfg(any(debug_assertions, test))]
pub(crate) fn spawn_qa_login_pipe_reader(app: AppHandle, pipe_path: PathBuf) {
    tauri::async_runtime::spawn(async move {
        let payload = match read_qa_login_pipe(pipe_path).await {
            Ok(payload) => payload,
            Err(message) => {
                record_qa_login_failure(&app, &message).await;
                return;
            }
        };
        let request = match parse_qa_login_pipe_payload(&payload) {
            Ok(request) => request,
            Err(message) => {
                record_qa_login_failure(&app, &message).await;
                return;
            }
        };
        let bootstrap_password = request
            .bootstrap_new_identity
            .then(|| request.login.password.clone());
        let state = app.state::<CoreRuntimeState>();
        if let Err(message) = super::session::submit_login_request(
            app.clone(),
            state.inner(),
            None,
            request.login,
            DisplayPlatform::Linux,
        )
        .await
        {
            record_qa_login_failure(&app, &message).await;
            return;
        }
        if let Some(password) = bootstrap_password {
            let state = app.state::<CoreRuntimeState>();
            if let Err(message) = complete_qa_new_identity_bootstrap(
                &app,
                state.inner(),
                password,
                QA_RECOVERY_PROMPT_TIMEOUT,
            )
            .await
            {
                record_qa_login_failure(&app, &message).await;
                return;
            }
        }
        if let Some(recovery_secret) = request.recovery_secret {
            let state = app.state::<CoreRuntimeState>();
            if let Err(message) =
                wait_for_qa_recovery_prompt(&app, state.inner(), QA_RECOVERY_PROMPT_TIMEOUT).await
            {
                record_qa_login_failure(&app, &message).await;
                return;
            }
            let state = app.state::<CoreRuntimeState>();
            if let Err(message) = super::session::submit_recovery_request(
                app.clone(),
                state.inner(),
                None,
                recovery_secret,
            )
            .await
            {
                record_qa_login_failure(&app, &message).await;
            }
        }
    });
}

#[cfg(any(debug_assertions, test))]
async fn read_qa_login_pipe(pipe_path: PathBuf) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::read_to_string(pipe_path).map_err(|_| "QA login pipe could not be read".to_owned())
    })
    .await
    .map_err(|_| "QA login pipe reader failed".to_owned())?
}

#[cfg(any(debug_assertions, test))]
async fn record_qa_login_failure(app: &AppHandle, message: &str) {
    // Emit a QA title update so the harness sees `session=signedOut`.
    let state = app.state::<CoreRuntimeState>();
    super::update_qa_window_title_from_state(app, state.inner()).await;
    // Also emit a discrete error event.
    let _ = app.emit(
        crate::CORE_EVENT_NAME,
        serde_json::json!({
            "kind": "OperationFailed",
            "request_id": null,
            "failure": { "kind": "LoginFailed", "message": message },
        }),
    );
}

#[cfg(any(debug_assertions, test))]
async fn complete_qa_new_identity_bootstrap(
    app: &AppHandle,
    state: &CoreRuntimeState,
    password: AuthSecret,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let started_at = std::time::Instant::now();
    while started_at.elapsed() < timeout {
        let snapshot = state.connection.lock().await.snapshot();
        match &snapshot.session {
            koushi_state::SessionState::Ready(_) => return Ok(()),
            koushi_state::SessionState::AwaitingVerification { gate, .. }
                if gate.account_kind == koushi_state::VerificationAccountKind::NewIdentity =>
            {
                let request_id = super::next_request_id(state).await;
                let flow_id = request_id.sequence;
                super::submit_core_command(
                    state,
                    koushi_protocol::CoreCommand::Account(
                        koushi_protocol::command::AccountCommand::StartSessionBootstrap {
                            request_id,
                            flow_id,
                            auth: Some(password.clone()),
                            passphrase: Some(password.clone()),
                        },
                    ),
                )
                .await?;
                while started_at.elapsed() < timeout {
                    let s = state.connection.lock().await.snapshot();
                    match &s.session {
                        koushi_state::SessionState::Ready(_) => return Ok(()),
                        koushi_state::SessionState::AwaitingBootstrapConfirmation {
                            flow_id: active,
                            ..
                        } if *active == flow_id => {
                            let confirm_id = super::next_request_id(state).await;
                            super::submit_core_command(
                                state,
                                koushi_protocol::CoreCommand::Account(
                                    koushi_protocol::command::AccountCommand::ConfirmSessionBootstrapSaved {
                                        request_id: confirm_id,
                                        flow_id,
                                    },
                                ),
                            )
                            .await?;
                            super::update_qa_window_title_from_state(app, state).await;
                            return Ok(());
                        }
                        _ => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
                    }
                }
                return Err("QA new identity bootstrap confirmation timed out".to_owned());
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
        }
    }
    Err("QA new identity gate did not become available".to_owned())
}

#[cfg(any(debug_assertions, test))]
async fn wait_for_qa_recovery_prompt(
    app: &AppHandle,
    state: &CoreRuntimeState,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let started_at = std::time::Instant::now();
    while started_at.elapsed() < timeout {
        let snapshot = state.connection.lock().await.snapshot();
        if qa_recovery_prompt_is_available(&snapshot) {
            super::update_qa_window_title_from_state(app, state).await;
            return Ok(());
        }
        super::update_qa_window_title_from_state(app, state).await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    Err("QA recovery prompt did not become available".to_owned())
}

#[cfg(any(debug_assertions, test))]
pub(super) fn qa_recovery_prompt_is_available(state: &koushi_state::AppState) -> bool {
    matches!(
        state.session,
        koushi_state::SessionState::AwaitingVerification { .. }
    )
}

// ---- QA control pipe (debug/test only) ----
//
// A newline-delimited JSON control channel that lets unattended GUI smoke drive
// a clean logout after a real login, so no stale device survives the run. This
// mirrors the QA login pipe: it carries no secrets, only control commands, and
// is gated to debug/test builds (release builds never read the env var).

#[cfg(any(debug_assertions, test))]
const QA_CONTROL_ACK_PATH_ENV: &str = "KOUSHI_QA_CONTROL_ACK_PATH";

#[cfg(any(debug_assertions, test))]
#[derive(serde::Deserialize)]
struct QaControlPipeCommand {
    command: String,
    #[serde(default)]
    room_id: Option<String>,
    #[serde(default)]
    event_id: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    range: Option<String>,
    #[serde(default)]
    repeat: Option<usize>,
}

/// Parsed QA control command (debug/test builds only). Unknown commands are
/// ignored by the reader rather than treated as failures.
#[cfg(any(debug_assertions, test))]
#[derive(Debug, Eq, PartialEq)]
pub(super) enum QaControlCommand {
    Logout,
    SelectRoom {
        room_id: String,
    },
    StartHistoryCrawl {
        room_id: String,
    },
    RebuildSearchIndex,
    SearchQuery {
        query: String,
        room_id: Option<String>,
    },
    DownloadMedia {
        room_id: String,
        event_id: String,
    },
    ProbeMediaProtocol {
        path: String,
        range: Option<String>,
        repeat: usize,
    },
    AuditMemory,
    Unknown(String),
}

#[cfg(any(debug_assertions, test))]
pub(super) fn parse_qa_control_pipe_line(line: &str) -> Result<QaControlCommand, String> {
    let parsed: QaControlPipeCommand =
        serde_json::from_str(line).map_err(|_| "QA control command was invalid".to_owned())?;
    Ok(match parsed.command.as_str() {
        "logout" => QaControlCommand::Logout,
        "select_room" => QaControlCommand::SelectRoom {
            room_id: parsed
                .room_id
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| "select_room requires room_id".to_owned())?,
        },
        "start_history_crawl" => QaControlCommand::StartHistoryCrawl {
            room_id: parsed
                .room_id
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| "start_history_crawl requires room_id".to_owned())?,
        },
        "rebuild_search_index" => QaControlCommand::RebuildSearchIndex,
        "search_query" => QaControlCommand::SearchQuery {
            query: parsed
                .query
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| "search_query requires query".to_owned())?,
            room_id: parsed.room_id.filter(|v| !v.trim().is_empty()),
        },
        "download_media" => QaControlCommand::DownloadMedia {
            room_id: parsed
                .room_id
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| "download_media requires room_id".to_owned())?,
            event_id: parsed
                .event_id
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| "download_media requires event_id".to_owned())?,
        },
        "probe_media_protocol" => QaControlCommand::ProbeMediaProtocol {
            path: parsed
                .path
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| "probe_media_protocol requires path".to_owned())?,
            range: parsed.range.filter(|v| !v.trim().is_empty()),
            repeat: parsed.repeat.unwrap_or(1).clamp(1, 64),
        },
        "audit_memory" => QaControlCommand::AuditMemory,
        other => QaControlCommand::Unknown(other.to_owned()),
    })
}

#[cfg(any(debug_assertions, test))]
fn write_qa_control_ack(payload: serde_json::Value) {
    let Some(ack_path) = std::env::var(QA_CONTROL_ACK_PATH_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    use std::io::Write as _;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ack_path)
    {
        let _ = writeln!(file, "{payload}");
    }
}

#[cfg(all(unix, any(debug_assertions, test)))]
fn qa_control_pipe_path_is_fifo(path: &std::path::Path) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    std::fs::metadata(path)
        .map(|meta| meta.file_type().is_fifo())
        .unwrap_or(false)
}

#[cfg(all(not(unix), any(debug_assertions, test)))]
fn qa_control_pipe_path_is_fifo(_path: &std::path::Path) -> bool {
    // Non-Unix builds assume a plain file path; the reader exits after one EOF.
    true
}

#[cfg(any(debug_assertions, test))]
pub(crate) fn spawn_qa_control_pipe_reader(app: AppHandle, pipe_path: PathBuf) {
    tauri::async_runtime::spawn(async move {
        // A regular file reaches EOF immediately and would spin this loop.
        if !qa_control_pipe_path_is_fifo(&pipe_path) {
            record_qa_login_failure(&app, "QA control pipe path is not a FIFO").await;
            return;
        }
        loop {
            let contents = match read_qa_control_pipe(pipe_path.clone()).await {
                Ok(contents) => contents,
                Err(message) => {
                    record_qa_login_failure(&app, &message).await;
                    return;
                }
            };
            let mut should_stop = false;
            for line in contents.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match parse_qa_control_pipe_line(line) {
                    Ok(QaControlCommand::Logout) => {
                        let state = app.state::<CoreRuntimeState>();
                        let request_id = super::next_request_id(state.inner()).await;
                        let result = super::submit_core_command(
                            state.inner(),
                            super::session::build_logout_command(request_id),
                        )
                        .await;
                        if let Err(message) = &result {
                            record_qa_login_failure(&app, message).await;
                        } else {
                            // Surface the post-logout state in the QA window title so the
                            // smoke harness can wait for `session=signedOut`.
                            super::update_qa_window_title_from_state(&app, state.inner()).await;
                        }
                        write_qa_control_ack(serde_json::json!({
                            "command": "logout",
                            "ok": result.is_ok(),
                        }));
                        should_stop = true;
                    }
                    Ok(QaControlCommand::SelectRoom { room_id }) => {
                        let state = app.state::<CoreRuntimeState>();
                        let result = state
                            .connection
                            .lock()
                            .await
                            .select_room_and_wait(room_id, std::time::Duration::from_secs(15))
                            .await;
                        write_qa_control_ack(serde_json::json!({
                            "command": "select_room",
                            "ok": result.is_ok(),
                        }));
                    }
                    Ok(QaControlCommand::StartHistoryCrawl { room_id }) => {
                        let state = app.state::<CoreRuntimeState>();
                        let request_id = super::next_request_id(state.inner()).await;
                        let mut settings = state
                            .connection
                            .lock()
                            .await
                            .snapshot()
                            .settings
                            .values
                            .search_crawler
                            .clone();
                        settings.speed = koushi_state::SearchCrawlerSpeed::Fast;
                        let result = super::submit_core_command(
                            state.inner(),
                            koushi_protocol::CoreCommand::Search(
                                koushi_protocol::command::SearchCommand::StartHistoryCrawl {
                                    request_id,
                                    room_id,
                                    settings,
                                },
                            ),
                        )
                        .await;
                        write_qa_control_ack(serde_json::json!({
                            "command": "start_history_crawl",
                            "ok": result.is_ok(),
                        }));
                    }
                    Ok(QaControlCommand::RebuildSearchIndex) => {
                        let state = app.state::<CoreRuntimeState>();
                        let request_id = super::next_request_id(state.inner()).await;
                        let result = super::submit_core_command(
                            state.inner(),
                            koushi_protocol::CoreCommand::App(
                                koushi_protocol::command::AppCommand::RebuildSearchIndex {
                                    request_id,
                                },
                            ),
                        )
                        .await;
                        write_qa_control_ack(serde_json::json!({
                            "command": "rebuild_search_index",
                            "ok": result.is_ok(),
                        }));
                    }
                    Ok(QaControlCommand::SearchQuery { query, room_id }) => {
                        let state = app.state::<CoreRuntimeState>();
                        let request_id = super::next_request_id(state.inner()).await;
                        let scope = match room_id {
                            Some(room_id) => {
                                koushi_protocol::command::SearchScope::CurrentRoom { room_id }
                            }
                            None => koushi_protocol::command::SearchScope::AllRooms,
                        };
                        let result = super::submit_core_command(
                            state.inner(),
                            super::search::build_submit_search_command(request_id, query, scope),
                        )
                        .await;
                        write_qa_control_ack(serde_json::json!({
                            "command": "search_query",
                            "ok": result.is_ok(),
                        }));
                    }
                    Ok(QaControlCommand::DownloadMedia { room_id, event_id }) => {
                        let state = app.state::<CoreRuntimeState>();
                        let request_id = super::next_request_id(state.inner()).await;
                        let account_key = match &state.connection.lock().await.snapshot().session {
                            koushi_state::SessionState::Ready(session) => {
                                Some(koushi_protocol::ids::AccountKey(session.user_id.clone()))
                            }
                            _ => None,
                        };
                        let ok = match account_key.and_then(|account_key| {
                            super::timeline::build_download_media_command(
                                request_id,
                                account_key,
                                room_id,
                                event_id,
                                None,
                            )
                        }) {
                            Some(command) => super::submit_core_command(state.inner(), command)
                                .await
                                .is_ok(),
                            None => false,
                        };
                        write_qa_control_ack(serde_json::json!({
                            "command": "download_media",
                            "ok": ok,
                        }));
                    }
                    Ok(QaControlCommand::ProbeMediaProtocol {
                        path,
                        range,
                        repeat,
                    }) => {
                        let state = app.state::<CoreRuntimeState>();
                        let cache_roots = state.runtime.media_cache_dirs();
                        let mut last_status = 0u16;
                        let mut last_body_len = 0usize;
                        for _ in 0..repeat {
                            let mut builder = tauri::http::Request::builder()
                                .uri(format!("koushi-media://localhost{path}"));
                            if let Some(range) = &range {
                                builder = builder.header(tauri::http::header::RANGE, range);
                            }
                            if let Ok(req) = builder.body(Vec::new()) {
                                let resp =
                                    crate::media_download::protocol_response(&req, &cache_roots);
                                last_status = resp.status().as_u16();
                                last_body_len = resp.body().len();
                            }
                        }
                        write_qa_control_ack(serde_json::json!({
                            "command": "probe_media_protocol",
                            "ok": (200..300).contains(&last_status),
                            "status": last_status,
                            "body_len": last_body_len,
                            "repeat": repeat,
                        }));
                    }
                    Ok(QaControlCommand::AuditMemory) => {
                        let state = app.state::<CoreRuntimeState>();
                        let mem = sample_process_memory_audit();
                        let retention = state.runtime.search_retention_diagnostics().await;
                        let timeline = state.runtime.timeline_residency_diagnostics().await;
                        let thumbs =
                            koushi_core::renderable_thumbnail::renderable_thumbnail_cache_stats();
                        let media_cache = koushi_core::timeline::media_download_cache_stats();
                        let first_retention = retention.iter().find_map(|(_, row)| row.as_ref());
                        let first_timeline = timeline.iter().find_map(|(_, row)| row.as_ref());
                        let snapshot = state.connection.lock().await.snapshot();
                        let session_ready =
                            matches!(snapshot.session, koushi_state::SessionState::Ready(_));
                        let room_count = snapshot.rooms.len();
                        let crawler_active = snapshot.search_crawler.rooms.values().any(|s| {
                            matches!(
                                s,
                                koushi_state::SearchCrawlerRoomState::Queued
                                    | koushi_state::SearchCrawlerRoomState::Running { .. }
                            )
                        });
                        write_qa_control_ack(serde_json::json!({
                            "command": "audit_memory",
                            "ok": true,
                            "session_ready": session_ready,
                            "room_count": room_count,
                            "crawler_active": crawler_active,
                            "footprint_bytes": mem.native.footprint_bytes,
                            "resident_bytes": mem.native.resident_bytes,
                            "allocator_in_use_bytes": mem.allocator.in_use_bytes,
                            "allocator_allocated_bytes": mem.allocator.allocated_bytes,
                            "search_rooms_total": first_retention.map(|r| r.search.rooms_total),
                            "search_opened_files_total": first_retention.map(|r| r.search.opened_files_total),
                            "search_decrypted_bytes_total": first_retention.map(|r| r.search.decrypted_bytes_total),
                            "search_live_decrypted_len_bytes": first_retention.map(|r| r.search.live_decrypted_len_bytes),
                            "search_live_decrypted_capacity_bytes": first_retention.map(|r| r.search.live_decrypted_capacity_bytes),
                            "event_cache_rooms": first_retention.map(|r| r.event_cache.rooms),
                            "event_cache_chunks": first_retention.map(|r| r.event_cache.chunks),
                            "event_cache_events": first_retention.map(|r| r.event_cache.events),
                            "resident_event_items": first_timeline.map(|t| t.resident_event_items),
                            "resident_item_struct_bytes": first_timeline.map(|t| t.resident_item_struct_bytes),
                            "resident_item_text_bytes": first_timeline.map(|t| t.resident_item_text_bytes),
                            "thumbnail_entry_count": thumbs.entry_count,
                            "thumbnail_retained_bytes": thumbs.retained_bytes,
                            "thumbnail_high_water_bytes": thumbs.high_water_bytes,
                            "media_download_cache_hits": media_cache.hits,
                            "media_download_cache_misses": media_cache.misses,
                            "media_download_cache_hit_rate_percent": media_cache.hit_rate_percent(),
                            "media_download_cache_evictions": media_cache.evictions,
                            "media_download_cache_evicted_bytes": media_cache.evicted_bytes,
                        }));
                    }
                    Ok(QaControlCommand::Unknown(_)) => {
                        // Forward-compatible: ignore commands we do not recognise.
                    }
                    Err(message) => {
                        record_qa_login_failure(&app, &message).await;
                    }
                }
            }
            if should_stop || !qa_control_pipe_path_is_fifo(&pipe_path) {
                return;
            }
        }
    });
}

#[cfg(any(debug_assertions, test))]
async fn read_qa_control_pipe(pipe_path: PathBuf) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::read_to_string(pipe_path)
            .map_err(|_| "QA control pipe could not be read".to_owned())
    })
    .await
    .map_err(|_| "QA control pipe reader failed".to_owned())?
}

#[cfg(any(debug_assertions, test))]
const QA_RECOVERY_PROMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(test)]
mod qa_tests {
    use koushi_protocol::{AccountCommand, CoreCommand};
    use koushi_state::{AppState, RoomSummary, RoomTags, SessionInfo, SessionState};

    #[test]
    fn qa_login_pipe_payload_maps_to_login_request_without_debugging_secret() {
        let request = super::parse_qa_login_pipe_payload(
            r#"{"homeserver":"https://matrix.example.org","username":"fixture-user","password":"synthetic-password","device_display_name":"Koushi GUI Smoke","recovery_secret":"synthetic-recovery-secret"}"#,
        )
        .expect("payload should parse");

        assert_eq!(request.login.homeserver, "https://matrix.example.org");
        assert_eq!(request.login.username, "fixture-user");
        assert_eq!(request.login.password.expose_secret(), "synthetic-password");
        assert_eq!(
            request.login.device_display_name.as_deref(),
            Some("Koushi GUI Smoke")
        );
        assert_eq!(
            request
                .recovery_secret
                .as_ref()
                .map(|secret| secret.expose_secret()),
            Some("synthetic-recovery-secret")
        );
        assert!(!format!("{request:?}").contains("synthetic-password"));
        assert!(!format!("{request:?}").contains("synthetic-recovery-secret"));
    }

    #[test]
    fn qa_control_pipe_line_parses_logout_and_ignores_unknown_commands() {
        assert_eq!(
            super::parse_qa_control_pipe_line(r#"{"command":"logout"}"#)
                .expect("logout should parse"),
            super::QaControlCommand::Logout
        );
        assert_eq!(
            super::parse_qa_control_pipe_line(r#"{"command":"focus"}"#)
                .expect("unknown should parse"),
            super::QaControlCommand::Unknown("focus".to_owned())
        );
        assert!(super::parse_qa_control_pipe_line("not json").is_err());
    }

    #[test]
    fn qa_control_logout_builds_account_logout_command() {
        // The control pipe must reuse the same logout core command the manual
        // logout button submits — no bespoke logout path.
        match crate::commands::session::build_logout_command(
            crate::commands::contracts::fake_request_id(99),
        ) {
            CoreCommand::Account(AccountCommand::Logout { request_id }) => {
                assert_eq!(request_id, crate::commands::contracts::fake_request_id(99));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn qa_recovery_prompt_available_iff_needs_recovery() {
        let mut state = AppState::default();
        assert!(!super::qa_recovery_prompt_is_available(&state));

        state.session = SessionState::AwaitingVerification {
            info: SessionInfo {
                homeserver: "https://matrix.example.org".to_owned(),
                user_id: "@user:example.org".to_owned(),
                device_id: "DEVICE".to_owned(),
                authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
            },
            gate: koushi_state::VerificationGateState {
                methods: vec![],
                account_kind: koushi_state::VerificationAccountKind::Unknown,
                failure: None,
            },
        };
        assert!(super::qa_recovery_prompt_is_available(&state));
    }

    #[test]
    fn qa_window_title_reflects_session_sync_room_and_timeline_counts() {
        let snapshot = AppState {
            rooms: vec![
                RoomSummary {
                    display_name_placeholder: None,
                    display_label_placeholder: None,
                    room_id: "!room1:example.org".to_owned(),
                    display_name: "Room 1".to_owned(),
                    display_label: "Room 1".to_owned(),
                    original_display_label: "Room 1".to_owned(),
                    avatar: None,
                    is_dm: false,
                    dm_user_ids: Vec::new(),
                    tags: RoomTags::default(),
                    unread_count: 0,
                    notification_count: 0,
                    highlight_count: 0,
                    thread_unread_count: 0,
                    thread_highlight_count: 0,
                    marked_unread: false,
                    recency_stamp: None,
                    conversation_activity: None,
                    latest_event: None,
                    parent_space_ids: vec![],
                    dm_space_ids: vec![],
                    is_encrypted: false,
                    joined_members: 0,
                },
                RoomSummary {
                    display_name_placeholder: None,
                    display_label_placeholder: None,
                    room_id: "!room2:example.org".to_owned(),
                    display_name: "Room 2".to_owned(),
                    display_label: "Room 2".to_owned(),
                    original_display_label: "Room 2".to_owned(),
                    avatar: None,
                    is_dm: false,
                    dm_user_ids: Vec::new(),
                    tags: RoomTags::default(),
                    unread_count: 0,
                    notification_count: 0,
                    highlight_count: 0,
                    thread_unread_count: 0,
                    thread_highlight_count: 0,
                    marked_unread: false,
                    recency_stamp: None,
                    conversation_activity: None,
                    latest_event: None,
                    parent_space_ids: vec![],
                    dm_space_ids: vec![],
                    is_encrypted: false,
                    joined_members: 0,
                },
            ],
            ..Default::default()
        };

        let title = crate::commands::qa_window_title_string(&snapshot, 42);

        assert!(title.contains("session=signedOut"));
        assert!(title.contains("sync=stopped"));
        assert!(title.contains("rooms=2"));
        assert!(title.contains("timeline_items=42"));
    }

    #[test]
    fn viewport_qa_title_tokens_follow_the_rust_receipt() {
        let snapshot = AppState::default();
        let receipt = crate::viewport_sync::ViewportSyncReceipt {
            generation: 17,
            trigger: crate::viewport_sync::ViewportSyncTrigger::Resized,
            density: Some(crate::viewport_sync::ViewportDensity::Comfortable),
            native_support: crate::viewport_sync::NativeViewportSupport::Supported,
            decision: crate::viewport_sync::ViewportSyncDecision::RepairToParentBounds,
            native_aligned: true,
            native_origin_aligned: true,
            native_size_aligned: true,
            dom_aligned: true,
            dom_js_aligned: true,
            dom_root_aligned: true,
            parent: Some(crate::viewport_sync::ViewportRect {
                top: 0.0,
                left: 0.0,
                width: 1200.0,
                height: 800.0,
            }),
            webview: None,
        };

        let title = crate::commands::qa_window_title_with_viewport_receipt(&snapshot, 0, &receipt);

        assert!(title.contains("viewport=aligned"));
        assert!(title.contains("viewport_generation=17"));
        assert!(title.contains("viewport_parent=true"));
        assert!(title.contains("viewport_webview=true"));
        assert!(title.contains("viewport_js=true"));
        assert!(title.contains("viewport_root=true"));
        assert!(title.contains("viewport_decision=repair_to_parent_bounds"));
    }
}

#[cfg(test)]
mod export_tests;

#[cfg(test)]
mod snapshot_tests;
