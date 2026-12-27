use std::{collections::BTreeSet, sync::Arc};

use koushi_protocol::SessionKeyId;
use koushi_protocol::event::CoreEvent;
use koushi_protocol::failure::CoreFailure;
use koushi_sdk::MatrixClientSession;
use koushi_state::{AppAction, ScheduledSendHandle, ScheduledSendItem, SessionInfo};

use tokio::sync::{mpsc, oneshot};

use super::{
    AuthoritativeRoomEncryption, bounded_server_send_check, build_scheduled_message_content,
    scheduled_dispatch_targets_active_session, send_scheduled_acceptance_actions,
    server_delayed_events_are_safe, server_send_check_action, user_content_is_admitted,
};
use crate::account::actor::{AccountActorHandle, AccountMessage};
use crate::account::test_support::{
    recv_account_action_with_sliding_sync_effects, shutdown_and_ack,
    spawn_actor_with_dirs_and_registry, spawn_actor_with_dirs_registry_and_snapshot,
};
use crate::composer_draft_lifecycle::ComposerDraftLeaseRegistry;
use koushi_protocol::command::AccountCommand;

use koushi_protocol::ids::{RequestId, RuntimeConnectionId};

use crate::composer_draft_lifecycle::ForwardedComposerDraftPermit;

use matrix_sdk::test_utils::mocks::MatrixMockServer;

use tempfile::tempdir;
use wiremock::ResponseTemplate;

#[test]
fn secure_backup_room_admission_fails_closed_without_authoritative_metadata() {
    assert!(!user_content_is_admitted(
        AuthoritativeRoomEncryption::Unknown
    ));
}

#[test]
fn encrypted_room_admission_does_not_wait_for_secure_backup() {
    assert!(user_content_is_admitted(
        AuthoritativeRoomEncryption::Unencrypted
    ));
    assert!(user_content_is_admitted(
        AuthoritativeRoomEncryption::Encrypted
    ));
}

#[test]
fn server_delayed_events_are_used_only_for_authoritatively_unencrypted_rooms() {
    assert!(server_delayed_events_are_safe(
        AuthoritativeRoomEncryption::Unencrypted
    ));
    assert!(!server_delayed_events_are_safe(
        AuthoritativeRoomEncryption::Encrypted
    ));
    assert!(!server_delayed_events_are_safe(
        AuthoritativeRoomEncryption::Unknown
    ));
}

#[tokio::test]
async fn scheduled_acceptance_retains_exact_permit_until_reducer_delivery() {
    let account = SessionKeyId {
        homeserver: "https://schedule.example.test".to_owned(),
        user_id: "@schedule:example.test".to_owned(),
        device_id: "SCHEDULE".to_owned(),
    };
    let target = koushi_state::ComposerTarget::Main {
        room_id: "!scheduled:example.test".to_owned(),
    };
    let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
        account: account.clone(),
        target: target.clone(),
    };
    let registry = Arc::new(crate::composer_draft_lifecycle::ComposerDraftLeaseRegistry::new());
    let renderer_generation = registry
        .begin_renderer_generation()
        .expect("begin renderer generation");
    let lease_id = registry
        .acquire(renderer_generation, scope.clone())
        .expect("acquire scheduled-send lease");
    let command_permit = registry
        .try_command_permit(renderer_generation, lease_id, &scope)
        .expect("admit scheduled-send command");
    let app_pending_permit = command_permit.clone();
    registry
        .release(renderer_generation, lease_id)
        .expect("release activation after command admission");

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(44),
        sequence: 9,
    };
    let (rejected_tx, mut rejected_rx) = mpsc::unbounded_channel();
    let (acceptance_probe_tx, acceptance_probe_rx) = oneshot::channel();
    let forwarded_permit = ForwardedComposerDraftPermit::new_with_acceptance_probe(
        request_id,
        command_permit,
        rejected_tx,
        acceptance_probe_tx,
    );
    let (action_tx, mut action_rx) = mpsc::channel(1);
    action_tx
        .try_send(Vec::new())
        .expect("fill reducer action lane");
    let send = tokio::spawn(async move {
        send_scheduled_acceptance_actions(
            &action_tx,
            vec![AppAction::ScheduledSendCreatedAtRevision {
                item: ScheduledSendItem {
                    scheduled_id: "scheduled-permit".to_owned(),
                    room_id: "!scheduled:example.test".to_owned(),
                    thread_root_event_id: None,
                    body: "synthetic body".to_owned(),
                    document: None,
                    send_at_ms: 1,
                    handle: ScheduledSendHandle::Local,
                    is_dispatching: false,
                },
                draft_revision: 4.into(),
            }],
            forwarded_permit,
        )
        .await;
    });

    acceptance_probe_rx
        .await
        .expect("account schedule reached acceptance projection");
    assert_eq!(
        registry.protected_targets(&account),
        BTreeSet::from([target.clone()]),
        "the AccountActor schedule permit must protect the exact blocked target"
    );
    assert!(
        action_rx
            .recv()
            .await
            .expect("reducer lane marker")
            .is_empty(),
        "the first action only opens the deterministic reducer barrier"
    );
    let acceptance = action_rx.recv().await.expect("scheduled acceptance action");
    assert!(matches!(
        acceptance.as_slice(),
        [AppAction::ScheduledSendCreatedAtRevision { item, .. }]
            if item.scheduled_id == "scheduled-permit"
    ));
    send.await.expect("scheduled acceptance sender");
    assert_eq!(
        registry.protected_targets(&account),
        BTreeSet::from([target.clone()]),
        "the AppActor pending clone must outlive schedule acceptance enqueue"
    );

    let mut changes = registry.subscribe();
    changes.borrow_and_update();
    drop(app_pending_permit);
    changes
        .changed()
        .await
        .expect("matching reducer release notification");
    assert!(
        registry.protected_targets(&account).is_empty(),
        "the scheduled target becomes eligible only after reducer delivery"
    );
    assert!(
        rejected_rx.try_recv().is_err(),
        "successful scheduled acceptance must disarm rejection cleanup"
    );
}

#[tokio::test]
async fn stale_server_delayed_schedule_is_rejected_after_account_replacement() {
    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server
        .mock_room_send()
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "synthetic-delay" })),
        )
        .mount()
        .await;

    let old_account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@old-schedule:localhost".to_owned(),
        device_id: "OLD-SCHEDULE".to_owned(),
    };
    let replacement_account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@replacement-schedule:localhost".to_owned(),
        device_id: "REPLACEMENT-SCHEDULE".to_owned(),
    };
    let old_session = MatrixClientSession::from_client_for_testing(
        server.client_builder().build().await,
        SessionInfo {
            homeserver: old_account.homeserver.clone(),
            user_id: old_account.user_id.clone(),
            device_id: old_account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let replacement_session = MatrixClientSession::from_client_for_testing(
        server.client_builder().build().await,
        SessionInfo {
            homeserver: replacement_account.homeserver.clone(),
            user_id: replacement_account.user_id.clone(),
            device_id: replacement_account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let registry = Arc::new(ComposerDraftLeaseRegistry::new());
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        registry.clone(),
    );

    configure_synthetic_oidc_session(
        &handle,
        old_session,
        RequestId {
            connection_id: RuntimeConnectionId(51),
            sequence: 1,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == old_account.user_id
                    && info.device_id == old_account.device_id
        ) {
            break;
        }
    }

    let target = koushi_state::ComposerTarget::Main {
        room_id: "!scheduled-owner:localhost".to_owned(),
    };
    let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
        account: old_account.clone(),
        target: target.clone(),
    };
    let renderer_generation = registry
        .begin_renderer_generation()
        .expect("begin old-account renderer generation");
    let lease_id = registry
        .acquire(renderer_generation, scope.clone())
        .expect("acquire old-account schedule lease");
    let command_permit = registry
        .try_command_permit(renderer_generation, lease_id, &scope)
        .expect("admit old-account schedule command");
    let app_pending_permit = command_permit.clone();
    registry
        .release(renderer_generation, lease_id)
        .expect("release activation after schedule admission");
    let request_id = RequestId {
        connection_id: RuntimeConnectionId(51),
        sequence: 3,
    };
    let (rejected_tx, mut rejected_rx) = mpsc::unbounded_channel();
    let forwarded_permit =
        ForwardedComposerDraftPermit::new(request_id, command_permit, rejected_tx);

    configure_synthetic_oidc_session(
        &handle,
        replacement_session,
        RequestId {
            connection_id: RuntimeConnectionId(51),
            sequence: 2,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == replacement_account.user_id
                    && info.device_id == replacement_account.device_id
        ) {
            break;
        }
    }
    assert!(
        handle
            .send(AccountMessage::ScheduleServerDelayedSend {
                request_id,
                expected_account: old_account.clone(),
                scheduled_id: "stale-server-schedule".to_owned(),
                room_id: "!scheduled-owner:localhost".to_owned(),
                thread_root_event_id: None,
                document: "synthetic stale scheduled body".into(),
                send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
                draft_revision: 4.into(),
                composer_permit: forwarded_permit,
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );
    let (barrier_tx, barrier_rx) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectSessionRuntime {
                response: barrier_tx,
            })
            .await
    );
    barrier_rx
        .await
        .expect("account actor mailbox barrier after stale schedule");

    let delayed_request_count = server
        .received_requests()
        .await
        .expect("recorded Matrix requests")
        .into_iter()
        .filter(|request| {
            request
                .url
                .query_pairs()
                .any(|(key, _)| key == "org.matrix.msc4140.delay")
        })
        .count();
    assert_eq!(
        delayed_request_count, 0,
        "an old-account schedule must not reach the replacement account SDK"
    );
    let queued_actions = std::iter::from_fn(|| action_rx.try_recv().ok())
        .flatten()
        .collect::<Vec<_>>();
    assert!(
        !queued_actions.iter().any(|action| matches!(
            action,
            AppAction::ScheduledSendCapabilityChanged { .. }
                | AppAction::ScheduledSendCreatedAtRevision { .. }
        )),
        "an old-account schedule must not enqueue an acceptance for the replacement account"
    );
    assert_eq!(
        rejected_rx.try_recv(),
        Ok(request_id),
        "the rejected schedule must settle AppActor's pending permit"
    );
    assert_eq!(
        registry.protected_targets(&old_account),
        BTreeSet::from([target]),
        "the AppActor pending clone remains protected until rejection cleanup"
    );
    drop(app_pending_permit);
    assert!(
        registry.protected_targets(&old_account).is_empty(),
        "the rejected old-account permit must not leak target protection"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[test]
fn scheduled_thread_message_content_preserves_the_thread_relation() {
    let content = build_scheduled_message_content(
        "scheduled thread body".into(),
        Some("$thread-root:example.invalid"),
        koushi_state::ComposerFormattingOptions::default(),
        &koushi_state::ImagePacksState::default(),
        "!scheduled:example.invalid",
    )
    .expect("thread content should build");
    let value = serde_json::to_value(content).expect("content should serialize");

    assert_eq!(value["m.relates_to"]["rel_type"], "m.thread");
    assert_eq!(
        value["m.relates_to"]["event_id"],
        "$thread-root:example.invalid"
    );
}

/// #1348: a scheduled send is admitted under the composer's own formatting
/// options, so `math_mode` off must not produce math-formatted content.
#[test]
fn scheduled_message_content_follows_the_composer_math_mode() {
    use matrix_sdk::ruma::events::room::message::MessageType;

    let math_on = build_scheduled_message_content(
        "Energy $E=mc^2$".into(),
        None,
        koushi_state::ComposerFormattingOptions { math_mode: true },
        &koushi_state::ImagePacksState::default(),
        "!scheduled:example.invalid",
    )
    .expect("math-enabled content should build");
    let MessageType::Text(text) = &math_on.msgtype else {
        panic!("expected text content");
    };
    assert!(
        text.formatted
            .as_ref()
            .is_some_and(|formatted| formatted.body.contains("data-mx-maths")),
        "math mode on must keep the math span: {:?}",
        text.formatted
    );

    let math_off = build_scheduled_message_content(
        "Energy $E=mc^2$".into(),
        None,
        koushi_state::ComposerFormattingOptions { math_mode: false },
        &koushi_state::ImagePacksState::default(),
        "!scheduled:example.invalid",
    )
    .expect("math-disabled content should build");
    let MessageType::Text(text) = &math_off.msgtype else {
        panic!("expected text content");
    };
    assert_eq!(text.body, "Energy $E=mc^2$");
    assert!(
        text.formatted.is_none(),
        "math mode off must not format the formula: {:?}",
        text.formatted
    );
}

/// #2473: a scheduled send with a mention chip must produce the same
/// `formatted_body` and `m.mentions` as the immediate send path for the same
/// composer document.
#[test]
fn scheduled_message_content_matches_immediate_send_for_mention_document() {
    let document = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Hello ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
        koushi_state::ComposerInline::Text {
            text: "!".to_owned(),
        },
    ]);
    let formatting_options = koushi_state::ComposerFormattingOptions::default();
    let immediate = crate::timeline::composer::build_room_message_content_from_composer_document(
        document.clone(),
    )
    .expect("immediate content should build");
    let scheduled = build_scheduled_message_content(
        document,
        None,
        formatting_options,
        &koushi_state::ImagePacksState::default(),
        "!scheduled:example.invalid",
    )
    .expect("scheduled content should build");

    let immediate_json = serde_json::to_value(immediate).expect("immediate content JSON");
    let scheduled_json = serde_json::to_value(scheduled).expect("scheduled content JSON");
    assert_eq!(scheduled_json, immediate_json);
}

/// #1348: the delayed event the homeserver stores must carry the formatting the
/// scheduling command was admitted under, not the builder's default.
#[tokio::test]
async fn server_delayed_schedule_uses_the_command_formatting_options() {
    use matrix_sdk::ruma::room_id;

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server
        .mock_room_send()
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "synthetic-delay" })),
        )
        .mount()
        .await;

    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-math:localhost".to_owned(),
        device_id: "SCHEDULE-MATH".to_owned(),
    };
    let client = server.client_builder().build().await;
    let room = room_id!("!scheduled-math:localhost");
    // The server-delayed path is only admitted for an authoritatively
    // unencrypted room, so the encryption state must be reachable.
    server.mock_room_state_encryption().plain().mount().await;
    server.sync_joined_room(&client, room).await;
    // The SDK caches server versions; make the cache reflect the capabilities
    // the mock advertises so the server-delayed path is reachable.
    client
        .reset_supported_versions()
        .await
        .expect("reset versions cache");
    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let registry = Arc::new(ComposerDraftLeaseRegistry::new());
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        registry.clone(),
    );

    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(61),
            sequence: 1,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == account.user_id && info.device_id == account.device_id
        ) {
            break;
        }
    }

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(61),
        sequence: 2,
    };
    let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
        account: account.clone(),
        target: koushi_state::ComposerTarget::Main {
            room_id: room.to_string(),
        },
    };
    let renderer_generation = registry
        .begin_renderer_generation()
        .expect("begin renderer generation");
    let lease_id = registry
        .acquire(renderer_generation, scope.clone())
        .expect("acquire schedule lease");
    let command_permit = registry
        .try_command_permit(renderer_generation, lease_id, &scope)
        .expect("admit schedule command");
    registry
        .release(renderer_generation, lease_id)
        .expect("release activation after schedule admission");
    let (rejected_tx, _rejected_rx) = mpsc::unbounded_channel();
    let forwarded_permit =
        ForwardedComposerDraftPermit::new(request_id, command_permit, rejected_tx);
    assert!(
        handle
            .send(AccountMessage::ScheduleServerDelayedSend {
                request_id,
                expected_account: account.clone(),
                scheduled_id: "scheduled-math-off".to_owned(),
                room_id: room.to_string(),
                thread_root_event_id: None,
                document: "Energy $E=mc^2$".into(),
                send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
                draft_revision: 1.into(),
                composer_permit: forwarded_permit,
                formatting_options: koushi_state::ComposerFormattingOptions { math_mode: false },
            })
            .await
    );

    // Wait for the accepted server handle before reading the wire: the account
    // actor performs the delayed request asynchronously.
    let created = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the schedule command");
            };
            for action in &actions {
                if let AppAction::ScheduledSendCreatedAtRevision { item, .. } = action {
                    return item.clone();
                }
            }
        }
    })
    .await
    .expect("the schedule command must be answered");
    assert!(
        matches!(created.handle, ScheduledSendHandle::Server { .. }),
        "the unencrypted delayed path must accept the schedule: {:?}",
        created.handle
    );

    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    let delayed = requests
        .iter()
        .find(|request| request.url.path().contains("/send/m.room.message/"))
        .expect("the delayed message request must reach the homeserver");
    let body: serde_json::Value =
        serde_json::from_slice(&delayed.body).expect("delayed request body is JSON");
    assert_eq!(body["body"], "Energy $E=mc^2$");
    assert!(
        body.get("formatted_body").is_none(),
        "math mode off must not store a formatted delayed body: {body}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// #2473: the server-delayed delivery path must send the same `formatted_body`
/// and `m.mentions` as the immediate send path for a mention document, and keep
/// the structured document on the accepted scheduled item.
#[tokio::test]
async fn server_delayed_schedule_preserves_mention_metadata_matching_immediate_send() {
    use matrix_sdk::ruma::room_id;

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server
        .mock_room_send()
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "synthetic-mention-delay" })),
        )
        .mount()
        .await;

    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-mention:localhost".to_owned(),
        device_id: "SCHEDULE-MENTION".to_owned(),
    };
    let client = server.client_builder().build().await;
    let room = room_id!("!scheduled-mention:localhost");
    server.mock_room_state_encryption().plain().mount().await;
    server.sync_joined_room(&client, room).await;
    client
        .reset_supported_versions()
        .await
        .expect("reset versions cache");
    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let registry = Arc::new(ComposerDraftLeaseRegistry::new());
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        registry.clone(),
    );

    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(63),
            sequence: 1,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == account.user_id && info.device_id == account.device_id
        ) {
            break;
        }
    }

    let document = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Ping ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
        koushi_state::ComposerInline::Text {
            text: " and ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::RoomMention {
                display_label: "room".to_owned(),
            },
            display_label: "room".to_owned(),
        },
    ]);
    let expected_immediate = serde_json::to_value(
        crate::timeline::composer::build_room_message_content_from_composer_document(
            document.clone(),
        )
        .expect("immediate content should build"),
    )
    .expect("immediate content JSON");

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(63),
        sequence: 2,
    };
    let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
        account: account.clone(),
        target: koushi_state::ComposerTarget::Main {
            room_id: room.to_string(),
        },
    };
    let renderer_generation = registry
        .begin_renderer_generation()
        .expect("begin renderer generation");
    let lease_id = registry
        .acquire(renderer_generation, scope.clone())
        .expect("acquire schedule lease");
    let command_permit = registry
        .try_command_permit(renderer_generation, lease_id, &scope)
        .expect("admit schedule command");
    registry
        .release(renderer_generation, lease_id)
        .expect("release activation after schedule admission");
    let (rejected_tx, _rejected_rx) = mpsc::unbounded_channel();
    let forwarded_permit =
        ForwardedComposerDraftPermit::new(request_id, command_permit, rejected_tx);
    assert!(
        handle
            .send(AccountMessage::ScheduleServerDelayedSend {
                request_id,
                expected_account: account.clone(),
                scheduled_id: "scheduled-server-mention".to_owned(),
                room_id: room.to_string(),
                thread_root_event_id: None,
                document: document.clone(),
                send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
                draft_revision: 1.into(),
                composer_permit: forwarded_permit,
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );

    let created = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the schedule command");
            };
            for action in &actions {
                if let AppAction::ScheduledSendCreatedAtRevision { item, .. } = action {
                    return item.clone();
                }
            }
        }
    })
    .await
    .expect("the schedule command must be answered");
    assert!(matches!(
        created.handle,
        ScheduledSendHandle::Server { ref delay_id } if delay_id == "synthetic-mention-delay"
    ));
    assert_eq!(created.body, "Ping @Member One and @room");
    assert_eq!(created.document, Some(document));

    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    let delayed = requests
        .iter()
        .find(|request| request.url.path().contains("/send/m.room.message/"))
        .expect("the delayed message request must reach the homeserver");
    let wire_json: serde_json::Value =
        serde_json::from_slice(&delayed.body).expect("delayed request body is JSON");
    assert_eq!(wire_json, expected_immediate);

    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// #2473: the local fallback dispatch path must send the same `formatted_body`
/// and `m.mentions` as the immediate send path for a mention document, while a
/// legacy persisted item without a `document` field still sends with the old
/// plain-text default (no fabricated mentions).
#[tokio::test]
async fn local_fallback_dispatch_preserves_mentions_and_handles_legacy_items() {
    use matrix_sdk::ruma::room_id;

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server
        .mock_room_send()
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "event_id": "$sent-local:localhost" })),
        )
        .mount()
        .await;

    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-local:localhost".to_owned(),
        device_id: "SCHEDULE-LOCAL".to_owned(),
    };
    let client = server.client_builder().build().await;
    let room = room_id!("!scheduled-local:localhost");
    server.mock_room_state_encryption().plain().mount().await;
    server.sync_joined_room(&client, room).await;
    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
    );

    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(64),
            sequence: 1,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == account.user_id && info.device_id == account.device_id
        ) {
            break;
        }
    }

    let document = koushi_state::ComposerDocument::new(vec![
        koushi_state::ComposerInline::Text {
            text: "Local ping ".to_owned(),
        },
        koushi_state::ComposerInline::Mention {
            target: koushi_state::MentionTarget::User {
                user_id: "@member1:example.invalid".to_owned(),
                display_label: "Member One".to_owned(),
            },
            display_label: "Member One".to_owned(),
        },
    ]);
    let expected_immediate = serde_json::to_value(
        crate::timeline::composer::build_room_message_content_from_composer_document(
            document.clone(),
        )
        .expect("immediate content should build"),
    )
    .expect("immediate content JSON");

    assert!(
        handle
            .send(AccountMessage::DispatchLocalScheduledSend {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(64),
                    sequence: 2,
                },
                origin_session_key: account.clone(),
                scheduled_id: "scheduled-local-mention".to_owned(),
                room_id: room.to_string(),
                thread_root_event_id: None,
                document,
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before dispatching local mention");
            };
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::ScheduledSendDispatched { scheduled_id }
                        if scheduled_id == "scheduled-local-mention"
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("local mention dispatch must complete");

    let legacy_item: ScheduledSendItem = serde_json::from_value(serde_json::json!({
        "scheduled_id": "scheduled-local-legacy",
        "room_id": room.to_string(),
        "body": "Hello @member1:example.invalid",
        "send_at_ms": 1_900_000_000_000_u64,
        "handle": { "kind": "local" }
    }))
    .expect("legacy scheduled item without document must deserialize");
    assert!(legacy_item.document.is_none());

    assert!(
        handle
            .send(AccountMessage::DispatchLocalScheduledSend {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(64),
                    sequence: 3,
                },
                origin_session_key: account.clone(),
                scheduled_id: legacy_item.scheduled_id.clone(),
                room_id: legacy_item.room_id.clone(),
                thread_root_event_id: legacy_item.thread_root_event_id.clone(),
                document: legacy_item.composer_document(),
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before dispatching legacy local item");
            };
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::ScheduledSendDispatched { scheduled_id }
                        if scheduled_id == "scheduled-local-legacy"
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("legacy local dispatch must complete");

    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    let sent_bodies: Vec<serde_json::Value> = requests
        .iter()
        .filter(|request| request.url.path().contains("/send/m.room.message/"))
        .map(|request| serde_json::from_slice(&request.body).expect("send request body is JSON"))
        .collect();
    assert_eq!(sent_bodies.len(), 2, "both local sends must reach the mock");
    assert_eq!(sent_bodies[0], expected_immediate);
    assert_eq!(
        sent_bodies[1],
        serde_json::json!({
            "msgtype": "m.text",
            "body": "Hello @member1:example.invalid"
        })
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

#[tokio::test]
async fn server_item_check_defers_while_scheduled_and_retires_once_sent() {
    use wiremock::matchers::{method, path};

    const LISTING: &str = "/_matrix/client/unstable/org.matrix.msc4140/delayed_events";
    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-check:localhost".to_owned(),
        device_id: "SCHEDULE-CHECK".to_owned(),
    };
    let session = MatrixClientSession::from_client_for_testing(
        server.client_builder().build().await,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
    );
    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(62),
            sequence: 1,
        },
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actions =
                recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
            if matches!(actions.as_slice(), [AppAction::LoginSucceeded { .. }]) {
                break;
            }
        }
    })
    .await
    .expect("the synthetic session must log in");

    let check = |delay_id: &str| AccountMessage::CheckServerScheduledSend {
        origin_session_key: account.clone(),
        scheduled_id: "scheduled-check".to_owned(),
        room_id: "!scheduled-check:localhost".to_owned(),
        thread_root_event_id: None,
        delay_id: delay_id.to_owned(),
    };
    // The homeserver still holds the delayed event: check again later.
    let pending = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delayed_events": [{
                "delay_id": "delay-check",
                "room_id": "!scheduled-check:localhost",
                "type": "m.room.message",
                "content": { "msgtype": "m.text", "body": "synthetic" },
                "delay": 60000,
                "running_since": 1_900_000_000_000_u64
            }]
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check("delay-check")).await);
    let deferred = next_server_check_result(&mut action_rx)
        .await
        .expect("the pending check must be answered");
    assert!(
        matches!(
            &deferred,
            AppAction::ScheduledSendServerCheckDeferred { scheduled_id, delay_id, recheck_at_ms }
                if scheduled_id == "scheduled-check"
                    && delay_id == "delay-check"
                    && *recheck_at_ms > crate::time::current_epoch_ms()
        ),
        "a still-scheduled delayed event must defer: {deferred:?}"
    );
    drop(pending);

    // Cancelled from another device: the server keeps a finalised entry with no
    // event id and no error. Read as scheduled, the item would defer every 10 s
    // for as long as the app runs (#1975 review).
    let cancelled = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delayed_events": [{
                "delay_id": "delay-check",
                "room_id": "!scheduled-check:localhost",
                "type": "m.room.message",
                "content": { "msgtype": "m.text", "body": "synthetic" },
                "delay": 60000,
                "running_since": 1_900_000_000_000_u64,
                "finalised_ts": 1_900_000_060_000_u64
            }]
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check("delay-check")).await);
    let cancelled_result = next_server_check_result(&mut action_rx)
        .await
        .expect("the cancelled check must be answered");
    assert!(
        matches!(
            &cancelled_result,
            AppAction::ScheduledSendServerCancelledElsewhere { scheduled_id, delay_id }
                if scheduled_id == "scheduled-check" && delay_id == "delay-check"
        ),
        "a delayed event cancelled elsewhere must retire as a cancellation: {cancelled_result:?}"
    );
    drop(cancelled);

    // Absent from the listing is not proof of a send on its own: keep it
    // pending while the timeline does not show the matching delay_id.
    let absent = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "delayed_events": [] })),
        )
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check("delay-check")).await);
    let absent_result = next_server_check_result(&mut action_rx)
        .await
        .expect("the absent check must be answered");
    assert!(
        matches!(
            absent_result,
            AppAction::ScheduledSendServerCheckDeferred { .. }
        ),
        "a delayed event missing from the listing without timeline proof must not retire: {absent_result:?}"
    );
    // Once the room timeline displays the self-authored event tagged with
    // unsigned.org.matrix.msc4140.delay_id (Tuwunel 2.0.0 prunes finalised
    // entries from GET /delayed_events immediately), the pruned entry retires
    // as delivered.
    assert!(
        handle
            .send(
                AccountMessage::ConfigureTimelineShownDelayedEventsForTesting {
                    delay_ids: std::collections::HashSet::from(["delay-check".to_owned()]),
                }
            )
            .await
    );
    assert!(handle.send(check("delay-check")).await);
    let absent_visible_result = next_server_check_result(&mut action_rx)
        .await
        .expect("the pruned-but-visible check must be answered");
    assert!(
        matches!(
            &absent_visible_result,
            AppAction::ScheduledSendServerDelivered { scheduled_id, delay_id }
                if scheduled_id == "scheduled-check" && delay_id == "delay-check"
        ),
        "a pruned delayed event confirmed in the timeline must retire as delivered: {absent_visible_result:?}"
    );
    assert!(
        handle
            .send(
                AccountMessage::ConfigureTimelineShownDelayedEventsForTesting {
                    delay_ids: std::collections::HashSet::new(),
                }
            )
            .await
    );
    drop(absent);

    // Finalised with an error: not sent, so it must not retire.
    let errored = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delayed_events": [{
                "delay_id": "delay-check",
                "room_id": "!scheduled-check:localhost",
                "type": "m.room.message",
                "content": { "msgtype": "m.text", "body": "synthetic" },
                "delay": 60000,
                "running_since": 1_900_000_000_000_u64,
                "finalised_ts": 1_900_000_060_000_u64,
                "error": { "errcode": "M_FORBIDDEN", "error": "synthetic" }
            }]
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check("delay-check")).await);
    let errored_result = next_server_check_result(&mut action_rx)
        .await
        .expect("the errored check must be answered");
    assert!(
        matches!(
            errored_result,
            AppAction::ScheduledSendServerCheckDeferred { .. }
        ),
        "a delayed event finalised with an error must not retire: {errored_result:?}"
    );
    drop(errored);

    // The homeserver sent it: the listing holds a finalised entry with the event id.
    let _sent = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delayed_events": [{
                "delay_id": "delay-check",
                "room_id": "!scheduled-check:localhost",
                "type": "m.room.message",
                "content": { "msgtype": "m.text", "body": "synthetic" },
                "delay": 60000,
                "running_since": 1_900_000_000_000_u64,
                "finalised_ts": 1_900_000_060_000_u64,
                "event_id": "$sent:localhost"
            }]
        })))
        .mount_as_scoped(server.server())
        .await;
    // The listing says sent, but the event is not in the room timeline yet.
    assert!(handle.send(check("delay-check")).await);
    let invisible = next_server_check_result(&mut action_rx)
        .await
        .expect("the not-yet-visible check must be answered");
    assert!(
        matches!(
            invisible,
            AppAction::ScheduledSendServerCheckDeferred { .. }
        ),
        "a sent listing whose event is absent from the timeline must defer: {invisible:?}"
    );
    // Now the room timeline projection shows the event id.
    assert!(
        handle
            .send(AccountMessage::ConfigureTimelineShownEventsForTesting {
                event_ids: std::collections::HashSet::from(["$sent:localhost".to_owned()]),
            })
            .await
    );
    assert!(handle.send(check("delay-check")).await);
    let delivered = next_server_check_result(&mut action_rx)
        .await
        .expect("the delivered check must be answered");
    assert!(
        matches!(
            &delivered,
            AppAction::ScheduledSendServerDelivered { scheduled_id, delay_id }
                if scheduled_id == "scheduled-check" && delay_id == "delay-check"
        ),
        "a successfully finalised delayed event must retire: {delivered:?}"
    );

    // A check for another session never retires anything.
    let other_session = AccountMessage::CheckServerScheduledSend {
        origin_session_key: SessionKeyId {
            device_id: "OTHER-DEVICE".to_owned(),
            ..account.clone()
        },
        scheduled_id: "scheduled-check".to_owned(),
        room_id: "!scheduled-check:localhost".to_owned(),
        thread_root_event_id: None,
        delay_id: "delay-check".to_owned(),
    };
    assert!(handle.send(other_session).await);
    let foreign = next_server_check_result(&mut action_rx)
        .await
        .expect("the foreign-session check must be answered");
    assert!(
        matches!(foreign, AppAction::ScheduledSendServerCheckDeferred { .. }),
        "a check from a replaced session must not retire the item: {foreign:?}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// Tuwunel 2.0.0 drops finalised records from the bulk listing and retains them
/// only on `GET /_matrix/client/unstable/org.matrix.msc4140/delayed_events/{delay_id}`
/// with a nested `finalised` object. Core must fall back to the per-delay lookup
/// when the bulk listing is empty, while keeping the timeline-visibility gate and
/// deferring on 404 or error.
#[tokio::test]
async fn server_item_check_falls_back_to_per_delay_endpoint_when_absent_from_bulk_listing() {
    use wiremock::matchers::{method, path};

    const LISTING: &str = "/_matrix/client/unstable/org.matrix.msc4140/delayed_events";
    const SINGLE: &str = "/_matrix/client/unstable/org.matrix.msc4140/delayed_events/delay-tuwunel";

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-tuwunel:localhost".to_owned(),
        device_id: "SCHEDULE-TUWUNEL".to_owned(),
    };
    let session = MatrixClientSession::from_client_for_testing(
        server.client_builder().build().await,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
    );
    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(63),
            sequence: 1,
        },
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actions =
                recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
            if matches!(actions.as_slice(), [AppAction::LoginSucceeded { .. }]) {
                break;
            }
        }
    })
    .await
    .expect("the synthetic session must log in");

    // Bulk listing is always empty (simulating Tuwunel 2.0.0 after finalisation).
    let _empty_bulk = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({ "delayed_events": [] })),
        )
        .mount_as_scoped(server.server())
        .await;

    let check = || AccountMessage::CheckServerScheduledSend {
        origin_session_key: account.clone(),
        scheduled_id: "scheduled-tuwunel".to_owned(),
        room_id: "!scheduled-tuwunel:localhost".to_owned(),
        thread_root_event_id: None,
        delay_id: "delay-tuwunel".to_owned(),
    };

    // 1. Per-delay 404 still defers.
    let not_found = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "errcode": "M_NOT_FOUND",
            "error": "No delayed event with this ID."
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let result = next_server_check_result(&mut action_rx)
        .await
        .expect("404 per-delay check must be answered");
    assert!(
        matches!(result, AppAction::ScheduledSendServerCheckDeferred { .. }),
        "404 on per-delay lookup must defer: {result:?}"
    );
    drop(not_found);

    // 2. Per-delay finalised with error defers.
    let errored = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delay_id": "delay-tuwunel",
            "room_id": "!scheduled-tuwunel:localhost",
            "type": "m.room.message",
            "delay_ms": 500,
            "delayed_since_ts": 1_900_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "synthetic" },
            "finalised": {
                "finalised_ts": 1_900_000_000_500_u64,
                "error": { "errcode": "M_FORBIDDEN", "error": "synthetic" }
            }
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let result = next_server_check_result(&mut action_rx)
        .await
        .expect("errored per-delay check must be answered");
    assert!(
        matches!(result, AppAction::ScheduledSendServerCheckDeferred { .. }),
        "errored per-delay lookup must defer: {result:?}"
    );
    drop(errored);

    // 3. Per-delay cancelled elsewhere retires as CancelledElsewhere.
    let cancelled = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delay_id": "delay-tuwunel",
            "room_id": "!scheduled-tuwunel:localhost",
            "type": "m.room.message",
            "delay_ms": 60000,
            "delayed_since_ts": 1_900_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "synthetic" },
            "finalised": {
                "finalised_ts": 1_900_000_000_500_u64
            }
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let result = next_server_check_result(&mut action_rx)
        .await
        .expect("cancelled per-delay check must be answered");
    assert!(
        matches!(
            &result,
            AppAction::ScheduledSendServerCancelledElsewhere { scheduled_id, delay_id }
                if scheduled_id == "scheduled-tuwunel" && delay_id == "delay-tuwunel"
        ),
        "cancelled per-delay lookup must retire as cancellation: {result:?}"
    );
    drop(cancelled);

    // 4. Per-delay finalised as sent defers until timeline shows event_id, then delivers.
    let _sent = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delay_id": "delay-tuwunel",
            "room_id": "!scheduled-tuwunel:localhost",
            "type": "m.room.message",
            "delay_ms": 500,
            "delayed_since_ts": 1_900_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "synthetic" },
            "finalised": {
                "finalised_ts": 1_900_000_000_500_u64,
                "event_id": "$sent-tuwunel:localhost"
            }
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let invisible = next_server_check_result(&mut action_rx)
        .await
        .expect("invisible per-delay check must be answered");
    assert!(
        matches!(
            invisible,
            AppAction::ScheduledSendServerCheckDeferred { .. }
        ),
        "sent per-delay lookup must defer until event is in timeline: {invisible:?}"
    );

    assert!(
        handle
            .send(AccountMessage::ConfigureTimelineShownEventsForTesting {
                event_ids: std::collections::HashSet::from(["$sent-tuwunel:localhost".to_owned()]),
            })
            .await
    );
    assert!(handle.send(check()).await);
    let delivered = next_server_check_result(&mut action_rx)
        .await
        .expect("visible per-delay check must be answered");
    assert!(
        matches!(
            &delivered,
            AppAction::ScheduledSendServerDelivered { scheduled_id, delay_id }
                if scheduled_id == "scheduled-tuwunel" && delay_id == "delay-tuwunel"
        ),
        "sent per-delay lookup with visible timeline event must retire: {delivered:?}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// If the bulk delayed-event listing fails (e.g. HTTP 500), Core must still
/// fall back to the per-delay lookup so an already-finalised delayed item is
/// not left unretired until the bulk endpoint recovers.
#[tokio::test]
async fn server_item_check_falls_back_to_per_delay_endpoint_when_bulk_listing_fails() {
    use wiremock::matchers::{method, path};

    const LISTING: &str = "/_matrix/client/unstable/org.matrix.msc4140/delayed_events";
    const SINGLE: &str =
        "/_matrix/client/unstable/org.matrix.msc4140/delayed_events/delay-bulk-fail";

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-bulk-fail:localhost".to_owned(),
        device_id: "SCHEDULE-BULK-FAIL".to_owned(),
    };
    let session = MatrixClientSession::from_client_for_testing(
        server.client_builder().build().await,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
    );
    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(64),
            sequence: 1,
        },
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actions =
                recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
            if matches!(actions.as_slice(), [AppAction::LoginSucceeded { .. }]) {
                break;
            }
        }
    })
    .await
    .expect("the synthetic session must log in");

    // Bulk listing returns an error on every check.
    let _failing_bulk = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!({
            "errcode": "M_UNKNOWN",
            "error": "bulk delayed-event listing failed"
        })))
        .mount_as_scoped(server.server())
        .await;

    let check = || AccountMessage::CheckServerScheduledSend {
        origin_session_key: account.clone(),
        scheduled_id: "scheduled-bulk-fail".to_owned(),
        room_id: "!scheduled-bulk-fail:localhost".to_owned(),
        thread_root_event_id: None,
        delay_id: "delay-bulk-fail".to_owned(),
    };

    // 1. Both bulk and per-delay fail -> still defers.
    let not_found = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(404).set_body_json(serde_json::json!({
            "errcode": "M_NOT_FOUND",
            "error": "No delayed event with this ID."
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let result = next_server_check_result(&mut action_rx)
        .await
        .expect("404 fallback check must be answered");
    assert!(
        matches!(result, AppAction::ScheduledSendServerCheckDeferred { .. }),
        "bulk failure plus 404 per-delay lookup must defer: {result:?}"
    );
    drop(not_found);

    // 2. Per-delay cancelled elsewhere retires despite bulk failure.
    let cancelled = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delay_id": "delay-bulk-fail",
            "room_id": "!scheduled-bulk-fail:localhost",
            "type": "m.room.message",
            "delay_ms": 60000,
            "delayed_since_ts": 1_900_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "synthetic" },
            "finalised": {
                "finalised_ts": 1_900_000_000_500_u64
            }
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let result = next_server_check_result(&mut action_rx)
        .await
        .expect("cancelled fallback check must be answered");
    assert!(
        matches!(
            &result,
            AppAction::ScheduledSendServerCancelledElsewhere { scheduled_id, delay_id }
                if scheduled_id == "scheduled-bulk-fail" && delay_id == "delay-bulk-fail"
        ),
        "per-delay cancellation must retire even when bulk listing fails: {result:?}"
    );
    drop(cancelled);

    // 3. Per-delay finalised as sent retires once timeline shows event_id despite bulk failure.
    let _sent = wiremock::Mock::given(method("GET"))
        .and(path(SINGLE))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "delay_id": "delay-bulk-fail",
            "room_id": "!scheduled-bulk-fail:localhost",
            "type": "m.room.message",
            "delay_ms": 500,
            "delayed_since_ts": 1_900_000_000_000_u64,
            "content": { "msgtype": "m.text", "body": "synthetic" },
            "finalised": {
                "finalised_ts": 1_900_000_000_500_u64,
                "event_id": "$sent-bulk-fail:localhost"
            }
        })))
        .mount_as_scoped(server.server())
        .await;
    assert!(handle.send(check()).await);
    let invisible = next_server_check_result(&mut action_rx)
        .await
        .expect("invisible fallback check must be answered");
    assert!(
        matches!(
            invisible,
            AppAction::ScheduledSendServerCheckDeferred { .. }
        ),
        "sent fallback must still wait for timeline visibility: {invisible:?}"
    );

    assert!(
        handle
            .send(AccountMessage::ConfigureTimelineShownEventsForTesting {
                event_ids: std::collections::HashSet::from(
                    ["$sent-bulk-fail:localhost".to_owned()]
                ),
            })
            .await
    );
    assert!(handle.send(check()).await);
    let delivered = next_server_check_result(&mut action_rx)
        .await
        .expect("visible fallback check must be answered");
    assert!(
        matches!(
            &delivered,
            AppAction::ScheduledSendServerDelivered { scheduled_id, delay_id }
                if scheduled_id == "scheduled-bulk-fail" && delay_id == "delay-bulk-fail"
        ),
        "sent fallback with visible timeline event must retire even when bulk listing fails: {delivered:?}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

async fn next_server_check_result(
    action_rx: &mut mpsc::Receiver<Vec<AppAction>>,
) -> Result<AppAction, tokio::time::error::Elapsed> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the check");
            };
            for action in actions {
                if matches!(
                    action,
                    AppAction::ScheduledSendServerCheckDeferred { .. }
                        | AppAction::ScheduledSendServerDelivered { .. }
                        | AppAction::ScheduledSendServerCancelledElsewhere { .. }
                ) {
                    return action;
                }
            }
        }
    })
    .await
}

/// #2487: cancel/reschedule carry the originating account key; a command
/// belonging to a replaced session must fail without reaching the homeserver.
#[tokio::test]
async fn account_scoped_server_cancel_and_reschedule_reject_a_replaced_session() {
    use wiremock::matchers::path_regex;

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server.mock_room_state_encryption().plain().mount().await;
    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-fence:localhost".to_owned(),
        device_id: "SCHEDULE-FENCE".to_owned(),
    };
    let client = server.client_builder().build().await;
    let room_id =
        matrix_sdk::ruma::RoomId::parse("!scheduled-fence:localhost").expect("synthetic room id");
    server.sync_joined_room(&client, &room_id).await;
    client
        .reset_supported_versions()
        .await
        .expect("reset versions cache");
    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, mut event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
    );
    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(70),
            sequence: 1,
        },
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actions =
                recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
            if matches!(actions.as_slice(), [AppAction::LoginSucceeded { .. }]) {
                break;
            }
        }
    })
    .await
    .expect("the synthetic session must log in");

    let _update_mock = wiremock::Mock::given(path_regex("/delayed_events/delay-old"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount_as_scoped(server.server())
        .await;
    let _send_mock = wiremock::Mock::given(path_regex("/send/m.room.message/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "delay-new" })),
        )
        .mount_as_scoped(server.server())
        .await;

    let wrong_session = SessionKeyId {
        device_id: "OTHER-DEVICE".to_owned(),
        ..account.clone()
    };
    let cancel_request = RequestId {
        connection_id: RuntimeConnectionId(70),
        sequence: 2,
    };
    let reschedule_request = RequestId {
        connection_id: RuntimeConnectionId(70),
        sequence: 3,
    };
    assert!(
        handle
            .send(AccountMessage::CancelServerDelayedSend {
                request_id: cancel_request,
                origin_session_key: wrong_session.clone(),
                scheduled_id: "scheduled-fence".to_owned(),
                delay_id: "delay-old".to_owned(),
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::RescheduleServerDelayedSend {
                request_id: reschedule_request,
                origin_session_key: wrong_session,
                scheduled_id: "scheduled-fence".to_owned(),
                room_id: room_id.to_string(),
                thread_root_event_id: None,
                document: "synthetic replacement".into(),
                delay_id: "delay-old".to_owned(),
                send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );
    let (barrier_tx, barrier_rx) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectSessionRuntime {
                response: barrier_tx,
            })
            .await
    );
    barrier_rx.await.expect("account actor mailbox barrier");

    let new_requests = server
        .received_requests()
        .await
        .expect("recorded Matrix requests")
        .into_iter()
        .filter(|request| {
            let path = request.url.path();
            path.contains("/delayed_events/") || path.contains("/send/m.room.message/")
        })
        .collect::<Vec<_>>();
    assert!(
        new_requests.is_empty(),
        "a command for a replaced session must not issue delayed-event HTTP: {new_requests:?}"
    );

    let cancel_failure = next_operation_failure(&mut event_rx, cancel_request).await;
    assert!(
        matches!(cancel_failure, CoreFailure::SessionRequired),
        "a stale-session cancel must fail as SessionRequired: {cancel_failure:?}"
    );
    let reschedule_failure = next_operation_failure(&mut event_rx, reschedule_request).await;
    assert!(
        matches!(reschedule_failure, CoreFailure::SessionRequired),
        "a stale-session reschedule must fail as SessionRequired: {reschedule_failure:?}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// #2524: spawn a logged-in actor with a caller-owned snapshot receiver so a
/// test can drive the async projection by reducing the actor's emitted actions.
async fn spawn_logged_in_server_send_actor(
    user_id: &str,
    device_id: &str,
    connection: u64,
    mut state: koushi_state::AppState,
    registry: Arc<ComposerDraftLeaseRegistry>,
) -> (
    MatrixMockServer,
    SessionKeyId,
    tokio::sync::watch::Sender<koushi_protocol::state_update::VersionedAppStateSnapshot>,
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    tokio::sync::broadcast::Receiver<CoreEvent>,
    (tempfile::TempDir, tempfile::TempDir),
) {
    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server.mock_room_state_encryption().plain().mount().await;
    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: user_id.to_owned(),
        device_id: device_id.to_owned(),
    };
    let client = server.client_builder().build().await;
    let room_id = matrix_sdk::ruma::RoomId::parse("!room:localhost").expect("synthetic room id");
    server.sync_joined_room(&client, &room_id).await;
    client
        .reset_supported_versions()
        .await
        .expect("reset versions cache");
    let session_info = SessionInfo {
        homeserver: account.homeserver.clone(),
        user_id: account.user_id.clone(),
        device_id: account.device_id.clone(),
        authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
    };
    state.session = koushi_state::SessionState::Ready(session_info.clone());
    let session = MatrixClientSession::from_client_for_testing(client, session_info);
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (snapshot_tx, snapshot_rx) =
        tokio::sync::watch::channel(koushi_protocol::state_update::VersionedAppStateSnapshot {
            generation: 1,
            state,
        });
    let (action_tx, mut action_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = tokio::sync::broadcast::channel(32);
    let handle = super::AccountActor::spawn_with_diagnostics_and_native_artifacts(
        crate::store::StoreActor::with_backend(
            koushi_store::CredentialStoreBackend::FileDir(koushi_store::FileCredentialStore::new(
                credential_dir.path(),
            )),
            data_dir.path(),
        ),
        action_tx,
        event_tx,
        crate::link_preview::LinkPreviewContext::default(),
        registry,
        true,
        crate::SlidingSyncDiagnostics::default(),
        Arc::new(crate::native_artifact::RejectingNativeArtifactPort),
        crate::account_work::AccountWorkScheduler::default(),
        snapshot_rx,
    );
    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(connection),
            sequence: 1,
        },
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actions =
                recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
            if matches!(actions.as_slice(), [AppAction::LoginSucceeded { .. }]) {
                break;
            }
        }
    })
    .await
    .expect("the synthetic session must log in");
    (
        server,
        account,
        snapshot_tx,
        handle,
        action_rx,
        event_rx,
        (credential_dir, data_dir),
    )
}

/// #2524: apply an actor-emitted action to the snapshot the way AppActor's
/// async projection would, so tests exercise the real reducer instead of
/// hand-editing scheduled-send state.
fn project_action(
    snapshot_tx: &tokio::sync::watch::Sender<
        koushi_protocol::state_update::VersionedAppStateSnapshot,
    >,
    action: AppAction,
) {
    snapshot_tx.send_modify(|snapshot| {
        snapshot.generation = snapshot.generation.wrapping_add(1);
        let _ = koushi_state::reduce(&mut snapshot.state, action);
    });
}

/// #2524: only the current handle can issue a server cancel, even if a
/// duplicate reaches the mailbox before AppActor projects the result. Every
/// cancel path resolves: duplicate, stale and absent handles fail explicitly.
#[tokio::test]
async fn server_cancel_validates_the_current_delay_id() {
    use wiremock::matchers::path_regex;

    let item = ScheduledSendItem {
        scheduled_id: "scheduled-cancel-id".into(),
        room_id: "!room:localhost".into(),
        thread_root_event_id: None,
        body: "rescheduled message".into(),
        document: None,
        send_at_ms: 1234,
        handle: ScheduledSendHandle::Server {
            delay_id: "delay-target".into(),
        },
        is_dispatching: false,
    };
    let mut state = koushi_state::AppState::default();
    state.scheduled_sends.insert(item.clone());
    let (server, account, snapshot_tx, handle, mut action_rx, mut event_rx, _dirs) =
        spawn_logged_in_server_send_actor(
            "@schedule-cancel-id:localhost",
            "SCHEDULE-CANCEL-ID",
            71,
            state,
            Arc::new(ComposerDraftLeaseRegistry::new()),
        )
        .await;

    let _update_mock = wiremock::Mock::given(path_regex("/delayed_events/delay-target$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount_as_scoped(server.server())
        .await;
    let _stale_mock = wiremock::Mock::given(path_regex("/delayed_events/delay-stale$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(0)
        .mount_as_scoped(server.server())
        .await;
    let cancel = |sequence, delay_id: &str| AccountMessage::CancelServerDelayedSend {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence,
        },
        origin_session_key: account.clone(),
        scheduled_id: item.scheduled_id.clone(),
        delay_id: delay_id.into(),
    };
    let reschedule = |sequence, delay_id: &str| AccountMessage::RescheduleServerDelayedSend {
        request_id: RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence,
        },
        origin_session_key: account.clone(),
        scheduled_id: item.scheduled_id.clone(),
        room_id: item.room_id.clone(),
        thread_root_event_id: None,
        document: "replacement message".into(),
        delay_id: delay_id.into(),
        send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
        formatting_options: koushi_state::ComposerFormattingOptions::default(),
    };
    assert!(handle.send(cancel(2, "delay-stale")).await);
    let failure = next_operation_failure(
        &mut event_rx,
        RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence: 2,
        },
    )
    .await;
    assert_eq!(
        failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        }
    );
    assert_eq!(
        snapshot_tx
            .borrow()
            .state
            .scheduled_sends
            .items
            .get(&item.scheduled_id),
        Some(&item)
    );
    assert!(handle.send(cancel(3, "delay-target")).await);
    assert!(handle.send(cancel(4, "delay-target")).await);
    let action = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the cancel");
            };
            for action in actions {
                if matches!(action, AppAction::ScheduledSendCancelled { .. }) {
                    return action;
                }
            }
        }
    })
    .await
    .expect("the cancel must be answered");
    assert!(
        matches!(
            &action,
            AppAction::ScheduledSendCancelled { scheduled_id, delay_id: Some(delay_id) }
                if scheduled_id == "scheduled-cancel-id" && delay_id == "delay-target"
        ),
        "a server cancel must report the delay_id it targeted: {action:?}"
    );
    let duplicate_failure = next_operation_failure(
        &mut event_rx,
        RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence: 4,
        },
    )
    .await;
    assert_eq!(
        duplicate_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "a duplicate cancel before projection must resolve with InvalidSendState"
    );
    assert!(handle.send(reschedule(5, "delay-target")).await);
    let duplicate_reschedule_failure = next_operation_failure(
        &mut event_rx,
        RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence: 5,
        },
    )
    .await;
    assert_eq!(
        duplicate_reschedule_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "the reschedule path must reject the same duplicate handle as the cancel path"
    );
    project_action(&snapshot_tx, action);
    assert!(
        !snapshot_tx
            .borrow()
            .state
            .scheduled_sends
            .items
            .contains_key(&item.scheduled_id),
        "the reducer projection removes the cancelled item"
    );
    assert!(handle.send(cancel(6, "delay-target")).await);
    let absent_failure = next_operation_failure(
        &mut event_rx,
        RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence: 6,
        },
    )
    .await;
    assert_eq!(
        absent_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "a cancel for a handle absent from the projection must resolve explicitly"
    );
    assert!(handle.send(reschedule(7, "delay-target")).await);
    let absent_reschedule_failure = next_operation_failure(
        &mut event_rx,
        RequestId {
            connection_id: RuntimeConnectionId(71),
            sequence: 7,
        },
    )
    .await;
    assert_eq!(
        absent_reschedule_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "a reschedule for a handle absent from the projection must agree with cancel"
    );
    shutdown_and_ack(&handle).await;
    while let Ok(actions) = action_rx.try_recv() {
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, AppAction::ScheduledSendCancelled { .. }))
        );
    }
}

/// #2524: a cancel that races a just-created server handle before the
/// projection sees the item resolves with InvalidSendState and does not issue
/// a delayed-event HTTP request.
#[tokio::test]
async fn server_cancel_before_projection_resolves_without_http_send() {
    use wiremock::matchers::path_regex;

    let registry = Arc::new(ComposerDraftLeaseRegistry::new());
    let (server, account, snapshot_tx, handle, mut action_rx, mut event_rx, _dirs) =
        spawn_logged_in_server_send_actor(
            "@schedule-race:localhost",
            "SCHEDULE-RACE",
            77,
            koushi_state::AppState::default(),
            registry.clone(),
        )
        .await;

    let _send_mock = wiremock::Mock::given(path_regex("/send/m.room.message/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "delay-race" })),
        )
        .expect(1)
        .mount_as_scoped(server.server())
        .await;
    let _cancel_mock = wiremock::Mock::given(path_regex("/delayed_events/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(0)
        .mount_as_scoped(server.server())
        .await;

    let schedule_request = RequestId {
        connection_id: RuntimeConnectionId(77),
        sequence: 2,
    };
    let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
        account: account.clone(),
        target: koushi_state::ComposerTarget::Main {
            room_id: "!room:localhost".to_owned(),
        },
    };
    let renderer_generation = registry
        .begin_renderer_generation()
        .expect("begin renderer generation");
    let lease_id = registry
        .acquire(renderer_generation, scope.clone())
        .expect("acquire schedule lease");
    let command_permit = registry
        .try_command_permit(renderer_generation, lease_id, &scope)
        .expect("admit schedule command");
    registry
        .release(renderer_generation, lease_id)
        .expect("release activation after schedule admission");
    let (rejected_tx, _rejected_rx) = mpsc::unbounded_channel();
    let forwarded_permit =
        ForwardedComposerDraftPermit::new(schedule_request, command_permit, rejected_tx);
    assert!(
        handle
            .send(AccountMessage::ScheduleServerDelayedSend {
                request_id: schedule_request,
                expected_account: account.clone(),
                scheduled_id: "scheduled-race".to_owned(),
                room_id: "!room:localhost".to_owned(),
                thread_root_event_id: None,
                document: "racing scheduled message".into(),
                send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
                draft_revision: 1.into(),
                composer_permit: forwarded_permit,
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );

    let created = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the schedule");
            };
            for action in actions {
                if let AppAction::ScheduledSendCreatedAtRevision { item, .. } = action {
                    return item;
                }
            }
        }
    })
    .await
    .expect("the schedule must be answered");
    let ScheduledSendHandle::Server { delay_id } = created.handle else {
        panic!("the plaintext room must produce a server handle");
    };
    assert!(
        !snapshot_tx
            .borrow()
            .state
            .scheduled_sends
            .items
            .contains_key(&created.scheduled_id),
        "the test must cancel before the projection sees the created item"
    );

    let cancel_request = RequestId {
        connection_id: RuntimeConnectionId(77),
        sequence: 3,
    };
    assert!(
        handle
            .send(AccountMessage::CancelServerDelayedSend {
                request_id: cancel_request,
                origin_session_key: account,
                scheduled_id: created.scheduled_id.clone(),
                delay_id,
            })
            .await
    );
    let failure = next_operation_failure(&mut event_rx, cancel_request).await;
    assert_eq!(
        failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "a cancel before the projection sees the item must resolve explicitly"
    );
    let delayed_requests = server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|request| request.url.path().contains("/delayed_events/"))
        .collect::<Vec<_>>();
    assert!(
        delayed_requests.is_empty(),
        "a rejected pre-projection cancel must not issue delayed-event HTTP: {delayed_requests:?}"
    );
    shutdown_and_ack(&handle).await;
}

/// #2524: once the projection removes a cancelled item, validation prunes the
/// Cancelled-state retired entry. A later item reusing the same id and handle
/// is then accepted instead of being rejected as a duplicate cancel.
#[tokio::test]
async fn server_cancel_pruning_drops_cancelled_retired_entry() {
    use wiremock::matchers::path_regex;

    let item = ScheduledSendItem {
        scheduled_id: "scheduled-cancel-prune".into(),
        room_id: "!room:localhost".into(),
        thread_root_event_id: None,
        body: "cancelled message".into(),
        document: None,
        send_at_ms: 1234,
        handle: ScheduledSendHandle::Server {
            delay_id: "delay-pruned".into(),
        },
        is_dispatching: false,
    };
    let room: koushi_state::RoomSummary = serde_json::from_value(serde_json::json!({
        "room_id": "!room:localhost",
        "display_name": "Room",
        "display_label": "Room",
        "is_dm": false,
        "unread_count": 0,
        "notification_count": 0,
        "highlight_count": 0,
        "parent_space_ids": [],
    }))
    .expect("synthetic room summary");
    let mut state = koushi_state::AppState {
        rooms: vec![room].into(),
        ..koushi_state::AppState::default()
    };
    state.scheduled_sends.insert(item.clone());
    let (server, account, snapshot_tx, handle, mut action_rx, mut event_rx, _dirs) =
        spawn_logged_in_server_send_actor(
            "@schedule-cancel-prune:localhost",
            "SCHEDULE-CANCEL-PRUNE",
            78,
            state,
            Arc::new(ComposerDraftLeaseRegistry::new()),
        )
        .await;

    let _update_mock = wiremock::Mock::given(path_regex("/delayed_events/delay-pruned$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(2)
        .mount_as_scoped(server.server())
        .await;
    let request = |sequence| RequestId {
        connection_id: RuntimeConnectionId(78),
        sequence,
    };
    let cancel = |sequence| AccountMessage::CancelServerDelayedSend {
        request_id: request(sequence),
        origin_session_key: account.clone(),
        scheduled_id: item.scheduled_id.clone(),
        delay_id: "delay-pruned".into(),
    };

    assert!(handle.send(cancel(2)).await);
    let action = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the cancel");
            };
            for action in actions {
                if matches!(action, AppAction::ScheduledSendCancelled { .. }) {
                    return action;
                }
            }
        }
    })
    .await
    .expect("the first cancel must be answered");
    project_action(&snapshot_tx, action);
    assert!(
        !snapshot_tx
            .borrow()
            .state
            .scheduled_sends
            .items
            .contains_key(&item.scheduled_id),
        "the cancellation projection removes the item"
    );

    assert!(handle.send(cancel(3)).await);
    let absent_failure = next_operation_failure(&mut event_rx, request(3)).await;
    assert_eq!(
        absent_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "the absent handle must fail explicitly while the entry is pruned"
    );

    project_action(
        &snapshot_tx,
        AppAction::ScheduledSendCreatedAtRevision {
            item: item.clone(),
            draft_revision: 0.into(),
        },
    );
    assert!(
        snapshot_tx
            .borrow()
            .state
            .scheduled_sends
            .items
            .contains_key(&item.scheduled_id),
        "the same id and handle must be present again before the second cancel"
    );

    assert!(handle.send(cancel(4)).await);
    let second_action = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the second cancel");
            };
            for action in actions {
                if matches!(action, AppAction::ScheduledSendCancelled { .. }) {
                    return action;
                }
            }
        }
    })
    .await
    .expect("a pruned Cancelled entry must not reject the same handle as a duplicate");
    assert!(matches!(
        &second_action,
        AppAction::ScheduledSendCancelled { scheduled_id, delay_id: Some(delay_id) }
            if scheduled_id == "scheduled-cancel-prune" && delay_id == "delay-pruned"
    ));
    shutdown_and_ack(&handle).await;
}

/// #2524: while a reschedule's replacement send is in flight, the retired
/// handle stays fenced for both cancel and reschedule. Once the async
/// projection catches up to the replacement handle, validation prunes the
/// retired entry and the new handle is accepted.
#[tokio::test]
async fn server_reschedule_fence_prunes_once_projection_catches_up() {
    use wiremock::matchers::path_regex;

    let item = ScheduledSendItem {
        scheduled_id: "scheduled-reschedule-id".into(),
        room_id: "!room:localhost".into(),
        thread_root_event_id: None,
        body: "original message".into(),
        document: None,
        send_at_ms: 1234,
        handle: ScheduledSendHandle::Server {
            delay_id: "delay-old".into(),
        },
        is_dispatching: false,
    };
    let mut state = koushi_state::AppState::default();
    state.scheduled_sends.insert(item.clone());
    let (server, account, snapshot_tx, handle, mut action_rx, mut event_rx, _dirs) =
        spawn_logged_in_server_send_actor(
            "@schedule-reschedule-id:localhost",
            "SCHEDULE-RESCHEDULE-ID",
            76,
            state,
            Arc::new(ComposerDraftLeaseRegistry::new()),
        )
        .await;

    let _update_old = wiremock::Mock::given(path_regex("/delayed_events/delay-old$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount_as_scoped(server.server())
        .await;
    let _update_new = wiremock::Mock::given(path_regex("/delayed_events/delay-new$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount_as_scoped(server.server())
        .await;
    let _send_new = wiremock::Mock::given(path_regex("/send/m.room.message/"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "delay-new" })),
        )
        .expect(1)
        .mount_as_scoped(server.server())
        .await;

    let request = |sequence| RequestId {
        connection_id: RuntimeConnectionId(76),
        sequence,
    };
    let reschedule = |sequence, delay_id: &str| AccountMessage::RescheduleServerDelayedSend {
        request_id: request(sequence),
        origin_session_key: account.clone(),
        scheduled_id: item.scheduled_id.clone(),
        room_id: item.room_id.clone(),
        thread_root_event_id: None,
        document: "replacement message".into(),
        delay_id: delay_id.into(),
        send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
        formatting_options: koushi_state::ComposerFormattingOptions::default(),
    };
    let cancel = |sequence, delay_id: &str| AccountMessage::CancelServerDelayedSend {
        request_id: request(sequence),
        origin_session_key: account.clone(),
        scheduled_id: item.scheduled_id.clone(),
        delay_id: delay_id.into(),
    };

    assert!(handle.send(reschedule(2, "delay-old")).await);
    let action = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the reschedule");
            };
            for action in actions {
                if matches!(action, AppAction::ScheduledSendRescheduled { .. }) {
                    return action;
                }
            }
        }
    })
    .await
    .expect("the reschedule must be answered");
    assert!(
        matches!(
            &action,
            AppAction::ScheduledSendRescheduled {
                scheduled_id,
                handle: ScheduledSendHandle::Server { delay_id },
                ..
            } if scheduled_id == "scheduled-reschedule-id" && delay_id == "delay-new"
        ),
        "the reschedule must publish its replacement handle: {action:?}"
    );

    // The projection still shows delay-old while delay-new is in flight.
    assert!(handle.send(cancel(3, "delay-old")).await);
    let cancel_failure = next_operation_failure(&mut event_rx, request(3)).await;
    assert_eq!(
        cancel_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "a cancel against a handle retired by an in-flight resend must fail"
    );
    assert!(handle.send(reschedule(4, "delay-old")).await);
    let reschedule_failure = next_operation_failure(&mut event_rx, request(4)).await;
    assert_eq!(
        reschedule_failure,
        CoreFailure::TimelineOperationFailed {
            kind: koushi_protocol::failure::TimelineFailureKind::InvalidSendState,
        },
        "the reschedule path must agree with the cancel path on the retired handle"
    );

    project_action(&snapshot_tx, action);
    assert!(
        matches!(
            snapshot_tx
                .borrow()
                .state
                .scheduled_sends
                .items
                .get(&item.scheduled_id)
                .map(|item| &item.handle),
            Some(ScheduledSendHandle::Server { delay_id }) if delay_id == "delay-new"
        ),
        "the reducer projection advances the item to the replacement handle"
    );

    assert!(handle.send(cancel(5, "delay-new")).await);
    let cancel_action = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the new-handle cancel");
            };
            for action in actions {
                if matches!(action, AppAction::ScheduledSendCancelled { .. }) {
                    return action;
                }
            }
        }
    })
    .await
    .expect("once the projection catches up the replacement handle must be cancellable");
    assert!(
        matches!(
            &cancel_action,
            AppAction::ScheduledSendCancelled { scheduled_id, delay_id: Some(delay_id) }
                if scheduled_id == "scheduled-reschedule-id" && delay_id == "delay-new"
        ),
        "the cancellation must target the replacement handle: {cancel_action:?}"
    );
    shutdown_and_ack(&handle).await;
}

/// #2491: a held delayed-event HTTP check must not block unrelated
/// AccountActor messages behind it.
#[tokio::test]
async fn held_server_send_check_http_does_not_block_the_account_actor_loop() {
    use wiremock::matchers::{method, path};

    const LISTING: &str = "/_matrix/client/unstable/org.matrix.msc4140/delayed_events";
    let (server, account, handle, _action_rx, _dirs) =
        logged_in_delivery_check_actor("@schedule-liveness:localhost", "SCHEDULE-LIVENESS", 72)
            .await;

    let (arrived_tx, mut arrived_rx) = tokio::sync::mpsc::unbounded_channel();
    let _held_listing = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(HeldDelayedEventListing {
            arrived: arrived_tx,
        })
        .mount_as_scoped(server.server())
        .await;

    assert!(
        handle
            .send(AccountMessage::CheckServerScheduledSend {
                origin_session_key: account.clone(),
                scheduled_id: "scheduled-liveness".to_owned(),
                room_id: "!scheduled-liveness:localhost".to_owned(),
                thread_root_event_id: None,
                delay_id: "delay-liveness".to_owned(),
            })
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), arrived_rx.recv())
        .await
        .expect("the held delayed-event check must reach the homeserver")
        .expect("held listing arrival signal");

    let (response_tx, response_rx) = oneshot::channel();
    assert!(
        handle
            .send(AccountMessage::InspectSessionRuntime {
                response: response_tx,
            })
            .await
    );
    let inspected = tokio::time::timeout(std::time::Duration::from_secs(2), response_rx)
        .await
        .expect("an unrelated account message must not wait for the held check HTTP");
    assert!(inspected.is_ok(), "runtime inspection reply channel");

    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_and_ack(&handle))
        .await
        .expect("shutdown must abort the owned delivery-check task");
}

/// An AccountActor logged in to a mock homeserver that advertises MSC4140, for
/// the delivery-check tests that need a live session.
async fn logged_in_delivery_check_actor(
    user_id: &str,
    device_id: &str,
    connection: u64,
) -> (
    MatrixMockServer,
    SessionKeyId,
    AccountActorHandle,
    mpsc::Receiver<Vec<AppAction>>,
    (tempfile::TempDir, tempfile::TempDir),
) {
    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: user_id.to_owned(),
        device_id: device_id.to_owned(),
    };
    let session = MatrixClientSession::from_client_for_testing(
        server.client_builder().build().await,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, _event_rx) = spawn_actor_with_dirs_and_registry(
        credential_dir.path(),
        data_dir.path(),
        Arc::new(ComposerDraftLeaseRegistry::new()),
    );
    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(connection),
            sequence: 1,
        },
    )
    .await;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actions =
                recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
            if matches!(actions.as_slice(), [AppAction::LoginSucceeded { .. }]) {
                break;
            }
        }
    })
    .await
    .expect("the synthetic session must log in");
    (
        server,
        account,
        handle,
        action_rx,
        (credential_dir, data_dir),
    )
}

/// #2491: a check outcome that arrives after its originating session was
/// replaced must not retire the item; it reads as deferred. The same outcome
/// for the active session is reduced as reported, so the fence is what turns
/// it into a deferral.
///
/// This fences a session check that already existed before PR #2496, so it is
/// coverage of that fence, not evidence for the aborted-check release change.
#[tokio::test]
async fn check_outcome_from_a_replaced_session_reads_as_deferred() {
    use crate::scheduled_send::ServerSendOutcome;

    let (_server, account, handle, mut action_rx, _dirs) =
        logged_in_delivery_check_actor("@schedule-refence:localhost", "SCHEDULE-REFENCE", 73).await;
    let replaced = SessionKeyId {
        device_id: "SCHEDULE-REFENCE-OLD".to_owned(),
        ..account.clone()
    };

    for (origin, scheduled_id, delay_id) in [
        (replaced, "scheduled-old", "delay-old"),
        (account, "scheduled-live", "delay-live"),
    ] {
        assert!(
            handle
                .send(AccountMessage::ServerScheduledSendCheckFinished {
                    origin_session_key: origin,
                    scheduled_id: scheduled_id.to_owned(),
                    delay_id: delay_id.to_owned(),
                    outcome: Some(ServerSendOutcome::Delivered),
                })
                .await
        );
        let action = next_server_check_result(&mut action_rx)
            .await
            .expect("the finished check must be reduced");
        match (scheduled_id, action) {
            (
                "scheduled-old",
                AppAction::ScheduledSendServerCheckDeferred {
                    scheduled_id,
                    delay_id,
                    ..
                },
            ) => {
                assert_eq!(scheduled_id, "scheduled-old");
                assert_eq!(delay_id, "delay-old");
            }
            (
                "scheduled-live",
                AppAction::ScheduledSendServerDelivered {
                    scheduled_id,
                    delay_id,
                },
            ) => {
                assert_eq!(scheduled_id, "scheduled-live");
                assert_eq!(delay_id, "delay-live");
            }
            (expected, other) => panic!("unexpected outcome for {expected}: {other:?}"),
        }
    }

    shutdown_and_ack(&handle).await;
}

/// #2491: aborting an in-flight delivery check on teardown must still release
/// its item; the cancelled task never reports, so the owner reduces the
/// deferred outcome for it.
#[tokio::test]
async fn aborted_server_send_check_releases_its_item_as_deferred() {
    use wiremock::matchers::{method, path};

    const LISTING: &str = "/_matrix/client/unstable/org.matrix.msc4140/delayed_events";
    let (server, account, handle, mut action_rx, _dirs) =
        logged_in_delivery_check_actor("@schedule-abort:localhost", "SCHEDULE-ABORT", 74).await;
    let (arrived_tx, mut arrived_rx) = tokio::sync::mpsc::unbounded_channel();
    let _held_listing = wiremock::Mock::given(method("GET"))
        .and(path(LISTING))
        .respond_with(HeldDelayedEventListing {
            arrived: arrived_tx,
        })
        .mount_as_scoped(server.server())
        .await;

    assert!(
        handle
            .send(AccountMessage::CheckServerScheduledSend {
                origin_session_key: account,
                scheduled_id: "scheduled-abort".to_owned(),
                room_id: "!scheduled-abort:localhost".to_owned(),
                thread_root_event_id: None,
                delay_id: "delay-abort".to_owned(),
            })
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), arrived_rx.recv())
        .await
        .expect("the held delayed-event check must reach the homeserver")
        .expect("held listing arrival signal");

    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_and_ack(&handle))
        .await
        .expect("shutdown must abort the owned delivery-check task");
    let action = next_server_check_result(&mut action_rx)
        .await
        .expect("the aborted check must release its item");
    let AppAction::ScheduledSendServerCheckDeferred {
        scheduled_id,
        delay_id,
        ..
    } = action
    else {
        panic!("an aborted check must defer, got {action:?}");
    };
    assert_eq!(scheduled_id, "scheduled-abort");
    assert_eq!(delay_id, "delay-abort");
}

/// #2491: a delivery-check task that panics never sends its completion, so it
/// must release its item exactly like an aborted one; otherwise the item keeps
/// its in-flight check marker until the store is reloaded.
#[tokio::test]
async fn panicked_server_send_check_releases_its_item_as_deferred() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static>;
    struct RestorePanicHook(Arc<PanicHook>);
    impl Drop for RestorePanicHook {
        fn drop(&mut self) {
            let previous = Arc::clone(&self.0);
            std::panic::set_hook(Box::new(move |info| previous(info)));
        }
    }

    let (_server, account, handle, mut action_rx, _dirs) =
        logged_in_delivery_check_actor("@schedule-panic:localhost", "SCHEDULE-PANIC", 75).await;

    let panicked = Arc::new(AtomicBool::new(false));
    let previous: Arc<PanicHook> = Arc::new(std::panic::take_hook());
    let previous_for_hook = Arc::clone(&previous);
    let panicked_for_hook = Arc::clone(&panicked);
    std::panic::set_hook(Box::new(move |info| {
        if info.payload().downcast_ref::<&str>()
            == Some(&"delivery check task panicked (test hook)")
        {
            panicked_for_hook.store(true, Ordering::SeqCst);
        } else {
            previous_for_hook(info);
        }
    }));
    let _restore_panic_hook = RestorePanicHook(previous);
    assert!(
        handle
            .send(AccountMessage::CheckServerScheduledSend {
                origin_session_key: account,
                scheduled_id: "scheduled-panic".to_owned(),
                room_id: "!scheduled-panic:localhost".to_owned(),
                thread_root_event_id: None,
                delay_id: "delay-panic".to_owned(),
            })
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !panicked.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the panicking check task must run before shutdown");

    tokio::time::timeout(std::time::Duration::from_secs(5), shutdown_and_ack(&handle))
        .await
        .expect("shutdown must settle the owned delivery-check task");
    let action = next_server_check_result(&mut action_rx)
        .await
        .expect("the panicked check must release its item");
    let AppAction::ScheduledSendServerCheckDeferred {
        scheduled_id,
        delay_id,
        ..
    } = action
    else {
        panic!("a panicked check must defer, got {action:?}");
    };
    assert_eq!(scheduled_id, "scheduled-panic");
    assert_eq!(delay_id, "delay-panic");
}

/// #2491: one delivery check is bounded by the total check timeout. A check
/// still pending at the bound reads as `None` (deferred); one that answers
/// just inside it keeps its outcome.
#[tokio::test(start_paused = true)]
async fn server_send_check_total_timeout_defers() {
    use crate::scheduled_send::{SERVER_SCHEDULED_SEND_CHECK_TIMEOUT, ServerSendOutcome};

    let just_inside = SERVER_SCHEDULED_SEND_CHECK_TIMEOUT - std::time::Duration::from_millis(1);
    let answered = bounded_server_send_check(async {
        tokio::time::sleep(just_inside).await;
        Some(ServerSendOutcome::Delivered)
    })
    .await;
    assert!(matches!(answered, Some(ServerSendOutcome::Delivered)));

    let started = tokio::time::Instant::now();
    let held = bounded_server_send_check(std::future::pending()).await;
    assert!(
        held.is_none(),
        "a check held past the bound must not retire"
    );
    assert_eq!(started.elapsed(), SERVER_SCHEDULED_SEND_CHECK_TIMEOUT);
    assert!(matches!(
        server_send_check_action("scheduled".to_owned(), "delay".to_owned(), held),
        AppAction::ScheduledSendServerCheckDeferred { .. }
    ));
}

/// Holds the delayed-event listing response open so the test can observe what
/// the AccountActor loop does while the HTTP call is in flight.
struct HeldDelayedEventListing {
    arrived: tokio::sync::mpsc::UnboundedSender<()>,
}

impl wiremock::Respond for HeldDelayedEventListing {
    fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
        let _ = self.arrived.send(());
        ResponseTemplate::new(200)
            .set_body_json(serde_json::json!({ "delayed_events": [] }))
            .set_delay(std::time::Duration::from_secs(30))
    }
}

async fn next_operation_failure(
    event_rx: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    request_id: RequestId,
) -> CoreFailure {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match event_rx.recv().await {
                Ok(CoreEvent::OperationFailed {
                    request_id: failed_request_id,
                    failure,
                }) if failed_request_id == request_id => return failure,
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    panic!("account event channel closed before the failure")
                }
            }
        }
    })
    .await
    .expect("operation failure in time")
}

#[test]
fn scheduled_dispatch_targets_its_origin_session() {
    let origin = SessionKeyId {
        homeserver: "https://example.test".to_owned(),
        user_id: "@alice:example.test".to_owned(),
        device_id: "ALICE".to_owned(),
    };
    let switched = SessionKeyId {
        homeserver: "https://example.test".to_owned(),
        user_id: "@bob:example.test".to_owned(),
        device_id: "BOB".to_owned(),
    };

    assert!(scheduled_dispatch_targets_active_session(
        Some(&origin),
        &origin
    ));
    assert!(!scheduled_dispatch_targets_active_session(
        Some(&switched),
        &origin
    ));
    assert!(!scheduled_dispatch_targets_active_session(None, &origin));
}

fn image_packs_with_party(usage: koushi_state::ImagePackUsage) -> koushi_state::ImagePacksState {
    use koushi_state::{ImagePack, ImagePackImage, ImagePackInfo, ImagePackScope, ImagePacksState};
    use std::collections::BTreeMap;

    let mut images = BTreeMap::new();
    images.insert(
        "party".to_owned(),
        ImagePackImage {
            url: "mxc://example.invalid/party".to_owned(),
            body: Some("Party".to_owned()),
            info: None,
            usage: vec![usage],
        },
    );
    ImagePacksState {
        account_pack: Some(ImagePack {
            scope: ImagePackScope::Account,
            pack: ImagePackInfo {
                display_name: Some("User Emotes".to_owned()),
                avatar_url: None,
                attribution: None,
                usage: vec![usage],
            },
            images,
        }),
        ..ImagePacksState::default()
    }
}

fn room_image_packs_with_party(
    room_id: &str,
    usage: koushi_state::ImagePackUsage,
) -> koushi_state::ImagePacksState {
    use koushi_state::{ImagePack, ImagePackImage, ImagePackInfo, ImagePackScope, ImagePacksState};
    use std::collections::BTreeMap;

    let mut images = BTreeMap::new();
    images.insert(
        "party".to_owned(),
        ImagePackImage {
            url: "mxc://example.invalid/room_party".to_owned(),
            body: Some("Room Party".to_owned()),
            info: None,
            usage: vec![usage],
        },
    );
    let mut packs = ImagePacksState::default();
    packs.room_packs.insert(
        room_id.to_owned(),
        vec![ImagePack {
            scope: ImagePackScope::Room {
                room_id: room_id.to_owned(),
                state_key: String::new(),
            },
            pack: ImagePackInfo {
                display_name: Some("Room Emotes".to_owned()),
                avatar_url: None,
                attribution: None,
                usage: vec![usage],
            },
            images,
        }],
    );
    packs
}

/// #2560: scheduled content resolves custom emoji shortcodes with matching
/// `emoticon` pack images, and leaves them literal without a pack or outside
/// `emoticon` usage.
#[test]
fn scheduled_content_resolves_custom_emoji_only_with_emoticon_pack_image() {
    use matrix_sdk::ruma::events::room::message::MessageType;

    let formatting = koushi_state::ComposerFormattingOptions::default();
    let document = koushi_state::ComposerDocument::from_plain_text("Hello :party:");

    let resolved = build_scheduled_message_content(
        document.clone(),
        None,
        formatting,
        &image_packs_with_party(koushi_state::ImagePackUsage::Emoticon),
        "!scheduled:example.invalid",
    )
    .expect("scheduled content with emoticon pack should build");
    let MessageType::Text(text) = &resolved.msgtype else {
        panic!("expected text content");
    };
    let formatted = text
        .formatted
        .as_ref()
        .expect("resolved emoji must have formatted html");
    assert!(
        formatted.body.contains("data-mx-emoticon"),
        "formatted={}",
        formatted.body
    );
    assert!(
        formatted
            .body
            .contains("src=\"mxc://example.invalid/party\""),
        "formatted={}",
        formatted.body
    );
    assert!(
        formatted.body.contains("alt=\":party:\""),
        "formatted={}",
        formatted.body
    );

    let without_pack = build_scheduled_message_content(
        document.clone(),
        None,
        formatting,
        &koushi_state::ImagePacksState::default(),
        "!scheduled:example.invalid",
    )
    .expect("scheduled content without packs should build");
    let MessageType::Text(text) = &without_pack.msgtype else {
        panic!("expected text content");
    };
    assert!(
        text.formatted
            .as_ref()
            .is_none_or(|formatted| !formatted.body.contains("data-mx-emoticon")),
        "no pack must not resolve the shortcode: {:?}",
        text.formatted
    );

    let sticker_only = build_scheduled_message_content(
        document.clone(),
        None,
        formatting,
        &image_packs_with_party(koushi_state::ImagePackUsage::Sticker),
        "!scheduled:example.invalid",
    )
    .expect("scheduled content with sticker-only pack should build");
    let MessageType::Text(text) = &sticker_only.msgtype else {
        panic!("expected text content");
    };
    assert!(
        text.formatted
            .as_ref()
            .is_none_or(|formatted| !formatted.body.contains("data-mx-emoticon")),
        "sticker-only usage must not resolve the shortcode: {:?}",
        text.formatted
    );

    let room_id = "!scheduled:example.invalid";
    // Same shortcode in the active room's pack and the account pack: room_id
    // threading selects the room image only in its own room.
    let mut room_packs = image_packs_with_party(koushi_state::ImagePackUsage::Emoticon);
    room_packs.room_packs =
        room_image_packs_with_party(room_id, koushi_state::ImagePackUsage::Emoticon).room_packs;
    let resolved_room =
        build_scheduled_message_content(document.clone(), None, formatting, &room_packs, room_id)
            .expect("scheduled content with matching room pack should build");
    let MessageType::Text(text) = &resolved_room.msgtype else {
        panic!("expected text content");
    };
    let formatted = text
        .formatted
        .as_ref()
        .expect("room pack emoji must produce formatted html");
    assert!(
        formatted
            .body
            .contains("src=\"mxc://example.invalid/room_party\""),
        "formatted={}",
        formatted.body
    );

    let other_room = build_scheduled_message_content(
        document,
        None,
        formatting,
        &room_packs,
        "!other:example.invalid",
    )
    .expect("scheduled content for another room should build");
    let MessageType::Text(text) = &other_room.msgtype else {
        panic!("expected text content");
    };
    let formatted = text
        .formatted
        .as_ref()
        .expect("account pack fallback must produce formatted html");
    assert!(
        formatted
            .body
            .contains("src=\"mxc://example.invalid/party\""),
        "other room must fall back to the account image: formatted={}",
        formatted.body
    );
    assert!(
        !formatted.body.contains("room_party"),
        "another room's pack must not win: formatted={}",
        formatted.body
    );
}

/// #2560: Composer Preview and scheduled content carry the same body and
/// formatted html for a custom-emoji draft (`docs/help/messaging.md:124-125`).
#[test]
fn scheduled_content_matches_composer_preview_with_custom_emoji() {
    use koushi_protocol::event::ComposerPreview;
    use matrix_sdk::ruma::events::room::message::MessageType;

    let document = koushi_state::ComposerDocument::from_plain_text("Hello :party:");
    let state = koushi_state::AppState {
        image_packs: image_packs_with_party(koushi_state::ImagePackUsage::Emoticon),
        ..koushi_state::AppState::default()
    };
    let formatting = state.settings.values.composer.formatting_options();
    let packs = state.image_packs.clone();
    let room_id = "!scheduled:example.invalid";

    let preview =
        crate::timeline::render_composer_preview_for_state(document.clone(), &state, Some(room_id));
    let ComposerPreview::Message {
        body: preview_body,
        formatted: preview_formatted,
        ..
    } = preview
    else {
        panic!("expected a message preview");
    };
    let scheduled = build_scheduled_message_content(document, None, formatting, &packs, room_id)
        .expect("scheduled content should build");
    let MessageType::Text(text) = &scheduled.msgtype else {
        panic!("expected text content");
    };
    assert_eq!(preview_body.as_deref(), Some(text.body.as_str()));
    // Preview renders the delivered formatted_body through the timeline's
    // sanitizer (which normalizes attribute order); compare against that
    // rendering of the scheduled content.
    let scheduled_rendered_html = text.formatted.as_ref().map(|formatted| {
        crate::timeline::html_sanitize::sanitize_matrix_html(&formatted.body, &[])
    });
    assert_eq!(
        preview_formatted.map(|formatted| formatted.html),
        scheduled_rendered_html
    );
    assert!(
        scheduled_rendered_html
            .as_deref()
            .is_some_and(|html| html.contains("data-mx-emoticon")),
        "the scheduled custom emoji must reach the preview as an emoticon image"
    );
}

/// #2560: the server-delayed path resolves custom emoji shortcodes using the
/// image packs synced to the account actor.
#[tokio::test]
async fn server_delayed_schedule_resolves_custom_emoji_shortcodes() {
    use matrix_sdk::ruma::room_id;

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature(crate::scheduled_send::MSC4140_FEATURE, true)
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server
        .mock_room_send()
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "delay_id": "synthetic-emoji-delay" })),
        )
        .mount()
        .await;

    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-emoji:localhost".to_owned(),
        device_id: "SCHEDULE-EMOJI".to_owned(),
    };
    let client = server.client_builder().build().await;
    let room = room_id!("!scheduled-emoji:localhost");
    server.mock_room_state_encryption().plain().mount().await;
    server.sync_joined_room(&client, room).await;
    client
        .reset_supported_versions()
        .await
        .expect("reset versions cache");
    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let registry = Arc::new(ComposerDraftLeaseRegistry::new());
    let (handle, mut action_rx, _event_rx, snapshot_tx) =
        spawn_actor_with_dirs_registry_and_snapshot(
            credential_dir.path(),
            data_dir.path(),
            registry.clone(),
        );

    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(65),
            sequence: 1,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == account.user_id && info.device_id == account.device_id
        ) {
            break;
        }
    }
    let state = koushi_state::AppState {
        image_packs: image_packs_with_party(koushi_state::ImagePackUsage::Emoticon),
        ..koushi_state::AppState::default()
    };
    snapshot_tx
        .send(koushi_protocol::state_update::VersionedAppStateSnapshot {
            generation: 1,
            state,
        })
        .expect("publish image pack snapshot");

    let request_id = RequestId {
        connection_id: RuntimeConnectionId(65),
        sequence: 2,
    };
    let scope = crate::composer_draft_lifecycle::ComposerDraftScope {
        account: account.clone(),
        target: koushi_state::ComposerTarget::Main {
            room_id: room.to_string(),
        },
    };
    let renderer_generation = registry
        .begin_renderer_generation()
        .expect("begin renderer generation");
    let lease_id = registry
        .acquire(renderer_generation, scope.clone())
        .expect("acquire schedule lease");
    let command_permit = registry
        .try_command_permit(renderer_generation, lease_id, &scope)
        .expect("admit schedule command");
    registry
        .release(renderer_generation, lease_id)
        .expect("release activation after schedule admission");
    let (rejected_tx, _rejected_rx) = mpsc::unbounded_channel();
    let forwarded_permit =
        ForwardedComposerDraftPermit::new(request_id, command_permit, rejected_tx);
    assert!(
        handle
            .send(AccountMessage::ScheduleServerDelayedSend {
                request_id,
                expected_account: account.clone(),
                scheduled_id: "scheduled-server-emoji".to_owned(),
                room_id: room.to_string(),
                thread_root_event_id: None,
                document: "Hello :party:".into(),
                send_at_ms: crate::time::current_epoch_ms().saturating_add(60_000),
                draft_revision: 1.into(),
                composer_permit: forwarded_permit,
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );

    let created = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before answering the schedule command");
            };
            for action in &actions {
                if let AppAction::ScheduledSendCreatedAtRevision { item, .. } = action {
                    return item.clone();
                }
            }
        }
    })
    .await
    .expect("the schedule command must be answered");
    assert!(
        matches!(created.handle, ScheduledSendHandle::Server { .. }),
        "the delayed path must accept the schedule: {:?}",
        created.handle
    );

    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    let delayed = requests
        .iter()
        .find(|request| request.url.path().contains("/send/m.room.message/"))
        .expect("the delayed message request must reach the homeserver");
    let wire_json: serde_json::Value =
        serde_json::from_slice(&delayed.body).expect("delayed request body is JSON");
    assert_eq!(wire_json["body"], "Hello :party:");
    let formatted = wire_json["formatted_body"]
        .as_str()
        .expect("custom emoji must produce formatted_body");
    assert!(formatted.contains("data-mx-emoticon"), "{formatted}");
    assert!(
        formatted.contains("mxc://example.invalid/party"),
        "{formatted}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

/// #2560: the local fallback dispatch path resolves custom emoji shortcodes
/// using the image packs synced to the account actor.
#[tokio::test]
async fn local_fallback_dispatch_resolves_custom_emoji_shortcodes() {
    use matrix_sdk::ruma::room_id;

    let server = MatrixMockServer::new().await;
    server
        .mock_versions()
        .with_feature("org.matrix.simplified_msc3575", true)
        .ok()
        .mount()
        .await;
    server
        .mock_room_send()
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "event_id": "$sent-emoji:localhost" })),
        )
        .mount()
        .await;

    let account = SessionKeyId {
        homeserver: server.uri(),
        user_id: "@schedule-local-emoji:localhost".to_owned(),
        device_id: "SCHEDULE-LOCAL-EMOJI".to_owned(),
    };
    let client = server.client_builder().build().await;
    let room = room_id!("!scheduled-local-emoji:localhost");
    server.mock_room_state_encryption().plain().mount().await;
    server.sync_joined_room(&client, room).await;
    let session = MatrixClientSession::from_client_for_testing(
        client,
        SessionInfo {
            homeserver: account.homeserver.clone(),
            user_id: account.user_id.clone(),
            device_id: account.device_id.clone(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        },
    );
    let credential_dir = tempdir().expect("credential tempdir");
    let data_dir = tempdir().expect("data tempdir");
    let (handle, mut action_rx, _event_rx, snapshot_tx) =
        spawn_actor_with_dirs_registry_and_snapshot(
            credential_dir.path(),
            data_dir.path(),
            Arc::new(ComposerDraftLeaseRegistry::new()),
        );

    configure_synthetic_oidc_session(
        &handle,
        session,
        RequestId {
            connection_id: RuntimeConnectionId(66),
            sequence: 1,
        },
    )
    .await;
    loop {
        let actions = recv_account_action_with_sliding_sync_effects(&handle, &mut action_rx).await;
        if matches!(
            actions.as_slice(),
            [AppAction::LoginSucceeded { info, .. }]
                if info.user_id == account.user_id && info.device_id == account.device_id
        ) {
            break;
        }
    }
    let state = koushi_state::AppState {
        image_packs: image_packs_with_party(koushi_state::ImagePackUsage::Emoticon),
        ..koushi_state::AppState::default()
    };
    snapshot_tx
        .send(koushi_protocol::state_update::VersionedAppStateSnapshot {
            generation: 1,
            state,
        })
        .expect("publish image pack snapshot");

    assert!(
        handle
            .send(AccountMessage::DispatchLocalScheduledSend {
                request_id: RequestId {
                    connection_id: RuntimeConnectionId(66),
                    sequence: 2,
                },
                origin_session_key: account.clone(),
                scheduled_id: "scheduled-local-emoji".to_owned(),
                room_id: room.to_string(),
                thread_root_event_id: None,
                document: "Hello :party:".into(),
                formatting_options: koushi_state::ComposerFormattingOptions::default(),
            })
            .await
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let Some(actions) = action_rx.recv().await else {
                panic!("account actor stopped before dispatching local emoji");
            };
            if actions.iter().any(|action| {
                matches!(
                    action,
                    AppAction::ScheduledSendDispatched { scheduled_id }
                        if scheduled_id == "scheduled-local-emoji"
                )
            }) {
                break;
            }
        }
    })
    .await
    .expect("local emoji dispatch must complete");

    let requests = server
        .server()
        .received_requests()
        .await
        .unwrap_or_default();
    let sent = requests
        .iter()
        .find(|request| request.url.path().contains("/send/m.room.message/"))
        .expect("the local send must reach the mock");
    let sent_json: serde_json::Value =
        serde_json::from_slice(&sent.body).expect("send request body is JSON");
    assert_eq!(sent_json["body"], "Hello :party:");
    let formatted = sent_json["formatted_body"]
        .as_str()
        .expect("custom emoji must produce formatted_body");
    assert!(formatted.contains("data-mx-emoticon"), "{formatted}");
    assert!(
        formatted.contains("mxc://example.invalid/party"),
        "{formatted}"
    );

    let _ = handle.send(AccountMessage::Shutdown).await;
}

async fn configure_synthetic_oidc_session(
    handle: &AccountActorHandle,
    session: MatrixClientSession,
    request_id: RequestId,
) {
    let homeserver = session.info.homeserver.clone();
    assert!(
        handle
            .send(AccountMessage::ConfigureTrustObservation {
                observation: koushi_sdk::CurrentDeviceTrustObservation {
                    current: koushi_state::CurrentDeviceTrustState::Unknown,
                    updates: Box::pin(futures_util::stream::pending()),
                },
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::ConfigureOidcCompletion {
                start_request_id: request_id,
                homeserver,
                session,
            })
            .await
    );
    assert!(
        handle
            .send(AccountMessage::Command(AccountCommand::CompleteOidcLogin {
                request_id,
                callback_url: "http://127.0.0.1/callback?code=fixture&state=fixture".to_owned(),
                platform: koushi_state::DisplayPlatform::Linux,
            }))
            .await
    );
}
