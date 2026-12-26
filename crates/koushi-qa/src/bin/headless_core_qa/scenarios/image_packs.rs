//! `image_packs`: Rust-owned custom emoji & sticker packs (`im.ponies.user_emotes`
//! and `m.image_pack`), `m.sticker` send, and composer/reaction shortcode resolution
//! (#52) against a disposable local homeserver.
//!
//! Every printed token and failure message is strictly private-data-free.

use std::path::Path;

use koushi_core::CoreRuntime;
use koushi_protocol::{
    command::{
        AccountCommand, CoreCommand, ImagePackImageSource, ImagePacksRequest, SyncCommand,
        TimelineCommand,
    },
    event::{
        AccountEvent, CoreEvent, TimelineDiff, TimelineEvent, TimelineItem, TimelineItemId,
        TimelineMediaKind,
    },
    ids::{AccountKey, RequestId, TimelineKey, TimelineKind},
};
use koushi_state::{
    AuthSecret, ComposerDocument, ImagePackImageInfo, ImagePackScope, ImagePackUsage,
    ImagePacksLoadState, ImagePacksOperation, ImagePacksOperationState, LoginRequest,
};
use matrix_sdk::ruma::{
    RoomId,
    api::client::state::get_state_event_for_key,
    events::{GlobalAccountDataEventType, StateEventType},
};

use super::CoreConnection;
use super::cleanup::cleanup_logged_in_runtime;
use super::event_wait::{
    QaEventDeadline, subscribe_timeline_for_qa, wait_for_ready_snapshot, wait_for_session_restored,
    wait_for_sync_stopped,
};
use super::fixtures::create_room_for_qa;
use super::participants::{
    QaParticipantLoginGate, QaParticipantLoginOutcome, login_synced_participant_for_qa,
    qa_data_dir, start_qa_runtime,
};
use super::registry::{EVENT_TIMEOUT, QaConfig};

const SYNTHETIC_ROOM_NAME: &str = "Synthetic Image Packs Room";
const SYNTHETIC_STICKER_BODY: &str = "Synthetic Party Cat Sticker";

/// Valid 1x1 red PNG (fixed deterministic test fixture, zero private data).
const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x08, 0xd7, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd, 0x8d, 0xb0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

pub(super) async fn run_image_packs_scenario(config: &QaConfig) -> Result<(), String> {
    let data_dir = qa_data_dir("image-packs-a");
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
        "Koushi Image Packs QA A",
        "image packs login A",
        "image packs gate A",
        QaParticipantLoginGate::BootstrapNewIdentity,
    )
    .await?;

    let mut active_runtime = Some((runtime, conn));
    let raw_session = match koushi_sdk::login_with_password(&LoginRequest {
        homeserver: config.homeserver.clone(),
        username: config.user_a.clone(),
        password: AuthSecret::new(config.password_a.clone()),
        device_display_name: Some("Koushi Image Packs Audit".to_owned()),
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
                    "image packs cleanup after audit login failure",
                )
                .await;
            }
            return Err("image_packs: audit fixture login failed".to_owned());
        }
    };

    let flow =
        run_image_packs_flow(&mut active_runtime, &data_dir, &account_key, &raw_session).await;

    let _ = koushi_sdk::logout(&raw_session).await;
    let _ = koushi_sdk::close_session_stores(&raw_session).await;
    drop(raw_session);

    let cleanup = if let Some((runtime, conn)) = active_runtime.take() {
        cleanup_logged_in_runtime(conn, runtime, account_key, "image packs cleanup A").await
    } else {
        Ok(())
    };

    flow?;
    cleanup?;
    println!("image_packs=ok");
    Ok(())
}

async fn run_image_packs_flow(
    active_runtime: &mut Option<(CoreRuntime, CoreConnection)>,
    data_dir: &Path,
    account_key: &AccountKey,
    raw: &koushi_sdk::MatrixClientSession,
) -> Result<(), String> {
    let (room_id, uploaded_mxc) = {
        let (_, conn) = active_runtime
            .as_mut()
            .ok_or_else(|| "image_packs: missing initial runtime".to_owned())?;

        // 1. Seed a disposable room and subscribe its timeline.
        let room_id =
            create_room_for_qa(conn, SYNTHETIC_ROOM_NAME, false, "image packs room").await?;
        let room_key = TimelineKey {
            account_key: account_key.clone(),
            kind: TimelineKind::Room {
                room_id: room_id.clone(),
            },
        };
        subscribe_timeline_for_qa(conn, &room_key, "image packs subscribe room").await?;

        // 2. Initial List should report empty account pack and no room packs.
        let list_req = submit_image_packs(
            conn,
            ImagePacksRequest::List {
                room_id: Some(room_id.clone()),
            },
        )
        .await?;
        wait_for_list_loaded(conn, list_req, "initial list").await?;
        let snap = conn.snapshot().image_packs;
        if snap.account_pack.is_some() || !snap.room_packs.is_empty() {
            return Err("image_packs: expected empty initial packs".to_owned());
        }
        println!("image_packs_initial_empty=ok");

        // 3. Account pack CRUD: create -> upload image -> rename shortcode -> raw audit.
        let create_req = submit_image_packs(
            conn,
            ImagePacksRequest::CreatePack {
                scope: ImagePackScope::Account,
                display_name: "Synthetic Personal Pack".to_owned(),
                attribution: Some("CC0".to_owned()),
                usage: vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
            },
        )
        .await?;
        wait_for_mutation_succeeded(
            conn,
            create_req,
            ImagePacksOperation::CreatePack,
            "create account pack",
        )
        .await?;

        let add_req = submit_image_packs(
            conn,
            ImagePacksRequest::AddImage {
                scope: ImagePackScope::Account,
                shortcode: "party_blob".to_owned(),
                body: Some("Party blob".to_owned()),
                usage: vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
                source: ImagePackImageSource::Upload {
                    filename: "party_blob.png".to_owned(),
                    mime_type: "image/png".to_owned(),
                    bytes: TINY_PNG_BYTES.to_vec(),
                    width: Some(1),
                    height: Some(1),
                },
            },
        )
        .await?;
        wait_for_mutation_succeeded(
            conn,
            add_req,
            ImagePacksOperation::AddImage,
            "add account image",
        )
        .await?;

        let rename_req = submit_image_packs(
            conn,
            ImagePacksRequest::SetShortcode {
                scope: ImagePackScope::Account,
                old_shortcode: "party_blob".to_owned(),
                new_shortcode: "party_cat".to_owned(),
            },
        )
        .await?;
        wait_for_mutation_succeeded(
            conn,
            rename_req,
            ImagePacksOperation::SetShortcode,
            "rename shortcode",
        )
        .await?;

        let acct_pack = conn
            .snapshot()
            .image_packs
            .account_pack
            .ok_or_else(|| "image_packs: account pack missing after CRUD".to_owned())?;
        let uploaded_mxc = acct_pack
            .images
            .get("party_cat")
            .ok_or_else(|| "image_packs: renamed shortcode missing".to_owned())?
            .url
            .clone();
        if acct_pack.images.contains_key("party_blob") || !uploaded_mxc.starts_with("mxc://") {
            return Err("image_packs: account CRUD state mismatch".to_owned());
        }
        assert_raw_user_emotes_has_shortcode(raw, "party_cat").await?;
        println!("image_packs_account_crud=ok");

        // 4. Per-room `m.image_pack` state CRUD + raw room state audit.
        let room_scope = ImagePackScope::Room {
            room_id: room_id.clone(),
            state_key: "room_pack".to_owned(),
        };
        let create_room_req = submit_image_packs(
            conn,
            ImagePacksRequest::CreatePack {
                scope: room_scope.clone(),
                display_name: "Synthetic Room Pack".to_owned(),
                attribution: None,
                usage: vec![ImagePackUsage::Emoticon, ImagePackUsage::Sticker],
            },
        )
        .await?;
        wait_for_mutation_succeeded(
            conn,
            create_room_req,
            ImagePacksOperation::CreatePack,
            "create room pack",
        )
        .await?;

        let add_room_req = submit_image_packs(
            conn,
            ImagePacksRequest::AddImage {
                scope: room_scope.clone(),
                shortcode: "room_wave".to_owned(),
                body: Some("Room wave".to_owned()),
                usage: vec![ImagePackUsage::Emoticon],
                source: ImagePackImageSource::Mxc {
                    url: uploaded_mxc.clone(),
                    info: Some(ImagePackImageInfo {
                        mimetype: Some("image/png".to_owned()),
                        w: Some(1),
                        h: Some(1),
                        size: Some(TINY_PNG_BYTES.len() as u64),
                    }),
                },
            },
        )
        .await?;
        wait_for_mutation_succeeded(
            conn,
            add_room_req,
            ImagePacksOperation::AddImage,
            "add room image",
        )
        .await?;
        assert_raw_room_image_pack_has_shortcode(raw, &room_id, "room_pack", "room_wave").await?;
        println!("image_packs_room_state=ok");

        // 5. Export account pack JSON and import into a second room pack.
        let export_req = submit_image_packs(
            conn,
            ImagePacksRequest::ExportPack {
                scope: ImagePackScope::Account,
            },
        )
        .await?;
        let exported_json = wait_for_exported_json(conn, export_req).await?;
        let import_scope = ImagePackScope::Room {
            room_id: room_id.clone(),
            state_key: "imported_pack".to_owned(),
        };
        let import_req = submit_image_packs(
            conn,
            ImagePacksRequest::ImportPack {
                scope: import_scope,
                json: exported_json,
                replace: true,
            },
        )
        .await?;
        wait_for_mutation_succeeded(
            conn,
            import_req,
            ImagePacksOperation::ImportPack,
            "import room pack",
        )
        .await?;
        let room_packs = conn
            .snapshot()
            .image_packs
            .room_packs
            .get(&room_id)
            .cloned()
            .unwrap_or_default();
        if !room_packs.iter().any(|p| {
            matches!(&p.scope, ImagePackScope::Room { state_key, .. } if state_key == "imported_pack")
                && p.images.contains_key("party_cat")
        }) {
            return Err("image_packs: imported room pack missing expected shortcode".to_owned());
        }
        println!("image_packs_import_export=ok");

        // 6. Send m.sticker and observe TimelineMediaKind::Sticker in timeline.
        let sticker_req = conn.next_request_id();
        conn.command(CoreCommand::Timeline(TimelineCommand::SendSticker {
            request_id: sticker_req,
            key: room_key.clone(),
            body: SYNTHETIC_STICKER_BODY.to_owned(),
            url: uploaded_mxc.clone(),
            info: Some(ImagePackImageInfo {
                mimetype: Some("image/png".to_owned()),
                w: Some(1),
                h: Some(1),
                size: Some(TINY_PNG_BYTES.len() as u64),
            }),
        }))
        .await
        .map_err(|err| format!("image_packs: SendSticker submit failed ({err:?})"))?;
        let _sticker_event_id = wait_for_sent_timeline_item(
            conn,
            sticker_req,
            &room_key,
            "send sticker",
            |item, event_id| {
                matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id)
                    && item
                        .media
                        .as_ref()
                        .is_some_and(|m| m.kind == TimelineMediaKind::Sticker)
                    && item.body.as_deref() == Some(SYNTHETIC_STICKER_BODY)
            },
        )
        .await?;
        println!("image_packs_send_sticker=ok");

        // 7. Send text message with `:party_cat:` and `:room_wave:` and verify
        //    formatted HTML contains `data-mx-emoticon` resolved to pack mxc.
        let text_req = conn.next_request_id();
        let text_body = "Hello :party_cat: and :room_wave:!";
        conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
            request_id: text_req,
            key: room_key.clone(),
            transaction_id: "image-packs-composer-probe".to_owned(),
            document: ComposerDocument::from_plain_text(text_body),
        }))
        .await
        .map_err(|err| format!("image_packs: SendText submit failed ({err:?})"))?;
        let text_event_id = wait_for_sent_timeline_item(
            conn,
            text_req,
            &room_key,
            "send custom emoji text",
            |item, event_id| {
                matches!(&item.id, TimelineItemId::Event { event_id: id } if id == event_id)
                    && item.formatted.as_ref().is_some_and(|fmt| {
                        fmt.html.contains("data-mx-emoticon")
                            && fmt.html.contains("alt=\":party_cat:\"")
                            && fmt.html.contains("alt=\":room_wave:\"")
                            && fmt.html.contains(&uploaded_mxc)
                    })
            },
        )
        .await?;
        println!("image_packs_composer_shortcode=ok");

        // 8. Send reaction `:party_cat:` and verify it resolves to pack `mxc://` URI.
        let react_req = conn.next_request_id();
        conn.command(CoreCommand::Timeline(TimelineCommand::SendReaction {
            request_id: react_req,
            key: room_key.clone(),
            event_id: text_event_id.clone(),
            reaction_key: ":party_cat:".to_owned(),
        }))
        .await
        .map_err(|err| format!("image_packs: SendReaction submit failed ({err:?})"))?;
        wait_for_timeline_item_matching(conn, &room_key, "custom emoji reaction", |item| {
            matches!(&item.id, TimelineItemId::Event { event_id: id } if id == &text_event_id)
                && item
                    .reactions
                    .iter()
                    .any(|r| r.key == uploaded_mxc && r.reacted_by_me)
        })
        .await?;
        println!("image_packs_reaction_shortcode=ok");

        (room_id, uploaded_mxc)
    };

    // 9. Restart CoreRuntime and verify automatic account_pack hydration + room pack reload.
    let (runtime, mut conn) = active_runtime
        .take()
        .ok_or_else(|| "image_packs: missing runtime for restart".to_owned())?;
    let stop_req = conn.next_request_id();
    conn.command(CoreCommand::Sync(SyncCommand::Stop {
        request_id: stop_req,
    }))
    .await
    .map_err(|err| format!("image_packs: stop sync failed ({err:?})"))?;
    wait_for_sync_stopped(&mut conn, stop_req, "image packs stop sync before restart").await?;
    drop(conn);
    runtime.shutdown().await;

    let restarted = start_qa_runtime(data_dir.to_path_buf());
    let mut restored_conn = restarted.attach();
    let restore_req = restored_conn.next_request_id();
    restored_conn
        .command(CoreCommand::Account(AccountCommand::RestoreLastSession {
            request_id: restore_req,
        }))
        .await
        .map_err(|err| format!("image_packs: RestoreLastSession failed ({err:?})"))?;
    wait_for_session_restored(
        &mut restored_conn,
        restore_req,
        account_key,
        "image packs restore",
    )
    .await?;
    wait_for_ready_snapshot(&mut restored_conn, "image packs ready after restart").await?;

    let start_req = restored_conn.next_request_id();
    restored_conn
        .command(CoreCommand::Sync(SyncCommand::Start {
            request_id: start_req,
        }))
        .await
        .map_err(|err| format!("image_packs: sync start after restart failed ({err:?})"))?;

    wait_for_account_pack_hydrated(&mut restored_conn, "party_cat", &uploaded_mxc).await?;

    let reload_room_req = submit_image_packs(
        &mut restored_conn,
        ImagePacksRequest::LoadRoomPacks {
            room_id: room_id.clone(),
        },
    )
    .await?;
    wait_for_room_packs_loaded(&mut restored_conn, reload_room_req, &room_id, "room_wave").await?;
    println!("image_packs_reload_persisted=ok");

    *active_runtime = Some((restarted, restored_conn));
    Ok(())
}

async fn submit_image_packs(
    conn: &mut CoreConnection,
    request: ImagePacksRequest,
) -> Result<RequestId, String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Account(AccountCommand::ImagePacks {
        request_id,
        request,
    }))
    .await
    .map_err(|err| format!("image_packs: command submit failed ({err:?})"))?;
    Ok(request_id)
}

async fn wait_for_list_loaded(
    conn: &mut CoreConnection,
    request_id: RequestId,
    label: &str,
) -> Result<(), String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        if conn.snapshot().image_packs.load == ImagePacksLoadState::Loaded {
            return Ok(());
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("image_packs: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::Account(AccountEvent::ImagePacksUpdated {
                request_id: ev_id, ..
            }) if ev_id == request_id => return Ok(()),
            CoreEvent::OperationFailed {
                request_id: ev_id,
                failure,
            } if ev_id == request_id => {
                return Err(format!("image_packs: {label} failed ({failure:?})"));
            }
            _ => {}
        }
    }
}

async fn wait_for_mutation_succeeded(
    conn: &mut CoreConnection,
    request_id: RequestId,
    operation: ImagePacksOperation,
    label: &str,
) -> Result<(), String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        if conn.snapshot().image_packs.operation
            == (ImagePacksOperationState::Succeeded {
                request_id: request_id.sequence,
                operation,
            })
        {
            return Ok(());
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("image_packs: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        if let CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } = event
            && ev_id == request_id
        {
            return Err(format!("image_packs: {label} failed ({failure:?})"));
        }
    }
}

async fn wait_for_exported_json(
    conn: &mut CoreConnection,
    request_id: RequestId,
) -> Result<String, String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| "image_packs: timed out waiting for export".to_owned())?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during export (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::Account(AccountEvent::ImagePackExported {
                request_id: ev_id,
                json,
                ..
            }) if ev_id == request_id => return Ok(json),
            CoreEvent::OperationFailed {
                request_id: ev_id,
                failure,
            } if ev_id == request_id => {
                return Err(format!("image_packs: export failed ({failure:?})"));
            }
            _ => {}
        }
    }
}

async fn wait_for_sent_timeline_item<F>(
    conn: &mut CoreConnection,
    request_id: RequestId,
    room_key: &TimelineKey,
    label: &str,
    predicate: F,
) -> Result<String, String>
where
    F: Fn(&TimelineItem, &str) -> bool,
{
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    let mut completed_event_id: Option<String> = None;
    let mut observed_items: Vec<TimelineItem> = Vec::new();
    loop {
        if let Some(ref event_id) = completed_event_id
            && observed_items.iter().any(|item| predicate(item, event_id))
        {
            return Ok(event_id.clone());
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("image_packs: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::Timeline(TimelineEvent::SendCompleted {
                request_id: ev_id,
                key,
                event_id,
                ..
            }) if ev_id == request_id && key == *room_key => {
                completed_event_id = Some(event_id);
            }
            CoreEvent::OperationFailed {
                request_id: ev_id,
                failure,
            } if ev_id == request_id => {
                return Err(format!("image_packs: {label} failed ({failure:?})"));
            }
            CoreEvent::Timeline(TimelineEvent::InitialItems { key, items, .. })
                if key == *room_key =>
            {
                observed_items.extend(items);
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. })
                if key == *room_key =>
            {
                for diff in diffs {
                    match diff {
                        TimelineDiff::PushFront { item }
                        | TimelineDiff::PushBack { item }
                        | TimelineDiff::Insert { item, .. }
                        | TimelineDiff::Set { item, .. } => observed_items.push(item),
                        TimelineDiff::Reset { items } => observed_items.extend(items),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

async fn wait_for_timeline_item_matching<F>(
    conn: &mut CoreConnection,
    room_key: &TimelineKey,
    label: &str,
    predicate: F,
) -> Result<(), String>
where
    F: Fn(&TimelineItem) -> bool,
{
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| format!("image_packs: timed out waiting for {label}"))?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during {label} (skipped={})",
                    lag.skipped
                )
            })?;
        match event {
            CoreEvent::Timeline(TimelineEvent::InitialItems { key, items, .. })
                if key == *room_key =>
            {
                if items.iter().any(&predicate) {
                    return Ok(());
                }
            }
            CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. })
                if key == *room_key =>
            {
                for diff in diffs {
                    let matched = match diff {
                        TimelineDiff::PushFront { item }
                        | TimelineDiff::PushBack { item }
                        | TimelineDiff::Insert { item, .. }
                        | TimelineDiff::Set { item, .. } => predicate(&item),
                        TimelineDiff::Reset { items } => items.iter().any(&predicate),
                        _ => false,
                    };
                    if matched {
                        return Ok(());
                    }
                }
            }
            _ => {}
        }
    }
}

async fn wait_for_account_pack_hydrated(
    conn: &mut CoreConnection,
    expected_shortcode: &str,
    expected_mxc: &str,
) -> Result<(), String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let state = conn.snapshot().image_packs;
        if state.load == ImagePacksLoadState::Loaded
            && state
                .account_pack
                .as_ref()
                .and_then(|p| p.images.get(expected_shortcode))
                .is_some_and(|img| img.url == expected_mxc)
        {
            return Ok(());
        }
        let _ = deadline
            .recv(conn)
            .await
            .map_err(|_| "image_packs: timed out waiting for restart hydration".to_owned())?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during hydration (skipped={})",
                    lag.skipped
                )
            })?;
    }
}

async fn wait_for_room_packs_loaded(
    conn: &mut CoreConnection,
    request_id: RequestId,
    room_id: &str,
    expected_shortcode: &str,
) -> Result<(), String> {
    let deadline = QaEventDeadline::after(EVENT_TIMEOUT);
    loop {
        let state = conn.snapshot().image_packs;
        if state.room_packs.get(room_id).is_some_and(|packs| {
            packs
                .iter()
                .any(|p| p.images.contains_key(expected_shortcode))
        }) {
            return Ok(());
        }
        let event = deadline
            .recv(conn)
            .await
            .map_err(|_| "image_packs: timed out waiting for room pack reload".to_owned())?
            .map_err(|lag| {
                format!(
                    "image_packs: lagged during room reload (skipped={})",
                    lag.skipped
                )
            })?;
        if let CoreEvent::OperationFailed {
            request_id: ev_id,
            failure,
        } = event
            && ev_id == request_id
        {
            return Err(format!("image_packs: room reload failed ({failure:?})"));
        }
    }
}

async fn assert_raw_user_emotes_has_shortcode(
    raw: &koushi_sdk::MatrixClientSession,
    shortcode: &str,
) -> Result<(), String> {
    let event_type =
        GlobalAccountDataEventType::from(koushi_sdk::USER_EMOTES_ACCOUNT_DATA_TYPE.to_owned());
    let data = raw
        .client()
        .account()
        .fetch_account_data(event_type)
        .await
        .map_err(|_| "image_packs: raw im.ponies.user_emotes fetch failed".to_owned())?
        .ok_or_else(|| "image_packs: raw im.ponies.user_emotes missing".to_owned())?;
    let val = data
        .deserialize_as_unchecked::<serde_json::Value>()
        .map_err(|_| "image_packs: raw im.ponies.user_emotes JSON parse failed".to_owned())?;
    let has_entry = val
        .get("images")
        .and_then(serde_json::Value::as_object)
        .and_then(|imgs| imgs.get(shortcode))
        .and_then(|img| img.get("url"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|u| u.starts_with("mxc://"));
    if !has_entry {
        return Err("image_packs: raw im.ponies.user_emotes missing expected image".to_owned());
    }
    Ok(())
}

async fn assert_raw_room_image_pack_has_shortcode(
    raw: &koushi_sdk::MatrixClientSession,
    room_id: &str,
    state_key: &str,
    shortcode: &str,
) -> Result<(), String> {
    let parsed_room =
        RoomId::parse(room_id).map_err(|_| "image_packs: invalid room id".to_owned())?;
    let resp = raw
        .client()
        .send(get_state_event_for_key::v3::Request::new(
            parsed_room,
            StateEventType::from(koushi_sdk::ROOM_IMAGE_PACK_STATE_TYPE.to_owned()),
            state_key.to_owned(),
        ))
        .await
        .map_err(|_| "image_packs: raw m.image_pack state fetch failed".to_owned())?;
    let val = resp
        .into_content()
        .deserialize_as_unchecked::<serde_json::Value>()
        .map_err(|_| "image_packs: raw m.image_pack JSON parse failed".to_owned())?;
    let has_entry = val
        .get("images")
        .and_then(serde_json::Value::as_object)
        .and_then(|imgs| imgs.get(shortcode))
        .and_then(|img| img.get("url"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|u| u.starts_with("mxc://"));
    if !has_entry {
        return Err("image_packs: raw m.image_pack state missing expected image".to_owned());
    }
    Ok(())
}
